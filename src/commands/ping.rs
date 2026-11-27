use serenity::{client::Context, model::application::CommandInteraction};

use crate::{config::Command, error::KowalskiError, utils::send_response};

pub async fn execute(
    ctx: &Context,
    command: &CommandInteraction,
    command_config: &Command,
) -> Result<(), KowalskiError> {
    send_response(&ctx, &command, command_config, "Pong!", "I am listening 🐧").await
}
