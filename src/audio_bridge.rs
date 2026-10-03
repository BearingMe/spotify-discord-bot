use songbird::input::{Input, RawAdapter};
use std::sync::Arc;
use tokio::sync::Mutex;
use tracing::info;

pub struct AudioBridge {
    // Shared ring-buffer or channel for librespot PCM samples (44.1kHz 16-bit stereo PCM)
    pcm_buffer: Arc<Mutex<Vec<i16>>>,
}

impl AudioBridge {
    pub fn new() -> Self {
        Self {
            pcm_buffer: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub fn write_samples(&self, samples: &[i16]) {
        let mut guard = self.pcm_buffer.blocking_lock();
        // Keep buffer bounded to preventing runaway memory if Songbird is slow
        if guard.len() < 44100 * 2 * 5 {
            // 5 seconds buffer cap
            guard.extend_from_slice(samples);
        }
    }

    pub fn clear(&self) {
        let mut guard = self.pcm_buffer.blocking_lock();
        guard.clear();
    }
}
