use std::path::Path;

use crate::{RecallError, Result};

#[cfg(target_os = "windows")]
fn utf16_null(value: &std::ffi::OsStr) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    value.encode_wide().chain(std::iter::once(0)).collect()
}

#[cfg(target_os = "windows")]
fn set_windows_clipboard(format: u32, bytes: &[u8]) -> Result<()> {
    use std::ptr;
    use windows_sys::Win32::Foundation::GlobalFree;
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GHND};

    unsafe {
        let memory = GlobalAlloc(GHND, bytes.len());
        if memory.is_null() {
            return Err(RecallError::Clipboard("allocation failed".into()));
        }
        let target = GlobalLock(memory);
        if target.is_null() {
            GlobalFree(memory);
            return Err(RecallError::Clipboard("allocation lock failed".into()));
        }
        ptr::copy_nonoverlapping(bytes.as_ptr(), target.cast(), bytes.len());
        GlobalUnlock(memory);

        if OpenClipboard(ptr::null_mut()) == 0 {
            GlobalFree(memory);
            return Err(RecallError::Clipboard("clipboard is busy".into()));
        }
        if EmptyClipboard() == 0 || SetClipboardData(format, memory).is_null() {
            CloseClipboard();
            GlobalFree(memory);
            return Err(RecallError::Clipboard("write failed".into()));
        }
        CloseClipboard();
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn hdrop_bytes(path: &Path) -> Vec<u8> {
    let wide = utf16_null(path.as_os_str());
    let mut bytes = vec![0_u8; 20 + (wide.len() + 1) * 2];
    bytes[0..4].copy_from_slice(&20_u32.to_le_bytes());
    bytes[16..20].copy_from_slice(&1_u32.to_le_bytes());
    for (index, unit) in wide.iter().chain(std::iter::once(&0)).enumerate() {
        bytes[20 + index * 2..22 + index * 2].copy_from_slice(&unit.to_le_bytes());
    }
    bytes
}

#[cfg(target_os = "windows")]
pub fn copy_file(path: &Path) -> Result<()> {
    use windows_sys::Win32::System::Ole::CF_HDROP;
    set_windows_clipboard(CF_HDROP.into(), &hdrop_bytes(path))
}

#[cfg(target_os = "windows")]
pub fn copy_text(text: &str) -> Result<()> {
    use windows_sys::Win32::System::Ole::CF_UNICODETEXT;
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes = unsafe { std::slice::from_raw_parts(wide.as_ptr().cast::<u8>(), wide.len() * 2) };
    set_windows_clipboard(CF_UNICODETEXT.into(), bytes)
}

#[cfg(target_os = "macos")]
pub fn copy_file(path: &Path) -> Result<()> {
    use objc2::msg_send;
    use objc2_app_kit::NSPasteboard;
    use objc2_foundation::{NSArray, NSString, NSURL};

    let value = NSString::from_str(&path.to_string_lossy());
    let url = NSURL::fileURLWithPath(&value);
    let urls = NSArray::from_retained_slice(&[url]);
    let pasteboard = NSPasteboard::generalPasteboard();
    pasteboard.clearContents();
    let written: bool = unsafe { msg_send![&*pasteboard, writeObjects: &*urls] };
    if !written {
        return Err(RecallError::Clipboard("write failed".into()));
    }
    Ok(())
}

#[cfg(target_os = "macos")]
pub fn copy_text(text: &str) -> Result<()> {
    use objc2_app_kit::{NSPasteboard, NSPasteboardTypeString};
    use objc2_foundation::NSString;
    let pasteboard = NSPasteboard::generalPasteboard();
    pasteboard.clearContents();
    if !pasteboard.setString_forType(&NSString::from_str(text), unsafe { NSPasteboardTypeString }) {
        return Err(RecallError::Clipboard("write failed".into()));
    }
    Ok(())
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
pub fn copy_file(_path: &Path) -> Result<()> {
    Err(RecallError::InvalidInput(
        "File clipboard copy is available on Windows and macOS".into(),
    ))
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
pub fn copy_text(_text: &str) -> Result<()> {
    Err(RecallError::InvalidInput(
        "Clipboard copy is available on Windows and macOS".into(),
    ))
}

#[cfg(all(test, target_os = "windows"))]
mod tests {
    use super::*;

    #[test]
    fn hdrop_is_wide_and_double_null_terminated() {
        let bytes = hdrop_bytes(Path::new(r"C:\媒体\river 🌊.jpg"));
        assert_eq!(&bytes[0..4], &20_u32.to_le_bytes());
        assert_eq!(&bytes[16..20], &1_u32.to_le_bytes());
        assert_eq!(&bytes[bytes.len() - 4..], &[0, 0, 0, 0]);
    }
}
