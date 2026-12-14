//! Framework-free core for [`laravel-rust-discord`](https://github.com/bowerbird-si/laravel-rust-discord):
//! Rust port of [`laravel-notification-channels/discord`](https://github.com/laravel-notification-channels/discord)
//! 1.8.0. Community package, not affiliated with Laravel.
//!
//! This crate has no framework or HTTP client dependency. It provides:
//!
//! - [`DiscordMessage`]: fluent message builder for body text, embeds, and message components;
//! - [`Snowflake`]: validated Discord snowflake ID (`1..=20` ASCII digits, non-zero `u64`);
//! - [`BotToken`]: validated bot token wrapped in zeroizing memory and redacted from `Debug`;
//! - [`Endpoint`] and [`GatewayEndpoint`]: validated REST API and WebSocket gateway endpoints;
//! - [`Client`]: framework-free async client over [`Transport`] and [`GatewayTransport`] for
//!   sending messages, resolving DM channels (`get_private_channel`), discovering the gateway,
//!   and performing the Discord Gateway v10 `Hello -> Identify -> READY` handshake.
//!
//! ```
//! use laravel_rust_discord_core::DiscordMessage;
//! use serde_json::json;
//!
//! let message = DiscordMessage::create("Deployed **v1.0**!")
//!     .embed(json!({
//!         "title": "Release v1.0",
//!         "url": "https://example.com/releases/v1.0",
//!     }));
//!
//! let payload = message.to_payload();
//! assert_eq!(payload["content"], "Deployed **v1.0**!");
//! assert_eq!(payload["embeds"][0]["title"], "Release v1.0");
//! ```
#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod client;
mod error;
mod gateway;
#[cfg(feature = "interactions")]
pub mod interactions;
mod message;
mod secret;
mod snowflake;
mod transport;

use std::time::Duration;

pub use client::{
    Client, Endpoint, decode_gateway_url, decode_http_error, decode_response, is_loopback_endpoint,
    parse_retry_after,
};
pub use error::Error;
pub use gateway::{
    GatewayEndpoint, GatewayIdentifyProperties, GatewayResolution, build_identify_payload,
    build_oauth_authorize_url, parse_gateway_hello, parse_gateway_ready,
};
pub use message::DiscordMessage;
pub use secret::{
    BotToken, REDACTED, WITHHELD_DESCRIPTION, redact_token, sanitize_gateway_error, sanitize_peer_message,
    sanitize_transport_message,
};
pub use snowflake::Snowflake;
pub use transport::{
    GatewayExchange, GatewayTransport, HttpMethod, HttpRequest, HttpResponse, Transport, TransportError,
};

/// Default Discord REST API base URI.
///
/// PHP: `NotificationChannels\Discord\Discord::$baseUrl`.
pub const API_BASE_URI: &str = "https://discord.com/api";

/// Default Discord WebSocket gateway URI.
///
/// PHP: `NotificationChannels\Discord\Commands\SetupCommand::$gateway`.
pub const DEFAULT_GATEWAY_URI: &str = "wss://gateway.discord.gg";

/// Maximum HTTP response body size accepted from the Discord REST API (1 MiB).
pub const MAX_RESPONSE_BYTES: usize = 1024 * 1024;

/// Maximum WebSocket frame size accepted during the Discord gateway identify handshake (64 KiB).
pub const MAX_GATEWAY_FRAME_BYTES: usize = 64 * 1024;

/// Default total request timeout (30 seconds).
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);

/// Default TCP/TLS connect timeout (10 seconds).
pub const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Returns the version of this crate.
///
/// ```
/// assert!(!laravel_rust_discord_core::version().is_empty());
/// ```
#[must_use]
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
