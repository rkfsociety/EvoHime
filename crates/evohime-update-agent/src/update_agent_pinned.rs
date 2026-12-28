//! Fresh, exact compatibility plan identity for the native updater.
//! This prerequisite authorizes neither a shell restart nor an apply.
use super::*;
use evohime_update_agent::{PinnedComponentStatus, PinnedPlanStatus};

const OFFICIAL_REPOSITORY: &str = "rkfsociety/EvoHime";
const MANIFEST_ASSET: &str = "evohime.compatible.json";

#[derive(Debug, Clone)]
pub(super) struct VerifiedCompatibility {
    pub(super) release_id: u64,
    pub(super) asset_id: u64,
    pub(super) manifest_sha256: String,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum PinMode {
    Ordinary,
    Check {
        request_id: String,
    },
    Stage {
        request_id: String,
        expected: String,
    },
}

impl PinMode {
    pub(super) fn request_id(&self) -> Option<&str> {
        match self {
            Self::Ordinary => None,
            Self::Check { request_id } | Self::Stage { request_id, .. } => Some(request_id),
        }
    }

    fn action(&self) -> &'static str {
        match self {
            Self::Ordinary => "ordinary",
            Self::Check { .. } => "check",
            Self::Stage { .. } => "stage",
        }
    }
}

pub(super) fn valid_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn valid_request_id(value: &str) -> bool {
    value.len() == 36
        && value.bytes().enumerate().all(|(index, byte)| match index {
            8 | 13 | 18 | 23 => byte == b'-',
            14 => byte == b'4',
            19 => matches!(byte, b'8' | b'9' | b'a' | b'b'),
            _ => byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte),
        })
}

/// The normal updater grammar is unchanged. For explicit pinned intent,
/// accept only these exact flags and typed values, never ignore extra tokens.
pub(super) fn pin_mode(args: &[String]) -> Result<PinMode, String> {
    let pin_intent = args.iter().skip(1).any(|arg| {
        arg.starts_with("--pin-compatible-plan")
            || arg.starts_with("--expected-compatible-plan")
            || arg.starts_with("--plan-request-id")
    });
    if !pin_intent {
        return Ok(PinMode::Ordinary);
    }
    let invalid = || "updater: недопустимое сочетание аргументов pinned plan".to_owned();
    let mut check = false;
    let mut stage = false;
    let mut pin = false;
    let mut expected = None;
    let mut request_id = None;
    let mut install = false;
    let mut tokens = args.iter().skip(1).map(String::as_str);
    while let Some(token) = tokens.next() {
        match token {
            "--check" if !check => check = true,
            "--stage" if !stage => stage = true,
            "--pin-compatible-plan" if !pin => pin = true,
            "--expected-compatible-plan" if expected.is_none() => {
                let value = tokens.next().filter(|value| valid_digest(value)).ok_or_else(invalid)?;
                expected = Some(value.to_owned());
            }
            "--plan-request-id" if request_id.is_none() => {
                let value = tokens.next().filter(|value| valid_request_id(value)).ok_or_else(invalid)?;
                request_id = Some(value.to_owned());
            }
            "--install-dir" if !install => {
                tokens.next().filter(|value| Path::new(value).is_absolute()).ok_or_else(invalid)?;
                install = true;
            }
            "--apply" => return Err("updater: pinned apply требует доверенного Shell handoff и резерва активных задач; применение недоступно".into()),
            _ => return Err(invalid()),
        }
    }
    let request_id = request_id.ok_or_else(invalid)?;
    match (check, stage, pin, expected) {
        (true, false, true, None) => Ok(PinMode::Check { request_id }),
        (false, true, false, Some(expected)) => Ok(PinMode::Stage {
            request_id,
            expected,
        }),
        _ => Err(invalid()),
    }
}

const RECEIPT_FILE: &str = "pinned-plan-receipt.json";

#[derive(Serialize)]
struct PinnedReceipt<'a> {
    schema: &'static str,
    request_id: &'a str,
    action: &'static str,
    phase: &'static str,
    pinned_plan: Option<&'a PinnedPlanStatus>,
}

/// A strict request must not confuse its result with a previous generation.
/// The updater lock is held by the caller. Never touch ordinary updater.json.
pub(super) fn prepare_receipt(data_dir: &Path, mode: &PinMode) -> Result<(), String> {
    let request_id = mode
        .request_id()
        .ok_or_else(|| "updater: отсутствует pinned request generation".to_owned())?;
    if !valid_request_id(request_id) {
        return Err("updater: неверный pinned request generation".into());
    }
    let state = data_dir.join("update-state");
    if bootstrap_path_metadata(&state, true)?.is_none() {
        fs::create_dir_all(&state).map_err(|error| error.to_string())?;
        let _ = bootstrap_path_metadata(&state, true)?
            .ok_or_else(|| "updater: каталог pinned receipt недоступен".to_owned())?;
    }
    let path = state.join(RECEIPT_FILE);
    if bootstrap_path_metadata(&path, false)?.is_some() {
        let text = read_bounded_text(&path)?;
        let prior: serde_json::Value = parse_json_text(&text)?;
        if prior.get("request_id").and_then(serde_json::Value::as_str) == Some(request_id) {
            return Err("updater: pinned request generation уже использован".into());
        }
    }
    Ok(())
}

/// Fallible, generation-bound receipt used as the sole completion evidence
/// for strict check/stage, including an explicit no-updates observation.
pub(super) fn write_receipt(
    data_dir: &Path,
    mode: &PinMode,
    plan: Option<&PinnedPlanStatus>,
) -> Result<(), String> {
    prepare_receipt(data_dir, mode)?;
    let request_id = mode
        .request_id()
        .ok_or_else(|| "updater: отсутствует pinned request generation".to_owned())?;
    let phase = match (mode, plan) {
        (PinMode::Check { .. }, None) => "up-to-date",
        (PinMode::Check { .. }, Some(plan)) if !plan.stage_verified => "available",
        (PinMode::Stage { expected, .. }, Some(plan))
            if plan.stage_verified && plan.plan_id.as_str() == expected.as_str() =>
        {
            "staged"
        }
        _ => return Err("updater: некорректный pinned receipt".into()),
    };
    let receipt = PinnedReceipt {
        schema: "evohime.pinned-plan-receipt.v1",
        request_id,
        action: mode.action(),
        phase,
        pinned_plan: plan,
    };
    let body = serde_json::to_string(&receipt).map_err(|error| error.to_string())?;
    let state = data_dir.join("update-state");
    let path = state.join(RECEIPT_FILE);
    let temporary = state.join(format!("pinned-plan-receipt-{request_id}.tmp"));
    // Never truncate an existing or redirected temporary path.
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .map_err(|error| {
            format!("updater: не удалось создать временный pinned receipt: {error}")
        })?;
    let write = file
        .write_all(body.as_bytes())
        .and_then(|_| file.sync_all());
    drop(file);
    let result = (|| -> Result<(), String> {
        write.map_err(|error| error.to_string())?;
        if bootstrap_path_metadata(&path, false)?.is_some() {
            fs::remove_file(&path).map_err(|error| error.to_string())?;
        }
        fs::rename(&temporary, &path).map_err(|error| error.to_string())?;
        if read_bounded_text(&path)? != body {
            return Err("updater: прочитанный pinned receipt не совпал с записанным".into());
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

/// Unlike the ordinary bootstrap repair path, strict pinning never rewrites
/// an inventory version in memory to match the currently executing worker.
pub(super) fn validate_recorded_updater(
    installed: &InstalledManifest,
    running: &str,
) -> Result<(), String> {
    let mut found = installed
        .components
        .iter()
        .filter(|component| component.id == "updater");
    if !is_valid_semver(running)
        || found
            .next()
            .is_none_or(|component| component.version != running)
        || found.next().is_some()
    {
        return Err("updater: записанная версия updater не совпадает с исполняемой; pinned plan недоступен до штатного восстановления".into());
    }
    Ok(())
}

pub(super) fn is_pinned_release_asset_url(
    value: &str,
    repository: &str,
    tag: &str,
    asset: &str,
) -> bool {
    if !repository.eq_ignore_ascii_case(OFFICIAL_REPOSITORY) || !is_github_release_asset_url(value)
    {
        return false;
    }
    let Ok(url) = value.parse::<reqwest::Url>() else {
        return false;
    };
    let Some(segments) = url.path_segments() else {
        return false;
    };
    let parts = segments.collect::<Vec<_>>();
    parts.len() == 6
        && parts[0].eq_ignore_ascii_case("rkfsociety")
        && parts[1].eq_ignore_ascii_case("EvoHime")
        && parts[2..4] == ["releases", "download"]
        && parts[4] == tag
        && parts[5] == asset
}

/// Parse and validate the bytes only after checking independently described
/// size and SHA-256 from the exact GitHub release asset metadata.
fn verify_manifest_bytes(
    release: &Release,
    asset: &ReleaseAsset,
    body: &[u8],
) -> Result<(CompatibleManifest, VerifiedCompatibility), String> {
    let release_id = release.id.filter(|id| *id != 0);
    let asset_id = asset.id.filter(|id| *id != 0);
    let digest = asset
        .digest
        .as_deref()
        .and_then(|value| value.strip_prefix("sha256:"))
        .filter(|value| valid_digest(value));
    let (Some(release_id), Some(asset_id), Some(digest)) = (release_id, asset_id, digest) else {
        return Err("updater: нет подтверждённой идентичности или SHA-256 compatible asset".into());
    };
    if release.tag_name != "compatibility"
        || asset.name != MANIFEST_ASSET
        || asset.size != Some(body.len() as u64)
        || body.is_empty()
        || body.len() > MAX_JSON_RESPONSE_BYTES
        || hex::encode(sha2::Sha256::digest(body)) != digest
    {
        return Err("updater: размер или digest compatible manifest не совпадает".into());
    }
    let text = std::str::from_utf8(body)
        .map_err(|_| "updater: compatible manifest не является UTF-8".to_owned())?;
    let manifest: CompatibleManifest = parse_json_body(text, "pinned compatible manifest")?;
    validate_compatible_manifest(&manifest)?;
    // Normal updater forward compatibility may ignore unknown modules, but a
    // pinned exact component set must not silently omit one.
    if manifest
        .components
        .iter()
        .any(|component| !MODULE_IDS.contains(&component.id.as_str()))
    {
        return Err("updater: pinned compatible set содержит неподдерживаемый модуль".into());
    }
    Ok((
        manifest,
        VerifiedCompatibility {
            release_id,
            asset_id,
            manifest_sha256: digest.to_owned(),
        },
    ))
}

/// Fresh network evidence only. Deliberately never uses or writes the normal
/// compatibility fallback cache; release metadata and bytes must agree now.
pub(super) fn read_verified_compatible_manifest(
    client: &UpdaterHttpClient,
    repository: &str,
) -> Result<(CompatibleManifest, VerifiedCompatibility), String> {
    if !repository.eq_ignore_ascii_case(OFFICIAL_REPOSITORY) {
        return Err(
            "updater: pinned plan доступен только для официального EvoHime repository".into(),
        );
    }
    let release: Release = get_json(
        client,
        &format!("https://api.github.com/repos/{OFFICIAL_REPOSITORY}/releases/tags/compatibility"),
        "pinned compatible release",
    )?;
    let mut matched = release
        .assets
        .iter()
        .filter(|asset| asset.name == MANIFEST_ASSET);
    let asset = matched
        .next()
        .ok_or_else(|| "updater: compatible manifest asset отсутствует".to_owned())?;
    if matched.next().is_some()
        || release.tag_name != "compatibility"
        || !is_pinned_release_asset_url(
            &asset.browser_download_url,
            repository,
            "compatibility",
            MANIFEST_ASSET,
        )
        || asset
            .size
            .is_none_or(|size| size == 0 || size > MAX_JSON_RESPONSE_BYTES as u64)
    {
        return Err("updater: некорректная идентичность compatible manifest asset".into());
    }
    let response = client
        .get(&asset.browser_download_url)
        .send()
        .map_err(|_| "updater: не удалось получить свежий compatible manifest".to_owned())?;
    if !response.status().is_success() {
        return Err(format!(
            "updater: pinned compatible manifest HTTP {}",
            response.status()
        ));
    }
    let mut body = Vec::new();
    response
        .take((MAX_JSON_RESPONSE_BYTES + 1) as u64)
        .read_to_end(&mut body)
        .map_err(|_| "updater: не удалось прочитать свежий compatible manifest".to_owned())?;
    verify_manifest_bytes(&release, asset, &body)
}

#[derive(Serialize)]
struct PlanIdentity<'a> {
    schema: &'static str,
    repository: &'static str,
    release_id: u64,
    asset_id: u64,
    compatible_manifest_sha256: &'a str,
    installed: Vec<ModuleRecord>,
    updates: &'a [UpdateCandidate],
}

/// Binds the exact validated native plan, including its initial installation
/// snapshot. No updater self-bootstrap or listener-runtime substitution is
/// allowed: both need separate additional evidence/handoff first.
pub(super) fn build_pinned_plan(
    verified: &VerifiedCompatibility,
    installed: &InstalledManifest,
    updates: &[UpdateCandidate],
) -> Result<Option<PinnedPlanStatus>, String> {
    if updates.is_empty() {
        return Ok(None);
    }
    if updates.iter().any(|update| {
        !MODULE_IDS.contains(&update.module.as_str())
            || matches!(update.module.as_str(), "updater" | "listener-runtime")
            || update.size == 0
            || update.size > MAX_UPDATE_ARTIFACT_BYTES
            || !valid_digest(&update.sha256.to_ascii_lowercase())
    }) {
        return Err(
            "updater: pinned plan содержит модуль, требующий отдельной проверки/самообновления"
                .into(),
        );
    }
    let mut installed = installed.components.clone();
    installed.sort_by(|left, right| left.id.cmp(&right.id));
    for module in &mut installed {
        module.dependencies.sort();
    }
    let identity = PlanIdentity {
        schema: "evohime.pinned-compatible-plan.v1",
        repository: OFFICIAL_REPOSITORY,
        release_id: verified.release_id,
        asset_id: verified.asset_id,
        compatible_manifest_sha256: &verified.manifest_sha256,
        installed,
        updates,
    };
    let encoded = serde_json::to_vec(&identity)
        .map_err(|_| "updater: не удалось сформировать pinned plan".to_owned())?;
    let mut digest = sha2::Sha256::new();
    digest.update(b"evohime.pinned-compatible-plan.v1\0");
    digest.update(encoded);
    Ok(Some(PinnedPlanStatus {
        plan_id: hex::encode(digest.finalize()),
        compatible_manifest_sha256: verified.manifest_sha256.clone(),
        release_id: verified.release_id,
        asset_id: verified.asset_id,
        components: updates
            .iter()
            .map(|update| PinnedComponentStatus {
                module: update.module.clone(),
                installed: update.installed.clone(),
                available: update.available.clone(),
                artifact: update.artifact.clone(),
                size: update.size,
                sha256: update.sha256.to_ascii_lowercase(),
            })
            .collect(),
        stage_verified: false,
    }))
}

pub(super) fn verify_expected_plan(
    plan: Option<&PinnedPlanStatus>,
    expected: &str,
) -> Result<(), String> {
    if !valid_digest(expected) || plan.is_none_or(|value| value.plan_id != expected) {
        return Err("updater: совместимый комплект или установленные версии изменились; требуется новый pinned plan".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    fn compatible_bytes() -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({
            "schema":"evohime.compatible-set.v1","product":"EvoHime","os":"windows","architecture":"x64",
            "updater":{"minimum_version":"0.0.1","update_first":true},
            "components":[
                {"id":"updater","version":"0.0.1","release_tag":"module-updater-v0.0.1","manifest_asset":"updater.manifest.json","artifact":"updater.zip","size":10,"sha256":"a".repeat(64),"restart":"updater"},
                {"id":"core","version":"0.0.2","release_tag":"module-core-v0.0.2","manifest_asset":"core.manifest.json","artifact":"evohime-core.exe","size":20,"sha256":"b".repeat(64),"dependencies":["updater"],"restart":"core"}
            ]
        })).unwrap()
    }

    fn asset(body: &[u8]) -> ReleaseAsset {
        ReleaseAsset {
            id: Some(12), size: Some(body.len() as u64),
            digest: Some(format!("sha256:{}",hex::encode(sha2::Sha256::digest(body)))),
            name: MANIFEST_ASSET.into(),
            browser_download_url: format!("https://github.com/{OFFICIAL_REPOSITORY}/releases/download/compatibility/{MANIFEST_ASSET}"),
        }
    }

    fn release() -> Release {
        Release {
            tag_name: "compatibility".into(),
            assets: Vec::new(),
            id: Some(34),
        }
    }

    fn candidate(module: &str) -> UpdateCandidate {
        UpdateCandidate {
            module: module.into(), installed: "0.0.1".into(), available: "0.0.2".into(),
            summary: String::new(), changes: Vec::new(), dependencies: Vec::new(),
            restart: "core".into(), artifact: format!("{module}.exe"),
            size: 20, sha256: "b".repeat(64),
            download_url: format!("https://github.com/{OFFICIAL_REPOSITORY}/releases/download/module-{module}-v0.0.2/{module}.exe"),
        }
    }

    #[test]
    fn exact_fresh_manifest_asset_identity_and_digest_required() {
        let body = compatible_bytes();
        let asset = asset(&body);
        let release = release();
        let (_, proof) = verify_manifest_bytes(&release, &asset, &body).unwrap();
        assert_eq!(proof.release_id, 34);
        assert_eq!(proof.asset_id, 12);
        let mut tampered = body.clone();
        let i = tampered.iter().position(|byte| *byte == b'E').unwrap();
        tampered[i] = b'e';
        assert!(verify_manifest_bytes(&release, &asset, &tampered).is_err());
        let mut no_digest = self::asset(&body);
        no_digest.digest = None;
        assert!(verify_manifest_bytes(&release, &no_digest, &body).is_err());
        let mut no_id = self::asset(&body);
        no_id.id = None;
        assert!(verify_manifest_bytes(&release, &no_id, &body).is_err());
        let mut wrong_size = self::asset(&body);
        wrong_size.size = Some(body.len() as u64 + 1);
        assert!(verify_manifest_bytes(&release, &wrong_size, &body).is_err());
        let mut unknown: serde_json::Value = serde_json::from_slice(&body).unwrap();
        unknown["components"][1]["id"] = serde_json::json!("unrecognized");
        let body = serde_json::to_vec(&unknown).unwrap();
        assert!(verify_manifest_bytes(&release, &self::asset(&body), &body).is_err());
        assert!(is_pinned_release_asset_url(
            &asset.browser_download_url,
            OFFICIAL_REPOSITORY,
            "compatibility",
            MANIFEST_ASSET
        ));
        assert!(!is_pinned_release_asset_url("https://github.com/other/EvoHime/releases/download/compatibility/evohime.compatible.json", OFFICIAL_REPOSITORY, "compatibility", MANIFEST_ASSET));
        assert!(!is_pinned_release_asset_url(
            &asset.browser_download_url,
            OFFICIAL_REPOSITORY,
            "other",
            MANIFEST_ASSET
        ));
    }

    #[test]
    fn plan_hash_binds_manifest_installed_set_and_selected_artifact_order() {
        let body = compatible_bytes();
        let (_, verified) = verify_manifest_bytes(&release(), &asset(&body), &body).unwrap();
        let mut installed = InstalledManifest {
            components: vec![
                ModuleRecord {
                    id: "core".into(),
                    version: "0.0.1".into(),
                    dependencies: vec![],
                },
                ModuleRecord {
                    id: "updater".into(),
                    version: "0.0.1".into(),
                    dependencies: vec![],
                },
            ],
        };
        let mut updates = vec![candidate("core"), candidate("cli")];
        let first = build_pinned_plan(&verified, &installed, &updates)
            .unwrap()
            .unwrap();
        assert!(verify_expected_plan(Some(&first), &first.plan_id).is_ok());
        installed.components.reverse();
        assert_eq!(
            build_pinned_plan(&verified, &installed, &updates)
                .unwrap()
                .unwrap()
                .plan_id,
            first.plan_id
        );
        updates.reverse();
        assert_ne!(
            build_pinned_plan(&verified, &installed, &updates)
                .unwrap()
                .unwrap()
                .plan_id,
            first.plan_id
        );
        updates.reverse();
        updates[0].sha256 = "c".repeat(64);
        let changed = build_pinned_plan(&verified, &installed, &updates)
            .unwrap()
            .unwrap();
        assert!(verify_expected_plan(Some(&changed), &first.plan_id).is_err());
        updates[0].sha256 = "b".repeat(64);
        installed.components[0].version = "0.0.0".into();
        assert_ne!(
            build_pinned_plan(&verified, &installed, &updates)
                .unwrap()
                .unwrap()
                .plan_id,
            first.plan_id
        );
        let mut next = verified.clone();
        next.asset_id += 1;
        assert_ne!(
            build_pinned_plan(&next, &installed, &updates)
                .unwrap()
                .unwrap()
                .plan_id,
            first.plan_id
        );
        for module in ["updater", "listener-runtime", "unrecognized"] {
            assert!(build_pinned_plan(&verified, &installed, &[candidate(module)]).is_err());
        }
        assert!(verify_expected_plan(None, &first.plan_id).is_err());
    }

    #[test]
    fn pinned_mode_never_applies_and_accepts_only_exact_grammar() {
        let digest = "a".repeat(64);
        let id = "11111111-1111-4111-8111-111111111111";
        assert_eq!(
            pin_mode(&args(&[
                "exe",
                "--check",
                "--pin-compatible-plan",
                "--plan-request-id",
                id
            ]))
            .unwrap(),
            PinMode::Check {
                request_id: id.into()
            },
        );
        assert_eq!(
            pin_mode(&args(&[
                "exe",
                "--stage",
                "--expected-compatible-plan",
                &digest,
                "--plan-request-id",
                id
            ]))
            .unwrap(),
            PinMode::Stage {
                request_id: id.into(),
                expected: digest.clone()
            },
        );
        for invalid in [
            args(&[
                "exe",
                "--apply",
                "--expected-compatible-plan",
                &digest,
                "--plan-request-id",
                id,
            ]),
            args(&[
                "exe",
                "--apply",
                &format!("--expected-compatible-plan={digest}"),
            ]),
            args(&[
                "exe",
                "--stage",
                "--expected-compatible-plan",
                "latest",
                "--plan-request-id",
                id,
            ]),
            args(&[
                "exe",
                "--check",
                "--pin-compatible-plan",
                "--plan-request-id",
                id,
                "--launch",
            ]),
            args(&[
                "exe",
                "--stage",
                "--check",
                "--expected-compatible-plan",
                &digest,
                "--plan-request-id",
                id,
            ]),
            args(&[
                "exe",
                "--check",
                "--pin-compatible-plan",
                "--plan-request-id",
                id,
                "--verify-bootstrap",
            ]),
            args(&[
                "exe",
                "--stage",
                "--expected-compatible-plan",
                &digest,
                "--plan-request-id",
                id,
                "--resume-self-update",
            ]),
            args(&[
                "exe",
                "--stage",
                "--expected-compatible-plan",
                &digest,
                "--plan-request-id",
                id,
                "--expected-compatible-plan",
                &digest,
            ]),
            args(&[
                "exe",
                "--check",
                "--pin-compatible-plan",
                "--plan-request-id",
                id,
                "--wait-pid=123",
            ]),
            args(&[
                "exe",
                "--check",
                "--pin-compatible-plan",
                "--plan-request-id",
                id,
                "--bootstrap-size",
                "123",
            ]),
            args(&[
                "exe",
                "--check",
                "--pin-compatible-plan",
                "--plan-request-id",
                id,
                "unrecognized",
            ]),
            args(&[
                "exe",
                "--check",
                "--pin-compatible-plan",
                "--plan-request-id",
                id,
                "--plan-request-id",
                id,
            ]),
            args(&[
                "exe",
                "--check",
                "--pin-compatible-plan",
                "--plan-request-id",
                "not-a-uuid",
            ]),
            args(&["exe", "--check", "--pin-compatible-plan"]),
            args(&["exe", "--apply", "--plan-request-id", id]),
            args(&[
                "exe",
                "--check",
                "--pin-compatible-plan",
                "--plan-request-id",
                id,
                "--install-dir",
                "relative",
            ]),
        ] {
            assert!(pin_mode(&invalid).is_err());
        }
        assert_eq!(
            pin_mode(&args(&["exe", "--apply"])).unwrap(),
            PinMode::Ordinary
        );
    }

    #[test]
    fn dedicated_receipt_fences_generations_including_no_updates_and_write_failure() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("update-state");
        fs::create_dir(&state).unwrap();
        let ordinary = state.join("updater.json");
        fs::write(&ordinary, b"old ordinary status").unwrap();
        let path = state.join(RECEIPT_FILE);
        let body = compatible_bytes();
        let (_, proof) = verify_manifest_bytes(&release(), &asset(&body), &body).unwrap();
        let mut plan = build_pinned_plan(
            &proof,
            &InstalledManifest { components: vec![] },
            &[candidate("core")],
        )
        .unwrap()
        .unwrap();
        let first = PinMode::Stage {
            request_id: "11111111-1111-4111-8111-111111111111".into(),
            expected: plan.plan_id.clone(),
        };
        let second = PinMode::Check {
            request_id: "22222222-2222-4222-8222-222222222222".into(),
        };
        assert!(write_receipt(dir.path(), &first, Some(&plan)).is_err());
        plan.stage_verified = true;
        write_receipt(dir.path(), &first, Some(&plan)).unwrap();
        let original = fs::read(&path).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&original).unwrap();
        assert_eq!(value["request_id"], first.request_id().unwrap());
        assert_eq!(value["action"], "stage");
        assert_eq!(value["phase"], "staged");
        assert_eq!(value["pinned_plan"]["stage_verified"], true);
        assert!(prepare_receipt(dir.path(), &first).is_err());

        // The current generation cannot claim success if its target write
        // fails, even though a valid older receipt is still present.
        let temp = state.join(format!(
            "pinned-plan-receipt-{}.tmp",
            second.request_id().unwrap()
        ));
        fs::write(&temp, b"preexisting object").unwrap();
        assert!(write_receipt(dir.path(), &second, None).is_err());
        assert_eq!(fs::read(&path).unwrap(), original);
        assert_eq!(fs::read(&temp).unwrap(), b"preexisting object");
        fs::remove_file(&temp).unwrap();
        write_receipt(dir.path(), &second, None).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(value["request_id"], second.request_id().unwrap());
        assert_eq!(value["action"], "check");
        assert_eq!(value["phase"], "up-to-date");
        assert!(value["pinned_plan"].is_null());
        assert_eq!(fs::read(&ordinary).unwrap(), b"old ordinary status");

        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        assert!(write_receipt(dir.path(), &first, Some(&plan)).is_err());
    }

    #[test]
    fn strict_pin_rejects_recorded_worker_mismatch_without_normalization() {
        let mut installed = InstalledManifest {
            components: vec![ModuleRecord {
                id: "updater".into(),
                version: "0.0.2".into(),
                dependencies: vec![],
            }],
        };
        assert!(validate_recorded_updater(&installed, "0.0.1").is_err());
        assert_eq!(installed.components[0].version, "0.0.2");
        assert!(validate_recorded_updater(&installed, "0.0.3").is_err());
        assert!(validate_recorded_updater(&installed, "0.0.2").is_ok());
        installed.components[0].version = "0.0.02".into();
        assert!(validate_recorded_updater(&installed, "0.0.2").is_err());
        installed.components.clear();
        assert!(validate_recorded_updater(&installed, "0.0.2").is_err());
    }

    #[test]
    fn pinned_stage_rebuilds_stale_extraction_from_exact_cached_archive() {
        let dir = tempfile::tempdir().unwrap();
        let staging = dir.path().join("update-staging");
        fs::create_dir_all(staging.join("ui-bundle")).unwrap();
        let archive = staging.join("ui-bundle.zip");
        let mut zip = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
        zip.start_file("index.html", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"verified index").unwrap();
        zip.finish().unwrap();
        let (size, sha256) = stream_file_hash(&archive).unwrap();
        let mut update = candidate("ui-bundle");
        update.artifact = "ui-bundle.zip".into();
        update.size = size;
        update.sha256 = sha256.clone();
        fs::write(staging.join("ui-bundle/index.html"), b"stale but present").unwrap();
        fs::write(staging.join("ui-bundle/old.html"), b"stale extra").unwrap();
        write_staged_cache_manifest(
            &staging,
            &StagedCacheManifest {
                schema: STAGED_CACHE_SCHEMA,
                modules: vec![StagedCacheEntry {
                    module: update.module.clone(),
                    version: update.available.clone(),
                    size,
                    sha256,
                    artifact: update.artifact.clone(),
                }],
            },
        )
        .unwrap();
        // The normal fast cache predicate only inspects the archive + sentinel.
        assert!(all_updates_already_staged(
            &staging,
            std::slice::from_ref(&update)
        ));
        // No network access is needed; verified cached archive must be reused
        // and copied/rechecked into the bounded existing extractor.
        stage_pinned_updates_into_cache(dir.path(), &[update], &|_, _, _| {}).unwrap();
        assert_eq!(
            fs::read(staging.join("ui-bundle/index.html")).unwrap(),
            b"verified index"
        );
        assert!(!staging.join("ui-bundle/old.html").exists());
    }
}
