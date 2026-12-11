//! The `discord:setup` console command for inviting and identifying a Discord bot.
//!
//! PHP: `NotificationChannels\Discord\Commands\SetupCommand`.

use laravel::console::{Console, clap, command};
use laravel::container::Inject;
use laravel_rust_discord_core::{GatewayIdentifyProperties, Snowflake, build_oauth_authorize_url};

use crate::service::Discord;

/// Add the bot to your server(s) and identify it with Discord's gateway.
///
/// PHP: `php artisan discord:setup` (`NotificationChannels\Discord\Commands\SetupCommand`).
#[derive(Debug, clap::Parser)]
#[command(
    name = "discord:setup",
    about = "Add the bot to your server(s) and identify it with Discord's gateway."
)]
pub struct SetupCommand;

#[command]
impl SetupCommand {
    async fn handle(self, console: &mut Console, discord: Inject<Discord>) -> laravel::Result<u8> {
        let is_faked = match discord.is_faked() {
            Ok(flag) => flag,
            Err(err) => {
                console.error(format!("Discord testing fake error: {err}"));
                return Ok(1);
            }
        };

        if !discord.has_token() && !is_faked {
            console.error("You must set your Discord bot token (`DISCORD_BOT_TOKEN`) in your environment.");
            console.error(
                "View the README for more info: https://github.com/bowerbird-si/laravel-rust-discord#installation-and-configuration",
            );
            return Ok(1);
        }

        let already_added = console
            .confirm("Is the bot already added to your server?")
            .default(false)
            .await?;

        if !already_added {
            let raw_client_id = console.ask("What is your Discord app client ID?").await?;
            let client_id = match Snowflake::parse(raw_client_id.trim()) {
                Ok(id) => id,
                Err(err) => {
                    console.error(format!("Invalid Discord app client ID: {err}"));
                    return Ok(1);
                }
            };

            let invite_url = build_oauth_authorize_url(&client_id);
            console.warn(format!(
                "Add the bot to your server by visiting this link: {invite_url}"
            ));

            let should_continue = console.confirm("Continue?").default(true).await?;
            if !should_continue {
                return Ok(1);
            }
        }

        console.warn("Attempting to identify the bot with Discord's websocket gateway...");

        let resolution = match discord.get_gateway_or_default().await {
            Ok(res) => res,
            Err(err) => {
                console.error(format!("Discord configuration error: {err}"));
                return Ok(1);
            }
        };

        if resolution.used_fallback {
            console.warn(format!(
                "Could not get a websocket gateway address, defaulting to '{}'.",
                resolution.endpoint.safe_summary()
            ));
        }

        console.warn(format!(
            "Connecting to '{}'...",
            resolution.endpoint.safe_summary()
        ));

        match discord
            .identify_resolved(&resolution, &GatewayIdentifyProperties::default())
            .await
        {
            Ok(()) => {
                console.info("Your bot has been identified by Discord and can now send API requests!");
                Ok(0)
            }
            Err(err) => {
                console.error(format!(
                    "Discord responded with an error while trying to identify the bot: {err}"
                ));
                Ok(1)
            }
        }
    }
}
