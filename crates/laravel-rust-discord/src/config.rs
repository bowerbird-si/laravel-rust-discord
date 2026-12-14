//! Configuration section for `laravel-rust-discord`.
//!
//! PHP: `config/services.php` (`services.discord.token`).

use std::fmt;

use laravel::config::{Env, Section};
use laravel::time::ExactDuration;
use laravel_rust_discord_core::{API_BASE_URI, BotToken, DEFAULT_GATEWAY_URI, Endpoint, GatewayEndpoint};

/// Primary environment variable for the Discord bot token.
const TOKEN_VARIABLE: &str = "DISCORD_BOT_TOKEN";

/// Fallback environment variable for the Discord bot token.
const LEGACY_TOKEN_VARIABLE: &str = "DISCORD_TOKEN";

/// Environment variable for a custom Discord REST API base URI.
const BASE_URI_VARIABLE: &str = "DISCORD_BASE_URI";

/// Environment variable for a custom fallback Discord WebSocket gateway URI.
const GATEWAY_URL_VARIABLE: &str = "DISCORD_GATEWAY_URL";

/// Reads the bot token as a raw string so typed-env parse errors can never print a secret value.
///
/// Falls back to `DISCORD_TOKEN` when `DISCORD_BOT_TOKEN` is unset or blank.
fn read_token(env: &Env) -> Option<String> {
    env.get::<String>(TOKEN_VARIABLE)
        .filter(|v| !v.trim().is_empty())
        .or_else(|| {
            env.get::<String>(LEGACY_TOKEN_VARIABLE)
                .filter(|v| !v.trim().is_empty())
        })
}

/// Package settings read from environment variables.
///
/// ```
/// use laravel::Application;
/// use laravel_rust_discord::DiscordConfig;
///
/// let _builder = Application::configure().with_config(|config, _env| {
///     config.section_mut::<DiscordConfig>().timeout = std::time::Duration::from_secs(15).into();
/// });
/// ```
#[derive(Clone, Section)]
#[non_exhaustive]
pub struct DiscordConfig {
    /// Bot token (`DISCORD_BOT_TOKEN`, fallback `DISCORD_TOKEN`). Redacted from `Debug`.
    #[env(with = read_token)]
    pub token: Option<String>,
    /// Ed25519 application public key for HTTP interactions (`DISCORD_INTERACTIONS_PUBLIC_KEY`).
    ///
    /// Pass this value to `InteractionMiddleware::new` when mounting the interaction route.
    #[cfg(feature = "interactions")]
    #[env("DISCORD_INTERACTIONS_PUBLIC_KEY")]
    pub interactions_public_key: Option<String>,
    /// Discord REST API base URI (`DISCORD_BASE_URI`). Defaults to `https://discord.com/api`.
    ///
    /// Must be `https://` or `http://` on a numeric loopback IP (`127.0.0.0/8` or `::1`).
    #[env("DISCORD_BASE_URI", default = API_BASE_URI.to_owned())]
    pub base_uri: String,
    /// Fallback WebSocket gateway URI (`DISCORD_GATEWAY_URL`). Defaults to `wss://gateway.discord.gg`.
    ///
    /// Must be `wss://` or `ws://` on a numeric loopback IP (`127.0.0.0/8` or `::1`).
    #[env("DISCORD_GATEWAY_URL", default = DEFAULT_GATEWAY_URI.to_owned())]
    pub gateway_url: String,
    /// Per-request HTTP and gateway timeout in seconds (`DISCORD_TIMEOUT`). Defaults to 30 seconds.
    #[env("DISCORD_TIMEOUT", seconds, default = 30)]
    pub timeout: ExactDuration,
    /// TCP/TLS connect timeout in seconds (`DISCORD_CONNECT_TIMEOUT`). Defaults to 10 seconds.
    #[env("DISCORD_CONNECT_TIMEOUT", seconds, default = 10)]
    pub connect_timeout: ExactDuration,
}

impl fmt::Debug for DiscordConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let base_uri_desc = if self.base_uri == API_BASE_URI {
            "Discord's default API"
        } else {
            "custom address from `DISCORD_BASE_URI`"
        };
        let gateway_desc = if self.gateway_url == DEFAULT_GATEWAY_URI {
            "Discord's default gateway"
        } else {
            "custom address from `DISCORD_GATEWAY_URL`"
        };
        f.debug_struct("DiscordConfig")
            .field(
                "token",
                if self.token.is_some() {
                    &"[redacted]"
                } else {
                    &None::<&str>
                },
            )
            .field("base_uri", &base_uri_desc)
            .field("gateway_url", &gateway_desc)
            .field("timeout", &self.timeout)
            .field("connect_timeout", &self.connect_timeout)
            .finish()
    }
}

impl DiscordConfig {
    /// Parses and validates the configured REST API [`Endpoint`].
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError`] naming `DISCORD_BASE_URI` without echoing the URL value.
    pub fn endpoint(&self) -> Result<Endpoint, ConfigError> {
        Endpoint::parse(&self.base_uri)
            .map_err(|err| ConfigError::new(format!("`{BASE_URI_VARIABLE}`: {err}")))
    }

    /// Parses and validates the configured fallback [`GatewayEndpoint`].
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError`] naming `DISCORD_GATEWAY_URL` without echoing the URL value.
    pub fn gateway_endpoint(&self) -> Result<GatewayEndpoint, ConfigError> {
        GatewayEndpoint::parse(&self.gateway_url)
            .map_err(|err| ConfigError::new(format!("`{GATEWAY_URL_VARIABLE}`: {err}")))
    }

    /// Parses and validates the configured [`BotToken`], if set.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError`] without echoing the token value if it is malformed.
    pub fn bot_token(&self) -> Result<Option<BotToken>, ConfigError> {
        match &self.token {
            None => Ok(None),
            Some(raw) => BotToken::new(raw.clone())
                .map(Some)
                .map_err(|err| ConfigError::new(format!("`{TOKEN_VARIABLE}`: {err}"))),
        }
    }

    /// Validates the REST endpoint, fallback gateway endpoint, timeouts, and optional bot token.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError`] naming the invalid setting without leaking secret values.
    pub fn validate(&self) -> Result<(), ConfigError> {
        self.endpoint()?;
        self.gateway_endpoint()?;
        if self.timeout.is_zero() || self.connect_timeout.is_zero() {
            return Err(ConfigError::new(
                "discord.timeout and discord.connect_timeout must be greater than zero",
            ));
        }
        let _ = self.bot_token()?;
        Ok(())
    }
}

/// Invalid Discord configuration or missing production credentials.
///
/// Never contains the bot token or raw custom endpoint URLs.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct ConfigError(String);

impl ConfigError {
    /// Creates a new configuration error.
    #[must_use]
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}
