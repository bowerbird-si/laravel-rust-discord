#![allow(clippy::unwrap_used, clippy::expect_used)]

//! Conformance tests comparing `laravel-rust-discord-core` against PHP-generated fixtures
//! from `laravel-notification-channels/discord` 1.8.0.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use laravel_rust_discord_core::{
    BotToken, Client, DiscordMessage, Error, GatewayEndpoint, GatewayExchange, GatewayIdentifyProperties,
    GatewayTransport, HttpMethod, HttpRequest, HttpResponse, Transport, TransportError,
    build_identify_payload,
};
use serde_json::{Value, json};
use zeroize::Zeroizing;

const SYNTHETIC_TOKEN: &str = "SYNTHETIC-DISCORD-BOT-TOKEN";

fn load_fixture(name: &str) -> Vec<Value> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../conformance/fixtures")
        .join(name);
    let raw = std::fs::read_to_string(&path)
        .unwrap_or_else(|err| panic!("failed to read fixture {}: {err}", path.display()));
    let parsed: Value = serde_json::from_str(&raw)
        .unwrap_or_else(|err| panic!("invalid JSON in fixture {}: {err}", path.display()));
    parsed["cases"]
        .as_array()
        .unwrap_or_else(|| panic!("fixture {} missing cases[]", path.display()))
        .clone()
}

fn find_case<'a>(cases: &'a [Value], id: &str) -> &'a Value {
    cases
        .iter()
        .find(|case| case["id"].as_str() == Some(id))
        .unwrap_or_else(|| panic!("missing conformance case `{id}`"))
}

struct MockTransport {
    responses: Mutex<VecDeque<Result<HttpResponse, TransportError>>>,
    requests: Mutex<Vec<HttpRequest>>,
}

impl MockTransport {
    fn new(responses: Vec<Result<HttpResponse, TransportError>>) -> Self {
        Self {
            responses: Mutex::new(responses.into()),
            requests: Mutex::new(Vec::new()),
        }
    }

    fn take_requests(&self) -> Vec<HttpRequest> {
        self.requests.lock().unwrap().clone()
    }
}

#[derive(Clone)]
struct SharedMock(Arc<MockTransport>);

impl Transport for SharedMock {
    async fn send(&self, request: HttpRequest) -> Result<HttpResponse, TransportError> {
        self.0.requests.lock().unwrap().push(request);
        self.0
            .responses
            .lock()
            .unwrap()
            .pop_front()
            .expect("MockTransport ran out of scripted responses")
    }
}

struct MockGatewayTransport {
    result: Result<GatewayExchange, TransportError>,
    sent: Mutex<Vec<(String, String)>>,
}

impl MockGatewayTransport {
    fn handshake(hello: impl Into<String>, response: Option<String>) -> Self {
        Self {
            result: Ok(GatewayExchange {
                hello_frame: hello.into(),
                response_frame: response,
            }),
            sent: Mutex::new(Vec::new()),
        }
    }

    fn close(code: u16) -> Self {
        Self {
            result: Err(TransportError::GatewayClose { code: Some(code) }),
            sent: Mutex::new(Vec::new()),
        }
    }
}

impl GatewayTransport for MockGatewayTransport {
    async fn identify_handshake(
        &self,
        endpoint: &GatewayEndpoint,
        identify_text: Zeroizing<String>,
    ) -> Result<GatewayExchange, TransportError> {
        self.sent
            .lock()
            .unwrap()
            .push((endpoint.as_str().to_owned(), (*identify_text).clone()));
        self.result.clone()
    }
}

fn header_value<'a>(req: &'a HttpRequest, name: &str) -> Option<&'a str> {
    req.headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

fn assert_request_matches_fixture(case_id: &str, req: &HttpRequest, expected: &Value) {
    assert_eq!(
        req.method.as_str(),
        expected["method"].as_str().unwrap(),
        "case `{case_id}`: HTTP method mismatch"
    );
    assert_eq!(
        req.url,
        expected["url"].as_str().unwrap(),
        "case `{case_id}`: URL mismatch"
    );

    let expected_headers = expected["headers"].as_object().unwrap();
    if let Some(auth) = expected_headers.get("authorization").and_then(Value::as_str) {
        assert_eq!(
            header_value(req, "authorization"),
            Some(auth),
            "case `{case_id}`: Authorization header mismatch"
        );
    } else {
        assert_eq!(
            header_value(req, "authorization"),
            None,
            "case `{case_id}`: unexpected Authorization header"
        );
    }

    if let Some(ct) = expected_headers.get("content-type").and_then(Value::as_str) {
        assert_eq!(
            header_value(req, "content-type"),
            Some(ct),
            "case `{case_id}`: Content-Type header mismatch"
        );
    }

    if expected["json"].is_null() {
        assert!(
            req.body.is_empty(),
            "case `{case_id}`: expected empty request body"
        );
    } else {
        let actual_json: Value = serde_json::from_slice(&req.body)
            .unwrap_or_else(|err| panic!("case `{case_id}`: request body not JSON: {err}"));
        assert_eq!(
            actual_json, expected["json"],
            "case `{case_id}`: JSON request payload mismatch"
        );
    }
}

#[test]
fn messages_match_php() {
    let cases = load_fixture("message.json");
    let sample_embed = json!({
        "title": "Object Title",
        "url": "https://discord.com"
    });
    let sample_components = vec![json!({
        "type": 1,
        "components": [
            {
                "type": 2,
                "label": "Test",
                "style": 1,
                "custom_id": "primary"
            }
        ]
    })];
    let rich_embed = json!({
        "title": "Deployment Complete",
        "description": "Release `v1.0.0` is live.",
        "url": "https://example.com/releases/v1.0.0",
        "color": 5_814_783,
        "fields": [
            {"name": "Environment", "value": "staging", "inline": true},
            {"name": "Commit", "value": "abc1234", "inline": true}
        ]
    });

    let built: Vec<(&str, DiscordMessage)> = vec![
        ("message:create:default", DiscordMessage::new()),
        (
            "message:create:args",
            DiscordMessage::create("Hello, Discord!")
                .embed(sample_embed.clone())
                .components(sample_components.clone()),
        ),
        (
            "message:body:plain",
            DiscordMessage::new().body("Hello, Discord!"),
        ),
        (
            "message:body:markdown-and-unicode",
            DiscordMessage::create("").body("Deployed **v1.0** — 日本語 🚀\nLine 2"),
        ),
        (
            "message:body:overwrite",
            DiscordMessage::create("first").body("second"),
        ),
        (
            "message:embed:single",
            DiscordMessage::create("Alert").embed(rich_embed),
        ),
        (
            "message:embed:only-empty-body",
            DiscordMessage::new().embed(json!({"title": "Embed only"})),
        ),
        (
            "message:embed:empty-omitted",
            DiscordMessage::create("Plain").embed(json!({})),
        ),
        (
            "message:embed:overwrite",
            DiscordMessage::create("Updated")
                .embed(json!({"title": "First"}))
                .embed(json!({"title": "Second"})),
        ),
        (
            "message:components:action-row-button",
            DiscordMessage::create("Choose").components(sample_components.clone()),
        ),
        (
            "message:components:empty-omitted",
            DiscordMessage::create("Plain").components(Vec::<Value>::new()),
        ),
        (
            "message:full:body-embed-components",
            DiscordMessage::new()
                .body("Hello, Discord!")
                .embed(sample_embed)
                .components(sample_components),
        ),
    ];

    assert_eq!(
        built.len(),
        cases.len(),
        "every message.json case must be exercised"
    );

    for (case_id, message) in built {
        let fixture = find_case(&cases, case_id);
        let expected_body = fixture["out"]["body"].as_str().unwrap();
        assert_eq!(
            message.body_text(),
            expected_body,
            "case `{case_id}`: body mismatch"
        );
        assert_eq!(
            message.to_payload(),
            fixture["out"]["payload"],
            "case `{case_id}`: wire payload mismatch"
        );
    }
}

#[tokio::test]
async fn client_send_and_private_channel_match_php() {
    let cases = load_fixture("client.json");
    let token = BotToken::new(SYNTHETIC_TOKEN).unwrap();

    for (case_id, channel_id, msg) in [
        (
            "client:send:basic",
            "123456789012345678",
            DiscordMessage::create("Hello, Discord!"),
        ),
        (
            "client:send:leading-zero-channel",
            "0123456789",
            DiscordMessage::create("Hello"),
        ),
        (
            "client:send:embed-and-components",
            "123456789012345678",
            DiscordMessage::create("Hello, Discord!")
                .embed(json!({"title": "Object Title", "url": "https://discord.com"}))
                .components(vec![json!({
                    "type": 1,
                    "components": [{
                        "type": 2,
                        "label": "Test",
                        "style": 1,
                        "custom_id": "primary"
                    }]
                })]),
        ),
    ] {
        let fixture = find_case(&cases, case_id);
        let mock = Arc::new(MockTransport::new(vec![Ok(HttpResponse {
            status: 200,
            headers: vec![("content-type".to_owned(), "application/json".to_owned())],
            body: serde_json::to_vec(&fixture["outcome"]["result"]).unwrap(),
        })]));
        let client = Client::new(SharedMock(mock.clone()), Some(token.clone()));
        let res = client
            .send(channel_id, &msg)
            .await
            .unwrap_or_else(|err| panic!("case `{case_id}` failed: {err}"));
        assert_eq!(res, fixture["outcome"]["result"], "case `{case_id}` result");
        let reqs = mock.take_requests();
        assert_eq!(reqs.len(), 1, "case `{case_id}` request count");
        assert_request_matches_fixture(case_id, &reqs[0], &fixture["request"]);
    }

    // client:private-channel:create
    {
        let case_id = "client:private-channel:create";
        let fixture = find_case(&cases, case_id);
        let mock = Arc::new(MockTransport::new(vec![Ok(HttpResponse {
            status: 200,
            headers: vec![("content-type".to_owned(), "application/json".to_owned())],
            body: serde_json::to_vec(&json!({
                "id": fixture["outcome"]["result"],
                "type": 1
            }))
            .unwrap(),
        })]));
        let client = Client::new(SharedMock(mock.clone()), Some(token));
        let dm_channel = client
            .get_private_channel("987654321098765432")
            .await
            .unwrap_or_else(|err| panic!("case `{case_id}` failed: {err}"));
        assert_eq!(
            dm_channel.as_str(),
            fixture["outcome"]["result"].as_str().unwrap(),
            "case `{case_id}` DM channel ID"
        );
        let reqs = mock.take_requests();
        assert_eq!(reqs.len(), 1, "case `{case_id}` request count");
        assert_request_matches_fixture(case_id, &reqs[0], &fixture["request"]);
    }
}

#[tokio::test]
async fn client_errors_match_php() {
    let cases = load_fixture("client.json");
    let token = BotToken::new(SYNTHETIC_TOKEN).unwrap();

    // HTTP errors
    let http_error_cases: Vec<(&str, HttpResponse, Option<u64>)> = vec![
        (
            "client:error:http-404-with-message",
            HttpResponse {
                status: 404,
                headers: vec![("content-type".to_owned(), "application/json".to_owned())],
                body: br#"{"message":"Unknown Channel","code":10003}"#.to_vec(),
            },
            None,
        ),
        (
            "client:error:http-401-unauthorized",
            HttpResponse {
                status: 401,
                headers: vec![("content-type".to_owned(), "application/json".to_owned())],
                body: br#"{"message":"401: Unauthorized","code":0}"#.to_vec(),
            },
            None,
        ),
        (
            "client:error:http-429-rate-limited",
            HttpResponse {
                status: 429,
                headers: vec![
                    ("content-type".to_owned(), "application/json".to_owned()),
                    ("retry-after".to_owned(), "5".to_owned()),
                ],
                body: br#"{"message":"You are being rate limited.","retry_after":5.0,"global":false}"#
                    .to_vec(),
            },
            Some(5),
        ),
        (
            "client:error:http-500-no-json",
            HttpResponse {
                status: 500,
                headers: vec![("content-type".to_owned(), "text/plain".to_owned())],
                body: b"Internal Server Error".to_vec(),
            },
            None,
        ),
        (
            "client:error:http-400-empty-message",
            HttpResponse {
                status: 400,
                headers: vec![("content-type".to_owned(), "application/json".to_owned())],
                body: br#"{"message":""}"#.to_vec(),
            },
            None,
        ),
    ];

    for (case_id, response, expected_retry_after) in http_error_cases {
        let fixture = find_case(&cases, case_id);
        let mock = Arc::new(MockTransport::new(vec![Ok(response)]));
        let client = Client::new(SharedMock(mock.clone()), Some(token.clone()));
        let err = client
            .send("123456789012345678", &DiscordMessage::create("a message"))
            .await
            .unwrap_err();
        let expected_status = fixture["outcome"]["code"].as_u64().unwrap() as u16;
        let expected_msg = fixture["outcome"]["message"].as_str().unwrap();
        assert_eq!(
            err.status_code(),
            Some(expected_status),
            "case `{case_id}` status"
        );
        assert_eq!(err.to_string(), expected_msg, "case `{case_id}` message");
        if let Some(secs) = expected_retry_after {
            assert_eq!(
                err.retry_after(),
                Some(std::time::Duration::from_secs(secs)),
                "case `{case_id}` retry_after"
            );
        }
        let reqs = mock.take_requests();
        assert_request_matches_fixture(case_id, &reqs[0], &fixture["request"]);
    }

    // API errors (2xx with positive integer, numeric string, or integral float code)
    for (case_id, raw_body) in [
        (
            "client:error:api-code-positive",
            br#"{"code":10003,"message":"Unknown channel"}"#.as_slice(),
        ),
        (
            "client:error:api-code-string",
            br#"{"code":"10003","message":"Unknown channel"}"#.as_slice(),
        ),
        (
            "client:error:api-code-float",
            br#"{"code":10003.0,"message":"Unknown channel"}"#.as_slice(),
        ),
    ] {
        let fixture = find_case(&cases, case_id);
        let mock = Arc::new(MockTransport::new(vec![Ok(HttpResponse {
            status: 200,
            headers: vec![("content-type".to_owned(), "application/json".to_owned())],
            body: raw_body.to_vec(),
        })]));
        let client = Client::new(SharedMock(mock.clone()), Some(token.clone()));
        let err = client
            .send("123456789012345678", &DiscordMessage::create("a message"))
            .await
            .unwrap_err();
        assert_eq!(
            err.api_code(),
            Some(fixture["outcome"]["code"].as_i64().unwrap()),
            "case `{case_id}` api_code"
        );
        assert_eq!(
            err.to_string(),
            fixture["outcome"]["message"].as_str().unwrap(),
            "case `{case_id}` message"
        );
        let reqs = mock.take_requests();
        assert_request_matches_fixture(case_id, &reqs[0], &fixture["request"]);
    }

    // API code == 0 is OK
    {
        let case_id = "client:error:api-code-zero-ok";
        let fixture = find_case(&cases, case_id);
        let mock = Arc::new(MockTransport::new(vec![Ok(HttpResponse {
            status: 200,
            headers: vec![("content-type".to_owned(), "application/json".to_owned())],
            body: br#"{"id":"100000000000000001","code":0}"#.to_vec(),
        })]));
        let client = Client::new(SharedMock(mock), Some(token.clone()));
        let res = client
            .send("123456789012345678", &DiscordMessage::create("a message"))
            .await
            .unwrap_or_else(|err| panic!("case `{case_id}` failed: {err}"));
        assert_eq!(res, fixture["outcome"]["result"], "case `{case_id}` result");
    }

    // Communication errors
    for (case_id, transport_err, expected_display) in [
        (
            "client:error:communication-connect",
            TransportError::Connect("Connection refused".to_owned()),
            "Communication with Discord failed: Connection refused",
        ),
        (
            "client:error:communication-unexpected",
            TransportError::Connect("Unexpected transport failure".to_owned()),
            "Communication with Discord failed: Unexpected transport failure",
        ),
    ] {
        let fixture = find_case(&cases, case_id);
        let mock = Arc::new(MockTransport::new(vec![Err(transport_err)]));
        let client = Client::new(SharedMock(mock.clone()), Some(token.clone()));
        let err = client
            .send("123456789012345678", &DiscordMessage::create("a message"))
            .await
            .unwrap_err();
        assert!(
            matches!(err, Error::Communication(_)),
            "case `{case_id}` expected Error::Communication, got {err:?}"
        );
        assert_eq!(err.to_string(), expected_display, "case `{case_id}` display");
        let reqs = mock.take_requests();
        assert_request_matches_fixture(case_id, &reqs[0], &fixture["request"]);
    }
}

#[tokio::test]
async fn gateway_discovery_and_identify_v10_handshake() {
    let cases = load_fixture("setup.json");
    let token = BotToken::new(SYNTHETIC_TOKEN).unwrap();

    // 1) setup:gateway:success
    {
        let case_id = "setup:gateway:success";
        let fixture = find_case(&cases, case_id);
        let mock = Arc::new(MockTransport::new(vec![Ok(HttpResponse {
            status: 200,
            headers: vec![("content-type".to_owned(), "application/json".to_owned())],
            body: br#"{"url":"wss://test-gateway.discord.gg"}"#.to_vec(),
        })]));
        let client = Client::new(SharedMock(mock.clone()), Some(token.clone()));
        let resolution = client.get_gateway_or_default().await;
        assert!(!resolution.used_fallback, "case `{case_id}` should not fallback");
        assert_eq!(
            resolution.endpoint.as_str(),
            fixture["gateway"].as_str().unwrap(),
            "case `{case_id}` gateway URL"
        );
        let reqs = mock.take_requests();
        assert_eq!(reqs[0].method, HttpMethod::Get);
        assert_request_matches_fixture(case_id, &reqs[0], &fixture["request"]);
    }

    // 2) setup:gateway:fallback-http-error
    {
        let case_id = "setup:gateway:fallback-http-error";
        let fixture = find_case(&cases, case_id);
        let mock = Arc::new(MockTransport::new(vec![Ok(HttpResponse {
            status: 404,
            headers: vec![("content-type".to_owned(), "application/json".to_owned())],
            body: br#"{"message":"Not found"}"#.to_vec(),
        })]));
        let client = Client::new(SharedMock(mock), Some(token.clone()));
        let resolution = client.get_gateway_or_default().await;
        assert!(resolution.used_fallback, "case `{case_id}` must fallback");
        assert_eq!(
            resolution.endpoint.as_str(),
            fixture["gateway"].as_str().unwrap(),
            "case `{case_id}` fallback URL"
        );
    }

    // 3) setup:gateway:fallback-missing-url
    {
        let case_id = "setup:gateway:fallback-missing-url";
        let fixture = find_case(&cases, case_id);
        let mock = Arc::new(MockTransport::new(vec![Ok(HttpResponse {
            status: 200,
            headers: vec![("content-type".to_owned(), "application/json".to_owned())],
            body: b"{}".to_vec(),
        })]));
        let client = Client::new(SharedMock(mock), Some(token.clone()));
        let resolution = client.get_gateway_or_default().await;
        assert!(resolution.used_fallback, "case `{case_id}` must fallback");
        assert_eq!(
            resolution.endpoint.as_str(),
            fixture["gateway"].as_str().unwrap(),
            "case `{case_id}` fallback URL"
        );
    }

    // 4) Gateway v10 Hello -> Identify (intents: 0, os/browser/device) -> READY
    {
        let props = GatewayIdentifyProperties::new("linux", "laravel-rust-discord", "laravel-rust-discord");
        let payload_str = build_identify_payload(&token, &props).unwrap();
        let payload_json: Value = serde_json::from_str(&payload_str).unwrap();
        assert_eq!(
            payload_json,
            json!({
                "op": 2,
                "d": {
                    "token": SYNTHETIC_TOKEN,
                    "intents": 0,
                    "properties": {
                        "os": "linux",
                        "browser": "laravel-rust-discord",
                        "device": "laravel-rust-discord"
                    }
                }
            })
        );

        let mock_http = Arc::new(MockTransport::new(vec![Ok(HttpResponse {
            status: 200,
            headers: vec![("content-type".to_owned(), "application/json".to_owned())],
            body: br#"{"url":"wss://gateway.discord.gg"}"#.to_vec(),
        })]));
        let client = Client::new(SharedMock(mock_http), Some(token.clone()));
        let mock_ws = MockGatewayTransport::handshake(
            r#"{"op":10,"d":{"heartbeat_interval":41250}}"#,
            Some(r#"{"op":0,"t":"READY","s":1,"d":{"v":10}}"#.to_owned()),
        );
        let res = client.identify_gateway(&mock_ws, &props).await.unwrap();
        assert_eq!(res.endpoint.as_str(), "wss://gateway.discord.gg");
        let sent = mock_ws.sent.lock().unwrap();
        assert_eq!(sent.len(), 1);
        let sent_json: Value = serde_json::from_str(&sent[0].1).unwrap();
        assert_eq!(sent_json, payload_json);
    }

    // 5) Hello followed by authentication close (4004) fails
    {
        let props = GatewayIdentifyProperties::default();
        let mock_http = Arc::new(MockTransport::new(vec![Ok(HttpResponse {
            status: 200,
            headers: vec![("content-type".to_owned(), "application/json".to_owned())],
            body: br#"{"url":"wss://gateway.discord.gg"}"#.to_vec(),
        })]));
        let client = Client::new(SharedMock(mock_http), Some(token.clone()));
        let mock_ws = MockGatewayTransport::close(4004);
        let err = client.identify_gateway(&mock_ws, &props).await.unwrap_err();
        assert!(matches!(&err, Error::Gateway(msg) if msg.contains("4004")));
    }

    // 6) Hello followed by Invalid Session (OP 9) fails
    {
        let props = GatewayIdentifyProperties::default();
        let mock_http = Arc::new(MockTransport::new(vec![Ok(HttpResponse {
            status: 200,
            headers: vec![("content-type".to_owned(), "application/json".to_owned())],
            body: br#"{"url":"wss://gateway.discord.gg"}"#.to_vec(),
        })]));
        let client = Client::new(SharedMock(mock_http), Some(token.clone()));
        let mock_ws = MockGatewayTransport::handshake(
            r#"{"op":10,"d":{"heartbeat_interval":41250}}"#,
            Some(r#"{"op":9,"d":false}"#.to_owned()),
        );
        let err = client.identify_gateway(&mock_ws, &props).await.unwrap_err();
        assert!(matches!(&err, Error::Gateway(msg) if msg.contains("op 9")));
    }

    // 7) Hello-only without READY fails (revoked token cannot pass on Hello)
    {
        let props = GatewayIdentifyProperties::default();
        let mock_http = Arc::new(MockTransport::new(vec![Ok(HttpResponse {
            status: 200,
            headers: vec![("content-type".to_owned(), "application/json".to_owned())],
            body: br#"{"url":"wss://gateway.discord.gg"}"#.to_vec(),
        })]));
        let client = Client::new(SharedMock(mock_http), Some(token));
        let mock_ws = MockGatewayTransport::handshake(
            r#"{"op":10,"d":{"heartbeat_interval":41250}}"#,
            Some(r#"{"op":10,"d":{"heartbeat_interval":41250}}"#.to_owned()),
        );
        let err = client.identify_gateway(&mock_ws, &props).await.unwrap_err();
        assert!(matches!(err, Error::Gateway(_)));
    }
}
