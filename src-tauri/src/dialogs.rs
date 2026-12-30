//! Native shell helpers: multi-select photo picker and the Windows camera privacy shortcut.
//! Dialog title/filter and error messages are generated in the requested `Lang` (the OS
//! supplies the standard dialog buttons).

use crate::i18n::{self, Lang};
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::Controls::Dialogs::{
    CommDlgExtendedError, GetOpenFileNameW, OFN_ALLOWMULTISELECT, OFN_EXPLORER, OFN_FILEMUSTEXIST,
    OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST, OPENFILENAMEW,
};

/// Native multi-select file picker. Runs on its own STA thread so it never blocks the Tauri
/// main thread. Returns absolute paths; an empty vec means the user cancelled.
pub fn pick_photos(lang: Lang) -> Result<Vec<String>, String> {
    std::thread::Builder::new()
        .name("pick-photos".into())
        .spawn(move || pick_photos_blocking(lang))
        .map_err(|e| i18n::err_picker_thread(lang, &e.to_string()))?
        .join()
        .map_err(|_| i18n::err_picker_crashed(lang).to_string())?
}

fn pick_photos_blocking(lang: Lang) -> Result<Vec<String>, String> {
    unsafe {
        let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let filter: Vec<u16> = i18n::photo_picker_filter(lang).encode_utf16().collect();
        let title: Vec<u16> = i18n::photo_picker_title(lang).encode_utf16().chain(std::iter::once(0)).collect();
        let mut buffer = vec![0u16; 65536];
        let mut ofn = OPENFILENAMEW::default();
        ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
        ofn.lpstrFilter = PCWSTR(filter.as_ptr());
        ofn.lpstrFile = PWSTR(buffer.as_mut_ptr());
        ofn.nMaxFile = buffer.len() as u32;
        ofn.lpstrTitle = PCWSTR(title.as_ptr());
        ofn.Flags = OFN_ALLOWMULTISELECT
            | OFN_EXPLORER
            | OFN_FILEMUSTEXIST
            | OFN_PATHMUSTEXIST
            | OFN_NOCHANGEDIR;
        let ok = GetOpenFileNameW(&mut ofn).as_bool();
        let result = if ok {
            Ok(parse_selection(&buffer))
        } else {
            let err = CommDlgExtendedError();
            if err.0 == 0 {
                Ok(Vec::new())
            } else {
                Err(i18n::err_picker_failed(lang, err.0))
            }
        };
        if hr.is_ok() {
            CoUninitialize();
        }
        result
    }
}

/// Parse the GetOpenFileNameW multi-select buffer: either one full path or
/// <directory> NUL <file1> NUL <file2> NUL ... NUL.
fn parse_selection(buffer: &[u16]) -> Vec<String> {
    let Some(first_end) = buffer.iter().position(|&c| c == 0) else {
        return Vec::new();
    };
    let first = OsString::from_wide(&buffer[..first_end]).to_string_lossy().to_string();
    let mut rest = &buffer[first_end + 1..];
    let mut names: Vec<String> = Vec::new();
    loop {
        match rest.iter().position(|&c| c == 0) {
            Some(0) | None => break,
            Some(i) => {
                names.push(OsString::from_wide(&rest[..i]).to_string_lossy().to_string());
                rest = &rest[i + 1..];
            }
        }
    }
    if names.is_empty() {
        vec![first]
    } else {
        let dir = std::path::PathBuf::from(&first);
        names
            .into_iter()
            .map(|n| dir.join(n).to_string_lossy().to_string())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::parse_selection;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    #[test]
    fn parses_single_path() {
        let buf = wide("C:\\photos\\only.jpg");
        assert_eq!(parse_selection(&buf), vec!["C:\\photos\\only.jpg".to_string()]);
    }

    #[test]
    fn parses_multi_select_buffer() {
        let mut buf: Vec<u16> = Vec::new();
        buf.extend(wide("C:\\photos\\"));
        buf.extend(wide("a.jpg"));
        buf.extend(wide("b c.png"));
        buf.push(0);
        let out = parse_selection(&buf);
        assert_eq!(out, vec!["C:\\photos\\a.jpg".to_string(), "C:\\photos\\b c.png".to_string()]);
    }
}

/// Opens Windows Settings -> Privacy & security -> Camera (desktop apps access).
pub fn open_camera_privacy(lang: Lang) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    std::process::Command::new("cmd")
        .args(["/C", "start", "", "ms-settings:privacy-webcam"])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map(|_| ())
        .map_err(|e| i18n::err_open_privacy(lang, &e.to_string()))
}
