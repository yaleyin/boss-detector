//! Minimal DirectShow probe: list devices, capture for N seconds at a given size, save a frame.
//!
//! Usage:
//!   dshow_probe list
//!   dshow_probe capture --index 0 --width 1280 --height 720 --fps 30 --seconds 10 [--out frame.png]
//!   dshow_probe errors --index 0
//!
//! The capture command prints a JSON report (device, negotiated size, stride, row flip, fps, interval
//! percentiles, luma stats, errors). It uses the same `dshow` module as the production camera layer.

use boss_core::camera::FrameSource;
use boss_core::dshow::{self, DShowCamera};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1).cloned())
}

fn pct(mut v: Vec<f64>, p: f64) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(|a, b| a.total_cmp(b));
    let idx = (((v.len() - 1) as f64) * p).round() as usize;
    v[idx.min(v.len() - 1)]
}

fn mean(v: &[f64]) -> f64 {
    if v.is_empty() { 0.0 } else { v.iter().sum::<f64>() / v.len() as f64 }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let cmd = args.get(1).map(|s| s.as_str()).unwrap_or("list");
    let out_json = arg(&args, "--out-json");
    let report: Value = match cmd {
        "list" => {
            let devs = dshow::list_devices().map_err(|e| e.detail())?;
            json!({
                "command": "dshow_list",
                "devices": devs.iter().map(|d| json!({
                    "index": d.index, "name": d.name, "path": d.path,
                    "virtual": boss_core::camera::is_virtual_device(&d.name, &d.path)
                })).collect::<Vec<_>>()
            })
        }
        "capture" => {
            let index: usize = arg(&args, "--index").and_then(|s| s.parse().ok()).unwrap_or(0);
            let width: u32 = arg(&args, "--width").and_then(|s| s.parse().ok()).unwrap_or(1280);
            let height: u32 = arg(&args, "--height").and_then(|s| s.parse().ok()).unwrap_or(720);
            let fps: u32 = arg(&args, "--fps").and_then(|s| s.parse().ok()).unwrap_or(30);
            let seconds: f64 = arg(&args, "--seconds").and_then(|s| s.parse().ok()).unwrap_or(10.0);
            let t_open = Instant::now();
            let mut cam = match DShowCamera::open(index, width, height, fps) {
                Ok(c) => c,
                Err(e) => {
                    let v = json!({ "command": "dshow_open", "ok": false, "error": { "kind": e.kind(), "detail": e.detail() } });
                    println!("{}", serde_json::to_string_pretty(&v)?);
                    return Ok(());
                }
            };
            let open_ms = t_open.elapsed().as_secs_f64() * 1000.0;
            let (w, h, stride, flip) = (cam.width(), cam.height(), cam.stride(), cam.flip_vertical());
            let device_name = cam.device_name();
            eprintln!("opened {device_name}: {w}x{h} stride={stride} flip={flip} open_ms={open_ms:.0} graph_state={}", cam.graph_state());
            let start = Instant::now();
            let deadline = start + Duration::from_secs_f64(seconds);
            // Read at the requested cadence (like the engine: 15/5/2 fps) and count how many reads return a
            // new frame versus the previous one. The capture uses a SampleGrabber callback with a
            // single-slot latest-frame buffer + condvar: next_frame waits up to its timeout for a NEW frame, so
            // a read at this cadence returns either a fresh frame or Timeout (never a stale duplicate).
            let interval = Duration::from_secs_f64(1.0 / (fps.max(1) as f64));
            let mut next = start;
            let mut calls: u64 = 0;
            let mut unique_frames: u64 = 0;
            let mut intervals: Vec<f64> = Vec::new();
            let mut last_unique_t: Option<Instant> = None;
            let mut first_frame_ms: Option<f64> = None;
            let mut prev_rgb: Option<Vec<u8>> = None;
            let mut widths: Vec<u32> = Vec::new();
            let mut heights: Vec<u32> = Vec::new();
            let mut luma_means: Vec<f64> = Vec::new();
            let mut last_rgb: Option<Vec<u8>> = None;
            let mut stream_error: Option<Value> = None;
            let mut timeouts = 0u32;
            while Instant::now() < deadline {
                let now = Instant::now();
                if now < next {
                    std::thread::sleep(next - now);
                }
                next += interval;
                match cam.next_frame(Duration::from_millis(1000)) {
                    Ok(frame) => {
                        let now = Instant::now();
                        calls += 1;
                        let rgb = frame.to_rgb24();
                        let changed = prev_rgb.as_ref().map(|p| p != &rgb).unwrap_or(true);
                        if changed {
                            if first_frame_ms.is_none() {
                                first_frame_ms = Some((now - start).as_secs_f64() * 1000.0);
                            }
                            if let Some(prev) = last_unique_t {
                                intervals.push((now - prev).as_secs_f64() * 1000.0);
                            }
                            last_unique_t = Some(now);
                            unique_frames += 1;
                            widths.push(frame.width);
                            heights.push(frame.height);
                            let sum: f64 = rgb
                                .chunks_exact(3)
                                .map(|p| (p[0] as u32 + p[1] as u32 + p[2] as u32) as f64 / 3.0)
                                .sum();
                            luma_means.push(sum / (rgb.len() as f64 / 3.0).max(1.0));
                            last_rgb = Some(rgb.clone());
                            prev_rgb = Some(rgb);
                        }
                    }
                    Err(e) if e.kind() == "Timeout" => {
                        timeouts += 1;
                        if timeouts > 5 {
                            stream_error = Some(json!({ "kind": "Timeout", "timeouts": timeouts }));
                            break;
                        }
                    }
                    Err(e) => {
                        stream_error = Some(json!({ "kind": e.kind(), "detail": e.detail() }));
                        break;
                    }
                }
            }
            let wall = start.elapsed().as_secs_f64();
            if let (Some(path), Some(rgb)) = (arg(&args, "--out"), last_rgb.as_ref()) {
                let img = image::RgbImage::from_raw(w, h, rgb.clone()).ok_or("bad frame size")?;
                img.save(&path)?;
                eprintln!("saved {path}");
            }
            json!({
                "command": "dshow_capture", "ok": stream_error.is_none(),
                "device": device_name, "open_ms": open_ms,
                "requested": { "width": width, "height": height, "fps": fps },
                "negotiated": { "width": w, "height": h, "stride": stride, "flip_vertical": flip },
                "seconds": wall, "reads": calls, "unique_frames": unique_frames,
                "read_fps": if wall > 0.0 { calls as f64 / wall } else { 0.0 },
                "unique_fps": if wall > 0.0 { unique_frames as f64 / wall } else { 0.0 },
                "first_frame_ms": first_frame_ms,
                "unique_frame_interval_ms": { "mean": mean(&intervals), "p50": pct(intervals.clone(), 0.5), "p95": pct(intervals.clone(), 0.95), "max": pct(intervals.clone(), 1.0), "n": intervals.len() },
                "frame_size": { "min_w": widths.iter().min().copied(), "max_w": widths.iter().max().copied(), "min_h": heights.iter().min().copied(), "max_h": heights.iter().max().copied() },
                "luma_mean": { "avg": mean(&luma_means), "min": luma_means.iter().cloned().fold(f64::INFINITY, f64::min), "max": luma_means.iter().cloned().fold(0.0, f64::max) },
                "stream_error": stream_error,
            })
        }
        "errors" => {
            let index: usize = arg(&args, "--index").and_then(|s| s.parse().ok()).unwrap_or(0);
            let mut results = serde_json::Map::new();
            results.insert("open_index_99".into(), match DShowCamera::open(99, 640, 480, 30) {
                Ok(_) => json!({ "ok": true }),
                Err(e) => json!({ "ok": false, "kind": e.kind(), "detail": e.detail() }),
            });
            results.insert("open_640x480".into(), match DShowCamera::open(index, 640, 480, 30) {
                Ok(mut c) => {
                    let nw = c.width();
                    let nh = c.height();
                    let f = c.next_frame(Duration::from_millis(3000));
                    json!({ "ok": f.is_ok(), "negotiated": [nw, nh], "frame_error": f.err().map(|e| json!({"kind": e.kind(), "detail": e.detail()})) })
                }
                Err(e) => json!({ "ok": false, "kind": e.kind(), "detail": e.detail() }),
            });
            // concurrent second open while the first one is held
            let first = DShowCamera::open(index, 640, 480, 30);
            match first {
                Ok(mut c1) => {
                    let _ = c1.next_frame(Duration::from_millis(3000));
                    let second = match DShowCamera::open(index, 640, 480, 30) {
                        Ok(mut c2) => {
                            let f = c2.next_frame(Duration::from_millis(1000));
                            json!({ "ok": f.is_ok(), "error": f.err().map(|e| json!({"kind": e.kind(), "detail": e.detail()})) })
                        }
                        Err(e) => json!({ "ok": false, "kind": e.kind(), "detail": e.detail() }),
                    };
                    results.insert("concurrent_second_open".into(), second);
                    drop(c1);
                    results.insert("reopen_after_drop".into(), match DShowCamera::open(index, 640, 480, 30) {
                        Ok(mut c3) => {
                            let f = c3.next_frame(Duration::from_millis(3000));
                            json!({ "ok": f.is_ok(), "error": f.err().map(|e| json!({"kind": e.kind(), "detail": e.detail()})) })
                        }
                        Err(e) => json!({ "ok": false, "kind": e.kind(), "detail": e.detail() }),
                    });
                }
                Err(e) => {
                    results.insert("first_open".into(), json!({ "ok": false, "kind": e.kind(), "detail": e.detail() }));
                }
            }
            json!({ "command": "dshow_errors", "results": results })
        }
        other => {
            return Err(format!("unknown command {other} (use list | capture | errors)").into());
        }
    };
    let text = serde_json::to_string_pretty(&report)?;
    println!("{text}");
    if let Some(p) = out_json {
        if let Some(parent) = std::path::Path::new(&p).parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        std::fs::write(p, text)?;
    }
    Ok(())
}
