use serde::{Deserialize, Serialize};

use crate::key::{KeyState, PhysicalKey};

#[derive(Debug, Hash, PartialEq, Eq, PartialOrd, Ord, Clone, Copy, Serialize, Deserialize)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    Back,
    Forward,
    Other(u16),
}

/// Identifies the physical source of a scroll event so cross-OS inversion and
/// smoothing can treat notched mouse wheels and continuous trackpads separately.
#[derive(Debug, Hash, PartialEq, Eq, Clone, Copy, Serialize, Deserialize)]
pub enum ScrollSource {
    MouseWheel,
    Trackpad,
}

/// Platform-normalized scroll delta.
///
/// Convention: positive `dy` scrolls up (toward top of document), positive `dx`
/// scrolls right. Each platform driver normalizes into this convention on capture
/// and converts back on injection.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum ScrollDelta {
    /// Discrete wheel notches / lines (typically mouse wheels).
    Line { dx: f32, dy: f32 },
    /// High-precision continuous pixel deltas (typically trackpads).
    Pixel { dx: f32, dy: f32 },
}

/// Core input events transferred over the low-latency UDP channel.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum InputEvent {
    MouseMoveRel {
        dx: f32,
        dy: f32,
    },
    MouseMoveAbs {
        x: i32,
        y: i32,
    },
    MouseButton {
        button: MouseButton,
        state: KeyState,
    },
    Scroll {
        source: ScrollSource,
        delta: ScrollDelta,
    },
    Key {
        key: PhysicalKey,
        state: KeyState,
    },
}
