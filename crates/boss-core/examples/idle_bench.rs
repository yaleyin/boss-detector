//! Short real-camera Idle / DeepIdle CPU + private-memory probe. Build/run in release for meaningful CPU.
//!
//! Usage (PowerShell, from crates/boss-core):
//!   idle_bench --ort-dll <onnxruntime.dll> --det-model <model.onnx> --rec-model <model.onnx> [--idle-seconds 20] [--deep-seconds 20]
//!
//! Flow: starts the real Engine with the production defaults except shortened scan/active-exit/deep-idle-enter
//! timings (0.8 s / 0.3 s / 2 s), the first physical camera (1280x720 @30 via open_first_camera), the real
//! ModelAnalyzer and a dummy profile embedding (no match expected). It waits for Idle (5 fps motion gate, no
//! inference), measures process CPU (% of one core) and private memory over N seconds; waits for DeepIdle
//! (recognizer unloaded by default), waits 1 s for the drop to settle, measures again; finally measures a cold
//! FaceEngine load time as a proxy for the wake-up reload cost.
use boss_core::face::FaceEngine;
use boss_core::*;
use serde_json::json;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX};
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1).cloned())
}

fn cpu_times_s() -> f64 {
    unsafe {
        let h = GetCurrentProcess();
        let (mut c, mut e, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
        let _ = GetProcessTimes(h, &mut c, &mut e, &mut k, &mut u);
        let f = |x: &FILETIME| ((x.dwHighDateTime as u64) << 32 | x.dwLowDateTime as u64) as f64 / 1e7;
        f(&k) + f(&u)
    }
}

/// (working set MB, private bytes MB, peak working set MB)
fn mem_mb() -> (f64, f64, f64) {
    unsafe {
        let mut pmc = PROCESS_MEMORY_COUNTERS_EX::default();
        let ok = GetProcessMemoryInfo(
            GetCurrentProcess(),
            &mut pmc as *mut _ as *mut _,
            std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
        )
        .is_ok();
        if ok {
            (
                pmc.WorkingSetSize as f64 / 1_048_576.0,
                pmc.PrivateUsage as f64 / 1_048_576.0,
                pmc.PeakWorkingSetSize as f64 / 1_048_576.0,
            )
        } else {
            (0.0, 0.0, 0.0)
        }
    }
}

fn wait_mode(rx: &std::sync::mpsc::Receiver<CoreEvent>, want: EngineMode, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(CoreEvent::EngineStatusChanged(EngineStatus::Monitoring { mode, .. })) if mode == want => return true,
            Ok(_) => {}
            Err(_) => {}
        }
    }
    false
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let ort = arg(&args, "--ort-dll").expect("--ort-dll required");
    let det = arg(&args, "--det-model").expect("--det-model required");
    let rec = arg(&args, "--rec-model").expect("--rec-model required");
    let idle_seconds: f64 = arg(&args, "--idle-seconds").and_then(|s| s.parse().ok()).unwrap_or(20.0);
    let deep_seconds: f64 = arg(&args, "--deep-seconds").and_then(|s| s.parse().ok()).unwrap_or(20.0);
    let graph_seconds: f64 = arg(&args, "--graph-only-seconds").and_then(|s| s.parse().ok()).unwrap_or(10.0);
    let unload = !args.iter().any(|a| a == "--no-unload");

    init_ort(std::path::Path::new(&ort)).expect("onnxruntime DLL");
    let det_path = std::path::PathBuf::from(&det);
    let rec_path = std::path::PathBuf::from(&rec);
    let mut tuning = EngineTuning::default();
    tuning.scan_duration_ms = 800;
    tuning.active_exit_after_ms = 300;
    // DeepIdle is entered when (now - last_activity) >= deep_idle_enter_after_ms, where last_activity is the
    // StartScan start (static scene). Keep Idle for the whole idle measurement, then sink to DeepIdle.
    tuning.deep_idle_enter_after_ms = ((idle_seconds + 5.0) * 1000.0) as u64;
    tuning.unload_recognizer_in_deep_idle = unload;
    let det_size = tuning.det_size;
    let threads = tuning.intra_threads;
    let config = EngineConfig {
        tuning,
        match_cfg: MatchConfig::default(),
        camera_factory: Box::new(|| camera::open_first_camera(1280, 720, 30)),
        analyzer_factory: {
            let det = det_path.clone();
            let rec = rec_path.clone();
            Box::new(move || Box::new(ModelAnalyzer::new(det.clone(), rec.clone(), det_size, threads, &MatchConfig::default())))
        },
    };
    let mut profile = Profile::new("idle-bench", 0);
    profile.embeddings.push({
        let mut e = vec![0f32; 512];
        e[0] = 1.0;
        e
    });
    let (tx, rx) = std::sync::mpsc::channel::<CoreEvent>();
    let mut alerts = 0u32;
    let t_start = Instant::now();
    let mut engine = Engine::start(config, profile, Settings::default(), move |e| {
        if matches!(e, CoreEvent::AlertTriggered { .. }) {
            // counted on the receiving side; nothing to do here
        }
        let _ = tx.send(e);
    })
    .expect("engine starts");

    let got_idle = wait_mode(&rx, EngineMode::Idle, Duration::from_secs(20));
    let to_idle_ms = t_start.elapsed().as_secs_f64() * 1000.0;
    std::thread::sleep(Duration::from_millis(500));
    // --- Idle phase (5 fps motion gate, heartbeat 45 s so normally no inference here) ---
    let (ws0, priv0, _) = mem_mb();
    let cpu0 = cpu_times_s();
    let t_idle = Instant::now();
    let idle_deadline = t_idle + Duration::from_secs_f64(idle_seconds);
    while Instant::now() < idle_deadline {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(CoreEvent::AlertTriggered { .. }) => alerts += 1,
            Ok(CoreEvent::CameraStatusChanged(s)) if !s.is_connected() => {
                eprintln!("camera status changed during Idle: {s}");
            }
            _ => {}
        }
    }
    let wall_idle = t_idle.elapsed().as_secs_f64();
    let cpu1 = cpu_times_s();
    let (ws1, priv1, peak1) = mem_mb();
    let idle_cpu = (cpu1 - cpu0) / wall_idle * 100.0;

    let got_deep = wait_mode(&rx, EngineMode::DeepIdle, Duration::from_secs(20));
    // Give the unloaded sessions a moment to be released before sampling memory.
    std::thread::sleep(Duration::from_millis(1000));
    let (ws2, priv2, _) = mem_mb();
    let cpu2 = cpu_times_s();
    let t_deep = Instant::now();
    let deep_deadline = t_deep + Duration::from_secs_f64(deep_seconds);
    while Instant::now() < deep_deadline {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(CoreEvent::AlertTriggered { .. }) => alerts += 1,
            Ok(CoreEvent::CameraStatusChanged(s)) if !s.is_connected() => {
                eprintln!("camera status changed during DeepIdle: {s}");
            }
            _ => {},
        }
    }
    let wall_deep = t_deep.elapsed().as_secs_f64();
    let cpu3 = cpu_times_s();
    let (ws3, priv3, peak3) = mem_mb();
    let deep_cpu = (cpu3 - cpu2) / wall_deep * 100.0;

    engine.stop();
    engine.shutdown();

    // Cold model load time = proxy for the DeepIdle -> Active wake-up reload.
    let t_reload = Instant::now();
    let reload = FaceEngine::new(&det_path, &rec_path, det_size, threads);
    let reload_ms = t_reload.elapsed().as_secs_f64() * 1000.0;
    let reload_ok = reload.is_ok();
    drop(reload);

    // --- Root-cause probe: DirectShow graph streaming at 30 fps with NO next_frame calls at all (no engine,
    // no sampling, no copies by us). If this alone costs ~19-20% of one core, the residual Idle/DeepIdle CPU
    // is the graph-side MJPEG decoder + RGB24 converter running continuously, not our sampling/copies. ---
    let mut graph_only = json!(null);
    if graph_seconds > 0.0 {
        let dev_index = boss_core::camera::list_cameras()
            .ok()
            .and_then(|devs| boss_core::camera::pick_first_physical(&devs).map(|d| d.index));
        if let Some(idx) = dev_index {
            if let Ok(cam) = boss_core::dshow::DShowCamera::open(idx, 1280, 720, 30) {
                std::thread::sleep(Duration::from_millis(300));
                let (ws, priv_mb, _) = mem_mb();
                let c0 = cpu_times_s();
                let t = Instant::now();
                std::thread::sleep(Duration::from_secs_f64(graph_seconds));
                let wall = t.elapsed().as_secs_f64();
                let c1 = cpu_times_s();
                graph_only = json!({
                    "seconds": wall, "cpu_percent_one_core": (c1 - c0) / wall * 100.0,
                    "ws_mb": ws, "private_mb": priv_mb, "reads": 0,
                    "note": "DirectShow graph open+running at 1280x720@30 (MJPEG->RGB24 in graph), next_frame never called",
                });
                drop(cam);
            }
        }
    }

    let out = json!({
        "command": "idle_bench",
        "note": "Real BRIO 1280x720@30, real ModelAnalyzer, dummy profile; shortened scan/active_exit/deep_idle_enter timings; CPU% = process CPU time / wall over the phase; heartbeat 45 s (normally no inference in these short phases)",
        "unload_recognizer_in_deep_idle": unload,
        "reached_idle": got_idle, "reached_deep_idle": got_deep,
        "start_to_idle_ms": to_idle_ms,
        "idle": { "seconds": wall_idle, "cpu_percent_one_core": idle_cpu, "ws_mb_before": ws0, "ws_mb_after": ws1, "private_mb_before": priv0, "private_mb_after": priv1, "peak_ws_mb": peak1 },
        "deep_idle": { "seconds": wall_deep, "cpu_percent_one_core": deep_cpu, "ws_mb_after_unload": ws2, "ws_mb_after": ws3, "private_mb_after_unload": priv2, "private_mb_after": priv3, "peak_ws_mb": peak3 },
        "alerts": alerts,
        "cold_model_reload_ms": reload_ms, "reload_ok": reload_ok,
        "graph_only_cpu": graph_only,
    });
    println!("{}", serde_json::to_string_pretty(&out).unwrap());
}
