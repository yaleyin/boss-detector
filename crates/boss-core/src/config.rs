//! Tunable configuration shared by the engine, matcher and settings.
//!
//! # Threshold provenance
//!
//! The three similarity thresholds and the single-frame high-confidence threshold are **provisional** values
//! calibrated on a small public-domain sample: 7 identities / 33 photos / 76 same-person pairs / 452
//! different-person pairs (max impostor similarity 0.184). They are written into the config and kept out of
//! the UI; re-calibrate them with the user's own enrollment photos and live camera frames before calling
//! them validated. Do not treat these numbers as an accuracy guarantee.

use serde::{Deserialize, Serialize};

/// Similarity threshold for the `Strict` sensitivity (provisional calibration).
pub const THRESHOLD_STRICT: f32 = 0.48;
/// Similarity threshold for the `Balanced` sensitivity (default; provisional calibration).
pub const THRESHOLD_BALANCED: f32 = 0.32;
/// Similarity threshold for the `Loose` sensitivity (provisional calibration).
pub const THRESHOLD_LOOSE: f32 = 0.25;
/// Single-frame very-high-confidence threshold (immediate alert without confirmation; provisional).
pub const SINGLE_FRAME_HIGH: f32 = 0.56;

/// Sensitivity tier shown in the UI as 严格 / 平衡 / 宽松.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Sensitivity {
    /// Fewer false alarms.
    Strict,
    /// Default.
    #[default]
    Balanced,
    /// Higher recall, more false-alarm risk.
    Loose,
}

impl Sensitivity {
    /// Stable lowercase identifier (used in settings.json and UI payloads).
    pub fn as_str(self) -> &'static str {
        match self {
            Sensitivity::Strict => "strict",
            Sensitivity::Balanced => "balanced",
            Sensitivity::Loose => "loose",
        }
    }
    /// Parse a lowercase identifier.
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "strict" => Some(Sensitivity::Strict),
            "balanced" => Some(Sensitivity::Balanced),
            "loose" => Some(Sensitivity::Loose),
            _ => None,
        }
    }
}

impl std::fmt::Display for Sensitivity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Face-matching parameters. All `*_ms` durations are milliseconds.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct MatchConfig {
    /// Similarity threshold for `Strict` (provisional calibration).
    pub strict: f32,
    /// Similarity threshold for `Balanced` (provisional calibration).
    pub balanced: f32,
    /// Similarity threshold for `Loose` (provisional calibration).
    pub loose: f32,
    /// Single-frame similarity at/above which an alert fires without waiting for confirmation (provisional calibration).
    pub single_frame_high: f32,
    /// Number of hits required inside `confirm_window_ms` to confirm a target.
    pub confirm_hits: u32,
    /// Sliding window for confirmation (about 1 second).
    pub confirm_window_ms: u64,
    /// Time the target must be continuously absent before the engine re-arms (about 30 seconds).
    pub leave_cooldown_ms: u64,
    /// Faces smaller than this (short side, capture pixels) are ignored for matching.
    pub min_face_px: f32,
    /// SCRFD detection score threshold.
    pub det_score_thresh: f32,
    /// SCRFD NMS IoU threshold.
    pub nms_thresh: f32,
}

impl Default for MatchConfig {
    fn default() -> Self {
        Self {
            strict: THRESHOLD_STRICT,
            balanced: THRESHOLD_BALANCED,
            loose: THRESHOLD_LOOSE,
            single_frame_high: SINGLE_FRAME_HIGH,
            confirm_hits: 2,
            confirm_window_ms: 1000,
            leave_cooldown_ms: 30_000,
            min_face_px: 24.0,
            det_score_thresh: 0.5,
            nms_thresh: 0.4,
        }
    }
}

impl MatchConfig {
    /// Threshold for a sensitivity tier.
    pub fn threshold(&self, sensitivity: Sensitivity) -> f32 {
        match sensitivity {
            Sensitivity::Strict => self.strict,
            Sensitivity::Balanced => self.balanced,
            Sensitivity::Loose => self.loose,
        }
    }
}

/// Engine timing / sampling parameters with defaults tuned for background desktop detection.
///
/// Active mode keeps the capture cadence at 15 fps for motion responsiveness but runs expensive
/// detection/recognition only `inference_fps` times per second: 2-thread inference costs about
/// 52-63 ms/frame at detection input 640, so continuous 15 fps inference cannot fit the 30% single-core budget.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct EngineTuning {
    /// Initial scan duration after start/resume/camera recovery (default: 5 s).
    pub scan_duration_ms: u64,
    /// Active mode exits to Idle after this long without motion or a detected face (default: 3 s).
    pub active_exit_after_ms: u64,
    /// Idle exits to DeepIdle after this long without motion (default: 5 minutes).
    pub deep_idle_enter_after_ms: u64,
    /// Single-frame inference heartbeat while in Idle (default: one every 30-60 s).
    pub heartbeat_ms: u64,
    /// Sampling rate in Idle (default: 5 fps).
    pub idle_fps: f64,
    /// Sampling rate in DeepIdle (default: 2 fps; motion gate only, no inference).
    pub deep_idle_fps: f64,
    /// Capture/sampling rate in StartScan and Active (default: 15 fps).
    pub active_capture_fps: f64,
    /// Detection/recognition rate in StartScan and Active. The duty-cycle benchmark (`examples/duty_bench`,
    /// ORT 1.20.1, det 640, one face in a 1280x720 frame, 1 thread) measured 5 fps = 23-25% of one core,
    /// 64-73 ms/frame; 4 fps similar. With 2 threads 4-5 fps costs 74-105% of one core (exceeds the 30%
    /// budget), so the default is 1 thread + 5 fps.
    pub inference_fps: f64,
    /// How long a single `next_frame` call may wait for a frame (ms).
    pub frame_wait_ms: u64,
    /// No new frame for this long while running means the camera was lost (ms).
    pub stall_timeout_ms: u64,
    /// Reconnect back-off schedule in ms (default: 2 s -> 5 s -> 10 s, then stay at the last value).
    pub reconnect_backoff_ms: [u64; 3],
    /// Unload the recognition session when entering DeepIdle. Measured private memory in DeepIdle with the ONNX
    /// sessions resident was 132.14 MB (budget <= 120 MB), so the default is `true`: sessions are dropped on
    /// entering DeepIdle and lazily reloaded (0.2-0.4 s model load, well under the 1.5 s wake budget) on the
    /// next inference after motion wake. Set to `false` only if a host prefers faster wake over DeepIdle memory.
    pub unload_recognizer_in_deep_idle: bool,
    /// SCRFD input size (default 640; 960 costs about 1.6-1.8x more CPU).
    pub det_size: usize,
    /// ONNX Runtime intra-op threads. Continuous-load benchmarks preferred 2 threads for latency, but the
    /// duty-cycle benchmark (`examples/duty_bench`) measured the real loop: 1 thread = 23-25% of one core at
    /// 4-5 fps (p95 73-81 ms), 2 threads = 74-105% of one core at 4-5 fps (p95 57 ms). To keep the Active
    /// budget (<=30% single core) the default is 1 thread; raise to 2 only for short latency-critical bursts
    /// and re-measure.
    pub intra_threads: usize,
}

impl Default for EngineTuning {
    fn default() -> Self {
        Self {
            scan_duration_ms: 5_000,
            active_exit_after_ms: 3_000,
            deep_idle_enter_after_ms: 300_000,
            heartbeat_ms: 45_000,
            idle_fps: 5.0,
            deep_idle_fps: 2.0,
            active_capture_fps: 15.0,
            inference_fps: 5.0,
            frame_wait_ms: 80,
            stall_timeout_ms: 2_000,
            reconnect_backoff_ms: [2_000, 5_000, 10_000],
            unload_recognizer_in_deep_idle: true,
            det_size: 640,
            intra_threads: 1,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sensitivity_roundtrip() {
        for s in [Sensitivity::Strict, Sensitivity::Balanced, Sensitivity::Loose] {
            assert_eq!(Sensitivity::parse(s.as_str()), Some(s));
        }
        assert_eq!(Sensitivity::default(), Sensitivity::Balanced);
        assert_eq!(Sensitivity::parse("unknown"), None);
    }

    #[test]
    fn default_tuning_unloads_recognizer_in_deep_idle() {
        // DeepIdle measured 132 MB private memory with the ONNX sessions resident (>120 MB budget).
        let t = EngineTuning::default();
        assert!(t.unload_recognizer_in_deep_idle, "DeepIdle must unload the recognizer session by default");
        // Defaults that must not drift:
        assert_eq!(t.det_size, 640);
        assert_eq!(t.intra_threads, 1);
        assert_eq!(t.idle_fps, 5.0);
        assert_eq!(t.deep_idle_fps, 2.0);
        assert_eq!(t.active_capture_fps, 15.0);
        assert_eq!(t.reconnect_backoff_ms, [2_000, 5_000, 10_000]);
    }

    #[test]
    fn thresholds_ordered() {
        let c = MatchConfig::default();
        assert!(c.loose < c.balanced && c.balanced < c.strict && c.strict < c.single_frame_high);
        assert_eq!(c.threshold(Sensitivity::Balanced), THRESHOLD_BALANCED);
    }
}
