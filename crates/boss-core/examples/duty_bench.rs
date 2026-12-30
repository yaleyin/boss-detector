//! Duty-cycle benchmark for the Active-mode inference cadence: run detect+align+embed at N fps (with sleep
//! between frames, like the engine loop) and report process CPU (% of one core), latency and memory.
//!
//! Usage (PowerShell, from crates/boss-core):
//!   duty_bench --ort-dll <path-to-onnxruntime.dll> `
//!       --det-model <path-to-detection-model.onnx> --rec-model <path-to-recognition-model.onnx> `
//!       --image <path-to-portrait.jpg> --fps 4,5 --threads 1,2 --seconds 10
//!
//! The image is fitted into a 1280x720 frame (black borders) to simulate a 720p capture frame containing one
//! face; each iteration decodes nothing else (the engine additionally pays camera/MJPEG costs, measured live).
use boss_core::face::FaceEngine;
use boss_core::{init_ort, MatchConfig};
use serde_json::{json, Value};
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

fn mem_mb() -> (f64, f64) {
    unsafe {
        let mut pmc = PROCESS_MEMORY_COUNTERS_EX::default();
        let ok = GetProcessMemoryInfo(
            GetCurrentProcess(),
            &mut pmc as *mut _ as *mut _,
            std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
        )
        .is_ok();
        if ok {
            (pmc.WorkingSetSize as f64 / 1_048_576.0, pmc.PrivateUsage as f64 / 1_048_576.0)
        } else {
            (0.0, 0.0)
        }
    }
}

fn fit_frame(rgb: &[u8], w: u32, h: u32, tw: u32, th: u32) -> Vec<u8> {
    let scale = (tw as f32 / w as f32).min(th as f32 / h as f32);
    let nw = ((w as f32 * scale).round() as u32).max(1);
    let nh = ((h as f32 * scale).round() as u32).max(1);
    let small = boss_core::imgutil::resize_rgb_to(rgb, w, h, nw, nh).unwrap();
    let mut out = vec![0u8; (tw * th * 3) as usize];
    let ox = (tw - nw) / 2;
    let oy = (th - nh) / 2;
    for y in 0..nh {
        let dst = (((oy + y) * tw + ox) * 3) as usize;
        let src = ((y * nw) * 3) as usize;
        out[dst..dst + (nw * 3) as usize].copy_from_slice(&small[src..src + (nw * 3) as usize]);
    }
    out
}

fn pct(mut v: Vec<f64>, p: f64) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(|a, b| a.total_cmp(b));
    let idx = (((v.len() - 1) as f64) * p).round() as usize;
    v[idx.min(v.len() - 1)]
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let ort = arg(&args, "--ort-dll").expect("--ort-dll required");
    let det = arg(&args, "--det-model").expect("--det-model required");
    let rec = arg(&args, "--rec-model").expect("--rec-model required");
    let image = arg(&args, "--image").expect("--image required (public-domain portrait)");
    let fps_list: Vec<f64> = arg(&args, "--fps").unwrap_or_else(|| "4,5".into()).split(',').filter_map(|s| s.parse().ok()).collect();
    let threads_list: Vec<usize> = arg(&args, "--threads").unwrap_or_else(|| "1,2".into()).split(',').filter_map(|s| s.parse().ok()).collect();
    let seconds: f64 = arg(&args, "--seconds").and_then(|s| s.parse().ok()).unwrap_or(10.0);
    let det_size: usize = arg(&args, "--det-size").and_then(|s| s.parse().ok()).unwrap_or(640);
    let cfg = MatchConfig::default();

    init_ort(std::path::Path::new(&ort)).expect("onnxruntime DLL");
    let bytes = std::fs::read(&image).expect("read image");
    let (pw, ph, prgb) = boss_core::imgutil::decode_photo_rgb(&bytes).expect("decode image");
    let frame_rgb = fit_frame(&prgb, pw, ph, 1280, 720);

    let mut results: Vec<Value> = Vec::new();
    for threads in &threads_list {
        for fps in &fps_list {
            let t_load = Instant::now();
            let mut engine = match FaceEngine::new(std::path::Path::new(&det), std::path::Path::new(&rec), det_size, *threads) {
                Ok(e) => e,
                Err(e) => {
                    eprintln!("model load failed: {e}");
                    std::process::exit(2);
                }
            };
            let load_ms = t_load.elapsed().as_secs_f64() * 1000.0;
            // Warm up one frame.
            let _ = engine.detect_and_embed(&frame_rgb, 1280, 720, cfg.det_score_thresh, cfg.nms_thresh, cfg.min_face_px);
            let interval = Duration::from_secs_f64(1.0 / fps.max(0.1));
            let start = Instant::now();
            let deadline = start + Duration::from_secs_f64(seconds);
            let cpu0 = cpu_times_s();
            let mut wall0 = Instant::now();
            let mut latencies: Vec<f64> = Vec::new();
            let mut faces_total = 0usize;
            let mut frames = 0u64;
            let mut next = Instant::now();
            while Instant::now() < deadline {
                let now = Instant::now();
                if now < next {
                    std::thread::sleep(next - now);
                }
                let t = Instant::now();
                match engine.detect_and_embed(&frame_rgb, 1280, 720, cfg.det_score_thresh, cfg.nms_thresh, cfg.min_face_px) {
                    Ok((faces, _)) => {
                        faces_total += faces.len();
                        frames += 1;
                    }
                    Err(e) => eprintln!("inference error: {e}"),
                }
                latencies.push(t.elapsed().as_secs_f64() * 1000.0);
                next += interval;
                let _ = &mut wall0;
            }
            let wall = start.elapsed().as_secs_f64();
            let cpu = cpu_times_s() - cpu0;
            let (ws, priv_mb) = mem_mb();
            let mean = latencies.iter().sum::<f64>() / latencies.len().max(1) as f64;
            results.push(json!({
                "intra_threads": threads, "fps": fps, "seconds": wall, "iterations": frames,
                "load_ms": load_ms, "latency_ms_mean": mean,
                "latency_ms_p50": pct(latencies.clone(), 0.5), "latency_ms_p95": pct(latencies.clone(), 0.95),
                "cpu_percent_one_core": if wall > 0.0 { cpu / wall * 100.0 } else { 0.0 },
                "avg_faces_per_frame": faces_total as f64 / frames.max(1) as f64,
                "working_set_mb": ws, "private_mb": priv_mb,
            }));
            drop(engine);
        }
    }
    let out = json!({
        "command": "duty_bench", "det_size": det_size, "frame": [1280, 720],
        "note": "CPU% is process CPU time / wall time during the duty-cycled loop; camera capture cost not included",
        "results": results,
    });
    println!("{}", serde_json::to_string_pretty(&out).unwrap());
}
