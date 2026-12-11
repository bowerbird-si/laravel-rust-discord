//! Quick start: the README shows this program, and CI builds and runs it.

use laravel_rust_discord::DiscordMessage;
use serde_json::json;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let message = DiscordMessage::create("Deployment **v1.0.0** is live!")
        .embed(json!({
            "title": "Release v1.0.0",
            "url": "https://example.com/releases/v1.0.0",
            "color": 5_814_783,
        }))
        .components(vec![json!({
            "type": 1,
            "components": [{
                "type": 2,
                "label": "View Release",
                "style": 5,
                "url": "https://example.com/releases/v1.0.0",
            }]
        })]);

    let json = serde_json::to_string_pretty(&message.to_payload())?;
    println!("{json}");

    Ok(())
}
