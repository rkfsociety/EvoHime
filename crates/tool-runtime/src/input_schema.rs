//! Centralized JSON Schema validation for tool input arguments.
//!
//! Every builtin tool declares the arguments it accepts as a JSON Schema in the
//! manifest layer ([`crate::ToolManifest::input_schema`]). Runtime adapters used
//! to rely on their own ad-hoc checks, so a call carrying an unknown field, a
//! wrong value type or a missing required argument could reach an adapter that
//! performed no structural check at all. This module closes that gap: the
//! declared schema is compiled once and the compiled validator is reused for
//! every later call, so enforcement stays cheap on the hot path.
//!
//! The cache is keyed by the tool id together with the serialized schema, so a
//! re-registered tool with a different schema never validates against a stale
//! validator. A schema that fails to compile is reported as an input error
//! instead of being skipped: the builtin contract stays fail-closed.

use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock, PoisonError};

/// Compiled input-schema validators shared by the whole process.
///
/// Compilation of a schema is the expensive part of structural validation, so
/// the result is cached for the lifetime of the process instead of being
/// rebuilt for every tool call. The map is only touched while a call validates
/// its arguments, and each entry is cheap to look up.
fn validator_cache() -> &'static Mutex<HashMap<String, jsonschema::Validator>> {
    static CACHE: OnceLock<Mutex<HashMap<String, jsonschema::Validator>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Builds the cache key for one tool/schema pair.
///
/// The schema text is part of the key on purpose: builtin schemas are static,
/// but a caller may register a replacement tool under the same name, and that
/// call must be validated against its own declaration.
fn cache_key(tool: &str, schema: &Value) -> String {
    let schema = serde_json::to_string(schema).unwrap_or_else(|_| schema.to_string());
    let mut key = String::with_capacity(tool.len() + schema.len() + 1);
    key.push_str(tool);
    key.push('\u{1}');
    key.push_str(&schema);
    key
}

/// Returns whether a compiled validator for this exact declaration is cached.
///
/// Exposed for regression tests that prove a repeated call reuses the compiled
/// validator instead of compiling the schema again.
#[cfg(test)]
pub(crate) fn is_cached(tool: &str, schema: &Value) -> bool {
    validator_cache()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .contains_key(&cache_key(tool, schema))
}

/// Validates `input` against the declared `schema` of `tool`.
///
/// Returns a human-readable message describing the first structural violation
/// (unknown field, wrong type, missing required argument, out-of-range value),
/// or `Ok(())` when the arguments satisfy the declaration.
pub(crate) fn validate(tool: &str, schema: &Value, input: &Value) -> Result<(), String> {
    let key = cache_key(tool, schema);
    let mut cache = validator_cache()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if let Some(validator) = cache.get(&key) {
        return validator
            .validate(input)
            .map_err(|error| error.to_string());
    }
    let validator = jsonschema::validator_for(schema)
        .map_err(|error| format!("declared input schema is invalid: {error}"))?;
    let outcome = validator
        .validate(input)
        .map_err(|error| error.to_string());
    // The validator is cached even when the call fails: a malformed call must
    // not force the schema to be compiled again on every retry.
    cache.insert(key, validator);
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn read_schema() -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {"type": "string"},
                "limit": {"type": "integer", "minimum": 1}
            },
            "required": ["path"],
            "additionalProperties": false
        })
    }

    #[test]
    fn a_call_matching_the_declared_schema_is_accepted() {
        assert!(validate(
            "schema-test-accepted",
            &read_schema(),
            &json!({"path": "src/lib.rs", "limit": 10})
        )
        .is_ok());
    }

    #[test]
    fn an_undeclared_field_is_rejected() {
        let error = validate(
            "schema-test-undeclared",
            &read_schema(),
            &json!({"path": "src/lib.rs", "offset": 4}),
        )
        .expect_err("an undeclared field must fail closed");
        assert!(error.contains("offset"), "unexpected message: {error}");
    }

    #[test]
    fn a_wrong_value_type_is_rejected() {
        let error = validate("schema-test-type", &read_schema(), &json!({"path": 1}))
            .expect_err("a wrong value type must fail closed");
        assert!(error.contains("string"), "unexpected message: {error}");
    }

    #[test]
    fn a_missing_required_argument_is_rejected() {
        let error = validate("schema-test-required", &read_schema(), &json!({"limit": 4}))
            .expect_err("a missing required argument must fail closed");
        assert!(error.contains("path"), "unexpected message: {error}");
    }

    #[test]
    fn an_unusable_declared_schema_is_reported_instead_of_skipped() {
        let error = validate("schema-test-broken", &json!({"type": 42}), &json!({}))
            .expect_err("a schema that does not compile must fail closed");
        assert!(
            error.contains("declared input schema is invalid"),
            "unexpected message: {error}"
        );
    }

    #[test]
    fn a_compiled_validator_is_reused_for_the_same_declaration() {
        let tool = "schema-test-cache";
        let schema = read_schema();
        assert!(!is_cached(tool, &schema));
        validate(tool, &schema, &json!({"path": "a"})).expect("valid call");
        assert!(is_cached(tool, &schema));
        validate(tool, &schema, &json!({"path": "b"})).expect("valid call");
        assert!(is_cached(tool, &schema));
    }

    #[test]
    fn a_changed_schema_never_reuses_the_previous_validator() {
        let tool = "schema-test-changed";
        let open = json!({"type": "object", "properties": {}, "additionalProperties": true});
        let closed = json!({"type": "object", "properties": {}, "additionalProperties": false});
        assert!(validate(tool, &open, &json!({"extra": true})).is_ok());
        assert!(validate(tool, &closed, &json!({"extra": true})).is_err());
        assert!(is_cached(tool, &open));
        assert!(is_cached(tool, &closed));
    }
}
