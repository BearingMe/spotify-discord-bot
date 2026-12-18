mod audio;
mod client;
mod commands;
mod voice;

pub(crate) use client::run;

use std::collections::HashSet;
use tokio::sync::mpsc::UnboundedSender;

pub(crate) struct DiscordConfig {
    token: String,
    guild_scope: Option<u64>,
    control_user_ids: HashSet<u64>,
}

impl DiscordConfig {
    /// Bundles the bot token, optional guild scope, and allowed controller user IDs.
    pub(crate) fn new(
        token: String,
        guild_scope: Option<u64>,
        control_user_ids: HashSet<u64>,
    ) -> Self {
        Self {
            token,
            guild_scope,
            control_user_ids,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum DiscordEvent {
    Connection(DiscordConnectionState),
    Activity(String),
    Voice(String),
    Error(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DiscordConnectionState {
    Connecting,
    Connected,
    Offline,
    Reconnecting,
}

/// Sends an activity message to the event channel, ignoring a closed receiver.
fn emit_activity(events: &UnboundedSender<DiscordEvent>, message: impl Into<String>) {
    let _ = events.send(DiscordEvent::Activity(message.into()));
}
