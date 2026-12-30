//! Detection engine: state machine, sampling cadence, motion gating, matching, camera drop/reconnect.
//!
//! # States
//! - **StartScan**: ~5 s of active sampling after start/resume/camera recovery; full detection and matching
//!   at `inference_fps` on frames sampled at `active_capture_fps`.
//! - **Idle**: 5 fps sampling, 320x180 grayscale frame-difference gate, no inference except one heartbeat
//!   frame every `heartbeat_ms`; exits to DeepIdle after `deep_idle_enter_after_ms` without motion.
//! - **DeepIdle**: 2 fps sampling, motion gate only (no inference); optionally unloads the recognition session.
//! - **Active**: 15 fps sampling, inference at `inference_fps`; returns to Idle after `active_exit_after_ms`
//!   without motion or a detected face. This split (capture 15 fps, inference 4-5 fps) keeps the active
//!   CPU within the 30% single-core budget.
//! - **Paused**: camera closed (LED off), loop idle until resume/stop.
//! - **CameraLost**: camera dropped/unplugged; reopen attempts use the back-off schedule
//!   (2 s -> 5 s -> 10 s, then 10 s) and success re-enters StartScan.
//!
//! The worker owns one thread. Every command goes through a channel; status changes are delivered through the
//! event handler synchronously on the worker thread. `EngineCore` (private) contains all logic and is
//! unit-tested with a fake clock and shared mock camera/analyzer.

use crate::camera::{CameraError, CameraStatus, FrameSource};
use crate::config::{EngineTuning, MatchConfig, Sensitivity};
use crate::face::{cosine, FaceAnalyzer};
use crate::imgutil::gray_320x180;
use crate::matcher::{AlertKind, MatchState};
use crate::motion::{MotionConfig, MotionDecision, MotionMetrics, MotionGate};
use crate::profile::{now_unix_ms, Profile};
use crate::store::Settings;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Default capture width (1280x720 for 0.5-3 m face sizes).
pub const DEFAULT_CAPTURE_WIDTH: u32 = 1280;
/// Default capture height.
pub const DEFAULT_CAPTURE_HEIGHT: u32 = 720;
/// Default camera frame rate requested from the capture layer (the engine samples it slower).
pub const DEFAULT_CAPTURE_FPS: u32 = 30;

/// Factory that opens a camera when needed (called on start, resume and reconnect).
pub type CameraFactory = Box<dyn Fn() -> Result<Box<dyn FrameSource>, CameraError> + Send>;
/// Factory that creates the face analyzer inside the engine thread.
pub type AnalyzerFactory = Box<dyn Fn() -> Box<dyn FaceAnalyzer> + Send>;

/// Monitoring sub-mode while the engine is running.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineMode {
    /// Initial scan after start/resume/camera recovery (about 5 s).
    StartScan,
    /// Low-rate watch (about 5 fps) with motion gate and heartbeat.
    Idle,
    /// Deep sleep (about 2 fps), motion gate only.
    DeepIdle,
    /// Motion detected: 15 fps sampling, limited-rate inference.
    Active,
}

impl EngineMode {
    /// Stable identifier for events/logs.
    pub fn as_str(self) -> &'static str {
        match self {
            EngineMode::StartScan => "start_scan",
            EngineMode::Idle => "idle",
            EngineMode::DeepIdle => "deep_idle",
            EngineMode::Active => "active",
        }
    }
}

/// Engine status surfaced to the UI (`engine-status-changed`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum EngineStatus {
    /// No detection running.
    Stopped,
    /// Running with the given sub-mode.
    Monitoring {
        /// Active profile id.
        profile_id: String,
        /// Active profile name.
        profile_name: String,
        /// Current sub-mode.
        mode: EngineMode,
    },
    /// User paused detection (camera closed).
    Paused {
        /// Active profile id.
        profile_id: String,
        /// Active profile name.
        profile_name: String,
        /// Human-readable reason.
        reason: String,
    },
    /// Camera lost; reconnect in progress.
    CameraLost {
        /// Active profile id.
        profile_id: String,
        /// Active profile name.
        profile_name: String,
        /// Number of the next reconnect attempt (1-based).
        retrying: u32,
        /// Delay until the next attempt (ms).
        next_retry_ms: u64,
    },
}

/// Events delivered by the engine to the host (mapped to `engine-status-changed`,
/// `camera-status-changed` and `alert-triggered` by the Tauri layer).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum CoreEvent {
    /// Engine status changed.
    EngineStatusChanged(EngineStatus),
    /// Camera status changed (connected / no camera / busy / denied / error).
    CameraStatusChanged(CameraStatus),
    /// Target confirmed; show the alert and optionally play the sound.
    AlertTriggered {
        /// Profile id.
        profile_id: String,
        /// Profile name.
        profile_name: String,
        /// Best similarity that triggered the alert.
        similarity: f32,
        /// Wall-clock time (Unix ms).
        at_unix_ms: u64,
        /// High-confidence single frame or confirmed hits.
        kind: AlertKind,
    },
    /// Internal error that did not stop the engine (e.g. analyzer failure); safe to log.
    EngineError {
        /// Safe error detail (no image data).
        detail: String,
    },
}

/// Configuration needed to start an engine.
pub struct EngineConfig {
    /// Timing / sampling parameters.
    pub tuning: EngineTuning,
    /// Matching thresholds and confirmation settings.
    pub match_cfg: MatchConfig,
    /// Opens the camera (`camera::open_first_camera` in production).
    pub camera_factory: CameraFactory,
    /// Creates the face analyzer (`ModelAnalyzer` in production).
    pub analyzer_factory: AnalyzerFactory,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Running(EngineMode),
    Paused,
    CameraLost,
}

enum Command {
    Pause,
    Resume,
    Stop,
    SetSensitivity(Sensitivity),
    /// Apply the timing-related Settings while running (no restart, no state reset).
    SetTiming(Settings),
}

/// A running detection engine. Dropping it sends `Stop` and joins the worker thread.
pub struct Engine {
    tx: Sender<Command>,
    join: Option<JoinHandle<()>>,
}

impl Engine {
    /// Start detection for `profile`. The worker immediately tries to open the camera and enter StartScan;
    /// all outcomes (status changes, alerts, camera errors) are delivered to `handler`.
    pub fn start(
        config: EngineConfig,
        profile: Profile,
        settings: Settings,
        handler: impl Fn(CoreEvent) + Send + 'static,
    ) -> crate::error::Result<Engine> {
        if profile.embeddings.is_empty() {
            return Err(crate::error::CoreError::Engine { detail: "profile has no learned embeddings".into() });
        }
        let (tx, rx) = channel();
        let join = std::thread::Builder::new()
            .name("boss-core-engine".into())
            .spawn(move || worker(config, profile, settings, Box::new(handler), rx))
            .map_err(|e| crate::error::CoreError::Engine { detail: format!("spawn engine thread: {e}") })?;
        Ok(Engine { tx, join: Some(join) })
    }

    /// Close the camera and pause detection (LED off).
    pub fn pause(&self) {
        let _ = self.tx.send(Command::Pause);
    }
    /// Resume detection: reopens the camera and runs a fresh StartScan.
    pub fn resume(&self) {
        let _ = self.tx.send(Command::Resume);
    }
    /// Stop detection, close the camera, unload model sessions and end the worker thread.
    pub fn stop(&self) {
        let _ = self.tx.send(Command::Stop);
    }
    /// Stop and wait for the worker thread to exit.
    pub fn shutdown(&mut self) {
        let _ = self.tx.send(Command::Stop);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
    /// Change sensitivity immediately (takes effect on the next inference pass).
    pub fn set_sensitivity(&self, sensitivity: Sensitivity) {
        let _ = self.tx.send(Command::SetSensitivity(sensitivity));
    }

    /// Apply the user's timing settings to the running engine **without restarting the camera or the
    /// engine and without resetting the current state**: updates the matcher's re-arm cooldown
    /// (`leave_cooldown_secs`) and confirmation window (`confirm_window_ms`), and the scan duration,
    /// active-exit, deep-idle and heartbeat durations used by subsequent timing decisions. Calls
    /// [`Settings::engine_tuning`] / [`Settings::match_config`] (same clamping) inside the worker.
    /// Safe in any state (running / paused / camera lost); if the worker has stopped the call is a no-op.
    pub fn set_timing(&self, settings: &Settings) {
        let _ = self.tx.send(Command::SetTiming(settings.clone()));
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.tx.send(Command::Stop);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

fn worker(
    config: EngineConfig,
    profile: Profile,
    settings: Settings,
    handler: Box<dyn Fn(CoreEvent) + Send>,
    rx: Receiver<Command>,
) {
    let mut core = EngineCore::new(config, profile, settings, handler, Instant::now());
    core.begin(Instant::now());
    let mut queue: VecDeque<Command> = VecDeque::new();
    loop {
        let now = Instant::now();
        let mut stop = false;
        if let Some(c) = queue.pop_front() {
            stop |= core.apply_command(c, now);
        }
        while let Ok(c) = rx.try_recv() {
            stop |= core.apply_command(c, now);
        }
        if stop {
            break;
        }
        core.tick(Instant::now());
        let wait = core.next_wait(Instant::now());
        match rx.recv_timeout(wait) {
            Ok(c) => queue.push_back(c),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                core.apply_command(Command::Stop, Instant::now());
                break;
            }
        }
    }
}

struct EngineCore {
    tuning: EngineTuning,
    sensitivity: Sensitivity,
    profile: Profile,
    handler: Box<dyn Fn(CoreEvent) + Send>,
    camera_factory: CameraFactory,
    analyzer: Box<dyn FaceAnalyzer>,
    camera: Option<Box<dyn FrameSource>>,
    gate: MotionGate,
    matcher: MatchState,
    mode: Mode,
    mode_since: Instant,
    last_activity: Instant,
    next_sample_at: Instant,
    next_inference_at: Instant,
    next_heartbeat_at: Instant,
    last_frame_at: Option<Instant>,
    reconnect_at: Option<Instant>,
    reconnect_attempt: u32,
    idle_baseline: Vec<MotionMetrics>,
    /// Set after an analyzer/model failure in the current StartScan session; inference then stops retrying
    /// until the next StartScan (start / resume / camera recovery). The error is emitted once.
    analyzer_error: Option<String>,
}

impl EngineCore {
    fn new(
        config: EngineConfig,
        profile: Profile,
        settings: Settings,
        handler: Box<dyn Fn(CoreEvent) + Send>,
        now: Instant,
    ) -> Self {
        let analyzer = (config.analyzer_factory)();
        Self {
            tuning: config.tuning,
            sensitivity: settings.sensitivity,
            profile,
            handler,
            camera_factory: config.camera_factory,
            analyzer,
            camera: None,
            gate: MotionGate::new(MotionConfig::default()),
            matcher: MatchState::new(config.match_cfg, settings.sensitivity),
            mode: Mode::Paused,
            mode_since: now,
            last_activity: now,
            next_sample_at: now,
            next_inference_at: now,
            next_heartbeat_at: now,
            last_frame_at: None,
            reconnect_at: None,
            reconnect_attempt: 0,
            idle_baseline: Vec::new(),
            analyzer_error: None,
        }
    }

    fn emit(&self, event: CoreEvent) {
        (self.handler)(event);
    }

    fn emit_status(&self) {
        let status = match self.mode {
            Mode::Running(mode) => EngineStatus::Monitoring {
                profile_id: self.profile.id.clone(),
                profile_name: self.profile.name.clone(),
                mode,
            },
            Mode::Paused => EngineStatus::Paused {
                profile_id: self.profile.id.clone(),
                profile_name: self.profile.name.clone(),
                reason: "用户暂停".into(),
            },
            Mode::CameraLost => {
                EngineStatus::CameraLost {
                    profile_id: self.profile.id.clone(),
                    profile_name: self.profile.name.clone(),
                    retrying: self.reconnect_attempt,
                    next_retry_ms: self.last_backoff_ms(),
                }
            }
        };
        self.emit(CoreEvent::EngineStatusChanged(status));
    }

    fn last_backoff_ms(&self) -> u64 {
        let n = self.tuning.reconnect_backoff_ms.len().max(1);
        let idx = (self.reconnect_attempt.saturating_sub(1) as usize).min(n - 1);
        self.tuning.reconnect_backoff_ms[idx]
    }

    fn backoff_for_attempt(&self, attempt: u32) -> u64 {
        let n = self.tuning.reconnect_backoff_ms.len().max(1);
        let idx = (attempt.saturating_sub(1) as usize).min(n - 1);
        self.tuning.reconnect_backoff_ms[idx]
    }

    fn begin(&mut self, now: Instant) {
        self.reconnect_attempt = 0;
        self.open_camera_attempt(now);
    }

    fn open_camera_attempt(&mut self, now: Instant) {
        match (self.camera_factory)() {
            Ok(cam) => {
                let name = cam.device_name();
                self.camera = Some(cam);
                self.reconnect_attempt = 0;
                self.reconnect_at = None;
                self.last_frame_at = None;
                self.emit(CoreEvent::CameraStatusChanged(CameraStatus::Connected { name }));
                self.begin_start_scan(now);
            }
            Err(e) => {
                self.emit(CoreEvent::CameraStatusChanged(CameraStatus::from_error(&e)));
                self.enter_camera_lost(now);
            }
        }
    }

    fn begin_start_scan(&mut self, now: Instant) {
        // A new detection session starts from the default baseline thresholds and gives a failed analyzer one
        // fresh load attempt (the previous session's error is cleared).
        self.gate = MotionGate::new(MotionConfig::default());
        self.matcher.reset();
        self.idle_baseline.clear();
        self.analyzer_error = None;
        self.mode = Mode::Running(EngineMode::StartScan);
        self.mode_since = now;
        self.last_activity = now;
        self.next_sample_at = now;
        self.next_inference_at = now;
        self.next_heartbeat_at = now + self.heartbeat_interval();
        self.emit_status();
    }

    fn enter_camera_lost(&mut self, now: Instant) {
        self.camera = None;
        self.reconnect_attempt = self.reconnect_attempt.saturating_add(1);
        let delay = self.backoff_for_attempt(self.reconnect_attempt);
        self.mode = Mode::CameraLost;
        self.mode_since = now;
        self.reconnect_at = Some(now + Duration::from_millis(delay));
        self.emit_status();
    }

    fn enter_mode(&mut self, now: Instant, mode: EngineMode) {
        self.mode = Mode::Running(mode);
        self.mode_since = now;
        self.next_sample_at = now;
        self.next_inference_at = now;
        match mode {
            EngineMode::StartScan => {
                self.gate.reset();
                self.matcher.reset();
                self.idle_baseline.clear();
                self.last_activity = now;
                self.next_heartbeat_at = now + self.heartbeat_interval();
            }
            EngineMode::Idle => {
                self.idle_baseline.clear();
                self.next_heartbeat_at = now + self.heartbeat_interval();
            }
            EngineMode::DeepIdle => {
                if self.tuning.unload_recognizer_in_deep_idle {
                    self.analyzer.unload();
                }
            }
            EngineMode::Active => {}
        }
        self.emit_status();
    }

    fn heartbeat_interval(&self) -> Duration {
        Duration::from_millis(self.tuning.heartbeat_ms.max(1))
    }

    fn sample_interval(&self, mode: EngineMode) -> Duration {
        let fps = match mode {
            EngineMode::StartScan | EngineMode::Active => self.tuning.active_capture_fps,
            EngineMode::Idle => self.tuning.idle_fps,
            EngineMode::DeepIdle => self.tuning.deep_idle_fps,
        };
        Duration::from_secs_f64(1.0 / fps.max(0.1))
    }

    fn inference_interval(&self) -> Duration {
        Duration::from_secs_f64(1.0 / self.tuning.inference_fps.max(0.1))
    }

    fn check_transitions(&mut self, now: Instant) {
        let Mode::Running(mode) = self.mode else { return };
        match mode {
            EngineMode::StartScan => {
                if now.saturating_duration_since(self.mode_since) >= Duration::from_millis(self.tuning.scan_duration_ms) {
                    let recently_active = now.saturating_duration_since(self.last_activity)
                        < Duration::from_millis(self.tuning.active_exit_after_ms);
                    if recently_active {
                        self.enter_mode(now, EngineMode::Active);
                    } else {
                        self.enter_mode(now, EngineMode::Idle);
                    }
                }
            }
            EngineMode::Active => {
                if now.saturating_duration_since(self.last_activity) >= Duration::from_millis(self.tuning.active_exit_after_ms) {
                    // Leaving Active relaxes any noise-floor-raised motion thresholds halfway back to the default
                    // baseline; Idle re-calibration raises them again if the real noise floor still needs it.
                    self.gate.relax(0.5);
                    self.enter_mode(now, EngineMode::Idle);
                }
            }
            EngineMode::Idle => {
                if now.saturating_duration_since(self.last_activity) >= Duration::from_millis(self.tuning.deep_idle_enter_after_ms) {
                    // Long inactivity: relax once more so stale, raised thresholds cannot mask a real arrival.
                    self.gate.relax(0.5);
                    self.enter_mode(now, EngineMode::DeepIdle);
                }
            }
            EngineMode::DeepIdle => {}
        }
    }

    fn schedule_next_sample(&mut self, now: Instant) {
        let Mode::Running(mode) = self.mode else { return };
        let interval = self.sample_interval(mode);
        self.next_sample_at = now + interval;
    }

    fn tick(&mut self, now: Instant) {
        match self.mode {
            Mode::Paused => {}
            Mode::CameraLost => {
                if let Some(at) = self.reconnect_at {
                    if now >= at {
                        self.open_camera_attempt(now);
                    }
                }
            }
            Mode::Running(_) => {
                self.check_transitions(now);
                if let Mode::Running(_) = self.mode {
                    if now >= self.next_sample_at {
                        self.sample(now);
                    }
                }
            }
        }
    }

    fn sample(&mut self, now: Instant) {
        let timeout = Duration::from_millis(self.tuning.frame_wait_ms.max(1));
        let res = match self.camera.as_mut() {
            Some(c) => c.next_frame(timeout),
            None => Err(CameraError::DeviceLost { context: "camera not open".into(), hresult: None }),
        };
        let frame = match res {
            Ok(f) => f,
            Err(CameraError::Timeout { .. }) => {
                let stall = Duration::from_millis(self.tuning.stall_timeout_ms.max(1));
                let stale = match self.last_frame_at {
                    Some(t) => now.saturating_duration_since(t) >= stall,
                    None => now.saturating_duration_since(self.mode_since) >= stall,
                };
                if stale {
                    let e = CameraError::Timeout {
                        context: format!("no frame for {} ms (device stalled)", stall.as_millis()),
                    };
                    self.emit(CoreEvent::CameraStatusChanged(CameraStatus::from_error(&e)));
                    self.enter_camera_lost(now);
                } else {
                    self.schedule_next_sample(now);
                }
                return;
            }
            Err(e) => {
                self.emit(CoreEvent::CameraStatusChanged(CameraStatus::from_error(&e)));
                self.enter_camera_lost(now);
                return;
            }
        };
        self.last_frame_at = Some(now);
        let (w, h) = (frame.width, frame.height);
        if w == 0 || h == 0 {
            self.schedule_next_sample(now);
            return;
        }
        // Take ownership of the RGB24 buffer instead of cloning it (one less ~2.7 MB copy per sample).
        let rgb = frame.into_rgb24();
        if rgb.len() < (w as usize) * (h as usize) * 3 {
            self.schedule_next_sample(now);
            return;
        }
        let gray = match gray_320x180(&rgb, w, h) {
            Ok(g) if g.len() == 320 * 180 => g,
            _ => {
                self.schedule_next_sample(now);
                return;
            }
        };
        let (metrics, decision) = self.gate.update(&gray);
        let mode = match self.mode {
            Mode::Running(m) => m,
            _ => return,
        };
        let motion_wake = decision.is_wake();
        if motion_wake {
            self.last_activity = now;
        }
        match mode {
            EngineMode::StartScan | EngineMode::Active => {
                if now >= self.next_inference_at {
                    self.run_inference(now, &rgb, w, h);
                    self.next_inference_at = now + self.inference_interval();
                }
            }
            EngineMode::Idle => {
                if decision == MotionDecision::Idle {
                    self.idle_baseline.push(metrics);
                    if self.idle_baseline.len() >= 24 {
                        let samples = std::mem::take(&mut self.idle_baseline);
                        self.gate.recalibrate(&samples);
                    }
                }
                if now >= self.next_heartbeat_at {
                    self.run_inference(now, &rgb, w, h);
                    self.next_heartbeat_at = now + self.heartbeat_interval();
                }
            }
            EngineMode::DeepIdle => {}
        }
        if motion_wake && matches!(mode, EngineMode::Idle | EngineMode::DeepIdle) {
            self.enter_mode(now, EngineMode::Active);
        } else {
            self.schedule_next_sample(now);
        }
    }

    fn run_inference(&mut self, now: Instant, rgb: &[u8], w: u32, h: u32) {
        // An analyzer / model / runtime failure is a clear error path, not a per-frame busy retry.
        // The first failure emits exactly one EngineError and stops inference for the rest of this StartScan
        // session (start/resume/camera recovery starts a new session and retries the load once).
        if self.analyzer_error.is_some() {
            return;
        }
        if !self.analyzer.is_loaded() {
            if let Err(e) = self.analyzer.ensure_loaded() {
                let detail = e.to_string();
                self.analyzer_error = Some(detail.clone());
                self.emit(CoreEvent::EngineError { detail });
                return;
            }
        }
        let faces = match self.analyzer.analyze(rgb, w, h) {
            Ok(f) => f,
            Err(e) => {
                let detail = e.to_string();
                self.analyzer_error = Some(detail.clone());
                self.emit(CoreEvent::EngineError { detail });
                return;
            }
        };
        if !faces.is_empty() {
            self.last_activity = now;
        }
        let mut best: Option<f32> = None;
        for face in &faces {
            for emb in &self.profile.embeddings {
                if emb.len() != face.embedding.len() {
                    continue;
                }
                let s = cosine(emb, &face.embedding);
                best = Some(match best {
                    Some(b) => b.max(s),
                    None => s,
                });
            }
        }
        let outcome = self.matcher.update(now, best);
        if let Some(alert) = outcome.alert {
            self.emit(CoreEvent::AlertTriggered {
                profile_id: self.profile.id.clone(),
                profile_name: self.profile.name.clone(),
                similarity: alert.similarity,
                at_unix_ms: now_unix_ms(),
                kind: alert.kind,
            });
        }
    }

    fn next_wait(&self, now: Instant) -> Duration {
        let wait = match self.mode {
            Mode::Paused => Duration::from_millis(200),
            Mode::CameraLost => self
                .reconnect_at
                .map(|t| t.saturating_duration_since(now))
                .unwrap_or_else(|| Duration::from_millis(100)),
            Mode::Running(_) => self.next_sample_at.saturating_duration_since(now),
        };
        wait.clamp(Duration::from_millis(1), Duration::from_millis(500))
    }

    /// Apply a command; returns `true` when the worker should stop.
    fn apply_command(&mut self, cmd: Command, now: Instant) -> bool {
        match cmd {
            Command::Pause => {
                if matches!(self.mode, Mode::Running(_) | Mode::CameraLost) {
                    self.camera = None;
                    self.gate.reset();
                    self.matcher.reset();
                    self.idle_baseline.clear();
                    self.reconnect_at = None;
                    self.mode = Mode::Paused;
                    self.emit_status();
                }
                false
            }
            Command::Resume => {
                if matches!(self.mode, Mode::Paused) {
                    self.gate.reset();
                    self.matcher.reset();
                    self.idle_baseline.clear();
                    self.reconnect_attempt = 0;
                    self.open_camera_attempt(now);
                }
                false
            }
            Command::Stop => {
                self.camera = None;
                self.analyzer.unload();
                self.reconnect_at = None;
                self.mode = Mode::Paused;
                self.emit(CoreEvent::EngineStatusChanged(EngineStatus::Stopped));
                true
            }
            Command::SetSensitivity(s) => {
                self.sensitivity = s;
                self.matcher.set_sensitivity(s);
                false
            }
            Command::SetTiming(settings) => {
                // Update timings in place: no mode change, no camera restart, no matcher reset.
                let tuning = settings.engine_tuning();
                let match_cfg = settings.match_config();
                self.tuning.scan_duration_ms = tuning.scan_duration_ms;
                self.tuning.active_exit_after_ms = tuning.active_exit_after_ms;
                self.tuning.deep_idle_enter_after_ms = tuning.deep_idle_enter_after_ms;
                self.tuning.heartbeat_ms = tuning.heartbeat_ms;
                self.matcher.set_timing(match_cfg.leave_cooldown_ms, match_cfg.confirm_window_ms);
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::{Frame, SharedFrameHandle, SharedFrameSource};
    use crate::face::AnalyzedFace;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct AnalyzerState {
        analyze_calls: AtomicUsize,
        ensure_calls: AtomicUsize,
        unload_calls: AtomicUsize,
        loaded: AtomicBool,
        fail_analyze: AtomicBool,
        fail_ensure: AtomicBool,
        similarity_mode: Mutex<Option<f32>>, // Some(sim) => return an embedding giving ~sim with profile [1,0,..]
    }

    struct MockAnalyzer {
        state: Arc<AnalyzerState>,
    }

    impl FaceAnalyzer for MockAnalyzer {
        fn analyze(&mut self, _rgb: &[u8], _width: u32, _height: u32) -> crate::error::Result<Vec<AnalyzedFace>> {
            self.state.analyze_calls.fetch_add(1, Ordering::SeqCst);
            if self.state.fail_analyze.load(Ordering::SeqCst) {
                return Err(crate::error::CoreError::Engine { detail: "mock analyze failure".into() });
            }
            if !self.state.loaded.load(Ordering::SeqCst) {
                self.ensure_loaded()?;
            }
            let mode = *self.state.similarity_mode.lock().unwrap();
            match mode {
                None => Ok(Vec::new()),
                Some(sim) => {
                    // profile embedding is [1,0,...]; construct a unit vector whose dot product equals `sim`.
                    let mut emb = vec![0f32; 512];
                    emb[0] = sim.clamp(-1.0, 1.0);
                    emb[1] = (1.0 - sim * sim).max(0.0).sqrt();
                    Ok(vec![AnalyzedFace { bbox: [10.0, 10.0, 110.0, 110.0], score: 0.9, embedding: emb }])
                }
            }
        }
        fn unload(&mut self) {
            self.state.unload_calls.fetch_add(1, Ordering::SeqCst);
            self.state.loaded.store(false, Ordering::SeqCst);
        }
        fn ensure_loaded(&mut self) -> crate::error::Result<()> {
            self.state.ensure_calls.fetch_add(1, Ordering::SeqCst);
            if self.state.fail_ensure.load(Ordering::SeqCst) {
                return Err(crate::error::CoreError::Engine { detail: "mock load failure".into() });
            }
            self.state.loaded.store(true, Ordering::SeqCst);
            Ok(())
        }
        fn is_loaded(&self) -> bool {
            self.state.loaded.load(Ordering::SeqCst) && !self.state.fail_ensure.load(Ordering::SeqCst)
        }
    }

    fn test_tuning() -> EngineTuning {
        EngineTuning {
            scan_duration_ms: 100,
            active_exit_after_ms: 80,
            deep_idle_enter_after_ms: 250,
            heartbeat_ms: 100,
            idle_fps: 50.0,
            deep_idle_fps: 50.0,
            active_capture_fps: 50.0,
            inference_fps: 50.0,
            frame_wait_ms: 1,
            stall_timeout_ms: 400,
            reconnect_backoff_ms: [10, 20, 40],
            unload_recognizer_in_deep_idle: false,
            det_size: 640,
            intra_threads: 1,
        }
    }

    fn solid_frame(w: u32, h: u32, v: u8) -> Frame {
        Frame::from_rgb24(w, h, vec![v; (w * h * 3) as usize])
    }

    fn test_profile(sim: f32) -> (Profile, Frame) {
        let _ = sim;
        (
            Profile {
                id: "ptest-1".into(),
                name: "Boss".into(),
                created_at_ms: 1,
                updated_at_ms: 1,
                embeddings: vec![{ let mut e = vec![0f32; 512]; e[0] = 1.0; e }],
                thumbnail_jpeg: None,
            },
            solid_frame(64, 48, 100),
        )
    }

    type Events = Arc<Mutex<Vec<CoreEvent>>>;

    fn build(
        tuning: EngineTuning,
        camera: CameraFactory,
        analyzer: Arc<AnalyzerState>,
        events: &Events,
        now: Instant,
    ) -> EngineCore {
        build_with(tuning, MatchConfig::default(), camera, analyzer, events, now)
    }

    fn build_with(
        tuning: EngineTuning,
        match_cfg: MatchConfig,
        camera: CameraFactory,
        analyzer: Arc<AnalyzerState>,
        events: &Events,
        now: Instant,
    ) -> EngineCore {
        let (profile, _) = test_profile(0.0);
        let state = analyzer.clone();
        let ev = events.clone();
        let handler = Box::new(move |e: CoreEvent| ev.lock().unwrap().push(e));
        let config = EngineConfig {
            tuning,
            match_cfg,
            camera_factory: camera,
            analyzer_factory: Box::new(move || Box::new(MockAnalyzer { state: state.clone() })),
        };
        EngineCore::new(config, profile, Settings::default(), handler, now)
    }

    fn alerts(events: &Events) -> Vec<(String, String, f32, AlertKind)> {
        events
            .lock()
            .unwrap()
            .iter()
            .filter_map(|e| match e {
                CoreEvent::AlertTriggered { profile_id, profile_name, similarity, kind, .. } => {
                    Some((profile_id.clone(), profile_name.clone(), *similarity, *kind))
                }
                _ => None,
            })
            .collect()
    }

    fn modes(events: &Events) -> Vec<EngineMode> {
        events
            .lock()
            .unwrap()
            .iter()
            .filter_map(|e| match e {
                CoreEvent::EngineStatusChanged(EngineStatus::Monitoring { mode, .. }) => Some(*mode),
                _ => None,
            })
            .collect()
    }

    fn camera_from_handle(handle: SharedFrameHandle) -> CameraFactory {
        Box::new(move || Ok(Box::new(SharedFrameSource::new("mock cam", handle.clone())) as Box<dyn FrameSource>))
    }

    #[test]
    fn modes_progress_scan_idle_deep_idle_and_wake_to_active() {
        let base = Instant::now();
        let handle = SharedFrameHandle::new(solid_frame(64, 48, 100));
        let analyzer = Arc::new(AnalyzerState { loaded: AtomicBool::new(true), ..Default::default() });
        let events: Events = Arc::new(Mutex::new(Vec::new()));
        let mut core = build(test_tuning(), camera_from_handle(handle.clone()), analyzer.clone(), &events, base);
        core.begin(base);
        for ms in (0..=800).step_by(5) {
            let now = base + Duration::from_millis(ms);
            if ms == 320 {
                // Big change: a dark frame replaces the light one -> strong motion wake.
                handle.set_frame(solid_frame(64, 48, 20));
            }
            core.tick(now);
        }
        let m = modes(&events);
        // StartScan at 0, Idle after 100 ms (no motion), DeepIdle at 250 ms, Active at 320 ms.
        let expect_prefix = [EngineMode::StartScan, EngineMode::Idle, EngineMode::DeepIdle, EngineMode::Active];
        assert!(m.len() >= 4, "modes: {m:?}");
        assert_eq!(&m[..4], &expect_prefix, "modes: {m:?}");
        // After waking at 320 with no further motion, Active exits 80 ms later (to Idle) and DeepIdle follows
        // 250 ms after the last activity (320 + 250 = 570).
        assert!(m[4..].contains(&EngineMode::Idle), "active should exit to idle: {m:?}");
        assert!(m[4..].contains(&EngineMode::DeepIdle), "idle should sink to deep idle: {m:?}");
        // No camera error, and idle heartbeat ran at least once: analyze calls >= 3 (scan + active + heartbeat).
        assert!(analyzer.analyze_calls.load(Ordering::SeqCst) >= 3, "analyze calls: {}", analyzer.analyze_calls.load(Ordering::SeqCst));
        assert_eq!(core.mode, Mode::Running(EngineMode::DeepIdle), "ends in DeepIdle: {:?}", core.mode);
    }

    #[test]
    fn motion_during_scan_keeps_active_then_idles() {
        let base = Instant::now();
        let handle = SharedFrameHandle::new(solid_frame(32, 32, 100));
        let analyzer = Arc::new(AnalyzerState { loaded: AtomicBool::new(true), ..Default::default() });
        let events: Events = Arc::new(Mutex::new(Vec::new()));
        let mut tuning = test_tuning();
        tuning.active_exit_after_ms = 60;
        tuning.deep_idle_enter_after_ms = 10_000;
        let mut core = build(tuning, camera_from_handle(handle.clone()), analyzer.clone(), &events, base);
        core.begin(base);
        for ms in (0..=400).step_by(4) {
            let now = base + Duration::from_millis(ms);
            if ms == 72 {
                handle.set_frame(solid_frame(32, 32, 10));
            }
            core.tick(now);
        }
        let m = modes(&events);
        assert_eq!(m[0], EngineMode::StartScan);
        assert_eq!(m[1], EngineMode::Active, "motion before scan end keeps Active: {m:?}");
        assert!(m[2..].contains(&EngineMode::Idle), "exits to Idle after 60 ms without motion: {m:?}");
    }

    #[test]
    fn similarity_above_threshold_triggers_alert_event() {
        let base = Instant::now();
        let handle = SharedFrameHandle::new(solid_frame(32, 32, 120));
        let analyzer = Arc::new(AnalyzerState {
            loaded: AtomicBool::new(true),
            similarity_mode: Mutex::new(Some(0.60)),
            ..Default::default()
        });
        let events: Events = Arc::new(Mutex::new(Vec::new()));
        let mut core = build(test_tuning(), camera_from_handle(handle), analyzer, &events, base);
        core.begin(base);
        for ms in (0..=60).step_by(5) {
            core.tick(base + Duration::from_millis(ms));
        }
        let alerts: Vec<(String, String, f32, AlertKind)> = events
            .lock()
            .unwrap()
            .iter()
            .filter_map(|e| match e {
                CoreEvent::AlertTriggered { profile_id, profile_name, similarity, kind, .. } => {
                    Some((profile_id.clone(), profile_name.clone(), *similarity, *kind))
                }
                _ => None,
            })
            .collect();
        assert_eq!(alerts.len(), 1, "exactly one alert while target stays: {alerts:?}");
        assert_eq!(alerts[0].0, "ptest-1");
        assert_eq!(alerts[0].1, "Boss");
        assert!((alerts[0].2 - 0.60).abs() < 1e-4);
        assert_eq!(alerts[0].3, AlertKind::HighConfidence);
    }

    #[test]
    fn below_threshold_never_alerts() {
        let base = Instant::now();
        let handle = SharedFrameHandle::new(solid_frame(32, 32, 120));
        let analyzer = Arc::new(AnalyzerState {
            loaded: AtomicBool::new(true),
            similarity_mode: Mutex::new(Some(0.31)),
            ..Default::default()
        });
        let events: Events = Arc::new(Mutex::new(Vec::new()));
        let mut core = build(test_tuning(), camera_from_handle(handle), analyzer, &events, base);
        core.begin(base);
        for ms in (0..=400).step_by(5) {
            core.tick(base + Duration::from_millis(ms));
        }
        let any_alert = events.lock().unwrap().iter().any(|e| matches!(e, CoreEvent::AlertTriggered { .. }));
        assert!(!any_alert, "0.31 is below the balanced threshold 0.32");
    }

    #[test]
    fn camera_lost_retries_with_backoff_then_recovers() {
        let base = Instant::now();
        let handle = SharedFrameHandle::new(solid_frame(32, 32, 100));
        let opens = Arc::new(AtomicUsize::new(0));
        let opens2 = opens.clone();
        let handle2 = handle.clone();
        let camera: CameraFactory = Box::new(move || {
            let n = opens2.fetch_add(1, Ordering::SeqCst);
            if n == 0 {
                // First open succeeds, then the device is unplugged.
                let h = handle2.clone();
                h.set_error(Some(CameraError::DeviceLost { context: "mock unplug".into(), hresult: None }));
                Ok(Box::new(SharedFrameSource::new("mock cam", h)) as Box<dyn FrameSource>)
            } else {
                let h = SharedFrameHandle::new(solid_frame(32, 32, 100));
                Ok(Box::new(SharedFrameSource::new("mock cam", h)) as Box<dyn FrameSource>)
            }
        });
        let analyzer = Arc::new(AnalyzerState { loaded: AtomicBool::new(true), ..Default::default() });
        let events: Events = Arc::new(Mutex::new(Vec::new()));
        let mut core = build(test_tuning(), camera, analyzer.clone(), &events, base);
        core.begin(base);
        // t=0: opened; first sample (t=0) errors -> CameraLost, retry at +10 ms.
        core.tick(base);
        let lost: Vec<(u32, u64)> = events
            .lock()
            .unwrap()
            .iter()
            .filter_map(|e| match e {
                CoreEvent::EngineStatusChanged(EngineStatus::CameraLost { retrying, next_retry_ms, .. }) => {
                    Some((*retrying, *next_retry_ms))
                }
                _ => None,
            })
            .collect();
        assert_eq!(lost, vec![(1, 10)], "first loss schedules a 10 ms retry");
        assert_eq!(opens.load(Ordering::SeqCst), 1);
        core.tick(base + Duration::from_millis(10));
        assert_eq!(opens.load(Ordering::SeqCst), 2, "reconnected after backoff");
        let m = modes(&events);
        assert_eq!(m, vec![EngineMode::StartScan, EngineMode::StartScan], "fresh start scan after recovery");
        let cam_events: Vec<String> = events
            .lock()
            .unwrap()
            .iter()
            .filter_map(|e| match e {
                CoreEvent::CameraStatusChanged(s) => Some(s.to_string()),
                _ => None,
            })
            .collect();
        assert!(cam_events[0].starts_with("Connected"));
        assert!(cam_events.iter().any(|s| s.starts_with("Error")), "device-lost reported: {cam_events:?}");
    }

    #[test]
    fn open_failures_follow_backoff_schedule() {
        let base = Instant::now();
        let camera: CameraFactory = Box::new(|| {
            Err(CameraError::AccessDenied { context: "ActivateObject".into(), hresult: 0x80070005 })
        });
        let analyzer = Arc::new(AnalyzerState { loaded: AtomicBool::new(true), ..Default::default() });
        let events: Events = Arc::new(Mutex::new(Vec::new()));
        let mut core = build(test_tuning(), camera, analyzer, &events, base);
        core.begin(base);
        core.tick(base + Duration::from_millis(10)); // retry 2 fails
        core.tick(base + Duration::from_millis(30)); // retry 3 fails
        core.tick(base + Duration::from_millis(70)); // retry 4 fails
        core.tick(base + Duration::from_millis(110)); // retry 5 fails (clamped at 40)
        let lost: Vec<(u32, u64)> = events
            .lock()
            .unwrap()
            .iter()
            .filter_map(|e| match e {
                CoreEvent::EngineStatusChanged(EngineStatus::CameraLost { retrying, next_retry_ms, .. }) => {
                    Some((*retrying, *next_retry_ms))
                }
                _ => None,
            })
            .collect();
        assert_eq!(lost, vec![(1, 10), (2, 20), (3, 40), (4, 40), (5, 40)], "backoff 10,20,40,40,40");
        let cam_events: Vec<String> = events
            .lock()
            .unwrap()
            .iter()
            .filter_map(|e| match e {
                CoreEvent::CameraStatusChanged(s) => Some(s.to_string()),
                _ => None,
            })
            .collect();
        assert!(!cam_events.is_empty() && cam_events.iter().all(|s| s == "AccessDenied"), "{cam_events:?}");
    }

    #[test]
    fn pause_closes_camera_and_resume_reopens_with_fresh_scan() {
        let base = Instant::now();
        let opens = Arc::new(AtomicUsize::new(0));
        let opens2 = opens.clone();
        let camera: CameraFactory = Box::new(move || {
            opens2.fetch_add(1, Ordering::SeqCst);
            let h = SharedFrameHandle::new(solid_frame(32, 32, 100));
            Ok(Box::new(SharedFrameSource::new("mock cam", h)) as Box<dyn FrameSource>)
        });
        let analyzer = Arc::new(AnalyzerState { loaded: AtomicBool::new(true), ..Default::default() });
        let events: Events = Arc::new(Mutex::new(Vec::new()));
        let mut core = build(test_tuning(), camera, analyzer.clone(), &events, base);
        core.begin(base);
        for ms in (0..=40).step_by(5) {
            core.tick(base + Duration::from_millis(ms));
        }
        assert_eq!(opens.load(Ordering::SeqCst), 1);
        let stop = core.apply_command(Command::Pause, base + Duration::from_millis(45));
        assert!(!stop);
        assert_eq!(core.mode, Mode::Paused);
        assert!(core.camera.is_none(), "camera closed on pause (LED off)");
        for ms in 50..=150 {
            core.tick(base + Duration::from_millis(ms));
        }
        assert_eq!(opens.load(Ordering::SeqCst), 1, "no reopen while paused");
        assert_eq!(core.next_wait(base + Duration::from_millis(150)), Duration::from_millis(200));
        core.apply_command(Command::Resume, base + Duration::from_millis(160));
        assert_eq!(opens.load(Ordering::SeqCst), 2, "camera reopened on resume");
        assert_eq!(core.mode, Mode::Running(EngineMode::StartScan));
        let m = modes(&events);
        assert_eq!(m, vec![EngineMode::StartScan, EngineMode::StartScan]);
        let paused = events
            .lock()
            .unwrap()
            .iter()
            .any(|e| matches!(e, CoreEvent::EngineStatusChanged(EngineStatus::Paused { .. })));
        assert!(paused, "paused status emitted");
        // Stop ends the worker loop and emits Stopped.
        assert!(core.apply_command(Command::Stop, base + Duration::from_millis(170)));
        assert!(events
            .lock()
            .unwrap()
            .iter()
            .any(|e| matches!(e, CoreEvent::EngineStatusChanged(EngineStatus::Stopped))));
        assert_eq!(analyzer.unload_calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn deep_idle_unloads_analyzer_and_wake_reloads_it() {
        let base = Instant::now();
        let handle = SharedFrameHandle::new(solid_frame(32, 32, 100));
        let analyzer = Arc::new(AnalyzerState { loaded: AtomicBool::new(true), ..Default::default() });
        let events: Events = Arc::new(Mutex::new(Vec::new()));
        let mut tuning = test_tuning();
        tuning.unload_recognizer_in_deep_idle = true;
        tuning.deep_idle_enter_after_ms = 200;
        let mut core = build(tuning, camera_from_handle(handle.clone()), analyzer.clone(), &events, base);
        core.begin(base);
        let mut unloaded_at_deep_idle = false;
        for ms in (0..=260).step_by(5) {
            core.tick(base + Duration::from_millis(ms));
            if core.mode == Mode::Running(EngineMode::DeepIdle) && !unloaded_at_deep_idle {
                unloaded_at_deep_idle = true;
                assert!(!analyzer.loaded.load(Ordering::SeqCst), "analyzer unloaded in DeepIdle");
                assert_eq!(analyzer.unload_calls.load(Ordering::SeqCst), 1);
            }
        }
        assert!(unloaded_at_deep_idle, "reached DeepIdle: {:?}", modes(&events));
        // Wake up with a strong change and verify the analyzer is reloaded before matching.
        handle.set_frame(solid_frame(32, 32, 5));
        for ms in (265..=340).step_by(5) {
            core.tick(base + Duration::from_millis(ms));
        }
        assert!(modes(&events).contains(&EngineMode::Active), "woke to Active: {:?}", modes(&events));
        assert!(analyzer.loaded.load(Ordering::SeqCst), "analyzer reloaded on wake");
        assert!(analyzer.ensure_calls.load(Ordering::SeqCst) >= 1);
        assert!(analyzer.analyze_calls.load(Ordering::SeqCst) >= 1);
    }

    #[test]
    fn camera_stall_becomes_camera_lost() {
        let base = Instant::now();
        let handle = SharedFrameHandle::new(solid_frame(32, 32, 100));
        let analyzer = Arc::new(AnalyzerState { loaded: AtomicBool::new(true), ..Default::default() });
        let events: Events = Arc::new(Mutex::new(Vec::new()));
        let mut tuning = test_tuning();
        tuning.stall_timeout_ms = 100;
        let mut core = build(tuning, camera_from_handle(handle.clone()), analyzer, &events, base);
        core.begin(base);
        core.tick(base); // frame ok
        handle.set_error(Some(CameraError::Timeout { context: "mock".into() }));
        for ms in (5..=120).step_by(5) {
            core.tick(base + Duration::from_millis(ms));
        }
        let lost = events
            .lock()
            .unwrap()
            .iter()
            .any(|e| matches!(e, CoreEvent::EngineStatusChanged(EngineStatus::CameraLost { .. })));
        assert!(lost, "a stalled camera (no frame for stall_timeout) becomes CameraLost");
    }

    #[test]
    fn threaded_engine_start_pause_resume_stop() {
        use std::sync::mpsc;
        let (tx, rx) = mpsc::channel::<CoreEvent>();
        let handle = SharedFrameHandle::new(solid_frame(64, 48, 100));
        let camera: CameraFactory = Box::new(move || {
            Ok(Box::new(SharedFrameSource::new("mock cam", handle.clone())) as Box<dyn FrameSource>)
        });
        let analyzer = Arc::new(AnalyzerState { loaded: AtomicBool::new(true), ..Default::default() });
        let state = analyzer.clone();
        let mut tuning = test_tuning();
        tuning.scan_duration_ms = 120;
        tuning.active_exit_after_ms = 60;
        tuning.deep_idle_enter_after_ms = 250;
        tuning.idle_fps = 25.0;
        tuning.deep_idle_fps = 25.0;
        tuning.active_capture_fps = 25.0;
        tuning.inference_fps = 25.0;
        tuning.heartbeat_ms = 80;
        let (profile, _) = test_profile(0.0);
        let config = EngineConfig {
            tuning,
            match_cfg: MatchConfig::default(),
            camera_factory: camera,
            analyzer_factory: Box::new(move || Box::new(MockAnalyzer { state: state.clone() })),
        };
        let mut engine = Engine::start(config, profile, Settings::default(), move |e| {
            let _ = tx.send(e);
        })
        .unwrap();
        let wait_for = |pred: &dyn Fn(&CoreEvent) -> bool, rx: &Receiver<CoreEvent>| -> bool {
            let deadline = Instant::now() + Duration::from_secs(3);
            while Instant::now() < deadline {
                match rx.recv_timeout(Duration::from_millis(100)) {
                    Ok(e) => {
                        if pred(&e) {
                            return true;
                        }
                    }
                    Err(_) => {}
                }
            }
            false
        };
        assert!(wait_for(&|e| matches!(e, CoreEvent::EngineStatusChanged(EngineStatus::Monitoring { mode: EngineMode::StartScan, .. })), &rx));
        assert!(wait_for(&|e| matches!(e, CoreEvent::EngineStatusChanged(EngineStatus::Monitoring { mode: EngineMode::Idle, .. })), &rx));
        assert!(wait_for(&|e| matches!(e, CoreEvent::EngineStatusChanged(EngineStatus::Monitoring { mode: EngineMode::DeepIdle, .. })), &rx));
        engine.pause();
        assert!(wait_for(&|e| matches!(e, CoreEvent::EngineStatusChanged(EngineStatus::Paused { .. })), &rx));
        engine.resume();
        assert!(wait_for(&|e| matches!(e, CoreEvent::EngineStatusChanged(EngineStatus::Monitoring { mode: EngineMode::StartScan, .. })), &rx));
        engine.stop();
        assert!(wait_for(&|e| matches!(e, CoreEvent::EngineStatusChanged(EngineStatus::Stopped)), &rx));
        engine.shutdown();
    }

    // --- Regression: the target alerts, leaves, the engine sinks to Idle (no inference, heartbeat far in
    // the future), and the target returns after the cooldown. The motion wake's first inference is already
    // present; the matcher must re-arm before handling it so the return alerts again (previously swallowed).
    #[test]
    fn idle_gap_past_cooldown_rearms_and_alerts_again_on_return() {
        let base = Instant::now();
        let handle = SharedFrameHandle::new(solid_frame(64, 48, 100));
        let analyzer = Arc::new(AnalyzerState {
            loaded: AtomicBool::new(true),
            similarity_mode: Mutex::new(Some(0.60)),
            ..Default::default()
        });
        let events: Events = Arc::new(Mutex::new(Vec::new()));
        let mut tuning = test_tuning();
        tuning.scan_duration_ms = 100;
        tuning.active_exit_after_ms = 60;
        tuning.deep_idle_enter_after_ms = 100_000; // stay in Idle for the whole test
        tuning.heartbeat_ms = 60_000; // no heartbeat can happen during the Idle gap
        let cfg = MatchConfig { leave_cooldown_ms: 200, ..MatchConfig::default() };
        let mut core = build_with(tuning, cfg, camera_from_handle(handle.clone()), analyzer.clone(), &events, base);
        core.begin(base);
        // StartScan: the target (0.60) alerts at t~0, then leaves at t=8 ms (analyzer returns no faces).
        for ms in (0..=150).step_by(4) {
            if ms == 8 {
                *analyzer.similarity_mode.lock().unwrap() = None;
            }
            core.tick(base + Duration::from_millis(ms));
        }
        assert_eq!(modes(&events), vec![EngineMode::StartScan, EngineMode::Idle], "scan ends into Idle");
        assert_eq!(alerts(&events).len(), 1, "target alerted once during StartScan");
        let calls_in_idle = analyzer.analyze_calls.load(Ordering::SeqCst);
        assert!(calls_in_idle >= 1, "scan ran inference");
        // Idle period without any inference (heartbeat is 60 s away): target is away for ~200 ms more.
        for ms in (152..=299).step_by(4) {
            core.tick(base + Duration::from_millis(ms));
        }
        assert_eq!(
            analyzer.analyze_calls.load(Ordering::SeqCst),
            calls_in_idle,
            "no inference in Idle while the heartbeat has not fired"
        );
        assert_eq!(modes(&events), vec![EngineMode::StartScan, EngineMode::Idle], "still in Idle before return");
        // Target returns at t=300 ms (> 200 ms cooldown) with normal similarity 0.40 and causes motion.
        *analyzer.similarity_mode.lock().unwrap() = Some(0.40);
        handle.set_frame(solid_frame(64, 48, 10));
        for ms in (300..=440).step_by(4) {
            core.tick(base + Duration::from_millis(ms));
        }
        let m = modes(&events);
        assert!(m.contains(&EngineMode::Active), "motion wake enters Active: {m:?}");
        let alerts = alerts(&events);
        assert_eq!(alerts.len(), 2, "returning target after the Idle gap must alert again: {alerts:?}");
        assert_eq!(alerts[0].3, AlertKind::HighConfidence, "first appearance was high-confidence");
        assert_eq!(alerts[1].3, AlertKind::ConfirmedHits, "0.40 needs two fresh hits after re-arm");
        assert!(analyzer.analyze_calls.load(Ordering::SeqCst) > calls_in_idle, "Active resumed inference");
    }

    fn engine_errors(events: &Events) -> Vec<String> {
        events
            .lock()
            .unwrap()
            .iter()
            .filter_map(|e| match e {
                CoreEvent::EngineError { detail } => Some(detail.clone()),
                _ => None,
            })
            .collect()
    }

    // --- Regression: an analyzer failure emits ONE clear EngineError and stops retrying; a new
    // StartScan (resume) gives it one fresh attempt. ---
    #[test]
    fn analyzer_failure_emits_one_error_and_stops_retrying_until_resume() {
        let base = Instant::now();
        let handle = SharedFrameHandle::new(solid_frame(64, 48, 100));
        let analyzer = Arc::new(AnalyzerState {
            loaded: AtomicBool::new(true),
            fail_analyze: AtomicBool::new(true),
            similarity_mode: Mutex::new(Some(0.60)),
            ..Default::default()
        });
        let events: Events = Arc::new(Mutex::new(Vec::new()));
        let mut core = build(test_tuning(), camera_from_handle(handle), analyzer.clone(), &events, base);
        core.begin(base);
        for ms in (0..=300).step_by(4) {
            core.tick(base + Duration::from_millis(ms));
        }
        let errs = engine_errors(&events);
        assert_eq!(errs.len(), 1, "exactly one EngineError for the session: {errs:?}");
        assert!(errs[0].contains("mock analyze failure"), "{errs:?}");
        assert_eq!(
            analyzer.analyze_calls.load(Ordering::SeqCst),
            1,
            "no per-frame busy retry after the failure"
        );
        assert_eq!(alerts(&events).len(), 0, "no alert without a working analyzer");
        // A new detection session (pause + resume -> fresh StartScan) retries once and recovers.
        core.apply_command(Command::Pause, base + Duration::from_millis(310));
        analyzer.fail_analyze.store(false, Ordering::SeqCst);
        core.apply_command(Command::Resume, base + Duration::from_millis(320));
        for ms in (325..=420).step_by(4) {
            core.tick(base + Duration::from_millis(ms));
        }
        // The fresh StartScan now runs inference normally (50 fps in the test tuning), so the call count grows
        // again; the key point is that it resumed and produced exactly one alert without new errors.
        assert!(
            analyzer.analyze_calls.load(Ordering::SeqCst) >= 2,
            "inference resumed after resume: {}",
            analyzer.analyze_calls.load(Ordering::SeqCst)
        );
        assert_eq!(engine_errors(&events).len(), 1, "no new error after recovery");
        assert_eq!(alerts(&events).len(), 1, "recovered analyzer alerts again");
    }

    #[test]
    fn analyzer_load_failure_emits_one_error_and_recovers_on_resume() {
        let base = Instant::now();
        let handle = SharedFrameHandle::new(solid_frame(64, 48, 100));
        let analyzer = Arc::new(AnalyzerState {
            loaded: AtomicBool::new(false),
            fail_ensure: AtomicBool::new(true),
            similarity_mode: Mutex::new(Some(0.60)),
            ..Default::default()
        });
        let events: Events = Arc::new(Mutex::new(Vec::new()));
        let mut core = build(test_tuning(), camera_from_handle(handle), analyzer.clone(), &events, base);
        core.begin(base);
        for ms in (0..=300).step_by(4) {
            core.tick(base + Duration::from_millis(ms));
        }
        let errs = engine_errors(&events);
        assert_eq!(errs.len(), 1, "one EngineError for a failed model load: {errs:?}");
        assert!(errs[0].contains("mock load failure"), "{errs:?}");
        assert_eq!(analyzer.ensure_calls.load(Ordering::SeqCst), 1, "load attempted once, not every frame");
        assert_eq!(analyzer.analyze_calls.load(Ordering::SeqCst), 0, "analyze never called while load fails");
        // After the runtime/model becomes available, resume retries the load once and alerts.
        core.apply_command(Command::Pause, base + Duration::from_millis(310));
        analyzer.fail_ensure.store(false, Ordering::SeqCst);
        analyzer.loaded.store(false, Ordering::SeqCst);
        core.apply_command(Command::Resume, base + Duration::from_millis(320));
        for ms in (325..=420).step_by(4) {
            core.tick(base + Duration::from_millis(ms));
        }
        assert!(analyzer.loaded.load(Ordering::SeqCst), "analyzer loaded on resume");
        assert_eq!(engine_errors(&events).len(), 1);
        assert_eq!(alerts(&events).len(), 1, "alert after recovery");
    }

    // --- Regression: with a camera that never delivers frames (next_frame blocks up to its timeout
    // and returns Timeout), Pause/Stop/Exit must still complete promptly (bounded shutdown/join). ---
    struct StalledSource;
    impl FrameSource for StalledSource {
        fn device_name(&self) -> String {
            "stalled camera".into()
        }
        fn next_frame(&mut self, timeout: Duration) -> Result<Frame, crate::camera::CameraError> {
            // Simulates a stream that has stalled: the call waits for its timeout, then reports Timeout.
            std::thread::sleep(timeout);
            Err(crate::camera::CameraError::Timeout { context: "stalled".into() })
        }
    }

    #[test]
    fn threaded_engine_pause_stop_and_shutdown_are_bounded_with_a_stalled_camera() {
        use std::sync::mpsc;
        let (tx, rx) = mpsc::channel::<CoreEvent>();
        let camera: CameraFactory = Box::new(|| Ok(Box::new(StalledSource) as Box<dyn FrameSource>));
        let analyzer = Arc::new(AnalyzerState { loaded: AtomicBool::new(true), ..Default::default() });
        let state = analyzer.clone();
        let mut tuning = test_tuning();
        tuning.scan_duration_ms = 60_000;
        tuning.active_exit_after_ms = 60_000;
        tuning.frame_wait_ms = 80;
        tuning.stall_timeout_ms = 60_000; // do not turn the stall into CameraLost during this test
        tuning.active_capture_fps = 15.0;
        let (profile, _) = test_profile(0.0);
        let config = EngineConfig {
            tuning,
            match_cfg: MatchConfig::default(),
            camera_factory: camera,
            analyzer_factory: Box::new(move || Box::new(MockAnalyzer { state: state.clone() })),
        };
        let mut engine = Engine::start(config, profile, Settings::default(), move |e| {
            let _ = tx.send(e);
        })
        .unwrap();
        let wait_for = |pred: &dyn Fn(&CoreEvent) -> bool, rx: &Receiver<CoreEvent>| -> bool {
            let deadline = Instant::now() + Duration::from_secs(3);
            while Instant::now() < deadline {
                match rx.recv_timeout(Duration::from_millis(50)) {
                    Ok(e) => {
                        if pred(&e) {
                            return true;
                        }
                    }
                    Err(_) => {}
                }
            }
            false
        };
        assert!(wait_for(&|e| matches!(e, CoreEvent::EngineStatusChanged(EngineStatus::Monitoring { mode: EngineMode::StartScan, .. })), &rx));
        std::thread::sleep(Duration::from_millis(200)); // let the worker block in the stalled next_frame
        let t = Instant::now();
        engine.pause();
        assert!(wait_for(&|e| matches!(e, CoreEvent::EngineStatusChanged(EngineStatus::Paused { .. })), &rx));
        assert!(t.elapsed() < Duration::from_secs(2), "pause bounded: {:?}", t.elapsed());
        engine.resume();
        assert!(wait_for(&|e| matches!(e, CoreEvent::EngineStatusChanged(EngineStatus::Monitoring { mode: EngineMode::StartScan, .. })), &rx));
        std::thread::sleep(Duration::from_millis(200));
        let t = Instant::now();
        engine.stop();
        assert!(wait_for(&|e| matches!(e, CoreEvent::EngineStatusChanged(EngineStatus::Stopped)), &rx));
        assert!(t.elapsed() < Duration::from_secs(2), "stop bounded: {:?}", t.elapsed());
        let t = Instant::now();
        engine.shutdown();
        assert!(t.elapsed() < Duration::from_secs(2), "shutdown/join bounded: {:?}", t.elapsed());
    }
    // --- Engine::set_timing / Command::SetTiming apply the user's timing settings to the running
    // engine without restarting the camera or engine and without resetting the current state. ---

    #[test]
    fn set_timing_command_updates_matcher_and_tuning_without_restart() {
        let base = Instant::now();
        let handle = SharedFrameHandle::new(solid_frame(64, 48, 100));
        let opens = Arc::new(AtomicUsize::new(0));
        let opens2 = opens.clone();
        let handle2 = handle.clone();
        let camera: CameraFactory = Box::new(move || {
            opens2.fetch_add(1, Ordering::SeqCst);
            Ok(Box::new(SharedFrameSource::new("mock cam", handle2.clone())) as Box<dyn FrameSource>)
        });
        let analyzer = Arc::new(AnalyzerState { loaded: AtomicBool::new(true), ..Default::default() });
        *analyzer.similarity_mode.lock().unwrap() = Some(0.60);
        let events: Events = Arc::new(Mutex::new(Vec::new()));
        let mut core = build(test_tuning(), camera, analyzer.clone(), &events, base);
        core.begin(base);
        core.tick(base);
        assert_eq!(alerts(&events).len(), 1, "first high-confidence alert in StartScan");
        assert_eq!(alerts(&events)[0].3, AlertKind::HighConfidence);
        assert_eq!(opens.load(Ordering::SeqCst), 1);

        // The target disappears, then the user changes all timing settings while scanning.
        *analyzer.similarity_mode.lock().unwrap() = None;
        let settings = Settings {
            leave_cooldown_secs: 5,
            confirm_window_ms: 1_000,
            scan_duration_secs: 1,
            active_exit_after_secs: 2,
            deep_idle_after_secs: 60,
            heartbeat_secs: 7,
            ..Settings::default()
        };
        let stop = core.apply_command(Command::SetTiming(settings), base + Duration::from_millis(16));
        assert!(!stop);
        assert_eq!(
            (core.tuning.scan_duration_ms, core.tuning.active_exit_after_ms, core.tuning.deep_idle_enter_after_ms, core.tuning.heartbeat_ms),
            (1_000, 2_000, 60_000, 7_000),
            "the four timing fields follow the new settings"
        );
        assert_eq!(core.tuning.inference_fps, 50.0, "other tuning fields are untouched");
        assert!(core.matcher.is_alerted(), "set_timing must not reset the matcher state");
        assert_eq!(core.matcher.sensitivity(), Sensitivity::Balanced, "sensitivity is untouched");

        for ms in (10..=2_200).step_by(10) {
            core.tick(base + Duration::from_millis(ms));
        }
        let m = modes(&events);
        assert!(
            m.contains(&EngineMode::Active),
            "scan end at 1 s -> Active (last activity at 0 is within the new 2 s active_exit): {m:?}"
        );
        assert_eq!(m.last().copied(), Some(EngineMode::Idle), "Active exits after the new 2 s: {m:?}");
        assert_eq!(core.mode, Mode::Running(EngineMode::Idle));
        assert_eq!(opens.load(Ordering::SeqCst), 1, "no camera reopen / engine restart");
        assert_eq!(alerts(&events).len(), 1, "no repeat alert while still alerted (new 5 s cooldown)");

        // 5.6 s after the first alert (>= the new 5 s cooldown) the target re-appears: motion wakes the
        // engine from Idle to Active and the first inference alerts again (re-arm before the observation).
        *analyzer.similarity_mode.lock().unwrap() = Some(0.60);
        handle.set_frame(solid_frame(64, 48, 10));
        for ms in (5_600..=5_700).step_by(10) {
            core.tick(base + Duration::from_millis(ms));
        }
        let a = alerts(&events);
        assert_eq!(a.len(), 2, "re-alert after the new 5 s cooldown: {a:?}");
        assert_eq!(a[1].3, AlertKind::HighConfidence);
        assert_eq!(opens.load(Ordering::SeqCst), 1, "still no camera reopen / engine restart");
        assert!(modes(&events).contains(&EngineMode::Active), "woke to Active: {:?}", modes(&events));
    }

    #[test]
    fn threaded_engine_set_timing_is_accepted_while_running() {
        use std::sync::mpsc;
        let (tx, rx) = mpsc::channel::<CoreEvent>();
        let handle = SharedFrameHandle::new(solid_frame(64, 48, 100));
        let camera: CameraFactory = Box::new(move || {
            Ok(Box::new(SharedFrameSource::new("mock cam", handle.clone())) as Box<dyn FrameSource>)
        });
        let analyzer = Arc::new(AnalyzerState { loaded: AtomicBool::new(true), ..Default::default() });
        let state = analyzer.clone();
        let mut tuning = test_tuning();
        tuning.scan_duration_ms = 600_000; // long scan: only a SetTiming can shorten it
        tuning.active_exit_after_ms = 600_000;
        let (profile, _) = test_profile(0.0);
        let config = EngineConfig {
            tuning,
            match_cfg: MatchConfig::default(),
            camera_factory: camera,
            analyzer_factory: Box::new(move || Box::new(MockAnalyzer { state: state.clone() })),
        };
        let mut engine = Engine::start(config, profile, Settings::default(), move |e| {
            let _ = tx.send(e);
        })
        .unwrap();
        let wait_for = |pred: &dyn Fn(&CoreEvent) -> bool, rx: &Receiver<CoreEvent>| -> bool {
            let deadline = Instant::now() + Duration::from_secs(4);
            while Instant::now() < deadline {
                match rx.recv_timeout(Duration::from_millis(50)) {
                    Ok(e) => {
                        if pred(&e) {
                            return true;
                        }
                    }
                    Err(_) => {}
                }
            }
            false
        };
        assert!(wait_for(
            &|e| matches!(e, CoreEvent::EngineStatusChanged(EngineStatus::Monitoring { mode: EngineMode::StartScan, .. })),
            &rx
        ));
        // The worker applies the new timing: scan_duration 1 s (instead of 10 min), active_exit 1 s.
        engine.set_timing(&Settings {
            leave_cooldown_secs: 5,
            confirm_window_ms: 300,
            scan_duration_secs: 1,
            active_exit_after_secs: 1,
            deep_idle_after_secs: 30,
            heartbeat_secs: 5,
            ..Settings::default()
        });
        assert!(
            wait_for(
                &|e| matches!(
                    e,
                    CoreEvent::EngineStatusChanged(EngineStatus::Monitoring { mode, .. }) if !matches!(mode, EngineMode::StartScan)
                ),
                &rx
            ),
            "set_timing took effect on the running worker (StartScan shortened from 10 min to 1 s)"
        );
        // A second update with defaults is accepted while running as well (no deadlock, no restart).
        engine.set_timing(&Settings::default());
        std::thread::sleep(Duration::from_millis(100));
        let t = Instant::now();
        engine.stop();
        assert!(wait_for(&|e| matches!(e, CoreEvent::EngineStatusChanged(EngineStatus::Stopped)), &rx));
        assert!(t.elapsed() < Duration::from_secs(3), "stop bounded after set_timing: {:?}", t.elapsed());
        let t = Instant::now();
        engine.shutdown();
        assert!(t.elapsed() < Duration::from_secs(3), "shutdown bounded after set_timing: {:?}", t.elapsed());
    }

}
