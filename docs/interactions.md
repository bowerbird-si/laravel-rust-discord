# HTTP interactions

Use the `interactions` feature to receive HTTP requests for application commands and message
components. Discord signs each request with the application's Ed25519 key. The middleware
authenticates the request before it reads the JSON or calls your handler.

## Mount an endpoint

Enable the feature in your application:

```toml
[dependencies]
laravel-rust-discord = { version = "0.2", features = ["interactions"] }
```

Set `DISCORD_INTERACTIONS_PUBLIC_KEY` to the 64-character hexadecimal public key under
**General Information** in the [Discord Developer Portal](https://discord.com/developers/applications).

Register a POST route in the Laravel API group so Discord can call it without a browser session.
This snippet loads `DiscordConfig` directly for a receiver that only needs the public key. If you have
already registered `DiscordServiceProvider` for notifications, it loads the section for you.

```rust
use laravel::Application;
use laravel_rust_discord::{DiscordConfig, interactions::InteractionMiddleware};

let _builder = Application::configure()
    .with_config(|config, env| {
        config.set(DiscordConfig::from_env(env));
    })
    .with_routing(|routing, config| {
        let middleware = InteractionMiddleware::new(
            config.section::<DiscordConfig>().interactions_public_key.as_deref(),
        );
        routing.api(move |router| {
            router.post("/discord/interactions", || async { "handled" }).middleware(middleware);
        });
    });
```

Replace the placeholder handler with your command and component dispatch. Set the application's
**Interactions Endpoint URL** in the Developer Portal to the public HTTPS address of the route,
including Laravel's default `/api` prefix if you use it.
See [Discord's endpoint setup guide](https://docs.discord.com/developers/interactions/overview#configuring-an-interactions-endpoint-url).

## Limits and responses

The middleware accepts bodies up to 256 KiB and timestamps within 300 seconds of the server clock.
Use `with_max_body_bytes` and `with_max_clock_skew` to adjust the limits. Keep freshness checking
enabled on public endpoints and use `with_max_clock_skew(None)` for offline verification.

| Request | Result |
| --- | --- |
| Valid signed PING containing top-level integer `"type": 1` | `200 OK`, `Content-Type: application/json`, body `{"type":1}` |
| Other authenticated JSON object | Your handler receives the original bytes |
| Missing, repeated, malformed or invalid signature headers, expired timestamp, or missing or invalid key | `401 Unauthorized` |
| Request body over the byte limit | `413 Payload Too Large` |
| Unreadable body or authenticated JSON with invalid syntax, duplicate keys, or a non-object root | `400 Bad Request` |

Mount verification before anything that consumes or rewrites the body. Keep the system clock
synchronized. Use application-level idempotency for actions that should run once because Discord
can retry requests within the timestamp window.

For standalone Rust code, enable `interactions` on `laravel-rust-discord-core` and use
`InteractionVerifier` to check the original header strings and body bytes.
