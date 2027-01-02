use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::event::InputEvent;

pub const PROTOCOL_MAGIC: [u8; 4] = *b"RMLS";
pub const PROTOCOL_VERSION: u16 = 6;

#[derive(Debug, Error)]
pub enum ProtoError {
    #[error("invalid protocol magic")]
    InvalidMagic,
    #[error("unsupported protocol version: {0}")]
    UnsupportedVersion(u16),
    #[error("serialization failed: {0}")]
    Codec(#[from] bincode::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum OsKind {
    MacOS,
    Windows,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Edge {
    Left,
    Right,
    Top,
    Bottom,
}

impl Edge {
    pub fn opposite(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
            Self::Top => Self::Bottom,
            Self::Bottom => Self::Top,
        }
    }
}

/// Logical desktop coordinates reported by the OS.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogicalRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// Real physical monitor dimensions in millimeters (from EDID / OS display API).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PhysicalSizeMm {
    pub width_mm: f32,
    pub height_mm: f32,
}

/// Complete physical and logical description of a single monitor on a host.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DisplayDescriptor {
    pub display_id: String,
    pub name: String,
    pub primary: bool,
    pub logical_rect: LogicalRect,
    pub dpi_scale: f32,
    pub physical_mm: PhysicalSizeMm,
}

/// Synchronized millimeter canvas position for a display on a specific host,
/// exchanged in [`ControlFrame::TopologySync`] so rearranging monitors on any
/// machine immediately updates every connected peer's virtual display wall.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SyncedDisplayOrigin {
    pub host_id: String,
    pub display_id: String,
    pub origin_x_mm: f32,
    pub origin_y_mm: f32,
}

/// Scope requested by [`ControlFrame::ContextPullRequest`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ContextScope {
    /// Foreground application identifier, window title, and bounds only (no pixels, no Screen Recording permission).
    MetadataOnly,
    /// Single-frame PNG of the remote host's current foreground window (falls back to display if unavailable).
    ActiveWindow,
    /// Single-frame PNG of a specific display (`display_id: None` selects the primary or cursor display).
    Display {
        #[serde(default)]
        display_id: Option<String>,
    },
}

/// Coalesced batch of input events transmitted over UDP.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InputDatagram {
    pub seq: u64,
    pub events: Vec<InputEvent>,
}

impl InputDatagram {
    pub fn encode(&self) -> Result<Vec<u8>, ProtoError> {
        Ok(bincode::serialize(self)?)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ProtoError> {
        Ok(bincode::deserialize(bytes)?)
    }
}

/// Reliable control and bulk frames transmitted over TCP.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ControlFrame {
    Hello {
        version: u16,
        host_id: String,
        host_name: String,
        os: OsKind,
        displays: Vec<DisplayDescriptor>,
        /// Optional one-time pairing-code proof bound to the Noise_XX handshake hash.
        /// Trusted peers are authenticated directly via their pinned X25519 static key.
        #[serde(default)]
        pair_proof: Option<[u8; 32]>,
    },
    /// Sent by a responder before closing when an untrusted peer's `pair_proof` does not
    /// match the responder's current pairing code, prompting the initiator UI to ask for it.
    PairingCodeRequired,
    /// Negotiates the UDP input channel endpoint after authenticated TCP `Hello`.
    UdpEndpoint {
        port: u16,
        session_id: u32,
    },
    Enter {
        epoch: u64,
        target_display_id: String,
        x: i32,
        y: i32,
    },
    Leave {
        epoch: u64,
        source_display_id: String,
        edge: Edge,
        offset_mm: f32,
    },
    /// Multi-host relay handoff (A -> B -> C): informs the current sender (A) that the
    /// cursor crossed off B's edge directly into a third host (C) at `(x, y)`.
    Handoff {
        epoch: u64,
        target_host_id: String,
        target_display_id: String,
        x: i32,
        y: i32,
    },
    ForegroundAppChanged {
        app_id: String,
    },
    ReleaseAllKeys,
    ClipboardText(String),
    /// Chunked binary clipboard image transfer (e.g. `image/png`) sent over TCP so large
    /// screenshots never block UDP input or exceed single-frame memory limits.
    ClipboardImageChunk {
        transfer_id: u32,
        chunk_index: u32,
        total_chunks: u32,
        mime: String,
        data: Vec<u8>,
    },
    /// Serialized macOS `CGEventCreateData` payload for native `NSEventTypeGesture (29)`
    /// passthrough (3-finger Spaces / Mission Control / App Exposé / pinch-to-zoom).
    MacOsRawGesture(Vec<u8>),
    Ping(u64),
    Pong(u64),
    /// Ordered key/button transitions and fallback input when UDP is unavailable.
    InputBatch(InputDatagram),
    /// Synchronizes the millimeter canvas arrangement across peers so dragging a monitor
    /// in the UI on one machine updates the entire mesh immediately.
    TopologySync {
        origins: Vec<SyncedDisplayOrigin>,
    },
    /// Notifies connected peers that the sender's display layout changed (monitor
    /// plugged/unplugged, resolution or DPI scale changed).
    DisplaysChanged {
        displays: Vec<DisplayDescriptor>,
    },
    /// Synchronizes rich-text HTML clipboard content (`public.html` on macOS, `HTML Format`
    /// `CF_HTML` on Windows) alongside an optional plain-text fallback.
    ClipboardHtml {
        html: String,
        plain_text: Option<String>,
    },
    /// Synchronizes hardware lock-key indicator state (Caps Lock / Num Lock / Scroll Lock)
    /// when control transitions across hosts.
    LockKeyState {
        caps_lock: bool,
        num_lock: bool,
        scroll_lock: bool,
    },
    /// Synchronizes screen lock / sleep state across connected hosts when enabled.
    ScreenLock {
        locked: bool,
    },
    /// Announces the start of a chunked encrypted file transfer over the TCP control channel.
    FileTransferStart {
        transfer_id: u64,
        file_name: String,
        total_bytes: u64,
        sha256: [u8; 32],
    },
    /// Carries a single chunk of an in-flight encrypted file transfer.
    FileTransferChunk {
        transfer_id: u64,
        offset: u64,
        data: Vec<u8>,
    },
    /// Signals successful completion of a file transfer (receiver verifies SHA-256 and stages
    /// the saved file in `~/Downloads/Rimless` + OS clipboard file URL).
    FileTransferComplete {
        transfer_id: u64,
    },
    /// Sender cancels its own offer or in-flight transmission.
    FileTransferAbort {
        transfer_id: u64,
        reason: String,
    },
    /// Receiver accepted a pending incoming file; the sender may start streaming chunks.
    FileTransferAccept {
        transfer_id: u64,
    },
    /// Receiver declined the offer or failed to persist the file.
    FileTransferReject {
        transfer_id: u64,
        reason: String,
    },
    /// Receiver has verified the digest and published the destination file.
    FileTransferSaved {
        transfer_id: u64,
    },
    /// Broadcasts an updated display name when the user renames their local computer.
    HostNameChanged {
        host_name: String,
    },
    /// Notifies a peer that the sender paused or resumed sharing with it.
    PeerPaused {
        paused: bool,
    },
    /// Notifies a peer that the sender revoked trust so it stops background redialing.
    PeerRevoked,
    /// Sent by a responder right after approving a pending pairing request so the initiator
    /// exits its "awaiting approval" state and activates KVM/topology immediately.
    PairingApproved,
    /// Requests an on-demand context snapshot (foreground metadata or single-frame PNG) from
    /// a connected peer over encrypted TCP. Peers deny by default unless explicitly authorized.
    ContextPullRequest {
        request_id: u64,
        scope: ContextScope,
        /// Optional maximum output width in pixels (e.g. `1920`) to bound latency and bandwidth.
        max_width: Option<u32>,
    },
    /// Announces an accepted context pull response followed by `total_chunks` [`Self::ContextPullChunk`]
    /// frames carrying the PNG payload (`total_chunks == 0` for `MetadataOnly`).
    ContextPullMeta {
        request_id: u64,
        app_id: Option<String>,
        window_title: Option<String>,
        display_id: Option<String>,
        logical_rect: Option<LogicalRect>,
        dpi_scale: f32,
        mime: String,
        total_bytes: u64,
        total_chunks: u32,
        sha256: [u8; 32],
    },
    /// Carries one chunk of an accepted context pull PNG payload (<= 48 KiB per chunk).
    ContextPullChunk {
        request_id: u64,
        chunk_index: u32,
        data: Vec<u8>,
    },
    /// Explicit denial of a [`Self::ContextPullRequest`] (`"unauthorized"`, `"screen_locked"`,
    /// `"secure_input"`, `"ignored_app"`, `"permission_missing"`, `"paused"`, `"capture_failed"`).
    ContextPullDenied {
        request_id: u64,
        reason: String,
    },
}

impl ControlFrame {
    pub fn encode(&self) -> Result<Vec<u8>, ProtoError> {
        let mut buf = Vec::with_capacity(64);
        buf.extend_from_slice(&PROTOCOL_MAGIC);
        buf.extend_from_slice(&PROTOCOL_VERSION.to_be_bytes());
        bincode::serialize_into(&mut buf, self)?;
        Ok(buf)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ProtoError> {
        if bytes.len() < 6 || bytes[0..4] != PROTOCOL_MAGIC {
            return Err(ProtoError::InvalidMagic);
        }
        let version = u16::from_be_bytes([bytes[4], bytes[5]]);
        if version != PROTOCOL_VERSION {
            return Err(ProtoError::UnsupportedVersion(version));
        }
        Ok(bincode::deserialize(&bytes[6..])?)
    }
}

/// 64-packet sliding replay window for UDP sequence validation.
///
/// Tolerates minor Wi-Fi packet reordering while rejecting duplicates and stale replays.
#[derive(Debug, Default, Clone)]
pub struct ReplayWindow {
    highest_seq: u64,
    initialized: bool,
    bitmap: u64,
}

impl ReplayWindow {
    pub fn new() -> Self {
        Self::default()
    }

    /// Read-only check returning `true` if `seq` would be accepted without mutating state.
    ///
    /// Call this *before* AEAD decryption and call [`Self::check_and_accept`] only *after*
    /// authentication succeeds so spoofed packets cannot advance `highest_seq`.
    pub fn would_accept(&self, seq: u64) -> bool {
        if !self.initialized || seq > self.highest_seq {
            return true;
        }
        let delta = self.highest_seq - seq;
        if delta >= 64 {
            return false;
        }
        let mask = 1u64 << delta;
        (self.bitmap & mask) == 0
    }

    /// Returns `true` if `seq` is fresh and accepted, or `false` if replayed/too old.
    pub fn check_and_accept(&mut self, seq: u64) -> bool {
        if !self.initialized {
            self.initialized = true;
            self.highest_seq = seq;
            self.bitmap = 1;
            return true;
        }

        if seq > self.highest_seq {
            let shift = seq - self.highest_seq;
            if shift >= 64 {
                self.bitmap = 1;
            } else {
                self.bitmap = (self.bitmap << shift) | 1;
            }
            self.highest_seq = seq;
            return true;
        }

        let delta = self.highest_seq - seq;
        if delta >= 64 {
            return false;
        }

        let mask = 1u64 << delta;
        if (self.bitmap & mask) != 0 {
            return false;
        }
        self.bitmap |= mask;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::{MouseButton, ScrollDelta, ScrollSource};
    use crate::key::{KeyCode, KeyState, PhysicalKey};

    #[test]
    fn roundtrip_input_datagram() {
        let datagram = InputDatagram {
            seq: 42,
            events: vec![
                InputEvent::MouseMoveRel { dx: 12.5, dy: -4.0 },
                InputEvent::MouseButton {
                    button: MouseButton::Right,
                    state: KeyState::Pressed,
                },
                InputEvent::Scroll {
                    source: ScrollSource::Trackpad,
                    delta: ScrollDelta::Pixel { dx: 0.0, dy: -18.5 },
                },
                InputEvent::Key {
                    key: PhysicalKey::Code(KeyCode::KeyC),
                    state: KeyState::Pressed,
                },
            ],
        };

        let encoded = datagram.encode().unwrap();
        let decoded = InputDatagram::decode(&encoded).unwrap();
        assert_eq!(datagram, decoded);
    }

    #[test]
    fn roundtrip_control_frame_and_rejects_bad_magic() {
        let frame = ControlFrame::ForegroundAppChanged {
            app_id: "WindowsTerminal.exe".into(),
        };
        let encoded = frame.encode().unwrap();
        assert_eq!(ControlFrame::decode(&encoded).unwrap(), frame);

        let mut bad = encoded.clone();
        bad[0] = b'X';
        assert!(matches!(
            ControlFrame::decode(&bad),
            Err(ProtoError::InvalidMagic)
        ));
    }

    #[test]
    fn replay_window_handles_reordering_and_blocks_duplicates() {
        let mut win = ReplayWindow::new();
        assert!(win.would_accept(10));
        assert!(win.check_and_accept(10));
        assert!(win.would_accept(12));
        assert!(win.check_and_accept(12)); // packet 11 delayed
        assert!(win.would_accept(11));
        assert!(win.check_and_accept(11)); // delayed packet accepted
        assert!(!win.would_accept(11));
        assert!(!win.check_and_accept(11)); // duplicate rejected
        assert!(!win.check_and_accept(12)); // duplicate rejected
                                            // Spoofed high sequence checked with would_accept does not mutate window.
        assert!(win.would_accept(u64::MAX));
        assert!(win.would_accept(13));
        assert!(win.check_and_accept(100)); // jump forward
        assert!(!win.would_accept(30));
        assert!(!win.check_and_accept(30)); // outside 64-slot window
        assert!(win.would_accept(99));
        assert!(win.check_and_accept(99)); // inside window
    }

    #[test]
    fn roundtrip_udp_endpoint_frame() {
        let frame = ControlFrame::UdpEndpoint {
            port: 24801,
            session_id: 0xdead_beef,
        };
        let encoded = frame.encode().unwrap();
        assert_eq!(ControlFrame::decode(&encoded).unwrap(), frame);
    }

    #[test]
    fn roundtrip_topology_sync_and_displays_changed() {
        let sync = ControlFrame::TopologySync {
            origins: vec![
                SyncedDisplayOrigin {
                    host_id: "mac".into(),
                    display_id: "cg-1".into(),
                    origin_x_mm: 0.0,
                    origin_y_mm: 0.0,
                },
                SyncedDisplayOrigin {
                    host_id: "pc".into(),
                    display_id: "win-0".into(),
                    origin_x_mm: -120.5,
                    origin_y_mm: -390.0,
                },
            ],
        };
        let encoded = sync.encode().unwrap();
        assert_eq!(ControlFrame::decode(&encoded).unwrap(), sync);

        let changed = ControlFrame::DisplaysChanged {
            displays: vec![DisplayDescriptor {
                display_id: "cg-1".into(),
                name: "Display 1 (Main)".into(),
                primary: true,
                logical_rect: LogicalRect {
                    x: 0,
                    y: 0,
                    width: 1728,
                    height: 1117,
                },
                dpi_scale: 2.0,
                physical_mm: PhysicalSizeMm {
                    width_mm: 344.0,
                    height_mm: 222.0,
                },
            }],
        };
        let encoded = changed.encode().unwrap();
        assert_eq!(ControlFrame::decode(&encoded).unwrap(), changed);

        let html = ControlFrame::ClipboardHtml {
            html: "<p><b>Rimless</b> 富文本</p>".into(),
            plain_text: Some("Rimless 富文本".into()),
        };
        let encoded_html = html.encode().unwrap();
        assert_eq!(ControlFrame::decode(&encoded_html).unwrap(), html);

        for frame in [
            ControlFrame::LockKeyState {
                caps_lock: true,
                num_lock: true,
                scroll_lock: false,
            },
            ControlFrame::ScreenLock { locked: true },
            ControlFrame::FileTransferStart {
                transfer_id: 42,
                file_name: "report.pdf".into(),
                total_bytes: 1024,
                sha256: [0xAB; 32],
            },
            ControlFrame::FileTransferChunk {
                transfer_id: 42,
                offset: 0,
                data: vec![1, 2, 3, 4],
            },
            ControlFrame::FileTransferComplete { transfer_id: 42 },
            ControlFrame::FileTransferAbort {
                transfer_id: 42,
                reason: "cancelled".into(),
            },
            ControlFrame::FileTransferAccept { transfer_id: 42 },
            ControlFrame::FileTransferSaved { transfer_id: 42 },
            ControlFrame::FileTransferReject {
                transfer_id: 42,
                reason: "declined".into(),
            },
            ControlFrame::ContextPullRequest {
                request_id: 7,
                scope: ContextScope::ActiveWindow,
                max_width: Some(1920),
            },
            ControlFrame::ContextPullMeta {
                request_id: 7,
                app_id: Some("Code.exe".into()),
                window_title: Some("rimless — Visual Studio Code".into()),
                display_id: Some("win-1".into()),
                logical_rect: Some(LogicalRect {
                    x: 100,
                    y: 50,
                    width: 1440,
                    height: 900,
                }),
                dpi_scale: 1.5,
                mime: "image/png".into(),
                total_bytes: 4,
                total_chunks: 1,
                sha256: [0xCD; 32],
            },
            ControlFrame::ContextPullChunk {
                request_id: 7,
                chunk_index: 0,
                data: vec![0x89, 0x50, 0x4E, 0x47],
            },
            ControlFrame::ContextPullDenied {
                request_id: 7,
                reason: "unauthorized".into(),
            },
        ] {
            let encoded = frame.encode().unwrap();
            assert_eq!(ControlFrame::decode(&encoded).unwrap(), frame);
        }
    }
}
