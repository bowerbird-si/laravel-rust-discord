# Migrating from PHP

Side-by-side mapping from `laravel-notification-channels/discord` 1.8.0 in PHP to `laravel-rust-discord` on Laravel for Rust 0.3, including deliberate security changes.

## Message and channel before/after

PHP:

```php
use NotificationChannels\Discord\DiscordChannel;
use NotificationChannels\Discord\DiscordMessage;

class DeployFinished extends Notification
{
    public function via($notifiable)
    {
        return [DiscordChannel::class];
    }

    public function toDiscord($notifiable)
    {
        return DiscordMessage::create('Deployed v1.0.0!')
            ->embed(['title' => 'Release v1.0.0', 'url' => 'https://example.com/releases/v1.0.0'])
            ->components([
                [
                    'type' => 1,
                    'components' => [
                        ['type' => 2, 'label' => 'View', 'style' => 5, 'url' => 'https://example.com/releases/v1.0.0'],
                    ],
                ],
            ]);
    }
}
```

Rust:

```rust
use laravel::notification::{Notification, ToChannel};
use laravel_rust_discord::{DiscordChannel, DiscordMessage, DiscordTarget};
use serde_json::json;

struct DeployFinished;

impl Notification<DiscordTarget> for DeployFinished {
    type Channels = DiscordChannel;
}

impl ToChannel<DiscordChannel, DiscordTarget> for DeployFinished {
    fn message(&self, _notifiable: &DiscordTarget) -> laravel::Result<impl Into<DiscordMessage>> {
        Ok(DiscordMessage::create("Deployed v1.0.0!")
            .embed(json!({
                "title": "Release v1.0.0",
                "url": "https://example.com/releases/v1.0.0",
            }))
            .components(vec![json!({
                "type": 1,
                "components": [{
                    "type": 2,
                    "label": "View",
                    "style": 5,
                    "url": "https://example.com/releases/v1.0.0",
                }],
            })]))
    }
}
```

## API and configuration mapping

| PHP (`laravel-notification-channels/discord` 1.8.0) | Rust (`laravel-rust-discord`) |
| --- | --- |
| `config('services.discord.token')` | `DISCORD_BOT_TOKEN` (fallback `DISCORD_TOKEN`) via `DiscordConfig` |
| `DiscordServiceProvider` | `DiscordServiceProvider::new()` registered in `with_providers` |
| `DiscordChannel::class` | `DiscordChannel` |
| `routeNotificationForDiscord()` | `Receives<DiscordChannel>::route(&self) -> Option<DiscordRoute>` |
| `Notification::route('discord', $channelId)` | `DiscordTarget::channel(channel_id)?` |
| `DiscordMessage::create($body, $embed, $components)` | `DiscordMessage::create(body).embed(...).components(...)` |
| `$message->body($body)` | `message.body(body)` |
| `$message->embed($embed)` | `message.embed(embed)` (plus `.add_embed(...)` and `.embeds(...)`) |
| `$message->components($components)` | `message.components(components)` |
| `app(Discord::class)->send($channel, $data)` | `laravel::resolve::<Discord>().await?.send(channel, message).await?` |
| `app(Discord::class)->getPrivateChannel($userId)` | `laravel::resolve::<Discord>().await?.get_private_channel(user_id).await?` |
| `CouldNotSendNotification::serviceRespondedWithAnHttpError` | `Error::Http { status, message, api_code, retry_after }` |
| `CouldNotSendNotification::serviceRespondedWithAnApiError` | `Error::Api { code, message }` |
| `CouldNotSendNotification::serviceCommunicationError` | `Error::Communication(String)` |
| `php artisan discord:setup` | `discord:setup` command (`SetupCommand`; enable `features = ["gateway"]` for live WebSocket) |

## Behavioral differences and migration traps

Every upstream ability in `parity.toml` is covered (`16/16`), with these deliberate hardening improvements over PHP:

- **Strict snowflake validation:** PHP interpolates `$channel` directly into `channels/$channel/messages` and `$clientId` into the OAuth2 invite URL. Rust validates channel IDs, user IDs, and OAuth client IDs as Discord snowflakes (`1..=20` ASCII digits, non-zero `u64`) and returns `Error::InvalidSnowflake` on arbitrary strings or path-traversal attempts.
- **No redirects and loopback-only cleartext:** `Endpoint::parse` and `GatewayEndpoint::parse` require `https://` / `wss://` everywhere except numeric loopback IPs (`127.0.0.0/8` and `::1`). Redirect responses (`3xx`) are rejected instead of followed.
- **Fail-closed error redaction:** Peer HTTP, API, transport, and WebSocket error messages are sanitized fail-closed so reflected bot tokens, URLs, or terminal escape sequences are withheld rather than printed.
- **Optional `gateway` feature:** The live WebSocket transport for `discord:setup` is behind the `gateway` Cargo feature so runtime apps that only send REST notifications carry zero WebSocket dependencies.
- **OAuth2 invite URL separator:** `build_oauth_authorize_url` emits `?client_id=...` instead of PHP's stray `?&client_id=...`, and `discord:setup` returns POSIX exit code `1` (instead of PHP's `-1` / `255`) on failure.
- **2xx JSON requirement:** `decode_response` requires 2xx replies to be valid JSON objects within the 1 MiB limit, whereas PHP returns `null` on empty 200 responses.
