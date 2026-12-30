//! Missing ONNX Runtime DLL: init_ort fails with a clear Runtime error (separate process so the cached
//! ORT environment cannot affect model tests).
use boss_core::*;
use std::path::Path;

#[test]
fn missing_onnxruntime_dll_is_a_clear_runtime_error() {
    let err = init_ort(Path::new("Z:/definitely/missing/onnxruntime.dll")).unwrap_err();
    assert!(matches!(err, CoreError::Runtime { .. }), "{err}");
    assert!(err.to_string().to_lowercase().contains("onnxruntime"), "{err}");
    // Without a runtime, engine construction fails cleanly instead of panicking.
    let res = FaceEngine::new(Path::new("missing-det.onnx"), Path::new("missing-rec.onnx"), 640, 2);
    assert!(res.is_err());
}
