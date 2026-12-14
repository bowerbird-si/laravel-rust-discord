//! Rust port of [`laravel-notification-channels/discord`](https://github.com/laravel-notification-channels/discord)
//! for [Laravel for Rust](https://github.com/laravel/rust-framework): Discord Bot API notification
//! channel with fluent message builder, DM channel resolution (`get_private_channel`), and the
//! `discord:setup` gateway identify command. Community package, not affiliated with Laravel.
//!
//! ```
//! use laravel::Application;
//! use laravel_rust_discord::DiscordServiceProvider;
//!
//! let _builder = Application::configure().with_providers(|providers| {
//!     providers.add(DiscordServiceProvider::new());
//! });
//! ```
//!
//! # Configuration
//!
//! Set `DISCORD_BOT_TOKEN` (never logged, never shown in `Debug` or error strings). See
//! [`DiscordConfig`] for `DISCORD_BASE_URI`, `DISCORD_GATEWAY_URL`, and timeout settings.
//!
//! # Gateway setup (`discord:setup`)
//!
//! Enable the optional `gateway` Cargo feature to let `discord:setup` open a TLS WebSocket
//! connection to Discord's Gateway v10 (`wss://gateway.discord.gg/?v=10&encoding=json`) and
//! perform the `Hello -> Identify -> READY` handshake without logging credentials.
//!
//! # HTTP interactions
//!
//! With the optional `interactions` feature, attach `interactions::InteractionMiddleware` to
//! an endpoint to verify Discord signatures and answer authenticated PING requests.
//!
//! # Testing
//!
//! [`testing::fake`] intercepts [`DiscordChannel`], [`Discord`] service calls, and `discord:setup`
//! gateway exchanges in `APP_ENV=testing` without requiring a bot token or network calls.
#![forbid(unsafe_code)]
#![deny(missing_docs)]

#[cfg(feature = "interactions")]
pub mod interactions;
pub mod testing;

mod channel;
mod command;
mod config;
mod provider;
mod service;
mod transport;

pub use channel::{DiscordChannel, DiscordRoute, DiscordTarget};
pub use command::SetupCommand;
pub use config::{ConfigError, DiscordConfig};
pub use laravel::notification::Receives;
pub use laravel_rust_discord_core::{
    API_BASE_URI, BotToken, Client, DEFAULT_CONNECT_TIMEOUT, DEFAULT_GATEWAY_URI, DEFAULT_TIMEOUT,
    DiscordMessage, Endpoint, Error, GatewayEndpoint, GatewayExchange, GatewayIdentifyProperties,
    GatewayResolution, GatewayTransport, HttpMethod, HttpRequest, HttpResponse, MAX_GATEWAY_FRAME_BYTES,
    MAX_RESPONSE_BYTES, REDACTED, Snowflake, Transport, TransportError, WITHHELD_DESCRIPTION,
    build_identify_payload, build_oauth_authorize_url, decode_gateway_url, decode_http_error,
    decode_response, is_loopback_endpoint, parse_gateway_hello, parse_gateway_ready, parse_retry_after,
    redact_token, sanitize_gateway_error, sanitize_peer_message, sanitize_transport_message,
};
pub use provider::DiscordServiceProvider;
pub use service::{Discord, DiscordClient};
pub use transport::DiscordTransport;
#[cfg(feature = "gateway")]
pub use transport::WebSocketGatewayTransport;

/// Exercises gateway wire parsing for the cargo-fuzz target.
#[cfg(all(feature = "gateway", fuzzing))]
#[doc(hidden)]
pub async fn fuzz_gateway_wire(data: &[u8]) {
    transport::fuzz_gateway_wire(data).await;
}

/// Returns the version of this crate.
///
/// ```
/// assert!(!laravel_rust_discord::version().is_empty());
/// ```
#[must_use]
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[cfg(test)]
mod tests {
    #[test]
    fn version_is_set() {
        assert_eq!(super::version(), env!("CARGO_PKG_VERSION"));
    }
}
