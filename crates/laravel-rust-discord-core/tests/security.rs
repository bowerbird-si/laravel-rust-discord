#![allow(clippy::unwrap_used, clippy::expect_used)]

//! Security and fail-closed validation tests for `laravel-rust-discord-core`.

use laravel_rust_discord_core::{
    BotToken, Client, DiscordMessage, Endpoint, Error, GatewayEndpoint, HttpMethod, HttpRequest,
    HttpResponse, MAX_GATEWAY_FRAME_BYTES, MAX_RESPONSE_BYTES, REDACTED, Snowflake, Transport,
    TransportError, WITHHELD_DESCRIPTION, build_oauth_authorize_url, decode_http_error, decode_response,
    parse_gateway_hello, parse_gateway_ready, redact_token, sanitize_gateway_error, sanitize_peer_message,
    sanitize_transport_message,
};

struct RejectAllTransport;

impl Transport for RejectAllTransport {
    async fn send(&self, _request: HttpRequest) -> Result<HttpResponse, TransportError> {
        panic!("transport must not be called when validation fails")
    }
}

#[test]
fn bot_token_redacts_in_debug_and_rejects_injection() {
    let raw = "MTIzNDU2Nzg5MDEyMzQ1Njc4.GhIjKl.MnOpQrStUvWxYz0123456789";
    let token = BotToken::new(raw).unwrap();
    let dbg = format!("{token:?}");
    assert_eq!(dbg, "BotToken([redacted])");
    assert!(!dbg.contains(raw));
    assert!(!dbg.contains("MTIzNDU2"));
    assert_eq!(token, BotToken::new(raw).unwrap());
    assert_ne!(token, BotToken::new("DIFFERENT-TOKEN").unwrap());

    for bad in [
        "",
        "   ",
        "bad\r\nX-Injected: yes",
        "bad\ntoken",
        "bad token",
        "bad/path",
        "bad..token",
        "bad\"quote",
        "non-ascii-\u{00e9}",
        &"a".repeat(257),
    ] {
        let err = BotToken::new(bad).unwrap_err();
        let text = err.to_string();
        if !bad.trim().is_empty() {
            assert!(!text.contains(bad), "token validation error leaked input");
        }
    }
}

#[test]
fn http_request_debug_exposes_only_origin_and_omits_private_paths_headers_and_body() {
    let secret = "MTIzNDU2Nzg5MDEyMzQ1Njc4.GhIjKl.MnOpQrStUvWxYz0123456789";
    let req = HttpRequest {
        method: HttpMethod::Post,
        url: "https://proxy.example:8443/private-routing-key/api/channels/123456789012345678/messages"
            .to_owned(),
        headers: vec![
            ("Authorization".to_owned(), format!("Bot {secret}")),
            ("Content-Type".to_owned(), "application/json".to_owned()),
        ],
        body: br#"{"content":"private payload"}"#.to_vec(),
    };
    let dbg = format!("{req:?}");
    assert!(dbg.contains("https://proxy.example:8443"));
    assert!(
        !dbg.contains("private-routing-key"),
        "HttpRequest Debug leaked custom base path"
    );
    assert!(!dbg.contains(secret), "HttpRequest Debug leaked token");
    assert!(!dbg.contains("private payload"), "HttpRequest Debug leaked body");
    assert!(dbg.contains("Authorization"));
}

#[test]
fn snowflake_rejects_path_traversal_and_invalid_values() {
    assert_eq!(
        Snowflake::parse("123456789012345678").unwrap().as_str(),
        "123456789012345678"
    );
    assert_eq!(Snowflake::parse("0123456789").unwrap().as_str(), "0123456789");
    assert_eq!(
        Snowflake::parse("18446744073709551615").unwrap().as_u64(),
        u64::MAX
    );

    for bad in [
        "",
        "0",
        "0000",
        "../users/@me",
        "123/../../messages",
        "123?foo=bar",
        "123#frag",
        "123%2F456",
        " 12345 ",
        "12345\n",
        "abc123",
        "18446744073709551616",
        "123456789012345678901",
    ] {
        assert!(
            matches!(Snowflake::parse(bad), Err(Error::InvalidSnowflake(_))),
            "expected InvalidSnowflake for `{bad}`"
        );
        let json = serde_json::to_string(bad).unwrap();
        assert!(
            serde_json::from_str::<Snowflake>(&json).is_err(),
            "serde Deserialize must reject invalid snowflake `{bad}`"
        );
    }

    let valid = Snowflake::parse("987654321098765432").unwrap();
    assert_eq!(
        build_oauth_authorize_url(&valid),
        "https://discord.com/oauth2/authorize?client_id=987654321098765432&scope=bot&permissions=0"
    );
}

#[tokio::test]
async fn client_validates_snowflakes_before_calling_transport() {
    let token = BotToken::new("SYNTHETIC-DISCORD-BOT-TOKEN").unwrap();
    let client = Client::new(RejectAllTransport, Some(token));

    assert!(matches!(
        client.send("../users/@me", &DiscordMessage::create("hi")).await,
        Err(Error::InvalidSnowflake(_))
    ));
    assert!(matches!(
        client.get_private_channel("not-a-snowflake").await,
        Err(Error::InvalidSnowflake(_))
    ));
}

#[test]
fn endpoint_and_gateway_validation_reject_encoded_dot_segments_and_fqdn_root_dot_bypass() {
    assert!(Endpoint::parse("https://discord.com/api").is_ok());
    assert!(Endpoint::parse("http://127.0.0.1:8080/api").is_ok());
    assert!(Endpoint::parse("http://[::1]:8080/api").is_ok());

    for bad in [
        "",
        "http://discord.com/api",
        "http://localhost:8080/api",
        "https://user:pass@discord.com/api",
        "https://discord.com/api?foo=bar",
        "https://discord.com/api#frag",
        "https://discord.com/api/../other",
        "https://example.com/scope/%2e%2e/api",
        "https://example.com/scope/.%2E/api",
        "https://example.com/scope/%2e/api",
        "https://example.com/scope/./api",
        "https://example.com/scope\\..\\api",
        "ftp://discord.com/api",
        "https://discord.com/api\n",
    ] {
        assert!(
            matches!(Endpoint::parse(bad), Err(Error::InvalidEndpoint(_))),
            "expected InvalidEndpoint for `{bad}`"
        );
    }

    for bad_gw in [
        "wss://gateway.discord.gg/%2e%2e/ws",
        "wss://gateway.discord.gg/.%2E/ws",
        "wss://gateway.discord.gg/%2e/ws",
        "ws://localhost:9000",
        "ws://gateway.discord.gg",
    ] {
        assert!(
            matches!(
                GatewayEndpoint::parse(bad_gw),
                Err(Error::InvalidGatewayEndpoint(_))
            ),
            "expected InvalidGatewayEndpoint for `{bad_gw}`"
        );
    }

    let ep = Endpoint::new();
    assert!(ep.matches_request_url("https://discord.com/api/channels/123456789012345678/messages"));
    assert!(ep.matches_request_url("https://discord.com/api/users/@me/channels"));
    assert!(ep.matches_request_url("https://discord.com/api/gateway"));
    assert!(!ep.matches_request_url("https://discord.com/api/%2e%2e/api/gateway"));
    assert!(!ep.matches_request_url("https://discord.com/api/channels/evil/messages"));
    assert!(!ep.matches_request_url("https://discord.com/api/guilds/123"));
    assert!(!ep.matches_request_url("https://evil.example/api/gateway"));
    assert!(!ep.matches_request_url("https://discord.com/api2/gateway"));

    // FQDN trailing DNS root dot on current and legacy Discord domains must still enforce *.discord.gg
    for fqdn in [
        "https://discord.com/api",
        "https://discord.com./api",
        "https://ptb.discord.com./api",
        "https://discordapp.com/api",
        "https://discordapp.com./api",
        "https://canary.discordapp.com./api",
    ] {
        let discord_ep = Endpoint::parse(fqdn).unwrap();
        assert!(
            discord_ep.is_default_discord_host(),
            "{fqdn} must be classified as a Discord host"
        );
        assert!(GatewayEndpoint::parse_discovered("wss://gateway.discord.gg", &discord_ep).is_ok());
        assert!(GatewayEndpoint::parse_discovered("wss://gateway-us-east1.discord.gg", &discord_ep).is_ok());
        assert!(
            GatewayEndpoint::parse_discovered("wss://evil.example", &discord_ep).is_err(),
            "{fqdn} must reject third-party gateway"
        );
        assert!(
            GatewayEndpoint::parse_discovered("ws://127.0.0.1:9000", &discord_ep).is_err(),
            "{fqdn} must reject loopback ws gateway"
        );
    }

    // Loopback API endpoint allows loopback ws:// gateway only
    let local_ep = Endpoint::parse("http://127.0.0.1:8080/api").unwrap();
    assert!(GatewayEndpoint::parse_discovered("ws://127.0.0.1:9000", &local_ep).is_ok());
    assert!(GatewayEndpoint::parse_discovered("ws://localhost:9000", &local_ep).is_err());
    assert!(GatewayEndpoint::parse_discovered("wss://evil.example", &local_ep).is_err());

    // v10_connect_uri preserves custom paths and enforces v=10&encoding=json
    assert_eq!(
        GatewayEndpoint::default().v10_connect_uri(),
        "wss://gateway.discord.gg/?v=10&encoding=json"
    );
    assert_eq!(
        GatewayEndpoint::parse("wss://gateway.example/socket")
            .unwrap()
            .v10_connect_uri(),
        "wss://gateway.example/socket?v=10&encoding=json"
    );
    assert_eq!(
        GatewayEndpoint::parse("wss://gateway.example/socket?cluster=one")
            .unwrap()
            .v10_connect_uri(),
        "wss://gateway.example/socket?cluster=one&v=10&encoding=json"
    );
    assert_eq!(
        GatewayEndpoint::parse("wss://gateway.example/socket?v=9&encoding=etf&cluster=two")
            .unwrap()
            .v10_connect_uri(),
        "wss://gateway.example/socket?cluster=two&v=10&encoding=json"
    );
}

#[test]
fn redaction_size_bounds_and_malformed_codes_fail_closed() {
    let token = "MTIzNDU2Nzg5MDEyMzQ1Njc4.GhIjKl.MnOpQrStUvWxYz0123456789";

    // Allowlisted harmless Discord messages pass; unrecognized or split-fragment messages withhold
    assert_eq!(sanitize_peer_message("Unknown Channel", token), "Unknown Channel");
    assert_eq!(
        sanitize_peer_message("401: Unauthorized", token),
        "401: Unauthorized"
    );
    assert_eq!(
        sanitize_peer_message("You are being rate limited.", token),
        "You are being rate limited."
    );
    assert_eq!(
        sanitize_peer_message(&format!("bad token {token}"), token),
        WITHHELD_DESCRIPTION
    );
    assert_eq!(
        sanitize_peer_message("MT Iz ND U2 Nz g5 MD Ey Mz Q1 Nj c4", token),
        WITHHELD_DESCRIPTION
    );
    assert_eq!(
        sanitize_peer_message("escaped %4D%54%49", token),
        WITHHELD_DESCRIPTION
    );
    assert_eq!(
        sanitize_peer_message("line1\x1b[31mred", token),
        WITHHELD_DESCRIPTION
    );
    assert_eq!(
        sanitize_peer_message("arbitrary unrecognized peer text", token),
        WITHHELD_DESCRIPTION
    );

    // redact_token catches alternative percent-encoded spellings
    assert_eq!(
        redact_token(&format!("Authorization: Bot {token}"), token),
        format!("Authorization: Bot {REDACTED}")
    );
    assert_eq!(
        redact_token(
            "%4D%54%49zNDU2Nzg5MDEyMzQ1Njc4.GhIjKl.MnOpQrStUvWxYz0123456789",
            token
        ),
        REDACTED
    );
    assert_eq!(
        redact_token(
            "%6dtizndu2nzg5mdeymzq1njc4.ghijkl.mnopqrstuvwxyz0123456789",
            token
        ),
        REDACTED
    );
    // Trailing sentence period or surrounding dots must not bypass shape redaction
    assert_eq!(
        redact_token(&format!("Leaked {token}."), "OTHER-DIFFERENT-TOKEN"),
        format!("Leaked {REDACTED}.")
    );
    assert_eq!(
        redact_token(&format!("prefix.{token}.suffix"), "OTHER-DIFFERENT-TOKEN"),
        format!("prefix.{REDACTED}.suffix")
    );
    // sanitize_transport_message withholds arbitrary strings
    assert_eq!(
        sanitize_transport_message(&format!("failed with {token}"), token),
        "transport error (details withheld)"
    );
    assert_eq!(
        sanitize_transport_message("unexpected custom peer detail", token),
        "transport error (details withheld)"
    );
    assert_eq!(
        sanitize_transport_message("request timed out", token),
        "request timed out"
    );

    // 3xx redirect rejection
    let redirect = HttpResponse {
        status: 302,
        headers: vec![("location".to_owned(), "https://evil.example".to_owned())],
        body: Vec::new(),
    };
    assert!(matches!(
        decode_response(&redirect, token),
        Err(Error::Communication(_))
    ));

    // Oversized HTTP response rejected by both decode_response and direct decode_http_error
    let huge = HttpResponse {
        status: 500,
        headers: Vec::new(),
        body: vec![b' '; MAX_RESPONSE_BYTES + 1],
    };
    assert!(matches!(
        decode_response(&huge, token),
        Err(Error::ResponseTooLarge { limit }) if limit == MAX_RESPONSE_BYTES
    ));
    let direct_http = decode_http_error(&huge, token);
    assert!(matches!(
        direct_http,
        Error::Http {
            status: 500,
            message: None,
            api_code: None,
            ..
        }
    ));

    // Oversized gateway frame rejected by direct sanitize_gateway_error, parse_gateway_hello, and parse_gateway_ready
    let huge_gw = format!(
        r#"{{"op":4004,"d":"{}"}}"#,
        "x".repeat(MAX_GATEWAY_FRAME_BYTES + 1)
    );
    assert_eq!(
        sanitize_gateway_error(&huge_gw, token),
        "unexpected gateway response (details withheld)"
    );
    let bot = BotToken::new(token).unwrap();
    assert!(matches!(
        parse_gateway_hello(&huge_gw, &bot),
        Err(Error::Gateway(_))
    ));
    assert!(matches!(
        parse_gateway_ready(&huge_gw, &bot),
        Err(Error::Gateway(_))
    ));

    // Gateway error redacts reflected token and escape codes
    let reflected_gw = format!(r#"{{"op":4004,"d":"echo {token} \u001b[31m"}}"#);
    let gw_err = parse_gateway_ready(&reflected_gw, &bot).unwrap_err();
    let gw_text = gw_err.to_string();
    assert!(!gw_text.contains(token));
    assert!(!gw_text.contains('\x1b'));
    assert!(gw_text.contains("4004"));

    // Hello without valid positive heartbeat_interval must fail
    assert!(matches!(
        parse_gateway_hello(r#"{"op":10}"#, &bot),
        Err(Error::Gateway(_))
    ));
    assert!(matches!(
        parse_gateway_hello(r#"{"op":10,"d":{"heartbeat_interval":0}}"#, &bot),
        Err(Error::Gateway(_))
    ));

    // Exact integral codes within i64 (including 2^53 and i64::MAX) map to Error::Api
    for (raw_code, expected) in [
        ("9007199254740992.0", 9_007_199_254_740_992_i64),
        ("9223372036854775807.0", i64::MAX),
        ("1.0003e4", 10_003_i64),
    ] {
        let resp = HttpResponse {
            status: 200,
            headers: Vec::new(),
            body: format!(r#"{{"code":{raw_code},"message":"Unknown channel"}}"#).into_bytes(),
        };
        assert_eq!(
            decode_response(&resp, token).unwrap_err().api_code(),
            Some(expected),
            "exact integral code `{raw_code}` must map to Error::Api({expected})"
        );
    }

    // Malformed / fractional / underflowing / out-of-range `code` on 2xx responses must fail closed
    for bad_code_body in [
        r#"{"code":1e-400,"message":"underflow"}"#,
        r#"{"code":-1e-400,"message":"neg-underflow"}"#,
        r#"{"code":10003.0000000000001,"message":"tiny-frac"}"#,
        r#"{"code":18446744073709551615,"message":"overflow"}"#,
        r#"{"code":9223372036854775808,"message":"overflow"}"#,
        r#"{"code":9223372036854775808.0,"message":"overflow-float"}"#,
        r#"{"code":1e30,"message":"overflow-exp"}"#,
        r#"{"code":-1,"message":"negative"}"#,
        r#"{"code":1.5,"message":"fractional"}"#,
        r#"{"code":"not-a-number","message":"string"}"#,
        r#"{"code":true,"message":"bool"}"#,
        r#"{"code":{},"message":"obj"}"#,
    ] {
        let resp = HttpResponse {
            status: 200,
            headers: Vec::new(),
            body: bad_code_body.as_bytes().to_vec(),
        };
        assert!(
            matches!(decode_response(&resp, token), Err(Error::InvalidResponse(_))),
            "2xx with malformed code `{bad_code_body}` must return InvalidResponse"
        );
    }
}
