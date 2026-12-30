//! Native Win32 notification popup prototype.
//!
//! Runs on its own thread with its own message loop, completely independent of
//! the Tauri/WebView2 UI thread. The window is topmost, tool-window (no taskbar
//! button), never activates (no focus steal), sits at the bottom-right of the
//! primary monitor work area, shows a title + time + countdown and two buttons
//! ("打开主界面" / "知道了", or "Open Main Window" / "Got it" in English), plays a WAV
//! through winmm and auto-closes after 10 seconds. Showing again while visible only resets the
//! countdown. Texts are generated in the request's language; a language change while the popup is
//! visible is picked up by the next show.

use std::cell::RefCell;
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::i18n::{self, Lang};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateFontW, CreateSolidBrush, DeleteObject, SetBkMode, SetTextColor, CLEARTYPE_QUALITY,
    CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, HBRUSH, HDC, HFONT, OUT_DEFAULT_PRECIS,
    TRANSPARENT,
};
use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_FILENAME, SND_NODEFAULT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetForegroundWindow, GetWindowTextW,
    GetWindowRect, IsWindowVisible, PeekMessageW, PostQuitMessage, RegisterClassW, SendMessageW,
    SetWindowPos, SetWindowTextW, ShowWindow, SystemParametersInfoW, TranslateMessage, BN_CLICKED,
    BS_PUSHBUTTON, HWND_TOPMOST, MA_NOACTIVATE, MSG, PM_REMOVE, SPI_GETWORKAREA, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SW_HIDE, SW_SHOWNOACTIVATE,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    WINDOW_EX_STYLE, WINDOW_STYLE, WM_COMMAND, WM_CTLCOLORBTN, WM_CTLCOLORSTATIC, WM_DESTROY,
    WM_MOUSEACTIVATE, WM_SETFONT, WNDCLASSW, WS_BORDER, WS_CHILD, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
};

/// Default popup auto-close delay in seconds. The effective value comes from the persisted
/// `popup_auto_close_secs` setting (validated 3-60 s) and is passed per request.
pub const AUTO_CLOSE_SECS: u32 = 10;
pub const AUTO_CLOSE_MIN_SECS: u32 = 3;
pub const AUTO_CLOSE_MAX_SECS: u32 = 60;

/// Clamp a configured auto-close delay to the supported 3-60 s range.
pub fn effective_auto_close_secs(secs: u32) -> u32 {
    secs.clamp(AUTO_CLOSE_MIN_SECS, AUTO_CLOSE_MAX_SECS)
}

const BASE_W: i32 = 388;
const BASE_H: i32 = 148;
const ID_OPEN: u16 = 101;
const ID_DISMISS: u16 = 102;

static POPUP_HWND: AtomicIsize = AtomicIsize::new(0);
static POPUP_VISIBLE: AtomicBool = AtomicBool::new(false);

thread_local! {
    static STATE: RefCell<Option<PopupUi>> = RefCell::new(None);
}

pub struct PopupRequest {
    pub name: String,
    pub time: String,
    pub sound: bool,
    pub wav: Option<PathBuf>,
    /// Language captured when the alert triggers; all popup texts (window title, heading,
    /// body/countdown, buttons) are generated from it for this show.
    pub lang: Lang,
    /// Auto-close delay in seconds (clamped to 3-60 on show). Takes effect for this show,
    /// including resetting the countdown of an already visible popup.
    pub auto_close_secs: u32,
}

enum PopupCommand {
    Show(PopupRequest),
    Quit,
}

#[derive(Clone)]
pub struct PopupController {
    tx: Arc<Mutex<Sender<PopupCommand>>>,
}

impl PopupController {
    pub fn show(&self, req: PopupRequest) -> bool {
        self.tx
            .lock()
            .map(|tx| tx.send(PopupCommand::Show(req)).is_ok())
            .unwrap_or(false)
    }

    pub fn quit(&self) {
        if let Ok(tx) = self.tx.lock() {
            let _ = tx.send(PopupCommand::Quit);
        }
    }
}

/// Start the dedicated popup thread. Blocks until the hidden window exists.
pub fn spawn(
    on_open_main: impl Fn() + Send + 'static,
    on_event: impl Fn(&str) + Send + 'static,
) -> Result<PopupController, String> {
    let (tx, rx) = mpsc::channel::<PopupCommand>();
    let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
    thread::Builder::new()
        .name("boss-popup".into())
        .spawn(move || popup_thread(rx, Box::new(on_open_main), Box::new(on_event), ready_tx))
        .map_err(|e| format!("spawn popup thread: {e}"))?;
    match ready_rx.recv_timeout(Duration::from_secs(5)) {
        Ok(Ok(())) => Ok(PopupController {
            tx: Arc::new(Mutex::new(tx)),
        }),
        Ok(Err(e)) => Err(e),
        Err(_) => Err("popup thread startup timeout".into()),
    }
}

/// Atomic flag maintained by the popup thread (true between show and hide/auto-close).
pub fn is_visible() -> bool {
    POPUP_VISIBLE.load(Ordering::Relaxed)
}

/// Real window rectangle from the OS: (left, top, right, bottom), or None before creation.
/// Used by the reset regression test and the self-test to prove the popup is not moved or
/// resized to 0x0 when it is triggered again while already visible.
pub fn window_rect() -> Option<(i32, i32, i32, i32)> {
    let hwnd = POPUP_HWND.load(Ordering::Relaxed);
    if hwnd == 0 {
        return None;
    }
    let mut rect = RECT::default();
    if unsafe { GetWindowRect(HWND(hwnd as *mut c_void), &mut rect) }.is_ok() {
        Some((rect.left, rect.top, rect.right, rect.bottom))
    } else {
        None
    }
}

/// Real OS visibility of the popup window (IsWindowVisible), not the atomic flag.
pub fn is_window_visible() -> bool {
    let hwnd = POPUP_HWND.load(Ordering::Relaxed);
    if hwnd == 0 {
        return false;
    }
    unsafe { IsWindowVisible(HWND(hwnd as *mut c_void)).as_bool() }
}

/// Primary monitor work area (left, top, right, bottom) in physical pixels, or None on failure.
/// Used by the reset regression test (and available for diagnostics/self-tests).
#[allow(dead_code)]
pub fn work_area() -> Option<(i32, i32, i32, i32)> {
    let mut wa = RECT::default();
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(&mut wa as *mut _ as *mut c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .is_ok();
    if ok && wa.right > wa.left && wa.bottom > wa.top {
        Some((wa.left, wa.top, wa.right, wa.bottom))
    } else {
        None
    }
}

/// (foreground window title, is our popup the foreground window)
pub fn foreground_info() -> (String, bool) {
    unsafe {
        let fg = GetForegroundWindow();
        let mut buf = [0u16; 256];
        let len = GetWindowTextW(fg, &mut buf).max(0) as usize;
        let title = String::from_utf16_lossy(&buf[..len.min(buf.len())]);
        let ours = POPUP_HWND.load(Ordering::Relaxed) != 0
            && fg.0 as isize == POPUP_HWND.load(Ordering::Relaxed);
        (title, ours)
    }
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

struct PopupUi {
    hwnd: HWND,
    /// Heading static ("发现目标：{name}" / "Target detected: {name}").
    title: HWND,
    body: HWND,
    open_btn: HWND,
    dismiss_btn: HWND,
    /// Language of the current show (set from `PopupRequest.lang`).
    lang: Lang,
    rx: Receiver<PopupCommand>,
    on_open_main: Box<dyn Fn() + Send>,
    on_event: Box<dyn Fn(&str) + Send>,
    brush: HBRUSH,
    title_font: HFONT,
    body_font: HFONT,
    btn_font: HFONT,
    width: i32,
    height: i32,
    margin: i32,
    visible: bool,
    deadline: Option<Instant>,
    remaining: u32,
    time_text: String,
    sound_note: String,
}

impl PopupUi {
    fn set_text(&self, hwnd: HWND, text: &str) {
        let w = to_wide(text);
        unsafe {
            let _ = SetWindowTextW(hwnd, PCWSTR(w.as_ptr()));
        }
    }

    fn rebuild_body(&self) {
        let text = i18n::popup_body(self.lang, &self.time_text, &self.sound_note, self.remaining);
        self.set_text(self.body, &text);
    }

    fn emit(&self, msg: &str) {
        (self.on_event)(msg);
    }

    fn show(&mut self, req: PopupRequest) {
        let auto_close = effective_auto_close_secs(req.auto_close_secs);
        self.remaining = auto_close;
        self.deadline = Some(Instant::now() + Duration::from_secs(auto_close as u64));
        self.time_text = req.time.clone();
        // Every show renders in the language captured in the request (the new language takes
        // effect for the next popup; a language change while visible does not re-render until then).
        self.lang = req.lang;
        self.set_text(self.hwnd, i18n::popup_window_title(self.lang));
        self.set_text(self.title, &i18n::popup_title(self.lang, &req.name));
        self.set_text(self.open_btn, i18n::popup_open_main(self.lang));
        self.set_text(self.dismiss_btn, i18n::popup_dismiss(self.lang));

        if self.visible {
            // Never stack: only reset the countdown, do not replay the sound.
            // Keep the window exactly where it is: without SWP_NOMOVE | SWP_NOSIZE the
            // (0,0,0,0) arguments would move it to (0,0) and resize it to 0x0.
            self.rebuild_body();
            unsafe {
                let _ = SetWindowPos(
                    self.hwnd,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
                );
            }
            // The target name is shown in the popup itself but never written to logs.
            self.emit(&format!(
                "popup_reset rect={:?} visible={}",
                window_rect(),
                is_window_visible()
            ));
            return;
        }

        self.sound_note.clear();
        if req.sound {
            match req.wav.as_ref() {
                Some(path) if path.is_file() => {
                    let w = to_wide(&path.to_string_lossy());
                    let ok = unsafe {
                        PlaySoundW(
                            PCWSTR(w.as_ptr()),
                            None,
                            SND_FILENAME | SND_ASYNC | SND_NODEFAULT,
                        )
                        .as_bool()
                    };
                    self.sound_note = if ok {
                        i18n::popup_sound_played(self.lang).into()
                    } else {
                        i18n::popup_sound_failed(self.lang).into()
                    };
                    self.emit(&format!("popup_sound path={} ok={}", path.display(), ok));
                }
                _ => {
                    self.sound_note = i18n::popup_sound_missing(self.lang).into();
                    self.emit("popup_sound missing");
                }
            }
        }
        self.rebuild_body();

        // Bottom-right of the primary monitor work area.
        let mut wa = RECT::default();
        let ok = unsafe {
            SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                Some(&mut wa as *mut _ as *mut c_void),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
            .is_ok()
        };
        let (right, bottom) = if ok && wa.right > wa.left && wa.bottom > wa.top {
            (wa.right, wa.bottom)
        } else {
            (1920, 1040)
        };
        let x = right - self.width - self.margin;
        let y = bottom - self.height - self.margin;
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                x,
                y,
                self.width,
                self.height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
        self.visible = true;
        POPUP_VISIBLE.store(true, Ordering::Relaxed);
        self.emit(&format!(
            "popup_shown x={} y={} w={} h={} auto_close={}s",
            x, y, self.width, self.height, auto_close
        ));
    }

    fn hide(&mut self, reason: &str) {
        if !self.visible {
            return;
        }
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
        self.visible = false;
        self.deadline = None;
        POPUP_VISIBLE.store(false, Ordering::Relaxed);
        self.emit(&format!("popup_closed reason={reason}"));
    }

    fn poll(&mut self) {
        loop {
            match self.rx.try_recv() {
                Ok(PopupCommand::Show(req)) => self.show(req),
                Ok(PopupCommand::Quit) => {
                    unsafe { PostQuitMessage(0) };
                    return;
                }
                Err(_) => break,
            }
        }
        if self.visible {
            if let Some(deadline) = self.deadline {
                let now = Instant::now();
                if now >= deadline {
                    self.hide("auto_close");
                } else {
                    let rem = deadline.duration_since(now).as_millis();
                    let rem_secs = ((rem + 999) / 1000).max(1) as u32;
                    if rem_secs != self.remaining {
                        self.remaining = rem_secs;
                        self.rebuild_body();
                    }
                }
            }
        }
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as u16;
            let code = ((wparam.0 >> 16) & 0xFFFF) as u16;
            if code == BN_CLICKED as u16 {
                STATE.with(|cell| {
                    if let Ok(mut opt) = cell.try_borrow_mut() {
                        if let Some(ui) = opt.as_mut() {
                            match id {
                                ID_OPEN => {
                                    ui.emit("popup_click open_main");
                                    ui.hide("open_main");
                                    (ui.on_open_main)();
                                }
                                ID_DISMISS => {
                                    ui.emit("popup_click dismiss");
                                    ui.hide("dismiss");
                                }
                                _ => {}
                            }
                        }
                    }
                });
            }
            LRESULT(0)
        }
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_CTLCOLORSTATIC => {
            let handled = STATE.with(|cell| {
                if let Ok(opt) = cell.try_borrow() {
                    if let Some(ui) = opt.as_ref() {
                        unsafe {
                            let hdc = HDC(wparam.0 as *mut c_void);
                            let _ = SetBkMode(hdc, TRANSPARENT);
                            let is_title = lparam.0 == ui.title.0 as isize;
                            let color = if is_title {
                                COLORREF(0x00332017) // rgb(23,32,51)
                            } else {
                                COLORREF(0x0073645A) // rgb(90,100,115)
                            };
                            SetTextColor(hdc, color);
                            return Some(LRESULT(ui.brush.0 as isize));
                        }
                    }
                }
                None
            });
            if let Some(r) = handled {
                return r;
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_CTLCOLORBTN => {
            let handled = STATE.with(|cell| {
                if let Ok(opt) = cell.try_borrow() {
                    if let Some(ui) = opt.as_ref() {
                        return Some(LRESULT(ui.brush.0 as isize));
                    }
                }
                None
            });
            if let Some(r) = handled {
                return r;
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn create_child(
    parent: HWND,
    class: PCWSTR,
    text: &str,
    style: u32,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    id: usize,
    hinstance: HINSTANCE,
) -> Result<HWND, String> {
    let text_w = to_wide(text);
    unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            PCWSTR(text_w.as_ptr()),
            WINDOW_STYLE(style),
            x,
            y,
            w,
            h,
            Some(parent),
            Some(windows::Win32::UI::WindowsAndMessaging::HMENU(id as *mut c_void)),
            Some(hinstance),
            None,
        )
        .map_err(|e| format!("CreateWindowExW child({id}): {e}"))
    }
}

fn popup_thread(
    rx: Receiver<PopupCommand>,
    on_open_main: Box<dyn Fn() + Send>,
    on_event: Box<dyn Fn(&str) + Send>,
    ready: Sender<Result<(), String>>,
) {
    let result: Result<(), String> = (|| {
        let hmodule = unsafe { GetModuleHandleW(None) }.map_err(|e| format!("GetModuleHandleW: {e}"))?;
        let hinstance = HINSTANCE(hmodule.0);
        let dpi = unsafe { GetDpiForSystem() };
        let dpi = if dpi == 0 { 96 } else { dpi };
        let scale = dpi as f32 / 96.0;
        let px = |v: f32| -> i32 { (v * scale).round() as i32 };
        let width = px(BASE_W as f32);
        let height = px(BASE_H as f32);
        let pad = px(20.0);
        let btn_h = px(34.0);
        let btn_gap = px(12.0);
        let btn_open_w = px(150.0);
        let btn_dismiss_w = px(92.0);
        let btn_y = height - pad - btn_h;

        let brush = unsafe { CreateSolidBrush(COLORREF(0x00FFFFFF)) };
        let face = to_wide("Microsoft YaHei UI");
        let title_font = unsafe {
            CreateFontW(
                -px(15.0),
                0,
                0,
                0,
                600,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                0u32,
                PCWSTR(face.as_ptr()),
            )
        };
        let body_font = unsafe {
            CreateFontW(
                -px(12.5),
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                0u32,
                PCWSTR(face.as_ptr()),
            )
        };
        let btn_font = unsafe {
            CreateFontW(
                -px(12.5),
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                0u32,
                PCWSTR(face.as_ptr()),
            )
        };

        let class_name = to_wide("BossDetectorSpikePopup");
        let wc = WNDCLASSW {
            style: windows::Win32::UI::WindowsAndMessaging::WNDCLASS_STYLES(0),
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: Default::default(),
            hCursor: unsafe {
                windows::Win32::UI::WindowsAndMessaging::LoadCursorW(
                    None,
                    windows::Win32::UI::WindowsAndMessaging::IDC_ARROW,
                )
                .unwrap_or_default()
            },
            hbrBackground: brush,
            lpszMenuName: PCWSTR::null(),
            lpszClassName: PCWSTR(class_name.as_ptr()),
        };
        let _atom = unsafe {
            let atom = RegisterClassW(&wc);
            if atom == 0 {
                return Err(format!(
                    "RegisterClassW failed: {:?}",
                    windows::Win32::Foundation::GetLastError()
                ));
            }
            atom
        };

        // Texts created with the OS language; every `show` rewrites them in the request's language.
        let initial_lang = i18n::system_language();
        let window_title = to_wide(i18n::popup_window_title(initial_lang));
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                PCWSTR(class_name.as_ptr()),
                PCWSTR(window_title.as_ptr()),
                WS_POPUP | WS_BORDER,
                0,
                0,
                width,
                height,
                None,
                None,
                Some(hinstance),
                None,
            )
        }
        .map_err(|e| format!("CreateWindowExW popup: {e}"))?;

        // SS_LEFT (0x0000) | SS_NOPREFIX (0x0080)
        let static_style = WS_CHILD.0 | WS_VISIBLE.0 | 0x0080u32;
        let button_style =
            WS_CHILD.0 | WS_VISIBLE.0 | (BS_PUSHBUTTON as u32) | (windows::Win32::UI::WindowsAndMessaging::WS_TABSTOP.0);
        let title_h = create_child(
            hwnd,
            windows::core::w!("STATIC"),
            i18n::popup_header(initial_lang),
            static_style,
            pad,
            px(16.0),
            width - 2 * pad,
            px(28.0),
            201,
            hinstance,
        )?;
        let body_h = create_child(
            hwnd,
            windows::core::w!("STATIC"),
            "",
            static_style,
            pad,
            px(48.0),
            width - 2 * pad,
            px(22.0),
            202,
            hinstance,
        )?;
        let dismiss_x = width - pad - btn_dismiss_w;
        let open_x = dismiss_x - btn_gap - btn_open_w;
        let open_h = create_child(
            hwnd,
            windows::core::w!("BUTTON"),
            i18n::popup_open_main(initial_lang),
            button_style,
            open_x,
            btn_y,
            btn_open_w,
            btn_h,
            ID_OPEN as usize,
            hinstance,
        )?;
        let dismiss_h = create_child(
            hwnd,
            windows::core::w!("BUTTON"),
            i18n::popup_dismiss(initial_lang),
            button_style,
            dismiss_x,
            btn_y,
            btn_dismiss_w,
            btn_h,
            ID_DISMISS as usize,
            hinstance,
        )?;

        let set_font = |hwnd: HWND, font: HFONT| unsafe {
            SendMessageW(hwnd, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
        };
        set_font(title_h, title_font);
        set_font(body_h, body_font);
        set_font(open_h, btn_font);
        set_font(dismiss_h, btn_font);

        POPUP_HWND.store(hwnd.0 as isize, Ordering::Relaxed);

        STATE.with(|cell| {
            *cell.borrow_mut() = Some(PopupUi {
                hwnd,
                title: title_h,
                body: body_h,
                open_btn: open_h,
                dismiss_btn: dismiss_h,
                lang: initial_lang,
                rx,
                on_open_main,
                on_event,
                brush,
                title_font,
                body_font,
                btn_font,
                width,
                height,
                margin: px(16.0),
                visible: false,
                deadline: None,
                remaining: AUTO_CLOSE_SECS,
                time_text: String::new(),
                sound_note: String::new(),
            });
        });

        let _ = ready.send(Ok(()));

        let mut msg = MSG::default();
        'outer: loop {
            loop {
                let has = unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool();
                if !has {
                    break;
                }
                if msg.message == windows::Win32::UI::WindowsAndMessaging::WM_QUIT {
                    break 'outer;
                }
                unsafe {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            STATE.with(|cell| {
                if let Ok(mut opt) = cell.try_borrow_mut() {
                    if let Some(ui) = opt.as_mut() {
                        ui.poll();
                    }
                }
            });
            thread::sleep(Duration::from_millis(40));
        }

        // Cleanup GDI objects owned by this thread.
        STATE.with(|cell| {
            if let Some(ui) = cell.borrow_mut().take() {
                unsafe {
                    let _ = DeleteObject(ui.brush.into());
                    let _ = DeleteObject(ui.title_font.into());
                    let _ = DeleteObject(ui.body_font.into());
                    let _ = DeleteObject(ui.btn_font.into());
                }
            }
        });
        let _ = &scale;
        Ok(())
    })();

    if let Err(e) = &result {
        let _ = ready.send(Err(e.clone()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{self, Receiver};
    use std::time::Duration;

    fn wait_for(rx: &Receiver<String>, needle: &str, timeout: Duration) -> String {
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                panic!("timed out waiting for event containing {needle:?}");
            }
            match rx.recv_timeout(left) {
                Ok(msg) => {
                    if msg.contains(needle) {
                        return msg;
                    }
                }
                Err(_) => panic!("popup thread ended before emitting {needle:?}"),
            }
        }
    }

    #[test]
    fn auto_close_secs_is_clamped_to_3_60() {
        assert_eq!(effective_auto_close_secs(0), 3);
        assert_eq!(effective_auto_close_secs(2), 3);
        assert_eq!(effective_auto_close_secs(3), 3);
        assert_eq!(effective_auto_close_secs(10), 10);
        assert_eq!(effective_auto_close_secs(60), 60);
        assert_eq!(effective_auto_close_secs(61), 60);
        assert_eq!(effective_auto_close_secs(u32::MAX), 60);
        // The default constant keeps the original 10 s behavior.
        assert_eq!(AUTO_CLOSE_SECS, 10);
    }

    /// Regression test: triggering the popup again while it is already visible must only reset
    /// the countdown. The OS window must stay visible at the same non-empty rectangle in the
    /// bottom-right of the primary work area. Before the fix, the visible branch called
    /// SetWindowPos(HWND_TOPMOST, 0, 0, 0, 0, SWP_NOACTIVATE) without SWP_NOMOVE | SWP_NOSIZE,
    /// which moved the window to (0,0) and shrank it to 0x0 while the atomic flag stayed true.
    #[test]
    fn reset_while_visible_keeps_position_size_and_visibility() {
        let (event_tx, event_rx) = mpsc::channel::<String>();
        let ctrl = spawn(
            || {},
            move |msg| {
                let _ = event_tx.send(msg.to_string());
            },
        )
        .expect("spawn popup thread");
        let req = |sound: bool| PopupRequest {
            name: "回归测试".into(),
            time: "12:00:00".into(),
            sound,
            wav: None,
            lang: Lang::Zh,
            auto_close_secs: AUTO_CLOSE_SECS,
        };

        // First show (no sound).
        ctrl.show(req(false));
        wait_for(&event_rx, "popup_shown", Duration::from_secs(3));
        std::thread::sleep(Duration::from_millis(300));
        let rect1 = window_rect().expect("window rect after first show");
        assert!(is_visible(), "atomic flag must be true after show");
        assert!(is_window_visible(), "popup must be OS-visible after show");

        let (w1, h1) = (rect1.2 - rect1.0, rect1.3 - rect1.1);
        assert!(w1 > 0 && h1 > 0, "popup rect must be non-empty, got {rect1:?}");
        let wa = work_area().expect("primary work area");
        assert!(
            rect1.0 > wa.0 && rect1.1 > wa.1,
            "popup must not sit at the work-area origin / (0,0): {rect1:?}"
        );
        assert!(
            rect1.2 <= wa.2 && rect1.3 <= wa.3,
            "popup must be inside the work area: {rect1:?} vs {wa:?}"
        );
        assert!(
            (wa.2 - rect1.2) >= 0 && (wa.2 - rect1.2) <= w1,
            "popup right edge should hug the work-area right edge: {rect1:?} vs {wa:?}"
        );
        assert!(
            (wa.3 - rect1.3) >= 0 && (wa.3 - rect1.3) <= h1,
            "popup bottom edge should hug the work-area bottom edge: {rect1:?} vs {wa:?}"
        );
        assert!(
            rect1.2 > (wa.0 + wa.2) / 2 && rect1.3 > (wa.1 + wa.3) / 2,
            "popup should be in the bottom-right quadrant: {rect1:?} vs {wa:?}"
        );

        // Trigger again while visible -> popup_reset. This is the regression path.
        ctrl.show(req(false));
        let reset_msg = wait_for(&event_rx, "popup_reset", Duration::from_secs(3));
        std::thread::sleep(Duration::from_millis(350));
        let rect2 = window_rect().expect("window rect after reset");
        assert!(is_visible(), "atomic flag must stay true after reset");
        assert!(is_window_visible(), "popup must remain OS-visible after reset");
        assert_eq!(rect2, rect1, "reset must not move or resize the popup");
        assert!(rect2.2 - rect2.0 > 0 && rect2.3 - rect2.1 > 0, "rect must stay non-empty");
        assert!(
            !(rect2.0 == 0 && rect2.1 == 0),
            "popup was moved to (0,0): {rect2:?}"
        );
        assert!(
            !(rect2.2 == 0 && rect2.3 == 0),
            "popup was resized to 0x0: {rect2:?}"
        );

        // Several more resets in a row must keep it visible in place (no drift, no flicker-close).
        for _ in 0..3 {
            ctrl.show(req(false));
            wait_for(&event_rx, "popup_reset", Duration::from_secs(3));
            std::thread::sleep(Duration::from_millis(120));
            assert!(is_window_visible(), "popup must remain visible after repeated resets");
            assert_eq!(window_rect(), Some(rect1), "rect must not drift across repeated resets");
        }
        assert!(reset_msg.contains("visible=true"), "reset event should report visibility: {reset_msg}");

        // Still visible after the resets (countdown was reset, the window was not hidden/closed).
        std::thread::sleep(Duration::from_millis(400));
        assert!(is_window_visible(), "popup must still be visible after reset settling");
        assert_eq!(window_rect(), Some(rect1));

        ctrl.quit();
        std::thread::sleep(Duration::from_millis(300));
    }
}