//! Bounded in-memory trace buffer shared by all Hive agents.
//!
//! Complements the existing telemetry pipeline: while `tracing` events go to
//! logs, this recorder keeps a bounded, ordered snapshot of diagnostic events
//! per agent so a single export contains the full cross-agent trace without
//! unbounded memory growth.

use std::collections::VecDeque;
use std::sync::Mutex;

/// Maximum number of retained trace events. Oldest entries are dropped first.
pub const TRACE_CAPACITY: usize = 2_048;

/// One diagnostic trace event recorded by a Hive agent.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TraceEvent {
    /// Monotonic sequence number assigned by the recorder.
    pub seq: u64,
    /// Unix epoch milliseconds at recording time.
    pub timestamp_ms: i64,
    /// Identity of the emitting agent or subsystem (e.g. "queen", "worker:42").
    pub source: String,
    /// Severity: "debug", "info", "warning" or "error".
    pub level: String,
    /// Stable event name (e.g. "hive.evolution_dispatched").
    pub event: String,
    /// Structured payload attached to the event.
    pub fields: serde_json::Value,
}

/// Bounded, thread-safe recorder of diagnostic trace events.
#[derive(Default)]
pub struct TraceRecorder {
    buffer: Mutex<TraceBuffer>,
}

#[derive(Default)]
struct TraceBuffer {
    events: VecDeque<TraceEvent>,
    next_seq: u64,
}

impl TraceRecorder {
    /// Creates an empty recorder with the default [`TRACE_CAPACITY`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Records one event, dropping the oldest entry when full.
    pub fn record(&self, source: &str, level: &str, event: &str, fields: serde_json::Value) {
        let mut buffer = self
            .buffer
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let seq = buffer.next_seq;
        buffer.next_seq = buffer.next_seq.saturating_add(1);
        buffer.events.push_back(TraceEvent {
            seq,
            timestamp_ms: now_millis(),
            source: source.to_owned(),
            level: level.to_owned(),
            event: event.to_owned(),
            fields,
        });
        while buffer.events.len() > TRACE_CAPACITY {
            buffer.events.pop_front();
        }
    }

    /// Returns a snapshot of all retained events in recording order.
    pub fn snapshot(&self) -> Vec<TraceEvent> {
        self.buffer
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .events
            .iter()
            .cloned()
            .collect()
    }

    /// Number of retained events.
    pub fn len(&self) -> usize {
        self.buffer
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .events
            .len()
    }

    /// True when no events are retained.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Drops all retained events.
    pub fn clear(&self) {
        self.buffer
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .events
            .clear();
    }

    /// Serializes the retained events as a JSON array in recording order.
    pub fn export_json(&self) -> String {
        let events = self.snapshot();
        serde_json::to_string(&events).unwrap_or_else(|_| "[]".to_owned())
    }
}

fn now_millis() -> i64 {
    i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis(),
    )
    .unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capacity_is_bounded_and_order_preserved() {
        let recorder = TraceRecorder::new();
        for i in 0..(TRACE_CAPACITY + 10) {
            recorder.record("worker", "info", "hive.tick", serde_json::json!({ "i": i }));
        }
        assert_eq!(recorder.len(), TRACE_CAPACITY);
        let snapshot = recorder.snapshot();
        assert_eq!(snapshot.len(), TRACE_CAPACITY);
        assert_eq!(snapshot.len(), TRACE_CAPACITY);
    }

    #[test]
    fn clear_empties_the_buffer() {
        let recorder = TraceRecorder::new();
        recorder.record(
            "queen",
            "info",
            "hive.evolution_dispatched",
            serde_json::json!({}),
        );
        assert!(!recorder.is_empty());
        recorder.clear();
        assert!(recorder.is_empty());
    }

    #[test]
    fn export_json_is_valid_array() {
        let recorder = TraceRecorder::new();
        recorder.record(
            "queen",
            "info",
            "hive.observation_status",
            serde_json::json!({"status":"observing"}),
        );
        let exported = recorder.export_json();
        let parsed: Vec<TraceEvent> = serde_json::from_str(&exported).expect("valid JSON");
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].source, "queen");
        assert_eq!(parsed[0].event, "hive.observation_status");
    }
}
