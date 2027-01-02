use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rimless_proto::OsKind;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::config::ClipboardHistoryConfig;

/// Maximum characters stored inline for preview snippets returned in list queries.
const PREVIEW_MAX_CHARS: usize = 240;
/// Threshold above which text/HTML payloads are offloaded to content-addressed blob files.
const INLINE_PAYLOAD_LIMIT_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClipboardEntryKind {
    Text,
    Html,
    Image,
    Files,
}

impl ClipboardEntryKind {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "text" => Some(Self::Text),
            "html" => Some(Self::Html),
            "image" | "img" | "png" => Some(Self::Image),
            "file" | "files" => Some(Self::Files),
            _ => None,
        }
    }
}

/// Origin metadata attached to each captured clipboard history item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardSource {
    pub host_id: String,
    pub host_name: String,
    pub os: OsKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
}

fn default_copy_count() -> u32 {
    1
}

/// Compact summary returned by `GetClipboardHistory` for instant popup & CLI rendering.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardEntrySummary {
    pub id: u64,
    pub kind: ClipboardEntryKind,
    pub preview: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub char_count: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_count: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color_hex: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_dims: Option<(u32, u32)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blob_path: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub file_paths: Vec<String>,
    pub byte_size: u64,
    pub source_host_id: String,
    pub source_host_name: String,
    pub source_os: OsKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_app: Option<String>,
    pub pinned: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pin_slot: Option<u8>,
    #[serde(default = "default_copy_count")]
    pub copy_count: u32,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
}

/// Detailed view returned by `GetClipboardEntry` for preview panes or CLI `--full` inspection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardEntryDetail {
    pub summary: ClipboardEntrySummary,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default)]
    pub has_html: bool,
}

/// Materialized payload ready to be written back to the OS clipboard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClipboardEntryPayload {
    Text(String),
    Html {
        html: String,
        plain_text: Option<String>,
    },
    ImagePng(Vec<u8>),
    Files(Vec<PathBuf>),
}

/// Filter & search parameters for [`ClipboardHistoryStore::query`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClipboardHistoryQuery {
    pub query: Option<String>,
    pub kind: Option<ClipboardEntryKind>,
    pub source_host_id: Option<String>,
    pub local_host_id: Option<String>,
    pub pinned_only: bool,
    pub limit: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredEntry {
    id: u64,
    content_hash_hex: String,
    kind: ClipboardEntryKind,
    preview: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    inline_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    inline_html: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    text_blob: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    html_blob: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    image_blob: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    char_count: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    line_count: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    color_hex: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    image_dims: Option<(u32, u32)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    file_paths: Vec<String>,
    byte_size: u64,
    source_host_id: String,
    source_host_name: String,
    source_os: OsKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source_app: Option<String>,
    #[serde(default)]
    pinned: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pin_slot: Option<u8>,
    #[serde(default = "default_copy_count")]
    copy_count: u32,
    created_at_ms: u64,
    updated_at_ms: u64,
}

impl StoredEntry {
    fn blob_names(&self) -> Vec<&str> {
        let mut out = Vec::new();
        if let Some(ref b) = self.text_blob {
            out.push(b.as_str());
        }
        if let Some(ref b) = self.html_blob {
            out.push(b.as_str());
        }
        if let Some(ref b) = self.image_blob {
            out.push(b.as_str());
        }
        out
    }

    fn summary(&self, blobs_dir: &Path) -> ClipboardEntrySummary {
        ClipboardEntrySummary {
            id: self.id,
            kind: self.kind,
            preview: self.preview.clone(),
            char_count: self.char_count,
            line_count: self.line_count,
            color_hex: self.color_hex.clone(),
            image_dims: self.image_dims,
            blob_path: self
                .image_blob
                .as_ref()
                .map(|name| blobs_dir.join(name).to_string_lossy().into_owned()),
            file_paths: self.file_paths.clone(),
            byte_size: self.byte_size,
            source_host_id: self.source_host_id.clone(),
            source_host_name: self.source_host_name.clone(),
            source_os: self.source_os,
            source_app: self.source_app.clone(),
            pinned: self.pinned,
            pin_slot: self.pin_slot,
            copy_count: self.copy_count.max(1),
            created_at_ms: self.created_at_ms,
            updated_at_ms: self.updated_at_ms,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct PersistedIndex {
    version: u32,
    next_id: u64,
    entries: Vec<StoredEntry>,
}

const INDEX_VERSION: u32 = 1;

/// Persistent, cross-machine clipboard history store backed by an atomic JSON index and
/// content-addressed blob files (`0600` on Unix) with deduplication, pinning, and fuzzy search.
pub struct ClipboardHistoryStore {
    storage_dir: PathBuf,
    config: ClipboardHistoryConfig,
    next_id: u64,
    entries: Vec<StoredEntry>,
    /// In-memory blob fallback when `config.persist == false`.
    memory_blobs: HashMap<String, Vec<u8>>,
}

impl ClipboardHistoryStore {
    /// Opens or initializes a history store rooted at `storage_dir`.
    pub fn open(storage_dir: PathBuf, config: ClipboardHistoryConfig) -> Self {
        let config = config.sanitized();
        let mut store = Self {
            storage_dir,
            config,
            next_id: 1,
            entries: Vec::new(),
            memory_blobs: HashMap::new(),
        };
        if store.config.persist {
            store.load_from_disk();
            store.gc_orphan_blobs();
        }
        store
    }

    pub fn config(&self) -> &ClipboardHistoryConfig {
        &self.config
    }

    pub fn update_config(&mut self, config: ClipboardHistoryConfig) {
        let was_persisted = self.config.persist;
        self.config = config.sanitized();
        self.enforce_limits();
        if self.config.persist {
            // Flush any memory-only blobs to disk if persistence was turned on.
            if !was_persisted && !self.memory_blobs.is_empty() {
                let blobs = std::mem::take(&mut self.memory_blobs);
                for (name, bytes) in blobs {
                    let _ = self.write_blob_file(&name, &bytes);
                }
            }
            self.save_to_disk();
            self.gc_orphan_blobs();
        } else if was_persisted {
            // User turned persistence off: hydrate blobs into memory and wipe on-disk history.
            for entry in &self.entries {
                for name in entry.blob_names() {
                    if let Ok(bytes) = fs::read(self.blobs_dir().join(name)) {
                        self.memory_blobs.insert(name.to_owned(), bytes);
                    }
                }
            }
            self.remove_disk_files();
        }
    }

    /// Returns `true` when `app_id` matches any configured ignored application pattern
    /// (case-insensitive substring match, e.g. `"1password"`, `"keepassxc"`, `"bitwarden"`).
    pub fn is_ignored_app(&self, app_id: Option<&str>) -> bool {
        let Some(app) = app_id.map(str::trim).filter(|s| !s.is_empty()) else {
            return false;
        };
        let lower = app.to_ascii_lowercase();
        self.config.ignored_apps.iter().any(|pattern| {
            let p = pattern.trim();
            !p.is_empty() && lower.contains(&p.to_ascii_lowercase())
        })
    }

    pub fn record_text(&mut self, text: &str, source: ClipboardSource) -> Option<u64> {
        if !self.config.enabled || text.is_empty() {
            return None;
        }
        let hash = hash_payload(b"text", text.as_bytes());
        let hash_hex = encode_hex(&hash);
        if let Some(id) = self.bump_existing(&hash_hex, &source) {
            return Some(id);
        }

        let now = now_unix_ms();
        let id = self.alloc_id();
        let (inline_text, text_blob) = if text.len() <= INLINE_PAYLOAD_LIMIT_BYTES {
            (Some(text.to_owned()), None)
        } else {
            let name = format!("{hash_hex}.txt");
            self.store_blob(&name, text.as_bytes());
            (None, Some(name))
        };

        let entry = StoredEntry {
            id,
            content_hash_hex: hash_hex,
            kind: ClipboardEntryKind::Text,
            preview: make_text_preview(text),
            inline_text,
            inline_html: None,
            text_blob,
            html_blob: None,
            image_blob: None,
            char_count: Some(text.chars().count()),
            line_count: Some(count_lines(text)),
            color_hex: detect_color_hex(text),
            image_dims: None,
            file_paths: Vec::new(),
            byte_size: text.len() as u64,
            source_host_id: source.host_id,
            source_host_name: source.host_name,
            source_os: source.os,
            source_app: source.app,
            pinned: false,
            pin_slot: None,
            copy_count: 1,
            created_at_ms: now,
            updated_at_ms: now,
        };
        self.insert_entry(entry);
        Some(id)
    }

    pub fn record_html(
        &mut self,
        html: &str,
        plain_text: Option<&str>,
        source: ClipboardSource,
    ) -> Option<u64> {
        if !self.config.enabled || html.is_empty() {
            return None;
        }
        let hash = hash_payload(b"html", html.as_bytes());
        let hash_hex = encode_hex(&hash);
        if let Some(id) = self.bump_existing(&hash_hex, &source) {
            return Some(id);
        }

        let now = now_unix_ms();
        let id = self.alloc_id();
        let preview_src = plain_text
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(html);

        let (inline_html, html_blob) = if html.len() <= INLINE_PAYLOAD_LIMIT_BYTES {
            (Some(html.to_owned()), None)
        } else {
            let name = format!("{hash_hex}.html");
            self.store_blob(&name, html.as_bytes());
            (None, Some(name))
        };

        let (inline_text, text_blob) = match plain_text.filter(|s| !s.is_empty()) {
            Some(plain) if plain.len() <= INLINE_PAYLOAD_LIMIT_BYTES => {
                (Some(plain.to_owned()), None)
            }
            Some(plain) => {
                let name = format!("{hash_hex}.txt");
                self.store_blob(&name, plain.as_bytes());
                (None, Some(name))
            }
            None => (None, None),
        };

        let entry = StoredEntry {
            id,
            content_hash_hex: hash_hex,
            kind: ClipboardEntryKind::Html,
            preview: make_text_preview(preview_src),
            inline_text,
            inline_html,
            text_blob,
            html_blob,
            image_blob: None,
            char_count: Some(preview_src.chars().count()),
            line_count: Some(count_lines(preview_src)),
            color_hex: detect_color_hex(preview_src),
            image_dims: None,
            file_paths: Vec::new(),
            byte_size: (html.len() + plain_text.map_or(0, str::len)) as u64,
            source_host_id: source.host_id,
            source_host_name: source.host_name,
            source_os: source.os,
            source_app: source.app,
            pinned: false,
            pin_slot: None,
            copy_count: 1,
            created_at_ms: now,
            updated_at_ms: now,
        };
        self.insert_entry(entry);
        Some(id)
    }

    pub fn record_image_png(&mut self, png: &[u8], source: ClipboardSource) -> Option<u64> {
        if !self.config.enabled || png.is_empty() {
            return None;
        }
        let max_blob_bytes = self.max_blob_bytes();
        if (png.len() as u64) > max_blob_bytes {
            return None;
        }
        let hash = hash_payload(b"png", png);
        let hash_hex = encode_hex(&hash);
        if let Some(id) = self.bump_existing(&hash_hex, &source) {
            return Some(id);
        }

        let now = now_unix_ms();
        let id = self.alloc_id();
        let dims = parse_png_dimensions(png);
        let blob_name = format!("{hash_hex}.png");
        self.store_blob(&blob_name, png);

        let preview = match dims {
            Some((w, h)) => format!("Image {w}x{h} ({})", format_byte_size(png.len() as u64)),
            None => format!("Image ({})", format_byte_size(png.len() as u64)),
        };

        let entry = StoredEntry {
            id,
            content_hash_hex: hash_hex,
            kind: ClipboardEntryKind::Image,
            preview,
            inline_text: None,
            inline_html: None,
            text_blob: None,
            html_blob: None,
            image_blob: Some(blob_name),
            char_count: None,
            line_count: None,
            color_hex: None,
            image_dims: dims,
            file_paths: Vec::new(),
            byte_size: png.len() as u64,
            source_host_id: source.host_id,
            source_host_name: source.host_name,
            source_os: source.os,
            source_app: source.app,
            pinned: false,
            pin_slot: None,
            copy_count: 1,
            created_at_ms: now,
            updated_at_ms: now,
        };
        self.insert_entry(entry);
        Some(id)
    }

    pub fn record_files(&mut self, paths: &[PathBuf], source: ClipboardSource) -> Option<u64> {
        if !self.config.enabled || paths.is_empty() {
            return None;
        }
        let mut normalized: Vec<String> = paths
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty())
            .collect();
        if normalized.is_empty() {
            return None;
        }
        normalized.sort();
        let joined = normalized.join("\0");
        let hash = hash_payload(b"files", joined.as_bytes());
        let hash_hex = encode_hex(&hash);
        if let Some(id) = self.bump_existing(&hash_hex, &source) {
            return Some(id);
        }

        let now = now_unix_ms();
        let id = self.alloc_id();
        let total_size: u64 = paths
            .iter()
            .filter_map(|p| fs::metadata(p).ok().map(|m| m.len()))
            .sum();
        let names: Vec<String> = paths
            .iter()
            .map(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .map(str::to_owned)
                    .unwrap_or_else(|| p.to_string_lossy().into_owned())
            })
            .collect();
        let preview = if names.len() == 1 {
            names[0].clone()
        } else {
            format!("{} files: {}", names.len(), names.join(", "))
        };

        let entry = StoredEntry {
            id,
            content_hash_hex: hash_hex,
            kind: ClipboardEntryKind::Files,
            preview: make_text_preview(&preview),
            inline_text: None,
            inline_html: None,
            text_blob: None,
            html_blob: None,
            image_blob: None,
            char_count: None,
            line_count: None,
            color_hex: None,
            image_dims: None,
            file_paths: normalized,
            byte_size: total_size,
            source_host_id: source.host_id,
            source_host_name: source.host_name,
            source_os: source.os,
            source_app: source.app,
            pinned: false,
            pin_slot: None,
            copy_count: 1,
            created_at_ms: now,
            updated_at_ms: now,
        };
        self.insert_entry(entry);
        Some(id)
    }

    /// Queries history entries with optional fuzzy text search, `@device` tokens, kind/source
    /// filters, and pinned-first ordering.
    pub fn query(&self, filter: &ClipboardHistoryQuery) -> Vec<ClipboardEntrySummary> {
        let blobs_dir = self.blobs_dir();
        let limit = if filter.limit == 0 {
            50
        } else {
            filter.limit.min(500)
        };

        let mut source_token: Option<String> = None;
        let mut text_tokens: Vec<String> = Vec::new();
        if let Some(ref raw) = filter.query {
            for token in raw.split_whitespace() {
                if let Some(tag) = token.strip_prefix('@') {
                    if !tag.is_empty() {
                        source_token = Some(tag.to_ascii_lowercase());
                        continue;
                    }
                }
                text_tokens.push(token.to_ascii_lowercase());
            }
        }

        let mut scored: Vec<(i32, usize, &StoredEntry)> = Vec::new();
        for (idx, entry) in self.entries.iter().enumerate() {
            if filter.pinned_only && !entry.pinned {
                continue;
            }
            if let Some(kind) = filter.kind {
                if entry.kind != kind {
                    continue;
                }
            }
            if let Some(ref src) = filter.source_host_id {
                if !matches_source_filter(entry, src, filter.local_host_id.as_deref()) {
                    continue;
                }
            }
            if let Some(ref tag) = source_token {
                if !matches_source_filter(entry, tag, filter.local_host_id.as_deref()) {
                    continue;
                }
            }

            if text_tokens.is_empty() {
                // Default view: pinned items first (ordered by pin_slot then recency),
                // followed by recent unpinned items.
                let pin_rank = if entry.pinned {
                    1_000 - i32::from(entry.pin_slot.unwrap_or(99))
                } else {
                    0
                };
                scored.push((pin_rank, idx, entry));
            } else {
                let Some(score) = score_entry(entry, &text_tokens) else {
                    continue;
                };
                let bonus = if entry.pinned { 15 } else { 0 };
                scored.push((score + bonus, idx, entry));
            }
        }

        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        scored
            .into_iter()
            .take(limit)
            .map(|(_, _, entry)| entry.summary(&blobs_dir))
            .collect()
    }

    pub fn get_detail(&self, id: u64) -> Option<ClipboardEntryDetail> {
        let entry = self.entries.iter().find(|e| e.id == id)?;
        let summary = entry.summary(&self.blobs_dir());
        let text = self.load_entry_text(entry);
        let has_html = entry.inline_html.is_some() || entry.html_blob.is_some();
        Some(ClipboardEntryDetail {
            summary,
            text,
            has_html,
        })
    }

    /// Loads the full clipboard payload for `id` so it can be written back to the OS clipboard.
    pub fn get_payload(&self, id: u64, plain_text_only: bool) -> Option<ClipboardEntryPayload> {
        let entry = self.entries.iter().find(|e| e.id == id)?;
        match entry.kind {
            ClipboardEntryKind::Text => {
                let text = self.load_entry_text(entry)?;
                Some(ClipboardEntryPayload::Text(text))
            }
            ClipboardEntryKind::Html => {
                let plain = self.load_entry_text(entry);
                if plain_text_only {
                    let fallback = plain
                        .or_else(|| self.load_entry_html(entry))
                        .unwrap_or_else(|| entry.preview.clone());
                    Some(ClipboardEntryPayload::Text(fallback))
                } else {
                    let html = self.load_entry_html(entry)?;
                    Some(ClipboardEntryPayload::Html {
                        html,
                        plain_text: plain,
                    })
                }
            }
            ClipboardEntryKind::Image => {
                if plain_text_only {
                    return entry
                        .image_blob
                        .as_ref()
                        .map(|name| self.blobs_dir().join(name).to_string_lossy().into_owned())
                        .map(ClipboardEntryPayload::Text);
                }
                let name = entry.image_blob.as_deref()?;
                let bytes = self.load_blob(name)?;
                Some(ClipboardEntryPayload::ImagePng(bytes))
            }
            ClipboardEntryKind::Files => {
                if plain_text_only {
                    return Some(ClipboardEntryPayload::Text(entry.file_paths.join("\n")));
                }
                let paths: Vec<PathBuf> = entry.file_paths.iter().map(PathBuf::from).collect();
                Some(ClipboardEntryPayload::Files(paths))
            }
        }
    }

    /// Marks `id` as most recently used after pasting it so frequently pasted items stay near
    /// the top without duplicating the entry.
    pub fn touch(&mut self, id: u64) -> bool {
        let Some(pos) = self.entries.iter().position(|e| e.id == id) else {
            return false;
        };
        let mut entry = self.entries.remove(pos);
        entry.updated_at_ms = now_unix_ms();
        self.entries.insert(0, entry);
        self.persist_if_enabled();
        true
    }

    pub fn set_pinned(&mut self, id: u64, pinned: Option<bool>) -> Option<bool> {
        let used_slots: HashSet<u8> = self
            .entries
            .iter()
            .filter(|e| e.pinned && e.id != id)
            .filter_map(|e| e.pin_slot)
            .collect();
        let entry = self.entries.iter_mut().find(|e| e.id == id)?;
        let next = pinned.unwrap_or(!entry.pinned);
        entry.pinned = next;
        if next {
            if entry.pin_slot.is_none() {
                entry.pin_slot = (1..=9).find(|slot| !used_slots.contains(slot));
            }
        } else {
            entry.pin_slot = None;
        }
        let result = entry.pinned;
        self.persist_if_enabled();
        Some(result)
    }

    pub fn delete(&mut self, id: u64) -> bool {
        let Some(pos) = self.entries.iter().position(|e| e.id == id) else {
            return false;
        };
        let removed = self.entries.remove(pos);
        self.cleanup_unused_blobs_for(&removed);
        self.persist_if_enabled();
        true
    }

    pub fn clear(&mut self, include_pinned: bool) -> usize {
        let before = self.entries.len();
        let mut removed_entries = Vec::new();
        self.entries.retain(|entry| {
            let keep = !include_pinned && entry.pinned;
            if !keep {
                removed_entries.push(entry.clone());
            }
            keep
        });
        for removed in &removed_entries {
            self.cleanup_unused_blobs_for(removed);
        }
        let count = before - self.entries.len();
        if count > 0 {
            self.persist_if_enabled();
        }
        count
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Computes the same content digest used for deduplication so `mesh.rs` can suppress
    /// re-recording payloads that Rimless itself just wrote to the OS clipboard.
    pub fn digest_text(text: &str) -> [u8; 32] {
        hash_payload(b"text", text.as_bytes())
    }

    pub fn digest_html(html: &str) -> [u8; 32] {
        hash_payload(b"html", html.as_bytes())
    }

    pub fn digest_image_png(png: &[u8]) -> [u8; 32] {
        rimless_net::canonical_image_png_digest(png)
    }

    pub fn digest_files(paths: &[PathBuf]) -> [u8; 32] {
        let mut normalized: Vec<String> = paths
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty())
            .collect();
        normalized.sort();
        hash_payload(b"files", normalized.join("\0").as_bytes())
    }

    fn alloc_id(&mut self) -> u64 {
        let id = self.next_id.max(1);
        self.next_id = id.saturating_add(1);
        id
    }

    fn bump_existing(&mut self, hash_hex: &str, source: &ClipboardSource) -> Option<u64> {
        let pos = self
            .entries
            .iter()
            .position(|e| e.content_hash_hex == hash_hex)?;
        let mut entry = self.entries.remove(pos);
        entry.updated_at_ms = now_unix_ms();
        entry.copy_count = entry.copy_count.saturating_add(1);
        entry.source_host_id = source.host_id.clone();
        entry.source_host_name = source.host_name.clone();
        entry.source_os = source.os;
        if source.app.is_some() {
            entry.source_app = source.app.clone();
        }
        let id = entry.id;
        self.entries.insert(0, entry);
        self.persist_if_enabled();
        Some(id)
    }

    fn insert_entry(&mut self, entry: StoredEntry) {
        self.entries.insert(0, entry);
        self.enforce_limits();
        self.persist_if_enabled();
    }

    fn enforce_limits(&mut self) {
        let max_unpinned = self.config.max_entries;
        let mut unpinned_seen = 0usize;
        let mut evicted = Vec::new();
        self.entries.retain(|entry| {
            if entry.pinned {
                return true;
            }
            if unpinned_seen < max_unpinned {
                unpinned_seen += 1;
                true
            } else {
                evicted.push(entry.clone());
                false
            }
        });

        let max_blob_bytes = self.max_blob_bytes();
        let mut total_blob_bytes: u64 = self
            .entries
            .iter()
            .filter(|e| !e.blob_names().is_empty())
            .map(|e| e.byte_size)
            .sum();

        while total_blob_bytes > max_blob_bytes {
            let Some(pos) = self
                .entries
                .iter()
                .rposition(|e| !e.pinned && !e.blob_names().is_empty())
            else {
                break;
            };
            let removed = self.entries.remove(pos);
            total_blob_bytes = total_blob_bytes.saturating_sub(removed.byte_size);
            evicted.push(removed);
        }

        for removed in &evicted {
            self.cleanup_unused_blobs_for(removed);
        }
    }

    fn max_blob_bytes(&self) -> u64 {
        u64::from(self.config.max_blob_mb) * 1024 * 1024
    }

    fn index_path(&self) -> PathBuf {
        self.storage_dir.join("history.json")
    }

    fn blobs_dir(&self) -> PathBuf {
        self.storage_dir.join("blobs")
    }

    fn load_entry_text(&self, entry: &StoredEntry) -> Option<String> {
        if let Some(ref s) = entry.inline_text {
            return Some(s.clone());
        }
        let name = entry.text_blob.as_deref()?;
        let bytes = self.load_blob(name)?;
        String::from_utf8(bytes).ok()
    }

    fn load_entry_html(&self, entry: &StoredEntry) -> Option<String> {
        if let Some(ref s) = entry.inline_html {
            return Some(s.clone());
        }
        let name = entry.html_blob.as_deref()?;
        let bytes = self.load_blob(name)?;
        String::from_utf8(bytes).ok()
    }

    fn store_blob(&mut self, name: &str, bytes: &[u8]) {
        if self.config.persist {
            if let Err(err) = self.write_blob_file(name, bytes) {
                tracing::warn!(%err, blob = name, "failed to persist clipboard blob; keeping in memory");
                self.memory_blobs.insert(name.to_owned(), bytes.to_vec());
            }
        } else {
            self.memory_blobs.insert(name.to_owned(), bytes.to_vec());
        }
    }

    fn load_blob(&self, name: &str) -> Option<Vec<u8>> {
        if let Some(bytes) = self.memory_blobs.get(name) {
            return Some(bytes.clone());
        }
        fs::read(self.blobs_dir().join(name)).ok()
    }

    fn write_blob_file(&self, name: &str, bytes: &[u8]) -> std::io::Result<()> {
        let dir = self.blobs_dir();
        ensure_private_dir(&dir)?;
        let path = dir.join(name);
        if path.exists() {
            return Ok(());
        }
        write_atomic(&path, bytes)
    }

    fn cleanup_unused_blobs_for(&mut self, removed: &StoredEntry) {
        for name in removed.blob_names() {
            let still_used = self.entries.iter().any(|e| e.blob_names().contains(&name));
            if !still_used {
                self.memory_blobs.remove(name);
                if self.config.persist {
                    let _ = fs::remove_file(self.blobs_dir().join(name));
                }
            }
        }
    }

    fn gc_orphan_blobs(&self) {
        let dir = self.blobs_dir();
        let Ok(read_dir) = fs::read_dir(&dir) else {
            return;
        };
        let referenced: HashSet<&str> = self.entries.iter().flat_map(|e| e.blob_names()).collect();
        for entry in read_dir.flatten() {
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !referenced.contains(name) {
                let _ = fs::remove_file(path);
            }
        }
    }

    fn load_from_disk(&mut self) {
        let path = self.index_path();
        let Ok(raw) = fs::read_to_string(&path) else {
            return;
        };
        let Ok(index) = serde_json::from_str::<PersistedIndex>(&raw) else {
            tracing::warn!(path = %path.display(), "ignoring unreadable clipboard history index");
            return;
        };
        let blobs_dir = self.blobs_dir();
        self.entries = index
            .entries
            .into_iter()
            .filter(|entry| {
                // Drop entries whose required on-disk blob vanished externally.
                entry
                    .blob_names()
                    .iter()
                    .all(|name| blobs_dir.join(name).is_file())
            })
            .collect();
        let max_existing = self.entries.iter().map(|e| e.id).max().unwrap_or(0);
        self.next_id = index.next_id.max(max_existing.saturating_add(1)).max(1);
        self.enforce_limits();
    }

    fn persist_if_enabled(&self) {
        if self.config.persist {
            self.save_to_disk();
        }
    }

    fn save_to_disk(&self) {
        let path = self.index_path();
        if let Some(parent) = path.parent() {
            if let Err(err) = ensure_private_dir(parent) {
                tracing::warn!(%err, dir = %parent.display(), "failed to create clipboard history dir");
                return;
            }
        }
        let payload = PersistedIndex {
            version: INDEX_VERSION,
            next_id: self.next_id,
            entries: self.entries.clone(),
        };
        match serde_json::to_vec(&payload) {
            Ok(bytes) => {
                if let Err(err) = write_atomic(&path, &bytes) {
                    tracing::warn!(%err, path = %path.display(), "failed to persist clipboard history index");
                }
            }
            Err(err) => {
                tracing::warn!(%err, "failed to serialize clipboard history index");
            }
        }
    }

    fn remove_disk_files(&self) {
        let _ = fs::remove_file(self.index_path());
        let _ = fs::remove_dir_all(self.blobs_dir());
    }
}

fn ensure_private_dir(dir: &Path) -> std::io::Result<()> {
    if !dir.exists() {
        fs::create_dir_all(dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
        }
    }
    Ok(())
}

fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    ensure_private_dir(dir)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(bytes)?;
    tmp.flush()?;
    tmp.persist(path).map_err(|e| e.error)?;
    Ok(())
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn hash_payload(domain: &[u8], data: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(domain);
    hasher.update([0u8]);
    hasher.update(data);
    hasher.finalize().into()
}

fn encode_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn make_text_preview(raw: &str) -> String {
    let collapsed = raw
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" ↵ ");
    let source = if collapsed.is_empty() {
        raw
    } else {
        &collapsed
    };
    let mut chars = source.chars();
    let head: String = chars.by_ref().take(PREVIEW_MAX_CHARS).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

fn count_lines(text: &str) -> usize {
    if text.is_empty() {
        0
    } else {
        text.lines().count().max(1)
    }
}

/// Detects standalone CSS hex colors (`#RGB`, `#RRGGBB`, `#RRGGBBAA`) for swatch rendering.
pub fn detect_color_hex(text: &str) -> Option<String> {
    let trimmed = text.trim();
    let hex = trimmed.strip_prefix('#')?;
    let valid_len = matches!(hex.len(), 3 | 6 | 8);
    if valid_len && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(trimmed.to_ascii_uppercase())
    } else {
        None
    }
}

/// Extracts `(width, height)` directly from a PNG IHDR chunk without decoding pixels.
pub fn parse_png_dimensions(png: &[u8]) -> Option<(u32, u32)> {
    const PNG_SIG: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];
    if png.len() < 24 || png[..8] != PNG_SIG || &png[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes([png[16], png[17], png[18], png[19]]);
    let height = u32::from_be_bytes([png[20], png[21], png[22], png[23]]);
    (width > 0 && height > 0).then_some((width, height))
}

fn format_byte_size(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{} KB", bytes.div_ceil(1024))
    } else {
        format!("{bytes} B")
    }
}

fn matches_source_filter(entry: &StoredEntry, filter: &str, local_host_id: Option<&str>) -> bool {
    let f = filter.trim().to_ascii_lowercase();
    if f.is_empty() || f == "all" {
        return true;
    }
    if f == "local" || f == "this" {
        return local_host_id.is_some_and(|local| entry.source_host_id == local);
    }
    if f == "remote" || f == "other" {
        return local_host_id.is_none_or(|local| entry.source_host_id != local);
    }
    if matches!(f.as_str(), "win" | "windows") {
        return entry.source_os == OsKind::Windows;
    }
    if matches!(f.as_str(), "mac" | "macos") {
        return entry.source_os == OsKind::MacOS;
    }
    entry.source_host_id.to_ascii_lowercase().contains(&f)
        || entry.source_host_name.to_ascii_lowercase().contains(&f)
}

fn score_entry(entry: &StoredEntry, tokens: &[String]) -> Option<i32> {
    let mut haystacks: Vec<(String, i32)> = vec![(entry.preview.to_ascii_lowercase(), 40)];
    if let Some(ref text) = entry.inline_text {
        haystacks.push((text.to_ascii_lowercase(), 30));
    }
    if let Some(ref app) = entry.source_app {
        haystacks.push((app.to_ascii_lowercase(), 20));
    }
    haystacks.push((entry.source_host_name.to_ascii_lowercase(), 15));
    for path in &entry.file_paths {
        haystacks.push((path.to_ascii_lowercase(), 25));
    }

    let mut total = 0i32;
    for token in tokens {
        let mut best: Option<i32> = None;
        for (hay, weight) in &haystacks {
            if let Some(pos) = hay.find(token.as_str()) {
                let prefix_bonus = if pos == 0 { 25 } else { 0 };
                let score = weight + 40 + prefix_bonus;
                best = Some(best.map_or(score, |cur| cur.max(score)));
            } else if is_subsequence(token, hay) {
                let score = weight + 10;
                best = Some(best.map_or(score, |cur| cur.max(score)));
            }
        }
        total += best?;
    }
    Some(total)
}

fn is_subsequence(needle: &str, haystack: &str) -> bool {
    let mut needle_chars = needle.chars();
    let Some(mut target) = needle_chars.next() else {
        return true;
    };
    for ch in haystack.chars() {
        if ch == target {
            match needle_chars.next() {
                Some(next) => target = next,
                None => return true,
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mac_source(app: Option<&str>) -> ClipboardSource {
        ClipboardSource {
            host_id: "host-mac".into(),
            host_name: "MacBook Pro".into(),
            os: OsKind::MacOS,
            app: app.map(str::to_owned),
        }
    }

    fn win_source(app: Option<&str>) -> ClipboardSource {
        ClipboardSource {
            host_id: "host-win".into(),
            host_name: "WinPC".into(),
            os: OsKind::Windows,
            app: app.map(str::to_owned),
        }
    }

    fn minimal_png(width: u32, height: u32, extra: &[u8]) -> Vec<u8> {
        let mut out = vec![137, 80, 78, 71, 13, 10, 26, 10];
        out.extend_from_slice(&13u32.to_be_bytes());
        out.extend_from_slice(b"IHDR");
        out.extend_from_slice(&width.to_be_bytes());
        out.extend_from_slice(&height.to_be_bytes());
        out.extend_from_slice(&[8, 6, 0, 0, 0]);
        out.extend_from_slice(extra);
        out
    }

    #[test]
    fn dedup_preserves_pin_and_moves_entry_to_top() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = ClipboardHistoryStore::open(
            dir.path().to_path_buf(),
            ClipboardHistoryConfig::default(),
        );

        let id1 = store
            .record_text("first snippet", mac_source(Some("com.apple.Terminal")))
            .unwrap();
        let id2 = store
            .record_text("second snippet", win_source(Some("Code.exe")))
            .unwrap();
        assert_eq!(store.set_pinned(id1, Some(true)), Some(true));

        let dup_id = store
            .record_text("first snippet", win_source(Some("Code.exe")))
            .unwrap();
        assert_eq!(dup_id, id1);
        assert_eq!(store.len(), 2);

        let items = store.query(&ClipboardHistoryQuery::default());
        assert_eq!(items[0].id, id1);
        assert!(items[0].pinned);
        assert_eq!(items[0].pin_slot, Some(1));
        assert_eq!(items[0].source_host_name, "WinPC");
        assert_eq!(items[1].id, id2);
    }

    #[test]
    fn eviction_protects_pinned_entries_and_gcs_blobs() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = ClipboardHistoryConfig {
            max_entries: 10,
            ..ClipboardHistoryConfig::default()
        };
        let mut store = ClipboardHistoryStore::open(dir.path().to_path_buf(), cfg);

        let pinned_id = store
            .record_image_png(&minimal_png(1280, 720, b"pinned"), mac_source(None))
            .unwrap();
        store.set_pinned(pinned_id, Some(true));

        let mut old_img_id = None;
        for i in 0..12 {
            if i == 0 {
                old_img_id =
                    store.record_image_png(&minimal_png(800, 600, b"evict-me"), win_source(None));
            } else {
                store.record_text(&format!("entry-{i}"), mac_source(None));
            }
        }

        // Pinned image survived; oldest unpinned image was evicted and its blob removed.
        assert!(store.get_detail(pinned_id).is_some());
        assert!(store.get_detail(old_img_id.unwrap()).is_none());
        let blobs: Vec<_> = fs::read_dir(dir.path().join("blobs"))
            .unwrap()
            .flatten()
            .collect();
        assert_eq!(blobs.len(), 1);
    }

    #[test]
    fn persistence_round_trip_and_fuzzy_source_search() {
        let dir = tempfile::tempdir().unwrap();
        {
            let mut store = ClipboardHistoryStore::open(
                dir.path().to_path_buf(),
                ClipboardHistoryConfig::default(),
            );
            store.record_text("#FF6B00", mac_source(Some("com.figma.Desktop")));
            store.record_html(
                "<b>Error 502</b>",
                Some("Error 502 gateway timeout"),
                win_source(Some("chrome.exe")),
            );
            store.record_image_png(&minimal_png(1920, 1080, b"img"), win_source(None));
        }

        let reopened = ClipboardHistoryStore::open(
            dir.path().to_path_buf(),
            ClipboardHistoryConfig::default(),
        );
        assert_eq!(reopened.len(), 3);

        // `@win` filter matches Windows entries only.
        let win_only = reopened.query(&ClipboardHistoryQuery {
            query: Some("@win error".into()),
            ..Default::default()
        });
        assert_eq!(win_only.len(), 1);
        assert_eq!(win_only[0].kind, ClipboardEntryKind::Html);
        assert_eq!(win_only[0].source_os, OsKind::Windows);

        // Plain-text paste strips HTML and returns fallback text.
        let plain = reopened.get_payload(win_only[0].id, true).unwrap();
        assert_eq!(
            plain,
            ClipboardEntryPayload::Text("Error 502 gateway timeout".into())
        );

        // Color hex swatch detected.
        let color = reopened.query(&ClipboardHistoryQuery {
            query: Some("ff6b00".into()),
            ..Default::default()
        });
        assert_eq!(color.len(), 1);
        assert_eq!(color[0].color_hex.as_deref(), Some("#FF6B00"));
    }

    #[test]
    fn ignored_apps_match_case_insensitively() {
        let dir = tempfile::tempdir().unwrap();
        let store = ClipboardHistoryStore::open(
            dir.path().to_path_buf(),
            ClipboardHistoryConfig::default(),
        );
        assert!(store.is_ignored_app(Some("com.1password.1password")));
        assert!(store.is_ignored_app(Some("KeePassXC.exe")));
        assert!(!store.is_ignored_app(Some("com.apple.Terminal")));
    }

    #[test]
    fn parse_png_dimensions_handles_valid_and_invalid_bytes() {
        assert_eq!(
            parse_png_dimensions(&minimal_png(2560, 1440, b"")),
            Some((2560, 1440))
        );
        assert_eq!(parse_png_dimensions(b"not a png"), None);
    }
}
