use std::collections::{HashMap, VecDeque};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use rimless_proto::ControlFrame;
use sha2::{Digest, Sha256};

use crate::ipc::FileTransferSummary;

/// Maximum single file size accepted over the encrypted control channel (256 MiB).
pub const MAX_FILE_TRANSFER_BYTES: u64 = 256 * 1024 * 1024;
/// Chunk size per TCP control frame (64 KiB) so control/heartbeat frames stay snappy.
pub const FILE_CHUNK_BYTES: usize = 64 * 1024;
const MAX_RECENT_TRANSFERS: usize = 20;

/// Sanitizes an untrusted remote filename against path traversal (`..`, slashes, drive prefixes,
/// NUL bytes, and Windows reserved filename characters).
pub fn sanitize_file_name(raw: &str) -> String {
    let base = raw
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("rimless-file")
        .trim();
    let cleaned: String = base
        .chars()
        .filter(|&c| {
            !c.is_control() && !matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
        })
        .collect();
    let trimmed = cleaned.trim_matches(['.', ' ']);
    if trimmed.is_empty() {
        "rimless-file".to_owned()
    } else {
        trimmed.chars().take(180).collect()
    }
}

/// Default staging directory for received cross-screen files (`~/Downloads/Rimless`).
pub fn downloads_dir() -> PathBuf {
    #[cfg(windows)]
    let home = std::env::var_os("USERPROFILE").map(PathBuf::from);
    #[cfg(not(windows))]
    let home = std::env::var_os("HOME").map(PathBuf::from);

    home.unwrap_or_else(std::env::temp_dir)
        .join("Downloads")
        .join("Rimless")
}

/// Returns a non-colliding destination path inside `dir` (e.g. `report.pdf` -> `report (1).pdf`).
pub fn unique_dest_path(dir: &Path, sanitized_name: &str) -> PathBuf {
    let candidate = dir.join(sanitized_name);
    if !candidate.exists() {
        return candidate;
    }
    let stem = Path::new(sanitized_name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("rimless-file");
    let ext = Path::new(sanitized_name)
        .extension()
        .and_then(|s| s.to_str());
    for i in 1..10_000u32 {
        let name = match ext {
            Some(e) if !e.is_empty() => format!("{stem} ({i}).{e}"),
            _ => format!("{stem} ({i})"),
        };
        let next = dir.join(name);
        if !next.exists() {
            return next;
        }
    }
    dir.join(format!("{sanitized_name}.recv"))
}

/// Prepares a local file for chunked encrypted transfer: validates size <= 256 MiB and computes SHA-256.
pub fn prepare_outgoing_file(path: &Path) -> std::io::Result<(String, u64, [u8; 32])> {
    let meta = fs::metadata(path)?;
    if !meta.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "path is not a regular file",
        ));
    }
    let total_bytes = meta.len();
    if total_bytes > MAX_FILE_TRANSFER_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!(
                "file exceeds {} MiB limit",
                MAX_FILE_TRANSFER_BYTES / (1024 * 1024)
            ),
        ));
    }
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let sha256: [u8; 32] = hasher.finalize().into();
    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .map(sanitize_file_name)
        .unwrap_or_else(|| "rimless-file".into());
    Ok((file_name, total_bytes, sha256))
}

struct ActiveIncoming {
    peer_host_id: String,
    file_name: String,
    total_bytes: u64,
    expected_sha256: [u8; 32],
    received_bytes: u64,
    temp_path: PathBuf,
    final_path: PathBuf,
    file: File,
    hasher: Sha256,
}

/// Manages in-flight incoming encrypted file transfers and recent transfer history for UI status.
pub struct FileTransferManager {
    dest_dir: PathBuf,
    incoming: HashMap<(String, u64), ActiveIncoming>,
    recent: VecDeque<FileTransferSummary>,
    next_transfer_id: u64,
}

impl FileTransferManager {
    pub fn new(dest_dir: PathBuf) -> Self {
        Self {
            dest_dir,
            incoming: HashMap::new(),
            recent: VecDeque::with_capacity(MAX_RECENT_TRANSFERS),
            next_transfer_id: 1,
        }
    }

    pub fn allocate_transfer_id(&mut self) -> u64 {
        let id = self.next_transfer_id;
        self.next_transfer_id = self.next_transfer_id.wrapping_add(1).max(1);
        id
    }

    pub fn record_summary(&mut self, summary: FileTransferSummary) {
        if let Some(existing) = self.recent.iter_mut().find(|s| {
            s.transfer_id == summary.transfer_id
                && s.direction == summary.direction
                && s.peer_host_id == summary.peer_host_id
        }) {
            *existing = summary;
            return;
        }
        if self.recent.len() >= MAX_RECENT_TRANSFERS {
            self.recent.pop_front();
        }
        self.recent.push_back(summary);
    }

    pub fn recent_summaries(&self) -> Vec<FileTransferSummary> {
        self.recent.iter().rev().cloned().collect()
    }

    pub fn on_start(
        &mut self,
        peer_host_id: &str,
        transfer_id: u64,
        file_name: &str,
        total_bytes: u64,
        sha256: [u8; 32],
    ) -> std::result::Result<(), String> {
        if total_bytes > MAX_FILE_TRANSFER_BYTES {
            return Err(format!(
                "file too large ({total_bytes} bytes > {MAX_FILE_TRANSFER_BYTES})"
            ));
        }
        fs::create_dir_all(&self.dest_dir)
            .map_err(|e| format!("failed to create {}: {e}", self.dest_dir.display()))?;
        let safe_name = sanitize_file_name(file_name);
        let final_path = unique_dest_path(&self.dest_dir, &safe_name);
        let temp_path = self
            .dest_dir
            .join(format!(".rimless-part-{transfer_id}-{safe_name}.tmp"));
        let file =
            File::create(&temp_path).map_err(|e| format!("failed to create temp file: {e}"))?;

        self.incoming.insert(
            (peer_host_id.to_owned(), transfer_id),
            ActiveIncoming {
                peer_host_id: peer_host_id.to_owned(),
                file_name: safe_name.clone(),
                total_bytes,
                expected_sha256: sha256,
                received_bytes: 0,
                temp_path,
                final_path,
                file,
                hasher: Sha256::new(),
            },
        );
        self.record_summary(FileTransferSummary {
            transfer_id,
            peer_host_id: peer_host_id.to_owned(),
            file_name: safe_name,
            direction: "receive".into(),
            transferred_bytes: 0,
            total_bytes,
            status: "in_progress".into(),
            saved_path: None,
        });
        Ok(())
    }

    pub fn on_chunk(
        &mut self,
        peer_host_id: &str,
        transfer_id: u64,
        offset: u64,
        data: &[u8],
    ) -> std::result::Result<(), String> {
        let key = (peer_host_id.to_owned(), transfer_id);
        let Some(active) = self.incoming.get_mut(&key) else {
            return Err(format!("unknown transfer_id {transfer_id}"));
        };
        if offset != active.received_bytes {
            return Err(format!(
                "out-of-order chunk offset {offset} (expected {})",
                active.received_bytes
            ));
        }
        let next_total = active.received_bytes.saturating_add(data.len() as u64);
        if next_total > active.total_bytes {
            return Err("chunk exceeds declared total_bytes".into());
        }
        active
            .file
            .write_all(data)
            .map_err(|e| format!("disk write error: {e}"))?;
        active.hasher.update(data);
        active.received_bytes = next_total;

        let summary = FileTransferSummary {
            transfer_id,
            peer_host_id: active.peer_host_id.clone(),
            file_name: active.file_name.clone(),
            direction: "receive".into(),
            transferred_bytes: active.received_bytes,
            total_bytes: active.total_bytes,
            status: "in_progress".into(),
            saved_path: None,
        };
        self.record_summary(summary);
        Ok(())
    }

    /// Finalizes a transfer, verifies exact size and SHA-256 digest, atomically moves the file
    /// into `~/Downloads/Rimless`, and returns its final local path.
    pub fn on_complete(
        &mut self,
        peer_host_id: &str,
        transfer_id: u64,
    ) -> std::result::Result<PathBuf, String> {
        let key = (peer_host_id.to_owned(), transfer_id);
        let Some(mut active) = self.incoming.remove(&key) else {
            return Err(format!("unknown transfer_id {transfer_id}"));
        };
        if let Err(e) = active.file.flush() {
            let _ = fs::remove_file(&active.temp_path);
            return Err(format!("flush failed: {e}"));
        }
        drop(active.file);

        if active.received_bytes != active.total_bytes {
            let _ = fs::remove_file(&active.temp_path);
            let reason = format!(
                "size mismatch ({} != {})",
                active.received_bytes, active.total_bytes
            );
            self.record_summary(FileTransferSummary {
                transfer_id,
                peer_host_id: active.peer_host_id,
                file_name: active.file_name,
                direction: "receive".into(),
                transferred_bytes: active.received_bytes,
                total_bytes: active.total_bytes,
                status: format!("failed: {reason}"),
                saved_path: None,
            });
            return Err(reason);
        }

        let actual: [u8; 32] = active.hasher.finalize().into();
        if actual != active.expected_sha256 {
            let _ = fs::remove_file(&active.temp_path);
            let reason = "SHA-256 verification failed".to_owned();
            self.record_summary(FileTransferSummary {
                transfer_id,
                peer_host_id: active.peer_host_id,
                file_name: active.file_name,
                direction: "receive".into(),
                transferred_bytes: active.received_bytes,
                total_bytes: active.total_bytes,
                status: format!("failed: {reason}"),
                saved_path: None,
            });
            return Err(reason);
        }

        fs::rename(&active.temp_path, &active.final_path).map_err(|e| {
            let _ = fs::remove_file(&active.temp_path);
            format!("rename failed: {e}")
        })?;

        self.record_summary(FileTransferSummary {
            transfer_id,
            peer_host_id: active.peer_host_id,
            file_name: active.file_name,
            direction: "receive".into(),
            transferred_bytes: active.total_bytes,
            total_bytes: active.total_bytes,
            status: "completed".into(),
            saved_path: Some(active.final_path.display().to_string()),
        });
        Ok(active.final_path)
    }

    pub fn abort_incoming(&mut self) -> Vec<(String, u64)> {
        let ids: Vec<_> = self.incoming.keys().cloned().collect();
        for (peer, id) in &ids {
            self.on_abort(peer, *id, "sharing stopped");
        }
        ids
    }

    pub fn on_abort(&mut self, peer_host_id: &str, transfer_id: u64, reason: &str) {
        let key = (peer_host_id.to_owned(), transfer_id);
        if let Some(active) = self.incoming.remove(&key) {
            drop(active.file);
            let _ = fs::remove_file(&active.temp_path);
            self.record_summary(FileTransferSummary {
                transfer_id,
                peer_host_id: active.peer_host_id,
                file_name: active.file_name,
                direction: "receive".into(),
                transferred_bytes: active.received_bytes,
                total_bytes: active.total_bytes,
                status: format!("aborted: {reason}"),
                saved_path: None,
            });
        }
    }

    /// Reads `path` and streams `FileTransferStart`, `FileTransferChunk*`, and `FileTransferComplete`
    /// frames over `tcp_tx` asynchronously without blocking the main hub loop, reporting live
    /// progress and completion/failure status back over `status_tx`.
    pub fn spawn_send_file(
        transfer_id: u64,
        peer_host_id: String,
        path: PathBuf,
        tcp_tx: tokio::sync::mpsc::Sender<ControlFrame>,
        status_tx: tokio::sync::mpsc::Sender<FileTransferSummary>,
        cancelled: Arc<AtomicBool>,
        max_bytes: Option<u64>,
    ) -> tokio::task::JoinHandle<std::result::Result<(String, u64), String>> {
        tokio::spawn(async move {
            let fallback_name = path
                .file_name()
                .and_then(|s| s.to_str())
                .map(sanitize_file_name)
                .unwrap_or_else(|| "rimless-file".into());
            let saved_path = Some(path.display().to_string());

            let report_error =
                |file_name: String, total_bytes: u64, transferred: u64, msg: &str| {
                    let _ = status_tx.try_send(FileTransferSummary {
                        transfer_id,
                        peer_host_id: peer_host_id.clone(),
                        file_name,
                        direction: "send".into(),
                        transferred_bytes: transferred,
                        total_bytes,
                        status: format!("failed: {msg}"),
                        saved_path: saved_path.clone(),
                    });
                };

            let path_clone = path.clone();
            let prep = tokio::task::spawn_blocking(move || prepare_outgoing_file(&path_clone))
                .await
                .map_err(|e| format!("join error: {e}"))
                .and_then(|res| {
                    res.map_err(|e| format!("failed to read '{}': {e}", path.display()))
                });
            let (file_name, total_bytes, sha256) = match prep {
                Ok(v) => v,
                Err(err) => {
                    report_error(fallback_name, 0, 0, &err);
                    return Err(err);
                }
            };

            if cancelled.load(Ordering::Acquire) || max_bytes.is_some_and(|max| total_bytes > max) {
                let reason = "sharing paused or size limit exceeded";
                report_error(file_name, total_bytes, 0, reason);
                return Err(reason.into());
            }
            if tcp_tx
                .send(ControlFrame::FileTransferStart {
                    transfer_id,
                    file_name: file_name.clone(),
                    total_bytes,
                    sha256,
                })
                .await
                .is_err()
            {
                let err = "peer control channel closed".to_owned();
                report_error(file_name, total_bytes, 0, &err);
                return Err(err);
            }

            let path_for_read = path.clone();
            let progress_tx = status_tx.clone();
            let progress_peer = peer_host_id.clone();
            let progress_name = file_name.clone();
            let progress_saved = saved_path.clone();
            let send_res =
                tokio::task::spawn_blocking(move || -> std::result::Result<(), String> {
                    let mut file =
                        File::open(&path_for_read).map_err(|e| format!("open failed: {e}"))?;
                    let mut offset: u64 = 0;
                    let mut buf = vec![0u8; FILE_CHUNK_BYTES];
                    loop {
                        let n = file
                            .read(&mut buf)
                            .map_err(|e| format!("read failed: {e}"))?;
                        if cancelled.load(Ordering::Acquire) || offset + n as u64 > total_bytes {
                            let reason = "sharing paused or file changed";
                            let _ = tcp_tx.blocking_send(ControlFrame::FileTransferAbort {
                                transfer_id,
                                reason: reason.into(),
                            });
                            return Err(reason.into());
                        }
                        if n == 0 {
                            break;
                        }
                        let chunk = buf[..n].to_vec();
                        if tcp_tx
                            .blocking_send(ControlFrame::FileTransferChunk {
                                transfer_id,
                                offset,
                                data: chunk,
                            })
                            .is_err()
                        {
                            return Err("peer control channel closed mid-transfer".into());
                        }
                        offset += n as u64;
                        let _ = progress_tx.try_send(FileTransferSummary {
                            transfer_id,
                            peer_host_id: progress_peer.clone(),
                            file_name: progress_name.clone(),
                            direction: "send".into(),
                            transferred_bytes: offset,
                            total_bytes,
                            status: "sending".into(),
                            saved_path: progress_saved.clone(),
                        });
                    }
                    tcp_tx
                        .blocking_send(ControlFrame::FileTransferComplete { transfer_id })
                        .map_err(|_| "peer control channel closed on complete".to_owned())?;
                    Ok(())
                })
                .await
                .map_err(|e| format!("join error: {e}"));

            match send_res {
                Ok(Ok(())) => {
                    let _ = status_tx
                        .send(FileTransferSummary {
                            transfer_id,
                            peer_host_id,
                            file_name: file_name.clone(),
                            direction: "send".into(),
                            transferred_bytes: total_bytes,
                            total_bytes,
                            status: "completed".into(),
                            saved_path,
                        })
                        .await;
                    Ok((file_name, total_bytes))
                }
                Ok(Err(err)) | Err(err) => {
                    report_error(file_name, total_bytes, 0, &err);
                    Err(err)
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_file_name_blocks_path_traversal_and_invalid_chars() {
        assert_eq!(sanitize_file_name("../../etc/passwd"), "passwd");
        assert_eq!(
            sanitize_file_name(r"C:\Windows\System32\evil.exe"),
            "evil.exe"
        );
        assert_eq!(sanitize_file_name("report:2026?.pdf"), "report2026.pdf");
        assert_eq!(sanitize_file_name("..."), "rimless-file");
    }

    #[test]
    fn file_transfer_manager_verifies_sha256_and_rejects_corruption() {
        let dir = std::env::temp_dir().join(format!("rimless-xfer-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut mgr = FileTransferManager::new(dir.clone());

        let payload = b"Hello Rimless cross-screen encrypted file transfer!\n";
        let digest: [u8; 32] = Sha256::digest(payload).into();

        mgr.on_start("peer-1", 1, "../hello.txt", payload.len() as u64, digest)
            .unwrap();
        mgr.on_chunk("peer-1", 1, 0, &payload[..20]).unwrap();
        mgr.on_chunk("peer-1", 1, 20, &payload[20..]).unwrap();
        let saved = mgr.on_complete("peer-1", 1).unwrap();
        assert_eq!(saved.file_name().unwrap(), "hello.txt");
        assert_eq!(fs::read(&saved).unwrap(), payload);

        // Tampered payload MUST fail SHA-256 verification and clean up temp file!
        mgr.on_start("peer-1", 2, "bad.bin", 4, [0xFF; 32]).unwrap();
        mgr.on_chunk("peer-1", 2, 0, b"1234").unwrap();
        assert!(mgr.on_complete("peer-1", 2).is_err());

        let _ = fs::remove_dir_all(&dir);
    }
}
