//! Read-only project usage projection from existing durable Core records.
//! No request envelopes, response text, estimates or credentials are loaded.
use std::collections::{HashMap, HashSet};

use serde_json::{json, Value};

const LIMIT: usize = 50_001;

#[derive(Debug)]
struct UsageRow {
    task: String,
    at: i64,
    input: u64,
    output: u64,
    cache: Option<u64>,
}

#[derive(Debug)]
struct RequestRow {
    task: String,
    at: i64,
    response_at: Option<i64>,
}

/// Each collection is independently bounded/optional: a failed usage query
/// must not discard the existing task summary or turn absent data into zero.
#[derive(Default)]
pub(super) struct HiveModelActivity {
    usage: Option<Vec<UsageRow>>,
    requests: Option<Vec<RequestRow>>,
    truncated: bool,
}

impl HiveModelActivity {
    pub(super) fn read(connection: &rusqlite::Connection, from: i64, to: i64) -> Self {
        let usage = read_usage(connection, from, to).ok();
        let requests = read_requests(connection, from, to).ok();
        let truncated = usage.as_ref().is_some_and(|rows| rows.len() == LIMIT)
            || requests.as_ref().is_some_and(|rows| rows.len() == LIMIT);
        Self {
            usage,
            requests,
            truncated,
        }
    }

    pub(super) fn project(
        &self,
        tasks: &HashMap<String, String>,
        project_id: &str,
        from: i64,
        to: i64,
        codex_turns: Option<u64>,
    ) -> Value {
        let belongs = |task: &str, at: i64| {
            (from..=to).contains(&at) && tasks.get(task).map(String::as_str) == Some(project_id)
        };
        let mut usage_samples = 0_u64;
        let mut cache_samples = 0_u64;
        let mut input = 0_u64;
        let mut output = 0_u64;
        let mut cache = 0_u64;
        for row in self
            .usage
            .iter()
            .flatten()
            .filter(|row| belongs(&row.task, row.at))
        {
            usage_samples = usage_samples.saturating_add(1);
            input = input.saturating_add(row.input);
            output = output.saturating_add(row.output);
            // Invalid cache evidence is unknown, not zero or a larger discount.
            if let Some(value) = row.cache.filter(|value| *value <= row.input) {
                cache_samples = cache_samples.saturating_add(1);
                cache = cache.saturating_add(value);
            }
        }
        let mut measured_requests = 0_u64;
        let mut latency_samples = 0_u64;
        let mut elapsed = 0_u128;
        for row in self
            .requests
            .iter()
            .flatten()
            .filter(|row| belongs(&row.task, row.at))
        {
            measured_requests = measured_requests.saturating_add(1);
            if let Some(duration) = row
                .response_at
                .and_then(|completed| completed.checked_sub(row.at))
                .and_then(|duration| u64::try_from(duration).ok())
            {
                elapsed = elapsed.saturating_add(u128::from(duration));
                latency_samples = latency_samples.saturating_add(1);
            }
        }
        let mean = elapsed
            .checked_div(u128::from(latency_samples))
            .and_then(|value| u64::try_from(value).ok());
        json!({
            "input_tokens": (usage_samples > 0).then_some(input),
            "output_tokens": (usage_samples > 0).then_some(output),
            "total_tokens": (usage_samples > 0).then_some(input.saturating_add(output)),
            // Cached input is a subset of input, never a third addend.
            "cached_input_tokens": (cache_samples > 0).then_some(cache),
            "usage_samples": (usage_samples > 0).then_some(usage_samples),
            "cache_samples": (usage_samples > 0).then_some(cache_samples),
            "model_requests": (measured_requests > 0).then_some(measured_requests),
            "mean_response_ms": mean,
            "latency_samples": (measured_requests > 0).then_some(latency_samples),
            "codex_logical_turns": codex_turns,
            "usage_available": self.usage.is_some(),
            "requests_available": self.requests.is_some(),
            "truncated": self.truncated
        })
    }
}

/// Read every append-only usage row once. Do not join model_requests here:
/// retry/sample request rows may share a ledger_id and multiply token totals.
fn read_usage(
    connection: &rusqlite::Connection,
    from: i64,
    to: i64,
) -> rusqlite::Result<Vec<UsageRow>> {
    let mut statement = connection.prepare_cached(
        "SELECT ledger.task_id, usage.recorded_at, usage.actual_prompt_tokens,
                usage.actual_completion_tokens, usage.cache_read_input_tokens
         FROM context_ledger_usage AS usage
         JOIN context_ledger AS ledger ON ledger.id=usage.ledger_id
         WHERE usage.route_scope IN ('hive','hive_fallback')
           AND usage.recorded_at>=?1 AND usage.recorded_at<=?2
         ORDER BY usage.recorded_at DESC, usage.rowid DESC LIMIT ?3",
    )?;
    let rows = statement.query_map(rusqlite::params![from, to, LIMIT as i64], |row| {
        Ok(UsageRow {
            task: row.get(0)?,
            at: row.get(1)?,
            input: row.get(2)?,
            output: row.get(3)?,
            cache: row.get(4)?,
        })
    })?;
    rows.collect()
}

/// A scoped dispatch marker is a recorded Core request, not a count of the
/// gateway's hidden HTTP retries. model_responses.request_id is UNIQUE.
fn read_requests(
    connection: &rusqlite::Connection,
    from: i64,
    to: i64,
) -> rusqlite::Result<Vec<RequestRow>> {
    let mut statement = connection.prepare_cached(
        "SELECT ledger.task_id, request.dispatch_at,
                CASE WHEN response.status='complete' THEN response.completed_at ELSE NULL END
         FROM model_requests AS request
         JOIN context_ledger AS ledger ON ledger.id=request.ledger_id
         LEFT JOIN model_responses AS response ON response.request_id=request.request_id
         WHERE request.dispatch_scope='hive'
           AND request.dispatch_at>=?1 AND request.dispatch_at<=?2
         ORDER BY request.dispatch_at DESC, request.request_id DESC LIMIT ?3",
    )?;
    let rows = statement.query_map(rusqlite::params![from, to, LIMIT as i64], |row| {
        Ok(RequestRow {
            task: row.get(0)?,
            at: row.get(1)?,
            response_at: row.get(2)?,
        })
    })?;
    rows.collect()
}

/// Only a successful, fenced app-server acknowledgement is a logical turn.
/// Duplicate event copies for the same assignment revision never add a turn.
pub(super) fn codex_turn_count(
    events: &[evohime_local_storage::EventRecord],
    tasks: &HashMap<String, String>,
    project_id: &str,
    from: i64,
    to: i64,
) -> Option<u64> {
    let mut turns = HashSet::new();
    for event in events
        .iter()
        .filter(|event| event.event_type == "hive.codex.turn_acknowledged")
    {
        let Ok(at) = chrono::DateTime::parse_from_rfc3339(&event.created_at) else {
            continue;
        };
        if !(from..=to).contains(&at.timestamp_millis()) {
            continue;
        }
        let Some(body) = super::hive_event_body(&event.payload) else {
            continue;
        };
        let Some(revision) = body
            .get("assignment_revision")
            .and_then(Value::as_u64)
            .filter(|v| *v > 0)
        else {
            continue;
        };
        let task = body
            .get("parent_task_id")
            .and_then(Value::as_str)
            .unwrap_or(&event.task_id);
        if tasks.get(task).map(String::as_str) == Some(project_id) {
            turns.insert((event.task_id.as_str(), revision));
        }
    }
    (!turns.is_empty()).then_some(turns.len() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actual_usage_and_request_attempts_remain_separate_by_project_and_period() {
        let connection = rusqlite::Connection::open_in_memory().unwrap();
        connection.execute_batch(
            "CREATE TABLE context_ledger(id TEXT PRIMARY KEY, task_id TEXT);
             CREATE TABLE context_ledger_usage(ledger_id TEXT, recorded_at INTEGER,
               actual_prompt_tokens INTEGER, actual_completion_tokens INTEGER,
               cache_read_input_tokens INTEGER, route_scope TEXT);
             CREATE TABLE model_requests(request_id TEXT PRIMARY KEY, ledger_id TEXT,
               dispatch_at INTEGER, dispatch_scope TEXT);
             CREATE TABLE model_responses(request_id TEXT UNIQUE, status TEXT, completed_at INTEGER);
             INSERT INTO context_ledger VALUES ('a','parent-a'),('b','child-a'),('c','other-b'),('d','unknown');
             INSERT INTO context_ledger_usage VALUES
               ('a',100,20,5,10,'hive'),('b',200,40,9,NULL,'hive_fallback'),
               ('b',300,50,10,60,'hive'),('c',200,999,999,999,'hive'),
               ('d',200,999,999,999,'hive'),('a',200,999,999,999,'chat'),
               ('a',500,999,999,999,'hive');
             INSERT INTO model_requests VALUES
               ('req-a-1','a',100,'hive'),('req-a-retry','a',110,'hive'),
               ('req-b','b',200,'hive'),('req-other','c',200,'hive'),
               ('req-chat','a',200,'chat'),('req-unknown','d',200,'hive'),
               ('req-future','a',500,'hive'),('req-not-sent','a',NULL,'hive');
             INSERT INTO model_responses VALUES
               ('req-a-1','failed',106),('req-a-retry','complete',140),
               ('req-b','complete',250),('req-other','complete',300);"
        ).unwrap();
        let tasks = HashMap::from([
            ("parent-a".to_owned(), "project-a".to_owned()),
            ("child-a".to_owned(), "project-a".to_owned()),
            ("other-b".to_owned(), "project-b".to_owned()),
        ]);
        let model = HiveModelActivity::read(&connection, 0, 400);
        let all = model.project(&tasks, "project-a", 0, 400, None);
        assert_eq!(all["model_requests"], 3);
        assert_eq!(all["usage_samples"], 3);
        assert_eq!(all["cache_samples"], 1);
        assert_eq!(all["input_tokens"], 110);
        assert_eq!(all["output_tokens"], 24);
        assert_eq!(all["total_tokens"], 134);
        assert_eq!(all["cached_input_tokens"], 10);
        assert_eq!(all["latency_samples"], 2);
        assert_eq!(all["mean_response_ms"], 40);
        assert!(all["codex_logical_turns"].is_null());
        let later = model.project(&tasks, "project-a", 150, 400, Some(2));
        assert_eq!(later["model_requests"], 1);
        assert_eq!(later["input_tokens"], 90);
        assert!(later["cached_input_tokens"].is_null());
        assert_eq!(later["mean_response_ms"], 50);
        assert_eq!(later["codex_logical_turns"], 2);
        let absent = model.project(&tasks, "project-z", 0, 400, None);
        for key in [
            "input_tokens",
            "output_tokens",
            "cached_input_tokens",
            "total_tokens",
            "model_requests",
            "mean_response_ms",
        ] {
            assert!(absent[key].is_null());
        }
    }

    #[test]
    fn codex_turns_are_scoped_and_deduplicated_by_assignment_revision() {
        let event = |task: &str, revision: u64, parent: Option<&str>, date: &str| {
            let mut payload = json!({"assignment_revision":revision});
            if let Some(parent) = parent {
                payload["parent_task_id"] = json!(parent);
            }
            evohime_local_storage::EventRecord {
                sequence_id: revision as i64,
                task_id: task.to_owned(),
                event_type: "hive.codex.turn_acknowledged".into(),
                payload: serde_json::to_vec(&payload).unwrap(),
                created_at: date.into(),
            }
        };
        let tasks = HashMap::from([
            ("parent".to_owned(), "a".to_owned()),
            ("child".to_owned(), "a".to_owned()),
            ("other".to_owned(), "b".to_owned()),
        ]);
        let now = "1970-01-01T00:00:01.000Z";
        let events = vec![
            event("parent", 3, None, now),
            event("parent", 3, None, now),
            event("parent", 6, None, now),
            event("child", 3, None, now),
            event("parent:delivery-review-1", 3, Some("parent"), now),
            event("other", 3, None, now),
            event("unmapped", 3, None, now),
            event("parent", 9, None, "1970-01-01T00:00:05.000Z"),
        ];
        assert_eq!(codex_turn_count(&events, &tasks, "a", 0, 2000), Some(4));
        assert_eq!(codex_turn_count(&events, &tasks, "b", 0, 2000), Some(1));
        assert_eq!(codex_turn_count(&events, &tasks, "a", 2001, 4000), None);
        assert_eq!(codex_turn_count(&events, &tasks, "a", 4001, 6000), Some(1));
    }

    #[test]
    fn unavailable_tables_never_become_zero_usage() {
        let connection = rusqlite::Connection::open_in_memory().unwrap();
        let model = HiveModelActivity::read(&connection, 0, 400);
        let view = model.project(&HashMap::new(), "none", 0, 400, None);
        assert_eq!(view["usage_available"], false);
        assert_eq!(view["requests_available"], false);
        assert!(view["input_tokens"].is_null());
        assert!(view["model_requests"].is_null());
        assert!(view["mean_response_ms"].is_null());
    }
}
