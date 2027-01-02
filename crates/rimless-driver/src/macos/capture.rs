use std::ffi::{c_char, CStr};

use rimless_proto::{ContextScope, LogicalRect};

use crate::{CapturedContext, DriverError, Result};

#[repr(C)]
struct RimlessCapturedContext {
    app_id: *mut c_char,
    window_title: *mut c_char,
    display_id: *mut c_char,
    rect_x: i32,
    rect_y: i32,
    rect_w: u32,
    rect_h: u32,
    has_rect: bool,
    dpi_scale: f32,
    png_bytes: *mut u8,
    png_len: usize,
}

impl Default for RimlessCapturedContext {
    fn default() -> Self {
        Self {
            app_id: std::ptr::null_mut(),
            window_title: std::ptr::null_mut(),
            display_id: std::ptr::null_mut(),
            rect_x: 0,
            rect_y: 0,
            rect_w: 0,
            rect_h: 0,
            has_rect: false,
            dpi_scale: 1.0,
            png_bytes: std::ptr::null_mut(),
            png_len: 0,
        }
    }
}

extern "C" {
    fn rimless_preflight_screen_capture_access() -> bool;
    fn rimless_request_screen_capture_access() -> bool;
    fn rimless_capture_context(
        scope_kind: i32,
        target_display_id: u32,
        max_width: u32,
        out: *mut RimlessCapturedContext,
    ) -> i32;
    fn rimless_capture_context_free(ctx: *mut RimlessCapturedContext);
}

pub fn is_screen_capture_trusted() -> bool {
    unsafe { rimless_preflight_screen_capture_access() }
}

pub fn prompt_screen_capture_permission() -> bool {
    unsafe { rimless_request_screen_capture_access() }
}

fn cstr_opt(ptr: *const c_char) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    let s = unsafe { CStr::from_ptr(ptr) }
        .to_string_lossy()
        .trim()
        .to_owned();
    (!s.is_empty()).then_some(s)
}

fn parse_cg_display_id(display_id: Option<&str>) -> u32 {
    let Some(raw) = display_id else {
        return 0;
    };
    if let Ok(id) = raw.trim().parse::<u32>() {
        return id;
    }
    if let Some(rest) = raw.trim().strip_prefix("cg-") {
        if let Ok(id) = rest.parse::<u32>() {
            return id;
        }
    }
    0
}

pub fn capture_context(scope: &ContextScope, max_width: Option<u32>) -> Result<CapturedContext> {
    let (scope_kind, target_did) = match scope {
        ContextScope::MetadataOnly => (0, 0),
        ContextScope::ActiveWindow => (1, 0),
        ContextScope::Display { display_id } => (2, parse_cg_display_id(display_id.as_deref())),
    };

    let mut raw = RimlessCapturedContext::default();
    let rc = unsafe {
        rimless_capture_context(
            scope_kind,
            target_did,
            max_width.unwrap_or(1920),
            &mut raw as *mut _,
        )
    };

    if rc == -2 {
        return Err(DriverError::PermissionDenied);
    }
    if rc == -3 {
        return Err(DriverError::Platform(
            "ScreenCaptureKit single-frame capture requires macOS 14.0 or newer".into(),
        ));
    }
    if rc != 0 {
        return Err(DriverError::Platform(
            "macOS window/display capture failed".into(),
        ));
    }

    let result = CapturedContext {
        app_id: cstr_opt(raw.app_id),
        window_title: cstr_opt(raw.window_title),
        display_id: cstr_opt(raw.display_id),
        logical_rect: raw.has_rect.then_some(LogicalRect {
            x: raw.rect_x,
            y: raw.rect_y,
            width: raw.rect_w,
            height: raw.rect_h,
        }),
        dpi_scale: if raw.dpi_scale > 0.0 {
            raw.dpi_scale
        } else {
            1.0
        },
        png_bytes: if !raw.png_bytes.is_null() && raw.png_len > 0 {
            let slice = unsafe { std::slice::from_raw_parts(raw.png_bytes, raw.png_len) };
            Some(slice.to_vec())
        } else {
            None
        },
    };

    unsafe {
        rimless_capture_context_free(&mut raw as *mut _);
    }
    Ok(result)
}
