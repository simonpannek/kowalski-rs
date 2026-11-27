use std::time::Duration;

use serenity::{
    builder::{CreateActionRow, CreateButton, CreateMessage, EditMessage},
    client::Context,
    model::{
        application::ButtonStyle,
        guild::Member,
        id::{ChannelId, GuildId},
        user::User,
    },
    prelude::Mentionable,
};

use crate::{
    config::Config,
    data,
    database::{client::Database, types::ModuleStatus},
    error::KowalskiError,
    utils::create_embed,
};

pub async fn guild_member_removal(
    ctx: &Context,
    guild_id: GuildId,
    user: User,
    _member_data: Option<Member>,
) -> Result<(), KowalskiError> {
    // Get config and database
    let (config, database) = data!(ctx, (Config, Database));

    // Get guild and user ids
    let guild_db_id = guild_id.get() as i64;
    let user_db_id = user.id.get() as i64;

    // Get guild status
    let status = database
        .client
        .query_opt(
            "
                SELECT status
                FROM modules
                WHERE guild = $1::BIGINT
                ",
            &[&guild_db_id],
        )
        .await?
        .map_or(ModuleStatus::default(), |row| row.get(0));

    // Check if the score module is enabled
    if status.score {
        // Select a random channel to send the message to
        let channel = {
            let row = database
                .client
                .query_opt(
                    "
                    SELECT channel FROM score_drops
                    WHERE guild = $1::BIGINT
                    OFFSET FLOOR(RANDOM() * (SELECT COUNT(*) FROM score_drops WHERE guild = $1::BIGINT))
                    LIMIT 1
                    ",
                    &[&guild_db_id],
                )
                .await?;

            row.map(|row| ChannelId::new(row.get::<_, i64>(0) as u64))
        };

        if let Some(channel) = channel {
            // Get the score of the user
            let (upvotes, downvotes) = {
                let row = database
                    .client
                    .query_one(
                        "
                        SELECT COUNT(*) FILTER (WHERE upvote) upvotes,
                        COUNT(*) FILTER (WHERE NOT upvote) downvotes
                        FROM score_reactions r
                        INNER JOIN score_emojis se ON r.guild = se.guild AND r.emoji = se.emoji
                        WHERE r.guild = $1::BIGINT AND user_to = $2::BIGINT
                        ",
                        &[&guild_db_id, &user_db_id],
                    )
                    .await?;

                let upvotes: Option<i64> = row.get(0);
                let downvotes: Option<i64> = row.get(1);

                (upvotes.unwrap_or_default(), downvotes.unwrap_or_default())
            };

            // Don't send a message if no upvotes and downvotes exist
            if matches!((upvotes, downvotes), (0, 0)) {
                return Ok(());
            }

            let title = format!(
                "User {} has dropped a score of **{}** [+{}, -{}]",
                user.name,
                upvotes - downvotes,
                upvotes,
                downvotes
            );

            // Create action row
            let row = CreateActionRow::Buttons(vec![CreateButton::new("pick up")
                .label("Pick up the score")
                .style(ButtonStyle::Primary)]);

            // Create embed
            let embed = create_embed(
                &title,
                &format!(
                    "Click the button to pick up the score of the user {}!",
                    user.mention()
                ),
            );

            // Send embed
            let mut message = channel
                .send_message(
                    &ctx.http,
                    CreateMessage::new().embed(embed).components(vec![row]),
                )
                .await?;

            let interaction = message
                .await_component_interaction(&ctx.shard)
                .timeout(Duration::from_secs(config.general.pickup_timeout))
                .await;

            match interaction {
                Some(interaction) => {
                    // Get interaction user id
                    let interaction_user_db_id =
                        database.get_user(guild_id, interaction.user.id).await?;

                    // Move the reactions to the other user
                    database
                        .client
                        .execute(
                            "
                            UPDATE score_reactions
                            SET user_to = $3::BIGINT, native = false
                            WHERE guild = $1::BIGINT AND user_to = $2::BIGINT
                            ",
                            &[&guild_db_id, &user_db_id, &interaction_user_db_id],
                        )
                        .await?;

                    let embed = create_embed(
                        &title,
                        &format!(
                            "The user {} has picked up the score of {}!",
                            interaction.user.mention(),
                            user.mention()
                        ),
                    );

                    message
                        .edit(
                            &ctx.http,
                            EditMessage::new().components(Vec::new()).embed(embed),
                        )
                        .await?;
                }
                None => {
                    let embed =
                        create_embed(&title, "No one has picked up the reactions in time :(");

                    message
                        .edit(
                            &ctx.http,
                            EditMessage::new().components(Vec::new()).embed(embed),
                        )
                        .await?;
                }
            };
        }
    }

    // If no drops take place/got picked up, just delete the user
    database
        .client
        .execute(
            "
                DELETE FROM users
                WHERE guild = $1::BIGINT AND \"user\" = $2::BIGINT
                ",
            &[&guild_db_id, &user_db_id],
        )
        .await?;

    Ok(())
}
