# Migrating from PHP

Side-by-side mapping from `laravel-notification-channels/discord` 1.8.0 in PHP to `laravel-rust-discord` on Laravel for Rust 0.3, including deliberate differences.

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
| `DiscordChannel::class` | `DiscordChannel` (`send` returns `laravel::Result<()>`) |
| `routeNotificationForDiscord()` | `Receives<DiscordChannel>::route(&self) -> Option<DiscordRoute>` |
| `Notification::route('discord', $channelId)` | `DiscordTarget::channel(channel_id)?` |
| `DiscordMessage::create($body, $embed, $components)` | `DiscordMessage::create(body).embed(...).components(...)` |
| `$message->body($body)` | `message.body(body)` |
| `$message->embed($embed)` | `message.embed(embed)` (plus `.add_embed(...)` and `.embeds(...)`) |
| `$message->components($components)` | `message.components(components)` |
| `app(Discord::class)->send($channel, $data)` (raw array) | `laravel::resolve::<Discord>().await?.send_raw(channel, &json_value).await?` |
| `app(Discord::class)->send($channel, $msgPayload)` (typed message) | `laravel::resolve::<Discord>().await?.send(channel, message).await?` |
| `app(Discord::class)->getPrivateChannel($userId)` | `laravel::resolve::<Discord>().await?.get_private_channel(user_id).await?` |
| `CouldNotSendNotification::serviceRespondedWithAnHttpError` | `Error::Http { status, message, api_code, retry_after }` |
| `CouldNotSendNotification::serviceRespondedWithAnApiError` | `Error::Api { code, message }` |
| `CouldNotSendNotification::serviceCommunicationError` | `Error::Communication(String)` |
| `php artisan discord:setup` | `discord:setup` (`SetupCommand`; enable `features = ["gateway"]` for live WebSocket) |
| `SetupCommand::getSocket($gateway)` | `GatewayTransport` trait (`WebSocketGatewayTransport` with `features = ["gateway"]`) |

## Deliberate divergences (`parity.toml`)

Two non-core setup abilities intentionally differ from PHP 1.8.0:

- **Gateway v10 `Hello -> Identify -> READY` (`setup.gateway_identify`):** PHP sends legacy OP 2 Identify (without `intents`, using `$`-prefixed properties) before reading and treats OP 10 `Hello` as success, which can exit `0` even for a revoked token. Rust reads OP 10 `Hello` first, sends OP 2 `Identify` with `intents: 0` and `os`/`browser`/`device` properties, and requires OP 0 `READY` (failing on auth close code `4004`, OP 9 `Invalid Session`, or timeout).
- **Injected `GatewayTransport` (`setup.get_socket`):** Instead of a subclassable `getSocket()` method returning `WebSocket\Client`, Rust uses the `GatewayTransport` trait (and optional `gateway` Cargo feature) so the core crate stays dependency-free and testable with `testing::fake()`.

## Additional Rust and security differences

- **Production token check:** `DiscordServiceProvider::boot` fails startup in `APP_ENV=production` if `DISCORD_BOT_TOKEN` is missing; outside production, missing tokens fail only on send or live `discord:setup`.
- **Channel return type and typed errors:** `DiscordChannel` returns `laravel::Result<()>` (matching Laravel for Rust's channel contract); call `Discord::send` or `Discord::send_raw` directly when you need the decoded JSON message response. All failures map to `#[non_exhaustive]` `Error` variants.
- **Strict snowflake validation:** Channel IDs, user IDs, and OAuth client IDs must be valid Discord snowflakes (`1..=20` ASCII digits, non-zero `u64`).
- **Endpoint and redirect safety:** `Endpoint::parse` and `GatewayEndpoint::parse` require `https://` / `wss://` outside numeric loopback (`127.0.0.0/8`, `::1`), reject raw and percent-encoded `.`/`..` path segments, and reject HTTP `3xx` redirects.
- **Fail-closed error redaction:** Peer HTTP/API error messages preserve only an explicit allowlist of recognized harmless Discord descriptions; unrecognized or credential-bearing peer text returns `error description withheld`.
- **Setup UX details:** `build_oauth_authorize_url` omits PHP's stray `?&` separator, `discord:setup` exits with POSIX status `1` on failure, and a `GET /gateway` reply that omits `"url"` emits the same fallback warning as an HTTP gateway error.
- **Strict 2xx JSON validation:** 2xx replies must be valid JSON objects within `MAX_RESPONSE_BYTES` (1 MiB) and fail closed on malformed or out-of-range `"code"` fields.
