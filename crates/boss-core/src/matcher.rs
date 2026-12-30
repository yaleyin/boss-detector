//! Matching policy: confirmation, single-frame high confidence, cooldown and re-arming.
//!
//! Parameters live in [`crate::config::MatchConfig`] (provisional thresholds). The policy is deliberately
//! independent of the face pipeline so it can be unit-tested with synthetic similarities and timestamps.
//!
//! Behavior:
//! - `similarity >= threshold(sensitivity)` counts as a hit; `confirm_hits` hits inside `confirm_window_ms`
//!   confirm the target; a single frame at/above `single_frame_high` alerts immediately;
//! - once alerted the target is not re-alerted while it keeps being seen;
//! - after the target has been absent for `leave_cooldown_ms` (~30 s) the state re-arms and the next
//!   appearance alerts again.

use crate::config::{MatchConfig, Sensitivity};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Why an alert fired.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AlertKind {
    /// A single frame reached the very-high-confidence threshold.
    HighConfidence,
    /// Enough hits accumulated inside the confirmation window.
    ConfirmedHits,
}

impl AlertKind {
    /// Stable identifier for events/logs.
    pub fn as_str(self) -> &'static str {
        match self {
            AlertKind::HighConfidence => "high_confidence",
            AlertKind::ConfirmedHits => "confirmed_hits",
        }
    }
}

/// Alert decision returned by [`MatchState::update`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AlertDecision {
    /// Best similarity of the triggering frame.
    pub similarity: f32,
    /// Trigger reason.
    pub kind: AlertKind,
    /// Timestamp supplied by the caller.
    pub at: Instant,
}

/// Result of feeding one inference result into [`MatchState`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MatchOutcome {
    /// The best similarity was at/above the active threshold.
    pub target_present: bool,
    /// Best similarity passed in (if any face was compared).
    pub similarity: Option<f32>,
    /// Hits currently inside the confirmation window.
    pub hits_in_window: usize,
    /// Set on the frame that triggers the alert.
    pub alert: Option<AlertDecision>,
    /// True on the update that re-armed the state after a long absence.
    pub rearmed: bool,
}

/// Confirmation / cooldown state machine for the active target.
#[derive(Debug, Clone)]
pub struct MatchState {
    cfg: MatchConfig,
    sensitivity: Sensitivity,
    hits: VecDeque<Instant>,
    alerted: bool,
    last_target_seen: Option<Instant>,
}

impl MatchState {
    /// Create a fresh (armed) state for the given config and sensitivity.
    pub fn new(cfg: MatchConfig, sensitivity: Sensitivity) -> Self {
        Self { cfg, sensitivity, hits: VecDeque::new(), alerted: false, last_target_seen: None }
    }

    /// Current sensitivity.
    pub fn sensitivity(&self) -> Sensitivity {
        self.sensitivity
    }

    /// Change sensitivity; takes effect on the next update.
    pub fn set_sensitivity(&mut self, sensitivity: Sensitivity) {
        self.sensitivity = sensitivity;
    }

    /// Update the timing used by subsequent [`MatchState::update`] calls: the re-arm cooldown after the
    /// target has been absent and the confirmation window for the hit rule. The current `alerted` state is
    /// NOT changed (a target that is still alerted stays alerted until the new cooldown elapses; hits are
    /// pruned against the new window on the next update). Used by `Engine::set_timing`.
    pub fn set_timing(&mut self, leave_cooldown_ms: u64, confirm_window_ms: u64) {
        self.cfg.leave_cooldown_ms = leave_cooldown_ms.max(1);
        self.cfg.confirm_window_ms = confirm_window_ms.max(1);
    }

    /// Active similarity threshold.
    pub fn threshold(&self) -> f32 {
        self.cfg.threshold(self.sensitivity)
    }

    /// True when an alert has fired and the target has not yet been absent long enough to re-arm.
    pub fn is_alerted(&self) -> bool {
        self.alerted
    }

    /// Return to the initial armed state (start/resume/stop).
    pub fn reset(&mut self) {
        self.hits.clear();
        self.alerted = false;
        self.last_target_seen = None;
    }

    /// Feed the best similarity of one inference pass (`None` when no face was compared).
    pub fn update(&mut self, now: Instant, similarity: Option<f32>) -> MatchOutcome {
        let threshold = self.threshold();
        let window = Duration::from_millis(self.cfg.confirm_window_ms);
        let cooldown = Duration::from_millis(self.cfg.leave_cooldown_ms);
        while let Some(&front) = self.hits.front() {
            if now.saturating_duration_since(front) > window {
                self.hits.pop_front();
            } else {
                break;
            }
        }
        let mut outcome = MatchOutcome { similarity, ..Default::default() };
        // Re-arm BEFORE processing this observation, regardless of whether the target is present now.
        // While the target is away the engine sits in Idle and runs no inference, so the next update after
        // the absence can itself be a present frame (motion wake -> Active -> first inference). Checking the
        // cooldown only on absent frames (the previous behavior) silently swallowed that first appearance.
        // Continuous presence keeps refreshing last_target_seen, so this never fires while the target stays.
        if self.alerted {
            if let Some(last) = self.last_target_seen {
                if now.saturating_duration_since(last) >= cooldown {
                    self.alerted = false;
                    self.hits.clear();
                    outcome.rearmed = true;
                }
            }
        }
        let mut present = false;
        if let Some(sim) = similarity {
            if sim.is_finite() && sim >= threshold {
                present = true;
                self.last_target_seen = Some(now);
                if self.hits.back() != Some(&now) {
                    self.hits.push_back(now);
                }
                let hits = self.hits.len() as u32;
                let triggered = if sim >= self.cfg.single_frame_high {
                    Some(AlertKind::HighConfidence)
                } else if hits >= self.cfg.confirm_hits.max(1) {
                    Some(AlertKind::ConfirmedHits)
                } else {
                    None
                };
                if let Some(kind) = triggered {
                    if !self.alerted {
                        self.alerted = true;
                        outcome.alert = Some(AlertDecision { similarity: sim, kind, at: now });
                    }
                }
            }
        }
        outcome.target_present = present;
        outcome.hits_in_window = self.hits.len();
        outcome
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(ms: u64) -> (Instant, Instant) {
        let base = Instant::now();
        (base, base + Duration::from_millis(ms))
    }

    #[test]
    fn two_hits_inside_one_second_confirm() {
        let (base, _) = t(0);
        let mut m = MatchState::new(MatchConfig::default(), Sensitivity::Balanced);
        let o1 = m.update(base, Some(0.40));
        assert!(o1.target_present && o1.alert.is_none() && o1.hits_in_window == 1);
        let o2 = m.update(base + Duration::from_millis(700), Some(0.40));
        let alert = o2.alert.expect("second hit inside 1s confirms");
        assert_eq!(alert.kind, AlertKind::ConfirmedHits);
        assert!(m.is_alerted());
    }

    #[test]
    fn hits_outside_window_do_not_confirm() {
        let (base, _) = t(0);
        let mut m = MatchState::new(MatchConfig::default(), Sensitivity::Balanced);
        m.update(base, Some(0.40));
        let o = m.update(base + Duration::from_millis(1100), Some(0.40));
        assert!(o.alert.is_none(), "first hit expired after 1 s");
        let o = m.update(base + Duration::from_millis(1500), Some(0.40));
        assert!(o.alert.is_some(), "two fresh hits confirm");
    }

    #[test]
    fn below_threshold_is_not_a_hit() {
        let (base, _) = t(0);
        let mut m = MatchState::new(MatchConfig::default(), Sensitivity::Balanced);
        assert!(!m.update(base, Some(0.31)).target_present);
        assert!(!m.update(base + Duration::from_millis(100), Some(0.31)).target_present);
        assert!(!m.update(base + Duration::from_millis(200), None).target_present);
        assert!(!m.is_alerted());
    }

    #[test]
    fn single_frame_high_confidence_alerts_immediately() {
        let (base, _) = t(0);
        let mut m = MatchState::new(MatchConfig::default(), Sensitivity::Strict);
        let o = m.update(base, Some(0.57));
        let alert = o.alert.expect("0.57 >= 0.56 high-confidence threshold");
        assert_eq!(alert.kind, AlertKind::HighConfidence);
    }

    #[test]
    fn no_repeat_while_target_stays_then_rearm_after_30s_absence() {
        let (base, _) = t(0);
        let mut m = MatchState::new(MatchConfig::default(), Sensitivity::Balanced);
        let o = m.update(base, Some(0.60));
        assert!(o.alert.is_some());
        for ms in (200..40_000).step_by(200) {
            let o = m.update(base + Duration::from_millis(ms), Some(0.60));
            assert!(o.alert.is_none(), "no repeat alert while target stays (t={ms})");
        }
        // The last hit in the loop above was at 39.8 s. Target gone for 29.8 s: still alerted.
        let last_hit = base + Duration::from_millis(39_800);
        let o = m.update(last_hit + Duration::from_millis(29_800), None);
        assert!(!o.rearmed && m.is_alerted());
        let o = m.update(last_hit + Duration::from_millis(30_000), None);
        assert!(o.rearmed && !m.is_alerted());
        // re-appears: two hits confirm again
        let o = m.update(last_hit + Duration::from_secs(31), Some(0.40));
        assert!(o.alert.is_none());
        let o = m.update(last_hit + Duration::from_secs(32), Some(0.40));
        assert!(o.alert.is_some(), "alerts again after re-arm");
    }

    #[test]
    fn absence_before_alert_never_sets_alerted() {
        let (base, _) = t(0);
        let mut m = MatchState::new(MatchConfig::default(), Sensitivity::Balanced);
        let o = m.update(base, Some(0.35));
        assert!(o.alert.is_none() && !m.is_alerted());
        let o = m.update(base + Duration::from_secs(60), None);
        assert!(!o.rearmed && !m.is_alerted());
    }

    #[test]
    fn sensitivity_changes_thresholds() {
        let (base, _) = t(0);
        let mut m = MatchState::new(MatchConfig::default(), Sensitivity::Balanced);
        assert_eq!(m.threshold(), 0.32);
        m.set_sensitivity(Sensitivity::Strict);
        assert_eq!(m.threshold(), 0.48);
        assert!(!m.update(base, Some(0.40)).target_present);
        m.set_sensitivity(Sensitivity::Loose);
        assert_eq!(m.threshold(), 0.25);
        assert!(m.update(base + Duration::from_millis(100), Some(0.40)).target_present);
        assert_eq!(m.sensitivity(), Sensitivity::Loose);
    }

    #[test]
    fn reset_clears_state() {
        let (base, _) = t(0);
        let mut m = MatchState::new(MatchConfig::default(), Sensitivity::Balanced);
        m.update(base, Some(0.80));
        assert!(m.is_alerted());
        m.reset();
        assert!(!m.is_alerted());
        let o = m.update(base, Some(0.80));
        assert!(o.alert.is_some(), "fresh state alerts again");
    }

    // --- Regression: re-arm must be evaluated before the current observation, even when it is a
    // present frame. Between the last hit and the next update the engine may have been in Idle with no
    // inference at all (only a 45 s heartbeat), so the first update after >= 30 s can already be present.

    #[test]
    fn rearm_after_idle_gap_then_high_confidence_single_frame_alerts_again() {
        let (base, _) = t(0);
        let mut m = MatchState::new(MatchConfig::default(), Sensitivity::Balanced);
        // First appearance: single high-confidence frame alerts immediately.
        let first = m.update(base, Some(0.60)).alert.expect("first appearance alerts");
        assert_eq!(first.kind, AlertKind::HighConfidence);
        assert!(m.is_alerted());
        // Target leaves; the engine sits in Idle with no inference for 31 s (no absent frames are fed).
        // The very next observation is already present again and is itself high-confidence.
        let second = m.update(base + Duration::from_millis(31_000), Some(0.60));
        assert!(second.rearmed, "cooldown elapsed before this observation -> re-armed first");
        assert!(second.target_present);
        let alert = second.alert.expect("first present frame after the Idle gap alerts immediately");
        assert_eq!(alert.kind, AlertKind::HighConfidence);
        assert!(m.is_alerted());
    }

    #[test]
    fn rearm_after_idle_gap_then_two_hits_confirm_again_without_reusing_old_hits() {
        let (base, _) = t(0);
        let mut m = MatchState::new(MatchConfig::default(), Sensitivity::Balanced);
        // First appearance: two normal-similarity hits inside 1 s confirm the alert.
        assert!(m.update(base, Some(0.40)).alert.is_none());
        let first = m.update(base + Duration::from_millis(500), Some(0.40)).alert.expect("two hits confirm");
        assert_eq!(first.kind, AlertKind::ConfirmedHits);
        // Target leaves; no inference for 31 s (Idle gap). 0.40 < single_frame_high (0.56), so the first
        // present frame after the gap must only be hit #1 and must NOT alert on its own.
        let first_back = m.update(base + Duration::from_millis(31_000), Some(0.40));
        assert!(first_back.rearmed, "cooldown elapsed -> re-armed");
        assert!(first_back.target_present);
        assert!(first_back.alert.is_none(), "old hits must not be reused across re-arm: {first_back:?}");
        assert_eq!(first_back.hits_in_window, 1, "hits were cleared on re-arm");
        // A second hit inside the confirmation window alerts again.
        let second = m.update(base + Duration::from_millis(31_500), Some(0.40));
        assert!(!second.rearmed, "continuous presence does not re-arm again");
        let alert = second.alert.expect("two fresh hits confirm again");
        assert_eq!(alert.kind, AlertKind::ConfirmedHits);
        assert!(m.is_alerted());
    }

    #[test]
    fn continuous_presence_for_over_30s_never_rearms_or_repeats_alert() {
        // Active-mode behavior: inference keeps seeing the target every ~200 ms (5 fps), far shorter than
        // the 30 s cooldown. Every update refreshes last_target_seen, so no re-arm and no repeat alert.
        let (base, _) = t(0);
        let mut m = MatchState::new(MatchConfig::default(), Sensitivity::Balanced);
        let first = m.update(base, Some(0.60)).alert.expect("initial alert");
        assert_eq!(first.kind, AlertKind::HighConfidence);
        for step in 1..=350u64 {
            // 350 * 200 ms = 70 s of continuous presence.
            let now = base + Duration::from_millis(step * 200);
            let sim = if step % 2 == 0 { 0.60 } else { 0.40 };
            let o = m.update(now, Some(sim));
            assert!(o.target_present, "step {step}");
            assert!(!o.rearmed, "continuous presence must never re-arm (step {step})");
            assert!(o.alert.is_none(), "no repeat alert while the target stays (step {step})");
        }
        assert!(m.is_alerted());
        // Only after the target has been unseen for >= 30 s does it re-arm (target now absent).
        let last_seen = base + Duration::from_millis(350 * 200);
        let o = m.update(last_seen + Duration::from_millis(29_800), None);
        assert!(!o.rearmed && m.is_alerted());
        let o = m.update(last_seen + Duration::from_millis(30_000), None);
        assert!(o.rearmed && !m.is_alerted());
    }

    #[test]
    fn rearm_boundary_is_inclusive_and_hits_do_not_carry_over() {
        let (base, _) = t(0);
        let mut m = MatchState::new(MatchConfig::default(), Sensitivity::Balanced);
        assert!(m.update(base, Some(0.60)).alert.is_some());
        // 29.999 s is not enough: target absent briefly, still alerted, no re-arm.
        let o = m.update(base + Duration::from_millis(29_999), None);
        assert!(!o.rearmed && !o.target_present && m.is_alerted());
        // Exactly 30 s: re-arm first, then this present high-confidence frame alerts.
        let o = m.update(base + Duration::from_millis(30_000), Some(0.60));
        assert!(o.rearmed && o.alert.is_some() && m.is_alerted());
        // A normal-similarity hit left pending before the re-arm must not count afterwards.
        let (base2, _) = t(0);
        let mut m2 = MatchState::new(MatchConfig::default(), Sensitivity::Balanced);
        assert!(m2.update(base2, Some(0.60)).alert.is_some());
        // 31 s later: first if not re-armed a single 0.40 would confirm using a stale hit; assert it does not.
        let o = m2.update(base2 + Duration::from_millis(31_000), Some(0.40));
        assert!(o.rearmed && o.alert.is_none() && o.hits_in_window == 1);
    }
    // --- Timing updates via set_timing() apply from the next update and never change the current
    // alerted state by themselves. ---

    #[test]
    fn set_timing_updates_cooldown_without_releasing_an_alert() {
        let base = Instant::now();
        let mut m = MatchState::new(MatchConfig::default(), Sensitivity::Balanced);
        let o = m.update(base, Some(0.60));
        assert!(o.alert.is_some() && m.is_alerted());
        // Shorter cooldown (1 s instead of 30 s) and window: the alert itself stays.
        m.set_timing(1_000, 300);
        assert!(m.is_alerted(), "set_timing must not clear the current alerted state");
        // 0.9 s after the last hit: still alerted, no repeat alert; the presence refreshes the clock.
        let o = m.update(base + Duration::from_millis(900), Some(0.60));
        assert!(m.is_alerted() && o.alert.is_none() && !o.rearmed, "{o:?}");
        // 1.2 s after that presence (>= the new 1 s cooldown): re-arm, then alert on the same frame.
        let o = m.update(base + Duration::from_millis(2_100), Some(0.60));
        assert!(o.rearmed && o.alert.is_some(), "the new cooldown applies: {o:?}");
        assert_eq!(o.alert.unwrap().kind, AlertKind::HighConfidence);
        assert!(m.is_alerted());
    }

    #[test]
    fn set_timing_shrinks_confirmation_window_and_prunes_hits() {
        let base = Instant::now();
        let mut m = MatchState::new(MatchConfig::default(), Sensitivity::Balanced);
        m.set_timing(30_000, 300);
        let o = m.update(base, Some(0.40));
        assert!(o.alert.is_none() && o.hits_in_window == 1);
        // 500 ms later the first hit is older than the new 300 ms window, so this is only the first hit.
        let o = m.update(base + Duration::from_millis(500), Some(0.40));
        assert!(o.alert.is_none() && o.hits_in_window == 1, "old hit pruned by the new window: {o:?}");
        // 200 ms after that: two hits inside 300 ms confirm.
        let o = m.update(base + Duration::from_millis(700), Some(0.40));
        let alert = o.alert.expect("two hits inside the new 300 ms window confirm");
        assert_eq!(alert.kind, AlertKind::ConfirmedHits);
        assert_eq!(o.hits_in_window, 2);
    }

    #[test]
    fn set_timing_default_values_keep_1s_window_and_30s_cooldown() {
        let base = Instant::now();
        let mut m = MatchState::new(MatchConfig::default(), Sensitivity::Balanced);
        m.set_timing(30_000, 1_000);
        m.update(base, Some(0.40));
        let o = m.update(base + Duration::from_millis(900), Some(0.40));
        assert_eq!(o.alert.expect("within the default 1 s window").kind, AlertKind::ConfirmedHits);
    }

}
