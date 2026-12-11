# Troubleshooting

Diagnose common configuration, snowflake validation, Discord HTTP/API, and `discord:setup` errors in `laravel-rust-discord`.

## Application fails to boot in production with missing token

- **Symptom:** Application startup fails with `` `DISCORD_BOT_TOKEN` is not set (required in production) ``.
- **Cause:** `APP_ENV=production` is active and neither `DISCORD_BOT_TOKEN` nor `DISCORD_TOKEN` is set to a non-blank value.
- **Fix:** Set `DISCORD_BOT_TOKEN` in your deployment environment. In tests or local development, set `APP_ENV=testing` or `APP_ENV=local` and install `testing::fake()` when running without credentials.

## `Error::InvalidSnowflake` when routing or calling `send`

- **Symptom:** `DiscordTarget::channel(...)`, `Discord::send(...)`, or `Discord::get_private_channel(...)` returns `Error::InvalidSnowflake`.
- **Cause:** The supplied ID is empty, zero, longer than 20 digits, overflows `u64`, or contains non-digit characters (such as a channel name, `#general`, whitespace, or URL characters).
- **Fix:** Pass the numeric Discord snowflake ID string (for example `"123456789012345678"`). In Discord, turn on Developer Mode to copy channel, user, and application IDs.

## `Error::Http` with status 401 or 403

- **Symptom:** `Discord responded with an HTTP error: 401: ...` or `403: Missing Access` / `Cannot send messages to this user`.
- **Cause:** For `401`, the bot token is revoked, truncated, or copied from the wrong field (use the Bot token, not the OAuth client secret). For `403`, the bot has not been invited to the guild, lacks `Send Messages` permission in the channel, or the target user disabled DMs from server members.
- **Fix:** Verify `DISCORD_BOT_TOKEN`, run `discord:setup` to invite and identify the bot, and check the bot's channel permissions.

## `Error::Http` with status 429 (rate limited)

- **Symptom:** `Discord responded with an HTTP error: 429: You are being rate limited.`
- **Cause:** Your bot exceeded Discord's per-channel or global rate limit.
- **Fix:** Downcast the error to `laravel_rust_discord::Error`, inspect `err.retry_after()`, and delay or re-queue the notification. The client intentionally avoids hidden retries to prevent duplicate deliveries.

## `Error::InvalidEndpoint` on `http://localhost`

- **Symptom:** Boot or `Endpoint::parse` fails with `plain http is only allowed on numeric loopback addresses (127.0.0.0/8 or ::1)`.
- **Cause:** `DISCORD_BASE_URI` was set to `http://localhost:...` or another non-HTTPS hostname. Hostname-based cleartext HTTP is rejected to avoid DNS rebinding or `/etc/hosts` redirection.
- **Fix:** Use `http://127.0.0.1:<port>/api` or `http://[::1]:<port>/api` for local mock servers, or `https://` for remote endpoints.

## `discord:setup` asks to enable the `gateway` feature

- **Symptom:** Running `discord:setup` fails with `enable the gateway Cargo feature on laravel-rust-discord to connect to Discord's WebSocket gateway`.
- **Cause:** The optional `gateway` feature is off by default so apps do not pull in WebSocket crates unless needed.
- **Fix:** Enable `features = ["gateway"]` on `laravel-rust-discord` in `Cargo.toml`, run `discord:setup` once to identify the bot, and disable the feature afterward if you prefer.

## `testing::fake()` returns an error

- **Symptom:** Calling `testing::fake().await` returns an HTTP 500 error stating the fake can only be installed in `APP_ENV=testing`.
- **Cause:** The application's `APP_ENV` is not set to `testing`.
- **Fix:** Set `APP_ENV=testing` in your test harness before calling `testing::fake().await`.
