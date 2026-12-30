//! Model-dependent tests (SCRFD-500M + w600k_mbf). They print SKIP and pass when the model environment is
//! not configured, so `cargo test` stays green on machines without the assets.
//!
//! Required environment:
//!   BOSS_DETECTOR_ORT_DLL   path to onnxruntime.dll (1.20.1 or 1.31.0 win-x64)
//!   BOSS_DETECTOR_DET_MODEL path to SCRFD detection model.onnx
//!   BOSS_DETECTOR_REC_MODEL path to w600k_mbf recognition model.onnx
//! Optional:
//!   BOSS_DETECTOR_FACES_DIR directory with public-domain portraits in <identity>/<nn>.jpg
//!
//! Example (PowerShell, from crates/boss-core):
//!   $env:BOSS_DETECTOR_ORT_DLL   = "<path-to-onnxruntime.dll>"
//!   $env:BOSS_DETECTOR_DET_MODEL = "<path-to-detection-model.onnx>"
//!   $env:BOSS_DETECTOR_REC_MODEL = "<path-to-recognition-model.onnx>"
//!   cargo test --release --test models -- --nocapture
use boss_core::face::{cosine, FaceEngine, ALIGNED_SIZE};
use boss_core::profile::MAX_PHOTO_BYTES;
use boss_core::*;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

struct ModelEnv {
    ort: PathBuf,
    det: PathBuf,
    rec: PathBuf,
    faces: PathBuf,
}

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var(name).ok().filter(|s| !s.trim().is_empty()).map(PathBuf::from)
}

fn model_env() -> Option<ModelEnv> {
    let ort = env_path("BOSS_DETECTOR_ORT_DLL")?;
    let det = env_path("BOSS_DETECTOR_DET_MODEL")?;
    let rec = env_path("BOSS_DETECTOR_REC_MODEL")?;
    let faces = env_path("BOSS_DETECTOR_FACES_DIR").unwrap_or_else(|| {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("..").join(".cache").join("faces")
    });
    Some(ModelEnv { ort, det, rec, faces })
}

fn skip(reason: &str) {
    eprintln!("SKIP model test: {reason}");
}

#[test]
fn model_learning_matching_and_validation() {
    let Some(env) = model_env() else {
        skip("set BOSS_DETECTOR_ORT_DLL, BOSS_DETECTOR_DET_MODEL, BOSS_DETECTOR_REC_MODEL");
        return;
    };
    if !env.faces.join("barack_obama/00.jpg").is_file() {
        skip(&format!("no public-domain portraits under {}", env.faces.display()));
        return;
    }
    init_ort(&env.ort).expect("onnxruntime DLL should load");
    let cfg = MatchConfig::default();
    let mut engine = FaceEngine::new(&env.det, &env.rec, 640, 2).expect("models should load");

    let read = |rel: &str| std::fs::read(env.faces.join(rel)).expect("portrait file");
    let obama = learn_photo(&read("barack_obama/00.jpg"), &mut engine, &cfg).expect("learn obama/00");
    let obama2 = learn_photo(&read("barack_obama/04.jpg"), &mut engine, &cfg).expect("learn obama/04");
    let clinton = learn_photo(&read("bill_clinton/00.jpg"), &mut engine, &cfg).expect("learn clinton/00");

    assert_eq!(obama.embedding.len(), 512);
    let norm = obama.embedding.iter().map(|x| x * x).sum::<f32>().sqrt();
    assert!((norm - 1.0).abs() < 1e-3, "embedding must be L2-normalized, norm={norm}");
    assert_eq!(obama.aligned.len(), ALIGNED_SIZE * ALIGNED_SIZE * 3);
    let (tw, th, _thumb) = boss_core::imgutil::decode_jpeg_rgb(&obama.thumbnail_jpeg).expect("thumbnail jpeg");
    assert_eq!((tw, th), (112, 112), "112x112 thumbnail");
    assert_eq!(obama.quality.warnings, Vec::<QualityWarning>::new(), "good portrait should have no warning: {:?}", obama.quality);
    assert!(obama.quality.face_px > 80.0);

    let same = cosine(&obama.embedding, &obama2.embedding);
    let diff = cosine(&obama.embedding, &clinton.embedding);
    eprintln!("similarity same-person={same:.4} different-person={diff:.4}");
    assert!(same > cfg.balanced, "same person {same} should be above balanced threshold {}", cfg.balanced);
    assert!(same > diff + 0.2, "same-person {same} vs different-person {diff}");
    assert!(diff < cfg.loose, "different person {diff} should be below loose threshold {}", cfg.loose);

    // --- photo validation ---
    // No face: flat image.
    let img = image::RgbImage::from_pixel(320, 240, image::Rgb([128, 128, 128]));
    let mut png = Vec::new();
    image::DynamicImage::ImageRgb8(img)
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    assert!(matches!(learn_photo(&png, &mut engine, &cfg), Err(CoreError::NoFace)), "flat image has no face");
    // Multiple faces: barack_obama/01.jpg is a group photo (the calibration sample counted 23 faces).
    match learn_photo(&read("barack_obama/01.jpg"), &mut engine, &cfg) {
        Err(CoreError::MultipleFaces { count }) => assert!(count >= 2),
        other => panic!("expected MultipleFaces, got {other:?}"),
    }
    // Size limit (checked before decoding).
    let too_big = vec![0u8; MAX_PHOTO_BYTES + 1];
    match learn_photo(&too_big, &mut engine, &cfg) {
        Err(CoreError::PhotoTooLarge { bytes, limit }) => {
            assert!(bytes > MAX_PHOTO_BYTES, "bytes={bytes}");
            assert_eq!(limit, MAX_PHOTO_BYTES);
        }
        other => panic!("expected PhotoTooLarge, got {other:?}"),
    }
    // Invalid bytes and unsupported format.
    match learn_photo(b"definitely not an image", &mut engine, &cfg) {
        Err(CoreError::InvalidPhoto { .. }) => {}
        other => panic!("expected InvalidPhoto, got {other:?}"),
    }

    // --- model error reporting ---
    match FaceEngine::new(Path::new("Z:/no-such-dir/det.onnx"), &env.rec, 640, 2) {
        Err(CoreError::Model { path, detail }) => {
            assert!(path.contains("det.onnx"), "{path}");
            assert!(detail.contains("not found"), "{detail}");
        }
        other => panic!("expected CoreError::Model for missing model, got {}", describe(other)),
    }
    let bad_model = std::env::temp_dir().join(format!("boss-core-bad-model-{}.onnx", std::process::id()));
    std::fs::write(&bad_model, b"this is not an onnx model").unwrap();
    match FaceEngine::new(&bad_model, &env.rec, 640, 2) {
        Err(CoreError::Model { path, .. }) => assert!(path.contains("bad-model")),
        other => panic!("expected CoreError::Model for corrupt model, got {}", describe(other)),
    }
    let _ = std::fs::remove_file(&bad_model);
}

fn describe(r: boss_core::Result<FaceEngine>) -> String {
    match r {
        Ok(_) => "Ok(FaceEngine)".into(),
        Err(e) => format!("{e}"),
    }
}

/// Build a 640x480 frame from a portrait, preserving aspect ratio with black borders (centered).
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

#[test]
fn model_engine_alert_end_to_end_with_mock_camera() {
    let Some(env) = model_env() else {
        skip("set BOSS_DETECTOR_ORT_DLL, BOSS_DETECTOR_DET_MODEL, BOSS_DETECTOR_REC_MODEL");
        return;
    };
    if !env.faces.join("barack_obama/00.jpg").is_file() {
        skip(&format!("no public-domain portraits under {}", env.faces.display()));
        return;
    }
    init_ort(&env.ort).expect("onnxruntime DLL should load");
    let cfg = MatchConfig::default();
    let bytes = std::fs::read(env.faces.join("barack_obama/00.jpg")).unwrap();
    let mut engine = FaceEngine::new(&env.det, &env.rec, 640, 2).expect("models should load");
    let photo = learn_photo(&bytes, &mut engine, &cfg).expect("learn photo");
    drop(engine);

    let (pw, ph, prgb) = boss_core::imgutil::decode_photo_rgb(&bytes).unwrap();
    let frame_rgb = fit_frame(&prgb, pw, ph, 640, 480);
    let handle = boss_core::camera::SharedFrameHandle::new(Frame::from_rgb24(640, 480, frame_rgb));
    let camera_factory: CameraFactory = Box::new(move || {
        Ok(Box::new(boss_core::camera::SharedFrameSource::new("mock camera", handle.clone())) as Box<dyn FrameSource>)
    });
    let det = env.det.clone();
    let rec = env.rec.clone();
    let analyzer_factory: AnalyzerFactory = Box::new(move || {
        Box::new(ModelAnalyzer::new(det.clone(), rec.clone(), 640, 1, &MatchConfig::default()))
    });
    let mut tuning = EngineTuning::default();
    tuning.scan_duration_ms = 400;
    tuning.active_exit_after_ms = 200;
    tuning.deep_idle_enter_after_ms = 5_000;
    tuning.heartbeat_ms = 300;
    tuning.idle_fps = 10.0;
    tuning.deep_idle_fps = 10.0;
    tuning.active_capture_fps = 15.0;
    tuning.inference_fps = 10.0;
    tuning.frame_wait_ms = 5;
    tuning.stall_timeout_ms = 2_000;
    tuning.intra_threads = 1;
    tuning.det_size = 640;
    let config = EngineConfig { tuning, match_cfg: cfg.clone(), camera_factory, analyzer_factory };
    let mut profile = Profile::new("TestBoss", profile::now_unix_ms());
    profile.add_photo(&photo, profile::now_unix_ms()).unwrap();
    let (tx, rx) = mpsc::channel::<CoreEvent>();
    let mut engine = Engine::start(config, profile, Settings::default(), move |e| {
        let _ = tx.send(e);
    })
    .expect("engine starts");

    let deadline = Instant::now() + Duration::from_secs(25);
    let mut connected = false;
    let mut alert: Option<(String, f32)> = None;
    while Instant::now() < deadline && alert.is_none() {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(CoreEvent::CameraStatusChanged(s)) if s.is_connected() => connected = true,
            Ok(CoreEvent::AlertTriggered { profile_name, similarity, .. }) => alert = Some((profile_name, similarity)),
            Ok(CoreEvent::EngineError { detail }) => eprintln!("engine error: {detail}"),
            Ok(_) => {}
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    engine.stop();
    engine.shutdown();
    assert!(connected, "camera status Connected should be emitted");
    let (name, sim) = alert.expect("enrolled person in the mock camera frame must trigger AlertTriggered");
    assert_eq!(name, "TestBoss");
    assert!(sim > cfg.balanced, "alert similarity {sim} should exceed balanced threshold {}", cfg.balanced);
    eprintln!("end-to-end alert: profile={name} similarity={sim:.4}");
}
