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

/// Cardinal direction for multi-finger trackpad swipes.
#[derive(Debug, Hash, PartialEq, Eq, Clone, Copy, Serialize, Deserialize)]
pub enum SwipeDirection {
    Left,
    Right,
    Up,
    Down,
}

/// Primary axis of a continuous multi-finger swipe.
#[derive(Debug, Hash, PartialEq, Eq, Clone, Copy, Serialize, Deserialize)]
pub enum SwipeAxis {
    Horizontal,
    Vertical,
    /// Four/five-finger pinch/spread driving Show Desktop & Launchpad.
    Pinch,
}

/// Lifecycle phase of a continuous multi-finger trackpad gesture.
#[derive(Debug, Hash, PartialEq, Eq, Clone, Copy, Serialize, Deserialize)]
pub enum GesturePhase {
    Began,
    Changed,
    Ended,
    Cancelled,
}

/// Semantic multi-finger trackpad gesture forwarded over UDP.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum TrackpadGesture {
    /// Discrete three/four-finger Mission Control / Spaces / App Exposé swipe (`Ctrl+Arrow` mode).
    DockSwipe { direction: SwipeDirection },
    /// Continuous real-time finger-following DockSwipe progress frame (`multitouch-dock` mode).
    DockSwipeProgress {
        axis: SwipeAxis,
        phase: GesturePhase,
        delta: f32,
        progress: f32,
    },
    /// Two-finger pinch-to-zoom incremental magnification delta.
    Magnify { delta: f32 },
    /// Two-finger double-tap smart magnify.
    SmartMagnify,
    /// Two-finger swipe left from the right edge of the trackpad to toggle Notification Center.
    NotificationCenter,
    /// Smooth continuous two-finger pinch-to-zoom (`kIOHIDEventTypeZoom`).
    MagnifyPhased { phase: GesturePhase, delta: f32 },
    /// Smooth continuous two-finger rotation in degrees (`kIOHIDEventTypeRotation`).
    Rotate { phase: GesturePhase, degrees: f32 },
    /// Discrete Show Desktop gesture (4/5-finger spread).
    ShowDesktop,
    /// Discrete Launchpad / App Launcher gesture (4/5-finger pinch).
    Launchpad,
    /// Three-finger tap Look Up / Data Detectors (`Ctrl + Cmd + D` on macOS).
    LookUp,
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
    /// Trackpad/continuous scroll carrying macOS `kCGScrollWheelEventScrollPhase` and
    /// `kCGScrollWheelEventMomentumPhase` for native inertia, elastic bounce, and
    /// two-finger browser back/forward navigation.
    ScrollPhased {
        source: ScrollSource,
        delta: ScrollDelta,
        scroll_phase: u32,
        momentum_phase: u32,
    },
    Key {
        key: PhysicalKey,
        state: KeyState,
    },
    /// Semantic multi-finger trackpad gesture (e.g. 3-finger Spaces / Mission Control).
    TrackpadGesture(TrackpadGesture),
}
