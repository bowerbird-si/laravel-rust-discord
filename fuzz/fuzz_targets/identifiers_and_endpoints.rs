#![no_main]

use laravel_rust_discord_core::{
    BotToken, Endpoint, GatewayEndpoint, Snowflake, build_oauth_authorize_url,
};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let split = data.iter().position(|&b| b == 0).unwrap_or(data.len() / 2);
    let first = String::from_utf8_lossy(&data[..split]);
    let second = if split < data.len() {
        let start = if data[split] == 0 { split + 1 } else { split };
        String::from_utf8_lossy(&data[start..])
    } else {
        first.clone()
    };

    if let Ok(sf) = Snowflake::parse(&first) {
        assert!(!sf.as_str().is_empty());
        assert!(sf.as_str().len() <= 20);
        assert!(sf.as_str().bytes().all(|b| b.is_ascii_digit()));
        assert!(sf.as_u64() > 0);
        let url = build_oauth_authorize_url(&sf);
        assert!(url.starts_with("https://discord.com/oauth2/authorize?client_id="));
    }

    if let Ok(json_str) = serde_json::to_string(first.as_ref()) {
        if let Ok(sf) = serde_json::from_str::<Snowflake>(&json_str) {
            assert!(sf.as_str().bytes().all(|b| b.is_ascii_digit()));
        }
    }

    if let Ok(token) = BotToken::new(first.as_ref()) {
        let dbg = format!("{token:?}");
        assert_eq!(dbg, "BotToken([redacted])");
    }

    if let Ok(endpoint) = Endpoint::parse(&first) {
        let _ = endpoint.matches_request_url(&format!("{}/gateway", endpoint.as_str()));
        let _ = GatewayEndpoint::parse_discovered(&second, &endpoint);
    }

    let _ = GatewayEndpoint::parse(&second);
    let _ = GatewayEndpoint::parse_discovered(&second, &Endpoint::new());
    let _ = Endpoint::new().matches_request_url(&first);
});
