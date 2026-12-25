use std::ffi::{c_char, c_void};

use crate::{DriverError, Result};

#[link(name = "AppKit", kind = "framework")]
#[link(name = "objc")]
extern "C" {
    fn objc_getClass(name: *const c_char) -> *const c_void;
    fn sel_registerName(name: *const c_char) -> *const c_void;
    fn objc_msgSend();
}

unsafe fn send_0_ptr(obj: *const c_void, sel: &std::ffi::CStr) -> *const c_void {
    if obj.is_null() {
        return std::ptr::null();
    }
    let s = sel_registerName(sel.as_ptr());
    let f: unsafe extern "C" fn(*const c_void, *const c_void) -> *const c_void =
        std::mem::transmute(objc_msgSend as *const ());
    f(obj, s)
}

unsafe fn send_0_isize(obj: *const c_void, sel: &std::ffi::CStr) -> isize {
    if obj.is_null() {
        return 0;
    }
    let s = sel_registerName(sel.as_ptr());
    let f: unsafe extern "C" fn(*const c_void, *const c_void) -> isize =
        std::mem::transmute(objc_msgSend as *const ());
    f(obj, s)
}

unsafe fn send_0_usize(obj: *const c_void, sel: &std::ffi::CStr) -> usize {
    if obj.is_null() {
        return 0;
    }
    let s = sel_registerName(sel.as_ptr());
    let f: unsafe extern "C" fn(*const c_void, *const c_void) -> usize =
        std::mem::transmute(objc_msgSend as *const ());
    f(obj, s)
}

unsafe fn send_1_ptr(
    obj: *const c_void,
    sel: &std::ffi::CStr,
    arg1: *const c_void,
) -> *const c_void {
    if obj.is_null() {
        return std::ptr::null();
    }
    let s = sel_registerName(sel.as_ptr());
    let f: unsafe extern "C" fn(*const c_void, *const c_void, *const c_void) -> *const c_void =
        std::mem::transmute(objc_msgSend as *const ());
    f(obj, s, arg1)
}

unsafe fn nsstring_from_cstr(s: &std::ffi::CStr) -> *const c_void {
    let cls = objc_getClass(c"NSString".as_ptr());
    send_1_ptr(cls, c"stringWithUTF8String:", s.as_ptr() as *const c_void)
}

/// Fast monotonic macOS `NSPasteboard.generalPasteboard.changeCount` so polling skips
/// reading large clipboard payloads unless the clipboard actually changed.
pub fn clipboard_change_count() -> Option<i64> {
    unsafe {
        let cls = objc_getClass(c"NSPasteboard".as_ptr());
        let pb = send_0_ptr(cls, c"generalPasteboard");
        if pb.is_null() {
            return None;
        }
        Some(send_0_isize(pb, c"changeCount") as i64)
    }
}

/// Reads compressed PNG bytes (`public.png`, with automatic `public.tiff` -> PNG conversion
/// for apps like Preview/Safari/Finder) from the macOS general pasteboard when present.
pub fn get_clipboard_image_png() -> Result<Option<Vec<u8>>> {
    unsafe {
        let pool_cls = objc_getClass(c"NSAutoreleasePool".as_ptr());
        let pool = send_0_ptr(send_0_ptr(pool_cls, c"alloc"), c"init");

        let pb_cls = objc_getClass(c"NSPasteboard".as_ptr());
        let pb = send_0_ptr(pb_cls, c"generalPasteboard");
        let png_type = nsstring_from_cstr(c"public.png");
        let mut ns_data = send_1_ptr(pb, c"dataForType:", png_type);

        // Fallback: convert `public.tiff` pasteboard images to PNG via `NSBitmapImageRep`.
        if ns_data.is_null() {
            let tiff_type = nsstring_from_cstr(c"public.tiff");
            let tiff_data = send_1_ptr(pb, c"dataForType:", tiff_type);
            if !tiff_data.is_null() {
                let rep_cls = objc_getClass(c"NSBitmapImageRep".as_ptr());
                let rep = send_1_ptr(rep_cls, c"imageRepWithData:", tiff_data);
                if !rep.is_null() {
                    let dict_cls = objc_getClass(c"NSDictionary".as_ptr());
                    let empty_dict = send_0_ptr(dict_cls, c"dictionary");
                    let sel_repr =
                        sel_registerName(c"representationUsingType:properties:".as_ptr());
                    let make_repr: unsafe extern "C" fn(
                        *const c_void,
                        *const c_void,
                        usize,
                        *const c_void,
                    ) -> *const c_void = std::mem::transmute(objc_msgSend as *const ());
                    // `NSBitmapImageFileTypePNG = 4`
                    ns_data = make_repr(rep, sel_repr, 4, empty_dict);
                }
            }
        }

        let result = if !ns_data.is_null() {
            let len = send_0_usize(ns_data, c"length");
            let ptr = send_0_ptr(ns_data, c"bytes") as *const u8;
            if len > 0 && !ptr.is_null() {
                Some(std::slice::from_raw_parts(ptr, len).to_vec())
            } else {
                None
            }
        } else {
            None
        };

        if !pool.is_null() {
            let _ = send_0_ptr(pool, c"drain");
        }
        Ok(result)
    }
}

/// Writes compressed PNG bytes (`public.png`) to the macOS general pasteboard.
pub fn set_clipboard_image_png(png: &[u8]) -> Result<()> {
    if png.is_empty() {
        return Ok(());
    }
    unsafe {
        let pool_cls = objc_getClass(c"NSAutoreleasePool".as_ptr());
        let pool = send_0_ptr(send_0_ptr(pool_cls, c"alloc"), c"init");

        let pb_cls = objc_getClass(c"NSPasteboard".as_ptr());
        let pb = send_0_ptr(pb_cls, c"generalPasteboard");
        if pb.is_null() {
            if !pool.is_null() {
                let _ = send_0_ptr(pool, c"drain");
            }
            return Err(DriverError::Platform(
                "NSPasteboard.generalPasteboard returned null".into(),
            ));
        }

        let _ = send_0_isize(pb, c"clearContents");

        let data_cls = objc_getClass(c"NSData".as_ptr());
        let sel_data = sel_registerName(c"dataWithBytes:length:".as_ptr());
        let make_data: unsafe extern "C" fn(
            *const c_void,
            *const c_void,
            *const u8,
            usize,
        ) -> *const c_void = std::mem::transmute(objc_msgSend as *const ());
        let ns_data = make_data(data_cls, sel_data, png.as_ptr(), png.len());

        let png_type = nsstring_from_cstr(c"public.png");
        let sel_set = sel_registerName(c"setData:forType:".as_ptr());
        let set_data: unsafe extern "C" fn(
            *const c_void,
            *const c_void,
            *const c_void,
            *const c_void,
        ) -> bool = std::mem::transmute(objc_msgSend as *const ());
        let ok = !ns_data.is_null() && set_data(pb, sel_set, ns_data, png_type);

        if !pool.is_null() {
            let _ = send_0_ptr(pool, c"drain");
        }
        if ok {
            Ok(())
        } else {
            Err(DriverError::Platform(
                "NSPasteboard setData:forType:(public.png) failed".into(),
            ))
        }
    }
}

/// Reads UTF-8 HTML (`public.html`) from the macOS general pasteboard when present.
pub fn get_clipboard_html() -> Result<Option<String>> {
    unsafe {
        let pool_cls = objc_getClass(c"NSAutoreleasePool".as_ptr());
        let pool = send_0_ptr(send_0_ptr(pool_cls, c"alloc"), c"init");

        let pb_cls = objc_getClass(c"NSPasteboard".as_ptr());
        let pb = send_0_ptr(pb_cls, c"generalPasteboard");
        let html_type = nsstring_from_cstr(c"public.html");
        let ns_data = send_1_ptr(pb, c"dataForType:", html_type);

        let result = if !ns_data.is_null() {
            let len = send_0_usize(ns_data, c"length");
            let ptr = send_0_ptr(ns_data, c"bytes") as *const u8;
            if len > 0 && !ptr.is_null() {
                let bytes = std::slice::from_raw_parts(ptr, len);
                String::from_utf8(bytes.to_vec()).ok()
            } else {
                None
            }
        } else {
            None
        };

        if !pool.is_null() {
            let _ = send_0_ptr(pool, c"drain");
        }
        Ok(result)
    }
}

/// Writes UTF-8 HTML (`public.html`) and optional plain-text fallback (`public.utf8-plain-text`)
/// atomically to the macOS general pasteboard.
pub fn set_clipboard_html(html: &str, plain_text: Option<&str>) -> Result<()> {
    if html.is_empty() {
        return Ok(());
    }
    unsafe {
        let pool_cls = objc_getClass(c"NSAutoreleasePool".as_ptr());
        let pool = send_0_ptr(send_0_ptr(pool_cls, c"alloc"), c"init");

        let pb_cls = objc_getClass(c"NSPasteboard".as_ptr());
        let pb = send_0_ptr(pb_cls, c"generalPasteboard");
        if pb.is_null() {
            if !pool.is_null() {
                let _ = send_0_ptr(pool, c"drain");
            }
            return Err(DriverError::Platform(
                "NSPasteboard.generalPasteboard returned null".into(),
            ));
        }

        let _ = send_0_isize(pb, c"clearContents");

        let data_cls = objc_getClass(c"NSData".as_ptr());
        let sel_data = sel_registerName(c"dataWithBytes:length:".as_ptr());
        let make_data: unsafe extern "C" fn(
            *const c_void,
            *const c_void,
            *const u8,
            usize,
        ) -> *const c_void = std::mem::transmute(objc_msgSend as *const ());
        let sel_set = sel_registerName(c"setData:forType:".as_ptr());
        let set_data: unsafe extern "C" fn(
            *const c_void,
            *const c_void,
            *const c_void,
            *const c_void,
        ) -> bool = std::mem::transmute(objc_msgSend as *const ());

        let html_bytes = html.as_bytes();
        let ns_html = make_data(data_cls, sel_data, html_bytes.as_ptr(), html_bytes.len());
        let html_type = nsstring_from_cstr(c"public.html");
        let ok = !ns_html.is_null() && set_data(pb, sel_set, ns_html, html_type);

        if ok {
            if let Some(text) = plain_text.filter(|t| !t.is_empty()) {
                let text_bytes = text.as_bytes();
                let ns_text = make_data(data_cls, sel_data, text_bytes.as_ptr(), text_bytes.len());
                let text_type = nsstring_from_cstr(c"public.utf8-plain-text");
                if !ns_text.is_null() {
                    let _ = set_data(pb, sel_set, ns_text, text_type);
                }
            }
        }

        if !pool.is_null() {
            let _ = send_0_ptr(pool, c"drain");
        }
        if ok {
            Ok(())
        } else {
            Err(DriverError::Platform(
                "NSPasteboard setData:forType:(public.html) failed".into(),
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pasteboard_change_count_and_png_probe_do_not_crash() {
        let _ = clipboard_change_count();
        let _ = get_clipboard_image_png();
        let _ = get_clipboard_html();
    }
}
