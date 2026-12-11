#![allow(clippy::unwrap_used, clippy::expect_used)]

//! Security and fail-closed validation tests for `laravel-rust-discord-core`.

use laravel_rust_discord_core::{
    BotToken, Client, DiscordMessage, Endpoint, Error, GatewayEndpoint, HttpMethod, HttpRequest,
    HttpResponse, MAX_GATEWAY_FRAME_BYTES, MAX_RESPONSE_BYTES, REDACTED, Snowflake, Transport,
    TransportError, WITHHELD_DESCRIPTION, build_oauth_authorize_url, decode_response, parse_gateway_hello,
    redact_token, sanitize_peer_message, sanitize_transport_message,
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
fn http_request_debug_never_exposes_authorization_or_body() {
    let secret = "MTIzNDU2Nzg5MDEyMzQ1Njc4.GhIjKl.MnOpQrStUvWxYz0123456789";
    let req = HttpRequest {
        method: HttpMethod::Post,
        url: "https://discord.com/api/channels/123456789012345678/messages".to_owned(),
        headers: vec![
            ("Authorization".to_owned(), format!("Bot {secret}")),
            ("Content-Type".to_owned(), "application/json".to_owned()),
        ],
        body: br#"{"content":"private payload"}"#.to_vec(),
    };
    let dbg = format!("{req:?}");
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
        // Deserialization must also reject invalid snowflakes.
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
fn endpoint_and_gateway_validation_fail_closed() {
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
        "ftp://discord.com/api",
        "https://discord.com/api\n",
    ] {
        assert!(
            matches!(Endpoint::parse(bad), Err(Error::InvalidEndpoint(_))),
            "expected InvalidEndpoint for `{bad}`"
        );
    }

    let ep = Endpoint::new();
    assert!(ep.matches_request_url("https://discord.com/api/channels/123456789012345678/messages"));
    assert!(ep.matches_request_url("https://discord.com/api/users/@me/channels"));
    assert!(ep.matches_request_url("https://discord.com/api/gateway"));
    assert!(!ep.matches_request_url("https://discord.com/api/channels/evil/messages"));
    assert!(!ep.matches_request_url("https://discord.com/api/guilds/123"));
    assert!(!ep.matches_request_url("https://evil.example/api/gateway"));
    assert!(!ep.matches_request_url("https://discord.com/api2/gateway"));

    // Discovered gateway must stay on *.discord.gg when API endpoint is discord.com
    assert!(GatewayEndpoint::parse_discovered("wss://gateway.discord.gg", &ep).is_ok());
    assert!(GatewayEndpoint::parse_discovered("wss://gateway-us-east1.discord.gg", &ep).is_ok());
    assert!(GatewayEndpoint::parse_discovered("wss://evil.example", &ep).is_err());
    assert!(GatewayEndpoint::parse_discovered("ws://127.0.0.1:9000", &ep).is_err());

    // Loopback API endpoint allows loopback ws:// gateway for local mock tests
    let local_ep = Endpoint::parse("http://127.0.0.1:8080/api").unwrap();
    assert!(GatewayEndpoint::parse_discovered("ws://127.0.0.1:9000", &local_ep).is_ok());
    assert!(GatewayEndpoint::parse_discovered("ws://localhost:9000", &local_ep).is_err());
    assert!(GatewayEndpoint::parse_discovered("wss://evil.example", &local_ep).is_err());
}

#[test]
fn peer_redaction_redirects_and_size_bounds_fail_closed() {
    let token = "MTIzNDU2Nzg5MDEyMzQ1Njc4.GhIjKl.MnOpQrStUvWxYz0123456789";

    assert_eq!(sanitize_peer_message("Unknown Channel", token), "Unknown Channel");
    assert_eq!(
        sanitize_peer_message(&format!("bad token {token}"), token),
        WITHHELD_DESCRIPTION
    );
    assert_eq!(
        sanitize_peer_message("reflected MTIzNDU2Nzg5MDEyMzQ1Njc4", token),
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
        sanitize_peer_message("see https://evil.example/leak", token),
        WITHHELD_DESCRIPTION
    );
    assert_eq!(
        redact_token(&format!("Authorization: Bot {token}"), token),
        format!("Authorization: Bot {REDACTED}")
    );
    assert_eq!(
        sanitize_transport_message(&format!("failed with {token}"), token),
        "transport error (details withheld)"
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

    // Oversized HTTP response
    let huge = HttpResponse {
        status: 200,
        headers: Vec::new(),
        body: vec![b' '; MAX_RESPONSE_BYTES + 1],
    };
    assert!(matches!(
        decode_response(&huge, token),
        Err(Error::ResponseTooLarge { limit }) if limit == MAX_RESPONSE_BYTES
    ));

    // Non-JSON 200 rejected
    let non_json = HttpResponse {
        status: 200,
        headers: Vec::new(),
        body: b"<html>not json</html>".to_vec(),
    };
    assert!(matches!(
        decode_response(&non_json, token),
        Err(Error::InvalidResponse(_))
    ));

    // Gateway frame sanitization and size cap
    let bot = BotToken::new(token).unwrap();
    let reflected_gw = format!(r#"{{"op":4004,"d":"echo {token} \u001b[31m"}}"#);
    let gw_err = parse_gateway_hello(&reflected_gw, &bot).unwrap_err();
    let gw_text = gw_err.to_string();
    assert!(!gw_text.contains(token));
    assert!(!gw_text.contains('\x1b'));
    assert!(gw_text.contains("4004"));

    let oversized_gw = "x".repeat(MAX_GATEWAY_FRAME_BYTES + 1);
    assert!(matches!(
        parse_gateway_hello(&oversized_gw, &bot),
        Err(Error::Gateway(_))
    ));
}
