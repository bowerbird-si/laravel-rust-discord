#![allow(clippy::unwrap_used, clippy::expect_used)]

//! End-to-end integration, conformance, security, and console tests for `laravel-rust-discord`
//! on Laravel for Rust 0.3.

use std::path::PathBuf;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Duration;

use axum::{
    Router,
    body::Bytes,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    routing::{get, post},
};
use laravel::Application;
use laravel::config::Env;
use laravel::notification::{self, Notification, Receives, ToChannel};
use laravel::testing::MakesConsoleRequests;
use laravel_rust_discord::{
    Discord, DiscordChannel, DiscordConfig, DiscordMessage, DiscordRoute, DiscordServiceProvider,
    DiscordTarget, DiscordTransport, Endpoint, Error, GatewayEndpoint, HttpMethod, HttpRequest,
    MAX_RESPONSE_BYTES, Snowflake, Transport, TransportError, WITHHELD_DESCRIPTION, testing,
};
use serde_json::{Value, json};
use tokio::net::TcpListener;

const SYNTHETIC_TOKEN: &str = "SYNTHETIC-DISCORD-BOT-TOKEN";

#[derive(Debug, Clone)]
struct RecordedHttpRequest {
    method: String,
    path: String,
    authorization: Option<String>,
    content_type: Option<String>,
    body: Value,
}

#[derive(Clone)]
struct MockServerState {
    requests: Arc<Mutex<Vec<RecordedHttpRequest>>>,
    next_status: Arc<Mutex<StatusCode>>,
    next_body: Arc<Mutex<Vec<u8>>>,
    next_location: Arc<Mutex<Option<String>>>,
    gateway_status: Arc<Mutex<StatusCode>>,
    gateway_body: Arc<Mutex<Vec<u8>>>,
}

impl MockServerState {
    fn new() -> Self {
        Self {
            requests: Arc::new(Mutex::new(Vec::new())),
            next_status: Arc::new(Mutex::new(StatusCode::OK)),
            next_body: Arc::new(Mutex::new(
                br#"{"id":"100000000000000001","channel_id":"123456789012345678","content":"ok"}"#.to_vec(),
            )),
            next_location: Arc::new(Mutex::new(None)),
            gateway_status: Arc::new(Mutex::new(StatusCode::OK)),
            gateway_body: Arc::new(Mutex::new(br#"{"url":"wss://test-gateway.discord.gg"}"#.to_vec())),
        }
    }

    fn set_response(&self, status: StatusCode, body: impl Into<Vec<u8>>) {
        *self.next_status.lock().unwrap() = status;
        *self.next_body.lock().unwrap() = body.into();
        *self.next_location.lock().unwrap() = None;
    }

    fn set_redirect(&self, location: impl Into<String>) {
        *self.next_status.lock().unwrap() = StatusCode::FOUND;
        *self.next_body.lock().unwrap() = Vec::new();
        *self.next_location.lock().unwrap() = Some(location.into());
    }

    fn set_gateway_response(&self, status: StatusCode, body: impl Into<Vec<u8>>) {
        *self.gateway_status.lock().unwrap() = status;
        *self.gateway_body.lock().unwrap() = body.into();
    }

    fn requests(&self) -> Vec<RecordedHttpRequest> {
        self.requests.lock().unwrap().clone()
    }
}

async fn handle_send_message(
    State(state): State<MockServerState>,
    Path(channel_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> impl IntoResponse {
    record_http(
        &state,
        "POST",
        &format!("/api/channels/{channel_id}/messages"),
        &headers,
        &body,
    );
    let status = *state.next_status.lock().unwrap();
    let reply = state.next_body.lock().unwrap().clone();
    if let Some(loc) = state.next_location.lock().unwrap().clone() {
        return (status, [("location", loc)], reply).into_response();
    }
    (status, [("content-type", "application/json")], reply).into_response()
}

async fn handle_dm_channel(
    State(state): State<MockServerState>,
    headers: HeaderMap,
    body: Bytes,
) -> impl IntoResponse {
    record_http(&state, "POST", "/api/users/@me/channels", &headers, &body);
    (
        StatusCode::OK,
        [("content-type", "application/json")],
        br#"{"id":"111222333444555666","type":1}"#.to_vec(),
    )
}

async fn handle_gateway(State(state): State<MockServerState>, headers: HeaderMap) -> impl IntoResponse {
    record_http(&state, "GET", "/api/gateway", &headers, &Bytes::new());
    let status = *state.gateway_status.lock().unwrap();
    let reply = state.gateway_body.lock().unwrap().clone();
    (status, [("content-type", "application/json")], reply)
}

fn record_http(state: &MockServerState, method: &str, path: &str, headers: &HeaderMap, body: &Bytes) {
    let parsed_body = if body.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(body).unwrap_or(Value::Null)
    };
    state.requests.lock().unwrap().push(RecordedHttpRequest {
        method: method.to_owned(),
        path: path.to_owned(),
        authorization: headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .map(ToOwned::to_owned),
        content_type: headers
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .map(ToOwned::to_owned),
        body: parsed_body,
    });
}

async fn spawn_mock_discord_server() -> (String, MockServerState) {
    let state = MockServerState::new();
    let app = Router::new()
        .route("/api/channels/{channel_id}/messages", post(handle_send_message))
        .route("/api/users/@me/channels", post(handle_dm_channel))
        .route("/api/gateway", get(handle_gateway))
        .with_state(state.clone());

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    (format!("http://{addr}/api"), state)
}

fn build_app(env_vars: &[(&str, &str)]) -> Application {
    Application::configure()
        .replace_env(Env::default())
        .with_envs(env_vars.iter().copied())
        .with_providers(|providers| {
            providers.add(DiscordServiceProvider::new());
        })
        .create()
}

fn load_fixture(name: &str) -> Vec<Value> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../conformance/fixtures")
        .join(name);
    let raw = std::fs::read_to_string(&path).unwrap();
    let parsed: Value = serde_json::from_str(&raw).unwrap();
    parsed["cases"].as_array().unwrap().clone()
}

fn find_case<'a>(cases: &'a [Value], id: &str) -> &'a Value {
    cases
        .iter()
        .find(|c| c["id"].as_str() == Some(id))
        .unwrap_or_else(|| panic!("missing fixture case `{id}`"))
}

struct FullNotification {
    message: DiscordMessage,
    built_count: Arc<AtomicUsize>,
}

impl Notification<DiscordTarget> for FullNotification {
    type Channels = DiscordChannel;
}

impl ToChannel<DiscordChannel, DiscordTarget> for FullNotification {
    fn message(&self, _notifiable: &DiscordTarget) -> laravel::Result<impl Into<DiscordMessage>> {
        self.built_count.fetch_add(1, Ordering::SeqCst);
        Ok(self.message.clone())
    }
}

struct OptionalRouteUser {
    raw_channel_id: Option<String>,
}

impl Receives<DiscordChannel> for OptionalRouteUser {
    fn route(&self) -> Option<DiscordRoute> {
        self.raw_channel_id
            .as_deref()
            .and_then(|s| DiscordRoute::channel(s).ok())
    }
}

impl Notification<OptionalRouteUser> for FullNotification {
    type Channels = DiscordChannel;
}

impl ToChannel<DiscordChannel, OptionalRouteUser> for FullNotification {
    fn message(&self, _notifiable: &OptionalRouteUser) -> laravel::Result<impl Into<DiscordMessage>> {
        self.built_count.fetch_add(1, Ordering::SeqCst);
        Ok(self.message.clone())
    }
}

#[tokio::test]
async fn channel_send_and_skip_match_php_fixtures() {
    let channel_cases = load_fixture("channel.json");
    let (base_uri, server) = spawn_mock_discord_server().await;

    let app = build_app(&[
        ("APP_ENV", "testing"),
        ("DISCORD_BOT_TOKEN", SYNTHETIC_TOKEN),
        ("DISCORD_BASE_URI", &base_uri),
    ]);

    app.scope(async || {
        // 1) channel:send:full-message
        let full_case = find_case(&channel_cases, "channel:send:full-message");
        server.set_response(
            StatusCode::OK,
            serde_json::to_vec(&full_case["outcome"]["result"]).unwrap(),
        );
        let built = Arc::new(AtomicUsize::new(0));
        let msg = DiscordMessage::new()
            .body("Hello, Discord!")
            .embed(json!({"title": "Object Title", "url": "https://discord.com"}))
            .components(vec![json!({
                "type": 1,
                "components": [{
                    "type": 2,
                    "label": "Test",
                    "style": 1,
                    "custom_id": "primary"
                }]
            })]);
        let target = DiscordTarget::channel("0123456789").unwrap();
        notification::to(&target)
            .send(FullNotification {
                message: msg,
                built_count: built.clone(),
            })
            .await
            .unwrap();
        assert_eq!(built.load(Ordering::SeqCst), 1);

        let reqs = server.requests();
        assert_eq!(reqs.len(), 1);
        assert_eq!(reqs[0].method, "POST");
        assert_eq!(reqs[0].path, "/api/channels/0123456789/messages");
        assert_eq!(
            reqs[0].authorization.as_deref(),
            Some("Bot SYNTHETIC-DISCORD-BOT-TOKEN")
        );
        assert_eq!(reqs[0].content_type.as_deref(), Some("application/json"));
        assert_eq!(reqs[0].body, full_case["request"]["json"]);

        // 2) channel:send:body-only
        let body_case = find_case(&channel_cases, "channel:send:body-only");
        server.set_response(
            StatusCode::OK,
            serde_json::to_vec(&body_case["outcome"]["result"]).unwrap(),
        );
        let target2 = DiscordTarget::channel("123456789012345678").unwrap();
        notification::to(&target2)
            .send(FullNotification {
                message: DiscordMessage::create("Plain body"),
                built_count: built.clone(),
            })
            .await
            .unwrap();
        let reqs = server.requests();
        assert_eq!(reqs.len(), 2);
        assert_eq!(reqs[1].path, "/api/channels/123456789012345678/messages");
        assert_eq!(reqs[1].body, body_case["request"]["json"]);

        // 3) channel:skip:null-route and channel:skip:empty-string-route
        for (case_id, raw_channel_id) in [
            ("channel:skip:null-route", None),
            ("channel:skip:empty-string-route", Some(String::new())),
        ] {
            let skip_case = find_case(&channel_cases, case_id);
            assert_eq!(skip_case["request_count"].as_u64(), Some(0));
            assert_eq!(skip_case["to_discord_called"].as_bool(), Some(false));
            let skip_built = Arc::new(AtomicUsize::new(0));
            let user = OptionalRouteUser { raw_channel_id };
            notification::to(&user)
                .send(FullNotification {
                    message: DiscordMessage::create("Should not be built"),
                    built_count: skip_built.clone(),
                })
                .await
                .unwrap();
            assert_eq!(
                skip_built.load(Ordering::SeqCst),
                0,
                "case `{case_id}` must not build notification"
            );
            assert_eq!(
                server.requests().len(),
                2,
                "case `{case_id}` must not issue HTTP requests"
            );
        }

        // 4) DirectMessage route automatically opens DM channel then posts
        let dm_target = DiscordTarget::direct_message("987654321098765432").unwrap();
        notification::to(&dm_target)
            .send(FullNotification {
                message: DiscordMessage::create("DM hello"),
                built_count: built.clone(),
            })
            .await
            .unwrap();
        let reqs = server.requests();
        assert_eq!(reqs.len(), 4);
        assert_eq!(reqs[2].path, "/api/users/@me/channels");
        assert_eq!(reqs[2].body, json!({"recipient_id": "987654321098765432"}));
        assert_eq!(reqs[3].path, "/api/channels/111222333444555666/messages");
        assert_eq!(reqs[3].body, json!({"content": "DM hello"}));
    })
    .await;
}

#[tokio::test]
async fn provider_config_validation_and_redacted_debug() {
    // Production without token refuses to boot
    let prod_missing = build_app(&[("APP_ENV", "production")]);
    assert!(prod_missing.boot().await.is_err());

    // Production with valid token boots
    let prod_ok = build_app(&[("APP_ENV", "production"), ("DISCORD_BOT_TOKEN", SYNTHETIC_TOKEN)]);
    prod_ok.boot().await.unwrap();

    // Legacy DISCORD_TOKEN fallback works and Debug never leaks it
    let legacy_app = build_app(&[
        ("APP_ENV", "local"),
        ("DISCORD_TOKEN", SYNTHETIC_TOKEN),
        ("DISCORD_BASE_URI", "https://custom.example/api"),
    ]);
    legacy_app
        .scope(async || {
            let config = laravel::config();
            let cfg = config.section::<DiscordConfig>();
            let cfg_dbg = format!("{cfg:?}");
            assert!(!cfg_dbg.contains(SYNTHETIC_TOKEN));
            assert!(!cfg_dbg.contains("custom.example"));
            assert!(cfg_dbg.contains("[redacted]"));

            let discord = laravel::resolve::<Discord>().await.unwrap();
            assert!(discord.has_token());
            let svc_dbg = format!("{discord:?}");
            assert!(!svc_dbg.contains(SYNTHETIC_TOKEN));
        })
        .await;

    // Invalid base URI rejected at boot without echoing URL
    let bad_uri = build_app(&[
        ("APP_ENV", "testing"),
        ("DISCORD_BASE_URI", "http://evil.example/api"),
    ]);
    let err = bad_uri.boot().await.unwrap_err().to_string();
    assert!(!err.contains("evil.example"));
    assert!(err.contains("DISCORD_BASE_URI"));

    // Invalid timeout rejected at boot
    let bad_timeout = build_app(&[("APP_ENV", "testing"), ("DISCORD_TIMEOUT", "0")]);
    assert!(bad_timeout.boot().await.is_err());
}

#[tokio::test]
async fn transport_rejects_redirects_oversized_bodies_and_redacts_reflected_tokens() {
    let (base_uri, server) = spawn_mock_discord_server().await;
    let secret = "MTIzNDU2Nzg5MDEyMzQ1Njc4.GhIjKl.MnOpQrStUvWxYz0123456789";

    let app = build_app(&[
        ("APP_ENV", "testing"),
        ("DISCORD_BOT_TOKEN", secret),
        ("DISCORD_BASE_URI", &base_uri),
    ]);

    app.scope(async || {
        let discord = laravel::resolve::<Discord>().await.unwrap();

        // 1) 302 redirect is rejected without following
        server.set_redirect("https://evil.example/steal");
        let err = discord
            .send("123456789012345678", DiscordMessage::create("hi"))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("redirect"));

        // 2) Oversized body fails closed at BOTH the Discord service AND direct DiscordTransport::send
        server.set_response(StatusCode::OK, vec![b'a'; MAX_RESPONSE_BYTES + 64]);
        let err = discord
            .send("123456789012345678", DiscordMessage::create("hi"))
            .await
            .unwrap_err();
        assert!(matches!(
            err.downcast_ref::<Error>(),
            Some(Error::ResponseTooLarge { limit }) if *limit == MAX_RESPONSE_BYTES
        ));

        let config = laravel::config();
        let discord_cfg = config.section::<DiscordConfig>();
        let endpoint = Endpoint::parse(&base_uri).unwrap();
        let direct_transport = DiscordTransport::new(discord_cfg, &endpoint).unwrap();
        let direct_err = direct_transport
            .send(HttpRequest {
                method: HttpMethod::Post,
                url: format!("{base_uri}/channels/123456789012345678/messages"),
                headers: vec![("Content-Type".to_owned(), "application/json".to_owned())],
                body: br#"{"content":"hi"}"#.to_vec(),
            })
            .await
            .unwrap_err();
        assert_eq!(
            direct_err,
            TransportError::ResponseTooLarge {
                limit: MAX_RESPONSE_BYTES
            }
        );

        // 3) Peer HTTP error reflecting the bot token is withheld
        server.set_response(
            StatusCode::BAD_REQUEST,
            format!(r#"{{"message":"rejected {secret}"}}"#).into_bytes(),
        );
        let err = discord
            .send("123456789012345678", DiscordMessage::create("hi"))
            .await
            .unwrap_err();
        let text = err.to_string();
        assert!(!text.contains(secret), "error leaked bot token: {text}");
        assert!(text.contains(WITHHELD_DESCRIPTION));

        // 4) Rate limit 429 preserves status and message
        server.set_response(
            StatusCode::TOO_MANY_REQUESTS,
            br#"{"message":"You are being rate limited.","retry_after":3.5}"#.to_vec(),
        );
        let err = discord
            .send("123456789012345678", DiscordMessage::create("hi"))
            .await
            .unwrap_err();
        let core_err = err.downcast_ref::<Error>().unwrap();
        assert_eq!(core_err.status_code(), Some(429));
        assert_eq!(core_err.retry_after(), Some(Duration::from_millis(3500)));
    })
    .await;
}

#[tokio::test]
async fn testing_fake_records_messages_safe_gateway_summary_and_refuses_outside_testing() {
    // Refuses in production
    let prod = build_app(&[("APP_ENV", "production"), ("DISCORD_BOT_TOKEN", SYNTHETIC_TOKEN)]);
    prod.scope(async || {
        assert!(testing::fake().await.is_err());
    })
    .await;

    // Works in APP_ENV=testing without a token or network
    let app = build_app(&[("APP_ENV", "testing")]);
    app.scope(async || {
        let fake = testing::fake().await.unwrap();
        let user_id = Snowflake::parse("987654321098765432").unwrap();
        let dm_id = Snowflake::parse("111222333444555666").unwrap();
        fake.map_private_channel(user_id.clone(), dm_id.clone());

        let target = DiscordTarget::direct_message("987654321098765432").unwrap();
        notification::to(&target)
            .send(FullNotification {
                message: DiscordMessage::create("Queued alert"),
                built_count: Arc::new(AtomicUsize::new(0)),
            })
            .await
            .unwrap();

        assert_eq!(fake.private_channel_requests(), vec![user_id]);
        fake.assert_sent_times(1);
        fake.assert_sent_to(&dm_id, |m| m.payload["content"] == "Queued alert");

        // Scripted failure surfaces cleanly
        fake.fail_next(testing::Failure::api(10003, "Unknown channel"));
        let discord = laravel::resolve::<Discord>().await.unwrap();
        let err = discord
            .send(&dm_id, DiscordMessage::create("Boom"))
            .await
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "Discord responded with an API error: 10003: Unknown channel"
        );

        fake.reset();
        fake.assert_nothing_sent();
        testing::restore().await.unwrap();
    })
    .await;
}

#[tokio::test]
async fn setup_command_covers_missing_token_invite_and_credential_free_fake_flows() {
    let setup_cases = load_fixture("setup.json");

    // 1) setup:missing-token (no token, no fake -> exit 1)
    let missing_case = find_case(&setup_cases, "setup:missing-token");
    assert_eq!(missing_case["exit_code"].as_i64(), Some(-1));
    let app_no_token = build_app(&[("APP_ENV", "testing")]);
    app_no_token
        .command("discord:setup")
        .await
        .assert_exit_code(1)
        .assert_error_output_contains("DISCORD_BOT_TOKEN");

    // 2) setup:invite-decline (driven by PHP fixture prompt questions & client ID)
    let decline_case = find_case(&setup_cases, "setup:invite-decline");
    assert_eq!(decline_case["exit_code"].as_i64(), Some(-1));
    let prompts = decline_case["prompts"].as_array().unwrap();
    let q0 = prompts[0]["question"].as_str().unwrap();
    let q1 = prompts[1]["question"].as_str().unwrap();
    let client_id = prompts[1]["answer"].as_str().unwrap();
    let q2 = prompts[2]["question"].as_str().unwrap();

    let app_decline = build_app(&[("APP_ENV", "testing"), ("DISCORD_BOT_TOKEN", SYNTHETIC_TOKEN)]);
    app_decline
        .command("discord:setup")
        .expects_confirmation(q0, false)
        .expects_question(q1, client_id)
        .expects_confirmation(q2, false)
        .await
        .assert_exit_code(1)
        .assert_error_output_contains(&format!(
            "https://discord.com/oauth2/authorize?client_id={client_id}&scope=bot&permissions=0"
        ));

    // 3) Invalid non-snowflake client ID rejected before building invite URL
    let app_bad_client_id = build_app(&[("APP_ENV", "testing"), ("DISCORD_BOT_TOKEN", SYNTHETIC_TOKEN)]);
    app_bad_client_id
        .command("discord:setup")
        .expects_confirmation(q0, false)
        .expects_question(q1, "evil&permissions=8")
        .await
        .assert_exit_code(1)
        .assert_error_output_contains("Invalid Discord app client ID");

    // 4) Credential-free setup command works when testing::fake() is installed (no DISCORD_BOT_TOKEN!)
    //    AND RecordedGatewayIdentify stores only safe_summary() (never path/query secrets).
    let app_fake = build_app(&[("APP_ENV", "testing")]);
    let fake = app_fake
        .scope(async || {
            let fake = testing::fake().await.unwrap();
            let custom_gw =
                GatewayEndpoint::parse("wss://gateway.example:8443/private-gw-path?secret=key123").unwrap();
            fake.respond_gateway(custom_gw, true);
            fake
        })
        .await;

    app_fake
        .command("discord:setup")
        .expects_confirmation(q0, true)
        .await
        .assert_successful()
        .assert_error_output_contains("defaulting to 'wss://gateway.example:8443'")
        .assert_error_output_contains(
            "Your bot has been identified by Discord and can now send API requests!",
        );

    let recorded = fake.gateway_identifications();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].gateway_url, "wss://gateway.example:8443");
    let rec_dbg = format!("{recorded:?}");
    assert!(!rec_dbg.contains("private-gw-path"));
    assert!(!rec_dbg.contains("key123"));
    assert!(recorded[0].used_fallback);

    // 5) Scripted gateway failure works without configured token when faked
    fake.fail_gateway_next(testing::Failure::gateway(
        "gateway closed connection with code 4004",
    ));
    app_fake
        .command("discord:setup")
        .expects_confirmation(q0, true)
        .await
        .assert_exit_code(1)
        .assert_error_output_contains("4004");
}

#[tokio::test]
async fn gateway_discovery_over_http_matches_php_fixtures() {
    let (base_uri, server) = spawn_mock_discord_server().await;
    let app = build_app(&[
        ("APP_ENV", "testing"),
        ("DISCORD_BOT_TOKEN", SYNTHETIC_TOKEN),
        ("DISCORD_BASE_URI", &base_uri),
    ]);

    app.scope(async || {
        let discord = laravel::resolve::<Discord>().await.unwrap();

        // 1) Valid loopback discovery
        server.set_gateway_response(StatusCode::OK, br#"{"url":"ws://127.0.0.1:9999"}"#.to_vec());
        let res = discord.get_gateway_or_default().await.unwrap();
        assert!(!res.used_fallback);
        assert_eq!(res.endpoint.as_str(), "ws://127.0.0.1:9999");

        // 2) HTTP 404 falls back to default gateway
        server.set_gateway_response(StatusCode::NOT_FOUND, br#"{"message":"Not found"}"#.to_vec());
        let res = discord.get_gateway_or_default().await.unwrap();
        assert!(res.used_fallback);
        assert_eq!(res.endpoint.as_str(), "wss://gateway.discord.gg");

        // 3) Missing `url` field falls back to default gateway
        server.set_gateway_response(StatusCode::OK, b"{}".to_vec());
        let res = discord.get_gateway_or_default().await.unwrap();
        assert!(res.used_fallback);
        assert_eq!(res.endpoint.as_str(), "wss://gateway.discord.gg");

        // Confirm no Authorization header was sent to GET /gateway
        for req in server.requests() {
            assert_eq!(req.method, "GET");
            assert_eq!(req.path, "/api/gateway");
            assert_eq!(req.authorization, None);
        }
    })
    .await;
}

#[cfg(feature = "gateway")]
#[tokio::test]
async fn setup_command_live_v10_gateway_handshake_and_zero_trace_logging() {
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
    use sha1::{Digest, Sha1};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    enum ServerAction {
        Ready,
        HeartbeatThenReady,
        CloseAuthFailed(&'static str),
        InvalidSession,
        UnsolicitedProtocol,
        UnsolicitedExtension,
        DuplicateAccept,
        NonMinimalFrameLength,
    }
    struct TraceCapture {
        lines: Mutex<Vec<String>>,
    }

    impl log::Log for TraceCapture {
        fn enabled(&self, _metadata: &log::Metadata<'_>) -> bool {
            true
        }

        fn log(&self, record: &log::Record<'_>) {
            if let Ok(mut guard) = self.lines.lock() {
                guard.push(format!("{}", record.args()));
            }
        }

        fn flush(&self) {}
    }

    static CAPTURE: TraceCapture = TraceCapture {
        lines: Mutex::new(Vec::new()),
    };
    let _ = log::set_logger(&CAPTURE);
    log::set_max_level(log::LevelFilter::Trace);
    let capture = &CAPTURE;
    capture.lines.lock().unwrap().clear();
    log::trace!("discord-setup-trace-sentinel");
    assert!(
        capture
            .lines
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.contains("discord-setup-trace-sentinel")),
        "trace capture logger must be active"
    );
    async fn write_server_frame(stream: &mut tokio::net::TcpStream, opcode: u8, payload: &[u8]) {
        let mut frame = Vec::new();
        frame.push(0x80 | (opcode & 0x0F));
        if payload.len() <= 125 {
            frame.push(payload.len() as u8);
        } else {
            frame.push(126);
            frame.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        }
        frame.extend_from_slice(payload);
        let _ = stream.write_all(&frame).await;
        let _ = stream.flush().await;
    }

    async fn read_masked_client_text(stream: &mut tokio::net::TcpStream) -> Option<String> {
        let mut header = [0u8; 2];
        stream.read_exact(&mut header).await.ok()?;
        let masked = (header[1] & 0x80) != 0;
        assert!(masked, "client frames must be masked per RFC 6455");
        let len_code = header[1] & 0x7F;
        let len: usize = match len_code {
            0..=125 => usize::from(len_code),
            126 => {
                let mut ext = [0u8; 2];
                stream.read_exact(&mut ext).await.ok()?;
                usize::from(u16::from_be_bytes(ext))
            }
            _ => return None,
        };
        let mut mask = [0u8; 4];
        stream.read_exact(&mut mask).await.ok()?;
        let mut payload = vec![0u8; len];
        stream.read_exact(&mut payload).await.ok()?;
        for (i, b) in payload.iter_mut().enumerate() {
            *b ^= mask[i & 3];
        }
        String::from_utf8(payload).ok()
    }

    async fn spawn_rfc6455_gateway(action: ServerAction) -> (String, Arc<Mutex<Vec<(String, Value)>>>) {
        let received = Arc::new(Mutex::new(Vec::new()));
        let received_clone = received.clone();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        tokio::spawn(async move {
            let Ok((mut stream, _)) = listener.accept().await else {
                return;
            };
            // Read HTTP upgrade request
            let mut req_buf = Vec::new();
            let mut b = [0u8; 1];
            while stream.read(&mut b).await.unwrap_or(0) == 1 {
                req_buf.push(b[0]);
                if req_buf.ends_with(b"\r\n\r\n") {
                    break;
                }
            }
            let req_text = String::from_utf8_lossy(&req_buf).to_string();
            let req_line = req_text.lines().next().unwrap_or("").to_owned();
            let ws_key = req_text
                .lines()
                .find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    k.trim()
                        .eq_ignore_ascii_case("sec-websocket-key")
                        .then(|| v.trim().to_owned())
                })
                .unwrap();

            let mut sha1 = Sha1::new();
            sha1.update(ws_key.as_bytes());
            sha1.update(b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11");
            let accept = BASE64_STANDARD.encode(sha1.finalize());

            let extra_headers = match action {
                ServerAction::UnsolicitedProtocol => "Sec-WebSocket-Protocol: chat\r\n",
                ServerAction::UnsolicitedExtension => "Sec-WebSocket-Extensions: permessage-deflate\r\n",
                ServerAction::DuplicateAccept => "Sec-WebSocket-Accept: INVALID==\r\n",
                _ => "",
            };
            let resp = format!(
                "HTTP/1.1 101 Switching Protocols\r\n\
                 Upgrade: websocket\r\n\
                 Connection: Upgrade\r\n\
                 {extra_headers}\
                 Sec-WebSocket-Accept: {accept}\r\n\r\n"
            );
            let _ = stream.write_all(resp.as_bytes()).await;

            if matches!(
                action,
                ServerAction::UnsolicitedProtocol
                    | ServerAction::UnsolicitedExtension
                    | ServerAction::DuplicateAccept
            ) {
                return;
            }

            if matches!(action, ServerAction::NonMinimalFrameLength) {
                // RFC 6455 §5.2 violation: 16-bit extended length encoding for a 5-byte payload.
                let mut bad_frame = vec![0x81, 126, 0, 5];
                bad_frame.extend_from_slice(b"hello");
                let _ = stream.write_all(&bad_frame).await;
                let _ = stream.flush().await;
                return;
            }

            // Step 1: Server sends OP 10 Hello immediately upon connect
            write_server_frame(&mut stream, 0x1, br#"{"op":10,"d":{"heartbeat_interval":41250}}"#).await;

            // Step 2: Server reads client's OP 2 Identify
            if let Some(text) = read_masked_client_text(&mut stream).await
                && let Ok(parsed) = serde_json::from_str::<Value>(&text)
            {
                received_clone.lock().unwrap().push((req_line.clone(), parsed));
            }

            // Step 3: Server sends READY, OP 1 Heartbeat then READY, Close(4004), or OP 9 Invalid Session
            match action {
                ServerAction::Ready => {
                    write_server_frame(&mut stream, 0x1, br#"{"op":0,"t":"READY","s":1,"d":{"v":10}}"#).await;
                }
                ServerAction::HeartbeatThenReady => {
                    write_server_frame(&mut stream, 0x1, br#"{"op":1,"d":null}"#).await;
                    // Require client to answer with OP 1 Heartbeat before sending READY!
                    if let Some(hb_text) = read_masked_client_text(&mut stream).await
                        && let Ok(hb_json) = serde_json::from_str::<Value>(&hb_text)
                    {
                        received_clone.lock().unwrap().push((req_line, hb_json));
                        write_server_frame(&mut stream, 0x1, br#"{"op":11}"#).await;
                        write_server_frame(&mut stream, 0x1, br#"{"op":0,"t":"READY","s":1,"d":{"v":10}}"#)
                            .await;
                    }
                }
                ServerAction::CloseAuthFailed(reason) => {
                    let mut close_payload = 4004u16.to_be_bytes().to_vec();
                    close_payload.extend_from_slice(reason.as_bytes());
                    write_server_frame(&mut stream, 0x8, &close_payload).await;
                }
                ServerAction::InvalidSession => {
                    write_server_frame(&mut stream, 0x1, br#"{"op":9,"d":false}"#).await;
                }
                ServerAction::UnsolicitedProtocol
                | ServerAction::UnsolicitedExtension
                | ServerAction::DuplicateAccept
                | ServerAction::NonMinimalFrameLength => {}
            }
        });

        (format!("ws://{addr}"), received)
    }

    let token = "MTIzNDU2Nzg5MDEyMzQ1Njc4.GhIjKl.MnOpQrStUvWxYz0123456789";

    // 1) Hello -> Identify (v10 + intents: 0) -> READY succeeds
    let (base_uri, http_server) = spawn_mock_discord_server().await;
    let (ws_url, ws_received) = spawn_rfc6455_gateway(ServerAction::Ready).await;
    http_server.set_gateway_response(
        StatusCode::OK,
        serde_json::to_vec(&json!({"url": ws_url})).unwrap(),
    );

    let app = build_app(&[
        ("APP_ENV", "testing"),
        ("DISCORD_BOT_TOKEN", token),
        ("DISCORD_BASE_URI", &base_uri),
    ]);
    app.command("discord:setup")
        .expects_confirmation("Is the bot already added to your server?", true)
        .await
        .assert_successful()
        .assert_error_output_contains(
            "Your bot has been identified by Discord and can now send API requests!",
        );

    let frames = ws_received.lock().unwrap().clone();
    assert_eq!(frames.len(), 1);
    assert!(
        frames[0].0.contains("/?v=10&encoding=json"),
        "expected v10 query in upgrade request: {}",
        frames[0].0
    );
    assert_eq!(frames[0].1["op"], 2);
    assert_eq!(frames[0].1["d"]["token"], token);
    assert_eq!(frames[0].1["d"]["intents"], 0);
    assert_eq!(frames[0].1["d"]["properties"]["browser"], "laravel-rust-discord");
    assert_eq!(frames[0].1["d"]["properties"]["device"], "laravel-rust-discord");

    // Verify trace logs captured ZERO occurrences of raw token OR hex-encoded token
    let token_hex_lower: String = token.bytes().map(|b| format!("{b:02x}")).collect();
    let token_hex_upper: String = token.bytes().map(|b| format!("{b:02X}")).collect();
    let logged = capture.lines.lock().unwrap().join("\n");
    assert!(!logged.contains(token), "trace log leaked raw bot token");
    assert!(
        !logged.contains(&token_hex_lower) && !logged.contains(&token_hex_upper),
        "trace log leaked hex bot token"
    );

    // 2) Hello followed by Close(4004) with reflected token fails AND never leaks token or reason
    let (base_uri2, http_server2) = spawn_mock_discord_server().await;
    http_server2.set_gateway_response(StatusCode::NOT_FOUND, br#"{"message":"Not found"}"#.to_vec());
    let (ws_url2, _) = spawn_rfc6455_gateway(ServerAction::CloseAuthFailed(
        "Authentication failed for MTIzNDU2Nzg5MDEyMzQ1Njc4.GhIjKl.MnOpQrStUvWxYz0123456789",
    ))
    .await;

    let app2 = build_app(&[
        ("APP_ENV", "testing"),
        ("DISCORD_BOT_TOKEN", token),
        ("DISCORD_BASE_URI", &base_uri2),
        ("DISCORD_GATEWAY_URL", &ws_url2),
    ]);
    let res2 = app2
        .command("discord:setup")
        .expects_confirmation("Is the bot already added to your server?", true)
        .await;
    res2.assert_exit_code(1)
        .assert_error_output_contains("Could not get a websocket gateway address, defaulting to")
        .assert_error_output_contains("4004");
    assert!(!res2.error_output().contains(token));
    assert!(!res2.error_output().contains("Authentication failed"));

    // 3) Hello followed by OP 9 Invalid Session fails
    let (base_uri3, http_server3) = spawn_mock_discord_server().await;
    let (ws_url3, _) = spawn_rfc6455_gateway(ServerAction::InvalidSession).await;
    http_server3.set_gateway_response(
        StatusCode::OK,
        serde_json::to_vec(&json!({"url": ws_url3})).unwrap(),
    );

    let app3 = build_app(&[
        ("APP_ENV", "testing"),
        ("DISCORD_BOT_TOKEN", token),
        ("DISCORD_BASE_URI", &base_uri3),
    ]);
    app3.command("discord:setup")
        .expects_confirmation("Is the bot already added to your server?", true)
        .await
        .assert_exit_code(1)
        .assert_error_output_contains("op 9");

    // 4) Gateway requesting OP 1 Heartbeat before READY receives client's OP 1 reply and succeeds
    let (base_uri4, http_server4) = spawn_mock_discord_server().await;
    let (ws_url4, ws_received4) = spawn_rfc6455_gateway(ServerAction::HeartbeatThenReady).await;
    http_server4.set_gateway_response(
        StatusCode::OK,
        serde_json::to_vec(&json!({"url": ws_url4})).unwrap(),
    );
    let app4 = build_app(&[
        ("APP_ENV", "testing"),
        ("DISCORD_BOT_TOKEN", token),
        ("DISCORD_BASE_URI", &base_uri4),
    ]);
    app4.command("discord:setup")
        .expects_confirmation("Is the bot already added to your server?", true)
        .await
        .assert_successful();
    let hb_frames = ws_received4.lock().unwrap().clone();
    assert_eq!(hb_frames.len(), 2);
    assert_eq!(hb_frames[0].1["op"], 2);
    assert_eq!(hb_frames[1].1["op"], 1);

    // 5) RFC 6455 invalid upgrades (unsolicited protocol/extension, duplicate accept) and non-minimal
    //    frame length encodings are rejected without succeeding
    for action in [
        ServerAction::UnsolicitedProtocol,
        ServerAction::UnsolicitedExtension,
        ServerAction::DuplicateAccept,
        ServerAction::NonMinimalFrameLength,
    ] {
        let (base_uri_bad, http_server_bad) = spawn_mock_discord_server().await;
        let (ws_url_bad, ws_received_bad) = spawn_rfc6455_gateway(action).await;
        http_server_bad.set_gateway_response(
            StatusCode::OK,
            serde_json::to_vec(&json!({"url": ws_url_bad})).unwrap(),
        );
        let app_bad = build_app(&[
            ("APP_ENV", "testing"),
            ("DISCORD_BOT_TOKEN", token),
            ("DISCORD_BASE_URI", &base_uri_bad),
        ]);
        app_bad
            .command("discord:setup")
            .expects_confirmation("Is the bot already added to your server?", true)
            .await
            .assert_exit_code(1);
        assert!(
            ws_received_bad.lock().unwrap().is_empty(),
            "invalid RFC 6455 upgrade/frame must fail before sending Identify"
        );
    }
}
