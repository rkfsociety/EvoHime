use super::{
    all_updates_already_staged, cleanup_failed_staging, copy_reader_bounded, is_github_api_url,
    is_github_release_asset_url, is_retryable_request_error, is_trusted_github_url,
    isolated_service_exe_names, merge_installed_manifest_to, normalize_github_token,
    parse_git_credential_password, parse_json_body, prune_stale_staged_entries,
    read_installed_module_manifest, read_runtime_version, read_update_config,
    resolve_github_token_with, reuse_verified_runtime_file, stream_file_hash,
    updater_bootstrap_script, updater_first_if_required, updater_http_client,
    validate_compatible_manifest, validate_runtime_manifest, write_staged_cache_manifest,
    write_staged_manifest, CompatibleComponent, CompatibleManifest, RuntimeReleaseEntry,
    RuntimeReleaseManifest, StagedCacheEntry, StagedCacheManifest, UpdateCandidate,
    UpdaterBootstrapPaths, UpdaterLock, UpdaterRequirement, STAGED_CACHE_FILE, STAGED_CACHE_SCHEMA,
};
use sha2::Digest;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

#[test]
fn json_response_reports_an_empty_body_without_a_raw_parser_error() {
    let error = parse_json_body::<serde_json::Value>("  \n", "manifest core").unwrap_err();
    assert_eq!(
        error,
        "updater: manifest core: GitHub вернул пустой ответ вместо JSON"
    );
}

#[test]
fn json_response_reports_invalid_json_with_its_purpose() {
    let error =
        parse_json_body::<serde_json::Value>("<html>", "список GitHub Release").unwrap_err();
    assert!(error.starts_with("updater: список GitHub Release: GitHub вернул некорректный JSON:"));
}

#[test]
fn ignores_a_flag_when_an_argument_value_is_missing() {
    let args = vec![
        "evohime-updater".into(),
        "--manifest".into(),
        "--available".into(),
    ];
    assert!(super::argument_value(&args, "--manifest").is_none());
    assert!(super::argument_value(&args, "--available").is_none());
}

#[test]
fn parses_optional_apply_wait_process_id() {
    let args = vec![
        "evohime-updater".into(),
        "--apply".into(),
        "--wait-pid".into(),
        "42".into(),
    ];
    assert_eq!(
        super::optional_process_id(&args, "--wait-pid").unwrap(),
        Some(42)
    );

    let invalid = vec!["--wait-pid".into(), "not-a-pid".into()];
    assert!(super::optional_process_id(&invalid, "--wait-pid").is_err());
}

#[test]
fn legacy_manifest_reader_accepts_a_utf8_bom() {
    let path = std::env::temp_dir().join(format!(
        "evohime-available-manifest-{}.json",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock is after Unix epoch")
            .as_nanos()
    ));
    fs::write(
        &path,
        b"\xef\xbb\xbf[{\"id\":\"core\",\"version\":\"1.0.0\"}]",
    )
    .expect("write BOM-prefixed manifest");

    let available: Vec<super::ModuleRecord> =
        super::read(path.to_str().expect("temporary path is UTF-8"))
            .expect("BOM-prefixed manifest must parse");
    let _ = fs::remove_file(path);
    assert_eq!(available[0].id, "core");
}

#[test]
fn installed_manifest_reader_accepts_a_utf8_bom() {
    let root = std::env::temp_dir().join(format!(
        "evohime-installed-manifest-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock is after Unix epoch")
            .as_nanos()
    ));
    fs::create_dir_all(&root).expect("create temporary install directory");
    fs::write(
            root.join("evohime.components.json"),
            b"\xef\xbb\xbf{\"components\":[{\"id\":\"core\",\"version\":\"1.0.0\",\"dependencies\":null}]}",
        )
        .expect("write BOM-prefixed installed manifest");

    let manifest =
        read_installed_module_manifest(&root).expect("BOM-prefixed installed manifest must parse");
    let _ = fs::remove_dir_all(root);
    assert_eq!(manifest.components[0].id, "core");
}

#[test]
fn manifest_merge_fails_closed_on_corrupt_existing_manifest() {
    let root = std::env::temp_dir().join(format!(
        "evohime-merge-manifest-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock is after Unix epoch")
            .as_nanos()
    ));
    fs::create_dir_all(&root).expect("create temporary install directory");
    fs::write(root.join("evohime.components.json"), b"not-json").expect("write corrupt manifest");
    let destination = root.join("evohime.components.json.next");

    let error = merge_installed_manifest_to(&root, &[], &destination)
        .expect_err("corrupt manifest must not be replaced with an empty one");
    assert!(!error.is_empty());
    assert!(!destination.exists());
    fs::remove_dir_all(root).expect("remove temporary install directory");
}

#[test]
fn manifest_merge_rejects_duplicate_existing_components() {
    let root = std::env::temp_dir().join(format!(
        "evohime-duplicate-manifest-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock is after Unix epoch")
            .as_nanos()
    ));
    fs::create_dir_all(&root).expect("create temporary install directory");
    fs::write(
        root.join("evohime.components.json"),
        br#"{"components":[{"id":"core","version":"1.0.0"},{"id":"core","version":"1.0.0"}]}"#,
    )
    .expect("write duplicate manifest");
    let destination = root.join("evohime.components.json.next");

    let error = merge_installed_manifest_to(&root, &[], &destination)
        .expect_err("duplicate installed components must be rejected");
    assert!(error.contains("duplicate or invalid installed module id"));
    assert!(!destination.exists());
    fs::remove_dir_all(root).expect("remove temporary install directory");
}

#[test]
fn staged_manifest_keeps_unchanged_dependencies() {
    let root = std::env::temp_dir().join(format!(
        "evohime-staged-manifest-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock is after Unix epoch")
            .as_nanos()
    ));
    fs::create_dir_all(&root).expect("create temporary install directory");
    fs::write(
            root.join("evohime.components.json"),
            br#"{"components":[
                {"id":"core","version":"1.0.0","artifact":"core.exe","path":"core.exe","size":1,"sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","required":true,"restart":"core"}
            ]}"#,
        )
        .expect("write installed manifest");
    let update = UpdateCandidate {
        module: "shell-host".into(),
        installed: "1.0.0".into(),
        available: "1.1.0".into(),
        summary: String::new(),
        changes: vec![],
        dependencies: vec!["core".into()],
        restart: "shell".into(),
        artifact: "shell-host.zip".into(),
        size: 1,
        sha256: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
        download_url: String::new(),
    };
    let destination = root.join("staging").join("evohime.components.json");
    fs::create_dir_all(destination.parent().expect("staging parent")).unwrap();

    write_staged_manifest(&root, &destination, &[&update], None).expect("write marker");
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&destination).expect("read marker")).unwrap();
    evohime_tx::component_manifest::Manifest::parse(
        &fs::read(destination).expect("read transaction marker"),
    )
    .expect("staged marker matches transaction manifest schema");
    let components = value["components"].as_array().unwrap();
    assert_eq!(components.len(), 2);
    assert!(components.iter().any(|item| item["id"] == "core"));
    assert!(components
        .iter()
        .any(|item| { item["id"] == "shell-host" && item["dependencies"][0] == "core" }));
    fs::remove_dir_all(root).expect("remove temporary install directory");
}

#[test]
fn staged_manifest_strips_runtime_dependency_from_updated_listener() {
    let root = std::env::temp_dir().join(format!(
        "evohime-updated-listener-manifest-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock is after unix epoch")
            .as_nanos()
    ));
    fs::create_dir_all(&root).expect("create temporary install directory");
    fs::write(
        root.join("evohime.components.json"),
        br#"{"components":[{"id":"core","version":"1.0.0","dependencies":[]}]}"#,
    )
    .expect("write installed manifest");
    let update = UpdateCandidate {
        module: "listener".into(),
        installed: "1.0.0".into(),
        available: "1.1.0".into(),
        summary: String::new(),
        changes: vec![],
        dependencies: vec!["core".into(), "listener-runtime".into()],
        restart: "listener".into(),
        artifact: "evohime-listener.exe".into(),
        size: 1,
        sha256: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
        download_url: String::new(),
    };
    let destination = root.join("staging").join("evohime.components.json");
    fs::create_dir_all(destination.parent().expect("staging parent")).unwrap();

    write_staged_manifest(&root, &destination, &[&update], None).expect("write marker");
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&destination).expect("read marker")).unwrap();
    let listener = value["components"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == "listener")
        .expect("listener component");
    assert_eq!(listener["dependencies"], serde_json::json!(["core"]));
    fs::remove_dir_all(root).expect("remove temporary install directory");
}

#[test]
fn staged_manifest_repairs_legacy_listener_runtime_dependency() {
    let root = std::env::temp_dir().join(format!(
        "evohime-legacy-runtime-manifest-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock is after Unix epoch")
            .as_nanos()
    ));
    fs::create_dir_all(&root).expect("create temporary install directory");
    fs::write(
        root.join("evohime.components.json"),
        br#"{"components":[
                {"id":"core","version":"1.0.0","dependencies":[]},
                {"id":"listener","version":"1.0.0","dependencies":["core","listener-runtime"]}
            ]}"#,
    )
    .expect("write legacy installed manifest");
    let destination = root.join("staging").join("evohime.components.json");
    fs::create_dir_all(destination.parent().expect("staging parent")).unwrap();

    write_staged_manifest(&root, &destination, &[], None).expect("write marker");
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(destination).expect("read marker")).unwrap();
    let listener = value["components"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == "listener")
        .expect("listener component");
    assert_eq!(listener["dependencies"], serde_json::json!(["core"]));

    let merged_destination = root.join("evohime.components.json.next");
    merge_installed_manifest_to(&root, &[], &merged_destination).expect("merge marker");
    let merged: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(merged_destination).expect("read merged marker"))
            .unwrap();
    let merged_listener = merged["components"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == "listener")
        .expect("merged listener component");
    assert_eq!(merged_listener["dependencies"], serde_json::json!(["core"]));
    fs::remove_dir_all(root).expect("remove temporary install directory");
}

#[test]
fn staged_manifest_repairs_legacy_single_dependency_values() {
    let root = std::env::temp_dir().join(format!(
        "evohime-legacy-dependency-manifest-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock is after UNIX epoch")
            .as_nanos()
    ));
    fs::create_dir_all(&root).expect("create temporary install directory");
    fs::write(
        root.join("evohime.components.json"),
        br#"{"components":[
                {"id":"core","version":"1.0.0","dependencies":"supervisor"},
                {"id":"cli","version":"1.0.0","dependencies":"core"},
                {"id":"listener","version":"1.0.0","dependencies":null}
            ]}"#,
    )
    .expect("write legacy installed manifest");
    let destination = root.join("staging").join("evohime.components.json");
    fs::create_dir_all(destination.parent().expect("staging parent")).unwrap();

    write_staged_manifest(&root, &destination, &[], None).expect("write marker");
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(destination).expect("read marker")).unwrap();
    let components = value["components"].as_array().unwrap();
    let core = components
        .iter()
        .find(|item| item["id"] == "core")
        .expect("core component");
    let cli = components
        .iter()
        .find(|item| item["id"] == "cli")
        .expect("cli component");
    assert_eq!(core["dependencies"], serde_json::json!(["supervisor"]));
    assert_eq!(cli["dependencies"], serde_json::json!(["core"]));
    let listener = components
        .iter()
        .find(|item| item["id"] == "listener")
        .expect("listener component");
    assert_eq!(listener["dependencies"], serde_json::json!([]));
    fs::remove_dir_all(root).expect("remove temporary install directory");
}

#[test]
fn streams_shell_host_hash_and_reports_size() {
    let path = std::env::temp_dir().join(format!(
        "evohime-shell-hash-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock is after Unix epoch")
            .as_nanos()
    ));
    fs::write(&path, b"shell-host").expect("write shell host");
    let (size, hash) = stream_file_hash(&path).expect("hash shell host");
    assert_eq!(size, 10);
    assert_eq!(hash, hex::encode(sha2::Sha256::digest(b"shell-host")));
    fs::remove_file(path).expect("remove shell host");
}

#[test]
fn bounded_archive_copy_rejects_expansion_over_limit() {
    let mut output = Vec::new();
    let error = copy_reader_bounded(&mut std::io::Cursor::new(b"1234"), &mut output, 3)
        .expect_err("archive expansion must be bounded");
    assert!(error.contains("лимит распаковки"));
    assert!(output.len() <= 3);
}

#[test]
fn failed_archive_extraction_removes_partial_destination() {
    let root = std::env::temp_dir().join(format!(
        "evohime-archive-cleanup-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock is after Unix epoch")
            .as_nanos()
    ));
    fs::create_dir_all(root.join("destination")).expect("create destination");
    fs::write(root.join("destination/partial"), b"partial").expect("write partial file");
    fs::write(root.join("broken.zip"), b"not a zip").expect("write broken archive");

    assert!(super::extract_ui_bundle(&root.join("broken.zip"), &root.join("destination")).is_err());
    assert!(!root.join("destination").exists());
    fs::remove_dir_all(root).expect("remove temporary archive directory");
}

#[test]
fn updater_package_requires_worker_and_electron_ui() {
    let root = std::env::temp_dir().join(format!(
        "evohime-updater-package-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock is after Unix epoch")
            .as_nanos()
    ));
    fs::create_dir_all(&root).expect("create temporary updater package directory");
    let archive_path = root.join("updater.zip");
    let file = fs::File::create(&archive_path).expect("create updater archive");
    let mut archive = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default();
    let mut worker = vec![0u8; 0x5a];
    worker[..2].copy_from_slice(b"MZ");
    worker[0x3c..0x40].copy_from_slice(&(0x40u32).to_le_bytes());
    worker[0x40..0x44].copy_from_slice(b"PE\0\0");
    worker[0x44..0x46].copy_from_slice(&0x8664u16.to_le_bytes());
    worker[0x54..0x56].copy_from_slice(&2u16.to_le_bytes());
    worker[0x58..0x5a].copy_from_slice(&0x20bu16.to_le_bytes());
    for (name, content) in [
        ("updater/EvoHimeUpdater.exe", b"ui".as_slice()),
        ("updater/resources/app.asar", b"asar".as_slice()),
    ] {
        archive
            .start_file(name, options)
            .expect("start updater entry");
        archive.write_all(content).expect("write updater entry");
    }
    archive
        .start_file("evohime-updater.exe", options)
        .expect("start updater worker entry");
    archive
        .write_all(&worker)
        .expect("write updater worker entry");
    archive.finish().expect("finish updater archive");

    super::extract_updater_package(&archive_path, &root.join("destination"))
        .expect("complete updater package must extract");
    assert!(root.join("destination/evohime-updater.exe").is_file());
    assert!(root
        .join("destination/updater/EvoHimeUpdater.exe")
        .is_file());
    // Recovery must re-extract from the verified ZIP, never execute a stale staged EXE.
    let staging = root.join("update-staging");
    fs::create_dir_all(staging.join("updater/resources")).unwrap();
    fs::create_dir_all(root.join("update-state")).unwrap();
    fs::copy(&archive_path, staging.join("updater.zip")).unwrap();
    fs::write(staging.join("evohime-updater.exe.next"), b"stale").unwrap();
    fs::write(staging.join("updater/resources/app.asar"), b"bad").unwrap();
    let (size, sha256) = super::stream_file_hash(&archive_path).unwrap();
    let mut update = UpdateCandidate {
        module: "updater".into(),
        installed: "0.0.0173".into(),
        available: "0.0.0174".into(),
        summary: String::new(),
        changes: vec![],
        dependencies: vec![],
        restart: "updater".into(),
        artifact: "updater.zip".into(),
        size,
        sha256: "0".repeat(64),
        download_url: String::new(),
    };
    assert!(super::prepare_verified_recovery_worker(&root, &update).is_err());
    update.sha256 = sha256;
    let prepared = super::prepare_verified_recovery_worker(&root, &update).unwrap();
    assert_eq!(fs::read(&prepared.executable).unwrap(), worker);
    assert_eq!(
        fs::read(staging.join("evohime-updater.exe.next")).unwrap(),
        worker
    );
    assert_eq!(
        fs::read(staging.join("updater/resources/app.asar")).unwrap(),
        b"asar"
    );
    // A detached rollback consumed the worker .next but left the archive.
    fs::remove_file(staging.join("evohime-updater.exe.next")).unwrap();
    fs::write(staging.join("updater/resources/app.asar"), b"stale").unwrap();
    super::stage_updates_into_cache_with(
        &root,
        &[update.clone()],
        &|_, _, _| {},
        &mut |_, _, _| panic!("the verified cached ZIP must not be downloaded again"),
    )
    .expect("restore worker and UI from cached archive");
    assert_eq!(
        fs::read(staging.join("evohime-updater.exe.next")).unwrap(),
        worker
    );
    assert_eq!(
        fs::read(staging.join("updater/resources/app.asar")).unwrap(),
        b"asar"
    );

    // A corrupt retained ZIP is not trusted and must use the verified download.
    fs::remove_file(staging.join("evohime-updater.exe.next")).unwrap();
    fs::write(staging.join("updater.zip"), b"corrupt").unwrap();
    let mut downloads = 0;
    super::stage_updates_into_cache_with(&root, &[update], &|_, _, _| {}, &mut |_, target, _| {
        downloads += 1;
        fs::copy(&archive_path, target).map_err(|error| error.to_string())?;
        Ok(())
    })
    .expect("replace corrupt archive");
    assert_eq!(downloads, 1);
    assert_eq!(
        fs::read(staging.join("evohime-updater.exe.next")).unwrap(),
        worker
    );
    fs::remove_dir_all(root).expect("remove temporary updater package directory");
}

#[test]
fn archive_entry_count_is_bounded() {
    let root = std::env::temp_dir().join(format!(
        "evohime-archive-entries-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock is after Unix epoch")
            .as_nanos()
    ));
    fs::create_dir_all(&root).expect("create temporary archive directory");
    let archive_path = root.join("many-entries.zip");
    let file = fs::File::create(&archive_path).expect("create archive");
    let mut archive = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default();
    for index in 0..=super::MAX_ARCHIVE_ENTRIES {
        archive
            .start_file(format!("entry-{index}"), options)
            .expect("start archive entry");
    }
    archive.finish().expect("finish archive");

    let error = super::extract_ui_bundle(&archive_path, &root.join("destination"))
        .expect_err("archives with too many entries must be rejected");
    assert!(error.contains("слишком много записей"));
    fs::remove_dir_all(root).expect("remove temporary archive directory");
}

#[test]
fn duplicate_archive_paths_are_rejected() {
    let root = std::env::temp_dir().join(format!(
        "evohime-archive-duplicate-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock is after Unix epoch")
            .as_nanos()
    ));
    fs::create_dir_all(&root).expect("create temporary archive directory");
    let archive_path = root.join("duplicate.zip");
    let file = fs::File::create(&archive_path).expect("create archive");
    let mut archive = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default();
    archive
        .start_file("index.html", options)
        .expect("start first entry");
    archive.write_all(b"first").expect("write first entry");
    archive
        .start_file("./index.html", options)
        .expect("start duplicate entry");
    archive.write_all(b"second").expect("write duplicate entry");
    archive.finish().expect("finish archive");

    let error = super::extract_ui_bundle(&archive_path, &root.join("destination"))
        .expect_err("duplicate archive paths must be rejected");
    assert!(error.contains("повторяющийся путь"));
    fs::remove_dir_all(root).expect("remove temporary archive directory");
}

#[test]
fn archive_paths_reject_windows_only_separators_and_streams() {
    // `zip` normalizes entry names itself, so the raw name is what must not
    // smuggle a backslash-separated path past the component checks.
    assert!(super::normalize_enclosed_archive_path(
        r"assets\app.js",
        Some(PathBuf::from("assets").join("app.js"))
    )
    .is_none());
    assert!(super::normalize_archive_path(Path::new("assets/app.js:stream")).is_none());
    assert_eq!(
        super::normalize_enclosed_archive_path(
            "assets/app.js",
            Some(PathBuf::from("assets").join("app.js"))
        ),
        Some(PathBuf::from("assets").join("app.js"))
    );
}

#[test]
fn failed_listener_runtime_update_removes_staging() {
    let root = std::env::temp_dir().join(format!(
        "evohime-runtime-cleanup-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock is after Unix epoch")
            .as_nanos()
    ));
    let staging = root.join("update-staging/listener-runtime");
    fs::create_dir_all(&staging).expect("create runtime staging");
    fs::write(staging.join("partial.bin"), b"partial").expect("write partial runtime");

    let result = cleanup_failed_staging(&staging, Err("download failed".to_owned()));
    assert!(result.is_err());
    assert!(!staging.exists());
    fs::remove_dir_all(root).expect("remove temporary runtime directory");
}

#[test]
fn successful_update_cleans_staging_unless_bootstrap_needs_it() {
    let root = std::env::temp_dir().join(format!(
        "evohime-staging-cleanup-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock is after Unix epoch")
            .as_nanos()
    ));
    let staging = root.join("update-staging");
    fs::create_dir_all(&staging).expect("create staging");
    super::cleanup_completed_staging(&staging, false);
    assert!(!staging.exists());

    fs::create_dir_all(&staging).expect("recreate staging");
    super::cleanup_completed_staging(&staging, true);
    assert!(staging.exists());
    fs::remove_dir_all(root).expect("remove temporary staging directory");
}

#[test]
fn orphaned_updater_handoff_requires_valid_marker_and_no_active_bootstrap() {
    let root = test_temp_dir("orphaned-handoff");
    let marker = root.join("updater-relaunch.pending");
    assert_eq!(super::orphaned_updater_handoff(&root).unwrap(), None);
    for contents in [
        b"0.0.0173\npid:15900\n".as_slice(),
        b"0.0.0173\r\npid:15900\r\n",
    ] {
        fs::write(&marker, contents).unwrap();
        assert_eq!(
            super::orphaned_updater_handoff(&root).unwrap(),
            Some("0.0.0173".into())
        );
    }
    for name in [
        "updater-bootstrap-15900.cmd",
        "updater-replace-source-15900.exe",
    ] {
        let guard = root.join(name);
        fs::write(&guard, b"active").unwrap();
        assert!(super::orphaned_updater_handoff(&root).is_err());
        fs::remove_file(guard).unwrap();
    }
    fs::write(&marker, b"invalid\npid:0\n").unwrap();
    assert!(super::orphaned_updater_handoff(&root).is_err());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn updater_relaunch_marker_matches_windows_line_contract() {
    let root = std::env::temp_dir().join(format!(
        "evohime-bootstrap-marker-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock is after Unix epoch")
            .as_nanos()
    ));
    fs::create_dir_all(&root).expect("create bootstrap state directory");
    let marker = root.join("updater-relaunch.pending");
    super::write_updater_relaunch_marker(&marker, "0.0.0173", 15900).expect("write marker");
    assert_eq!(
        fs::read(&marker).expect("read marker"),
        b"0.0.0173\r\npid:15900\r\n"
    );

    #[cfg(windows)]
    {
        let find_pid = |pid: u32| {
            std::process::Command::new("findstr.exe")
                .arg("/X")
                .arg(format!("/C:pid:{pid}"))
                .arg(&marker)
                .output()
                .expect("run actual Windows findstr")
                .status
                .code()
        };
        assert_eq!(find_pid(15900), Some(0), "owning PID must match");
        assert_eq!(find_pid(1590), Some(1), "PID prefix must not match");
        assert_eq!(find_pid(15901), Some(1), "stale PID must not match");
    }
    fs::remove_dir_all(root).expect("remove temporary bootstrap directory");
}

#[test]
fn bootstrap_failure_cleanup_removes_script_and_marker() {
    let root = std::env::temp_dir().join(format!(
        "evohime-bootstrap-cleanup-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock is after Unix epoch")
            .as_nanos()
    ));
    fs::create_dir_all(&root).expect("create bootstrap state directory");
    let script = root.join("updater-bootstrap.cmd");
    let marker = root.join("updater-relaunch.pending");
    let source_guard = root.join("updater-bootstrap-source.exe");
    fs::write(&script, b"script").expect("write script");
    fs::write(&marker, b"pending").expect("write marker");
    fs::write(&source_guard, b"source").expect("write source guard");

    super::cleanup_bootstrap_files(&script, &marker, &source_guard);
    assert!(!script.exists());
    assert!(!marker.exists());
    assert!(!source_guard.exists());
    fs::remove_dir_all(root).expect("remove temporary bootstrap directory");
}

#[test]
fn manifest_merge_removes_temporary_file_after_rename_failure() {
    let root = std::env::temp_dir().join(format!(
        "evohime-merge-cleanup-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock is after Unix epoch")
            .as_nanos()
    ));
    fs::create_dir_all(&root).expect("create temporary install directory");
    fs::write(
        root.join("evohime.components.json"),
        br#"{"components":[]}"#,
    )
    .expect("write manifest");
    let destination = root.join("blocked.json");
    fs::create_dir(&destination).expect("create blocking destination");

    assert!(merge_installed_manifest_to(&root, &[], &destination).is_err());
    assert!(!root.join("blocked.json.tmp").exists());
    fs::remove_dir_all(root).expect("remove temporary install directory");
}

#[test]
fn compatible_manifest_accepts_nullable_string_arrays_from_github() {
    let manifest: CompatibleManifest = parse_json_body(
        r#"{
                "schema":"evohime.compatible-set.v1",
                "product":"EvoHime",
                "os":"windows",
                "architecture":"x64",
                "updater":{"minimum_version":"1.0.0","update_first":true},
                "components":[{
                    "id":"listener-runtime",
                    "version":"1.0.0",
                    "release_tag":"module-listener-runtime-v1.0.0",
                    "manifest_asset":"listener-runtime.json",
                    "artifact":null,
                    "size":0,
                    "sha256":"",
                    "dependencies":null,
                    "restart":"listener",
                    "changes":null
                }]
            }"#,
        "манифест совместимого комплекта",
    )
    .expect("nullable arrays must be accepted");

    assert!(manifest.components[0].dependencies.is_empty());
    assert!(manifest.components[0].changes.is_empty());
}

#[test]
fn compatible_manifest_binds_components_to_exact_release_tags() {
    let mut manifest = CompatibleManifest {
        schema: "evohime.compatible-set.v1".into(),
        product: "EvoHime".into(),
        os: "windows".into(),
        architecture: "x64".into(),
        updater: UpdaterRequirement {
            minimum_version: "1.0.0".into(),
            update_first: true,
        },
        components: vec![
            CompatibleComponent {
                id: "updater".into(),
                version: "1.1.0".into(),
                release_tag: "module-updater-v1.1.0".into(),
                manifest_asset: "updater.manifest.json".into(),
                artifact: Some("updater.zip".into()),
                size: 10,
                sha256: "a".repeat(64),
                dependencies: vec![],
                restart: "updater".into(),
                protocol: "desktop-ipc-v1".into(),
                summary: String::new(),
                changes: vec![],
            },
            CompatibleComponent {
                id: "core".into(),
                version: "1.0.0".into(),
                release_tag: "module-core-v1.0.0".into(),
                manifest_asset: "core.manifest.json".into(),
                artifact: Some("evohime-core.exe".into()),
                size: 10,
                sha256: "b".repeat(64),
                dependencies: vec!["updater".into()],
                restart: "core".into(),
                protocol: "desktop-ipc-v1".into(),
                summary: String::new(),
                changes: vec![],
            },
        ],
    };
    for (index, id) in super::MODULE_IDS.iter().enumerate() {
        if manifest
            .components
            .iter()
            .any(|component| component.id == *id)
        {
            continue;
        }
        let version = format!("1.0.{}", index + 1);
        manifest.components.push(CompatibleComponent {
            id: (*id).into(),
            version: version.clone(),
            release_tag: format!("module-{id}-v{version}"),
            manifest_asset: if *id == "listener-runtime" {
                "listener-runtime.json".into()
            } else {
                format!("{id}.manifest.json")
            },
            artifact: (*id != "listener-runtime").then(|| format!("{id}.bin")),
            size: if *id == "listener-runtime" { 0 } else { 10 },
            sha256: if *id == "listener-runtime" {
                String::new()
            } else {
                "c".repeat(64)
            },
            dependencies: vec![],
            restart: "module".into(),
            protocol: "desktop-ipc-v1".into(),
            summary: String::new(),
            changes: vec![],
        });
    }
    assert!(validate_compatible_manifest(&manifest).is_ok());

    let mut installed = super::InstalledManifest {
        components: manifest
            .components
            .iter()
            .map(|component| super::ModuleRecord {
                id: component.id.clone(),
                version: component.version.clone(),
                dependencies: component.dependencies.clone(),
            })
            .collect(),
    };
    assert!(super::compatible_update_modules(&installed, &manifest)
        .unwrap()
        .is_empty());
    // A stale compatibility cache cannot authorize downgrading the actual
    // running worker, even if the mutable inventory says an older version.
    assert!(super::enforce_running_updater_floor(&mut installed, &manifest, "9.0.0").is_err());
    // Fresh bootstraps must still materialize the complete same-version package.
    let mut bootstrap = super::InstalledManifest { components: vec![] };
    super::enforce_running_updater_floor(&mut bootstrap, &manifest, "1.1.0").unwrap();
    assert_eq!(
        super::compatible_update_modules(&bootstrap, &manifest).unwrap(),
        vec!["updater"]
    );
    let core_index = installed
        .components
        .iter()
        .position(|component| component.id == "core")
        .unwrap();
    installed.components[core_index].version = "0.0.0".into();
    assert_eq!(
        super::compatible_update_modules(&installed, &manifest).unwrap(),
        vec!["core"]
    );
    let updater_index = installed
        .components
        .iter()
        .position(|component| component.id == "updater")
        .unwrap();
    installed.components[updater_index].version = "0.0.0".into();
    assert_eq!(
        super::compatible_update_modules(&installed, &manifest).unwrap(),
        vec!["updater"]
    );

    let dependency_index = manifest
        .components
        .iter()
        .position(|component| component.id == "core")
        .expect("core component");
    manifest.components[dependency_index].dependencies = vec!["updater".into(), "updater".into()];
    assert!(validate_compatible_manifest(&manifest).is_err());
    manifest.components[dependency_index].dependencies = vec!["core".into()];
    assert!(validate_compatible_manifest(&manifest).is_err());
    manifest.components[dependency_index].dependencies = vec!["updater".into()];

    manifest.components[0].artifact = Some("core.exe:stream".into());
    assert!(validate_compatible_manifest(&manifest).is_err());
    manifest.components[0].artifact = Some("core.bin".into());
    manifest.components[0].manifest_asset = "core.manifest.json:stream".into();
    assert!(validate_compatible_manifest(&manifest).is_err());
    manifest.components[0].manifest_asset = "core.manifest.json".into();

    manifest.components[0].summary = "x".repeat(super::MAX_COMPATIBLE_SUMMARY_BYTES + 1);
    assert!(validate_compatible_manifest(&manifest).is_err());
    manifest.components[0].summary.clear();
    manifest.components[0].changes = vec!["x".repeat(super::MAX_COMPATIBLE_CHANGE_BYTES + 1)];
    assert!(validate_compatible_manifest(&manifest).is_err());
    manifest.components[0].changes.clear();
    manifest.components[0].dependencies =
        vec!["x".repeat(super::MAX_COMPATIBLE_DEPENDENCY_BYTES + 1)];
    assert!(validate_compatible_manifest(&manifest).is_err());
    manifest.components[0].dependencies.clear();

    manifest.components[0].size = super::MAX_UPDATE_ARTIFACT_BYTES + 1;
    assert!(validate_compatible_manifest(&manifest).is_err());
    manifest.components[0].size = 10;

    let mut invalid = manifest;
    invalid.components[1].release_tag = "module-supervisor-v1.0.0".into();
    assert!(validate_compatible_manifest(&invalid).is_err());
}

#[test]
fn oldest_base_updates_only_the_updater_first() {
    let updates = vec![
        UpdateCandidate {
            module: "core".into(),
            installed: "0.0.0".into(),
            available: "2.0.0".into(),
            summary: String::new(),
            changes: vec![],
            dependencies: vec![],
            restart: "core".into(),
            artifact: "evohime-core.exe".into(),
            size: 1,
            sha256: "a".repeat(64),
            download_url: "https://github.com/example/core".into(),
        },
        UpdateCandidate {
            module: "updater".into(),
            installed: "0.0.0".into(),
            available: "2.0.0".into(),
            summary: String::new(),
            changes: vec![],
            dependencies: vec![],
            restart: "updater".into(),
            artifact: "updater.zip".into(),
            size: 1,
            sha256: "b".repeat(64),
            download_url: "https://github.com/example/updater".into(),
        },
    ];
    assert_eq!(super::apply_completion_phase(&updates[..1]), "committed");
    assert_eq!(super::apply_completion_phase(&updates), "downloaded");
    let selected = updater_first_if_required(updates, "0.0.0", "1.0.0", true).unwrap();
    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0].module, "updater");
    assert_eq!(super::apply_completion_phase(&selected), "downloaded");
}

#[test]
fn update_config_accepts_the_bom_written_by_older_installers() {
    let path = std::env::temp_dir().join(format!(
        "evohime-update-config-{}.json",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock is after Unix epoch")
            .as_nanos()
    ));
    fs::write(&path, b"\xef\xbb\xbf{\"enabled\":true}").expect("write update config");

    let config = read_update_config(&path).expect("read BOM-prefixed update config");
    let _ = fs::remove_file(&path);

    assert_eq!(config["enabled"], true);
}

#[test]
fn update_config_rejects_an_oversized_local_json_file() {
    let path = std::env::temp_dir().join(format!(
        "evohime-update-config-large-{}.json",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock is after Unix epoch")
            .as_nanos()
    ));
    fs::write(&path, vec![b' '; super::MAX_LOCAL_JSON_BYTES + 1])
        .expect("write oversized update config");

    let error = read_update_config(&path).expect_err("oversized config must be rejected");
    let _ = fs::remove_file(&path);

    assert!(error.contains("read limit"));
}

#[test]
fn github_token_resolution_uses_the_documented_precedence() {
    let config = serde_json::json!({"githubToken": "config_token_1234567890"});
    let token = resolve_github_token_with(
        &config,
        |name| match name {
            "EVOHIME_UPDATE_GITHUB_TOKEN" => Some("explicit_token_1234567890".to_owned()),
            "GH_TOKEN" => Some("ambient_token_1234567890".to_owned()),
            _ => None,
        },
        || Some("gh_token_1234567890".to_owned()),
        || Some("git_token_1234567890".to_owned()),
    );
    assert_eq!(token.as_deref(), Some("explicit_token_1234567890"));

    let token = resolve_github_token_with(
        &config,
        |_| None,
        || Some("gh_token_1234567890".to_owned()),
        || Some("git_token_1234567890".to_owned()),
    );
    assert_eq!(token.as_deref(), Some("config_token_1234567890"));

    let token = resolve_github_token_with(
        &serde_json::json!({}),
        |name| (name == "GH_TOKEN").then(|| "ambient_token_1234567890".to_owned()),
        || Some("gh_token_1234567890".to_owned()),
        || Some("git_token_1234567890".to_owned()),
    );
    assert_eq!(token.as_deref(), Some("ambient_token_1234567890"));

    let token = resolve_github_token_with(
        &serde_json::json!({}),
        |_| None,
        || Some("gh_token_1234567890".to_owned()),
        || Some("git_token_1234567890".to_owned()),
    );
    assert_eq!(token.as_deref(), Some("gh_token_1234567890"));

    let token = resolve_github_token_with(
        &serde_json::json!({}),
        |_| None,
        || None,
        || Some("git_token_1234567890".to_owned()),
    );
    assert_eq!(token.as_deref(), Some("git_token_1234567890"));
}

#[test]
fn git_credential_fill_parser_extracts_valid_password() {
    let output = "protocol=https\nhost=github.com\nusername=roman\npassword=ghp_0123456789abcdefghijklmnopqrstuvwx\n";
    assert_eq!(
        parse_git_credential_password(output).as_deref(),
        Some("ghp_0123456789abcdefghijklmnopqrstuvwx")
    );
    assert_eq!(
        parse_git_credential_password("protocol=https\nhost=github.com\npassword=bad token\n"),
        None
    );
}

#[test]
fn github_token_normalization_rejects_invalid_values() {
    assert_eq!(normalize_github_token(Some(" too-short ")), None);
    assert_eq!(
        normalize_github_token(Some("token with spaces 1234567890")),
        None
    );
    assert_eq!(
        normalize_github_token(Some(" valid_token_1234567890 ")).as_deref(),
        Some("valid_token_1234567890")
    );
}

#[test]
fn retries_only_transient_http_and_transport_errors() {
    assert!(is_retryable_request_error(
        "updater: manifest: GitHub вернул HTTP 503"
    ));
    assert!(is_retryable_request_error(
        "updater: manifest: сетевой запрос не удался: timeout"
    ));
    assert!(!is_retryable_request_error(
        "updater: manifest: GitHub вернул HTTP 404"
    ));
    assert!(!is_retryable_request_error(
        "updater: manifest: GitHub вернул некорректный JSON"
    ));
}

#[test]
fn github_authorization_is_limited_to_api_host() {
    assert!(is_github_api_url(
        "https://api.github.com/repos/example/project/releases"
    ));
    assert!(!is_github_api_url(
        "https://github.com/example/project/releases/download/v1/file.zip"
    ));
    assert!(!is_github_api_url(
        "http://api.github.com/repos/example/project"
    ));

    let client = updater_http_client(Some("token_1234567890".to_owned())).expect("client");
    let api_request = client
        .get("https://api.github.com/repos/example/project/releases")
        .build()
        .expect("API request");
    assert_eq!(
        api_request
            .headers()
            .get(reqwest::header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok()),
        Some("Bearer token_1234567890")
    );

    let asset_request = client
        .get("https://github.com/example/project/releases/download/v1/file.zip")
        .build()
        .expect("asset request");
    assert!(asset_request
        .headers()
        .get(reqwest::header::AUTHORIZATION)
        .is_none());
}

#[test]
fn release_asset_urls_are_limited_to_github_download_paths() {
    assert!(is_github_release_asset_url(
        "https://github.com/example/project/releases/download/v1/file.zip"
    ));
    assert!(!is_github_release_asset_url(
        "https://example.com/example/project/releases/download/v1/file.zip"
    ));
    assert!(!is_github_release_asset_url(
        "https://github.com/example/project/archive/v1/file.zip"
    ));
    assert!(!is_github_release_asset_url(
        "http://github.com/example/project/releases/download/v1/file.zip"
    ));
    assert!(!is_github_release_asset_url(
        "https://github.com:8443/example/project/releases/download/v1/file.zip"
    ));
    assert!(!is_github_release_asset_url(
        "https://user@github.com/example/project/releases/download/v1/file.zip"
    ));
}

#[test]
fn redirects_are_limited_to_trusted_github_hosts() {
    assert!(is_trusted_github_url(
        &"https://api.github.com/repos/example/project"
            .parse()
            .unwrap()
    ));
    assert!(is_trusted_github_url(
        &"https://release-assets.githubusercontent.com/file"
            .parse()
            .unwrap()
    ));
    assert!(is_trusted_github_url(
        &"https://release-assets.githubusercontent.com/file?X-Amz-Signature=signed"
            .parse()
            .unwrap()
    ));
    assert!(!is_trusted_github_url(
        &"https://github.com.evil.example/file".parse().unwrap()
    ));
    assert!(!is_trusted_github_url(
        &"http://github.com/file".parse().unwrap()
    ));
    assert!(!is_trusted_github_url(
        &"https://api.github.com/repos/example/project?redirect=evil"
            .parse()
            .unwrap()
    ));
}

fn runtime_manifest_fixture() -> RuntimeReleaseManifest {
    serde_json::from_value(serde_json::json!({
        "schema": 1,
        "module": "listener-runtime",
        "version": "0.0.000047",
        "abi": {"name": "whisper-cpp-full-params-v1", "context_params_size": 48, "full_params_size": 304},
        "files": [{"role": "whisper_dll", "name": "whisper.dll", "size": 1, "sha256": "a".repeat(64)}],
        "models": [{"rung": "tiny", "name": "models/tiny.bin", "size": 1, "sha256": "b".repeat(64)}]
    }))
    .expect("valid runtime fixture")
}

#[test]
fn runtime_manifest_rejects_duplicate_file_names() {
    let mut manifest = runtime_manifest_fixture();
    manifest.models[0].name = manifest.files[0].name.clone();
    let error = validate_runtime_manifest(&manifest)
        .expect_err("duplicate runtime file names must be rejected");
    assert!(error.contains("повторная запись"));

    manifest.models[0].name = "models/other.bin".into();
    assert!(validate_runtime_manifest(&manifest).is_ok());
    manifest.files[0].name = "models/base.bin:stream".into();
    assert!(validate_runtime_manifest(&manifest).is_err());
    manifest.files[0].name = "models/".into();
    assert!(validate_runtime_manifest(&manifest).is_err());
}

#[test]
fn published_runtime_round_trip_keeps_listener_metadata() {
    let manifest = runtime_manifest_fixture();
    assert!(validate_runtime_manifest(&manifest).is_ok());
    let json = serde_json::to_value(&manifest).unwrap();
    assert_eq!(json["module"], "listener-runtime");
    assert_eq!(json["files"][0]["role"], "whisper_dll");
    assert_eq!(json["models"][0]["rung"], "tiny");
    let mut broken = manifest;
    broken.files[0].role = None;
    assert!(validate_runtime_manifest(&broken).is_err());
}

#[test]
fn malformed_local_runtime_schedules_repair_without_touching_files() {
    let root = std::env::temp_dir().join(format!(
        "evohime-runtime-repair-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let directory = root.join("tools/listener");
    fs::create_dir_all(&directory).unwrap();
    let path = directory.join("listener-runtime.json");
    let mut legacy = serde_json::to_value(runtime_manifest_fixture()).unwrap();
    legacy.as_object_mut().unwrap().remove("module");
    let original = serde_json::to_vec_pretty(&legacy).unwrap();
    fs::write(&path, &original).unwrap();
    assert!(read_runtime_version(&root).unwrap().is_none());
    assert_eq!(fs::read(&path).unwrap(), original);
    fs::write(&path, b"not-json").unwrap();
    assert!(read_runtime_version(&root).unwrap().is_none());
    assert_eq!(fs::read(&path).unwrap(), b"not-json");
    fs::write(
        &path,
        serde_json::to_vec(&runtime_manifest_fixture()).unwrap(),
    )
    .unwrap();
    assert_eq!(
        read_runtime_version(&root).unwrap().unwrap().version,
        "0.0.000047"
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn manifest_repair_reuses_only_verified_existing_runtime_file() {
    let root = std::env::temp_dir().join(format!(
        "evohime-runtime-reuse-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&root).unwrap();
    let source = root.join("source");
    let target = root.join("target");
    fs::write(&source, b"ok").unwrap();
    let (size, sha256) = stream_file_hash(&source).unwrap();
    let entry = RuntimeReleaseEntry {
        name: "whisper.dll".into(),
        size,
        sha256,
        role: Some("whisper_dll".into()),
        rung: None,
    };
    assert!(reuse_verified_runtime_file(&source, &target, &entry).unwrap());
    assert_eq!(fs::read(&target).unwrap(), b"ok");
    fs::remove_file(&target).unwrap();
    fs::write(&source, b"no").unwrap();
    assert!(!reuse_verified_runtime_file(&source, &target, &entry).unwrap());
    assert!(!target.exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn updater_bootstrap_validates_new_worker_before_removing_backup() {
    let updater = Path::new(r"C:\Program Files\EvoHime\evohime-updater.exe");
    let updater_ui_dir = Path::new(r"C:\Program Files\EvoHime\updater");
    let legacy_updater_ui = Path::new(r"C:\Program Files\EvoHime\EvoHimeUpdater.exe");
    let staged =
        Path::new(r"C:\Users\Roman\AppData\Local\EvoHime\update-staging\evohime-updater.exe.next");
    let staged_ui_dir = Path::new(r"C:\Users\Roman\AppData\Local\EvoHime\update-staging\updater");
    let staged_package =
        Path::new(r"C:\Users\Roman\AppData\Local\EvoHime\update-staging\updater.zip");
    let installed_package = Path::new(r"C:\Program Files\EvoHime\updater.zip");
    let backup =
        Path::new(r"C:\Users\Roman\AppData\Local\EvoHime\update-state\updater-previous.exe");
    let ui_backup =
        Path::new(r"C:\Users\Roman\AppData\Local\EvoHime\update-state\updater-previous");
    let package_backup = Path::new(
        r"C:\Users\Roman\AppData\Local\EvoHime\update-state\updater-package-previous.zip",
    );
    let legacy_backup =
        Path::new(r"C:\Users\Roman\AppData\Local\EvoHime\update-state\updater-legacy-previous.exe");
    let manifest = Path::new(r"C:\Program Files\EvoHime\evohime.components.json");
    let manifest_next = Path::new(r"C:\Program Files\EvoHime\evohime.components.json.next");
    let manifest_backup =
        Path::new(r"C:\Users\Roman\AppData\Local\EvoHime\update-state\components-previous.json");
    let marker =
        Path::new(r"C:\Users\Roman\AppData\Local\EvoHime\update-state\updater-relaunch.pending");
    let paths = UpdaterBootstrapPaths {
        updater,
        source_guard: Path::new(
            r"C:\Users\Roman\AppData\Local\EvoHime\update-state\updater-replace-source-42.exe",
        ),
        updater_ui_dir,
        legacy_updater_ui,
        staged,
        staging_dir: Path::new(r"C:\Users\Roman\AppData\Local\EvoHime\update-staging"),
        staged_ui_dir,
        staged_package,
        installed_package,
        backup,
        ui_backup,
        package_backup,
        legacy_backup,
        manifest,
        manifest_next,
        manifest_backup,
        marker,
        install_dir: Path::new(r"C:\Program Files\EvoHime"),
        expected_size: 1234,
        expected_sha256: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        wait_pid: Some(4242),
        parent_pid: Some(3131),
    };
    let script = updater_bootstrap_script(42, &paths);

    let verify = script
        .find("--check --install-dir")
        .expect("new worker check");
    let cleanup_backup = script
        .rfind("del /Q \"%BACKUP%\" \"%PACKAGE_BACKUP%\"")
        .expect("backup cleanup");
    assert!(verify < cleanup_backup);
    assert!(script.contains(":restore_manifest"));
    assert!(script.contains("copy /Y \"%MANIFEST%\" \"%MANIFEST_BACKUP%\""));
    assert!(script.contains("copy /Y \"%MANIFEST_BACKUP%\" \"%MANIFEST%\""));
    assert!(script.contains("copy /Y \"%BACKUP%\" \"%UPDATER%\""));
    assert!(!script.contains("del /Q \"%UPDATER%\""));
    assert!(!script.contains("del /Q \"%MANIFEST%\""));
    assert!(!script.contains("rmdir /S /Q \"%UPDATER_UI_DIR%\""));
    assert!(script.contains("%STAGED_UI_DIR%\\EvoHimeUpdater.exe"));
    assert!(script.contains("%UPDATER_UI_DIR%\\EvoHimeUpdater.exe"));
    assert!(script.contains("%STAGED_PACKAGE%"));
    assert!(script.contains("set \"COMMITTED=0\""));
    assert!(script.contains("set \"UI_PID=4242\""));
    assert!(script.contains(":wait_ui"));
    assert!(script.contains("PID eq %PARENT_PID%"));
    assert!(script.contains("set \"PARENT_PID=3131\""));
    assert!(script.contains("if %WAIT_COUNT% GTR 120 goto wait_timeout"));
    let guard = script.find("fc /B").expect("source worker guard");
    let replace = script.find("copy /Y \"%UPDATER%\"").expect("worker backup");
    assert!(guard < replace);
    assert!(script.contains("findstr /X /C:\"pid:%SCRIPT_PID%\""));
    assert!(script.contains("goto stale"));
    assert!(script.contains("PID eq %UI_PID%"));
    assert!(script.contains("if \"%COMMITTED%\"==\"1\" rmdir /S /Q \"%STAGING_DIR%\""));
    assert!(script.contains("if %MOVE_TRIES% GEQ 20"));
    assert!(script.contains("set \"MOVE_SOURCE=%UPDATER_UI_DIR%\""));
    assert!(script.contains("set \"MOVE_TARGET=%UI_BACKUP%\""));
    assert!(script.contains("if exist \"%MOVE_TARGET%\" (endlocal & exit /b 1)"));
    assert!(script.contains("call :move_path_wait"));
    assert!(script.contains("[IO.Directory]::Move($env:MOVE_SOURCE,$env:MOVE_TARGET)"));
    assert!(script.contains("[IO.File]::Move($env:MOVE_SOURCE,$env:MOVE_TARGET)"));
    assert!(script.contains("set \"FAILURE_PHASE=backup-ui\""));
    assert!(script.contains("--verify-bootstrap --bootstrap-size 1234 --bootstrap-sha256 aaaa"));
    assert!(script.contains("if exist \"%BACKUP%\" goto fail"));
    assert!(script.contains("if exist \"%UI_BACKUP%\" goto fail"));
    assert!(script
        .contains("if \"%ROLLBACK_INCOMPLETE%\"==\"1\" set \"FAILURE_PHASE=rollback-incomplete\""));
    assert!(script.contains("fc /B \"%BACKUP%\" \"%SOURCE_GUARD%\""));
    let failure = script
        .split(":fail\r\n")
        .nth(1)
        .expect("failure branch")
        .split(":stale\r\n")
        .next()
        .unwrap();
    assert!(failure.contains("%FAILURE_PHASE%"));
    assert!(!failure.contains("start \"\""));
    let journal = failure.find("move /Y \"%FAILURE%.next\"").unwrap();
    let marker_delete = failure.find("del /Q \"%MARKER%\"").unwrap();
    assert!(journal < marker_delete);
    assert!(failure[journal..marker_delete].contains("if errorlevel 1 goto journal_unwritten"));
    assert!(script.contains("Program Files"));
    assert!(script.contains("set \"UPDATER=C:\\Program Files\\EvoHime\\evohime-updater.exe\""));
    assert!(!script.contains("set \"UPDATER=\"C:\\Program Files"));
}

#[test]
fn bootstrap_failure_diagnostic_is_typed_and_does_not_repeat_raw_data() {
    let root = test_temp_dir("bootstrap-failure");
    let path = root.join("updater-relaunch.pending.failure");
    fs::write(&path, "backup-ui\r\n").unwrap();
    assert!(super::bootstrap_failure_message(&path).contains("освобождение прежнего окна"));
    assert!(!super::bootstrap_failure_requires_repair(&path));
    fs::write(&path, "rollback-incomplete\r\n").unwrap();
    assert!(super::bootstrap_failure_requires_repair(&path));
    fs::write(&path, "unresolved-backup\r\n").unwrap();
    assert!(super::bootstrap_failure_requires_repair(&path));
    fs::write(&path, "arbitrary private text").unwrap();
    let message = super::bootstrap_failure_message(&path);
    assert!(message.contains("неизвестный шаг"));
    assert!(!message.contains("arbitrary"));
    assert!(super::bootstrap_failure_requires_repair(&path));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn bootstrap_verification_requires_exact_running_worker_and_complete_record() {
    let root = test_temp_dir("bootstrap-verification");
    let state = root.join("state");
    let install = root.join("install");
    fs::create_dir_all(&state).unwrap();
    fs::create_dir_all(install.join("updater/resources")).unwrap();
    let pending = state.join("updater-relaunch.pending");
    let version = super::RUNNING_UPDATER_VERSION.trim();
    super::write_updater_relaunch_marker(&pending, version, 42).unwrap();
    fs::write(install.join("updater.zip"), b"package").unwrap();
    fs::write(install.join("updater/EvoHimeUpdater.exe"), b"ui").unwrap();
    fs::write(install.join("updater/resources/app.asar"), b"asar").unwrap();
    fs::write(
        install.join("evohime.components.json"),
        serde_json::json!({
            "components": [{"id":"updater", "version":version, "dependencies":[]}]
        })
        .to_string(),
    )
    .unwrap();
    let (size, sha256) = super::stream_file_hash(&install.join("updater.zip")).unwrap();
    assert!(super::verify_bootstrap_installation(&install, &pending, size, &sha256).is_ok());
    fs::write(install.join("updater.zip"), b"garbage").unwrap();
    assert!(super::verify_bootstrap_installation(&install, &pending, size, &sha256).is_err());
    fs::write(install.join("updater.zip"), b"package").unwrap();
    super::write_updater_relaunch_marker(&pending, "0.0.0001", 42).unwrap();
    assert!(super::verify_bootstrap_installation(&install, &pending, size, &sha256).is_err());
    super::write_updater_relaunch_marker(&pending, version, 42).unwrap();
    fs::remove_file(install.join("updater.zip")).unwrap();
    assert!(super::verify_bootstrap_installation(&install, &pending, size, &sha256).is_err());
    assert!(!super::has_unresolved_bootstrap_backups(&state).unwrap());
    fs::write(state.join("updater-previous.exe"), b"last copy").unwrap();
    assert!(super::has_unresolved_bootstrap_backups(&state).unwrap());
    assert_eq!(
        fs::read(state.join("updater-previous.exe")).unwrap(),
        b"last copy"
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn detached_bootstrap_ownership_blocks_before_first_backup_and_preserves_orphan_recovery() {
    let root = test_temp_dir("detached-owner");
    let state = root.join("state");
    let install = root.join("install");
    fs::create_dir_all(&state).unwrap();
    fs::create_dir_all(&install).unwrap();
    let pending = state.join("updater-relaunch.pending");
    let script = state.join("updater-bootstrap-42.cmd");
    let guard = state.join("updater-replace-source-42.exe");
    let worker = install.join("evohime-updater.exe");
    super::write_updater_relaunch_marker(&pending, "0.0.0178", 42).unwrap();
    assert!(!super::active_bootstrap_owner(&state, &install).unwrap());
    assert_eq!(
        super::orphaned_updater_handoff(&state).unwrap().as_deref(),
        Some("0.0.0178")
    );

    fs::write(&script, "not an owner").unwrap();
    assert!(super::active_bootstrap_owner(&state, &install).is_err());
    fs::write(&worker, b"old worker").unwrap();
    fs::write(&guard, b"old worker").unwrap();
    assert!(super::active_bootstrap_owner(&state, &install).is_err());

    let quote = |path: &Path| path.display().to_string().replace('%', "%%");
    fs::write(
        &script,
        format!(
            "set \"SCRIPT_PID=42\"\r\nset \"SOURCE_GUARD={}\"\r\nset \"MARKER={}\"\r\n",
            quote(&guard),
            quote(&pending)
        ),
    )
    .unwrap();
    assert!(!super::has_unresolved_bootstrap_backups(&state).unwrap());
    assert!(super::active_bootstrap_owner(&state, &install).unwrap());
    assert!(super::orphaned_updater_handoff(&state).is_err());

    // Once the worker is replaced, its verified previous snapshot still proves ownership.
    fs::rename(&worker, state.join("updater-previous.exe")).unwrap();
    fs::write(&worker, b"new worker").unwrap();
    assert!(super::active_bootstrap_owner(&state, &install).unwrap());
    fs::write(&guard, b"unrelated").unwrap();
    assert!(super::active_bootstrap_owner(&state, &install).is_err());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn legacy_bootstrap_check_verifies_direct_old_to_new_swap_without_writing_state() {
    let root = test_temp_dir("legacy-bootstrap-verify");
    let state = root.join("update-state");
    let staging = root.join("update-staging");
    let install = root.join("install");
    fs::create_dir_all(&state).unwrap();
    fs::create_dir_all(&staging).unwrap();
    fs::create_dir_all(install.join("updater/resources")).unwrap();
    let pending = state.join("updater-relaunch.pending");
    let script_path = state.join("updater-bootstrap-42.cmd");
    let guard = state.join("updater-replace-source-42.exe");
    let backup = state.join("updater-previous.exe");
    let worker = install.join("evohime-updater.exe");
    let package = install.join("updater.zip");
    let version = super::RUNNING_UPDATER_VERSION.trim();
    let quote = |path: &Path| path.display().to_string().replace('%', "%%");
    let script = format!(
        "set \"SCRIPT_PID=42\"\r\nset \"SOURCE_GUARD={}\"\r\nset \"MARKER={}\"\r\n\"%UPDATER%\" --check --install-dir \"%INSTALL_DIR%\" >NUL 2>NUL\r\n",
        quote(&guard), quote(&pending)
    );
    fs::write(&script_path, &script).unwrap();
    super::write_updater_relaunch_marker(&pending, version, 42).unwrap();
    fs::write(&guard, b"old worker").unwrap();
    fs::write(&backup, b"old worker").unwrap();
    let inputs: [(&str, &[u8]); 4] = [
        ("evohime-updater.exe", b"new worker"),
        ("updater/EvoHimeUpdater.exe", b"new UI"),
        ("updater/resources/app.asar", b"new asar"),
        ("updater/support.dll", b"support DLL"),
    ];
    let mut zip = zip::ZipWriter::new(fs::File::create(&package).unwrap());
    for (name, bytes) in inputs {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(bytes).unwrap();
        fs::write(install.join(name), bytes).unwrap();
    }
    zip.finish().unwrap();
    let (size, sha256) = super::stream_file_hash(&package).unwrap();
    let inventory = install.join("evohime.components.json");
    let prior = state.join("components-previous.json");
    let compatible = state.join(super::COMPATIBLE_MANIFEST_CACHE_FILE);
    let stage = staging.join(super::STAGED_CACHE_FILE);
    let status = state.join("updater.json");
    let previous =
        serde_json::json!({"components":[{"id":"updater","version":"0.0.0177","dependencies":[]}]});
    fs::write(&prior, previous.to_string()).unwrap();
    let receipt = serde_json::json!({"components":[{
        "id":"updater","version":version,"artifact":"updater.zip","path":"updater.zip",
        "sha256":sha256,"size":size,"dependencies":[]
    }]});
    fs::write(&inventory, receipt.to_string()).unwrap();
    fs::write(&compatible, serde_json::json!({
        "schema":"evohime.compatible-set.v1","product":"EvoHime","os":"windows","architecture":"x64",
        "updater":{"minimum_version":version,"update_first":true},
        "components":[{"id":"updater","version":version,"release_tag":format!("module-updater-v{version}"),
            "manifest_asset":"updater.manifest.json","artifact":"updater.zip","size":size,"sha256":sha256,
            "dependencies":[],"restart":"module"}]
    }).to_string()).unwrap();
    let staged = serde_json::json!({"schema":super::STAGED_CACHE_SCHEMA,"modules":[{
        "module":"updater","version":version,"sha256":sha256,"size":size,"artifact":"updater.zip"
    }]});
    fs::write(&stage, staged.to_string()).unwrap();
    fs::write(&status, b"active transaction status").unwrap();
    let unchanged = [
        &pending,
        &script_path,
        &guard,
        &backup,
        &inventory,
        &prior,
        &compatible,
        &stage,
        &status,
        &worker,
        &package,
    ];
    let before: Vec<_> = unchanged
        .iter()
        .map(|path| fs::read(path).unwrap())
        .collect();
    let args = ["worker", "--check", "--install-dir", "folder"].map(str::to_owned);
    assert!(super::legacy_bootstrap_check_args(&args));
    let wrong = ["worker", "--stage", "--install-dir", "folder"].map(str::to_owned);
    assert!(!super::legacy_bootstrap_check_args(&wrong));
    let extra = [
        "worker",
        "--check",
        "--install-dir",
        "folder",
        "--retry-bootstrap",
    ]
    .map(str::to_owned);
    assert!(!super::legacy_bootstrap_check_args(&extra));
    assert!(super::active_bootstrap_owner(&state, &install).unwrap());
    let verify = || super::verify_legacy_bootstrap_installation(&state, &install, &worker);
    assert!(verify().is_ok());
    assert_eq!(
        before,
        unchanged
            .iter()
            .map(|path| fs::read(path).unwrap())
            .collect::<Vec<_>>()
    );

    // Before swapping, or for a different executable, never grant the special check.
    fs::write(&worker, b"old worker").unwrap();
    assert!(verify().is_err());
    fs::write(&worker, b"new worker").unwrap();
    assert!(super::verify_legacy_bootstrap_installation(&state, &install, &backup).is_err());
    fs::write(&backup, b"unrelated").unwrap();
    assert!(verify().is_err());
    fs::write(&backup, b"old worker").unwrap();

    // A strict modern owner must still use --verify-bootstrap explicitly.
    fs::write(&script_path, format!("{script}--verify-bootstrap")).unwrap();
    assert!(verify().is_err());
    fs::write(&script_path, &script).unwrap();
    super::write_updater_relaunch_marker(&pending, "0.0.0177", 42).unwrap();
    assert!(verify().is_err());
    super::write_updater_relaunch_marker(&pending, version, 42).unwrap();
    fs::write(&prior, receipt.to_string()).unwrap();
    assert!(verify().is_err());
    fs::write(&prior, previous.to_string()).unwrap();
    fs::write(&stage, b"missing receipt").unwrap();
    assert!(verify().is_err());
    fs::write(&stage, staged.to_string()).unwrap();
    fs::write(install.join("updater/resources/app.asar"), b"bad asar").unwrap();
    assert!(verify().is_err());
    fs::write(install.join("updater/resources/app.asar"), b"new asar").unwrap();
    fs::remove_file(install.join("updater/support.dll")).unwrap();
    assert!(verify().is_err());
    fs::write(install.join("updater/support.dll"), b"broken DLL!").unwrap();
    assert!(verify().is_err());
    fs::write(install.join("updater/support.dll"), b"support DLL").unwrap();
    assert!(verify().is_ok());
    fs::write(
        install.join("updater/unexpected.dll"),
        b"unexpected library",
    )
    .unwrap();
    assert!(verify().is_err());
    fs::remove_file(install.join("updater/unexpected.dll")).unwrap();
    fs::create_dir(install.join("updater/unexpected-directory")).unwrap();
    assert!(verify().is_err());
    fs::remove_dir(install.join("updater/unexpected-directory")).unwrap();
    assert!(verify().is_ok());
    fs::remove_file(&compatible).unwrap();
    assert!(verify().is_err());
    fs::write(&compatible, &before[6]).unwrap();
    fs::write(&inventory, b"{\"components\":[]}").unwrap();
    assert!(verify().is_err());
    fs::write(&inventory, receipt.to_string()).unwrap();
    assert!(verify().is_ok());
    assert_eq!(
        before,
        unchanged
            .iter()
            .map(|path| fs::read(path).unwrap())
            .collect::<Vec<_>>()
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn legacy_bootstrap_archive_rejects_unexpected_root_case_alias_and_missing_ancestor() {
    let root = test_temp_dir("legacy-bootstrap-archive-layout");
    let install = root.join("install");
    fs::create_dir_all(install.join("updater/resources")).unwrap();
    let package = root.join("updater.zip");
    let base: [(&str, &[u8]); 4] = [
        ("evohime-updater.exe", b"worker"),
        ("updater/EvoHimeUpdater.exe", b"ui"),
        ("updater/resources/app.asar", b"asar"),
        ("updater/support.dll", b"dll"),
    ];
    let write_archive = |extra: Option<(&str, &[u8])>| {
        let mut archive = zip::ZipWriter::new(fs::File::create(&package).unwrap());
        for (name, bytes) in base.into_iter().chain(extra) {
            archive
                .start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            archive.write_all(bytes).unwrap();
            fs::write(install.join(name), bytes).unwrap();
        }
        archive.finish().unwrap();
    };
    write_archive(None);
    assert!(super::verify_legacy_bootstrap_archive_entries(&package, &install).is_ok());
    write_archive(Some(("unrelated.exe", b"unexpected")));
    assert!(super::verify_legacy_bootstrap_archive_entries(&package, &install).is_err());
    write_archive(Some(("updater/SUPPORT.dll", b"dll")));
    assert!(super::verify_legacy_bootstrap_archive_entries(&package, &install).is_err());
    write_archive(None);
    fs::rename(
        install.join("updater/resources"),
        root.join("saved-resources"),
    )
    .unwrap();
    assert!(super::verify_legacy_bootstrap_archive_entries(&package, &install).is_err());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(
            root.join("saved-resources"),
            install.join("updater/resources"),
        )
        .unwrap();
        assert!(super::verify_legacy_bootstrap_archive_entries(&package, &install).is_err());
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn bootstrap_metadata_rejects_unexpected_objects_instead_of_guessing_absence() {
    let root = test_temp_dir("bootstrap-metadata");
    let state = root.join("state");
    let install = root.join("install");
    fs::create_dir_all(&state).unwrap();
    fs::create_dir_all(&install).unwrap();
    let pending = state.join("updater-relaunch.pending");
    assert!(super::bootstrap_path_metadata(&pending, false)
        .unwrap()
        .is_none());

    fs::create_dir(&pending).unwrap();
    assert!(super::read_pending_bootstrap(&state).is_err());
    assert!(super::active_bootstrap_owner(&state, &install).is_err());
    fs::remove_dir(&pending).unwrap();

    super::write_updater_relaunch_marker(&pending, "0.0.0178", 42).unwrap();
    let guard = state.join("updater-replace-source-42.exe");
    fs::create_dir(&guard).unwrap();
    assert!(super::active_bootstrap_owner(&state, &install).is_err());
    assert!(super::orphaned_updater_handoff(&state).is_err());
    fs::remove_dir(&guard).unwrap();

    let script = state.join("updater-bootstrap-42.cmd");
    fs::create_dir(&script).unwrap();
    assert!(super::active_bootstrap_owner(&state, &install).is_err());
    assert!(super::orphaned_updater_handoff(&state).is_err());
    fs::remove_dir(&script).unwrap();

    fs::create_dir(state.join("updater-previous.exe")).unwrap();
    assert!(super::has_unresolved_bootstrap_backups(&state).is_err());
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn bootstrap_metadata_dangling_symlink_and_non_directory_parent_are_not_absence() {
    use std::os::unix::fs::symlink;
    let root = test_temp_dir("bootstrap-symlink");
    let pending = root.join("updater-relaunch.pending");
    symlink(root.join("missing-target"), &pending).unwrap();
    assert!(super::read_pending_bootstrap(&root).is_err());
    fs::remove_file(&pending).unwrap();

    super::write_updater_relaunch_marker(&pending, "0.0.0178", 42).unwrap();
    let guard = root.join("updater-replace-source-42.exe");
    symlink(root.join("missing-guard"), &guard).unwrap();
    assert!(super::active_bootstrap_owner(&root, &root).is_err());
    assert!(super::orphaned_updater_handoff(&root).is_err());
    assert!(super::bootstrap_path_metadata(&pending.join("child"), false).is_err());
    fs::remove_dir_all(root).unwrap();
}

fn test_temp_dir(label: &str) -> PathBuf {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock is after Unix epoch")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("evohime-updater-{label}-{stamp}"));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn updater_lock_prevents_concurrent_access_until_dropped() {
    let root = test_temp_dir("lock");
    let first = UpdaterLock::try_acquire(&root).expect("acquire first");
    assert!(first.is_some());
    let second = UpdaterLock::try_acquire(&root).expect("second attempt");
    assert!(second.is_none());
    drop(first);
    let third = UpdaterLock::try_acquire(&root).expect("reacquire after drop");
    assert!(third.is_some());
    drop(third);
    let _ = fs::remove_dir_all(root);
}

#[test]
fn apply_lock_timeout_preserves_stage_owned_status_and_reports_busy() {
    use std::{process::ExitCode, time::Duration};

    let root = test_temp_dir("apply-waits-for-stage");
    let staging_lock = UpdaterLock::try_acquire(&root)
        .expect("acquire stage")
        .expect("stage owns lock");
    let status_path = root.join("update-state").join("updater.json");
    let status = br#"{"phase":"preparing","message":"stage in progress"}"#;
    fs::write(&status_path, status).expect("stage status");

    // A competing apply must never write the owner's shared status, even on timeout.
    let busy = match super::acquire_apply_lock(&root, Duration::ZERO) {
        Ok(_) => panic!("apply must not acquire the stage-owned lock"),
        Err(exit) => exit,
    };
    assert_eq!(busy, ExitCode::from(super::APPLY_LOCK_BUSY_EXIT_CODE));
    assert_eq!(
        fs::read(&status_path)
            .expect("continued stage status")
            .as_slice(),
        status
    );

    drop(staging_lock);
    let apply_lock =
        super::acquire_apply_lock(&root, Duration::ZERO).expect("apply can acquire after stage");
    drop(apply_lock);
    let _ = fs::remove_dir_all(root);
}

#[test]
fn apply_wait_bound_allows_stage_longer_than_old_fifteen_second_deadline() {
    use std::{thread, time::Duration};

    // Assert the production wait policy, then exercise actual lock handoff
    // using a short equivalent delay so the regression does not slow down CI.
    assert!(super::APPLY_LOCK_WAIT > Duration::from_secs(15));
    assert_eq!(super::APPLY_LOCK_WAIT, Duration::from_secs(120));
    let root = test_temp_dir("apply-stage-handoff");
    let stage_lock = UpdaterLock::try_acquire(&root)
        .expect("acquire stage")
        .expect("stage owns lock");
    let stage = thread::spawn(move || {
        thread::sleep(Duration::from_millis(250));
        drop(stage_lock);
    });
    let apply_lock =
        super::acquire_apply_lock(&root, Duration::from_secs(3)).expect("apply waits for stage");
    stage.join().expect("stage completed");
    drop(apply_lock);
    let _ = fs::remove_dir_all(root);
}

#[test]
fn recovery_child_exit_preserves_lock_contention_without_generic_failure() {
    use std::process::ExitCode;

    assert_eq!(super::recovery_worker_exit_code(Some(0)), ExitCode::SUCCESS);
    assert_eq!(
        super::recovery_worker_exit_code(Some(i32::from(super::APPLY_LOCK_BUSY_EXIT_CODE))),
        ExitCode::from(super::APPLY_LOCK_BUSY_EXIT_CODE)
    );
    assert_eq!(super::recovery_worker_exit_code(Some(1)), ExitCode::FAILURE);
    assert_eq!(super::recovery_worker_exit_code(None), ExitCode::FAILURE);
}

#[test]
fn staged_cache_validates_matching_artifacts_and_rejects_stale_versions() {
    let root = test_temp_dir("staged-cache");
    let staging = root.join("update-staging");
    fs::create_dir_all(&staging).expect("staging dir");

    let payload = b"core-binary-v2";
    let artifact_path = staging.join("evohime-core.exe");
    fs::write(&artifact_path, payload).expect("write artifact");
    let (size, sha256) = stream_file_hash(&artifact_path).expect("hash");

    let candidate = UpdateCandidate {
        module: "core".to_owned(),
        installed: "0.1.0".to_owned(),
        available: "0.2.0".to_owned(),
        artifact: "evohime-core.exe".to_owned(),
        download_url:
            "https://github.com/rkfsociety/EvoHime/releases/download/v0.2.0/evohime-core.exe"
                .to_owned(),
        sha256: sha256.clone(),
        size,
        summary: String::new(),
        changes: Vec::new(),
        dependencies: Vec::new(),
        restart: "restart".to_owned(),
    };

    write_staged_cache_manifest(
        &staging,
        &StagedCacheManifest {
            schema: STAGED_CACHE_SCHEMA,
            modules: vec![StagedCacheEntry {
                module: "core".to_owned(),
                version: "0.2.0".to_owned(),
                sha256,
                size,
                artifact: "evohime-core.exe".to_owned(),
            }],
        },
    )
    .expect("write staged manifest");

    assert!(all_updates_already_staged(
        &staging,
        std::slice::from_ref(&candidate)
    ));

    let newer_candidate = UpdateCandidate {
        available: "0.3.0".to_owned(),
        ..candidate
    };
    assert!(!all_updates_already_staged(&staging, &[newer_candidate]));

    let _ = fs::remove_dir_all(root);
}

#[test]
fn prune_stale_staged_entries_keeps_active_artifacts_and_removes_old_ones() {
    let root = test_temp_dir("prune-staged");
    let staging = root.join("update-staging");
    fs::create_dir_all(&staging).expect("staging dir");
    fs::write(staging.join("evohime-core.exe"), b"new").expect("new");
    fs::write(staging.join("obsolete.exe"), b"old").expect("old");
    fs::write(staging.join(STAGED_CACHE_FILE), b"{}").expect("manifest");

    let candidate = UpdateCandidate {
        module: "core".to_owned(),
        installed: "0.1.0".to_owned(),
        available: "0.2.0".to_owned(),
        artifact: "evohime-core.exe".to_owned(),
        download_url:
            "https://github.com/rkfsociety/EvoHime/releases/download/v0.2.0/evohime-core.exe"
                .to_owned(),
        sha256: "0".repeat(64),
        size: 3,
        summary: String::new(),
        changes: Vec::new(),
        dependencies: Vec::new(),
        restart: "restart".to_owned(),
    };

    prune_stale_staged_entries(&staging, &[candidate]);
    assert!(staging.join("evohime-core.exe").is_file());
    assert!(staging.join(STAGED_CACHE_FILE).is_file());
    assert!(!staging.join("obsolete.exe").exists());
    let _ = fs::remove_dir_all(root);
}

#[test]
fn stage_updates_downloads_modules_in_candidate_order() {
    let root = test_temp_dir("stage-order");
    let data_dir = root.join("data");
    fs::create_dir_all(&data_dir).expect("data dir");

    let build_zip = |entries: &[(&str, &[u8])]| -> Vec<u8> {
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut buf);
            let options = zip::write::SimpleFileOptions::default();
            for (name, data) in entries {
                writer.start_file(*name, options).expect("start zip entry");
                writer.write_all(data).expect("write zip entry");
            }
            writer.finish().expect("finish zip");
        }
        buf.into_inner()
    };

    let shell_zip = build_zip(&[("EvoHime.exe", b"mz"), ("resources/app.asar", b"asar")]);
    let ui_zip = build_zip(&[("index.html", b"<!doctype html>")]);
    let assets_zip = build_zip(&[("manifest.json", br#"{"schema_version":1}"#)]);
    let assets_dir = tempfile::tempdir().expect("tempdir");
    let assets_zip_path = assets_dir.path().join("core-assets.zip");
    std::fs::write(&assets_zip_path, &assets_zip).expect("write core-assets zip");
    super::extract_core_assets(&assets_zip_path, &assets_dir.path().join("out"))
        .expect("core-assets should extract without index.html");

    let make_candidate = |module: &str, artifact: &str, bytes: &[u8]| UpdateCandidate {
        module: module.to_owned(),
        installed: "0.1.0".to_owned(),
        available: "0.2.0".to_owned(),
        artifact: artifact.to_owned(),
        download_url: format!(
            "https://github.com/rkfsociety/EvoHime/releases/download/v0.2.0/{artifact}"
        ),
        sha256: hex::encode(sha2::Sha256::digest(bytes)),
        size: bytes.len() as u64,
        summary: String::new(),
        changes: Vec::new(),
        dependencies: Vec::new(),
        restart: "restart".to_owned(),
    };

    let payloads: std::collections::HashMap<&str, Vec<u8>> = [
        ("shell-host", shell_zip),
        ("ui-bundle", ui_zip),
        ("core", b"core-bin".to_vec()),
        ("supervisor", b"sup-bin".to_vec()),
        ("hive", b"hive-bin".to_vec()),
    ]
    .into_iter()
    .collect();

    let updates = vec![
        make_candidate("shell-host", "shell-host.zip", &payloads["shell-host"]),
        make_candidate("ui-bundle", "ui-bundle.zip", &payloads["ui-bundle"]),
        make_candidate("core", "evohime-core.exe", &payloads["core"]),
        make_candidate(
            "supervisor",
            "evohime-supervisor.exe",
            &payloads["supervisor"],
        ),
        make_candidate("hive", "evohime-hive.exe", &payloads["hive"]),
    ];

    let mut download_order = Vec::new();
    let active_order = std::cell::RefCell::new(Vec::new());
    let telemetry_state = std::cell::RefCell::new(super::DownloadTelemetryState::default());

    super::stage_updates_into_cache_with(
        &data_dir,
        &updates,
        &|message, percent, download| {
            if let Some((module, _, _)) = download {
                let mut order = active_order.borrow_mut();
                if order.last().map(String::as_str) != Some(module) {
                    order.push(module.to_owned());
                }
            }
            let _ = (message, percent);
            let _ =
                telemetry_state
                    .borrow_mut()
                    .record(std::time::Instant::now(), percent, download);
        },
        &mut |update, destination, on_progress| {
            download_order.push(update.module.clone());
            let bytes = payloads
                .get(update.module.as_str())
                .expect("payload exists");
            fs::write(destination, bytes).map_err(|error| error.to_string())?;
            on_progress(bytes.len() as u64);
            Ok(())
        },
    )
    .expect("staging succeeds");

    let expected = vec!["shell-host", "ui-bundle", "core", "supervisor", "hive"];
    assert_eq!(download_order, expected);
    assert_eq!(*active_order.borrow(), expected);
    assert_eq!(telemetry_state.borrow().completed_modules, expected);

    let _ = fs::remove_dir_all(root);
}

#[test]
fn isolated_service_exe_names_collect_only_service_component_exes() {
    let candidate = |module: &str, restart: &str, artifact: &str| UpdateCandidate {
        module: module.into(),
        installed: "1.0.0".into(),
        available: "1.1.0".into(),
        summary: String::new(),
        changes: vec![],
        dependencies: vec![],
        restart: restart.into(),
        artifact: artifact.into(),
        size: 1,
        sha256: "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc".into(),
        download_url: String::new(),
    };
    let updates = vec![
        candidate("evals", "service:evals", "evohime-evals.exe"),
        candidate(
            "model-router",
            "service:model-router",
            "evohime-model-router.exe",
        ),
        candidate("evals-again", "service:evals", "evohime-evals.exe"),
        candidate("shell-host", "shell", "shell-host.zip"),
        candidate("core", "core", "evohime-core.exe"),
        candidate("core-assets", "none", "core-assets.zip"),
        candidate("verify", "none", "evohime-verify.exe"),
    ];
    assert_eq!(
        isolated_service_exe_names(&updates),
        vec!["evohime-evals.exe", "evohime-model-router.exe"]
    );
}
