#![no_main]

use laravel_rust_discord_core::{
    BotToken, Endpoint, HttpResponse, decode_gateway_url, decode_http_error, decode_response,
    parse_gateway_hello, parse_gateway_ready, parse_retry_after, redact_token,
    sanitize_gateway_error, sanitize_peer_message, sanitize_transport_message,
};
use libfuzzer_sys::fuzz_target;
use serde_json::Value;

const SYNTHETIC_TOKEN: &str = "MTIzNDU2Nzg5MDEyMzQ1Njc4.GhIjKl.MnOpQrStUvWxYz0123456789";

fuzz_target!(|data: &[u8]| {
    let status = if data.len() >= 2 {
        u16::from_le_bytes([data[0], data[1]]) % 600
    } else {
        500
    };
    let body = if data.len() > 2 { &data[2..] } else { data };
    let text = String::from_utf8_lossy(body);

    let response = HttpResponse {
        status,
        headers: vec![("retry-after".to_owned(), text.chars().take(32).collect())],
        body: body.to_vec(),
    };

    if let Err(err) = decode_response(&response, SYNTHETIC_TOKEN) {
        let rendered = err.to_string();
        assert!(!rendered.contains(SYNTHETIC_TOKEN));
        assert!(!rendered.contains("MTIzNDU2Nzg5MDEyMzQ1Njc4"));
    }

    let http_err = decode_http_error(&response, SYNTHETIC_TOKEN);
    assert!(!http_err.to_string().contains(SYNTHETIC_TOKEN));

    let parsed = serde_json::from_slice::<Value>(body).ok();
    let _ = parse_retry_after(&response.headers, parsed.as_ref());
    if let Some(json) = &parsed {
        let _ = decode_gateway_url(json, &Endpoint::new());
    }

    // Exercise valid and invalid gateway frames directly on the raw input.
    if let Ok(bot) = BotToken::new(SYNTHETIC_TOKEN) {
        if let Err(err) = parse_gateway_hello(&text, &bot) {
            assert!(!err.to_string().contains(SYNTHETIC_TOKEN));
        }
        if let Err(err) = parse_gateway_ready(&text, &bot) {
            assert!(!err.to_string().contains(SYNTHETIC_TOKEN));
        }
        // Also exercise JSON reflection redaction with valid JSON containing the token.
        let reflected_json = format!(r#"{{"op":4004,"d":"{SYNTHETIC_TOKEN}"}}"#);
        if let Err(err) = parse_gateway_ready(&reflected_json, &bot) {
            assert!(!err.to_string().contains(SYNTHETIC_TOKEN));
        }
    }

    let with_token = format!("{text} {SYNTHETIC_TOKEN}");
    let sanitized_peer = sanitize_peer_message(&with_token, SYNTHETIC_TOKEN);
    assert!(!sanitized_peer.contains(SYNTHETIC_TOKEN));

    let sanitized_transport = sanitize_transport_message(&with_token, SYNTHETIC_TOKEN);
    assert!(!sanitized_transport.contains(SYNTHETIC_TOKEN));

    let redacted = redact_token(&with_token, SYNTHETIC_TOKEN);
    assert!(!redacted.contains(SYNTHETIC_TOKEN));

    let gw_sanitized = sanitize_gateway_error(&with_token, SYNTHETIC_TOKEN);
    assert!(!gw_sanitized.contains(SYNTHETIC_TOKEN));
});
