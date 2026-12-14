# Configuration

Configure `laravel-rust-discord` through environment variables or `DiscordConfig` in your Laravel for Rust application builder.

## Environment variables

| Variable | Default | Purpose |
| --- | --- | --- |
| `DISCORD_BOT_TOKEN` | none | Bot user token sent in `Authorization: Bot <token>`. Required when `APP_ENV=production`. |
| `DISCORD_TOKEN` | none | Fallback bot token used when `DISCORD_BOT_TOKEN` is unset or blank. |
| `DISCORD_BASE_URI` | `https://discord.com/api` | Discord REST API base URI. Must be `https://`, or `http://` on numeric loopback (`127.0.0.0/8` or `::1`). |
| `DISCORD_GATEWAY_URL` | `wss://gateway.discord.gg` | Fallback WebSocket gateway URI used by `discord:setup` if `GET /gateway` fails. Must be `wss://`, or `ws://` on numeric loopback. |
| `DISCORD_TIMEOUT` | `30` | Total per-request HTTP and gateway timeout in seconds (must be greater than zero). |
| `DISCORD_CONNECT_TIMEOUT` | `10` | TCP and TLS connect timeout in seconds (must be greater than zero). |

For inbound HTTP interactions, set `DISCORD_INTERACTIONS_PUBLIC_KEY` and follow the
[route setup guide](interactions.md). This setting is available with the optional `interactions`
feature.

## Programmatic configuration

Adjust `DiscordConfig` inside `Application::configure().with_config(...)`:

```rust
use std::time::Duration;

use laravel::Application;
use laravel_rust_discord::{DiscordConfig, DiscordServiceProvider};

fn build_app() -> laravel::foundation::ApplicationBuilder {
    Application::configure()
        .with_providers(|providers| {
            providers.add(DiscordServiceProvider::new());
        })
        .with_config(|config, _env| {
            let discord = config.section_mut::<DiscordConfig>();
            discord.timeout = Duration::from_secs(15).into();
            discord.connect_timeout = Duration::from_secs(5).into();
        })
}
```

## Boot validation behavior

`DiscordServiceProvider::boot` validates `DiscordConfig` during startup:

- Invalid `DISCORD_BASE_URI`, invalid `DISCORD_GATEWAY_URL`, malformed `DISCORD_BOT_TOKEN`, or zero timeouts fail boot with a `ConfigError` that never prints secret tokens or raw custom URLs.
- In `APP_ENV=production`, a missing `DISCORD_BOT_TOKEN` fails boot immediately so deployments fail fast before serving traffic.
- Outside production (`local`, `testing`, `staging`), the application boots without a token so local development and test suites using `testing::fake()` do not require real credentials.

## Direct core client configuration

When using `laravel-rust-discord-core` without Laravel for Rust, build `BotToken`, `Endpoint`, `GatewayEndpoint`, and `Client` directly:

```rust
use laravel_rust_discord_core::{BotToken, Endpoint, GatewayEndpoint};

fn build_core_settings() -> Result<(BotToken, Endpoint, GatewayEndpoint), laravel_rust_discord_core::Error> {
    let token = BotToken::new("SYNTHETIC-DISCORD-BOT-TOKEN")?;
    let endpoint = Endpoint::parse("https://discord.com/api")?;
    let gateway = GatewayEndpoint::parse("wss://gateway.discord.gg")?;
    Ok((token, endpoint, gateway))
}
```

## Secret redaction

`DiscordConfig` reads `DISCORD_BOT_TOKEN` and `DISCORD_TOKEN` through a raw string reader so typed environment parse errors never echo the token. `Debug` on `DiscordConfig` prints `"[redacted]"` when a token is present and replaces custom base or gateway URLs with placeholder descriptions.
