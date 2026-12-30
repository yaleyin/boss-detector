//! Camera service: device enumeration, status classification, frame source abstraction and direct
//! DirectShow capture (see [`crate::dshow`]).
//!
//! Enumeration never opens the camera (LED stays off). Virtual devices such as the CVTE
//! `Sharing Camera` (symbolic link starting with `\\?\root#`) are always skipped; the first physical
//! device (C920 or BRIO) is selected. Capture uses DirectShow directly: the `nokhwa` wrapper failed
//! with 0x80070005 and could not classify errors on the development machine.

use crate::dshow;
use std::collections::VecDeque;
use std::time::Duration;

/// Camera / Media Foundation errors, classified for UI messages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CameraError {
    /// No capture device is present.
    NoCamera,
    /// Windows denied access (privacy setting or another process / integrity level).
    AccessDenied { context: String, hresult: u32 },
    /// The device is held by another process or preempted.
    Busy { context: String, hresult: u32 },
    /// The requested device no longer exists.
    NotFound { context: String, hresult: u32 },
    /// The requested media format is not supported.
    UnsupportedFormat { context: String, hresult: u32 },
    /// The device was unplugged / invalidated while streaming.
    DeviceLost { context: String, hresult: Option<u32> },
    /// No frame arrived within the wait timeout.
    Timeout { context: String },
    /// Anything else.
    Other { context: String, hresult: Option<u32>, message: String },
}

impl CameraError {
    /// Short machine-friendly kind name.
    pub fn kind(&self) -> &'static str {
        match self {
            CameraError::NoCamera => "NoCamera",
            CameraError::AccessDenied { .. } => "AccessDenied",
            CameraError::Busy { .. } => "Busy",
            CameraError::NotFound { .. } => "NotFound",
            CameraError::UnsupportedFormat { .. } => "UnsupportedFormat",
            CameraError::DeviceLost { .. } => "DeviceLost",
            CameraError::Timeout { .. } => "Timeout",
            CameraError::Other { .. } => "Other",
        }
    }
    /// Human-readable detail (never contains image data).
    pub fn detail(&self) -> String {
        match self {
            CameraError::NoCamera => "no video capture device".into(),
            CameraError::AccessDenied { context, hresult } => format!("{context}: E_ACCESSDENIED (0x{hresult:08X})"),
            CameraError::Busy { context, hresult } => format!("{context}: device busy (0x{hresult:08X})"),
            CameraError::NotFound { context, hresult } => format!("{context}: device not found (0x{hresult:08X})"),
            CameraError::UnsupportedFormat { context, hresult } => {
                format!("{context}: unsupported format/media type (0x{hresult:08X})")
            }
            CameraError::DeviceLost { context, hresult } => {
                format!("{context}: device lost ({:?})", hresult.map(|h| format!("0x{h:08X}")))
            }
            CameraError::Timeout { context } => format!("{context}: timeout waiting for a frame"),
            CameraError::Other { context, hresult, message } => {
                format!("{context}: {:?} {message}", hresult.map(|h| format!("0x{h:08X}")))
            }
        }
    }
}

impl std::fmt::Display for CameraError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.detail())
    }
}

impl std::error::Error for CameraError {}

/// Camera status surfaced to the UI (`camera-status-changed`). Serializes as
/// `{"state":"connected","name":"..."}` / `{"state":"no_camera"}` / `{"state":"busy"}` /
/// `{"state":"access_denied"}` / `{"state":"error","message":"..."}`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum CameraStatus {
    /// A physical camera is present / opened.
    Connected { name: String },
    /// No physical camera is present.
    NoCamera,
    /// The camera is held by another application.
    Busy,
    /// Windows denied camera access.
    AccessDenied,
    /// Other failure (message is safe to show, never contains image data).
    Error { message: String },
}

impl CameraStatus {
    /// Map a [`CameraError`] to the UI-facing status.
    pub fn from_error(e: &CameraError) -> Self {
        match e {
            CameraError::NoCamera | CameraError::NotFound { .. } => CameraStatus::NoCamera,
            CameraError::AccessDenied { .. } => CameraStatus::AccessDenied,
            CameraError::Busy { .. } => CameraStatus::Busy,
            other => CameraStatus::Error { message: other.detail() },
        }
    }
    /// True for `Connected`.
    pub fn is_connected(&self) -> bool {
        matches!(self, CameraStatus::Connected { .. })
    }
}

impl std::fmt::Display for CameraStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CameraStatus::Connected { name } => write!(f, "Connected({name})"),
            CameraStatus::NoCamera => f.write_str("NoCamera"),
            CameraStatus::Busy => f.write_str("Busy"),
            CameraStatus::AccessDenied => f.write_str("AccessDenied"),
            CameraStatus::Error { message } => write!(f, "Error({message})"),
        }
    }
}

/// One enumerated capture device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CameraInfo {
    /// Index used to open the device.
    pub index: usize,
    /// Friendly name (e.g. `HD Pro Webcam C920`, `Logitech BRIO`).
    pub name: String,
    /// Media Foundation symbolic link.
    pub symbolic_link: String,
    /// True for virtual cameras that must not be selected (e.g. `Sharing Camera`).
    pub is_virtual: bool,
}

/// Virtual-device heuristic: the machine has a `Sharing Camera` (CVTE virtual camera) occupying an index;
/// its DirectShow display name contains `root#image`, and software cameras use `@device:sw:`.
pub fn is_virtual_device(name: &str, device_path: &str) -> bool {
    let n = name.to_ascii_lowercase();
    let l = device_path.to_ascii_lowercase();
    n.contains("sharing camera")
        || n.contains("virtual")
        || l.contains("root#image")
        || l.contains("\\?\\root#")
        || l.contains("@device:sw:")
}

/// Enumerate DirectShow video capture devices without opening any of them.
pub fn list_cameras() -> Result<Vec<CameraInfo>, CameraError> {
    let devices = dshow::list_devices()?;
    Ok(devices
        .into_iter()
        .map(|d| {
            let is_virtual = is_virtual_device(&d.name, &d.path);
            CameraInfo { index: d.index, name: d.name, symbolic_link: d.path, is_virtual }
        })
        .collect())
}

/// Pick the first physical (non-virtual) camera.
pub fn pick_first_physical(devices: &[CameraInfo]) -> Option<&CameraInfo> {
    devices.iter().find(|d| !d.is_virtual)
}

/// Status probe used by the start page: enumerates only, never opens the camera.
pub fn probe_camera_status() -> CameraStatus {
    match list_cameras() {
        Ok(devices) => match pick_first_physical(&devices) {
            Some(d) => CameraStatus::Connected { name: d.name.clone() },
            None => CameraStatus::NoCamera,
        },
        Err(e) => CameraStatus::from_error(&e),
    }
}

/// Frame pixel layout produced by a [`FrameSource`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PixelFormat {
    /// Packed R,G,B bytes (3 bytes per pixel).
    Rgb24,
    /// 32-bit B,G,R,X (Media Foundation `MFVideoFormat_RGB32`).
    Bgrx32,
}

/// One captured frame.
#[derive(Debug, Clone)]
pub struct Frame {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Bytes per row in `data`.
    pub stride: usize,
    /// Pixel layout of `data`.
    pub format: PixelFormat,
    /// Raw pixels.
    pub data: Vec<u8>,
    /// Device timestamp in 100 ns units (0 for synthetic frames).
    pub ts_100ns: i64,
}

impl Frame {
    /// Build a packed RGB24 frame from an existing buffer.
    pub fn from_rgb24(width: u32, height: u32, data: Vec<u8>) -> Self {
        Self { width, height, stride: width as usize * 3, format: PixelFormat::Rgb24, data, ts_100ns: 0 }
    }
    /// Consume the frame and return packed RGB24, reusing the buffer without an extra copy when the
    /// frame is already RGB24 (the DirectShow capture path produces RGB24).
    pub fn into_rgb24(self) -> Vec<u8> {
        match self.format {
            PixelFormat::Rgb24 => self.data,
            PixelFormat::Bgrx32 => self.to_rgb24(),
        }
    }

    /// Convert the frame to packed RGB24.
    pub fn to_rgb24(&self) -> Vec<u8> {
        match self.format {
            PixelFormat::Rgb24 => self.data.clone(),
            PixelFormat::Bgrx32 => {
                let w = self.width as usize;
                let h = self.height as usize;
                let mut out = Vec::with_capacity(w * h * 3);
                for y in 0..h {
                    let row_start = y * self.stride;
                    if row_start + w * 4 > self.data.len() {
                        break;
                    }
                    let row = &self.data[row_start..row_start + w * 4];
                    for x in 0..w {
                        out.push(row[x * 4 + 2]);
                        out.push(row[x * 4 + 1]);
                        out.push(row[x * 4]);
                    }
                }
                out
            }
        }
    }
}

/// Source of camera frames. Implemented by direct Media Foundation capture and by test mocks.
pub trait FrameSource {
    /// Friendly device name (for status events).
    fn device_name(&self) -> String;
    /// Wait at most `timeout` for a frame. Only one read is outstanding at a time, so no unbounded queue
    /// accumulates: when the consumer is slow, frames are not buffered without limit.
    fn next_frame(&mut self, timeout: Duration) -> Result<Frame, CameraError>;
    /// Flush the capture pipeline (optional).
    fn flush(&mut self) {}
}

/// Open the first physical camera with DirectShow at the requested size and frame rate.
///
/// Capture 1280x720 (MJPEG preferred, then RGB24, then YUY2; see `dshow`); fall back to 640x480 only if
/// 720p proves unstable on the host.
pub fn open_first_camera(width: u32, height: u32, fps: u32) -> Result<Box<dyn FrameSource>, CameraError> {
    let devices = list_cameras()?;
    let dev = pick_first_physical(&devices).ok_or(CameraError::NoCamera)?;
    match dshow::DShowCamera::open(dev.index, width, height, fps) {
        Ok(cam) => Ok(Box::new(cam)),
        Err(first_err) => {
            // Cameras that cannot do the requested size (normally 1280x720) fall back to 640x480.
            if (width, height) != (640, 480) {
                if let Ok(cam) = dshow::DShowCamera::open(dev.index, 640, 480, fps) {
                    return Ok(Box::new(cam));
                }
            }
            Err(first_err)
        }
    }
}

/// Scripted item returned by [`MockFrameSource`].
#[derive(Debug, Clone)]
pub enum MockNext {
    /// A frame.
    Frame(Frame),
    /// An error.
    Error(CameraError),
}

impl MockNext {
    /// A timeout outcome.
    pub fn timeout() -> Self {
        MockNext::Error(CameraError::Timeout { context: "mock".into() })
    }
    /// A device-lost outcome.
    pub fn lost() -> Self {
        MockNext::Error(CameraError::DeviceLost { context: "mock unplugged".into(), hresult: None })
    }
}

/// Test frame source: plays a script, then repeats `fallback` forever.
pub struct MockFrameSource {
    name: String,
    script: VecDeque<MockNext>,
    fallback: MockNext,
    /// Number of `next_frame` calls (for tests).
    pub calls: u64,
}

impl MockFrameSource {
    /// Create a mock that returns `Timeout` once the script is exhausted.
    pub fn new(name: &str) -> Self {
        Self { name: name.to_string(), script: VecDeque::new(), fallback: MockNext::timeout(), calls: 0 }
    }
    /// Queue a frame to be returned next.
    pub fn push_frame(&mut self, frame: Frame) {
        self.script.push_back(MockNext::Frame(frame));
    }
    /// Queue an error to be returned next.
    pub fn push_error(&mut self, e: CameraError) {
        self.script.push_back(MockNext::Error(e));
    }
    /// Set what is returned after the script is exhausted.
    pub fn set_fallback(&mut self, next: MockNext) {
        self.fallback = next;
    }
}

impl FrameSource for MockFrameSource {
    fn device_name(&self) -> String {
        self.name.clone()
    }
    fn next_frame(&mut self, _timeout: Duration) -> Result<Frame, CameraError> {
        self.calls += 1;
        match self.script.pop_front().unwrap_or_else(|| self.fallback.clone()) {
            MockNext::Frame(f) => Ok(f),
            MockNext::Error(e) => Err(e),
        }
    }
}

/// Shared state for [`SharedFrameSource`] (lets tests change the frame or inject an error at runtime).
#[derive(Clone)]
pub struct SharedFrameHandle {
    frame: std::sync::Arc<std::sync::Mutex<Frame>>,
    error: std::sync::Arc<std::sync::Mutex<Option<CameraError>>>,
}

impl SharedFrameHandle {
    /// Create a handle whose current frame is `frame` and with no error.
    pub fn new(frame: Frame) -> Self {
        Self {
            frame: std::sync::Arc::new(std::sync::Mutex::new(frame)),
            error: std::sync::Arc::new(std::sync::Mutex::new(None)),
        }
    }
    /// Replace the frame returned by all sources sharing this handle.
    pub fn set_frame(&self, frame: Frame) {
        *self.frame.lock().unwrap_or_else(|e| e.into_inner()) = frame;
    }
    /// Set (or clear) the error returned by all sources sharing this handle.
    pub fn set_error(&self, error: Option<CameraError>) {
        *self.error.lock().unwrap_or_else(|e| e.into_inner()) = error;
    }
}

/// Mock frame source backed by a [`SharedFrameHandle`]: returns the handle's current frame or error.
pub struct SharedFrameSource {
    name: String,
    handle: SharedFrameHandle,
    /// Number of `next_frame` calls.
    pub calls: u64,
}

impl SharedFrameSource {
    /// Create a source sharing `handle`.
    pub fn new(name: &str, handle: SharedFrameHandle) -> Self {
        Self { name: name.to_string(), handle, calls: 0 }
    }
}

impl FrameSource for SharedFrameSource {
    fn device_name(&self) -> String {
        self.name.clone()
    }
    fn next_frame(&mut self, _timeout: Duration) -> Result<Frame, CameraError> {
        self.calls += 1;
        if let Some(e) = self.handle.error.lock().unwrap_or_else(|e| e.into_inner()).clone() {
            return Err(e);
        }
        Ok(self.handle.frame.lock().unwrap_or_else(|e| e.into_inner()).clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn virtual_devices_are_skipped() {
        let devs = vec![
            CameraInfo { index: 0, name: "Sharing Camera".into(), symbolic_link: "\\\\?\\root#image#0000#".into(), is_virtual: true },
            CameraInfo { index: 1, name: "HD Pro Webcam C920".into(), symbolic_link: "\\\\?\\usb#vid_046d&pid_082d".into(), is_virtual: false },
        ];
        assert_eq!(pick_first_physical(&devs).unwrap().name, "HD Pro Webcam C920");
        assert!(is_virtual_device("Sharing Camera", "@device:pnp:\\\\?\\usb#x"));
        assert!(is_virtual_device("Whatever", "@device:pnp:\\\\?\\root#image#0000#"));
        assert!(is_virtual_device("OBS Virtual Camera", "@device:sw:{65e8773d}"));
        assert!(!is_virtual_device("Logitech BRIO", "@device:pnp:\\\\?\\usb#vid_046d&pid_085e&mi_00#6"));
        assert!(pick_first_physical(&devs[..1]).is_none());
    }

    #[test]
    fn status_classification() {
        assert_eq!(CameraStatus::from_error(&CameraError::NoCamera), CameraStatus::NoCamera);
        assert_eq!(
            CameraStatus::from_error(&CameraError::AccessDenied { context: "x".into(), hresult: 0x80070005 }),
            CameraStatus::AccessDenied
        );
        assert_eq!(
            CameraStatus::from_error(&CameraError::Busy { context: "x".into(), hresult: 0x80070490 }),
            CameraStatus::Busy
        );
        assert!(matches!(
            CameraStatus::from_error(&CameraError::DeviceLost { context: "x".into(), hresult: None }),
            CameraStatus::Error { .. }
        ));
    }

    #[test]
    fn rgb32_frame_converts_to_rgb24() {
        // 2x2 BGRX pixels: (B,G,R,X).
        let data = vec![1u8, 2, 3, 0, 4, 5, 6, 0, 7, 8, 9, 0, 10, 11, 12, 0];
        let f = Frame { width: 2, height: 2, stride: 8, format: PixelFormat::Bgrx32, data, ts_100ns: 0 };
        assert_eq!(f.to_rgb24(), vec![3u8, 2, 1, 6, 5, 4, 9, 8, 7, 12, 11, 10]);
        let rgb = Frame::from_rgb24(2, 2, vec![3, 2, 1, 6, 5, 4, 9, 8, 7, 12, 11, 10]);
        assert_eq!(rgb.to_rgb24(), vec![3u8, 2, 1, 6, 5, 4, 9, 8, 7, 12, 11, 10]);
    }

    #[test]
    fn mock_source_plays_script_then_fallback() {
        let mut m = MockFrameSource::new("mock");
        m.set_fallback(MockNext::Frame(Frame::from_rgb24(2, 1, vec![1, 2, 3, 4, 5, 6])));
        m.push_error(CameraError::DeviceLost { context: "mock unplugged".into(), hresult: None });
        assert!(m.next_frame(Duration::from_millis(1)).is_err());
        assert!(m.next_frame(Duration::from_millis(1)).is_ok());
        assert!(m.next_frame(Duration::from_millis(1)).is_ok());
        assert_eq!(m.calls, 3);
    }
}
