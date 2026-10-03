//! Provider-independent transport for interleaved little-endian f32 PCM audio.
//! Producers and consumers must agree on sample rate and channel count.

mod bridge;

pub use bridge::{AudioBridge, AudioReader};
