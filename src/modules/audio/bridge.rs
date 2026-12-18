use std::{
    io::{self, Read, Seek, SeekFrom},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
};

const CHANNEL_CAPACITY: usize = 48;
const CHUNK_SIZE: usize = 4096;
type AudioMessage = (u64, Vec<u8>);

/// Bounded PCM handoff between a synchronous producer and a live reader.
#[derive(Default)]
pub struct AudioBridge {
    sender: Mutex<Option<mpsc::SyncSender<AudioMessage>>>,
    generation: Arc<AtomicU64>,
}

impl AudioBridge {
    /// Create an empty bridge with no reader attached.
    pub fn new() -> Self {
        Self::default()
    }

    /// Replace the current stream. Dropping the old reader releases blocked writers.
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

    /// Disconnect the current reader and reject further writes.
    pub fn detach(&self) {
        lock(&self.sender).take();
        self.generation.fetch_add(1, Ordering::AcqRel);
    }

    /// Forward PCM bytes with bounded backpressure.
    /// Returns false if any chunk has no connected reader. Does not pace playback.
    pub fn write_pcm(&self, bytes: &[u8]) -> bool {
        let generation = self.generation.load(Ordering::Acquire);
        let mut forwarded = true;
        for chunk in bytes.chunks(CHUNK_SIZE) {
            forwarded &= self.send((generation, chunk.to_vec()));
        }
        forwarded
    }

    /// Send one tagged chunk to the attached reader, returning false if none.
    fn send(&self, message: AudioMessage) -> bool {
        let sender = lock(&self.sender).as_ref().cloned();
        if let Some(sender) = sender {
            sender.send(message).is_ok()
        } else {
            false
        }
    }

    /// Discard buffered samples without disconnecting the reader.
    pub fn flush(&self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
    }

    /// Report whether a reader is currently attached.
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
    /// Fill output with live PCM, or silence on underrun, skipping stale audio.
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
                    // An underrun is not EOF: preserve the live stream with silence.
                    output.fill(0);
                    return Ok(output.len());
                }
                Err(mpsc::TryRecvError::Disconnected) => return Ok(0),
            }
        }
    }
}

impl Seek for AudioReader {
    /// Reject seeking, since the live stream is not seekable.
    fn seek(&mut self, _position: SeekFrom) -> io::Result<u64> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

/// Lock a mutex, recovering the guard even if it was poisoned.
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
        assert!(bridge.write_pcm(&[7; 8]));
        assert_eq!(reader.read(&mut output).unwrap(), output.len());
        assert_eq!(output, [7; 8]);
    }

    #[test]
    fn flush_discards_pre_flush_audio() {
        let bridge = Arc::new(AudioBridge::new());
        let mut reader = bridge.attach();
        assert!(bridge.write_pcm(&[1; 8]));
        bridge.flush();
        assert!(bridge.write_pcm(&[2; 8]));
        let mut output = [0; 8];
        assert_eq!(reader.read(&mut output).unwrap(), output.len());
        assert_eq!(output, [2; 8]);
    }

    #[test]
    fn detach_ends_reader_and_rejects_writes() {
        let bridge = Arc::new(AudioBridge::new());
        let mut reader = bridge.attach();
        bridge.detach();
        assert_eq!(reader.read(&mut [0; 8]).unwrap(), 0);
        assert!(!bridge.write_pcm(&[1; 8]));
    }
}
