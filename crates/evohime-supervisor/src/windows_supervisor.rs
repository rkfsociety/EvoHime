use crate::runtime_loop::{SupervisorRuntime, TickEvent};
use crate::service_pool::{is_service_module_executable, ServicePool};
use serde_json::json;
use std::{
    ffi::OsStr,
    fs, io,
    mem::size_of,
    os::windows::ffi::OsStrExt,
    path::PathBuf,
    ptr,
    sync::Mutex,
    time::{Duration as StdDuration, SystemTime, UNIX_EPOCH},
};

use std::path::Path;

use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::windows::named_pipe::ServerOptions,
    process::Command,
    sync::watch,
    time::{sleep, Duration},
};

use evohime_desktop_ipc::session::LaunchContext;
use windows_sys::Win32::{
    Foundation::{
        CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, FILETIME, HANDLE, INVALID_HANDLE_VALUE,
    },
    System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectCpuRateControlInformation,
        JobObjectExtendedLimitInformation, SetInformationJobObject,
        JOBOBJECT_CPU_RATE_CONTROL_INFORMATION, JOBOBJECT_CPU_RATE_CONTROL_INFORMATION_0,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_CPU_RATE_CONTROL_ENABLE,
        JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP, JOB_OBJECT_LIMIT_BREAKAWAY_OK,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_LIMIT_PROCESS_MEMORY,
    },
    System::Threading::{CreateEventW, CreateMutexW, CREATE_NO_WINDOW},
};

#[allow(dead_code)]
#[path = "analysis_kernel_worker.rs"]
mod analysis_kernel_worker;

struct SingleInstance(HANDLE);

struct SupervisorLiveness(HANDLE);

impl Drop for SupervisorLiveness {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

/// Максимальный размер одного сегмента JSONL-лога; при превышении запись
/// продолжается в следующий `supervisor.<n>.jsonl`.
const LOG_SEGMENT_MAX_BYTES: u64 = 32 * 1024 * 1024;

/// Сколько ротированных сегментов допустимо в одном суточном каталоге.
const LOG_SEGMENT_MAX_FILES: u32 = 8;

/// Сколько суточных каталогов логов хранится.
const LOG_RETENTION_DAYS: i64 = 14;

struct SupervisorLogger(Mutex<SupervisorLogState>);

struct SupervisorLogState {
    logs_dir: PathBuf,
    day: String,
    segment_bytes: u64,
    writer: Option<std::io::BufWriter<fs::File>>,
    routine_events: RoutineEvents,
}

#[derive(Default)]
struct RoutineEvents {
    heartbeats: u64,
    renewals: u64,
    last_sequence: Option<u64>,
}

impl RoutineEvents {
    /// Coalesce healthy ticks while retaining the first tick and periodic counts.
    fn observe(&mut self, events: &[TickEvent]) -> Vec<(&'static str, serde_json::Value)> {
        let mut records = Vec::new();
        for event in events {
            match event {
                TickEvent::HeartbeatRecorded { sequence } if *sequence != 1 => {
                    self.heartbeats += 1;
                    self.last_sequence = Some(*sequence);
                }
                TickEvent::LeaseRenewed if self.last_sequence.is_some() => self.renewals += 1,
                _ => {
                    if matches!(
                        event,
                        TickEvent::LifecycleTransition { .. }
                            | TickEvent::HeartbeatRecorded { sequence: 1 }
                    ) {
                        self.flush(&mut records);
                    }
                    records.push(tick_event_log(event));
                }
            }
        }
        if self.heartbeats >= 60 {
            self.flush(&mut records);
        }
        records
    }

    fn flush(&mut self, records: &mut Vec<(&'static str, serde_json::Value)>) {
        if self.heartbeats > 0 || self.renewals > 0 {
            records.push((
                "runtime.healthy_ticks",
                json!({
                    "heartbeats": self.heartbeats,
                    "lease_renewals": self.renewals,
                    "last_sequence": self.last_sequence,
                }),
            ));
            *self = Self::default();
        }
    }
}

/// Количество дней с Unix-epoch в гражданской дате UTC
/// (алгоритм Говарда Хиннанта, `civil_from_days`).
fn civil_from_days(days_since_epoch: i64) -> (i64, u32, u32) {
    let z = days_since_epoch + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

/// Имя суточного каталога логов (`YYYY-MM-DD`, UTC).
fn utc_day_string(now_ms: u64) -> String {
    let days = (now_ms / 86_400_000) as i64;
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}")
}

fn existing_size(path: &Path) -> Option<u64> {
    fs::metadata(path).ok().map(|meta| meta.len())
}

/// Открывает очередной сегмент `stem.jsonl` в суточном каталоге: первый
/// незаполненный до [`LOG_SEGMENT_MAX_BYTES`] сегмент.
fn open_rotated_append(day_dir: &Path, stem: &str) -> io::Result<(PathBuf, fs::File)> {
    open_rotated_append_limited(day_dir, stem, LOG_SEGMENT_MAX_BYTES, LOG_SEGMENT_MAX_FILES)
}

/// Вариант [`open_rotated_append`] с явными лимитами для тестов ротации.
fn open_rotated_append_limited(
    day_dir: &Path,
    stem: &str,
    segment_max_bytes: u64,
    segment_max_files: u32,
) -> io::Result<(PathBuf, fs::File)> {
    fs::create_dir_all(day_dir)?;
    let segment = |suffix: Option<u32>| -> PathBuf {
        match suffix {
            None => day_dir.join(format!("{stem}.jsonl")),
            Some(index) => day_dir.join(format!("{stem}.{index}.jsonl")),
        }
    };
    let mut target = segment(None);
    let mut recycle = false;
    if existing_size(&target).is_some_and(|size| size >= segment_max_bytes) {
        let mut oldest = fs::metadata(&target)?.modified().ok();
        let mut fallback = target.clone();
        let mut available = false;
        for index in 1..=segment_max_files {
            let candidate = segment(Some(index));
            match existing_size(&candidate) {
                None => {
                    target = candidate;
                    available = true;
                    break;
                }
                Some(size) if size < segment_max_bytes => {
                    target = candidate;
                    available = true;
                    break;
                }
                Some(_) => {
                    let modified = fs::metadata(&candidate)?.modified().ok();
                    if modified < oldest {
                        oldest = modified;
                        fallback = candidate;
                    }
                }
            }
        }
        if !available {
            target = fallback;
            recycle = true;
        }
    }
    let file = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(recycle)
        .append(!recycle)
        .open(&target)?;
    Ok((target, file))
}

/// Имя корневого JSONL-файла старой раскладки, обслуживаемого supervisor.
fn is_legacy_log_name(name: &str) -> bool {
    matches!(name, "core.jsonl" | "supervisor.jsonl")
}

/// Удаляет суточные каталоги старше [`LOG_RETENTION_DAYS`] валидной даты и
/// корневые файлы старой плоской раскладки старше 25 часов. Каталоги,
/// не разбирающиеся в валидную дату, не трогаются. Ошибки отдельных
/// элементов игнорируются: очистка выполняется по принципу best effort.
fn prune_old_logs(logs_dir: &Path, now_ms: u64) {
    let cutoff_days = (now_ms / 86_400_000) as i64 - (LOG_RETENTION_DAYS - 1);
    let legacy_cutoff_ms = now_ms.saturating_sub(25 * 3_600_000);
    let Ok(entries) = fs::read_dir(logs_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let is_dir = entry.file_type().is_ok_and(|file_type| file_type.is_dir());
        if is_day_catalog_name(name) && is_dir {
            if let Some(days) = day_catalog_epoch_days(name) {
                if days < cutoff_days {
                    let _ = fs::remove_dir_all(&path);
                }
            }
        } else if !is_dir && is_legacy_log_name(name) {
            let modified_ms = entry
                .metadata()
                .and_then(|meta| meta.modified())
                .ok()
                .and_then(|modified| modified.duration_since(UNIX_EPOCH).ok())
                .map(|duration| duration.as_millis() as u64);
            if modified_ms.is_none_or(|modified| modified < legacy_cutoff_ms) {
                let _ = fs::remove_file(&path);
            }
        }
    }
}

/// Проверяет, является ли имя суточным каталогом логов
/// (`YYYY-MM-DD`, месяц 01–12 и день 01–31).
fn is_day_catalog_name(name: &str) -> bool {
    is_day_catalog_format(name) && day_catalog_epoch_days(name).is_some()
}

/// Проверяет формат `YYYY-MM-DD` (десятичные цифры и разделители).
fn is_day_catalog_format(name: &str) -> bool {
    let bytes = name.as_bytes();
    name.len() == 10
        && bytes[0..4].iter().all(u8::is_ascii_digit)
        && bytes[4] == b'-'
        && bytes[5..7].iter().all(u8::is_ascii_digit)
        && bytes[7] == b'-'
        && bytes[8..10].iter().all(u8::is_ascii_digit)
}

/// Разбирает имя суточного каталога в количество дней с Unix-epoch.
fn day_catalog_epoch_days(name: &str) -> Option<i64> {
    if !is_day_catalog_format(name) {
        return None;
    }
    let year: i64 = name[0..4].parse().ok()?;
    let month: u32 = name[5..7].parse().ok()?;
    let day: u32 = name[8..10].parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let shifted_year = if month <= 2 { year - 1 } else { year };
    let era = if shifted_year >= 0 {
        shifted_year
    } else {
        shifted_year - 399
    } / 400;
    let year_of_era = shifted_year - era * 400;
    let day_of_year =
        (153 * (if month > 2 { month - 3 } else { month + 9 }) as i64 + 2) / 5 + day as i64 - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    Some(day_of_era + era * 146_097 - 719_468)
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// Turns a bounded-contract tick event into the (event, fields) shape used by
/// `SupervisorLogger::write`, matching the `core.*` structured event style used
/// elsewhere in this crate.
fn tick_event_log(event: &TickEvent) -> (&'static str, serde_json::Value) {
    match event {
        TickEvent::LifecycleTransition { from, to } => (
            "runtime.lifecycle_transition",
            json!({"from": format!("{from:?}"), "to": format!("{to:?}")}),
        ),
        TickEvent::LeaseAcquired => ("runtime.lease_acquired", json!({})),
        TickEvent::LeaseRenewed => ("runtime.lease_renewed", json!({})),
        TickEvent::LeaseLost => ("runtime.lease_lost", json!({})),
        TickEvent::HeartbeatRecorded { sequence } => {
            ("runtime.heartbeat_recorded", json!({"sequence": sequence}))
        }
        TickEvent::RecoveryDecision(decision) => (
            "runtime.recovery_decision",
            json!({"decision": format!("{decision:?}")}),
        ),
        TickEvent::RetryScheduled {
            attempts,
            next_attempt_at_ms,
        } => (
            "runtime.retry_scheduled",
            json!({"attempts": attempts, "next_attempt_at_ms": next_attempt_at_ms}),
        ),
        TickEvent::RetryExhausted => ("runtime.retry_exhausted", json!({})),
        TickEvent::TriggerDecision(decision) => (
            "runtime.trigger_decision",
            json!({"decision": format!("{decision:?}")}),
        ),
        TickEvent::ScheduleCompleted { next_run_at_ms } => (
            "runtime.schedule_completed",
            json!({"next_run_at_ms": next_run_at_ms}),
        ),
        TickEvent::ScheduleFailed(decision) => (
            "runtime.schedule_failed",
            json!({"decision": format!("{decision:?}")}),
        ),
        TickEvent::ScheduleDeadLetter => ("runtime.schedule_dead_letter", json!({})),
        TickEvent::ScheduleRequeued => ("runtime.schedule_requeued", json!({})),
        TickEvent::ServiceHotRestart { service_id, pid } => (
            "runtime.service_hot_restart",
            json!({"service_id": service_id, "pid": pid}),
        ),
    }
}

fn log_runtime_events(logger: &SupervisorLogger, events: &[TickEvent]) {
    let records = match logger.0.lock() {
        Ok(mut state) => state.routine_events.observe(events),
        Err(_) => return,
    };
    for (name, fields) in records {
        let _ = logger.write(name, fields);
    }
}

fn supervisor_log_level(event: &str) -> &'static str {
    match event {
        "runtime.lease_lost" | "runtime.retry_exhausted" | "runtime.schedule_dead_letter" => {
            "error"
        }
        "runtime.schedule_failed" | "runtime.service_hot_restart" => "warn",
        _ => "info",
    }
}

impl SupervisorLogger {
    fn open() -> io::Result<Self> {
        let logs_dir = core_data_dir().join("logs");
        fs::create_dir_all(&logs_dir)?;
        prune_old_logs(&logs_dir, now_ms());
        Ok(Self(Mutex::new(SupervisorLogState {
            logs_dir,
            day: String::new(),
            segment_bytes: 0,
            writer: None,
            routine_events: RoutineEvents::default(),
        })))
    }

    fn write(&self, event: &str, fields: serde_json::Value) -> io::Result<()> {
        use std::io::Write;
        static ID: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        let device_id = ID.get_or_init(|| {
            evohime_desktop_ipc::diagnostic_identity::diagnostic_device_id(&core_data_dir())
        });
        let timestamp_ms = now_ms() as u128;
        let mut buffer = Vec::new();
        serde_json::to_writer(
            &mut buffer,
            &json!({
                "timestamp_ms": timestamp_ms,
                "device_id": device_id,
                "supervisor_pid": std::process::id(),
                "level": supervisor_log_level(event),
                "event": event,
                "fields": fields,
            }),
        )?;
        buffer.push(b'\n');
        let mut state = self
            .0
            .lock()
            .map_err(|_| io::Error::other("supervisor logger lock poisoned"))?;
        let today = utc_day_string(timestamp_ms as u64);
        if state.day != today || state.writer.is_none() {
            state.writer.take();
            let (_, file) = open_rotated_append(&state.logs_dir.join(today.clone()), "supervisor")?;
            state.day = today;
            state.segment_bytes = file.metadata()?.len();
            state.writer = Some(std::io::BufWriter::new(file));
        }
        if let Some(writer) = state.writer.as_mut() {
            writer.write_all(&buffer)?;
            writer.flush()?;
            state.segment_bytes += buffer.len() as u64;
            if state.segment_bytes >= LOG_SEGMENT_MAX_BYTES {
                // Закрыть писателя: следующая запись откроет следующий сегмент.
                state.writer = None;
                state.segment_bytes = 0;
            }
        }
        Ok(())
    }
}

impl SingleInstance {
    fn acquire(name: &str) -> io::Result<Self> {
        let wide: Vec<u16> = OsStr::new(name).encode_wide().chain(Some(0)).collect();
        let handle = unsafe { CreateMutexW(ptr::null(), 1, wide.as_ptr()) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            unsafe { CloseHandle(handle) };
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "EvoHime is already running",
            ));
        }
        Ok(Self(handle))
    }
}

impl Drop for SingleInstance {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

pub(crate) struct JobObject(HANDLE);

// A Job Object handle is an owned kernel handle. Moving ownership between
// Tokio worker threads is safe; Drop remains the single close point.
unsafe impl Send for JobObject {}
unsafe impl Sync for JobObject {}

pub fn recover_pending_update(state_dir: &Path) -> io::Result<bool> {
    Ok(evohime_tx::UpdateTransaction::recover(state_dir)?.recovered)
}

fn is_deferred_update_recovery_error(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::PermissionDenied
        || matches!(error.raw_os_error(), Some(5) | Some(32) | Some(33))
}

fn update_state_dir() -> PathBuf {
    std::env::var_os("EVOHIME_UPDATE_STATE_DIR")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("LOCALAPPDATA")
                .map(PathBuf::from)
                .map(|path| path.join("EvoHime/update-state"))
        })
        .unwrap_or_else(|| PathBuf::from(".evohime/update-state"))
}

impl JobObject {
    pub(crate) fn create() -> io::Result<Self> {
        Self::create_with_limits(None, None)
    }

    pub(crate) fn create_with_limits(
        memory_bytes: Option<u64>,
        cpu_percent: Option<u8>,
    ) -> io::Result<Self> {
        let handle = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        // `BREAKAWAY_OK` — не ослабление `KILL_ON_JOB_CLOSE`, а условие для
        // одного явного случая: приложение, которое Ева открыла по просьбе
        // пользователя, принадлежит пользователю и обязано пережить перезапуск
        // Core. Отвязка возможна только по явному флагу `CreateProcess`
        // (`SILENT_BREAKAWAY` здесь не выставлен), поэтому дерево процессов
        // самого Core остаётся в job и по-прежнему умирает вместе с ним.
        limits.BasicLimitInformation.LimitFlags =
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_BREAKAWAY_OK;
        if let Some(memory) = memory_bytes {
            limits.BasicLimitInformation.LimitFlags |= JOB_OBJECT_LIMIT_PROCESS_MEMORY;
            limits.ProcessMemoryLimit = memory as usize;
        }
        let configured = unsafe {
            SetInformationJobObject(
                handle,
                JobObjectExtendedLimitInformation,
                (&mut limits as *mut JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if configured == 0 {
            unsafe { CloseHandle(handle) };
            return Err(io::Error::last_os_error());
        }
        if let Some(percent) = cpu_percent {
            let mut cpu = JOBOBJECT_CPU_RATE_CONTROL_INFORMATION {
                ControlFlags: JOB_OBJECT_CPU_RATE_CONTROL_ENABLE
                    | JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP,
                Anonymous: JOBOBJECT_CPU_RATE_CONTROL_INFORMATION_0 {
                    CpuRate: (u32::from(percent) * 100).min(10_000),
                },
            };
            let configured = unsafe {
                SetInformationJobObject(
                    handle,
                    JobObjectCpuRateControlInformation,
                    (&mut cpu as *mut JOBOBJECT_CPU_RATE_CONTROL_INFORMATION).cast(),
                    size_of::<JOBOBJECT_CPU_RATE_CONTROL_INFORMATION>() as u32,
                )
            };
            if configured == 0 {
                unsafe { CloseHandle(handle) };
                return Err(io::Error::last_os_error());
            }
        }
        Ok(Self(handle))
    }

    pub(crate) fn assign(&self, child: &tokio::process::Child) -> io::Result<()> {
        let process = child
            .raw_handle()
            .ok_or_else(|| io::Error::other("core process has no handle"))?;
        if unsafe { AssignProcessToJobObject(self.0, process) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

impl Drop for JobObject {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

/// Protected launch context for one supervisor session.
///
/// The context file lives in a directory whose DACL grants only the owning
/// user, so Core and the shell can read it while another user or another logon
/// session cannot. It is removed when the supervisor stops.
struct SupervisorSession {
    context_path: PathBuf,
    launch_context: LaunchContext,
    _liveness: SupervisorLiveness,
}

impl SupervisorSession {
    fn establish() -> Result<Self, Box<dyn std::error::Error>> {
        use evohime_desktop_ipc::session::{write_launch_context, LaunchContext};
        use evohime_desktop_ipc::windows_security::{
            create_protected_directory, current_logon_session, current_user_sid,
        };

        let user_sid = current_user_sid()?;
        let logon_session = current_logon_session()?;
        let runtime_dir = core_data_dir().join("runtime");
        create_protected_directory(&runtime_dir, &user_sid)?;
        let context_path = runtime_dir.join("session.json");
        // A previous supervisor can leave a context file whose DACL is bound
        // to an old Windows logon session. The single-instance mutex is held
        // before this function runs, so removing that stale file cannot race
        // with a live supervisor and lets the new session self-heal.
        if context_path.exists() {
            fs::remove_file(&context_path)?;
        }

        let mut context = LaunchContext::generate(user_sid, logon_session, now_ms())?;
        context.supervisor_pipe_name = Some(
            evohime_desktop_ipc::session::generate_supervisor_pipe_name()
                .map_err(|error| io::Error::other(error.to_string()))?,
        );
        context.supervisor_secret = Some(
            evohime_desktop_ipc::session::SessionSecret::generate()
                .map_err(|error| io::Error::other(error.to_string()))?,
        );
        context.supervisor_pid = std::process::id();
        context.supervisor_liveness_event = format!(
            "Local\\EvoHime.Supervisor.Liveness.{}",
            context.pipe_name.rsplit('-').next().unwrap_or("session")
        );
        let event_name: Vec<u16> = OsStr::new(&context.supervisor_liveness_event)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let liveness = unsafe { CreateEventW(ptr::null(), 1, 1, event_name.as_ptr()) };
        if liveness.is_null() {
            return Err(io::Error::last_os_error().into());
        }
        if let Err(error) = write_launch_context(&context_path, &context) {
            unsafe { CloseHandle(liveness) };
            return Err(error.into());
        }
        Ok(Self {
            context_path,
            launch_context: context,
            _liveness: SupervisorLiveness(liveness),
        })
    }
}

#[derive(Debug, serde::Deserialize)]
struct SupervisorHandshakeMessage {
    client_id: String,
    client_role: String,
    nonce: String,
    proof: String,
}

/// Authenticated, owner-only Core → supervisor lifecycle endpoint. The
/// command set is deliberately bounded; renderer data never reaches it.
async fn run_supervisor_command_channel(
    context: SupervisorSessionContext,
    logger: std::sync::Arc<SupervisorLogger>,
) -> io::Result<()> {
    use self::analysis_kernel_worker::{KernelWorkerLaunchSpec, KernelWorkerProcess};
    use crate::local_provider::{
        ExternalAgentProcess, LocalAdapterProcess, LocalInferenceProcess, LocalProviderManager,
        LocalQuantizerProcess, ResourceLimits,
    };
    use std::collections::BTreeMap;

    let mut provider_manager = LocalProviderManager::default();
    let mut adapter_processes: BTreeMap<String, LocalAdapterProcess> = BTreeMap::new();
    let mut kernel_processes: BTreeMap<String, KernelWorkerProcess> = BTreeMap::new();
    let mut external_processes: BTreeMap<String, ExternalAgentProcess> = BTreeMap::new();
    let mut quantizer_processes: BTreeMap<String, LocalQuantizerProcess> = BTreeMap::new();
    let mut inference_processes: BTreeMap<String, LocalInferenceProcess> = BTreeMap::new();
    let mut supervisor_context = context.launch_context.clone();
    supervisor_context.secret = context
        .launch_context
        .supervisor_secret
        .clone()
        .ok_or_else(|| io::Error::other("supervisor_secret_unavailable"))?;
    let mut verifier = evohime_desktop_ipc::session::HandshakeVerifier::new(
        supervisor_context,
        evohime_desktop_ipc::session::DEFAULT_NONCE_TTL_MS,
    )
    .map_err(|error| io::Error::other(error.to_string()))?;
    let user_sid = evohime_desktop_ipc::windows_security::current_user_sid()?;
    let logon_session = evohime_desktop_ipc::windows_security::current_logon_session()?;
    loop {
        let mut security =
            evohime_desktop_ipc::windows_security::PipeSecurity::owner_only(&user_sid)?;
        let server = unsafe {
            ServerOptions::new()
                .create_with_security_attributes_raw(context.pipe_name(), security.as_raw())
        }?;
        server.connect().await?;
        let mut channel = BufReader::new(server);
        let nonce = verifier
            .issue_nonce(now_ms())
            .map_err(|error| io::Error::other(error.to_string()))?;
        let nonce_message = serde_json::to_vec(&json!({
            "nonce": nonce.value,
            "expires_at_ms": nonce.expires_at_ms
        }))
        .map_err(|error| io::Error::other(format!("serialize supervisor nonce: {error}")))?;
        channel.get_mut().write_all(&nonce_message).await?;
        channel.get_mut().write_all(b"\n").await?;
        let mut line = Vec::new();
        if channel.read_until(b'\n', &mut line).await? > 16 * 1024 {
            continue;
        }
        let message: SupervisorHandshakeMessage = match serde_json::from_slice(&line) {
            Ok(message) => message,
            Err(_) => continue,
        };
        let request = evohime_desktop_ipc::session::HandshakeRequest {
            protocol_major: 1,
            client_id: message.client_id,
            client_role: message.client_role,
            nonce: message.nonce,
            proof: message.proof,
            capabilities: vec!["local-provider-lifecycle".into()],
            peer: evohime_desktop_ipc::session::PeerIdentity {
                user_sid: user_sid.clone(),
                logon_session: logon_session.clone(),
            },
        };
        if let Err(error) = verifier.verify_with_allowed_roles(&request, now_ms(), &["core"]) {
            let _ = logger.write(
                "supervisor.command_auth_failed",
                json!({"reason": error.to_string()}),
            );
            continue;
        }
        channel
            .get_mut()
            .write_all(b"{\"authenticated\":true}\n")
            .await?;
        let mut command = Vec::new();
        if channel.read_until(b'\n', &mut command).await? == 0 {
            continue;
        }
        let value: serde_json::Value = match serde_json::from_slice(&command) {
            Ok(value) => value,
            Err(_) => continue,
        };
        let op = value
            .get("op")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        let response = match op {
            "adaptation_quantize_start" => {
                let job_id = value.get("job_id").and_then(|v| v.as_str()).unwrap_or("");
                let relative = value
                    .get("source_relative_path")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let source_hash = value
                    .get("source_sha256")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let source_size = value
                    .get("source_size_bytes")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0);
                let target = value.get("target").and_then(|v| v.as_str()).unwrap_or("");
                let threads = value
                    .get("threads")
                    .and_then(|v| v.as_u64())
                    .and_then(|n| u16::try_from(n).ok())
                    .unwrap_or(0);
                if quantizer_processes.contains_key(job_id) {
                    json!({"accepted":true,"job_id":job_id,"state":"running","idempotent_replay":true})
                } else if !quantizer_processes.is_empty()
                    || !adapter_processes.is_empty()
                    || !inference_processes.is_empty()
                {
                    json!({"accepted":false,"reason":"capacity_or_duplicate"})
                } else {
                    let data_root = core_data_dir();
                    match crate::local_provider::spawn_pinned_quantizer(
                        crate::local_provider::PinnedQuantizerRequest {
                            data_root: &data_root,
                            job_id,
                            source_relative_path: Path::new(relative),
                            expected_source_sha256: source_hash,
                            expected_source_size: source_size,
                            target,
                            threads,
                            memory_limit_bytes: value
                                .get("memory_limit_bytes")
                                .and_then(|v| v.as_u64())
                                .unwrap_or(0),
                            cpu_limit_percent: value
                                .get("cpu_limit_percent")
                                .and_then(|v| v.as_u64())
                                .and_then(|n| u8::try_from(n).ok())
                                .unwrap_or(0),
                            max_output_bytes: value
                                .get("max_output_bytes")
                                .and_then(|v| v.as_u64())
                                .unwrap_or(0),
                        },
                    )
                    .await
                    {
                        Ok(process) => {
                            quantizer_processes.insert(job_id.to_owned(), process);
                            json!({"accepted":true,"job_id":job_id,"state":"running"})
                        }
                        Err(error) => {
                            json!({"accepted":false,"reason":format!("{error:?}").to_ascii_lowercase()})
                        }
                    }
                }
            }
            "adaptation_quantize_poll" => {
                let job_id = value.get("job_id").and_then(|v| v.as_str()).unwrap_or("");
                match quantizer_processes.get_mut(job_id) {
                    Some(process) => match process.poll().await {
                        Ok(Some(result)) => {
                            quantizer_processes.remove(job_id);
                            json!({"accepted":true,"state":"completed","output_relative_path":result.output_relative_path,"output_sha256":result.output_sha256,"output_size_bytes":result.output_size_bytes})
                        }
                        Ok(None) => json!({"accepted":true,"state":"running"}),
                        Err(error) => {
                            quantizer_processes.remove(job_id);
                            json!({"accepted":false,"state":"failed","reason":format!("{error:?}").to_ascii_lowercase()})
                        }
                    },
                    None => json!({"accepted":false,"reason":"job_not_running"}),
                }
            }
            "adaptation_quantize_cancel" => {
                let job_id = value.get("job_id").and_then(|v| v.as_str()).unwrap_or("");
                match quantizer_processes.remove(job_id) {
                    Some(mut process) => match process.cancel().await {
                        Ok(()) => json!({"accepted":true,"state":"cancelled"}),
                        Err(error) => {
                            json!({"accepted":false,"reason":format!("{error:?}").to_ascii_lowercase()})
                        }
                    },
                    None => json!({"accepted":false,"reason":"job_not_running"}),
                }
            }
            "adaptation_runtime_start" => {
                let job_id = value.get("job_id").and_then(|v| v.as_str()).unwrap_or("");
                let relative = value
                    .get("model_relative_path")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let model_hash = value
                    .get("model_sha256")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let model_size = value
                    .get("model_size_bytes")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0);
                let threads = value
                    .get("threads")
                    .and_then(|v| v.as_u64())
                    .and_then(|n| u16::try_from(n).ok())
                    .unwrap_or(0);
                if inference_processes.contains_key(job_id) {
                    json!({"accepted":true,"job_id":job_id,"state":"loading","idempotent_replay":true})
                } else if !inference_processes.is_empty()
                    || !adapter_processes.is_empty()
                    || !quantizer_processes.is_empty()
                {
                    json!({"accepted":false,"reason":"runtime_capacity_reached"})
                } else {
                    let data_root = core_data_dir();
                    match crate::local_provider::spawn_pinned_inference(
                        crate::local_provider::PinnedInferenceRequest {
                            data_root: &data_root,
                            job_id,
                            model_relative_path: Path::new(relative),
                            expected_model_sha256: model_hash,
                            expected_model_size: model_size,
                            threads,
                            memory_limit_bytes: value
                                .get("memory_limit_bytes")
                                .and_then(|v| v.as_u64())
                                .unwrap_or(0),
                            cpu_limit_percent: value
                                .get("cpu_limit_percent")
                                .and_then(|v| v.as_u64())
                                .and_then(|n| u8::try_from(n).ok())
                                .unwrap_or(0),
                        },
                    )
                    .await
                    {
                        Ok(process) => {
                            inference_processes.insert(job_id.to_owned(), process);
                            json!({"accepted":true,"job_id":job_id,"state":"loading"})
                        }
                        Err(error) => {
                            json!({"accepted":false,"reason":format!("{error:?}").to_ascii_lowercase()})
                        }
                    }
                }
            }
            "adaptation_runtime_probe" => {
                let job_id = value.get("job_id").and_then(|v| v.as_str()).unwrap_or("");
                match inference_processes.get_mut(job_id) {
                    Some(process) => match process.probe().await {
                        Ok(Some(port)) => {
                            json!({"accepted":true,"state":"ready","port":port,"model_alias":process.model_alias()})
                        }
                        Ok(None) => json!({"accepted":true,"state":"loading"}),
                        Err(error) => {
                            inference_processes.remove(job_id);
                            json!({"accepted":false,"state":"failed","reason":format!("{error:?}").to_ascii_lowercase()})
                        }
                    },
                    None => json!({"accepted":false,"reason":"job_not_running"}),
                }
            }
            "adaptation_runtime_stop" => {
                let job_id = value.get("job_id").and_then(|v| v.as_str()).unwrap_or("");
                match inference_processes.remove(job_id) {
                    Some(mut process) => match process.stop().await {
                        Ok(()) => json!({"accepted":true,"state":"stopped"}),
                        Err(error) => {
                            json!({"accepted":false,"reason":format!("{error:?}").to_ascii_lowercase()})
                        }
                    },
                    None => json!({"accepted":false,"reason":"job_not_running"}),
                }
            }
            "external_agent_start" => {
                let run_id = value.get("run_id").and_then(|v| v.as_str()).unwrap_or("");
                let executable_ref = value
                    .get("executable_ref")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                if run_id.is_empty()
                    || executable_ref.is_empty()
                    || external_processes.contains_key(run_id)
                {
                    json!({"accepted":false,"reason":"invalid_request"})
                } else {
                    match ExternalAgentProcess::spawn(executable_ref, run_id).await {
                        Ok(process) => {
                            external_processes.insert(run_id.into(), process);
                            let _ = logger.write(
                                "supervisor.external_agent_started",
                                json!({"run_id":run_id,"executable_ref":executable_ref}),
                            );
                            json!({"accepted":true,"run_id":run_id})
                        }
                        Err(error) => {
                            json!({"accepted":false,"reason":format!("{error:?}").to_ascii_lowercase()})
                        }
                    }
                }
            }
            "external_agent_cancel" => {
                let run_id = value.get("run_id").and_then(|v| v.as_str()).unwrap_or("");
                match external_processes.remove(run_id) {
                    Some(mut process) => {
                        process.stop().await;
                        json!({"accepted":true,"run_id":run_id})
                    }
                    None => json!({"accepted":false,"reason":"run_not_found"}),
                }
            }
            "external_agent_probe" => json!({"accepted":true,"processes":external_processes.len()}),
            "kernel_launch" => {
                let kernel_id = value
                    .get("kernel_id")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("");
                let package_manifest_hash = value
                    .get("package_manifest_hash")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("");
                if kernel_id.is_empty()
                    || kernel_id.len() > 128
                    || kernel_processes.contains_key(kernel_id)
                {
                    json!({"accepted": false, "reason": "invalid_request"})
                } else {
                    let spec = KernelWorkerLaunchSpec {
                        runtime_version: "trusted-local-1".into(),
                        package_manifest_hash: package_manifest_hash.into(),
                    };
                    match std::env::current_exe()
                        .map_err(io::Error::other)
                        .and_then(|path| KernelWorkerProcess::spawn(path, spec))
                    {
                        Ok(process) => {
                            let child_id = process.child_id();
                            kernel_processes.insert(kernel_id.to_owned(), process);
                            let _ = logger.write(
                                "supervisor.analysis_kernel_started",
                                json!({"kernel_id": kernel_id, "child_id": child_id}),
                            );
                            json!({"accepted": true, "child_id": child_id})
                        }
                        Err(error) => {
                            json!({"accepted": false, "reason": "process_start_failed", "error": error.to_string()})
                        }
                    }
                }
            }
            "kernel_execute" => {
                let kernel_id = value
                    .get("kernel_id")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("");
                let request = value
                    .get("request")
                    .cloned()
                    .unwrap_or(serde_json::Value::Null);
                let request = match serde_json::to_vec(&request) {
                    Ok(bytes) if bytes.len() <= 16 * 1024 => bytes,
                    _ => Vec::new(),
                };
                if request.is_empty() || kernel_id.is_empty() {
                    json!({"accepted": false, "reason": "invalid_request"})
                } else if let Some(process) = kernel_processes.get_mut(kernel_id) {
                    match process.request(&request).await {
                        Ok(response) => {
                            match serde_json::from_slice::<serde_json::Value>(&response) {
                                Ok(value) => json!({"accepted": true, "response": value}),
                                Err(_) => {
                                    json!({"accepted": false, "reason": "invalid_worker_response"})
                                }
                            }
                        }
                        Err(_) => json!({"accepted": false, "reason": "worker_unavailable"}),
                    }
                } else {
                    json!({"accepted": false, "reason": "kernel_not_running"})
                }
            }
            "kernel_stop" => {
                let kernel_id = value
                    .get("kernel_id")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("");
                match kernel_processes.remove(kernel_id) {
                    Some(process) => {
                        let _ = process.stop().await;
                        let _ = logger.write(
                            "supervisor.analysis_kernel_stopped",
                            json!({"kernel_id": kernel_id}),
                        );
                        json!({"accepted": true})
                    }
                    None => json!({"accepted": false, "reason": "kernel_not_running"}),
                }
            }
            "launch" => {
                let model_id = value
                    .get("model_id")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("");
                let request_id = value
                    .get("request_id")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("");
                if model_id.len() > 128
                    || request_id.len() > 128
                    || model_id.trim().is_empty()
                    || request_id.trim().is_empty()
                {
                    json!({"accepted": false, "reason": "invalid_request"})
                } else if !quantizer_processes.is_empty() || !inference_processes.is_empty() {
                    json!({"accepted": false, "reason": "adaptation_resource_busy"})
                } else if adapter_processes.contains_key(model_id) {
                    json!({"accepted": false, "reason": "already_running"})
                } else {
                    match provider_manager.launch(
                        model_id,
                        request_id,
                        now_ms(),
                        &[],
                        ResourceLimits::default(),
                    ) {
                        Ok((grant, _health)) => match LocalAdapterProcess::spawn_with_limits(
                            model_id,
                            grant.port,
                            ResourceLimits::default(),
                        )
                        .await
                        {
                            Ok(process) => {
                                adapter_processes.insert(model_id.to_owned(), process);
                                let _ = logger.write(
                                    "supervisor.local_provider_started",
                                    json!({"model_id": model_id, "port": grant.port}),
                                );
                                json!({"accepted": true, "request_id": grant.request_id, "expires_at_ms": grant.expires_at_ms, "port": grant.port, "token": grant.token})
                            }
                            Err(_) => {
                                let _ = provider_manager.stop(model_id, request_id, now_ms());
                                json!({"accepted": false, "reason": "process_start_failed"})
                            }
                        },
                        Err(error) => {
                            json!({"accepted": false, "reason": format!("{error:?}").to_ascii_lowercase()})
                        }
                    }
                }
            }
            "stop" => {
                let model_id = value
                    .get("model_id")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("");
                let request_id = value
                    .get("request_id")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("");
                let manager_result = provider_manager.stop(model_id, request_id, now_ms());
                if let Some(mut process) = adapter_processes.remove(model_id) {
                    let _ = process.stop().await;
                }
                match manager_result {
                    Ok(_) => {
                        let _ = logger.write(
                            "supervisor.local_provider_stopped",
                            json!({"model_id": model_id}),
                        );
                        json!({"accepted": true})
                    }
                    Err(error) => {
                        json!({"accepted": false, "reason": format!("{error:?}").to_ascii_lowercase()})
                    }
                }
            }
            "probe" => {
                let model_id = value
                    .get("model_id")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("");
                if model_id.is_empty() || model_id.len() > 128 {
                    json!({"accepted": false, "reason": "invalid_request"})
                } else {
                    let healthy = if let Some(process) = adapter_processes.get_mut(model_id) {
                        provider_manager.is_running(model_id)
                            && process.probe(model_id).await.is_ok()
                    } else {
                        false
                    };
                    json!({"accepted": healthy, "healthy": healthy, "model_id": model_id, "processes": adapter_processes.len(), "reason": if healthy { "" } else { "runtime_not_ready" }})
                }
            }
            _ => json!({"accepted": false, "reason": "unsupported_command"}),
        };
        let response = serde_json::to_vec(&response)
            .map_err(|error| io::Error::other(format!("serialize supervisor response: {error}")))?;
        channel.get_mut().write_all(&response).await?;
        channel.get_mut().write_all(b"\n").await?;
    }
}

const AMBIENT_CONTROL_FILE_NAME: &str = "ambient-control.json";
const LISTENER_POLL_INTERVAL: StdDuration = StdDuration::from_secs(1);

fn listener_enabled_in_data_dir(data_dir: &Path) -> bool {
    let Ok(bytes) = fs::read(data_dir.join(AMBIENT_CONTROL_FILE_NAME)) else {
        return false;
    };
    serde_json::from_slice::<serde_json::Value>(&bytes)
        .ok()
        .and_then(|value| value.get("enabled").and_then(serde_json::Value::as_bool))
        .unwrap_or(false)
}

/// Listener is deliberately outside the Core generation Job Object. Its own
/// bounded job lets it survive a Core crash while still guaranteeing cleanup
/// when this supervisor task ends.
async fn run_listener_supervision(
    listener_exe: PathBuf,
    pipe_name: String,
    context_path: PathBuf,
    logger: std::sync::Arc<SupervisorLogger>,
) {
    let max_restarts = std::env::var("EVOHIME_LISTENER_MAX_RESTARTS")
        .ok()
        .and_then(|value| value.parse::<u32>().ok())
        .unwrap_or(3);
    let data_dir = core_data_dir();
    let mut restarts = 0;
    loop {
        while !listener_enabled_in_data_dir(&data_dir) {
            restarts = 0;
            tokio::time::sleep(LISTENER_POLL_INTERVAL).await;
        }
        let job = match JobObject::create_with_limits(Some(LISTENER_MEMORY_LIMIT_BYTES), Some(20)) {
            Ok(job) => job,
            Err(error) => {
                let _ = logger.write("listener.job_failed", json!({"error": error.to_string()}));
                return;
            }
        };
        let mut command = Command::new(&listener_exe);
        command
            .creation_flags(CREATE_NO_WINDOW)
            .kill_on_drop(true)
            .env("EVOHIME_LISTENER_PIPE", &pipe_name)
            .env("EVOHIME_LAUNCH_CONTEXT", &context_path);
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                let _ = logger.write("listener.spawn_failed", json!({"error": error.to_string()}));
                return;
            }
        };
        if let Err(error) = job.assign(&child) {
            let _ = logger.write(
                "listener.job_assign_failed",
                json!({"error": error.to_string()}),
            );
            let _ = child.kill().await;
            return;
        }
        let _ = logger.write("listener.spawned", json!({"restart": restarts}));
        let mut disabled_by_user = false;
        let status = loop {
            tokio::select! {
                status = child.wait() => break status,
                _ = tokio::time::sleep(LISTENER_POLL_INTERVAL) => {
                    if !listener_enabled_in_data_dir(&data_dir) {
                        disabled_by_user = true;
                        // Give the listener a brief window to report Stopped to Core.
                        tokio::time::sleep(StdDuration::from_millis(500)).await;
                        let _ = child.kill().await;
                        break child.wait().await;
                    }
                }
            }
        };
        drop(job);
        let _ = logger.write(
            "listener.exit",
            json!({"status": status.ok().and_then(|s| s.code()), "disabled": disabled_by_user}),
        );
        if disabled_by_user {
            restarts = 0;
            continue;
        }
        if restarts >= max_restarts {
            let _ = logger.write(
                "listener.restart_budget_exhausted",
                json!({"max_restarts": max_restarts}),
            );
            return;
        }
        restarts += 1;
        tokio::time::sleep(std::time::Duration::from_millis(
            250u64.saturating_mul(2u64.saturating_pow(restarts.min(6))),
        ))
        .await;
    }
}

// The bundled `small` Whisper model is roughly 465 MiB on disk and its
// resident context needs additional memory. The previous 256 MiB cap caused
// Windows to fail-fast the listener while it loaded an otherwise valid engine.
const LISTENER_MEMORY_LIMIT_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// Hive starts only after Core's current generation reports healthy and is
/// restarted when that generation ends. Its own Job Object guarantees cleanup
/// when this supervisor task ends without coupling its lifetime to Core's job.
async fn run_hive_supervision(
    hive_exe: PathBuf,
    context_path: PathBuf,
    logger: std::sync::Arc<SupervisorLogger>,
    mut core_readiness: watch::Receiver<CoreReadiness>,
) {
    let max_restarts = std::env::var("EVOHIME_HIVE_MAX_RESTARTS")
        .ok()
        .and_then(|value| value.parse::<u32>().ok())
        .unwrap_or(3);
    let mut restarts = 0;
    loop {
        let Some(core_generation) = wait_for_core_ready(&mut core_readiness).await else {
            return;
        };
        let job = match JobObject::create() {
            Ok(job) => job,
            Err(error) => {
                let _ = logger.write("hive.job_failed", json!({"error": error.to_string()}));
                return;
            }
        };
        let mut command = Command::new(&hive_exe);
        command
            .creation_flags(CREATE_NO_WINDOW)
            .kill_on_drop(true)
            .env("EVOHIME_LAUNCH_CONTEXT", &context_path);
        for var in [
            "EVOHIME_DATA_DIR",
            "HIVE_API_KEY",
            "HIVE_FALLBACK_API_KEY",
            "HIVE_API_KEYS_JSON",
            "HIVE_FALLBACK_API_KEYS_JSON",
        ] {
            if let Some(value) = std::env::var_os(var) {
                command.env(var, value);
            }
        }
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                let _ = logger.write("hive.spawn_failed", json!({"error": error.to_string()}));
                return;
            }
        };
        if let Err(error) = job.assign(&child) {
            let _ = logger.write(
                "hive.job_assign_failed",
                json!({"error": error.to_string()}),
            );
            let _ = child.kill().await;
            return;
        }
        let _ = logger.write("hive.spawned", json!({"restart": restarts}));
        let mut core_interrupted = false;
        let status = loop {
            tokio::select! {
                status = child.wait() => break status,
                changed = core_readiness.changed() => {
                    let readiness = if changed.is_ok() {
                        *core_readiness.borrow_and_update()
                    } else {
                        core_interrupted = true;
                        let _ = child.kill().await;
                        break child.wait().await;
                    };
                    if !core_readiness_matches(readiness, core_generation) {
                        core_interrupted = true;
                        let _ = child.kill().await;
                        break child.wait().await;
                    }
                }
            }
        };
        drop(job);
        let _ = logger.write(
            "hive.exit",
            json!({"status": status.ok().and_then(|s| s.code())}),
        );
        let current_readiness = *core_readiness.borrow();
        if core_interrupted || !core_readiness_matches(current_readiness, core_generation) {
            let _ = logger.write(
                "hive.waiting_for_core",
                json!({"generation": current_readiness.generation}),
            );
            continue;
        }
        if restarts >= max_restarts {
            let _ = logger.write(
                "hive.restart_budget_exhausted",
                json!({"max_restarts": max_restarts}),
            );
            return;
        }
        restarts += 1;
        tokio::time::sleep(std::time::Duration::from_millis(
            250u64.saturating_mul(2u64.saturating_pow(restarts.min(6))),
        ))
        .await;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CoreReadiness {
    generation: u64,
    ready: bool,
}

struct CoreReadinessPublisher<'a> {
    generation: u64,
    sender: &'a watch::Sender<CoreReadiness>,
}

impl CoreReadinessPublisher<'_> {
    fn mark_ready(&self) {
        self.sender.send_replace(CoreReadiness {
            generation: self.generation,
            ready: true,
        });
    }
}

fn core_readiness_matches(readiness: CoreReadiness, generation: u64) -> bool {
    readiness.ready && readiness.generation == generation
}

async fn wait_for_core_ready(readiness: &mut watch::Receiver<CoreReadiness>) -> Option<u64> {
    loop {
        let current = *readiness.borrow_and_update();
        if readiness.has_changed().is_err() {
            return None;
        }
        if current.ready {
            return Some(current.generation);
        }
        if readiness.changed().await.is_err() {
            return None;
        }
    }
}

#[derive(Clone)]
struct SupervisorSessionContext {
    launch_context: LaunchContext,
}

impl SupervisorSessionContext {
    fn pipe_name(&self) -> &str {
        self.launch_context
            .supervisor_pipe_name
            .as_deref()
            .unwrap_or("")
    }
}

impl Drop for SupervisorSession {
    fn drop(&mut self) {
        // A stale secret must not outlive the session that issued it.
        let _ = fs::remove_file(&self.context_path);
    }
}

pub async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let _instance = SingleInstance::acquire("Local\\EvoHime.Supervisor")?;
    let logger = std::sync::Arc::new(SupervisorLogger::open()?);
    let state_dir = update_state_dir();
    if std::env::var_os("EVOHIME_POST_UPDATE").is_some() {
        // The transaction worker intentionally keeps transaction.json and its
        // backup alive while this freshly launched shell authenticates with
        // Core. Recovering it here would race the worker and roll back the
        // installation before the health handshake can complete.
        let _ = logger.write(
            "update.recovery_deferred",
            json!({
                "state_dir": state_dir.display().to_string(),
                "reason": "post-update-health"
            }),
        );
    } else {
        match recover_pending_update(&state_dir) {
            Ok(true) => {
                let _ = logger.write(
                    "update.recovered",
                    json!({"state_dir": state_dir.display().to_string()}),
                );
            }
            Ok(false) => {}
            Err(error) => {
                let event = if is_deferred_update_recovery_error(&error) {
                    "update.recovery_deferred"
                } else {
                    "update.recovery_failed"
                };
                let _ = logger.write(
                    event,
                    json!({"state_dir": state_dir.display().to_string(), "error": error.to_string()}),
                );
                if !is_deferred_update_recovery_error(&error) {
                    return Err(error.into());
                }
            }
        }
    }
    let core_exe = normalized_env_path("EVOHIME_CORE_EXE")
        .unwrap_or_else(|| PathBuf::from("evohime-core.exe"));
    // Каталог установки: ядро лежит рядом с сервисными модулями, поэтому
    // родительский каталог core-бинарника служит границей доверия для скана
    // сервисных процессов. Если каталог определить нельзя (относительное имя
    // без родителя), скан сервисов не выполняется.
    let install_dir = core_exe
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .and_then(|dir| fs::canonicalize(dir).ok())
        .map(|dir| {
            let dir_text = dir.as_os_str().to_string_lossy().to_string();
            // `canonicalize` возвращает verbatim-путь `\\?\C:\...`, а
            // `QueryFullProcessImageNameW` — обычный; приводим к одному виду.
            match dir_text.strip_prefix(r"\\?\") {
                Some(stripped) => PathBuf::from(stripped),
                None => dir,
            }
        });

    // One launch context per supervisor session: an unpredictable pipe name, a
    // session secret and the identity the shell must run as. It survives Core
    // restarts so a connected shell keeps its credentials, and it is rotated
    // when this supervisor session ends.
    let session = match SupervisorSession::establish() {
        Ok(session) => {
            let _ = logger.write(
                "session.established",
                json!({"context": session.context_path.display().to_string()}),
            );
            Some(session)
        }
        Err(error) => {
            // Without a context Core falls back to the legacy pipe and reports
            // the connection as unauthenticated instead of refusing to start.
            let _ = logger.write("session.unavailable", json!({"error": error.to_string()}));
            None
        }
    };
    let (core_readiness_tx, core_readiness_rx) = watch::channel(CoreReadiness {
        generation: 0,
        ready: false,
    });
    if let Some(session) = session.as_ref() {
        let context = SupervisorSessionContext {
            launch_context: session.launch_context.clone(),
        };
        let channel_logger = std::sync::Arc::clone(&logger);
        tokio::spawn(async move {
            if let Err(error) = run_supervisor_command_channel(context, channel_logger).await {
                // The Core lifecycle remains owned by the main supervisor loop;
                // a channel failure is logged and does not widen fallback paths.
                eprintln!("supervisor command channel stopped: {error}");
            }
        });
        let listener_exe = normalized_env_path("EVOHIME_LISTENER_EXE")
            .unwrap_or_else(|| PathBuf::from("evohime-listener.exe"));
        let listener_pipe = format!("{}-listener", session.launch_context.pipe_name);
        let listener_context_path = session.context_path.clone();
        let listener_logger = std::sync::Arc::clone(&logger);
        tokio::spawn(async move {
            run_listener_supervision(
                listener_exe,
                listener_pipe,
                listener_context_path,
                listener_logger,
            )
            .await;
        });
        let hive_exe = normalized_env_path("EVOHIME_HIVE_EXE")
            .unwrap_or_else(|| PathBuf::from("evohime-hive-daemon.exe"));
        let hive_context_path = session.context_path.clone();
        let hive_logger = std::sync::Arc::clone(&logger);
        tokio::spawn(async move {
            run_hive_supervision(hive_exe, hive_context_path, hive_logger, core_readiness_rx).await;
        });
    }
    let max_restarts = std::env::var("EVOHIME_CORE_MAX_RESTARTS")
        .ok()
        .and_then(|value| value.parse::<u32>().ok())
        .unwrap_or(3);
    let healthy_uptime = healthy_uptime_threshold();
    let backoff_base = restart_backoff_base();
    let backoff_cap = restart_backoff_cap();
    let mut restarts = 0;
    let mut core_generation = 0_u64;
    let heartbeat_path = core_data_dir().join("core-heartbeat");
    let rotation_journal = core_data_dir()
        .join(evohime_receipts::key_lifecycle::KEY_DIR)
        .join(evohime_receipts::key_lifecycle::JOURNAL_FILE);
    if rotation_journal.exists() {
        match std::fs::read(&rotation_journal).ok().and_then(|bytes| {
            serde_json::from_slice::<evohime_receipts::key_lifecycle::RotationState>(&bytes).ok()
        }) {
            Some(state) => {
                let _ = logger.write(
                    "key.rotation_recovery_detected",
                    json!({"phase": state.phase, "rotation_id": state.rotation_id}),
                );
            }
            None => {
                let _ = logger.write(
                    "key.recovery_required",
                    json!({"error_code":"key.rotation_incomplete"}),
                );
                return Err("invalid receipt rotation journal".into());
            }
        }
    }

    // In-memory bounded scheduler/schedule contracts for this supervisor process's
    // lifetime (no persistence backing yet). They mirror the real spawn/health/exit
    // lifecycle of the core process; the restart decision below still owns
    // `max_restarts`, the contracts only report their own bounded view of it.
    let watchdog_max_attempts = max_restarts
        .saturating_add(2)
        .min(crate::schedule_contract::MAX_ATTEMPTS);
    let mut runtime = SupervisorRuntime::new(
        "evohime-core",
        "evohime-core-watchdog",
        "evohime-supervisor",
        CORE_STARTUP_LEASE_TTL,
        watchdog_max_attempts,
    )
    .map_err(|error| -> Box<dyn std::error::Error> { Box::new(error) })?;

    // In-memory пул сервисных модулей на время жизни процесса supervisor —
    // тот же уровень хранения, что и у `SupervisorRuntime` выше.
    let mut service_pool = ServicePool::new();

    loop {
        core_generation = core_generation.saturating_add(1);
        core_readiness_tx.send_replace(CoreReadiness {
            generation: core_generation,
            ready: false,
        });
        let _ = logger.write(
            "core.spawn",
            json!({"restart": restarts, "generation": core_generation}),
        );
        let generation_started = SystemTime::now();
        match runtime.start_generation(now_ms()) {
            Ok(events) => log_runtime_events(&logger, &events),
            Err(error) => {
                let _ = logger.write("runtime.error", json!({"error": error.to_string()}));
            }
        }
        let job = JobObject::create()?;
        let mut command = Command::new(&core_exe);
        command.creation_flags(CREATE_NO_WINDOW).kill_on_drop(true);
        let browser_backend = core_exe.parent().map(|parent| parent.join("EvoHime.exe"));
        if let Some(browser_backend) = browser_backend.filter(|path| path.is_file()) {
            command.env("EVOHIME_BROWSER_BACKEND_EXE", browser_backend);
        }
        if let Some(session) = session.as_ref() {
            command.env("EVOHIME_LAUNCH_CONTEXT", &session.context_path);
        }
        let mut child = command.spawn()?;
        job.assign(&child)?;
        let _ = logger.write(
            "core.spawned",
            json!({"generation": core_generation, "pid": child.id()}),
        );
        let readiness_publisher = CoreReadinessPublisher {
            generation: core_generation,
            sender: &core_readiness_tx,
        };
        let status = wait_for_core(
            &mut child,
            &heartbeat_path,
            &logger,
            &mut runtime,
            install_dir.as_deref(),
            &mut service_pool,
            &readiness_publisher,
        )
        .await?;
        core_readiness_tx.send_replace(CoreReadiness {
            generation: core_generation,
            ready: false,
        });
        let _ = logger.write(
            "core.exit",
            json!({"success": status.success(), "code": status.code()}),
        );
        match runtime.complete_generation(
            now_ms(),
            status.success(),
            format!("exit code {:?}", status.code()),
        ) {
            Ok(outcome) => log_runtime_events(&logger, &outcome.events),
            Err(error) => {
                let _ = logger.write("runtime.error", json!({"error": error.to_string()}));
            }
        }
        let healthy = generation_started
            .elapsed()
            .map(|elapsed| elapsed >= healthy_uptime)
            .unwrap_or(false);
        if should_reset_restart_budget(status.success(), healthy) {
            let previous_restarts = restarts;
            restarts = 0;
            let _ = logger.write(
                "core.restart_budget_reset",
                json!({
                    "reason": "healthy_generation_uptime",
                    "previous_restarts": previous_restarts,
                    "healthy_uptime_ms": healthy_uptime.as_millis()
                }),
            );
        }
        if status.success() || restarts >= max_restarts {
            return Ok(());
        }
        restarts += 1;
        let delay = restart_backoff(restarts, backoff_base, backoff_cap, now_ms());
        let _ = logger.write(
            "core.restart",
            json!({"restart": restarts, "backoff_ms": delay.as_millis()}),
        );
        sleep(delay).await;
    }
}

fn should_reset_restart_budget(success: bool, healthy: bool) -> bool {
    !success && healthy
}

fn healthy_uptime_threshold() -> StdDuration {
    let seconds = std::env::var("EVOHIME_CORE_HEALTHY_UPTIME_SECS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(600)
        .clamp(1, 86_400);
    StdDuration::from_secs(seconds)
}

fn restart_backoff_base() -> StdDuration {
    let millis = std::env::var("EVOHIME_CORE_RESTART_BACKOFF_BASE_MS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(250)
        .clamp(1, 10_000);
    StdDuration::from_millis(millis)
}

fn restart_backoff_cap() -> StdDuration {
    let millis = std::env::var("EVOHIME_CORE_RESTART_BACKOFF_MAX_MS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(30_000)
        .clamp(1, 300_000);
    StdDuration::from_millis(millis)
}

fn restart_backoff(restart: u32, base: StdDuration, cap: StdDuration, entropy: u64) -> Duration {
    let exponent = restart.saturating_sub(1).min(20);
    let exponential_ms = base
        .as_millis()
        .saturating_mul(1u128 << exponent)
        .min(cap.as_millis());
    let jitter_bound = (base.as_millis() / 2).max(1);
    let jitter_ms = u128::from(entropy) % (jitter_bound + 1);
    let delay_ms = exponential_ms
        .saturating_add(jitter_ms)
        .min(cap.as_millis())
        .max(1);
    Duration::from_millis(delay_ms as u64)
}

fn core_data_dir() -> PathBuf {
    normalized_env_path("EVOHIME_DATA_DIR")
        .or_else(|| {
            std::env::var_os("LOCALAPPDATA")
                .map(PathBuf::from)
                .map(|path| path.join("EvoHime"))
        })
        .unwrap_or_else(|| PathBuf::from(".evohime"))
}

fn normalized_env_path(name: &str) -> Option<PathBuf> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

fn heartbeat_is_stale(path: &Path, max_age: StdDuration) -> bool {
    let modified = fs::metadata(path).and_then(|metadata| metadata.modified());
    modified
        .map(|time| SystemTime::now().duration_since(time).unwrap_or_default() > max_age)
        .unwrap_or(true)
}

fn heartbeat_is_current_generation(path: &Path, generation_started_at: SystemTime) -> bool {
    fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .map(|modified| modified >= generation_started_at)
        .unwrap_or(false)
}

fn heartbeat_is_stale_for_generation(
    path: &Path,
    generation_started_at: SystemTime,
    max_age: StdDuration,
) -> bool {
    if !heartbeat_is_current_generation(path, generation_started_at) {
        return true;
    }
    heartbeat_is_stale(path, max_age)
}

/// Сколько тиков (по одной секунде) между сканами сервисных процессов
/// в тиковом цикле supervisor.
const SERVICE_SCAN_INTERVAL_TICKS: u32 = 5;

/// Длина буфера для полного пути образа процесса
/// (`QueryFullProcessImageNameW`).
const PROCESS_IMAGE_PATH_LEN: usize = 1024;

/// Снимок одного процесса из Toolhelp-перечисления.
struct ProcessImageSnapshot {
    pid: u32,
    image_name: String,
}

/// Перечисляет процессы системы по имени образа через Toolhelp32-снимок.
/// Ошибка снимка (например, при конкурентном создании процессов) даёт пустой
/// список: скан повторится на следующем тике.
fn enumerate_process_images() -> Vec<ProcessImageSnapshot> {
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return Vec::new();
    }
    let mut processes = Vec::new();
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        cntUsage: 0,
        th32ProcessID: 0,
        th32DefaultHeapID: 0,
        th32ModuleID: 0,
        cntThreads: 0,
        th32ParentProcessID: 0,
        pcPriClassBase: 0,
        dwFlags: 0,
        szExeFile: [0; 260],
    };
    if unsafe { Process32FirstW(snapshot, &mut entry) } != 0 {
        loop {
            let name_len = entry
                .szExeFile
                .iter()
                .position(|unit| *unit == 0)
                .unwrap_or(entry.szExeFile.len());
            let image_name = String::from_utf16_lossy(&entry.szExeFile[..name_len]);
            if !image_name.is_empty() {
                processes.push(ProcessImageSnapshot {
                    pid: entry.th32ProcessID,
                    image_name,
                });
            }
            if unsafe { Process32NextW(snapshot, &mut entry) } == 0 {
                break;
            }
        }
    }
    unsafe { CloseHandle(snapshot) };
    processes
}

/// Складывает `FILETIME` в u64 (100-наносекундные интервалы с 1601-01-01).
fn filetime_as_u64(filetime: &FILETIME) -> u64 {
    (u64::from(filetime.dwHighDateTime) << 32) | u64::from(filetime.dwLowDateTime)
}

/// Переводит 100-наносекундные интервалы Windows-эпохи (1601-01-01) в
/// миллисекунды Unix-epoch; интервалы до 1970 года дают 0.
fn filetime_to_unix_ms(filetime: u64) -> u64 {
    const WINDOWS_EPOCH_OFFSET_100NS: u64 = 11_644_473_600_000_000;
    filetime.saturating_sub(WINDOWS_EPOCH_OFFSET_100NS.saturating_mul(10_000)) / 10_000
}

/// Момент старта процесса `pid` (мс Unix-epoch) и полный путь его образа
/// (`OpenProcess` + `GetProcessTimes` + `QueryFullProcessImageNameW`).
/// `None`, если процесс уже завершился или недоступен для запроса.
fn process_start_and_image(pid: u32) -> Option<(u64, PathBuf)> {
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return None;
    }
    let info = (|| {
        let mut creation = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let mut exit = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let mut kernel = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let mut user = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let times_ok =
            unsafe { GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user) };
        if times_ok == 0 {
            return None;
        }
        let start_ms = filetime_to_unix_ms(filetime_as_u64(&creation));
        let mut path_buffer = [0u16; PROCESS_IMAGE_PATH_LEN];
        let mut path_len = path_buffer.len() as u32;
        let path_ok = unsafe {
            QueryFullProcessImageNameW(handle, 0, path_buffer.as_mut_ptr(), &mut path_len)
        };
        if path_ok == 0 || path_len == 0 {
            return None;
        }
        let image_path = PathBuf::from(String::from_utf16_lossy(&path_buffer[..path_len as usize]));
        Some((start_ms, image_path))
    })();
    unsafe { CloseHandle(handle) };
    info
}

/// Мягко останавливает один процесс сервисного модуля: `TerminateProcess`
/// строго для этого pid. `false` означает, что процесс уже завершился сам или
/// недоступен — штатный исход, ядро само разрулит последующий рестарт.
fn terminate_process_id(pid: u32) -> bool {
    use windows_sys::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};
    let handle = unsafe { OpenProcess(PROCESS_TERMINATE, 0, pid) };
    if handle.is_null() {
        return false;
    }
    let terminated = unsafe { TerminateProcess(handle, 0) } != 0;
    unsafe { CloseHandle(handle) };
    terminated
}

/// Проверяет, что путь лежит внутри каталога (без учёта регистра, как пути
/// Windows). Защищает от остановки одноимённого сервисного бинарника вне
/// каталога установки.
fn path_is_within(path: &Path, dir: &Path) -> bool {
    let path_text = path.to_string_lossy().to_ascii_lowercase();
    let dir_text = dir.to_string_lossy().to_ascii_lowercase();
    match path_text.strip_prefix(dir_text.trim_end_matches('\\')) {
        Some(rest) => rest.is_empty() || rest.starts_with('\\'),
        None => false,
    }
}

/// Один проход наблюдения за сервисными модулями в каталоге установки.
///
/// Для каждого живого процесса, чей образ входит в белый список
/// `is_service_module_executable`, пул регистрирует сервис и отражает его
/// состояние. Если бинарник на диске новее момента старта процесса
/// (прерванное обновление: файл заменён, а процесс продолжает работать со
/// старой версией), выполняется точечный hot-restart: пул переводит сервис в
/// `Restarting`, затем останавливается строго этот pid. Ядро после смерти
/// дочернего процесса лениво перезапустит сервис уже с новым бинарником;
/// последующие сканы увидят новый процесс и снова пометят сервис `Running`.
/// За один скан перезапускается не более одного сервиса — никакой массовой
/// зачистки не предусмотрено.
fn scan_service_pool(install_dir: &Path, pool: &mut ServicePool) -> Vec<TickEvent> {
    for snapshot in enumerate_process_images() {
        if !is_service_module_executable(&snapshot.image_name) {
            continue;
        }
        let Some((process_start_ms, image_path)) = process_start_and_image(snapshot.pid) else {
            continue;
        };
        // Повторная проверка фактического образа уже открытого процесса
        // защищает от гонки переиспользования pid: между Toolhelp-снимком и
        // OpenProcess имя образа могло достаться чужому процессу.
        let Some(actual_name) = image_path.file_name().and_then(OsStr::to_str) else {
            continue;
        };
        if !is_service_module_executable(actual_name) || !path_is_within(&image_path, install_dir) {
            continue;
        }
        let Some(exe_mtime_ms) = fs::metadata(&image_path)
            .ok()
            .and_then(|meta| meta.modified().ok())
            .and_then(|modified| modified.duration_since(UNIX_EPOCH).ok())
            .map(|duration| duration.as_millis() as u64)
        else {
            continue;
        };
        if let Some(service_id) = pool.observe_service_process(
            &snapshot.image_name,
            snapshot.pid,
            image_path,
            exe_mtime_ms,
            process_start_ms,
        ) {
            terminate_process_id(snapshot.pid);
            return vec![TickEvent::ServiceHotRestart {
                service_id,
                pid: snapshot.pid,
            }];
        }
    }
    Vec::new()
}

async fn wait_for_core(
    child: &mut tokio::process::Child,
    heartbeat_path: &Path,
    logger: &SupervisorLogger,
    runtime: &mut SupervisorRuntime,
    install_dir: Option<&Path>,
    service_pool: &mut ServicePool,
    readiness_publisher: &CoreReadinessPublisher<'_>,
) -> io::Result<std::process::ExitStatus> {
    let mut heartbeat_seen = false;
    let started = tokio::time::Instant::now();
    let mut stale_since: Option<tokio::time::Instant> = None;
    let generation_started_at = SystemTime::now();
    let mut tick: u32 = 0;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        let heartbeat_fresh = !heartbeat_is_stale_for_generation(
            heartbeat_path,
            generation_started_at,
            CORE_HEARTBEAT_STALE_AFTER,
        );
        let first_heartbeat = heartbeat_fresh && !heartbeat_seen;
        heartbeat_seen |= heartbeat_fresh;
        update_stale_since(
            &mut stale_since,
            heartbeat_seen,
            heartbeat_fresh,
            tokio::time::Instant::now(),
        );
        if first_heartbeat {
            readiness_publisher.mark_ready();
        }
        match runtime.observe_tick(now_ms(), heartbeat_fresh) {
            Ok(events) => log_runtime_events(logger, &events),
            Err(error) => {
                let _ = logger.write("runtime.error", json!({"error": error.to_string()}));
            }
        }
        let elapsed = started.elapsed();
        let health_elapsed = stale_since.map_or(elapsed, |since| since.elapsed());
        if core_health_timeout_elapsed(health_elapsed, heartbeat_seen, heartbeat_fresh) {
            let _ = logger.write(
                "core.health_timeout",
                json!({
                    "heartbeat": heartbeat_path.display().to_string(),
                    "elapsed_ms": elapsed.as_millis(),
                    "health_elapsed_ms": health_elapsed.as_millis(),
                    "startup_grace_elapsed": !heartbeat_seen,
                    "generation_started_at_ms": generation_started_at
                        .duration_since(UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_millis(),
                }),
            );
            child.kill().await?;
            return child.wait().await;
        }
        tick = tick.wrapping_add(1);
        if tick.is_multiple_of(SERVICE_SCAN_INTERVAL_TICKS) {
            if let Some(install_dir) = install_dir {
                let events = scan_service_pool(install_dir, service_pool);
                log_runtime_events(logger, &events);
            }
        }
        sleep(Duration::from_secs(1)).await;
    }
}

// Core opens its database and performs restart recovery before writing its
// first heartbeat. The installer allows 90 seconds for the relaunched app to
// report health, so reserve 30 seconds for the shell/IPC handshake and give
// Core a bounded 60-second startup window. After the first heartbeat, retain
// the existing 10-second watchdog threshold. Keep the supervisor's in-memory
// lease valid through that window and the heartbeat-stale margin as well.
const CORE_HEARTBEAT_STALE_AFTER: StdDuration = StdDuration::from_secs(5);
const CORE_STARTUP_GRACE: StdDuration = StdDuration::from_secs(60);
const CORE_STARTUP_LEASE_TTL: StdDuration = StdDuration::from_secs(65);
const CORE_HEALTH_TIMEOUT: StdDuration = StdDuration::from_secs(10);

fn update_stale_since(
    stale_since: &mut Option<tokio::time::Instant>,
    heartbeat_seen: bool,
    heartbeat_fresh: bool,
    now: tokio::time::Instant,
) {
    if heartbeat_fresh {
        *stale_since = None;
    } else if heartbeat_seen && stale_since.is_none() {
        *stale_since = Some(now);
    }
}

fn core_health_timeout_elapsed(
    elapsed: StdDuration,
    heartbeat_seen: bool,
    heartbeat_fresh: bool,
) -> bool {
    if heartbeat_fresh {
        return false;
    }
    if heartbeat_seen {
        elapsed > CORE_HEALTH_TIMEOUT
    } else {
        elapsed > CORE_STARTUP_GRACE
    }
}

#[cfg(test)]
mod tests {
    use super::{
        core_health_timeout_elapsed, day_catalog_epoch_days, heartbeat_is_current_generation,
        heartbeat_is_stale, heartbeat_is_stale_for_generation, is_day_catalog_name,
        is_deferred_update_recovery_error, listener_enabled_in_data_dir, now_ms,
        open_rotated_append_limited, prune_old_logs, recover_pending_update, restart_backoff,
        should_reset_restart_budget, utc_day_string, JobObject, SupervisorRuntime,
        SupervisorSession, TickEvent, AMBIENT_CONTROL_FILE_NAME, CORE_HEARTBEAT_STALE_AFTER,
        CORE_STARTUP_GRACE, CORE_STARTUP_LEASE_TTL, LOG_RETENTION_DAYS,
    };
    use evohime_tx::UpdateTransaction;
    use std::time::{Duration as StdDuration, SystemTime, UNIX_EPOCH};
    use std::{fs, path::PathBuf};
    use tokio::process::Command;

    #[test]
    fn healthy_ticks_are_summarized_but_failures_are_preserved() {
        let mut routine = super::RoutineEvents::default();
        let first = routine.observe(&[
            TickEvent::HeartbeatRecorded { sequence: 1 },
            TickEvent::LeaseRenewed,
        ]);
        assert_eq!(first.len(), 2);
        for sequence in 2..61 {
            assert!(routine
                .observe(&[
                    TickEvent::HeartbeatRecorded { sequence },
                    TickEvent::LeaseRenewed,
                ])
                .is_empty());
        }
        let failure = routine.observe(&[TickEvent::LeaseLost]);
        assert_eq!(failure[0].0, "runtime.lease_lost");
        assert_eq!(super::supervisor_log_level(failure[0].0), "error");
        let summary = routine.observe(&[
            TickEvent::HeartbeatRecorded { sequence: 61 },
            TickEvent::LeaseRenewed,
        ]);
        assert_eq!(summary[0].0, "runtime.healthy_ticks");
        assert_eq!(summary[0].1["heartbeats"], 60);
        assert_eq!(summary[0].1["lease_renewals"], 60);
    }

    /// Proves the Job Object cleanup path actually works end to end: a real
    /// child process assigned to a `JobObject` must be killed by Windows when
    /// the job handle is closed (via `Drop`), thanks to
    /// `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`. This is what protects against
    /// orphaned core processes surviving supervisor restarts/crashes.
    #[tokio::test]
    async fn job_object_kill_on_close_terminates_child_process() {
        let mut child = Command::new("cmd")
            .args(["/C", "ping", "-n", "60", "127.0.0.1"])
            .spawn()
            .expect("spawn long-lived test child process");

        {
            let job = JobObject::create().expect("create job object");
            job.assign(&child).expect("assign child to job object");
            // `job` drops here, closing the handle. Combined with
            // KILL_ON_JOB_CLOSE this must terminate the child immediately.
        }

        // Give Windows a moment to tear the process down.
        tokio::time::sleep(StdDuration::from_millis(500)).await;

        let status = child
            .try_wait()
            .expect("try_wait should not error after job cleanup");
        assert!(
            status.is_some(),
            "child process should have been killed when its JobObject was dropped"
        );
    }

    #[test]
    fn recovers_pending_update_before_core_start() {
        let root = std::env::temp_dir().join(format!(
            "evohime-supervisor-recovery-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let install = root.join("install");
        let state = root.join("state");
        fs::create_dir_all(&install).unwrap();
        for component in UpdateTransaction::COMPONENTS {
            fs::write(install.join(component), format!("old:{component}")).unwrap();
        }
        let transaction = UpdateTransaction::prepare(&install, &state).unwrap();
        fs::write(install.join("EvoHime.exe"), "interrupted").unwrap();

        assert!(recover_pending_update(&state).unwrap());
        assert_eq!(
            fs::read_to_string(install.join("EvoHime.exe")).unwrap(),
            "old:EvoHime.exe"
        );
        assert!(!transaction.state_path().exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn defers_only_file_lock_recovery_errors() {
        assert!(is_deferred_update_recovery_error(
            &std::io::Error::from_raw_os_error(5)
        ));
        assert!(is_deferred_update_recovery_error(
            &std::io::Error::from_raw_os_error(32)
        ));
        assert!(is_deferred_update_recovery_error(
            &std::io::Error::from_raw_os_error(33)
        ));
        assert!(!is_deferred_update_recovery_error(&std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "broken transaction",
        )));
    }

    #[test]
    fn missing_core_heartbeat_is_stale() {
        let path =
            std::env::temp_dir().join(format!("evohime-missing-heartbeat-{}", std::process::id()));
        assert!(heartbeat_is_stale(&path, StdDuration::from_secs(5)));
    }

    #[test]
    fn core_startup_gets_a_bounded_window_before_first_heartbeat() {
        assert!(!core_health_timeout_elapsed(
            StdDuration::from_secs(10),
            false,
            false,
        ));
        assert!(!core_health_timeout_elapsed(
            CORE_STARTUP_GRACE,
            false,
            false,
        ));
        assert!(core_health_timeout_elapsed(
            CORE_STARTUP_GRACE + StdDuration::from_secs(1),
            false,
            false,
        ));
        assert!(!core_health_timeout_elapsed(
            CORE_STARTUP_GRACE + StdDuration::from_secs(1),
            false,
            true,
        ));
    }

    #[test]
    fn watchdog_only_counts_continuous_staleness() {
        let start = tokio::time::Instant::now();
        let mut stale = None;
        super::update_stale_since(&mut stale, false, false, start);
        assert!(stale.is_none());
        super::update_stale_since(&mut stale, true, false, start);
        super::update_stale_since(&mut stale, true, false, start + StdDuration::from_secs(3));
        assert_eq!(stale, Some(start));
        super::update_stale_since(&mut stale, true, true, start + StdDuration::from_secs(4));
        assert!(stale.is_none());
        let next = start + StdDuration::from_secs(20);
        super::update_stale_since(&mut stale, true, false, next);
        assert_eq!(stale, Some(next));
    }

    #[test]
    fn core_keeps_the_existing_timeout_after_a_heartbeat() {
        assert!(!core_health_timeout_elapsed(
            StdDuration::from_secs(10),
            true,
            false,
        ));
        assert!(core_health_timeout_elapsed(
            StdDuration::from_secs(11),
            true,
            false,
        ));
        assert!(!core_health_timeout_elapsed(
            StdDuration::from_secs(11),
            true,
            true,
        ));
    }

    #[test]
    fn supervisor_runtime_lease_survives_the_startup_grace() {
        let mut runtime = SupervisorRuntime::new(
            "evohime-core",
            "evohime-core-watchdog",
            "evohime-supervisor",
            CORE_STARTUP_LEASE_TTL,
            3,
        )
        .expect("supervisor runtime");
        runtime
            .start_generation(1_000)
            .expect("core generation starts");

        let heartbeat_at = 1_000 + CORE_STARTUP_GRACE.as_millis() as u64;
        let events = runtime
            .observe_tick(heartbeat_at, true)
            .expect("startup heartbeat is observed");

        assert!(events
            .iter()
            .any(|event| matches!(event, TickEvent::LeaseRenewed)));
        assert!(!events
            .iter()
            .any(|event| matches!(event, TickEvent::LeaseLost)));
        assert!(CORE_STARTUP_LEASE_TTL >= CORE_STARTUP_GRACE + CORE_HEARTBEAT_STALE_AFTER);
    }

    #[test]
    fn normalized_env_path_removes_accidental_outer_whitespace() {
        std::env::set_var("EVOHIME_TEST_PATH", "  C:\\EvoHime\\data  ");
        assert_eq!(
            super::normalized_env_path("EVOHIME_TEST_PATH"),
            Some(PathBuf::from("C:\\EvoHime\\data"))
        );
        std::env::remove_var("EVOHIME_TEST_PATH");
    }

    #[test]
    fn listener_memory_limit_fits_the_bundled_small_model() {
        const { assert!(super::LISTENER_MEMORY_LIMIT_BYTES >= 1536 * 1024 * 1024) };
    }

    #[test]
    fn heartbeat_from_previous_generation_is_not_current() {
        let root = std::env::temp_dir().join(format!(
            "evohime-old-heartbeat-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&root).unwrap();
        let path = root.join("core-heartbeat");
        fs::write(&path, "old-generation").unwrap();

        let generation_started_at = SystemTime::now() + StdDuration::from_secs(1);
        assert!(!heartbeat_is_current_generation(
            &path,
            generation_started_at
        ));
        assert!(heartbeat_is_stale_for_generation(
            &path,
            generation_started_at,
            StdDuration::from_secs(5),
        ));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn heartbeat_written_after_generation_is_current() {
        let root = std::env::temp_dir().join(format!(
            "evohime-current-heartbeat-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&root).unwrap();
        let path = root.join("core-heartbeat");
        let generation_started_at = SystemTime::now();
        std::thread::sleep(StdDuration::from_millis(20));
        fs::write(&path, "current-generation").unwrap();

        assert!(heartbeat_is_current_generation(
            &path,
            generation_started_at
        ));
        assert!(!heartbeat_is_stale_for_generation(
            &path,
            generation_started_at,
            StdDuration::from_secs(5),
        ));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn restart_backoff_is_exponential_bounded_and_nonzero() {
        let base = StdDuration::from_millis(250);
        let cap = StdDuration::from_millis(1_000);
        let first = restart_backoff(1, base, cap, 0);
        let second = restart_backoff(2, base, cap, 0);
        let capped = restart_backoff(10, base, cap, u64::MAX);

        assert!(first >= StdDuration::from_millis(250));
        assert!(second >= first);
        assert!(capped > StdDuration::ZERO);
        assert!(capped <= cap);
    }

    #[test]
    fn healthy_failed_generation_resets_budget_before_max_restart_guard() {
        assert!(should_reset_restart_budget(false, true));
        assert!(!should_reset_restart_budget(true, true));
        assert!(!should_reset_restart_budget(false, false));
    }

    /// The supervisor session must hand Core a usable, validated launch
    /// context bound to this user, and must not leave the secret behind when
    /// the session ends.
    #[test]
    fn session_writes_a_protected_launch_context_and_removes_it_on_drop() {
        let data_dir =
            std::env::temp_dir().join(format!("evohime-session-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&data_dir);
        std::env::set_var("EVOHIME_DATA_DIR", &data_dir);
        let stale_path = data_dir.join("runtime/session.json");
        fs::create_dir_all(stale_path.parent().expect("runtime parent"))
            .expect("runtime directory");
        fs::write(&stale_path, b"stale session from an earlier logon")
            .expect("stale context writes");

        let context_path = {
            let session = SupervisorSession::establish().expect("session establishes");
            let path = session.context_path.clone();
            let context = evohime_desktop_ipc::session::read_launch_context(&path)
                .expect("context is readable and valid");
            assert!(
                context.is_authenticated(),
                "context binds a Windows identity"
            );
            assert!(context
                .pipe_name
                .starts_with(evohime_desktop_ipc::session::PIPE_PREFIX));
            assert!(context
                .supervisor_liveness_event
                .starts_with("Local\\EvoHime.Supervisor.Liveness."));
            path
        };

        assert!(
            !context_path.exists(),
            "the session secret must not outlive the supervisor session"
        );
        std::env::remove_var("EVOHIME_DATA_DIR");
        let _ = fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn utc_day_string_matches_known_dates() {
        assert_eq!(utc_day_string(0), "1970-01-01");
        // 2026-11-22 = 20779 дней с epoch.
        assert_eq!(utc_day_string(20_779 * 86_400_000), "2026-11-22");
        assert_eq!(utc_day_string(19_782 * 86_400_000), "2024-02-29");
    }

    #[test]
    fn day_catalog_epoch_days_round_trips_utc_day_string() {
        for days in [0i64, 59, 365, 19_782, 20_679] {
            let day = utc_day_string(days as u64 * 86_400_000);
            assert!(is_day_catalog_name(&day));
            assert_eq!(day_catalog_epoch_days(&day), Some(days));
        }
        assert!(!is_day_catalog_name("2026-13-01"));
        assert_eq!(day_catalog_epoch_days("2026-13-01"), None);
        assert_eq!(day_catalog_epoch_days("not-a-day"), None);
    }

    #[test]
    fn rotation_fills_segments_in_order() {
        let dir = tempfile::tempdir().expect("tempdir");
        let day_dir = dir.path().join("2026-01-01");
        let (target, file) =
            open_rotated_append_limited(&day_dir, "supervisor", 16, 3).expect("first segment");
        assert_eq!(target.file_name().expect("filename"), "supervisor.jsonl");
        drop(file);
        fs::write(&target, "x".repeat(16)).expect("fill first segment");
        let (target, file) =
            open_rotated_append_limited(&day_dir, "supervisor", 16, 3).expect("second segment");
        assert_eq!(target.file_name().expect("filename"), "supervisor.1.jsonl");
        drop(file);
        fs::write(&target, "y".repeat(16)).expect("fill second segment");
        let (target, file) =
            open_rotated_append_limited(&day_dir, "supervisor", 16, 3).expect("third segment");
        assert_eq!(target.file_name().expect("filename"), "supervisor.2.jsonl");
        drop(file);
        fs::write(&target, "z".repeat(16)).expect("fill third segment");
        // Fill the final allowed suffix as well, then recycle the oldest file.
        let (target, file) =
            open_rotated_append_limited(&day_dir, "supervisor", 16, 3).expect("final segment");
        assert_eq!(target.file_name().expect("filename"), "supervisor.3.jsonl");
        drop(file);
        fs::write(&target, "w".repeat(16)).expect("fill final segment");
        let (recycled, file) =
            open_rotated_append_limited(&day_dir, "supervisor", 16, 3).expect("recycled segment");
        assert!(recycled.exists());
        assert_eq!(file.metadata().expect("metadata").len(), 0);
    }

    #[test]
    fn prune_keeps_recent_day_catalogs_and_removes_old_ones() {
        let dir = tempfile::tempdir().expect("tempdir");
        let logs_dir = dir.path().join("logs");
        let now_days = now_ms() / 86_400_000;
        let recent = logs_dir.join(utc_day_string(now_days * 86_400_000));
        let old = logs_dir.join(utc_day_string(
            (now_days - LOG_RETENTION_DAYS as u64) * 86_400_000,
        ));
        fs::create_dir_all(&recent).expect("recent dir");
        fs::create_dir_all(&old).expect("old dir");
        fs::write(recent.join("supervisor.jsonl"), "{}\n").expect("recent log");
        fs::write(old.join("supervisor.jsonl"), "{}\n").expect("old log");
        let foreign = logs_dir.join("listener.jsonl");
        fs::write(&foreign, "{}\n").expect("foreign file");
        let not_a_day = logs_dir.join("update-staging");
        fs::create_dir_all(&not_a_day).expect("bogus dir");

        prune_old_logs(&logs_dir, now_ms());

        assert!(
            recent.join("supervisor.jsonl").exists(),
            "recent day survives"
        );
        assert!(!old.exists(), "old day catalog removed");
        assert!(foreign.exists(), "foreign legacy log survives");
        assert!(not_a_day.exists(), "non-date directory survives");
    }

    #[test]
    fn prune_removes_stale_legacy_jsonl_but_keeps_fresh_ones() {
        use std::fs::FileTimes;
        let dir = tempfile::tempdir().expect("tempdir");
        let logs_dir = dir.path().join("logs");
        fs::create_dir_all(&logs_dir).expect("logs dir");
        let fresh = logs_dir.join("core.jsonl");
        let stale = logs_dir.join("supervisor.jsonl");
        fs::write(&fresh, "{}\n").expect("fresh legacy log");
        fs::write(&stale, "{}\n").expect("stale legacy log");
        let old_time = std::time::SystemTime::UNIX_EPOCH
            + std::time::Duration::from_secs(now_ms() / 1000 - 100 * 86_400);
        let file = fs::OpenOptions::new()
            .append(true)
            .open(&stale)
            .expect("stale open");
        file.set_times(FileTimes::new().set_modified(old_time))
            .expect("set mtime");
        drop(file);

        prune_old_logs(&logs_dir, now_ms());

        assert!(fresh.exists(), "fresh legacy file survives");
        assert!(!stale.exists(), "stale legacy file removed");
    }

    #[test]
    fn listener_enabled_reads_ambient_control_safely() {
        let dir = tempfile::tempdir().expect("tempdir");
        assert!(!listener_enabled_in_data_dir(dir.path()));

        let control = dir.path().join(AMBIENT_CONTROL_FILE_NAME);
        fs::write(&control, b"not json").expect("write invalid");
        assert!(!listener_enabled_in_data_dir(dir.path()));

        fs::write(&control, br#"{"enabled":false}"#).expect("write false");
        assert!(!listener_enabled_in_data_dir(dir.path()));

        fs::write(&control, br#"{"enabled":true}"#).expect("write true");
        assert!(listener_enabled_in_data_dir(dir.path()));
    }
}
