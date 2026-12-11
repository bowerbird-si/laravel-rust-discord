# Setup command

Use the `discord:setup` console command to generate an OAuth2 bot invite link and run the one-time Discord Gateway v10 `Hello -> Identify -> READY` handshake.

## Why gateway identify exists

Discord requires new bot accounts to connect to the WebSocket gateway and complete an Identify handshake at least once before REST API calls succeed. `DiscordServiceProvider` registers the `discord:setup` command automatically, matching `php artisan discord:setup` in `laravel-notification-channels/discord` 1.8.0.

## Enable the `gateway` Cargo feature

To keep default installs free of WebSocket dependencies, the live TLS RFC 6455 transport (`WebSocketGatewayTransport`) is gated behind the optional `gateway` feature:

```toml
[dependencies]
laravel-rust-discord = { git = "https://github.com/bowerbird-si/laravel-rust-discord", features = ["gateway"] }
```

Without the `gateway` feature, `discord:setup` still runs the token check, interactive invite prompts, and `testing::fake()` paths, and reports an error telling you to enable `features = ["gateway"]` if it needs to open a live WebSocket connection.

## Run `discord:setup`

Set `DISCORD_BOT_TOKEN` and run the command through your application binary:

```shellscript
DISCORD_BOT_TOKEN="your-bot-token" cargo run -- discord:setup
```

The command walks through four steps:

1. **Token check:** if `DISCORD_BOT_TOKEN` is missing (and no `testing::fake()` is installed), it prints configuration guidance and exits with status `1`.
2. **Server invite prompt:** asks `Is the bot already added to your server?`. If you answer no, it asks for your Discord application client ID, validates it as a Discord `Snowflake`, prints `https://discord.com/oauth2/authorize?client_id=<id>&scope=bot&permissions=0`, and asks `Continue?`.
3. **Gateway discovery:** requests `GET {DISCORD_BASE_URI}/gateway` without sending the `Authorization` header. If discovery fails or omits `"url"`, it warns and falls back to `DISCORD_GATEWAY_URL` (`wss://gateway.discord.gg`).
4. **Gateway v10 Identify handshake:** connects over TLS (`wss://.../?v=10&encoding=json`), reads OP 10 (`Hello`) before sending any credential, sends a masked OP 2 (`Identify`) frame with `"intents": 0` and `"properties": {"os": ..., "browser": "laravel-rust-discord", "device": "laravel-rust-discord"}`, and waits within the configured timeout for OP 0 (`READY`). Authentication close codes (such as `4004`), OP 9 (`Invalid Session`), unexpected opcodes, or timeouts exit with status `1`.

## Programmatic gateway identify

With the `gateway` feature enabled, you can also invoke the handshake from code using `Discord::identify_gateway()`:

```rust
use laravel_rust_discord::Discord;

async fn identify_bot() -> laravel::Result<()> {
    let discord = (*laravel::resolve::<Discord>().await?).clone();
    let resolution = discord.identify_gateway().await?;
    println!("Identified against {}", resolution.endpoint.safe_summary());
    Ok(())
}
```

## Security checks during setup

- `WebSocketGatewayTransport` is a minimal RFC 6455 client that emits no `log` or `tracing` output containing frame payloads or close reasons, so trace logging cannot disclose the bot token.
- Client IDs entered at the prompt are validated as `Snowflake` values (`1..=20` ASCII digits, non-zero `u64`) so query-parameter injection into the OAuth2 invite URL is rejected.
- When `DISCORD_BASE_URI` targets `discord.com` or `discordapp.com` (including a trailing DNS root dot), discovered gateway URLs must use `wss://` on `discord.gg` or `*.discord.gg`.
- Gateway error responses report only safe close codes or integer opcodes, never raw untrusted WebSocket text or close reason strings.
