//! Windows update agent that validates and applies staged EvoHime packages.

#![cfg_attr(
    not(test),
    deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)
)]
#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

use evohime_update_agent::{
    compare_semver, deserialize_nullable_vec, is_valid_semver, read_recovery_journal,
    select_outdated, validate_pe_artifact, validate_pe_image, write_recovery_journal,
    InstalledManifest, ModuleRecord, UpdateCandidate, UpdaterModuleStatus, UpdaterStatus,
};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use sha2::Digest;
use std::{
    env, fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
    thread,
    time::{Duration, Instant},
};

#[path = "update_agent_artifacts.rs"]
mod artifacts;
use artifacts::*;
#[path = "update_agent_pinned.rs"]
mod pinned;
use pinned::{PinMode, VerifiedCompatibility};

// This is the module release version, not the crate package version. It is
// compiled into the worker and cannot be changed by an installer marker/cache.
const RUNNING_UPDATER_VERSION: &str = include_str!("../../../release-versions/updater.txt");
// A detached background stage can still be downloading after the shell exits.
// Let the lock owner finish, but never block the visible launcher indefinitely.
const APPLY_LOCK_WAIT: Duration = Duration::from_secs(120);
const APPLY_LOCK_BUSY_EXIT_CODE: u8 = 75;

type DownloadProgress<'a> = (&'a str, u64, u64);
type ProgressCallback<'a> = &'a dyn Fn(&str, u8, Option<DownloadProgress<'_>>);
type DownloadCandidateFn<'a> =
    &'a mut dyn FnMut(&UpdateCandidate, &Path, &dyn Fn(u64)) -> Result<(), String>;

fn main() -> ExitCode {
    let args = env::args().collect::<Vec<_>>();
    let pin_mode = match pinned::pin_mode(&args) {
        Ok(mode) => mode,
        Err(error) => return fail(error),
    };
    if args.iter().any(|arg| arg == "--self-test") {
        return self_test(&args);
    }
    if args.iter().any(|arg| arg == "--launch") {
        return launch_shell(&args);
    }
    if args
        .iter()
        .any(|arg| arg == "--check" || arg == "--stage" || arg == "--apply")
    {
        return control_update(&args, &pin_mode);
    }
    let Some(path) = argument_value(&args, "--manifest") else {
        eprintln!("usage: evohime-updater --manifest <installed-manifest.json> --available <manifest.json>");
        return ExitCode::from(2);
    };
    let Some(available_path) = argument_value(&args, "--available") else {
        return ExitCode::from(2);
    };
    let installed = match read::<InstalledManifest>(path) {
        Ok(value) => value,
        Err(error) => return fail(error),
    };
    let available = match read::<Vec<ModuleRecord>>(available_path) {
        Ok(value) => value,
        Err(error) => return fail(error),
    };
    match select_outdated(&installed, &available) {
        Ok(plan) => match serde_json::to_string(&plan) {
            Ok(serialized) => {
                println!("{serialized}");
                ExitCode::SUCCESS
            }
            Err(error) => fail(format!("could not serialize update plan: {error}")),
        },
        Err(error) => fail(error),
    }
}

fn acquire_apply_lock(data_dir: &Path, timeout: Duration) -> Result<UpdaterLock, ExitCode> {
    match UpdaterLock::acquire_with_wait(data_dir, timeout) {
        Ok(Some(lock)) => Ok(lock),
        Ok(None) => {
            // We do NOT own updater.lock. Do not overwrite the active stage or
            // transaction's updater.json (including its requires_exit handoff).
            eprintln!("updater: Другой процесс обновления ещё выполняется. Дождитесь его завершения и повторите установку.");
            Err(ExitCode::from(APPLY_LOCK_BUSY_EXIT_CODE))
        }
        Err(error) => Err(fail(error)),
    }
}

fn control_update(args: &[String], pin_mode: &PinMode) -> ExitCode {
    let pinned_mode = !matches!(pin_mode, PinMode::Ordinary);
    let is_check = args.iter().any(|arg| arg == "--check");
    let is_stage = args.iter().any(|arg| arg == "--stage");
    let verify_bootstrap = args.iter().any(|arg| arg == "--verify-bootstrap");
    if verify_bootstrap && (!is_check || is_stage || args.iter().any(|arg| arg == "--apply")) {
        return fail("updater: invalid bootstrap verification mode");
    }
    let Some(install_dir) = argument_value(args, "--install-dir")
        .map(PathBuf::from)
        .or_else(|| {
            env::current_exe()
                .ok()
                .and_then(|path| path.parent().map(PathBuf::from))
        })
    else {
        return fail("cannot determine install directory");
    };
    let data_dir = data_directory(&install_dir);
    let _lock = if (is_check || is_stage) && !verify_bootstrap {
        match UpdaterLock::try_acquire(&data_dir) {
            Ok(Some(lock)) => lock,
            Ok(None) => {
                // A pinned observation or stage must never reuse another
                // worker's status as confirmation, even with no handoff.
                if pinned_mode {
                    return ExitCode::from(APPLY_LOCK_BUSY_EXIT_CODE);
                }
                // A check skipped during handoff is not a successful verification.
                if !matches!(
                    bootstrap_path_metadata(
                        &data_dir
                            .join("update-state")
                            .join("updater-relaunch.pending"),
                        false
                    ),
                    Ok(None)
                ) {
                    eprintln!("updater: ожидается завершение транзакции самообновления");
                    return ExitCode::from(APPLY_LOCK_BUSY_EXIT_CODE);
                }
                return ExitCode::SUCCESS;
            }
            Err(error) => return fail(error),
        }
    } else {
        match acquire_apply_lock(&data_dir, APPLY_LOCK_WAIT) {
            Ok(lock) => lock,
            Err(exit) => return exit,
        }
    };
    if pinned_mode {
        if let Err(error) = pinned::prepare_receipt(&data_dir, pin_mode) {
            return fail(error);
        }
    }
    // Detached bootstrap failure is durable across the old UI/worker restart.
    // Only the explicit Retry button may acknowledge it, never a periodic check.
    let bootstrap_state = data_dir.join("update-state");
    let pending_bootstrap = bootstrap_state.join("updater-relaunch.pending");
    let bootstrap_failure = bootstrap_state.join("updater-relaunch.pending.failure");
    let pending_present = match bootstrap_path_metadata(&pending_bootstrap, false) {
        Ok(metadata) => metadata.is_some(),
        Err(error) => return fail(error),
    };
    if pinned_mode && pending_present {
        return fail("updater: pinned plan недоступен во время незавершённого самообновления");
    }
    if verify_bootstrap {
        let Some(expected_size) =
            argument_value(args, "--bootstrap-size").and_then(|value| value.parse::<u64>().ok())
        else {
            return fail("updater: missing expected bootstrap package size");
        };
        let Some(expected_sha256) = argument_value(args, "--bootstrap-sha256") else {
            return fail("updater: missing expected bootstrap package digest");
        };
        if let Err(error) = verify_bootstrap_installation(
            &install_dir,
            &pending_bootstrap,
            expected_size,
            expected_sha256,
        ) {
            return fail(error);
        }
    } else {
        // Detached bootstrap owns the staging set even after releasing
        // updater.lock. Do not let a normal check/stage race the handoff.
        match active_bootstrap_owner(&bootstrap_state, &install_dir) {
            Ok(false) => {}
            Ok(true) => {
                // Older detached scripts (including updater 177) verify the
                // newly installed worker by calling plain --check. Treat only
                // a fully swapped, verified legacy transaction as a read-only
                // verification; never let it reach the ordinary check/stage
                // code that writes status, refreshes fallback or touches cache.
                if !pinned_mode && legacy_bootstrap_check_args(args) {
                    if let Ok(executable) = env::current_exe() {
                        match verify_legacy_bootstrap_installation(
                            &bootstrap_state,
                            &install_dir,
                            &executable,
                        ) {
                            Ok(()) => return ExitCode::SUCCESS,
                            Err(error) => eprintln!("{error}"),
                        }
                    }
                }
                eprintln!("updater: ожидается завершение транзакции самообновления");
                return ExitCode::from(APPLY_LOCK_BUSY_EXIT_CODE);
            }
            Err(error) => return fail(error),
        }
    }
    let unresolved_backups = if verify_bootstrap {
        false
    } else {
        match has_unresolved_bootstrap_backups(&bootstrap_state) {
            Ok(present) => present,
            Err(error) => return fail(error),
        }
    };
    if pinned_mode && unresolved_backups {
        return fail("updater: pinned plan недоступен до восстановления обычной транзакции");
    }
    if unresolved_backups {
        // A live detached owner may legitimately have backups during its
        // verification. Other workers must not overwrite that owner's status.
        if pending_present {
            return fail("updater: ожидается завершение транзакции самообновления");
        }
        let detail = "Самообновление оставило резервные файлы. Восстановите установку официальным установщиком.";
        write_recovery_phase(
            &data_dir,
            "manual-recovery",
            Some("self-bootstrap-unresolved-backup"),
        );
        write_status(&data_dir, "failed", detail, &[]);
        return fail(detail);
    }
    let retry_bootstrap = is_check && args.iter().any(|arg| arg == "--retry-bootstrap");
    let failed_bootstrap = match bootstrap_path_metadata(&bootstrap_failure, false) {
        Ok(metadata) => metadata.is_some(),
        Err(error) => return fail(error),
    };
    if pinned_mode && failed_bootstrap {
        return fail("updater: pinned plan недоступен до подтверждённого восстановления updater");
    }
    if failed_bootstrap
        && (!retry_bootstrap
            || pending_present
            || bootstrap_failure_requires_repair(&bootstrap_failure))
    {
        let detail = bootstrap_failure_message(&bootstrap_failure);
        write_recovery_phase(&data_dir, "manual-recovery", Some("self-bootstrap-failed"));
        write_status(&data_dir, "failed", &detail, &[]);
        return fail(detail);
    }
    let wait_pid = match optional_process_id(args, "--wait-pid") {
        Ok(value) => value,
        Err(error) => return fail(error),
    };
    let relaunch = argument_value(args, "--relaunch").map(PathBuf::from);
    let health_file = argument_value(args, "--health-file").map(PathBuf::from);
    if !pinned_mode {
        let _ = ensure_fallback(&install_dir, &data_dir);
        if !is_stage {
            write_recovery_phase(&data_dir, "prepared", None);
        }
    }
    let ResolvedUpdates {
        updates,
        pinned_plan,
    } = match remote_updates(&data_dir, &install_dir, pinned_mode) {
        Ok(result) => result,
        Err(error) => {
            if pinned_mode {
                // Do not change the ordinary status/recovery journal. The
                // strict invocation has no valid receipt and exits nonzero.
                return fail(error);
            }
            if is_stage {
                return fail(error);
            }
            write_recovery_phase(&data_dir, "manual-recovery", Some("manifest-or-network"));
            write_status(&data_dir, "failed", &error, &[]);
            return fail(error);
        }
    };
    if let PinMode::Stage { expected, .. } = pin_mode {
        if let Err(error) = pinned::verify_expected_plan(pinned_plan.as_ref(), expected) {
            return fail(error);
        }
    }
    // A strict check, including no updates, must publish the exact request
    // generation's fallible receipt; ordinary updater.json is not evidence.
    if matches!(pin_mode, PinMode::Check { .. }) {
        return match pinned::write_receipt(&data_dir, pin_mode, pinned_plan.as_ref()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => fail(error),
        };
    }
    if matches!(pin_mode, PinMode::Stage { .. }) {
        let Some(mut plan) = pinned_plan else {
            return fail("updater: отсутствует точный совместимый комплект");
        };
        // A separate strict receipt is the authoritative result. The ordinary
        // updater status remains owned by the normal update procedure.
        let result = stage_pinned_updates_into_cache(&data_dir, &updates, &|_, _, _| {});
        return match result {
            Ok(()) => {
                plan.stage_verified = true;
                match pinned::write_receipt(&data_dir, pin_mode, Some(&plan)) {
                    Ok(()) => ExitCode::SUCCESS,
                    Err(error) => fail(error),
                }
            }
            Err(error) => fail(error),
        };
    }
    if is_check {
        if failed_bootstrap {
            if let Err(error) = fs::remove_file(&bootstrap_failure) {
                let detail = format!("Не удалось подтвердить повтор обновления: {error}");
                write_status(&data_dir, "failed", &detail, &[]);
                return fail(detail);
            }
        }
        // Only a successful real check may promote the installed worker to
        // latest known-good fallback. A fallback invocation never copies itself.
        if let Err(error) = refresh_verified_fallback(&install_dir, &data_dir) {
            eprintln!("updater: cannot refresh fallback: {error}");
        }
        write_recovery_phase(&data_dir, "verified", None);
        if updates.is_empty() {
            write_status(&data_dir, "ready", "Все модули актуальны.", &[]);
        } else if all_updates_already_staged(&data_dir.join("update-staging"), &updates) {
            write_status(
                &data_dir,
                "staged",
                "Обновление скачано в фоне и готово к установке.",
                &updates,
            );
        } else {
            write_status(
                &data_dir,
                "available",
                "Доступны обновления модулей.",
                &updates,
            );
        }
        return ExitCode::SUCCESS;
    }
    if is_stage {
        if updates.is_empty() {
            cleanup_completed_staging(&data_dir.join("update-staging"), false);
            write_status(&data_dir, "ready", "Все модули актуальны.", &[]);
            return ExitCode::SUCCESS;
        }
        if all_updates_already_staged(&data_dir.join("update-staging"), &updates) {
            write_status(
                &data_dir,
                "staged",
                "Обновление скачано в фоне и готово к установке.",
                &updates,
            );
            return ExitCode::SUCCESS;
        }
        write_status(
            &data_dir,
            "preparing",
            "Скачиваю обновления модулей в фоне…",
            &updates,
        );
        let telemetry_state = std::cell::RefCell::new(DownloadTelemetryState::default());
        let result =
            stage_updates_into_cache(&data_dir, &updates, &|message, percent, download| {
                let now = std::time::Instant::now();
                let (telemetry, should_write) =
                    telemetry_state.borrow_mut().record(now, percent, download);
                if should_write {
                    write_status_with_telemetry(
                        &data_dir,
                        "preparing",
                        &format!("{message} — {percent}%"),
                        &updates,
                        telemetry,
                    );
                }
            });
        return match result {
            Ok(_) => {
                write_status(
                    &data_dir,
                    "staged",
                    "Обновление скачано в фоне и готово к установке.",
                    &updates,
                );
                ExitCode::SUCCESS
            }
            Err(error) => {
                write_status(
                    &data_dir,
                    "available",
                    "Доступны обновления модулей.",
                    &updates,
                );
                fail(error)
            }
        };
    }
    // Если прошлый bootstrap уже исчез, но старый worker остался в
    // установке, новая версия из проверенного пакета сама может продолжить
    // замену. Это тот же штатный --apply, без ручной правки манифеста.
    let pending = match orphaned_updater_handoff(&data_dir.join("update-state")) {
        Ok(pending) => pending,
        Err(error) => {
            write_status(&data_dir, "failed", &error, &updates);
            return fail(error);
        }
    };
    if !args.iter().any(|arg| arg == "--resume-self-update") {
        if let Some(target_version) = pending {
            if let Some(update) = updates.iter().find(|update| {
                update.module == "updater"
                    && compare_semver(&update.available, &target_version).is_ge()
            }) {
                write_status(
                    &data_dir,
                    "applying",
                    "Восстанавливаю прерванное самообновление…",
                    &updates,
                );
                let preparation = stage_updates_into_cache(&data_dir, &updates, &|_, _, _| {})
                    .and_then(|_| prepare_verified_recovery_worker(&data_dir, update));
                let prepared = match preparation {
                    Ok(prepared) => prepared,
                    Err(error) => {
                        write_status(&data_dir, "failed", &error, &updates);
                        return fail(error);
                    }
                };
                // Дочерний worker захватывает тот же lock сам. Родитель
                // ждёт его завершения уже без блокировки; окно получает
                // прежний handoff-id, но только после настоящего handoff.
                drop(_lock);
                // Only the child can publish status after taking the lock.
                // Preserve its busy exit code; the parent must not overwrite
                // another owner's stage or handoff even if the child fails.
                return run_verified_recovery_worker(prepared, args, &install_dir);
            }
        }
    }

    write_status(
        &data_dir,
        "applying",
        "Применяю выбранные модульные обновления…",
        &updates,
    );
    write_recovery_phase(&data_dir, "downloaded", None);
    let telemetry_state = std::cell::RefCell::new(DownloadTelemetryState::default());
    let result = apply_updates(
        &install_dir,
        &data_dir,
        &updates,
        wait_pid,
        relaunch.as_deref(),
        health_file.as_deref(),
        &|message, percent, download| {
            let now = std::time::Instant::now();
            let (telemetry, should_write) =
                telemetry_state.borrow_mut().record(now, percent, download);
            if should_write {
                write_status_with_telemetry(
                    &data_dir,
                    "applying",
                    &format!("{message} — {percent}%"),
                    &updates,
                    telemetry,
                );
            }
        },
    );
    match result {
        Ok(()) => {
            // A detached updater replacement has only been scheduled. The
            // next worker verifies the installed set; do not claim a commit yet.
            write_recovery_phase(&data_dir, apply_completion_phase(&updates), None);
            ExitCode::SUCCESS
        }
        Err(error) => {
            write_recovery_phase(&data_dir, "rolled-back", Some("apply-failed"));
            write_status(&data_dir, "failed", &error, &updates);
            fail(error)
        }
    }
}

// Only a genuine NotFound is absence. A dangling symlink, reparse point,
// wrong object type or metadata access error is ambiguous ownership.
fn bootstrap_path_metadata(path: &Path, directory: bool) -> Result<Option<fs::Metadata>, String> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => {
            return Err("updater: не удалось проверить файл транзакции самообновления".to_owned())
        }
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return Err(
                "updater: неожиданная точка перенаправления транзакции самообновления".to_owned(),
            );
        }
    }
    let kind = metadata.file_type();
    if (directory && !kind.is_dir()) || (!directory && !kind.is_file()) {
        return Err("updater: неожиданный тип файла транзакции самообновления".to_owned());
    }
    Ok(Some(metadata))
}

fn has_unresolved_bootstrap_backups(state: &Path) -> Result<bool, String> {
    let mut present = false;
    for (name, directory) in [
        ("updater-previous.exe", false),
        ("updater-previous", true),
        ("updater-package-previous.zip", false),
        ("updater-legacy-previous.exe", false),
        ("components-previous.json", false),
    ] {
        present |= bootstrap_path_metadata(&state.join(name), directory)?.is_some();
    }
    Ok(present)
}

fn valid_bootstrap_artifact(size: u64, sha256: &str) -> bool {
    size > 0
        && size <= MAX_UPDATE_ARTIFACT_BYTES
        && sha256.len() == 64
        && sha256.as_bytes().iter().all(u8::is_ascii_hexdigit)
}

fn verify_bootstrap_installation(
    install_dir: &Path,
    pending: &Path,
    expected_size: u64,
    expected_sha256: &str,
) -> Result<(), String> {
    if !valid_bootstrap_artifact(expected_size, expected_sha256) {
        return Err("updater: invalid bootstrap package receipt".to_owned());
    }
    if bootstrap_path_metadata(pending, false)?.is_none() {
        return Err("updater: bootstrap owner marker missing".to_owned());
    }
    let marker = read_bounded_text(pending)?;
    let mut lines = marker.lines();
    let version = lines.next().unwrap_or_default();
    let pid = lines.next().and_then(|line| line.strip_prefix("pid:"));
    if !is_valid_semver(version)
        || !compare_semver(version, RUNNING_UPDATER_VERSION.trim()).is_eq()
        || pid
            .and_then(|pid| pid.parse::<u32>().ok())
            .filter(|pid| *pid > 0)
            .is_none()
        || lines.next().is_some()
    {
        return Err(
            "updater: bootstrap version or marker does not match the running worker".to_owned(),
        );
    }
    let installed = read_installed_module_manifest(install_dir)?;
    let mut records = installed
        .components
        .iter()
        .filter(|component| component.id == "updater");
    let Some(record) = records.next() else {
        return Err("updater: installed bootstrap record is missing".to_owned());
    };
    if records.next().is_some()
        || !compare_semver(&record.version, version).is_eq()
        || !install_dir.join("updater.zip").is_file()
        || !install_dir
            .join("updater")
            .join("EvoHimeUpdater.exe")
            .is_file()
        || !install_dir
            .join("updater")
            .join("resources")
            .join("app.asar")
            .is_file()
    {
        return Err("updater: incomplete installed bootstrap package".to_owned());
    }
    let archive_path = install_dir.join("updater.zip");
    if fs::metadata(&archive_path)
        .map_err(|error| error.to_string())?
        .len()
        != expected_size
    {
        return Err("updater: installed bootstrap package size mismatch".to_owned());
    }
    let (size, sha256) = stream_file_hash(&archive_path)?;
    if size != expected_size || !sha256.eq_ignore_ascii_case(expected_sha256) {
        return Err("updater: installed bootstrap package digest mismatch".to_owned());
    }
    Ok(())
}

fn bootstrap_failure_requires_repair(path: &Path) -> bool {
    !matches!(
        read_bounded_text(path).unwrap_or_default().trim(),
        "wait-timeout"
            | "staged-package"
            | "backup-worker"
            | "replace-worker"
            | "backup-ui"
            | "replace-ui"
            | "backup-legacy"
            | "backup-package"
            | "replace-package"
            | "backup-manifest"
            | "replace-manifest"
            | "verify-worker"
    )
}

/// Читаем только фиксированный код шага; неизвестное содержимое не показываем.
fn bootstrap_failure_message(path: &Path) -> String {
    let code = read_bounded_text(path).unwrap_or_default();
    let phase = match code.trim() {
        "wait-timeout" => "закрытие процессов",
        "staged-package" => "проверка подготовленного пакета",
        "backup-worker" => "создание резервной копии",
        "replace-worker" => "замена программы обновления",
        "backup-ui" => "освобождение прежнего окна обновления",
        "replace-ui" => "замена окна обновления",
        "backup-legacy" => "резервирование старого окна",
        "backup-package" => "резервирование пакета",
        "replace-package" => "замена пакета",
        "backup-manifest" => "резервирование списка компонентов",
        "replace-manifest" => "замена списка компонентов",
        "verify-worker" => "проверка нового обновляющего модуля",
        "rollback-incomplete" => "не удалось полностью восстановить прежние файлы",
        "unresolved-backup" => "остались резервные файлы предыдущей транзакции",
        _ => "неизвестный шаг",
    };
    if bootstrap_failure_requires_repair(path) {
        format!("Самообновление не завершилось ({phase}). Восстановите установку официальным установщиком.")
    } else {
        format!("Самообновление не завершилось ({phase}). Повторите вручную или восстановите установку официальным установщиком.")
    }
}

/// Возвращает цель незавершённого самообновления только если его
/// bootstrap и защитная копия исходного worker уже отсутствуют.
/// LF и CRLF допустимы при чтении старых маркеров. Если предыдущая
/// транзакция ещё может владеть установкой, новую не запускаем.
fn orphaned_updater_handoff(state: &Path) -> Result<Option<String>, String> {
    let Some((version, pid)) = read_pending_bootstrap(state)? else {
        return Ok(None);
    };
    let script_present =
        bootstrap_path_metadata(&state.join(format!("updater-bootstrap-{pid}.cmd")), false)?
            .is_some();
    let guard_present = bootstrap_path_metadata(
        &state.join(format!("updater-replace-source-{pid}.exe")),
        false,
    )?
    .is_some();
    if script_present || guard_present {
        return Err(
            "updater: предыдущая транзакция ещё может быть активна, повторите проверку".to_owned(),
        );
    }
    Ok(Some(version))
}

/// Valid legacy markers without either owner artifact remain recoverable.
fn read_pending_bootstrap(state: &Path) -> Result<Option<(String, u32)>, String> {
    let path = state.join("updater-relaunch.pending");
    if bootstrap_path_metadata(&path, false)?.is_none() {
        return Ok(None);
    }
    let marker = read_bounded_text(&path)?;
    let mut lines = marker.lines();
    let version = lines.next().unwrap_or_default();
    let pid = lines
        .next()
        .and_then(|line| line.strip_prefix("pid:"))
        .and_then(|pid| pid.parse::<u32>().ok())
        .filter(|pid| *pid > 0);
    let Some(pid) = pid else {
        return Err("updater: повреждён маркер прошлого самообновления".to_owned());
    };
    if !is_valid_semver(version) || lines.next().is_some() {
        return Err("updater: повреждён маркер прошлого самообновления".to_owned());
    }
    Ok(Some((version.to_owned(), pid)))
}

/// The marker alone does not establish a live handoff. Bind both PID-named
/// artifacts to the script's declared owner and the exact installed/backup
/// worker snapshot. Partial/ambiguous ownership fails closed, not as success.
fn active_bootstrap_owner(state: &Path, install_dir: &Path) -> Result<bool, String> {
    let Some((_, pid)) = read_pending_bootstrap(state)? else {
        return Ok(false);
    };
    let script = state.join(format!("updater-bootstrap-{pid}.cmd"));
    let guard = state.join(format!("updater-replace-source-{pid}.exe"));
    let script_metadata = bootstrap_path_metadata(&script, false)?;
    let guard_metadata = bootstrap_path_metadata(&guard, false)?;
    if script_metadata.is_none() && guard_metadata.is_none() {
        return Ok(false);
    }
    let ambiguous = || {
        "updater: неполная транзакция самообновления, дождитесь завершения или восстановите установку".to_owned()
    };
    let Some(guard_metadata) = guard_metadata else {
        return Err(ambiguous());
    };
    if script_metadata.is_none() {
        return Err(ambiguous());
    }
    let text = read_bounded_text(&script)?;
    let expected_owner = format!("set \"SCRIPT_PID={pid}\"");
    let expected_guard = format!(
        "set \"SOURCE_GUARD={}\"",
        guard.display().to_string().replace('%', "%%")
    );
    let expected_marker = format!(
        "set \"MARKER={}\"",
        state
            .join("updater-relaunch.pending")
            .display()
            .to_string()
            .replace('%', "%%")
    );
    if ![expected_owner, expected_guard, expected_marker]
        .iter()
        .all(|expected| text.lines().any(|line| line == expected.as_str()))
    {
        return Err(ambiguous());
    }
    let size = guard_metadata.len();
    if size == 0 || size > MAX_UPDATE_ARTIFACT_BYTES {
        return Err(ambiguous());
    }
    let receipt = stream_file_hash(&guard).map_err(|_| ambiguous())?;
    for candidate in [
        install_dir.join("evohime-updater.exe"),
        state.join("updater-previous.exe"),
    ] {
        let Some(metadata) = bootstrap_path_metadata(&candidate, false)? else {
            continue;
        };
        if metadata.len() == size
            && stream_file_hash(&candidate).map_err(|_| ambiguous())? == receipt
        {
            return Ok(true);
        }
    }
    Err(ambiguous())
}

// The old detached cmd invokes precisely this four-element argv. A regular
// check can have the same shape, but it can only verify an already swapped
// set and cannot run any side-effecting operation while the owner is active.
fn legacy_bootstrap_check_args(args: &[String]) -> bool {
    args.len() == 4
        && args[1] == "--check"
        && args[2] == "--install-dir"
        && !args[3].is_empty()
        && !args[3].starts_with("--")
}

fn verify_legacy_bootstrap_installation(
    state: &Path,
    install_dir: &Path,
    executable: &Path,
) -> Result<(), String> {
    let rejected = || "updater: legacy bootstrap verification not established".to_owned();
    let Some((version, pid)) = read_pending_bootstrap(state)? else {
        return Err(rejected());
    };
    if !compare_semver(&version, RUNNING_UPDATER_VERSION.trim()).is_eq() {
        return Err(rejected());
    }
    let script_path = state.join(format!("updater-bootstrap-{pid}.cmd"));
    if bootstrap_path_metadata(&script_path, false)?.is_none() {
        return Err(rejected());
    }
    let script = read_bounded_text(&script_path)?;
    let legacy_check = r#""%UPDATER%" --check --install-dir "%INSTALL_DIR%" >NUL 2>NUL"#;
    if !script.lines().any(|line| line == legacy_check) || script.contains("--verify-bootstrap") {
        return Err(rejected());
    }
    let guard = state.join(format!("updater-replace-source-{pid}.exe"));
    let backup = state.join("updater-previous.exe");
    let worker = install_dir.join("evohime-updater.exe");
    let package = install_dir.join("updater.zip");
    let inventory = install_dir.join("evohime.components.json");
    let cache = state.join(COMPATIBLE_MANIFEST_CACHE_FILE);
    let prior_inventory = state.join("components-previous.json");
    let staging = state.parent().ok_or_else(rejected)?.join("update-staging");
    let staged_receipt = staging.join(STAGED_CACHE_FILE);
    if bootstrap_path_metadata(&staging, true)?.is_none() {
        return Err(rejected());
    }
    // The full old worker backup must still match its source guard; a
    // pre-swap worker or a different executable may not acknowledge the swap.
    for path in [
        &guard,
        &backup,
        &worker,
        &package,
        &inventory,
        &cache,
        &prior_inventory,
        &staged_receipt,
    ] {
        if bootstrap_path_metadata(path, false)?.is_none() {
            return Err(rejected());
        }
    }
    if fs::canonicalize(executable).map_err(|_| rejected())?
        != fs::canonicalize(&worker).map_err(|_| rejected())?
    {
        return Err(rejected());
    }
    for path in [&guard, &backup, &worker] {
        let metadata = bootstrap_path_metadata(path, false)?.ok_or_else(rejected)?;
        if metadata.len() == 0 || metadata.len() > MAX_UPDATE_ARTIFACT_BYTES {
            return Err(rejected());
        }
    }
    let previous: InstalledManifest = parse_json_text(&read_bounded_text(&prior_inventory)?)?;
    let mut previous = previous
        .components
        .iter()
        .filter(|entry| entry.id == "updater");
    let previous_worker = previous.next().ok_or_else(rejected)?;
    if previous.next().is_some()
        || !is_valid_semver(&previous_worker.version)
        || !compare_semver(&previous_worker.version, &version).is_lt()
    {
        return Err(rejected());
    }
    let old = stream_file_hash(&guard)?;
    if old != stream_file_hash(&backup)? || old == stream_file_hash(&worker)? {
        return Err(rejected());
    }
    for path in [
        install_dir.join("updater"),
        install_dir.join("updater/resources"),
    ] {
        if bootstrap_path_metadata(&path, true)?.is_none() {
            return Err(rejected());
        }
    }
    for path in [
        install_dir.join("updater/EvoHimeUpdater.exe"),
        install_dir.join("updater/resources/app.asar"),
    ] {
        if bootstrap_path_metadata(&path, false)?.is_none() {
            return Err(rejected());
        }
    }

    // The old worker had already fetched/validated the compatible set and
    // written the exact archive receipt into the next installed inventory.
    // Read both receipts without refreshing the cache or starting a request.
    let compatible: CompatibleManifest = parse_json_text(&read_bounded_text(&cache)?)?;
    validate_compatible_manifest(&compatible)?;
    let component = compatible
        .components
        .iter()
        .find(|entry| entry.id == "updater")
        .ok_or_else(rejected)?;
    if !compare_semver(&component.version, &version).is_eq()
        || component.artifact.as_deref() != Some("updater.zip")
    {
        return Err(rejected());
    }
    let staged: StagedCacheManifest = parse_json_text(&read_bounded_text(&staged_receipt)?)?;
    let mut staged_records = staged
        .modules
        .iter()
        .filter(|entry| entry.module == "updater");
    let staged_record = staged_records.next().ok_or_else(rejected)?;
    if staged.schema != STAGED_CACHE_SCHEMA
        || staged_records.next().is_some()
        || !compare_semver(&staged_record.version, &version).is_eq()
        || staged_record.artifact != "updater.zip"
        || staged_record.size != component.size
        || !staged_record.sha256.eq_ignore_ascii_case(&component.sha256)
    {
        return Err(rejected());
    }
    let inventory: serde_json::Value = parse_json_text(&read_bounded_text(&inventory)?)?;
    let records = inventory
        .get("components")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(rejected)?;
    let mut records = records
        .iter()
        .filter(|entry| entry.get("id").and_then(serde_json::Value::as_str) == Some("updater"));
    let record = records.next().ok_or_else(rejected)?;
    if records.next().is_some()
        || record
            .get("version")
            .and_then(serde_json::Value::as_str)
            .is_none_or(|value| !compare_semver(value, &version).is_eq())
        || record.get("artifact").and_then(serde_json::Value::as_str) != Some("updater.zip")
        || record.get("path").and_then(serde_json::Value::as_str) != Some("updater.zip")
        || record.get("size").and_then(serde_json::Value::as_u64) != Some(component.size)
        || record
            .get("sha256")
            .and_then(serde_json::Value::as_str)
            .is_none_or(|value| !value.eq_ignore_ascii_case(&component.sha256))
    {
        return Err(rejected());
    }
    verify_bootstrap_installation(
        install_dir,
        &state.join("updater-relaunch.pending"),
        component.size,
        &component.sha256,
    )?;
    verify_legacy_bootstrap_archive_entries(&package, install_dir)?;
    // This compatibility acknowledgement is read-only. Re-read the owner
    // after hashing so the old script cannot be mistaken for an orphan.
    if read_pending_bootstrap(state)?.as_ref() != Some(&(version, pid))
        || !active_bootstrap_owner(state, install_dir)?
    {
        return Err(rejected());
    }
    Ok(())
}

// The official package contains one worker at its root and an updater/
// Electron directory. Match every regular entry against the digest-verified
// ZIP without extracting or mutating installed files. Track implicit parent
// directories as well as explicit entries, including Windows case aliases.
fn verify_legacy_bootstrap_archive_entries(
    package: &Path,
    install_dir: &Path,
) -> Result<(), String> {
    let rejected = || "updater: legacy bootstrap installed bytes do not match package".to_owned();
    let mut archive = zip::ZipArchive::new(fs::File::open(package).map_err(|_| rejected())?)
        .map_err(|_| rejected())?;
    if archive.len() > MAX_ARCHIVE_ENTRIES || bootstrap_path_metadata(install_dir, true)?.is_none()
    {
        return Err(rejected());
    }
    let required = [
        PathBuf::from("evohime-updater.exe"),
        Path::new("updater").join("EvoHimeUpdater.exe"),
        Path::new("updater").join("resources").join("app.asar"),
    ];
    let mut found = [false; 3];
    let mut declared = std::collections::HashSet::new();
    let mut layout = std::collections::HashMap::<String, (PathBuf, bool)>::new();
    let mut canonical_layout = std::collections::HashMap::<PathBuf, PathBuf>::new();
    let mut total_bytes = 0u64;
    let mut buffer = [0u8; 64 * 1024];
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(|_| rejected())?;
        let name = entry.name().map_err(|_| rejected())?;
        let relative =
            normalize_enclosed_archive_path(&name, entry.enclosed_name()).ok_or_else(rejected)?;
        let directory = entry.is_dir();
        if entry.is_symlink()
            || !(relative.starts_with("updater")
                || (!directory && relative == Path::new("evohime-updater.exe")))
            || (relative == Path::new("updater") && !directory)
            || (directory && entry.size() != 0)
        {
            return Err(rejected());
        }
        let mut prefix = PathBuf::new();
        let mut folded = String::new();
        for part in relative.components() {
            let name = part.as_os_str().to_str().ok_or_else(rejected)?;
            // Reject Win32 path aliases and device names rather than trying
            // to reconcile their different filesystem identities.
            let stem = name
                .split('.')
                .next()
                .unwrap_or_default()
                .trim_end_matches(' ')
                .to_ascii_uppercase();
            if name.ends_with('.')
                || name.ends_with(' ')
                || name
                    .chars()
                    .any(|ch| ch.is_control() || matches!(ch, '<' | '>' | '"' | '|' | '?' | '*'))
                || matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
                || ((stem.starts_with("COM") || stem.starts_with("LPT"))
                    && stem.len() == 4
                    && stem.as_bytes()[3].is_ascii_digit())
                || ["COM¹", "COM²", "COM³", "LPT¹", "LPT²", "LPT³"].contains(&stem.as_str())
            {
                return Err(rejected());
            }
            prefix.push(name);
            if !folded.is_empty() {
                folded.push('/');
            }
            folded.push_str(&name.to_lowercase());
            let leaf = prefix == relative;
            let is_directory = !leaf || directory;
            if let Some((existing, existing_directory)) = layout.get(&folded) {
                if existing != &prefix || *existing_directory != is_directory {
                    return Err(rejected());
                }
            } else {
                layout.insert(folded.clone(), (prefix.clone(), is_directory));
            }
            if layout.len() > MAX_ARCHIVE_ENTRIES {
                return Err(rejected());
            }
            let installed_path = install_dir.join(&prefix);
            if bootstrap_path_metadata(&installed_path, is_directory)?.is_none() {
                return Err(rejected());
            }
            let canonical = fs::canonicalize(installed_path).map_err(|_| rejected())?;
            if let Some(previous) = canonical_layout.get(&canonical) {
                if previous != &prefix {
                    return Err(rejected());
                }
            } else {
                canonical_layout.insert(canonical, prefix.clone());
            }
            if leaf && !declared.insert(folded.clone()) {
                return Err(rejected());
            }
        }
        if directory {
            continue;
        }
        total_bytes = total_bytes.checked_add(entry.size()).ok_or_else(rejected)?;
        if total_bytes > MAX_ARCHIVE_UNCOMPRESSED_BYTES {
            return Err(rejected());
        }
        let installed = install_dir.join(&relative);
        let metadata = bootstrap_path_metadata(&installed, false)?.ok_or_else(rejected)?;
        if metadata.len() != entry.size() {
            return Err(rejected());
        }
        let (size, installed_digest) = stream_file_hash(&installed)?;
        if size != entry.size() {
            return Err(rejected());
        }
        let mut digest = sha2::Sha256::new();
        let mut bytes = 0u64;
        loop {
            let count = entry.read(&mut buffer).map_err(|_| rejected())?;
            if count == 0 {
                break;
            }
            bytes = bytes.checked_add(count as u64).ok_or_else(rejected)?;
            if bytes > size {
                return Err(rejected());
            }
            digest.update(&buffer[..count]);
        }
        let archived_digest = digest
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        if bytes != size || archived_digest != installed_digest {
            return Err(rejected());
        }
        if let Some(slot) = required.iter().position(|path| path == &relative) {
            found[slot] = true;
        }
    }
    if !found.iter().all(|matched| *matched) {
        return Err(rejected());
    }
    // A moved pre-extracted Electron directory must not contain unexpected
    // executables or libraries. Enumerate only updater/ and only known
    // directories, with the same bound as the archive layout.
    let mut expected = layout
        .into_values()
        .collect::<std::collections::HashMap<_, _>>();
    expected.remove(Path::new("evohime-updater.exe"));
    verify_legacy_bootstrap_installed_tree(install_dir, expected)?;
    Ok(())
}

fn verify_legacy_bootstrap_installed_tree(
    install_dir: &Path,
    mut expected: std::collections::HashMap<PathBuf, bool>,
) -> Result<(), String> {
    let rejected = || "updater: legacy bootstrap installed tree does not match package".to_owned();
    let mut pending = vec![PathBuf::from("updater")];
    let mut visited = 0usize;
    while let Some(relative) = pending.pop() {
        visited = visited.checked_add(1).ok_or_else(rejected)?;
        if visited > MAX_ARCHIVE_ENTRIES {
            return Err(rejected());
        }
        let directory = expected.remove(&relative).ok_or_else(rejected)?;
        let installed = install_dir.join(&relative);
        if bootstrap_path_metadata(&installed, directory)?.is_none() {
            return Err(rejected());
        }
        if !directory {
            continue;
        }
        for entry in fs::read_dir(installed).map_err(|_| rejected())? {
            let entry = entry.map_err(|_| rejected())?;
            let child = relative.join(entry.file_name());
            // Check before queueing: unexpected paths never get traversed.
            if !expected.contains_key(&child)
                || visited.saturating_add(pending.len()) >= MAX_ARCHIVE_ENTRIES
            {
                return Err(rejected());
            }
            pending.push(child);
        }
    }
    if !expected.is_empty() {
        return Err(rejected());
    }
    Ok(())
}

struct VerifiedRecoveryWorker {
    directory: PathBuf,
    executable: PathBuf,
}

/// Не доверяем ранее распакованным EXE/ASAR: пакет должен совпадать
/// с проверенным кандидатом GitHub, затем распаковывается заново в
/// эксклюзивный рабочий каталог. Сторонний код из кеша не запускается.
fn prepare_verified_recovery_worker(
    data_dir: &Path,
    update: &UpdateCandidate,
) -> Result<VerifiedRecoveryWorker, String> {
    let staging = data_dir.join("update-staging");
    let archive = staging.join("updater.zip");
    if update.module != "updater" || !verify_file_matches_candidate(&archive, update) {
        return Err("updater: пакет восстановления не совпадает с релизом".to_owned());
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|error| error.to_string())?
        .as_nanos();
    let directory = data_dir
        .join("update-state")
        .join(format!("updater-resume-{}-{stamp}", std::process::id()));
    fs::create_dir(&directory).map_err(|error| error.to_string())?;
    let result = (|| {
        let package = directory.join("package");
        extract_updater_package(&archive, &package)?;
        let executable = package.join("evohime-updater.exe");
        let next = directory.join("verified-worker.next");
        fs::copy(&executable, &next).map_err(|error| error.to_string())?;
        // Дочерний worker использует обновлённый, проверенный staging.
        replace_staged_path(&next, &staging.join("evohime-updater.exe.next"))?;
        replace_staged_path(&package.join("updater"), &staging.join("updater"))?;
        Ok(VerifiedRecoveryWorker {
            directory: directory.clone(),
            executable,
        })
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&directory);
    }
    result
}

fn recovery_worker_exit_code(code: Option<i32>) -> ExitCode {
    match code {
        Some(0) => ExitCode::SUCCESS,
        Some(code) if code == i32::from(APPLY_LOCK_BUSY_EXIT_CODE) => {
            ExitCode::from(APPLY_LOCK_BUSY_EXIT_CODE)
        }
        _ => ExitCode::FAILURE,
    }
}

fn run_verified_recovery_worker(
    prepared: VerifiedRecoveryWorker,
    args: &[String],
    install_dir: &Path,
) -> ExitCode {
    let mut command = Command::new(&prepared.executable);
    command
        .args(args.iter().skip(1))
        .arg("--resume-self-update")
        .arg("--resume-parent-pid")
        .arg(std::process::id().to_string())
        .current_dir(install_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit());
    configure_hidden_process(&mut command);
    let status = command.status();
    let _ = fs::remove_dir_all(&prepared.directory);
    match status {
        Ok(status) => {
            let code = status.code();
            if !status.success() && code != Some(i32::from(APPLY_LOCK_BUSY_EXIT_CODE)) {
                eprintln!("updater: восстановление завершилось с кодом {status}");
            }
            recovery_worker_exit_code(code)
        }
        Err(error) => fail(format!(
            "updater: не удалось запустить worker восстановления: {error}"
        )),
    }
}

fn apply_completion_phase(updates: &[UpdateCandidate]) -> &'static str {
    if updates.iter().any(|update| update.module == "updater") {
        "downloaded"
    } else {
        "committed"
    }
}

fn write_recovery_phase(data_dir: &Path, phase: &str, reason: Option<&str>) {
    let path = data_dir.join("update-state").join("recovery.json");
    let mut journal = read_recovery_journal(&path)
        .ok()
        .flatten()
        .unwrap_or_else(|| {
            evohime_update_agent::RecoveryJournal::new(
                format!("update-{}", std::process::id()),
                phase,
            )
        });
    journal.phase = phase.to_owned();
    journal.fallback_available = data_dir
        .join("update-state")
        .join("updater-fallback.exe")
        .is_file();
    journal.reason_code = reason.map(str::to_owned);
    if reason.is_some() {
        journal.retry_count = journal
            .retry_count
            .saturating_add(1)
            .min(evohime_update_agent::MAX_RECOVERY_ATTEMPTS);
    }
    let _ = write_recovery_journal(&path, &journal);
}

/// Compatibility entry point for older shortcuts. The visible updater is a
/// standalone Electron package in the updater module; this Rust process only forwards the launch
/// request and remains a headless worker.
fn launch_shell(args: &[String]) -> ExitCode {
    let install_dir = argument_value(args, "--install-dir")
        .map(PathBuf::from)
        .or_else(|| {
            env::current_exe()
                .ok()
                .and_then(|path| path.parent().map(PathBuf::from))
        });
    let Some(install_dir) = install_dir else {
        return fail("cannot determine install directory");
    };
    let data_dir = data_directory(&install_dir);
    if let Err(error) = launch_preflight(&install_dir, &data_dir) {
        let fallback = data_dir.join("update-state").join("updater-fallback.exe");
        if fallback.is_file() && fallback != env::current_exe().unwrap_or_default() {
            let _ = Command::new(fallback)
                .args(["--launch", "--install-dir"])
                .arg(&install_dir)
                .spawn();
            return ExitCode::SUCCESS;
        }
        write_status(
            &data_dir,
            "manual-recovery",
            &format!("Автоматическое восстановление остановлено: {error}"),
            &[],
        );
        return fail("updater recovery requires manual action");
    }
    let updater = updater_ui_executable(&install_dir);
    if !updater.is_file() {
        return fail(format!(
            "Electron updater is missing: {}",
            updater.display()
        ));
    }
    match Command::new(updater)
        .args(["--evohime-updater", "--install-dir"])
        .arg(&install_dir)
        .current_dir(&install_dir)
        .spawn()
    {
        Ok(_) => ExitCode::SUCCESS,
        Err(error) => fail(error),
    }
}

fn updater_ui_executable(install_dir: &Path) -> PathBuf {
    let packaged = install_dir.join("updater").join("EvoHimeUpdater.exe");
    if packaged.is_file() {
        packaged
    } else {
        // Clients installed before the module split keep the legacy entrypoint
        // at the installation root until the first updater package succeeds.
        install_dir.join("EvoHimeUpdater.exe")
    }
}

fn self_test(args: &[String]) -> ExitCode {
    let Some(install_dir) = argument_value(args, "--install-dir")
        .map(PathBuf::from)
        .or_else(|| {
            env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(PathBuf::from))
        })
    else {
        return fail("cannot determine install directory");
    };
    match self_test_inner(&install_dir) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => fail(error),
    }
}

fn self_test_inner(install_dir: &Path) -> Result<(), String> {
    if !install_dir.is_absolute() || !install_dir.is_dir() {
        return Err("invalid install directory".into());
    }
    let current = env::current_exe().map_err(|e| e.to_string())?;
    let metadata = fs::metadata(&current).map_err(|e| e.to_string())?;
    let mut file = fs::File::open(&current).map_err(|e| e.to_string())?;
    let mut digest = sha2::Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let count = file.read(&mut buffer).map_err(|e| e.to_string())?;
        if count == 0 {
            break;
        }
        digest.update(&buffer[..count]);
    }
    validate_pe_artifact(&current, metadata.len(), &hex::encode(digest.finalize()))?;
    let data = data_directory(install_dir);
    fs::create_dir_all(data.join("update-state")).map_err(|e| e.to_string())?;
    if let Some(journal) = read_recovery_journal(&data.join("update-state").join("recovery.json"))?
    {
        if journal.phase == "manual-recovery" {
            return Err("recovery journal requires manual action".into());
        }
    }
    Ok(())
}

fn launch_preflight(install_dir: &Path, data_dir: &Path) -> Result<(), String> {
    let state = data_dir.join("update-state");
    fs::create_dir_all(&state).map_err(|e| e.to_string())?;
    ensure_fallback(install_dir, data_dir)?;
    let current = env::current_exe().map_err(|e| e.to_string())?;
    let current_hash = hash_file(&current)?;
    let fallback = state.join("updater-fallback.exe");
    let fallback_metadata = fs::metadata(&fallback).map_err(|e| e.to_string())?;
    validate_pe_artifact(&fallback, fallback_metadata.len(), &hash_file(&fallback)?)?;
    let journal_path = state.join("recovery.json");
    if let Some(journal) = read_recovery_journal(&journal_path)? {
        if journal.phase == "replaced" || journal.phase == "self-tested" {
            let mut committed = journal;
            committed.phase = "committed".into();
            committed.active_sha256 = current_hash.clone();
            committed.fallback_available = true;
            write_recovery_journal(&journal_path, &committed)?;
        }
    }
    let updater_ui = updater_ui_executable(install_dir);
    if !updater_ui.is_file()
        || !updater_ui
            .parent()
            .map(|parent| parent.join("resources").join("app.asar").is_file())
            .unwrap_or(false)
    {
        return Err(format!(
            "Electron updater UI is missing or incomplete: {}",
            updater_ui.display()
        ));
    }
    self_test_inner(install_dir)?;
    let mut tested = read_recovery_journal(&journal_path)?.unwrap_or_else(|| {
        evohime_update_agent::RecoveryJournal::new(
            format!("launch-{}", std::process::id()),
            "self-tested",
        )
    });
    tested.phase = "self-tested".into();
    tested.active_sha256 = current_hash;
    tested.fallback_available = true;
    write_recovery_journal(&journal_path, &tested)
}

fn ensure_fallback(install_dir: &Path, data_dir: &Path) -> Result<(), String> {
    let current = env::current_exe().map_err(|e| e.to_string())?;
    let fallback = data_dir.join("update-state").join("updater-fallback.exe");
    if fallback.is_file() {
        let metadata = fs::metadata(&fallback).map_err(|e| e.to_string())?;
        if validate_pe_artifact(&fallback, metadata.len(), &hash_file(&fallback)?).is_ok() {
            return Ok(());
        }
        fs::remove_file(&fallback).map_err(|e| e.to_string())?;
    }
    if !install_dir.is_absolute() {
        return Err("install directory must be absolute".into());
    }
    let fallback_parent = fallback
        .parent()
        .ok_or_else(|| "updater fallback path has no parent".to_owned())?;
    fs::create_dir_all(fallback_parent).map_err(|e| e.to_string())?;
    let temporary = fallback.with_extension("exe.part");
    fs::copy(&current, &temporary).map_err(|e| e.to_string())?;
    fs::rename(&temporary, &fallback).map_err(|e| e.to_string())
}

fn refresh_verified_fallback(install_dir: &Path, data_dir: &Path) -> Result<(), String> {
    let current = fs::canonicalize(env::current_exe().map_err(|error| error.to_string())?)
        .map_err(|error| error.to_string())?;
    let installed = fs::canonicalize(install_dir.join("evohime-updater.exe"))
        .map_err(|error| error.to_string())?;
    if current != installed {
        return Ok(());
    }
    let size = fs::metadata(&current)
        .map_err(|error| error.to_string())?
        .len();
    let hash = hash_file(&current)?;
    validate_pe_artifact(&current, size, &hash)?;
    let fallback = data_dir.join("update-state").join("updater-fallback.exe");
    if hash_file(&fallback).ok().as_deref() == Some(hash.as_str()) {
        return Ok(());
    }
    let temporary = fallback.with_extension("exe.verified.part");
    fs::copy(&current, &temporary).map_err(|error| error.to_string())?;
    if let Err(error) = validate_pe_artifact(&temporary, size, &hash) {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    // rename replaces the existing destination atomically on Windows; never
    // delete the last known-good fallback before the replacement is verified.
    if let Err(error) = fs::rename(&temporary, &fallback) {
        let _ = fs::remove_file(&temporary);
        return Err(error.to_string());
    }
    Ok(())
}

fn hash_file(path: &Path) -> Result<String, String> {
    let mut file = fs::File::open(path).map_err(|e| e.to_string())?;
    let mut digest = sha2::Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let count = file.read(&mut buffer).map_err(|e| e.to_string())?;
        if count == 0 {
            break;
        }
        digest.update(&buffer[..count]);
    }
    Ok(hex::encode(digest.finalize()))
}

const MODULE_IDS: &[&str] = &[
    "shell-host",
    "ui-bundle",
    "core",
    "core-assets",
    "supervisor",
    "cli",
    "analysis-worker",
    "listener",
    "listener-runtime",
    "transaction",
    "updater",
    "verifier",
    "hive",
    "evals",
    "media-voice",
    "research",
    "remote-a2a",
    "ambient",
    "computer-use",
    "workflow-engine",
    "rag-memory",
    "tools-workspace",
    "tools-exec",
    "model-adapters",
    "model-router",
];
const MAX_JSON_RESPONSE_BYTES: usize = 8 * 1024 * 1024;
const MAX_LOCAL_JSON_BYTES: usize = 256 * 1024;
const MAX_COMPATIBLE_SUMMARY_BYTES: usize = 16 * 1024;
const MAX_COMPATIBLE_CHANGES: usize = 64;
const MAX_COMPATIBLE_CHANGE_BYTES: usize = 8 * 1024;
const MAX_COMPATIBLE_DEPENDENCY_BYTES: usize = 64;
const MAX_UPDATE_ARTIFACT_BYTES: u64 = 1024 * 1024 * 1024;
const COMPATIBLE_MANIFEST_CACHE_FILE: &str = "compatible-manifest.json";
const JSON_REQUEST_ATTEMPTS: u32 = 4;

fn argument_value<'a>(args: &'a [String], name: &str) -> Option<&'a String> {
    args.windows(2)
        .find(|pair| pair[0] == name)
        .filter(|pair| !pair[1].starts_with("--"))
        .map(|pair| &pair[1])
}

fn optional_process_id(args: &[String], name: &str) -> Result<Option<u32>, String> {
    argument_value(args, name)
        .map(|value| {
            value
                .parse::<u32>()
                .map_err(|_| format!("{name} must be a process id"))
        })
        .transpose()
}

#[derive(serde::Deserialize)]
struct Release {
    tag_name: String,
    assets: Vec<ReleaseAsset>,
    #[serde(default)]
    id: Option<u64>,
}
#[derive(serde::Deserialize)]
struct ReleaseAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    id: Option<u64>,
    #[serde(default)]
    size: Option<u64>,
    #[serde(default)]
    digest: Option<String>,
}
#[derive(serde::Deserialize, serde::Serialize)]
struct CompatibleManifest {
    schema: String,
    product: String,
    os: String,
    architecture: String,
    updater: UpdaterRequirement,
    components: Vec<CompatibleComponent>,
}

#[derive(serde::Deserialize, serde::Serialize)]
struct UpdaterRequirement {
    minimum_version: String,
    update_first: bool,
}

#[derive(serde::Deserialize, serde::Serialize)]
struct CompatibleComponent {
    id: String,
    version: String,
    release_tag: String,
    manifest_asset: String,
    artifact: Option<String>,
    size: u64,
    sha256: String,
    #[serde(default, deserialize_with = "deserialize_nullable_vec")]
    dependencies: Vec<String>,
    restart: String,
    #[serde(default)]
    protocol: String,
    #[serde(default)]
    summary: String,
    #[serde(default, deserialize_with = "deserialize_nullable_vec")]
    changes: Vec<String>,
}

fn data_directory(install_dir: &Path) -> PathBuf {
    if let Ok(value) = env::var("EVOHIME_DATA_DIR") {
        if !value.trim().is_empty() {
            return PathBuf::from(value);
        }
    }
    env::var("LOCALAPPDATA")
        .map(|value| PathBuf::from(value).join("EvoHime"))
        .unwrap_or_else(|_| install_dir.to_path_buf())
}

fn read_compatible_manifest(
    client: &UpdaterHttpClient,
    repository: &str,
    data_dir: &Path,
) -> Result<CompatibleManifest, String> {
    let remote = (|| -> Result<CompatibleManifest, String> {
        let release: Release = get_json(
            client,
            &format!("https://api.github.com/repos/{repository}/releases/tags/compatibility"),
            "release совместимого комплекта",
        )?;
        if release.tag_name != "compatibility" {
            return Err("updater: неверный tag совместимого комплекта".to_owned());
        }
        let asset = release
            .assets
            .iter()
            .find(|asset| asset.name == "evohime.compatible.json")
            .ok_or_else(|| "updater: манифест совместимого комплекта отсутствует".to_owned())?;
        if !is_github_release_asset_url(&asset.browser_download_url) {
            return Err("updater: URL compatible manifest не является GitHub release asset".into());
        }
        let manifest: CompatibleManifest = get_json(
            client,
            &asset.browser_download_url,
            "манифест совместимого комплекта",
        )?;
        validate_compatible_manifest(&manifest)?;
        Ok(manifest)
    })();
    match remote {
        Ok(manifest) => {
            let _ = write_compatible_manifest_cache(data_dir, &manifest);
            Ok(manifest)
        }
        Err(remote_error) => {
            let cache_path = data_dir
                .join("update-state")
                .join(COMPATIBLE_MANIFEST_CACHE_FILE);
            match read_bounded_text(&cache_path)
                .and_then(|text| parse_json_text::<CompatibleManifest>(&text))
                .and_then(|manifest| {
                    validate_compatible_manifest(&manifest)?;
                    Ok(manifest)
                }) {
                Ok(manifest) => Ok(manifest),
                Err(cache_error) => Err(format!(
                    "{remote_error}; резервный манифест недоступен: {cache_error}"
                )),
            }
        }
    }
}

fn write_compatible_manifest_cache(
    data_dir: &Path,
    manifest: &CompatibleManifest,
) -> Result<(), String> {
    let state_dir = data_dir.join("update-state");
    fs::create_dir_all(&state_dir).map_err(|error| {
        format!("updater: не удалось создать кэш совместимого манифеста: {error}")
    })?;
    let path = state_dir.join(COMPATIBLE_MANIFEST_CACHE_FILE);
    let temporary = path.with_extension("json.tmp");
    let body = serde_json::to_vec(manifest).map_err(|error| {
        format!("updater: не удалось сериализовать кэш совместимого манифеста: {error}")
    })?;
    fs::write(&temporary, body)
        .and_then(|_| fs::rename(&temporary, &path))
        .map_err(|error| {
            format!("updater: не удалось сохранить кэш совместимого манифеста: {error}")
        })
}

fn validate_compatible_manifest(manifest: &CompatibleManifest) -> Result<(), String> {
    if manifest.schema != "evohime.compatible-set.v1"
        || manifest.product != "EvoHime"
        || manifest.os != "windows"
        || manifest.architecture != "x64"
        || !is_valid_semver(&manifest.updater.minimum_version)
        || manifest.components.is_empty()
    {
        return Err("updater: некорректный манифест совместимого комплекта".to_owned());
    }
    let mut ids = std::collections::HashSet::new();
    for component in &manifest.components {
        // Если компонент неизвестен этой версии updater (например, новый "hive"),
        // мы его игнорируем, чтобы обеспечить прямую совместимость и позволить
        // старому updater обновить самого себя.
        if !MODULE_IDS.contains(&component.id.as_str()) {
            continue;
        }
        if !ids.insert(component.id.as_str()) {
            return Err(format!(
                "updater: дублирующийся компонент: {}",
                component.id
            ));
        }
        if component.summary.len() > MAX_COMPATIBLE_SUMMARY_BYTES
            || component.changes.len() > MAX_COMPATIBLE_CHANGES
            || component
                .changes
                .iter()
                .any(|change| change.len() > MAX_COMPATIBLE_CHANGE_BYTES)
            || component.dependencies.len() > MODULE_IDS.len()
            || component
                .dependencies
                .iter()
                .any(|dependency| dependency.len() > MAX_COMPATIBLE_DEPENDENCY_BYTES)
        {
            return Err(format!(
                "updater: метаданные совместимого компонента превышают лимит: {}",
                component.id
            ));
        }
        let mut dependencies =
            std::collections::HashSet::with_capacity(component.dependencies.len());
        if component
            .dependencies
            .iter()
            .any(|dependency| dependency == &component.id || !dependencies.insert(dependency))
        {
            return Err(format!(
                "updater: повторная или циклическая зависимость компонента: {}",
                component.id
            ));
        }
        let prefix = format!("module-{}-v", component.id);
        if !component.release_tag.starts_with(&prefix)
            || !is_valid_semver(&component.release_tag[prefix.len()..])
            || !is_valid_semver(&component.version)
            || compare_semver(&component.version, &component.release_tag[prefix.len()..])
                != std::cmp::Ordering::Equal
            || component.manifest_asset.is_empty()
            || component.manifest_asset.contains('/')
            || component.manifest_asset.contains('\\')
            || component.manifest_asset.contains(':')
            || component.manifest_asset.contains("..")
        {
            return Err(format!(
                "updater: некорректная запись совместимого компонента: {}",
                component.id
            ));
        }
        if component.id == "listener-runtime" {
            if component.artifact.is_some() || component.size != 0 || !component.sha256.is_empty() {
                return Err("updater: listener-runtime не должен иметь бинарный hash".to_owned());
            }
        } else if component.artifact.as_deref().is_none_or(|artifact| {
            artifact.is_empty()
                || artifact.contains('/')
                || artifact.contains('\\')
                || artifact.contains(':')
                || artifact.contains("..")
        }) || component.size == 0
            || component.size > MAX_UPDATE_ARTIFACT_BYTES
            || component.sha256.len() != 64
            || !component
                .sha256
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit())
        {
            return Err(format!(
                "updater: некорректный artifact или hash для {}",
                component.id
            ));
        }
    }
    for component in &manifest.components {
        for dependency in &component.dependencies {
            if !ids.contains(dependency.as_str()) {
                return Err(format!(
                    "updater: зависимость {} отсутствует в совместимом комплекте",
                    dependency
                ));
            }
        }
    }
    let mut unresolved = ids.clone();
    while !unresolved.is_empty() {
        let resolved = manifest
            .components
            .iter()
            .filter(|component| {
                unresolved.contains(component.id.as_str())
                    && component
                        .dependencies
                        .iter()
                        .all(|dependency| !unresolved.contains(dependency.as_str()))
            })
            .map(|component| component.id.as_str())
            .collect::<Vec<_>>();
        if resolved.is_empty() {
            return Err("updater: цикл зависимостей в совместимом комплекте".to_owned());
        }
        for id in resolved {
            unresolved.remove(id);
        }
    }
    let updater = manifest
        .components
        .iter()
        .find(|component| component.id == "updater")
        .ok_or_else(|| "updater: совместимый комплект не содержит updater".to_owned())?;
    if compare_semver(&updater.version, &manifest.updater.minimum_version).is_lt() {
        return Err("updater: версия updater ниже требования совместимого комплекта".to_owned());
    }
    Ok(())
}

fn updater_first_if_required(
    updates: Vec<UpdateCandidate>,
    installed_version: &str,
    minimum_version: &str,
    update_first: bool,
) -> Result<Vec<UpdateCandidate>, String> {
    if !update_first || !compare_semver(installed_version, minimum_version).is_lt() {
        return Ok(updates);
    }
    updates
        .into_iter()
        .find(|update| update.module == "updater")
        .map(|update| vec![update])
        .ok_or_else(|| {
            "updater: compatible set не содержит доступного обновления updater".to_owned()
        })
}

fn compatible_update_modules(
    installed: &InstalledManifest,
    compatibility: &CompatibleManifest,
) -> Result<Vec<String>, String> {
    let available = compatibility
        .components
        .iter()
        .map(|component| ModuleRecord {
            id: component.id.clone(),
            version: component.version.clone(),
            dependencies: component.dependencies.clone(),
        })
        .collect::<Vec<_>>();
    let mut plan = select_outdated(installed, &available)?.modules;
    let installed_updater = installed
        .components
        .iter()
        .find(|component| component.id == "updater")
        .map_or("0.0.0", |component| component.version.as_str());
    if compatibility.updater.update_first
        && compare_semver(installed_updater, &compatibility.updater.minimum_version).is_lt()
    {
        plan.retain(|module| module == "updater");
        if plan.is_empty() {
            return Err(
                "updater: compatible set не содержит доступного обновления updater".to_owned(),
            );
        }
    }
    Ok(plan)
}

struct ResolvedUpdates {
    updates: Vec<UpdateCandidate>,
    pinned_plan: Option<evohime_update_agent::PinnedPlanStatus>,
}

fn remote_updates(
    data_dir: &Path,
    install_dir: &Path,
    require_pin: bool,
) -> Result<ResolvedUpdates, String> {
    let config = read_update_config(&data_dir.join("update.json"))?;
    let repository = config
        .get("repositoryUrl")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("https://github.com/rkfsociety/EvoHime.git")
        .trim_end_matches(".git");
    let Some(repository) = repository.strip_prefix("https://github.com/") else {
        return Err("updater: разрешён только GitHub HTTPS repository".into());
    };
    let repository = repository.trim_end_matches('/');
    let client = updater_http_client(resolve_github_token(&config))?;
    let installed_manifest = read_installed_module_manifest(install_dir)?;
    let mut installed_manifest = installed_manifest;
    if let Some(runtime) = read_runtime_version(data_dir)? {
        installed_manifest.components.push(runtime);
    }
    let (compatibility, verified): (CompatibleManifest, Option<VerifiedCompatibility>) =
        if require_pin {
            let (manifest, evidence) =
                pinned::read_verified_compatible_manifest(&client, repository)?;
            (manifest, Some(evidence))
        } else {
            (
                read_compatible_manifest(&client, repository, data_dir)?,
                None,
            )
        };
    if require_pin {
        let running = RUNNING_UPDATER_VERSION.trim();
        pinned::validate_recorded_updater(&installed_manifest, running)?;
        check_running_updater_floor(&compatibility, running)?;
    } else {
        enforce_running_updater_floor(
            &mut installed_manifest,
            &compatibility,
            RUNNING_UPDATER_VERSION.trim(),
        )?;
    }
    let installed = installed_manifest
        .components
        .iter()
        .map(|item| (item.id.as_str(), item.version.as_str()))
        .collect::<std::collections::HashMap<_, _>>();
    let installed_updater = installed.get("updater").copied().unwrap_or("0.0.0");
    let compatible_updater = compatibility
        .components
        .iter()
        .find(|component| component.id == "updater")
        .ok_or_else(|| "updater: compatible manifest has no updater component".to_owned())?;
    if compare_semver(installed_updater, &compatibility.updater.minimum_version).is_lt()
        && compare_semver(installed_updater, &compatible_updater.version).is_ge()
    {
        let suffix = if compatibility.updater.update_first {
            " (updater должен обновляться первым)"
        } else {
            ""
        };
        return Err(format!(
            "updater: совместимый комплект требует обновления updater{suffix}"
        ));
    }
    if require_pin
        && installed_manifest.components.iter().any(|installed| {
            compatibility
                .components
                .iter()
                .find(|component| component.id == installed.id)
                .is_none_or(|component| {
                    compare_semver(&installed.version, &component.version).is_gt()
                })
        })
    {
        return Err("updater: установленный набор не соответствует pinned compatible manifest (неизвестный или более новый компонент)".into());
    }
    let plan = compatible_update_modules(&installed_manifest, &compatibility)?;
    if plan.is_empty() {
        return Ok(ResolvedUpdates {
            updates: Vec::new(),
            pinned_plan: None,
        });
    }
    if require_pin
        && plan
            .iter()
            .any(|id| matches!(id.as_str(), "updater" | "listener-runtime"))
    {
        return Err(
            "updater: pinned plan требует отдельного подтверждения самообновления или runtime"
                .into(),
        );
    }
    let selected_count = plan.len();
    // A current installation needs only the exact compatibility release and
    // its manifest. For a small update, resolve exact tags directly; a large
    // update uses the release list to avoid one request per component.
    let releases: Vec<Release> = if plan.len() > 4 {
        get_json(
            &client,
            &format!("https://api.github.com/repos/{repository}/releases?per_page=100"),
            "список GitHub Release",
        )?
    } else {
        Vec::new()
    };
    let mut manifests = std::collections::HashMap::new();
    for component in compatibility.components {
        if !plan.contains(&component.id) {
            continue;
        }
        let fallback_release;
        let release = match releases
            .iter()
            .find(|release| release.tag_name == component.release_tag)
        {
            Some(release) => release,
            None => {
                fallback_release = get_json::<Release>(
                    &client,
                    &format!(
                        "https://api.github.com/repos/{repository}/releases/tags/{}",
                        component.release_tag
                    ),
                    &format!("release для {}", component.id),
                )
                .map_err(|_| format!("updater: release отсутствует для {}", component.id))?;
                &fallback_release
            }
        };
        if release.tag_name != component.release_tag {
            return Err(format!(
                "updater: неверный release tag для {}",
                component.id
            ));
        }
        if require_pin
            && (release
                .assets
                .iter()
                .filter(|asset| asset.name == component.manifest_asset)
                .count()
                != 1
                || component.artifact.as_ref().is_some_and(|name| {
                    release
                        .assets
                        .iter()
                        .filter(|asset| asset.name.as_str() == name.as_str())
                        .count()
                        != 1
                }))
        {
            return Err("updater: неоднозначная идентичность artifact в pinned release".into());
        }
        let manifest_asset = release
            .assets
            .iter()
            .find(|asset| asset.name == component.manifest_asset)
            .ok_or_else(|| format!("updater: manifest отсутствует для {}", component.id))?;
        let (artifact, download_url) = if component.id == "listener-runtime" {
            (
                component.manifest_asset.clone(),
                manifest_asset.browser_download_url.clone(),
            )
        } else {
            let artifact = component
                .artifact
                .clone()
                .ok_or_else(|| format!("updater: artifact отсутствует для {}", component.id))?;
            let download_url = release
                .assets
                .iter()
                .find(|asset| asset.name == artifact)
                .map(|asset| asset.browser_download_url.clone())
                .ok_or_else(|| format!("updater: artifact отсутствует для {}", component.id))?;
            (artifact, download_url)
        };
        if !is_github_release_asset_url(&download_url)
            || (require_pin
                && !pinned::is_pinned_release_asset_url(
                    &download_url,
                    repository,
                    &component.release_tag,
                    &artifact,
                ))
        {
            return Err(format!(
                "updater: URL release asset недопустим для {}",
                component.id
            ));
        }
        manifests.insert(component.id.clone(), (component, artifact, download_url));
    }
    let updates: Vec<UpdateCandidate> = plan
        .into_iter()
        .filter_map(|module| {
            let (manifest, artifact, download_url) = manifests.remove(&module)?;
            let current = installed.get(module.as_str()).copied().unwrap_or("0.0.0");
            if compare_semver(current, &manifest.version).is_ge() {
                return None;
            }
            Some(UpdateCandidate {
                module,
                installed: current.to_owned(),
                available: manifest.version,
                summary: if manifest.summary.is_empty() {
                    format!("Совместимый комплект: {}.", manifest.protocol)
                } else {
                    manifest.summary
                },
                changes: if manifest.changes.is_empty() {
                    vec!["Обновлена версия в проверенном совместимом комплекте.".to_owned()]
                } else {
                    manifest.changes
                },
                dependencies: manifest.dependencies,
                restart: manifest.restart,
                artifact,
                size: manifest.size,
                sha256: manifest.sha256,
                download_url,
            })
        })
        .collect();
    let updates = updater_first_if_required(
        updates,
        installed_updater,
        &compatibility.updater.minimum_version,
        compatibility.updater.update_first,
    )?;
    let pinned_plan = if let Some(verified) = verified.as_ref() {
        if updates.len() != selected_count {
            return Err("updater: выбранный pinned набор компонентов изменился или неполон".into());
        }
        pinned::build_pinned_plan(verified, &installed_manifest, &updates)?
    } else {
        None
    };
    Ok(ResolvedUpdates {
        updates,
        pinned_plan,
    })
}

/// The installer writes this local JSON file. Accept a UTF-8 BOM so clients
/// installed by older packages remain updateable; JSON itself does not permit
/// that marker before its first token.
fn read_update_config(path: &Path) -> Result<serde_json::Value, String> {
    let text = read_bounded_text(path)?;
    serde_json::from_str(text.strip_prefix('\u{feff}').unwrap_or(&text))
        .map_err(|error| format!("updater: update.json содержит некорректный JSON: {error}"))
}

struct UpdaterHttpClient {
    client: reqwest::blocking::Client,
    github_token: Option<String>,
}

impl UpdaterHttpClient {
    fn get(&self, url: &str) -> reqwest::blocking::RequestBuilder {
        let request = self.client.get(url);
        if is_github_api_url(url) {
            if let Some(token) = self.github_token.as_deref() {
                return request.bearer_auth(token);
            }
        }
        request
    }
}

fn updater_http_client(github_token: Option<String>) -> Result<UpdaterHttpClient, String> {
    let client = reqwest::blocking::Client::builder()
        .user_agent("EvoHime-Updater")
        .connect_timeout(std::time::Duration::from_secs(10))
        .timeout(std::time::Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if is_trusted_github_url(attempt.url()) && attempt.previous().len() < 5 {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
        .build()
        .map_err(|error| format!("updater: не удалось создать HTTP-клиент: {error}"))?;
    Ok(UpdaterHttpClient {
        client,
        github_token,
    })
}

fn is_github_api_url(value: &str) -> bool {
    value
        .parse::<reqwest::Url>()
        .map(|url| url.scheme() == "https" && url.host_str() == Some("api.github.com"))
        .unwrap_or(false)
}

fn is_trusted_github_url(url: &reqwest::Url) -> bool {
    let trusted_host = url.host_str().is_some_and(|host| {
        host == "api.github.com" || host == "github.com" || host.ends_with(".githubusercontent.com")
    });
    let query_is_allowed = url.query().is_none()
        || url
            .host_str()
            .is_some_and(|host| host.ends_with(".githubusercontent.com"));
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && url.fragment().is_none()
        && query_is_allowed
        && trusted_host
}

fn is_github_release_asset_url(value: &str) -> bool {
    let Ok(url) = value.parse::<reqwest::Url>() else {
        return false;
    };
    let Some(segments) = url.path_segments() else {
        return false;
    };
    let segments = segments.collect::<Vec<_>>();
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
        && url.host_str() == Some("github.com")
        && segments.len() >= 4
        && segments
            .windows(2)
            .any(|pair| pair == ["releases", "download"])
}

fn resolve_github_token(config: &serde_json::Value) -> Option<String> {
    resolve_github_token_with(
        config,
        |name| env::var(name).ok(),
        read_gh_cli_token,
        read_git_credential_token,
    )
}

fn resolve_github_token_with<Environment, GhToken, GitToken>(
    config: &serde_json::Value,
    environment: Environment,
    gh_token: GhToken,
    git_token: GitToken,
) -> Option<String>
where
    Environment: Fn(&str) -> Option<String>,
    GhToken: Fn() -> Option<String>,
    GitToken: Fn() -> Option<String>,
{
    normalize_github_token(environment("EVOHIME_UPDATE_GITHUB_TOKEN").as_deref())
        .or_else(|| {
            normalize_github_token(config.get("githubToken").and_then(|value| value.as_str()))
        })
        .or_else(|| normalize_github_token(environment("GH_TOKEN").as_deref()))
        .or_else(|| normalize_github_token(environment("GITHUB_TOKEN").as_deref()))
        .or_else(gh_token)
        .or_else(git_token)
}

fn normalize_github_token(value: Option<&str>) -> Option<String> {
    let candidate = value?.trim();
    if !(20..=255).contains(&candidate.len())
        || !candidate
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
    {
        return None;
    }
    Some(candidate.to_owned())
}

fn read_gh_cli_token() -> Option<String> {
    let mut command = Command::new("gh");
    command
        .args(["auth", "token"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let stdout = run_hidden_command_with_timeout(&mut command, None, Duration::from_secs(10))?;
    stdout
        .lines()
        .find_map(|line| normalize_github_token(Some(line)))
}

fn read_git_credential_token() -> Option<String> {
    let mut command = Command::new("git");
    command
        .args(["credential", "fill"])
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let stdout = run_hidden_command_with_timeout(
        &mut command,
        Some(b"protocol=https\nhost=github.com\n\n"),
        Duration::from_secs(10),
    )?;
    parse_git_credential_password(&stdout)
}

fn parse_git_credential_password(output: &str) -> Option<String> {
    output.lines().find_map(|line| {
        let password = line.strip_prefix("password=")?;
        normalize_github_token(Some(password))
    })
}

fn run_hidden_command_with_timeout(
    command: &mut Command,
    stdin_bytes: Option<&[u8]>,
    timeout: Duration,
) -> Option<String> {
    configure_hidden_process(command);
    let mut child = command.spawn().ok()?;
    if let Some(bytes) = stdin_bytes {
        if let Some(mut stdin) = child.stdin.take() {
            if stdin.write_all(bytes).is_err() {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(50)),
            Ok(None) | Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let output = child.wait_with_output().ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn configure_hidden_process(command: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;

        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    let _ = command;
}

fn get_json<T: DeserializeOwned>(
    client: &UpdaterHttpClient,
    url: &str,
    purpose: &str,
) -> Result<T, String> {
    let mut last_error = String::new();
    for attempt in 1..=JSON_REQUEST_ATTEMPTS {
        match get_json_once(client, url, purpose) {
            Ok(value) => return Ok(value),
            Err(error) => last_error = error,
        }
        if attempt < JSON_REQUEST_ATTEMPTS && is_retryable_request_error(&last_error) {
            let delay = 250u64.saturating_mul(2u64.saturating_pow(attempt - 1));
            std::thread::sleep(std::time::Duration::from_millis(delay.min(2_000)));
        } else {
            break;
        }
    }
    Err(last_error)
}

fn is_retryable_request_error(error: &str) -> bool {
    let lower = error.to_ascii_lowercase();
    [
        "http 408",
        "http 425",
        "http 429",
        "http 500",
        "http 501",
        "http 502",
        "http 503",
        "http 504",
        "http 505",
        "сетевой запрос не удался",
        "не удалось прочитать ответ",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
}

fn get_json_once<T: DeserializeOwned>(
    client: &UpdaterHttpClient,
    url: &str,
    purpose: &str,
) -> Result<T, String> {
    let response = client
        .get(url)
        .send()
        .map_err(|error| format!("updater: {purpose}: сетевой запрос не удался: {error}"))?;
    let status = response.status();
    let mut body = Vec::with_capacity(MAX_JSON_RESPONSE_BYTES.min(16 * 1024));
    response
        .take((MAX_JSON_RESPONSE_BYTES + 1) as u64)
        .read_to_end(&mut body)
        .map_err(|error| format!("updater: {purpose}: не удалось прочитать ответ: {error}"))?;
    if body.len() > MAX_JSON_RESPONSE_BYTES {
        return Err(format!(
            "updater: {purpose}: ответ превышает лимит {} байт",
            MAX_JSON_RESPONSE_BYTES
        ));
    }
    let body = String::from_utf8(body)
        .map_err(|error| format!("updater: {purpose}: ответ не является UTF-8: {error}"))?;
    if !status.is_success() {
        return Err(format!("updater: {purpose}: GitHub вернул HTTP {status}"));
    }
    parse_json_body(&body, purpose)
}

fn parse_json_body<T: DeserializeOwned>(body: &str, purpose: &str) -> Result<T, String> {
    let body = body.trim_start_matches('\u{feff}').trim();
    if body.is_empty() {
        return Err(format!(
            "updater: {purpose}: GitHub вернул пустой ответ вместо JSON"
        ));
    }
    serde_json::from_str(body)
        .map_err(|error| format!("updater: {purpose}: GitHub вернул некорректный JSON: {error}"))
}

/// A bootstrap may ship the worker before its full updater.zip/inventory exists.
/// Reinstalling the *same* release materializes that package transactionally.
/// A stale compatible set, however, must never authorize an older worker.
fn check_running_updater_floor(
    compatibility: &CompatibleManifest,
    running: &str,
) -> Result<(), String> {
    if !is_valid_semver(running) {
        return Err("updater: invalid embedded release version".to_owned());
    }
    let published = compatibility
        .components
        .iter()
        .find(|component| component.id == "updater")
        .ok_or_else(|| "updater: compatible manifest has no updater component".to_owned())?;
    if compare_semver(&published.version, running).is_lt() {
        return Err(format!(
            "updater: совместимый комплект содержит устаревший updater {}; установлен {running}. Повторите проверку после обновления совместимого комплекта.",
            published.version
        ));
    }
    Ok(())
}

fn enforce_running_updater_floor(
    installed: &mut InstalledManifest,
    compatibility: &CompatibleManifest,
    running: &str,
) -> Result<(), String> {
    check_running_updater_floor(compatibility, running)?;
    // A previous transaction may have written a version greater than that of
    // the currently executing worker before rollback. Do not trust that claim.
    for component in &mut installed.components {
        if component.id == "updater" && compare_semver(&component.version, running).is_gt() {
            component.version = running.to_owned();
        }
    }
    Ok(())
}

fn read_installed_module_manifest(install_dir: &Path) -> Result<InstalledManifest, String> {
    let path = install_dir.join("evohime.components.json");
    if !path.is_file() {
        return Ok(InstalledManifest {
            components: Vec::new(),
        });
    }
    parse_json_text::<InstalledManifest>(&read_bounded_text(&path)?)
        .map_err(|error| format!("updater: component manifest повреждён: {error}"))
}

#[derive(Debug, Deserialize, Serialize)]
struct RuntimeReleaseManifest {
    schema: u32,
    module: String,
    version: String,
    abi: serde_json::Value,
    files: Vec<RuntimeReleaseEntry>,
    models: Vec<RuntimeReleaseEntry>,
}

#[derive(Debug, Deserialize, Serialize)]
struct RuntimeReleaseEntry {
    name: String,
    size: u64,
    sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rung: Option<String>,
}

fn read_runtime_version(data_dir: &Path) -> Result<Option<ModuleRecord>, String> {
    let path = data_dir
        .join("tools")
        .join("listener")
        .join("listener-runtime.json");
    if !path.is_file() {
        return Ok(None);
    }
    // Runtime metadata is a recoverable cache, unlike the installed component
    // inventory. Do not trust or delete malformed local metadata. An absent
    // version schedules installation from the validated published release.
    let manifest = match read_bounded_text(&path)
        .and_then(|text| parse_json_text::<RuntimeReleaseManifest>(&text))
        .and_then(|manifest| {
            validate_runtime_manifest(&manifest)?;
            Ok(manifest)
        }) {
        Ok(manifest) => manifest,
        Err(_) => {
            eprintln!("updater: локальный manifest listener-runtime требует восстановления");
            return Ok(None);
        }
    };
    Ok(Some(ModuleRecord {
        id: "listener-runtime".to_owned(),
        version: manifest.version,
        dependencies: Vec::new(),
    }))
}

fn validate_runtime_manifest(manifest: &RuntimeReleaseManifest) -> Result<(), String> {
    if manifest.schema != 1
        || manifest.module != "listener-runtime"
        || !is_valid_semver(&manifest.version)
        || manifest.files.is_empty()
        || manifest.models.is_empty()
        || manifest
            .abi
            .get("name")
            .and_then(serde_json::Value::as_str)
            .is_none_or(str::is_empty)
        || manifest
            .abi
            .get("context_params_size")
            .and_then(serde_json::Value::as_u64)
            .is_none_or(|size| size == 0)
        || manifest
            .abi
            .get("full_params_size")
            .and_then(serde_json::Value::as_u64)
            .is_none_or(|size| size == 0)
    {
        return Err("updater: некорректный manifest listener-runtime".to_owned());
    }
    if !manifest
        .files
        .iter()
        .any(|entry| entry.role.as_deref() == Some("whisper_dll"))
        || manifest.files.iter().any(|entry| {
            !matches!(
                entry.role.as_deref(),
                Some("whisper_dll" | "support_dll" | "onnxruntime_dll" | "silero_vad")
            ) || entry.rung.is_some()
        })
        || manifest.models.iter().any(|entry| {
            !matches!(entry.rung.as_deref(), Some("small" | "base" | "tiny"))
                || entry.role.is_some()
        })
    {
        return Err(
            "updater: manifest listener-runtime не содержит роли файлов или ступени моделей"
                .to_owned(),
        );
    }
    let mut total = 0u64;
    let mut names = std::collections::HashSet::new();
    for entry in manifest.files.iter().chain(manifest.models.iter()) {
        if entry.name.is_empty()
            || entry.name.len() > 260
            || !names.insert(entry.name.as_str())
            || entry.name == "."
            || entry.name.ends_with('/')
            || entry.name.contains('\\')
            || entry.name.contains(':')
            || entry.name.contains("..")
            || Path::new(&entry.name).is_absolute()
            || entry.size == 0
            || entry.sha256.len() != 64
            || !entry.sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return Err(format!(
                "updater: небезопасная или повторная запись runtime {}",
                entry.name
            ));
        }
        total = total
            .checked_add(entry.size)
            .ok_or_else(|| "updater: размер listener-runtime переполнен".to_owned())?;
    }
    if total > 4 * 1024 * 1024 * 1024 {
        return Err("updater: listener-runtime слишком велик".to_owned());
    }
    Ok(())
}

const STAGED_CACHE_SCHEMA: u32 = 1;
const STAGED_CACHE_FILE: &str = "staged.json";

struct UpdaterLock {
    _file: fs::File,
    #[cfg(not(windows))]
    path: PathBuf,
}

impl UpdaterLock {
    fn try_acquire(data_dir: &Path) -> Result<Option<Self>, String> {
        let state = data_dir.join("update-state");
        fs::create_dir_all(&state).map_err(|error| error.to_string())?;
        let lock_path = state.join("updater.lock");
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            match fs::OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .share_mode(0)
                .open(&lock_path)
            {
                Ok(file) => Ok(Some(Self { _file: file })),
                Err(error)
                    if error.kind() == std::io::ErrorKind::PermissionDenied
                        || error.raw_os_error() == Some(32) =>
                {
                    Ok(None)
                }
                Err(error) => Err(error.to_string()),
            }
        }
        #[cfg(not(windows))]
        {
            match fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&lock_path)
            {
                Ok(file) => Ok(Some(Self {
                    _file: file,
                    path: lock_path,
                })),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(None),
                Err(error) => Err(error.to_string()),
            }
        }
    }

    fn acquire_with_wait(data_dir: &Path, timeout: Duration) -> Result<Option<Self>, String> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(lock) = Self::try_acquire(data_dir)? {
                return Ok(Some(lock));
            }
            if Instant::now() >= deadline {
                return Ok(None);
            }
            thread::sleep(Duration::from_millis(200));
        }
    }
}

#[cfg(not(windows))]
impl Drop for UpdaterLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct StagedCacheManifest {
    schema: u32,
    modules: Vec<StagedCacheEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct StagedCacheEntry {
    module: String,
    version: String,
    sha256: String,
    size: u64,
    artifact: String,
}

fn read_staged_cache_manifest(staging: &Path) -> StagedCacheManifest {
    let path = staging.join(STAGED_CACHE_FILE);
    read_bounded_text(&path)
        .ok()
        .and_then(|text| serde_json::from_str::<StagedCacheManifest>(&text).ok())
        .filter(|manifest| manifest.schema == STAGED_CACHE_SCHEMA)
        .unwrap_or(StagedCacheManifest {
            schema: STAGED_CACHE_SCHEMA,
            modules: Vec::new(),
        })
}

fn write_staged_cache_manifest(
    staging: &Path,
    manifest: &StagedCacheManifest,
) -> Result<(), String> {
    let path = staging.join(STAGED_CACHE_FILE);
    let temp = staging.join(format!("{STAGED_CACHE_FILE}.tmp"));
    let bytes = serde_json::to_vec_pretty(manifest).map_err(|error| error.to_string())?;
    fs::write(&temp, bytes).map_err(|error| error.to_string())?;
    if path.exists() {
        let _ = fs::remove_file(&path);
    }
    fs::rename(&temp, &path).map_err(|error| error.to_string())
}

fn verify_file_matches_candidate(path: &Path, update: &UpdateCandidate) -> bool {
    if !path.is_file() {
        return false;
    }
    match stream_file_hash(path) {
        Ok((size, sha256)) => size == update.size && sha256.eq_ignore_ascii_case(&update.sha256),
        Err(_) => false,
    }
}

fn is_module_staged_and_valid(
    staging: &Path,
    cached: Option<&StagedCacheEntry>,
    update: &UpdateCandidate,
) -> bool {
    if update.module == "listener-runtime" {
        return true;
    }
    let Some(entry) = cached else {
        return false;
    };
    if entry.module != update.module
        || entry.version != update.available
        || entry.size != update.size
        || !entry.sha256.eq_ignore_ascii_case(&update.sha256)
    {
        return false;
    }
    match update.module.as_str() {
        "shell-host" => {
            verify_file_matches_candidate(&staging.join("shell-host.zip"), update)
                && staging.join("shell-host").join("EvoHime.exe").is_file()
                && staging
                    .join("shell-host")
                    .join("resources")
                    .join("app.asar")
                    .is_file()
        }
        "ui-bundle" => {
            verify_file_matches_candidate(&staging.join("ui-bundle.zip"), update)
                && staging.join("ui-bundle").join("index.html").is_file()
        }
        "core-assets" => {
            verify_file_matches_candidate(&staging.join("core-assets.zip"), update)
                && staging.join("core-assets").join("manifest.json").is_file()
        }
        "updater" => {
            verify_file_matches_candidate(&staging.join("updater.zip"), update)
                && staging.join("updater").is_dir()
                && validate_pe_image(&staging.join("evohime-updater.exe.next")).is_ok()
        }
        _ => {
            !update.artifact.is_empty()
                && !update.artifact.contains('/')
                && !update.artifact.contains('\\')
                && verify_file_matches_candidate(&staging.join(&update.artifact), update)
        }
    }
}

fn all_updates_already_staged(staging: &Path, updates: &[UpdateCandidate]) -> bool {
    if updates.is_empty() {
        return false;
    }
    let cache = read_staged_cache_manifest(staging);
    updates.iter().all(|update| {
        let entry = cache
            .modules
            .iter()
            .find(|item| item.module == update.module);
        is_module_staged_and_valid(staging, entry, update)
    })
}

fn replace_staged_path(source: &Path, destination: &Path) -> Result<(), String> {
    if destination.exists() {
        if destination.is_dir() {
            fs::remove_dir_all(destination).map_err(|error| error.to_string())?;
        } else {
            fs::remove_file(destination).map_err(|error| error.to_string())?;
        }
    }
    fs::rename(source, destination).map_err(|error| error.to_string())
}

fn prune_stale_staged_entries(staging: &Path, updates: &[UpdateCandidate]) {
    let keep_files: std::collections::HashSet<&str> = updates
        .iter()
        .filter(|update| update.module != "listener-runtime")
        .map(|update| match update.module.as_str() {
            "shell-host" => "shell-host.zip",
            "ui-bundle" => "ui-bundle.zip",
            "core-assets" => "core-assets.zip",
            "updater" => "updater.zip",
            _ => update.artifact.as_str(),
        })
        .collect();
    let keep_shell = updates.iter().any(|u| u.module == "shell-host");
    let keep_ui = updates.iter().any(|u| u.module == "ui-bundle");
    let keep_core_assets = updates.iter().any(|u| u.module == "core-assets");
    let keep_updater = updates.iter().any(|u| u.module == "updater");
    if let Ok(entries) = fs::read_dir(staging) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name_str) = name.to_str() else {
                continue;
            };
            if name_str == STAGED_CACHE_FILE
                || name_str.starts_with(".tmp-")
                || keep_files.contains(name_str)
                || (name_str == "shell-host" && keep_shell)
                || (name_str == "ui-bundle" && keep_ui)
                || (name_str == "core-assets" && keep_core_assets)
                || ((name_str == "updater" || name_str == "evohime-updater.exe.next")
                    && keep_updater)
            {
                continue;
            }
            let path = entry.path();
            if path.is_dir() {
                let _ = fs::remove_dir_all(path);
            } else {
                let _ = fs::remove_file(path);
            }
        }
    }
}

fn stage_updates_into_cache(
    data_dir: &Path,
    updates: &[UpdateCandidate],
    progress: ProgressCallback<'_>,
) -> Result<(), String> {
    let mut client = None;
    stage_updates_into_cache_with(
        data_dir,
        updates,
        progress,
        &mut |update, destination, on_progress| {
            let http = match client.as_ref() {
                Some(existing) => existing,
                None => {
                    let created = updater_http_client(resolve_github_token(&read_update_config(
                        &data_dir.join("update.json"),
                    )?))?;
                    client.insert(created)
                }
            };
            download_verified_file(http, update, destination, on_progress)
        },
    )
}

// Rebuild archive extraction from the authenticated source bytes even if an
// old cache still has the expected archive and a sentinel file. Do not treat
// a stale extracted directory as proof. Exact binary artifacts retain the
// existing size/SHA-256 check; no caller-provided paths or network URLs.
fn stage_pinned_updates_into_cache(
    data_dir: &Path,
    updates: &[UpdateCandidate],
    progress: ProgressCallback<'_>,
) -> Result<(), String> {
    let staging = data_dir.join("update-staging");
    let _ = bootstrap_path_metadata(&staging, true)?;
    let _ = bootstrap_path_metadata(&staging.join(STAGED_CACHE_FILE), false)?;
    let work = staging.join(format!(".tmp-{}", std::process::id()));
    if bootstrap_path_metadata(&work, true)?.is_some() {
        return Err("updater: временная папка pinned staging уже существует".into());
    }
    for update in updates {
        let (file, tree) = match update.module.as_str() {
            "shell-host" => ("shell-host.zip", Some("shell-host")),
            "ui-bundle" => ("ui-bundle.zip", Some("ui-bundle")),
            "core-assets" => ("core-assets.zip", Some("core-assets")),
            "updater" | "listener-runtime" => {
                return Err("updater: неподдерживаемый модуль pinned staging".into())
            }
            _ => (update.artifact.as_str(), None),
        };
        let _ = bootstrap_path_metadata(&staging.join(file), false)?;
        if let Some(tree) = tree {
            let _ = bootstrap_path_metadata(&staging.join(tree), true)?;
        }
    }
    let mut client = None;
    stage_updates_into_cache_with_options(
        data_dir,
        updates,
        progress,
        &mut |update, destination, on_progress| {
            // Reuse only independently matching archive bytes copied into the
            // isolated work directory and rechecked before extraction.
            let name = match update.module.as_str() {
                "shell-host" => "shell-host.zip",
                "ui-bundle" => "ui-bundle.zip",
                "core-assets" => "core-assets.zip",
                _ => update.artifact.as_str(),
            };
            let cached = staging.join(name);
            if bootstrap_path_metadata(&cached, false)?.is_some()
                && verify_file_matches_candidate(&cached, update)
                && fs::copy(&cached, destination).is_ok()
                && verify_file_matches_candidate(destination, update)
            {
                return Ok(());
            }
            let _ = fs::remove_file(destination);
            let http = match client.as_ref() {
                Some(existing) => existing,
                None => client.insert(updater_http_client(resolve_github_token(
                    &read_update_config(&data_dir.join("update.json"))?,
                ))?),
            };
            download_verified_file(http, update, destination, on_progress)
        },
        true,
    )?;
    if !all_updates_already_staged(&staging, updates) {
        return Err("updater: результат pinned staging не совпал с точным набором".into());
    }
    Ok(())
}

fn stage_updates_into_cache_with(
    data_dir: &Path,
    updates: &[UpdateCandidate],
    progress: ProgressCallback<'_>,
    download: DownloadCandidateFn<'_>,
) -> Result<(), String> {
    stage_updates_into_cache_with_options(data_dir, updates, progress, download, false)
}

fn stage_updates_into_cache_with_options(
    data_dir: &Path,
    updates: &[UpdateCandidate],
    progress: ProgressCallback<'_>,
    download: DownloadCandidateFn<'_>,
    rebuild_archives: bool,
) -> Result<(), String> {
    let staging = data_dir.join("update-staging");
    fs::create_dir_all(&staging).map_err(|error| error.to_string())?;
    let cache = read_staged_cache_manifest(&staging);
    let mut missing = Vec::new();
    for update in updates {
        let entry = cache
            .modules
            .iter()
            .find(|item| item.module == update.module);
        if (rebuild_archives
            && matches!(
                update.module.as_str(),
                "shell-host" | "ui-bundle" | "core-assets"
            ))
            || !is_module_staged_and_valid(&staging, entry, update)
        {
            missing.push(update);
        }
    }
    if missing.is_empty() {
        prune_stale_staged_entries(&staging, updates);
        let new_entries = updates
            .iter()
            .filter(|update| update.module != "listener-runtime")
            .map(|update| StagedCacheEntry {
                module: update.module.clone(),
                version: update.available.clone(),
                sha256: update.sha256.clone(),
                size: update.size,
                artifact: update.artifact.clone(),
            })
            .collect();
        write_staged_cache_manifest(
            &staging,
            &StagedCacheManifest {
                schema: STAGED_CACHE_SCHEMA,
                modules: new_entries,
            },
        )?;
        return Ok(());
    }

    let work = staging.join(format!(".tmp-{}", std::process::id()));
    if work.exists() {
        fs::remove_dir_all(&work).map_err(|error| error.to_string())?;
    }
    fs::create_dir_all(&work).map_err(|error| error.to_string())?;
    let stage_result = (|| -> Result<(), String> {
        for update in &missing {
            if update.module == "listener-runtime" {
                continue;
            }
            let destination = match update.module.as_str() {
                "shell-host" => work.join("shell-host.zip"),
                "ui-bundle" => work.join("ui-bundle.zip"),
                "core-assets" => work.join("core-assets.zip"),
                "updater" => work.join("updater.zip"),
                _ => {
                    if update.artifact.contains('/')
                        || update.artifact.contains('\\')
                        || update.artifact.is_empty()
                    {
                        return Err(format!(
                            "updater: небезопасный artifact для {}",
                            update.module
                        ));
                    }
                    work.join(&update.artifact)
                }
            };
            let download_message = format!("Скачивание {}", update.module);
            progress(&download_message, 0, Some((&update.module, 0, update.size)));
            let on_progress = |downloaded: u64| {
                progress(
                    &download_message,
                    progress_percent(downloaded, update.size),
                    Some((&update.module, downloaded, update.size)),
                );
            };
            // Rollback can consume only the extracted .next worker while retaining
            // the verified ZIP. Restore extraction locally rather than fetching it
            // again. Check the copied bytes too, not just the original cache path.
            let cached = staging.join("updater.zip");
            let restored = update.module == "updater"
                && verify_file_matches_candidate(&cached, update)
                && fs::copy(&cached, &destination).is_ok()
                && verify_file_matches_candidate(&destination, update);
            if restored {
                progress("Восстанавливаю подготовленный модуль обновления", 100, None);
            } else {
                let _ = fs::remove_file(&destination);
                download(update, &destination, &on_progress)?;
            }
            match update.module.as_str() {
                "shell-host" => {
                    extract_shell_host(&destination, &work.join("shell-host"))?;
                }
                "ui-bundle" => {
                    extract_ui_bundle(&destination, &work.join("ui-bundle"))?;
                }
                "core-assets" => {
                    extract_core_assets(&destination, &work.join("core-assets"))?;
                }
                "updater" => {
                    extract_updater_package(&destination, &work.join("updater-package"))?;
                    fs::copy(
                        work.join("updater-package").join("evohime-updater.exe"),
                        work.join("evohime-updater.exe.next"),
                    )
                    .map_err(|error| error.to_string())?;
                    validate_pe_image(&work.join("evohime-updater.exe.next")).map_err(|error| {
                        format!("updater: staged worker PE validation failed: {error}")
                    })?;
                    fs::rename(
                        work.join("updater-package").join("updater"),
                        work.join("updater"),
                    )
                    .map_err(|error| error.to_string())?;
                    let _ = fs::remove_dir_all(work.join("updater-package"));
                }
                _ => {}
            }
            progress(&format!("Загрузка {} завершена", update.module), 100, None);
        }

        // Promote verified artifacts from isolated temp dir into staging.
        for update in &missing {
            match update.module.as_str() {
                "shell-host" => {
                    replace_staged_path(
                        &work.join("shell-host.zip"),
                        &staging.join("shell-host.zip"),
                    )?;
                    replace_staged_path(&work.join("shell-host"), &staging.join("shell-host"))?;
                }
                "ui-bundle" => {
                    replace_staged_path(
                        &work.join("ui-bundle.zip"),
                        &staging.join("ui-bundle.zip"),
                    )?;
                    replace_staged_path(&work.join("ui-bundle"), &staging.join("ui-bundle"))?;
                }
                "core-assets" => {
                    replace_staged_path(
                        &work.join("core-assets.zip"),
                        &staging.join("core-assets.zip"),
                    )?;
                    replace_staged_path(&work.join("core-assets"), &staging.join("core-assets"))?;
                }
                "updater" => {
                    replace_staged_path(&work.join("updater.zip"), &staging.join("updater.zip"))?;
                    replace_staged_path(
                        &work.join("evohime-updater.exe.next"),
                        &staging.join("evohime-updater.exe.next"),
                    )?;
                    replace_staged_path(&work.join("updater"), &staging.join("updater"))?;
                }
                "listener-runtime" => {}
                _ => {
                    replace_staged_path(
                        &work.join(&update.artifact),
                        &staging.join(&update.artifact),
                    )?;
                }
            }
        }
        prune_stale_staged_entries(&staging, updates);
        let new_entries = updates
            .iter()
            .filter(|update| update.module != "listener-runtime")
            .map(|update| StagedCacheEntry {
                module: update.module.clone(),
                version: update.available.clone(),
                sha256: update.sha256.clone(),
                size: update.size,
                artifact: update.artifact.clone(),
            })
            .collect();
        write_staged_cache_manifest(
            &staging,
            &StagedCacheManifest {
                schema: STAGED_CACHE_SCHEMA,
                modules: new_entries,
            },
        )?;
        Ok(())
    })();
    let _ = fs::remove_dir_all(&work);
    stage_result
}

fn apply_updates(
    install_dir: &Path,
    data_dir: &Path,
    updates: &[UpdateCandidate],
    wait_pid: Option<u32>,
    relaunch: Option<&Path>,
    health_file: Option<&Path>,
    progress: ProgressCallback<'_>,
) -> Result<(), String> {
    let staging = data_dir.join("update-staging");
    let result = apply_updates_inner(
        install_dir,
        data_dir,
        updates,
        wait_pid,
        relaunch,
        health_file,
        progress,
    );
    cleanup_failed_staging(&staging, result)
}

fn apply_updates_inner(
    install_dir: &Path,
    data_dir: &Path,
    updates: &[UpdateCandidate],
    wait_pid: Option<u32>,
    relaunch: Option<&Path>,
    health_file: Option<&Path>,
    progress: ProgressCallback<'_>,
) -> Result<(), String> {
    let staging = data_dir.join("update-staging");
    let state = data_dir.join("update-state");
    stage_updates_into_cache(data_dir, updates, progress)?;
    let mut selected = Vec::new();
    let mut applied = Vec::new();
    let updater_update = updates.iter().find(|update| update.module == "updater");
    let runtime_update = updates
        .iter()
        .find(|update| update.module == "listener-runtime");
    for update in updates {
        if update.module != "updater"
            && update.module != "ui-bundle"
            && update.module != "core-assets"
            && update.module != "shell-host"
            && update.module != "listener-runtime"
        {
            selected.push(update.artifact.clone());
            applied.push(update);
        }
    }
    let shell_host_update = updates.iter().find(|update| update.module == "shell-host");
    if let Some(update) = shell_host_update {
        selected.push("shell-host.zip".to_owned());
        applied.push(update);
    }
    let ui_update = updates.iter().find(|update| update.module == "ui-bundle");
    let core_assets_update = updates.iter().find(|update| update.module == "core-assets");
    let client = if runtime_update.is_some() {
        Some(updater_http_client(resolve_github_token(
            &read_update_config(&data_dir.join("update.json"))?,
        ))?)
    } else {
        None
    };
    if selected.is_empty() && ui_update.is_none() {
        if let Some(update) = core_assets_update {
            let assets_dest = install_dir.join("assets").join("core-assets");
            let staged_assets = staging.join("core-assets");
            fs::create_dir_all(install_dir.join("assets")).map_err(|e| e.to_string())?;
            replace_staged_path(&staged_assets, &assets_dest)?;
            let component_updates = vec![update];
            merge_installed_manifest_to(
                install_dir,
                &component_updates,
                &install_dir.join("evohime.components.json"),
            )?;
        }
        if let (Some(update), Some(client)) = (runtime_update, client.as_ref()) {
            apply_listener_runtime(client, update, data_dir, progress)?;
        }
        if let Some(update) = updater_update {
            let manifest_next = install_dir.join("evohime.components.json.next");
            let component_updates = vec![update];
            merge_installed_manifest_to(install_dir, &component_updates, &manifest_next)?;
            schedule_updater_replacement(
                install_dir,
                data_dir,
                &staging,
                &manifest_next,
                update,
                wait_pid,
            )?;
            write_status_requiring_exit(
                data_dir,
                "Загрузка завершена. Перезапускаю updater для применения…",
                updates,
            );
        }
        cleanup_completed_staging(&staging, updater_update.is_some());
        if updater_update.is_none() {
            write_status(data_dir, "ready", "Обновления модулей применены.", &[]);
        }
        return Ok(());
    }
    write_staged_manifest(
        install_dir,
        &staging.join("evohime.components.json"),
        &applied,
        ui_update,
    )?;
    let native_selected = selected
        .iter()
        .filter(|path| path.as_str() != "shell-host.zip")
        .cloned()
        .collect::<Vec<_>>();
    progress("Применение модулей", 0, None);
    let only_isolated_services = updates
        .iter()
        .all(|u| evohime_tx::UpdateTransaction::is_isolated_service_restart(&u.restart));
    // A running service executable locks its image file, so the staged
    // replacement would fail or wait forever, and the old process would keep
    // running the previous version. Stop the updated services first; the core
    // respawns them lazily with the new binaries. This happens before the
    // exit-blocking status so mixed updates (service + shell/ui) keep their
    // normal flow: services are stopped, then the shell is asked to exit.
    let service_exes = isolated_service_exe_names(updates);
    if !service_exes.is_empty() {
        if only_isolated_services {
            write_status(
                data_dir,
                "applying",
                "Перезапускаю обновляемые сервисы…",
                updates,
            );
        }
        progress(
            &format!(
                "Остановка обновляемых сервисов: {}",
                service_exes.join(", ")
            ),
            0,
            None,
        );
        let terminated = evohime_tx::terminate_service_processes(
            &service_exes.iter().map(String::as_str).collect::<Vec<_>>(),
        );
        progress(
            &format!("Сервисы остановлены для обновления ({})", terminated.len()),
            100,
            None,
        );
    }
    if !only_isolated_services {
        write_status_requiring_exit(
            data_dir,
            "Загрузка завершена. Закрываю окно на время применения…",
            updates,
        );
    }
    // The recovery/update agent owns the transaction engine directly. It must
    // not depend on the currently installed transaction executable: that file
    // may be missing, corrupt, or be the very component being repaired.
    evohime_tx::apply_component_set_staged(evohime_tx::ComponentSetApply {
        staging: &staging,
        install_dir,
        state_dir: &state,
        native_selected: &native_selected,
        ui_version: ui_update.map(|update| update.available.as_str()),
        shell_host: shell_host_update.is_some(),
        wait_pid,
        relaunch: if updater_update.is_none() {
            relaunch
        } else {
            None
        },
        health_file,
    })
    .map_err(|error| format!("updater: встроенное применение модулей не удалось: {error}"))?;
    progress("Модули применены", 100, None);
    if core_assets_update.is_some() {
        let assets_dest = install_dir.join("assets").join("core-assets");
        let staged_assets = staging.join("core-assets");
        if staged_assets.is_dir() {
            fs::create_dir_all(install_dir.join("assets")).map_err(|e| e.to_string())?;
            replace_staged_path(&staged_assets, &assets_dest)?;
        }
    }
    let mut component_updates = applied
        .into_iter()
        .chain(ui_update)
        .chain(core_assets_update)
        .collect::<Vec<_>>();
    if let Some(update) = updater_update {
        let manifest_next = install_dir.join("evohime.components.json.next");
        component_updates.push(update);
        merge_installed_manifest_to(install_dir, &component_updates, &manifest_next)?;
        apply_listener_runtime_if_needed(client.as_ref(), runtime_update, data_dir, progress)?;
        schedule_updater_replacement(
            install_dir,
            data_dir,
            &staging,
            &manifest_next,
            update,
            wait_pid,
        )?;
        write_status_requiring_exit(
            data_dir,
            "Загрузка завершена. Перезапускаю updater для применения…",
            updates,
        );
        return Ok(());
    }
    merge_installed_manifest_to(
        install_dir,
        &component_updates,
        &install_dir.join("evohime.components.json"),
    )?;
    apply_listener_runtime_if_needed(client.as_ref(), runtime_update, data_dir, progress)?;
    cleanup_completed_staging(&staging, updater_update.is_some());
    write_status(data_dir, "ready", "Обновления модулей применены.", &[]);
    Ok(())
}

/// Collects the executable names of updated isolated services: candidates with
/// a `service:<id>` restart whose artifact is a known native component path.
/// The updater refuses non-service images, so the result is safe to terminate.
fn isolated_service_exe_names(updates: &[UpdateCandidate]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for update in updates {
        if !update.restart.starts_with("service:") {
            continue;
        }
        let artifact = update.artifact.as_str();
        if artifact.ends_with(".exe")
            && evohime_tx::UpdateTransaction::SELECTABLE_COMPONENTS.contains(&artifact)
            && !names.iter().any(|name| name == artifact)
        {
            names.push(artifact.to_owned());
        }
    }
    names
}

fn merge_installed_manifest_to(
    install_dir: &Path,
    applied: &[&UpdateCandidate],
    destination: &Path,
) -> Result<(), String> {
    let path = install_dir.join("evohime.components.json");
    let existing = if path.exists() {
        read_bounded_text(&path)?
    } else {
        "{\"components\":[]}".into()
    };
    let mut root =
        serde_json::from_str::<serde_json::Value>(&existing).map_err(|error| error.to_string())?;
    normalize_legacy_component_manifest(&mut root);
    let installed = serde_json::from_value::<InstalledManifest>(root.clone())
        .map_err(|error| format!("updater: component manifest повреждён: {error}"))?;
    select_outdated(&installed, &[])
        .map_err(|error| format!("updater: component manifest повреждён: {error}"))?;
    let components = root
        .get_mut("components")
        .and_then(serde_json::Value::as_array_mut)
        .ok_or_else(|| "updater: component manifest повреждён".to_owned())?;
    for update in applied {
        let (artifact, path, size, sha256) = if update.module == "shell-host" {
            let shell = install_dir.join("EvoHime.exe");
            let (size, sha256) = stream_file_hash(&shell)?;
            (
                "EvoHime.exe".to_owned(),
                "EvoHime.exe".to_owned(),
                size,
                sha256,
            )
        } else {
            (
                update.artifact.clone(),
                update.artifact.clone(),
                update.size,
                update.sha256.clone(),
            )
        };
        let value = serde_json::json!({
            "id": update.module,
            "version": update.available,
            "artifact": artifact,
            "path": path,
            "size": size,
            "sha256": sha256,
            "dependencies": transaction_dependencies(&update.module, &update.dependencies),
            "required": true,
            "protocol": "desktop-ipc-v1",
            "restart": update.restart
        });
        if let Some(existing) = components.iter_mut().find(|item| {
            item.get("id").and_then(serde_json::Value::as_str) == Some(update.module.as_str())
        }) {
            *existing = value;
        } else {
            components.push(value);
        }
    }
    let temporary = destination.with_extension("json.tmp");
    let bytes = serde_json::to_vec_pretty(&root).map_err(|error| error.to_string())?;
    if let Err(error) = fs::write(&temporary, bytes) {
        let _ = fs::remove_file(&temporary);
        return Err(error.to_string());
    }
    if let Err(error) = fs::rename(&temporary, destination) {
        let _ = fs::remove_file(&temporary);
        return Err(error.to_string());
    }
    Ok(())
}

/// Builds the transaction marker from the complete installed inventory.
///
/// The transaction validator checks dependencies across the whole marker, not
/// only across files selected for replacement. Keeping unchanged components in
/// staging is therefore required when an update references an already
/// installed dependency (for example shell-host -> core).
fn write_staged_manifest(
    install_dir: &Path,
    destination: &Path,
    applied: &[&UpdateCandidate],
    ui_update: Option<&UpdateCandidate>,
) -> Result<(), String> {
    let path = install_dir.join("evohime.components.json");
    let existing = if path.exists() {
        read_bounded_text(&path)?
    } else {
        "{\"components\":[]}".into()
    };
    let mut root = serde_json::from_str::<serde_json::Value>(&existing)
        .map_err(|error| format!("updater: component manifest повреждён: {error}"))?;
    normalize_legacy_component_manifest(&mut root);
    let object = root
        .as_object_mut()
        .ok_or_else(|| "updater: component manifest должен быть JSON-объектом".to_owned())?;
    object.insert(
        "schema".to_owned(),
        serde_json::Value::String("evohime.component-manifest.v1".to_owned()),
    );
    object.insert(
        "product".to_owned(),
        serde_json::Value::String("EvoHime".to_owned()),
    );
    object.insert(
        "release_id".to_owned(),
        serde_json::Value::String("module-update".to_owned()),
    );
    object.insert(
        "os".to_owned(),
        serde_json::Value::String("windows".to_owned()),
    );
    object.insert(
        "architecture".to_owned(),
        serde_json::Value::String("x64".to_owned()),
    );
    object.insert(
        "release_commit".to_owned(),
        serde_json::Value::String("0".repeat(40)),
    );
    let installed = serde_json::from_value::<InstalledManifest>(root.clone())
        .map_err(|error| format!("updater: component manifest повреждён: {error}"))?;
    select_outdated(&installed, &[])
        .map_err(|error| format!("updater: component manifest повреждён: {error}"))?;
    let components = root
        .get_mut("components")
        .and_then(serde_json::Value::as_array_mut)
        .ok_or_else(|| "updater: component manifest повреждён".to_owned())?;
    for update in applied.iter().copied().chain(ui_update) {
        let value = serde_json::json!({
            "id": update.module, "version": update.available, "artifact": update.artifact,
            "path": update.artifact, "size": update.size, "sha256": update.sha256,
            "dependencies": transaction_dependencies(&update.module, &update.dependencies),
            "required": true,
            "restart": update.restart
        });
        if let Some(existing) = components.iter_mut().find(|item| {
            item.get("id").and_then(serde_json::Value::as_str) == Some(update.module.as_str())
        }) {
            *existing = value;
        } else {
            components.push(value);
        }
    }
    fs::write(
        destination,
        serde_json::to_vec_pretty(&root).map_err(|error| error.to_string())?,
    )
    .map_err(|error| error.to_string())
}

/// Normalizes legacy dependency values before handing the marker to the
/// embedded transaction engine.
///
/// Older installers wrote a single dependency as a JSON string or `null`
/// instead of an array. Also,
/// `listener-runtime` is stored and updated under the data directory, not in
/// the install tree. Older installers nevertheless recorded it as a component
/// dependency of `listener`, which made the transaction validator reject any
/// later native update because that external component was absent from the
/// staged install marker.
fn normalize_legacy_component_manifest(root: &mut serde_json::Value) {
    let Some(components) = root
        .get_mut("components")
        .and_then(serde_json::Value::as_array_mut)
    else {
        return;
    };
    for component in components {
        if let Some(dependencies) = component.get_mut("dependencies") {
            match dependencies {
                serde_json::Value::String(value) => {
                    *dependencies =
                        serde_json::Value::Array(vec![serde_json::Value::String(value.clone())]);
                }
                serde_json::Value::Null => {
                    *dependencies = serde_json::Value::Array(Vec::new());
                }
                _ => {}
            }
        }
        if component.get("id").and_then(serde_json::Value::as_str) != Some("listener") {
            continue;
        }
        let Some(dependencies) = component.get_mut("dependencies") else {
            continue;
        };
        match dependencies {
            serde_json::Value::Array(values) => {
                values.retain(|value| value.as_str() != Some("listener-runtime"));
            }
            serde_json::Value::String(value) if value == "listener-runtime" => {
                *dependencies = serde_json::Value::Array(Vec::new());
            }
            _ => {}
        }
    }
}

/// Keeps data-directory runtimes out of the install-tree transaction marker.
///
/// `listener-runtime` participates in the available-module dependency graph so
/// that a listener update also selects a newer runtime. Its files are applied
/// separately under the data directory, however, and it must not be listed as
/// a dependency of an install-tree component in `evohime.components.json`.
fn transaction_dependencies(module: &str, dependencies: &[String]) -> Vec<String> {
    dependencies
        .iter()
        .filter(|dependency| !(module == "listener" && dependency.as_str() == "listener-runtime"))
        .cloned()
        .collect()
}

fn stream_file_hash(path: &Path) -> Result<(u64, String), String> {
    let mut file = fs::File::open(path).map_err(|error| error.to_string())?;
    let mut digest = sha2::Sha256::new();
    let mut size = 0u64;
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer).map_err(|error| error.to_string())?;
        if read == 0 {
            break;
        }
        size = size.saturating_add(read as u64);
        digest.update(&buffer[..read]);
    }
    let sha256 = digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    Ok((size, sha256))
}

fn schedule_updater_replacement(
    install_dir: &Path,
    data_dir: &Path,
    staging: &Path,
    manifest_next: &Path,
    update: &UpdateCandidate,
    wait_pid: Option<u32>,
) -> Result<(), String> {
    if !valid_bootstrap_artifact(update.size, &update.sha256) {
        return Err("updater: invalid bootstrap package receipt".to_owned());
    }
    let state_dir = data_dir.join("update-state");
    fs::create_dir_all(&state_dir).map_err(|error| error.to_string())?;
    let script = state_dir.join(format!("updater-bootstrap-{}.cmd", std::process::id()));
    let marker = state_dir.join("updater-relaunch.pending");
    let updater = install_dir.join("evohime-updater.exe");
    let source_guard = state_dir.join(format!("updater-replace-source-{}.exe", std::process::id()));
    let updater_ui_dir = install_dir.join("updater");
    let legacy_updater_ui = install_dir.join("EvoHimeUpdater.exe");
    let staged = staging.join("evohime-updater.exe.next");
    let staging_dir = staging.to_path_buf();
    let staged_ui_dir = staging.join("updater");
    let staged_package = staging.join("updater.zip");
    let installed_package = install_dir.join("updater.zip");
    let backup = state_dir.join("updater-previous.exe");
    let ui_backup = state_dir.join("updater-previous");
    let package_backup = state_dir.join("updater-package-previous.zip");
    let legacy_backup = state_dir.join("updater-legacy-previous.exe");
    let manifest_backup = state_dir.join("components-previous.json");
    let manifest = install_dir.join("evohime.components.json");
    // Snapshot the worker this transaction is authorized to replace. A stale
    // detached script must never replace a newly installed worker.
    fs::copy(&updater, &source_guard).map_err(|error| error.to_string())?;
    let paths = UpdaterBootstrapPaths {
        updater: &updater,
        source_guard: &source_guard,
        updater_ui_dir: &updater_ui_dir,
        legacy_updater_ui: &legacy_updater_ui,
        staged: &staged,
        staging_dir: &staging_dir,
        staged_ui_dir: &staged_ui_dir,
        staged_package: &staged_package,
        installed_package: &installed_package,
        backup: &backup,
        ui_backup: &ui_backup,
        package_backup: &package_backup,
        legacy_backup: &legacy_backup,
        manifest: &manifest,
        manifest_next,
        manifest_backup: &manifest_backup,
        marker: &marker,
        install_dir,
        expected_size: update.size,
        expected_sha256: &update.sha256,
        wait_pid,
        parent_pid: optional_process_id(&env::args().collect::<Vec<_>>(), "--resume-parent-pid")?,
    };
    let content = updater_bootstrap_script(std::process::id(), &paths);
    if let Err(error) = fs::write(&script, content) {
        cleanup_bootstrap_files(&script, &marker, &source_guard);
        return Err(error.to_string());
    }
    if let Err(error) =
        write_updater_relaunch_marker(&marker, &update.available, std::process::id())
    {
        cleanup_bootstrap_files(&script, &marker, &source_guard);
        return Err(error.to_string());
    }
    let mut command = Command::new("cmd.exe");
    command
        .current_dir(&state_dir)
        .args([
            "/D",
            "/C",
            script
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default(),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    configure_hidden_process(&mut command);
    if let Err(error) = command.spawn() {
        cleanup_bootstrap_files(&script, &marker, &source_guard);
        return Err(error.to_string());
    }
    Ok(())
}

fn write_updater_relaunch_marker(path: &Path, version: &str, pid: u32) -> std::io::Result<()> {
    // The Windows bootstrap uses findstr /X for the exact owning PID. LF-only
    // input fails that check on Windows, even when the PID is correct.
    fs::write(path, format!("{version}\r\npid:{pid}\r\n"))
}

fn cleanup_bootstrap_files(script: &Path, marker: &Path, source_guard: &Path) {
    let _ = fs::remove_file(script);
    let _ = fs::remove_file(marker);
    let _ = fs::remove_file(source_guard);
}

struct UpdaterBootstrapPaths<'a> {
    updater: &'a Path,
    source_guard: &'a Path,
    updater_ui_dir: &'a Path,
    legacy_updater_ui: &'a Path,
    staged: &'a Path,
    staging_dir: &'a Path,
    staged_ui_dir: &'a Path,
    staged_package: &'a Path,
    installed_package: &'a Path,
    backup: &'a Path,
    ui_backup: &'a Path,
    package_backup: &'a Path,
    legacy_backup: &'a Path,
    manifest: &'a Path,
    manifest_next: &'a Path,
    manifest_backup: &'a Path,
    marker: &'a Path,
    install_dir: &'a Path,
    expected_size: u64,
    expected_sha256: &'a str,
    wait_pid: Option<u32>,
    parent_pid: Option<u32>,
}

fn updater_bootstrap_script(pid: u32, paths: &UpdaterBootstrapPaths<'_>) -> String {
    // All paths are quoted once and delayed expansion is disabled. A move
    // helper receives paths through environment variables, not CALL arguments
    // (which would expand percent signs a second time). No unrelated process
    // is killed. Failed rollback retains any surviving backup for Repair.
    let quote = |path: &Path| path.display().to_string().replace('%', "%%");
    format!(
        r#"@echo off
setlocal DisableDelayedExpansion
set "UPDATER={updater}"
set "SOURCE_GUARD={source_guard}"
set "UPDATER_UI_DIR={updater_ui_dir}"
set "LEGACY_UI={legacy_updater_ui}"
set "STAGED={staged}"
set "STAGING_DIR={staging_dir}"
set "STAGED_UI_DIR={staged_ui_dir}"
set "STAGED_PACKAGE={staged_package}"
set "INSTALLED_PACKAGE={installed_package}"
set "BACKUP={backup}"
set "UI_BACKUP={ui_backup}"
set "PACKAGE_BACKUP={package_backup}"
set "LEGACY_BACKUP={legacy_backup}"
set "MANIFEST={manifest}"
set "MANIFEST_NEXT={manifest_next}"
set "MANIFEST_BACKUP={manifest_backup}"
set "MARKER={marker}"
set "FAILURE=%MARKER%.failure"
set "INSTALL_DIR={install_dir}"
set "SCRIPT_PID={pid}"
set "UI_PID={ui_pid}"
set "PARENT_PID={parent_pid}"
set "COMMITTED=0"
set "WAIT_COUNT=0"
set "RETURN_CODE=0"
set "ROLLBACK_INCOMPLETE=0"
set "WORKER_BACKED=0"
set "WORKER_REPLACED=0"
set "UI_BACKED=0"
set "UI_REPLACED=0"
set "LEGACY_BACKED=0"
set "PACKAGE_BACKED=0"
set "PACKAGE_REPLACED=0"
set "MANIFEST_BACKED=0"
set "MANIFEST_REPLACED=0"
set "HAD_UI=0"
set "HAD_LEGACY=0"
set "HAD_PACKAGE=0"
set "HAD_MANIFEST=0"
goto wait
:wait_tick
timeout /t 1 /nobreak >NUL 2>NUL
if errorlevel 1 ping -n 2 127.0.0.1 >NUL 2>NUL
exit /b 0
:move_path_wait
setlocal
set "MOVE_TRIES=0"
:move_path_retry
if not exist "%MOVE_SOURCE%" (endlocal & exit /b 1)
if exist "%MOVE_TARGET%" (endlocal & exit /b 1)
set /A MOVE_TRIES+=1 >NUL
rem .NET moves to the exact absent destination; CMD MOVE can nest a directory if a target appears during a race.
"%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe" -NoLogo -NoProfile -NonInteractive -Command "try {{ if ([IO.Directory]::Exists($env:MOVE_SOURCE)) {{ [IO.Directory]::Move($env:MOVE_SOURCE,$env:MOVE_TARGET) }} else {{ [IO.File]::Move($env:MOVE_SOURCE,$env:MOVE_TARGET) }}; exit 0 }} catch {{ exit 1 }}" >NUL 2>NUL
if errorlevel 1 goto move_path_failed
if exist "%MOVE_SOURCE%" (endlocal & exit /b 1)
if not exist "%MOVE_TARGET%" (endlocal & exit /b 1)
endlocal & exit /b 0
:move_path_failed
if not exist "%MOVE_SOURCE%" (endlocal & exit /b 1)
if exist "%MOVE_TARGET%" (endlocal & exit /b 1)
if %MOVE_TRIES% GEQ 20 (endlocal & exit /b 1)
call :wait_tick
goto move_path_retry
:wait
set /A WAIT_COUNT+=1 >NUL
if %WAIT_COUNT% GTR 120 goto wait_timeout
tasklist /FI "PID eq {pid}" 2>NUL | findstr /C:"{pid}" >NUL
if not errorlevel 1 (call :wait_tick & goto wait)
:wait_parent
set /A WAIT_COUNT+=1 >NUL
if %WAIT_COUNT% GTR 120 goto wait_timeout
if "%PARENT_PID%"=="" goto wait_ui
tasklist /FI "PID eq %PARENT_PID%" 2>NUL | findstr /C:"%PARENT_PID%" >NUL
if not errorlevel 1 (call :wait_tick & goto wait_parent)
:wait_ui
set /A WAIT_COUNT+=1 >NUL
if %WAIT_COUNT% GTR 120 goto wait_timeout
if "%UI_PID%"=="" goto after_wait_ui
tasklist /FI "PID eq %UI_PID%" 2>NUL | findstr /C:"%UI_PID%" >NUL
if not errorlevel 1 (call :wait_tick & goto wait_ui)
:after_wait_ui
if not exist "%MARKER%" goto stale
findstr /X /C:"pid:%SCRIPT_PID%" "%MARKER%" >NUL
if errorlevel 1 goto stale
fc /B "%UPDATER%" "%SOURCE_GUARD%" >NUL
if errorlevel 1 goto stale
set "FAILURE_PHASE=unresolved-backup"
if exist "%BACKUP%" goto fail
if exist "%UI_BACKUP%" goto fail
if exist "%PACKAGE_BACKUP%" goto fail
if exist "%LEGACY_BACKUP%" goto fail
if exist "%MANIFEST_BACKUP%" goto fail
set "FAILURE_PHASE=staged-package"
if not exist "%STAGED%" goto fail
if not exist "%STAGED_UI_DIR%\EvoHimeUpdater.exe" goto fail
if not exist "%STAGED_UI_DIR%\resources\app.asar" goto fail
if not exist "%STAGED_PACKAGE%" goto fail
if not exist "%MANIFEST_NEXT%" goto fail
if exist "%UPDATER_UI_DIR%" set "HAD_UI=1"
if exist "%LEGACY_UI%" set "HAD_LEGACY=1"
if exist "%INSTALLED_PACKAGE%" set "HAD_PACKAGE=1"
if exist "%MANIFEST%" set "HAD_MANIFEST=1"
set "FAILURE_PHASE=backup-worker"
copy /Y "%UPDATER%" "%BACKUP%" >NUL
if errorlevel 1 goto rollback
fc /B "%UPDATER%" "%BACKUP%" >NUL
if errorlevel 1 goto rollback
set "WORKER_BACKED=1"
set "FAILURE_PHASE=replace-worker"
move /Y "%STAGED%" "%UPDATER%" >NUL
if errorlevel 1 goto rollback
set "WORKER_REPLACED=1"
set "FAILURE_PHASE=backup-ui"
if "%HAD_UI%"=="0" goto replace_ui
set "MOVE_SOURCE=%UPDATER_UI_DIR%"
set "MOVE_TARGET=%UI_BACKUP%"
call :move_path_wait
if errorlevel 1 goto rollback
set "UI_BACKED=1"
:replace_ui
set "FAILURE_PHASE=replace-ui"
set "MOVE_SOURCE=%STAGED_UI_DIR%"
set "MOVE_TARGET=%UPDATER_UI_DIR%"
call :move_path_wait
if errorlevel 1 goto rollback
set "UI_REPLACED=1"
set "FAILURE_PHASE=backup-legacy"
if "%HAD_LEGACY%"=="0" goto backup_package
set "MOVE_SOURCE=%LEGACY_UI%"
set "MOVE_TARGET=%LEGACY_BACKUP%"
call :move_path_wait
if errorlevel 1 goto rollback
set "LEGACY_BACKED=1"
:backup_package
set "FAILURE_PHASE=backup-package"
if "%HAD_PACKAGE%"=="0" goto replace_package
set "MOVE_SOURCE=%INSTALLED_PACKAGE%"
set "MOVE_TARGET=%PACKAGE_BACKUP%"
call :move_path_wait
if errorlevel 1 goto rollback
set "PACKAGE_BACKED=1"
:replace_package
set "FAILURE_PHASE=replace-package"
set "MOVE_SOURCE=%STAGED_PACKAGE%"
set "MOVE_TARGET=%INSTALLED_PACKAGE%"
call :move_path_wait
if errorlevel 1 goto rollback
set "PACKAGE_REPLACED=1"
set "FAILURE_PHASE=backup-manifest"
if "%HAD_MANIFEST%"=="0" goto replace_manifest
copy /Y "%MANIFEST%" "%MANIFEST_BACKUP%" >NUL
if errorlevel 1 goto rollback
fc /B "%MANIFEST%" "%MANIFEST_BACKUP%" >NUL
if errorlevel 1 goto rollback
set "MANIFEST_BACKED=1"
:replace_manifest
set "FAILURE_PHASE=replace-manifest"
move /Y "%MANIFEST_NEXT%" "%MANIFEST%" >NUL
if errorlevel 1 goto rollback
set "MANIFEST_REPLACED=1"
set "FAILURE_PHASE=verify-worker"
"%UPDATER%" --check --install-dir "%INSTALL_DIR%" --verify-bootstrap --bootstrap-size {expected_size} --bootstrap-sha256 {expected_sha256} >NUL 2>NUL
if errorlevel 1 goto rollback
set "COMMITTED=1"
del /Q "%BACKUP%" "%PACKAGE_BACKUP%" "%LEGACY_BACKUP%" "%MANIFEST_BACKUP%" 2>NUL
if "%COMMITTED%"=="1" rmdir /S /Q "%UI_BACKUP%" 2>NUL
if "%COMMITTED%"=="1" rmdir /S /Q "%STAGING_DIR%" 2>NUL
del /Q "%MARKER%" 2>NUL
start "" "%UPDATER_UI_DIR%\EvoHimeUpdater.exe" --evohime-updater --install-dir "%INSTALL_DIR%"
goto stale
:wait_timeout
if not exist "%MARKER%" goto stale
findstr /X /C:"pid:%SCRIPT_PID%" "%MARKER%" >NUL
if errorlevel 1 goto stale
fc /B "%UPDATER%" "%SOURCE_GUARD%" >NUL
if errorlevel 1 goto stale
set "FAILURE_PHASE=wait-timeout"
goto fail
:rollback
call :restore_manifest
call :restore_package
call :restore_legacy
call :restore_ui
call :restore_worker
if "%ROLLBACK_INCOMPLETE%"=="1" set "FAILURE_PHASE=rollback-incomplete"
goto fail
:restore_manifest
if "%MANIFEST_BACKED%"=="0" goto restore_manifest_unbacked
if not exist "%MANIFEST_BACKUP%" goto restore_error
if "%MANIFEST_REPLACED%"=="0" goto check_manifest
copy /Y "%MANIFEST_BACKUP%" "%MANIFEST%" >NUL
if errorlevel 1 goto restore_error
:check_manifest
fc /B "%MANIFEST%" "%MANIFEST_BACKUP%" >NUL
if errorlevel 1 goto restore_error
del /Q "%MANIFEST_BACKUP%" 2>NUL
if exist "%MANIFEST_BACKUP%" goto restore_error
exit /b 0
:restore_manifest_unbacked
if exist "%MANIFEST_BACKUP%" goto restore_error
if "%HAD_MANIFEST%"=="1" (
  if not exist "%MANIFEST%" goto restore_error
  exit /b 0
)
if "%MANIFEST_REPLACED%"=="0" (
  if exist "%MANIFEST%" goto restore_error
  exit /b 0
)
set "MOVE_SOURCE=%MANIFEST%"
set "MOVE_TARGET=%MANIFEST_NEXT%"
call :move_path_wait
if errorlevel 1 goto restore_error
exit /b 0
:restore_package
if "%PACKAGE_REPLACED%"=="0" goto restore_package_backup
if "%HAD_PACKAGE%"=="1" if not exist "%PACKAGE_BACKUP%" goto restore_error
set "MOVE_SOURCE=%INSTALLED_PACKAGE%"
set "MOVE_TARGET=%STAGED_PACKAGE%"
call :move_path_wait
if errorlevel 1 goto restore_error
:restore_package_backup
if "%PACKAGE_BACKED%"=="0" goto check_package
set "MOVE_SOURCE=%PACKAGE_BACKUP%"
set "MOVE_TARGET=%INSTALLED_PACKAGE%"
call :move_path_wait
if errorlevel 1 goto restore_error
:check_package
if exist "%PACKAGE_BACKUP%" goto restore_error
if "%HAD_PACKAGE%"=="1" if not exist "%INSTALLED_PACKAGE%" goto restore_error
if "%HAD_PACKAGE%"=="0" if exist "%INSTALLED_PACKAGE%" goto restore_error
exit /b 0
:restore_legacy
if "%LEGACY_BACKED%"=="0" goto check_legacy
set "MOVE_SOURCE=%LEGACY_BACKUP%"
set "MOVE_TARGET=%LEGACY_UI%"
call :move_path_wait
if errorlevel 1 goto restore_error
:check_legacy
if exist "%LEGACY_BACKUP%" goto restore_error
if "%HAD_LEGACY%"=="1" if not exist "%LEGACY_UI%" goto restore_error
if "%HAD_LEGACY%"=="0" if exist "%LEGACY_UI%" goto restore_error
exit /b 0
:restore_ui
if "%UI_REPLACED%"=="0" goto restore_ui_backup
if "%HAD_UI%"=="1" if not exist "%UI_BACKUP%" goto restore_error
set "MOVE_SOURCE=%UPDATER_UI_DIR%"
set "MOVE_TARGET=%STAGED_UI_DIR%"
call :move_path_wait
if errorlevel 1 goto restore_error
:restore_ui_backup
if "%UI_BACKED%"=="0" goto check_ui
set "MOVE_SOURCE=%UI_BACKUP%"
set "MOVE_TARGET=%UPDATER_UI_DIR%"
call :move_path_wait
if errorlevel 1 goto restore_error
:check_ui
if exist "%UI_BACKUP%" goto restore_error
if "%HAD_UI%"=="1" if not exist "%UPDATER_UI_DIR%" goto restore_error
if "%HAD_UI%"=="0" if exist "%UPDATER_UI_DIR%" goto restore_error
exit /b 0
:restore_worker
if "%WORKER_BACKED%"=="0" goto check_worker
if not exist "%BACKUP%" goto restore_error
if "%WORKER_REPLACED%"=="0" goto verify_backup
copy /Y "%BACKUP%" "%UPDATER%" >NUL
if errorlevel 1 goto restore_error
:verify_backup
fc /B "%BACKUP%" "%UPDATER%" >NUL
if errorlevel 1 goto restore_error
fc /B "%BACKUP%" "%SOURCE_GUARD%" >NUL
if errorlevel 1 goto restore_error
del /Q "%BACKUP%" 2>NUL
:check_worker
if exist "%BACKUP%" goto restore_error
fc /B "%UPDATER%" "%SOURCE_GUARD%" >NUL
if errorlevel 1 goto restore_error
exit /b 0
:restore_error
set "ROLLBACK_INCOMPLETE=1"
exit /b 1
:fail
set "RETURN_CODE=1"
>"%FAILURE%.next" echo %FAILURE_PHASE%
if errorlevel 1 goto journal_unwritten
move /Y "%FAILURE%.next" "%FAILURE%" >NUL 2>NUL
if errorlevel 1 goto journal_unwritten
del /Q "%MARKER%" 2>NUL
rem Never restart into another automatic apply after rollback. Retry is explicit.
:stale
del /Q "%SOURCE_GUARD%" 2>NUL
:journal_unwritten
rem Keep the source guard and owning pending marker if the failure record could not be published.
del /Q "%~f0" 2>NUL & exit /b %RETURN_CODE%
"#,
        pid = pid,
        updater = quote(paths.updater),
        source_guard = quote(paths.source_guard),
        updater_ui_dir = quote(paths.updater_ui_dir),
        legacy_updater_ui = quote(paths.legacy_updater_ui),
        staged = quote(paths.staged),
        staging_dir = quote(paths.staging_dir),
        staged_ui_dir = quote(paths.staged_ui_dir),
        staged_package = quote(paths.staged_package),
        installed_package = quote(paths.installed_package),
        backup = quote(paths.backup),
        ui_backup = quote(paths.ui_backup),
        package_backup = quote(paths.package_backup),
        legacy_backup = quote(paths.legacy_backup),
        manifest = quote(paths.manifest),
        manifest_next = quote(paths.manifest_next),
        manifest_backup = quote(paths.manifest_backup),
        marker = quote(paths.marker),
        install_dir = quote(paths.install_dir),
        expected_size = paths.expected_size,
        expected_sha256 = paths.expected_sha256,
        ui_pid = paths.wait_pid.map(|pid| pid.to_string()).unwrap_or_default(),
        parent_pid = paths.parent_pid.map(|pid| pid.to_string()).unwrap_or_default(),
    )
    .replace('\n', "\r\n")
}

#[derive(Debug, Clone, Default)]
struct DownloadTelemetry<'a> {
    active_module: Option<&'a str>,
    downloaded_bytes: Option<u64>,
    total_bytes: Option<u64>,
    speed_bytes_per_sec: Option<u64>,
    completed_modules: Vec<String>,
}

#[derive(Debug, Default)]
struct DownloadTelemetryState {
    last_sample_at: Option<std::time::Instant>,
    last_bytes: u64,
    last_module: Option<String>,
    smoothed_speed: Option<u64>,
    last_write_at: Option<std::time::Instant>,
    last_percent: Option<u8>,
    completed_modules: Vec<String>,
}

impl DownloadTelemetryState {
    fn mark_module_completed(&mut self, module: &str) {
        if !self.completed_modules.iter().any(|item| item == module) {
            self.completed_modules.push(module.to_owned());
        }
    }

    fn record<'a>(
        &mut self,
        now: std::time::Instant,
        percent: u8,
        download: Option<(&'a str, u64, u64)>,
    ) -> (DownloadTelemetry<'a>, bool) {
        let Some((module, downloaded, total)) = download else {
            if let Some(prev) = self.last_module.take() {
                self.mark_module_completed(&prev);
            }
            self.last_sample_at = None;
            self.last_bytes = 0;
            self.smoothed_speed = None;
            self.last_write_at = Some(now);
            self.last_percent = Some(percent);
            return (
                DownloadTelemetry {
                    completed_modules: self.completed_modules.clone(),
                    ..DownloadTelemetry::default()
                },
                true,
            );
        };

        let same_module = self.last_module.as_deref() == Some(module);
        if !same_module {
            if let Some(prev) = self.last_module.take() {
                self.mark_module_completed(&prev);
            }
        }
        if !same_module || downloaded < self.last_bytes {
            self.last_module = Some(module.to_owned());
            self.last_sample_at = Some(now);
            self.last_bytes = downloaded;
            self.smoothed_speed = None;
        } else if let Some(prev_at) = self.last_sample_at {
            let elapsed = now.duration_since(prev_at).as_secs_f64();
            if elapsed >= 0.25 && downloaded > self.last_bytes {
                let instant = (downloaded - self.last_bytes) as f64 / elapsed;
                let ema = match self.smoothed_speed {
                    Some(prev) => 0.3 * instant + 0.7 * (prev as f64),
                    None => instant,
                };
                self.smoothed_speed = Some(ema.round().max(0.0) as u64);
                self.last_sample_at = Some(now);
                self.last_bytes = downloaded;
            }
        } else {
            self.last_sample_at = Some(now);
            self.last_bytes = downloaded;
        }

        let should_write = !same_module
            || self.last_percent != Some(percent)
            || downloaded == total
            || self
                .last_write_at
                .is_none_or(|prev| now.duration_since(prev).as_millis() >= 200);
        if should_write {
            self.last_write_at = Some(now);
            self.last_percent = Some(percent);
        }

        (
            DownloadTelemetry {
                active_module: Some(module),
                downloaded_bytes: Some(downloaded),
                total_bytes: Some(total),
                speed_bytes_per_sec: self.smoothed_speed,
                completed_modules: self.completed_modules.clone(),
            },
            should_write,
        )
    }
}

fn write_status(data_dir: &Path, phase: &'static str, message: &str, updates: &[UpdateCandidate]) {
    write_status_inner(
        data_dir,
        phase,
        message,
        updates,
        false,
        DownloadTelemetry::default(),
    );
}

fn write_status_with_telemetry(
    data_dir: &Path,
    phase: &'static str,
    message: &str,
    updates: &[UpdateCandidate],
    telemetry: DownloadTelemetry<'_>,
) {
    write_status_inner(data_dir, phase, message, updates, false, telemetry);
}

fn write_status_requiring_exit(data_dir: &Path, message: &str, updates: &[UpdateCandidate]) {
    write_status_inner(
        data_dir,
        "applying",
        message,
        updates,
        true,
        DownloadTelemetry::default(),
    );
}

fn write_status_inner(
    data_dir: &Path,
    phase: &'static str,
    message: &str,
    updates: &[UpdateCandidate],
    requires_exit: bool,
    telemetry: DownloadTelemetry<'_>,
) {
    let state = data_dir.join("update-state");
    if fs::create_dir_all(&state).is_ok() {
        let status = UpdaterStatus {
            schema: "evohime.updater-status.v1",
            phase,
            message: message.to_owned(),
            error: (phase == "failed").then(|| message.to_owned()),
            modules: updates.iter().map(|item| item.module.clone()).collect(),
            available: updates
                .iter()
                .map(|item| UpdaterModuleStatus {
                    module: item.module.clone(),
                    installed: item.installed.clone(),
                    available: item.available.clone(),
                    summary: item.summary.clone(),
                    changes: item.changes.clone(),
                })
                .collect(),
            requires_exit,
            handoff_id: if requires_exit {
                let args: Vec<String> = env::args().collect();
                argument_value(&args, "--handoff-id")
                    .filter(|value| {
                        !value.is_empty()
                            && value.len() <= 64
                            && value
                                .bytes()
                                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
                    })
                    .cloned()
            } else {
                None
            },
            recovery: recovery_status(data_dir),
            active_module: telemetry.active_module.map(str::to_owned),
            downloaded_bytes: telemetry.downloaded_bytes,
            total_bytes: telemetry.total_bytes,
            speed_bytes_per_sec: telemetry.speed_bytes_per_sec,
            completed_modules: telemetry.completed_modules,
        };
        let path = state.join("updater.json");
        let temp = state.join("updater.json.tmp");
        if let Ok(value) = serde_json::to_vec_pretty(&status) {
            if fs::write(&temp, value).is_ok() {
                if path.exists() {
                    let _ = fs::remove_file(&path);
                }
                if fs::rename(&temp, &path).is_err() {
                    let _ = fs::remove_file(&temp);
                }
            }
        }
    }
}

fn recovery_status(data_dir: &Path) -> Option<evohime_update_agent::RecoveryStatus> {
    let state = data_dir.join("update-state");
    let journal = read_recovery_journal(&state.join("recovery.json"))
        .ok()
        .flatten()?;
    Some(evohime_update_agent::RecoveryStatus {
        phase: journal.phase,
        active_slot: journal.active_slot,
        active_version: journal.active_version,
        fallback_available: journal.fallback_available
            || state.join("updater-fallback.exe").is_file(),
        retry_count: journal.retry_count,
        reason_code: journal.reason_code,
    })
}

fn read<T: serde::de::DeserializeOwned>(path: &str) -> Result<T, String> {
    read_bounded_text(Path::new(path)).and_then(|text| parse_json_text(&text))
}

fn parse_json_text<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, String> {
    serde_json::from_str(text.strip_prefix('\u{feff}').unwrap_or(text))
        .map_err(|error| error.to_string())
}

fn read_bounded_text(path: &Path) -> Result<String, String> {
    let metadata = fs::metadata(path).map_err(|error| error.to_string())?;
    if !metadata.is_file() || metadata.len() > MAX_LOCAL_JSON_BYTES as u64 {
        return Err(format!(
            "local JSON exceeds the read limit of {} bytes",
            MAX_LOCAL_JSON_BYTES
        ));
    }
    let file = fs::File::open(path).map_err(|error| error.to_string())?;
    let mut bytes = Vec::with_capacity(MAX_LOCAL_JSON_BYTES.min(16 * 1024));
    file.take((MAX_LOCAL_JSON_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() > MAX_LOCAL_JSON_BYTES {
        return Err(format!(
            "local JSON exceeds the read limit of {} bytes",
            MAX_LOCAL_JSON_BYTES
        ));
    }
    String::from_utf8(bytes).map_err(|error| error.to_string())
}
fn fail(error: impl std::fmt::Display) -> ExitCode {
    eprintln!("updater: {error}");
    ExitCode::from(1)
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
