//! Laravel route integration tests for Discord HTTP interactions.

#![cfg(feature = "interactions")]
#![allow(clippy::unwrap_used, reason = "integration tests fail when setup fails")]

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use laravel::Application;
use laravel::axum::body::{Body, Bytes, to_bytes};
use laravel::axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use laravel::config::Env;
use laravel::http::{Middleware, Next, Request, Response, middleware::SpoofMethods};
use laravel::testing::{MakesHttpRequests, TestResponse};
use laravel_rust_discord::{DiscordConfig, interactions::InteractionMiddleware};
use ring::signature::{Ed25519KeyPair, KeyPair};

const PATH: &str = "/api/discord/interactions";
const SIGNATURE: &str = "x-signature-ed25519";
const TIMESTAMP: &str = "x-signature-timestamp";
const PING: &[u8] = br#"{"type":1}"#;

fn signing_key() -> Ed25519KeyPair {
    Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()
}

fn signed_headers(timestamp: u64, body: &[u8]) -> HeaderMap {
    let timestamp = timestamp.to_string();
    let signature = signing_key().sign(&[timestamp.as_bytes(), body].concat());
    let mut headers = HeaderMap::new();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
    headers.insert(TIMESTAMP, HeaderValue::from_str(&timestamp).unwrap());
    headers.insert(
        SIGNATURE,
        HeaderValue::from_str(&hex(signature.as_ref())).unwrap(),
    );
    headers
}

type Incoming = (HeaderMap, Body);

// Laravel's HTTP test builder only accepts buffered bodies and replaces repeated headers.
// Supply these wire-level inputs before the verification middleware in the real route pipeline.
#[derive(Clone, Default)]
struct WireInput(Arc<Mutex<Option<Incoming>>>);

impl Middleware for WireInput {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        let incoming = self.0.lock().unwrap().take();
        let Some((headers, body)) = incoming else {
            return Ok(next.run(request).await);
        };
        let request = request.into_http();
        let (mut parts, _) = request.into_parts();
        parts.headers = headers;
        let request = Request::from_http(laravel::axum::http::Request::from_parts(parts, body));
        Ok(next.run(request).await)
    }
}

struct Endpoint {
    app: Application,
    wire: WireInput,
    handled: Arc<AtomicUsize>,
}

impl Endpoint {
    fn new(public_key: Option<&str>, limit: usize) -> Self {
        let wire = WireInput::default();
        let test_input = wire.clone();
        let handled = Arc::new(AtomicUsize::new(0));
        let calls = handled.clone();
        let mut builder = Application::configure().replace_env(Env::default());
        if let Some(key) = public_key {
            builder = builder.with_envs([("DISCORD_INTERACTIONS_PUBLIC_KEY", key)]);
        }
        let app = builder
            .with_config(|config, env| {
                config.set(DiscordConfig::from_env(env));
            })
            .with_middleware(|middleware, _| {
                middleware.remove::<SpoofMethods>();
            })
            .with_routing(move |routing, config| {
                let middleware = InteractionMiddleware::new(
                    config
                        .section::<DiscordConfig>()
                        .interactions_public_key
                        .as_deref(),
                )
                .with_max_body_bytes(limit);
                routing.api(move |router| {
                    router
                        .any(
                            "/discord/interactions",
                            move |request: laravel::axum::extract::Request| {
                                let calls = calls.clone();
                                async move {
                                    calls.fetch_add(1, Ordering::Relaxed);
                                    to_bytes(request.into_body(), limit).await.unwrap()
                                }
                            },
                        )
                        .middleware((test_input, middleware));
                });
            })
            .create();
        Self { app, wire, handled }
    }

    fn configured(limit: usize) -> Self {
        Self::new(Some(&hex(signing_key().public_key().as_ref())), limit)
    }

    async fn send(&self, headers: HeaderMap, body: impl Into<Body>) -> TestResponse {
        self.send_with_method(Method::POST, headers, body).await
    }

    async fn send_with_method(
        &self,
        method: Method,
        headers: HeaderMap,
        body: impl Into<Body>,
    ) -> TestResponse {
        *self.wire.0.lock().unwrap() = Some((headers, body.into()));
        self.app.request(method, PATH).await
    }

    fn handled(&self) -> usize {
        self.handled.load(Ordering::Relaxed)
    }
}

#[tokio::test]
async fn authenticated_ping_pongs_without_calling_the_handler() {
    let endpoint = Endpoint::configured(PING.len());
    let response = endpoint.send(signed_headers(now(), PING), PING).await;
    response.assert_ok();
    assert_eq!(response.header("content-type"), Some("application/json"));
    assert_eq!(response.header("cache-control"), Some("no-store"));
    assert_eq!(response.text().as_bytes(), PING);
    assert_eq!(endpoint.handled(), 0);
}

#[tokio::test]
async fn authenticated_application_command_reaches_handler_with_exact_bytes() {
    let body = b"\n { \"data\":{\"name\":\"a\\u0062\"}, \"type\" : 2 } \r\n";
    let endpoint = Endpoint::configured(body.len());
    let response = endpoint.send(signed_headers(now(), body), body.as_slice()).await;
    response.assert_ok();
    assert_eq!(response.text().as_bytes(), body);
    assert_eq!(endpoint.handled(), 1);
}

#[tokio::test]
async fn missing_duplicate_conflicting_and_malformed_headers_fail_closed() {
    let endpoint = Endpoint::configured(1024);
    let signed = signed_headers(now(), PING);
    for name in [SIGNATURE, TIMESTAMP] {
        let mut headers = signed.clone();
        headers.remove(name);
        endpoint
            .send(headers, PING)
            .await
            .assert_status(StatusCode::UNAUTHORIZED);

        let mut headers = signed.clone();
        headers.append(name, signed[name].clone());
        endpoint
            .send(headers, PING)
            .await
            .assert_status(StatusCode::UNAUTHORIZED);

        let mut headers = signed.clone();
        headers.append(name, HeaderValue::from_static("1"));
        endpoint
            .send(headers, PING)
            .await
            .assert_status(StatusCode::UNAUTHORIZED);

        for value in [
            HeaderValue::from_static("1,1"),
            HeaderValue::from_bytes(b"\xff").unwrap(),
        ] {
            let mut headers = signed.clone();
            headers.insert(name, value);
            endpoint
                .send(headers, PING)
                .await
                .assert_status(StatusCode::UNAUTHORIZED);
        }
    }
    for value in ["a".repeat(127), "g".repeat(128)] {
        let mut headers = signed.clone();
        headers.insert(SIGNATURE, HeaderValue::from_str(&value).unwrap());
        endpoint
            .send(headers, PING)
            .await
            .assert_status(StatusCode::UNAUTHORIZED);
    }
    assert_eq!(endpoint.handled(), 0);
}

#[tokio::test]
async fn tampering_stale_and_future_requests_never_pong_or_reach_handler() {
    let endpoint = Endpoint::configured(1024);
    let now = now();
    let signed = signed_headers(now, PING);
    let response = endpoint.send(signed.clone(), br#"{ "type":1}"#.as_slice()).await;
    response.assert_status(StatusCode::UNAUTHORIZED);
    assert_eq!(response.header("cache-control"), Some("no-store"));
    endpoint
        .send(signed.clone(), b"broken".as_slice())
        .await
        .assert_status(StatusCode::UNAUTHORIZED);

    let mut tampered_timestamp = signed;
    tampered_timestamp.insert(TIMESTAMP, HeaderValue::from_str(&(now - 1).to_string()).unwrap());
    endpoint
        .send(tampered_timestamp, PING)
        .await
        .assert_status(StatusCode::UNAUTHORIZED);

    for timestamp in [now - 600, now + 600] {
        endpoint
            .send(signed_headers(timestamp, PING), PING)
            .await
            .assert_status(StatusCode::UNAUTHORIZED);
    }
    assert_eq!(endpoint.handled(), 0);
}

#[tokio::test]
async fn wrong_or_unconfigured_public_keys_fail_closed() {
    let other_key = Ed25519KeyPair::from_seed_unchecked(&[8; 32]).unwrap();
    let other_key = hex(other_key.public_key().as_ref());
    for public_key in [Some(other_key.as_str()), Some("invalid"), None] {
        let endpoint = Endpoint::new(public_key, 1024);
        endpoint
            .send(signed_headers(now(), PING), PING)
            .await
            .assert_status(StatusCode::UNAUTHORIZED);
        assert_eq!(endpoint.handled(), 0);
    }
}

#[tokio::test]
async fn authenticated_malformed_or_ambiguous_json_does_not_reach_handler() {
    let endpoint = Endpoint::configured(1024);
    for body in [br#"{"type":1"#.as_slice(), br#"{"type":1,"ty\u0070e":2}"#, b"[]"] {
        endpoint
            .send(signed_headers(now(), body), body)
            .await
            .assert_status(StatusCode::BAD_REQUEST);
    }
    assert_eq!(endpoint.handled(), 0);
}

#[tokio::test]
async fn size_hint_and_streaming_limits_reject_oversized_bodies() {
    let endpoint = Endpoint::configured(PING.len() - 1);
    let signed = signed_headers(now(), PING);
    endpoint
        .send(signed.clone(), PING)
        .await
        .assert_status(StatusCode::PAYLOAD_TOO_LARGE);

    let frames = [
        Ok::<_, std::io::Error>(Bytes::from_static(&PING[..5])),
        Ok(Bytes::from_static(&PING[5..])),
    ];
    let stream = futures_util::stream::iter(frames);
    endpoint
        .send(signed, Body::from_stream(stream))
        .await
        .assert_status(StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(endpoint.handled(), 0);
}

#[tokio::test]
async fn signed_non_post_is_rejected_without_polling_the_body() {
    let endpoint = Endpoint::configured(1024);
    let body_polls = Arc::new(AtomicUsize::new(0));
    let polls = body_polls.clone();
    let stream = futures_util::stream::once(async move {
        polls.fetch_add(1, Ordering::Relaxed);
        Ok::<_, std::io::Error>(Bytes::from_static(PING))
    });
    let response = endpoint
        .send_with_method(
            Method::PUT,
            signed_headers(now(), PING),
            Body::from_stream(stream),
        )
        .await;
    response.assert_status(StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(response.header("allow"), Some("POST"));
    assert_eq!(response.header("cache-control"), Some("no-store"));
    assert_eq!(body_polls.load(Ordering::Relaxed), 0);
    assert_eq!(endpoint.handled(), 0);
}

#[tokio::test]
async fn body_stream_error_after_a_valid_frame_is_unauthorized() {
    let endpoint = Endpoint::configured(1024);
    let frames = [
        Ok(Bytes::from_static(PING)),
        Err(std::io::Error::other("body stream interrupted")),
    ];
    let response = endpoint
        .send(
            signed_headers(now(), PING),
            Body::from_stream(futures_util::stream::iter(frames)),
        )
        .await;
    response.assert_status(StatusCode::UNAUTHORIZED);
    assert_eq!(response.header("cache-control"), Some("no-store"));
    assert_eq!(endpoint.handled(), 0);
}

#[tokio::test]
async fn excessive_nesting_in_authenticated_json_is_rejected() {
    let endpoint = Endpoint::configured(1024);
    let body = format!(r#"{{"type":1,"data":{}0{}}}"#, "[".repeat(256), "]".repeat(256));
    let response = endpoint.send(signed_headers(now(), body.as_bytes()), body).await;
    response.assert_status(StatusCode::BAD_REQUEST);
    assert_eq!(response.header("cache-control"), Some("no-store"));
    assert_eq!(endpoint.handled(), 0);
}

#[tokio::test]
async fn removing_global_method_spoofing_applies_the_interaction_limit_to_forms() {
    let endpoint = Endpoint::configured(16);
    let body = "_method=PUT&data=oversized";
    let headers = signed_headers(now(), body.as_bytes());
    // Send the form on the outer request so global middleware sees the real content type and body.
    // With method spoofing installed, it would read the form and change the method to PUT.
    let response = endpoint
        .app
        .post(PATH)
        .header("content-type", "application/x-www-form-urlencoded")
        .header("content-length", body.len().to_string())
        .header(SIGNATURE, headers[SIGNATURE].to_str().unwrap())
        .header(TIMESTAMP, headers[TIMESTAMP].to_str().unwrap())
        .body(body)
        .await;
    response.assert_status(StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(response.header("cache-control"), Some("no-store"));
    assert_eq!(endpoint.handled(), 0);
}
