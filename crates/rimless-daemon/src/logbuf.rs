use std::collections::VecDeque;
use std::fmt::Write as _;
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use tracing::field::{Field, Visit};
use tracing::{Event, Subscriber};
use tracing_subscriber::layer::{Context, Layer};

use crate::ipc::LogEntrySummary;

const MAX_LOG_ENTRIES: usize = 500;

struct RingState {
    next_seq: u64,
    entries: VecDeque<LogEntrySummary>,
}

static GLOBAL_LOGS: OnceLock<Mutex<RingState>> = OnceLock::new();

fn ring() -> &'static Mutex<RingState> {
    GLOBAL_LOGS.get_or_init(|| {
        Mutex::new(RingState {
            next_seq: 1,
            entries: VecDeque::with_capacity(MAX_LOG_ENTRIES),
        })
    })
}

fn epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Appends a structured log record into the global in-memory ring buffer exposed to the UI
/// and `rimless logs`. Free-form log messages are excluded from public reports.
pub fn push_log(level: &str, target: &str, message: impl Into<String>) {
    let mut guard = match ring().lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    };
    let seq = guard.next_seq;
    guard.next_seq = guard.next_seq.wrapping_add(1);
    if guard.entries.len() >= MAX_LOG_ENTRIES {
        guard.entries.pop_front();
    }
    guard.entries.push_back(LogEntrySummary {
        seq,
        timestamp_ms: epoch_ms(),
        level: level.to_owned(),
        target: target.to_owned(),
        message: message.into(),
    });
}

/// Returns up to `limit` log entries with `entry.seq > since_seq` in chronological order.
pub fn query_logs(since_seq: u64, limit: usize) -> Vec<LogEntrySummary> {
    let max_items = if limit == 0 {
        200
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
        let before = query_logs(0, 500).last().map(|e| e.seq).unwrap_or(0);
        push_log("INFO", "rimless::test", "hello-1");
        push_log("WARN", "rimless::test", "hello-2");
        let after = query_logs(before, 50);
        assert!(after.len() >= 2);
        let tail = &after[after.len() - 2..];
        assert_eq!(tail[0].message, "hello-1");
        assert_eq!(tail[1].message, "hello-2");
        assert!(tail[1].seq > tail[0].seq);
    }
}
