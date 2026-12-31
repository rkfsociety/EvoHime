//! Explicit owner-requested flat Antigravity CLI metadata inspection.
//! Only --version, models, and documented read-only `login --status` are allowed.
//! No ACP session, prompt, project content, or execution authority is present.

use serde::Serialize;
use std::collections::BTreeSet;

const MAX_MODELS: usize = 128;
const VERIFIED_FLAT_MODEL: &str = "gemini-4-carbon-medium";
#[cfg(any(windows, test))]
const VERIFIED_BASE_MODEL: &str = "gemini-4-carbon";
const VERIFIED_THOUGHT: &str = "medium";
// 1.6.7 is a catalog-qualified candidate. ACP must still confirm the
// exact model, thought level and mode after owner consent.
pub(crate) fn supported_native_cli_version(version: &str) -> bool {
    matches!(version, "1.6.5" | "1.6.7")
}

// Only the exact mapping observed in ACP v1 on agy 1.6.5. The flat catalog
// does not prove ACP selection: after consent the real transport must still
// initialize, select and read back model/effort/mode before sending any prompt.
pub(crate) fn exact_native_mapping(flat: &str, effort: Option<&str>) -> bool {
    flat == VERIFIED_FLAT_MODEL && matches!(effort, None | Some(VERIFIED_THOUGHT))
}

// Internal evidence, never a launch permit or public renderer response.
pub(crate) struct NativePreflightEvidence {
    pub(crate) cli_version: String,
    pub(crate) executable_path: String,
    pub(crate) executable_sha256: String,
    pub(crate) executable_volume: u32,
    pub(crate) executable_index: u64,
    pub(crate) canonical_cwd: String,
    pub(crate) cwd_volume: u32,
    pub(crate) cwd_index: u64,
    pub(crate) flat_model: String,
    pub(crate) base_model: String,
    pub(crate) thought_level: String,
    pub(crate) mapping_digest: String,
}
#[cfg(any(windows, test))]
fn native_mapping_digest(
    cli_version: &str,
    executable_sha256: &str,
    catalog_digest: &str,
    effort: Option<&str>,
) -> Result<String> {
    // Includes effective native effort even when Eva's separate preference is
    // Auto/None. No suffix splitting and no claim of ACP success pre-consent.
    let bytes = serde_json::to_vec(&(
        "EvoHime.agy.v2.catalog_candidate",
        cli_version,
        1_u32,
        executable_sha256,
        catalog_digest,
        VERIFIED_FLAT_MODEL,
        VERIFIED_BASE_MODEL,
        VERIFIED_THOUGHT,
        effort,
        "default",
    ))
    .map_err(|_| Error::InvalidCatalog)?;
    Ok(crate::sha256_hex(&bytes))
}

pub(crate) async fn native_preflight(
    canonical_cwd: &str,
    flat: &str,
    effort: Option<&str>,
) -> Result<NativePreflightEvidence> {
    if !exact_native_mapping(flat, effort) {
        return Err(Error::InvalidCatalog);
    }
    #[cfg(windows)]
    {
        windows_owner::native_preflight(canonical_cwd, flat, effort).await
    }
    #[cfg(not(windows))]
    {
        let _ = canonical_cwd;
        Err(Error::UnsupportedPlatform)
    }
}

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
    pub(crate) login_status: AntigravityLoginStatus,
    pub(crate) models: Vec<AntigravityModel>,
    pub(crate) catalog_digest: Option<String>,
    pub(crate) catalog_kind: &'static str,
    pub(crate) acp_protocol_version: Option<u32>,
    pub(crate) probe_error: Option<AntigravityProbeError>,
    pub(crate) execution_available: bool,
    pub(crate) execution_block_reason: &'static str,
}

/// Minimal result of the documented `agy login --status` command.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum AntigravityLoginStatus {
    SignedIn,
    SignedOut,
    Unknown,
}

pub(crate) fn login_status_command_supported(version: &str) -> bool {
    matches!(version, "1.6.5" | "1.6.7")
}

pub(crate) fn login_status_from_exit_code(code: u32) -> AntigravityLoginStatus {
    match code {
        0 => AntigravityLoginStatus::SignedIn,
        1 => AntigravityLoginStatus::SignedOut,
        _ => AntigravityLoginStatus::Unknown,
    }
}

impl Default for AntigravityProbeStatus {
    fn default() -> Self {
        Self {
            installed: false,
            cli_version: None,
            login_status: AntigravityLoginStatus::Unknown,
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
    fn native_mapping_is_observed_exact_only() {
        assert!(exact_native_mapping("gemini-4-carbon-medium", None));
        assert!(exact_native_mapping(
            "gemini-4-carbon-medium",
            Some("medium")
        ));
        for (flat, effort) in [
            ("gemini-4-carbon", Some("medium")),
            ("gemini-4-carbon-medium", Some("high")),
            ("gemini-4-neon-medium", Some("medium")),
            ("gemini-4-carbon-medium", Some("auto")),
        ] {
            assert!(!exact_native_mapping(flat, effort));
        }
        let a = native_mapping_digest("1.6.5", &"a".repeat(64), &"b".repeat(64), None);
        assert_ne!(
            a,
            native_mapping_digest("1.6.5", &"c".repeat(64), &"b".repeat(64), None)
        );
        assert_ne!(
            a,
            native_mapping_digest("1.6.5", &"a".repeat(64), &"b".repeat(64), Some("medium"))
        );
        assert_ne!(
            a,
            native_mapping_digest("1.6.5", &"a".repeat(64), &"c".repeat(64), None)
        );
        assert_ne!(
            a,
            native_mapping_digest("1.6.7", &"a".repeat(64), &"b".repeat(64), None)
        );
        assert!(!supported_native_cli_version("1.6.8"));
    }

    #[test]
    fn metadata_never_claims_acp_or_execution() {
        let status = AntigravityProbeStatus::default();
        assert_eq!(status.catalog_kind, "flat_cli");
        assert_eq!(status.acp_protocol_version, None);
        assert!(!status.execution_available);
        assert_eq!(status.login_status, AntigravityLoginStatus::Unknown);
    }

    #[test]
    fn login_status_is_limited_to_documented_exit_codes_and_versions() {
        assert_eq!(
            login_status_from_exit_code(0),
            AntigravityLoginStatus::SignedIn
        );
        assert_eq!(
            login_status_from_exit_code(1),
            AntigravityLoginStatus::SignedOut
        );
        for code in [2, 3, u32::MAX] {
            assert_eq!(
                login_status_from_exit_code(code),
                AntigravityLoginStatus::Unknown
            );
        }
        assert!(!login_status_command_supported("1.5.27"));
        assert!(!login_status_command_supported("1.5.28"));
        assert!(login_status_command_supported("1.6.5"));
        assert!(login_status_command_supported("1.6.7"));
        assert!(!login_status_command_supported("2.0.0"));
        assert!(!login_status_command_supported("unknown"));
    }
}

/// Pin a plain local directory and its ancestors while checking private context.
#[cfg(windows)]
pub(crate) fn pin_private_directory(
    path: &std::path::Path,
) -> Option<Vec<std::os::windows::io::OwnedHandle>> {
    windows_owner::pin_private_directory(path).ok()
}
