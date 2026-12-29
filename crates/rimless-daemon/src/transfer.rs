use std::collections::{HashMap, VecDeque};
use std::fs::{self, File};
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use tempfile::NamedTempFile;
use tokio::io::AsyncReadExt;
use tokio::sync::{mpsc, oneshot};
use tokio::task::AbortHandle;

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

const REPLY_TIMEOUT: Duration = Duration::from_secs(120);

/// Hash exactly the bytes retained for this offer, even if the source is
/// edited in place or replaced while the receiver considers the prompt.
fn snapshot_file(path: &Path, limit: u64) -> Result<(File, u64, [u8; 32]), String> {
    let mut source = File::open(path).map_err(|e| e.to_string())?;
    let meta = source.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() || meta.len() > limit {
        return Err("not a regular file or exceeds size limit".into());
    }
    let mut snapshot = tempfile::tempfile().map_err(|e| e.to_string())?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; FILE_CHUNK_BYTES];
    let mut size = 0u64;
    loop {
        let n = source.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        size += n as u64;
        if size > limit {
            return Err("file exceeds size limit".into());
        }
        snapshot.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        hasher.update(&buf[..n]);
    }
    snapshot.rewind().map_err(|e| e.to_string())?;
    Ok((snapshot, size, hasher.finalize().into()))
}

struct ActiveIncoming {
    peer_host_id: String,
    file_name: String,
    total_bytes: u64,
    received_bytes: u64,
    last_activity: Instant,
    chunks: mpsc::Sender<DiskJob>,
    result: oneshot::Receiver<Result<PathBuf, String>>,
    finishing: bool,
}

enum DiskJob {
    Data(Vec<u8>),
    Finish,
}
const MAX_RECEIVERS: usize = 8;
type DiskResult = (String, u64, Result<PathBuf, String>);

// Each file has a private bounded FIFO and completion channel. Dropping the
// receiver invalidates a cancelled session even if a transfer ID is reused.
fn receive_file(
    dir: PathBuf,
    name: String,
    total: u64,
    digest: [u8; 32],
    mut rx: mpsc::Receiver<DiskJob>,
    reply: &oneshot::Sender<Result<PathBuf, String>>,
) -> Result<PathBuf, String> {
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let mut file = NamedTempFile::new_in(&dir).map_err(|e| e.to_string())?;
    let mut hasher = Sha256::new();
    let mut written = 0u64;
    while let Some(job) = rx.blocking_recv() {
        if reply.is_closed() {
            return Err("cancelled".into());
        }
        match job {
            DiskJob::Data(data) => {
                file.write_all(&data).map_err(|e| e.to_string())?;
                hasher.update(&data);
                written += data.len() as u64;
            }
            DiskJob::Finish => {
                if written != total {
                    return Err("received file size mismatch".into());
                }
                if <[u8; 32]>::from(hasher.finalize()) != digest {
                    return Err("SHA-256 verification failed".into());
                }
                file.flush().map_err(|e| e.to_string())?;
                let path = unique_dest_path(&dir, &name);
                if reply.is_closed() {
                    return Err("cancelled".into());
                }
                file.persist_noclobber(&path).map_err(|e| e.to_string())?;
                return Ok(path);
            }
        }
    }
    Err("transfer cancelled".into())
}

/// Incoming file offer waiting for local approval. No payload is written until accepted.
#[derive(Debug, Clone)]
struct PendingOffer {
    created: Instant,
    peer_host_id: String,
    transfer_id: u64,
    file_name: String,
    total_bytes: u64,
    sha256: [u8; 32],
}

struct Outgoing {
    conn_gen: u64,
    summary: FileTransferSummary,
    accept: Option<oneshot::Sender<()>>,
    saved: Option<oneshot::Sender<()>>,
    task: AbortHandle,
}

pub enum TransferReply {
    Accept,
    Reject(String),
    Saved,
}

struct SendJob {
    path: PathBuf,
    limit: u64,
    frames: mpsc::Sender<ControlFrame>,
    updates: mpsc::Sender<FileTransferSummary>,
    summary: FileTransferSummary,
}

impl SendJob {
    async fn queue(&self, frame: ControlFrame) -> Result<(), String> {
        tokio::time::timeout(REPLY_TIMEOUT, self.frames.send(frame))
            .await
            .map_err(|_| "file queue timed out".to_owned())?
            .map_err(|_| "peer disconnected".to_owned())
    }

    async fn stream(
        &mut self,
        accept: oneshot::Receiver<()>,
        saved: oneshot::Receiver<()>,
    ) -> Result<(), String> {
        let path = self.path.clone();
        let limit = self.limit;
        let (snapshot, total_bytes, sha256) =
            tokio::task::spawn_blocking(move || snapshot_file(&path, limit))
                .await
                .map_err(|e| e.to_string())??;
        self.summary.total_bytes = total_bytes;
        let transfer_id = self.summary.transfer_id;
        self.queue(ControlFrame::FileTransferStart {
            transfer_id,
            file_name: self.summary.file_name.clone(),
            total_bytes,
            sha256,
        })
        .await?;
        tokio::time::timeout(REPLY_TIMEOUT, accept)
            .await
            .map_err(|_| "approval timed out")?
            .map_err(|_| "approval cancelled")?;
        self.summary.status = "sending".into();
        let mut file = tokio::fs::File::from_std(snapshot);
        while self.summary.transferred_bytes < total_bytes {
            let offset = self.summary.transferred_bytes;
            let mut data = vec![0; (total_bytes - offset).min(FILE_CHUNK_BYTES as u64) as usize];
            file.read_exact(&mut data)
                .await
                .map_err(|e| e.to_string())?;
            let n = data.len();
            self.queue(ControlFrame::FileTransferChunk {
                transfer_id,
                offset,
                data,
            })
            .await?;
            self.summary.transferred_bytes += n as u64;
            let _ = self.updates.try_send(self.summary.clone());
        }
        self.queue(ControlFrame::FileTransferComplete { transfer_id })
            .await?;
        tokio::time::timeout(REPLY_TIMEOUT, saved)
            .await
            .map_err(|_| "save confirmation timed out")?
            .map_err(|_| "save cancelled")?;
        Ok(())
    }

    async fn run(mut self, accept: oneshot::Receiver<()>, saved: oneshot::Receiver<()>) {
        self.summary.status = match self.stream(accept, saved).await {
            Ok(()) => "completed".into(),
            Err(err) => {
                let _ = self.frames.try_send(ControlFrame::FileTransferAbort {
                    transfer_id: self.summary.transfer_id,
                    reason: err.clone(),
                });
                format!("failed: {err}")
            }
        };
        // A dropped progress update is harmless. A terminal update releases the registry entry.
        let _ = self.updates.send(self.summary).await;
    }
}

/// Manages in-flight incoming encrypted file transfers and recent transfer history for UI status.
pub struct FileTransferManager {
    workers: std::sync::Arc<tokio::sync::Semaphore>,
    dest_dir: PathBuf,
    outgoing: HashMap<u64, Outgoing>,
    incoming: HashMap<(String, u64), ActiveIncoming>,
    pending: HashMap<(String, u64), PendingOffer>,
    recent: VecDeque<FileTransferSummary>,
    next_transfer_id: u64,
}

impl FileTransferManager {
    pub fn new(dest_dir: PathBuf) -> Self {
        Self {
            workers: std::sync::Arc::new(tokio::sync::Semaphore::new(MAX_RECEIVERS)),
            dest_dir,
            outgoing: HashMap::new(),
            incoming: HashMap::new(),
            pending: HashMap::new(),
            recent: VecDeque::with_capacity(MAX_RECENT_TRANSFERS),
            next_transfer_id: 1,
        }
    }

    pub fn set_dest_dir(&mut self, dest_dir: PathBuf) {
        self.dest_dir = dest_dir;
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

    pub fn offer_incoming(
        &mut self,
        peer_host_id: &str,
        transfer_id: u64,
        file_name: &str,
        total_bytes: u64,
        sha256: [u8; 32],
    ) -> std::result::Result<FileTransferSummary, String> {
        let key = (peer_host_id.to_owned(), transfer_id);
        if self.pending.len() + self.incoming.len() >= 32 {
            return Err("too many incoming offers".into());
        }
        if self.incoming.contains_key(&key) || self.pending.contains_key(&key) {
            return Err("duplicate incoming transfer".into());
        }
        if total_bytes > MAX_FILE_TRANSFER_BYTES {
            return Err(format!(
                "file too large ({total_bytes} bytes > {MAX_FILE_TRANSFER_BYTES})"
            ));
        }
        let safe_name = sanitize_file_name(file_name);
        let offer = PendingOffer {
            created: Instant::now(),
            peer_host_id: peer_host_id.to_owned(),
            transfer_id,
            file_name: safe_name.clone(),
            total_bytes,
            sha256,
        };
        self.pending
            .insert((peer_host_id.to_owned(), transfer_id), offer);
        let summary = FileTransferSummary {
            transfer_id,
            peer_host_id: peer_host_id.to_owned(),
            file_name: safe_name,
            direction: "receive".into(),
            transferred_bytes: 0,
            total_bytes,
            status: "awaiting_approval".into(),
            saved_path: None,
        };
        self.record_summary(summary.clone());
        Ok(summary)
    }

    pub fn take_pending_offer(
        &mut self,
        peer_host_id: &str,
        transfer_id: u64,
    ) -> Option<(String, u64, [u8; 32])> {
        self.pending
            .remove(&(peer_host_id.to_owned(), transfer_id))
            .map(|offer| (offer.file_name, offer.total_bytes, offer.sha256))
    }

    pub fn pending_summaries(&self) -> Vec<FileTransferSummary> {
        let mut items: Vec<_> = self
            .pending
            .values()
            .map(|offer| FileTransferSummary {
                transfer_id: offer.transfer_id,
                peer_host_id: offer.peer_host_id.clone(),
                file_name: offer.file_name.clone(),
                direction: "receive".into(),
                transferred_bytes: 0,
                total_bytes: offer.total_bytes,
                status: "awaiting_approval".into(),
                saved_path: None,
            })
            .collect();
        items.sort_by_key(|a| a.transfer_id);
        items
    }

    pub fn reject_pending(&mut self, peer_host_id: &str, transfer_id: u64, reason: &str) -> bool {
        let key = (peer_host_id.to_owned(), transfer_id);
        let Some(offer) = self.pending.remove(&key) else {
            return false;
        };
        self.record_summary(FileTransferSummary {
            transfer_id,
            peer_host_id: offer.peer_host_id,
            file_name: offer.file_name,
            direction: "receive".into(),
            transferred_bytes: 0,
            total_bytes: offer.total_bytes,
            status: format!("aborted: {reason}"),
            saved_path: None,
        });
        true
    }

    pub fn on_start(
        &mut self,
        peer_host_id: &str,
        transfer_id: u64,
        file_name: &str,
        total_bytes: u64,
        sha256: [u8; 32],
    ) -> std::result::Result<(), String> {
        let key = (peer_host_id.to_owned(), transfer_id);
        if self.pending.len() + self.incoming.len() >= 32 {
            return Err("too many incoming offers".into());
        }
        if self.incoming.contains_key(&key) || self.pending.contains_key(&key) {
            return Err("duplicate incoming transfer".into());
        }
        if total_bytes > MAX_FILE_TRANSFER_BYTES {
            return Err(format!(
                "file too large ({total_bytes} bytes > {MAX_FILE_TRANSFER_BYTES})"
            ));
        }
        let permit = self
            .workers
            .clone()
            .try_acquire_owned()
            .map_err(|_| "too many active downloads")?;
        let safe_name = sanitize_file_name(file_name);
        let dir = self.dest_dir.clone();
        let name = safe_name.clone();
        let (chunks, rx) = mpsc::channel(128);
        let (reply, result) = oneshot::channel();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let saved = receive_file(dir, name, total_bytes, sha256, rx, &reply);
            let _ = reply.send(saved);
        });
        self.incoming.insert(
            (peer_host_id.to_owned(), transfer_id),
            ActiveIncoming {
                peer_host_id: peer_host_id.to_owned(),
                file_name: safe_name.clone(),
                total_bytes,
                last_activity: Instant::now(),
                received_bytes: 0,
                chunks,
                result,
                finishing: false,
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
        if active.finishing || data.len() > FILE_CHUNK_BYTES || data.is_empty() {
            return Err("invalid file chunk".into());
        }
        active
            .chunks
            .try_send(DiskJob::Data(data.to_vec()))
            .map_err(|_| "file writer busy or stopped")?;
        active.last_activity = Instant::now();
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

    pub fn on_complete(&mut self, peer: &str, id: u64) -> Result<(), String> {
        let active = self
            .incoming
            .get_mut(&(peer.to_owned(), id))
            .ok_or("unknown transfer")?;
        if active.finishing {
            return Err("already finishing".into());
        }
        active
            .chunks
            .try_send(DiskJob::Finish)
            .map_err(|_| "file writer busy or stopped")?;
        active.finishing = true;
        active.last_activity = Instant::now();
        Ok(())
    }

    pub fn poll_receivers(&mut self, now: Instant) -> Vec<DiskResult> {
        let mut done = Vec::new();
        for ((host, id), active) in &mut self.incoming {
            let result = match active.result.try_recv() {
                Ok(result) => result,
                Err(oneshot::error::TryRecvError::Closed) => Err("file writer stopped".into()),
                Err(_) if now.saturating_duration_since(active.last_activity) >= REPLY_TIMEOUT => {
                    Err("receive timed out".into())
                }
                Err(_) => continue,
            };
            done.push((host.clone(), *id, result));
        }
        for (host, id, result) in &done {
            let transfer_id = *id;
            let Some(active) = self.incoming.remove(&(host.clone(), *id)) else {
                continue;
            };
            self.record_summary(FileTransferSummary {
                transfer_id,
                peer_host_id: active.peer_host_id,
                file_name: active.file_name,
                direction: "receive".into(),
                transferred_bytes: active.received_bytes,
                total_bytes: active.total_bytes,
                status: match result {
                    Ok(_) => "completed".into(),
                    Err(err) => format!("failed: {err}"),
                },
                saved_path: result.as_ref().ok().map(|path| path.display().to_string()),
            });
        }
        let expired: Vec<_> = self
            .pending
            .iter()
            .filter(|(_, o)| now.saturating_duration_since(o.created) >= REPLY_TIMEOUT)
            .map(|(k, _)| k.clone())
            .collect();
        for (host, id) in expired {
            self.reject_pending(&host, id, "approval expired");
            done.push((host, id, Err("approval expired".into())));
        }
        done
    }

    /// Drop both directions before admitting another session for the same host.
    pub fn cancel(&mut self, peer: Option<&str>, reason: &str) -> Vec<(String, ControlFrame)> {
        let mut frames = Vec::new();
        let ids: Vec<_> = self
            .incoming
            .keys()
            .chain(self.pending.keys())
            .filter(|(host, _)| peer.is_none_or(|p| p == host))
            .cloned()
            .collect();
        for (host, transfer_id) in ids {
            self.on_abort(&host, transfer_id, reason);
            frames.push((
                host,
                ControlFrame::FileTransferReject {
                    transfer_id,
                    reason: reason.into(),
                },
            ));
        }
        let outgoing: Vec<_> = self
            .outgoing
            .iter()
            .filter(|(_, send)| peer.is_none_or(|p| p == send.summary.peer_host_id))
            .map(|(&id, send)| (id, send.summary.peer_host_id.clone()))
            .collect();
        for (transfer_id, host) in outgoing {
            self.stop_send(transfer_id, reason);
            frames.push((
                host,
                ControlFrame::FileTransferAbort {
                    transfer_id,
                    reason: reason.into(),
                },
            ));
        }
        frames
    }

    pub fn on_abort(&mut self, peer_host_id: &str, transfer_id: u64, reason: &str) {
        if self.reject_pending(peer_host_id, transfer_id, reason) {
            return;
        }
        let key = (peer_host_id.to_owned(), transfer_id);
        if let Some(active) = self.incoming.remove(&key) {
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

    pub fn start_send(
        &mut self,
        peer: &str,
        conn_gen: u64,
        path: PathBuf,
        limit: u64,
        frames: mpsc::Sender<ControlFrame>,
        updates: mpsc::Sender<FileTransferSummary>,
    ) -> u64 {
        let transfer_id = self.allocate_transfer_id();
        let summary = FileTransferSummary {
            transfer_id,
            peer_host_id: peer.to_owned(),
            file_name: sanitize_file_name(
                path.file_name().and_then(|s| s.to_str()).unwrap_or("file"),
            ),
            direction: "send".into(),
            transferred_bytes: 0,
            total_bytes: fs::metadata(&path).map(|m| m.len()).unwrap_or(0),
            status: "awaiting_approval".into(),
            saved_path: Some(path.display().to_string()),
        };
        self.record_summary(summary.clone());
        let (accept, accept_rx) = oneshot::channel();
        let (saved, saved_rx) = oneshot::channel();
        let job = SendJob {
            path,
            limit: limit.min(MAX_FILE_TRANSFER_BYTES),
            frames,
            updates,
            summary: summary.clone(),
        };
        let task = tokio::spawn(job.run(accept_rx, saved_rx)).abort_handle();
        self.outgoing.insert(
            transfer_id,
            Outgoing {
                conn_gen,
                summary,
                accept: Some(accept),
                saved: Some(saved),
                task,
            },
        );
        transfer_id
    }

    fn stop_send(&mut self, id: u64, reason: &str) {
        if let Some(mut send) = self.outgoing.remove(&id) {
            send.task.abort();
            send.summary.status = format!("aborted: {reason}");
            self.record_summary(send.summary);
        }
    }

    pub fn reply(&mut self, peer: &str, conn_gen: u64, id: u64, reply: TransferReply) {
        let Some(send) = self.outgoing.get_mut(&id) else {
            return;
        };
        if send.conn_gen != conn_gen || send.summary.peer_host_id != peer {
            return;
        }
        match reply {
            TransferReply::Accept => {
                if let Some(ack) = send.accept.take() {
                    let _ = ack.send(());
                }
            }
            TransferReply::Saved => {
                if send.accept.is_none() {
                    if let Some(ack) = send.saved.take() {
                        let _ = ack.send(());
                    }
                }
            }
            TransferReply::Reject(reason) => self.stop_send(id, &reason),
        }
    }

    pub fn send_update(&mut self, summary: FileTransferSummary) {
        let Some(send) = self.outgoing.get_mut(&summary.transfer_id) else {
            return;
        };
        if summary.status == "sending" {
            send.summary = summary.clone();
        } else {
            self.outgoing.remove(&summary.transfer_id);
        }
        self.record_summary(summary);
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

    #[tokio::test]
    async fn file_transfer_manager_verifies_sha256_and_rejects_corruption() {
        let dir = std::env::temp_dir().join(format!("rimless-xfer-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut mgr = FileTransferManager::new(dir.clone());

        let payload = b"Hello Rimless cross-screen encrypted file transfer!\n";
        let digest: [u8; 32] = Sha256::digest(payload).into();

        mgr.on_start("peer-1", 1, "../hello.txt", payload.len() as u64, digest)
            .unwrap();
        mgr.on_chunk("peer-1", 1, 0, &payload[..20]).unwrap();
        mgr.on_chunk("peer-1", 1, 20, &payload[20..]).unwrap();
        async fn wait(mgr: &mut FileTransferManager) -> Result<PathBuf, String> {
            for _ in 0..500 {
                if let Some((_, _, result)) = mgr.poll_receivers(Instant::now()).pop() {
                    return result;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            panic!("file writer timed out")
        }
        mgr.on_complete("peer-1", 1).unwrap();
        let saved = wait(&mut mgr).await.unwrap();
        assert_eq!(saved.file_name().unwrap(), "hello.txt");
        assert_eq!(fs::read(&saved).unwrap(), payload);

        // Tampered payload MUST fail SHA-256 verification and clean up temp file!
        mgr.on_start("peer-1", 2, "bad.bin", 4, [0xFF; 32]).unwrap();
        mgr.on_chunk("peer-1", 2, 0, b"1234").unwrap();
        mgr.on_complete("peer-1", 2).unwrap();
        assert!(wait(&mut mgr).await.is_err());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pending_incoming_offer_does_not_write_until_accepted() {
        let dir = std::env::temp_dir().join(format!("rimless-xfer-pending-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut mgr = FileTransferManager::new(dir.clone());
        let digest = [0x11; 32];
        mgr.offer_incoming("peer-1", 9, "notes.txt", 12, digest)
            .unwrap();
        assert_eq!(mgr.pending_summaries().len(), 1);
        assert!(!dir.join("notes.txt").exists());
        assert!(mgr.take_pending_offer("peer-1", 9).is_some());
        assert!(mgr.pending_summaries().is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cancel_clears_pending_offers_for_revoked_peer() {
        let dir = std::env::temp_dir().join(format!("rimless-xfer-revoke-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut mgr = FileTransferManager::new(dir.clone());
        mgr.offer_incoming("peer-1", 9, "notes.txt", 12, [0x11; 32])
            .unwrap();
        mgr.offer_incoming("peer-2", 10, "other.txt", 8, [0x22; 32])
            .unwrap();
        let frames = mgr.cancel(Some("peer-1"), "revoked");
        assert_eq!(mgr.pending_summaries().len(), 1);
        assert_eq!(mgr.pending_summaries()[0].peer_host_id, "peer-2");
        assert!(matches!(
            frames.as_slice(),
            [(host, ControlFrame::FileTransferReject { transfer_id: 9, .. })] if host == "peer-1"
        ));
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn outgoing_snapshot_ignores_source_replacement_during_approval() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("note.txt");
        fs::write(&path, b"first").unwrap();
        let mut mgr = FileTransferManager::new(dir.path().join("recv"));
        let (frames_tx, mut frames_rx) = mpsc::channel(8);
        let (updates_tx, mut updates_rx) = mpsc::channel(8);
        let transfer_id = mgr.start_send(
            "peer-a",
            7,
            path.clone(),
            MAX_FILE_TRANSFER_BYTES,
            frames_tx,
            updates_tx,
        );

        let start = frames_rx.recv().await.expect("offer");
        let ControlFrame::FileTransferStart {
            sha256,
            total_bytes,
            ..
        } = start
        else {
            panic!("expected FileTransferStart, got {start:?}");
        };
        assert_eq!(total_bytes, 5);
        assert_eq!(sha256, <[u8; 32]>::from(Sha256::digest(b"first")));

        fs::write(&path, b"other").unwrap();
        mgr.reply("peer-b", 7, transfer_id, TransferReply::Accept);
        mgr.reply("peer-a", 8, transfer_id, TransferReply::Accept);
        assert!(frames_rx.try_recv().is_err());

        mgr.reply("peer-a", 7, transfer_id, TransferReply::Accept);
        let mut payload = Vec::new();
        loop {
            match frames_rx.recv().await.expect("chunk or complete") {
                ControlFrame::FileTransferChunk { data, .. } => payload.extend(data),
                ControlFrame::FileTransferComplete { .. } => break,
                other => panic!("unexpected frame {other:?}"),
            }
        }
        assert_eq!(payload, b"first");

        mgr.reply("peer-a", 7, transfer_id, TransferReply::Saved);
        let mut completed = false;
        while let Some(summary) = updates_rx.recv().await {
            mgr.send_update(summary.clone());
            if summary.status == "completed" {
                completed = true;
                break;
            }
        }
        assert!(completed);
    }
}

#[tokio::test]
async fn expired_receives_release_pending_and_active_slots() {
    let dir = tempfile::tempdir().unwrap();
    let mut m = FileTransferManager::new(dir.path().to_owned());
    m.offer_incoming("a", 1, "x", 3, [0; 32]).unwrap();
    m.on_start("b", 1, "y", 3, [0; 32]).unwrap();
    m.on_chunk("b", 1, 0, b"a").unwrap();
    let done = m.poll_receivers(Instant::now() + REPLY_TIMEOUT);
    assert_eq!(done.len(), 2);
    assert!(done.iter().all(|d| d.2.is_err()));
    assert!(m.incoming.is_empty() && m.pending.is_empty());
    assert!(m.on_complete("b", 1).is_err());
}

#[tokio::test]
async fn cancelled_writer_cannot_deliver_a_result_to_reused_id() {
    let dir = tempfile::tempdir().unwrap();
    let mut m = FileTransferManager::new(dir.path().to_owned());
    m.on_start("a", 7, "old.txt", 1, [0; 32]).unwrap();
    m.on_chunk("a", 7, 0, b"a").unwrap();
    m.cancel(Some("a"), "replaced");
    m.on_start("a", 7, "new.txt", 1, Sha256::digest(b"b").into())
        .unwrap();
    m.on_chunk("a", 7, 0, b"b").unwrap();
    m.on_complete("a", 7).unwrap();
    let _all = tokio::time::timeout(
        Duration::from_secs(3),
        m.workers.clone().acquire_many_owned(MAX_RECEIVERS as u32),
    )
    .await
    .unwrap()
    .unwrap();
    let done = m.poll_receivers(Instant::now());
    assert_eq!(done.len(), 1);
    assert_eq!(fs::read(done[0].2.as_ref().unwrap()).unwrap(), b"b");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}
