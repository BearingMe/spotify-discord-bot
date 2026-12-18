use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

use tokio::sync::watch;

#[derive(Clone, Debug)]
pub struct AppStatus {
    pub phase: String,
    pub discord: String,
    pub provider: String,
    pub voice: String,
    pub error: Option<String>,
    pub activity: VecDeque<String>,
}

impl Default for AppStatus {
    /// Start in the stopped state with no activity.
    fn default() -> Self {
        Self {
            phase: "Stopped".to_owned(),
            discord: "Offline".to_owned(),
            provider: "Stopped".to_owned(),
            voice: "Not connected".to_owned(),
            error: None,
            activity: VecDeque::new(),
        }
    }
}

#[derive(Clone)]
pub struct StatusReporter {
    state: Arc<Mutex<AppStatus>>,
    sender: watch::Sender<AppStatus>,
}

impl StatusReporter {
    /// Create a reporter that publishes status through the given watch sender.
    pub fn new(sender: watch::Sender<AppStatus>) -> Self {
        let initial = AppStatus::default();
        sender.send_replace(initial.clone());
        Self {
            state: Arc::new(Mutex::new(initial)),
            sender,
        }
    }

    /// Apply a change to the shared status and publish a copy to subscribers.
    fn update(&self, update: impl FnOnce(&mut AppStatus)) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        update(&mut state);
        self.sender.send_replace(state.clone());
    }

    /// Set the high-level phase, such as Starting or Running.
    pub fn set_phase(&self, phase: impl Into<String>) {
        let phase = phase.into();
        self.update(|status| status.phase = phase);
    }

    /// Set or clear the current error message.
    pub fn set_error(&self, error: Option<String>) {
        self.update(|status| status.error = error);
    }

    /// Append an activity message, keeping only the most recent eight.
    pub fn event(&self, message: impl Into<String>) {
        let message = message.into();
        self.update(|status| {
            status.activity.push_back(message);
            while status.activity.len() > 8 {
                status.activity.pop_front();
            }
        });
    }

    /// Set the Discord connection status text.
    pub fn set_discord(&self, discord: impl Into<String>) {
        let discord = discord.into();
        self.update(|status| status.discord = discord);
    }

    /// Set the audio provider status text.
    pub fn set_provider(&self, provider: impl Into<String>) {
        let provider = provider.into();
        self.update(|status| status.provider = provider);
    }

    /// Set the voice channel status text.
    pub fn set_voice(&self, voice: impl Into<String>) {
        let voice = voice.into();
        self.update(|status| status.voice = voice);
    }
}
