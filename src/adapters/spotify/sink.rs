use std::{sync::Arc, thread, time::Duration};

use librespot_playback::{
    NUM_CHANNELS, SAMPLE_RATE,
    audio_backend::{Sink, SinkError, SinkResult},
    convert::Converter,
    decoder::AudioPacket,
};

use crate::modules::audio::AudioBridge;

pub struct SpotifySink {
    bridge: Arc<AudioBridge>,
}

impl SpotifySink {
    /// Create a sink that forwards decoded audio into the given bridge.
    pub fn new(bridge: Arc<AudioBridge>) -> Self {
        Self { bridge }
    }
}

impl Sink for SpotifySink {
    /// Flush buffered audio when playback starts.
    fn start(&mut self) -> SinkResult<()> {
        self.bridge.flush();
        Ok(())
    }

    /// Flush buffered audio when playback stops.
    fn stop(&mut self) -> SinkResult<()> {
        self.bridge.flush();
        Ok(())
    }

    /// Forward decoded samples to the bridge, pacing when no reader is attached.
    fn write(&mut self, packet: AudioPacket, _converter: &mut Converter) -> SinkResult<()> {
        let samples = packet
            .samples()
            .map_err(|err| SinkError::OnWrite(err.to_string()))?;
        let playback_duration = Duration::from_secs_f64(
            (samples.len() / NUM_CHANNELS as usize) as f64 / SAMPLE_RATE as f64,
        );
        if !self.bridge.is_attached() {
            // librespot expects sinks to pace packets even without an audio consumer.
            thread::sleep(playback_duration);
            return Ok(());
        }
        let mut bytes = Vec::with_capacity(samples.len() * std::mem::size_of::<f32>());
        for sample in samples {
            bytes.extend_from_slice(&(*sample as f32).to_le_bytes());
        }
        if !self.bridge.write_pcm(&bytes) {
            // Pace this packet if its reader disappeared during forwarding.
            thread::sleep(playback_duration);
        }
        Ok(())
    }
}
