pub mod event;
pub mod key;
pub mod wire;

pub use event::{
    GesturePhase, InputEvent, MouseButton, ScrollDelta, ScrollSource, SwipeAxis, SwipeDirection,
    TrackpadGesture,
};
pub use key::{KeyCode, KeyState, Modifier, ModifierKey, NativeKeyCode, PhysicalKey};
pub use wire::{
    is_supported_protocol_version, ContextScope, ControlFrame, DisplayDescriptor, Edge,
    InputDatagram, LogicalRect, OsKind, PhysicalSizeMm, ProtoError, ProtocolCapabilities,
    ReplayWindow, SyncedDisplayOrigin, MIN_PROTOCOL_VERSION, PROTOCOL_MAGIC, PROTOCOL_VERSION,
};

/// Marker attached to synthetic OS input events to prevent hook loopback.
///
/// Stored in `CGEventField::EVENT_SOURCE_USER_DATA` on macOS and `dwExtraInfo`
/// on Windows (truncated cleanly to `usize` on 32-bit targets if ever used).
pub const RIMLESS_MAGIC_TAG: u64 = 0x5249_4D4C_5353_0001;
