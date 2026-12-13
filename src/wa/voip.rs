//! Thin adapter over `whatsapp-rust` VoIP (pure-Rust MLOW + native UDP/DTLS/SCTP relay).

pub use whatsapp_rust::{
    voip::{
        CallHandle,
        audio::{AudioSink, AudioSource, WA_FRAME_SAMPLES, WA_SAMPLE_RATE},
    },
    wacore::{types::call::IncomingCall, voip_control::CallPhase},
};

/// 60 ms mono 16 kHz s16le PCM frame in bytes (960 samples * 2 bytes = 1920).
pub const AUDIO_FRAME_BYTES: usize = WA_FRAME_SAMPLES * 2;

/// Channel-backed [`AudioSource`] fed from browser WS, test tone, or ffmpeg playback.
pub struct ChannelAudioSource {
    rx: async_channel::Receiver<Vec<i16>>,
}

impl ChannelAudioSource {
    pub fn new(rx: async_channel::Receiver<Vec<i16>>) -> Self {
        Self { rx }
    }
}

impl AudioSource for ChannelAudioSource {
    fn frames(&self) -> async_channel::Receiver<Vec<i16>> {
        self.rx.clone()
    }
}

/// Channel-backed [`AudioSink`] delivering decoded 16 kHz mono i16 frames from WhatsApp.
pub struct ChannelAudioSink {
    tx: async_channel::Sender<Vec<i16>>,
}

impl ChannelAudioSink {
    pub fn new(tx: async_channel::Sender<Vec<i16>>) -> Self {
        Self { tx }
    }
}

impl AudioSink for ChannelAudioSink {
    fn playout(&self) -> async_channel::Sender<Vec<i16>> {
        self.tx.clone()
    }
}
