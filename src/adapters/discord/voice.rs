use std::sync::Arc;

use serenity::{
    all::{ChannelId, CommandInteraction, GuildId, Permissions},
    prelude::Context,
};
use thiserror::Error;
use tokio::sync::{Mutex, mpsc::UnboundedSender, watch};
use tracing::{info, warn};

use crate::modules::audio::AudioBridge;

use super::{DiscordEvent, audio::pcm_input, emit_activity};

#[derive(Debug, Error, PartialEq, Eq)]
pub(super) enum VoiceError {
    #[error("interaction is not in a server")]
    NotInServer,
    #[error("server is not in the guild cache")]
    ServerNotCached,
    #[error("user voice state is not in the guild cache")]
    UserVoiceStateNotCached,
    #[error("user is not connected to a voice channel")]
    UserNotInVoiceChannel,
    #[error("I'm already serving <#{channel_id}>. Use `/leave` there first.")]
    AlreadyServingChannel { channel_id: ChannelId },
    #[error("I'm already in <#{channel_id}>. Use `/leave` there first.")]
    AlreadyInChannel { channel_id: ChannelId },
    #[error(
        "the bot is missing {permissions} permission in that voice channel; ask a server admin to allow it for the bot or its role"
    )]
    MissingPermissions { permissions: String },
    #[error(
        "the voice channel appears to be at capacity ({occupants}/{limit}); free a slot or grant the bot Move Members permission"
    )]
    ChannelFull { occupants: usize, limit: u32 },
}

type VoiceResult<T> = std::result::Result<T, VoiceError>;

#[derive(Clone, Copy, PartialEq, Eq)]
struct VoiceOwner {
    guild_id: GuildId,
    channel_id: ChannelId,
}

#[derive(Clone)]
pub(super) struct VoiceState {
    owner: Arc<Mutex<Option<VoiceOwner>>>,
    operation: Arc<Mutex<()>>,
}

impl VoiceState {
    /// Creates an empty voice state with no owner and no operation in progress.
    pub(super) fn new() -> Self {
        Self {
            owner: Arc::new(Mutex::new(None)),
            operation: Arc::new(Mutex::new(())),
        }
    }
}

pub(super) enum JoinOutcome {
    Joined(Option<bool>),
    Unavailable,
    Conflict(VoiceError),
    PreflightDenied(VoiceError),
    Failed(String),
}

pub(super) enum LeaveOutcome {
    Left,
    Unavailable,
    NotOwner,
    Failed(String),
}

/// Finds the guild and voice channel the command's caller is currently in.
pub(super) fn caller_voice_channel(
    ctx: &Context,
    command: &CommandInteraction,
) -> VoiceResult<(GuildId, ChannelId)> {
    let guild_id = command.guild_id.ok_or(VoiceError::NotInServer)?;
    let guild = ctx
        .cache
        .guild(guild_id)
        .ok_or(VoiceError::ServerNotCached)?;
    let voice_state = guild
        .voice_states
        .get(&command.user.id)
        .ok_or(VoiceError::UserVoiceStateNotCached)?;
    let channel_id = voice_state
        .channel_id
        .ok_or(VoiceError::UserNotInVoiceChannel)?;
    Ok((guild_id, channel_id))
}

/// Joins the caller's voice channel after preflight and conflict checks.
pub(super) async fn join(
    state: &VoiceState,
    ctx: &Context,
    guild_id: GuildId,
    channel_id: ChannelId,
    caller_id: serenity::all::UserId,
    audio_bridge: &Arc<AudioBridge>,
    events: &UnboundedSender<DiscordEvent>,
) -> JoinOutcome {
    let Some(manager) = songbird::get(ctx).await else {
        return JoinOutcome::Unavailable;
    };
    let can_speak = match preflight_voice_channel(ctx, guild_id, channel_id, events).await {
        Ok(can_speak) => can_speak,
        Err(err) => {
            emit_activity(events, format!("Voice preflight denied join: {err}"));
            return JoinOutcome::PreflightDenied(err);
        }
    };

    // Serialize voice commands separately from owner state. Do not hold the
    // owner mutex during Songbird's network handshake or the interaction reply.
    let _operation = state.operation.lock().await;
    clear_stale_owner(&manager, state, audio_bridge).await;
    let conflict = {
        let active = *state.owner.lock().await;
        if let Some(active) = active
            && active
                != (VoiceOwner {
                    guild_id,
                    channel_id,
                })
        {
            Some(VoiceError::AlreadyServingChannel {
                channel_id: active.channel_id,
            })
        } else if let Some(active_channel) = active_channel(&manager, guild_id).await
            && active_channel != channel_id
        {
            Some(VoiceError::AlreadyInChannel {
                channel_id: active_channel,
            })
        } else {
            None
        }
    };
    if let Some(message) = conflict {
        return JoinOutcome::Conflict(message);
    }

    info!(%guild_id, caller_id = %caller_id, %channel_id, "Requesting Discord voice connection");
    emit_activity(
        events,
        format!("Requesting Discord voice join for channel {channel_id}"),
    );
    match manager.join(guild_id, channel_id).await {
        Ok(call) => {
            audio_bridge.detach();
            let reader = audio_bridge.attach();
            let input = pcm_input(reader);
            call.lock().await.play_only_input(input);
            *state.owner.lock().await = Some(VoiceOwner {
                guild_id,
                channel_id,
            });
            let _ = events.send(DiscordEvent::Voice(format!("Channel {channel_id}")));
            emit_activity(events, format!("Joined voice channel {channel_id}"));
            info!(%guild_id, %channel_id, "Connected to Discord voice channel");
            JoinOutcome::Joined(can_speak)
        }
        Err(err) => {
            let gateway_response_timeout = err.should_leave_server();
            warn!(error = %crate::platform::format_error_chain(&err), %guild_id, %channel_id, gateway_response_timeout, "Discord voice connection failed");
            emit_activity(events, format!("Discord voice join failed: {err}"));
            if gateway_response_timeout {
                emit_activity(
                    events,
                    "Discord did not return both voice gateway updates; inspect permission and capacity preflight above",
                );
            }
            if let Err(cleanup_err) = manager.remove(guild_id).await {
                warn!(error = %crate::platform::format_error_chain(&cleanup_err), %guild_id, "Failed to clean up after Discord voice connection failure");
            }
            JoinOutcome::Failed(err.to_string())
        }
    }
}

/// Leaves the voice channel if this voice state owns it.
pub(super) async fn leave(
    state: &VoiceState,
    ctx: &Context,
    guild_id: GuildId,
    channel_id: ChannelId,
    audio_bridge: &AudioBridge,
    events: &UnboundedSender<DiscordEvent>,
) -> LeaveOutcome {
    let Some(manager) = songbird::get(ctx).await else {
        return LeaveOutcome::Unavailable;
    };

    let _operation = state.operation.lock().await;
    clear_stale_owner(&manager, state, audio_bridge).await;
    let owns_channel = *state.owner.lock().await
        == Some(VoiceOwner {
            guild_id,
            channel_id,
        });
    if !owns_channel {
        return LeaveOutcome::NotOwner;
    }

    match manager.remove(guild_id).await {
        Ok(()) => {
            audio_bridge.detach();
            {
                let mut owner = state.owner.lock().await;
                if *owner
                    == Some(VoiceOwner {
                        guild_id,
                        channel_id,
                    })
                {
                    *owner = None;
                }
            }
            let _ = events.send(DiscordEvent::Voice("Not connected".to_owned()));
            emit_activity(events, "Left voice channel");
            LeaveOutcome::Left
        }
        Err(err) => {
            warn!(error = %crate::platform::format_error_chain(&err), %guild_id, %channel_id, "Discord voice leave failed");
            emit_activity(events, format!("Discord voice leave failed: {err}"));
            LeaveOutcome::Failed(err.to_string())
        }
    }
}

/// Returns the voice channel Songbird currently has for the guild, if any.
pub(super) async fn active_channel(
    manager: &songbird::Songbird,
    guild_id: GuildId,
) -> Option<ChannelId> {
    let call = manager.get(guild_id)?;
    call.lock()
        .await
        .current_channel()
        .map(|channel_id| ChannelId::new(channel_id.0.get()))
}

/// Drops the recorded owner when Songbird no longer has the bot in that channel.
async fn clear_stale_owner(
    manager: &songbird::Songbird,
    state: &VoiceState,
    audio_bridge: &AudioBridge,
) {
    let Some(active) = *state.owner.lock().await else {
        return;
    };
    if active_channel(manager, active.guild_id).await != Some(active.channel_id) {
        if manager.get(active.guild_id).is_some()
            && let Err(err) = manager.remove(active.guild_id).await
        {
            warn!(error = %crate::platform::format_error_chain(&err), guild_id = %active.guild_id, "Failed to remove stale Discord voice connection");
        }
        let mut owner = state.owner.lock().await;
        if *owner == Some(active) {
            audio_bridge.detach();
            *owner = None;
        }
    }
}

/// Clears ownership and cleans up Songbird when the bot leaves or moves channels.
pub(super) async fn on_bot_voice_state_update(
    ctx: &Context,
    guild_id: GuildId,
    channel_id: Option<ChannelId>,
    state: &VoiceState,
    audio_bridge: &AudioBridge,
    events: &UnboundedSender<DiscordEvent>,
) {
    info!(%guild_id, channel_id = ?channel_id, "Discord bot voice-state update received");
    emit_activity(
        events,
        match channel_id {
            Some(channel_id) => format!("Discord placed bot in channel {channel_id}"),
            None => "Discord reports bot left voice".to_owned(),
        },
    );

    let cleared_owner = {
        let mut owner = state.owner.lock().await;
        if owner.is_some_and(|active| {
            active.guild_id == guild_id && channel_id != Some(active.channel_id)
        }) {
            let previous = *owner;
            *owner = None;
            previous
        } else {
            None
        }
    };

    if let Some(previous) = cleared_owner {
        audio_bridge.detach();
        let _ = events.send(DiscordEvent::Voice("Not connected".to_owned()));
        emit_activity(events, "Bot left its voice channel");
        warn!(%guild_id, old_channel_id = %previous.channel_id, new_channel_id = ?channel_id, "Bot left or was moved from its managed voice channel");

        if let Some(manager) = songbird::get(ctx).await {
            let operation = state.operation.clone();
            tokio::spawn(async move {
                let _operation = operation.lock().await;
                if manager.get(guild_id).is_some()
                    && let Err(err) = manager.remove(guild_id).await
                {
                    warn!(error = %crate::platform::format_error_chain(&err), %guild_id, "Failed to clean up the old Discord voice connection");
                }
            });
        }
    }
}

/// Replays provider audio after each discontinuity until shutdown or stop.
pub(super) async fn route_discontinuities(
    mut discontinuities: watch::Receiver<u64>,
    mut context: watch::Receiver<Option<Context>>,
    audio_bridge: Arc<AudioBridge>,
    voice: VoiceState,
    mut shutdown: watch::Receiver<bool>,
    mut stop: watch::Receiver<bool>,
) {
    let mut context_sender_closed = false;
    let mut discontinuities_closed = false;
    let mut last_generation = *discontinuities.borrow_and_update();
    let mut pending_discontinuity = last_generation != 0;

    loop {
        if pending_discontinuity {
            let ready_context = context.borrow_and_update().clone();
            if let Some(ready_context) = ready_context {
                pending_discontinuity = false;
                replace_provider_audio(&ready_context, &audio_bridge, &voice).await;
                continue;
            }
        }

        tokio::select! {
            changed = discontinuities.changed(), if !discontinuities_closed => {
                if changed.is_err() {
                    discontinuities_closed = true;
                } else {
                    let generation = *discontinuities.borrow_and_update();
                    if generation != last_generation {
                        last_generation = generation;
                        pending_discontinuity = true;
                    }
                }
            }
            changed = context.changed(), if pending_discontinuity && !context_sender_closed => {
                if changed.is_err() {
                    context_sender_closed = true;
                }
            }
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow_and_update() {
                    return;
                }
            }
            changed = stop.changed() => {
                if changed.is_err() || *stop.borrow_and_update() {
                    return;
                }
            }
        }
    }
}

/// Replaces the active voice input with a fresh provider audio reader.
async fn replace_provider_audio(
    context: &Context,
    audio_bridge: &Arc<AudioBridge>,
    voice: &VoiceState,
) {
    let Some(owner) = *voice.owner.lock().await else {
        return;
    };
    if !audio_bridge.is_attached() {
        return;
    }

    let Some(manager) = songbird::get(context).await else {
        return;
    };
    if active_channel(&manager, owner.guild_id).await != Some(owner.channel_id) {
        return;
    }
    let Some(call) = manager.get(owner.guild_id) else {
        return;
    };

    // Replacing the whole input discards bytes already read by Songbird's decoder.
    let reader = audio_bridge.attach();
    let input = pcm_input(reader);
    call.lock().await.play_only_input(input);
}

/// Checks bot permissions and capacity for a channel before joining it.
async fn preflight_voice_channel(
    ctx: &Context,
    guild_id: GuildId,
    channel_id: ChannelId,
    events: &UnboundedSender<DiscordEvent>,
) -> VoiceResult<Option<bool>> {
    let bot_id = ctx.cache.current_user().id;
    let member = match guild_id.member(&ctx.http, bot_id).await {
        Ok(member) => member,
        Err(err) => {
            warn!(error = %crate::platform::format_error_chain(&err), %guild_id, %channel_id, "Cannot fetch bot membership to calculate voice permissions");
            emit_activity(
                events,
                "Could not calculate bot voice permissions; attempting the Discord join anyway",
            );
            return Ok(None);
        }
    };

    let Some(guild) = ctx.cache.guild(guild_id) else {
        warn!(%guild_id, %channel_id, "Cannot preflight voice permissions because the server is not cached");
        emit_activity(
            events,
            "Could not inspect voice permissions; attempting the Discord join anyway",
        );
        return Ok(None);
    };
    let Some(channel) = guild.channels.get(&channel_id) else {
        warn!(%guild_id, %channel_id, "Cannot preflight voice permissions because the channel is not cached");
        emit_activity(
            events,
            "Could not inspect voice-channel permissions; attempting the Discord join anyway",
        );
        return Ok(None);
    };
    let permissions = guild.user_permissions_in(channel, &member);
    let can_view_channel = permissions.contains(Permissions::VIEW_CHANNEL);
    let can_connect = permissions.contains(Permissions::CONNECT);
    let can_speak = permissions.contains(Permissions::SPEAK);
    let can_move_members = permissions.contains(Permissions::MOVE_MEMBERS);
    let occupants = guild
        .voice_states
        .values()
        .filter(|state| state.channel_id == Some(channel_id))
        .count();
    let user_limit = channel.user_limit.filter(|limit| *limit > 0);
    let bot_already_in_channel = guild
        .voice_states
        .get(&bot_id)
        .is_some_and(|state| state.channel_id == Some(channel_id));

    info!(
        %guild_id,
        %channel_id,
        can_view_channel,
        can_connect,
        can_speak,
        occupants,
        user_limit = ?user_limit,
        "Calculated bot voice-channel permissions and cached occupancy"
    );

    if let Some(error) = missing_permissions_error(can_view_channel, can_connect) {
        let VoiceError::MissingPermissions { permissions } = &error else {
            unreachable!("missing permission helper returns only a permission error");
        };
        let missing = permissions.split(" and ").collect::<Vec<_>>();
        warn!(%guild_id, %channel_id, missing_permissions = ?missing, "Bot lacks required voice-channel permissions");
        emit_activity(events, format!("Voice preflight: missing {permissions}"));
        return Err(error);
    }

    if !can_speak {
        warn!(%guild_id, %channel_id, "Bot can connect but lacks Speak permission");
        emit_activity(
            events,
            "Bot lacks Speak permission; voice connection may be silent",
        );
    }

    if let Some(error) = channel_full_error(
        occupants,
        user_limit,
        bot_already_in_channel,
        can_move_members,
    ) {
        let VoiceError::ChannelFull { occupants, limit } = &error else {
            unreachable!("capacity helper returns only a full-channel error");
        };
        warn!(%guild_id, %channel_id, occupants, limit, "Voice channel appears to be at capacity");
        emit_activity(
            events,
            format!("Voice preflight: channel appears full ({occupants}/{limit})"),
        );
        return Err(error);
    }

    Ok(Some(can_speak))
}

/// Lists the join permissions the bot is missing.
fn missing_join_permissions(can_view_channel: bool, can_connect: bool) -> Vec<&'static str> {
    let mut missing = Vec::new();
    if !can_view_channel {
        missing.push("View Channel");
    }
    if !can_connect {
        missing.push("Connect");
    }
    missing
}

/// Builds a missing-permissions error, or None when nothing is missing.
fn missing_permissions_error(can_view_channel: bool, can_connect: bool) -> Option<VoiceError> {
    let missing = missing_join_permissions(can_view_channel, can_connect);
    (!missing.is_empty()).then(|| VoiceError::MissingPermissions {
        permissions: missing.join(" and "),
    })
}

/// Tells whether a channel has no room left for the bot to join.
fn voice_channel_is_full(
    occupants: usize,
    user_limit: Option<u32>,
    bot_already_in_channel: bool,
    can_move_members: bool,
) -> bool {
    !bot_already_in_channel
        && !can_move_members
        && user_limit
            .filter(|limit| *limit > 0)
            .is_some_and(|limit| occupants >= limit as usize)
}

/// Builds a channel-full error when voice_channel_is_full holds.
fn channel_full_error(
    occupants: usize,
    user_limit: Option<u32>,
    bot_already_in_channel: bool,
    can_move_members: bool,
) -> Option<VoiceError> {
    voice_channel_is_full(
        occupants,
        user_limit,
        bot_already_in_channel,
        can_move_members,
    )
    .then(|| VoiceError::ChannelFull {
        occupants,
        limit: user_limit.expect("full channels have a positive limit"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;

    #[rstest]
    #[case::all_required_permissions(true, true, &[])]
    #[case::view_permission_missing(false, true, &["View Channel"])]
    #[case::connect_permission_missing(true, false, &["Connect"])]
    #[case::both_permissions_missing(
        false,
        false,
        &["View Channel", "Connect"]
    )]
    fn join_preflight_reports_required_permissions(
        #[case] can_view_channel: bool,
        #[case] can_connect: bool,
        #[case] expected: &[&str],
    ) {
        assert_eq!(
            missing_join_permissions(can_view_channel, can_connect),
            expected
        );
    }

    #[test]
    fn missing_permission_failure_is_typed_and_keeps_the_user_message() {
        let error = missing_permissions_error(false, false).unwrap();
        assert_eq!(
            error,
            VoiceError::MissingPermissions {
                permissions: "View Channel and Connect".to_owned()
            }
        );
        assert_eq!(
            error.to_string(),
            "the bot is missing View Channel and Connect permission in that voice channel; ask a server admin to allow it for the bot or its role"
        );
    }

    #[rstest]
    #[case::at_capacity(5, Some(5), false, false, true)]
    #[case::below_capacity(4, Some(5), false, false, false)]
    #[case::bot_already_in_channel(5, Some(5), true, false, false)]
    #[case::can_move_members(5, Some(5), false, true, false)]
    #[case::unlimited_zero_limit(50, Some(0), false, false, false)]
    #[case::no_limit(50, None, false, false, false)]
    fn capacity_preflight_accounts_for_existing_bot_and_move_permission(
        #[case] occupants: usize,
        #[case] user_limit: Option<u32>,
        #[case] bot_already_in_channel: bool,
        #[case] can_move_members: bool,
        #[case] expected_full: bool,
    ) {
        assert_eq!(
            voice_channel_is_full(
                occupants,
                user_limit,
                bot_already_in_channel,
                can_move_members
            ),
            expected_full
        );
    }

    #[test]
    fn full_channel_failure_is_typed_with_capacity_details() {
        let error = channel_full_error(5, Some(5), false, false).unwrap();
        assert_eq!(
            error,
            VoiceError::ChannelFull {
                occupants: 5,
                limit: 5,
            }
        );
        assert_eq!(
            error.to_string(),
            "the voice channel appears to be at capacity (5/5); free a slot or grant the bot Move Members permission"
        );
    }
}
