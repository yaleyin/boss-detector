//! Motion gate for idle monitoring: 320x180 grayscale frame difference.
//!
//! Decision rule:
//! - compute the mean absolute difference and the fraction of pixels whose difference exceeds
//!   `pixel_diff_thresh` (changed ratio) against the previous sampled frame;
//! - a single **strong** frame wakes immediately (`mean >= strong_mean || ratio >= strong_ratio`);
//! - otherwise two consecutive **weak** frames wake (`mean >= weak_mean || ratio >= weak_ratio`).
//!
//! Absolute mean-difference thresholds below the sensor noise floor cause permanent false wakes
//! (100% of idle frames at sigma=2.5 gray levels with naive defaults of 2.5 / 1.2). The defaults here are
//! conservative thresholds derived from synthetic idle noise, and [`MotionGate::recalibrate`] can raise
//! them further from samples of real idle frames collected at runtime. The changed ratio is the primary
//! discriminator (idle <= 5e-5 vs. passing person 0.08-0.16 in simulation).

use serde::{Deserialize, Serialize};

/// Motion gate thresholds.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MotionConfig {
    /// Per-pixel difference (gray levels) counted as "changed".
    pub pixel_diff_thresh: u8,
    /// Mean absolute difference that wakes immediately.
    pub strong_mean: f32,
    /// Changed-pixel ratio that wakes immediately.
    pub strong_ratio: f32,
    /// Mean absolute difference that counts as a weak hit.
    pub weak_mean: f32,
    /// Changed-pixel ratio that counts as a weak hit.
    pub weak_ratio: f32,
    /// Consecutive weak frames needed to wake.
    pub confirm_frames: u32,
}

impl Default for MotionConfig {
    fn default() -> Self {
        // Conservative defaults (derived from synthetic idle noise sigma=2.5): strong 5.95/0.015, weak 4.42/0.004.
        Self {
            pixel_diff_thresh: 15,
            strong_mean: 5.95,
            strong_ratio: 0.015,
            weak_mean: 4.42,
            weak_ratio: 0.004,
            confirm_frames: 2,
        }
    }
}

/// Per-frame motion metrics.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MotionMetrics {
    /// Mean absolute gray-level difference against the previous frame.
    pub mean_abs_diff: f32,
    /// Fraction of pixels whose difference exceeds `pixel_diff_thresh`.
    pub changed_ratio: f32,
}

/// Result of feeding one gray frame to the gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MotionDecision {
    /// First frame after creation/reset; no comparison yet.
    Init,
    /// No meaningful change.
    Idle,
    /// Single-frame strong change: wake immediately.
    WakeStrong,
    /// Weak change confirmed by `confirm_frames` consecutive weak frames: wake.
    WakeConfirm,
}

impl MotionDecision {
    /// True for either wake decision.
    pub fn is_wake(self) -> bool {
        matches!(self, MotionDecision::WakeStrong | MotionDecision::WakeConfirm)
    }
}

fn percentile_f32(sorted: &[f32], p: f32) -> f32 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((sorted.len() - 1) as f32 * p).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

impl MotionConfig {
    /// Derive conservative thresholds from observed idle-frame metrics, never lowering `base`.
    ///
    /// Rule: `strong_ratio = max(base, 4 x p99 idle ratio)`,
    /// `weak_ratio = max(base, 2 x p99 idle ratio)`, `strong_mean = max(base, 2 x max idle mean)`,
    /// `weak_mean = max(base, 1.5 x p99 idle mean)`, with sane upper clamps. Needs at least 8 samples;
    /// otherwise `base` is returned unchanged.
    pub fn adapted_from_idle(base: &MotionConfig, idle: &[MotionMetrics]) -> MotionConfig {
        if idle.len() < 8 {
            return *base;
        }
        let mut means: Vec<f32> = idle.iter().map(|m| m.mean_abs_diff).collect();
        let mut ratios: Vec<f32> = idle.iter().map(|m| m.changed_ratio).collect();
        means.sort_by(f32::total_cmp);
        ratios.sort_by(f32::total_cmp);
        let max_mean = *means.last().unwrap_or(&0.0);
        let p99_mean = percentile_f32(&means, 0.99);
        let p99_ratio = percentile_f32(&ratios, 0.99);
        MotionConfig {
            pixel_diff_thresh: base.pixel_diff_thresh,
            strong_mean: (base.strong_mean.max(2.0 * max_mean)).min(60.0),
            weak_mean: (base.weak_mean.max(1.5 * p99_mean)).min(40.0),
            strong_ratio: (base.strong_ratio.max(4.0 * p99_ratio)).min(0.6),
            weak_ratio: (base.weak_ratio.max(2.0 * p99_ratio)).min(0.3),
            confirm_frames: base.confirm_frames.max(1),
        }
    }
}

/// Stateful motion gate.
pub struct MotionGate {
    cfg: MotionConfig,
    prev: Option<Vec<u8>>,
    weak_streak: u32,
}

impl MotionGate {
    /// Create a gate with the given thresholds.
    pub fn new(cfg: MotionConfig) -> Self {
        Self { cfg, prev: None, weak_streak: 0 }
    }

    /// Current thresholds.
    pub fn config(&self) -> MotionConfig {
        self.cfg
    }

    /// Drop the previous frame and any weak streak (call when (re)starting detection or changing mode).
    pub fn reset(&mut self) {
        self.prev = None;
        self.weak_streak = 0;
    }

    /// Raise thresholds from observed idle metrics (see [`MotionConfig::adapted_from_idle`]); keeps the previous frame.
    pub fn recalibrate(&mut self, idle: &[MotionMetrics]) {
        self.cfg = MotionConfig::adapted_from_idle(&self.cfg, idle);
    }

    /// Relax raised thresholds back toward the default baseline. `factor` in [0, 1]: 0 snaps to the
    /// baseline, 1 leaves them unchanged, 0.5 halves the excess over the baseline. Only values **above** the
    /// defaults are moved (a custom config below the baseline is left alone), and the result stays inside
    /// the safe clamps (strong ratio <= 0.6, weak ratio <= 0.3, means <= 60 / 40). The engine calls this
    /// when leaving Active and when sinking into DeepIdle, so thresholds raised by a noisy period cannot stay
    /// high forever; Idle recalibration raises them again if the real noise floor still requires it.
    pub fn relax(&mut self, factor: f32) {
        let base = MotionConfig::default();
        let f = factor.clamp(0.0, 1.0);
        let relax_one = |cur: f32, baseline: f32, upper: f32| -> f32 {
            if cur > baseline {
                (baseline + (cur - baseline) * f).min(upper)
            } else {
                cur
            }
        };
        self.cfg.strong_mean = relax_one(self.cfg.strong_mean, base.strong_mean, 60.0);
        self.cfg.weak_mean = relax_one(self.cfg.weak_mean, base.weak_mean, 40.0);
        self.cfg.strong_ratio = relax_one(self.cfg.strong_ratio, base.strong_ratio, 0.6);
        self.cfg.weak_ratio = relax_one(self.cfg.weak_ratio, base.weak_ratio, 0.3);
    }

    /// Reset thresholds to the default baseline (a new detection session).
    pub fn reset_thresholds(&mut self) {
        let prev = self.cfg.pixel_diff_thresh;
        let cf = self.cfg.confirm_frames;
        self.cfg = MotionConfig { pixel_diff_thresh: prev, confirm_frames: cf, ..MotionConfig::default() };
    }

    /// Feed a 320x180 grayscale frame; returns the metrics and the wake decision.
    pub fn update(&mut self, gray: &[u8]) -> (MotionMetrics, MotionDecision) {
        let prev = match &self.prev {
            None => {
                self.prev = Some(gray.to_vec());
                return (MotionMetrics::default(), MotionDecision::Init);
            }
            Some(p) => p,
        };
        let (mean, ratio) = diff_metrics(prev, gray, self.cfg.pixel_diff_thresh);
        if let Some(p) = self.prev.as_mut() {
            p.copy_from_slice(gray);
        }
        let m = MotionMetrics { mean_abs_diff: mean, changed_ratio: ratio };
        let strong = mean >= self.cfg.strong_mean || ratio >= self.cfg.strong_ratio;
        let weak = mean >= self.cfg.weak_mean || ratio >= self.cfg.weak_ratio;
        let decision = if strong {
            self.weak_streak = 0;
            MotionDecision::WakeStrong
        } else if weak {
            self.weak_streak += 1;
            if self.weak_streak >= self.cfg.confirm_frames.max(1) {
                self.weak_streak = 0;
                MotionDecision::WakeConfirm
            } else {
                MotionDecision::Idle
            }
        } else {
            self.weak_streak = 0;
            MotionDecision::Idle
        };
        (m, decision)
    }
}

/// Mean absolute difference and changed-pixel ratio between two equal-length gray buffers.
pub fn diff_metrics(prev: &[u8], cur: &[u8], pixel_diff_thresh: u8) -> (f32, f32) {
    debug_assert_eq!(prev.len(), cur.len());
    let mut sum = 0u64;
    let mut changed = 0u64;
    for (a, b) in prev.iter().zip(cur.iter()) {
        let d = (*a as i32 - *b as i32).unsigned_abs();
        sum += d as u64;
        if d > pixel_diff_thresh as u32 {
            changed += 1;
        }
    }
    let n = cur.len().max(1) as f32;
    (sum as f32 / n, changed as f32 / n)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imgutil::gray_320x180;

    fn gray_frame(value: u8, w: u32, h: u32) -> Vec<u8> {
        vec![value; (w * h) as usize]
    }

    #[test]
    fn first_frame_is_init_then_idle() {
        let mut gate = MotionGate::new(MotionConfig::default());
        let a = gray_frame(100, 320, 180);
        let (_, d0) = gate.update(&a);
        assert_eq!(d0, MotionDecision::Init);
        let (m, d1) = gate.update(&a);
        assert_eq!(d1, MotionDecision::Idle);
        assert_eq!(m.mean_abs_diff, 0.0);
        assert_eq!(m.changed_ratio, 0.0);
    }

    #[test]
    fn strong_change_wakes_immediately() {
        let mut gate = MotionGate::new(MotionConfig::default());
        let a = gray_frame(100, 320, 180);
        let b = gray_frame(160, 320, 180);
        gate.update(&a);
        let (m, d) = gate.update(&b);
        assert_eq!(d, MotionDecision::WakeStrong);
        assert!(m.mean_abs_diff > 5.95 && m.changed_ratio > 0.9);
    }

    #[test]
    fn weak_change_needs_two_frames() {
        // mean diff 6.0 > weak_mean 4.42 but below strong_mean 5.95 and ratio 0 -> weak path.
        let cfg = MotionConfig { strong_mean: 10.0, weak_mean: 4.0, strong_ratio: 0.9, weak_ratio: 0.9, ..Default::default() };
        let mut gate = MotionGate::new(cfg);
        let mut cur = 100u8;
        gate.update(&gray_frame(cur, 320, 180));
        cur += 6;
        let (_, d1) = gate.update(&gray_frame(cur, 320, 180));
        assert_eq!(d1, MotionDecision::Idle);
        cur += 6;
        let (_, d2) = gate.update(&gray_frame(cur, 320, 180));
        assert_eq!(d2, MotionDecision::WakeConfirm);
    }

    #[test]
    fn weak_streak_resets_on_still_frame() {
        let cfg = MotionConfig { strong_mean: 10.0, weak_mean: 4.0, strong_ratio: 0.9, weak_ratio: 0.9, ..Default::default() };
        let mut gate = MotionGate::new(cfg);
        gate.update(&gray_frame(100, 320, 180));
        gate.update(&gray_frame(106, 320, 180)); // weak 1
        gate.update(&gray_frame(106, 320, 180)); // still
        gate.update(&gray_frame(112, 320, 180)); // weak 1 again
        let (_, d) = gate.update(&gray_frame(112, 320, 180));
        assert_eq!(d, MotionDecision::Idle);
    }

    #[test]
    fn adaptive_thresholds_raise_floor_but_never_lower() {
        let base = MotionConfig::default();
        let quiet = vec![MotionMetrics { mean_abs_diff: 0.5, changed_ratio: 0.0 }; 20];
        let raised = MotionConfig::adapted_from_idle(&base, &quiet);
        assert_eq!(raised, base, "quiet idle must not lower the default thresholds");

        let noisy: Vec<MotionMetrics> = (0..30)
            .map(|i| MotionMetrics { mean_abs_diff: 8.0 + (i % 5) as f32, changed_ratio: 0.02 + 0.001 * (i % 3) as f32 })
            .collect();
        let c = MotionConfig::adapted_from_idle(&base, &noisy);
        assert!(c.strong_mean >= 24.0, "strong mean raised: {}", c.strong_mean);
        assert!(c.strong_ratio >= 0.08, "strong ratio raised: {}", c.strong_ratio);
        assert!(c.weak_mean >= 14.0 && c.weak_ratio >= 0.04);
        assert!(c.strong_mean >= c.weak_mean && c.strong_ratio >= c.weak_ratio);
        assert!(c.strong_mean <= 60.0 && c.strong_ratio <= 0.6);

        let too_few = vec![MotionMetrics { mean_abs_diff: 30.0, changed_ratio: 0.5 }; 3];
        assert_eq!(MotionConfig::adapted_from_idle(&base, &too_few), base);
    }

    #[test]
    fn gray_conversion_matches_bt601() {
        let rgb = vec![255u8, 0, 0, 0, 255, 0, 0, 0, 255].repeat(320 * 180 / 3);
        let g = gray_320x180(&rgb, 320, 180).unwrap();
        assert_eq!(g.len(), 320 * 180);
        // pure red ~= 76, green ~= 149, blue ~= 28
        assert!(g[0] == 76 && g[1] == 149 && g[2] == 28, "{:?}", &g[..3]);
    }

    #[test]
    fn relax_moves_raised_thresholds_back_toward_default_baseline() {
        let base = MotionConfig::default();
        let mut gate = MotionGate::new(base);
        let noisy: Vec<MotionMetrics> = (0..30)
            .map(|i| MotionMetrics { mean_abs_diff: 8.0 + (i % 5) as f32, changed_ratio: 0.02 + 0.001 * (i % 3) as f32 })
            .collect();
        gate.recalibrate(&noisy);
        let raised = gate.config();
        assert!(raised.strong_ratio > base.strong_ratio && raised.strong_mean > base.strong_mean, "raised: {raised:?}");
        // One relax step halves the excess over the default baseline (never below it).
        gate.relax(0.5);
        let mid = gate.config();
        for (cur, hi, b, name) in [
            (mid.strong_ratio, raised.strong_ratio, base.strong_ratio, "strong_ratio"),
            (mid.weak_ratio, raised.weak_ratio, base.weak_ratio, "weak_ratio"),
            (mid.strong_mean, raised.strong_mean, base.strong_mean, "strong_mean"),
            (mid.weak_mean, raised.weak_mean, base.weak_mean, "weak_mean"),
        ] {
            let expected = b + (hi - b) * 0.5;
            assert!((cur - expected).abs() < 1e-4, "{name}: mid={cur} expected={expected} (hi={hi}, base={b})");
            assert!(cur >= b, "{name} must never fall below the default baseline");
        }
        // Repeated relaxation converges to the default baseline and stays within the safe clamps.
        for _ in 0..40 {
            gate.relax(0.5);
        }
        let back = gate.config();
        assert!((back.strong_ratio - base.strong_ratio).abs() < 1e-3, "{back:?}");
        assert!((back.weak_ratio - base.weak_ratio).abs() < 1e-3, "{back:?}");
        assert!((back.strong_mean - base.strong_mean).abs() < 1e-2, "{back:?}");
        assert!((back.weak_mean - base.weak_mean).abs() < 1e-2, "{back:?}");
        assert!(back.strong_ratio <= 0.6 && back.weak_ratio <= 0.3 && back.strong_mean <= 60.0 && back.weak_mean <= 40.0);
        assert!(back.strong_ratio >= base.strong_ratio && back.strong_mean >= base.strong_mean);
        // A config below the default baseline (custom caller config) is not raised by relax.
        let low = MotionConfig { strong_ratio: 0.01, strong_mean: 3.0, weak_ratio: 0.002, weak_mean: 1.0, ..base };
        let mut g2 = MotionGate::new(low);
        g2.relax(0.0);
        assert_eq!(g2.config(), low);
        // factor=0 snaps exactly to the baseline for raised values.
        let mut g3 = MotionGate::new(base);
        g3.recalibrate(&noisy);
        g3.relax(0.0);
        assert_eq!(g3.config(), base);
        // reset_thresholds restores the default thresholds while keeping pixel/confirm settings.
        let mut g4 = MotionGate::new(base);
        g4.recalibrate(&noisy);
        g4.reset_thresholds();
        assert_eq!(g4.config(), base);
    }
}
