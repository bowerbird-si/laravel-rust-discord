//! Container-managed Discord service.
//!
//! PHP: `NotificationChannels\Discord\Discord` container binding.

use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use laravel_rust_discord_core::{
    Client, DiscordMessage, Error, GatewayEndpoint, GatewayIdentifyProperties, GatewayResolution,
    GatewayTransport, Snowflake,
};
use serde_json::Value;

use crate::config::{ConfigError, DiscordConfig};
use crate::testing::FakeState;
use crate::transport::DiscordTransport;
#[cfg(feature = "gateway")]
use crate::transport::WebSocketGatewayTransport;

/// Discord Bot REST API client backed by [`DiscordTransport`].
pub type DiscordClient = Client<DiscordTransport>;

/// Container service for sending Discord messages, resolving DM channels, and running
/// gateway identification.
///
/// PHP: `app(NotificationChannels\Discord\Discord::class)`.
///
/// ```no_run
/// use laravel_rust_discord::{Discord, DiscordMessage};
///
/// # async fn example() -> laravel::Result<()> {
/// let discord = (*laravel::resolve::<Discord>().await?).clone();
/// let dm_channel = discord.get_private_channel("987654321098765432").await?;
/// discord
///     .send(&dm_channel, DiscordMessage::create("Hello from Laravel for Rust!"))
///     .await?;
/// # Ok(())
/// # }
/// ```
#[derive(Clone)]
pub struct Discord {
    inner: Arc<Inner>,
}

struct Inner {
    client: Result<Arc<DiscordClient>, ConfigError>,
    #[cfg_attr(not(feature = "gateway"), allow(dead_code))]
    timeout: Duration,
    #[cfg_attr(not(feature = "gateway"), allow(dead_code))]
    connect_timeout: Duration,
    fake: Mutex<Option<FakeState>>,
}

impl fmt::Debug for Discord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = match &self.inner.client {
            Ok(client) => {
                if client.has_token() {
                    "ready"
                } else {
                    "ready (no token)"
                }
            }
            Err(_) => "misconfigured",
        };
        f.debug_struct("Discord").field("state", &state).finish()
    }
}

impl Discord {
    /// Builds the service from [`DiscordConfig`].
    ///
    /// Configuration errors are captured so non-production apps that do not send Discord
    /// notifications can still construct the service and surface the error when used.
    #[must_use]
    pub fn from_config(config: &DiscordConfig) -> Self {
        let client = build_client(config);
        Self {
            inner: Arc::new(Inner {
                client,
                timeout: *config.timeout,
                connect_timeout: *config.connect_timeout,
                fake: Mutex::new(None),
            }),
        }
    }

    /// Returns the underlying [`DiscordClient`].
    ///
    /// Direct calls on this client bypass [`crate::testing::fake`].
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError`] if the service configuration was invalid.
    pub fn client(&self) -> Result<&DiscordClient, ConfigError> {
        self.inner.client.as_deref().map_err(Clone::clone)
    }

    /// Returns the configuration error if the client could not be built.
    #[must_use]
    pub fn config_error(&self) -> Option<&ConfigError> {
        self.inner.client.as_ref().err()
    }

    /// Returns `true` when the client was built with a valid bot token.
    #[must_use]
    pub fn has_token(&self) -> bool {
        self.inner.client.as_ref().is_ok_and(|client| client.has_token())
    }

    /// Validates that the service is ready; in production, requires `DISCORD_BOT_TOKEN`.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError`] if configuration is invalid or `DISCORD_BOT_TOKEN` is missing
    /// in production.
    pub fn check(&self, production: bool) -> Result<(), ConfigError> {
        let client = self.client()?;
        if production && !client.has_token() {
            return Err(ConfigError::new(
                "`DISCORD_BOT_TOKEN` is not set (required in production)",
            ));
        }
        Ok(())
    }

    /// Sends a [`DiscordMessage`] to a Discord channel (`POST /channels/{channel_id}/messages`).
    ///
    /// PHP: `Discord::send($channel, $data)`.
    ///
    /// # Errors
    ///
    /// Returns [`laravel::Error`] on configuration, validation, transport, or Discord API error.
    pub async fn send(
        &self,
        channel_id: impl AsRef<str>,
        message: impl Into<DiscordMessage>,
    ) -> laravel::Result<Value> {
        let msg = message.into();
        let channel = Snowflake::parse(channel_id.as_ref())?;
        let payload = msg.to_payload();
        if let Some(fake) = self.fake()? {
            return Ok(fake.record_send(&channel, Some(&msg), &payload)?);
        }
        Ok(self.client()?.send(&channel, &msg).await?)
    }

    /// Sends a raw JSON payload to a Discord channel (`POST /channels/{channel_id}/messages`).
    ///
    /// PHP: `Discord::send($channel, array $data)`.
    ///
    /// # Errors
    ///
    /// Returns [`laravel::Error`] on configuration, validation, transport, or Discord API error.
    pub async fn send_raw(&self, channel_id: impl AsRef<str>, payload: &Value) -> laravel::Result<Value> {
        let channel = Snowflake::parse(channel_id.as_ref())?;
        if let Some(fake) = self.fake()? {
            return Ok(fake.record_send(&channel, None, payload)?);
        }
        Ok(self.client()?.send_raw(&channel, payload).await?)
    }

    /// Opens or retrieves a direct-message channel with a Discord user (`POST /users/@me/channels`)
    /// and returns the validated channel [`Snowflake`].
    ///
    /// PHP: `Discord::getPrivateChannel($userId)`.
    ///
    /// # Errors
    ///
    /// Returns [`laravel::Error`] on configuration, validation, transport, or Discord API error.
    pub async fn get_private_channel(&self, user_id: impl AsRef<str>) -> laravel::Result<Snowflake> {
        let user = Snowflake::parse(user_id.as_ref())?;
        if let Some(fake) = self.fake()? {
            return Ok(fake.record_private_channel(&user)?);
        }
        Ok(self.client()?.get_private_channel(&user).await?)
    }

    /// Fetches the Discord WebSocket gateway URL via `GET /gateway`.
    ///
    /// # Errors
    ///
    /// Returns [`laravel::Error`] on configuration, transport, or validation error.
    pub async fn get_gateway(&self) -> laravel::Result<GatewayEndpoint> {
        if let Some(fake) = self.fake()? {
            return Ok(fake.gateway_resolution()?.endpoint);
        }
        Ok(self.client()?.get_gateway().await?)
    }

    /// Fetches the gateway URL via `GET /gateway`, falling back to the configured default gateway
    /// (`wss://gateway.discord.gg`) when discovery fails.
    ///
    /// PHP: `SetupCommand::getGateway()`.
    ///
    /// # Errors
    ///
    /// Returns [`laravel::Error`] only if the service configuration or fake lock is invalid.
    pub async fn get_gateway_or_default(&self) -> laravel::Result<GatewayResolution> {
        if let Some(fake) = self.fake()? {
            return Ok(fake.gateway_resolution()?);
        }
        Ok(self.client()?.get_gateway_or_default().await)
    }

    /// Performs the Discord Gateway v10 `Hello -> Identify -> READY` handshake using a
    /// caller-supplied [`GatewayTransport`].
    ///
    /// # Errors
    ///
    /// Returns [`Error`] on missing token, transport failure, close code, or unexpected opcode.
    pub async fn identify_gateway_with<G: GatewayTransport>(
        &self,
        gateway_transport: &G,
        properties: &GatewayIdentifyProperties,
    ) -> Result<GatewayResolution, Error> {
        if let Some(fake) = self.fake()? {
            let resolution = fake.gateway_resolution()?;
            fake.record_gateway_identify(&resolution, properties)?;
            return Ok(resolution);
        }
        let client = self
            .client()
            .map_err(|err| Error::Communication(err.to_string()))?;
        client.identify_gateway(gateway_transport, properties).await
    }

    /// Performs the live Discord Gateway v10 `Hello -> Identify -> READY` handshake (`gateway`
    /// Cargo feature).
    ///
    /// # Errors
    ///
    /// Returns [`laravel::Error`] if the configuration is invalid, no bot token is set, or the
    /// gateway handshake fails.
    #[cfg(feature = "gateway")]
    pub async fn identify_gateway(&self) -> laravel::Result<GatewayResolution> {
        let transport = WebSocketGatewayTransport::new(self.inner.timeout, self.inner.connect_timeout);
        Ok(self
            .identify_gateway_with(&transport, &GatewayIdentifyProperties::default())
            .await?)
    }

    /// Executes the WebSocket identify step against an already-resolved [`GatewayResolution`].
    pub(crate) async fn identify_resolved(
        &self,
        resolution: &GatewayResolution,
        properties: &GatewayIdentifyProperties,
    ) -> Result<(), Error> {
        if let Some(fake) = self.fake()? {
            return fake.record_gateway_identify(resolution, properties);
        }

        #[cfg(feature = "gateway")]
        {
            let client = self
                .client()
                .map_err(|err| Error::Communication(err.to_string()))?;
            let transport = WebSocketGatewayTransport::new(self.inner.timeout, self.inner.connect_timeout);
            client
                .identify_at(&transport, &resolution.endpoint, properties)
                .await
        }

        #[cfg(not(feature = "gateway"))]
        {
            let _ = (resolution, properties);
            Err(Error::Gateway(
                "enable the `gateway` Cargo feature on `laravel-rust-discord` to connect to Discord's WebSocket gateway"
                    .to_owned(),
            ))
        }
    }

    pub(crate) fn is_faked(&self) -> Result<bool, Error> {
        Ok(self.fake()?.is_some())
    }

    pub(crate) fn set_fake(&self, state: Option<FakeState>) -> Result<(), Error> {
        let mut guard = self
            .inner
            .fake
            .lock()
            .map_err(|_| Error::Communication("Discord testing fake state lock poisoned".to_owned()))?;
        *guard = state;
        Ok(())
    }

    pub(crate) fn fake(&self) -> Result<Option<FakeState>, Error> {
        let guard = self
            .inner
            .fake
            .lock()
            .map_err(|_| Error::Communication("Discord testing fake state lock poisoned".to_owned()))?;
        Ok(guard.clone())
    }
}

fn build_client(config: &DiscordConfig) -> Result<Arc<DiscordClient>, ConfigError> {
    config.validate()?;
    let endpoint = config.endpoint()?;
    let default_gateway = config.gateway_endpoint()?;
    let token = config.bot_token()?;
    let transport = DiscordTransport::new(config, &endpoint)?;
    Ok(Arc::new(
        Client::new(transport, token)
            .with_endpoint(endpoint)
            .with_default_gateway(default_gateway),
    ))
}
