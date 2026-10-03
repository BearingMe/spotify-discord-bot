use std::{
    io::{self, Read, Seek, SeekFrom},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

use librespot_playback::{
    NUM_CHANNELS, SAMPLE_RATE,
    audio_backend::{Sink, SinkError, SinkResult},
    convert::Converter,
    decoder::AudioPacket,
};
use symphonia::core::io::MediaSource;

const CHANNEL_CAPACITY: usize = 48;
const CHUNK_SIZE: usize = 4096;

type AudioMessage = (u64, Vec<u8>);

/// Bounded PCM handoff from librespot's synchronous player thread to Songbird.
#[derive(Default)]
pub struct AudioBridge {
    sender: Mutex<Option<mpsc::SyncSender<AudioMessage>>>,
    generation: Arc<AtomicU64>,
}

impl AudioBridge {
    pub fn new() -> Self {
        Self::default()
    }

    /// Create a fresh stream for one Songbird voice track. Dropping the returned
    /// reader disconnects the old stream and releases any blocked writer.
    pub fn attach(self: &Arc<Self>) -> AudioReader {
        let (sender, receiver) = mpsc::sync_channel(CHANNEL_CAPACITY);
        let mut active_sender = lock(&self.sender);
        let generation = self.generation.fetch_add(1, Ordering::AcqRel) + 1;
        *active_sender = Some(sender);
        AudioReader {
            receiver: Mutex::new(receiver),
            pending: Vec::new(),
            offset: 0,
            generation: self.generation.clone(),
            pending_generation: generation,
        }
    }

    pub fn detach(&self) {
        lock(&self.sender).take();
        self.generation.fetch_add(1, Ordering::AcqRel);
    }

    fn send(&self, message: AudioMessage) -> bool {
        let sender = lock(&self.sender).as_ref().cloned();
        if let Some(sender) = sender {
            // The bounded channel applies backpressure when Discord falls behind.
            // A disconnected reader is normal when /leave replaces the voice track.
            sender.send(message).is_ok()
        } else {
            false
        }
    }

    /// Drop already-buffered samples without tearing down the Discord reader.
    pub fn flush(&self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
    }

    pub fn is_attached(&self) -> bool {
        lock(&self.sender).is_some()
    }
}

pub struct AudioReader {
    receiver: Mutex<mpsc::Receiver<AudioMessage>>,
    pending: Vec<u8>,
    offset: usize,
    generation: Arc<AtomicU64>,
    pending_generation: u64,
}

impl Read for AudioReader {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        if output.is_empty() {
            return Ok(0);
        }

        loop {
            let current_generation = self.generation.load(Ordering::Acquire);
            if self.pending_generation != current_generation {
                self.pending.clear();
                self.offset = 0;
                self.pending_generation = current_generation;
            }

            if self.offset < self.pending.len() {
                let count = output.len().min(self.pending.len() - self.offset);
                output[..count].copy_from_slice(&self.pending[self.offset..self.offset + count]);
                self.offset += count;
                return Ok(count);
            }

            self.pending.clear();
            self.offset = 0;
            match lock(&self.receiver).try_recv() {
                Ok((generation, chunk)) if generation == current_generation => {
                    self.pending = chunk;
                }
                Ok(_) => continue,
                Err(mpsc::TryRecvError::Empty) => {
                    // Songbird reads this source on its mixer thread. An empty
                    // queue is an underrun, not EOF: keep the live track alive
                    // and let librespot deliver the next packet asynchronously.
                    output.fill(0);
                    return Ok(output.len());
                }
                Err(mpsc::TryRecvError::Disconnected) => return Ok(0),
            }
        }
    }
}

impl Seek for AudioReader {
    fn seek(&mut self, _position: SeekFrom) -> io::Result<u64> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

impl MediaSource for AudioReader {
    fn is_seekable(&self) -> bool {
        false
    }

    fn byte_len(&self) -> Option<u64> {
        None
    }
}

pub struct SpotifySink {
    bridge: Arc<AudioBridge>,
}

impl SpotifySink {
    pub fn new(bridge: Arc<AudioBridge>) -> Self {
        Self { bridge }
    }
}

impl Sink for SpotifySink {
    fn start(&mut self) -> SinkResult<()> {
        self.bridge.flush();
        Ok(())
    }

    fn stop(&mut self) -> SinkResult<()> {
        self.bridge.flush();
        Ok(())
    }

    fn write(&mut self, packet: AudioPacket, _converter: &mut Converter) -> SinkResult<()> {
        let samples = packet
            .samples()
            .map_err(|err| SinkError::OnWrite(err.to_string()))?;
        let playback_duration = Duration::from_secs_f64(
            (samples.len() / NUM_CHANNELS as usize) as f64 / SAMPLE_RATE as f64,
        );
        if !self.bridge.is_attached() {
            // librespot's player thread expects sinks to pace decoded packets.
            // Keep the Spotify timeline real-time while Discord is absent.
            thread::sleep(playback_duration);
            return Ok(());
        }

        let mut bytes = Vec::with_capacity(samples.len() * std::mem::size_of::<f32>());
        for sample in samples {
            bytes.extend_from_slice(&(*sample as f32).to_le_bytes());
        }

        let generation = self.bridge.generation.load(Ordering::Acquire);
        let mut forwarded = true;
        for chunk in bytes.chunks(CHUNK_SIZE) {
            forwarded &= self.bridge.send((generation, chunk.to_vec()));
        }
        if !forwarded {
            // The reader may have been replaced between checking attachment
            // and sending. Pace this packet if its receiver disappeared.
            thread::sleep(playback_duration);
        }
        Ok(())
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn underrun_returns_silence_without_ending_the_reader() {
        let bridge = Arc::new(AudioBridge::new());
        let mut reader = bridge.attach();
        let mut output = [1; 8];

        assert_eq!(reader.read(&mut output).unwrap(), output.len());
        assert_eq!(output, [0; 8]);

        let generation = bridge.generation.load(Ordering::Acquire);
        assert!(bridge.send((generation, vec![7; 8])));
        assert_eq!(reader.read(&mut output).unwrap(), output.len());
        assert_eq!(output, [7; 8]);
    }

    #[test]
    fn flush_discards_pre_flush_audio() {
        let bridge = Arc::new(AudioBridge::new());
        let mut reader = bridge.attach();
        let old_generation = bridge.generation.load(Ordering::Acquire);
        assert!(bridge.send((old_generation, vec![1; 8])));

        bridge.flush();
        let new_generation = bridge.generation.load(Ordering::Acquire);
        assert!(bridge.send((new_generation, vec![2; 8])));

        let mut output = [0; 8];
        assert_eq!(reader.read(&mut output).unwrap(), output.len());
        assert_eq!(output, [2; 8]);
    }

    #[tokio::test]
    async fn spotify_pcm_stream_is_playable_by_songbird() {
        let bridge = Arc::new(AudioBridge::new());
        let reader = bridge.attach();
        let input: songbird::input::Input =
            songbird::input::RawAdapter::new(reader, 44_100, 2).into();

        let playable = input
            .make_playable_async(
                songbird::input::codecs::get_codec_registry(),
                songbird::input::codecs::get_probe(),
            )
            .await
            .expect("Songbird must have the PCM decoder for the Spotify stream");

        assert!(playable.is_playable());
    }
}
