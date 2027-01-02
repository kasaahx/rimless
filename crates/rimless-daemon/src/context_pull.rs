use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rimless_proto::{LogicalRect, OsKind};
use sha2::{Digest, Sha256};
use tokio::sync::oneshot;

use crate::ipc::IpcResponse;

/// Chunk size for encrypted TCP `ContextPullChunk` frames (safely below Noise 65KB frame limit).
pub const CONTEXT_PULL_CHUNK_BYTES: usize = 48 * 1024;
/// Hard ceiling on single-frame PNG payload accepted from a remote peer.
pub const MAX_CONTEXT_PULL_BYTES: usize = 16 * 1024 * 1024;
/// Maximum in-flight duration before a remote context pull times out cleanly.
pub const CONTEXT_PULL_TIMEOUT: Duration = Duration::from_secs(9);
/// Maximum auto-saved PNG captures retained in `context-grabs/`.
const MAX_SAVED_GRABS: usize = 20;

pub fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hasher.finalize().into()
}

pub fn is_ignored_foreground_app(app_id: Option<&str>, ignored_apps: &[String]) -> bool {
    let Some(app) = app_id.map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    let lower = app.to_ascii_lowercase();
    ignored_apps.iter().any(|needle| {
        let n = needle.trim().to_ascii_lowercase();
        !n.is_empty() && lower.contains(&n)
    })
}

pub struct PendingContextMeta {
    pub app_id: Option<String>,
    pub window_title: Option<String>,
    pub display_id: Option<String>,
    pub logical_rect: Option<LogicalRect>,
    pub dpi_scale: f32,
    pub mime: String,
    pub total_bytes: u64,
    pub total_chunks: u32,
    pub sha256: [u8; 32],
}

pub struct CompletedContextPull {
    pub peer_host_id: String,
    pub peer_host_name: String,
    pub peer_os: OsKind,
    pub copy_to_clipboard: bool,
    pub save_path: Option<PathBuf>,
    pub reply: oneshot::Sender<IpcResponse>,
    pub app_id: Option<String>,
    pub window_title: Option<String>,
    pub display_id: Option<String>,
    pub logical_rect: Option<LogicalRect>,
    pub dpi_scale: f32,
    pub mime: Option<String>,
    pub png_bytes: Option<Vec<u8>>,
}

struct PendingContextPull {
    peer_host_id: String,
    peer_host_name: String,
    peer_os: OsKind,
    copy_to_clipboard: bool,
    save_path: Option<PathBuf>,
    reply: oneshot::Sender<IpcResponse>,
    created_at: Instant,
    meta: Option<PendingContextMeta>,
    chunks: Vec<Option<Vec<u8>>>,
    received_chunks: usize,
    received_bytes: usize,
}

#[derive(Default)]
pub struct ContextPullManager {
    next_id: u64,
    pending: HashMap<u64, PendingContextPull>,
}

impl ContextPullManager {
    pub fn start(
        &mut self,
        peer_host_id: String,
        peer_host_name: String,
        peer_os: OsKind,
        copy_to_clipboard: bool,
        save_path: Option<PathBuf>,
        reply: oneshot::Sender<IpcResponse>,
    ) -> u64 {
        self.next_id = self.next_id.wrapping_add(1).max(1);
        let id = self.next_id;
        self.pending.insert(
            id,
            PendingContextPull {
                peer_host_id,
                peer_host_name,
                peer_os,
                copy_to_clipboard,
                save_path,
                reply,
                created_at: Instant::now(),
                meta: None,
                chunks: Vec::new(),
                received_chunks: 0,
                received_bytes: 0,
            },
        );
        id
    }

    pub fn on_denied(&mut self, peer_host_id: &str, request_id: u64, reason: String) {
        let matches = self
            .pending
            .get(&request_id)
            .is_some_and(|p| p.peer_host_id == peer_host_id);
        if !matches {
            return;
        }
        if let Some(entry) = self.pending.remove(&request_id) {
            let _ = entry.reply.send(IpcResponse::Error {
                message: format!("context_pull_denied:{reason}"),
            });
        }
    }

    pub fn on_meta(
        &mut self,
        peer_host_id: &str,
        request_id: u64,
        meta: PendingContextMeta,
    ) -> Option<CompletedContextPull> {
        let matches = self
            .pending
            .get(&request_id)
            .is_some_and(|p| p.peer_host_id == peer_host_id && p.meta.is_none());
        if !matches {
            return None;
        }

        if meta.total_bytes as usize > MAX_CONTEXT_PULL_BYTES
            || (meta.total_chunks as usize)
                > (MAX_CONTEXT_PULL_BYTES / CONTEXT_PULL_CHUNK_BYTES) + 8
        {
            if let Some(entry) = self.pending.remove(&request_id) {
                let _ = entry.reply.send(IpcResponse::Error {
                    message: "remote capture exceeded 16 MiB safety limit".into(),
                });
            }
            return None;
        }

        if meta.total_chunks == 0 {
            let entry = self.pending.remove(&request_id)?;
            return Some(CompletedContextPull {
                peer_host_id: entry.peer_host_id,
                peer_host_name: entry.peer_host_name,
                peer_os: entry.peer_os,
                copy_to_clipboard: false,
                save_path: entry.save_path,
                reply: entry.reply,
                app_id: meta.app_id,
                window_title: meta.window_title,
                display_id: meta.display_id,
                logical_rect: meta.logical_rect,
                dpi_scale: meta.dpi_scale,
                mime: None,
                png_bytes: None,
            });
        }

        if let Some(entry) = self.pending.get_mut(&request_id) {
            entry.chunks = vec![None; meta.total_chunks as usize];
            entry.meta = Some(meta);
        }
        None
    }

    pub fn on_chunk(
        &mut self,
        peer_host_id: &str,
        request_id: u64,
        chunk_index: u32,
        data: Vec<u8>,
    ) -> Option<CompletedContextPull> {
        let idx = chunk_index as usize;
        let ready = {
            let entry = self.pending.get_mut(&request_id)?;
            if entry.peer_host_id != peer_host_id {
                return None;
            }
            let meta = entry.meta.as_ref()?;
            if idx >= entry.chunks.len() {
                return None;
            }
            if entry.chunks[idx].is_none() {
                entry.received_bytes = entry.received_bytes.saturating_add(data.len());
                if entry.received_bytes > MAX_CONTEXT_PULL_BYTES
                    || entry.received_bytes > meta.total_bytes as usize
                {
                    let failed = self.pending.remove(&request_id)?;
                    let _ = failed.reply.send(IpcResponse::Error {
                        message: "remote capture payload size mismatch".into(),
                    });
                    return None;
                }
                entry.chunks[idx] = Some(data);
                entry.received_chunks += 1;
            }
            entry.received_chunks == entry.chunks.len()
        };

        if !ready {
            return None;
        }

        let entry = self.pending.remove(&request_id)?;
        let meta = entry.meta?;
        let mut combined = Vec::with_capacity(meta.total_bytes as usize);
        for chunk in entry.chunks {
            combined.extend_from_slice(&chunk?);
        }

        if combined.len() as u64 != meta.total_bytes || sha256_bytes(&combined) != meta.sha256 {
            let _ = entry.reply.send(IpcResponse::Error {
                message: "remote capture failed SHA-256 integrity verification".into(),
            });
            return None;
        }

        Some(CompletedContextPull {
            peer_host_id: entry.peer_host_id,
            peer_host_name: entry.peer_host_name,
            peer_os: entry.peer_os,
            copy_to_clipboard: entry.copy_to_clipboard,
            save_path: entry.save_path,
            reply: entry.reply,
            app_id: meta.app_id,
            window_title: meta.window_title,
            display_id: meta.display_id,
            logical_rect: meta.logical_rect,
            dpi_scale: meta.dpi_scale,
            mime: Some(meta.mime),
            png_bytes: Some(combined),
        })
    }

    pub fn fail_peer(&mut self, peer_host_id: &str, reason: &str) {
        let ids: Vec<u64> = self
            .pending
            .iter()
            .filter(|(_, p)| p.peer_host_id == peer_host_id)
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            if let Some(entry) = self.pending.remove(&id) {
                let _ = entry.reply.send(IpcResponse::Error {
                    message: format!("remote context pull interrupted: {reason}"),
                });
            }
        }
    }

    pub fn expire_timed_out(&mut self) {
        let now = Instant::now();
        let ids: Vec<u64> = self
            .pending
            .iter()
            .filter(|(_, p)| now.duration_since(p.created_at) >= CONTEXT_PULL_TIMEOUT)
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            if let Some(entry) = self.pending.remove(&id) {
                let _ = entry.reply.send(IpcResponse::Error {
                    message: "remote context pull timed out".into(),
                });
            }
        }
    }
}

fn sanitize_host_slug(name: &str) -> String {
    let mut slug: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    while slug.contains("--") {
        slug = slug.replace("--", "-");
    }
    let trimmed = slug.trim_matches('-');
    if trimmed.is_empty() {
        "peer".into()
    } else {
        trimmed.chars().take(24).collect()
    }
}

pub fn save_grab_png(
    grabs_dir: &Path,
    explicit_path: Option<&Path>,
    peer_host_name: &str,
    png: &[u8],
) -> std::io::Result<PathBuf> {
    let dest = if let Some(path) = explicit_path {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent)?;
        }
        path.to_path_buf()
    } else {
        fs::create_dir_all(grabs_dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(grabs_dir, fs::Permissions::from_mode(0o700));
        }
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let slug = sanitize_host_slug(peer_host_name);
        grabs_dir.join(format!("grab-{slug}-{ts}.png"))
    };

    fs::write(&dest, png)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&dest, fs::Permissions::from_mode(0o600));
    }

    if explicit_path.is_none() {
        prune_old_grabs(grabs_dir);
    }
    Ok(dest)
}

fn prune_old_grabs(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(SystemTime, PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            if path.extension().and_then(|s| s.to_str()) != Some("png") {
                return None;
            }
            let modified = e.metadata().ok()?.modified().ok()?;
            Some((modified, path))
        })
        .collect();
    if files.len() <= MAX_SAVED_GRABS {
        return;
    }
    files.sort_by_key(|(t, _)| *t);
    let drop_count = files.len() - MAX_SAVED_GRABS;
    for (_, path) in files.into_iter().take(drop_count) {
        let _ = fs::remove_file(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reassembles_chunked_png_and_verifies_sha256() {
        let mut mgr = ContextPullManager::default();
        let (tx, _rx) = oneshot::channel();
        let req_id = mgr.start("win".into(), "CCPC".into(), OsKind::Windows, true, None, tx);

        let payload = b"\x89PNG\r\n\x1a\nhello-world-capture".to_vec();
        let digest = sha256_bytes(&payload);
        let mid = payload.len() / 2;

        // Spoofed peer id is ignored.
        assert!(mgr
            .on_meta(
                "evil",
                req_id,
                PendingContextMeta {
                    app_id: None,
                    window_title: None,
                    display_id: None,
                    logical_rect: None,
                    dpi_scale: 1.0,
                    mime: "image/png".into(),
                    total_bytes: payload.len() as u64,
                    total_chunks: 2,
                    sha256: digest,
                }
            )
            .is_none());

        assert!(mgr
            .on_meta(
                "win",
                req_id,
                PendingContextMeta {
                    app_id: Some("Code.exe".into()),
                    window_title: Some("Rimless".into()),
                    display_id: None,
                    logical_rect: None,
                    dpi_scale: 1.5,
                    mime: "image/png".into(),
                    total_bytes: payload.len() as u64,
                    total_chunks: 2,
                    sha256: digest,
                }
            )
            .is_none());

        assert!(mgr
            .on_chunk("win", req_id, 1, payload[mid..].to_vec())
            .is_none());
        let done = mgr
            .on_chunk("win", req_id, 0, payload[..mid].to_vec())
            .expect("completed pull");
        assert_eq!(done.png_bytes.as_deref(), Some(payload.as_slice()));
        assert_eq!(done.app_id.as_deref(), Some("Code.exe"));
        assert_eq!(done.window_title.as_deref(), Some("Rimless"));
    }

    #[test]
    fn rejects_corrupted_sha256_and_propagates_denial() {
        let mut mgr = ContextPullManager::default();
        let (tx, mut rx) = oneshot::channel();
        let req_id = mgr.start(
            "mac".into(),
            "MacPro".into(),
            OsKind::MacOS,
            false,
            None,
            tx,
        );
        mgr.on_denied("mac", req_id, "unauthorized".into());
        assert!(matches!(
            rx.try_recv().unwrap(),
            IpcResponse::Error { message } if message.contains("unauthorized")
        ));

        let (tx2, mut rx2) = oneshot::channel();
        let req_id2 = mgr.start(
            "mac".into(),
            "MacPro".into(),
            OsKind::MacOS,
            false,
            None,
            tx2,
        );
        mgr.on_meta(
            "mac",
            req_id2,
            PendingContextMeta {
                app_id: None,
                window_title: None,
                display_id: None,
                logical_rect: None,
                dpi_scale: 2.0,
                mime: "image/png".into(),
                total_bytes: 4,
                total_chunks: 1,
                sha256: [0xFF; 32],
            },
        );
        assert!(mgr.on_chunk("mac", req_id2, 0, vec![1, 2, 3, 4]).is_none());
        assert!(matches!(
            rx2.try_recv().unwrap(),
            IpcResponse::Error { message } if message.contains("SHA-256")
        ));
    }

    #[test]
    fn ignored_app_matching_is_case_insensitive() {
        let ignored = vec!["1Password".into(), "bitwarden".into()];
        assert!(is_ignored_foreground_app(
            Some("com.1password.1password"),
            &ignored
        ));
        assert!(is_ignored_foreground_app(Some("Bitwarden.exe"), &ignored));
        assert!(!is_ignored_foreground_app(Some("Code.exe"), &ignored));
    }
}
