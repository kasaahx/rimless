use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Once, OnceLock};
use std::time::Instant;

use crossbeam_channel::Sender;
use rimless_proto::{KeyCode, KeyState, PhysicalKey};

static MONOTONIC_EPOCH: OnceLock<Instant> = OnceLock::new();
static PANIC_HOOK_ONCE: Once = Once::new();

/// Returns a strictly monotonic timestamp in milliseconds (always `>= 1` so `0` can mean unset).
pub fn monotonic_now_ms() -> u64 {
    let epoch = MONOTONIC_EPOCH.get_or_init(Instant::now);
    epoch.elapsed().as_millis() as u64 + 1
}

/// Shared lock-free safety state observed directly inside the OS input hook callback.
///
/// All checks execute synchronously with zero locks, zero allocations, and zero async
/// dependencies so the local host remains recoverable even if the async runtime stalls.
#[derive(Clone)]
pub struct CaptureSafety {
    pub swallowing: Arc<AtomicBool>,
    /// Monotonic ms timestamp refreshed on every healthy peer heartbeat (`0` = not yet armed).
    pub last_healthy_ms: Arc<AtomicU64>,
    /// Maximum allowed staleness in ms before the hook auto-disengages (`0` = disabled).
    pub watchdog_timeout_ms: Arc<AtomicU64>,
    /// Optional absolute monotonic ms deadline (`0` = disabled) for `--auto-release-secs`.
    pub auto_release_deadline_ms: Arc<AtomicU64>,
    /// Set to `true` whenever Layer 1 (emergency hotkey) or Layer 2 (watchdog/deadline) fires.
    pub emergency_triggered: Arc<AtomicBool>,
    /// Interior logical coordinate where the hidden local cursor is pinned while swallowing
    /// (prevents MacBook trackpads / third-party drivers from moving the local cursor).
    pub anchor_x: Arc<AtomicI32>,
    pub anchor_y: Arc<AtomicI32>,
    pub anchor_enabled: Arc<AtomicBool>,
    /// Monotonic ms timestamp of the most recent synthetic `warp_cursor` call so the OS hook
    /// resets its fallback `last_local_pt` and suppresses any synthetic warp-jump delta.
    pub last_warp_ms: Arc<AtomicU64>,
    /// Monotonic transition epoch incremented whenever swallowing engages or disengages so
    /// stale pre-transition `MouseMoveRel` events buffered in the sync->async capture bridge
    /// are dropped deterministically across both macOS and Windows.
    pub capture_epoch: Arc<AtomicU64>,
    /// Optional bounded channel receiving serialized macOS `CGEventCreateData` frames for
    /// `NSEventTypeGesture (29)` while swallowing is active.
    pub raw_gesture_tx: Arc<Mutex<Option<Sender<Vec<u8>>>>>,
    /// True while a 3-finger multitouch swipe is active so stray pointer micro-jitter doesn't
    /// fight Dock's Spaces / Mission Control animation.
    pub multitouch_active: Arc<AtomicBool>,
}

impl CaptureSafety {
    /// Leave room for releases under pointer floods. If even the reserve is
    /// exhausted, recall control instead of silently losing a key/button edge.
    pub fn forward_capture(&self, tx: &Sender<crate::CapturedEvent>, ev: crate::CapturedEvent) {
        use rimless_proto::InputEvent;
        let critical = matches!(
            ev.event,
            InputEvent::Key { .. } | InputEvent::MouseButton { .. }
        );
        if !critical && tx.capacity().is_some_and(|n| n > 32 && tx.len() >= n - 32) {
            return;
        }
        if tx.try_send(ev).is_err() && critical && self.swallowing.load(Ordering::Acquire) {
            self.emergency_disengage();
        }
    }

    pub fn new(swallowing: Arc<AtomicBool>) -> Self {
        Self {
            swallowing,
            last_healthy_ms: Arc::new(AtomicU64::new(0)),
            watchdog_timeout_ms: Arc::new(AtomicU64::new(0)),
            auto_release_deadline_ms: Arc::new(AtomicU64::new(0)),
            emergency_triggered: Arc::new(AtomicBool::new(false)),
            anchor_x: Arc::new(AtomicI32::new(0)),
            anchor_y: Arc::new(AtomicI32::new(0)),
            anchor_enabled: Arc::new(AtomicBool::new(false)),
            last_warp_ms: Arc::new(AtomicU64::new(0)),
            capture_epoch: Arc::new(AtomicU64::new(0)),
            raw_gesture_tx: Arc::new(Mutex::new(None)),
            multitouch_active: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn with_raw_gesture_channel(self, tx: Sender<Vec<u8>>) -> Self {
        if let Ok(mut guard) = self.raw_gesture_tx.lock() {
            *guard = Some(tx);
        }
        self
    }

    pub fn has_gesture_channel(&self) -> bool {
        self.raw_gesture_tx
            .lock()
            .map(|g| g.is_some())
            .unwrap_or(false)
    }

    pub fn try_send_raw_gesture(&self, bytes: Vec<u8>) {
        if let Ok(guard) = self.raw_gesture_tx.lock() {
            if let Some(ref tx) = *guard {
                let _ = tx.try_send(bytes);
            }
        }
    }

    /// Drops the raw gesture sender so any blocking reader thread exits immediately on shutdown.
    pub fn close_gesture_channel(&self) {
        if let Ok(mut guard) = self.raw_gesture_tx.lock() {
            *guard = None;
        }
    }

    /// Records that Rimless just called `warp_cursor` so the hook ignores any warp-induced delta.
    pub fn mark_warp(&self) {
        self.last_warp_ms
            .store(monotonic_now_ms(), Ordering::Release);
    }

    pub fn capture_epoch(&self) -> u64 {
        self.capture_epoch.load(Ordering::Acquire)
    }

    /// Advances the transition epoch and enables swallowing so every subsequent captured
    /// event is tagged with the new epoch and older in-flight mouse moves can be discarded.
    pub fn begin_swallowing(&self) -> u64 {
        let next = self.capture_epoch.fetch_add(1, Ordering::SeqCst) + 1;
        self.swallowing.store(true, Ordering::SeqCst);
        next
    }

    /// Disables swallowing and advances the transition epoch so stale swallowed mouse moves
    /// buffered in the capture channel cannot leak into `Local` edge detection.
    ///
    /// The epoch is advanced *before* swallowing is cleared. Otherwise the hook can observe
    /// local mode, tag a fresh `MouseMoveRel` with the old epoch, and the hub will drop those
    /// first local moves after control returns.
    pub fn end_swallowing(&self) -> u64 {
        let next = self.capture_epoch.fetch_add(1, Ordering::SeqCst) + 1;
        self.swallowing.store(false, Ordering::SeqCst);
        next
    }

    pub fn recently_warped(&self, now_ms: u64, window_ms: u64) -> bool {
        let ts = self.last_warp_ms.load(Ordering::Acquire);
        ts > 0 && now_ms.saturating_sub(ts) <= window_ms
    }

    /// Sets the interior logical screen coordinate used to pin the hidden cursor while swallowing.
    pub fn set_cursor_anchor(&self, x: i32, y: i32) {
        self.anchor_x.store(x, Ordering::Release);
        self.anchor_y.store(y, Ordering::Release);
        self.anchor_enabled.store(true, Ordering::Release);
    }

    pub fn cursor_anchor(&self) -> Option<(i32, i32)> {
        if self.anchor_enabled.load(Ordering::Acquire) {
            Some((
                self.anchor_x.load(Ordering::Acquire),
                self.anchor_y.load(Ordering::Acquire),
            ))
        } else {
            None
        }
    }

    /// Marks the remote link healthy as of `monotonic_now_ms()`.
    pub fn refresh_health(&self) {
        self.last_healthy_ms
            .store(monotonic_now_ms(), Ordering::Release);
    }

    /// Configures the hook-level heartbeat watchdog timeout (`0` disables it).
    pub fn set_watchdog_timeout_ms(&self, timeout_ms: u64) {
        self.watchdog_timeout_ms
            .store(timeout_ms, Ordering::Release);
        if timeout_ms > 0 {
            self.refresh_health();
        }
    }

    /// Arms an optional absolute auto-release deadline (`secs == 0` disables it).
    pub fn arm_auto_release(&self, secs: u64) {
        if secs == 0 {
            self.auto_release_deadline_ms.store(0, Ordering::Release);
        } else {
            let deadline = monotonic_now_ms().saturating_add(secs.saturating_mul(1_000));
            self.auto_release_deadline_ms
                .store(deadline, Ordering::Release);
        }
    }

    pub fn disarm_auto_release(&self) {
        self.auto_release_deadline_ms.store(0, Ordering::Release);
    }

    /// Returns `true` once if the OS hook forcibly disengaged swallowing since the last poll.
    pub fn take_emergency_triggered(&self) -> bool {
        self.emergency_triggered.swap(false, Ordering::AcqRel)
    }

    /// Synchronously disengages swallowing and restores the local OS cursor.
    ///
    /// Safe to call directly inside the OS input hook callback or panic/signal handler.
    pub fn emergency_disengage(&self) {
        self.capture_epoch.fetch_add(1, Ordering::SeqCst);
        let was_swallowing = self.swallowing.swap(false, Ordering::SeqCst);
        self.auto_release_deadline_ms.store(0, Ordering::Release);
        crate::restore_local_cursor();
        if was_swallowing {
            self.emergency_triggered.store(true, Ordering::Release);
        }
    }

    /// Evaluates Layer 2 (heartbeat watchdog) and Layer 5 (auto-release deadline) inside the
    /// OS input hook callback. Returns `true` if swallowing was forcibly disengaged.
    pub fn enforce_deadlines_at(&self, now_ms: u64) -> bool {
        if !self.swallowing.load(Ordering::Acquire) {
            return false;
        }

        let deadline = self.auto_release_deadline_ms.load(Ordering::Acquire);
        if deadline > 0 && now_ms >= deadline {
            self.emergency_disengage();
            return true;
        }

        let timeout = self.watchdog_timeout_ms.load(Ordering::Acquire);
        let last_ok = self.last_healthy_ms.load(Ordering::Acquire);
        if timeout > 0 && last_ok > 0 && now_ms.saturating_sub(last_ok) > timeout {
            self.emergency_disengage();
            return true;
        }

        false
    }
}

/// Installs an idempotent global panic hook (and Windows console close handler) that restores
/// local OS cursor association and visibility if any thread panics or the console closes.
pub fn install_cursor_panic_hook() {
    #[cfg(target_os = "windows")]
    crate::windows::cursor::install_console_ctrl_handler();

    PANIC_HOOK_ONCE.call_once(|| {
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            crate::restore_local_cursor();
            prev(info);
        }));
    });
}

const MOD_CTRL: u8 = 1 << 0;
const MOD_ALT: u8 = 1 << 1;

/// Zero-allocation emergency escape detector run directly inside the OS input hook thread.
///
/// Triggers emergency release when either:
/// 1. `Ctrl + Option/Alt + Escape` is pressed while `swallowing` is active, OR
/// 2. `Escape` is pressed 3 times within `1500 ms` while `swallowing` is active.
#[derive(Debug, Default)]
pub struct EmergencyEscapeTracker {
    held_mods: u8,
    esc_presses_ms: [u64; 3],
    esc_count: usize,
}

impl EmergencyEscapeTracker {
    const TRIPLE_ESC_WINDOW_MS: u64 = 1_500;

    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds one physical key transition. Returns `true` if emergency escape triggered.
    pub fn on_key(
        &mut self,
        key: PhysicalKey,
        state: KeyState,
        swallowing: bool,
        now_ms: u64,
    ) -> bool {
        let PhysicalKey::Code(code) = key else {
            return false;
        };

        match code {
            KeyCode::ControlLeft | KeyCode::ControlRight => {
                if state.is_pressed() {
                    self.held_mods |= MOD_CTRL;
                } else {
                    self.held_mods &= !MOD_CTRL;
                }
                false
            }
            KeyCode::AltLeft | KeyCode::AltRight => {
                if state.is_pressed() {
                    self.held_mods |= MOD_ALT;
                } else {
                    self.held_mods &= !MOD_ALT;
                }
                false
            }
            KeyCode::Escape if state.is_pressed() => {
                if !swallowing {
                    self.esc_count = 0;
                    return false;
                }

                // 1. Ctrl + Alt/Option + Esc
                if (self.held_mods & (MOD_CTRL | MOD_ALT)) == (MOD_CTRL | MOD_ALT) {
                    self.esc_count = 0;
                    return true;
                }

                // 2. Triple-Esc within 1.5 seconds
                let mut kept = [0u64; 3];
                let mut n = 0usize;
                for &ts in &self.esc_presses_ms[..self.esc_count] {
                    if now_ms.saturating_sub(ts) <= Self::TRIPLE_ESC_WINDOW_MS {
                        kept[n] = ts;
                        n += 1;
                    }
                }
                if n < 3 {
                    kept[n] = now_ms;
                    n += 1;
                }
                self.esc_presses_ms = kept;
                self.esc_count = n;

                if self.esc_count >= 3 {
                    self.esc_count = 0;
                    return true;
                }
                false
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emergency_escape_triggers_on_ctrl_alt_esc() {
        let mut tracker = EmergencyEscapeTracker::new();
        assert!(!tracker.on_key(
            PhysicalKey::Code(KeyCode::ControlLeft),
            KeyState::Pressed,
            true,
            100
        ));
        assert!(!tracker.on_key(
            PhysicalKey::Code(KeyCode::AltLeft),
            KeyState::Pressed,
            true,
            110
        ));
        assert!(tracker.on_key(
            PhysicalKey::Code(KeyCode::Escape),
            KeyState::Pressed,
            true,
            120
        ));
    }

    #[test]
    fn emergency_escape_triggers_on_triple_esc_within_window() {
        let mut tracker = EmergencyEscapeTracker::new();
        assert!(!tracker.on_key(
            PhysicalKey::Code(KeyCode::Escape),
            KeyState::Pressed,
            true,
            1_000
        ));
        assert!(!tracker.on_key(
            PhysicalKey::Code(KeyCode::Escape),
            KeyState::Pressed,
            true,
            1_300
        ));
        assert!(tracker.on_key(
            PhysicalKey::Code(KeyCode::Escape),
            KeyState::Pressed,
            true,
            1_600
        ));
    }

    #[test]
    fn emergency_escape_ignores_slow_escapes_and_non_swallowing() {
        let mut tracker = EmergencyEscapeTracker::new();
        assert!(!tracker.on_key(
            PhysicalKey::Code(KeyCode::Escape),
            KeyState::Pressed,
            true,
            1_000
        ));
        assert!(!tracker.on_key(
            PhysicalKey::Code(KeyCode::Escape),
            KeyState::Pressed,
            true,
            3_000
        ));
        assert!(!tracker.on_key(
            PhysicalKey::Code(KeyCode::Escape),
            KeyState::Pressed,
            true,
            5_000
        ));
        // Even Ctrl+Alt+Esc does not fire when not swallowing.
        tracker.on_key(
            PhysicalKey::Code(KeyCode::ControlLeft),
            KeyState::Pressed,
            false,
            5_100,
        );
        tracker.on_key(
            PhysicalKey::Code(KeyCode::AltLeft),
            KeyState::Pressed,
            false,
            5_110,
        );
        assert!(!tracker.on_key(
            PhysicalKey::Code(KeyCode::Escape),
            KeyState::Pressed,
            false,
            5_120
        ));
    }

    #[test]
    fn watchdog_and_auto_release_disengage_swallowing() {
        let swallowing = Arc::new(AtomicBool::new(true));
        let safety = CaptureSafety::new(Arc::clone(&swallowing));
        safety.last_healthy_ms.store(1_000, Ordering::Release);
        safety.watchdog_timeout_ms.store(600, Ordering::Release);

        assert!(!safety.enforce_deadlines_at(1_500));
        assert!(swallowing.load(Ordering::Acquire));

        assert!(safety.enforce_deadlines_at(1_601));
        assert!(!swallowing.load(Ordering::Acquire));
        assert!(safety.take_emergency_triggered());
        assert!(!safety.take_emergency_triggered());
    }

    #[test]
    fn end_swallowing_advances_epoch_before_clearing_swallow_flag() {
        let swallowing = Arc::new(AtomicBool::new(true));
        let safety = CaptureSafety::new(Arc::clone(&swallowing));
        let before = safety.capture_epoch();
        let next = safety.end_swallowing();
        assert_eq!(next, before + 1);
        assert_eq!(safety.capture_epoch(), next);
        assert!(!swallowing.load(Ordering::Acquire));
    }
}

#[test]
fn pointer_flood_reserves_key_releases_and_overflow_recalls() {
    use crate::CapturedEvent;
    use rimless_proto::InputEvent;
    let (tx, rx) = crossbeam_channel::bounded(64);
    let safety = CaptureSafety::new(Arc::new(AtomicBool::new(true)));
    for _ in 0..100 {
        safety.forward_capture(
            &tx,
            CapturedEvent::new(InputEvent::MouseMoveRel { dx: 1., dy: 0. }, None),
        );
    }
    assert_eq!(rx.len(), 32);
    let release = || {
        CapturedEvent::new(
            InputEvent::Key {
                key: PhysicalKey::Code(KeyCode::ShiftLeft),
                state: KeyState::Released,
            },
            None,
        )
    };
    for _ in 0..32 {
        safety.forward_capture(&tx, release());
    }
    assert!(safety.swallowing.load(Ordering::Acquire));
    safety.forward_capture(&tx, release());
    assert!(safety.take_emergency_triggered());
    assert!(!safety.swallowing.load(Ordering::Acquire));
}
