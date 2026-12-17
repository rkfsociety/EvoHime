//! One-shot signed UIA toggle contract. Only Core may authorize dispatch.

use evohime_service_contract::{compute_service_proof, ServiceContractError};
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ToggleRequest {
    pub(crate) observation: String,
    pub(crate) node: usize,
    pub(crate) before: bool,
    pub(crate) desired: bool,
    approval_id: String,
    proof: String,
}

fn opaque(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

fn hex64(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub(crate) fn valid_session(session: Option<&str>) -> Option<&str> {
    session.filter(|value| opaque(value))
}

fn denied() -> ServiceContractError {
    ServiceContractError::permission_denied("signed Core computer-use approval required")
}

impl ToggleRequest {
    pub(crate) fn parse(payload: Value) -> Result<Self, ServiceContractError> {
        let request: Self = serde_json::from_value(payload)
            .map_err(|_| ServiceContractError::invalid_input("invalid toggle request"))?;
        if !hex64(&request.observation)
            || !hex64(&request.proof)
            || !opaque(&request.approval_id)
            || request.node >= 96
            || request.before == request.desired
        {
            return Err(ServiceContractError::invalid_input(
                "invalid toggle request",
            ));
        }
        Ok(request)
    }

    // Domain separation prevents reuse of an authentication handshake proof.
    // The compact JSON array is the exact signed protocol.
    fn binding(&self, session: &str) -> String {
        json!([
            "evohime.computer-use.toggle.v1",
            session,
            self.observation,
            self.node,
            self.before,
            self.desired,
            self.approval_id
        ])
        .to_string()
    }

    pub(crate) fn verify(&self, session: &str, secret: &str) -> Result<(), ServiceContractError> {
        if valid_session(Some(session)).is_none() || !hex64(secret) {
            return Err(denied());
        }
        let expected = compute_service_proof(secret, &self.binding(session));
        let difference = expected
            .bytes()
            .zip(self.proof.bytes())
            .fold(0_u8, |diff, (a, b)| diff | (a ^ b));
        if difference != 0 {
            return Err(denied());
        }
        Ok(())
    }
}

pub(crate) fn channel_secret() -> Option<String> {
    std::env::var(evohime_service_contract::SERVICE_SESSION_SECRET_ENV)
        .ok()
        .filter(|value| hex64(value))
}

pub(crate) fn authorize(
    request: &ToggleRequest,
    session: Option<&str>,
) -> Result<(), ServiceContractError> {
    let session = valid_session(session).ok_or_else(denied)?;
    let secret = channel_secret().ok_or_else(denied)?;
    request.verify(session, &secret)
}

pub(crate) fn schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["observation", "node", "before", "desired", "approval_id", "proof"],
        "properties": {
            "observation": {"type": "string", "minLength": 64, "maxLength": 64},
            "node": {"type": "integer", "minimum": 0, "maximum": 95},
            "before": {"type": "boolean"},
            "desired": {"type": "boolean"},
            "approval_id": {"type": "string", "minLength": 1, "maxLength": 128},
            "proof": {"type": "string", "minLength": 64, "maxLength": 64}
        }
    })
}

#[cfg(any(windows, test))]
pub(crate) fn take_matching<T>(
    slot: &mut Option<T>,
    matches: impl FnOnce(&T) -> bool,
) -> Option<T> {
    if slot.as_ref().is_some_and(matches) {
        slot.take()
    } else {
        None
    }
}

#[cfg(any(windows, test))]
pub(crate) fn verification_status(request: &ToggleRequest, state: Option<bool>) -> &'static str {
    match state {
        Some(state) if state == request.desired => "confirmed",
        Some(state) if state == request.before => "suspected_noop",
        _ => "unverifiable",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn payload() -> Value {
        json!({
            "observation": "a".repeat(64), "node": 5, "before": false,
            "desired": true, "approval_id": "approval-1", "proof": "0".repeat(64)
        })
    }

    #[test]
    fn signed_binding_matches_independent_hmac_vector() {
        let mut data = payload();
        // HMAC-SHA256 with the UTF-8 bytes of 64 ASCII 'b' characters,
        // over the compact JSON array defined by the v1 toggle protocol.
        data["proof"] = json!("060816b1a847c2c28fa495423aa0173c6e9bc7218db07f5a7624892c17d9652c");
        let request = ToggleRequest::parse(data).expect("valid");
        assert!(request.verify("session-1", &"b".repeat(64)).is_ok());
    }

    #[test]
    fn exact_action_and_session_are_signed() {
        let secret = "b".repeat(64);
        let mut data = payload();
        let request = ToggleRequest::parse(data.clone()).expect("valid");
        data["proof"] = json!(compute_service_proof(
            &secret,
            &request.binding("session-1")
        ));
        let signed = ToggleRequest::parse(data.clone()).expect("valid");
        assert!(signed.verify("session-1", &secret).is_ok());
        assert!(signed.verify("session-2", &secret).is_err());
        assert!(signed.verify("session-1", &"c".repeat(64)).is_err());
        for (field, value) in [
            ("node", json!(6)),
            ("approval_id", json!("approval-2")),
            ("observation", json!("f".repeat(64))),
        ] {
            let mut changed = data.clone();
            changed[field] = value;
            let changed = ToggleRequest::parse(changed).expect("valid");
            assert!(changed.verify("session-1", &secret).is_err());
        }
        data["before"] = json!(true);
        data["desired"] = json!(false);
        let changed = ToggleRequest::parse(data).expect("valid");
        assert!(changed.verify("session-1", &secret).is_err());
    }

    #[test]
    fn no_op_and_unknown_are_not_success() {
        let request = ToggleRequest::parse(payload()).expect("valid");
        assert_eq!(verification_status(&request, Some(true)), "confirmed");
        assert_eq!(verification_status(&request, Some(false)), "suspected_noop");
        assert_eq!(verification_status(&request, None), "unverifiable");
        assert!(authorize(&request, None).is_err());
    }

    #[test]
    fn matching_observation_is_consumed_exactly_once() {
        let mut slot = Some(("observation-1", "session-1"));
        assert!(take_matching(&mut slot, |entry| entry.1 == "session-2").is_none());
        assert_eq!(
            take_matching(&mut slot, |entry| {
                entry.0 == "observation-1" && entry.1 == "session-1"
            }),
            Some(("observation-1", "session-1"))
        );
        assert!(take_matching(&mut slot, |_| true).is_none());
    }

    #[test]
    fn invalid_action_cannot_reach_native_adapter() {
        let mut data = payload();
        data["desired"] = json!(false);
        assert!(ToggleRequest::parse(data).is_err());
        let mut data = payload();
        data["approved"] = json!(true);
        assert!(ToggleRequest::parse(data).is_err());
        let mut data = payload();
        data["node"] = json!(96);
        assert!(ToggleRequest::parse(data).is_err());
    }
}
