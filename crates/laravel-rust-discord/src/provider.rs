//! Service provider registering Discord configuration, the [`Discord`] singleton, and
//! the `discord:setup` console command.
//!
//! PHP: `NotificationChannels\Discord\DiscordServiceProvider`.

use laravel::config::{Config, Env};
use laravel::container::{Container, Registrar};
use laravel::foundation::ServiceProvider;

use crate::{Discord, DiscordConfig, SetupCommand};

/// Registers [`DiscordConfig`], the [`Discord`] service singleton, and the `discord:setup`
/// console command, validating configuration on application boot.
///
/// ```
/// use laravel::Application;
/// use laravel_rust_discord::DiscordServiceProvider;
///
/// let _builder = Application::configure().with_providers(|providers| {
///     providers.add(DiscordServiceProvider::new());
/// });
/// ```
///
/// In production (`APP_ENV=production`), the application refuses to boot without a valid
/// `DISCORD_BOT_TOKEN`. Outside production, the application boots without a token and reports
/// a missing-token error only when sending or running `discord:setup`.
#[derive(Debug, Clone, Copy, Default)]
#[non_exhaustive]
pub struct DiscordServiceProvider;

impl DiscordServiceProvider {
    /// Creates a new [`DiscordServiceProvider`].
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl ServiceProvider for DiscordServiceProvider {
    fn config(&self, config: &mut Config, env: &Env) {
        config.discover(env!("CARGO_CRATE_NAME"), env);
    }

    fn register(&self, app: &mut Registrar) {
        app.commands().add::<SetupCommand>();
        app.singleton(|app: Container| async move {
            let config = app.config().section::<DiscordConfig>().clone();
            Ok(Discord::from_config(&config))
        });
    }

    async fn boot(&self, app: &Container) -> laravel::Result<()> {
        let production = app.config().app.env.is_production();
        let discord = app.resolve::<Discord>().await?;

        app.config()
            .section::<DiscordConfig>()
            .validate()
            .and_then(|()| discord.check(production))
            .map_err(|err| laravel::abort_with(500, err.to_string()))
    }
}
