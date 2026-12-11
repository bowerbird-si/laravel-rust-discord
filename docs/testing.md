# Testing

Intercept Discord notifications, DM channel lookups, and `discord:setup` gateway handshakes in tests with `testing::fake()` without a bot token or network calls.

## Install the fake

Call `testing::fake().await?` inside an application running with `APP_ENV=testing`:

```rust
use laravel::Application;
use laravel::config::Env;
use laravel_rust_discord::{Discord, DiscordMessage, DiscordServiceProvider, Snowflake, testing};

async fn example_test() -> laravel::Result<()> {
    let app = Application::configure()
        .replace_env(Env::default())
        .with_envs([("APP_ENV", "testing")])
        .with_providers(|providers| {
            providers.add(DiscordServiceProvider::new());
        })
        .create();

    app.scope(async || {
        let fake = testing::fake().await?;
        let channel = Snowflake::parse("123456789012345678")?;
        let discord = (*laravel::resolve::<Discord>().await?).clone();

        discord
            .send(&channel, DiscordMessage::create("Test alert"))
            .await?;

        fake.assert_sent_times(1);
        fake.assert_sent_to(&channel, |msg| msg.payload["content"] == "Test alert");
        testing::restore().await?;
        Ok(())
    })
    .await
}
```

`testing::fake()` refuses to install outside `APP_ENV=testing`, so production and staging environments cannot silently drop notifications.

## Script failures and DM mappings

`DiscordFake` lets you map user IDs to deterministic DM channel snowflakes and queue scripted failures (`Failure::http`, `Failure::rate_limited`, `Failure::api`, `Failure::communication`, `Failure::gateway`, `Failure::MissingToken`):

```rust
use std::time::Duration;

use laravel_rust_discord::{Snowflake, testing};

fn configure_fake(fake: &testing::DiscordFake) -> Result<(), laravel_rust_discord::Error> {
    let user_id = Snowflake::parse("987654321098765432")?;
    let dm_id = Snowflake::parse("111222333444555666")?;

    fake.map_private_channel(user_id, dm_id);
    fake.fail_next(testing::Failure::rate_limited(Duration::from_secs(5)));
    fake.fail_gateway_next(testing::Failure::gateway("unexpected gateway opcode 4004"));
    Ok(())
}
```

## Testing `discord:setup`

Test the console command using Laravel for Rust's `MakesConsoleRequests` helper with scripted prompt answers (`expects_confirmation`, `expects_question`). See [`crates/laravel-rust-discord/tests/adapter.rs`](../crates/laravel-rust-discord/tests/adapter.rs) for full examples testing both `testing::fake()` and loopback HTTP/WebSocket mock servers.

## What `testing::fake()` intercepts

- `DiscordChannel` deliveries (`notification::to(...).send(...)`)
- `Discord::send` and `Discord::send_raw`
- `Discord::get_private_channel`
- `Discord::get_gateway`, `Discord::get_gateway_or_default`, `Discord::identify_gateway_with`, and `discord:setup`

Direct calls on `Discord::client()` bypass the fake and use the configured HTTP transport.
