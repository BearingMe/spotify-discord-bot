use std::io::{self, Read, Seek, SeekFrom};

use songbird::input::{Input, RawAdapter};
use symphonia::core::io::MediaSource;

use crate::modules::audio::AudioReader;

struct DiscordAudioReader(AudioReader);

impl Read for DiscordAudioReader {
    /// Reads PCM bytes from the wrapped audio reader.
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        self.0.read(output)
    }
}

impl Seek for DiscordAudioReader {
    /// Seeks within the wrapped audio reader.
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.0.seek(position)
    }
}

impl MediaSource for DiscordAudioReader {
    /// Reports that the stream cannot be seeked.
    fn is_seekable(&self) -> bool {
        false
    }

    /// Reports that the stream length is unknown.
    fn byte_len(&self) -> Option<u64> {
        None
    }
}

/// Wraps an audio reader as a 44.1 kHz stereo raw PCM input for Songbird.
pub fn pcm_input(reader: AudioReader) -> Input {
    RawAdapter::new(DiscordAudioReader(reader), 44_100, 2).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::audio::AudioBridge;
    use std::sync::Arc;

    #[tokio::test]
    async fn pcm_stream_is_playable_by_songbird() {
        let bridge = Arc::new(AudioBridge::new());
        let playable = pcm_input(bridge.attach())
            .make_playable_async(
                songbird::input::codecs::get_codec_registry(),
                songbird::input::codecs::get_probe(),
            )
            .await
            .expect("Songbird must have the PCM decoder for the audio stream");
        assert!(playable.is_playable());
    }
}
