use std::{
    future::Future,
    path::PathBuf,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use anyhow::{Context as _, Result, bail};
use futures_util::StreamExt;
use librespot_connect::Spirc;
use librespot_core::{SessionConfig, cache::Cache};
use librespot_discovery::{Discovery, PairingAuthorization};
use tokio::sync::watch;
use tokio::{sync::mpsc::UnboundedSender, task::JoinHandle};
use tracing::{info, warn};

use crate::modules::{
    audio::{AudioBridge, AudioProvider, ProviderEvent},
    storage::Storage,
};

use super::{
    credentials::{load_saved_credentials, store_credentials},
    device::{data_dir, load_or_create_device_id},
    player::start_spirc,
    shutdown::{future_or_shutdown, wait_for_optional_task},
};

pub(crate) struct SpotifyProvider {
    device_name: String,
    storage: Storage,
    connected: Arc<AtomicBool>,
    pairing_authorization: PairingAuthorization,
}

const PAIRING_AUTHORIZATION_WINDOW: Duration = Duration::from_secs(60);

impl SpotifyProvider {
    pub(crate) fn new(device_name: String, storage: Storage) -> Self {
        Self {
            device_name,
            storage,
            connected: Arc::new(AtomicBool::new(false)),
            pairing_authorization: PairingAuthorization::default(),
        }
    }

    /// Advertise a Spotify Connect device and start a player when the Spotify
    /// app transfers credentials to it. On first use, select the named device
    /// in Spotify while the phone and bot are on the same LAN.
    async fn run_inner(
        &self,
        audio_bridge: Arc<AudioBridge>,
        events: UnboundedSender<ProviderEvent>,
        shutdown: &mut watch::Receiver<bool>,
    ) -> Result<()> {
        self.connected.store(false, Ordering::Relaxed);
        if *shutdown.borrow() {
            return Ok(());
        }

        let data_dir = data_dir()?;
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
            .pairing_authorization(self.pairing_authorization.clone())
            .launch()
            .context("could not start Spotify LAN discovery; check mDNS and firewall settings")?;

        info!(device = %self.device_name, "Spotify Connect device is discoverable on the local network");

        let mut active_spirc: Option<Spirc> = None;
        let mut active_task: Option<JoinHandle<()>> = None;

        if let Some(credentials) = load_saved_credentials(&self.storage) {
            let mut startup_shutdown = shutdown.clone();
            let started = future_or_shutdown(
                start_spirc(
                    credentials,
                    session_config.clone(),
                    cache.clone(),
                    audio_bridge.clone(),
                    events.clone(),
                    self.device_name.clone(),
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
                    warn!(error = %format!("{err:#}"), "Cached Spotify credentials could not be restored; select the device in Spotify to pair again")
                }
            }
        }

        loop {
            tokio::select! {
                credential = discovery.next() => {
                    let Some(credentials) = credential else {
                        self.connected.store(false, Ordering::Relaxed);
                        audio_bridge.flush();
                        if let Some(spirc) = active_spirc.take() {
                            let _ = spirc.shutdown();
                        }
                        if let Some(task) = active_task.take() {
                            let _ = task.await;
                        }
                        bail!("Spotify discovery stream ended unexpectedly");
                    };

                    let mut startup_shutdown = shutdown.clone();
                    let started = future_or_shutdown(
                        start_spirc(
                            credentials.clone(),
                            session_config.clone(),
                            cache.clone(),
                            audio_bridge.clone(),
                            events.clone(),
                            self.device_name.clone(),
                        ),
                        &mut startup_shutdown,
                    )
                    .await;
                    let Some(started) = started else {
                        self.connected.store(false, Ordering::Relaxed);
                        audio_bridge.flush();
                        if let Some(spirc) = active_spirc.take() {
                            let _ = spirc.shutdown();
                        }
                        if let Some(task) = active_task.take() {
                            let _ = task.await;
                        }
                        return Ok(());
                    };
                    match started {
                        Ok((spirc, task)) => {
                            self.connected.store(false, Ordering::Relaxed);
                            audio_bridge.flush();
                            if let Some(previous) = active_spirc.take()
                                && let Err(err) = previous.shutdown()
                            {
                                warn!(error = %crate::platform::format_error_chain(&err), "Could not cleanly stop the previous Spotify session");
                            }
                            if let Some(task) = active_task.take() {
                                let _ = task.await;
                            }
                            store_credentials(&self.storage, &credentials);
                            self.connected.store(true, Ordering::Relaxed);
                            active_spirc = Some(spirc);
                            active_task = Some(tokio::spawn(task));
                            info!("Spotify Connect session authenticated and ready");
                        }
                        Err(err) => warn!(error = %format!("{err:#}"), "Spotify pairing failed; select the device again to retry"),
                    }
                }
                result = wait_for_optional_task(&mut active_task) => {
                    self.connected.store(false, Ordering::Relaxed);
                    // Keep the Songbird reader attached across receiver restarts.
                    // It returns silence during the outage and accepts PCM from
                    // the next player without requiring another /join.
                    audio_bridge.flush();
                    active_task = None;
                    active_spirc = None;
                    if let Err(err) = result {
                        warn!(error = %crate::platform::format_error_chain(&err), "Spotify Connect player task stopped; waiting for another device transfer");
                    } else {
                        warn!("Spotify Connect player task stopped; waiting for another device transfer");
                    }
                }
                changed = shutdown.changed() => {
                    if changed.is_err() || *shutdown.borrow_and_update() {
                        self.connected.store(false, Ordering::Relaxed);
                        audio_bridge.flush();
                        if let Some(spirc) = active_spirc.take()
                            && let Err(err) = spirc.shutdown()
                        {
                            warn!(error = %crate::platform::format_error_chain(&err), "Could not cleanly stop the Spotify session");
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

impl AudioProvider for SpotifyProvider {
    fn name(&self) -> &'static str {
        "Spotify Connect"
    }

    fn is_connected(&self) -> bool {
        self.connected.load(Ordering::Relaxed)
    }

    fn authorize_pairing(&self) -> bool {
        self.pairing_authorization
            .authorize_for(PAIRING_AUTHORIZATION_WINDOW);
        true
    }

    fn start<'a>(
        &'a self,
        audio_bridge: Arc<AudioBridge>,
        events: UnboundedSender<ProviderEvent>,
        shutdown: &'a mut watch::Receiver<bool>,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
        Box::pin(self.run_inner(audio_bridge, events, shutdown))
    }
}
