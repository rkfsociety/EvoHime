//! Core-owned, bounded host resource snapshot and pressure contract.
//!
//! Collectors are adapters only. They submit validated samples here; this
//! module owns freshness, pressure semantics and the bounded recent history.
//! Missing sensors remain explicit and never become a healthy zero.

use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use thiserror::Error;

/// Contract identifier for host resource telemetry snapshots.
pub const CONTRACT_VERSION: &str = "host-resource-telemetry/v1";
/// Revision identifier for the default host pressure thresholds.
pub const POLICY_REVISION: &str = "host-pressure-policy/v1";
/// Maximum number of recent snapshots retained by the service.
pub const MAX_HISTORY: usize = 120;
/// Maximum number of explanatory reasons attached to one snapshot.
pub const MAX_REASONS: usize = 8;
/// Maximum byte length of one pressure reason.
pub const MAX_REASON_BYTES: usize = 96;

/// Collection or validity state for a measured host resource metric.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MetricStatus {
    /// A valid recent value is available.
    Available,
    /// The collector returned no value.
    Unavailable,
    /// The collector lacks permission to read the metric.
    PermissionDenied,
    /// The host or collector does not support this metric.
    Unsupported,
    /// Collection failed temporarily.
    TransientFailure,
    /// A value exists but is older than the accepted freshness window.
    Stale,
    /// The reported sample failed validation.
    InvalidSample,
    /// Metric collection was not requested or attempted.
    NotCollected,
}

/// Aggregate resource pressure derived from current validated measurements.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum PressureLevel {
    /// Pressure cannot be determined from available measurements.
    Unknown,
    /// Measurements are within normal operating thresholds.
    Normal,
    /// Available memory is below the elevated threshold.
    Elevated,
    /// CPU, memory, or storage crossed a high-pressure threshold.
    High,
    /// Memory or storage crossed a critical threshold.
    Critical,
}

/// One host measurement with provenance, freshness, and availability status.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MeasuredMetric {
    /// Metric value; absent when the measurement is unavailable.
    pub value: Option<f64>,
    /// Unit used by the value, such as percent or bytes.
    pub unit: String,
    /// Collector or subsystem that produced the sample.
    pub source: String,
    /// Unix timestamp in milliseconds when the sample was observed.
    pub observed_at_ms: i64,
    /// Collector-reported validity horizon in milliseconds.
    pub freshness_ms: u64,
    /// Availability and validity status for the sample.
    pub status: MetricStatus,
}

impl MeasuredMetric {
    /// Creates a metric with no value and the supplied unavailable status.
    pub fn unavailable(unit: &str, source: &str, now_ms: i64, status: MetricStatus) -> Self {
        Self {
            value: None,
            unit: unit.into(),
            source: source.into(),
            observed_at_ms: now_ms,
            freshness_ms: 0,
            status,
        }
    }

    /// Checks value, provenance lengths, and timestamp bounds.
    pub fn validate(&self, now_ms: i64) -> Result<(), TelemetryError> {
        if self.unit.len() > 32
            || self.source.len() > 96
            || self.observed_at_ms <= 0
            || self.observed_at_ms > now_ms.saturating_add(60_000)
        {
            return Err(TelemetryError::InvalidSample);
        }
        if self
            .value
            .is_some_and(|value| !value.is_finite() || value < 0.0)
        {
            return Err(TelemetryError::InvalidSample);
        }
        if self.status == MetricStatus::Available && self.value.is_none() {
            return Err(TelemetryError::InvalidSample);
        }
        Ok(())
    }

    /// Returns whether an available sample falls within the requested age window.
    pub fn is_current(&self, now_ms: i64, max_age_ms: u64) -> bool {
        self.status == MetricStatus::Available
            && now_ms >= self.observed_at_ms
            && (now_ms - self.observed_at_ms) as u64 <= max_age_ms.min(self.freshness_ms)
    }
}

/// Bounded snapshot of CPU, memory, storage, and derived pressure.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HostResourceSnapshot {
    /// Telemetry contract identifier.
    pub contract_version: String,
    /// Unique identifier for this sample snapshot.
    pub snapshot_id: String,
    /// Unix timestamp in milliseconds for the snapshot.
    pub observed_at_ms: i64,
    /// CPU utilization measurement as a percentage.
    pub cpu_percent: MeasuredMetric,
    /// Available memory percentage.
    pub memory_available_percent: MeasuredMetric,
    /// Total installed physical memory in bytes.
    pub memory_total_bytes: MeasuredMetric,
    /// Physical memory currently available to the process in bytes.
    pub memory_available_bytes: MeasuredMetric,
    /// Free storage percentage for the measured volume.
    pub storage_free_percent: MeasuredMetric,
    /// Total capacity of the volume containing the Core data directory in bytes.
    pub storage_total_bytes: MeasuredMetric,
    /// Storage bytes available to the current process on the data volume.
    pub storage_available_bytes: MeasuredMetric,
    /// Volume root containing Core's data directory (for example, `C:\\`).
    pub storage_volume: Option<String>,
    /// Pressure level computed from the measurements.
    pub pressure: PressureLevel,
    /// Bounded explanations supporting the pressure level.
    pub reasons: Vec<String>,
}

impl HostResourceSnapshot {
    /// Validates snapshot identity, reasons, and all constituent measurements.
    pub fn validate(&self, now_ms: i64) -> Result<(), TelemetryError> {
        if self.contract_version != CONTRACT_VERSION
            || self.snapshot_id.is_empty()
            || self.snapshot_id.len() > 128
            || self.observed_at_ms <= 0
        {
            return Err(TelemetryError::InvalidSample);
        }
        if self.reasons.len() > MAX_REASONS
            || self
                .reasons
                .iter()
                .any(|reason| reason.is_empty() || reason.len() > MAX_REASON_BYTES)
        {
            return Err(TelemetryError::InvalidSample);
        }
        self.cpu_percent.validate(now_ms)?;
        self.memory_available_percent.validate(now_ms)?;
        self.memory_total_bytes.validate(now_ms)?;
        self.memory_available_bytes.validate(now_ms)?;
        self.storage_free_percent.validate(now_ms)?;
        self.storage_total_bytes.validate(now_ms)?;
        self.storage_available_bytes.validate(now_ms)?;
        if self.storage_volume.as_ref().is_some_and(|volume| {
            volume.is_empty() || volume.len() > 128 || volume.chars().any(char::is_control)
        }) {
            return Err(TelemetryError::InvalidSample);
        }
        Ok(())
    }
}

/// Thresholds used to derive a pressure level from host measurements.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct PressurePolicy {
    /// Revision identifier for this threshold set.
    pub revision: &'static str,
    /// Maximum acceptable measurement age in milliseconds.
    pub max_age_ms: u64,
    /// Available memory percentage below which pressure is elevated.
    pub memory_elevated_below_percent: f64,
    /// Available memory percentage below which pressure is high.
    pub memory_high_below_percent: f64,
    /// Available memory percentage below which pressure is critical.
    pub memory_critical_below_percent: f64,
    /// Free storage percentage below which pressure is high.
    pub storage_high_below_percent: f64,
    /// Free storage percentage below which pressure is critical.
    pub storage_critical_below_percent: f64,
    /// CPU utilization percentage above which pressure is high.
    pub cpu_high_above_percent: f64,
}

impl Default for PressurePolicy {
    fn default() -> Self {
        Self {
            revision: POLICY_REVISION,
            max_age_ms: 5_000,
            memory_elevated_below_percent: 25.0,
            memory_high_below_percent: 12.0,
            memory_critical_below_percent: 5.0,
            storage_high_below_percent: 10.0,
            storage_critical_below_percent: 3.0,
            cpu_high_above_percent: 95.0,
        }
    }
}

/// Invalid sample or inability to determine pressure from current sensors.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum TelemetryError {
    /// Sample fields or numeric values violate telemetry bounds.
    #[error("invalid telemetry sample")]
    InvalidSample,
    /// One or more required metrics are stale or unavailable.
    #[error("snapshot is stale or unavailable")]
    UnknownPressure,
}

/// Validates a snapshot and derives pressure using the supplied thresholds.
pub fn evaluate(
    snapshot: &HostResourceSnapshot,
    policy: PressurePolicy,
    now_ms: i64,
) -> Result<PressureLevel, TelemetryError> {
    snapshot.validate(now_ms)?;
    let metrics = [
        &snapshot.cpu_percent,
        &snapshot.memory_available_percent,
        &snapshot.memory_total_bytes,
        &snapshot.memory_available_bytes,
        &snapshot.storage_free_percent,
        &snapshot.storage_total_bytes,
        &snapshot.storage_available_bytes,
    ];
    if metrics
        .iter()
        .any(|metric| !metric.is_current(now_ms, policy.max_age_ms))
    {
        return Err(TelemetryError::UnknownPressure);
    }
    let memory = snapshot
        .memory_available_percent
        .value
        .ok_or(TelemetryError::UnknownPressure)?;
    let storage = snapshot
        .storage_free_percent
        .value
        .ok_or(TelemetryError::UnknownPressure)?;
    let cpu = snapshot
        .cpu_percent
        .value
        .ok_or(TelemetryError::UnknownPressure)?;
    let level = if memory < policy.memory_critical_below_percent
        || storage < policy.storage_critical_below_percent
    {
        PressureLevel::Critical
    } else if memory < policy.memory_high_below_percent
        || storage < policy.storage_high_below_percent
        || cpu > policy.cpu_high_above_percent
    {
        PressureLevel::High
    } else if memory < policy.memory_elevated_below_percent {
        PressureLevel::Elevated
    } else {
        PressureLevel::Normal
    };
    Ok(level)
}

/// Service holding the active pressure policy and bounded recent history.
#[derive(Debug, Clone)]
pub struct HostTelemetryService {
    policy: PressurePolicy,
    history: VecDeque<HostResourceSnapshot>,
}

impl HostTelemetryService {
    /// Creates an empty telemetry service using the supplied pressure policy.
    pub fn new(policy: PressurePolicy) -> Self {
        Self {
            policy,
            history: VecDeque::with_capacity(MAX_HISTORY),
        }
    }
    /// Evaluates and records one sample, evicting the oldest when history is full.
    pub fn record(
        &mut self,
        mut snapshot: HostResourceSnapshot,
        now_ms: i64,
    ) -> Result<PressureLevel, TelemetryError> {
        let level = match evaluate(&snapshot, self.policy, now_ms) {
            Ok(level) => level,
            Err(TelemetryError::UnknownPressure) => PressureLevel::Unknown,
            Err(error) => return Err(error),
        };
        snapshot.pressure = level;
        if self.history.len() == MAX_HISTORY {
            self.history.pop_front();
        }
        self.history.push_back(snapshot);
        Ok(level)
    }
    /// Returns the newest retained snapshot, if one has been recorded.
    pub fn latest(&self) -> Option<&HostResourceSnapshot> {
        self.history.back()
    }
    /// Iterates over retained snapshots from oldest to newest.
    pub fn history(&self) -> impl Iterator<Item = &HostResourceSnapshot> {
        self.history.iter()
    }
    /// Returns the policy currently used by this service.
    pub fn policy(&self) -> PressurePolicy {
        self.policy
    }
}

/// Computes total CPU utilization from two Windows system-time samples.
/// `kernel` includes idle time, so its delta is added to user time before
/// subtracting the idle delta.
#[cfg(any(windows, test))]
fn cpu_utilization_percent(
    idle_before: u64,
    kernel_before: u64,
    user_before: u64,
    idle_after: u64,
    kernel_after: u64,
    user_after: u64,
) -> Option<f64> {
    let idle = idle_after.checked_sub(idle_before)?;
    let kernel = kernel_after.checked_sub(kernel_before)?;
    let user = user_after.checked_sub(user_before)?;
    let total = kernel.checked_add(user)?;
    if total == 0 || idle > total {
        return None;
    }
    Some((total - idle) as f64 * 100.0 / total as f64)
}

#[cfg(windows)]
fn read_system_times() -> Option<(u64, u64, u64)> {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::GetSystemTimes;

    fn ticks(value: FILETIME) -> u64 {
        (u64::from(value.dwHighDateTime) << 32) | u64::from(value.dwLowDateTime)
    }

    let mut idle: FILETIME = unsafe { std::mem::zeroed() };
    let mut kernel: FILETIME = unsafe { std::mem::zeroed() };
    let mut user: FILETIME = unsafe { std::mem::zeroed() };
    (unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } != 0)
        .then(|| (ticks(idle), ticks(kernel), ticks(user)))
}

/// Reads physical-memory totals with the same Core-native Windows API used by
/// hardware discovery.
#[cfg(windows)]
pub(crate) fn windows_memory_bytes() -> Option<(u64, u64)> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

    let mut memory: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    memory.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    (unsafe { GlobalMemoryStatusEx(&mut memory) } != 0 && memory.ullTotalPhys > 0)
        .then_some((memory.ullTotalPhys, memory.ullAvailPhys))
}

/// Reads the Core data-directory volume's total and process-available bytes.
#[cfg(windows)]
pub(crate) fn windows_data_volume() -> Option<(String, u64, u64)> {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use windows_sys::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetVolumePathNameW};

    let data_dir = crate::get_data_directory();
    let wide_path: Vec<u16> = data_dir
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut volume = vec![0_u16; 32_768];
    if unsafe { GetVolumePathNameW(wide_path.as_ptr(), volume.as_mut_ptr(), volume.len() as u32) }
        == 0
    {
        return None;
    }
    let end = volume.iter().position(|unit| *unit == 0)?;
    let volume = std::ffi::OsString::from_wide(&volume[..end])
        .into_string()
        .ok()?;
    let mut available_to_process = 0_u64;
    let mut total = 0_u64;
    let mut total_free = 0_u64;
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide_path.as_ptr(),
            &mut available_to_process,
            &mut total,
            &mut total_free,
        )
    } != 0;
    (ok && total > 0).then_some((volume, total, available_to_process))
}

#[cfg(windows)]
fn measured(value: Option<f64>, unit: &str, source: &str, observed_at_ms: i64) -> MeasuredMetric {
    match value {
        Some(value) => MeasuredMetric {
            value: Some(value),
            unit: unit.into(),
            source: source.into(),
            observed_at_ms,
            freshness_ms: 5_000,
            status: MetricStatus::Available,
        },
        None => MeasuredMetric::unavailable(
            unit,
            source,
            observed_at_ms,
            MetricStatus::TransientFailure,
        ),
    }
}

/// Collects a bounded Windows host snapshot using only Core-native system APIs.
/// CPU is the delta of two `GetSystemTimes` samples separated by 100 ms.
#[cfg(windows)]
pub async fn collect_windows_host_snapshot() -> HostResourceSnapshot {
    let before = read_system_times();
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    let after = read_system_times();
    let cpu = before.and_then(|before| {
        after.and_then(|after| {
            cpu_utilization_percent(before.0, before.1, before.2, after.0, after.1, after.2)
        })
    });
    let memory = windows_memory_bytes();
    let volume = windows_data_volume();
    let observed_at_ms = chrono::Utc::now().timestamp_millis();
    let memory_total = memory.map(|sample| sample.0);
    let memory_available = memory.map(|sample| sample.1);
    let (storage_volume, storage_total, storage_available) = match volume {
        Some((volume, total, available)) => (Some(volume), Some(total), Some(available)),
        None => (None, None, None),
    };
    let percent = |available: Option<u64>, total: Option<u64>| {
        available
            .zip(total)
            .filter(|(_, total)| *total > 0)
            .map(|(available, total)| available.min(total) as f64 * 100.0 / total as f64)
    };
    HostResourceSnapshot {
        contract_version: CONTRACT_VERSION.into(),
        snapshot_id: uuid::Uuid::now_v7().to_string(),
        observed_at_ms,
        cpu_percent: measured(cpu, "percent", "windows_get_system_times", observed_at_ms),
        memory_available_percent: measured(
            percent(memory_available, memory_total),
            "percent",
            "windows_global_memory_status_ex",
            observed_at_ms,
        ),
        memory_total_bytes: measured(
            memory_total.map(|value| value as f64),
            "bytes",
            "windows_global_memory_status_ex",
            observed_at_ms,
        ),
        memory_available_bytes: measured(
            memory_available.map(|value| value as f64),
            "bytes",
            "windows_global_memory_status_ex",
            observed_at_ms,
        ),
        storage_free_percent: measured(
            percent(storage_available, storage_total),
            "percent",
            "windows_get_disk_free_space_ex",
            observed_at_ms,
        ),
        storage_total_bytes: measured(
            storage_total.map(|value| value as f64),
            "bytes",
            "windows_get_disk_free_space_ex",
            observed_at_ms,
        ),
        storage_available_bytes: measured(
            storage_available.map(|value| value as f64),
            "bytes",
            "windows_get_disk_free_space_ex_available_to_process",
            observed_at_ms,
        ),
        storage_volume,
        pressure: PressureLevel::Unknown,
        reasons: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metric_with_unit(value: f64, unit: &str, now: i64) -> MeasuredMetric {
        MeasuredMetric {
            value: Some(value),
            unit: unit.into(),
            source: "fixture".into(),
            observed_at_ms: now,
            freshness_ms: 5_000,
            status: MetricStatus::Available,
        }
    }

    fn metric(value: f64, now: i64) -> MeasuredMetric {
        metric_with_unit(value, "percent", now)
    }
    fn snapshot(now: i64, memory: f64, storage: f64) -> HostResourceSnapshot {
        HostResourceSnapshot {
            contract_version: CONTRACT_VERSION.into(),
            snapshot_id: "s1".into(),
            observed_at_ms: now,
            cpu_percent: metric(20.0, now),
            memory_available_percent: metric(memory, now),
            memory_total_bytes: metric_with_unit(16_000_000_000.0, "bytes", now),
            memory_available_bytes: metric_with_unit(8_000_000_000.0, "bytes", now),
            storage_free_percent: metric(storage, now),
            storage_total_bytes: metric_with_unit(500_000_000_000.0, "bytes", now),
            storage_available_bytes: metric_with_unit(250_000_000_000.0, "bytes", now),
            storage_volume: Some("C:\\".into()),
            pressure: PressureLevel::Unknown,
            reasons: vec![],
        }
    }

    #[test]
    fn unavailable_sensor_is_not_a_zero_or_normal_result() {
        let now = 1_000;
        let mut value = snapshot(now, 50.0, 50.0);
        value.cpu_percent =
            MeasuredMetric::unavailable("%", "fixture", now, MetricStatus::Unsupported);
        assert_eq!(
            evaluate(&value, PressurePolicy::default(), now),
            Err(TelemetryError::UnknownPressure)
        );
    }

    #[test]
    fn cpu_delta_includes_kernel_and_user_and_subtracts_idle() {
        assert_eq!(cpu_utilization_percent(10, 30, 20, 20, 50, 40), Some(75.0));
        assert_eq!(cpu_utilization_percent(10, 30, 20, 9, 50, 40), None);
        assert_eq!(cpu_utilization_percent(10, 30, 20, 20, 30, 20), None);
    }

    #[test]
    fn service_retains_explicit_unavailable_sensor_state() {
        let now = 1_000;
        let mut value = snapshot(now, 50.0, 50.0);
        value.cpu_percent =
            MeasuredMetric::unavailable("percent", "fixture", now, MetricStatus::Unsupported);
        let mut service = HostTelemetryService::new(PressurePolicy::default());
        assert_eq!(service.record(value, now), Ok(PressureLevel::Unknown));
        assert_eq!(
            service.latest().map(|sample| sample.cpu_percent.status),
            Some(MetricStatus::Unsupported)
        );
    }

    #[test]
    fn pressure_is_deterministic_and_history_is_bounded() {
        let now = 1_000;
        let mut service = HostTelemetryService::new(PressurePolicy::default());
        assert_eq!(
            service.record(snapshot(now, 4.0, 50.0), now),
            Ok(PressureLevel::Critical)
        );
        for index in 0..MAX_HISTORY + 4 {
            let mut item = snapshot(now + index as i64 + 1, 50.0, 50.0);
            item.snapshot_id = index.to_string();
            assert_eq!(
                service.record(item, now + index as i64 + 1),
                Ok(PressureLevel::Normal)
            );
        }
        assert_eq!(service.history().count(), MAX_HISTORY);
    }
}
