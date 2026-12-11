# Cookbook

End-to-end recipes for guild channel alerts, user DM resolution, conditional routing, and handling Discord API errors in Laravel for Rust.

## Recipe 1: Send a guild channel alert with embeds and action buttons

**Goal:** Post a structured release notification with an embed and a link button to a guild text channel.

**Setup:** Register `DiscordServiceProvider` and set `DISCORD_BOT_TOKEN` (see [Getting started](getting-started.md)).

```rust
use laravel::notification::{self, Notification, Receives, ToChannel};
use laravel_rust_discord::{DiscordChannel, DiscordMessage, DiscordRoute, Snowflake};
use serde_json::json;

struct Project {
    discord_channel_id: Option<Snowflake>,
}

impl Receives<DiscordChannel> for Project {
    fn route(&self) -> Option<DiscordRoute> {
        self.discord_channel_id.clone().map(DiscordRoute::Channel)
    }
}

struct ReleasePublished {
    tag: String,
    url: String,
    environment: String,
}

impl Notification<Project> for ReleasePublished {
    type Channels = DiscordChannel;
}

impl ToChannel<DiscordChannel, Project> for ReleasePublished {
    fn message(&self, _project: &Project) -> laravel::Result<impl Into<DiscordMessage>> {
        Ok(DiscordMessage::create(format!("Release **{}** is live.", self.tag))
            .embed(json!({
                "title": format!("Release {}", self.tag),
                "url": self.url,
                "color": 5_814_783,
                "fields": [
                    {"name": "Environment", "value": self.environment, "inline": true},
                ],
            }))
            .components(vec![json!({
                "type": 1,
                "components": [{
                    "type": 2,
                    "label": "View Release",
                    "style": 5,
                    "url": self.url,
                }],
            })]))
    }
}

async fn notify_release(project: &Project) -> laravel::Result<()> {
    notification::to(project)
        .send(ReleasePublished {
            tag: "v1.2.0".to_owned(),
            url: "https://example.com/releases/v1.2.0".to_owned(),
            environment: "production".to_owned(),
        })
        .await
}
```

**How it works and pitfalls:** If `project.discord_channel_id` is `None`, Laravel for Rust skips `DiscordChannel` before calling `ToChannel::message`, matching PHP's `routeNotificationForDiscord()` behavior. Link buttons (`style: 5`) use `"url"` instead of `"custom_id"`.

## Recipe 2: Resolve and store a user's DM channel once

**Goal:** Open a Discord private (DM) channel when a user links their Discord account, store the returned channel snowflake, and reuse it on every later notification.

**Setup:** Store `discord_user_id` and `discord_private_channel_id` on your user record.

```rust
use laravel_rust_discord::{Discord, Snowflake};

async fn link_discord_user(raw_user_id: &str) -> laravel::Result<(Snowflake, Snowflake)> {
    let user_id = Snowflake::parse(raw_user_id)?;
    let discord = (*laravel::resolve::<Discord>().await?).clone();
    let dm_channel_id = discord.get_private_channel(&user_id).await?;
    Ok((user_id, dm_channel_id))
}
```

**How it works and pitfalls:** Discord treats DMs as regular channels. Calling `get_private_channel` calls `POST /users/@me/channels` with `{"recipient_id": "<user_id>"}` and validates the returned `"id"` as a `Snowflake`. Caching that channel ID avoids an extra REST round trip on every notification.

## Recipe 3: Route directly to a user with automatic DM resolution

**Goal:** Send a direct message when you only have the user's Discord user snowflake ID and want the channel to open the DM automatically.

```rust
use laravel::notification;
use laravel_rust_discord::{DiscordTarget, DiscordMessage};

async fn send_direct_message(
    user_id: &str,
    notification: impl laravel::notification::Notification<DiscordTarget>,
) -> laravel::Result<()> {
    let target = DiscordTarget::direct_message(user_id)?;
    notification::to(&target).send(notification).await
}
```

**How it works and pitfalls:** `DiscordRoute::DirectMessage(user_id)` calls `Discord::get_private_channel` and then posts to the returned DM channel. Discord rejects DMs if the bot and user share no mutual server or if the user disabled server DMs; handle `Error::Http { status: 403, .. }` accordingly.

## Recipe 4: Match typed Discord errors and respect `retry_after`

**Goal:** Inspect structured error variants when sending directly through `Discord` so callers can distinguish rate limits from invalid channels or missing permissions.

```rust
use laravel_rust_discord::{Discord, DiscordMessage, Error};

async fn send_with_error_handling(channel_id: &str, text: &str) -> laravel::Result<()> {
    let discord = (*laravel::resolve::<Discord>().await?).clone();
    match discord.send(channel_id, DiscordMessage::create(text)).await {
        Ok(_response) => Ok(()),
        Err(err) => {
            if let Some(core_err) = err.downcast_ref::<Error>() {
                match core_err {
                    Error::Http { status: 429, retry_after, .. } => {
                        eprintln!("Rate limited by Discord; retry after {retry_after:?}");
                    }
                    Error::Http { status: 403 | 404, api_code, .. } => {
                        eprintln!("Channel unreachable (api_code={api_code:?})");
                    }
                    Error::Api { code, message } => {
                        eprintln!("Discord API error {code}: {message}");
                    }
                    _ => {}
                }
            }
            Err(err)
        }
    }
}
```

**How it works and pitfalls:** `laravel-rust-discord` does not silently retry HTTP 429 responses so it never duplicates messages on ambiguous network states. Inspect `core_err.retry_after()` and let your queue job or caller schedule the retry.
