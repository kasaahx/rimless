use rimless_proto::ControlFrame;
use sha2::{Digest, Sha256};

/// Default maximum plain-text clipboard payload synchronized over TCP (1 MiB).
pub const DEFAULT_MAX_CLIPBOARD_BYTES: usize = 1024 * 1024;

/// Echo-suppressing plain-text clipboard synchronization state machine.
///
/// Tracks the SHA-256 digest of the most recently synchronized text so that writing a
/// remote clipboard update into the local OS clipboard does not trigger a feedback loop
/// back to the peer.
#[derive(Debug, Clone)]
pub struct ClipboardSync {
    max_bytes: usize,
    last_digest: Option<[u8; 32]>,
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
            max_bytes,
            last_digest: None,
            sent_count: 0,
            received_count: 0,
            suppressed_count: 0,
        }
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

    /// Seeds the initial local clipboard value without emitting a sync frame so connecting
    /// to a peer does not unexpectedly clobber the remote clipboard on startup.
    pub fn seed_initial(&mut self, text: &str) {
        if !text.is_empty() && text.len() <= self.max_bytes {
            self.last_digest = Some(digest_text(text));
        }
    }

    /// Processes a newly observed local OS clipboard value.
    ///
    /// Returns `Some(ControlFrame::ClipboardText)` only when `text` is non-empty,
    /// within `max_bytes`, and differs from the last synced value.
    pub fn on_local_change(&mut self, text: &str) -> Option<ControlFrame> {
        if text.is_empty() || text.len() > self.max_bytes {
            self.suppressed_count += 1;
            return None;
        }
        let digest = digest_text(text);
        if self.last_digest == Some(digest) {
            self.suppressed_count += 1;
            return None;
        }
        self.last_digest = Some(digest);
        self.sent_count += 1;
        Some(ControlFrame::ClipboardText(text.to_owned()))
    }

    /// Processes a `ControlFrame::ClipboardText` received from a remote peer.
    ///
    /// Returns `Some(String)` when the local OS clipboard should be updated. Subsequent
    /// observations of the same text via [`Self::on_local_change`] are suppressed.
    pub fn on_remote_text(&mut self, text: &str) -> Option<String> {
        if text.is_empty() || text.len() > self.max_bytes {
            self.suppressed_count += 1;
            return None;
        }
        let digest = digest_text(text);
        if self.last_digest == Some(digest) {
            self.suppressed_count += 1;
            return None;
        }
        self.last_digest = Some(digest);
        self.received_count += 1;
        Some(text.to_owned())
    }
}

fn digest_text(text: &str) -> [u8; 32] {
    Sha256::digest(text.as_bytes()).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suppresses_echo_loops_and_enforces_size_limit() {
        let mut host_a = ClipboardSync::new(64);
        let mut host_b = ClipboardSync::new(64);

        host_a.seed_initial("startup");
        assert!(host_a.on_local_change("startup").is_none());

        // Host A copies new text -> sends frame
        let frame = host_a.on_local_change("hello from mac").unwrap();
        assert_eq!(frame, ControlFrame::ClipboardText("hello from mac".into()));

        // Host B receives it -> applies to local clipboard
        let ControlFrame::ClipboardText(text) = frame else {
            unreachable!()
        };
        let applied = host_b.on_remote_text(&text).unwrap();
        assert_eq!(applied, "hello from mac");

        // Host B's local watcher sees "hello from mac" -> MUST NOT echo back to A
        assert!(host_b.on_local_change(&applied).is_none());

        // Oversized text is rejected cleanly
        let huge = "x".repeat(65);
        assert!(host_a.on_local_change(&huge).is_none());
        assert!(host_b.on_remote_text(&huge).is_none());
    }
}
