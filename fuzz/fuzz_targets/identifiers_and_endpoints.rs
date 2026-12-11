#![no_main]

use laravel_rust_discord_core::{
    BotToken, Endpoint, GatewayEndpoint, Snowflake, build_oauth_authorize_url,
};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let text = String::from_utf8_lossy(data);

    if let Ok(sf) = Snowflake::parse(&text) {
        assert!(!sf.as_str().is_empty());
        assert!(sf.as_str().len() <= 20);
        assert!(sf.as_str().bytes().all(|b| b.is_ascii_digit()));
        assert!(sf.as_u64() > 0);
        let url = build_oauth_authorize_url(&sf);
        assert!(url.starts_with("https://discord.com/oauth2/authorize?client_id="));
    }

    if let Ok(json_str) = serde_json::to_string(text.as_ref()) {
        if let Ok(sf) = serde_json::from_str::<Snowflake>(&json_str) {
            assert!(sf.as_str().bytes().all(|b| b.is_ascii_digit()));
        }
    }

    if let Ok(token) = BotToken::new(text.as_ref()) {
        let dbg = format!("{token:?}");
        assert_eq!(dbg, "BotToken([redacted])");
    }

    if let Ok(endpoint) = Endpoint::parse(&text) {
        let _ = endpoint.matches_request_url(&format!("{}/gateway", endpoint.as_str()));
        let _ = GatewayEndpoint::parse_discovered(&text, &endpoint);
    }

    let _ = GatewayEndpoint::parse(&text);
    let _ = GatewayEndpoint::parse_discovered(&text, &Endpoint::new());
    let _ = Endpoint::new().matches_request_url(&text);
});
