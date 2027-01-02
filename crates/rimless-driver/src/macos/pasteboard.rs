use crate::{DriverError, Result};
use core_foundation::{
    base::TCFType,
    data::{CFData, CFDataRef},
    string::{CFString, CFStringRef},
};
use std::{
    ffi::{c_char, CString, OsStr},
    os::unix::ffi::OsStrExt,
    path::PathBuf,
};

extern "C" {
    fn rimless_pb_count() -> i64;
    fn rimless_pb_is_concealed() -> bool;
    fn rimless_pb_read(format: CFStringRef) -> CFDataRef;
    fn rimless_pb_write(
        format: CFStringRef,
        bytes: *const u8,
        len: usize,
        fallback: *const u8,
        fallback_len: usize,
    ) -> bool;
    fn rimless_pb_files(paths: *const *const c_char, count: usize) -> bool;
}

pub fn clipboard_change_count() -> Option<i64> {
    let count = unsafe { rimless_pb_count() };
    (count >= 0).then_some(count)
}

pub fn is_clipboard_concealed() -> bool {
    unsafe { rimless_pb_is_concealed() }
}

fn read(format: &str) -> Option<CFData> {
    let ty = CFString::new(format);
    // ARC transfers one retain across the bridge, including for zero-length data.
    let data = unsafe { rimless_pb_read(ty.as_concrete_TypeRef()) };
    (!data.is_null()).then(|| unsafe { CFData::wrap_under_create_rule(data) })
}

fn written(ok: bool) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err(DriverError::Platform("NSPasteboard write failed".into()))
    }
}

fn write(format: &str, bytes: &[u8], fallback: Option<&str>) -> Result<()> {
    let ty = CFString::new(format);
    let text = fallback.unwrap_or_default();
    written(unsafe {
        rimless_pb_write(
            ty.as_concrete_TypeRef(),
            bytes.as_ptr(),
            bytes.len(),
            text.as_ptr(),
            text.len(),
        )
    })
}

pub fn get_clipboard_image_png() -> Result<Option<Vec<u8>>> {
    Ok(read("public.png")
        .filter(|d| !d.bytes().is_empty())
        .map(|d| d.bytes().to_vec()))
}
pub fn set_clipboard_image_png(png: &[u8]) -> Result<()> {
    if png.is_empty() {
        return Ok(());
    }
    write("public.png", png, None)
}
pub fn get_clipboard_html() -> Result<Option<String>> {
    Ok(read("public.html")
        .filter(|d| !d.bytes().is_empty())
        .and_then(|d| String::from_utf8(d.bytes().to_vec()).ok()))
}
pub fn set_clipboard_html(html: &str, plain_text: Option<&str>) -> Result<()> {
    if html.is_empty() {
        return Ok(());
    }
    write("public.html", html.as_bytes(), plain_text)
}
pub fn get_clipboard_text() -> Result<Option<String>> {
    Ok(read("public.utf8-plain-text").and_then(|d| String::from_utf8(d.bytes().to_vec()).ok()))
}
pub fn set_clipboard_text(text: &str) -> Result<()> {
    write("public.utf8-plain-text", text.as_bytes(), None)
}
pub fn get_clipboard_files() -> Result<Vec<PathBuf>> {
    let Some(data) = read("public.file-url") else {
        return Ok(vec![]);
    };
    Ok(data
        .bytes()
        .split(|b| *b == 0)
        .filter(|p| !p.is_empty())
        .map(|p| PathBuf::from(OsStr::from_bytes(p)))
        .filter(|p| p.is_file())
        .collect())
}
pub fn set_clipboard_files(paths: &[PathBuf]) -> Result<()> {
    if paths.is_empty() {
        return Ok(());
    }
    let names = paths
        .iter()
        .map(|p| CString::new(p.as_os_str().as_bytes()))
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|_| DriverError::Platform("invalid clipboard path".into()))?;
    let ptrs: Vec<_> = names.iter().map(|p| p.as_ptr()).collect();
    written(unsafe { rimless_pb_files(ptrs.as_ptr(), ptrs.len()) })
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pasteboard_change_count_and_png_probe_do_not_crash() {
        let _ = clipboard_change_count();
        let _ = is_clipboard_concealed();
        let _ = get_clipboard_image_png();
        let _ = get_clipboard_html();
        let _ = get_clipboard_files();
    }
}
