use bitflags::bitflags;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::event::InputEvent;

pub const PROTOCOL_MAGIC: [u8; 4] = *b"RMLS";
/// Lowest wire protocol version accepted in the rolling compatibility window.
pub const MIN_PROTOCOL_VERSION: u16 = 5;
/// Current wire protocol version (v6: TLV + self-describing CBOR control plane + capabilities).
pub const PROTOCOL_VERSION: u16 = 6;

/// Returns `true` when `version` lies inside the safe rolling compatibility window.
pub const fn is_supported_protocol_version(version: u16) -> bool {
    version >= MIN_PROTOCOL_VERSION && version <= PROTOCOL_VERSION
}

bitflags! {
    /// Authenticated feature capabilities advertised in [`ControlFrame::Hello`] (v6+).
    ///
    /// Peers intersect `local & remote` to enable features incrementally without bumping
    /// [`PROTOCOL_VERSION`] or disconnecting older machines during rolling upgrades.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
    #[serde(transparent)]
    pub struct ProtocolCapabilities: u64 {
        /// On-demand remote context / window screenshot pull (`ContextPull*` frames).
        const CONTEXT_PULL = 1 << 0;
        /// Forward-compatible TLV + CBOR control framing (skip unknown `frame_type` frames).
        const EXTENSIBLE_CONTROL = 1 << 1;
    }
}

impl ProtocolCapabilities {
    /// Full capability set advertised by this build over Protocol v6+.
    pub const CURRENT: Self =
        Self::from_bits_truncate(Self::CONTEXT_PULL.bits() | Self::EXTENSIBLE_CONTROL.bits());

    /// Implicit capability set for a legacy Protocol v5 peer (before capability negotiation).
    pub const LEGACY_V5: Self = Self::empty();
}

#[derive(Debug, Error)]
pub enum ProtoError {
    #[error("invalid protocol magic")]
    InvalidMagic,
    #[error("unsupported protocol version: {0}")]
    UnsupportedVersion(u16),
    #[error("control frame not supported on protocol version {version}")]
    UnsupportedFrameForVersion { version: u16 },
    #[error("invalid control frame envelope: {0}")]
    InvalidEnvelope(&'static str),
    #[error("serialization failed: {0}")]
    Codec(#[from] bincode::Error),
    #[error("CBOR serialization failed: {0}")]
    Cbor(String),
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

/// Coalesced batch of input events transmitted over UDP (fixed compact binary via `bincode`).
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

/// Reliable control and bulk frames transmitted over encrypted TCP.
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
        /// Feature capability bitmask negotiated on Protocol v6+ (empty on v5 peers).
        #[serde(default)]
        capabilities: ProtocolCapabilities,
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
    /// Forward-compatibility placeholder decoded when a v6+ peer receives an unknown `frame_type`
    /// introduced by a newer release. Receivers skip it cleanly without tearing down TCP.
    Unknown {
        frame_type: u16,
    },
}

impl ControlFrame {
    /// Encodes this frame using the current [`PROTOCOL_VERSION`] wire format.
    pub fn encode(&self) -> Result<Vec<u8>, ProtoError> {
        self.encode_for(PROTOCOL_VERSION)
    }

    /// Decodes a frame encoded for the current [`PROTOCOL_VERSION`].
    pub fn decode(bytes: &[u8]) -> Result<Self, ProtoError> {
        Self::decode_for(PROTOCOL_VERSION, bytes)
    }

    /// Encodes this frame for a specific negotiated wire `version` within
    /// [`MIN_PROTOCOL_VERSION`]..=[`PROTOCOL_VERSION`].
    pub fn encode_for(&self, version: u16) -> Result<Vec<u8>, ProtoError> {
        match version {
            5 => wire_v5::encode(self),
            6 => wire_v6::encode(self),
            other => Err(ProtoError::UnsupportedVersion(other)),
        }
    }

    /// Decodes a frame and verifies its wire header matches the session's `expected_version`.
    pub fn decode_for(expected_version: u16, bytes: &[u8]) -> Result<Self, ProtoError> {
        if bytes.len() < 6 || bytes[0..4] != PROTOCOL_MAGIC {
            return Err(ProtoError::InvalidMagic);
        }
        let version = u16::from_be_bytes([bytes[4], bytes[5]]);
        if version != expected_version || !is_supported_protocol_version(version) {
            return Err(ProtoError::UnsupportedVersion(version));
        }
        match version {
            5 => wire_v5::decode(&bytes[6..]),
            6 => wire_v6::decode(&bytes[6..]),
            other => Err(ProtoError::UnsupportedVersion(other)),
        }
    }
}

/// Frozen byte-exact Protocol v5 (`v0.2.0-beta.5`) `bincode` control codec for rolling upgrades.
///
/// Never add or reorder variants/fields here; v5 wire compatibility relies on this exact layout.
mod wire_v5 {
    use super::*;

    #[derive(Serialize, Deserialize)]
    enum ControlFrameV5 {
        Hello {
            version: u16,
            host_id: String,
            host_name: String,
            os: OsKind,
            displays: Vec<DisplayDescriptor>,
            pair_proof: Option<[u8; 32]>,
        },
        PairingCodeRequired,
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
        ClipboardImageChunk {
            transfer_id: u32,
            chunk_index: u32,
            total_chunks: u32,
            mime: String,
            data: Vec<u8>,
        },
        MacOsRawGesture(Vec<u8>),
        Ping(u64),
        Pong(u64),
        InputBatch(InputDatagram),
        TopologySync {
            origins: Vec<SyncedDisplayOrigin>,
        },
        DisplaysChanged {
            displays: Vec<DisplayDescriptor>,
        },
        ClipboardHtml {
            html: String,
            plain_text: Option<String>,
        },
        LockKeyState {
            caps_lock: bool,
            num_lock: bool,
            scroll_lock: bool,
        },
        ScreenLock {
            locked: bool,
        },
        FileTransferStart {
            transfer_id: u64,
            file_name: String,
            total_bytes: u64,
            sha256: [u8; 32],
        },
        FileTransferChunk {
            transfer_id: u64,
            offset: u64,
            data: Vec<u8>,
        },
        FileTransferComplete {
            transfer_id: u64,
        },
        FileTransferAbort {
            transfer_id: u64,
            reason: String,
        },
        FileTransferAccept {
            transfer_id: u64,
        },
        FileTransferReject {
            transfer_id: u64,
            reason: String,
        },
        FileTransferSaved {
            transfer_id: u64,
        },
        HostNameChanged {
            host_name: String,
        },
        PeerPaused {
            paused: bool,
        },
        PeerRevoked,
        PairingApproved,
    }

    pub fn encode(frame: &ControlFrame) -> Result<Vec<u8>, ProtoError> {
        let legacy = match frame {
            ControlFrame::Hello {
                version,
                host_id,
                host_name,
                os,
                displays,
                pair_proof,
                ..
            } => ControlFrameV5::Hello {
                version: *version,
                host_id: host_id.clone(),
                host_name: host_name.clone(),
                os: *os,
                displays: displays.clone(),
                pair_proof: *pair_proof,
            },
            ControlFrame::PairingCodeRequired => ControlFrameV5::PairingCodeRequired,
            ControlFrame::UdpEndpoint { port, session_id } => ControlFrameV5::UdpEndpoint {
                port: *port,
                session_id: *session_id,
            },
            ControlFrame::Enter {
                epoch,
                target_display_id,
                x,
                y,
            } => ControlFrameV5::Enter {
                epoch: *epoch,
                target_display_id: target_display_id.clone(),
                x: *x,
                y: *y,
            },
            ControlFrame::Leave {
                epoch,
                source_display_id,
                edge,
                offset_mm,
            } => ControlFrameV5::Leave {
                epoch: *epoch,
                source_display_id: source_display_id.clone(),
                edge: *edge,
                offset_mm: *offset_mm,
            },
            ControlFrame::Handoff {
                epoch,
                target_host_id,
                target_display_id,
                x,
                y,
            } => ControlFrameV5::Handoff {
                epoch: *epoch,
                target_host_id: target_host_id.clone(),
                target_display_id: target_display_id.clone(),
                x: *x,
                y: *y,
            },
            ControlFrame::ForegroundAppChanged { app_id } => ControlFrameV5::ForegroundAppChanged {
                app_id: app_id.clone(),
            },
            ControlFrame::ReleaseAllKeys => ControlFrameV5::ReleaseAllKeys,
            ControlFrame::ClipboardText(s) => ControlFrameV5::ClipboardText(s.clone()),
            ControlFrame::ClipboardImageChunk {
                transfer_id,
                chunk_index,
                total_chunks,
                mime,
                data,
            } => ControlFrameV5::ClipboardImageChunk {
                transfer_id: *transfer_id,
                chunk_index: *chunk_index,
                total_chunks: *total_chunks,
                mime: mime.clone(),
                data: data.clone(),
            },
            ControlFrame::MacOsRawGesture(raw) => ControlFrameV5::MacOsRawGesture(raw.clone()),
            ControlFrame::Ping(ts) => ControlFrameV5::Ping(*ts),
            ControlFrame::Pong(ts) => ControlFrameV5::Pong(*ts),
            ControlFrame::InputBatch(d) => ControlFrameV5::InputBatch(d.clone()),
            ControlFrame::TopologySync { origins } => ControlFrameV5::TopologySync {
                origins: origins.clone(),
            },
            ControlFrame::DisplaysChanged { displays } => ControlFrameV5::DisplaysChanged {
                displays: displays.clone(),
            },
            ControlFrame::ClipboardHtml { html, plain_text } => ControlFrameV5::ClipboardHtml {
                html: html.clone(),
                plain_text: plain_text.clone(),
            },
            ControlFrame::LockKeyState {
                caps_lock,
                num_lock,
                scroll_lock,
            } => ControlFrameV5::LockKeyState {
                caps_lock: *caps_lock,
                num_lock: *num_lock,
                scroll_lock: *scroll_lock,
            },
            ControlFrame::ScreenLock { locked } => ControlFrameV5::ScreenLock { locked: *locked },
            ControlFrame::FileTransferStart {
                transfer_id,
                file_name,
                total_bytes,
                sha256,
            } => ControlFrameV5::FileTransferStart {
                transfer_id: *transfer_id,
                file_name: file_name.clone(),
                total_bytes: *total_bytes,
                sha256: *sha256,
            },
            ControlFrame::FileTransferChunk {
                transfer_id,
                offset,
                data,
            } => ControlFrameV5::FileTransferChunk {
                transfer_id: *transfer_id,
                offset: *offset,
                data: data.clone(),
            },
            ControlFrame::FileTransferComplete { transfer_id } => {
                ControlFrameV5::FileTransferComplete {
                    transfer_id: *transfer_id,
                }
            }
            ControlFrame::FileTransferAbort {
                transfer_id,
                reason,
            } => ControlFrameV5::FileTransferAbort {
                transfer_id: *transfer_id,
                reason: reason.clone(),
            },
            ControlFrame::FileTransferAccept { transfer_id } => {
                ControlFrameV5::FileTransferAccept {
                    transfer_id: *transfer_id,
                }
            }
            ControlFrame::FileTransferReject {
                transfer_id,
                reason,
            } => ControlFrameV5::FileTransferReject {
                transfer_id: *transfer_id,
                reason: reason.clone(),
            },
            ControlFrame::FileTransferSaved { transfer_id } => ControlFrameV5::FileTransferSaved {
                transfer_id: *transfer_id,
            },
            ControlFrame::HostNameChanged { host_name } => ControlFrameV5::HostNameChanged {
                host_name: host_name.clone(),
            },
            ControlFrame::PeerPaused { paused } => ControlFrameV5::PeerPaused { paused: *paused },
            ControlFrame::PeerRevoked => ControlFrameV5::PeerRevoked,
            ControlFrame::PairingApproved => ControlFrameV5::PairingApproved,
            ControlFrame::ContextPullRequest { .. }
            | ControlFrame::ContextPullMeta { .. }
            | ControlFrame::ContextPullChunk { .. }
            | ControlFrame::ContextPullDenied { .. }
            | ControlFrame::Unknown { .. } => {
                return Err(ProtoError::UnsupportedFrameForVersion { version: 5 });
            }
        };

        let mut buf = Vec::with_capacity(64);
        buf.extend_from_slice(&PROTOCOL_MAGIC);
        buf.extend_from_slice(&5u16.to_be_bytes());
        bincode::serialize_into(&mut buf, &legacy)?;
        Ok(buf)
    }

    pub fn decode(payload: &[u8]) -> Result<ControlFrame, ProtoError> {
        let legacy: ControlFrameV5 = bincode::deserialize(payload)?;
        Ok(match legacy {
            ControlFrameV5::Hello {
                version,
                host_id,
                host_name,
                os,
                displays,
                pair_proof,
            } => ControlFrame::Hello {
                version,
                host_id,
                host_name,
                os,
                displays,
                pair_proof,
                capabilities: ProtocolCapabilities::LEGACY_V5,
            },
            ControlFrameV5::PairingCodeRequired => ControlFrame::PairingCodeRequired,
            ControlFrameV5::UdpEndpoint { port, session_id } => {
                ControlFrame::UdpEndpoint { port, session_id }
            }
            ControlFrameV5::Enter {
                epoch,
                target_display_id,
                x,
                y,
            } => ControlFrame::Enter {
                epoch,
                target_display_id,
                x,
                y,
            },
            ControlFrameV5::Leave {
                epoch,
                source_display_id,
                edge,
                offset_mm,
            } => ControlFrame::Leave {
                epoch,
                source_display_id,
                edge,
                offset_mm,
            },
            ControlFrameV5::Handoff {
                epoch,
                target_host_id,
                target_display_id,
                x,
                y,
            } => ControlFrame::Handoff {
                epoch,
                target_host_id,
                target_display_id,
                x,
                y,
            },
            ControlFrameV5::ForegroundAppChanged { app_id } => {
                ControlFrame::ForegroundAppChanged { app_id }
            }
            ControlFrameV5::ReleaseAllKeys => ControlFrame::ReleaseAllKeys,
            ControlFrameV5::ClipboardText(s) => ControlFrame::ClipboardText(s),
            ControlFrameV5::ClipboardImageChunk {
                transfer_id,
                chunk_index,
                total_chunks,
                mime,
                data,
            } => ControlFrame::ClipboardImageChunk {
                transfer_id,
                chunk_index,
                total_chunks,
                mime,
                data,
            },
            ControlFrameV5::MacOsRawGesture(raw) => ControlFrame::MacOsRawGesture(raw),
            ControlFrameV5::Ping(ts) => ControlFrame::Ping(ts),
            ControlFrameV5::Pong(ts) => ControlFrame::Pong(ts),
            ControlFrameV5::InputBatch(d) => ControlFrame::InputBatch(d),
            ControlFrameV5::TopologySync { origins } => ControlFrame::TopologySync { origins },
            ControlFrameV5::DisplaysChanged { displays } => {
                ControlFrame::DisplaysChanged { displays }
            }
            ControlFrameV5::ClipboardHtml { html, plain_text } => {
                ControlFrame::ClipboardHtml { html, plain_text }
            }
            ControlFrameV5::LockKeyState {
                caps_lock,
                num_lock,
                scroll_lock,
            } => ControlFrame::LockKeyState {
                caps_lock,
                num_lock,
                scroll_lock,
            },
            ControlFrameV5::ScreenLock { locked } => ControlFrame::ScreenLock { locked },
            ControlFrameV5::FileTransferStart {
                transfer_id,
                file_name,
                total_bytes,
                sha256,
            } => ControlFrame::FileTransferStart {
                transfer_id,
                file_name,
                total_bytes,
                sha256,
            },
            ControlFrameV5::FileTransferChunk {
                transfer_id,
                offset,
                data,
            } => ControlFrame::FileTransferChunk {
                transfer_id,
                offset,
                data,
            },
            ControlFrameV5::FileTransferComplete { transfer_id } => {
                ControlFrame::FileTransferComplete { transfer_id }
            }
            ControlFrameV5::FileTransferAbort {
                transfer_id,
                reason,
            } => ControlFrame::FileTransferAbort {
                transfer_id,
                reason,
            },
            ControlFrameV5::FileTransferAccept { transfer_id } => {
                ControlFrame::FileTransferAccept { transfer_id }
            }
            ControlFrameV5::FileTransferReject {
                transfer_id,
                reason,
            } => ControlFrame::FileTransferReject {
                transfer_id,
                reason,
            },
            ControlFrameV5::FileTransferSaved { transfer_id } => {
                ControlFrame::FileTransferSaved { transfer_id }
            }
            ControlFrameV5::HostNameChanged { host_name } => {
                ControlFrame::HostNameChanged { host_name }
            }
            ControlFrameV5::PeerPaused { paused } => ControlFrame::PeerPaused { paused },
            ControlFrameV5::PeerRevoked => ControlFrame::PeerRevoked,
            ControlFrameV5::PairingApproved => ControlFrame::PairingApproved,
        })
    }
}

/// Extensible Protocol v6+ TLV + CBOR control plane codec.
///
/// Wire layout after the 6-byte `[RMLS][version=6]` prefix:
/// - `[0..2]`: explicit stable `frame_type: u16` (big-endian)
/// - `[2..]`: self-describing CBOR map payload (with raw `serde_bytes` for binary chunks)
///
/// Adding optional fields to any existing payload struct or introducing new `frame_type` IDs
/// preserves full forward and backward compatibility across v6 releases without bumping
/// `PROTOCOL_VERSION`.
mod wire_v6 {
    use super::*;

    const FT_HELLO: u16 = 0x0001;
    const FT_PAIRING_CODE_REQUIRED: u16 = 0x0002;
    const FT_UDP_ENDPOINT: u16 = 0x0003;
    const FT_ENTER: u16 = 0x0004;
    const FT_LEAVE: u16 = 0x0005;
    const FT_HANDOFF: u16 = 0x0006;
    const FT_FOREGROUND_APP_CHANGED: u16 = 0x0007;
    const FT_RELEASE_ALL_KEYS: u16 = 0x0008;
    const FT_CLIPBOARD_TEXT: u16 = 0x0009;
    const FT_CLIPBOARD_IMAGE_CHUNK: u16 = 0x000A;
    const FT_MACOS_RAW_GESTURE: u16 = 0x000B;
    const FT_PING: u16 = 0x000C;
    const FT_PONG: u16 = 0x000D;
    const FT_INPUT_BATCH: u16 = 0x000E;
    const FT_TOPOLOGY_SYNC: u16 = 0x000F;
    const FT_DISPLAYS_CHANGED: u16 = 0x0010;
    const FT_CLIPBOARD_HTML: u16 = 0x0011;
    const FT_LOCK_KEY_STATE: u16 = 0x0012;
    const FT_SCREEN_LOCK: u16 = 0x0013;
    const FT_FILE_TRANSFER_START: u16 = 0x0014;
    const FT_FILE_TRANSFER_CHUNK: u16 = 0x0015;
    const FT_FILE_TRANSFER_COMPLETE: u16 = 0x0016;
    const FT_FILE_TRANSFER_ABORT: u16 = 0x0017;
    const FT_FILE_TRANSFER_ACCEPT: u16 = 0x0018;
    const FT_FILE_TRANSFER_REJECT: u16 = 0x0019;
    const FT_FILE_TRANSFER_SAVED: u16 = 0x001A;
    const FT_HOST_NAME_CHANGED: u16 = 0x001B;
    const FT_PEER_PAUSED: u16 = 0x001C;
    const FT_PEER_REVOKED: u16 = 0x001D;
    const FT_PAIRING_APPROVED: u16 = 0x001E;
    const FT_CONTEXT_PULL_REQUEST: u16 = 0x001F;
    const FT_CONTEXT_PULL_META: u16 = 0x0020;
    const FT_CONTEXT_PULL_CHUNK: u16 = 0x0021;
    const FT_CONTEXT_PULL_DENIED: u16 = 0x0022;

    #[derive(Serialize, Deserialize)]
    struct EmptyBody {}

    #[derive(Serialize, Deserialize)]
    struct HelloBody {
        version: u16,
        host_id: String,
        host_name: String,
        os: OsKind,
        #[serde(default)]
        displays: Vec<DisplayDescriptor>,
        #[serde(default)]
        pair_proof: Option<[u8; 32]>,
        #[serde(default)]
        capabilities: ProtocolCapabilities,
    }

    #[derive(Serialize, Deserialize)]
    struct UdpEndpointBody {
        port: u16,
        session_id: u32,
    }

    #[derive(Serialize, Deserialize)]
    struct EnterBody {
        epoch: u64,
        target_display_id: String,
        x: i32,
        y: i32,
    }

    #[derive(Serialize, Deserialize)]
    struct LeaveBody {
        epoch: u64,
        source_display_id: String,
        edge: Edge,
        offset_mm: f32,
    }

    #[derive(Serialize, Deserialize)]
    struct HandoffBody {
        epoch: u64,
        target_host_id: String,
        target_display_id: String,
        x: i32,
        y: i32,
    }

    #[derive(Serialize, Deserialize)]
    struct ForegroundAppBody {
        app_id: String,
    }

    #[derive(Serialize, Deserialize)]
    struct TextBody {
        text: String,
    }

    #[derive(Serialize, Deserialize)]
    struct ClipboardImageChunkBody {
        transfer_id: u32,
        chunk_index: u32,
        total_chunks: u32,
        mime: String,
        #[serde(with = "serde_bytes")]
        data: Vec<u8>,
    }

    #[derive(Serialize, Deserialize)]
    struct BytesBody {
        #[serde(with = "serde_bytes")]
        data: Vec<u8>,
    }

    #[derive(Serialize, Deserialize)]
    struct U64Body {
        value: u64,
    }

    #[derive(Serialize, Deserialize)]
    struct InputBatchBody {
        datagram: InputDatagram,
    }

    #[derive(Serialize, Deserialize)]
    struct TopologySyncBody {
        origins: Vec<SyncedDisplayOrigin>,
    }

    #[derive(Serialize, Deserialize)]
    struct DisplaysChangedBody {
        displays: Vec<DisplayDescriptor>,
    }

    #[derive(Serialize, Deserialize)]
    struct ClipboardHtmlBody {
        html: String,
        #[serde(default)]
        plain_text: Option<String>,
    }

    #[derive(Serialize, Deserialize)]
    struct LockKeyStateBody {
        caps_lock: bool,
        num_lock: bool,
        scroll_lock: bool,
    }

    #[derive(Serialize, Deserialize)]
    struct ScreenLockBody {
        locked: bool,
    }

    #[derive(Serialize, Deserialize)]
    struct FileTransferStartBody {
        transfer_id: u64,
        file_name: String,
        total_bytes: u64,
        sha256: [u8; 32],
    }

    #[derive(Serialize, Deserialize)]
    struct FileTransferChunkBody {
        transfer_id: u64,
        offset: u64,
        #[serde(with = "serde_bytes")]
        data: Vec<u8>,
    }

    #[derive(Serialize, Deserialize)]
    struct TransferIdBody {
        transfer_id: u64,
    }

    #[derive(Serialize, Deserialize)]
    struct TransferReasonBody {
        transfer_id: u64,
        reason: String,
    }

    #[derive(Serialize, Deserialize)]
    struct HostNameBody {
        host_name: String,
    }

    #[derive(Serialize, Deserialize)]
    struct PeerPausedBody {
        paused: bool,
    }

    #[derive(Serialize, Deserialize)]
    struct ContextPullRequestBody {
        request_id: u64,
        scope: ContextScope,
        #[serde(default)]
        max_width: Option<u32>,
    }

    #[derive(Serialize, Deserialize)]
    struct ContextPullMetaBody {
        request_id: u64,
        #[serde(default)]
        app_id: Option<String>,
        #[serde(default)]
        window_title: Option<String>,
        #[serde(default)]
        display_id: Option<String>,
        #[serde(default)]
        logical_rect: Option<LogicalRect>,
        dpi_scale: f32,
        mime: String,
        total_bytes: u64,
        total_chunks: u32,
        sha256: [u8; 32],
    }

    #[derive(Serialize, Deserialize)]
    struct ContextPullChunkBody {
        request_id: u64,
        chunk_index: u32,
        #[serde(with = "serde_bytes")]
        data: Vec<u8>,
    }

    #[derive(Serialize, Deserialize)]
    struct ContextPullDeniedBody {
        request_id: u64,
        reason: String,
    }

    fn write_frame<T: Serialize>(frame_type: u16, body: &T) -> Result<Vec<u8>, ProtoError> {
        let mut buf = Vec::with_capacity(64);
        buf.extend_from_slice(&PROTOCOL_MAGIC);
        buf.extend_from_slice(&6u16.to_be_bytes());
        buf.extend_from_slice(&frame_type.to_be_bytes());
        ciborium::into_writer(body, &mut buf).map_err(|e| ProtoError::Cbor(e.to_string()))?;
        Ok(buf)
    }

    fn read_body<T: for<'de> Deserialize<'de>>(bytes: &[u8]) -> Result<T, ProtoError> {
        ciborium::from_reader(bytes).map_err(|e| ProtoError::Cbor(e.to_string()))
    }

    pub fn encode(frame: &ControlFrame) -> Result<Vec<u8>, ProtoError> {
        match frame {
            ControlFrame::Hello {
                version,
                host_id,
                host_name,
                os,
                displays,
                pair_proof,
                capabilities,
            } => write_frame(
                FT_HELLO,
                &HelloBody {
                    version: *version,
                    host_id: host_id.clone(),
                    host_name: host_name.clone(),
                    os: *os,
                    displays: displays.clone(),
                    pair_proof: *pair_proof,
                    capabilities: *capabilities,
                },
            ),
            ControlFrame::PairingCodeRequired => {
                write_frame(FT_PAIRING_CODE_REQUIRED, &EmptyBody {})
            }
            ControlFrame::UdpEndpoint { port, session_id } => write_frame(
                FT_UDP_ENDPOINT,
                &UdpEndpointBody {
                    port: *port,
                    session_id: *session_id,
                },
            ),
            ControlFrame::Enter {
                epoch,
                target_display_id,
                x,
                y,
            } => write_frame(
                FT_ENTER,
                &EnterBody {
                    epoch: *epoch,
                    target_display_id: target_display_id.clone(),
                    x: *x,
                    y: *y,
                },
            ),
            ControlFrame::Leave {
                epoch,
                source_display_id,
                edge,
                offset_mm,
            } => write_frame(
                FT_LEAVE,
                &LeaveBody {
                    epoch: *epoch,
                    source_display_id: source_display_id.clone(),
                    edge: *edge,
                    offset_mm: *offset_mm,
                },
            ),
            ControlFrame::Handoff {
                epoch,
                target_host_id,
                target_display_id,
                x,
                y,
            } => write_frame(
                FT_HANDOFF,
                &HandoffBody {
                    epoch: *epoch,
                    target_host_id: target_host_id.clone(),
                    target_display_id: target_display_id.clone(),
                    x: *x,
                    y: *y,
                },
            ),
            ControlFrame::ForegroundAppChanged { app_id } => write_frame(
                FT_FOREGROUND_APP_CHANGED,
                &ForegroundAppBody {
                    app_id: app_id.clone(),
                },
            ),
            ControlFrame::ReleaseAllKeys => write_frame(FT_RELEASE_ALL_KEYS, &EmptyBody {}),
            ControlFrame::ClipboardText(text) => {
                write_frame(FT_CLIPBOARD_TEXT, &TextBody { text: text.clone() })
            }
            ControlFrame::ClipboardImageChunk {
                transfer_id,
                chunk_index,
                total_chunks,
                mime,
                data,
            } => write_frame(
                FT_CLIPBOARD_IMAGE_CHUNK,
                &ClipboardImageChunkBody {
                    transfer_id: *transfer_id,
                    chunk_index: *chunk_index,
                    total_chunks: *total_chunks,
                    mime: mime.clone(),
                    data: data.clone(),
                },
            ),
            ControlFrame::MacOsRawGesture(data) => {
                write_frame(FT_MACOS_RAW_GESTURE, &BytesBody { data: data.clone() })
            }
            ControlFrame::Ping(value) => write_frame(FT_PING, &U64Body { value: *value }),
            ControlFrame::Pong(value) => write_frame(FT_PONG, &U64Body { value: *value }),
            ControlFrame::InputBatch(datagram) => write_frame(
                FT_INPUT_BATCH,
                &InputBatchBody {
                    datagram: datagram.clone(),
                },
            ),
            ControlFrame::TopologySync { origins } => write_frame(
                FT_TOPOLOGY_SYNC,
                &TopologySyncBody {
                    origins: origins.clone(),
                },
            ),
            ControlFrame::DisplaysChanged { displays } => write_frame(
                FT_DISPLAYS_CHANGED,
                &DisplaysChangedBody {
                    displays: displays.clone(),
                },
            ),
            ControlFrame::ClipboardHtml { html, plain_text } => write_frame(
                FT_CLIPBOARD_HTML,
                &ClipboardHtmlBody {
                    html: html.clone(),
                    plain_text: plain_text.clone(),
                },
            ),
            ControlFrame::LockKeyState {
                caps_lock,
                num_lock,
                scroll_lock,
            } => write_frame(
                FT_LOCK_KEY_STATE,
                &LockKeyStateBody {
                    caps_lock: *caps_lock,
                    num_lock: *num_lock,
                    scroll_lock: *scroll_lock,
                },
            ),
            ControlFrame::ScreenLock { locked } => {
                write_frame(FT_SCREEN_LOCK, &ScreenLockBody { locked: *locked })
            }
            ControlFrame::FileTransferStart {
                transfer_id,
                file_name,
                total_bytes,
                sha256,
            } => write_frame(
                FT_FILE_TRANSFER_START,
                &FileTransferStartBody {
                    transfer_id: *transfer_id,
                    file_name: file_name.clone(),
                    total_bytes: *total_bytes,
                    sha256: *sha256,
                },
            ),
            ControlFrame::FileTransferChunk {
                transfer_id,
                offset,
                data,
            } => write_frame(
                FT_FILE_TRANSFER_CHUNK,
                &FileTransferChunkBody {
                    transfer_id: *transfer_id,
                    offset: *offset,
                    data: data.clone(),
                },
            ),
            ControlFrame::FileTransferComplete { transfer_id } => write_frame(
                FT_FILE_TRANSFER_COMPLETE,
                &TransferIdBody {
                    transfer_id: *transfer_id,
                },
            ),
            ControlFrame::FileTransferAbort {
                transfer_id,
                reason,
            } => write_frame(
                FT_FILE_TRANSFER_ABORT,
                &TransferReasonBody {
                    transfer_id: *transfer_id,
                    reason: reason.clone(),
                },
            ),
            ControlFrame::FileTransferAccept { transfer_id } => write_frame(
                FT_FILE_TRANSFER_ACCEPT,
                &TransferIdBody {
                    transfer_id: *transfer_id,
                },
            ),
            ControlFrame::FileTransferReject {
                transfer_id,
                reason,
            } => write_frame(
                FT_FILE_TRANSFER_REJECT,
                &TransferReasonBody {
                    transfer_id: *transfer_id,
                    reason: reason.clone(),
                },
            ),
            ControlFrame::FileTransferSaved { transfer_id } => write_frame(
                FT_FILE_TRANSFER_SAVED,
                &TransferIdBody {
                    transfer_id: *transfer_id,
                },
            ),
            ControlFrame::HostNameChanged { host_name } => write_frame(
                FT_HOST_NAME_CHANGED,
                &HostNameBody {
                    host_name: host_name.clone(),
                },
            ),
            ControlFrame::PeerPaused { paused } => {
                write_frame(FT_PEER_PAUSED, &PeerPausedBody { paused: *paused })
            }
            ControlFrame::PeerRevoked => write_frame(FT_PEER_REVOKED, &EmptyBody {}),
            ControlFrame::PairingApproved => write_frame(FT_PAIRING_APPROVED, &EmptyBody {}),
            ControlFrame::ContextPullRequest {
                request_id,
                scope,
                max_width,
            } => write_frame(
                FT_CONTEXT_PULL_REQUEST,
                &ContextPullRequestBody {
                    request_id: *request_id,
                    scope: scope.clone(),
                    max_width: *max_width,
                },
            ),
            ControlFrame::ContextPullMeta {
                request_id,
                app_id,
                window_title,
                display_id,
                logical_rect,
                dpi_scale,
                mime,
                total_bytes,
                total_chunks,
                sha256,
            } => write_frame(
                FT_CONTEXT_PULL_META,
                &ContextPullMetaBody {
                    request_id: *request_id,
                    app_id: app_id.clone(),
                    window_title: window_title.clone(),
                    display_id: display_id.clone(),
                    logical_rect: *logical_rect,
                    dpi_scale: *dpi_scale,
                    mime: mime.clone(),
                    total_bytes: *total_bytes,
                    total_chunks: *total_chunks,
                    sha256: *sha256,
                },
            ),
            ControlFrame::ContextPullChunk {
                request_id,
                chunk_index,
                data,
            } => write_frame(
                FT_CONTEXT_PULL_CHUNK,
                &ContextPullChunkBody {
                    request_id: *request_id,
                    chunk_index: *chunk_index,
                    data: data.clone(),
                },
            ),
            ControlFrame::ContextPullDenied { request_id, reason } => write_frame(
                FT_CONTEXT_PULL_DENIED,
                &ContextPullDeniedBody {
                    request_id: *request_id,
                    reason: reason.clone(),
                },
            ),
            ControlFrame::Unknown { .. } => {
                Err(ProtoError::UnsupportedFrameForVersion { version: 6 })
            }
        }
    }

    pub fn decode(rest: &[u8]) -> Result<ControlFrame, ProtoError> {
        if rest.len() < 2 {
            return Err(ProtoError::InvalidEnvelope("missing v6 frame_type"));
        }
        let frame_type = u16::from_be_bytes([rest[0], rest[1]]);
        let body = &rest[2..];
        Ok(match frame_type {
            FT_HELLO => {
                let b: HelloBody = read_body(body)?;
                ControlFrame::Hello {
                    version: b.version,
                    host_id: b.host_id,
                    host_name: b.host_name,
                    os: b.os,
                    displays: b.displays,
                    pair_proof: b.pair_proof,
                    capabilities: b.capabilities,
                }
            }
            FT_PAIRING_CODE_REQUIRED => ControlFrame::PairingCodeRequired,
            FT_UDP_ENDPOINT => {
                let b: UdpEndpointBody = read_body(body)?;
                ControlFrame::UdpEndpoint {
                    port: b.port,
                    session_id: b.session_id,
                }
            }
            FT_ENTER => {
                let b: EnterBody = read_body(body)?;
                ControlFrame::Enter {
                    epoch: b.epoch,
                    target_display_id: b.target_display_id,
                    x: b.x,
                    y: b.y,
                }
            }
            FT_LEAVE => {
                let b: LeaveBody = read_body(body)?;
                ControlFrame::Leave {
                    epoch: b.epoch,
                    source_display_id: b.source_display_id,
                    edge: b.edge,
                    offset_mm: b.offset_mm,
                }
            }
            FT_HANDOFF => {
                let b: HandoffBody = read_body(body)?;
                ControlFrame::Handoff {
                    epoch: b.epoch,
                    target_host_id: b.target_host_id,
                    target_display_id: b.target_display_id,
                    x: b.x,
                    y: b.y,
                }
            }
            FT_FOREGROUND_APP_CHANGED => {
                let b: ForegroundAppBody = read_body(body)?;
                ControlFrame::ForegroundAppChanged { app_id: b.app_id }
            }
            FT_RELEASE_ALL_KEYS => ControlFrame::ReleaseAllKeys,
            FT_CLIPBOARD_TEXT => {
                let b: TextBody = read_body(body)?;
                ControlFrame::ClipboardText(b.text)
            }
            FT_CLIPBOARD_IMAGE_CHUNK => {
                let b: ClipboardImageChunkBody = read_body(body)?;
                ControlFrame::ClipboardImageChunk {
                    transfer_id: b.transfer_id,
                    chunk_index: b.chunk_index,
                    total_chunks: b.total_chunks,
                    mime: b.mime,
                    data: b.data,
                }
            }
            FT_MACOS_RAW_GESTURE => {
                let b: BytesBody = read_body(body)?;
                ControlFrame::MacOsRawGesture(b.data)
            }
            FT_PING => {
                let b: U64Body = read_body(body)?;
                ControlFrame::Ping(b.value)
            }
            FT_PONG => {
                let b: U64Body = read_body(body)?;
                ControlFrame::Pong(b.value)
            }
            FT_INPUT_BATCH => {
                let b: InputBatchBody = read_body(body)?;
                ControlFrame::InputBatch(b.datagram)
            }
            FT_TOPOLOGY_SYNC => {
                let b: TopologySyncBody = read_body(body)?;
                ControlFrame::TopologySync { origins: b.origins }
            }
            FT_DISPLAYS_CHANGED => {
                let b: DisplaysChangedBody = read_body(body)?;
                ControlFrame::DisplaysChanged {
                    displays: b.displays,
                }
            }
            FT_CLIPBOARD_HTML => {
                let b: ClipboardHtmlBody = read_body(body)?;
                ControlFrame::ClipboardHtml {
                    html: b.html,
                    plain_text: b.plain_text,
                }
            }
            FT_LOCK_KEY_STATE => {
                let b: LockKeyStateBody = read_body(body)?;
                ControlFrame::LockKeyState {
                    caps_lock: b.caps_lock,
                    num_lock: b.num_lock,
                    scroll_lock: b.scroll_lock,
                }
            }
            FT_SCREEN_LOCK => {
                let b: ScreenLockBody = read_body(body)?;
                ControlFrame::ScreenLock { locked: b.locked }
            }
            FT_FILE_TRANSFER_START => {
                let b: FileTransferStartBody = read_body(body)?;
                ControlFrame::FileTransferStart {
                    transfer_id: b.transfer_id,
                    file_name: b.file_name,
                    total_bytes: b.total_bytes,
                    sha256: b.sha256,
                }
            }
            FT_FILE_TRANSFER_CHUNK => {
                let b: FileTransferChunkBody = read_body(body)?;
                ControlFrame::FileTransferChunk {
                    transfer_id: b.transfer_id,
                    offset: b.offset,
                    data: b.data,
                }
            }
            FT_FILE_TRANSFER_COMPLETE => {
                let b: TransferIdBody = read_body(body)?;
                ControlFrame::FileTransferComplete {
                    transfer_id: b.transfer_id,
                }
            }
            FT_FILE_TRANSFER_ABORT => {
                let b: TransferReasonBody = read_body(body)?;
                ControlFrame::FileTransferAbort {
                    transfer_id: b.transfer_id,
                    reason: b.reason,
                }
            }
            FT_FILE_TRANSFER_ACCEPT => {
                let b: TransferIdBody = read_body(body)?;
                ControlFrame::FileTransferAccept {
                    transfer_id: b.transfer_id,
                }
            }
            FT_FILE_TRANSFER_REJECT => {
                let b: TransferReasonBody = read_body(body)?;
                ControlFrame::FileTransferReject {
                    transfer_id: b.transfer_id,
                    reason: b.reason,
                }
            }
            FT_FILE_TRANSFER_SAVED => {
                let b: TransferIdBody = read_body(body)?;
                ControlFrame::FileTransferSaved {
                    transfer_id: b.transfer_id,
                }
            }
            FT_HOST_NAME_CHANGED => {
                let b: HostNameBody = read_body(body)?;
                ControlFrame::HostNameChanged {
                    host_name: b.host_name,
                }
            }
            FT_PEER_PAUSED => {
                let b: PeerPausedBody = read_body(body)?;
                ControlFrame::PeerPaused { paused: b.paused }
            }
            FT_PEER_REVOKED => ControlFrame::PeerRevoked,
            FT_PAIRING_APPROVED => ControlFrame::PairingApproved,
            FT_CONTEXT_PULL_REQUEST => {
                let b: ContextPullRequestBody = read_body(body)?;
                ControlFrame::ContextPullRequest {
                    request_id: b.request_id,
                    scope: b.scope,
                    max_width: b.max_width,
                }
            }
            FT_CONTEXT_PULL_META => {
                let b: ContextPullMetaBody = read_body(body)?;
                ControlFrame::ContextPullMeta {
                    request_id: b.request_id,
                    app_id: b.app_id,
                    window_title: b.window_title,
                    display_id: b.display_id,
                    logical_rect: b.logical_rect,
                    dpi_scale: b.dpi_scale,
                    mime: b.mime,
                    total_bytes: b.total_bytes,
                    total_chunks: b.total_chunks,
                    sha256: b.sha256,
                }
            }
            FT_CONTEXT_PULL_CHUNK => {
                let b: ContextPullChunkBody = read_body(body)?;
                ControlFrame::ContextPullChunk {
                    request_id: b.request_id,
                    chunk_index: b.chunk_index,
                    data: b.data,
                }
            }
            FT_CONTEXT_PULL_DENIED => {
                let b: ContextPullDeniedBody = read_body(body)?;
                ControlFrame::ContextPullDenied {
                    request_id: b.request_id,
                    reason: b.reason,
                }
            }
            other => ControlFrame::Unknown { frame_type: other },
        })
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
    fn roundtrip_all_v6_and_v5_control_frames() {
        let display = DisplayDescriptor {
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
        };

        let shared_frames = vec![
            ControlFrame::PairingCodeRequired,
            ControlFrame::Enter {
                epoch: 2,
                target_display_id: "cg-1".into(),
                x: 10,
                y: 20,
            },
            ControlFrame::Leave {
                epoch: 2,
                source_display_id: "cg-1".into(),
                edge: Edge::Right,
                offset_mm: 42.5,
            },
            ControlFrame::Handoff {
                epoch: 3,
                target_host_id: "host-c".into(),
                target_display_id: "win-1".into(),
                x: 100,
                y: 200,
            },
            ControlFrame::ForegroundAppChanged {
                app_id: "Code.exe".into(),
            },
            ControlFrame::ReleaseAllKeys,
            ControlFrame::ClipboardText("hello rimless".into()),
            ControlFrame::ClipboardImageChunk {
                transfer_id: 1,
                chunk_index: 0,
                total_chunks: 1,
                mime: "image/png".into(),
                data: vec![0x89, 0x50, 0x4E, 0x47],
            },
            ControlFrame::MacOsRawGesture(vec![1, 2, 3, 4, 5]),
            ControlFrame::Ping(123),
            ControlFrame::Pong(456),
            ControlFrame::InputBatch(InputDatagram {
                seq: 7,
                events: vec![InputEvent::MouseMoveRel { dx: 1.0, dy: -2.0 }],
            }),
            ControlFrame::TopologySync {
                origins: vec![SyncedDisplayOrigin {
                    host_id: "mac".into(),
                    display_id: "cg-1".into(),
                    origin_x_mm: -120.5,
                    origin_y_mm: -390.0,
                }],
            },
            ControlFrame::DisplaysChanged {
                displays: vec![display.clone()],
            },
            ControlFrame::ClipboardHtml {
                html: "<p><b>Rimless</b> 富文本</p>".into(),
                plain_text: Some("Rimless 富文本".into()),
            },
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
            ControlFrame::HostNameChanged {
                host_name: "MacPro".into(),
            },
            ControlFrame::PeerPaused { paused: true },
            ControlFrame::PeerRevoked,
            ControlFrame::PairingApproved,
        ];

        for frame in &shared_frames {
            let enc6 = frame.encode_for(6).unwrap();
            assert_eq!(ControlFrame::decode_for(6, &enc6).unwrap(), *frame);

            let enc5 = frame.encode_for(5).unwrap();
            assert_eq!(ControlFrame::decode_for(5, &enc5).unwrap(), *frame);
        }

        // Hello roundtrip on both v6 (preserving capabilities) and v5 (empty legacy caps).
        let hello6 = ControlFrame::Hello {
            version: 6,
            host_id: "mac".into(),
            host_name: "MacPro".into(),
            os: OsKind::MacOS,
            displays: vec![display.clone()],
            pair_proof: Some([0x11; 32]),
            capabilities: ProtocolCapabilities::CURRENT,
        };
        let enc_h6 = hello6.encode_for(6).unwrap();
        assert_eq!(ControlFrame::decode_for(6, &enc_h6).unwrap(), hello6);

        let hello5 = ControlFrame::Hello {
            version: 5,
            host_id: "pc".into(),
            host_name: "CCPC".into(),
            os: OsKind::Windows,
            displays: vec![display],
            pair_proof: None,
            capabilities: ProtocolCapabilities::LEGACY_V5,
        };
        let enc_h5 = hello5.encode_for(5).unwrap();
        assert_eq!(ControlFrame::decode_for(5, &enc_h5).unwrap(), hello5);

        // v6-only frames roundtrip on v6 and are rejected on v5.
        for frame in [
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
            let encoded = frame.encode_for(6).unwrap();
            assert_eq!(ControlFrame::decode_for(6, &encoded).unwrap(), frame);
            assert!(matches!(
                frame.encode_for(5),
                Err(ProtoError::UnsupportedFrameForVersion { version: 5 })
            ));
        }
    }

    #[test]
    fn v6_skips_unknown_frame_types_and_extra_cbor_fields() {
        // 1. Unknown future frame type 0x7777 decodes cleanly into ControlFrame::Unknown.
        #[derive(Serialize)]
        struct FutureBody {
            future_field: u32,
        }
        let mut unknown = Vec::new();
        unknown.extend_from_slice(&PROTOCOL_MAGIC);
        unknown.extend_from_slice(&6u16.to_be_bytes());
        unknown.extend_from_slice(&0x7777u16.to_be_bytes());
        ciborium::into_writer(&FutureBody { future_field: 42 }, &mut unknown).unwrap();
        assert_eq!(
            ControlFrame::decode_for(6, &unknown).unwrap(),
            ControlFrame::Unknown { frame_type: 0x7777 }
        );

        // 2. Newer peer adds an extra named field inside v6 Hello CBOR map -> silently ignored.
        let mut future_hello = Vec::new();
        future_hello.extend_from_slice(&PROTOCOL_MAGIC);
        future_hello.extend_from_slice(&6u16.to_be_bytes());
        future_hello.extend_from_slice(&0x0001u16.to_be_bytes());
        #[derive(Serialize)]
        struct FutureHello {
            version: u16,
            host_id: &'static str,
            host_name: &'static str,
            os: OsKind,
            displays: Vec<DisplayDescriptor>,
            capabilities: ProtocolCapabilities,
            future_extension_tag: &'static str,
        }
        ciborium::into_writer(
            &FutureHello {
                version: 6,
                host_id: "mac-future",
                host_name: "MacFuture",
                os: OsKind::MacOS,
                displays: vec![],
                capabilities: ProtocolCapabilities::CURRENT,
                future_extension_tag: "v6.9",
            },
            &mut future_hello,
        )
        .unwrap();
        assert_eq!(
            ControlFrame::decode_for(6, &future_hello).unwrap(),
            ControlFrame::Hello {
                version: 6,
                host_id: "mac-future".into(),
                host_name: "MacFuture".into(),
                os: OsKind::MacOS,
                displays: vec![],
                pair_proof: None,
                capabilities: ProtocolCapabilities::CURRENT,
            }
        );
    }

    #[test]
    fn v6_cbor_binary_chunks_have_zero_bloat() {
        let payload = vec![0x5Au8; 48 * 1024];
        let frame = ControlFrame::FileTransferChunk {
            transfer_id: 9,
            offset: 48 * 1024,
            data: payload.clone(),
        };
        let encoded = frame.encode_for(6).unwrap();
        // Raw CBOR byte string adds only tiny map/header overhead (<= 64 bytes for 48 KiB chunk).
        assert!(
            encoded.len() <= payload.len() + 64,
            "unexpected bloat: encoded {} bytes for {} byte chunk",
            encoded.len(),
            payload.len()
        );
        assert_eq!(ControlFrame::decode_for(6, &encoded).unwrap(), frame);
    }
}
