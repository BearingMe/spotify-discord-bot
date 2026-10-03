use crate::audio_bridge::AudioBridge;
use anyhow::Result;
use std::sync::Arc;
use tracing::info;

pub struct SpotifyReceiver {
    device_name: String,
    audio_bridge: Arc<AudioBridge>,
}

impl SpotifyReceiver {
    pub fn new(device_name: String, audio_bridge: Arc<AudioBridge>) -> Self {
        Self {
            device_name,
            audio_bridge,
        }
    }

    pub async fn start(&self) -> Result<()> {
        info!(device_name = %self.device_name, "Initializing librespot Connect receiver component");
        // librespot setup & discovery handling will connect here
        Ok(())
    }
}
