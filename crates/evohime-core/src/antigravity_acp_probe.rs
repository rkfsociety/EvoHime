//! Explicit owner-requested flat Antigravity CLI metadata inspection.
//! Only the installed executable's --version and models commands are allowed.
//! No ACP session, prompt, project content, or execution authority is present.

use serde::Serialize;
use std::collections::BTreeSet;

const MAX_MODELS: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum AntigravityProbeError {
    Busy,
    UnsupportedPlatform,
    NotInstalled,
    InvalidExecutable,
    WorkspaceUnavailable,
    ProcessUnavailable,
    Timeout,
    OutputLimit,
    InvalidVersion,
    InvalidCatalog,
    CleanupUnconfirmed,
}

type Result<T> = std::result::Result<T, AntigravityProbeError>;
use AntigravityProbeError as Error;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct AntigravityModel {
    pub(crate) id: String,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct AntigravityProbeStatus {
    pub(crate) installed: bool,
    pub(crate) cli_version: Option<String>,
    pub(crate) models: Vec<AntigravityModel>,
    pub(crate) catalog_digest: Option<String>,
    pub(crate) catalog_kind: &'static str,
    pub(crate) acp_protocol_version: Option<u32>,
    pub(crate) probe_error: Option<AntigravityProbeError>,
    pub(crate) execution_available: bool,
    pub(crate) execution_block_reason: &'static str,
}

impl Default for AntigravityProbeStatus {
    fn default() -> Self {
        Self {
            installed: false,
            cli_version: None,
            models: Vec::new(),
            catalog_digest: None,
            catalog_kind: "flat_cli",
            acp_protocol_version: None,
            probe_error: None,
            execution_available: false,
            execution_block_reason: "antigravity_execution_policy_unverified",
        }
    }
}

fn parse_version(bytes: &[u8]) -> Result<String> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| Error::InvalidVersion)?
        .trim();
    let parts: Vec<_> = text.split('.').collect();
    if text.len() > 32
        || parts.len() != 3
        || parts
            .iter()
            .any(|part| part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()))
    {
        return Err(Error::InvalidVersion);
    }
    Ok(text.to_owned())
}

fn valid_model_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id.as_bytes()[0].is_ascii_alphanumeric()
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
        && !id.contains("..")
}

fn parse_models(bytes: &[u8]) -> Result<Vec<AntigravityModel>> {
    let text = std::str::from_utf8(bytes).map_err(|_| Error::InvalidCatalog)?;
    let mut seen = BTreeSet::new();
    let mut models = Vec::new();
    for line in text.lines() {
        if models.len() >= MAX_MODELS {
            return Err(Error::OutputLimit);
        }
        let (id, label) = line.split_once('\t').ok_or(Error::InvalidCatalog)?;
        if !valid_model_id(id)
            || label.trim().is_empty()
            || label.len() > 256
            || label.chars().any(|ch| ch.is_control())
            || !seen.insert(id)
        {
            return Err(Error::InvalidCatalog);
        }
        // External printable labels may contain arbitrary text. Preview only
        // the bounded, syntax-validated flat ID; never forward labels or stderr.
        models.push(AntigravityModel { id: id.to_owned() });
    }
    if models.is_empty() {
        return Err(Error::InvalidCatalog);
    }
    models.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(models)
}

#[cfg(windows)]
#[path = "antigravity_metadata_owner.rs"]
mod windows_owner;

/// No automatic startup, renderer refresh, session creation or prompt.
pub(crate) async fn probe_antigravity() -> AntigravityProbeStatus {
    #[cfg(windows)]
    {
        windows_owner::probe().await
    }
    #[cfg(not(windows))]
    {
        AntigravityProbeStatus {
            probe_error: Some(Error::UnsupportedPlatform),
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_flat_catalog_grammar_rejects_bad_rows_and_discards_labels() {
        let models = parse_models(
            b"gemini-neon-high\tGemini Neon (High)\r\nclaude-opus-5-5-high\tprivate-label\n",
        )
        .unwrap();
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].id, "claude-opus-5-5-high");
        let projected = serde_json::to_string(&models).unwrap();
        assert!(!projected.contains("private-label"));
        for bad in [
            &b""[..],
            &b"Fetching models..."[..],
            &b"one\tOne\none\tOther"[..],
            &b"one\tOne\tExtra"[..],
            &b"C:/Users/test\tPath"[..],
            &b"https://example.com\tURL"[..],
            &b"one\t\x1b[31mRed"[..],
        ] {
            assert_eq!(parse_models(bad), Err(Error::InvalidCatalog));
        }
        assert_eq!(parse_version(b"1.6.5\r\n").unwrap(), "1.6.5");
        assert!(parse_version(b"updated to 1.6.5").is_err());
    }

    #[test]
    fn metadata_never_claims_acp_or_execution() {
        let status = AntigravityProbeStatus::default();
        assert_eq!(status.catalog_kind, "flat_cli");
        assert_eq!(status.acp_protocol_version, None);
        assert!(!status.execution_available);
    }
}
