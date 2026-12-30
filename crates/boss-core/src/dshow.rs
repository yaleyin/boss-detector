//! DirectShow camera capture (see the crate README for the capture design).
//!
//! Design:
//! - per-thread COM RAII ([`ComGuard`]): every entry point that touches COM initializes the current thread
//!   with `CoInitializeEx(MTA)` and uninitializes on drop; `RPC_E_CHANGED_MODE` means the thread already
//!   has COM in another mode and is used as-is without uninitializing it. No process-wide OnceLock.
//! - enumeration: `ICreateDevEnum` / `CLSID_VideoInputDeviceCategory`, friendly name via the moniker's
//!   `IPropertyBag` (self-declared vtable), display name for the device path; virtual cameras are skipped
//!   by `camera::is_virtual_device`.
//! - graph: `Capture filter -> Sample Grabber (RGB24) -> Null Renderer` built with `ICaptureGraphBuilder2`;
//!   the capture pin format is forced with `IAMStreamConfig::SetFormat` (MJPEG, then RGB24, then YUY2).
//! - frames: the Sample Grabber runs in **callback mode** (`ISampleGrabberCB::BufferCB`). The callback copies
//!   each RGB24 buffer into a single bounded "latest frame" slot (a newer frame overwrites an older one) and
//!   wakes a condvar. `next_frame(timeout)` waits on that condvar with a deadline, so it always returns within
//!   `timeout` even when the device stops delivering frames; `stop()` sets a stop flag, wakes waiters and
//!   stops the graph. No blocking `GetCurrentBuffer` call is used, so Pause/Stop/Exit/shutdown cannot hang on
//!   a dead stream.
//! - device loss: `IMediaEvent` is polled for `EC_DEVICE_LOST` / `EC_ERRORABORT` / `EC_STREAM_ERROR_STOPPED`
//!   and reported as [`CameraError::DeviceLost`]; a silent stall surfaces as `Timeout` from `next_frame`
//!   (the engine's stall timeout then enters CameraLost and reconnects with back-off).

use crate::camera::{CameraError, Frame, FrameSource};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use windows::core::{BOOL, GUID, HRESULT, Interface, PCWSTR};
use windows::Win32::Foundation::{E_NOINTERFACE, RPC_E_CHANGED_MODE};
use windows::Win32::Graphics::Gdi::BITMAPINFOHEADER;
use windows::Win32::Media::DirectShow::{
    EC_DEVICE_LOST, EC_ERRORABORT, EC_STREAM_ERROR_STOPPED, IAMStreamConfig, IBaseFilter,
    ICaptureGraphBuilder2, ICreateDevEnum, IGraphBuilder, IMediaControl, IMediaEvent, PINDIR_OUTPUT,
};
use windows::Win32::Media::MediaFoundation::{
    AM_MEDIA_TYPE, CLSID_CaptureGraphBuilder2, CLSID_FilterGraph, CLSID_SystemDeviceEnum,
    CLSID_VideoInputDeviceCategory, FORMAT_VideoInfo, MEDIASUBTYPE_MJPG, MEDIASUBTYPE_RGB24,
    MEDIASUBTYPE_YUY2, MEDIATYPE_Video, PIN_CATEGORY_CAPTURE, VIDEOINFOHEADER,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IBindCtx, IEnumMoniker, IMoniker,
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::System::Variant::{VariantClear, VariantToStringAlloc, VARIANT};

const TRUE_BOOL: BOOL = BOOL(1);
const FALSE_BOOL: BOOL = BOOL(0);

const CLSID_SAMPLE_GRABBER: GUID = GUID::from_u128(0xc1f400a0_3f08_11d3_9f0b_006008039e37);
const CLSID_NULL_RENDERER: GUID = GUID::from_u128(0xc1f400a4_3f08_11d3_9f0b_006008039e37);
const IID_IUNKNOWN: GUID = GUID::from_u128(0x00000000_0000_0000_c000_000000000046);
const IID_ISAMPLE_GRABBER_CB: GUID = GUID::from_u128(0x0579154a_2b53_4994_b0d0_e773148eff85);

/// Per-thread COM apartment guard (MTA).
///
/// `CoInitializeEx` is reference-counted per thread; the guard calls `CoUninitialize` on drop only when it
/// performed the initializing call itself. If the thread already has COM in another apartment mode
/// (`RPC_E_CHANGED_MODE`) the guard succeeds without owning the uninitialization — DirectShow APIs used here
/// work from either mode.
pub struct ComGuard {
    owns: bool,
}

impl ComGuard {
    /// Initialize COM (MTA) for the current thread.
    pub fn new() -> Result<Self, CameraError> {
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr.0 == 0 || hr.0 == 1 {
            // S_OK or S_FALSE: this call initialized (or incremented) the apartment count; balance it on drop.
            Ok(Self { owns: true })
        } else if hr == RPC_E_CHANGED_MODE {
            Ok(Self { owns: false })
        } else {
            Err(CameraError::Other {
                context: "CoInitializeEx(MTA)".into(),
                hresult: Some(hr.0 as u32),
                message: format!("CoInitializeEx failed: 0x{:08X}", hr.0 as u32),
            })
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.owns {
            unsafe { CoUninitialize() };
        }
    }
}

// --- Interfaces missing from the `windows` crate (qedit SampleGrabber / callback + IPropertyBag) ---
windows::core::imp::define_interface!(ISampleGrabber, ISampleGrabber_Vtbl, 0x6b652fff_11fe_4fce_92ad_0266b5d7c78f);
windows::core::imp::interface_hierarchy!(ISampleGrabber, windows::core::IUnknown);

impl ISampleGrabber {
    unsafe fn set_oneshot(&self, value: BOOL) -> HRESULT {
        (Interface::vtable(self).SetOneShot)(Interface::as_raw(self), value)
    }
    unsafe fn set_media_type(&self, mt: *const AM_MEDIA_TYPE) -> HRESULT {
        (Interface::vtable(self).SetMediaType)(Interface::as_raw(self), mt)
    }
    unsafe fn get_connected_media_type(&self, mt: *mut AM_MEDIA_TYPE) -> HRESULT {
        (Interface::vtable(self).GetConnectedMediaType)(Interface::as_raw(self), mt)
    }
    unsafe fn set_callback(&self, callback: *mut core::ffi::c_void, which: i32) -> HRESULT {
        (Interface::vtable(self).SetCallback)(Interface::as_raw(self), callback, which)
    }
}

#[repr(C)]
#[doc(hidden)]
#[allow(non_snake_case)]
pub struct ISampleGrabber_Vtbl {
    pub base__: windows::core::IUnknown_Vtbl,
    pub SetOneShot: unsafe extern "system" fn(*mut core::ffi::c_void, BOOL) -> HRESULT,
    pub SetMediaType: unsafe extern "system" fn(*mut core::ffi::c_void, *const AM_MEDIA_TYPE) -> HRESULT,
    pub GetConnectedMediaType: unsafe extern "system" fn(*mut core::ffi::c_void, *mut AM_MEDIA_TYPE) -> HRESULT,
    pub SetBufferSamples: unsafe extern "system" fn(*mut core::ffi::c_void, BOOL) -> HRESULT,
    pub GetCurrentBuffer: unsafe extern "system" fn(*mut core::ffi::c_void, *mut i32, *mut i32) -> HRESULT,
    pub GetCurrentSample: unsafe extern "system" fn(*mut core::ffi::c_void, *mut *mut core::ffi::c_void) -> HRESULT,
    pub SetCallback: unsafe extern "system" fn(*mut core::ffi::c_void, *mut core::ffi::c_void, i32) -> HRESULT,
}

/// `ISampleGrabberCB` vtable (IUnknown + SampleCB + BufferCB).
#[repr(C)]
#[allow(non_snake_case)]
struct SampleGrabberCbVtbl {
    query_interface: unsafe extern "system" fn(*mut GrabberCallback, *const GUID, *mut *mut core::ffi::c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut GrabberCallback) -> u32,
    release: unsafe extern "system" fn(*mut GrabberCallback) -> u32,
    sample_cb: unsafe extern "system" fn(*mut GrabberCallback, f64, *mut core::ffi::c_void) -> HRESULT,
    buffer_cb: unsafe extern "system" fn(*mut GrabberCallback, f64, *mut u8, i32) -> HRESULT,
}

static GRABBER_CB_VTBL: SampleGrabberCbVtbl = SampleGrabberCbVtbl {
    query_interface: cb_query_interface,
    add_ref: cb_add_ref,
    release: cb_release,
    sample_cb: cb_sample,
    buffer_cb: cb_buffer,
};

/// COM object passed to `ISampleGrabber::SetCallback`. Its first field is the vtable pointer; the object is
/// reference-counted (QueryInterface/AddRef/Release) so the graph may keep it alive independently of us.
#[repr(C)]
struct GrabberCallback {
    vtbl: *const SampleGrabberCbVtbl,
    refcount: AtomicU32,
    sink: Arc<FrameSink>,
}

fn new_callback(sink: Arc<FrameSink>) -> *mut GrabberCallback {
    let obj = Box::new(GrabberCallback { vtbl: &GRABBER_CB_VTBL, refcount: AtomicU32::new(1), sink });
    Box::into_raw(obj)
}

unsafe extern "system" fn cb_query_interface(
    this: *mut GrabberCallback,
    iid: *const GUID,
    out: *mut *mut core::ffi::c_void,
) -> HRESULT {
    if this.is_null() || iid.is_null() || out.is_null() {
        return windows::Win32::Foundation::E_POINTER;
    }
    let iid = *iid;
    if iid == IID_IUNKNOWN || iid == IID_ISAMPLE_GRABBER_CB {
        cb_add_ref(this);
        *out = this as *mut core::ffi::c_void;
        HRESULT(0)
    } else {
        *out = std::ptr::null_mut();
        E_NOINTERFACE
    }
}

unsafe extern "system" fn cb_add_ref(this: *mut GrabberCallback) -> u32 {
    (*this).refcount.fetch_add(1, Ordering::SeqCst) + 1
}

unsafe extern "system" fn cb_release(this: *mut GrabberCallback) -> u32 {
    let prev = (*this).refcount.fetch_sub(1, Ordering::SeqCst);
    if prev == 1 {
        drop(Box::from_raw(this));
        0
    } else {
        prev - 1
    }
}

unsafe extern "system" fn cb_sample(_this: *mut GrabberCallback, _t: f64, _sample: *mut core::ffi::c_void) -> HRESULT {
    HRESULT(0)
}

unsafe extern "system" fn cb_buffer(this: *mut GrabberCallback, _t: f64, buffer: *mut u8, len: i32) -> HRESULT {
    if !this.is_null() && !buffer.is_null() && len > 0 {
        let data = std::slice::from_raw_parts(buffer, len as usize);
        (*this).sink.push(data);
    }
    HRESULT(0)
}

windows::core::imp::define_interface!(IPropertyBag, IPropertyBag_Vtbl, 0x55272a00_42cb_11ce_8135_00aa004bb851);
windows::core::imp::interface_hierarchy!(IPropertyBag, windows::core::IUnknown);

impl IPropertyBag {
    unsafe fn read(&self, name: *const u16, value: *mut VARIANT, error_log: *mut core::ffi::c_void) -> HRESULT {
        (Interface::vtable(self).Read)(Interface::as_raw(self), name, value, error_log)
    }
}

#[repr(C)]
#[doc(hidden)]
#[allow(non_snake_case)]
pub struct IPropertyBag_Vtbl {
    pub base__: windows::core::IUnknown_Vtbl,
    pub Read: unsafe extern "system" fn(*mut core::ffi::c_void, *const u16, *mut VARIANT, *mut core::ffi::c_void) -> HRESULT,
    pub Write: unsafe extern "system" fn(*mut core::ffi::c_void, *const u16, *mut VARIANT) -> HRESULT,
}

// --- On-demand frame sink shared with the Sample Grabber callback ---

struct SinkState {
    /// Number of threads currently blocked in `FrameSink::next`.
    waiters: usize,
    /// One frame copied for a waiting `next()` (filled only while a waiter exists).
    frame: Option<Vec<u8>>,
    stopped: bool,
    /// Frames copied into the slot (one per delivered wait).
    copies: u64,
    /// Camera callbacks skipped without copying because no `next()` was waiting.
    skipped: u64,
}

/// On-demand, single-slot frame hand-off between the Sample Grabber streaming thread and the engine.
///
/// `BufferCB` (camera ~30 fps) only copies the RGB24 buffer when a `next()` call is actually waiting;
/// otherwise it just locks, sees `waiters == 0` and returns — no ~2.7 MB copy for frames nobody samples.
/// `next(timeout)` always waits for a frame delivered *after* it started waiting (never a stale frame) and
/// returns within `timeout`; `stop()` wakes any waiter immediately.
struct FrameSink {
    state: Mutex<SinkState>,
    cv: Condvar,
}

impl FrameSink {
    fn new() -> Self {
        Self {
            state: Mutex::new(SinkState { waiters: 0, frame: None, stopped: false, copies: 0, skipped: 0 }),
            cv: Condvar::new(),
        }
    }

    /// Called from the Sample Grabber's streaming thread for every camera frame. Copies only when a
    /// `next()` is waiting; otherwise it does no frame copy at all.
    fn push(&self, data: &[u8]) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if s.stopped {
            return;
        }
        if s.waiters == 0 {
            s.skipped += 1;
            return;
        }
        s.frame = Some(data.to_vec());
        s.copies += 1;
        self.cv.notify_all();
    }

    /// Mark the sink stopped and wake any waiter.
    fn stop(&self) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        s.stopped = true;
        self.cv.notify_all();
    }

    /// Wait for the next frame delivered after this call starts, but never longer than `timeout`.
    fn next(&self, timeout: Duration) -> Result<Vec<u8>, CameraError> {
        let deadline = Instant::now() + timeout;
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if s.stopped {
            return Err(CameraError::DeviceLost { context: "capture stopped".into(), hresult: None });
        }
        s.waiters += 1;
        // The waiter is decremented in the same critical section that takes the frame (or fails), so a
        // camera frame arriving just after a delivery sees waiters == 0 and is skipped instead of being
        // buffered into a later, stale hand-off.
        loop {
            if s.stopped {
                s.waiters -= 1;
                return Err(CameraError::DeviceLost { context: "capture stopped".into(), hresult: None });
            }
            if let Some(frame) = s.frame.take() {
                s.waiters -= 1;
                return Ok(frame);
            }
            let now = Instant::now();
            if now >= deadline {
                s.waiters -= 1;
                return Err(CameraError::Timeout { context: "no frame before timeout".into() });
            }
            let (guard, _) = self.cv.wait_timeout(s, deadline - now).unwrap_or_else(|e| e.into_inner());
            s = guard;
        }
    }

    /// Diagnostic counters: (frames copied for waiters, camera frames skipped without copying).
    #[cfg(test)]
    fn counters(&self) -> (u64, u64) {
        let s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        (s.copies, s.skipped)
    }
}

/// Classify a DirectShow HRESULT into a [`CameraError`].
pub fn classify_dshow(hr: HRESULT, context: &str) -> CameraError {
    let h = hr.0 as u32;
    let ctx = context.to_string();
    if hr == windows::Win32::Foundation::E_ACCESSDENIED {
        CameraError::AccessDenied { context: ctx, hresult: h }
    } else if h == 0x8007_00AA || h == 0x8007_0020 || h == 0x8007_05AA || hr == windows::Win32::Media::DirectShow::VFW_E_CANNOT_CONNECT {
        // 0x800705AA = HRESULT_FROM_WIN32(ERROR_NO_SYSTEM_RESOURCES), observed when a second process
        // (or second graph) opens the same camera while the first is streaming.
        CameraError::Busy { context: ctx, hresult: h }
    } else if h == 0x8007_048F || h == 0x8007_048E || hr == windows::Win32::Media::DirectShow::VFW_E_NOT_CONNECTED {
        CameraError::DeviceLost { context: ctx, hresult: Some(h) }
    } else if hr == windows::Win32::Media::DirectShow::VFW_E_NOT_FOUND || h == 0x8007_0490 {
        CameraError::NotFound { context: ctx, hresult: h }
    } else if hr == windows::Win32::Media::DirectShow::VFW_E_NO_ACCEPTABLE_TYPES
        || hr == windows::Win32::Media::DirectShow::VFW_E_INVALIDMEDIATYPE
    {
        CameraError::UnsupportedFormat { context: ctx, hresult: h }
    } else {
        CameraError::Other { context: ctx, hresult: Some(h), message: format!("HRESULT 0x{h:08X}") }
    }
}

/// One DirectShow video input device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DShowDeviceInfo {
    /// Index in the enumeration order (used to open).
    pub index: usize,
    /// Friendly name (e.g. `Logitech BRIO`, `Sharing Camera`).
    pub name: String,
    /// Display name of the moniker (`@device:pnp:\\?\usb#vid_046d&pid_085e...`).
    pub path: String,
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Enumerate device monikers. The caller MUST hold a live ComGuard: the returned monikers are COM
/// objects that must be used and released before COM is uninitialized on this thread.
fn enumerate_monikers() -> Result<Vec<IMoniker>, CameraError> {
    unsafe {
        let dev_enum: ICreateDevEnum = CoCreateInstance(&CLSID_SystemDeviceEnum, None, CLSCTX_INPROC_SERVER)
            .map_err(|e| classify_dshow(e.code(), "CoCreateInstance(SystemDeviceEnum)"))?;
        let mut enum_opt: Option<IEnumMoniker> = None;
        dev_enum
            .CreateClassEnumerator(&CLSID_VideoInputDeviceCategory, &mut enum_opt, 0)
            .map_err(|e| classify_dshow(e.code(), "CreateClassEnumerator(video input)"))?;
        let enum_moniker = match enum_opt {
            Some(e) => e,
            None => return Ok(Vec::new()),
        };
        let mut out = Vec::new();
        loop {
            let mut moniker: [Option<IMoniker>; 1] = [None];
            let mut fetched: u32 = 0;
            let hr = enum_moniker.Next(&mut moniker, Some(&mut fetched));
            if hr.0 < 0 || fetched == 0 {
                break;
            }
            if let Some(m) = moniker[0].take() {
                out.push(m);
            }
        }
        Ok(out)
    }
}

fn friendly_name(moniker: &IMoniker) -> Option<String> {
    unsafe {
        let bag: IPropertyBag = moniker.BindToStorage(None::<&IBindCtx>, None::<&IMoniker>).ok()?;
        let mut var = VARIANT::default();
        let key = wide("FriendlyName");
        let hr = bag.read(key.as_ptr(), &mut var, std::ptr::null_mut());
        if hr.0 < 0 {
            return None;
        }
        let name = VariantToStringAlloc(&var).ok().and_then(|pw| {
            let s = pw.to_string().ok();
            CoTaskMemFree(Some(pw.0 as *const core::ffi::c_void));
            s
        });
        let _ = VariantClear(&mut var);
        name
    }
}

fn display_name(moniker: &IMoniker) -> Option<String> {
    unsafe {
        let pw = moniker.GetDisplayName(None::<&IBindCtx>, None::<&IMoniker>).ok()?;
        let s = pw.to_string().ok();
        CoTaskMemFree(Some(pw.0 as *const core::ffi::c_void));
        s
    }
}

/// Enumerate DirectShow video input devices without opening any of them.
///
/// The per-thread COM guard lives for the whole function: monikers are created, queried through their
/// property bag (BindToStorage) and display name, and released (dropped) all before CoUninitialize.
/// Only plain Rust data leaves this function.
pub fn list_devices() -> Result<Vec<DShowDeviceInfo>, CameraError> {
    let _com = ComGuard::new()?;
    let monikers = enumerate_monikers()?;
    let mut out = Vec::new();
    for (index, m) in monikers.iter().enumerate() {
        let name = friendly_name(m).unwrap_or_default();
        let path = display_name(m).unwrap_or_default();
        out.push(DShowDeviceInfo { index, name, path });
    }
    // `monikers` drops here, while `_com` is still alive (locals drop in reverse declaration order).
    Ok(out)
}

/// One capture format attempt for `IAMStreamConfig::SetFormat`.
struct FormatCandidate {
    subtype: GUID,
    fourcc: u32,
    bit_count: u16,
}

const BI_RGB: u32 = 0;
const FOURCC_MJPG: u32 = 0x4750_4A4D;
const FOURCC_YUY2: u32 = 0x3259_5559;

fn format_candidates() -> [FormatCandidate; 3] {
    [
        FormatCandidate { subtype: MEDIASUBTYPE_MJPG, fourcc: FOURCC_MJPG, bit_count: 24 },
        FormatCandidate { subtype: MEDIASUBTYPE_RGB24, fourcc: BI_RGB, bit_count: 24 },
        FormatCandidate { subtype: MEDIASUBTYPE_YUY2, fourcc: FOURCC_YUY2, bit_count: 16 },
    ]
}

/// Ask the capture filter's output pin for the requested size/frame rate (MJPEG, then RGB24, then YUY2).
fn set_capture_format(capture: &IBaseFilter, width: u32, height: u32, fps: u32) -> Result<(), CameraError> {
    unsafe {
        let pins = capture.EnumPins().map_err(|e| classify_dshow(e.code(), "EnumPins"))?;
        loop {
            let mut pin: [Option<windows::Win32::Media::DirectShow::IPin>; 1] = [None];
            let mut fetched: u32 = 0;
            let hr = pins.Next(&mut pin, Some(&mut fetched));
            if hr.0 < 0 || fetched == 0 {
                break;
            }
            let Some(pin) = pin[0].take() else { continue };
            let dir = match pin.QueryDirection() {
                Ok(d) => d,
                Err(_) => continue,
            };
            if dir != PINDIR_OUTPUT {
                continue;
            }
            let Ok(cfg) = pin.cast::<IAMStreamConfig>() else { continue };
            let mut last_err: Option<CameraError> = None;
            for cand in format_candidates() {
                let mut vih = VIDEOINFOHEADER {
                    rcSource: Default::default(),
                    rcTarget: Default::default(),
                    dwBitRate: 0,
                    dwBitErrorRate: 0,
                    AvgTimePerFrame: 10_000_000i64 / (fps.max(1) as i64),
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: width as i32,
                        biHeight: height as i32,
                        biPlanes: 1,
                        biBitCount: cand.bit_count,
                        biCompression: cand.fourcc,
                        biSizeImage: 0,
                        biXPelsPerMeter: 0,
                        biYPelsPerMeter: 0,
                        biClrUsed: 0,
                        biClrImportant: 0,
                    },
                };
                let mt = AM_MEDIA_TYPE {
                    majortype: MEDIATYPE_Video,
                    subtype: cand.subtype,
                    bFixedSizeSamples: FALSE_BOOL,
                    bTemporalCompression: FALSE_BOOL,
                    lSampleSize: 0,
                    formattype: FORMAT_VideoInfo,
                    pUnk: std::mem::ManuallyDrop::new(None),
                    cbFormat: std::mem::size_of::<VIDEOINFOHEADER>() as u32,
                    pbFormat: (&mut vih as *mut VIDEOINFOHEADER) as *mut u8,
                };
                match cfg.SetFormat(&mt) {
                    Ok(()) => return Ok(()),
                    Err(e) => last_err = Some(classify_dshow(e.code(), "IAMStreamConfig::SetFormat")),
                }
            }
            if let Some(e) = last_err {
                return Err(e);
            }
        }
        Err(CameraError::UnsupportedFormat {
            context: "no output pin with IAMStreamConfig".into(),
            hresult: 0,
        })
    }
}

fn parse_video_info(mt: &AM_MEDIA_TYPE, fallback_w: u32, fallback_h: u32) -> (u32, u32, usize, bool) {
    if mt.formattype == FORMAT_VideoInfo
        && !mt.pbFormat.is_null()
        && mt.cbFormat as usize >= std::mem::size_of::<VIDEOINFOHEADER>()
    {
        let vih = unsafe { *(mt.pbFormat as *const VIDEOINFOHEADER) };
        let w = vih.bmiHeader.biWidth.max(0) as u32;
        let h_raw = vih.bmiHeader.biHeight;
        let h = h_raw.unsigned_abs();
        if w > 0 && h > 0 {
            let stride = ((w as usize * 3) + 3) & !3;
            // Positive biHeight means a bottom-up DIB, which must be flipped to top-down RGB.
            return (w, h, stride, h_raw > 0);
        }
    }
    (fallback_w, fallback_h, (((fallback_w as usize) * 3) + 3) & !3, true)
}

/// Detach and release the grabber callback.
///
/// `com_ref` records whether `SetCallback` took its own AddRef (observed via the refcount right after
/// installing the callback). If it did, `SetCallback(null)` drops that reference and we still own ours
/// (released with `cb_release`). If it did not, we must not touch the object after `SetCallback(null)`
/// (it may already have been released there); in the unlikely case qedit neither AddRef'd nor released, a
/// small object is leaked rather than risking a double free / use-after-free.
unsafe fn release_callback(grabber: &ISampleGrabber, cb: *mut GrabberCallback, com_ref: bool) {
    if cb.is_null() {
        return;
    }
    let _ = grabber.set_callback(std::ptr::null_mut(), 1);
    if com_ref {
        cb_release(cb);
    }
}

/// DirectShow capture device producing top-down packed RGB24 frames.
pub struct DShowCamera {
    control: IMediaControl,
    events: IMediaEvent,
    grabber: ISampleGrabber,
    _graph: IGraphBuilder,
    _capture: IBaseFilter,
    _grabber_filter: IBaseFilter,
    _null_renderer: IBaseFilter,
    device_name: String,
    width: u32,
    height: u32,
    stride: usize,
    flip_vertical: bool,
    sink: Arc<FrameSink>,
    callback: *mut GrabberCallback,
    /// Whether the graph's SetCallback took its own AddRef on the callback (observed after installation).
    callback_com_ref: bool,
    stopped: bool,
    /// Frames delivered to callers.
    pub samples_delivered: u64,
    /// Per-thread COM guard; declared last so COM is uninitialized after all COM fields are dropped.
    _com: ComGuard,
}

impl DShowCamera {
    /// Open device `index` at `width` x `height` and `fps`. The camera is opened and started immediately.
    pub fn open(index: usize, width: u32, height: u32, fps: u32) -> Result<Self, CameraError> {
        let com = ComGuard::new()?;
        let monikers = enumerate_monikers()?;
        let moniker = monikers.get(index).ok_or(CameraError::NoCamera)?;
        let devices = list_devices()?;
        let device_name = devices.get(index).map(|d| d.name.clone()).unwrap_or_default();
        unsafe {
            let capture: IBaseFilter = moniker
                .BindToObject(None::<&IBindCtx>, None::<&IMoniker>)
                .map_err(|e| classify_dshow(e.code(), "BindToObject(video capture)"))?;
            set_capture_format(&capture, width, height, fps)?;

            let graph: IGraphBuilder = CoCreateInstance(&CLSID_FilterGraph, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| classify_dshow(e.code(), "CoCreateInstance(FilterGraph)"))?;
            let builder: ICaptureGraphBuilder2 =
                CoCreateInstance(&CLSID_CaptureGraphBuilder2, None, CLSCTX_INPROC_SERVER)
                    .map_err(|e| classify_dshow(e.code(), "CoCreateInstance(CaptureGraphBuilder2)"))?;
            builder
                .SetFiltergraph(&graph)
                .map_err(|e| classify_dshow(e.code(), "SetFiltergraph"))?;

            let grabber_filter: IBaseFilter =
                CoCreateInstance(&CLSID_SAMPLE_GRABBER, None, CLSCTX_INPROC_SERVER)
                    .map_err(|e| classify_dshow(e.code(), "CoCreateInstance(SampleGrabber)"))?;
            let grabber: ISampleGrabber = grabber_filter
                .cast()
                .map_err(|e| classify_dshow(e.code(), "QueryInterface(ISampleGrabber)"))?;
            let request = AM_MEDIA_TYPE {
                majortype: MEDIATYPE_Video,
                subtype: MEDIASUBTYPE_RGB24,
                bFixedSizeSamples: TRUE_BOOL,
                bTemporalCompression: FALSE_BOOL,
                lSampleSize: 0,
                formattype: FORMAT_VideoInfo,
                pUnk: std::mem::ManuallyDrop::new(None),
                cbFormat: 0,
                pbFormat: std::ptr::null_mut(),
            };
            let hr = grabber.set_media_type(&request);
            if hr.0 < 0 {
                return Err(classify_dshow(hr, "SampleGrabber::SetMediaType(RGB24)"));
            }
            let null_renderer: IBaseFilter =
                CoCreateInstance(&CLSID_NULL_RENDERER, None, CLSCTX_INPROC_SERVER)
                    .map_err(|e| classify_dshow(e.code(), "CoCreateInstance(NullRenderer)"))?;
            let n_capture = wide("Boss Capture");
            let n_grabber = wide("Boss Sample Grabber");
            let n_null = wide("Boss Null Renderer");
            graph
                .AddFilter(&capture, PCWSTR(n_capture.as_ptr()))
                .map_err(|e| classify_dshow(e.code(), "AddFilter(capture)"))?;
            graph
                .AddFilter(&grabber_filter, PCWSTR(n_grabber.as_ptr()))
                .map_err(|e| classify_dshow(e.code(), "AddFilter(grabber)"))?;
            graph
                .AddFilter(&null_renderer, PCWSTR(n_null.as_ptr()))
                .map_err(|e| classify_dshow(e.code(), "AddFilter(null renderer)"))?;
            let capture_unk: windows::core::IUnknown = capture
                .cast()
                .map_err(|e| classify_dshow(e.code(), "capture.cast"))?;
            builder
                .RenderStream(Some(&PIN_CATEGORY_CAPTURE), &MEDIATYPE_Video, &capture_unk, &grabber_filter, &null_renderer)
                .map_err(|e| classify_dshow(e.code(), "RenderStream"))?;

            let mut connected = AM_MEDIA_TYPE::default();
            let hr = grabber.get_connected_media_type(&mut connected);
            if hr.0 < 0 {
                return Err(classify_dshow(hr, "SampleGrabber::GetConnectedMediaType"));
            }
            let (w, h, stride, flip_vertical) = parse_video_info(&connected, width, height);
            if !connected.pbFormat.is_null() {
                CoTaskMemFree(Some(connected.pbFormat as *const core::ffi::c_void));
            }
            let control: IMediaControl = graph
                .cast()
                .map_err(|e| classify_dshow(e.code(), "QueryInterface(IMediaControl)"))?;
            let events: IMediaEvent = graph
                .cast()
                .map_err(|e| classify_dshow(e.code(), "QueryInterface(IMediaEvent)"))?;

            // Callback mode: BufferCB pushes each sample into the bounded sink. which = 1 selects BufferCB.
            let sink = Arc::new(FrameSink::new());
            let cb_ptr = new_callback(sink.clone());
            let hr = grabber.set_callback(cb_ptr as *mut core::ffi::c_void, 1);
            if hr.0 < 0 {
                // SetCallback failed: release our own reference only.
                cb_release(cb_ptr);
                return Err(classify_dshow(hr, "SampleGrabber::SetCallback"));
            }
            // Observe whether SetCallback took its own AddRef (standard qedit behaviour): refcount 2 means
            // yes (ours + the graph's), 1 means the graph does not hold a counted reference.
            let callback_com_ref = (*cb_ptr).refcount.load(Ordering::SeqCst) > 1;
            let hr = grabber.set_oneshot(FALSE_BOOL);
            if hr.0 < 0 {
                release_callback(&grabber, cb_ptr, callback_com_ref);
                return Err(classify_dshow(hr, "SampleGrabber::SetOneShot"));
            }
            if let Err(e) = control.Run() {
                release_callback(&grabber, cb_ptr, callback_com_ref);
                return Err(classify_dshow(e.code(), "IMediaControl::Run"));
            }
            // Run() returns before the graph has fully transitioned; wait until it reports running.
            let _ = control.GetState(3_000);
            Ok(Self {
                control,
                events,
                grabber,
                _graph: graph,
                _capture: capture,
                _grabber_filter: grabber_filter,
                _null_renderer: null_renderer,
                device_name,
                width: w,
                height: h,
                stride,
                flip_vertical,
                sink,
                callback: cb_ptr,
                callback_com_ref,
                stopped: false,
                samples_delivered: 0,
                _com: com,
            })
        }
    }

    /// Negotiated frame width.
    pub fn width(&self) -> u32 {
        self.width
    }
    /// Negotiated frame height.
    pub fn height(&self) -> u32 {
        self.height
    }
    /// Bytes per row of the grabber buffer.
    pub fn stride(&self) -> usize {
        self.stride
    }
    /// True when the raw DIB was bottom-up and had to be flipped.
    pub fn flip_vertical(&self) -> bool {
        self.flip_vertical
    }
    /// Current graph state (2 = running, 1 = paused, 0 = stopped; -1 on error). Diagnostic helper.
    pub fn graph_state(&self) -> i32 {
        unsafe { self.control.GetState(0).unwrap_or(-1) }
    }

    fn poll_graph_events(&self) -> Result<(), CameraError> {
        unsafe {
            let mut code: i32 = 0;
            let mut p1: isize = 0;
            let mut p2: isize = 0;
            while self.events.GetEvent(&mut code, &mut p1, &mut p2, 0).is_ok() {
                let _ = self.events.FreeEventParams(code, p1, p2);
                let c = code as u32;
                if c == EC_DEVICE_LOST || c == EC_ERRORABORT || c == EC_STREAM_ERROR_STOPPED {
                    return Err(CameraError::DeviceLost {
                        context: format!("DirectShow graph event {c} (device lost / stream error)"),
                        hresult: None,
                    });
                }
            }
        }
        Ok(())
    }

    /// Wait up to `timeout` for a frame newer than the last one returned. Always returns within roughly
    /// `timeout`: no blocking COM call is involved. A stopped camera / stopped stream yields `DeviceLost`
    /// immediately (waking any waiter); no frame before the deadline yields `Timeout`.
    pub fn next_frame(&mut self, timeout: Duration) -> Result<Frame, CameraError> {
        if self.stopped {
            return Err(CameraError::DeviceLost { context: "camera stopped".into(), hresult: None });
        }
        self.poll_graph_events()?;
        let raw = self.sink.next(timeout)?;
        let need = self.stride * self.height as usize;
        if raw.len() < need {
            return Err(CameraError::Timeout {
                context: format!("short frame: {} bytes < {need}", raw.len()),
            });
        }
        let w = self.width as usize;
        let h = self.height as usize;
        let stride = self.stride;
        let mut rgb = vec![0u8; w * h * 3];
        for y in 0..h {
            let src_y = if self.flip_vertical { h - 1 - y } else { y };
            let src = &raw[src_y * stride..src_y * stride + w * 3];
            rgb[y * w * 3..(y + 1) * w * 3].copy_from_slice(src);
        }
        self.samples_delivered += 1;
        Ok(Frame::from_rgb24(self.width, self.height, rgb))
    }

    /// Stop the graph, wake frame waiters and release the callback (closes the device, turns the LED off).
    /// Bounded: `IMediaControl::Stop` is synchronous and no blocking frame read is in flight.
    pub fn stop(&mut self) {
        if self.stopped {
            return;
        }
        self.stopped = true;
        // 1) Wake any thread waiting in FrameSink::next and make further callback pushes no-ops.
        self.sink.stop();
        unsafe {
            // 2) Detach the callback first so the stream thread cannot start a new callback after this
            //    returns (qedit locks SetCallback against the streaming thread); 3) stop the graph (joins the
            //    stream thread); 4) release our reference only if SetCallback had added its own.
            let _ = self.grabber.set_callback(std::ptr::null_mut(), 1);
            let _ = self.control.Stop();
            if !self.callback.is_null() {
                let cb = self.callback;
                self.callback = std::ptr::null_mut();
                if self.callback_com_ref {
                    cb_release(cb);
                }
            }
        }
    }
}

impl Drop for DShowCamera {
    fn drop(&mut self) {
        self.stop();
    }
}

impl FrameSource for DShowCamera {
    fn device_name(&self) -> String {
        self.device_name.clone()
    }
    fn next_frame(&mut self, timeout: Duration) -> Result<Frame, CameraError> {
        DShowCamera::next_frame(self, timeout)
    }
    fn flush(&mut self) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait_until(what: &str, mut cond: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if cond() {
                return;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        panic!("timed out waiting for {what}");
    }

    #[test]
    fn frame_sink_times_out_without_frames_within_deadline() {
        let sink = FrameSink::new();
        let t = Instant::now();
        let r = sink.next(Duration::from_millis(80));
        let elapsed = t.elapsed();
        assert!(matches!(r, Err(CameraError::Timeout { .. })), "{r:?}");
        assert!(elapsed >= Duration::from_millis(60), "waited for the full timeout: {elapsed:?}");
        assert!(elapsed < Duration::from_secs(5), "returns shortly after the timeout: {elapsed:?}");
        assert_eq!(sink.counters(), (0, 0));
    }

    #[test]
    fn push_without_waiter_does_not_copy_or_buffer_a_stale_frame() {
        // Camera callbacks (30 fps) must be free when nobody is sampling (Idle 5 fps / DeepIdle 2 fps).
        let sink = FrameSink::new();
        for i in 0..30u8 {
            sink.push(&[i; 64]);
        }
        let (copies, skipped) = sink.counters();
        assert_eq!(copies, 0, "no waiter -> no frame copy");
        assert_eq!(skipped, 30, "every un-sampled camera frame is just counted/skipped");
        // No stale frame is retained: a later next() waits for a NEW frame and times out if none arrives.
        let r = sink.next(Duration::from_millis(60));
        assert!(matches!(r, Err(CameraError::Timeout { .. })), "must not return an old frame: {r:?}");
        assert_eq!(sink.counters(), (0, 30), "still no copies");
    }

    #[test]
    fn waiter_receives_next_frame_with_one_copy_and_never_a_stale_one() {
        let sink = Arc::new(FrameSink::new());
        // A waiter blocks; the next camera frame is copied exactly once and delivered.
        let s2 = sink.clone();
        let waiter = std::thread::spawn(move || s2.next(Duration::from_secs(30)).map(|f| f.len()));
        wait_until("waiter registered", || sink.state.lock().unwrap().waiters == 1);
        sink.push(&[7u8; 32]);
        let got = waiter.join().unwrap().expect("waiter gets the next frame");
        assert_eq!(got, 32);
        assert_eq!(sink.counters(), (1, 0), "exactly one copy for one delivered frame");
        // Two pushes with no waiter are skipped (including frame B); a new waiter gets C, not B.
        sink.push(&[8u8; 32]);
        sink.push(&[9u8; 32]);
        assert_eq!(sink.counters(), (1, 2), "frames 8 and 9 skipped without copy");
        let s3 = sink.clone();
        let waiter2 = std::thread::spawn(move || s3.next(Duration::from_secs(30)).map(|f| f[0]));
        wait_until("waiter2 registered", || sink.state.lock().unwrap().waiters == 1);
        sink.push(&[11u8; 32]);
        assert_eq!(waiter2.join().unwrap().unwrap(), 11, "newest frame after the wait started, not a stale one");
        assert_eq!(sink.counters(), (2, 2));
    }

    #[test]
    fn stop_wakes_a_blocked_waiter_within_bounded_time() {
        let sink = Arc::new(FrameSink::new());
        let s2 = sink.clone();
        let waiter = std::thread::spawn(move || {
            let t = Instant::now();
            // Ask for a 30 s wait: if stop() did not wake us, this test would take ~30 s.
            let r = s2.next(Duration::from_secs(30));
            (r.is_err(), t.elapsed())
        });
        wait_until("waiter registered", || sink.state.lock().unwrap().waiters == 1);
        let t = Instant::now();
        sink.stop();
        let (was_err, waited) = waiter.join().unwrap();
        assert!(was_err, "a stopped sink fails the wait (DeviceLost), not a 30 s hang");
        // Generous bounds so the test is robust on a loaded machine; far below the 30 s wait timeout.
        assert!(t.elapsed() < Duration::from_secs(3), "stop woke the waiter promptly: {:?}", t.elapsed());
        assert!(waited < Duration::from_secs(5), "waiter returned via stop, not via the 30 s deadline: {waited:?}");
        // Frames pushed after stop are ignored, and next() fails immediately.
        sink.push(&[7u8; 8]);
        assert!(sink.next(Duration::from_millis(10)).is_err());
        assert_eq!(sink.counters(), (0, 0), "push after stop is ignored without copying");
    }

    #[test]
    fn repeated_start_stop_cycles_do_not_deadlock() {
        // 50 cycles of: start sink, blocked waiter, stop, join — each must finish in bounded time.
        for cycle in 0..50 {
            let sink = Arc::new(FrameSink::new());
            let s2 = sink.clone();
            let waiter = std::thread::spawn(move || {
                // 30 s wait: every cycle must be ended by stop() or by a delivered frame, not by the deadline.
                let _ = s2.next(Duration::from_secs(30));
            });
            if cycle % 2 == 0 {
                wait_until("waiter registered", || sink.state.lock().unwrap().waiters == 1);
            } else {
                // Race the push against the waiter: either it is skipped (no waiter yet) or delivered once.
                sink.push(&[cycle as u8; 4]);
            }
            sink.stop();
            let t = Instant::now();
            waiter.join().unwrap();
            assert!(t.elapsed() < Duration::from_secs(3), "cycle {cycle} bounded by stop(): {:?}", t.elapsed());
        }
    }

    #[test]
    fn callback_com_object_pushes_buffers_and_refcounts() {
        let sink = Arc::new(FrameSink::new());
        let cb = new_callback(sink.clone());
        unsafe {
            // QueryInterface for the callback IID and for IUnknown succeed and AddRef.
            let mut out: *mut core::ffi::c_void = std::ptr::null_mut();
            assert_eq!(cb_query_interface(cb, &IID_ISAMPLE_GRABBER_CB, &mut out).0, 0);
            assert_eq!(out, cb as *mut core::ffi::c_void);
            assert_eq!((*cb).refcount.load(Ordering::SeqCst), 2);
            // Unknown IID -> E_NOINTERFACE, no AddRef.
            let bogus = GUID::from_u128(0x12345678_1234_1234_1234_123456789abc);
            let mut none: *mut core::ffi::c_void = 1 as *mut core::ffi::c_void;
            assert_eq!(cb_query_interface(cb, &bogus, &mut none).0, E_NOINTERFACE.0);
            assert!(none.is_null());
            // Without a waiter, BufferCB does not copy into the sink.
            let mut data = [10u8, 20, 30, 40, 50, 60];
            assert_eq!(cb_buffer(cb, 0.0, data.as_mut_ptr(), data.len() as i32).0, 0);
            assert_eq!(sink.counters(), (0, 1), "callback without waiter -> no copy");
            // With a waiter, BufferCB copies the buffer and the waiter receives exactly those bytes.
            let s2 = sink.clone();
            let waiter = std::thread::spawn(move || s2.next(Duration::from_secs(30)));
            wait_until("waiter registered", || sink.state.lock().unwrap().waiters == 1);
            assert_eq!(cb_buffer(cb, 0.0, data.as_mut_ptr(), data.len() as i32).0, 0);
            let frame = waiter.join().unwrap().expect("waiter receives the callback buffer");
            assert_eq!(frame, vec![10u8, 20, 30, 40, 50, 60]);
            assert_eq!(sink.counters(), (1, 1));
            // Release the QI ref and then our own ref; the object is freed without leaking or crashing.
            assert_eq!(cb_release(cb), 1);
        }
        let t = Instant::now();
        unsafe {
            assert_eq!(cb_release(cb), 0);
        }
        assert!(t.elapsed() < Duration::from_millis(100));
    }

    #[test]
    fn com_guard_is_per_thread_and_enumeration_works_from_multiple_threads() {
        // Each thread initializes COM on its own (no process-wide OnceLock). Enumeration must succeed on
        // every thread; the guard uninitializes when the thread's work is done.
        let handles: Vec<_> = (0..4)
            .map(|_| {
                std::thread::spawn(|| {
                    let guard = ComGuard::new().expect("CoInitializeEx per thread");
                    let devices = list_devices();
                    drop(guard);
                    devices.map(|d| d.len())
                })
            })
            .collect();
        for h in handles {
            let n = h.join().expect("thread panicked").expect("enumeration works in a fresh thread");
            assert!(n < 64, "device count sanity: {n}");
        }
    }
}
