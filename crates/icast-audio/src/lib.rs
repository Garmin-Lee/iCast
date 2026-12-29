// SPDX-License-Identifier: GPL-3.0-only
//! Shared-mode WASAPI playback with dual-mode PCM jitter control.

mod audio_math;
mod jitter;
mod ring_buffer;
mod wasapi;

pub use audio_math::{apply_gain_and_fade, f32_to_pcm16, pcm16_to_f32};
pub use jitter::{
    AudioBufferingMode, AudioPlaybackState, AudioReadResult, JitterMetrics, PcmJitterController,
};
pub use ring_buffer::PcmRingBuffer;
pub use wasapi::{default_output_device_name, SharedAudioPlayer};

#[derive(Debug, Clone, Copy)]
pub struct AudioPacketHeader {
    pub sequence: u64,
    pub sample_rate: u32,
    pub channels: u16,
    pub bits_per_sample: u16,
}

pub enum PacketFetch {
    Packet {
        header: AudioPacketHeader,
        len: usize,
    },
    Empty,
    BufferTooSmall(usize),
    Error(String),
}

#[derive(Debug, Clone)]
pub struct AudioStats {
    pub sample_rate: u32,
    pub channels: u16,
    pub output_name: Option<String>,
    pub error: Option<String>,
    pub submitted_frames: u64,
    pub description: String,
}
