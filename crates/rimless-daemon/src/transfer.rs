use std::collections::{HashMap, VecDeque};
use std::fs::{self, File};
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex as StdMutex};
use std::time::{Duration, Instant};

use tempfile::NamedTempFile;
use tokio::io::AsyncReadExt;
use tokio::sync::{mpsc, oneshot, OwnedSemaphorePermit};
use tokio::task::AbortHandle;

use rimless_proto::ControlFrame;
use sha2::{Digest, Sha256};

use crate::ipc::FileTransferSummary;

/// Maximum single file size accepted over the encrypted control channel (256 MiB).
pub const MAX_FILE_TRANSFER_BYTES: u64 = 256 * 1024 * 1024;
/// Chunk size per TCP control frame (64 KiB) so control/heartbeat frames stay snappy.
pub const FILE_CHUNK_BYTES: usize = 64 * 1024;
/// Per-peer in-flight chunk window before TCP reader applies backpressure (128 * 64 KiB = 8 MiB).
pub const FILE_READ_WINDOW_CHUNKS: usize = 128;
/// Hard per-transfer memory ceiling for queued incoming chunks (32 MiB) when not paced by TCP permits.
const MAX_INCOMING_QUEUED_BYTES: usize = 32 * 1024 * 1024;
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

struct QueuedChunk {
    data: Vec<u8>,
    _permit: Option<OwnedSemaphorePermit>,
}

struct ReceiveQueue {
    chunks: VecDeque<QueuedChunk>,
    queued_bytes: usize,
    finished: bool,
    cancelled: bool,
    writer_alive: bool,
    last_progress: Instant,
}

#[derive(Clone)]
struct ReceiveQueueHandle {
    inner: Arc<(StdMutex<ReceiveQueue>, Condvar)>,
}

impl ReceiveQueueHandle {
    fn new() -> Self {
        Self {
            inner: Arc::new((
                StdMutex::new(ReceiveQueue {
                    chunks: VecDeque::new(),
                    queued_bytes: 0,
                    finished: false,
                    cancelled: false,
                    writer_alive: true,
                    last_progress: Instant::now(),
                }),
                Condvar::new(),
            )),
        }
    }

    fn push_chunk(
        &self,
        data: Vec<u8>,
        permit: Option<OwnedSemaphorePermit>,
    ) -> Result<(), &'static str> {
        let (lock, cvar) = &*self.inner;
        let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
        if !q.writer_alive || q.cancelled {
            return Err("file writer stopped");
        }
        if q.queued_bytes.saturating_add(data.len()) > MAX_INCOMING_QUEUED_BYTES {
            return Err("file writer busy or stopped");
        }
        q.queued_bytes = q.queued_bytes.saturating_add(data.len());
        q.chunks.push_back(QueuedChunk {
            data,
            _permit: permit,
        });
        cvar.notify_one();
        Ok(())
    }

    fn finish(&self) -> Result<(), &'static str> {
        let (lock, cvar) = &*self.inner;
        let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
        if !q.writer_alive || q.cancelled {
            return Err("file writer stopped");
        }
        q.finished = true;
        cvar.notify_one();
        Ok(())
    }

    fn cancel(&self) {
        let (lock, cvar) = &*self.inner;
        let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
        q.cancelled = true;
        q.chunks.clear();
        q.queued_bytes = 0;
        cvar.notify_all();
    }

    fn is_cancelled(&self) -> bool {
        let (lock, _) = &*self.inner;
        lock.lock().unwrap_or_else(|e| e.into_inner()).cancelled
    }

    fn last_progress(&self) -> Instant {
        let (lock, _) = &*self.inner;
        lock.lock().unwrap_or_else(|e| e.into_inner()).last_progress
    }
}

struct WriterAliveGuard(ReceiveQueueHandle);

impl Drop for WriterAliveGuard {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.0.inner;
        let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
        q.writer_alive = false;
        q.chunks.clear();
        q.queued_bytes = 0;
        cvar.notify_all();
    }
}

#[cfg(test)]
#[derive(Clone)]
struct TestWriterGate {
    inner: Arc<(StdMutex<bool>, Condvar)>,
}

#[cfg(test)]
impl TestWriterGate {
    fn paused() -> Self {
        Self {
            inner: Arc::new((StdMutex::new(false), Condvar::new())),
        }
    }

    fn wait(&self) {
        let (lock, cvar) = &*self.inner;
        let mut released = lock.lock().unwrap_or_else(|e| e.into_inner());
        while !*released {
            released = cvar.wait(released).unwrap_or_else(|e| e.into_inner());
        }
    }

    fn release(&self) {
        let (lock, cvar) = &*self.inner;
        let mut released = lock.lock().unwrap_or_else(|e| e.into_inner());
        *released = true;
        cvar.notify_all();
    }
}

struct ActiveIncoming {
    peer_host_id: String,
    file_name: String,
    total_bytes: u64,
    received_bytes: u64,
    last_activity: Instant,
    queue: ReceiveQueueHandle,
    result: oneshot::Receiver<Result<PathBuf, String>>,
    finishing: bool,
}

impl Drop for ActiveIncoming {
    fn drop(&mut self) {
        self.queue.cancel();
    }
}

const MAX_RECEIVERS: usize = 8;
type DiskResult = (String, u64, Result<PathBuf, String>);

// Each file has a private queue and completion channel. Dropping the receiver
// invalidates a cancelled session even if a transfer ID is reused, while
// `finish()` is tracked separately from chunk storage so slow disks never reject
// completion just because chunk backlog is still draining.
fn receive_file(
    dir: PathBuf,
    name: String,
    total: u64,
    digest: [u8; 32],
    queue: ReceiveQueueHandle,
    reply: &oneshot::Sender<Result<PathBuf, String>>,
    #[cfg(test)] test_gate: Option<TestWriterGate>,
) -> Result<PathBuf, String> {
    #[cfg(test)]
    if let Some(gate) = test_gate {
        gate.wait();
    }
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let mut file = NamedTempFile::new_in(&dir).map_err(|e| e.to_string())?;
    let mut hasher = Sha256::new();
    let mut written = 0u64;
    loop {
        let (next, draining_backlog) = {
            let (lock, cvar) = &*queue.inner;
            let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if q.cancelled || reply.is_closed() {
                    q.chunks.clear();
                    q.queued_bytes = 0;
                    return Err("cancelled".into());
                }
                if let Some(chunk) = q.chunks.pop_front() {
                    q.queued_bytes = q.queued_bytes.saturating_sub(chunk.data.len());
                    let backlog = q.finished || !q.chunks.is_empty();
                    break (Some(chunk), backlog);
                }
                if q.finished {
                    break (None, false);
                }
                q = cvar.wait(q).unwrap_or_else(|e| e.into_inner());
            }
        };
        match next {
            Some(chunk) => {
                file.write_all(&chunk.data).map_err(|e| e.to_string())?;
                hasher.update(&chunk.data);
                written += chunk.data.len() as u64;
                drop(chunk);
                if draining_backlog {
                    let (lock, _) = &*queue.inner;
                    lock.lock().unwrap_or_else(|e| e.into_inner()).last_progress = Instant::now();
                }
            }
            None => {
                if written != total {
                    return Err("received file size mismatch".into());
                }
                if <[u8; 32]>::from(hasher.finalize()) != digest {
                    return Err("SHA-256 verification failed".into());
                }
                file.flush().map_err(|e| e.to_string())?;
                let path = unique_dest_path(&dir, &name);
                if reply.is_closed() || queue.is_cancelled() {
                    return Err("cancelled".into());
                }
                file.persist_noclobber(&path).map_err(|e| e.to_string())?;
                return Ok(path);
            }
        }
    }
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
    completion_notify: std::sync::Arc<tokio::sync::Notify>,
    dest_dir: PathBuf,
    outgoing: HashMap<u64, Outgoing>,
    incoming: HashMap<(String, u64), ActiveIncoming>,
    pending: HashMap<(String, u64), PendingOffer>,
    recent: VecDeque<FileTransferSummary>,
    next_transfer_id: u64,
    #[cfg(test)]
    test_writer_gate: Option<TestWriterGate>,
}

impl FileTransferManager {
    pub fn new(dest_dir: PathBuf) -> Self {
        Self {
            workers: std::sync::Arc::new(tokio::sync::Semaphore::new(MAX_RECEIVERS)),
            completion_notify: std::sync::Arc::new(tokio::sync::Notify::new()),
            dest_dir,
            outgoing: HashMap::new(),
            incoming: HashMap::new(),
            pending: HashMap::new(),
            recent: VecDeque::with_capacity(MAX_RECENT_TRANSFERS),
            next_transfer_id: 1,
            #[cfg(test)]
            test_writer_gate: None,
        }
    }

    /// Notifier triggered immediately whenever a background disk receiver finishes writing.
    pub fn completion_notifier(&self) -> std::sync::Arc<tokio::sync::Notify> {
        std::sync::Arc::clone(&self.completion_notify)
    }

    fn validate_incoming_slot(
        &self,
        peer_host_id: &str,
        transfer_id: u64,
        total_bytes: u64,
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
        Ok(())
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
        self.validate_incoming_slot(peer_host_id, transfer_id, total_bytes)?;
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
        self.validate_incoming_slot(peer_host_id, transfer_id, total_bytes)?;
        let permit = self
            .workers
            .clone()
            .try_acquire_owned()
            .map_err(|_| "too many active downloads")?;
        let safe_name = sanitize_file_name(file_name);
        let dir = self.dest_dir.clone();
        let name = safe_name.clone();
        let queue = ReceiveQueueHandle::new();
        let queue_worker = queue.clone();
        let notify = std::sync::Arc::clone(&self.completion_notify);
        let (reply, result) = oneshot::channel();
        #[cfg(test)]
        let test_gate = self.test_writer_gate.clone();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let _alive = WriterAliveGuard(queue_worker.clone());
            let saved = receive_file(
                dir,
                name,
                total_bytes,
                sha256,
                queue_worker,
                &reply,
                #[cfg(test)]
                test_gate,
            );
            if let Err(Ok(path)) = reply.send(saved) {
                let _ = fs::remove_file(&path);
            }
            notify.notify_one();
        });
        self.incoming.insert(
            (peer_host_id.to_owned(), transfer_id),
            ActiveIncoming {
                peer_host_id: peer_host_id.to_owned(),
                file_name: safe_name.clone(),
                total_bytes,
                last_activity: Instant::now(),
                received_bytes: 0,
                queue,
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

    #[cfg(test)]
    pub fn on_chunk(
        &mut self,
        peer_host_id: &str,
        transfer_id: u64,
        offset: u64,
        data: &[u8],
    ) -> std::result::Result<(), String> {
        self.on_chunk_with_permit(peer_host_id, transfer_id, offset, data.to_vec(), None)
    }

    pub fn on_chunk_with_permit(
        &mut self,
        peer_host_id: &str,
        transfer_id: u64,
        offset: u64,
        data: Vec<u8>,
        permit: Option<OwnedSemaphorePermit>,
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
            .queue
            .push_chunk(data, permit)
            .map_err(str::to_owned)?;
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
        active.queue.finish().map_err(str::to_owned)?;
        active.finishing = true;
        active.last_activity = Instant::now();
        Ok(())
    }

    fn record_incoming_result(
        &mut self,
        active: &ActiveIncoming,
        transfer_id: u64,
        result: &Result<PathBuf, String>,
    ) {
        self.record_summary(FileTransferSummary {
            transfer_id,
            peer_host_id: active.peer_host_id.clone(),
            file_name: active.file_name.clone(),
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

    pub fn poll_receivers(&mut self, now: Instant) -> Vec<DiskResult> {
        let mut done = Vec::new();
        for ((host, id), active) in &mut self.incoming {
            let last_active = active.last_activity.max(active.queue.last_progress());
            let result = match active.result.try_recv() {
                Ok(result) => result,
                Err(oneshot::error::TryRecvError::Closed) => Err("file writer stopped".into()),
                Err(_) if now.saturating_duration_since(last_active) >= REPLY_TIMEOUT => {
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
            self.record_incoming_result(&active, transfer_id, result);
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
    /// Any receive or send that already completed before the cancel is preserved
    /// as `completed` rather than overwritten with `aborted`.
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
            let frame = match self.on_abort(&host, transfer_id, reason) {
                Some(Ok(_)) => ControlFrame::FileTransferSaved { transfer_id },
                Some(Err(err)) => ControlFrame::FileTransferReject {
                    transfer_id,
                    reason: err,
                },
                None => ControlFrame::FileTransferReject {
                    transfer_id,
                    reason: reason.into(),
                },
            };
            frames.push((host, frame));
        }
        let outgoing: Vec<_> = self
            .outgoing
            .iter()
            .filter(|(_, send)| peer.is_none_or(|p| p == send.summary.peer_host_id))
            .map(|(&id, send)| (id, send.summary.peer_host_id.clone()))
            .collect();
        for (transfer_id, host) in outgoing {
            if self.stop_send(transfer_id, reason) {
                frames.push((
                    host,
                    ControlFrame::FileTransferAbort {
                        transfer_id,
                        reason: reason.into(),
                    },
                ));
            }
        }
        frames
    }

    pub fn on_abort(
        &mut self,
        peer_host_id: &str,
        transfer_id: u64,
        reason: &str,
    ) -> Option<Result<PathBuf, String>> {
        if self.reject_pending(peer_host_id, transfer_id, reason) {
            return None;
        }
        let key = (peer_host_id.to_owned(), transfer_id);
        if let Some(mut active) = self.incoming.remove(&key) {
            if let Ok(result) = active.result.try_recv() {
                self.record_incoming_result(&active, transfer_id, &result);
                return Some(result);
            }
            active.queue.cancel();
            self.record_summary(FileTransferSummary {
                transfer_id,
                peer_host_id: active.peer_host_id.clone(),
                file_name: active.file_name.clone(),
                direction: "receive".into(),
                transferred_bytes: active.received_bytes,
                total_bytes: active.total_bytes,
                status: format!("aborted: {reason}"),
                saved_path: None,
            });
        }
        None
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

    fn stop_send(&mut self, id: u64, reason: &str) -> bool {
        let Some(mut send) = self.outgoing.remove(&id) else {
            return false;
        };
        send.task.abort();
        // If FileTransferSaved was already delivered before disconnect/cancel,
        // keep the transfer marked completed instead of overwriting with aborted.
        if send.accept.is_none() && send.saved.is_none() {
            send.summary.transferred_bytes = send.summary.total_bytes;
            send.summary.status = "completed".into();
            self.record_summary(send.summary);
            return false;
        }
        send.summary.status = format!("aborted: {reason}");
        self.record_summary(send.summary);
        true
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
            TransferReply::Reject(reason) => {
                let _ = self.stop_send(id, &reason);
            }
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

#[tokio::test]
async fn slow_writer_accepts_over_8mib_backlog_and_complete_without_failing() {
    let dir = tempfile::tempdir().unwrap();
    let gate = TestWriterGate::paused();
    let mut mgr = FileTransferManager::new(dir.path().to_owned());
    mgr.test_writer_gate = Some(gate.clone());

    // 160 * 64 KiB = 10 MiB (> old 8 MiB channel limit) queued before writer writes 1 byte.
    let chunk_count = FILE_READ_WINDOW_CHUNKS + 32;
    let total_bytes = (chunk_count * FILE_CHUNK_BYTES) as u64;
    let mut hasher = Sha256::new();
    let mut chunks = Vec::with_capacity(chunk_count);
    for idx in 0..chunk_count {
        let block = vec![(idx % 251) as u8; FILE_CHUNK_BYTES];
        hasher.update(&block);
        chunks.push(block);
    }
    let digest: [u8; 32] = hasher.finalize().into();

    mgr.on_start("peer-slow", 1, "big.bin", total_bytes, digest)
        .unwrap();
    for (idx, block) in chunks.iter().enumerate() {
        mgr.on_chunk("peer-slow", 1, (idx * FILE_CHUNK_BYTES) as u64, block)
            .unwrap();
    }
    // Completion must never fail just because chunks are still queued for a slow disk.
    mgr.on_complete("peer-slow", 1).unwrap();

    gate.release();
    let _all = tokio::time::timeout(
        Duration::from_secs(10),
        mgr.workers.clone().acquire_many_owned(MAX_RECEIVERS as u32),
    )
    .await
    .unwrap()
    .unwrap();
    let done = mgr.poll_receivers(Instant::now());
    assert_eq!(done.len(), 1);
    let saved = done[0].2.as_ref().expect("file should save cleanly");
    assert_eq!(fs::metadata(saved).unwrap().len(), total_bytes);
    let actual_digest: [u8; 32] = Sha256::digest(fs::read(saved).unwrap()).into();
    assert_eq!(actual_digest, digest);
}

#[tokio::test]
async fn chunk_permits_release_after_write_and_on_cancel() {
    let dir = tempfile::tempdir().unwrap();
    let gate = TestWriterGate::paused();
    let mut mgr = FileTransferManager::new(dir.path().to_owned());
    mgr.test_writer_gate = Some(gate.clone());
    let permits = Arc::new(tokio::sync::Semaphore::new(2));

    mgr.on_start("peer-p", 1, "cancel.bin", 12, [0; 32])
        .unwrap();
    let p1 = permits.clone().try_acquire_owned().unwrap();
    let p2 = permits.clone().try_acquire_owned().unwrap();
    assert_eq!(permits.available_permits(), 0);
    mgr.on_chunk_with_permit("peer-p", 1, 0, b"123456".to_vec(), Some(p1))
        .unwrap();
    mgr.on_chunk_with_permit("peer-p", 1, 6, b"789012".to_vec(), Some(p2))
        .unwrap();
    assert_eq!(permits.available_permits(), 0);

    // Cancelling while writer is still blocked must immediately release backpressure permits.
    let _ = mgr.cancel(Some("peer-p"), "cancelled");
    assert_eq!(permits.available_permits(), 2);
    gate.release();
}

#[tokio::test]
async fn disconnect_cancel_preserves_completed_file_saved_before_poll() {
    let dir = tempfile::tempdir().unwrap();
    let mut mgr = FileTransferManager::new(dir.path().to_owned());
    let payload = b"already persisted before disconnect";
    let digest: [u8; 32] = Sha256::digest(payload).into();

    mgr.on_start("peer-a", 42, "saved.txt", payload.len() as u64, digest)
        .unwrap();
    mgr.on_chunk("peer-a", 42, 0, payload).unwrap();
    mgr.on_complete("peer-a", 42).unwrap();

    // Wait for background writer to finish saving WITHOUT calling poll_receivers.
    let _all = tokio::time::timeout(
        Duration::from_secs(3),
        mgr.workers.clone().acquire_many_owned(MAX_RECEIVERS as u32),
    )
    .await
    .unwrap()
    .unwrap();

    let frames = mgr.cancel(Some("peer-a"), "disconnected");
    assert!(matches!(
        frames.as_slice(),
        [(host, ControlFrame::FileTransferSaved { transfer_id: 42 })] if host == "peer-a"
    ));
    let recent = mgr.recent_summaries();
    assert_eq!(recent.len(), 1);
    assert_eq!(recent[0].status, "completed");
    let saved_path = PathBuf::from(recent[0].saved_path.as_deref().unwrap());
    assert_eq!(fs::read(&saved_path).unwrap(), payload);
}

#[tokio::test]
async fn disconnect_cancel_preserves_outgoing_saved_before_status_update() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("out.txt");
    fs::write(&path, b"hello").unwrap();
    let mut mgr = FileTransferManager::new(dir.path().join("recv"));
    let (frames_tx, mut frames_rx) = mpsc::channel(8);
    let (updates_tx, _updates_rx) = mpsc::channel(8);

    let id = mgr.start_send(
        "peer-a",
        9,
        path,
        MAX_FILE_TRANSFER_BYTES,
        frames_tx,
        updates_tx,
    );
    let _ = frames_rx.recv().await.unwrap();
    mgr.reply("peer-a", 9, id, TransferReply::Accept);
    loop {
        if matches!(
            frames_rx.recv().await.unwrap(),
            ControlFrame::FileTransferComplete { .. }
        ) {
            break;
        }
    }
    // Receiver confirmed FileTransferSaved, then disconnected before SendJob's final update was polled.
    mgr.reply("peer-a", 9, id, TransferReply::Saved);
    let frames = mgr.cancel(Some("peer-a"), "disconnected");
    assert!(frames.is_empty());
    let summary = mgr
        .recent_summaries()
        .into_iter()
        .find(|s| s.transfer_id == id && s.direction == "send")
        .unwrap();
    assert_eq!(summary.status, "completed");
}
