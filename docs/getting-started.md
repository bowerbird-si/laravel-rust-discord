# Getting started

Install `laravel-rust-discord`, register `DiscordServiceProvider`, set `DISCORD_BOT_TOKEN`, and send your first Discord channel notification.

## Prerequisites

- Rust matching the workspace MSRV and a Laravel for Rust 0.3 application (or use `laravel-rust-discord-core` standalone without a framework).
- A Discord application with a Bot User token.

## Installation

Add `laravel-rust-discord` to your `Cargo.toml`:

```toml
[dependencies]
laravel-rust-discord = { git = "https://github.com/bowerbird-si/laravel-rust-discord" }
serde_json = "1"
```

If you also want the `discord:setup` console command to connect to Discord's WebSocket gateway for the one-time bot identification handshake, enable the optional `gateway` feature:

```toml
[dependencies]
laravel-rust-discord = { git = "https://github.com/bowerbird-si/laravel-rust-discord", features = ["gateway"] }
```

## Build your first message

`DiscordMessage` builds the JSON payload sent to `POST /channels/{channel_id}/messages`:

```rust
use laravel_rust_discord::DiscordMessage;
use serde_json::json;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let message = DiscordMessage::create("Deployment **v1.0.0** is live!")
        .embed(json!({
            "title": "Release v1.0.0",
            "url": "https://example.com/releases/v1.0.0",
            "color": 5_814_783,
        }))
        .components(vec![json!({
            "type": 1,
            "components": [{
                "type": 2,
                "label": "View Release",
                "style": 5,
                "url": "https://example.com/releases/v1.0.0",
            }]
        })]);

    let json = serde_json::to_string_pretty(&message.to_payload())?;
    println!("{json}");

    Ok(())
}
```

This matches [`crates/laravel-rust-discord/examples/quickstart.rs`](../crates/laravel-rust-discord/examples/quickstart.rs).

## Register the service provider

Register `DiscordServiceProvider` when configuring your `Application` and provide `DISCORD_BOT_TOKEN` in your environment:

```rust
use laravel::Application;
use laravel_rust_discord::DiscordServiceProvider;

fn configure() -> laravel::foundation::ApplicationBuilder {
    Application::configure().with_providers(|providers| {
        providers.add(DiscordServiceProvider::new());
    })
}
```

In `APP_ENV=production`, the provider refuses to boot without a valid `DISCORD_BOT_TOKEN`. Outside production, the application boots without a token and returns `Error::MissingToken` only when a send or setup command runs.

## Send a notification

Implement `Notification` and `ToChannel<DiscordChannel, _>` on your notification, then dispatch through `laravel::notification::to`:

```rust
use laravel::notification::{self, Notification, ToChannel};
use laravel_rust_discord::{DiscordChannel, DiscordMessage, DiscordTarget};

struct DeployFinished {
    version: String,
}

impl Notification<DiscordTarget> for DeployFinished {
    type Channels = DiscordChannel;
}

impl ToChannel<DiscordChannel, DiscordTarget> for DeployFinished {
    fn message(&self, _notifiable: &DiscordTarget) -> laravel::Result<impl Into<DiscordMessage>> {
        Ok(DiscordMessage::create(format!(
            "Deployment **{}** is live!",
            self.version
        )))
    }
}

async fn notify_channel() -> laravel::Result<()> {
    let target = DiscordTarget::channel("123456789012345678")?;
    notification::to(&target)
        .send(DeployFinished {
            version: "v1.0.0".to_owned(),
        })
        .await
}
```

This snippet assumes a booted Laravel for Rust `Application` with `DiscordServiceProvider` registered.

## Next

- Read [Messages](messages.md) for embeds, components, and wire payload rules.
- Read [Configuration](configuration.md) for environment variables and timeouts.
- Read [Setup command](setup-command.md) to invite and identify a new bot with `discord:setup`.
- Read [Testing](testing.md) to intercept Discord sends with `testing::fake()`.
