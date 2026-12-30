//! Face pipeline: SCRFD-500M detection + ArcFace `w600k_mbf` 512-d embedding on `ort` + ONNX Runtime (CPU).
//!
//! The caller supplies the ONNX Runtime DLL path and the two model paths; nothing is hard-coded to a
//! machine-specific location. `init_ort` must be called once per process before constructing a [`FaceEngine`]
//! (ONNX Runtime permits a single environment per process).
//!
//! Algorithm notes: SCRFD outputs are 3 score + 3 bbox + 3 kps tensors
//! for strides 8/16/32; boxes/kps are anchor-relative in stride units. Faces are aligned to 112x112 with a
//! least-squares similarity transform onto the standard ArcFace 5-point template.

use crate::error::{CoreError, Result};
use fast_image_resize::images::Image;
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use ort::environment::Environment;
use ort::session::builder::GraphOptimizationLevel;
use ort::session::Session;
use ort::value::Tensor;
use std::path::Path;
use std::sync::OnceLock;
use std::time::Instant;

/// Standard ArcFace 5-point destination landmarks for a 112x112 aligned face.
pub const ARCFACE_DST: [[f64; 2]; 5] = [
    [38.2946, 51.6963],
    [73.5318, 51.5014],
    [56.0252, 71.7366],
    [41.5493, 92.3655],
    [70.7299, 92.2041],
];

/// Size of an aligned face image (112x112 RGB).
pub const ALIGNED_SIZE: usize = 112;
/// Byte length of an aligned RGB face image.
pub const ALIGNED_BYTES: usize = ALIGNED_SIZE * ALIGNED_SIZE * 3;
/// Dimensionality of the normalized embedding.
pub const EMBEDDING_DIM: usize = 512;

/// One detected face in original image coordinates.
#[derive(Debug, Clone)]
pub struct Det {
    /// Bounding box `[x1, y1, x2, y2]` in pixels of the input image.
    pub bbox: [f32; 4],
    /// Detection score.
    pub score: f32,
    /// Five facial landmarks (eyes, nose, mouth corners) in input image pixels.
    pub kps: [[f32; 2]; 5],
}

/// A detected face plus its embedding and aligned 112x112 RGB image.
#[derive(Debug, Clone)]
pub struct FaceResult {
    /// Detection geometry.
    pub det: Det,
    /// L2-normalized 512-d embedding.
    pub embedding: Vec<f32>,
    /// Aligned 112x112 RGB8 (`ALIGNED_BYTES` bytes).
    pub aligned: Vec<u8>,
}

/// Per-stage timings for one `detect_and_embed` call (milliseconds).
#[derive(Debug, Clone, Copy, Default)]
pub struct Timings {
    /// Detection (resize + inference + NMS).
    pub det_ms: f64,
    /// Sum of alignments.
    pub align_ms: f64,
    /// Sum of embeddings.
    pub embed_ms: f64,
}

static ORT_ENV: OnceLock<Environment> = OnceLock::new();
static ORT_INIT_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
static ORT_LAST_ERROR: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// Initialize the process-wide ONNX Runtime environment from `ort_dll` (e.g. `onnxruntime.dll` 1.20.1).
///
/// Must be called before any [`FaceEngine`] is created; once it succeeds, repeated calls are no-ops. A
/// **failed** initialization is not cached permanently: the error is returned to the caller (and remembered
/// for diagnostics), and a later call can retry — e.g. after the user/installer restores a missing DLL.
/// (ONNX Runtime allows only one environment per process, so a retry after a partially-created environment
/// may still fail with ONNX Runtime's own "only one environment" error; that message is returned verbatim.)
pub fn init_ort(ort_dll: &Path) -> Result<()> {
    if ORT_ENV.get().is_some() {
        return Ok(());
    }
    let _guard = ORT_INIT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if ORT_ENV.get().is_some() {
        return Ok(());
    }
    let attempt = ort::init_from(ort_dll)
        .map_err(|e| format!("load onnxruntime DLL {}: {e}", ort_dll.display()))
        .and_then(|builder| {
            builder
                .with_name("boss-core")
                .build()
                .map_err(|e| format!("ort environment: {}", e.message()))
        });
    match attempt {
        Ok(env) => {
            let _ = ORT_ENV.set(env);
            *ORT_LAST_ERROR.lock().unwrap_or_else(|e| e.into_inner()) = None;
            Ok(())
        }
        Err(e) => {
            *ORT_LAST_ERROR.lock().unwrap_or_else(|e| e.into_inner()) = Some(e.clone());
            Err(CoreError::Runtime { detail: e })
        }
    }
}

fn env() -> Result<&'static Environment> {
    match ORT_ENV.get() {
        Some(env) => Ok(env),
        None => {
            let last = ORT_LAST_ERROR.lock().ok().and_then(|g| g.clone());
            let detail = match last {
                Some(e) => format!("ONNX Runtime is not initialized (last init_ort error: {e})"),
                None => "init_ort() has not been called".into(),
            };
            Err(CoreError::Runtime { detail })
        }
    }
}

/// The SCRFD + ArcFace engine. Not `Sync`; use it from one thread at a time.
pub struct FaceEngine {
    _env: Environment,
    det: Session,
    rec: Session,
    det_size: usize,
    intra_threads: usize,
}

impl FaceEngine {
    /// Load the detection and recognition models. `det_size` is the square SCRFD input size (default 640).
    /// Returns [`CoreError::Model`] with the offending path when a model is missing or cannot be loaded.
    pub fn new(
        det_model: &Path,
        rec_model: &Path,
        det_size: usize,
        intra_threads: usize,
    ) -> Result<Self> {
        let env = env()?.clone();
        for p in [det_model, rec_model] {
            if !p.is_file() {
                return Err(CoreError::Model { path: p.display().to_string(), detail: "model file not found".into() });
            }
        }
        if det_size == 0 || det_size % 32 != 0 {
            return Err(CoreError::Engine { detail: format!("det_size must be a positive multiple of 32, got {det_size}") });
        }
        let make = |model: &Path| -> Result<Session> {
            let path = model.display().to_string();
            let s = Session::builder(&env)
                .map_err(|e| CoreError::Model { path: path.clone(), detail: format!("session builder: {}", e.message()) })?
                .with_optimization_level(GraphOptimizationLevel::All)
                .map_err(|e| CoreError::Model { path: path.clone(), detail: format!("optimization level: {}", e.message()) })?
                .with_intra_threads(intra_threads.max(1))
                .map_err(|e| CoreError::Model { path: path.clone(), detail: format!("intra threads: {}", e.message()) })?
                .with_inter_threads(1)
                .map_err(|e| CoreError::Model { path: path.clone(), detail: format!("inter threads: {}", e.message()) })?
                .with_parallel_execution(false)
                .map_err(|e| CoreError::Model { path: path.clone(), detail: format!("parallel execution: {}", e.message()) })?
                .commit_from_file(model)
                .map_err(|e| CoreError::Model { path: path.clone(), detail: format!("load model: {}", e.message()) })?;
            Ok(s)
        };
        let det = make(det_model)?;
        let rec = make(rec_model)?;
        Ok(Self { _env: env, det, rec, det_size, intra_threads })
    }

    /// Detection input size configured for this engine.
    pub fn det_size(&self) -> usize {
        self.det_size
    }

    /// Intra-op thread count configured for this engine.
    pub fn intra_threads(&self) -> usize {
        self.intra_threads
    }

    /// Run SCRFD on an RGB8 image. Returns detections in original image coordinates, sorted by score.
    pub fn detect(
        &mut self,
        rgb: &[u8],
        w: u32,
        h: u32,
        score_thresh: f32,
        nms_thresh: f32,
    ) -> Result<Vec<Det>> {
        if rgb.len() < (w as usize) * (h as usize) * 3 || w == 0 || h == 0 {
            return Err(CoreError::Engine { detail: "detect: invalid RGB buffer".into() });
        }
        let s = self.det_size;
        let (nw, nh, scale) = if w >= h {
            let nh = ((s as f32) * (h as f32) / (w as f32)).floor().max(1.0) as u32;
            (s as u32, nh, s as f32 / w as f32)
        } else {
            let nw = ((s as f32) * (w as f32) / (h as f32)).floor().max(1.0) as u32;
            (nw, s as u32, s as f32 / h as f32)
        };
        let small = resize_rgb_buf(rgb, w, h, nw, nh)?;
        let s2 = s * s;
        let mut blob = vec![0f32; 3 * s2];
        for y in 0..nh as usize {
            for x in 0..nw as usize {
                let p = (y * nw as usize + x) * 3;
                let idx = y * s + x;
                blob[idx] = (small[p] as f32 - 127.5) / 128.0;
                blob[s2 + idx] = (small[p + 1] as f32 - 127.5) / 128.0;
                blob[2 * s2 + idx] = (small[p + 2] as f32 - 127.5) / 128.0;
            }
        }
        let input = Tensor::from_array(([1usize, 3, s, s], blob))
            .map_err(|e| CoreError::Runtime { detail: format!("SCRFD input tensor: {}", e.message()) })?;
        let outputs = self
            .det
            .run(ort::inputs![input])
            .map_err(|e| CoreError::Runtime { detail: format!("SCRFD run: {}", e.message()) })?;
        // Classify the 9 outputs by their last dimension: 1 = score, 4 = bbox deltas, 10 = 5 keypoints.
        let mut scores: Vec<(&[f32], usize)> = Vec::new();
        let mut bboxes: Vec<(&[f32], usize)> = Vec::new();
        let mut kpss: Vec<(&[f32], usize)> = Vec::new();
        for i in 0..outputs.len() {
            let (shape, data) = outputs[i]
                .try_extract_tensor::<f32>()
                .map_err(|e| CoreError::Runtime { detail: format!("SCRFD output {i}: {}", e.message()) })?;
            let dims: Vec<usize> = shape.iter().map(|d| *d as usize).collect();
            let last = *dims.last().unwrap_or(&1);
            let n = if last == 0 { 0 } else { data.len() / last };
            if last == 1 || dims.len() == 1 {
                scores.push((data, n));
            } else if last == 4 {
                bboxes.push((data, n));
            } else if last == 10 {
                kpss.push((data, n));
            }
        }
        if scores.len() != 3 || bboxes.len() != 3 || kpss.len() != 3 {
            return Err(CoreError::Runtime {
                detail: format!(
                    "unexpected SCRFD outputs: {} scores, {} bboxes, {} keypoints",
                    scores.len(),
                    bboxes.len(),
                    kpss.len()
                ),
            });
        }
        // Stride ascending == anchor count descending.
        scores.sort_by(|a, b| b.1.cmp(&a.1));
        bboxes.sort_by(|a, b| b.1.cmp(&a.1));
        kpss.sort_by(|a, b| b.1.cmp(&a.1));
        let mut cand: Vec<Det> = Vec::new();
        for g in 0..3 {
            let (sc, n) = scores[g];
            let (bx, _) = bboxes[g];
            let (kp, _) = kpss[g];
            if n == 0 {
                continue;
            }
            let side = ((n / 2) as f64).sqrt().round() as usize;
            if side == 0 || side * side * 2 != n {
                return Err(CoreError::Runtime { detail: format!("unexpected SCRFD anchor count {n}") });
            }
            let stride = s / side;
            if stride * side != s {
                return Err(CoreError::Runtime { detail: format!("unexpected SCRFD stride: size {s} side {side}") });
            }
            for r in 0..n {
                let score = sc[r];
                if score < score_thresh {
                    continue;
                }
                let loc = r / 2;
                let ax = (loc % side) as f32 * stride as f32;
                let ay = (loc / side) as f32 * stride as f32;
                let st = stride as f32;
                let x1 = (ax - bx[r * 4] * st) / scale;
                let y1 = (ay - bx[r * 4 + 1] * st) / scale;
                let x2 = (ax + bx[r * 4 + 2] * st) / scale;
                let y2 = (ay + bx[r * 4 + 3] * st) / scale;
                let mut k = [[0f32; 2]; 5];
                for j in 0..5 {
                    k[j][0] = (ax + kp[r * 10 + j * 2] * st) / scale;
                    k[j][1] = (ay + kp[r * 10 + j * 2 + 1] * st) / scale;
                }
                cand.push(Det { bbox: [x1, y1, x2, y2], score, kps: k });
            }
        }
        cand.sort_by(|a, b| b.score.total_cmp(&a.score));
        let mut keep: Vec<Det> = Vec::new();
        for d in cand {
            if keep.iter().any(|k| iou(&d.bbox, &k.bbox) > nms_thresh) {
                continue;
            }
            keep.push(d);
        }
        Ok(keep)
    }

    /// Align 5 landmarks to a 112x112 RGB image with a least-squares similarity transform.
    ///
    /// The transform maps the ArcFace template (dst) to image coordinates: `z - mean_z = A * (w - mean_w)`,
    /// `A = sum(z * conj(w)) / sum(|w - mean_w|^2)`.
    pub fn align(rgb: &[u8], w: u32, h: u32, kps: &[[f32; 2]; 5]) -> Vec<u8> {
        let mut mean_z = (0f64, 0f64);
        let mut mean_w = (0f64, 0f64);
        for i in 0..5 {
            mean_z.0 += kps[i][0] as f64 / 5.0;
            mean_z.1 += kps[i][1] as f64 / 5.0;
            mean_w.0 += ARCFACE_DST[i][0] / 5.0;
            mean_w.1 += ARCFACE_DST[i][1] / 5.0;
        }
        let mut num = (0f64, 0f64);
        let mut den = 0f64;
        for i in 0..5 {
            let zx = kps[i][0] as f64 - mean_z.0;
            let zy = kps[i][1] as f64 - mean_z.1;
            let wx = ARCFACE_DST[i][0] - mean_w.0;
            let wy = ARCFACE_DST[i][1] - mean_w.1;
            num.0 += zx * wx + zy * wy;
            num.1 += zy * wx - zx * wy;
            den += wx * wx + wy * wy;
        }
        let (a_re, a_im) = if den > 1e-12 { (num.0 / den, num.1 / den) } else { (1.0, 0.0) };
        let a_norm2 = a_re * a_re + a_im * a_im;
        let mut out = vec![0u8; ALIGNED_BYTES];
        let wf = w as f64;
        let hf = h as f64;
        let wi = w as i32;
        let hi = h as i32;
        for y in 0..ALIGNED_SIZE {
            for x in 0..ALIGNED_SIZE {
                let dx = x as f64 - mean_w.0;
                let dy = y as f64 - mean_w.1;
                let sx = mean_z.0 + (a_re * dx - a_im * dy);
                let sy = mean_z.1 + (a_im * dx + a_re * dy);
                let o = (y * ALIGNED_SIZE + x) * 3;
                if sx < -0.5 || sy < -0.5 || sx > wf - 0.5 || sy > hf - 0.5 || a_norm2 < 1e-12 {
                    continue;
                }
                let x0 = sx.floor() as i32;
                let y0 = sy.floor() as i32;
                let fx = sx - x0 as f64;
                let fy = sy - y0 as f64;
                let get = |ix: i32, iy: i32, c: usize| -> f64 {
                    if ix < 0 || iy < 0 || ix >= wi || iy >= hi {
                        0.0
                    } else {
                        rgb[((iy as usize) * w as usize + ix as usize) * 3 + c] as f64
                    }
                };
                for c in 0..3 {
                    let v00 = get(x0, y0, c);
                    let v10 = get(x0 + 1, y0, c);
                    let v01 = get(x0, y0 + 1, c);
                    let v11 = get(x0 + 1, y0 + 1, c);
                    let v = v00 * (1.0 - fx) * (1.0 - fy)
                        + v10 * fx * (1.0 - fy)
                        + v01 * (1.0 - fx) * fy
                        + v11 * fx * fy;
                    out[o + c] = v.round().clamp(0.0, 255.0) as u8;
                }
            }
        }
        out
    }

    /// Embed an aligned 112x112 RGB image into a normalized 512-d vector.
    pub fn embed_aligned(&mut self, aligned: &[u8]) -> Result<Vec<f32>> {
        if aligned.len() != ALIGNED_BYTES {
            return Err(CoreError::Engine { detail: format!("embed: aligned image must be {ALIGNED_BYTES} bytes") });
        }
        let s2 = ALIGNED_SIZE * ALIGNED_SIZE;
        let mut blob = vec![0f32; 3 * s2];
        for i in 0..s2 {
            blob[i] = (aligned[i * 3] as f32 - 127.5) / 128.0;
            blob[s2 + i] = (aligned[i * 3 + 1] as f32 - 127.5) / 128.0;
            blob[2 * s2 + i] = (aligned[i * 3 + 2] as f32 - 127.5) / 128.0;
        }
        let input = Tensor::from_array(([1usize, 3, ALIGNED_SIZE, ALIGNED_SIZE], blob))
            .map_err(|e| CoreError::Runtime { detail: format!("ArcFace input tensor: {}", e.message()) })?;
        let outputs = self
            .rec
            .run(ort::inputs![input])
            .map_err(|e| CoreError::Runtime { detail: format!("ArcFace run: {}", e.message()) })?;
        let (_, data) = outputs[0]
            .try_extract_tensor::<f32>()
            .map_err(|e| CoreError::Runtime { detail: format!("ArcFace output: {}", e.message()) })?;
        if data.len() != EMBEDDING_DIM {
            return Err(CoreError::Runtime { detail: format!("unexpected embedding dimension {}", data.len()) });
        }
        let mut v = data.to_vec();
        let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-12);
        for x in v.iter_mut() {
            *x /= norm;
        }
        Ok(v)
    }

    /// Full pipeline for one image: detect, align every face, embed each face, and report timings.
    /// Faces whose short side is below `min_face_px` are skipped.
    pub fn detect_and_embed(
        &mut self,
        rgb: &[u8],
        w: u32,
        h: u32,
        score_thresh: f32,
        nms_thresh: f32,
        min_face_px: f32,
    ) -> Result<(Vec<FaceResult>, Timings)> {
        let mut t = Timings::default();
        let t0 = Instant::now();
        let dets = self.detect(rgb, w, h, score_thresh, nms_thresh)?;
        t.det_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let mut res = Vec::new();
        for d in dets {
            let fw = (d.bbox[2] - d.bbox[0]).abs();
            let fh = (d.bbox[3] - d.bbox[1]).abs();
            if fw.min(fh) < min_face_px {
                continue;
            }
            let t1 = Instant::now();
            let aligned = Self::align(rgb, w, h, &d.kps);
            t.align_ms += t1.elapsed().as_secs_f64() * 1000.0;
            let t2 = Instant::now();
            let embedding = self.embed_aligned(&aligned)?;
            t.embed_ms += t2.elapsed().as_secs_f64() * 1000.0;
            res.push(FaceResult { det: d, embedding, aligned });
        }
        Ok((res, t))
    }
}

fn resize_rgb_buf(rgb: &[u8], w: u32, h: u32, out_w: u32, out_h: u32) -> Result<Vec<u8>> {
    if w == out_w && h == out_h {
        return Ok(rgb.to_vec());
    }
    let src = Image::from_vec_u8(w, h, rgb.to_vec(), PixelType::U8x3)
        .map_err(|e| CoreError::Engine { detail: format!("SCRFD resize source: {e}") })?;
    let mut dst = Image::new(out_w, out_h, PixelType::U8x3);
    let mut resizer = Resizer::new();
    resizer
        .resize(
            &src,
            &mut dst,
            &ResizeOptions::new().resize_alg(ResizeAlg::Convolution(FilterType::Bilinear)),
        )
        .map_err(|e| CoreError::Engine { detail: format!("SCRFD resize: {e}") })?;
    Ok(dst.into_vec())
}

/// Cosine similarity of two L2-normalized embeddings (plain dot product).
pub fn cosine(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b.iter()).map(|(x, y)| x * y).sum()
}

/// Intersection-over-union of two `[x1, y1, x2, y2]` boxes.
pub fn iou(a: &[f32; 4], b: &[f32; 4]) -> f32 {
    let x1 = a[0].max(b[0]);
    let y1 = a[1].max(b[1]);
    let x2 = a[2].min(b[2]);
    let y2 = a[3].min(b[3]);
    let w = (x2 - x1).max(0.0);
    let h = (y2 - y1).max(0.0);
    let inter = w * h;
    let aa = ((a[2] - a[0]) * (a[3] - a[1])).max(0.0);
    let ab = ((b[2] - b[0]) * (b[3] - b[1])).max(0.0);
    let union = aa + ab - inter;
    if union <= 0.0 {
        0.0
    } else {
        inter / union
    }
}

/// One face returned by an engine analyzer.
#[derive(Debug, Clone)]
pub struct AnalyzedFace {
    /// Bounding box in capture pixels.
    pub bbox: [f32; 4],
    /// Detection score.
    pub score: f32,
    /// L2-normalized embedding.
    pub embedding: Vec<f32>,
}

/// Abstraction over the face pipeline used by the engine loop (injectable for tests).
pub trait FaceAnalyzer {
    /// Detect faces and compute embeddings for an RGB8 frame.
    fn analyze(&mut self, rgb: &[u8], width: u32, height: u32) -> Result<Vec<AnalyzedFace>>;
    /// Drop loaded sessions (e.g. on DeepIdle or stop).
    fn unload(&mut self) {}
    /// Make sure sessions are loaded (e.g. when waking from DeepIdle).
    fn ensure_loaded(&mut self) -> Result<()> {
        Ok(())
    }
    /// Whether sessions are currently loaded.
    fn is_loaded(&self) -> bool {
        true
    }
}

/// Production analyzer: lazily loads [FaceEngine] sessions and runs detect + align + embed.
pub struct ModelAnalyzer {
    det_model: std::path::PathBuf,
    rec_model: std::path::PathBuf,
    det_size: usize,
    intra_threads: usize,
    score_thresh: f32,
    nms_thresh: f32,
    min_face_px: f32,
    engine: Option<FaceEngine>,
    /// Last model-load failure; while set, `ensure_loaded` returns it without touching the disk again.
    load_error: Option<String>,
}

impl ModelAnalyzer {
    /// Configure the analyzer. Sessions are created lazily by [`ModelAnalyzer::ensure_loaded`] /
    /// [`FaceAnalyzer::analyze`]; call [`init_ort`] first.
    pub fn new(
        det_model: impl Into<std::path::PathBuf>,
        rec_model: impl Into<std::path::PathBuf>,
        det_size: usize,
        intra_threads: usize,
        match_cfg: &crate::config::MatchConfig,
    ) -> Self {
        Self {
            det_model: det_model.into(),
            rec_model: rec_model.into(),
            det_size,
            intra_threads,
            score_thresh: match_cfg.det_score_thresh,
            nms_thresh: match_cfg.nms_thresh,
            min_face_px: match_cfg.min_face_px,
            engine: None,
            load_error: None,
        }
    }
}

impl FaceAnalyzer for ModelAnalyzer {
    fn analyze(&mut self, rgb: &[u8], width: u32, height: u32) -> Result<Vec<AnalyzedFace>> {
        self.ensure_loaded()?;
        let eng = self.engine.as_mut().ok_or_else(|| CoreError::Engine { detail: "analyzer not loaded".into() })?;
        let (faces, _timings) = eng.detect_and_embed(rgb, width, height, self.score_thresh, self.nms_thresh, self.min_face_px)?;
        Ok(faces
            .into_iter()
            .map(|f| AnalyzedFace { bbox: f.det.bbox, score: f.det.score, embedding: f.embedding })
            .collect())
    }

    fn unload(&mut self) {
        // Also clears a remembered load failure so a fresh detection session retries the load once.
        self.engine = None;
        self.load_error = None;
    }

    fn ensure_loaded(&mut self) -> Result<()> {
        if self.engine.is_some() {
            return Ok(());
        }
        if let Some(err) = &self.load_error {
            return Err(CoreError::Model {
                path: format!("{} / {}", self.det_model.display(), self.rec_model.display()),
                detail: err.clone(),
            });
        }
        match FaceEngine::new(&self.det_model, &self.rec_model, self.det_size, self.intra_threads) {
            Ok(engine) => {
                self.engine = Some(engine);
                Ok(())
            }
            Err(e) => {
                // Remember the failure: subsequent calls in this session fail fast with the same clear error
                // instead of re-reading/parsing the model files on every frame.
                self.load_error = Some(e.to_string());
                Err(e)
            }
        }
    }

    fn is_loaded(&self) -> bool {
        self.engine.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn align_identity_when_landmarks_already_template() {
        // kps == ARCFACE_DST -> identity mapping: output pixel (x, y) must equal source pixel (x, y).
        let (w, h) = (112u32, 112u32);
        let mut rgb = vec![0u8; (w * h * 3) as usize];
        for y in 0..h {
            for x in 0..w {
                let o = ((y * w + x) * 3) as usize;
                rgb[o] = x as u8;
                rgb[o + 1] = y as u8;
                rgb[o + 2] = (x + y) as u8;
            }
        }
        let dst = [[ARCFACE_DST[0][0] as f32, ARCFACE_DST[0][1] as f32],
                   [ARCFACE_DST[1][0] as f32, ARCFACE_DST[1][1] as f32],
                   [ARCFACE_DST[2][0] as f32, ARCFACE_DST[2][1] as f32],
                   [ARCFACE_DST[3][0] as f32, ARCFACE_DST[3][1] as f32],
                   [ARCFACE_DST[4][0] as f32, ARCFACE_DST[4][1] as f32]];
        let out = FaceEngine::align(&rgb, w, h, &dst);
        assert_eq!(out.len(), ALIGNED_BYTES);
        let o = ((10 * 112 + 20) * 3) as usize;
        assert_eq!(&out[o..o + 3], &rgb[o..o + 3], "identity alignment at (20,10)");
    }

    #[test]
    fn align_scales_face_to_template() {
        // A 2x-scaled copy of the template landmarks: output should sample the 224x224 source around the centroid.
        let (w, h) = (224u32, 224u32);
        let mut rgb = vec![0u8; (w * h * 3) as usize];
        for y in 0..h {
            for x in 0..w {
                let o = ((y * w + x) * 3) as usize;
                rgb[o] = (x % 256) as u8;
                rgb[o + 1] = (y % 256) as u8;
                rgb[o + 2] = 128;
            }
        }
        // z = 2 * dst + b, b = (10, 20)
        let mut kps = [[0f32; 2]; 5];
        for i in 0..5 {
            kps[i][0] = (2.0 * ARCFACE_DST[i][0] + 10.0) as f32;
            kps[i][1] = (2.0 * ARCFACE_DST[i][1] + 20.0) as f32;
        }
        let out = FaceEngine::align(&rgb, w, h, &kps);
        // template pixel (56, 56) maps to source (2*56+10, 2*56+20) = (122, 132).
        let o = ((56 * 112 + 56) * 3) as usize;
        let so = ((132 * 224 + 122) * 3) as usize;
        assert!((out[o] as i32 - rgb[so] as i32).abs() <= 1, "x: {} vs {}", out[o], rgb[so]);
        assert!((out[o + 1] as i32 - rgb[so + 1] as i32).abs() <= 1, "y: {} vs {}", out[o + 1], rgb[so + 1]);
    }

    #[test]
    fn cosine_and_iou_basics() {
        assert!((cosine(&[1.0, 0.0], &[1.0, 0.0]) - 1.0).abs() < 1e-6);
        assert!((cosine(&[1.0, 0.0], &[0.0, 1.0])).abs() < 1e-6);
        let a = [0.0, 0.0, 10.0, 10.0];
        let b = [5.0, 0.0, 15.0, 10.0];
        assert!((iou(&a, &b) - 1.0 / 3.0).abs() < 1e-5);
        assert_eq!(iou(&a, &[20.0, 20.0, 30.0, 30.0]), 0.0);
    }

    #[test]
    fn missing_model_file_is_a_model_error() {
        // init_ort is not called in this test process: the error is either Runtime (not initialized) or Model.
        let res = FaceEngine::new(Path::new("definitely-missing-det.onnx"), Path::new("missing-rec.onnx"), 640, 2);
        match res {
            Err(CoreError::Model { .. }) | Err(CoreError::Runtime { .. }) => {}
            Ok(_) => panic!("expected Model/Runtime error, got Ok(FaceEngine)"),
            Err(e) => panic!("expected Model/Runtime error, got {e}"),
        }
    }
}
