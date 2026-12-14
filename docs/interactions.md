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

In `laravel-rust-http` 0.3.0, global `SpoofMethods` runs before routing. It can buffer
`application/x-www-form-urlencoded` POST bodies with a known length up to the framework's
default 2 MiB limit. On a dedicated receiver, remove `SpoofMethods` as shown below so the
interaction middleware can enforce its own byte limit as it reads the body. This disables form
method overrides across that application. If you need global form method overrides, enforce the
interaction byte limit for this path at the HTTP server or reverse proxy before Laravel receives
the request.
Apply that limit to streamed requests as well as requests with a `Content-Length` header.

```rust
use laravel::{Application, http::middleware::SpoofMethods};
use laravel_rust_discord::{DiscordConfig, interactions::InteractionMiddleware};

let _builder = Application::configure()
    .with_config(|config, env| {
        config.set(DiscordConfig::from_env(env));
    })
    .with_middleware(|middleware, _| {
        middleware.remove::<SpoofMethods>();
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

The middleware checks incoming requests in order:

1. Non-POST methods are rejected before reading headers or body.
2. Configured public-key availability and the presence of a single ASCII `X-Signature-Ed25519` header and a single ASCII `X-Signature-Timestamp` header are checked before reading the body.
3. The body is buffered up to the byte limit (so a POST with a usable key and both single ASCII headers whose body exceeds the limit returns `413` before signature verification runs).
4. The Ed25519 signature and timestamp freshness window are verified over the original bytes.
5. The authenticated JSON body is classified as a PING or forwarded unchanged.

| Request | Result |
| --- | --- |
| Non-POST request that reaches the middleware | `405 Method Not Allowed`, `Allow: POST` |
| Missing or invalid configured key, or missing, repeated, or non-ASCII `X-Signature-Ed25519` / `X-Signature-Timestamp` header (checked before body size) | `401 Unauthorized` |
| POST body over the byte limit (after the key and single ASCII signature/timestamp header checks pass, before signature verification) | `413 Payload Too Large` |
| Unreadable body stream before authentication, malformed or invalid signature/timestamp value, or timestamp outside the freshness window | `401 Unauthorized` |
| Authenticated JSON with invalid syntax, duplicate keys, a non-object root, or excessive nesting | `400 Bad Request` |
| Valid signed PING containing top-level integer `"type": 1` | `200 OK`, `Content-Type: application/json`, body `{"type":1}` |
| Other authenticated JSON object | Your handler receives the original bytes |

The middleware checks the method before reading the body. Every response it generates carries
`Cache-Control: no-store`. Header parsing and failure responses use fixed diagnostics without
secret-dependent branching. Ed25519 verification uses the public key, signature, timestamp and
raw body, with no private signing key present. The verifier checks the canonical scalar bound
`S < L` independently of dependency features and calls `verify_strict`.

Mount verification before anything that consumes or rewrites the body. Keep the system clock
synchronized. Use application-level idempotency for actions that should run once because Discord
can retry requests within the timestamp window.

For standalone Rust code, enable `interactions` on `laravel-rust-discord-core` and use
`InteractionVerifier` to check the original header strings and body bytes.
