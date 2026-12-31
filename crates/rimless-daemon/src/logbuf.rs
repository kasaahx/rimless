use std::collections::VecDeque;
use std::fmt::Write as _;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use tracing::field::{Field, Visit};
use tracing::{Event, Subscriber};
use tracing_subscriber::layer::{Context, Layer};

use crate::ipc::{InputActivitySummary, LogEntrySummary};

const MAX_LOG_ENTRIES: usize = 3_000;
const MAX_ACTIVITY_ENTRIES: usize = 400;
const LOG_DEDUP_WINDOW_MS: u64 = 3_000;
const MOTION_COALESCE_WINDOW_MS: u64 = 250;
const ACTIVITY_LEASE_MS: u64 = 5_000;

struct RingState {
    next_seq: u64,
    entries: VecDeque<LogEntrySummary>,
}

struct ActivityState {
    next_seq: u64,
    entries: VecDeque<InputActivitySummary>,
}

static GLOBAL_LOGS: OnceLock<Mutex<RingState>> = OnceLock::new();
static GLOBAL_ACTIVITY: OnceLock<Mutex<ActivityState>> = OnceLock::new();
static ACTIVITY_LEASE_UNTIL_MS: AtomicU64 = AtomicU64::new(0);

fn ring() -> &'static Mutex<RingState> {
    GLOBAL_LOGS.get_or_init(|| {
        Mutex::new(RingState {
            next_seq: 1,
            entries: VecDeque::with_capacity(MAX_LOG_ENTRIES),
        })
    })
}

fn activity_ring() -> &'static Mutex<ActivityState> {
    GLOBAL_ACTIVITY.get_or_init(|| {
        Mutex::new(ActivityState {
            next_seq: 1,
            entries: VecDeque::with_capacity(MAX_ACTIVITY_ENTRIES),
        })
    })
}

fn epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn infer_category(target: &str, message: &str) -> &'static str {
    let t = target.to_ascii_lowercase();
    let m = message.to_ascii_lowercase();
    if t.contains("transfer") || m.contains("file transfer") || m.contains("offering '") {
        "file"
    } else if t.contains("clipboard") || m.contains("clipboard") {
        "clipboard"
    } else if t.contains("crossing")
        || t.contains("topology")
        || m.contains("switched focus")
        || m.contains("crossed")
        || m.contains("control ->")
    {
        "crossing"
    } else if t.contains("input")
        || t.contains("keymap")
        || t.contains("gesture")
        || t.contains("driver")
    {
        "input"
    } else if t.contains("net")
        || t.contains("transport")
        || t.contains("mesh")
        || t.contains("peer")
        || t.contains("awdl")
        || t.contains("discovery")
    {
        "network"
    } else {
        "system"
    }
}

/// Appends a structured log record into the global in-memory ring buffer exposed to the UI
/// and `rimless logs`. Consecutive identical messages within 3 seconds are coalesced with a
/// repeat count to keep the log console concise.
pub fn push_log(level: &str, target: &str, message: impl Into<String>) {
    push_log_with_meta(level, target, None, None, message);
}

impl RingState {
    fn push(
        &mut self,
        level: &str,
        target: &str,
        resolved_cat: String,
        peer_id: Option<&str>,
        msg: String,
        now: u64,
    ) {
        if let Some(last) = self.entries.back_mut() {
            let last_ts = last.last_timestamp_ms.unwrap_or(last.timestamp_ms);
            if last.level == level
                && last.target == target
                && last.message == msg
                && last.peer_id.as_deref() == peer_id
                && now.saturating_sub(last_ts) <= LOG_DEDUP_WINDOW_MS
            {
                last.repeat_count = last.repeat_count.saturating_add(1);
                last.last_timestamp_ms = Some(now);
                return;
            }
        }

        let seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1);
        if self.entries.len() >= MAX_LOG_ENTRIES {
            self.entries.pop_front();
        }
        self.entries.push_back(LogEntrySummary {
            seq,
            timestamp_ms: now,
            last_timestamp_ms: None,
            level: level.to_owned(),
            target: target.to_owned(),
            category: resolved_cat,
            peer_id: peer_id.map(str::to_owned),
            repeat_count: 1,
            message: msg,
        });
    }
}

/// Appends a structured log record with explicit category and optional peer ID.
pub fn push_log_with_meta(
    level: &str,
    target: &str,
    category: Option<&str>,
    peer_id: Option<&str>,
    message: impl Into<String>,
) {
    let msg = message.into();
    let now = epoch_ms();
    let resolved_cat = category
        .unwrap_or_else(|| infer_category(target, &msg))
        .to_owned();

    let mut guard = match ring().lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    };
    guard.push(level, target, resolved_cat, peer_id, msg, now);
}

/// Returns up to `limit` log entries with `entry.seq > since_seq` in chronological order.
pub fn query_logs(since_seq: u64, limit: usize) -> Vec<LogEntrySummary> {
    let max_items = if limit == 0 {
        300
    } else {
        limit.min(MAX_LOG_ENTRIES)
    };
    let guard = match ring().lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    };
    let filtered: Vec<LogEntrySummary> = guard
        .entries
        .iter()
        .filter(|e| e.seq > since_seq)
        .cloned()
        .collect();
    if filtered.len() > max_items {
        filtered[filtered.len() - max_items..].to_vec()
    } else {
        filtered
    }
}

/// Clears both the in-memory log buffer and the opt-in input activity buffer.
pub fn clear_logs() {
    let mut guard = match ring().lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    };
    guard.entries.clear();
    let mut act = match activity_ring().lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    };
    act.entries.clear();
}

/// Refreshes the opt-in input telemetry lease so the daemon records aggregated motion/scroll
/// and key/gesture telemetry while the user is viewing the Activity / Visualizer page.
pub fn touch_activity_capture() {
    let until = epoch_ms().saturating_add(ACTIVITY_LEASE_MS);
    ACTIVITY_LEASE_UNTIL_MS.store(until, Ordering::Relaxed);
}

/// Returns `true` only while a UI client is actively polling input telemetry (0 overhead otherwise).
#[inline]
pub fn is_activity_capture_active() -> bool {
    let until = ACTIVITY_LEASE_UNTIL_MS.load(Ordering::Relaxed);
    until > 0 && epoch_ms() <= until
}

impl ActivityState {
    fn record_mouse_move(
        &mut self,
        direction: &str,
        peer_host_id: Option<&str>,
        dx: f32,
        dy: f32,
        now: u64,
    ) {
        if let Some(last) = self.entries.back_mut() {
            let last_ts = last.last_timestamp_ms.unwrap_or(last.timestamp_ms);
            if last.kind == "mouse_move"
                && last.direction == direction
                && last.peer_host_id.as_deref() == peer_host_id
                && now.saturating_sub(last_ts) <= MOTION_COALESCE_WINDOW_MS
            {
                last.count = last.count.saturating_add(1);
                last.dx += dx;
                last.dy += dy;
                last.last_timestamp_ms = Some(now);
                return;
            }
        }
        let seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1);
        if self.entries.len() >= MAX_ACTIVITY_ENTRIES {
            self.entries.pop_front();
        }
        self.entries.push_back(InputActivitySummary {
            seq,
            timestamp_ms: now,
            last_timestamp_ms: None,
            kind: "mouse_move".into(),
            direction: direction.to_owned(),
            peer_host_id: peer_host_id.map(str::to_owned),
            count: 1,
            dx,
            dy,
            source: None,
            raw_key: None,
            mapped_keys: Vec::new(),
            state: None,
            rule_name: None,
            foreground_app: None,
            detail: None,
        });
    }
}

/// Records a relative pointer motion event, coalescing consecutive moves in 250ms buckets.
pub fn record_mouse_move(direction: &str, peer_host_id: Option<&str>, dx: f32, dy: f32) {
    if !is_activity_capture_active() {
        return;
    }
    let now = epoch_ms();
    let mut guard = match activity_ring().lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    };
    guard.record_mouse_move(direction, peer_host_id, dx, dy, now);
}

/// Records a scroll event, coalescing consecutive scroll ticks from the same source in 250ms buckets.
pub fn record_scroll(direction: &str, peer_host_id: Option<&str>, source: &str, dx: f32, dy: f32) {
    if !is_activity_capture_active() {
        return;
    }
    let now = epoch_ms();
    let mut guard = match activity_ring().lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    };
    if let Some(last) = guard.entries.back_mut() {
        let last_ts = last.last_timestamp_ms.unwrap_or(last.timestamp_ms);
        if last.kind == "scroll"
            && last.direction == direction
            && last.peer_host_id.as_deref() == peer_host_id
            && last.source.as_deref() == Some(source)
            && now.saturating_sub(last_ts) <= MOTION_COALESCE_WINDOW_MS
        {
            last.count = last.count.saturating_add(1);
            last.dx += dx;
            last.dy += dy;
            last.last_timestamp_ms = Some(now);
            return;
        }
    }
    let seq = guard.next_seq;
    guard.next_seq = guard.next_seq.wrapping_add(1);
    if guard.entries.len() >= MAX_ACTIVITY_ENTRIES {
        guard.entries.pop_front();
    }
    guard.entries.push_back(InputActivitySummary {
        seq,
        timestamp_ms: now,
        last_timestamp_ms: None,
        kind: "scroll".into(),
        direction: direction.to_owned(),
        peer_host_id: peer_host_id.map(str::to_owned),
        count: 1,
        dx,
        dy,
        source: Some(source.to_owned()),
        raw_key: None,
        mapped_keys: Vec::new(),
        state: None,
        rule_name: None,
        foreground_app: None,
        detail: None,
    });
}

/// Records a mouse button click event when telemetry is active.
pub fn record_mouse_button(direction: &str, peer_host_id: Option<&str>, button: &str, state: &str) {
    if !is_activity_capture_active() {
        return;
    }
    push_discrete_activity(InputActivitySummary {
        seq: 0,
        timestamp_ms: epoch_ms(),
        last_timestamp_ms: None,
        kind: "mouse_button".into(),
        direction: direction.to_owned(),
        peer_host_id: peer_host_id.map(str::to_owned),
        count: 1,
        dx: 0.0,
        dy: 0.0,
        source: None,
        raw_key: Some(button.to_owned()),
        mapped_keys: Vec::new(),
        state: Some(state.to_owned()),
        rule_name: None,
        foreground_app: None,
        detail: None,
    });
}

/// Records a keystroke event (with raw key, translated remote keys, matched rule, and foreground app).
/// Consecutive identical key repeats within 250ms coalesce into one entry with `count`.
#[allow(clippy::too_many_arguments)]
pub fn record_key(
    direction: &str,
    peer_host_id: Option<&str>,
    raw_key: String,
    mapped_keys: Vec<String>,
    state: &str,
    rule_name: Option<String>,
    foreground_app: Option<String>,
) {
    if !is_activity_capture_active() {
        return;
    }
    let now = epoch_ms();
    let mut guard = match activity_ring().lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    };
    if let Some(last) = guard.entries.back_mut() {
        let last_ts = last.last_timestamp_ms.unwrap_or(last.timestamp_ms);
        if last.kind == "key"
            && last.direction == direction
            && last.peer_host_id.as_deref() == peer_host_id
            && last.raw_key.as_deref() == Some(raw_key.as_str())
            && last.state.as_deref() == Some(state)
            && last.rule_name == rule_name
            && now.saturating_sub(last_ts) <= MOTION_COALESCE_WINDOW_MS
        {
            last.count = last.count.saturating_add(1);
            last.last_timestamp_ms = Some(now);
            return;
        }
    }
    let seq = guard.next_seq;
    guard.next_seq = guard.next_seq.wrapping_add(1);
    if guard.entries.len() >= MAX_ACTIVITY_ENTRIES {
        guard.entries.pop_front();
    }
    guard.entries.push_back(InputActivitySummary {
        seq,
        timestamp_ms: now,
        last_timestamp_ms: None,
        kind: "key".into(),
        direction: direction.to_owned(),
        peer_host_id: peer_host_id.map(str::to_owned),
        count: 1,
        dx: 0.0,
        dy: 0.0,
        source: None,
        raw_key: Some(raw_key),
        mapped_keys,
        state: Some(state.to_owned()),
        rule_name,
        foreground_app,
        detail: None,
    });
}

const GESTURE_COALESCE_WINDOW_MS: u64 = 1_000;

fn split_gesture_phase(detail: &str) -> Option<(&str, &str)> {
    for phase in ["Began", "Changed", "Ended", "Cancelled"] {
        let suffix = format!(" ({phase})");
        if let Some(prefix) = detail.strip_suffix(&suffix) {
            return Some((prefix, phase));
        }
    }
    None
}

fn gesture_prefix_active(detail: &str) -> Option<(&str, bool)> {
    if let Some(prefix) = detail.strip_suffix(" (Began)") {
        return Some((prefix, true));
    }
    if let Some(prefix) = detail.strip_suffix(" (Began…)") {
        return Some((prefix, true));
    }
    if let Some(prefix) = detail.strip_suffix(" (Changed)") {
        return Some((prefix, false));
    }
    None
}

impl ActivityState {
    fn record_gesture_at(
        &mut self,
        direction: &str,
        peer_host_id: Option<&str>,
        detail: String,
        rule_name: Option<String>,
        now: u64,
    ) {
        if let Some(last) = self.entries.back_mut() {
            let last_ts = last.last_timestamp_ms.unwrap_or(last.timestamp_ms);
            if last.kind == "gesture"
                && last.direction == direction
                && last.peer_host_id.as_deref() == peer_host_id
                && last.rule_name == rule_name
            {
                if let (Some((prefix, phase)), Some(last_detail)) =
                    (split_gesture_phase(&detail), last.detail.as_deref())
                {
                    if phase != "Began" && now.saturating_sub(last_ts) <= GESTURE_COALESCE_WINDOW_MS
                    {
                        if let Some((last_prefix, started_began)) =
                            gesture_prefix_active(last_detail)
                        {
                            if last_prefix == prefix {
                                last.count = last.count.saturating_add(1);
                                last.last_timestamp_ms = Some(now);
                                last.detail = Some(match phase {
                                    "Changed" if started_began => format!("{prefix} (Began…)"),
                                    "Changed" => format!("{prefix} (Changed)"),
                                    end if started_began => format!("{prefix} (Began → {end})"),
                                    end => format!("{prefix} ({end})"),
                                });
                                return;
                            }
                        }
                    }
                } else if last.detail.as_deref() == Some(detail.as_str())
                    && now.saturating_sub(last_ts) <= MOTION_COALESCE_WINDOW_MS
                {
                    last.count = last.count.saturating_add(1);
                    last.last_timestamp_ms = Some(now);
                    return;
                }
            }
        }
        let seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1);
        if self.entries.len() >= MAX_ACTIVITY_ENTRIES {
            self.entries.pop_front();
        }
        self.entries.push_back(InputActivitySummary {
            seq,
            timestamp_ms: now,
            last_timestamp_ms: None,
            kind: "gesture".into(),
            direction: direction.to_owned(),
            peer_host_id: peer_host_id.map(str::to_owned),
            count: 1,
            dx: 0.0,
            dy: 0.0,
            source: Some("trackpad".into()),
            raw_key: None,
            mapped_keys: Vec::new(),
            state: None,
            rule_name,
            foreground_app: None,
            detail: Some(detail),
        });
    }
}

/// Records a trackpad gesture event (and any custom rule translation) when telemetry is active.
/// Continuous phased gestures (`Began -> Changed* -> Ended/Cancelled`) coalesce into a single
/// row with `count`, while a new `Began` always starts a separate entry.
pub fn record_gesture(
    direction: &str,
    peer_host_id: Option<&str>,
    detail: String,
    rule_name: Option<String>,
) {
    if !is_activity_capture_active() {
        return;
    }
    let now = epoch_ms();
    let mut guard = match activity_ring().lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    };
    guard.record_gesture_at(direction, peer_host_id, detail, rule_name, now);
}

/// Records a screen crossing / control transition event when telemetry is active.
pub fn record_crossing(direction: &str, peer_host_id: Option<&str>, detail: String) {
    if !is_activity_capture_active() {
        return;
    }
    push_discrete_activity(InputActivitySummary {
        seq: 0,
        timestamp_ms: epoch_ms(),
        last_timestamp_ms: None,
        kind: "crossing".into(),
        direction: direction.to_owned(),
        peer_host_id: peer_host_id.map(str::to_owned),
        count: 1,
        dx: 0.0,
        dy: 0.0,
        source: None,
        raw_key: None,
        mapped_keys: Vec::new(),
        state: None,
        rule_name: None,
        foreground_app: None,
        detail: Some(detail),
    });
}

fn push_discrete_activity(mut item: InputActivitySummary) {
    let mut guard = match activity_ring().lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    };
    let seq = guard.next_seq;
    guard.next_seq = guard.next_seq.wrapping_add(1);
    item.seq = seq;
    if guard.entries.len() >= MAX_ACTIVITY_ENTRIES {
        guard.entries.pop_front();
    }
    guard.entries.push_back(item);
}

/// Returns up to `limit` aggregated input telemetry records with `seq > since_seq` (or latest
/// snapshot when `since_seq == 0`, including the latest coalesced bucket if still active).
pub fn query_activity(since_seq: u64, limit: usize) -> Vec<InputActivitySummary> {
    let max_items = if limit == 0 {
        120
    } else {
        limit.min(MAX_ACTIVITY_ENTRIES)
    };
    let guard = match activity_ring().lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    };
    let filtered: Vec<InputActivitySummary> = guard
        .entries
        .iter()
        .filter(|e| {
            // Re-emit the tail entry if it was updated via coalescing so counts stay live.
            e.seq > since_seq || (since_seq > 0 && e.seq == since_seq && e.count > 1)
        })
        .cloned()
        .collect();
    if filtered.len() > max_items {
        filtered[filtered.len() - max_items..].to_vec()
    } else {
        filtered
    }
}

struct MessageVisitor {
    message: String,
    fields: String,
}

impl Visit for MessageVisitor {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            let _ = write!(&mut self.message, "{value:?}");
        } else {
            if !self.fields.is_empty() {
                self.fields.push(' ');
            }
            let _ = write!(&mut self.fields, "{}={value:?}", field.name());
        }
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "message" {
            self.message.push_str(value);
        } else {
            if !self.fields.is_empty() {
                self.fields.push(' ');
            }
            let _ = write!(&mut self.fields, "{}={value}", field.name());
        }
    }
}

/// `tracing_subscriber::Layer` forwarding all tracing events into the in-memory ring buffer.
pub struct RingBufferLayer;

impl<S: Subscriber> Layer<S> for RingBufferLayer {
    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        let meta = event.metadata();
        let mut visitor = MessageVisitor {
            message: String::new(),
            fields: String::new(),
        };
        event.record(&mut visitor);
        let combined = match (visitor.message.is_empty(), visitor.fields.is_empty()) {
            (false, true) => visitor.message,
            (true, false) => visitor.fields,
            (false, false) => format!("{} ({})", visitor.message, visitor.fields),
            (true, true) => meta.name().to_owned(),
        };
        push_log(meta.level().as_str(), meta.target(), combined);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_buffer_preserves_monotonic_seq_and_filters_since_seq() {
        let before = query_logs(0, 3_000).last().map(|e| e.seq).unwrap_or(0);
        push_log("INFO", "rimless::test", "hello-1");
        push_log("WARN", "rimless::test", "hello-2");
        let after: Vec<_> = query_logs(before, 200)
            .into_iter()
            .filter(|e| e.target == "rimless::test")
            .collect();
        assert!(after.len() >= 2);
        let tail = &after[after.len() - 2..];
        assert_eq!(tail[0].message, "hello-1");
        assert_eq!(tail[1].message, "hello-2");
        assert!(tail[1].seq > tail[0].seq);
    }

    #[test]
    fn consecutive_identical_logs_coalesce_repeat_count() {
        let mut state = RingState {
            next_seq: 1,
            entries: VecDeque::new(),
        };
        let cat = infer_category("rimless::net::dedup", "peer timeout").to_owned();
        state.push(
            "WARN",
            "rimless::net::dedup",
            cat.clone(),
            None,
            "peer timeout".into(),
            1000,
        );
        state.push(
            "WARN",
            "rimless::net::dedup",
            cat.clone(),
            None,
            "peer timeout".into(),
            1200,
        );
        state.push(
            "WARN",
            "rimless::net::dedup",
            cat,
            None,
            "peer timeout".into(),
            1500,
        );
        assert_eq!(state.entries.len(), 1);
        assert_eq!(state.entries[0].repeat_count, 3);
        assert_eq!(state.entries[0].category, "network");
        assert_eq!(state.entries[0].last_timestamp_ms, Some(1500));
    }

    #[test]
    fn mouse_move_telemetry_coalesces_consecutive_motion_when_enabled() {
        let mut state = ActivityState {
            next_seq: 1,
            entries: VecDeque::new(),
        };
        state.record_mouse_move("outgoing", Some("win-1"), 4.0, -2.0, 1_000);
        state.record_mouse_move("outgoing", Some("win-1"), 6.0, -3.0, 1_050);
        state.record_mouse_move("outgoing", Some("win-1"), 2.0, 1.0, 1_120);
        assert_eq!(state.entries.len(), 1);
        assert_eq!(state.entries[0].count, 3);
        assert!((state.entries[0].dx - 12.0).abs() < 0.001);
        assert!((state.entries[0].dy - (-4.0)).abs() < 0.001);
        assert_eq!(state.entries[0].last_timestamp_ms, Some(1_120));
    }

    #[test]
    fn phased_gesture_telemetry_coalesces_single_swipe_and_separates_next_began() {
        let mut state = ActivityState {
            next_seq: 1,
            entries: VecDeque::new(),
        };
        state.record_gesture_at(
            "outgoing",
            Some("mac-2"),
            "SwipeProgress Horizontal (Began)".into(),
            None,
            1_000,
        );
        state.record_gesture_at(
            "outgoing",
            Some("mac-2"),
            "SwipeProgress Horizontal (Changed)".into(),
            None,
            1_016,
        );
        state.record_gesture_at(
            "outgoing",
            Some("mac-2"),
            "SwipeProgress Horizontal (Changed)".into(),
            None,
            1_032,
        );
        state.record_gesture_at(
            "outgoing",
            Some("mac-2"),
            "SwipeProgress Horizontal (Ended)".into(),
            None,
            1_060,
        );
        state.record_gesture_at(
            "outgoing",
            Some("mac-2"),
            "SwipeProgress Horizontal (Began)".into(),
            None,
            1_200,
        );
        assert_eq!(state.entries.len(), 2);
        assert_eq!(state.entries[0].count, 4);
        assert_eq!(
            state.entries[0].detail.as_deref(),
            Some("SwipeProgress Horizontal (Began → Ended)")
        );
        assert_eq!(state.entries[1].count, 1);
        assert_eq!(
            state.entries[1].detail.as_deref(),
            Some("SwipeProgress Horizontal (Began)")
        );
    }
}
