use std::{
    future::Future,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use anyhow::{Context as _, Result, bail};
use futures_util::StreamExt;
use librespot_connect::{ConnectConfig, Spirc};
use librespot_core::{Session, SessionConfig, cache::Cache};
use librespot_discovery::{Credentials, Discovery};
use librespot_playback::{
    config::PlayerConfig,
    mixer::{self, MixerConfig},
    player::{Player, PlayerEvent},
};
use tokio::sync::watch;
use tokio::{sync::mpsc::UnboundedSender, task::JoinHandle};
use tracing::{info, warn};
use uuid::Uuid;

use crate::{bot::StatusReporter, libs::audio::AudioBridge, spotify_sink::SpotifySink};

pub struct SpotifyReceiver {
    device_name: String,
    audio_bridge: Arc<AudioBridge>,
    seek_sender: UnboundedSender<()>,
    connected: Arc<AtomicBool>,
    reporter: StatusReporter,
}

impl SpotifyReceiver {
    pub fn new(
        device_name: String,
        audio_bridge: Arc<AudioBridge>,
        seek_sender: UnboundedSender<()>,
        reporter: StatusReporter,
    ) -> Self {
        Self {
            device_name,
            audio_bridge,
            seek_sender,
            connected: Arc::new(AtomicBool::new(false)),
            reporter,
        }
    }

    pub fn is_connected(&self) -> bool {
        self.connected.load(Ordering::Relaxed)
    }

    /// Advertise a Spotify Connect device and start a player when the Spotify
    /// app transfers credentials to it. On first use, select the named device
    /// in Spotify while the phone and bot are on the same LAN.
    pub async fn start(&self, shutdown: &mut watch::Receiver<bool>) -> Result<()> {
        self.connected.store(false, Ordering::Relaxed);
        if *shutdown.borrow() {
            return Ok(());
        }

        let app_data = std::env::var_os("APPDATA").map(PathBuf::from).context(
            "APPDATA is unavailable; the Spotify receiver requires a Windows user profile",
        )?;
        let data_dir = app_data.join("VoiceRoomBot").join("Spotify");
        std::fs::create_dir_all(&data_dir).context("could not create Spotify data directory")?;

        let device_id = load_or_create_device_id(&data_dir)?;
        // Do not let librespot write its plain-text credentials.json cache;
        // persistent credentials are stored through Windows Credential Manager.
        let cache = Cache::new(None::<PathBuf>, None::<PathBuf>, None::<PathBuf>, None)
            .context("could not initialize Spotify session cache")?;

        let session_config = SessionConfig {
            device_id: device_id.clone(),
            ..SessionConfig::default()
        };
        let mut discovery = Discovery::builder(device_id, session_config.client_id.clone())
            .name(self.device_name.clone())
            .launch()
            .context("could not start Spotify LAN discovery; check mDNS and firewall settings")?;

        info!(device = %self.device_name, "Spotify Connect device is discoverable on the local network");

        let mut active_spirc: Option<Spirc> = None;
        let mut active_task: Option<JoinHandle<()>> = None;

        if let Some(credentials) = load_saved_credentials() {
            let mut startup_shutdown = shutdown.clone();
            let started = start_spirc_or_shutdown(
                start_spirc(
                    credentials,
                    session_config.clone(),
                    cache.clone(),
                    self.audio_bridge.clone(),
                    self.seek_sender.clone(),
                    self.device_name.clone(),
                    self.reporter.clone(),
                ),
                &mut startup_shutdown,
            )
            .await;
            let Some(started) = started else {
                return Ok(());
            };
            match started {
                Ok((spirc, task)) => {
                    self.connected.store(true, Ordering::Relaxed);
                    active_spirc = Some(spirc);
                    active_task = Some(tokio::spawn(task));
                    info!("Restored the cached Spotify Connect session");
                }
                Err(err) => {
                    warn!(%err, "Cached Spotify credentials could not be restored; select the device in Spotify to pair again")
                }
            }
        }

        loop {
            tokio::select! {
                credential = discovery.next() => {
                    let Some(credentials) = credential else {
                        self.connected.store(false, Ordering::Relaxed);
                        self.audio_bridge.flush();
                        if let Some(spirc) = active_spirc.take() {
                            let _ = spirc.shutdown();
                        }
                        if let Some(task) = active_task.take() {
                            let _ = task.await;
                        }
                        bail!("Spotify discovery stream ended unexpectedly");
                    };

                    self.connected.store(false, Ordering::Relaxed);
                    self.audio_bridge.flush();
                    if let Some(spirc) = active_spirc.take()
                        && let Err(err) = spirc.shutdown()
                    {
                        warn!(%err, "Could not cleanly stop the previous Spotify session");
                    }
                    if let Some(task) = active_task.take() {
                        let _ = task.await;
                    }

                    let mut startup_shutdown = shutdown.clone();
                    let started = start_spirc_or_shutdown(
                        start_spirc(
                            credentials.clone(),
                            session_config.clone(),
                            cache.clone(),
                            self.audio_bridge.clone(),
                            self.seek_sender.clone(),
                            self.device_name.clone(),
                            self.reporter.clone(),
                        ),
                        &mut startup_shutdown,
                    )
                    .await;
                    let Some(started) = started else {
                        return Ok(());
                    };
                    match started {
                        Ok((spirc, task)) => {
                            store_credentials(&credentials);
                            self.connected.store(true, Ordering::Relaxed);
                            active_spirc = Some(spirc);
                            active_task = Some(tokio::spawn(task));
                            info!("Spotify Connect session authenticated and ready");
                        }
                        Err(err) => warn!(%err, "Spotify pairing failed; select the device again to retry"),
                    }
                }
                result = wait_for_task(&mut active_task) => {
                    self.connected.store(false, Ordering::Relaxed);
                    // Keep the Songbird reader attached across receiver restarts.
                    // It returns silence during the outage and accepts PCM from
                    // the next player without requiring another /join.
                    self.audio_bridge.flush();
                    active_task = None;
                    active_spirc = None;
                    if let Err(err) = result {
                        warn!(%err, "Spotify Connect player task stopped; waiting for another device transfer");
                    } else {
                        warn!("Spotify Connect player task stopped; waiting for another device transfer");
                    }
                }
                changed = shutdown.changed() => {
                    if changed.is_err() || *shutdown.borrow_and_update() {
                        self.connected.store(false, Ordering::Relaxed);
                        self.audio_bridge.flush();
                        if let Some(spirc) = active_spirc.take()
                            && let Err(err) = spirc.shutdown()
                        {
                            warn!(%err, "Could not cleanly stop the Spotify session");
                        }
                        if let Some(task) = active_task.take() {
                            let _ = task.await;
                        }
                        return Ok(());
                    }
                }
            }
        }
    }
}

async fn start_spirc_or_shutdown<T>(
    startup: impl Future<Output = T>,
    shutdown: &mut watch::Receiver<bool>,
) -> Option<T> {
    tokio::pin!(startup);
    loop {
        if *shutdown.borrow() {
            return None;
        }
        tokio::select! {
            result = &mut startup => return Some(result),
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow_and_update() {
                    return None;
                }
            }
        }
    }
}

#[cfg(windows)]
fn load_saved_credentials() -> Option<Credentials> {
    use keyring::{Entry, Error as KeyringError};

    let entry = match Entry::new("VoiceRoomBot", "Spotify Connect") {
        Ok(entry) => entry,
        Err(err) => {
            warn!(%err, "Windows Credential Manager is unavailable; Spotify will require pairing this run");
            return None;
        }
    };
    match entry.get_password() {
        Ok(value) => match serde_json::from_str(&value) {
            Ok(credentials) => Some(credentials),
            Err(err) => {
                warn!(%err, "Saved Spotify credentials are invalid; pair the receiver again");
                None
            }
        },
        Err(KeyringError::NoEntry) => None,
        Err(err) => {
            warn!(%err, "Could not read Spotify credentials from Windows Credential Manager");
            None
        }
    }
}

#[cfg(not(windows))]
fn load_saved_credentials() -> Option<Credentials> {
    None
}

#[cfg(windows)]
fn store_credentials(credentials: &Credentials) {
    use keyring::Entry;

    let result = (|| -> Result<()> {
        let entry = Entry::new("VoiceRoomBot", "Spotify Connect")?;
        let serialized = serde_json::to_string(credentials)?;
        entry.set_password(&serialized)?;
        Ok(())
    })();
    if let Err(err) = result {
        warn!(%err, "Could not persist Spotify credentials in Windows Credential Manager");
    }
}

#[cfg(not(windows))]
fn store_credentials(_credentials: &Credentials) {}

async fn start_spirc(
    credentials: Credentials,
    session_config: SessionConfig,
    cache: Cache,
    audio_bridge: Arc<AudioBridge>,
    seek_sender: UnboundedSender<()>,
    device_name: String,
    reporter: StatusReporter,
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
    let event_reporter = reporter;
    tokio::spawn(async move {
        while let Some(event) = player_events.recv().await {
            if let PlayerEvent::Seeked { position_ms, .. } = &event {
                // Clear queued bridge PCM immediately. The notification also
                // tells the Discord handler to replace Songbird's reader, which
                // discards any audio already read ahead by its decoder.
                seek_bridge.flush();
                let _ = seek_sender.send(());
                info!(position_ms, "Spotify playback seeked");
            }
            if let Some(activity) = playback_event_activity(&event) {
                info!(%activity, "Spotify playback event");
                event_reporter.event(activity);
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
            "Spotify track: {} ({}:{:02})",
            audio_item.name,
            audio_item.duration_ms / 60_000,
            (audio_item.duration_ms / 1000) % 60
        )),
        _ => None,
    }
}

async fn wait_for_task(
    task: &mut Option<JoinHandle<()>>,
) -> std::result::Result<(), tokio::task::JoinError> {
    match task.as_mut() {
        Some(task) => task.await,
        None => std::future::pending().await,
    }
}

fn load_or_create_device_id(data_dir: &std::path::Path) -> Result<String> {
    let path = data_dir.join("device-id");
    match std::fs::read_to_string(&path) {
        Ok(value) => {
            let value = value.trim();
            Uuid::parse_str(value).context("cached Spotify device ID is invalid")?;
            Ok(value.to_owned())
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            let device_id = Uuid::new_v4().to_string();
            std::fs::write(&path, &device_id).context("could not save Spotify device ID")?;
            Ok(device_id)
        }
        Err(err) => Err(err).context("could not read Spotify device ID"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local_uri() -> librespot_core::SpotifyUri {
        librespot_core::SpotifyUri::Local {
            artist: "artist".to_owned(),
            album_title: "album".to_owned(),
            track_title: "track".to_owned(),
            duration: std::time::Duration::from_secs(180),
        }
    }

    #[test]
    fn playback_activity_reports_position_and_track_end() {
        let playing = PlayerEvent::Playing {
            play_request_id: 1,
            track_id: local_uri(),
            position_ms: 65_000,
        };
        let ended = PlayerEvent::EndOfTrack {
            play_request_id: 1,
            track_id: local_uri(),
        };

        assert_eq!(
            playback_event_activity(&playing).as_deref(),
            Some("Spotify playing from 65s")
        );
        assert_eq!(
            playback_event_activity(&ended).as_deref(),
            Some("Spotify reached end of track")
        );
    }
}
