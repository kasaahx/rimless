use std::io::Cursor;
use std::ptr::copy_nonoverlapping;

use windows::core::w;
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
    IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE,
};

use crate::{DriverError, Result};

const CF_DIB: u32 = 8;
const CF_UNICODETEXT: u32 = 13;
const CF_HDROP: u32 = 15;
const CF_DIBV5: u32 = 17;
const BI_RGB: u32 = 0;
const BI_BITFIELDS: u32 = 3;
const MAX_CLIPBOARD_IMAGE_DIM: u32 = 16_384;

/// Fast O(1) Windows clipboard change counter (`GetClipboardSequenceNumber`).
pub fn clipboard_change_count() -> Option<i64> {
    let seq = unsafe { GetClipboardSequenceNumber() };
    Some(seq as i64)
}

fn png_clipboard_format() -> Option<u32> {
    let fmt = unsafe { RegisterClipboardFormatW(w!("PNG")) };
    (fmt != 0).then_some(fmt)
}

fn html_clipboard_format() -> Option<u32> {
    let fmt = unsafe { RegisterClipboardFormatW(w!("HTML Format")) };
    (fmt != 0).then_some(fmt)
}

fn exclude_monitor_clipboard_format() -> Option<u32> {
    let fmt =
        unsafe { RegisterClipboardFormatW(w!("ExcludeClipboardContentFromMonitorProcessing")) };
    (fmt != 0).then_some(fmt)
}

fn can_include_in_history_clipboard_format() -> Option<u32> {
    let fmt = unsafe { RegisterClipboardFormatW(w!("CanIncludeInClipboardHistory")) };
    (fmt != 0).then_some(fmt)
}

/// Returns `true` when the active Windows clipboard carries standard password-manager
/// exclusion markers (`ExcludeClipboardContentFromMonitorProcessing` or
/// `CanIncludeInClipboardHistory == 0`).
pub fn is_clipboard_concealed() -> bool {
    if let Some(fmt) = exclude_monitor_clipboard_format() {
        if unsafe { IsClipboardFormatAvailable(fmt) }.is_ok() {
            return true;
        }
    }
    if let Some(fmt) = can_include_in_history_clipboard_format() {
        if unsafe { IsClipboardFormatAvailable(fmt) }.is_ok() {
            if let Ok(_guard) = ClipboardGuard::open() {
                if let Ok(Some(bytes)) = read_clipboard_format_bytes(fmt) {
                    if bytes.len() >= 4 {
                        let allowed = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
                        if allowed == 0 {
                            return true;
                        }
                    }
                }
            }
        }
    }
    false
}

use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, HWND_MESSAGE, WINDOW_EX_STYLE, WINDOW_STYLE,
};

struct ClipboardGuard(Option<HWND>);

impl ClipboardGuard {
    fn open() -> Result<Self> {
        Self::open_with(None)
    }

    fn for_write() -> Result<Self> {
        // EmptyClipboard needs a real owner before SetClipboardData can publish.
        let owner = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!(""),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                None,
                None,
            )
        }
        .map_err(|e| DriverError::Platform(format!("Clipboard owner: {e}")))?;
        Self::open_with(Some(owner))
    }

    fn open_with(owner: Option<HWND>) -> Result<Self> {
        // Retry up to 250ms (10 x 25ms) so Windows Clipboard History / Ditto lock contention
        // never drops a synced screenshot.
        let mut last_err = None;
        for _ in 0..10 {
            match unsafe { OpenClipboard(owner) } {
                Ok(()) => return Ok(Self(owner)),
                Err(e) => last_err = Some(e),
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        if let Some(hwnd) = owner {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
        }
        Err(DriverError::Platform(match last_err {
            Some(e) => format!("OpenClipboard failed: {e}"),
            None => "OpenClipboard failed".into(),
        }))
    }
}

impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
            if let Some(hwnd) = self.0 {
                let _ = DestroyWindow(hwnd);
            }
        }
    }
}

fn read_clipboard_format_bytes(fmt: u32) -> Result<Option<Vec<u8>>> {
    let handle = match unsafe { GetClipboardData(fmt) } {
        Ok(h) => h,
        Err(_) => return Ok(None),
    };
    if handle.0.is_null() {
        return Ok(None);
    }

    let hmem = HGLOBAL(handle.0);
    let size = unsafe { GlobalSize(hmem) };
    if size == 0 {
        return Ok(None);
    }
    let ptr = unsafe { GlobalLock(hmem) } as *const u8;
    if ptr.is_null() {
        return Ok(None);
    }
    let mut out = vec![0u8; size];
    unsafe {
        copy_nonoverlapping(ptr, out.as_mut_ptr(), size);
        let _ = GlobalUnlock(hmem);
    }
    Ok(Some(out))
}

unsafe fn set_clipboard_format_bytes(fmt: u32, data: &[u8]) -> Result<()> {
    let hmem = GlobalAlloc(GMEM_MOVEABLE, data.len())
        .map_err(|e| DriverError::Platform(format!("GlobalAlloc: {e}")))?;
    let dst = GlobalLock(hmem) as *mut u8;
    if dst.is_null() {
        let _ = GlobalFree(Some(hmem));
        return Err(DriverError::Platform("GlobalLock failed".into()));
    }
    copy_nonoverlapping(data.as_ptr(), dst, data.len());
    let _ = GlobalUnlock(hmem);
    if let Err(e) = SetClipboardData(fmt, Some(HANDLE(hmem.0))) {
        let _ = GlobalFree(Some(hmem));
        return Err(DriverError::Platform(format!(
            "SetClipboardData({fmt}): {e}"
        )));
    }
    Ok(())
}

/// Reads PNG image bytes from the Windows clipboard.
///
/// Prefers the native `"PNG"` format (zero re-encoding), and falls back to converting
/// `CF_DIBV5` or `CF_DIB` into PNG so screenshots from Windows Snipping Tool, Paint,
/// WeChat, Office, and Win+Shift+S sync seamlessly to macOS.
pub fn get_clipboard_image_png() -> Result<Option<Vec<u8>>> {
    let png_fmt = png_clipboard_format();
    let has_png = png_fmt
        .map(|fmt| unsafe { IsClipboardFormatAvailable(fmt) }.is_ok())
        .unwrap_or(false);
    let has_dibv5 = unsafe { IsClipboardFormatAvailable(CF_DIBV5) }.is_ok();
    let has_dib = unsafe { IsClipboardFormatAvailable(CF_DIB) }.is_ok();

    if !has_png && !has_dibv5 && !has_dib {
        return Ok(None);
    }

    let _guard = ClipboardGuard::open()?;

    if has_png {
        if let Some(fmt) = png_fmt {
            if let Some(bytes) = read_clipboard_format_bytes(fmt)? {
                if !bytes.is_empty() {
                    return Ok(Some(bytes));
                }
            }
        }
    }

    if has_dibv5 {
        if let Some(dib) = read_clipboard_format_bytes(CF_DIBV5)? {
            if let Some(png) = dib_to_png(&dib) {
                return Ok(Some(png));
            }
        }
    }

    if has_dib {
        if let Some(dib) = read_clipboard_format_bytes(CF_DIB)? {
            if let Some(png) = dib_to_png(&dib) {
                return Ok(Some(png));
            }
        }
    }

    Ok(None)
}

/// Writes PNG image bytes to the Windows clipboard under both `"PNG"` (for modern apps)
/// and canonical 32-bit `CF_DIB` (for Snipping Tool, Paint, Office, WeChat, etc.).
pub fn set_clipboard_image_png(png: &[u8]) -> Result<()> {
    if png.is_empty() {
        return Ok(());
    }
    let png_fmt = png_clipboard_format();
    let dib = png_to_dib(png);
    if png_fmt.is_none() && dib.is_none() {
        return Err(DriverError::Platform(
            "no supported clipboard image format available".into(),
        ));
    }

    let _guard = ClipboardGuard::for_write()?;
    unsafe {
        EmptyClipboard().map_err(|e| DriverError::Platform(format!("EmptyClipboard: {e}")))?;
        if let Some(fmt) = png_fmt {
            set_clipboard_format_bytes(fmt, png)?;
        }
        if let Some(ref dib_bytes) = dib {
            set_clipboard_format_bytes(CF_DIB, dib_bytes)?;
        }
    }
    Ok(())
}

/// Encodes an HTML fragment into the Microsoft `CF_HTML` (`"HTML Format"`) wire representation
/// with exact 10-digit UTF-8 byte offsets.
fn encode_cf_html(fragment: &str) -> Vec<u8> {
    const HEADER_TEMPLATE: &str = "Version:0.9\r\nStartHTML:0000000000\r\nEndHTML:0000000000\r\nStartFragment:0000000000\r\nEndFragment:0000000000\r\n";
    const PREFIX: &str = "<html>\r\n<body>\r\n<!--StartFragment-->";
    const SUFFIX: &str = "<!--EndFragment-->\r\n</body>\r\n</html>";

    let start_html = HEADER_TEMPLATE.len();
    let start_fragment = start_html + PREFIX.len();
    let end_fragment = start_fragment + fragment.len();
    let end_html = end_fragment + SUFFIX.len();

    let header = format!(
        "Version:0.9\r\nStartHTML:{start_html:010}\r\nEndHTML:{end_html:010}\r\nStartFragment:{start_fragment:010}\r\nEndFragment:{end_fragment:010}\r\n"
    );
    debug_assert_eq!(header.len(), HEADER_TEMPLATE.len());

    let mut out = Vec::with_capacity(end_html + 1);
    out.extend_from_slice(header.as_bytes());
    out.extend_from_slice(PREFIX.as_bytes());
    out.extend_from_slice(fragment.as_bytes());
    out.extend_from_slice(SUFFIX.as_bytes());
    out.push(0); // NUL terminator expected by legacy Win32 consumers
    out
}

/// Extracts the UTF-8 HTML fragment from a Windows `CF_HTML` (`"HTML Format"`) payload.
fn decode_cf_html(raw: &[u8]) -> Option<String> {
    let trimmed = match raw.iter().position(|&b| b == 0) {
        Some(pos) => &raw[..pos],
        None => raw,
    };
    let text = std::str::from_utf8(trimmed).ok()?;

    let mut start_frag: Option<usize> = None;
    let mut end_frag: Option<usize> = None;
    let mut start_html: Option<usize> = None;
    let mut end_html: Option<usize> = None;
    for line in text.lines() {
        if let Some(v) = line.strip_prefix("StartFragment:") {
            start_frag = v.trim().parse().ok();
        } else if let Some(v) = line.strip_prefix("EndFragment:") {
            end_frag = v.trim().parse().ok();
        } else if let Some(v) = line.strip_prefix("StartHTML:") {
            start_html = v.trim().parse().ok();
        } else if let Some(v) = line.strip_prefix("EndHTML:") {
            end_html = v.trim().parse().ok();
        } else if line.trim_start().starts_with('<') {
            break;
        }
    }

    if let (Some(s), Some(e)) = (start_frag, end_frag) {
        if s < e && e <= trimmed.len() {
            if let Ok(frag) = std::str::from_utf8(&trimmed[s..e]) {
                if !frag.is_empty() {
                    return Some(frag.to_owned());
                }
            }
        }
    }
    if let (Some(s), Some(e)) = (
        text.find("<!--StartFragment-->"),
        text.find("<!--EndFragment-->"),
    ) {
        let body_start = s + "<!--StartFragment-->".len();
        if body_start < e {
            return Some(text[body_start..e].to_owned());
        }
    }
    if let (Some(s), Some(e)) = (start_html, end_html) {
        if s < e && e <= trimmed.len() {
            if let Ok(doc) = std::str::from_utf8(&trimmed[s..e]) {
                if !doc.is_empty() {
                    return Some(doc.to_owned());
                }
            }
        }
    }
    None
}

/// Reads UTF-8 HTML fragment from Windows `"HTML Format"` (`CF_HTML`) clipboard when available.
pub fn get_clipboard_html() -> Result<Option<String>> {
    let Some(fmt) = html_clipboard_format() else {
        return Ok(None);
    };
    if unsafe { IsClipboardFormatAvailable(fmt) }.is_err() {
        return Ok(None);
    }
    let _guard = ClipboardGuard::open()?;
    let Some(bytes) = read_clipboard_format_bytes(fmt)? else {
        return Ok(None);
    };
    Ok(decode_cf_html(&bytes))
}

/// Writes UTF-8 HTML (`"HTML Format"` `CF_HTML`) and optional plain-text (`CF_UNICODETEXT`)
/// atomically to the Windows clipboard.
pub fn set_clipboard_html(html: &str, plain_text: Option<&str>) -> Result<()> {
    if html.is_empty() {
        return Ok(());
    }
    let fmt = html_clipboard_format().ok_or_else(|| {
        DriverError::Platform("RegisterClipboardFormatW(HTML Format) failed".into())
    })?;
    let cf_html = encode_cf_html(html);

    let _guard = ClipboardGuard::for_write()?;
    unsafe {
        EmptyClipboard().map_err(|e| DriverError::Platform(format!("EmptyClipboard: {e}")))?;
        set_clipboard_format_bytes(fmt, &cf_html)?;
        if let Some(text) = plain_text.filter(|t| !t.is_empty()) {
            set_clipboard_format_bytes(CF_UNICODETEXT, &unicode_text(text))?;
        }
    }
    Ok(())
}

fn unicode_text(text: &str) -> Vec<u8> {
    text.encode_utf16()
        .chain(std::iter::once(0))
        .flat_map(u16::to_le_bytes)
        .collect()
}

pub fn get_clipboard_text() -> Result<Option<String>> {
    let _guard = ClipboardGuard::open()?;
    let Some(raw) = read_clipboard_format_bytes(CF_UNICODETEXT)? else {
        return Ok(None);
    };
    let units: Vec<_> = raw
        .chunks_exact(2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .take_while(|&u| u != 0)
        .collect();
    Ok(Some(String::from_utf16_lossy(&units)))
}

pub fn set_clipboard_text(text: &str) -> Result<()> {
    let bytes = unicode_text(text);
    let _guard = ClipboardGuard::for_write()?;
    unsafe {
        EmptyClipboard().map_err(|e| DriverError::Platform(format!("EmptyClipboard: {e}")))?;
        set_clipboard_format_bytes(CF_UNICODETEXT, &bytes)
    }
}

fn extract_channel(pixel: u32, mask: u32) -> u8 {
    if mask == 0 {
        return 0;
    }
    let shift = mask.trailing_zeros();
    let max_val = mask >> shift;
    let raw = (pixel & mask) >> shift;
    if max_val == 255 {
        raw as u8
    } else if max_val == 0 {
        0
    } else {
        ((raw as u64 * 255 + (max_val as u64 / 2)) / max_val as u64).min(255) as u8
    }
}

/// Converts a Windows `CF_DIB` / `CF_DIBV5` buffer (24-bit or 32-bit, `BI_RGB` or
/// `BI_BITFIELDS`, bottom-up or top-down) into an RGBA8 PNG byte vector.
fn dib_to_png(dib: &[u8]) -> Option<Vec<u8>> {
    if dib.len() < 40 {
        return None;
    }
    let header_size = u32::from_le_bytes(dib[0..4].try_into().ok()?) as usize;
    if header_size < 40 || header_size > dib.len() {
        return None;
    }
    let width_i32 = i32::from_le_bytes(dib[4..8].try_into().ok()?);
    let height_i32 = i32::from_le_bytes(dib[8..12].try_into().ok()?);
    if width_i32 <= 0 || height_i32 == 0 {
        return None;
    }
    let width = width_i32 as u32;
    let height = height_i32.unsigned_abs();
    if width > MAX_CLIPBOARD_IMAGE_DIM || height > MAX_CLIPBOARD_IMAGE_DIM {
        return None;
    }
    let top_down = height_i32 < 0;
    let bit_count = u16::from_le_bytes(dib[14..16].try_into().ok()?);
    let compression = u32::from_le_bytes(dib[16..20].try_into().ok()?);
    let clr_used = u32::from_le_bytes(dib[32..36].try_into().ok()?) as usize;

    if bit_count != 24 && bit_count != 32 {
        return None;
    }
    if compression != BI_RGB && compression != BI_BITFIELDS {
        return None;
    }

    let (pixel_offset, masks) = if compression == BI_BITFIELDS {
        if bit_count != 32 {
            return None;
        }
        if header_size == 40 {
            if dib.len() < 52 {
                return None;
            }
            let r = u32::from_le_bytes(dib[40..44].try_into().ok()?);
            let g = u32::from_le_bytes(dib[44..48].try_into().ok()?);
            let b = u32::from_le_bytes(dib[48..52].try_into().ok()?);
            (52usize, (r, g, b, 0u32))
        } else {
            if header_size < 56 || dib.len() < header_size {
                return None;
            }
            let r = u32::from_le_bytes(dib[40..44].try_into().ok()?);
            let g = u32::from_le_bytes(dib[44..48].try_into().ok()?);
            let b = u32::from_le_bytes(dib[48..52].try_into().ok()?);
            let a = u32::from_le_bytes(dib[52..56].try_into().ok()?);
            (header_size, (r, g, b, a))
        }
    } else {
        let palette_bytes = if header_size == 40 {
            clr_used.saturating_mul(4)
        } else {
            0
        };
        (
            header_size.checked_add(palette_bytes)?,
            (0x00FF_0000, 0x0000_FF00, 0x0000_00FF, 0xFF00_0000),
        )
    };

    let row_stride = ((width as usize * bit_count as usize).checked_add(31)? / 32) * 4;
    let total_pixel_bytes = row_stride.checked_mul(height as usize)?;
    if pixel_offset.checked_add(total_pixel_bytes)? > dib.len() {
        return None;
    }

    let pixel_data = &dib[pixel_offset..pixel_offset + total_pixel_bytes];
    let mut rgba = vec![
        0u8;
        (width as usize)
            .checked_mul(height as usize)?
            .checked_mul(4)?
    ];
    let mut any_nonzero_alpha = false;

    for dst_y in 0..height as usize {
        let src_y = if top_down {
            dst_y
        } else {
            (height as usize - 1) - dst_y
        };
        let src_row = &pixel_data[src_y * row_stride..(src_y + 1) * row_stride];
        let dst_row = &mut rgba[dst_y * width as usize * 4..(dst_y + 1) * width as usize * 4];

        if bit_count == 24 {
            for x in 0..width as usize {
                let s = x * 3;
                let d = x * 4;
                dst_row[d] = src_row[s + 2];
                dst_row[d + 1] = src_row[s + 1];
                dst_row[d + 2] = src_row[s];
                dst_row[d + 3] = 255;
            }
            any_nonzero_alpha = true;
        } else {
            let (rm, gm, bm, am) = masks;
            for x in 0..width as usize {
                let s = x * 4;
                let d = x * 4;
                let px = u32::from_le_bytes([
                    src_row[s],
                    src_row[s + 1],
                    src_row[s + 2],
                    src_row[s + 3],
                ]);
                dst_row[d] = extract_channel(px, rm);
                dst_row[d + 1] = extract_channel(px, gm);
                dst_row[d + 2] = extract_channel(px, bm);
                let a = if am == 0 {
                    255
                } else {
                    extract_channel(px, am)
                };
                if a != 0 {
                    any_nonzero_alpha = true;
                }
                dst_row[d + 3] = a;
            }
        }
    }

    // Many Windows apps (Snipping Tool, Paint, GDI screenshots) emit 32-bit BI_RGB DIBs
    // with every alpha byte zeroed; treat all-zero alpha as opaque so pasted images aren't blank.
    if !any_nonzero_alpha {
        for chunk in rgba.chunks_exact_mut(4) {
            chunk[3] = 255;
        }
    }

    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().ok()?;
        writer.write_image_data(&rgba).ok()?;
    }
    Some(out)
}

/// Converts PNG bytes into a canonical bottom-up 32-bit `BI_RGB` `CF_DIB` buffer
/// (`BITMAPINFOHEADER` + BGRA pixels).
fn png_to_dib(png_bytes: &[u8]) -> Option<Vec<u8>> {
    let mut decoder = png::Decoder::new(Cursor::new(png_bytes));
    decoder.set_transformations(
        png::Transformations::EXPAND | png::Transformations::STRIP_16 | png::Transformations::ALPHA,
    );
    let mut reader = decoder.read_info().ok()?;
    let info = reader.info();
    let width = info.width;
    let height = info.height;
    if width == 0
        || height == 0
        || width > MAX_CLIPBOARD_IMAGE_DIM
        || height > MAX_CLIPBOARD_IMAGE_DIM
    {
        return None;
    }

    let mut raw = vec![0u8; reader.output_buffer_size()];
    let frame = reader.next_frame(&mut raw).ok()?;
    let samples = &raw[..frame.buffer_size()];

    let mut rgba = Vec::with_capacity((width as usize) * (height as usize) * 4);
    match frame.color_type {
        png::ColorType::Rgba => rgba.extend_from_slice(samples),
        png::ColorType::Rgb => {
            for px in samples.chunks_exact(3) {
                rgba.extend_from_slice(&[px[0], px[1], px[2], 255]);
            }
        }
        png::ColorType::GrayscaleAlpha => {
            for px in samples.chunks_exact(2) {
                rgba.extend_from_slice(&[px[0], px[0], px[0], px[1]]);
            }
        }
        png::ColorType::Grayscale => {
            for &g in samples {
                rgba.extend_from_slice(&[g, g, g, 255]);
            }
        }
        _ => return None,
    }

    let image_size = (width as usize)
        .checked_mul(height as usize)?
        .checked_mul(4)?;
    if rgba.len() < image_size {
        return None;
    }

    let mut dib = Vec::with_capacity(40 + image_size);
    dib.extend_from_slice(&40u32.to_le_bytes()); // biSize
    dib.extend_from_slice(&(width as i32).to_le_bytes()); // biWidth
    dib.extend_from_slice(&(height as i32).to_le_bytes()); // biHeight (positive = bottom-up)
    dib.extend_from_slice(&1u16.to_le_bytes()); // biPlanes
    dib.extend_from_slice(&32u16.to_le_bytes()); // biBitCount
    dib.extend_from_slice(&BI_RGB.to_le_bytes()); // biCompression
    dib.extend_from_slice(&(image_size as u32).to_le_bytes()); // biSizeImage
    dib.extend_from_slice(&0i32.to_le_bytes()); // biXPelsPerMeter
    dib.extend_from_slice(&0i32.to_le_bytes()); // biYPelsPerMeter
    dib.extend_from_slice(&0u32.to_le_bytes()); // biClrUsed
    dib.extend_from_slice(&0u32.to_le_bytes()); // biClrImportant

    let row_bytes = width as usize * 4;
    for y in (0..height as usize).rev() {
        let row = &rgba[y * row_bytes..(y + 1) * row_bytes];
        for px in row.chunks_exact(4) {
            dib.extend_from_slice(&[px[2], px[1], px[0], px[3]]); // BGRA
        }
    }

    Some(dib)
}

/// Encodes a slice of local file paths into a Windows `CF_HDROP` (`DROPFILES` + double-null UTF-16LE)
/// payload compatible with Explorer, Desktop, Office, and browsers.
fn encode_cf_hdrop(paths: &[std::path::PathBuf]) -> Vec<u8> {
    // `DROPFILES` header is 20 bytes: pFiles(u32=20), pt.x(i32=0), pt.y(i32=0), fNC(u32=0), fWide(u32=1).
    let mut out = Vec::with_capacity(20 + paths.len() * 64);
    out.extend_from_slice(&20u32.to_le_bytes());
    out.extend_from_slice(&0i32.to_le_bytes());
    out.extend_from_slice(&0i32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes()); // fWide = TRUE (UTF-16LE)
    for path in paths {
        let s = path.to_string_lossy();
        for u in s.encode_utf16() {
            out.extend_from_slice(&u.to_le_bytes());
        }
        out.extend_from_slice(&0u16.to_le_bytes());
    }
    // Final double-null terminator.
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

/// Decodes a Windows `CF_HDROP` (`DROPFILES`) byte buffer into local file paths.
fn decode_cf_hdrop(raw: &[u8]) -> Vec<std::path::PathBuf> {
    if raw.len() < 20 {
        return Vec::new();
    }
    let p_files = u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]) as usize;
    let f_wide = u32::from_le_bytes([raw[16], raw[17], raw[18], raw[19]]) != 0;
    if p_files >= raw.len() {
        return Vec::new();
    }
    let body = &raw[p_files..];
    let mut out = Vec::new();
    if f_wide {
        let mut units = Vec::with_capacity(body.len() / 2);
        for chunk in body.chunks_exact(2) {
            units.push(u16::from_le_bytes([chunk[0], chunk[1]]));
        }
        let mut start = 0;
        while start < units.len() {
            let rel_end = units[start..]
                .iter()
                .position(|&u| u == 0)
                .unwrap_or(units.len() - start);
            if rel_end == 0 {
                break;
            }
            let s = String::from_utf16_lossy(&units[start..start + rel_end]);
            out.push(std::path::PathBuf::from(s));
            start += rel_end + 1;
        }
    } else {
        for part in body.split(|&b| b == 0) {
            if part.is_empty() {
                break;
            }
            out.push(std::path::PathBuf::from(
                String::from_utf8_lossy(part).into_owned(),
            ));
        }
    }
    out
}

/// Reads copied regular file paths from the Windows clipboard (`CF_HDROP`).
pub fn get_clipboard_files() -> Result<Vec<std::path::PathBuf>> {
    if unsafe { IsClipboardFormatAvailable(CF_HDROP) }.is_err() {
        return Ok(Vec::new());
    }
    let _guard = ClipboardGuard::open()?;
    let Some(raw) = read_clipboard_format_bytes(CF_HDROP)? else {
        return Ok(Vec::new());
    };
    Ok(decode_cf_hdrop(&raw)
        .into_iter()
        .filter(|p| p.exists() && p.is_file())
        .collect())
}

/// Writes local file paths onto the Windows clipboard (`CF_HDROP`) so Ctrl+V pastes received
/// files directly into Explorer, Desktop, or any Windows app.
pub fn set_clipboard_files(paths: &[std::path::PathBuf]) -> Result<()> {
    if paths.is_empty() {
        return Ok(());
    }
    let hdrop = encode_cf_hdrop(paths);
    let _guard = ClipboardGuard::for_write()?;
    unsafe {
        EmptyClipboard().map_err(|e| DriverError::Platform(format!("EmptyClipboard: {e}")))?;
        set_clipboard_format_bytes(CF_HDROP, &hdrop)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_test_png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut out, width, height);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            let mut w = enc.write_header().unwrap();
            w.write_image_data(rgba).unwrap();
        }
        out
    }

    fn decode_test_png(png_bytes: &[u8]) -> (u32, u32, Vec<u8>) {
        let decoder = png::Decoder::new(Cursor::new(png_bytes));
        let mut reader = decoder.read_info().unwrap();
        let mut buf = vec![0u8; reader.output_buffer_size()];
        let info = reader.next_frame(&mut buf).unwrap();
        buf.truncate(info.buffer_size());
        (info.width, info.height, buf)
    }

    #[test]
    fn png_to_dib_and_back_preserves_pixels() {
        let pixels = vec![
            255, 0, 0, 255, // top-left: red
            0, 255, 0, 128, // top-right: translucent green
            0, 0, 255, 255, // bottom-left: blue
            255, 255, 0, 255, // bottom-right: yellow
        ];
        let png = encode_test_png(2, 2, &pixels);
        let dib = png_to_dib(&png).expect("png_to_dib");
        let roundtrip_png = dib_to_png(&dib).expect("dib_to_png");
        let (w, h, decoded) = decode_test_png(&roundtrip_png);
        assert_eq!((w, h), (2, 2));
        assert_eq!(decoded, pixels);
    }

    #[test]
    fn dib_all_zero_alpha_is_treated_as_opaque() {
        let mut dib = vec![0u8; 40 + 4];
        dib[0..4].copy_from_slice(&40u32.to_le_bytes());
        dib[4..8].copy_from_slice(&1i32.to_le_bytes());
        dib[8..12].copy_from_slice(&1i32.to_le_bytes());
        dib[12..14].copy_from_slice(&1u16.to_le_bytes());
        dib[14..16].copy_from_slice(&32u16.to_le_bytes());
        dib[16..20].copy_from_slice(&BI_RGB.to_le_bytes());
        // Single BGRA pixel with alpha=0 (as emitted by Windows GDI / Paint).
        dib[40..44].copy_from_slice(&[10, 20, 30, 0]);

        let png = dib_to_png(&dib).expect("dib_to_png");
        let (w, h, decoded) = decode_test_png(&png);
        assert_eq!((w, h), (1, 1));
        assert_eq!(decoded, vec![30, 20, 10, 255]);
    }

    #[test]
    fn dib_24bit_top_down_decodes_cleanly() {
        // 1x2 24-bit top-down DIB (each 3-byte row padded to 4 bytes).
        let mut dib = vec![0u8; 40 + 8];
        dib[0..4].copy_from_slice(&40u32.to_le_bytes());
        dib[4..8].copy_from_slice(&1i32.to_le_bytes());
        dib[8..12].copy_from_slice(&(-2i32).to_le_bytes()); // top-down
        dib[12..14].copy_from_slice(&1u16.to_le_bytes());
        dib[14..16].copy_from_slice(&24u16.to_le_bytes());
        dib[16..20].copy_from_slice(&BI_RGB.to_le_bytes());
        dib[40..44].copy_from_slice(&[0, 0, 255, 0]); // row 0: red
        dib[44..48].copy_from_slice(&[255, 0, 0, 0]); // row 1: blue

        let png = dib_to_png(&dib).expect("dib_to_png");
        let (w, h, decoded) = decode_test_png(&png);
        assert_eq!((w, h), (1, 2));
        assert_eq!(decoded, vec![255, 0, 0, 255, 0, 0, 255, 255]);
    }

    #[test]
    fn cf_html_roundtrips_utf8_chinese_with_exact_byte_offsets() {
        let fragment = "<p><strong>Rimless</strong> 跨屏富文本 <em>测试 🚀</em></p>";
        let encoded = encode_cf_html(fragment);
        let decoded = decode_cf_html(&encoded).expect("decode_cf_html");
        assert_eq!(decoded, fragment);
    }

    #[test]
    fn cf_hdrop_roundtrips_unicode_paths() {
        let paths = vec![
            std::path::PathBuf::from(r"C:\Users\Example\Downloads\Rimless\测试报告.pdf"),
            std::path::PathBuf::from(r"D:\Code\rimless\README.md"),
        ];
        let encoded = encode_cf_hdrop(&paths);
        let decoded = decode_cf_hdrop(&encoded);
        assert_eq!(decoded, paths);
    }
}
