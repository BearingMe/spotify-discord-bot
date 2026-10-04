use serenity::{
    all::{
        CommandInteraction, CreateInteractionResponse, CreateInteractionResponseMessage,
        EditInteractionResponse,
    },
    prelude::Context,
};
use tracing::warn;

use super::{
    client::Handler,
    emit_activity,
    voice::{self, JoinOutcome, LeaveOutcome},
};

pub(super) async fn join_command(ctx: &Context, command: &CommandInteraction, handler: &Handler) {
    if let Err(error) = command.defer_ephemeral(&ctx.http).await {
        warn!(error = %format_interaction_error_chain(&error, &command.token), "Failed to acknowledge /join interaction");
        return;
    }

    let (guild_id, channel_id) = match voice::caller_voice_channel(ctx, command) {
        Ok(channel) => channel,
        Err(reason) => {
            warn!(guild_id = ?command.guild_id, user_id = %command.user.id, %reason, "Could not resolve /join caller's voice channel");
            emit_activity(
                &handler.events,
                format!("/join could not read caller voice state: {reason}"),
            );
            edit_reply(
                ctx,
                command,
                "I can't see your voice-channel state yet. Rejoin the channel and try `/join` again.",
            )
            .await;
            return;
        }
    };

    match voice::join(
        &handler.voice,
        ctx,
        guild_id,
        channel_id,
        command.user.id,
        &handler.audio_bridge,
        &handler.events,
    )
    .await
    {
        JoinOutcome::Unavailable => {
            edit_reply(ctx, command, "Voice support is unavailable right now.").await;
        }
        JoinOutcome::Conflict(error) => edit_reply(ctx, command, error.to_string()).await,
        JoinOutcome::PreflightDenied(error) => {
            edit_reply(
                ctx,
                command,
                format!("I can't join that channel: {error:#}"),
            )
            .await;
        }
        JoinOutcome::Failed(error) => {
            edit_reply(
                ctx,
                command,
                format!("Couldn't join voice channel: {error}"),
            )
            .await;
        }
        JoinOutcome::Joined(can_speak) => {
            let status = if can_speak == Some(false) {
                "I joined, but I don't have Speak permission, so audio will be silent.".to_owned()
            } else if handler.provider.is_connected() {
                format!(
                    "{} is connected. Select it in its app to start playback.",
                    handler.provider.name()
                )
            } else {
                format!(
                    "Joined. {} is waiting; an authorized controller must run `/pair` before selecting it in Spotify.",
                    handler.provider.name()
                )
            };
            edit_reply(ctx, command, format!("Joined <#{channel_id}>. {status}")).await;
        }
    }
}

pub(super) async fn leave_command(ctx: &Context, command: &CommandInteraction, handler: &Handler) {
    if let Err(error) = command.defer_ephemeral(&ctx.http).await {
        warn!(error = %format_interaction_error_chain(&error, &command.token), "Failed to acknowledge /leave interaction");
        return;
    }

    let (guild_id, channel_id) = match voice::caller_voice_channel(ctx, command) {
        Ok(channel) => channel,
        Err(reason) => {
            warn!(guild_id = ?command.guild_id, user_id = %command.user.id, %reason, "Could not resolve /leave caller's voice channel");
            edit_reply(
                ctx,
                command,
                "Join the bot's voice channel before using `/leave`.",
            )
            .await;
            return;
        }
    };

    match voice::leave(
        &handler.voice,
        ctx,
        guild_id,
        channel_id,
        &handler.audio_bridge,
        &handler.events,
    )
    .await
    {
        LeaveOutcome::Left => {
            edit_reply(ctx, command, "Stopped audio and left the voice channel.").await;
        }
        LeaveOutcome::Unavailable => {
            edit_reply(ctx, command, "Voice support is unavailable right now.").await;
        }
        LeaveOutcome::NotOwner => {
            edit_reply(
                ctx,
                command,
                "Use `/leave` from the voice channel currently served by the bot.",
            )
            .await;
        }
        LeaveOutcome::Failed(error) => {
            edit_reply(
                ctx,
                command,
                format!("Couldn't leave voice channel: {error}"),
            )
            .await;
        }
    }
}

pub(super) async fn status_command(ctx: &Context, command: &CommandInteraction, handler: &Handler) {
    let Some(guild_id) = command.guild_id else {
        reply(ctx, command, "This command only works in a server.").await;
        return;
    };
    let Some(manager) = songbird::get(ctx).await else {
        reply(ctx, command, "Voice support is unavailable right now.").await;
        return;
    };

    let voice_status = match voice::active_channel(&manager, guild_id).await {
        Some(channel_id) => format!("Connected to <#{channel_id}>."),
        None => "Not connected to a voice channel.".to_owned(),
    };
    let provider_status = if handler.provider.is_connected() {
        format!(
            "{} is connected; choose its device in the provider app.",
            handler.provider.name()
        )
    } else {
        format!(
            "{} is waiting; an authorized controller must run `/pair` before selecting it in Spotify.",
            handler.provider.name()
        )
    };
    reply(ctx, command, format!("{voice_status} {provider_status}")).await;
}

pub(super) async fn pair_command(ctx: &Context, command: &CommandInteraction, handler: &Handler) {
    let message = if handler.provider.authorize_pairing() {
        "Spotify pairing is authorized for 60 seconds. Select the receiver in Spotify now; this authorization can be used once."
    } else {
        "This audio provider does not support pairing authorization."
    };
    reply(ctx, command, message).await;
}

pub(super) async fn reply(ctx: &Context, command: &CommandInteraction, content: impl Into<String>) {
    if let Err(err) = command
        .create_response(
            &ctx.http,
            CreateInteractionResponse::Message(
                CreateInteractionResponseMessage::new()
                    .content(content)
                    .ephemeral(true),
            ),
        )
        .await
    {
        warn!(error = %format_interaction_error_chain(&err, &command.token), "Failed to send slash-command response");
    }
}

async fn edit_reply(ctx: &Context, command: &CommandInteraction, content: impl Into<String>) {
    if let Err(err) = command
        .edit_response(&ctx.http, EditInteractionResponse::new().content(content))
        .await
    {
        warn!(error = %format_interaction_error_chain(&err, &command.token), "Failed to update slash-command response");
    }
}

fn format_interaction_error_chain(
    error: &(dyn std::error::Error + 'static),
    interaction_token: &str,
) -> String {
    let chain = crate::platform::format_error_chain(error);
    if interaction_token.is_empty() {
        chain
    } else {
        chain.replace(interaction_token, "[REDACTED]")
    }
}

#[cfg(test)]
mod tests {
    use std::fmt;

    use super::format_interaction_error_chain;

    #[derive(Debug)]
    struct FakeTransportError(String);

    impl fmt::Display for FakeTransportError {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str(&self.0)
        }
    }

    impl std::error::Error for FakeTransportError {}

    #[test]
    fn interaction_error_chain_redacts_token_and_keeps_transport_details() {
        let token = "fake-interaction-token";
        let error = FakeTransportError(format!(
            "request to https://discord.com/api/v10/interactions/123/{token}/callback timed out"
        ));

        let formatted = format_interaction_error_chain(&error, token);

        assert!(!formatted.contains(token));
        assert!(formatted.contains("[REDACTED]"));
        assert!(formatted.contains("timed out"));
    }

    #[test]
    fn empty_interaction_token_does_not_modify_error_message() {
        let error = FakeTransportError("HTTP request failed".to_owned());

        assert_eq!(
            format_interaction_error_chain(&error, ""),
            "HTTP request failed"
        );
    }
}
