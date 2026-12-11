//! The Laravel for Rust Discord notification channel and routing types.
//!
//! PHP: `NotificationChannels\Discord\DiscordChannel`.

use laravel::notification::{self, Receives};
use laravel_rust_discord_core::{DiscordMessage, Error, Snowflake};
use serde::{Deserialize, Serialize};

use crate::service::Discord;

/// Where a notifiable receives [`DiscordChannel`] notifications.
///
/// Return `Some(DiscordRoute::Channel(channel_id))` to post directly to a guild channel or
/// pre-resolved DM channel (matching PHP's `routeNotificationForDiscord()`), or
/// `Some(DiscordRoute::DirectMessage(user_id))` to resolve the user's DM channel via
/// `POST /users/@me/channels` before posting. Returning `None` from [`Receives::route`] skips
/// the channel without building or sending the notification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum DiscordRoute {
    /// A Discord guild or DM channel snowflake ID.
    Channel(Snowflake),
    /// A Discord user snowflake ID; resolves a private DM channel before posting.
    DirectMessage(Snowflake),
}

impl DiscordRoute {
    /// Parses and wraps a Discord channel snowflake ID.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidSnowflake`] if `channel_id` is not a valid Discord snowflake.
    pub fn channel(channel_id: impl AsRef<str>) -> Result<Self, Error> {
        Ok(Self::Channel(Snowflake::parse(channel_id.as_ref())?))
    }

    /// Parses and wraps a Discord user snowflake ID for DM channel resolution.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidSnowflake`] if `user_id` is not a valid Discord snowflake.
    pub fn direct_message(user_id: impl AsRef<str>) -> Result<Self, Error> {
        Ok(Self::DirectMessage(Snowflake::parse(user_id.as_ref())?))
    }
}

impl From<Snowflake> for DiscordRoute {
    fn from(channel_id: Snowflake) -> Self {
        Self::Channel(channel_id)
    }
}

/// An anonymous notifiable targeting a single Discord channel or direct-message recipient.
///
/// PHP: `Notification::route('discord', '123456789012345678')->notify(...)`.
///
/// ```
/// use laravel_rust_discord::DiscordTarget;
///
/// let target = DiscordTarget::channel("123456789012345678")?;
/// assert_eq!(target.snowflake().as_str(), "123456789012345678");
/// # Ok::<(), laravel_rust_discord::Error>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscordTarget(DiscordRoute);

impl DiscordTarget {
    /// Creates an anonymous notifiable targeting a Discord channel snowflake ID.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidSnowflake`] if `channel_id` is not a valid Discord snowflake.
    pub fn channel(channel_id: impl AsRef<str>) -> Result<Self, Error> {
        Ok(Self(DiscordRoute::channel(channel_id)?))
    }

    /// Creates an anonymous notifiable targeting a Discord user snowflake ID via DM resolution.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidSnowflake`] if `user_id` is not a valid Discord snowflake.
    pub fn direct_message(user_id: impl AsRef<str>) -> Result<Self, Error> {
        Ok(Self(DiscordRoute::direct_message(user_id)?))
    }

    /// Creates an anonymous notifiable from an already validated [`Snowflake`] channel ID.
    #[must_use]
    pub const fn from_channel(channel_id: Snowflake) -> Self {
        Self(DiscordRoute::Channel(channel_id))
    }

    /// Returns the underlying [`DiscordRoute`].
    #[must_use]
    pub const fn target_route(&self) -> &DiscordRoute {
        &self.0
    }

    /// Returns the target channel or user [`Snowflake`].
    #[must_use]
    pub const fn snowflake(&self) -> &Snowflake {
        match &self.0 {
            DiscordRoute::Channel(id) | DiscordRoute::DirectMessage(id) => id,
        }
    }
}

impl Receives<DiscordChannel> for DiscordTarget {
    fn route(&self) -> Option<DiscordRoute> {
        Some(self.0.clone())
    }
}

/// Sends notifications to Discord through the Bot REST API.
///
/// PHP: `NotificationChannels\Discord\DiscordChannel`.
///
/// When [`Receives::route`] returns `None`, Laravel for Rust skips the channel before building
/// the notification message. When routed to [`DiscordRoute::DirectMessage`], the channel opens
/// or resolves the DM channel via `POST /users/@me/channels` before posting the message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiscordChannel;

#[notification::channel(name = "discord")]
impl DiscordChannel {
    /// Sends a [`DiscordMessage`] to the resolved Discord channel or DM recipient.
    ///
    /// PHP: `DiscordChannel::send()`.
    async fn send(route: DiscordRoute, message: DiscordMessage) -> laravel::Result<()> {
        let discord = laravel::resolve::<Discord>().await?;
        let channel_id = match route {
            DiscordRoute::Channel(id) => id,
            DiscordRoute::DirectMessage(user_id) => discord.get_private_channel(&user_id).await?,
        };
        let _ = discord.send(&channel_id, message).await?;
        Ok(())
    }
}
