//! Task-scoped receipts for the Queen's bounded delegated reports.
//! IDs come only from the actual Core dispatcher; no model-supplied task,
//! session, scratchpad identifier or filesystem path can enter the reader.

use evohime_context_budget::{
    item::ScratchpadStatus,
    scratchpad::{
        external_output_can_confirm, wrap_external_output, ConfirmationBasis, ScratchpadCategory,
        ScratchpadEntry,
    },
};
use serde_json::{json, Value};

pub(super) const RESULT_ALIAS: &str = "eva_delegate_result";
pub(super) const MAX_REPORT_RECEIPTS: usize = 256;
const PAGE_BYTES: usize = 8 * 1024;
const MAX_REPORT_BYTES: usize = 64 * 1024;

#[derive(Clone)]
pub(super) struct ReportReceipt {
    evidence_ref: String,
    session_id: String,
    content_sha256: String,
    bytes: usize,
}

impl ReportReceipt {
    pub(super) fn issued(
        evidence_ref: &str,
        session_id: &str,
        guarded_output: &str,
    ) -> Option<Self> {
        if evidence_ref.is_empty()
            || evidence_ref.len() > 512
            || session_id.is_empty()
            || session_id.len() > 512
            || guarded_output.len() > MAX_REPORT_BYTES
        {
            return None;
        }
        Some(Self {
            evidence_ref: evidence_ref.to_owned(),
            session_id: session_id.to_owned(),
            content_sha256: crate::sha256_hex(guarded_output.as_bytes()),
            bytes: guarded_output.len(),
        })
    }

    pub(super) fn evidence_ref(&self) -> &str {
        &self.evidence_ref
    }

    pub(super) fn descriptor(&self) -> Value {
        json!({
            "evidence_ref": self.evidence_ref,
            "report_bytes": self.bytes,
            "report_sha256": self.content_sha256,
            "retrieval": RESULT_ALIAS,
            "offset": 0,
        })
    }

    pub(super) fn page(
        &self,
        parent_task: &str,
        call_id: &str,
        entry: &ScratchpadEntry,
        offset: usize,
    ) -> Option<String> {
        if entry.id != self.evidence_ref
            || entry.task_id != parent_task
            || entry.session_id != self.session_id
            || entry.category != ScratchpadCategory::ToolFindings
            || entry.status != ScratchpadStatus::Confirmed
            || entry.confirmation != Some(ConfirmationBasis::ToolProvenanceVerified)
            || entry.content.len() != self.bytes
            || crate::sha256_hex(entry.content.as_bytes()) != self.content_sha256
            || offset > self.bytes
            || !entry.content.is_char_boundary(offset)
        {
            return None;
        }
        // Re-run the same boundary guard. If content was altered, offloaded
        // without the original bytes, or no longer safe, refuse rather than
        // invent a receipt or let arbitrary stored data escape.
        let guarded = crate::redact_tool_output_text(&entry.content).ok()?;
        if guarded != entry.content {
            return None;
        }
        let (_, check) = wrap_external_output(&guarded);
        if !external_output_can_confirm(&check, true) {
            return None;
        }
        let mut end = offset.saturating_add(PAGE_BYTES).min(self.bytes);
        while !guarded.is_char_boundary(end) {
            end -= 1;
        }
        let (data, _) = wrap_external_output(&guarded[offset..end]);
        Some(
            json!({
                "tool_call_id": call_id,
                "evidence_ref": self.evidence_ref,
                "offset": offset,
                "next_offset": (end < self.bytes).then_some(end),
                "report_bytes": self.bytes,
                "report_sha256": self.content_sha256,
                "data": data,
                "note": "The data is the bounded report previously observed by Core, not a new verification or proof of task completion.",
            })
            .to_string(),
        )
    }
}

pub(super) fn result_spec() -> Value {
    json!({
        "type":"function", "name":RESULT_ALIAS, "deferLoading":false,
        "description":"Read another bounded page of an existing child report from a completed batch. Use the exact tool_call_id and next_offset returned in that batch, starting at offset 0. No new child, workspace action or verification is performed.",
        "inputSchema":{
            "type":"object", "additionalProperties":false,
            "required":["tool_call_id","offset"],
            "properties":{
                "tool_call_id":{"type":"string","maxLength":64},
                "offset":{"type":"integer","minimum":0,"maximum":MAX_REPORT_BYTES}
            }
        }
    })
}

pub(super) fn result_args(value: &Value) -> Option<(&str, usize)> {
    let object = value.as_object()?;
    if object.len() != 2 {
        return None;
    }
    let id = object.get("tool_call_id")?.as_str()?;
    let offset = usize::try_from(object.get("offset")?.as_u64()?).ok()?;
    if id.is_empty() || id.len() > 64 || offset > MAX_REPORT_BYTES {
        return None;
    }
    Some((id, offset))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_page_requires_same_confirmed_receipt_and_scope() {
        let content = "Пример отчёта. ".repeat(1200);
        let receipt = ReportReceipt::issued("parent/hive_delegate_agent/id", "session", &content)
            .expect("receipt");
        let mut entry = ScratchpadEntry::draft(
            "parent/hive_delegate_agent/id",
            "parent",
            "session",
            ScratchpadCategory::ToolFindings,
            &content,
            1,
        );
        assert!(receipt.page("parent", "call", &entry, 0).is_none());
        entry.confirm(ConfirmationBasis::ToolProvenanceVerified, 1);
        assert!(receipt.page("other", "call", &entry, 0).is_none());
        let first = receipt.page("parent", "call", &entry, 0).expect("page");
        let payload: Value = serde_json::from_str(&first).expect("JSON");
        let next = payload["next_offset"].as_u64().expect("next page") as usize;
        assert!(content.is_char_boundary(next));
        assert!(receipt.page("parent", "call", &entry, next).is_some());
        assert!(receipt.page("parent", "call", &entry, 1).is_none());
        entry.session_id = "other".into();
        assert!(receipt.page("parent", "call", &entry, 0).is_none());
        entry.session_id = "session".into();
        entry.content.push('x');
        assert!(receipt.page("parent", "call", &entry, 0).is_none());
    }

    #[test]
    fn reader_accepts_only_issued_call_lookup_arguments() {
        assert_eq!(
            result_args(&json!({"tool_call_id":"opaque","offset":0})),
            Some(("opaque", 0))
        );
        assert!(
            result_args(&json!({"tool_call_id":"opaque","offset":0,"task_id":"other"})).is_none()
        );
        assert!(result_args(&json!({"tool_call_id":"opaque","offset":-1})).is_none());
        assert!(result_args(&json!({"tool_call_id":"opaque","offset":65537})).is_none());
    }
}
