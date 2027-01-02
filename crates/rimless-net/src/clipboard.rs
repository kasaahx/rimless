use rimless_proto::ControlFrame;
use sha2::{Digest, Sha256};

/// Default maximum plain-text clipboard payload synchronized over TCP (1 MiB).
pub const DEFAULT_MAX_CLIPBOARD_BYTES: usize = 1024 * 1024;
/// Default maximum rich-text HTML clipboard payload synchronized over TCP (2 MiB).
pub const DEFAULT_MAX_CLIPBOARD_HTML_BYTES: usize = 2 * 1024 * 1024;
/// Default maximum compressed PNG clipboard image payload synchronized over TCP (8 MiB).
pub const DEFAULT_MAX_CLIPBOARD_IMAGE_BYTES: usize = 8 * 1024 * 1024;
/// Chunk size per [`ControlFrame::ClipboardImageChunk`] (32 KiB).
pub const CLIPBOARD_IMAGE_CHUNK_BYTES: usize = 32 * 1024;

#[derive(Debug, Clone)]
struct PendingImageTransfer {
    source: (u64, u64),
    transfer_id: u32,
    total_chunks: u32,
    next_chunk: u32,
    buffer: Vec<u8>,
}

/// Echo-suppressing plain-text and chunked PNG image clipboard synchronization state machine.
///
/// Tracks the SHA-256 digest of the most recently synchronized text and image so writing a
/// remote clipboard update into the local OS clipboard never triggers an echo loop.
#[derive(Debug, Clone)]
pub struct ClipboardSync {
    epoch: u64,
    max_bytes: usize,
    max_html_bytes: usize,
    max_image_bytes: usize,
    last_digest: Option<[u8; 32]>,
    last_text_sent_locally: bool,
    last_html_digest: Option<[u8; 32]>,
    last_image_digest: Option<[u8; 32]>,
    next_transfer_id: u32,
    pending_image: Option<PendingImageTransfer>,
    sent_count: u64,
    received_count: u64,
    suppressed_count: u64,
}

impl Default for ClipboardSync {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_CLIPBOARD_BYTES)
    }
}

impl ClipboardSync {
    pub fn new(max_bytes: usize) -> Self {
        Self {
            epoch: 0,
            max_bytes,
            max_html_bytes: DEFAULT_MAX_CLIPBOARD_HTML_BYTES,
            max_image_bytes: DEFAULT_MAX_CLIPBOARD_IMAGE_BYTES,
            last_digest: None,
            last_text_sent_locally: false,
            last_html_digest: None,
            last_image_digest: None,
            next_transfer_id: 1,
            pending_image: None,
            sent_count: 0,
            received_count: 0,
            suppressed_count: 0,
        }
    }

    pub fn with_max_image_bytes(mut self, max_image_bytes: usize) -> Self {
        let img_cap = max_image_bytes.max(1024);
        self.max_image_bytes = img_cap;
        self.max_html_bytes = DEFAULT_MAX_CLIPBOARD_HTML_BYTES.min(img_cap);
        self
    }

    /// Live-updates text, HTML, and image byte size caps without clearing echo-suppression digests.
    pub fn set_limits(&mut self, max_bytes: usize, max_image_bytes: usize) {
        let img_cap = max_image_bytes.max(1024);
        self.max_bytes = max_bytes.max(1024);
        self.max_html_bytes = DEFAULT_MAX_CLIPBOARD_HTML_BYTES.min(img_cap);
        self.max_image_bytes = img_cap;
    }

    pub fn max_bytes(&self) -> usize {
        self.max_bytes
    }

    pub fn sent_count(&self) -> u64 {
        self.sent_count
    }

    pub fn received_count(&self) -> u64 {
        self.received_count
    }

    pub fn suppressed_count(&self) -> u64 {
        self.suppressed_count
    }

    /// Resets echo-suppression digests and partial image state whenever the daemon's
    /// clipboard generation changes (e.g. pause/resume or mode toggle), so content that was
    /// queued and discarded across a pause can still sync once resumed.
    pub fn sync_epoch(&mut self, epoch: u64) {
        if self.epoch != epoch {
            self.epoch = epoch;
            self.last_text_sent_locally = false;
            self.last_digest = None;
            self.last_html_digest = None;
            self.last_image_digest = None;
            self.pending_image = None;
        }
    }

    /// Clears the text digest only if no newer clipboard generation has superseded it.
    pub fn clear_text_digest_for_epoch(&mut self, epoch: u64) {
        if self.epoch == epoch {
            self.last_text_sent_locally = false;
            self.last_digest = None;
        }
    }

    /// Clears the HTML and paired text digests only if no newer clipboard generation superseded them.
    pub fn clear_html_digest_for_epoch(&mut self, epoch: u64) {
        if self.epoch == epoch {
            self.last_html_digest = None;
            self.last_text_sent_locally = false;
            self.last_digest = None;
        }
    }

    /// Clears the image digest only if no newer clipboard generation has superseded it.
    pub fn clear_image_digest_for_epoch(&mut self, epoch: u64) {
        if self.epoch == epoch {
            self.last_image_digest = None;
        }
    }

    /// Seeds the initial local clipboard text without emitting a sync frame.
    pub fn seed_initial(&mut self, text: &str) {
        if !text.is_empty() && text.len() <= self.max_bytes {
            self.last_text_sent_locally = false;
            self.last_digest = Some(digest_bytes(text.as_bytes()));
        }
    }

    /// Seeds the initial local clipboard HTML without emitting a sync frame.
    pub fn seed_initial_html(&mut self, html: &str) {
        if !html.is_empty() && html.len() <= self.max_html_bytes {
            self.last_html_digest = Some(digest_bytes(html.as_bytes()));
        }
    }

    /// Seeds the initial local clipboard PNG image without emitting sync frames.
    pub fn seed_initial_image(&mut self, png: &[u8]) {
        if !png.is_empty() && png.len() <= self.max_image_bytes {
            self.last_image_digest = Some(canonical_image_png_digest(png));
        }
    }

    /// Processes a newly observed local OS clipboard text value.
    pub fn on_local_change(&mut self, text: &str) -> Option<ControlFrame> {
        self.on_text_observed(text, false)
    }

    /// Only a confirmed new clipboard revision can repeat locally sent text.
    /// Remote writes and HTML fallbacks also advance the OS revision, so keep
    /// suppressing those even when the platform provides a change counter.
    pub fn on_text_observed(&mut self, text: &str, new_revision: bool) -> Option<ControlFrame> {
        if text.is_empty() || text.len() > self.max_bytes {
            self.suppressed_count += 1;
            return None;
        }
        let digest = digest_bytes(text.as_bytes());
        if self.last_digest == Some(digest) && !(new_revision && self.last_text_sent_locally) {
            self.suppressed_count += 1;
            return None;
        }
        self.last_text_sent_locally = true;
        self.last_digest = Some(digest);
        self.last_html_digest = None;
        self.last_image_digest = None;
        self.sent_count += 1;
        Some(ControlFrame::ClipboardText(text.to_owned()))
    }

    /// Processes a `ControlFrame::ClipboardText` received from a remote peer.
    pub fn on_remote_text(&mut self, text: &str) -> Option<String> {
        if text.is_empty() || text.len() > self.max_bytes {
            self.suppressed_count += 1;
            return None;
        }
        let digest = digest_bytes(text.as_bytes());
        if self.last_digest == Some(digest) {
            self.suppressed_count += 1;
            return None;
        }
        self.last_text_sent_locally = false;
        self.last_digest = Some(digest);
        self.last_html_digest = None;
        self.last_image_digest = None;
        self.received_count += 1;
        Some(text.to_owned())
    }

    /// Processes newly observed local OS rich-text HTML (plus optional plain-text fallback).
    pub fn on_local_html(&mut self, html: &str, plain_text: Option<&str>) -> Option<ControlFrame> {
        if html.is_empty() || html.len() > self.max_html_bytes {
            self.suppressed_count += 1;
            return None;
        }
        let digest = digest_bytes(html.as_bytes());
        if self.last_html_digest == Some(digest) {
            self.suppressed_count += 1;
            return None;
        }
        self.last_html_digest = Some(digest);
        self.last_text_sent_locally = false;
        self.last_digest = plain_text
            .filter(|t| !t.is_empty() && t.len() <= self.max_bytes)
            .map(|t| digest_bytes(t.as_bytes()));
        self.last_image_digest = None;
        self.sent_count += 1;
        Some(ControlFrame::ClipboardHtml {
            html: html.to_owned(),
            plain_text: plain_text
                .filter(|t| !t.is_empty() && t.len() <= self.max_bytes)
                .map(str::to_owned),
        })
    }

    /// Processes a `ControlFrame::ClipboardHtml` received from a remote peer.
    pub fn on_remote_html(
        &mut self,
        html: &str,
        plain_text: Option<&str>,
    ) -> Option<(String, Option<String>)> {
        if html.is_empty() || html.len() > self.max_html_bytes {
            self.suppressed_count += 1;
            return None;
        }
        let digest = digest_bytes(html.as_bytes());
        if self.last_html_digest == Some(digest) {
            self.suppressed_count += 1;
            return None;
        }
        self.last_html_digest = Some(digest);
        self.last_text_sent_locally = false;
        self.last_digest = plain_text
            .filter(|t| !t.is_empty() && t.len() <= self.max_bytes)
            .map(|t| digest_bytes(t.as_bytes()));
        self.last_image_digest = None;
        self.received_count += 1;
        Some((
            html.to_owned(),
            plain_text
                .filter(|t| !t.is_empty() && t.len() <= self.max_bytes)
                .map(str::to_owned),
        ))
    }

    /// Processes a newly observed local OS PNG image and splits it into 32 KiB chunks.
    pub fn on_local_image_png(&mut self, png: &[u8]) -> Option<Vec<ControlFrame>> {
        if png.is_empty() || png.len() > self.max_image_bytes {
            self.suppressed_count += 1;
            return None;
        }
        let digest = canonical_image_png_digest(png);
        if self.last_image_digest == Some(digest) {
            self.suppressed_count += 1;
            return None;
        }
        self.last_image_digest = Some(digest);
        self.last_text_sent_locally = false;
        self.last_digest = None;
        self.last_html_digest = None;
        self.sent_count += 1;

        let transfer_id = self.next_transfer_id;
        self.next_transfer_id = self.next_transfer_id.wrapping_add(1).max(1);
        let total_chunks = png.len().div_ceil(CLIPBOARD_IMAGE_CHUNK_BYTES) as u32;
        let frames = png
            .chunks(CLIPBOARD_IMAGE_CHUNK_BYTES)
            .enumerate()
            .map(|(idx, slice)| ControlFrame::ClipboardImageChunk {
                transfer_id,
                chunk_index: idx as u32,
                total_chunks,
                mime: "image/png".into(),
                data: slice.to_vec(),
            })
            .collect();
        Some(frames)
    }

    /// Keep only the newest image. Older sessions cannot append to or reset its buffer.
    pub fn on_image_from(
        &mut self,
        source: (u64, u64),
        transfer_id: u32,
        chunk_index: u32,
        total_chunks: u32,
        mime: &str,
        data: &[u8],
    ) -> Option<Vec<u8>> {
        if chunk_index != 0
            && self
                .pending_image
                .as_ref()
                .is_none_or(|p| p.source != source || p.transfer_id != transfer_id)
        {
            return None;
        }
        if mime != "image/png" || total_chunks == 0 || chunk_index >= total_chunks {
            self.pending_image = None;
            return None;
        }
        if chunk_index == 0 {
            if data.len() > self.max_image_bytes {
                self.pending_image = None;
                return None;
            }
            let mut buffer = Vec::with_capacity(
                (total_chunks as usize)
                    .saturating_mul(CLIPBOARD_IMAGE_CHUNK_BYTES)
                    .min(self.max_image_bytes),
            );
            buffer.extend_from_slice(data);
            self.pending_image = Some(PendingImageTransfer {
                source,
                transfer_id,
                total_chunks,
                next_chunk: 1,
                buffer,
            });
        } else {
            let pending = self.pending_image.as_mut()?;
            if pending.transfer_id != transfer_id
                || pending.total_chunks != total_chunks
                || pending.next_chunk != chunk_index
                || pending.buffer.len() + data.len() > self.max_image_bytes
            {
                self.pending_image = None;
                return None;
            }
            pending.buffer.extend_from_slice(data);
            pending.next_chunk += 1;
        }

        let complete = self
            .pending_image
            .as_ref()
            .is_some_and(|p| p.next_chunk == p.total_chunks);
        if !complete {
            return None;
        }

        let png = self.pending_image.take()?.buffer;
        if png.is_empty() || png.len() > self.max_image_bytes {
            return None;
        }
        let digest = canonical_image_png_digest(&png);
        if self.last_image_digest == Some(digest) {
            self.suppressed_count += 1;
            return None;
        }
        self.last_image_digest = Some(digest);
        self.last_text_sent_locally = false;
        self.last_digest = None;
        self.last_html_digest = None;
        self.received_count += 1;
        Some(png)
    }
}

fn digest_bytes(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

/// Computes a container-independent SHA-256 fingerprint over a PNG's decoded canonical RGBA pixels
/// (streaming row-by-row with minimal memory).
///
/// OS pasteboards (macOS `NSPasteboard`, Windows `CF_DIB`) and third-party clipboard tools
/// frequently re-encode identical screenshots with different zlib levels, `RGB` vs opaque `RGBA`,
/// or added `sRGB`/`gAMA`/`pHYs` chunks. Hashing canonical `(r, g, b, a)` pixels guarantees that
/// any lossless re-encoding of the exact same visual image produces the exact same 32-byte digest
/// across both network echo suppression (`ClipboardSync`) and clipboard history deduplication.
pub fn canonical_image_png_digest(png: &[u8]) -> [u8; 32] {
    const MAX_DIM: u32 = 16_384;
    const MAX_PIXELS: u64 = 64_000_000;

    let try_pixel_hash = || -> Option<[u8; 32]> {
        let mut decoder = png::Decoder::new(std::io::Cursor::new(png));
        decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
        let mut reader = decoder.read_info().ok()?;
        let (width, height, color_type) = {
            let info = reader.info();
            (info.width, info.height, reader.output_color_type().0)
        };
        if width == 0
            || height == 0
            || width > MAX_DIM
            || height > MAX_DIM
            || (u64::from(width) * u64::from(height)) > MAX_PIXELS
        {
            return None;
        }

        let mut hasher = Sha256::new();
        hasher.update(b"rimless-png-pixels-v1:");
        hasher.update(width.to_be_bytes());
        hasher.update(height.to_be_bytes());

        let mut scratch = Vec::with_capacity((width as usize) * 4);
        let mut rows_seen = 0u32;
        while let Some(row) = reader.next_row().ok()? {
            let data = row.data();
            match color_type {
                png::ColorType::Rgba => {
                    hasher.update(data);
                }
                png::ColorType::Rgb => {
                    scratch.clear();
                    for px in data.chunks_exact(3) {
                        scratch.extend_from_slice(&[px[0], px[1], px[2], 255]);
                    }
                    hasher.update(&scratch);
                }
                png::ColorType::Grayscale => {
                    scratch.clear();
                    for &g in data {
                        scratch.extend_from_slice(&[g, g, g, 255]);
                    }
                    hasher.update(&scratch);
                }
                png::ColorType::GrayscaleAlpha => {
                    scratch.clear();
                    for px in data.chunks_exact(2) {
                        scratch.extend_from_slice(&[px[0], px[0], px[0], px[1]]);
                    }
                    hasher.update(&scratch);
                }
                png::ColorType::Indexed => return None,
            }
            rows_seen += 1;
        }
        if rows_seen != height {
            return None;
        }
        Some(hasher.finalize().into())
    };

    try_pixel_hash().unwrap_or_else(|| {
        let mut hasher = Sha256::new();
        hasher.update(b"rimless-png-raw:");
        hasher.update(png);
        hasher.finalize().into()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeat_only_local_text_on_a_new_revision() {
        let mut sync = ClipboardSync::new(64);
        sync.seed_initial("seed");
        assert!(sync.on_text_observed("seed", true).is_none());
        assert!(sync.on_local_change("copy").is_some());
        assert!(sync.on_local_change("copy").is_none());
        assert!(sync.on_text_observed("copy", true).is_some());
        assert!(sync.on_remote_text("remote").is_some());
        assert!(sync.on_text_observed("remote", true).is_none());
    }

    #[test]
    fn suppresses_echo_loops_and_enforces_size_limit() {
        let mut host_a = ClipboardSync::new(64);
        let mut host_b = ClipboardSync::new(64);

        host_a.seed_initial("startup");
        assert!(host_a.on_local_change("startup").is_none());

        let frame = host_a.on_local_change("hello from mac").unwrap();
        assert_eq!(frame, ControlFrame::ClipboardText("hello from mac".into()));

        let ControlFrame::ClipboardText(text) = frame else {
            unreachable!()
        };
        let applied = host_b.on_remote_text(&text).unwrap();
        assert_eq!(applied, "hello from mac");

        assert!(host_b.on_local_change(&applied).is_none());

        let huge = "x".repeat(65);
        assert!(host_a.on_local_change(&huge).is_none());
        assert!(host_b.on_remote_text(&huge).is_none());
    }

    #[test]
    fn chunks_and_reassembles_png_images_with_echo_suppression() {
        let mut host_a = ClipboardSync::default().with_max_image_bytes(256 * 1024);
        let mut host_b = ClipboardSync::default().with_max_image_bytes(256 * 1024);

        // 80 KiB fake PNG -> 3 chunks (32 + 32 + 16 KiB)
        let fake_png: Vec<u8> = (0..80 * 1024).map(|i| (i % 251) as u8).collect();
        let chunks = host_a.on_local_image_png(&fake_png).unwrap();
        assert_eq!(chunks.len(), 3);

        let mut received = None;
        for chunk in chunks {
            if let ControlFrame::ClipboardImageChunk {
                transfer_id,
                chunk_index,
                total_chunks,
                mime,
                data,
            } = chunk
            {
                received = host_b.on_image_from(
                    (1, 1),
                    transfer_id,
                    chunk_index,
                    total_chunks,
                    &mime,
                    &data,
                );
            }
        }
        let applied = received.expect("expected reassembled PNG");
        assert_eq!(applied, fake_png);

        // Re-observing applied PNG locally on host_b must NOT echo back to host_a.
        assert!(host_b.on_local_image_png(&applied).is_none());

        // Switching to text and then re-copying the same image must sync again (no stale digest).
        let txt_frame = host_a.on_local_change("between images").unwrap();
        assert_eq!(
            txt_frame,
            ControlFrame::ClipboardText("between images".into())
        );
        assert!(host_a.on_local_image_png(&fake_png).is_some());

        // Rolling back digest after a failed OS clipboard write (e.g. locked screen) allows retry.
        host_b.clear_text_digest_for_epoch(0);
        assert_eq!(
            host_b.on_remote_text("between images").as_deref(),
            Some("between images")
        );
        host_b.clear_image_digest_for_epoch(0);
        let retry_chunks = host_a.on_local_image_png(&fake_png);
        assert!(retry_chunks.is_none()); // host_a still holds fake_png as latest
        host_a.clear_image_digest_for_epoch(0);
        assert!(host_a.on_local_image_png(&fake_png).is_some());
    }

    #[test]
    fn html_clipboard_suppresses_echo_and_rolls_back_on_write_failure() {
        let mut host_a = ClipboardSync::default();
        let mut host_b = ClipboardSync::default();

        let html = "<p><b>Rimless</b> 富文本测试</p>";
        let plain = "Rimless 富文本测试";
        let frame = host_a.on_local_html(html, Some(plain)).unwrap();
        assert_eq!(
            frame,
            ControlFrame::ClipboardHtml {
                html: html.into(),
                plain_text: Some(plain.into()),
            }
        );
        // Echo suppression on host_b
        let applied = host_b.on_remote_html(html, Some(plain)).unwrap();
        assert_eq!(applied, (html.into(), Some(plain.into())));
        assert!(host_b.on_local_html(html, Some(plain)).is_none());
        assert!(host_b.on_text_observed(plain, true).is_none());

        // Rollback after OS write failure allows re-delivery
        host_b.clear_html_digest_for_epoch(0);
        assert!(host_b.on_remote_html(html, Some(plain)).is_some());
    }

    #[test]
    fn set_limits_preserves_default_html_budget_when_image_limit_changes() {
        let mut sync = ClipboardSync::default();
        assert_eq!(sync.max_html_bytes, DEFAULT_MAX_CLIPBOARD_HTML_BYTES);

        // Raising/changing the image budget must NOT shrink HTML budget down to max_text_bytes.
        sync.set_limits(DEFAULT_MAX_CLIPBOARD_BYTES, 16 * 1024 * 1024);
        assert_eq!(sync.max_html_bytes, DEFAULT_MAX_CLIPBOARD_HTML_BYTES);

        // Shrinking the image cap below DEFAULT_MAX_CLIPBOARD_HTML_BYTES caps HTML accordingly.
        sync.set_limits(DEFAULT_MAX_CLIPBOARD_BYTES, 1024 * 1024);
        assert_eq!(sync.max_html_bytes, 1024 * 1024);
    }

    #[test]
    fn canonical_png_digest_matches_across_rgba_rgb_and_compression_levels() {
        let encode = |color: png::ColorType, comp: png::Compression, data: &[u8]| -> Vec<u8> {
            let mut out = Vec::new();
            let mut enc = png::Encoder::new(std::io::Cursor::new(&mut out), 4, 2);
            enc.set_color(color);
            enc.set_depth(png::BitDepth::Eight);
            enc.set_compression(comp);
            let mut w = enc.write_header().unwrap();
            w.write_image_data(data).unwrap();
            drop(w);
            out
        };

        let rgba_pixels: Vec<u8> = (0u8..8)
            .flat_map(|i| [i.wrapping_mul(30), i.wrapping_mul(17), 200 - i * 10, 255])
            .collect();
        let rgb_pixels: Vec<u8> = (0u8..8)
            .flat_map(|i| [i.wrapping_mul(30), i.wrapping_mul(17), 200 - i * 10])
            .collect();
        let mut altered_rgb = rgb_pixels.clone();
        altered_rgb[0] ^= 1;

        let png_rgba = encode(png::ColorType::Rgba, png::Compression::Fast, &rgba_pixels);
        let png_rgb = encode(png::ColorType::Rgb, png::Compression::Best, &rgb_pixels);
        let png_altered = encode(png::ColorType::Rgb, png::Compression::Best, &altered_rgb);

        assert_ne!(png_rgba, png_rgb, "encoded container bytes must differ");
        assert_eq!(
            canonical_image_png_digest(&png_rgba),
            canonical_image_png_digest(&png_rgb),
            "identical opaque pixels in RGBA vs RGB must produce identical canonical digest"
        );
        assert_ne!(
            canonical_image_png_digest(&png_rgba),
            canonical_image_png_digest(&png_altered),
            "even a 1-bit pixel change must produce a different digest"
        );

        let mut host_b = ClipboardSync::default();
        host_b.seed_initial_image(&png_rgba);
        assert!(
            host_b.on_local_image_png(&png_rgb).is_none(),
            "re-encoded identical image must be suppressed as echo"
        );
        assert!(
            host_b.on_local_image_png(&png_altered).is_some(),
            "distinct image must sync normally"
        );
    }
}

#[test]
fn interleaved_images_only_complete_the_newest_source() {
    let mut c = ClipboardSync::default();
    let mut send = |src, i, data: &[u8]| c.on_image_from(src, 1, i, 2, "image/png", data);
    assert_eq!(send((1, 1), 0, b"A0"), None);
    assert_eq!(send((1, 2), 0, b"B0"), None);
    assert_eq!(send((1, 1), 1, b"A1"), None);
    assert_eq!(send((2, 2), 1, b"C1"), None);
    assert_eq!(send((1, 2), 1, b"B1"), Some(b"B0B1".to_vec()));
}
