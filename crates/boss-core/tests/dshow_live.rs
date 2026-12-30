//! Live DirectShow camera test (manual / CI-with-camera only; skipped unless BOSS_DETECTOR_LIVE_CAMERA=1).
//!
//! Covers capture timeouts, stop/reopen and per-thread COM initialization against real hardware: open the
//! first physical camera, fetch frames, verify that a
//! short next_frame timeout is honoured, and that drop/stop/reopen cycles are bounded and repeatable.
//! A single #[test] is used on purpose: only one DirectShow graph may open the camera at a time, and cargo
//! runs test functions in parallel by default.
//!
//! Run (PowerShell, from crates/boss-core):
//!   $env:BOSS_DETECTOR_LIVE_CAMERA='1'; cargo test --release --offline --test dshow_live -- --nocapture
//! The automated unit tests in `src/dshow.rs` cover the frame-sink timeout/stop/wakeup logic without hardware.
use boss_core::camera::open_first_camera;
use std::time::{Duration, Instant};

#[test]
fn live_camera_timeouts_stop_and_reopen_are_bounded() {
    if std::env::var("BOSS_DETECTOR_LIVE_CAMERA").ok().as_deref() != Some("1") {
        eprintln!("SKIP live camera test: set BOSS_DETECTOR_LIVE_CAMERA=1 with a physical camera available");
        return;
    }
    for cycle in 0..3 {
        let t = Instant::now();
        let mut cam = open_first_camera(640, 480, 30).expect("open first physical camera");
        let open_ms = t.elapsed().as_secs_f64() * 1000.0;
        // First frames within a bounded time.
        let t = Instant::now();
        let mut got = 0;
        while got < 5 && t.elapsed() < Duration::from_secs(8) {
            match cam.next_frame(Duration::from_millis(1000)) {
                Ok(frame) => {
                    assert_eq!((frame.width, frame.height), (640, 480));
                    got += 1;
                }
                Err(e) if e.kind() == "Timeout" => {}
                Err(e) => panic!("unexpected camera error in cycle {cycle}: {e}"),
            }
        }
        let frames_ms = t.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(got, 5, "cycle {cycle}: expected 5 frames, got {got}");
        assert!(frames_ms < 8000.0, "cycle {cycle}: 5 frames took {frames_ms:.0} ms");

        // Short timeouts must return promptly (frame or Timeout), never block far beyond the timeout.
        for i in 0..5 {
            let t = Instant::now();
            let r = cam.next_frame(Duration::from_millis(20));
            let dt = t.elapsed();
            assert!(dt < Duration::from_millis(800), "short call {i} took {dt:?}");
            eprintln!(
                "  cycle {cycle} short call {i}: {:?} in {dt:?}",
                r.as_ref().map(|f| (f.width, f.height)).map_err(|e| e.kind())
            );
        }

        // Pause-like stop: drop must be bounded (this is what Pause/Stop/Exit do to the camera).
        let t = Instant::now();
        drop(cam);
        let drop_ms = t.elapsed().as_secs_f64() * 1000.0;
        assert!(drop_ms < 3000.0, "cycle {cycle}: drop took {drop_ms:.0} ms");
        eprintln!("cycle {cycle}: open {open_ms:.0} ms, 5 frames {frames_ms:.0} ms, drop {drop_ms:.0} ms");
    }
}
