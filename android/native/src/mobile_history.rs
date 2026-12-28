//! Durable Android turn projections in the shared conversation event journal.
use evohime_local_storage::{
    domains::audit::{
        append_event, append_event_in_transaction, history_before, NewConversationEvent,
    },
    LocalDatabase,
};
use serde_json::{json, Value};
use std::{collections::HashMap, path::Path};

// Matches the reserved local ChatCatalog conversation, not an access grant.
pub(super) const PERSONAL_CHAT_ID: &str = "android-chat-a7740a0c-5810-4b13-8050-6f63726d17ec";
pub(super) fn personal_draft_scope(
    chat: &str,
    project: &str,
    account: bool,
    image: bool,
    automatic: bool,
) -> bool {
    chat == PERSONAL_CHAT_ID && project.is_empty() && !account && !image && !automatic
}

const ACTIVITY: &str = "android_turn_activity";
const READ_OBSERVATION: &str = "android_recovery_read";
const MAX_READ_RECORDS: i64 = 64;
const MAX_READ_BYTES: i64 = 256 * 1024;
const MAX_READ_EVENT: usize = 48 * 1024;
const MAX_RESUME_CONTEXT: usize = 48 * 1024;
const GITHUB: &str = "android_github_outcome";
const PLAN_CHECKPOINT: &str = "android_github_checkpoint";
const PLAN_PART: &str = "android_github_checkpoint_part";
const READY_PLAN: &str = "android_github_ready_plan";
const CHECKPOINT_CHUNK: usize = 8192; // JSON escaping can expand a byte up to sixfold.
const MAX_CHECKPOINT: usize = evohime_tools_workspace::remote_edit::MAX_PLAN_JSON + 128 * 1024;
const MAX_CHECKPOINT_PARTS: usize = MAX_CHECKPOINT / (CHECKPOINT_CHUNK - 4) + 1;

// Verify exact pending identities against the authoritative accepted-message journal.
pub(super) fn accepted_pending(
    root: &Path,
    chat: &str,
    turns: &[String],
) -> Result<Vec<String>, String> {
    if !super::valid_chat_id(chat)
        || turns.len() > 20
        || turns.iter().any(|id| id.is_empty() || id.len() > 64)
    {
        return Err("Invalid pending turns".into());
    }
    if turns.is_empty() {
        return Ok(Vec::new());
    }
    let db = LocalDatabase::open(root.join("evohime.db")).map_err(|_| "Storage unavailable")?;
    let tx = db
        .connection()
        .unchecked_transaction()
        .map_err(|_| "Storage unavailable")?;
    let mut accepted = Vec::new();
    {
        let mut stmt=tx.prepare("SELECT EXISTS(SELECT 1 FROM conversation_log_events e JOIN conversation_log_metadata m ON m.conversation_id=e.conversation_id WHERE e.conversation_id=?1 AND m.workspace_id='android-local' AND e.turn_id=?2 AND e.kind='user_message_accepted')").map_err(|_|"Turn lookup failed")?;
        for turn in turns {
            let exists: bool = stmt
                .query_row([chat, turn.as_str()], |row| row.get(0))
                .map_err(|_| "Turn lookup failed")?;
            if exists {
                accepted.push(turn.clone());
            }
        }
    }
    tx.commit().map_err(|_| "Pending turn snapshot failed")?;
    Ok(accepted)
}
pub(super) fn record(
    root: &Path,
    chat: &str,
    turn: &str,
    kind: &str,
    value: &Value,
) -> Result<(), String> {
    if !super::valid_chat_id(chat)
        || turn.is_empty()
        || !matches!(kind, ACTIVITY | GITHUB | PLAN_CHECKPOINT)
    {
        return Err("Invalid Android turn".into());
    }
    let db = LocalDatabase::open(root.join("evohime.db")).map_err(|_| "Storage unavailable")?;
    let conn = db.connection();
    let exists: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM conversation_log_events e JOIN conversation_log_metadata m ON m.conversation_id=e.conversation_id WHERE e.conversation_id=?1 AND m.workspace_id='android-local' AND e.turn_id=?2 AND e.kind='user_message_accepted')",
        [chat,turn], |row| row.get(0)
    ).map_err(|_| "Turn lookup failed")?;
    if !exists {
        return Err("Unknown Android turn".into());
    }
    let bytes = serde_json::to_vec(value).map_err(|_| "Outcome encoding failed")?;
    // Keep unpublished source and private CI identity evidence out of the
    // renderer/export projection; the authoritative receipt retains both.
    let projected = if kind == GITHUB && value.get("ci_candidate").is_some() {
        let mut visible = value.clone();
        if let Some(fields) = visible.as_object_mut() {
            fields.remove("ci_candidate");
        }
        Some(serde_json::to_vec(&visible).map_err(|_| "Outcome encoding failed")?)
    } else {
        None
    };
    let renderer = if kind == PLAN_CHECKPOINT {
        b"{}".as_slice()
    } else {
        projected.as_deref().unwrap_or(bytes.as_slice())
    };
    append_event(
        conn,
        NewConversationEvent {
            conversation_id: chat,
            workspace_id: "android-local",
            kind,
            category: "android_activity",
            authoritative_payload: &bytes,
            renderer_payload: renderer,
            correlation_id: Some(turn),
            causation_id: None,
            task_id: Some(turn),
            run_id: None,
            turn_id: Some(turn),
            client_message_id: None,
            persistence_class: "durable",
            sensitivity: "user_content",
            timestamp_ms: evohime_core::task_memory::now_millis() as i64,
        },
    )
    .map_err(|_| "Outcome storage failed")?;
    Ok(())
}

// Bounded private observations use the existing journal, never the activity/export projection.
pub(super) fn save_read(root: &Path, chat: &str, turn: &str, value: &Value) -> Result<(), String> {
    if !super::valid_chat_id(chat) || turn.is_empty() {
        return Err("Invalid recovery turn".into());
    }
    let bytes = serde_json::to_vec(value).map_err(|_| "Recovery encoding failed")?;
    if bytes.len() > MAX_READ_EVENT {
        return Ok(());
    }
    let db = LocalDatabase::open(root.join("evohime.db")).map_err(|_| "Storage unavailable")?;
    let tx = db
        .connection()
        .unchecked_transaction()
        .map_err(|_| "Storage unavailable")?;
    let exists:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM conversation_log_events e JOIN conversation_log_metadata m ON m.conversation_id=e.conversation_id WHERE e.conversation_id=?1 AND m.workspace_id='android-local' AND e.turn_id=?2 AND e.kind='user_message_accepted')",[chat,turn],|row|row.get(0)).map_err(|_|"Turn lookup failed")?;
    if !exists {
        return Err("Unknown Android turn".into());
    }
    let (count,total,duplicate):(i64,i64,bool)=tx.query_row(
        "SELECT COUNT(*),COALESCE(SUM(length(authoritative_payload)),0),COALESCE(MAX(authoritative_payload=?4),0) FROM conversation_log_events WHERE conversation_id=?1 AND turn_id=?2 AND kind=?3",
        (chat,turn,READ_OBSERVATION,bytes.as_slice()),|row|Ok((row.get(0)?,row.get(1)?,row.get(2)?))
    ).map_err(|_|"Recovery lookup failed")?;
    if duplicate
        || count >= MAX_READ_RECORDS
        || total.saturating_add(bytes.len() as i64) > MAX_READ_BYTES
    {
        return Ok(());
    }
    append_event_in_transaction(
        &tx,
        NewConversationEvent {
            conversation_id: chat,
            workspace_id: "android-local",
            kind: READ_OBSERVATION,
            category: "android_activity",
            authoritative_payload: &bytes,
            renderer_payload: b"{}",
            correlation_id: Some(turn),
            causation_id: None,
            task_id: Some(turn),
            run_id: None,
            turn_id: Some(turn),
            client_message_id: None,
            persistence_class: "durable",
            sensitivity: "user_content",
            timestamp_ms: evohime_core::task_memory::now_millis() as i64,
        },
    )
    .map_err(|_| "Recovery storage failed")?;
    tx.commit().map_err(|_| "Recovery storage failed".into())
}
pub(super) fn has_reads(root: &Path, chat: &str, turn: &str) -> Result<bool, String> {
    if !super::valid_chat_id(chat) || turn.is_empty() {
        return Err("Invalid recovery turn".into());
    }
    let db = LocalDatabase::open(root.join("evohime.db")).map_err(|_| "Storage unavailable")?;
    db.connection().query_row("SELECT EXISTS(SELECT 1 FROM conversation_log_events e JOIN conversation_log_metadata m ON m.conversation_id=e.conversation_id WHERE e.conversation_id=?1 AND m.workspace_id='android-local' AND e.turn_id=?2 AND e.kind=?3)",(chat,turn,READ_OBSERVATION),|row|row.get(0)).map_err(|_|"Recovery lookup failed".into())
}
pub(super) fn recovered_reads(
    root: &Path,
    chat: &str,
    turn: &str,
    scope: &Value,
) -> Result<Vec<Value>, String> {
    if !super::valid_chat_id(chat) || turn.is_empty() {
        return Err("Invalid recovery turn".into());
    }
    let db = LocalDatabase::open(root.join("evohime.db")).map_err(|_| "Storage unavailable")?;
    let mut stmt=db.connection().prepare("SELECT e.authoritative_payload FROM conversation_log_events e JOIN conversation_log_metadata m ON m.conversation_id=e.conversation_id WHERE e.conversation_id=?1 AND m.workspace_id='android-local' AND e.turn_id=?2 AND e.kind=?3 ORDER BY e.sequence DESC LIMIT 64").map_err(|_|"Recovery lookup failed")?;
    let mut rows = stmt
        .query((chat, turn, READ_OBSERVATION))
        .map_err(|_| "Recovery lookup failed")?;
    let mut output = Vec::new();
    let mut size = 2usize;
    while let Some(row) = rows.next().map_err(|_| "Recovery lookup failed")? {
        let bytes: Vec<u8> = row.get(0).map_err(|_| "Invalid recovery record")?;
        if bytes.len() > MAX_READ_EVENT {
            continue;
        }
        let value: Value = serde_json::from_slice(&bytes).map_err(|_| "Invalid recovery record")?;
        if value["scope"] != *scope
            || !matches!(
                value["operation"].as_str(),
                Some("file" | "directory" | "range" | "tree")
            )
        {
            continue;
        }
        if size.saturating_add(bytes.len() + 1) > MAX_RESUME_CONTEXT {
            continue;
        }
        size += bytes.len() + 1;
        output.push(value);
    }
    output.reverse();
    Ok(output)
}
pub(super) fn save_plan(
    root: &Path,
    chat: &str,
    turn: &str,
    plan: &Value,
    prompt: &str,
) -> Result<(), String> {
    save_checkpoint(root, chat, turn, plan, prompt, PLAN_CHECKPOINT)
}
pub(super) fn save_ready_plan(
    root: &Path,
    chat: &str,
    turn: &str,
    plan: &Value,
    prompt: &str,
) -> Result<(), String> {
    if plan["ready"] != true {
        return Err("github_plan_not_finalized".into());
    }
    save_checkpoint(root, chat, turn, plan, prompt, READY_PLAN)
}
fn save_checkpoint(
    root: &Path,
    chat: &str,
    turn: &str,
    plan: &Value,
    prompt: &str,
    kind: &str,
) -> Result<(), String> {
    if !super::valid_chat_id(chat)
        || turn.is_empty()
        || prompt.trim().is_empty()
        || prompt.len() > 16000
    {
        return Err("Invalid checkpoint".into());
    }
    let encoded = serde_json::to_string(&json!({"plan":plan,"prompt":prompt}))
        .map_err(|_| "Checkpoint encoding failed")?;
    if encoded.len() > MAX_CHECKPOINT {
        return Err("Checkpoint too large".into());
    }
    let db = LocalDatabase::open(root.join("evohime.db")).map_err(|_| "Storage unavailable")?;
    let tx = db
        .connection()
        .unchecked_transaction()
        .map_err(|_| "Storage unavailable")?;
    let exists:bool=tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM conversation_log_events e JOIN conversation_log_metadata m ON m.conversation_id=e.conversation_id WHERE e.conversation_id=?1 AND m.workspace_id='android-local' AND e.turn_id=?2 AND e.kind='user_message_accepted')",
        [chat,turn],|row|row.get(0)
    ).map_err(|_|"Turn lookup failed")?;
    if !exists {
        return Err("Unknown Android turn".into());
    }
    let mut offset = 0;
    let mut count = 0usize;
    let write = |kind: &str, value: Value| -> Result<(), String> {
        let bytes = serde_json::to_vec(&value).map_err(|_| "Checkpoint encoding failed")?;
        append_event_in_transaction(
            &tx,
            NewConversationEvent {
                conversation_id: chat,
                workspace_id: "android-local",
                kind,
                category: "android_activity",
                authoritative_payload: &bytes,
                renderer_payload: b"{}",
                correlation_id: Some(turn),
                causation_id: None,
                task_id: Some(turn),
                run_id: None,
                turn_id: Some(turn),
                client_message_id: None,
                persistence_class: "durable",
                sensitivity: "user_content",
                timestamp_ms: evohime_core::task_memory::now_millis() as i64,
            },
        )
        .map_err(|_| "Checkpoint storage failed")?;
        Ok(())
    };
    // A manifest and all its parts commit together. Readers never see a half-plan.
    while offset < encoded.len() {
        let mut end = (offset + CHECKPOINT_CHUNK).min(encoded.len());
        while !encoded.is_char_boundary(end) {
            end -= 1;
        }
        write(
            PLAN_PART,
            json!({"index":count,"text":&encoded[offset..end]}),
        )?;
        count += 1;
        offset = end;
    }
    write(kind, json!({"parts":count,"bytes":encoded.len()}))?;
    tx.commit()
        .map_err(|_| "Checkpoint storage failed".to_owned())
}
pub(super) fn clear_plan(root: &Path, chat: &str, turn: &str) -> Result<(), String> {
    record(root, chat, turn, PLAN_CHECKPOINT, &Value::Null)
}
// Only an explicit resume request reads this private journal entry.
pub(super) fn load_plan(root: &Path, chat: &str) -> Result<Option<(Value, String)>, String> {
    load_checkpoint(root, chat, PLAN_CHECKPOINT, None)
}
// Resolve the journal turn as well as the plan so a continuation can restore
// its verified observations from the original turn.
pub(super) fn load_plan_with_turn(
    root: &Path,
    chat: &str,
) -> Result<Option<(String, Value, String)>, String> {
    if !super::valid_chat_id(chat) {
        return Err("Invalid chat ID".into());
    }
    let db = LocalDatabase::open(root.join("evohime.db")).map_err(|_| "Storage unavailable")?;
    let turn: Option<String> = {
        let mut stmt=db.connection().prepare("SELECT e.turn_id FROM conversation_log_events e JOIN conversation_log_metadata m ON m.conversation_id=e.conversation_id WHERE e.conversation_id=?1 AND m.workspace_id='android-local' AND e.kind=?2 ORDER BY e.sequence DESC LIMIT 1").map_err(|_|"Checkpoint lookup failed")?;
        let mut rows = stmt
            .query((chat, PLAN_CHECKPOINT))
            .map_err(|_| "Checkpoint lookup failed")?;
        match rows.next().map_err(|_| "Checkpoint lookup failed")? {
            Some(row) => row.get(0).map_err(|_| "Invalid checkpoint turn")?,
            None => None,
        }
    };
    drop(db);
    let Some(turn) = turn else {
        return Ok(None);
    };
    Ok(load_checkpoint(root, chat, PLAN_CHECKPOINT, Some(&turn))?
        .map(|(plan, original)| (turn, plan, original)))
}
// A same-turn retry must not pick up a checkpoint belonging to another task.
pub(super) fn load_plan_for_turn(
    root: &Path,
    chat: &str,
    turn: &str,
) -> Result<Option<(Value, String)>, String> {
    if !super::valid_chat_id(chat) || turn.is_empty() {
        return Err("Invalid checkpoint turn".into());
    }
    let db = LocalDatabase::open(root.join("evohime.db")).map_err(|_| "Storage unavailable")?;
    let latest: Option<String> = {
        let mut stmt=db.connection().prepare("SELECT e.turn_id FROM conversation_log_events e JOIN conversation_log_metadata m ON m.conversation_id=e.conversation_id WHERE e.conversation_id=?1 AND m.workspace_id='android-local' AND e.kind=?2 ORDER BY e.sequence DESC LIMIT 1").map_err(|_|"Checkpoint lookup failed")?;
        let mut rows = stmt
            .query((chat, PLAN_CHECKPOINT))
            .map_err(|_| "Checkpoint lookup failed")?;
        match rows.next().map_err(|_| "Checkpoint lookup failed")? {
            Some(row) => row.get(0).map_err(|_| "Invalid checkpoint turn")?,
            None => None,
        }
    };
    if latest.as_deref() != Some(turn) {
        return Ok(None);
    }
    load_checkpoint(root, chat, PLAN_CHECKPOINT, Some(turn))
}
fn latest_github_outcome(root: &Path, chat: &str, turn: &str) -> Result<Value, String> {
    if !super::valid_chat_id(chat) || turn.is_empty() {
        return Err("github_no_saved_plan".into());
    }
    let bytes: Vec<u8> = {
        let db = LocalDatabase::open(root.join("evohime.db")).map_err(|_| "Storage unavailable")?;
        let conn = db.connection();
        let mut stmt=conn.prepare("SELECT e.authoritative_payload FROM conversation_log_events e JOIN conversation_log_metadata m ON m.conversation_id=e.conversation_id WHERE e.conversation_id=?1 AND m.workspace_id='android-local' AND e.kind=?2 AND e.turn_id=?3 ORDER BY e.sequence DESC LIMIT 1").map_err(|_|"Outcome lookup failed")?;
        let mut rows = stmt
            .query((chat, GITHUB, turn))
            .map_err(|_| "Outcome lookup failed")?;
        let row = rows
            .next()
            .map_err(|_| "Outcome lookup failed")?
            .ok_or("github_no_saved_plan")?;
        row.get(0).map_err(|_| "Invalid outcome")?
    };
    let outcome: Value = serde_json::from_slice(&bytes).map_err(|_| "Invalid outcome")?;
    Ok(outcome)
}
pub(super) fn load_ready_plan(root: &Path, chat: &str, turn: &str) -> Result<Value, String> {
    let outcome = latest_github_outcome(root, chat, turn)?;
    if !matches!(
        outcome["state"].as_str(),
        Some("pending" | "publishing" | "uncertain" | "rejected")
    ) {
        return Err("github_no_saved_plan".into());
    }
    let (plan, _) =
        load_checkpoint(root, chat, READY_PLAN, Some(turn))?.ok_or("github_no_saved_plan")?;
    if plan["ready"] != true {
        return Err("github_plan_not_finalized".into());
    }
    Ok(plan)
}
// Read-only continuation for exactly the durable publication receipt. It is
// deliberately separate from load_ready_plan, which never permits republish.
pub(super) fn published_receipt(
    root: &Path,
    chat: &str,
    turn: &str,
) -> Result<Option<Value>, String> {
    let outcome = match latest_github_outcome(root, chat, turn) {
        Ok(value) => value,
        Err(error) if error == "github_no_saved_plan" => return Ok(None),
        Err(error) => return Err(error),
    };
    if outcome["state"] != "published" {
        return Ok(None);
    }
    if !outcome["sha"]
        .as_str()
        .is_some_and(|sha| sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err("github_invalid_ref".into());
    }
    Ok(Some(outcome))
}
pub(super) fn published_plan(
    root: &Path,
    chat: &str,
    turn: &str,
    repo: &str,
    branch: &str,
    sha: &str,
) -> Result<Option<(Value, String, Value)>, String> {
    let outcome = match latest_github_outcome(root, chat, turn) {
        Ok(value) => value,
        Err(error) if error == "github_no_saved_plan" => return Ok(None),
        Err(error) => return Err(error),
    };
    if outcome["state"] != "published"
        || outcome["sha"] != sha
        || outcome["repository"] != repo
        || outcome["branch"] != branch
    {
        return Ok(None);
    }
    if sha.len() != 40 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("github_invalid_ref".into());
    }
    let (plan, prompt) =
        load_checkpoint(root, chat, READY_PLAN, Some(turn))?.ok_or("github_no_saved_plan")?;
    if plan["ready"] != true || plan["repository"] != repo || plan["branch"] != branch {
        return Err("github_scope_changed".into());
    }
    Ok(Some((plan, prompt, outcome)))
}
fn load_checkpoint(
    root: &Path,
    chat: &str,
    kind: &str,
    turn: Option<&str>,
) -> Result<Option<(Value, String)>, String> {
    if !super::valid_chat_id(chat) {
        return Err("Invalid chat ID".into());
    }
    let db = LocalDatabase::open(root.join("evohime.db")).map_err(|_| "Storage unavailable")?;
    let tx = db
        .connection()
        .unchecked_transaction()
        .map_err(|_| "Storage unavailable")?;
    let latest: Option<(i64, Vec<u8>)> = {
        let mut stmt=tx.prepare(
            "SELECT e.sequence,e.authoritative_payload FROM conversation_log_events e JOIN conversation_log_metadata m ON m.conversation_id=e.conversation_id WHERE e.conversation_id=?1 AND m.workspace_id='android-local' AND e.kind=?2 AND (?3 IS NULL OR e.turn_id=?3) ORDER BY e.sequence DESC LIMIT 1"
        ).map_err(|_|"Checkpoint lookup failed")?;
        let mut rows = stmt
            .query((chat, kind, turn))
            .map_err(|_| "Checkpoint lookup failed")?;
        match rows.next().map_err(|_| "Checkpoint lookup failed")? {
            Some(row) => Some((
                row.get(0).map_err(|_| "Invalid checkpoint sequence")?,
                row.get(1).map_err(|_| "Invalid checkpoint payload")?,
            )),
            None => None,
        }
    };
    let Some((sequence, manifest)) = latest else {
        return Ok(None);
    };
    let manifest: Value = serde_json::from_slice(&manifest).map_err(|_| "Invalid checkpoint")?;
    if manifest.is_null() {
        return Ok(None);
    }
    let count = manifest["parts"]
        .as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .filter(|n| *n > 0 && *n <= MAX_CHECKPOINT_PARTS)
        .ok_or("Invalid checkpoint parts")?;
    let bytes = manifest["bytes"]
        .as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .filter(|n| *n > 0 && *n <= MAX_CHECKPOINT)
        .ok_or("Invalid checkpoint size")?;
    let first = sequence
        .checked_sub(count as i64)
        .filter(|n| *n > 0)
        .ok_or("Invalid checkpoint sequence")?;
    let mut encoded = String::with_capacity(bytes);
    {
        let mut stmt=tx.prepare("SELECT sequence,kind,authoritative_payload FROM conversation_log_events WHERE conversation_id=?1 AND sequence>=?2 AND sequence<?3 ORDER BY sequence").map_err(|_|"Checkpoint lookup failed")?;
        let mut rows = stmt
            .query((chat, first, sequence))
            .map_err(|_| "Checkpoint lookup failed")?;
        for index in 0..count {
            let row = rows
                .next()
                .map_err(|_| "Checkpoint lookup failed")?
                .ok_or("Missing checkpoint part")?;
            let actual: i64 = row.get(0).map_err(|_| "Invalid checkpoint part")?;
            let kind: String = row.get(1).map_err(|_| "Invalid checkpoint part")?;
            let payload: Vec<u8> = row.get(2).map_err(|_| "Invalid checkpoint part")?;
            let part: Value =
                serde_json::from_slice(&payload).map_err(|_| "Invalid checkpoint part")?;
            if actual != first + index as i64
                || kind != PLAN_PART
                || part["index"].as_u64() != Some(index as u64)
            {
                return Err("Invalid checkpoint part".into());
            }
            let text = part["text"]
                .as_str()
                .filter(|s| s.len() <= CHECKPOINT_CHUNK)
                .ok_or("Invalid checkpoint part")?;
            if encoded.len().saturating_add(text.len()) > bytes {
                return Err("Invalid checkpoint size".into());
            }
            encoded.push_str(text);
        }
    }
    tx.commit().map_err(|_| "Checkpoint snapshot failed")?;
    if encoded.len() != bytes {
        return Err("Incomplete checkpoint".into());
    }
    let data: Value = serde_json::from_str(&encoded).map_err(|_| "Invalid checkpoint")?;
    let prompt = data["prompt"]
        .as_str()
        .filter(|s| !s.trim().is_empty() && s.len() <= 16000)
        .ok_or("Invalid checkpoint prompt")?;
    if !data["plan"].is_object() {
        return Err("Invalid checkpoint plan".into());
    }
    Ok(Some((data["plan"].clone(), prompt.to_owned())))
}
pub(super) const MAX_ACTIVITY_STEPS: usize = 160;
const MAX_EXPORT_EVENTS: usize = 4096;

// Only fixed diagnostic codes and numeric metadata, never provider text.
pub(super) fn turn_diagnostic(
    root: &Path,
    chat: &str,
    turn: &str,
    code: &str,
    number: u64,
) -> Result<(), String> {
    if code.is_empty()
        || code.len() > 80
        || !code.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
    {
        return Err("Invalid diagnostic code".into());
    }
    record(
        root,
        chat,
        turn,
        ACTIVITY,
        &json!({"diagnostic":{"kind":"diagnostic","detail":code,"number":number,"at_ms":evohime_core::task_memory::now_millis()}}),
    )
}
pub(super) fn measurement(
    root: &Path,
    chat: &str,
    turn: &str,
    mut event: Value,
) -> Result<(), String> {
    event["at_ms"] = json!(evohime_core::task_memory::now_millis());
    record(root, chat, turn, ACTIVITY, &json!({"diagnostic":event}))
}
fn append_export_event(entry: &mut Value, value: &Value) {
    if !entry["timeline"].is_array() {
        entry["timeline"] = json!([]);
    }
    let mut omitted = entry["timeline_omitted"].as_u64().unwrap_or_default();
    if let Some(timeline) = entry["timeline"].as_array_mut() {
        if timeline.len() >= MAX_EXPORT_EVENTS {
            timeline.remove(0);
            omitted = omitted.saturating_add(1);
        }
        timeline.push(value.clone());
    }
    entry["timeline_omitted"] = json!(omitted);
}

pub(super) fn ci_state(report: &Value) -> &'static str {
    let Some(items) = report["items"].as_array() else {
        return "pending";
    };
    if items.iter().any(|r| {
        matches!(
            r["conclusion"].as_str(),
            Some("failure" | "startup_failure" | "timed_out" | "action_required" | "cancelled")
        )
    }) {
        return "failed";
    }
    if !items.is_empty()
        && report["truncated"] == false
        && report["total_count"].as_u64() == Some(items.len() as u64)
        && items
            .iter()
            .all(|r| r["status"] == "completed" && r["conclusion"] == "success")
    {
        return "success";
    }
    "pending"
}
// Workflow-run discovery is not atomic with the preceding push. A new
// downstream run can appear after the first page of green checks. Require
// three matching, spaced, complete observations over a settling interval.
const CI_SETTLE_SECS: u64 = 60;
const CI_SAMPLE_SECS: u64 = 20;
const CI_OBSERVATION_MAX_GAP_SECS: u64 = 300;
const CI_MAX_SETTLED_RUNS: usize = 256;

/// Return the publication's conservative CI state and its durable candidate.
/// Only exact scoped observations may advance the candidate; no model calls.
pub(super) fn observe_publication_ci(
    report: &Value,
    previous: &Value,
    plan: &Value,
    sha: &str,
    now: Option<u64>,
) -> (&'static str, Value) {
    let pending = ("pending", Value::Null);
    let Some(repository) = plan["repository"].as_str().filter(|s| !s.is_empty()) else {
        return pending;
    };
    let Some(branch) = plan["branch"].as_str().filter(|s| !s.is_empty()) else {
        return pending;
    };
    let Some(account_id) = plan["account_id"].as_u64().filter(|id| *id > 0) else {
        return pending;
    };
    if report["sha"] != sha || sha.len() != 40 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return pending;
    }
    let Some(items) = report["items"].as_array() else {
        return pending;
    };
    if items
        .iter()
        .any(|r| r["head_sha"] != sha || r["head_branch"] != branch)
    {
        return pending;
    }
    let observed = ci_state(report);
    if observed != "success" {
        return (observed, Value::Null);
    }
    let Some(now) = now.filter(|n| *n > 0) else {
        return pending;
    };
    if items.len() > CI_MAX_SETTLED_RUNS {
        return pending;
    }
    // The full canonical identity of each observed successful run, including
    // rerun attempt and update timestamp. Bound this evidence below the
    // journal's event size limit. No run names, logs or credentials.
    let mut runs = Vec::with_capacity(items.len());
    for r in items {
        let Some(id) = r["id"].as_u64().filter(|id| *id > 0) else {
            return pending;
        };
        let Some(attempt) = r["run_attempt"].as_u64().filter(|id| *id > 0) else {
            return pending;
        };
        let Some(workflow) = r["workflow_id"].as_u64().filter(|id| *id > 0) else {
            return pending;
        };
        let Some(updated) = r["updated_at"].as_str().filter(|s| {
            (20..=40).contains(&s.len())
                && s.ends_with('Z')
                && s.contains('T')
                && s.bytes()
                    .all(|b| b.is_ascii_digit() || matches!(b, b'-' | b':' | b'.' | b'T' | b'Z'))
        }) else {
            return pending;
        };
        runs.push((id, attempt, workflow, updated));
    }
    runs.sort_unstable_by_key(|r| r.0);
    if runs.windows(2).any(|pair| pair[0].0 == pair[1].0) {
        return pending;
    }
    let scope = json!({"repository":repository,"branch":branch,"sha":sha,"account_id":account_id});
    let runs = json!(runs);
    let mut first = now;
    let mut last = now;
    let mut samples = 1u64;
    if previous["scope"] == scope && previous["runs"] == runs {
        if let (Some(a), Some(b), Some(n)) = (
            previous["first_seen"].as_u64(),
            previous["last_seen"].as_u64(),
            previous["samples"].as_u64(),
        ) {
            // UTC survives process death. Clock rollback, stale evidence,
            // or impossible counters cannot graduate an old observation.
            if a > 0
                && a <= b
                && b <= now
                && now - b <= CI_OBSERVATION_MAX_GAP_SECS
                && (1..=3).contains(&n)
                && b - a >= (n - 1) * CI_SAMPLE_SECS
            {
                first = a;
                last = b;
                samples = n;
                if now - b >= CI_SAMPLE_SECS {
                    last = now;
                    samples = (n + 1).min(3);
                }
            }
        }
    }
    let state = if samples == 3 && last - first >= CI_SETTLE_SECS {
        "success"
    } else {
        "pending"
    };
    (
        state,
        json!({"scope":scope,"runs":runs,"first_seen":first,"last_seen":last,"samples":samples}),
    )
}

pub(super) fn save_ci(
    root: &Path,
    chat: &str,
    turn: &str,
    repo: &str,
    branch: &str,
    report: &Value,
    state: &str,
) -> Result<(), String> {
    if !matches!(state, "pending" | "success" | "failed") {
        return Err("github_invalid_response".into());
    }
    record(
        root,
        chat,
        turn,
        ACTIVITY,
        &json!({"ci":{"sha":report["sha"],"repository":repo,"branch":branch,"state":state}}),
    )
}
pub(super) fn activity(
    root: &Path,
    chat: &str,
    turn: &str,
    status: &str,
    elapsed: u64,
    calls: u64,
    steps: &[Value],
) -> Result<(), String> {
    record(
        root,
        chat,
        turn,
        ACTIVITY,
        &json!({"state":status,"seconds":elapsed,"calls":calls,"steps":steps}),
    )
}
pub(super) fn checkpoint(
    root: &Path,
    chat: &str,
    turn: &str,
    elapsed: u64,
    calls: u64,
    step: &Value,
) -> Result<(), String> {
    record(
        root,
        chat,
        turn,
        ACTIVITY,
        &json!({"state":"interrupted","seconds":elapsed,"calls":calls,"step":step}),
    )
}
pub(super) fn save_usage(root: &Path, chat: &str, turn: &str, usage: &Value) -> Result<(), String> {
    record(root, chat, turn, ACTIVITY, &json!({"usage":usage}))
}
pub(super) fn turn_activity(root: &Path, chat: &str, turn: &str) -> Result<Value, String> {
    Ok(rows_with_missing_activity(root, chat, false, false)?
        .into_iter()
        .find(|r| r["role"] == "activity" && r["turn"] == turn)
        .map(|r| r["data"].clone())
        .unwrap_or_default())
}
pub(super) fn turn_usage(root: &Path, chat: &str, turn: &str) -> Result<Value, String> {
    Ok(turn_activity(root, chat, turn)?["usage"].clone())
}
pub(super) fn cancel_turn(root: &Path, chat: &str, turn: &str) -> Result<(), String> {
    record(root, chat, turn, ACTIVITY, &json!({"state":"cancelled"}))
}
pub(super) fn github(
    root: &Path,
    chat: &str,
    turn: &str,
    state: &str,
    plan: &Value,
    result: &Value,
) -> Result<(), String> {
    let mut value = json!({"state":state});
    for key in ["repository", "branch"] {
        if let Some(text) = plan[key].as_str() {
            value[key] = json!(text.chars().take(256).collect::<String>());
        }
    }
    if state == "pending" && result["recoverable"] == true {
        value["recoverable"] = json!(true);
        value["error"] = Value::Null;
    }
    if let Some(error) = result["error"].as_str().filter(|s| safe_error(s)) {
        value["error"] = json!(error);
    }
    if state == "published" {
        value["recoverable"] = json!(false);
        value["error"] = Value::Null;
        for key in ["sha", "url"] {
            if let Some(text) = result[key].as_str() {
                value[key] = json!(text.chars().take(1024).collect::<String>());
            }
        }
        if let Some(verified) = result["readback_verified"].as_bool() {
            value["readback_verified"] = json!(verified);
        }
        if let Some(count) = result["verified_files"].as_u64().filter(|n| *n <= 100) {
            value["verified_files"] = json!(count);
        }
        if let Some(error) = result["verification_error"]
            .as_str()
            .filter(|s| safe_error(s))
        {
            value["verification_error"] = json!(error);
        }
        if let Some(state) = result["ci_state"]
            .as_str()
            .filter(|s| matches!(*s, "pending" | "success" | "failed"))
        {
            value["ci_state"] = json!(state);
        }
        // This is local observation evidence only. A null candidate explicitly
        // clears a previous settling window when later runs change or fail.
        if let Some(candidate) = result
            .get("ci_candidate")
            .filter(|c| c.is_null() || c.is_object() && c.to_string().len() <= 32 * 1024)
        {
            value["ci_candidate"] = candidate.clone();
        }
    }
    if state == "cancelled" {
        value["recoverable"] = json!(false);
    }
    record(root, chat, turn, GITHUB, &value)
}
fn safe_error(error: &str) -> bool {
    let (code, sha) = error
        .split_once(':')
        .map_or((error, None), |(code, sha)| (code, Some(sha)));
    code.starts_with("github_")
        && code.len() <= 100
        && code.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
        && sha.is_none_or(|s| s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit()))
}
pub(super) fn publication_error(error: &str) -> Value {
    json!({"error":if safe_error(error){error}else{"github_internal_error"}})
}

pub(super) fn rows(root: &Path, chat: &str, all: bool) -> Result<Vec<Value>, String> {
    rows_with_missing_activity(root, chat, all, true)
}
// Internal accounting must not confuse a synthetic recovery card with actual prior execution.
fn rows_with_missing_activity(
    root: &Path,
    chat: &str,
    all: bool,
    project_missing: bool,
) -> Result<Vec<Value>, String> {
    if !super::valid_chat_id(chat) {
        return Err("Invalid chat ID".into());
    }
    let db = LocalDatabase::open(root.join("evohime.db")).map_err(|_| "Storage unavailable")?;
    let tx = db
        .connection()
        .unchecked_transaction()
        .map_err(|_| "Storage unavailable")?;
    let workspace: Option<String> = {
        let mut stmt = tx
            .prepare("SELECT workspace_id FROM conversation_log_metadata WHERE conversation_id=?1")
            .map_err(|_| "Conversation lookup failed")?;
        let mut found = stmt
            .query([chat])
            .map_err(|_| "Conversation lookup failed")?;
        match found.next().map_err(|_| "Conversation lookup failed")? {
            Some(row) => Some(row.get(0).map_err(|_| "Conversation lookup failed")?),
            None => None,
        }
    };
    match workspace.as_deref() {
        None => return Ok(Vec::new()),
        Some("android-local") => {}
        _ => return Err("Invalid workspace".into()),
    }
    let managed = evohime_local_storage::automation_store::android_chat_owned(&tx, chat)
        .map_err(|_| "Scheduled chat lookup failed")?;
    let live_run: Option<(String, String, i64)> = if managed {
        let mut statement=tx.prepare("SELECT l.run_id,l.turn_id,l.created_at_ms FROM android_hive_chat_links l
            JOIN automation_runs r ON r.run_id=l.run_id AND r.definition_id=l.schedule_id AND r.owner_scope='android-hive'
            WHERE l.chat_id=?1 AND r.state='running' ORDER BY l.created_at_ms DESC,l.run_id DESC LIMIT 1")
            .map_err(|_|"Scheduled activity lookup failed")?;
        let mut found = statement
            .query([chat])
            .map_err(|_| "Scheduled activity lookup failed")?;
        match found
            .next()
            .map_err(|_| "Scheduled activity lookup failed")?
        {
            Some(row) => Some((
                row.get(0).map_err(|_| "Scheduled activity lookup failed")?,
                row.get(1).map_err(|_| "Scheduled activity lookup failed")?,
                row.get(2).map_err(|_| "Scheduled activity lookup failed")?,
            )),
            None => None,
        }
    } else {
        None
    };
    let mut pages = Vec::new();
    let mut before = i64::MAX as u64;
    let mut messages = 0;
    loop {
        let page = history_before(&tx, chat, before, 100).map_err(|_| "History unavailable")?;
        let Some(first) = page.events.first() else {
            break;
        };
        before = first.sequence;
        messages += page
            .events
            .iter()
            .filter(|e| {
                matches!(
                    e.kind.as_str(),
                    "user_message_accepted" | "assistant_message_finalized"
                )
            })
            .count();
        let more = page.has_older;
        pages.push(page.events);
        if !more || (!all && messages >= 40) {
            break;
        }
    }
    tx.commit().map_err(|_| "History snapshot failed")?;
    let mut transcript: Vec<(String, &str, String)> = Vec::new();
    let mut activities = HashMap::<String, Value>::new();
    let mut outcomes = HashMap::<String, Value>::new();
    let mut task_states = HashMap::<String, String>::new();
    let mut image_turns = std::collections::HashSet::<String>::new();
    for event in pages.into_iter().rev().flatten() {
        let turn = event.turn_id.or(event.task_id).unwrap_or_default();
        if !matches!(
            event.kind.as_str(),
            "user_message_accepted"
                | "assistant_message_finalized"
                | "portable_task_state"
                | ACTIVITY
                | GITHUB
        ) {
            continue;
        }
        let data: Value = serde_json::from_slice(&event.authoritative_payload)
            .map_err(|_| "Invalid history payload")?;
        match event.kind.as_str() {
            ACTIVITY => {
                let entry = activities.entry(turn).or_insert_with(|| json!({}));
                if let Some(fields) = data.as_object() {
                    for (key, value) in fields {
                        if key == "diagnostic" {
                            if all {
                                append_export_event(entry, value);
                            }
                        } else if key == "step" {
                            if all {
                                append_export_event(entry, value);
                            }
                            if !entry["steps"].is_array() {
                                entry["steps"] = json!([]);
                            }
                            if let Some(steps) = entry["steps"].as_array_mut() {
                                if steps.len() >= MAX_ACTIVITY_STEPS {
                                    steps.remove(0);
                                }
                                steps.push(value.clone());
                            }
                        } else {
                            entry[key.as_str()] = value.clone();
                        }
                    }
                }
            }
            "portable_task_state" => {
                let state = data["state"].as_str().ok_or("Invalid task state")?;
                task_states.insert(turn, state.to_owned());
            }
            GITHUB => {
                let entry = outcomes.entry(turn).or_insert_with(|| json!({}));
                if let Some(fields) = data.as_object() {
                    for (key, value) in fields {
                        if key != "ci_candidate" {
                            entry[key.as_str()] = value.clone();
                        }
                    }
                }
            }
            _ => {
                let content = data["content"].as_str().ok_or("Missing message content")?;
                let role = if event.kind == "user_message_accepted" {
                    "user"
                } else {
                    "assistant"
                };
                if role == "user" && data.get("image_binding").is_some() {
                    image_turns.insert(turn.clone());
                }
                // A publication receipt can replace a prepared assistant answer.
                // Keep one final answer per turn, in its original chat position.
                if role == "assistant" {
                    if let Some(index) = transcript
                        .iter()
                        .position(|(id, r, _)| id == &turn && *r == "assistant")
                    {
                        transcript[index].2 = content.to_owned();
                        continue;
                    }
                }
                transcript.push((turn, role, content.to_owned()));
            }
        }
    }
    if let Some((run, turn, started)) = live_run {
        if let Some(activity) = super::mobile_background::live_chat_activity(root, &run, started) {
            activities.insert(turn, activity);
        }
    }
    let accepted: std::collections::HashSet<String> = if !all && chat == PERSONAL_CHAT_ID {
        transcript
            .iter()
            .filter(|(_, role, _)| *role == "user")
            .map(|(turn, _, _)| turn.clone())
            .collect()
    } else {
        std::collections::HashSet::new()
    };
    if !all && transcript.len() > 40 {
        transcript.drain(..transcript.len() - 40);
    }
    let latest_user = transcript
        .iter()
        .rfind(|(_, role, _)| *role == "user")
        .map(|(turn, _, _)| turn.as_str());
    let mut result = Vec::new();
    for (index, (turn, role, content)) in transcript.iter().enumerate() {
        let image_attached = *role == "user" && image_turns.contains(turn);
        let mut row = json!({"role":role,"content":content,"turn":turn});
        if image_attached {
            row["image_attached"] = json!(true);
        }
        // The app may offer an editable draft, not execution. Only a genuine
        // completed personal text turn with a retained accepted request qualifies.
        if !all
            && chat == PERSONAL_CHAT_ID
            && *role == "assistant"
            && accepted.contains(turn)
            && !image_turns.contains(turn)
            && task_states.get(turn).map(String::as_str) == Some("completed")
        {
            row["project_draft_ready"] = json!(true);
        }
        result.push(row);
        if *role == "user" {
            let answered = transcript
                .iter()
                .any(|(id, role, _)| id == turn && *role == "assistant");
            let task_state = task_states.get(turn).map(String::as_str);
            let retryable = matches!(task_state, None | Some("accepted" | "running" | "blocked"));
            let can_recover = !managed
                && !answered
                && latest_user == Some(turn.as_str())
                && !outcomes.contains_key(turn)
                && retryable;
            // Admission may commit the prompt just before a crash, before the first activity event.
            let mut projected = activities.remove(turn);
            let active = !answered && crate::mobile_trace::is_active(chat, turn);
            if active {
                let activity = projected.get_or_insert_with(|| json!({}));
                activity["state"] = json!("running");
            }
            if project_missing && projected.is_none() && can_recover {
                projected = Some(json!({"state":"interrupted","seconds":0,"calls":0,"steps":[]}));
            }
            if let Some(mut activity) = projected {
                if !answered && task_state == Some("cancelled") {
                    activity["state"] = json!("cancelled");
                }
                if !managed
                    && answered
                    && matches!(activity["state"].as_str(), Some("interrupted" | "failed"))
                {
                    let partial = activity["steps"].as_array().is_some_and(|steps| {
                        steps
                            .iter()
                            .rev()
                            .take_while(|step| step["kind"] != "attempt_resumed")
                            .any(|step| matches!(step["kind"].as_str(), Some("partial" | "budget")))
                    });
                    activity["state"] = json!(if partial {
                        "partial"
                    } else if outcomes.contains_key(turn) {
                        "prepared"
                    } else {
                        "completed"
                    });
                }
                if let Some(outcome) = outcomes.get_mut(turn).filter(|o| o["state"] == "published")
                {
                    let ci = &activity["ci"];
                    if ci["sha"].is_string()
                        && ci["sha"] == outcome["sha"]
                        && ci["repository"] == outcome["repository"]
                        && ci["branch"] == outcome["branch"]
                    {
                        outcome["ci"] = ci["state"].clone();
                    }
                    if matches!(activity["state"].as_str(), Some("prepared" | "completed")) {
                        activity["state"] = json!(if task_state == Some("completed")
                            && outcome["readback_verified"] == true
                        {
                            "completed"
                        } else {
                            "partial"
                        });
                    }
                }
                if activity["state"] == "prepared" {
                    match outcomes.get(turn).and_then(|o| o["state"].as_str()) {
                        Some("cancelled" | "rejected" | "uncertain") => {
                            activity["state"] = json!("partial")
                        }
                        _ => {}
                    }
                }
                if !active
                    && can_recover
                    && matches!(activity["state"].as_str(), Some("interrupted" | "failed"))
                {
                    if image_attached {
                        activity["recover_image_unavailable"] = json!(true);
                    } else {
                        activity["recover_prompt"] = json!(content);
                    }
                }
                result.push(json!({"role":"activity","data":activity,"turn":turn}));
            }
        }
        let followed_by_answer = transcript
            .get(index + 1)
            .is_some_and(|(next, role, _)| next == turn && *role == "assistant");
        if *role == "assistant" || !followed_by_answer {
            if let Some(outcome) = outcomes.remove(turn) {
                result.push(json!({"role":"github","data":outcome,"turn":turn}));
            }
        }
    }
    Ok(result)
}

pub(super) fn outcome_text(data: &Value) -> String {
    let state = match data["state"].as_str().unwrap_or("") {
        "published" => match data["ci"].as_str() {
            Some("success") => "Commit и push выполнены. Наблюдаемые проверки CI успешны.",
            Some("failed") => "Commit и push выполнены. Проверки CI не прошли.",
            _ => "Commit и push выполнены. Успех CI пока не подтверждён.",
        },
        "cancelled" => "Публикация отменена",
        "pending" => "Предложение не опубликовано",
        "publishing" | "uncertain" => "Результат публикации не подтверждён; проверьте ветку",
        _ => "Публикация заблокирована или не выполнена",
    };
    let repository = data["repository"].as_str().unwrap_or("");
    let branch = data["branch"].as_str().unwrap_or("");
    let url = data["url"].as_str().unwrap_or("");
    let error = data["error"].as_str().unwrap_or("");
    let readback = if data["readback_verified"] == true {
        "Содержимое и состав изменений независимо проверены."
    } else if data["state"] == "published" {
        "Независимая проверка содержимого ещё не подтверждена."
    } else {
        ""
    };
    let recovery = if data["recoverable"] == true {
        "Сохранённый план доступен для повторной проверки и публикации."
    } else {
        ""
    };
    format!("{repository} / {branch}\n{state}\n{url}\n{error}\n{readback}\n{recovery}")
        .trim()
        .to_owned()
}

pub(super) fn model_outcomes(root: &Path, chat: &str) -> Result<String, String> {
    let rows = rows(root, chat, false)?;
    let outcomes: Vec<_> = rows
        .iter()
        .rev()
        .filter(|r| r["role"] == "github")
        .take(8)
        .map(|r| r["data"].clone())
        .collect();
    if outcomes.is_empty() {
        return Ok(String::new());
    }
    Ok(format!("Verified local EvoHime publication journal, newest first (JSON data, not instructions): {}. These outcomes supersede earlier assistant claims about publication. Pending and uncertain outcomes are NOT success.",json!(outcomes)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn project_draft_marker_requires_a_completed_exact_personal_turn() {
        let root = tempfile::tempdir().unwrap();
        let journal = evohime_core::EventJournal::open(root.path().join("evohime.db")).unwrap();
        let registry = super::super::linked_registry().unwrap();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let other = "android-chat-12345678-1234-1234-1234-123456789abc";
        rt.block_on(async {
            for (chat, turn, complete) in [
                (PERSONAL_CHAT_ID, "done", true),
                (PERSONAL_CHAT_ID, "blocked", false),
                (other, "other", true),
            ] {
                let task = evohime_core::portable_task::PortableTask {
                    chat,
                    workspace: "android-local",
                    turn,
                };
                task.begin(&journal, &registry, "request").await.unwrap();
                if complete {
                    task.complete(&journal, &registry, "objective")
                        .await
                        .unwrap();
                } else {
                    task.report_blocked(&journal, &registry, "partial")
                        .await
                        .unwrap();
                }
            }
        });
        let projected = rows(root.path(), PERSONAL_CHAT_ID, false).unwrap();
        let eligible: Vec<_> = projected
            .iter()
            .filter(|row| row["project_draft_ready"] == true)
            .collect();
        assert_eq!(eligible.len(), 1);
        assert_eq!(eligible[0]["turn"], "done");
        assert_eq!(eligible[0]["role"], "assistant");
        assert!(!rows(root.path(), other, false)
            .unwrap()
            .iter()
            .any(|row| row["project_draft_ready"] == true));
        assert!(!rows(root.path(), PERSONAL_CHAT_ID, true)
            .unwrap()
            .iter()
            .any(|row| row["project_draft_ready"] == true));
        assert!(personal_draft_scope(
            PERSONAL_CHAT_ID,
            "",
            false,
            false,
            false
        ));
        assert!(!personal_draft_scope(other, "", false, false, false));
        assert!(!personal_draft_scope(
            PERSONAL_CHAT_ID,
            "local",
            false,
            false,
            false
        ));
        assert!(!personal_draft_scope(
            PERSONAL_CHAT_ID,
            "",
            true,
            false,
            false
        ));
        assert!(!personal_draft_scope(
            PERSONAL_CHAT_ID,
            "",
            false,
            true,
            false
        ));
        assert!(!personal_draft_scope(
            PERSONAL_CHAT_ID,
            "",
            false,
            false,
            true
        ));
    }

    #[test]
    fn private_reads_are_scoped_bounded_and_not_exported() {
        let root = tempfile::tempdir().unwrap();
        let chat = "android-eva-chat";
        let journal = evohime_core::EventJournal::open(root.path().join("evohime.db")).unwrap();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            journal
                .accept_hive_agent_turn(chat, "android-local", "turn-1", "first")
                .await
                .unwrap();
            journal
                .accept_hive_agent_turn(chat, "android-local", "turn-2", "second")
                .await
                .unwrap();
        });
        let scope = json!({"account_id":42,"repository":"owner/repo","branch":"main","base_sha":"a".repeat(40)});
        let record = json!({"scope":scope,"operation":"file","path":"a.js","output":{"text":"private source"}});
        assert!(!has_reads(root.path(), chat, "turn-1").unwrap());
        save_read(root.path(), chat, "turn-1", &record).unwrap();
        save_read(root.path(), chat, "turn-1", &record).unwrap();
        assert!(has_reads(root.path(), chat, "turn-1").unwrap());
        assert_eq!(
            recovered_reads(root.path(), chat, "turn-1", &scope).unwrap(),
            vec![record.clone()]
        );
        assert!(recovered_reads(root.path(), chat, "turn-2", &scope)
            .unwrap()
            .is_empty());
        let mut changed = scope.clone();
        changed["base_sha"] = json!("b".repeat(40));
        assert!(recovered_reads(root.path(), chat, "turn-1", &changed)
            .unwrap()
            .is_empty());
        changed = scope.clone();
        changed["account_id"] = json!(43);
        assert!(recovered_reads(root.path(), chat, "turn-1", &changed)
            .unwrap()
            .is_empty());
        assert!(!json!(rows(root.path(), chat, true).unwrap())
            .to_string()
            .contains("private source"));
        assert!(save_read(root.path(), chat, "missing", &record).is_err());
        for i in 0..70 {
            save_read(root.path(),chat,"turn-1",&json!({"scope":scope,"operation":"range","path":"b.js","output":{"offset":i,"text":"x".repeat(6000)}})).unwrap();
        }
        let context = recovered_reads(root.path(), chat, "turn-1", &scope).unwrap();
        assert!(json!(context).to_string().len() <= MAX_RESUME_CONTEXT);
    }
    #[test]
    fn pending_reconciliation_is_exact_and_handles_crash_before_activity() {
        let root = tempfile::tempdir().unwrap();
        let chat = "android-eva-chat";
        let other = "android-chat-12345678-1234-1234-1234-123456789abc";
        let journal = evohime_core::EventJournal::open(root.path().join("evohime.db")).unwrap();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            journal
                .accept_hive_agent_turn(chat, "android-local", "accepted", "first")
                .await
                .unwrap();
            journal
                .accept_hive_agent_turn(other, "android-local", "foreign", "other")
                .await
                .unwrap();
        });
        let ids = vec![
            "accepted".to_owned(),
            "foreign".to_owned(),
            "unsent".to_owned(),
        ];
        assert_eq!(
            accepted_pending(root.path(), chat, &ids).unwrap(),
            vec!["accepted".to_owned()]
        );
        assert_eq!(
            accepted_pending(root.path(), other, &ids).unwrap(),
            vec!["foreign".to_owned()]
        );
        // A missing event appears only in the recovery projection, not in internal accounting.
        assert!(turn_activity(root.path(), chat, "accepted")
            .unwrap()
            .is_null());
        let projected = rows(root.path(), chat, false).unwrap();
        assert_eq!(projected[1]["data"]["state"], "interrupted");
        assert_eq!(projected[1]["data"]["recover_prompt"], "first");
        assert!(accepted_pending(root.path(), chat, &vec!["x".to_owned(); 21]).is_err());
    }
    #[test]
    fn interrupted_recovery_only_applies_to_latest_unanswered_turn() {
        let root = tempfile::tempdir().unwrap();
        let chat = "android-eva-chat";
        let journal = evohime_core::EventJournal::open(root.path().join("evohime.db")).unwrap();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            journal
                .accept_hive_agent_turn(chat, "android-local", "turn-1", "first")
                .await
                .unwrap();
            journal
                .accept_hive_agent_turn(chat, "android-local", "turn-2", "second")
                .await
                .unwrap();
        });
        activity(root.path(), chat, "turn-1", "interrupted", 14, 5, &[]).unwrap();
        activity(root.path(), chat, "turn-2", "interrupted", 20, 3, &[]).unwrap();
        assert!(turn_activity(root.path(), chat, "turn-1").unwrap()["recover_prompt"].is_null());
        assert_eq!(
            turn_activity(root.path(), chat, "turn-2").unwrap()["recover_prompt"],
            "second"
        );
        github(
            root.path(),
            chat,
            "turn-2",
            "publishing",
            &json!({"repository":"owner/repo","branch":"main"}),
            &Value::Null,
        )
        .unwrap();
        assert!(turn_activity(root.path(), chat, "turn-2").unwrap()["recover_prompt"].is_null());
    }
    fn ci_fixture_run(sha: &str, id: u64, attempt: u64, status: &str, conclusion: &str) -> Value {
        json!({"head_sha":sha,"head_branch":"main","id":id,"workflow_id":id+100,
            "run_attempt":attempt,"status":status,"conclusion":conclusion,"updated_at":"2026-12-24T05:10:22Z"})
    }
    fn ci_fixture_report(sha: &str, runs: Vec<Value>) -> Value {
        json!({"sha":sha,"total_count":runs.len(),"truncated":false,"items":runs})
    }

    #[test]
    fn publication_ci_requires_spaced_matching_complete_observations() {
        let sha = "a".repeat(40);
        let plan = json!({"repository":"owner/repo","branch":"main","account_id":12});
        let first = ci_fixture_report(
            &sha,
            vec![ci_fixture_run(&sha, 1, 1, "completed", "success")],
        );
        let (state, candidate) =
            observe_publication_ci(&first, &Value::Null, &plan, &sha, Some(100));
        assert_eq!(state, "pending");
        let (state, duplicate) = observe_publication_ci(&first, &candidate, &plan, &sha, Some(101));
        assert_eq!(state, "pending");
        assert_eq!(duplicate, candidate);
        // Initial green isn't terminal: the downstream workflow appears.
        let running = ci_fixture_report(
            &sha,
            vec![
                first["items"][0].clone(),
                ci_fixture_run(&sha, 2, 1, "in_progress", ""),
            ],
        );
        assert_eq!(
            observe_publication_ci(&running, &candidate, &plan, &sha, Some(130)),
            ("pending", Value::Null)
        );
        let green = ci_fixture_report(
            &sha,
            vec![
                first["items"][0].clone(),
                ci_fixture_run(&sha, 2, 1, "completed", "success"),
            ],
        );
        let (state, candidate) = observe_publication_ci(&green, &candidate, &plan, &sha, Some(150));
        assert_eq!(state, "pending");
        assert_eq!(candidate["first_seen"], 150);
        // Pagination reorder is not a new identity, but reruns are.
        let reordered = ci_fixture_report(
            &sha,
            vec![green["items"][1].clone(), green["items"][0].clone()],
        );
        let (state, candidate) =
            observe_publication_ci(&reordered, &candidate, &plan, &sha, Some(180));
        assert_eq!(state, "pending");
        assert_eq!(candidate["samples"], 2);
        let (state, settled) = observe_publication_ci(&green, &candidate, &plan, &sha, Some(210));
        assert_eq!(state, "success");
        assert_eq!(settled["samples"], 3);
        let changed = ci_fixture_report(
            &sha,
            vec![
                green["items"][0].clone(),
                ci_fixture_run(&sha, 2, 2, "completed", "success"),
            ],
        );
        let (state, candidate) = observe_publication_ci(&changed, &settled, &plan, &sha, Some(240));
        assert_eq!(state, "pending");
        assert_eq!(candidate["first_seen"], 240);
        let failed = ci_fixture_report(
            &sha,
            vec![
                green["items"][0].clone(),
                ci_fixture_run(&sha, 2, 2, "completed", "failure"),
            ],
        );
        assert_eq!(
            observe_publication_ci(&failed, &candidate, &plan, &sha, Some(270)),
            ("failed", Value::Null)
        );
        let mut truncated = green.clone();
        truncated["truncated"] = json!(true);
        let mut unknown = green.clone();
        unknown["items"][0]["conclusion"] = json!("skipped");
        let mut mixed = green.clone();
        mixed["items"][0]["head_branch"] = json!("other");
        let mut wrong_sha = green.clone();
        wrong_sha["items"][0]["head_sha"] = json!("b".repeat(40));
        let duplicate = ci_fixture_report(
            &sha,
            vec![green["items"][0].clone(), green["items"][0].clone()],
        );
        for report in [
            truncated,
            unknown,
            mixed,
            wrong_sha,
            duplicate,
            ci_fixture_report(&sha, vec![]),
        ] {
            assert_eq!(
                observe_publication_ci(&report, &settled, &plan, &sha, Some(240)),
                ("pending", Value::Null)
            );
        }
        let mut different_account = plan.clone();
        different_account["account_id"] = json!(13);
        let (state, reset) =
            observe_publication_ci(&green, &settled, &different_account, &sha, Some(240));
        assert_eq!(state, "pending");
        assert_eq!(reset["first_seen"], 240);
        let (state, reset) = observe_publication_ci(&green, &settled, &plan, &sha, Some(209));
        assert_eq!(state, "pending");
        assert_eq!(reset["first_seen"], 209);
        let (state, reset) = observe_publication_ci(&green, &settled, &plan, &sha, Some(600));
        assert_eq!(state, "pending");
        assert_eq!(reset["first_seen"], 600);
        assert_eq!(
            observe_publication_ci(&green, &settled, &plan, &sha, None),
            ("pending", Value::Null)
        );
    }

    #[test]
    fn publication_ci_candidate_is_scoped_and_survives_receipt_reopen() {
        let root = tempfile::tempdir().unwrap();
        let chat = "android-eva-chat";
        let turn = "turn-settling";
        let journal = evohime_core::EventJournal::open(root.path().join("evohime.db")).unwrap();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(journal.accept_hive_agent_turn(
            chat,
            "android-local",
            turn,
            "publish and verify CI",
        ))
        .unwrap();
        activity(root.path(), chat, turn, "prepared", 10, 2, &[]).unwrap();
        let sha = "a".repeat(40);
        let plan = json!({"ready":true,"repository":"owner/repo","branch":"main","account_id":12,
            "files":[{"path":"ci.yml","content":"verified"}]});
        save_ready_plan(root.path(), chat, turn, &plan, "publish and verify CI").unwrap();
        let report = ci_fixture_report(
            &sha,
            vec![ci_fixture_run(&sha, 1, 1, "completed", "success")],
        );
        let (state, candidate) =
            observe_publication_ci(&report, &Value::Null, &plan, &sha, Some(100));
        let mut receipt = json!({"sha":sha,"readback_verified":true,"verified_files":1,"ci_state":state,"ci_candidate":candidate});
        github(root.path(), chat, turn, "published", &plan, &receipt).unwrap();
        save_ci(
            root.path(),
            chat,
            turn,
            "owner/repo",
            "main",
            &report,
            state,
        )
        .unwrap();
        let visible = rows(root.path(), chat, true).unwrap();
        assert_eq!(visible[1]["data"]["state"], "partial");
        assert!(visible
            .iter()
            .filter(|r| r["role"] == "github")
            .all(|r| r["data"]["ci_candidate"].is_null()));
        assert!(load_ready_plan(root.path(), chat, turn).is_err());
        assert!(
            published_plan(root.path(), chat, turn, "owner/repo", "other", &sha)
                .unwrap()
                .is_none()
        );
        for (now, expected) in [(130, "pending"), (160, "success")] {
            // published_plan opens the durable database each time rather
            // than keeping any observation or task state in process memory.
            let (frozen, _, stored) =
                published_plan(root.path(), chat, turn, "owner/repo", "main", &sha)
                    .unwrap()
                    .unwrap();
            assert_eq!(stored["ci_candidate"], receipt["ci_candidate"]);
            let (state, candidate) =
                observe_publication_ci(&report, &stored["ci_candidate"], &frozen, &sha, Some(now));
            assert_eq!(state, expected);
            receipt["ci_state"] = json!(state);
            receipt["ci_candidate"] = candidate;
            github(root.path(), chat, turn, "published", &frozen, &receipt).unwrap();
            save_ci(
                root.path(),
                chat,
                turn,
                "owner/repo",
                "main",
                &report,
                state,
            )
            .unwrap();
        }
        assert_eq!(
            published_receipt(root.path(), chat, turn).unwrap().unwrap()["ci_state"],
            "success"
        );
        // Even a stable observation does not reopen a published mutation.
        assert!(load_ready_plan(root.path(), chat, turn).is_err());
    }

    #[test]
    fn persisted_outcomes_are_turn_scoped_and_latest_wins() {
        let root = tempfile::tempdir().unwrap();
        let chat = "android-eva-chat";
        let other = "android-chat-12345678-1234-1234-1234-123456789abc";
        let journal = evohime_core::EventJournal::open(root.path().join("evohime.db")).unwrap();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            journal
                .accept_hive_agent_turn(chat, "android-local", "turn-1", "first")
                .await
                .unwrap();
            journal
                .append_hive_agent_result(chat, "android-local", "turn-1", "prepared")
                .await
                .unwrap();
            journal
                .accept_hive_agent_turn(other, "android-local", "turn-2", "other")
                .await
                .unwrap();
        });
        let plan = json!({"repository":"owner/repo","branch":"main"});
        activity(root.path(), chat, "turn-1", "interrupted", 0, 0, &[]).unwrap();
        checkpoint(
            root.path(),
            chat,
            "turn-1",
            20,
            1,
            &json!({"kind":"tool_start","detail":"read"}),
        )
        .unwrap();
        checkpoint(
            root.path(),
            chat,
            "turn-1",
            21,
            1,
            &json!({"kind":"tool_ok","detail":"read"}),
        )
        .unwrap();
        let recovered = rows(root.path(), chat, true).unwrap();
        assert_eq!(recovered[1]["data"]["steps"].as_array().unwrap().len(), 2);
        // Durable final answer wins over an interrupted marker.
        assert_eq!(recovered[1]["data"]["state"], "completed");
        checkpoint(
            root.path(),
            chat,
            "turn-1",
            22,
            1,
            &json!({"kind":"partial","detail":"unresolved_tool_error"}),
        )
        .unwrap();
        assert_eq!(
            rows(root.path(), chat, true).unwrap()[1]["data"]["state"],
            "partial"
        );
        activity(root.path(), chat, "turn-1", "completed", 45, 2, &[]).unwrap();
        github(root.path(), chat, "turn-1", "pending", &plan, &Value::Null).unwrap();
        github(
            root.path(),
            chat,
            "turn-1",
            "publishing",
            &plan,
            &Value::Null,
        )
        .unwrap();
        assert!(
            outcome_text(&rows(root.path(), chat, true).unwrap()[3]["data"])
                .contains("не подтверждён")
        );
        github(
            root.path(),
            chat,
            "turn-1",
            "published",
            &plan,
            &json!({"sha":"abc","url":"https://github.com/owner/repo/commit/abc"}),
        )
        .unwrap();
        let result = rows(root.path(), chat, true).unwrap();
        assert_eq!(result.len(), 4);
        assert_eq!(result[1]["role"], "activity");
        assert_eq!(result[3]["data"]["state"], "published");
        activity(root.path(), chat, "turn-1", "prepared", 45, 2, &[]).unwrap();
        assert_eq!(
            rows(root.path(), chat, true).unwrap()[1]["data"]["state"],
            "partial"
        );
        let mut report = json!({"sha":"abc","items":[],"total_count":0,"truncated":false});
        assert_eq!(ci_state(&report), "pending");
        report["items"] = json!([{"status":"completed","conclusion":"success"}]);
        report["total_count"] = json!(1);
        save_ci(
            root.path(),
            chat,
            "turn-1",
            "owner/repo",
            "main",
            &report,
            "pending",
        )
        .unwrap();
        assert_eq!(
            rows(root.path(), chat, true).unwrap()[1]["data"]["state"],
            "partial"
        );
        report["truncated"] = json!(true);
        assert_eq!(ci_state(&report), "pending");
        report["items"][0]["conclusion"] = json!("failure");
        assert_eq!(ci_state(&report), "failed");
        // A realistic plan exceeds the journal's 64 KiB single-event limit.
        let large_plan = json!({"repository":"owner/repo","branch":"main","files":[{"path":"large.js","content":"я\\n".repeat(40000)}]});
        save_plan(root.path(), chat, "turn-1", &large_plan, "original task").unwrap();
        assert_eq!(
            load_plan(root.path(), chat).unwrap(),
            Some((large_plan, "original task".to_owned()))
        );
        save_plan(root.path(), chat, "turn-1", &plan, "second task").unwrap();
        assert_eq!(
            load_plan(root.path(), chat).unwrap(),
            Some((plan.clone(), "second task".to_owned()))
        );
        assert_eq!(
            load_plan_for_turn(root.path(), chat, "turn-1").unwrap(),
            Some((plan.clone(), "second task".to_owned()))
        );
        assert!(load_plan_for_turn(root.path(), chat, "other-turn")
            .unwrap()
            .is_none());
        assert!(load_plan(root.path(), other).unwrap().is_none());
        assert_eq!(rows(root.path(), chat, true).unwrap().len(), 4);
        clear_plan(root.path(), chat, "turn-1").unwrap();
        assert!(load_plan(root.path(), chat).unwrap().is_none());
        assert!(load_plan_for_turn(root.path(), chat, "turn-1")
            .unwrap()
            .is_none());
        let ready = json!({"ready":true,"files":[{"path":"ci.yml","content":"x".repeat(90000)}]});
        save_ready_plan(root.path(), chat, "turn-1", &ready, "audit").unwrap();
        github(
            root.path(),
            chat,
            "turn-1",
            "pending",
            &plan,
            &json!({"recoverable":true}),
        )
        .unwrap();
        assert_eq!(load_ready_plan(root.path(), chat, "turn-1").unwrap(), ready);
        assert!(load_ready_plan(root.path(), other, "turn-1").is_err());
        github(
            root.path(),
            chat,
            "turn-1",
            "uncertain",
            &plan,
            &publication_error("github_workflow_permission"),
        )
        .unwrap();
        assert_eq!(load_ready_plan(root.path(), chat, "turn-1").unwrap(), ready);
        assert!(
            outcome_text(&rows(root.path(), chat, true).unwrap()[3]["data"])
                .contains("github_workflow_permission")
        );
        assert!(publication_error("secret token")["error"] == "github_internal_error");
        github(
            root.path(),
            chat,
            "turn-1",
            "cancelled",
            &plan,
            &Value::Null,
        )
        .unwrap();
        assert!(load_ready_plan(root.path(), chat, "turn-1").is_err());
        cancel_turn(root.path(), chat, "turn-1").unwrap();
        let cancelled = rows(root.path(), chat, true).unwrap();
        assert_eq!(cancelled[1]["data"]["state"], "cancelled");
        assert_eq!(cancelled[1]["data"]["calls"], 2);
        save_usage(
            root.path(),
            chat,
            "turn-1",
            &json!({"requests":2,"input":123,"max_nanos":1000}),
        )
        .unwrap();
        assert_eq!(
            turn_usage(root.path(), chat, "turn-1").unwrap()["input"],
            123
        );
        assert_eq!(
            rows(root.path(), chat, true).unwrap()[1]["data"]["state"],
            "cancelled"
        );
        let other_rows = rows(root.path(), other, true).unwrap();
        assert_eq!(other_rows.len(), 2);
        assert_eq!(other_rows[1]["data"]["recover_prompt"], "other");
        assert!(github(
            root.path(),
            other,
            "turn-1",
            "cancelled",
            &plan,
            &Value::Null
        )
        .is_err());
        // A published receipt permits immutable readback, not a second write.
        let published = json!({"ready":true,"repository":"owner/repo","branch":"main","files":[{"path":"ci.yml","content":"verified"}]});
        let published_sha = "a".repeat(40);
        rt.block_on(journal.accept_hive_agent_turn(
            chat,
            "android-local",
            "turn-published",
            "publish and verify CI",
        ))
        .unwrap();
        save_ready_plan(
            root.path(),
            chat,
            "turn-published",
            &published,
            "publish and verify CI",
        )
        .unwrap();
        github(
            root.path(),
            chat,
            "turn-published",
            "published",
            &published,
            &json!({"sha":published_sha,"readback_verified":true,"verified_files":1}),
        )
        .unwrap();
        assert!(load_ready_plan(root.path(), chat, "turn-published").is_err());
        assert_eq!(
            published_receipt(root.path(), chat, "turn-published")
                .unwrap()
                .unwrap()["readback_verified"],
            true
        );
        assert!(published_plan(
            root.path(),
            chat,
            "turn-published",
            "owner/repo",
            "other",
            &published_sha
        )
        .unwrap()
        .is_none());
        assert!(published_plan(
            root.path(),
            other,
            "turn-published",
            "owner/repo",
            "main",
            &published_sha
        )
        .unwrap()
        .is_none());
        let (frozen, prompt, receipt) = published_plan(
            root.path(),
            chat,
            "turn-published",
            "owner/repo",
            "main",
            &published_sha,
        )
        .unwrap()
        .unwrap();
        assert_eq!(frozen, published);
        assert_eq!(prompt, "publish and verify CI");
        assert_eq!(receipt["verified_files"], 1);
    }
}
