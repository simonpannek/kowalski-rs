#[cfg(feature = "nlp-model")]
use std::ops::Div;
use std::{str::FromStr, time::Duration};

use itertools::Itertools;
use linked_hash_map::LinkedHashMap;
use serde::de::{
    value::{BorrowedStrDeserializer, Error as ValueError},
    IntoDeserializer,
};
use serde::Deserialize;
#[cfg(feature = "nlp-model")]
use serenity::builder::GetMessages;
#[cfg(feature = "nlp-model")]
use serenity::model::id::{ChannelId, UserId};
use serenity::{
    builder::{
        CreateActionRow, CreateButton, CreateCommand, CreateCommandOption, CreateEmbed,
        CreateEmbedFooter, CreateInteractionResponse, CreateInteractionResponseMessage,
        EditInteractionResponse,
    },
    client::Context,
    model::{
        application::{ButtonStyle, CommandInteraction, ResolvedOption, ResolvedValue},
        channel::ChannelType,
        id::GuildId,
        Colour,
    },
};
use tracing::error;

use crate::{
    config::{Command, CommandOption, Config, Module, Value},
    database::types::ModuleStatus,
    error::KowalskiError,
    error::KowalskiError::DiscordApiError,
    strings::{ERR_CMD_ARGS_INVALID, ERR_CMD_CREATION, ERR_CMD_SEND_FAILURE},
};

#[macro_export]
macro_rules! data {
    ( $ctx:expr, ( $( $type:ty ),*) ) => {
        {
            let data = $ctx.data.read().await;

            (
                $(
                data.get::<$type>().unwrap().clone(),
                )*
            )
        }
    };
    ( $ctx:expr, $type:ty ) => {
        {
            let data = $ctx.data.read().await;

            data.get::<$type>().unwrap().clone()
        }
    };
}

#[macro_export]
macro_rules! pluralize {
    ($name:expr, $variable:expr) => {
        if $variable == 1 {
            format!("{} {}", $variable, $name)
        } else {
            format!("{} {}s", $variable, $name)
        }
    };
}

#[macro_export]
macro_rules! row_id {
    ($type:ty, $row:expr, $index:expr) => {
        <$type>::new($row.get::<_, i64>($index) as u64)
    };
}

pub enum InteractionResponse {
    Continue,
    Abort,
}

impl FromStr for InteractionResponse {
    type Err = KowalskiError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "continue" => Ok(InteractionResponse::Continue),
            "abort" => Ok(InteractionResponse::Abort),
            _ => Err(DiscordApiError(ERR_CMD_ARGS_INVALID.to_string())),
        }
    }
}

/// Send a embed response, waiting for confirmation.
pub async fn send_confirmation(
    ctx: &Context,
    command: &CommandInteraction,
    command_config: &Command,
    content: &str,
    timeout: Duration,
) -> Result<Option<InteractionResponse>, KowalskiError> {
    // Create the action row for the interaction
    let row = CreateActionRow::Buttons(vec![
        CreateButton::new("abort")
            .label("Abort")
            .style(ButtonStyle::Secondary),
        CreateButton::new("continue")
            .label("Continue")
            .style(ButtonStyle::Danger),
    ]);

    // Send the confirmation query
    send_response_complex(
        ctx,
        command,
        command_config,
        "Confirmation",
        content,
        |embed| embed.color(Colour::GOLD),
        vec![row],
    )
    .await?;

    // Get the message
    let message = command.get_response(&ctx.http).await?;
    // Get the interaction response
    let interaction = message
        .await_component_interaction(&ctx.shard)
        .author_id(command.user.id)
        .timeout(timeout)
        .await;

    let response = match interaction {
        Some(interaction) => Some(InteractionResponse::from_str(
            interaction.data.custom_id.as_str(),
        )?),
        _ => {
            send_response(
                ctx,
                command,
                command_config,
                "Timed out",
                "You took too long to respond :(",
            )
            .await?;

            None
        }
    };

    Ok(response)
}

/// Edit a simple embed response, only given the title and content.
pub async fn send_response(
    ctx: &Context,
    command: &CommandInteraction,
    command_config: &Command,
    title: &str,
    content: &str,
) -> Result<(), KowalskiError> {
    send_response_complex(
        ctx,
        command,
        command_config,
        title,
        content,
        |embed| embed,
        Vec::new(),
    )
    .await
}

/// Edit a embed response, given the title, content and a function further editing the embed.
pub async fn send_response_complex<F>(
    ctx: &Context,
    command: &CommandInteraction,
    command_config: &Command,
    title: &str,
    content: &str,
    update: F,
    action_rows: Vec<CreateActionRow>,
) -> Result<(), KowalskiError>
where
    F: FnOnce(CreateEmbed) -> CreateEmbed,
{
    let mut embed = create_embed(title, content).color(Colour::from((47, 49, 54)));

    // Add module to the footer if the command belongs to a module
    if let Some(module) = &command_config.module {
        embed = embed.footer(CreateEmbedFooter::new(format!("Module: {:?}", module)));
    }

    // Apply changed by the given function
    let embed = update(embed);

    edit_embed(ctx, command, embed, action_rows).await
}

/// Send a failure embed response, given the title and content.
pub async fn send_failure(ctx: &Context, command: &CommandInteraction, title: &str, content: &str) {
    let embed = create_embed(title, content).color(Colour::RED);

    // If a response exists already, edit the existing message, otherwise, send a new one
    let result = match command.get_response(&ctx.http).await {
        Ok(_) => edit_embed(ctx, command, embed, Vec::new()).await,
        Err(_) => send_embed(ctx, command, embed, Vec::new()).await,
    };

    // If we have failed once already, we only log the error without notifying the user
    if let Err(why) = result {
        error!("{}: {}", ERR_CMD_SEND_FAILURE, why);
    }
}

pub fn create_embed(title: &str, content: &str) -> CreateEmbed {
    CreateEmbed::new()
        .title(title.chars().take(256).join(""))
        .description(content)
}

async fn send_embed(
    ctx: &Context,
    command: &CommandInteraction,
    embed: CreateEmbed,
    action_rows: Vec<CreateActionRow>,
) -> Result<(), KowalskiError> {
    command
        .create_response(
            &ctx.http,
            CreateInteractionResponse::Message(
                CreateInteractionResponseMessage::new()
                    .embed(embed)
                    .components(action_rows),
            ),
        )
        .await?;

    Ok(())
}

async fn edit_embed(
    ctx: &Context,
    command: &CommandInteraction,
    embed: CreateEmbed,
    action_rows: Vec<CreateActionRow>,
) -> Result<(), KowalskiError> {
    command
        .edit_response(
            &ctx.http,
            EditInteractionResponse::new()
                .components(action_rows)
                .embed(embed),
        )
        .await?;

    Ok(())
}

/// Create a general command
pub fn create_command(name: &str, command_config: &Command) -> CreateCommand {
    let mut command = CreateCommand::new(name).description(&command_config.description);

    if let Some(permission) = command_config.permission {
        command = command.default_member_permissions(permission);
    }

    // Add options if there are any
    if let Some(options) = &command_config.options {
        let (required, unrequired): (
            LinkedHashMap<&String, &CommandOption>,
            LinkedHashMap<&String, &CommandOption>,
        ) = options
            .iter()
            .partition(|(_, option)| option.required.unwrap_or_default());

        // Add required options first
        for (name, option_config) in required {
            let option = create_option(name, option_config);
            command = command.add_option(option);
        }

        // Add unrequired options afterwards
        for (name, option_config) in unrequired {
            let option = create_option(name, option_config);
            command = command.add_option(option);
        }
    }

    command
}

/// Create a command belonging to a module.
pub async fn create_module_command(
    ctx: &Context,
    config: &Config,
    guild: GuildId,
    status: &ModuleStatus,
) {
    // Filter commands for the configuration of the current guild
    let filtered = config
        .commands
        .iter()
        .filter(|(_, options)| match &options.module {
            Some(module) => match module {
                Module::Owner => status.owner,
                Module::Utility => status.utility,
                Module::Score => status.score,
                Module::ReactionRoles => status.reaction_roles,
                Module::Analyze => status.analyze,
            },
            None => false,
        });

    // Add the commands
    let commands = filtered
        .map(|(name, options)| create_command(name, options))
        .collect();

    guild
        .set_commands(&ctx.http, commands)
        .await
        .expect(ERR_CMD_CREATION);
}

fn create_option(name: &str, option_config: &CommandOption) -> CreateCommandOption {
    // Discord removed the "default" flag for options, so `option_config.default` is ignored
    let mut option =
        CreateCommandOption::new(option_config.kind.into(), name, &option_config.description)
            .required(option_config.required.unwrap_or_default())
            .set_autocomplete(option_config.autocomplete.unwrap_or_default());

    // Add options if there are any
    if let Some(choices) = &option_config.choices {
        for choice in choices {
            option = match choice {
                Value::Int(int) => option.add_int_choice(int.to_string(), *int),
                Value::String(string) => option.add_string_choice(string, string),
            };
        }
    }

    // Add channel types if there are any
    if let Some(channel_types) = &option_config.channel_types {
        let channel_types = channel_types
            .iter()
            .map(|&channel_type| channel_type.into())
            .collect::<Vec<ChannelType>>();

        option = option.channel_types(channel_types);
    }

    // Add min value if it is set
    if let Some(min_value) = option_config.min_value {
        // serenity only takes unsigned integer bounds, negative bounds need the number variant
        option = match u64::try_from(min_value) {
            Ok(value) => option.min_int_value(value),
            Err(_) => option.min_number_value(min_value as f64),
        };
    }

    // Add max value if it is set
    if let Some(max_value) = option_config.max_value {
        // serenity only takes unsigned integer bounds, negative bounds need the number variant
        option = match u64::try_from(max_value) {
            Ok(value) => option.max_int_value(value),
            Err(_) => option.max_number_value(max_value as f64),
        };
    }

    // Add sub options if there are any
    if let Some(options) = &option_config.options {
        for (name, option_config) in options {
            let sub_option = create_option(name, option_config);
            option = option.add_sub_option(sub_option);
        }
    }

    option
}

/// Parse the name of a command argument given an index.
pub fn parse_arg_name<'a>(
    args: &[ResolvedOption<'a>],
    index: usize,
) -> Result<&'a str, KowalskiError> {
    let name = args.get(index).unwrap().name;

    Ok(name)
}

/// Parse a command argument given an index.
pub fn parse_arg<'a, T>(args: &[ResolvedOption<'a>], index: usize) -> Result<T, KowalskiError>
where
    T: Deserialize<'a>,
{
    let result: Result<T, ValueError> = match args.get(index).unwrap().value {
        ResolvedValue::String(string) => {
            T::deserialize(BorrowedStrDeserializer::<ValueError>::new(string))
        }
        ResolvedValue::Integer(int) => T::deserialize(int.into_deserializer()),
        ResolvedValue::Number(number) => T::deserialize(number.into_deserializer()),
        ResolvedValue::Boolean(boolean) => T::deserialize(boolean.into_deserializer()),
        _ => return Err(DiscordApiError(ERR_CMD_ARGS_INVALID.to_string())),
    };

    result.map_err(|_| DiscordApiError(ERR_CMD_ARGS_INVALID.to_string()))
}

/// Parse a command argument given an index and resolve it.
pub fn parse_arg_resolved<'a, 'b>(
    args: &'b [ResolvedOption<'a>],
    index: usize,
) -> Result<&'b ResolvedValue<'a>, KowalskiError> {
    match args.get(index) {
        Some(option) if !matches!(option.value, ResolvedValue::Unresolved(_)) => Ok(&option.value),
        _ => Err(DiscordApiError(ERR_CMD_ARGS_INVALID.to_string())),
    }
}

#[cfg(feature = "nlp-model")]
/// Get last messages of the current channel which are relevant for analysis
pub async fn get_relevant_messages(
    ctx: &Context,
    config: &Config,
    channel_id: ChannelId,
    user_id: Option<UserId>,
) -> Result<Vec<String>, KowalskiError> {
    // Get messages to analyze
    let messages = channel_id
        .messages(
            &ctx.http,
            GetMessages::new().limit(config.general.nlp_max_messages.min(100) as u8),
        )
        .await?;

    let messages = messages
        .iter()
        .rev()
        .filter(|message| !message.content.is_empty())
        .filter(|message| match user_id {
            Some(user_id) => message.author.id == user_id,
            None => true,
        })
        .enumerate()
        .group_by(|(i, _)| i.div(config.general.nlp_group_size))
        .into_iter()
        .map(|(_, messages)| {
            messages
                .map(|(_, message)| {
                    format!(
                        "{}: {}",
                        message.author.name,
                        message
                            .content
                            .chars()
                            .filter(|&char| char != ':')
                            .take(config.general.nlp_max_message_length)
                            .join("")
                    )
                })
                .join("\n")
        })
        .collect();

    Ok(messages)
}
