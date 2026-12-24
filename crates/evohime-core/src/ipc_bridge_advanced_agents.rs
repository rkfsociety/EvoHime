use super::*;

impl IpcBridge {
    pub(crate) async fn dispatch_agentic_browser_session(
        &self,
        request: generated::AgenticBrowserSessionCommand,
    ) -> serde_json::Value {
        use crate::browser_session_runtime::{BrowserInput, Origin};
        let rejected = |code: &str| serde_json::json!({"schema_version":1,"request_id":request.request_id,"operation":request.operation,"status":"rejected","error_code":code,"projection_json":{"owner_scope":request.owner_scope,"error_code":code,"raw_payload":false,"credentials":false,"cdp_endpoint":false}});
        if request.schema_version != crate::agentic_browser_session::CONTRACT_VERSION
            || request.payload.len() > 64 * 1024
        {
            return rejected("invalid_request");
        }
        let Ok(mut payload) = serde_json::from_slice::<serde_json::Value>(&request.payload) else {
            return rejected("invalid_payload");
        };
        let Some(object) = payload.as_object_mut() else {
            return rejected("invalid_payload");
        };
        // Protobuf fields, not free-form payload fields, own the operation and
        // expected revision. Legacy renderer conversation IDs may not redirect scope.
        if object.contains_key("operation") || object.contains_key("expected_revision") {
            return rejected("invalid_payload");
        }
        if let Some(value) = object.remove("conversation_id") {
            if value.as_str() != Some(request.owner_scope.as_str()) {
                return rejected("invalid_scope");
            }
        }
        object.insert("operation".into(), serde_json::json!(request.operation));
        object.insert(
            "expected_revision".into(),
            serde_json::json!(request.expected_revision),
        );
        let Ok(input) = serde_json::from_value::<BrowserInput>(payload) else {
            return rejected("invalid_payload");
        };
        crate::browser_session_runtime::dispatch(
            &self.journal,
            &request.owner_scope,
            Origin::Human,
            &request.request_id,
            &request.idempotency_key,
            input,
        )
        .await
    }

    pub(crate) async fn write_agentic_browser_session_response<W: AsyncWrite + Unpin>(
        &self,
        writer: &mut W,
        payload: Vec<u8>,
    ) -> Result<(), IpcBridgeError> {
        let value: AgenticBrowserSessionResponse = serde_json::from_slice(&payload)?;
        let result = generated::AgenticBrowserSessionEvent {
            schema_version: 1,
            request_id: value.request_id,
            operation: value.operation,
            status: value.status,
            session_id: value.session_id,
            revision: value.revision,
            control_owner: value.control_owner,
            control_generation: value.control_generation,
            error_code: value.error_code,
            projection_json: serde_json::to_vec(&value.projection_json)?,
        };
        transport::write_frame(
            writer,
            &generated::EventEnvelope {
                protocol: Some(protocol()),
                sequence_id: 0,
                task_id: String::new(),
                event_type: "agentic_browser_session.result".into(),
                payload,
                core_instance_id: self.core_instance_id.clone(),
                session_epoch: self.session_epoch,
                event: Some(generated::event_envelope::Event::AgenticBrowserSession(
                    result,
                )),
            }
            .encode_to_vec(),
        )
        .await?;
        Ok(())
    }

    pub(crate) async fn write_human_work_items_response<W: AsyncWrite + Unpin>(
        &self,
        writer: &mut W,
        payload: Vec<u8>,
    ) -> Result<(), IpcBridgeError> {
        let value: HumanWorkItemsResponse = serde_json::from_slice(&payload)?;
        let result = generated::HumanWorkItemsEvent {
            schema_version: 1,
            request_id: value.request_id,
            operation: value.operation,
            status: value.status,
            item_id: value.item_id,
            revision: value.revision,
            state: value.state,
            error_code: value.error_code,
            projection_json: serde_json::to_vec(&value.projection_json)?,
        };
        transport::write_frame(
            writer,
            &generated::EventEnvelope {
                protocol: Some(protocol()),
                sequence_id: 0,
                task_id: String::new(),
                event_type: "human_work_items.result".into(),
                payload,
                core_instance_id: self.core_instance_id.clone(),
                session_epoch: self.session_epoch,
                event: Some(generated::event_envelope::Event::HumanWorkItems(result)),
            }
            .encode_to_vec(),
        )
        .await?;
        Ok(())
    }
}
