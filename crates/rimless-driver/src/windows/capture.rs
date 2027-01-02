use std::io::Cursor;
use std::mem::size_of;

use rimless_proto::{ContextScope, LogicalRect};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC,
    SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HGDIOBJ, SRCCOPY,
};
use windows::Win32::Graphics::Gdi::{MonitorFromWindow, MONITOR_DEFAULTTONEAREST};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetWindowRect, GetWindowTextLengthW, GetWindowTextW,
};

use crate::windows::display::{enumerate_displays, foreground_app};
use crate::{CapturedContext, DriverError, Result};

pub fn is_screen_capture_trusted() -> bool {
    true
}

pub fn prompt_screen_capture_permission() -> bool {
    true
}

fn window_title(hwnd: HWND) -> Option<String> {
    let len = unsafe { GetWindowTextLengthW(hwnd) };
    if len <= 0 {
        return None;
    }
    let mut buf = vec![0u16; (len as usize) + 1];
    let read = unsafe { GetWindowTextW(hwnd, &mut buf) };
    if read <= 0 {
        return None;
    }
    let s = String::from_utf16_lossy(&buf[..read as usize])
        .trim()
        .to_owned();
    (!s.is_empty()).then_some(s)
}

fn window_frame_rect(hwnd: HWND) -> Option<RECT> {
    let mut rect = RECT::default();
    let dwm_ok = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut rect as *mut RECT as *mut _,
            size_of::<RECT>() as u32,
        )
    }
    .is_ok();
    if !dwm_ok && unsafe { GetWindowRect(hwnd, &mut rect) }.is_err() {
        return None;
    }
    if rect.right > rect.left && rect.bottom > rect.top {
        Some(rect)
    } else {
        None
    }
}

fn window_dpi_scale(hwnd: HWND) -> f32 {
    let hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    let mut dpi_x = 96u32;
    let mut dpi_y = 96u32;
    if unsafe { GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) }.is_ok()
        && dpi_x > 0
    {
        (dpi_x as f32) / 96.0
    } else {
        1.0
    }
}

fn capture_screen_rect_png(rect: RECT, max_width: Option<u32>) -> Result<Vec<u8>> {
    let width = (rect.right - rect.left).max(0) as u32;
    let height = (rect.bottom - rect.top).max(0) as u32;
    if width == 0 || height == 0 || width > 16_384 || height > 16_384 {
        return Err(DriverError::Platform(format!(
            "invalid capture dimensions {width}x{height}"
        )));
    }

    let screen_dc = unsafe { GetDC(None) };
    if screen_dc.is_invalid() {
        return Err(DriverError::Platform("GetDC(None) failed".into()));
    }

    let mem_dc = unsafe { CreateCompatibleDC(Some(screen_dc)) };
    if mem_dc.is_invalid() {
        unsafe {
            let _ = ReleaseDC(None, screen_dc);
        }
        return Err(DriverError::Platform("CreateCompatibleDC failed".into()));
    }

    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width as i32,
            biHeight: -(height as i32), // top-down DIB
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
    let hbm =
        match unsafe { CreateDIBSection(Some(mem_dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) } {
            Ok(bm) if !bm.is_invalid() && !bits.is_null() => bm,
            Ok(_) => {
                unsafe {
                    let _ = DeleteDC(mem_dc);
                    let _ = ReleaseDC(None, screen_dc);
                }
                return Err(DriverError::Platform(
                    "CreateDIBSection returned null".into(),
                ));
            }
            Err(e) => {
                unsafe {
                    let _ = DeleteDC(mem_dc);
                    let _ = ReleaseDC(None, screen_dc);
                }
                return Err(DriverError::Platform(format!(
                    "CreateDIBSection failed: {e}"
                )));
            }
        };

    let old_obj = unsafe { SelectObject(mem_dc, HGDIOBJ(hbm.0)) };
    let blt_res = unsafe {
        BitBlt(
            mem_dc,
            0,
            0,
            width as i32,
            height as i32,
            Some(screen_dc),
            rect.left,
            rect.top,
            SRCCOPY,
        )
    };

    let raw_bgra = if blt_res.is_ok() {
        let len = (width as usize) * (height as usize) * 4;
        let slice = unsafe { std::slice::from_raw_parts(bits as *const u8, len) };
        Some(slice.to_vec())
    } else {
        None
    };

    unsafe {
        let _ = SelectObject(mem_dc, old_obj);
        let _ = DeleteObject(HGDIOBJ(hbm.0));
        let _ = DeleteDC(mem_dc);
        let _ = ReleaseDC(None, screen_dc);
    }

    let bgra = raw_bgra.ok_or_else(|| DriverError::Platform("BitBlt capture failed".into()))?;
    encode_bgra_to_png(&bgra, width, height, max_width)
}

fn encode_bgra_to_png(
    bgra: &[u8],
    src_w: u32,
    src_h: u32,
    max_width: Option<u32>,
) -> Result<Vec<u8>> {
    let (dst_w, dst_h) = match max_width {
        Some(limit) if limit > 0 && src_w > limit => {
            let scaled_h = (((src_h as u64) * (limit as u64)) / (src_w as u64)).max(1) as u32;
            (limit, scaled_h)
        }
        _ => (src_w, src_h),
    };

    let mut rgb = Vec::with_capacity((dst_w as usize) * (dst_h as usize) * 3);
    if dst_w == src_w && dst_h == src_h {
        for px in bgra.chunks_exact(4) {
            rgb.push(px[2]);
            rgb.push(px[1]);
            rgb.push(px[0]);
        }
    } else {
        for y in 0..dst_h {
            let fy = ((y as f64) + 0.5) * (src_h as f64) / (dst_h as f64) - 0.5;
            let y0 = (fy.floor().max(0.0) as usize).min((src_h - 1) as usize);
            let y1 = (y0 + 1).min((src_h - 1) as usize);
            let wy = (fy - (y0 as f64)).clamp(0.0, 1.0);
            let row0 = y0 * (src_w as usize) * 4;
            let row1 = y1 * (src_w as usize) * 4;
            for x in 0..dst_w {
                let fx = ((x as f64) + 0.5) * (src_w as f64) / (dst_w as f64) - 0.5;
                let x0 = (fx.floor().max(0.0) as usize).min((src_w - 1) as usize);
                let x1 = (x0 + 1).min((src_w - 1) as usize);
                let wx = (fx - (x0 as f64)).clamp(0.0, 1.0);

                let i00 = row0 + x0 * 4;
                let i10 = row0 + x1 * 4;
                let i01 = row1 + x0 * 4;
                let i11 = row1 + x1 * 4;
                let w00 = (1.0 - wx) * (1.0 - wy);
                let w10 = wx * (1.0 - wy);
                let w01 = (1.0 - wx) * wy;
                let w11 = wx * wy;

                for ch in [2usize, 1, 0] {
                    let v = (bgra[i00 + ch] as f64) * w00
                        + (bgra[i10 + ch] as f64) * w10
                        + (bgra[i01 + ch] as f64) * w01
                        + (bgra[i11 + ch] as f64) * w11;
                    rgb.push(v.round().clamp(0.0, 255.0) as u8);
                }
            }
        }
    }

    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(Cursor::new(&mut out), dst_w, dst_h);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .map_err(|e| DriverError::Platform(format!("PNG header failed: {e}")))?;
        writer
            .write_image_data(&rgb)
            .map_err(|e| DriverError::Platform(format!("PNG encode failed: {e}")))?;
    }
    Ok(out)
}

pub fn capture_context(scope: &ContextScope, max_width: Option<u32>) -> Result<CapturedContext> {
    let app_id = foreground_app();
    let hwnd = unsafe { GetForegroundWindow() };

    match scope {
        ContextScope::MetadataOnly => {
            let (title, rect, dpi) = if !hwnd.0.is_null() {
                (
                    window_title(hwnd),
                    window_frame_rect(hwnd).map(|r| LogicalRect {
                        x: r.left,
                        y: r.top,
                        width: (r.right - r.left) as u32,
                        height: (r.bottom - r.top) as u32,
                    }),
                    window_dpi_scale(hwnd),
                )
            } else {
                (None, None, 1.0)
            };
            Ok(CapturedContext {
                app_id,
                window_title: title,
                display_id: None,
                logical_rect: rect,
                dpi_scale: dpi,
                png_bytes: None,
            })
        }
        ContextScope::ActiveWindow => {
            if !hwnd.0.is_null() {
                if let Some(rect) = window_frame_rect(hwnd) {
                    let w = (rect.right - rect.left) as u32;
                    let h = (rect.bottom - rect.top) as u32;
                    if w >= 32 && h >= 32 {
                        let dpi = window_dpi_scale(hwnd);
                        let png = capture_screen_rect_png(rect, max_width)?;
                        return Ok(CapturedContext {
                            app_id,
                            window_title: window_title(hwnd),
                            display_id: None,
                            logical_rect: Some(LogicalRect {
                                x: rect.left,
                                y: rect.top,
                                width: w,
                                height: h,
                            }),
                            dpi_scale: dpi,
                            png_bytes: Some(png),
                        });
                    }
                }
            }
            capture_context(&ContextScope::Display { display_id: None }, max_width)
        }
        ContextScope::Display { display_id } => {
            let displays = enumerate_displays()?;
            let chosen = display_id
                .as_deref()
                .and_then(|want| displays.iter().find(|d| d.display_id == want))
                .or_else(|| displays.iter().find(|d| d.primary))
                .or_else(|| displays.first())
                .ok_or_else(|| DriverError::Platform("no active Windows displays found".into()))?;
            let rect = RECT {
                left: chosen.logical_rect.x,
                top: chosen.logical_rect.y,
                right: chosen.logical_rect.x + chosen.logical_rect.width as i32,
                bottom: chosen.logical_rect.y + chosen.logical_rect.height as i32,
            };
            let png = capture_screen_rect_png(rect, max_width)?;
            Ok(CapturedContext {
                app_id,
                window_title: None,
                display_id: Some(chosen.display_id.clone()),
                logical_rect: Some(chosen.logical_rect),
                dpi_scale: chosen.dpi_scale,
                png_bytes: Some(png),
            })
        }
    }
}
