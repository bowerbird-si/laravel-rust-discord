# Setup command

Use the `discord:setup` console command to generate an OAuth2 bot invite link and run the one-time Discord WebSocket gateway identify handshake.

## Why gateway identify exists

Discord requires new bot accounts to connect to the WebSocket gateway and send an OP 2 Identify frame at least once before REST API calls succeed. `DiscordServiceProvider` registers the `discord:setup` command automatically, matching `php artisan discord:setup` in `laravel-notification-channels/discord` 1.8.0.

## Enable the `gateway` Cargo feature

To keep default installs free of WebSocket dependencies, the live TLS WebSocket transport (`TungsteniteGatewayTransport`) is gated behind the optional `gateway` feature:

```toml
[dependencies]
laravel-rust-discord = { git = "https://github.com/bowerbird-si/laravel-rust-discord", features = ["gateway"] }
```

Without the `gateway` feature, `discord:setup` still runs the token check, interactive invite prompts, and `testing::fake()` paths, and reports an error telling you to enable `features = ["gateway"]` if it needs to open a real WebSocket connection.

## Run `discord:setup`

Set `DISCORD_BOT_TOKEN` and run the command through your application binary:

```shellscript
DISCORD_BOT_TOKEN="your-bot-token" cargo run -- discord:setup
```

The command walks through four steps:

1. **Token check:** if `DISCORD_BOT_TOKEN` is missing, it prints configuration guidance and exits with status `1`.
2. **Server invite prompt:** asks `Is the bot already added to your server?`. If you answer no, it asks for your Discord application client ID, validates it as a Discord `Snowflake`, prints `https://discord.com/oauth2/authorize?client_id=<id>&scope=bot&permissions=0`, and asks `Continue?`.
3. **Gateway discovery:** requests `GET {DISCORD_BASE_URI}/gateway` without sending the `Authorization` header. If discovery fails or returns an invalid URL, it warns and falls back to `DISCORD_GATEWAY_URL` (`wss://gateway.discord.gg`).
4. **OP 2 Identify handshake:** connects over TLS (`wss://`), sends `{"op":2,"d":{"token":"...","properties":{"$os":...,"$browser":"laravel-notification-channels-discord","$device":"laravel-notification-channels-discord"}}}`, and reads the reply frame. Receiving OP 10 (`Hello`) succeeds with exit status `0`; any other opcode or malformed frame fails with exit status `1`.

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

- Client IDs entered at the prompt are validated as `Snowflake` values (`1..=20` ASCII digits, non-zero `u64`) so query-parameter injection into the OAuth2 invite URL is rejected.
- When `DISCORD_BASE_URI` points to `discord.com`, discovered gateway URLs must use `wss://` on `discord.gg` or a `*.discord.gg` subdomain; third-party or cleartext URLs are rejected and fall back to `wss://gateway.discord.gg`.
- Gateway error responses never print raw untrusted WebSocket text, preventing reflected bot tokens or terminal escape sequences from reaching stderr.
