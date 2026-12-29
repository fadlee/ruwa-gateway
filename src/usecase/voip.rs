//! Native 1:1 WhatsApp voice calls (GOWA v10.2.0) built on `whatsapp-rust` VoIP.
//!
//! Covers call lifecycle (`/call/start|answer|hangup|status`), single-use WS
//! audio tickets (`/call/audio`), `ffmpeg` WAV/MP3 playback (`/call/media`),
//! and in-memory consented WAV recording (`/call/recording`, 10 min TTL).

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use subtle::ConstantTimeEq;
use tokio::sync::{broadcast, oneshot};

use super::send::must_login;
use crate::{
    device::DeviceInstance,
    error::{ApiError, ApiResult},
    wa::{
        jid,
        voip::{
            AUDIO_FRAME_BYTES, CallHandle, CallPhase, ChannelAudioSink, ChannelAudioSource,
            IncomingCall, WA_FRAME_SAMPLES, WA_SAMPLE_RATE,
        },
    },
};

const RECORDING_TTL: Duration = Duration::from_secs(10 * 60);
const MAX_PENDING_OFFERS: usize = 32;
const MAX_RECORDING_SAMPLES: usize = (WA_SAMPLE_RATE as usize) * 60 * 60; // 1 hour cap (~115 MB)
const AUDIO_DETECT_THRESHOLD: i16 = 250;

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct StartCallRequest {
    pub target: String,
    pub test_tone: bool,
    pub browser_audio: bool,
    pub media_control: bool,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct AnswerCallRequest {
    pub call_id: String,
    pub test_tone: bool,
    pub browser_audio: bool,
    pub media_control: bool,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct MediaRequest {
    pub call_id: String,
    pub action: String,
    pub consent: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct CallStatusDetails {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub end_reason: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub end_code: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct CallStatus {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub call_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub peer_jid: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub audio_token: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub media_token: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub playing: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub recording: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub recording_ready: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub direction: String,
    pub state: String,
    pub received_frames: u64,
    pub audio_detected: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<CallStatusDetails>,
}

/// Live audio stream handed to the `/call/audio` WebSocket task.
pub struct AudioStreamHandle {
    pub tx_pcm: async_channel::Sender<Vec<i16>>,
    pub rx_bytes: broadcast::Receiver<Vec<u8>>,
    pub done: tokio::sync::watch::Receiver<bool>,
    pub recording: Arc<AtomicBool>,
    pub rec_samples: Arc<Mutex<Vec<i16>>>,
}

struct CompletedRecording {
    completed_at: Instant,
    media_token: String,
    wav: Vec<u8>,
}

struct ActiveCall {
    call_id: String,
    peer_jid: String,
    direction: &'static str,
    handle: Option<CallHandle>,
    audio_token: Option<String>,
    media_token: Option<String>,
    tx_pcm: async_channel::Sender<Vec<i16>>,
    rx_broadcast: broadcast::Sender<Vec<u8>>,
    done_tx: tokio::sync::watch::Sender<bool>,
    received_frames: Arc<AtomicU64>,
    audio_detected: Arc<AtomicBool>,
    playing: Arc<AtomicBool>,
    play_cancel: Arc<Mutex<Option<oneshot::Sender<()>>>>,
    recording: Arc<AtomicBool>,
    recording_ready: Arc<AtomicBool>,
    rec_samples: Arc<Mutex<Vec<i16>>>,
}

impl ActiveCall {
    fn phase_str(&self) -> &'static str {
        match self.handle.as_ref().and_then(|h| h.phase()) {
            Some(CallPhase::Ringing) => "ringing",
            Some(CallPhase::Connecting) => "connecting",
            Some(CallPhase::Active) => "active",
            Some(CallPhase::Ended) | None => "ended",
            _ => "connecting",
        }
    }

    fn status(&self, audio_token: Option<String>, media_token: Option<String>) -> CallStatus {
        CallStatus {
            call_id: self.call_id.clone(),
            peer_jid: self.peer_jid.clone(),
            audio_token: audio_token.unwrap_or_default(),
            media_token: media_token.unwrap_or_default(),
            playing: self.playing.load(Ordering::Relaxed),
            recording: self.recording.load(Ordering::Relaxed),
            recording_ready: self.recording_ready.load(Ordering::Relaxed),
            direction: self.direction.to_owned(),
            state: self.phase_str().to_owned(),
            received_frames: self.received_frames.load(Ordering::Relaxed),
            audio_detected: self.audio_detected.load(Ordering::Relaxed),
            details: None,
        }
    }
}

#[derive(Default)]
struct DeviceVoipState {
    pending_offers: Vec<IncomingCall>,
    active: Option<Arc<Mutex<ActiveCall>>>,
    last_ended: Option<(CallStatus, CallStatusDetails)>,
    recordings: HashMap<String, CompletedRecording>,
}

#[derive(Clone, Default)]
pub struct VoipManager {
    devices: Arc<Mutex<HashMap<String, DeviceVoipState>>>,
}

impl VoipManager {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record an incoming call offer so `POST /call/answer` can accept it.
    pub fn record_incoming(&self, device_id: &str, call: IncomingCall) {
        let mut map = self.devices.lock().expect("voip lock");
        let state = map.entry(device_id.to_owned()).or_default();
        let cid = call.action.call_id().to_owned();
        state.pending_offers.retain(|c| c.action.call_id() != cid);
        state.pending_offers.push(call);
        if state.pending_offers.len() > MAX_PENDING_OFFERS {
            let excess = state.pending_offers.len() - MAX_PENDING_OFFERS;
            state.pending_offers.drain(0..excess);
        }
    }

    /// Clear active call, pending offers, and in-memory recordings on disconnect/logout.
    pub fn clear_device(&self, device_id: &str) {
        let active = {
            let mut map = self.devices.lock().expect("voip lock");
            let Some(state) = map.get_mut(device_id) else {
                return;
            };
            state.pending_offers.clear();
            state.recordings.clear();
            state.last_ended = None;
            state.active.take()
        };
        if let Some(call) = active {
            let (done_tx, play_cancel) = {
                let c = call.lock().expect("call lock");
                (c.done_tx.clone(), c.play_cancel.lock().unwrap().take())
            };
            if let Some(tx) = play_cancel {
                let _ = tx.send(());
            }
            let _ = done_tx.send(true);
        }
    }

    fn ensure_direct_connection(device: &DeviceInstance, has_global_proxy: bool) -> ApiResult<()> {
        if !device.proxy_url().trim().is_empty() || has_global_proxy {
            return Err(ApiError::validation(
                "voice calls require a direct UDP connection and are unavailable on proxy-routed devices",
            ));
        }
        Ok(())
    }

    fn check_no_active_call(&self, device_id: &str) -> ApiResult<()> {
        let mut map = self.devices.lock().expect("voip lock");
        if let Some(state) = map.get_mut(device_id)
            && let Some(ref call) = state.active
        {
            let ended = call.lock().expect("call lock").phase_str() == "ended";
            if ended {
                state.active = None;
            } else {
                return Err(ApiError::new(
                    axum::http::StatusCode::CONFLICT,
                    "CALL_IN_PROGRESS",
                    "another voice call is already active on this device",
                ));
            }
        }
        Ok(())
    }

    pub async fn start_call(
        &self,
        device: &DeviceInstance,
        has_global_proxy: bool,
        req: StartCallRequest,
    ) -> ApiResult<CallStatus> {
        Self::ensure_direct_connection(device, has_global_proxy)?;
        let target_raw = jid::sanitize_phone(&req.target);
        if target_raw.is_empty() {
            return Err(ApiError::validation("target is required"));
        }
        let client = must_login(device)?;
        self.check_no_active_call(device.id())?;
        let peer = jid::parse_jid(&target_raw).map_err(ApiError::invalid_jid)?;

        let (tx_pcm, rx_pcm) = async_channel::bounded::<Vec<i16>>(64);
        let (tx_playout, rx_playout) = async_channel::bounded::<Vec<i16>>(64);
        let source = ChannelAudioSource::new(rx_pcm);
        let sink = ChannelAudioSink::new(tx_playout);

        let handle = client
            .voip()
            .call(&peer)
            .audio(source, sink)
            .start()
            .await
            .map_err(|e| ApiError::internal(format!("failed to start call: {e}")))?;

        Ok(self.register_call(
            device.id(),
            "outgoing",
            handle,
            tx_pcm,
            rx_playout,
            req.test_tone,
            req.browser_audio,
            req.media_control,
        ))
    }

    pub async fn answer_call(
        &self,
        device: &DeviceInstance,
        has_global_proxy: bool,
        req: AnswerCallRequest,
    ) -> ApiResult<CallStatus> {
        Self::ensure_direct_connection(device, has_global_proxy)?;
        let client = must_login(device)?;
        self.check_no_active_call(device.id())?;

        let incoming = {
            let mut map = self.devices.lock().expect("voip lock");
            let state = map.entry(device.id().to_owned()).or_default();
            let wanted = req.call_id.trim();
            if wanted.is_empty() {
                state.pending_offers.pop()
            } else {
                state
                    .pending_offers
                    .iter()
                    .position(|c| c.action.call_id() == wanted)
                    .map(|idx| state.pending_offers.remove(idx))
            }
        }
        .ok_or_else(|| ApiError::not_found("incoming call offer not found"))?;

        let (tx_pcm, rx_pcm) = async_channel::bounded::<Vec<i16>>(64);
        let (tx_playout, rx_playout) = async_channel::bounded::<Vec<i16>>(64);
        let source = ChannelAudioSource::new(rx_pcm);
        let sink = ChannelAudioSink::new(tx_playout);

        let handle = client
            .voip()
            .accept(&incoming)
            .audio(source, sink)
            .start()
            .await
            .map_err(|e| ApiError::internal(format!("failed to answer call: {e}")))?;

        Ok(self.register_call(
            device.id(),
            "incoming",
            handle,
            tx_pcm,
            rx_playout,
            req.test_tone,
            req.browser_audio,
            req.media_control,
        ))
    }

    #[allow(clippy::too_many_arguments)]
    fn register_call(
        &self,
        device_id: &str,
        direction: &'static str,
        handle: CallHandle,
        tx_pcm: async_channel::Sender<Vec<i16>>,
        rx_playout: async_channel::Receiver<Vec<i16>>,
        test_tone: bool,
        browser_audio: bool,
        media_control: bool,
    ) -> CallStatus {
        let call_id = handle.call_id().to_owned();
        let peer_jid = handle.peer_jid().to_string();
        let audio_token = browser_audio.then(|| uuid::Uuid::new_v4().to_string());
        let media_token = media_control.then(|| uuid::Uuid::new_v4().to_string());

        let (rx_broadcast, _) = broadcast::channel::<Vec<u8>>(64);
        let (done_tx, done_rx) = tokio::sync::watch::channel(false);
        let received_frames = Arc::new(AtomicU64::new(0));
        let audio_detected = Arc::new(AtomicBool::new(false));
        let playing = Arc::new(AtomicBool::new(false));
        let recording = Arc::new(AtomicBool::new(false));
        let recording_ready = Arc::new(AtomicBool::new(false));
        let rec_samples = Arc::new(Mutex::new(Vec::<i16>::new()));

        // Pump decoded playout frames from whatsapp-rust into broadcast + recorder.
        {
            let rx_bcast = rx_broadcast.clone();
            let frames_cnt = received_frames.clone();
            let detected = audio_detected.clone();
            let rec_flag = recording.clone();
            let rec_buf = rec_samples.clone();
            tokio::spawn(async move {
                while let Ok(samples) = rx_playout.recv().await {
                    frames_cnt.fetch_add(1, Ordering::Relaxed);
                    if !detected.load(Ordering::Relaxed)
                        && samples
                            .iter()
                            .any(|&s| s.saturating_abs() >= AUDIO_DETECT_THRESHOLD)
                    {
                        detected.store(true, Ordering::Relaxed);
                    }
                    if rec_flag.load(Ordering::Relaxed) {
                        let mut buf = rec_buf.lock().expect("rec lock");
                        if buf.len() + samples.len() <= MAX_RECORDING_SAMPLES {
                            buf.extend_from_slice(&samples);
                        }
                    }
                    let bytes = pcm_i16_to_le_bytes(&samples);
                    let _ = rx_bcast.send(bytes);
                }
            });
        }

        // Optional 440 Hz test tone generator.
        if test_tone {
            let tx = tx_pcm.clone();
            let mut done = done_rx.clone();
            tokio::spawn(async move {
                let mut phase = 0.0_f64;
                let step = 2.0 * std::f64::consts::PI * 440.0 / (WA_SAMPLE_RATE as f64);
                let mut tick = tokio::time::interval(Duration::from_millis(60));
                loop {
                    tokio::select! {
                        _ = done.changed() => break,
                        _ = tick.tick() => {
                            let mut frame = Vec::with_capacity(WA_FRAME_SAMPLES);
                            for _ in 0..WA_FRAME_SAMPLES {
                                frame.push((phase.sin() * 6000.0) as i16);
                                phase += step;
                            }
                            if tx.send(frame).await.is_err() {
                                break;
                            }
                        }
                    }
                }
            });
        }

        let active = ActiveCall {
            call_id,
            peer_jid,
            direction,
            handle: Some(handle),
            audio_token: audio_token.clone(),
            media_token: media_token.clone(),
            tx_pcm,
            rx_broadcast,
            done_tx,
            received_frames,
            audio_detected,
            playing,
            play_cancel: Arc::new(Mutex::new(None)),
            recording,
            recording_ready,
            rec_samples,
        };
        let status = active.status(audio_token, media_token);
        let mut map = self.devices.lock().expect("voip lock");
        let state = map.entry(device_id.to_owned()).or_default();
        state.last_ended = None;
        state.active = Some(Arc::new(Mutex::new(active)));
        status
    }

    /// Record remote end reason/code when a call is rejected or terminated by peer/server.
    pub fn note_remote_end(
        &self,
        device_id: &str,
        call_id: &str,
        end_reason: &str,
        end_code: Option<&str>,
    ) {
        let mut map = self.devices.lock().expect("voip lock");
        let Some(state) = map.get_mut(device_id) else {
            return;
        };
        let Some(call) = state.active.as_ref() else {
            return;
        };
        let guard = call.lock().expect("call lock");
        if guard.call_id != call_id {
            return;
        }
        let mut st = guard.status(None, None);
        st.state = "ended".into();
        let details = CallStatusDetails {
            end_reason: end_reason.to_owned(),
            end_code: end_code.unwrap_or_default().to_owned(),
        };
        let _ = guard.done_tx.send(true);
        drop(guard);
        state.active = None;
        state.last_ended = Some((st, details));
    }

    pub async fn hangup_call(
        &self,
        device: &DeviceInstance,
        call_id: &str,
    ) -> ApiResult<CallStatus> {
        let active = {
            let mut map = self.devices.lock().expect("voip lock");
            let mut state = map.get_mut(device.id());
            match state.as_mut().and_then(|s| s.active.take()) {
                Some(c) => {
                    let matches = {
                        let guard = c.lock().expect("call lock");
                        call_id.trim().is_empty() || guard.call_id == call_id.trim()
                    };
                    if matches {
                        Some(c)
                    } else {
                        if let Some(s) = state {
                            s.active = Some(c);
                        }
                        return Err(ApiError::not_found("call not found"));
                    }
                }
                None => None,
            }
        };

        let Some(call) = active else {
            return Ok(CallStatus {
                state: "idle".into(),
                ..Default::default()
            });
        };

        let (done_tx, play_cancel, status, maybe_rec, handle) = {
            let mut c = call.lock().expect("call lock");
            let play_cancel = c.play_cancel.lock().unwrap().take();
            let maybe_rec = if c.recording.swap(false, Ordering::SeqCst) {
                let samples = std::mem::take(&mut *c.rec_samples.lock().expect("rec lock"));
                c.recording_ready.store(true, Ordering::SeqCst);
                c.media_token
                    .clone()
                    .map(|tok| (c.call_id.clone(), tok, encode_wav_mono_16k(&samples)))
            } else {
                None
            };
            let mut st = c.status(None, None);
            st.state = "ended".into();
            (
                c.done_tx.clone(),
                play_cancel,
                st,
                maybe_rec,
                c.handle.take(),
            )
        };

        if let Some(tx) = play_cancel {
            let _ = tx.send(());
        }
        let _ = done_tx.send(true);
        {
            let mut map = self.devices.lock().expect("voip lock");
            let state = map.entry(device.id().to_owned()).or_default();
            state.last_ended = Some((
                status.clone(),
                CallStatusDetails {
                    end_reason: "local_hangup".into(),
                    end_code: String::new(),
                },
            ));
            if let Some((cid, tok, wav)) = maybe_rec {
                state.recordings.insert(
                    cid,
                    CompletedRecording {
                        completed_at: Instant::now(),
                        media_token: tok,
                        wav,
                    },
                );
            }
        }

        if let Some(handle) = handle {
            let _ = tokio::time::timeout(Duration::from_secs(5), handle.terminate()).await;
        }
        Ok(status)
    }

    pub fn call_status(&self, device: &DeviceInstance, include_details: bool) -> CallStatus {
        let mut map = self.devices.lock().expect("voip lock");
        let Some(state) = map.get_mut(device.id()) else {
            return CallStatus {
                state: "idle".into(),
                ..Default::default()
            };
        };
        if let Some(ref call) = state.active {
            let guard = call.lock().expect("call lock");
            let mut st = guard.status(None, None);
            if st.state == "ended" {
                drop(guard);
                state.active = None;
                let details = CallStatusDetails {
                    end_reason: "unknown".into(),
                    end_code: String::new(),
                };
                state.last_ended = Some((st.clone(), details.clone()));
                if include_details {
                    st.details = Some(details);
                }
                return st;
            }
            if include_details {
                st.details = Some(CallStatusDetails::default());
            }
            return st;
        }
        if let Some((mut st, details)) = state.last_ended.clone() {
            if include_details {
                st.details = Some(details);
            }
            return st;
        }
        CallStatus {
            state: "idle".into(),
            ..Default::default()
        }
    }

    /// Consumes the single-use `audio_token` and returns a live PCM bridge.
    pub fn open_audio(
        &self,
        device_id: &str,
        call_id: &str,
        token: &str,
    ) -> ApiResult<AudioStreamHandle> {
        let map = self.devices.lock().expect("voip lock");
        let call = map
            .get(device_id)
            .and_then(|s| s.active.as_ref())
            .ok_or_else(|| ApiError::not_found("no active call"))?;
        let mut guard = call.lock().expect("call lock");
        if guard.call_id != call_id {
            return Err(ApiError::not_found("call not found"));
        }
        let Some(expected) = guard.audio_token.as_deref() else {
            return Err(ApiError::new(
                axum::http::StatusCode::UNAUTHORIZED,
                "INVALID_TOKEN",
                "audio token already used or unavailable",
            ));
        };
        if !bool::from(expected.as_bytes().ct_eq(token.as_bytes())) {
            return Err(ApiError::new(
                axum::http::StatusCode::UNAUTHORIZED,
                "INVALID_TOKEN",
                "invalid audio token",
            ));
        }
        // Single-use ticket: consume immediately.
        guard.audio_token = None;
        Ok(AudioStreamHandle {
            tx_pcm: guard.tx_pcm.clone(),
            rx_bytes: guard.rx_broadcast.subscribe(),
            done: guard.done_tx.subscribe(),
            recording: guard.recording.clone(),
            rec_samples: guard.rec_samples.clone(),
        })
    }

    pub async fn control_media(
        &self,
        device: &DeviceInstance,
        token: &str,
        req: MediaRequest,
        audio_bytes: Option<Vec<u8>>,
    ) -> ApiResult<CallStatus> {
        let call = {
            let map = self.devices.lock().expect("voip lock");
            map.get(device.id())
                .and_then(|s| s.active.clone())
                .ok_or_else(|| ApiError::not_found("no active call"))?
        };

        let (
            call_id,
            tx_pcm,
            playing,
            play_cancel,
            recording,
            recording_ready,
            rec_samples,
            media_tok,
        ) = {
            let guard = call.lock().expect("call lock");
            if !req.call_id.trim().is_empty() && guard.call_id != req.call_id.trim() {
                return Err(ApiError::not_found("call not found"));
            }
            let Some(expected) = guard.media_token.as_deref() else {
                return Err(ApiError::new(
                    axum::http::StatusCode::UNAUTHORIZED,
                    "INVALID_TOKEN",
                    "media control is not enabled for this call",
                ));
            };
            if !bool::from(expected.as_bytes().ct_eq(token.as_bytes())) {
                return Err(ApiError::new(
                    axum::http::StatusCode::UNAUTHORIZED,
                    "INVALID_TOKEN",
                    "invalid media token",
                ));
            }
            (
                guard.call_id.clone(),
                guard.tx_pcm.clone(),
                guard.playing.clone(),
                guard.play_cancel.clone(),
                guard.recording.clone(),
                guard.recording_ready.clone(),
                guard.rec_samples.clone(),
                expected.to_owned(),
            )
        };

        match req.action.trim() {
            "play" => {
                let raw = audio_bytes
                    .filter(|b| !b.is_empty())
                    .ok_or_else(|| ApiError::validation("audio file is required for play"))?;
                let samples = decode_to_pcm_16k(&raw)
                    .await
                    .map_err(|e| ApiError::internal(format!("failed to decode audio: {e}")))?;
                if let Some(prev) = play_cancel.lock().unwrap().take() {
                    let _ = prev.send(());
                }
                let (cancel_tx, mut cancel_rx) = oneshot::channel();
                *play_cancel.lock().unwrap() = Some(cancel_tx);
                playing.store(true, Ordering::SeqCst);
                let playing_flag = playing.clone();
                let rec_flag = recording.clone();
                let rec_buf = rec_samples.clone();
                tokio::spawn(async move {
                    let mut tick = tokio::time::interval(Duration::from_millis(60));
                    for chunk in samples.chunks(WA_FRAME_SAMPLES) {
                        tokio::select! {
                            _ = &mut cancel_rx => break,
                            _ = tick.tick() => {
                                let mut frame = chunk.to_vec();
                                frame.resize(WA_FRAME_SAMPLES, 0);
                                if rec_flag.load(Ordering::Relaxed) {
                                    let mut buf = rec_buf.lock().expect("rec lock");
                                    if buf.len() + frame.len() <= MAX_RECORDING_SAMPLES {
                                        buf.extend_from_slice(&frame);
                                    }
                                }
                                if tx_pcm.send(frame).await.is_err() {
                                    break;
                                }
                            }
                        }
                    }
                    playing_flag.store(false, Ordering::SeqCst);
                });
            }
            "stop" => {
                if let Some(prev) = play_cancel.lock().unwrap().take() {
                    let _ = prev.send(());
                }
                playing.store(false, Ordering::SeqCst);
            }
            "record_start" => {
                if !req.consent {
                    return Err(ApiError::validation(
                        "consent must be true before recording a call",
                    ));
                }
                rec_samples.lock().expect("rec lock").clear();
                recording_ready.store(false, Ordering::SeqCst);
                recording.store(true, Ordering::SeqCst);
            }
            "record_stop" => {
                recording.store(false, Ordering::SeqCst);
                let samples = std::mem::take(&mut *rec_samples.lock().expect("rec lock"));
                let wav = encode_wav_mono_16k(&samples);
                recording_ready.store(true, Ordering::SeqCst);
                let mut map = self.devices.lock().expect("voip lock");
                let state = map.entry(device.id().to_owned()).or_default();
                state
                    .recordings
                    .retain(|_, r| r.completed_at.elapsed() <= RECORDING_TTL);
                state.recordings.insert(
                    call_id,
                    CompletedRecording {
                        completed_at: Instant::now(),
                        media_token: media_tok,
                        wav,
                    },
                );
            }
            other => {
                return Err(ApiError::validation(format!(
                    "unsupported media action: {other:?}"
                )));
            }
        }

        let guard = call.lock().expect("call lock");
        Ok(guard.status(None, None))
    }

    pub fn get_recording(&self, device_id: &str, call_id: &str, token: &str) -> ApiResult<Vec<u8>> {
        let mut map = self.devices.lock().expect("voip lock");
        let state = map
            .get_mut(device_id)
            .ok_or_else(|| ApiError::not_found("recording not found"))?;
        state
            .recordings
            .retain(|_, r| r.completed_at.elapsed() <= RECORDING_TTL);
        let rec = state
            .recordings
            .get(call_id.trim())
            .ok_or_else(|| ApiError::not_found("recording not found or expired"))?;
        if !bool::from(rec.media_token.as_bytes().ct_eq(token.as_bytes())) {
            return Err(ApiError::new(
                axum::http::StatusCode::UNAUTHORIZED,
                "INVALID_TOKEN",
                "invalid media token",
            ));
        }
        Ok(rec.wav.clone())
    }
}

pub fn pcm_i16_to_le_bytes(samples: &[i16]) -> Vec<u8> {
    let mut out = Vec::with_capacity(samples.len() * 2);
    for &s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

pub fn pcm_le_bytes_to_i16(bytes: &[u8]) -> Option<Vec<i16>> {
    if bytes.len() != AUDIO_FRAME_BYTES {
        return None;
    }
    let mut out = Vec::with_capacity(WA_FRAME_SAMPLES);
    for &chunk in bytes.as_chunks::<2>().0 {
        out.push(i16::from_le_bytes(chunk));
    }
    Some(out)
}

/// Encodes 16 kHz mono 16-bit signed PCM samples into a standard RIFF/WAVE file.
pub fn encode_wav_mono_16k(samples: &[i16]) -> Vec<u8> {
    let data_bytes = (samples.len() * 2) as u32;
    let mut wav = Vec::with_capacity(44 + data_bytes as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16u32.to_le_bytes()); // PCM fmt chunk size
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM format
    wav.extend_from_slice(&1u16.to_le_bytes()); // mono
    wav.extend_from_slice(&WA_SAMPLE_RATE.to_le_bytes());
    wav.extend_from_slice(&(WA_SAMPLE_RATE * 2).to_le_bytes()); // byte rate
    wav.extend_from_slice(&2u16.to_le_bytes()); // block align
    wav.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_bytes.to_le_bytes());
    for &s in samples {
        wav.extend_from_slice(&s.to_le_bytes());
    }
    wav
}

/// Transcodes WAV/MP3 bytes to 16 kHz mono s16le PCM via `ffmpeg`.
async fn decode_to_pcm_16k(input: &[u8]) -> anyhow::Result<Vec<i16>> {
    use tokio::io::AsyncWriteExt;
    let mut child = tokio::process::Command::new("ffmpeg")
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-i",
            "pipe:0",
            "-f",
            "s16le",
            "-acodec",
            "pcm_s16le",
            "-ar",
            "16000",
            "-ac",
            "1",
            "pipe:1",
        ])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(input).await?;
        drop(stdin);
    }
    let output = child.wait_with_output().await?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        anyhow::bail!("ffmpeg exited with {}: {}", output.status, stderr.trim());
    }
    let mut samples = Vec::with_capacity(output.stdout.len() / 2);
    for &chunk in output.stdout.as_chunks::<2>().0 {
        samples.push(i16::from_le_bytes(chunk));
    }
    Ok(samples)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_encoding_and_pcm_roundtrip() {
        let samples: Vec<i16> = (0..WA_FRAME_SAMPLES).map(|i| (i as i16) * 10).collect();
        let bytes = pcm_i16_to_le_bytes(&samples);
        assert_eq!(bytes.len(), AUDIO_FRAME_BYTES);
        assert_eq!(pcm_le_bytes_to_i16(&bytes).unwrap(), samples);
        assert!(pcm_le_bytes_to_i16(&[0u8; 10]).is_none());

        let wav = encode_wav_mono_16k(&samples);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(&wav[36..40], b"data");
        assert_eq!(wav.len(), 44 + AUDIO_FRAME_BYTES);
    }
}
