use std::{sync::Arc, time::Duration};

use anyhow::{Context as _, Result};
use librespot_connect::{ConnectConfig, Spirc};
use librespot_core::{Session, SessionConfig, cache::Cache};
use librespot_discovery::Credentials;
use librespot_playback::{
    config::PlayerConfig,
    mixer::{self, MixerConfig},
    player::{Player, PlayerEvent},
};
use tokio::sync::mpsc::UnboundedSender;
use tracing::info;

use crate::modules::audio::{AudioBridge, ProviderEvent};

use super::sink::SpotifySink;

/// Format a duration as minutes and seconds (`m:ss`).
fn format_duration(duration: Duration) -> String {
    let total_seconds = duration.as_secs();
    format!("{}:{:02}", total_seconds / 60, total_seconds % 60)
}

/// Start a Spotify Connect session, player and controller for this device.
pub(super) async fn start_spirc(
    credentials: Credentials,
    session_config: SessionConfig,
    cache: Cache,
    audio_bridge: Arc<AudioBridge>,
    events: UnboundedSender<ProviderEvent>,
    device_name: String,
) -> Result<(
    Spirc,
    impl std::future::Future<Output = ()> + Send + 'static,
)> {
    let session = Session::new(session_config, Some(cache));
    let mixer_builder = mixer::find(None).context("librespot has no software mixer")?;
    let mixer = mixer_builder(MixerConfig::default())?;
    let sink_bridge = audio_bridge.clone();
    let player = Player::new(
        PlayerConfig::default(),
        session.clone(),
        mixer.get_soft_volume(),
        move || Box::new(SpotifySink::new(sink_bridge.clone())),
    );
    let mut player_events = player.get_player_event_channel();
    let seek_bridge = audio_bridge.clone();
    let provider_events = events;
    tokio::spawn(async move {
        while let Some(event) = player_events.recv().await {
            if let PlayerEvent::Seeked { position_ms, .. } = &event {
                // Clear queued bridge PCM immediately. The notification also
                // tells the audio consumer to replace its reader, which
                // discards any audio already read ahead by its decoder.
                seek_bridge.flush();
                let _ = provider_events.send(ProviderEvent::PlaybackDiscontinuity);
                info!(position_ms, "Spotify playback seeked");
            }
            if let Some(activity) = playback_event_activity(&event) {
                info!(%activity, "Spotify playback event");
                let _ = provider_events.send(ProviderEvent::Activity(activity));
            }
        }
    });
    let connect_config = ConnectConfig {
        name: device_name,
        ..ConnectConfig::default()
    };

    Spirc::new(connect_config, session, credentials, player, mixer)
        .await
        .context("Spotify authentication or Connect initialization failed")
}

/// Describe a player event as an activity message, if it is worth reporting.
fn playback_event_activity(event: &PlayerEvent) -> Option<String> {
    match event {
        PlayerEvent::Loading { position_ms, .. } => {
            Some(format!("Spotify loading from {}s", position_ms / 1000))
        }
        PlayerEvent::Playing { position_ms, .. } => {
            Some(format!("Spotify playing from {}s", position_ms / 1000))
        }
        PlayerEvent::Paused { position_ms, .. } => {
            Some(format!("Spotify paused at {}s", position_ms / 1000))
        }
        PlayerEvent::Stopped { .. } => Some("Spotify playback stopped".to_owned()),
        PlayerEvent::EndOfTrack { .. } => Some("Spotify reached end of track".to_owned()),
        PlayerEvent::Unavailable { .. } => Some("Spotify track is unavailable".to_owned()),
        PlayerEvent::SessionConnected { .. } => Some("Spotify remote session connected".to_owned()),
        PlayerEvent::SessionDisconnected { .. } => {
            Some("Spotify remote session disconnected".to_owned())
        }
        PlayerEvent::AutoPlayChanged { auto_play } => Some(format!(
            "Spotify autoplay {}",
            if *auto_play { "enabled" } else { "disabled" }
        )),
        PlayerEvent::TrackChanged { audio_item } => Some(format!(
            "Spotify track: {} ({})",
            audio_item.name,
            format_duration(std::time::Duration::from_millis(
                audio_item.duration_ms as u64
            ))
        )),
        _ => None,
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;

    enum ActivityEvent {
        Playing(u32),
        EndOfTrack,
    }

    fn local_uri() -> librespot_core::SpotifyUri {
        librespot_core::SpotifyUri::Local {
            artist: "artist".to_owned(),
            album_title: "album".to_owned(),
            track_title: "track".to_owned(),
            duration: std::time::Duration::from_secs(180),
        }
    }

    #[rstest]
    #[case::playing_at_sixty_five_seconds(
        ActivityEvent::Playing(65_000),
        "Spotify playing from 65s"
    )]
    #[case::track_end(ActivityEvent::EndOfTrack, "Spotify reached end of track")]
    fn playback_activity_reports_position_and_track_end(
        #[case] activity: ActivityEvent,
        #[case] expected: &str,
    ) {
        let event = match activity {
            ActivityEvent::Playing(position_ms) => PlayerEvent::Playing {
                play_request_id: 1,
                track_id: local_uri(),
                position_ms,
            },
            ActivityEvent::EndOfTrack => PlayerEvent::EndOfTrack {
                play_request_id: 1,
                track_id: local_uri(),
            },
        };

        assert_eq!(playback_event_activity(&event).as_deref(), Some(expected));
    }

    #[rstest]
    #[case::zero_seconds(0, "0:00")]
    #[case::seconds_below_one_minute(59, "0:59")]
    #[case::minute_and_seconds(65, "1:05")]
    #[case::over_one_hour(3_661, "61:01")]
    fn formats_track_durations_as_minutes_and_seconds(
        #[case] seconds: u64,
        #[case] expected: &str,
    ) {
        assert_eq!(format_duration(Duration::from_secs(seconds)), expected);
    }
}
