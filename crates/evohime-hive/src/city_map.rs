//! Read-only architecture scanner behind the Hive city-archipelago map
//! (plan 199.1).
//!
//! The module owns the versioned [`HiveCityMapSnapshot`](crate::city_map::HiveCityMapSnapshot) contract and a pure
//! read-only scanner that turns a repository checkout into a [`CityIsland`](crate::city_map::CityIsland):
//! districts, buildings, and dependency edges derived from bounded manifest
//! parsing (`Cargo.toml`, `package.json`, `pyproject.toml`, `go.mod`,
//! `.sln`/`.csproj`) plus a generic top-level fallback. The scanner never runs
//! external processes (`cargo`, `node`, `git` are not invoked) and never writes
//! to the file system.
//!
//! Security posture:
//! - canonicalized repository root, symlink entries are skipped (checked via
//!   [`std::fs::symlink_metadata`] directly before descent/open); the local
//!   TOCTOU race of the file system is accepted, kernel-level atomic
//!   `O_NOFOLLOW` is not claimed;
//! - Windows path normalization to POSIX view (`\` → `/`, `\\?\` prefix
//!   stripped, no `..` components);
//! - absolute OS paths never leak into `relative_path`, `name`, `label`, `id`
//!   or `reason`; read errors map only to [`CityIslandUnavailableReason`](crate::city_map::CityIslandUnavailableReason);
//! - hard limits on depth, entries per directory, files, manifests, and
//!   payload size, with deterministic truncation (see [`fit_snapshot_to_payload`](crate::city_map::fit_snapshot_to_payload)).

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};

/// Version of the [`HiveCityMapSnapshot`] schema. Any field addition, removal,
/// or semantic change requires incrementing this constant.
pub const HIVE_CITY_MAP_SCHEMA_VERSION: u32 = 2;

/// Hard ceiling of the serialized snapshot JSON produced inside
/// `evohime-hive`. Strictly below the Electron client limit (`512 KiB`) and
/// the transport limit (`MAX_FRAME_BYTES = 4 MiB`).
pub const MAX_CITY_MAP_PAYLOAD_BYTES: usize = 256 * 1024;

/// Maximum number of satellite islands in one snapshot.
pub const MAX_SATELLITES: usize = 12;

/// Maximum number of buildings inside one island.
pub const MAX_BUILDINGS_PER_ISLAND: usize = 128;

/// Maximum number of edges inside one island.
pub const MAX_EDGES_PER_ISLAND: usize = 256;

/// Maximum number of file houses (1 file = 1 house) rendered per module.
pub const MAX_FILES_PER_MODULE: usize = 96;

/// Maximum number of model-authored project sectors in one city.
pub const MAX_AI_CITY_SECTORS: usize = 64;

/// Maximum number of model-authored worker groups in one city.
pub const MAX_AI_WORKER_GROUPS: usize = 64;

/// Maximum requested group capacity before it is clamped to the Hive budget.
pub const MAX_AI_WORKER_GROUP_CAPACITY: u16 = 256;

/// Maximum directory traversal depth (relative to the repository root).
pub const MAX_SCAN_DEPTH: usize = 12;

/// Maximum number of directory entries considered per directory; the rest is
/// ignored deterministically (entries are sorted lexicographically first).
pub const MAX_ENTRIES_PER_DIR: usize = 512;

/// Maximum number of regular files counted per repository scan.
pub const MAX_FILES_PER_REPO: usize = 4_000;

/// Maximum number of bytes read from one manifest file.
pub const MAX_MANIFEST_BYTES: u64 = 256 * 1024;

/// Maximum number of bytes read from one source text file for line counting.
pub const MAX_SOURCE_FILE_BYTES: u64 = 512 * 1024;

/// Scan budget for a single repository (the capital included). The city-map
/// worker runs on its own blocking thread, so the budget only bounds how long
/// a recompute may hold that thread; it never blocks the UI or an IPC call.
pub const MAX_REPO_SCAN_DURATION: Duration = Duration::from_millis(3000);

/// Total scan budget for the whole archipelago build.
pub const MAX_TOTAL_SCAN_DURATION: Duration = Duration::from_millis(10_000);

/// Fixed public identifier of the capital island.
pub const CAPITAL_ISLAND_ID: &str = "capital-evohime";

/// Directory names skipped on any depth.
const SKIPPED_DIR_NAMES: &[&str] = &[
    ".git",
    "target",
    "node_modules",
    ".evohime",
    "dist",
    "out",
    "build",
    ".venv",
    "__pycache__",
];

fn is_skipped_dir_name(name: &str, dotnet_context: bool, within_src: bool) -> bool {
    if SKIPPED_DIR_NAMES.contains(&name) {
        return true;
    }
    // Dot-directories (including `.evohime-cargo`, `.evohime-native`, `.vibe`,
    // `.github`) are local tooling state, never architecture source trees.
    if name.starts_with('.') {
        return true;
    }
    // `bin`/`obj` are skipped only for .NET projects and never inside `src/`,
    // so Rust `src/bin/daemon.rs` stays visible.
    if (name == "bin" || name == "obj") && dotnet_context && !within_src {
        return true;
    }
    false
}

/// Extensions treated as definitely binary for line counting.
const BINARY_EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "ico", "icns", "bmp", "exe", "dll", "so", "dylib", "lib",
    "a", "obj", "bin", "zip", "7z", "gz", "tar", "br", "xz", "whl", "jar", "class", "woff",
    "woff2", "ttf", "otf", "eot", "mp3", "mp4", "wav", "ogg", "webm", "mov", "avi", "pdf", "onnx",
    "bin.dat", "wasm", "pdb", "rlib", "rmeta", "d", "node", "snappkg",
];

/// Top-level source directory names recognized by the generic fallback.
const FALLBACK_SOURCE_DIR_NAMES: &[&str] = &[
    "src", "app", "lib", "services", "packages", "apps", "cmd", "internal", "server", "client",
];

/// Upper bound applied to every free-form string field of the schema.
const MAX_SCHEMA_STRING_CHARS: usize = 128;
pub(crate) const MAX_OBJECTIVE_CHARS: usize = 1024;

/// Deterministic FNV-1a 128-bit hash (no external crypto crates).
pub fn fnv1a_128(bytes: &[u8]) -> u128 {
    // Standard FNV-1a 128-bit offset basis.
    const OFFSET_BASIS: u128 = 0x6c62272e_07bb0142_62b82175_6295c58d;
    // Standard FNV-1a 128-bit prime.
    const PRIME: u128 = 0x0000_0100_0000_0000_0000_0000_0000_013b;
    let mut hash = OFFSET_BASIS;
    for byte in bytes {
        hash ^= u128::from(*byte);
        hash = hash.wrapping_mul(PRIME);
    }
    hash
}

fn fnv_hex(value: u128) -> String {
    format!("{value:032x}")
}

fn fnv_hex_short(value: u128, chars: usize) -> String {
    let full = fnv_hex(value);
    full.chars().take(chars).collect()
}

/// Normalizes an OS path into the canonical POSIX-like string used for island
/// identifiers: `\` → `/`, `\\?\` prefix stripped, trailing separators removed,
/// no `..` components, backslash-only drives kept. On Windows the canonical
/// string is lowercased (case-insensitive file system).
pub fn canonical_path_string(raw: &str) -> String {
    let mut value = raw.trim().replace('\\', "/");
    if let Some(stripped) = value.strip_prefix("\\\\?\\") {
        // replace('\\') turned the marker into "//?"
        value = stripped.to_owned();
    }
    if let Some(stripped) = value.strip_prefix("//?/") {
        value = stripped.to_owned();
    }
    while value.len() > 1 && value.ends_with('/') {
        value.truncate(value.len() - 1);
    }
    // Collapse repeated separators.
    let mut collapsed = String::with_capacity(value.len());
    let mut previous_was_slash = false;
    for ch in value.chars() {
        if ch == '/' {
            if !previous_was_slash {
                collapsed.push('/');
            }
            previous_was_slash = true;
        } else {
            collapsed.push(ch);
            previous_was_slash = false;
        }
    }
    if cfg!(windows) {
        collapsed.to_ascii_lowercase()
    } else {
        collapsed
    }
}

fn sanitize_schema_string(raw: &str) -> String {
    let mut value: String = raw
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .take(MAX_SCHEMA_STRING_CHARS)
        .collect();
    value = value.trim().to_owned();
    if value.is_empty() {
        value = "unnamed".to_owned();
    }
    value
}

fn join_relative(parent: &str, component: &std::ffi::OsStr) -> String {
    let component = component.to_string_lossy();
    let component = component.replace('\\', "/");
    let component = component.replace("..", "_");
    if parent.is_empty() {
        component
    } else {
        format!("{parent}/{component}")
    }
}

fn extension_of(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => extension.to_ascii_lowercase(),
        _ => String::new(),
    }
}

/// Counts text lines in a file bounded by [`MAX_SOURCE_FILE_BYTES`]; binary
/// files (by extension or NUL byte in the first chunk) are skipped.
fn count_file_lines(
    path: &Path,
    extension: &str,
    budget: ScanBudget<'_>,
) -> io::Result<Option<u64>> {
    if BINARY_EXTENSIONS.contains(&extension) {
        return Ok(None);
    }
    let metadata = fs::symlink_metadata(path)
        .inspect_err(|error| budget.mark(map_walk_error(io::Error::from(error.kind()))))?;
    if !metadata.is_file() {
        budget.mark(CityIslandUnavailableReason::RepoUnreadable);
        return Ok(None);
    }
    if metadata.len() > MAX_SOURCE_FILE_BYTES {
        budget.mark(CityIslandUnavailableReason::ScanLimit);
        return Ok(None);
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|file| file.take(MAX_SOURCE_FILE_BYTES + 1).read_to_end(&mut bytes))
        .inspect_err(|error| budget.mark(map_walk_error(io::Error::from(error.kind()))))?;
    if bytes.len() as u64 > MAX_SOURCE_FILE_BYTES {
        budget.mark(CityIslandUnavailableReason::ScanLimit);
        return Ok(None);
    }
    if bytes[..bytes.len().min(8192)].contains(&0u8) {
        return Ok(None);
    }
    let lines =
        u64::try_from(bytes.iter().filter(|byte| **byte == b'\n').count()).unwrap_or(u64::MAX);
    Ok(
        if !bytes.is_empty() && bytes.last().is_some_and(|last| *last != b'\n') {
            Some(lines + 1)
        } else {
            Some(lines)
        },
    )
}

// ---------------------------------------------------------------------------
// Contract types
// ---------------------------------------------------------------------------

/// Role of one island inside the archipelago.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CityIslandRole {
    /// The EvoHime capital in the center of the archipelago.
    Capital,
    /// A satellite city for one watched repository.
    Satellite,
}

/// Provenance of an island structure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CityIslandSource {
    /// Live read-only scan of the configured checkout.
    LiveWorkspace,
    /// Built-in canonical manifest of the EvoHime architecture.
    EmbeddedManifest,
}

/// Availability of an island structure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CityIslandStatus {
    /// Structure was built from a scan or manifest.
    Ready,
    /// Structure is temporarily unavailable; see `reason`.
    Unavailable,
    /// A time-limited scan observed real modules or files, but metrics are incomplete.
    Partial,
    /// Last usable structure for the same workspace; not a current measurement.
    Stale,
}

/// Diagnostic reason for an [`CityIslandStatus::Unavailable`] island.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CityIslandUnavailableReason {
    /// Repository path does not exist.
    RepoNotFound,
    /// Repository exists but could not be read.
    RepoUnreadable,
    /// Access to the repository or a required file was denied.
    PermissionDenied,
    /// A manifest exists but cannot be parsed.
    InvalidManifest,
    /// Scan budget (`MAX_REPO_SCAN_DURATION`) was exhausted.
    ScanTimeout,
    /// A bounded traversal, manifest, text, module or edge limit was reached.
    ScanLimit,
}

/// Detected technology ecosystem of a repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CityEcosystem {
    /// Rust workspace or package.
    Rust,
    /// Node / TypeScript (including Electron).
    Node,
    /// Python project (`pyproject.toml`).
    Python,
    /// Go module (`go.mod`).
    Go,
    /// .NET solution or project.
    Dotnet,
    /// Several ecosystems detected at once (the EvoHime checkout).
    Mixed,
    /// No recognized manifest; generic top-level grouping.
    Generic,
}

/// Functional district of a module inside an island.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CityDistrictKind {
    /// Core runtime crates.
    Core,
    /// Electron shell and UI surfaces.
    Shell,
    /// Storage and memory layers.
    Memory,
    /// Tool catalogs and tool runtime.
    Tools,
    /// Voice and listener subsystems.
    Voice,
    /// Process lifecycle, IPC and supervision.
    Runtime,
    /// User-facing applications and CLIs.
    App,
    /// Shared packages.
    Packages,
    /// Documentation trees.
    Docs,
    /// Anything not covered by the named districts.
    Other,
}

/// Kind of a building (module) inside an island.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CityBuildingKind {
    /// The central citadel (`evohime-core`, `evohime-hive`).
    Citadel,
    /// Runnable service or command-line entry point.
    Service,
    /// Library crate or package.
    Library,
    /// UI module (Electron renderer / shell).
    Ui,
    /// Storage backend.
    Storage,
    /// Transport or gateway layer (desktop IPC, model gateway).
    Gateway,
    /// Long-running worker (supervisor, updater, listener).
    Worker,
    /// Documentation tree of the repository (`docs/`).
    Docs,
    /// Secondary module without a named role.
    Module,
}

/// Kind of an edge between two buildings of the same island.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CityEdgeKind {
    /// Compile-time or package dependency.
    Dependency,
    /// IPC transport relation (desktop IPC, control pipes).
    Ipc,
    /// Runtime supervision relation.
    Runtime,
}

/// One city district inside an island.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CityDistrict {
    /// Stable district identifier (the district kind name).
    pub id: String,
    /// Human-readable label.
    pub label: String,
    /// Functional kind of the district.
    pub kind: CityDistrictKind,
}

/// One building (module) inside an island.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CityBuilding {
    /// Normalized relative POSIX path of the module inside the repository
    /// (for example `"crates/evohime-hive"`). Stable across background
    /// rescaffolding, so inspector selection survives updates.
    pub id: String,
    /// Display name of the module.
    pub name: String,
    /// Identifier of the parent [`CityDistrict`].
    pub district_id: String,
    /// Building kind.
    pub kind: CityBuildingKind,
    /// Normalized relative POSIX path of the module root.
    pub relative_path: String,
    /// Number of source files counted inside the module.
    pub file_count: u32,
    /// Approximate number of text lines counted inside the module.
    pub line_count: u64,
    /// Integer building height in basis points (`150..=1000`, `1000` = 1.00).
    pub height_weight_bp: u16,
    /// Primary language of the module (`"rust"`, `"typescript"`, ...).
    pub language: String,
    /// Relative paths of counted source files (one future file house each),
    /// canonically sorted and bounded by [`MAX_FILES_PER_MODULE`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub file_houses: Vec<String>,
}

/// One dependency/IPC edge between two buildings of the same island.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CityEdge {
    /// Identifier of the source building; must exist in the same island.
    pub from_id: String,
    /// Identifier of the target building; must exist in the same island and
    /// differ from `from_id` (self-edges are forbidden).
    pub to_id: String,
    /// Edge kind.
    pub kind: CityEdgeKind,
    /// Saturated visual weight (`1..=100`).
    pub weight: u16,
}

/// Queen-approved, architect-authored plan for one project's city and workers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HiveCityBlueprint {
    /// Blueprint schema version.
    pub schema_version: u32,
    /// Project modules selected from the actual checkout, in visual order.
    pub modules: Vec<HiveCityBlueprintModule>,
    /// AI-designed visual districts. Module membership is declared by each module.
    pub sectors: Vec<HiveCityBlueprintSector>,
    /// AI-designed worker groups. Each role can be used by `hive_delegate_agent`.
    pub worker_groups: Vec<HiveCityBlueprintWorkerGroup>,
    /// Architectural relations between modules.
    pub edges: Vec<HiveCityBlueprintEdge>,
}

/// One architect-selected project module and its visual identity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HiveCityBlueprintModule {
    /// Exact relative POSIX path of a real module directory in the project.
    pub path: String,
    /// Human-readable name chosen by the architect.
    pub name: String,
    /// AI-selected visual kind; the renderer treats unknown kinds generically.
    pub kind: String,
    /// Identifier of the AI-selected city sector.
    pub sector_id: String,
    /// Language or content type selected from the project's evidence.
    pub language: String,
}

/// AI-designed visual sector grouping project modules on the city map.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HiveCityBlueprintSector {
    /// Stable identifier within the project blueprint.
    pub id: String,
    /// Human-readable display label chosen by the architect.
    pub label: String,
    /// Accent hue in degrees (`0..=359`).
    pub accent_hue: u16,
}

/// AI-designed worker group linked to the role registry and task router.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HiveCityBlueprintWorkerGroup {
    /// Stable role slug accepted by `hive_register_role`.
    pub role_id: String,
    /// Human-readable display label for this worker sector.
    pub label: String,
    /// Purpose and task domain used by the Queen when routing work.
    pub objective: String,
    /// Project modules this group is responsible for.
    pub module_paths: Vec<String>,
    /// Preferred concurrency for this role, bounded by the Hive settings.
    pub capacity: u16,
}

/// One architect-identified relation between two displayed modules.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HiveCityBlueprintEdge {
    /// Exact relative path of the source module.
    pub from: String,
    /// Exact relative path of the target module.
    pub to: String,
    /// AI-selected relationship label.
    pub kind: String,
}

/// Extracts and validates the explicit blueprint block in a completed Survey.
pub fn parse_hive_city_blueprint(summary: &str) -> Option<HiveCityBlueprint> {
    checked_city_blueprint(summary).ok()
}

pub(crate) fn checked_city_blueprint(summary: &str) -> Result<HiveCityBlueprint, String> {
    const OPEN: &str = "<hive_city_blueprint>";
    const CLOSE: &str = "</hive_city_blueprint>";
    let start = summary
        .find(OPEN)
        .ok_or("missing blueprint opening tag")?
        .saturating_add(OPEN.len());
    let end = summary[start..]
        .find(CLOSE)
        .ok_or("missing blueprint closing tag")?
        .saturating_add(start);
    let encoded = summary[start..end].trim();
    let unfenced = encoded
        .strip_prefix("```json")
        .or_else(|| encoded.strip_prefix("```JSON"))
        .or_else(|| encoded.strip_prefix("```"))
        .unwrap_or(encoded)
        .trim();
    let json = unfenced.strip_suffix("```").unwrap_or(unfenced).trim();
    let blueprint: HiveCityBlueprint = serde_json::from_str(json).map_err(|error| {
        format!(
            "invalid blueprint JSON or schema at line {}, column {}",
            error.line(),
            error.column()
        )
    })?;
    validate_hive_city_blueprint_shape(&blueprint)?;
    Ok(blueprint)
}

/// File statistics for one module selected by the AI-authored city blueprint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HiveCityBlueprintModuleStats {
    /// AI-selected project module.
    pub path: String,
    /// Number of bounded source files attributed to this module.
    pub file_count: u32,
    /// Approximate source line count.
    pub line_count: u64,
    /// Bounded relative paths used for file-access routing.
    pub file_houses: Vec<String>,
}

/// Bounded checkout inventory for an AI-authored city blueprint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HiveCityBlueprintInventory {
    /// Statistics in the same order as the model-selected modules.
    pub modules: Vec<HiveCityBlueprintModuleStats>,
    /// Bounded source file count for the checkout.
    pub total_files: u32,
    /// Approximate total source line count for the checkout.
    pub total_lines: u64,
}

/// Returns a normalized, shape-checked blueprint with module paths independently
/// checked in the checkout, without running the advisory statistics scanner.
pub(crate) fn checked_blueprint_checkout(
    checkout_root: &Path,
    blueprint: &HiveCityBlueprint,
) -> Option<HiveCityBlueprint> {
    let blueprint = normalized_blueprint_paths(blueprint)?;
    if validate_hive_city_blueprint_shape(&blueprint).is_err() {
        return None;
    }
    let root = fs::canonicalize(checkout_root).ok()?;
    if !fs::metadata(&root).ok()?.is_dir() {
        return None;
    }
    let mut selected = BTreeSet::new();
    for module in &blueprint.modules {
        let path = validate_blueprint_path(&root, &module.path)?;
        if !selected.insert(path) {
            return None;
        }
    }
    for group in &blueprint.worker_groups {
        for path in &group.module_paths {
            let normalized = normalized_blueprint_path(path)?;
            if !selected.contains(&normalized) {
                return None;
            }
        }
    }

    Some(blueprint)
}

/// Validates an AI-authored city plan against the actual checkout and gathers
/// bounded statistics without limiting the model to recognized manifest types.
pub fn inspect_hive_city_blueprint(
    checkout_root: &Path,
    blueprint: &HiveCityBlueprint,
) -> Option<HiveCityBlueprintInventory> {
    let blueprint = checked_blueprint_checkout(checkout_root, blueprint)?;
    let root = fs::canonicalize(checkout_root).ok()?;

    let mut walked = Vec::new();
    let deadline = Instant::now() + MAX_TOTAL_SCAN_DURATION;
    // Statistics are advisory. A slow or unreadable subtree cannot veto the
    // model's safe, existing module selection.
    let _ = walk_source_files(
        &root,
        "",
        0,
        &mut walked,
        ScanBudget {
            deadline: Some(deadline),
            coverage: None,
        },
    );

    let mut counts: BTreeMap<String, (u32, u64, Vec<String>)> = blueprint
        .modules
        .iter()
        .map(|module| (module.path.clone(), (0, 0, Vec::new())))
        .collect();
    for file in &walked {
        let owner = blueprint
            .modules
            .iter()
            .filter(|module| module_path_owns_file(&file.relative_path, &module.path))
            .max_by_key(|module| module.path.len());
        let Some(owner) = owner else {
            continue;
        };
        let Some((file_count, line_count, houses)) = counts.get_mut(&owner.path) else {
            continue;
        };
        *file_count = file_count.saturating_add(1);
        *line_count = line_count.saturating_add(
            count_file_lines(
                &file.absolute_path,
                &file.extension,
                ScanBudget {
                    deadline: Some(deadline),
                    coverage: None,
                },
            )
            .ok()
            .flatten()
            .unwrap_or(0),
        );
        if houses.len() < MAX_FILES_PER_MODULE {
            houses.push(file.relative_path.clone());
        }
    }

    let mut total_lines = 0u64;
    let modules = blueprint
        .modules
        .iter()
        .map(|module| {
            let (file_count, line_count, mut file_houses) =
                counts.remove(&module.path).unwrap_or_default();
            total_lines = total_lines.saturating_add(line_count);
            file_houses.sort();
            file_houses.dedup();
            HiveCityBlueprintModuleStats {
                path: module.path.clone(),
                file_count,
                line_count,
                file_houses,
            }
        })
        .collect();

    Some(HiveCityBlueprintInventory {
        modules,
        total_files: u32::try_from(walked.len()).unwrap_or(u32::MAX),
        total_lines,
    })
}

fn validate_hive_city_blueprint_shape(blueprint: &HiveCityBlueprint) -> Result<(), String> {
    if blueprint.schema_version != 2
        || blueprint.modules.is_empty()
        || blueprint.modules.len() > MAX_BUILDINGS_PER_ISLAND
        || blueprint.sectors.is_empty()
        || blueprint.sectors.len() > MAX_AI_CITY_SECTORS
        || blueprint.worker_groups.is_empty()
        || blueprint.worker_groups.len() > MAX_AI_WORKER_GROUPS
        || blueprint.edges.len() > MAX_EDGES_PER_ISLAND
    {
        return Err("invalid blueprint version or collection size".to_owned());
    }
    let mut module_paths = BTreeSet::new();
    let mut sector_ids = BTreeSet::new();
    let mut used_sector_ids = BTreeSet::new();
    let mut role_ids = BTreeSet::new();
    let mut worker_group_labels = BTreeSet::new();
    let mut edge_keys = BTreeSet::new();
    for sector in &blueprint.sectors {
        if !valid_blueprint_id(&sector.id)
            || !valid_blueprint_label(&sector.label)
            || sector.accent_hue > 359
            || !sector_ids.insert(sector.id.as_str())
        {
            return Err("invalid or duplicate sector".to_owned());
        }
    }
    for module in &blueprint.modules {
        let Some(path) = normalized_blueprint_path(&module.path) else {
            return Err("invalid module path".to_owned());
        };
        if !valid_blueprint_label(&module.name)
            || !valid_blueprint_label(&module.kind)
            || !valid_blueprint_label(&module.language)
            || !sector_ids.contains(module.sector_id.as_str())
            || !module_paths.insert(path)
        {
            return Err("invalid module metadata, sector or duplicate path".to_owned());
        }
        used_sector_ids.insert(module.sector_id.as_str());
    }
    if sector_ids.iter().any(|id| !used_sector_ids.contains(id)) {
        return Err("unused sector".to_owned());
    }
    for edge in &blueprint.edges {
        let (Some(from), Some(to)) = (
            normalized_blueprint_path(&edge.from),
            normalized_blueprint_path(&edge.to),
        ) else {
            return Err("invalid edge path".to_owned());
        };
        if from == to
            || !module_paths.contains(&from)
            || !module_paths.contains(&to)
            || !valid_blueprint_label(&edge.kind)
            || !edge_keys.insert((from, to, edge.kind.clone()))
        {
            return Err("invalid or duplicate edge".to_owned());
        }
    }
    for (index, group) in blueprint.worker_groups.iter().enumerate() {
        if !valid_blueprint_text(&group.objective, MAX_OBJECTIVE_CHARS) {
            return Err(format!("worker_groups[{index}].objective must contain 1..={MAX_OBJECTIVE_CHARS} characters without controls (chars={})", group.objective.chars().count()));
        }
        if !valid_role_id(&group.role_id)
            || !valid_blueprint_label(&group.label)
            || group.capacity == 0
            || group.capacity > MAX_AI_WORKER_GROUP_CAPACITY
            || group.module_paths.is_empty()
            || !role_ids.insert(group.role_id.as_str())
            || !worker_group_labels.insert(group.label.trim())
            || group.module_paths.iter().any(|path| {
                normalized_blueprint_path(path)
                    .is_none_or(|normalized| !module_paths.contains(&normalized))
            })
        {
            return Err("invalid worker group metadata, capacity or module reference".to_owned());
        }
    }
    Ok(())
}

fn valid_blueprint_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 48
        && value.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_' || byte == b'-'
        })
}

fn valid_role_id(value: &str) -> bool {
    value.len() >= 2 && valid_blueprint_id(value)
}

fn valid_blueprint_label(value: &str) -> bool {
    valid_blueprint_text(value, MAX_SCHEMA_STRING_CHARS)
}

fn valid_blueprint_text(value: &str, limit: usize) -> bool {
    !value.trim().is_empty()
        && value.chars().count() <= limit
        && !value.chars().any(char::is_control)
}

/// Normalizes an AI-authored blueprint path.
///
/// Cosmetic deviations from model output are tolerated: surrounding
/// whitespace, Windows separators and trailing separators. Safety constraints
/// stay strict: absolute paths, traversal (`..`), `.` segments (except the
/// whole-repo `.`) and Windows drive or stream markers (`:`) are rejected.
fn normalized_blueprint_path(raw: &str) -> Option<String> {
    let path = raw.trim().replace('\\', "/");
    if path == "." {
        return Some(path);
    }
    // A trailing separator is a common cosmetic deviation from model output;
    // leading separators and traversal stay rejected.
    let path = path.trim_end_matches('/');
    if path.is_empty() || path.starts_with('/') {
        return None;
    }
    if path == "." {
        return Some(path.to_owned());
    }
    let mut normalized = String::with_capacity(path.len());
    for (index, part) in path.split('/').enumerate() {
        if part.is_empty() || part == "." || part == ".." || part.contains(':') {
            return None;
        }
        if index > 0 {
            normalized.push('/');
        }
        normalized.push_str(part);
    }
    (!normalized.is_empty()).then_some(normalized)
}

/// Returns a copy of the blueprint with every module, edge and worker-group
/// path normalized the same way [`inspect_hive_city_blueprint`] normalizes
/// them. Returns `None` when any path is invalid.
pub fn normalized_blueprint_paths(blueprint: &HiveCityBlueprint) -> Option<HiveCityBlueprint> {
    let mut blueprint = blueprint.clone();
    for module in &mut blueprint.modules {
        module.path = normalized_blueprint_path(&module.path)?;
    }
    for edge in &mut blueprint.edges {
        edge.from = normalized_blueprint_path(&edge.from)?;
        edge.to = normalized_blueprint_path(&edge.to)?;
    }
    for group in &mut blueprint.worker_groups {
        let mut paths = Vec::with_capacity(group.module_paths.len());
        for path in &group.module_paths {
            paths.push(normalized_blueprint_path(path)?);
        }
        group.module_paths = paths;
    }
    Some(blueprint)
}

fn validate_blueprint_path(root: &Path, raw: &str) -> Option<String> {
    let path = normalized_blueprint_path(raw)?;
    let root = fs::canonicalize(root).ok()?;
    let candidate = if path == "." {
        root.clone()
    } else {
        let mut current = root.clone();
        for component in path.split('/') {
            current.push(component);
            let metadata = fs::symlink_metadata(&current).ok()?;
            if metadata.file_type().is_symlink() {
                return None;
            }
        }
        current
    };
    let metadata = fs::symlink_metadata(&candidate).ok()?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return None;
    }
    let canonical = fs::canonicalize(&candidate).ok()?;
    canonical.starts_with(&root).then_some(path)
}

fn module_path_owns_file(file_path: &str, module_path: &str) -> bool {
    if module_path == "." {
        return true;
    }
    file_path == module_path
        || file_path
            .strip_prefix(module_path)
            .is_some_and(|suffix| suffix.starts_with('/'))
}

/// One island: the capital or a satellite city of the archipelago.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CityIsland {
    /// Stable public identifier (`"capital-evohime"` or `"sat-<16 hex>"`).
    pub id: String,
    /// Display name of the island.
    pub name: String,
    /// Island role in the archipelago.
    pub role: CityIslandRole,
    /// Provenance of the structure.
    pub source: CityIslandSource,
    /// Opaque identifier of the exact configured workspace reference; never a local path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_key: Option<String>,
    /// Availability status.
    pub status: CityIslandStatus,
    /// Diagnostic reason when `status` is `unavailable`.
    pub reason: Option<CityIslandUnavailableReason>,
    /// Detected ecosystem of the repository.
    pub ecosystem: CityEcosystem,
    /// Deterministic hash of the structural content (32 lowercase hex chars).
    pub structure_hash: String,
    /// Canonical revision hash: structure plus volatile metrics (file and line
    /// counts); excludes `generated_at_ms`.
    pub revision_hash: String,
    /// Deterministic accent hue in degrees `0..=359`.
    pub accent_hue: u16,
    /// Districts of the city, canonically sorted by `id`.
    pub districts: Vec<CityDistrict>,
    /// Buildings of the city, canonically sorted by `(district_id, id)`.
    pub buildings: Vec<CityBuilding>,
    /// Edges of the city, canonically sorted by `(from_id, to_id, kind)`.
    pub edges: Vec<CityEdge>,
    /// Total number of counted source files.
    pub total_files: u32,
    /// Approximate total number of counted text lines.
    pub total_lines: u64,
}

/// Versioned snapshot of the whole archipelago served over
/// `HiveObservationControlRequest::GetCityMap`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HiveCityMapSnapshot {
    /// Schema version; see [`HIVE_CITY_MAP_SCHEMA_VERSION`].
    pub schema_version: u32,
    /// Wall-clock generation time in Unix milliseconds; volatile field,
    /// excluded from `revision_hash`.
    pub generated_at_ms: i64,
    /// Deterministic snapshot revision hash (32 lowercase hex chars).
    pub revision_hash: String,
    /// The EvoHime capital island.
    pub capital: CityIsland,
    /// Satellite islands, canonically sorted by `(id, name)`.
    pub satellites: Vec<CityIsland>,
}

/// Validation error of the city-map contract.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CityMapError {
    /// A field value is outside its documented range.
    #[error("city map value out of range: {0}")]
    ValueOutOfRange(&'static str),
    /// An edge references a missing building or itself.
    #[error("city map edge references missing building: {0}")]
    EdgeReference(String),
    /// A contract string exceeds its bounded length.
    #[error("city map string is unbounded: {0}")]
    UnboundedString(&'static str),
}

/// Validates one island against the documented field ranges and edge rules.
pub fn validate_island(island: &CityIsland) -> Result<(), CityMapError> {
    if (island.status == CityIslandStatus::Ready) != island.reason.is_none() {
        return Err(CityMapError::ValueOutOfRange("island.reason"));
    }
    if island.accent_hue > 360 {
        return Err(CityMapError::ValueOutOfRange("accent_hue"));
    }
    for district in &island.districts {
        if district.id.is_empty() || district.id.chars().count() > MAX_SCHEMA_STRING_CHARS {
            return Err(CityMapError::UnboundedString("district.id"));
        }
    }
    for building in &island.buildings {
        if building.id.contains("..") || building.id.chars().count() > MAX_SCHEMA_STRING_CHARS {
            return Err(CityMapError::UnboundedString("building.id"));
        }
        if building.height_weight_bp < 150 || building.height_weight_bp > 1000 {
            return Err(CityMapError::ValueOutOfRange("height_weight_bp"));
        }
        if !island
            .districts
            .iter()
            .any(|d| d.id == building.district_id)
        {
            return Err(CityMapError::EdgeReference(building.id.clone()));
        }
    }
    for edge in &island.edges {
        if edge.weight == 0 || edge.weight > 100 {
            return Err(CityMapError::ValueOutOfRange("edge.weight"));
        }
        if edge.from_id == edge.to_id {
            return Err(CityMapError::EdgeReference(edge.from_id.clone()));
        }
        let known = |id: &str| island.buildings.iter().any(|b| b.id == id);
        if !known(&edge.from_id) || !known(&edge.to_id) {
            return Err(CityMapError::EdgeReference(edge.from_id.clone()));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Canonical assembly, hashes and saturation
// ---------------------------------------------------------------------------

fn saturate_weight(raw: u64, base: u16) -> u16 {
    let encoded = raw.min(u64::from(u16::MAX - 1));
    let base = u64::from(base);
    u16::try_from(base.saturating_add(encoded % 50))
        .unwrap_or(100)
        .clamp(1, 100)
}

fn dedupe_edges(edges: Vec<CityEdge>) -> Vec<CityEdge> {
    let mut seen = BTreeSet::new();
    let mut unique = Vec::with_capacity(edges.len());
    for mut edge in edges {
        if edge.from_id == edge.to_id {
            continue;
        }
        edge.weight = edge.weight.clamp(1, 100);
        let key = (edge.from_id.clone(), edge.to_id.clone(), edge.kind);
        if seen.insert(key) {
            unique.push(edge);
        }
    }
    unique
}

fn structure_hash_content(island_id: &str, role: CityIslandRole) -> String {
    format!(
        "schema={};island={};role={:?}",
        HIVE_CITY_MAP_SCHEMA_VERSION, island_id, role
    )
}

/// Sorts collections canonically, saturates weights, normalizes heights and
/// computes `structure_hash`. Buildings/edges must already be complete. This
/// is the single source of determinism for island projection.
fn finalize_island(island: &mut CityIsland) {
    island.districts.sort_by(|a, b| a.id.cmp(&b.id));
    island.districts.dedup_by(|a, b| a.id == b.id);
    island.buildings.sort_by(|a, b| {
        (a.district_id.as_str(), a.id.as_str()).cmp(&(b.district_id.as_str(), b.id.as_str()))
    });
    island.edges = dedupe_edges(std::mem::take(&mut island.edges));
    island.edges.sort_by(|a, b| {
        (a.from_id.as_str(), a.to_id.as_str(), a.kind).cmp(&(
            b.from_id.as_str(),
            b.to_id.as_str(),
            b.kind,
        ))
    });
    // Heights: integer basis points relative to the largest building.
    let max_lines = island
        .buildings
        .iter()
        .map(|b| b.line_count)
        .max()
        .unwrap_or(1)
        .max(1);
    for building in &mut island.buildings {
        let scaled = building.line_count.saturating_mul(850) / max_lines;
        let normalized = u32::try_from(scaled).unwrap_or(850).min(850);
        building.height_weight_bp = u16::try_from(150 + normalized).unwrap_or(1000).min(1000);
    }
    let mut content = structure_hash_content(&island.id, island.role);
    for district in &island.districts {
        content.push_str(&format!(";d:{}:{:?}", district.id, district.kind));
    }
    for building in &island.buildings {
        content.push_str(&format!(
            ";b:{}:{}:{}",
            building.id, building.district_id, building.kind as u8
        ));
    }
    for edge in &island.edges {
        content.push_str(&format!(
            ";e:{}>{}:{:?}",
            edge.from_id, edge.to_id, edge.kind
        ));
    }
    island.structure_hash = fnv_hex(fnv1a_128(content.as_bytes()));
    island.accent_hue = u16::try_from(fnv1a_128(island.id.as_bytes()) % 360).unwrap_or(0);
}

/// Computes `revision_hash` after the structural content including volatile
/// metric fields (file/line counts). `generated_at_ms` is never included.
fn compute_revision_hash(island: &CityIsland) -> String {
    let mut content = format!(
        "rev={};structure={};files={};lines={};scope={:?};reason={:?}",
        island.structure_hash,
        island.status as u8,
        island.total_files,
        island.total_lines,
        island.workspace_key,
        island.reason
    );
    for building in &island.buildings {
        content.push_str(&format!(
            ";bm:{}:{}:{}",
            building.id, building.file_count, building.line_count
        ));
    }
    fnv_hex(fnv1a_128(content.as_bytes()))
}

fn compute_snapshot_revision_hash(capital: &CityIsland, satellites: &[CityIsland]) -> String {
    let mut content = format!(
        "snap={};cap={}",
        HIVE_CITY_MAP_SCHEMA_VERSION, capital.revision_hash
    );
    for satellite in satellites {
        content.push_str(&format!(
            ";sat={}:{}",
            satellite.id, satellite.revision_hash
        ));
    }
    fnv_hex(fnv1a_128(content.as_bytes()))
}

/// Fills in the derived fields of a [`CityIsland`] (sorting, hashes, heights,
/// status consistency) before publishing it.
pub fn prepare_island(mut island: CityIsland) -> CityIsland {
    if island.status == CityIslandStatus::Unavailable {
        island
            .reason
            .get_or_insert(CityIslandUnavailableReason::RepoUnreadable);
        island.districts.clear();
        island.buildings.clear();
        island.edges.clear();
    }
    finalize_island(&mut island);
    island.revision_hash = compute_revision_hash(&island);
    island
}

/// Binds the scanned island to the exact registered workspace reference without exposing a path.
pub fn bind_island_to_workspace(mut island: CityIsland, workspace: &str) -> CityIsland {
    island.workspace_key = Some(fnv_hex(fnv1a_128(workspace.trim().as_bytes())));
    prepare_island(island)
}

/// Assembles a snapshot from a prepared capital and prepared satellites,
/// enforcing canononical sorting, the satellite cap, and the payload budget.
pub fn assemble_snapshot(
    capital: CityIsland,
    mut satellites: Vec<CityIsland>,
    generated_at_ms: i64,
) -> HiveCityMapSnapshot {
    for satellite in &mut satellites {
        if satellite.role != CityIslandRole::Satellite {
            satellite.role = CityIslandRole::Satellite;
        }
    }
    satellites
        .sort_by(|a, b| (a.id.as_str(), a.name.as_str()).cmp(&(b.id.as_str(), b.name.as_str())));
    satellites.truncate(MAX_SATELLITES);
    let snapshot = HiveCityMapSnapshot {
        schema_version: HIVE_CITY_MAP_SCHEMA_VERSION,
        generated_at_ms,
        revision_hash: compute_snapshot_revision_hash(&capital, &satellites),
        capital,
        satellites,
    };
    fit_snapshot_to_payload(snapshot)
}

/// Deterministically truncates a snapshot so its serialized JSON fits
/// [`MAX_CITY_MAP_PAYLOAD_BYTES`]. Truncation order:
/// 1. drop satellite edges with the lowest `weight` first (batches), then
///    satellite secondary `module` buildings with the lowest `line_count`
///    (together with edges referencing them);
/// 2. only then the same for the capital (the capital is prioritized);
/// 3. extreme fallback: the embedded capital alone.
pub fn fit_snapshot_to_payload(mut snapshot: HiveCityMapSnapshot) -> HiveCityMapSnapshot {
    if serialized_len(&snapshot) <= MAX_CITY_MAP_PAYLOAD_BYTES {
        return snapshot;
    }
    let mut satellite_prune_passes = 0u8;
    loop {
        if serialized_len(&snapshot) <= MAX_CITY_MAP_PAYLOAD_BYTES {
            snapshot.revision_hash =
                compute_snapshot_revision_hash(&snapshot.capital, &snapshot.satellites);
            return snapshot;
        }
        if satellite_prune_passes < 3 {
            prune_satellite_payload(&mut snapshot.satellites);
            satellite_prune_passes = satellite_prune_passes.saturating_add(1);
            if serialized_len(&snapshot) <= MAX_CITY_MAP_PAYLOAD_BYTES {
                snapshot.revision_hash =
                    compute_snapshot_revision_hash(&snapshot.capital, &snapshot.satellites);
                return snapshot;
            }
        }
        if reduce_capital_payload(&mut snapshot.capital) {
            continue;
        }
        // Extreme fallback (embedded capital alone always fits comfortably).
        let capital = if snapshot.capital.source == CityIslandSource::LiveWorkspace {
            let mut unavailable = unavailable_island(
                snapshot.capital.id.clone(),
                snapshot.capital.name.clone(),
                snapshot.capital.role,
                CityIslandUnavailableReason::ScanLimit,
            );
            unavailable
                .workspace_key
                .clone_from(&snapshot.capital.workspace_key);
            prepare_island(unavailable)
        } else {
            embedded_capital_island()
        };
        let fallback = HiveCityMapSnapshot {
            schema_version: HIVE_CITY_MAP_SCHEMA_VERSION,
            generated_at_ms: snapshot.generated_at_ms,
            revision_hash: String::new(),
            capital,
            satellites: Vec::new(),
        };
        return HiveCityMapSnapshot {
            revision_hash: compute_snapshot_revision_hash(&fallback.capital, &[]),
            ..fallback
        };
    }
}

/// Drops one pruning batch from every satellite island that still carries
/// removable payload; islands keep their metadata even at zero structure.
fn prune_satellite_payload(satellites: &mut [CityIsland]) {
    for island in satellites.iter_mut() {
        if !island.edges.is_empty() {
            island.edges.sort_by_key(|edge| edge.weight);
            let cut = island.edges.len().div_ceil(4).max(1);
            island.edges.drain(..cut);
            mark_payload_limited(island);
            continue;
        }
        if drop_secondary_buildings(island) {
            mark_payload_limited(island);
        }
    }
}

fn reduce_capital_payload(capital: &mut CityIsland) -> bool {
    if !capital.edges.is_empty() {
        capital.edges.sort_by_key(|edge| edge.weight);
        let cut = capital.edges.len().div_ceil(4).max(1);
        capital.edges.drain(..cut);
        mark_payload_limited(capital);
        return true;
    }
    let reduced = drop_secondary_buildings(capital);
    if reduced {
        mark_payload_limited(capital);
    }
    reduced
}

fn mark_payload_limited(island: &mut CityIsland) {
    if island.status == CityIslandStatus::Ready {
        island.status = CityIslandStatus::Partial;
        island.reason = Some(CityIslandUnavailableReason::ScanLimit);
    }
    finalize_island(island);
    island.revision_hash = compute_revision_hash(island);
}

/// Removes secondary `module` buildings with the lowest `line_count` (a
/// quarter batch) and every edge that referenced them. Returns `true` when
/// anything was removed.
fn drop_secondary_buildings(island: &mut CityIsland) -> bool {
    let mut candidates: Vec<&CityBuilding> = island
        .buildings
        .iter()
        .filter(|building| building.kind == CityBuildingKind::Module)
        .collect();
    if candidates.is_empty() {
        return false;
    }
    candidates.sort_by(|a, b| (b.line_count, a.id.as_str()).cmp(&(a.line_count, b.id.as_str())));
    let cut = candidates.len().div_ceil(4).max(1);
    let remove: BTreeSet<String> = candidates
        .into_iter()
        .take(cut)
        .map(|building| building.id.clone())
        .collect();
    island
        .buildings
        .retain(|building| !remove.contains(&building.id));
    island
        .edges
        .retain(|edge| !remove.contains(&edge.from_id) && !remove.contains(&edge.to_id));
    true
}

fn serialized_len(snapshot: &HiveCityMapSnapshot) -> usize {
    serde_json::to_vec(snapshot)
        .map(|bytes| bytes.len())
        .unwrap_or(usize::MAX)
}

// ---------------------------------------------------------------------------
// Isolated island producers
// ---------------------------------------------------------------------------

/// Builds an island that reflects an unavailable repository.
pub fn unavailable_island(
    id: String,
    name: String,
    role: CityIslandRole,
    reason: CityIslandUnavailableReason,
) -> CityIsland {
    prepare_island(CityIsland {
        id,
        name: sanitize_schema_string(&name),
        role,
        source: CityIslandSource::LiveWorkspace,
        workspace_key: None,
        status: CityIslandStatus::Unavailable,
        reason: Some(reason),
        ecosystem: CityEcosystem::Generic,
        structure_hash: String::new(),
        revision_hash: String::new(),
        accent_hue: 0,
        districts: Vec::new(),
        buildings: Vec::new(),
        edges: Vec::new(),
        total_files: 0,
        total_lines: 0,
    })
}

/// Public identifier of a satellite island derived from the canonical
/// normalized repository path: `"sat-"` plus the first 16 hex characters of
/// the FNV-1a 128-bit hash of that path.
pub fn satellite_id_for(canonical_path: &str) -> String {
    format!(
        "sat-{}",
        fnv_hex_short(fnv1a_128(canonical_path.as_bytes()), 16)
    )
}

/// Builds the built-in canonical capital manifest when no project checkout is
/// configured for the city map.
pub fn embedded_capital_island() -> CityIsland {
    let entries: &[(&str, CityBuildingKind, CityDistrictKind, &str)] = &[
        (
            "crates/evohime-core",
            CityBuildingKind::Citadel,
            CityDistrictKind::Core,
            "rust",
        ),
        (
            "crates/evohime-hive",
            CityBuildingKind::Citadel,
            CityDistrictKind::Core,
            "rust",
        ),
        (
            "crates/desktop-ipc",
            CityBuildingKind::Gateway,
            CityDistrictKind::Runtime,
            "rust",
        ),
        (
            "crates/evohime-supervisor",
            CityBuildingKind::Worker,
            CityDistrictKind::Runtime,
            "rust",
        ),
        (
            "crates/evohime-local-storage",
            CityBuildingKind::Storage,
            CityDistrictKind::Memory,
            "rust",
        ),
        (
            "crates/permissions",
            CityBuildingKind::Library,
            CityDistrictKind::Core,
            "rust",
        ),
        (
            "crates/tool-runtime",
            CityBuildingKind::Library,
            CityDistrictKind::Tools,
            "rust",
        ),
        (
            "crates/model-gateway",
            CityBuildingKind::Gateway,
            CityDistrictKind::Core,
            "rust",
        ),
        (
            "crates/evohime-listener",
            CityBuildingKind::Worker,
            CityDistrictKind::Voice,
            "rust",
        ),
        (
            "crates/evohime-listener-audio",
            CityBuildingKind::Library,
            CityDistrictKind::Voice,
            "rust",
        ),
        (
            "crates/evohime-listener-contract",
            CityBuildingKind::Library,
            CityDistrictKind::Voice,
            "rust",
        ),
        (
            "crates/evohime-listener-ipc",
            CityBuildingKind::Gateway,
            CityDistrictKind::Voice,
            "rust",
        ),
        (
            "crates/evohime-updater",
            CityBuildingKind::Worker,
            CityDistrictKind::App,
            "rust",
        ),
        (
            "crates/evohime-update-agent",
            CityBuildingKind::Worker,
            CityDistrictKind::App,
            "rust",
        ),
        (
            "crates/evohime-cli",
            CityBuildingKind::Service,
            CityDistrictKind::App,
            "rust",
        ),
        (
            "crates/evohime-cli-contract",
            CityBuildingKind::Library,
            CityDistrictKind::App,
            "rust",
        ),
        (
            "crates/evohime-cli-protocol",
            CityBuildingKind::Library,
            CityDistrictKind::App,
            "rust",
        ),
        (
            "crates/evohime-hive-contract",
            CityBuildingKind::Library,
            CityDistrictKind::Core,
            "rust",
        ),
        (
            "crates/evohime-remote",
            CityBuildingKind::Library,
            CityDistrictKind::Core,
            "rust",
        ),
        (
            "crates/evohime-receipts",
            CityBuildingKind::Library,
            CityDistrictKind::Core,
            "rust",
        ),
        (
            "crates/evohime-model-provenance",
            CityBuildingKind::Library,
            CityDistrictKind::Core,
            "rust",
        ),
        (
            "crates/evohime-eval",
            CityBuildingKind::Library,
            CityDistrictKind::Core,
            "rust",
        ),
        (
            "crates/context-budget",
            CityBuildingKind::Library,
            CityDistrictKind::Core,
            "rust",
        ),
        (
            "crates/test-stub-exitcode",
            CityBuildingKind::Library,
            CityDistrictKind::Other,
            "rust",
        ),
        (
            "desktop/evohime-electron",
            CityBuildingKind::Ui,
            CityDistrictKind::Shell,
            "typescript",
        ),
    ];
    let mut districts: BTreeMap<String, CityDistrict> = BTreeMap::new();
    let mut buildings = Vec::new();
    for (index, (relative_path, kind, district_kind, language)) in entries.iter().enumerate() {
        let district = districts
            .entry(district_kind_label(*district_kind))
            .or_insert_with(|| CityDistrict {
                id: district_kind_label(*district_kind),
                label: district_label(*district_kind),
                kind: *district_kind,
            })
            .clone();
        let name = relative_path.rsplit('/').next().unwrap_or(relative_path);
        buildings.push(CityBuilding {
            id: (*relative_path).to_owned(),
            name: sanitize_schema_string(name),
            district_id: district.id,
            kind: *kind,
            relative_path: (*relative_path).to_owned(),
            file_count: 0,
            // Deterministic pseudo-metric for the offline silhouette: stable
            // indices reproduce recognizable city proportions.
            line_count: u64::try_from(entries.len() - index).unwrap_or(1),
            height_weight_bp: 150,
            language: (*language).to_owned(),
            file_houses: Vec::new(),
        });
    }
    // Deterministic architecture spine of the embedded capital, so the map
    // always shows the core IPC and dependency relations even offline.
    let capital_edges: &[(&str, &str, CityEdgeKind)] = &[
        (
            "desktop/evohime-electron",
            "crates/desktop-ipc",
            CityEdgeKind::Ipc,
        ),
        (
            "crates/desktop-ipc",
            "crates/evohime-core",
            CityEdgeKind::Ipc,
        ),
        (
            "crates/evohime-core",
            "crates/evohime-hive",
            CityEdgeKind::Dependency,
        ),
        (
            "crates/evohime-core",
            "crates/evohime-supervisor",
            CityEdgeKind::Runtime,
        ),
        (
            "crates/evohime-core",
            "crates/model-gateway",
            CityEdgeKind::Dependency,
        ),
        (
            "crates/evohime-core",
            "crates/evohime-local-storage",
            CityEdgeKind::Dependency,
        ),
        (
            "crates/evohime-core",
            "crates/tool-runtime",
            CityEdgeKind::Dependency,
        ),
        (
            "crates/evohime-core",
            "crates/permissions",
            CityEdgeKind::Dependency,
        ),
        (
            "crates/evohime-core",
            "crates/evohime-listener",
            CityEdgeKind::Dependency,
        ),
        (
            "crates/evohime-cli",
            "crates/evohime-core",
            CityEdgeKind::Dependency,
        ),
    ];
    let mut island = CityIsland {
        id: CAPITAL_ISLAND_ID.to_owned(),
        name: "EvoHime".to_owned(),
        role: CityIslandRole::Capital,
        source: CityIslandSource::EmbeddedManifest,
        workspace_key: None,
        status: CityIslandStatus::Ready,
        reason: None,
        ecosystem: CityEcosystem::Mixed,
        structure_hash: String::new(),
        revision_hash: String::new(),
        accent_hue: 0,
        districts: districts.into_values().collect(),
        buildings,
        edges: capital_edges
            .iter()
            .map(|(from_id, to_id, kind)| CityEdge {
                from_id: (*from_id).to_owned(),
                to_id: (*to_id).to_owned(),
                kind: *kind,
                weight: saturate_weight(0, if *kind == CityEdgeKind::Ipc { 60 } else { 30 }),
            })
            .collect(),
        total_files: 0,
        total_lines: 0,
    };
    finalize_island(&mut island);
    island.revision_hash = compute_revision_hash(&island);
    island
}

fn district_kind_label(kind: CityDistrictKind) -> String {
    match kind {
        CityDistrictKind::Core => "core",
        CityDistrictKind::Shell => "shell",
        CityDistrictKind::Memory => "memory",
        CityDistrictKind::Tools => "tools",
        CityDistrictKind::Voice => "voice",
        CityDistrictKind::Runtime => "runtime",
        CityDistrictKind::App => "app",
        CityDistrictKind::Packages => "packages",
        CityDistrictKind::Docs => "docs",
        CityDistrictKind::Other => "other",
    }
    .to_owned()
}

fn district_label(kind: CityDistrictKind) -> String {
    match kind {
        CityDistrictKind::Core => "Core",
        CityDistrictKind::Shell => "Shell",
        CityDistrictKind::Memory => "Memory",
        CityDistrictKind::Tools => "Tools",
        CityDistrictKind::Voice => "Voice",
        CityDistrictKind::Runtime => "Runtime",
        CityDistrictKind::App => "App",
        CityDistrictKind::Packages => "Packages",
        CityDistrictKind::Docs => "Docs",
        CityDistrictKind::Other => "Other",
    }
    .to_owned()
}

// ---------------------------------------------------------------------------
// Bounded Cargo.toml subset parser
// ---------------------------------------------------------------------------

/// Reference of one parsed dependency entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CargoDependencyRef {
    /// `{ path = "..." }` or `path = "..."` string value.
    Path(String),
    /// `foo.workspace = true` (spec lives in `[workspace.dependencies]`).
    Workspace,
    /// Anything else (registry version spec without a local path).
    Spec,
}

/// Result of the strict documented `Cargo.toml` subset parse.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct CargoManifest {
    /// The `[workspace]` section was present.
    pub is_workspace: bool,
    /// Raw `members = [...]` strings (globs included verbatim).
    pub members: Vec<String>,
    /// `[package] name = "..."` value.
    pub package_name: Option<String>,
    /// `[workspace.dependencies]` entries that resolve to a local path.
    pub workspace_dependency_paths: Vec<(String, String)>,
    /// Dependency entries of the manifest sections resolved to a local path
    /// relative to the manifest directory.
    pub dependency_paths: Vec<(String, CargoDependencyRef)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CargoSection {
    Other,
    Workspace,
    WorkspaceDependencies,
    Package,
    Dependencies,
}

/// Parses the documented subset of a `Cargo.toml` file: sections
/// `[workspace]`, `[package]`, `[dependencies]`, `[dev-dependencies]`,
/// `[build-dependencies]`, `[target.*.dependencies]`, `[workspace.dependencies]`;
/// keys `members` (multi-line arrays included), `name`, `path`, dotted
/// `foo.workspace = true` and inline tables; `#` comments and string literals
/// are respected. Unknown keys and syntax are ignored silently — the parser is
/// a structural hint source, not a validator.
pub(crate) fn parse_cargo_manifest_subset(bytes: &[u8]) -> CargoManifest {
    let text = String::from_utf8_lossy(bytes);
    let mut manifest = CargoManifest::default();
    let mut section = CargoSection::Other;
    let mut lines = text.lines().peekable();
    while let Some(raw_line) = lines.next() {
        let line = strip_outside_string_comments(raw_line);
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(inner) = trimmed
            .strip_prefix('[')
            .and_then(|rest| rest.strip_suffix(']'))
        {
            section = classify_cargo_section(inner);
            if section == CargoSection::Workspace {
                manifest.is_workspace = true;
            }
            continue;
        }
        let Some((key, value)) = split_manifest_assignment(trimmed) else {
            continue;
        };
        let mut value = value;
        // Multi-line array: keep consuming lines until brackets balance.
        if value.starts_with('[') && !brackets_balanced(&value) {
            let mut chunk = value.clone();
            while !brackets_balanced(&chunk) {
                match lines.next() {
                    Some(next_line) => {
                        chunk.push(' ');
                        chunk.push_str(strip_outside_string_comments(next_line).trim());
                    }
                    None => break,
                }
            }
            value = chunk;
        }
        match section {
            CargoSection::Other => {}
            CargoSection::Workspace => {
                if key == "members" {
                    manifest.members = extract_quoted_strings(&value);
                }
            }
            CargoSection::Package => {
                if key == "name" {
                    manifest.package_name = extract_quoted_strings(&value).first().cloned();
                }
            }
            CargoSection::WorkspaceDependencies => {
                if let Some(path) = inline_table_string(&value, "path") {
                    let dep_name = key.split('.').next().unwrap_or(&key);
                    manifest
                        .workspace_dependency_paths
                        .push((dep_name.to_owned(), path));
                }
            }
            CargoSection::Dependencies => {
                let dep_name = key.split('.').next().unwrap_or(&key);
                let property = key.split_once('.').map(|(_, rest)| rest.trim());
                if (property == Some("workspace") && value == "true")
                    || inline_table_contains_workspace(&value)
                {
                    manifest
                        .dependency_paths
                        .push((dep_name.to_owned(), CargoDependencyRef::Workspace));
                } else if let Some(path) = inline_table_string(&value, "path") {
                    manifest
                        .dependency_paths
                        .push((dep_name.to_owned(), CargoDependencyRef::Path(path)));
                } else if !value.trim().is_empty() {
                    // Registry spec (`foo = "1.2"`) or any other non-empty
                    // value: no local path resolution.
                    manifest
                        .dependency_paths
                        .push((dep_name.to_owned(), CargoDependencyRef::Spec));
                }
            }
        }
    }
    manifest
}

fn classify_cargo_section(inner: &str) -> CargoSection {
    let inner = inner.trim();
    if inner == "workspace" {
        CargoSection::Workspace
    } else if inner == "workspace.dependencies" {
        CargoSection::WorkspaceDependencies
    } else if inner == "package" {
        CargoSection::Package
    } else if inner == "dependencies"
        || inner == "dev-dependencies"
        || inner == "build-dependencies"
        || (inner.starts_with("target.") && inner.ends_with(".dependencies"))
    {
        CargoSection::Dependencies
    } else {
        CargoSection::Other
    }
}

fn strip_outside_string_comments(line: &str) -> String {
    let mut result = String::with_capacity(line.len());
    let mut in_string = false;
    let mut escaped = false;
    for ch in line.chars() {
        if in_string {
            result.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
        } else if ch == '"' {
            in_string = true;
            result.push(ch);
        } else if ch == '#' {
            break;
        } else {
            result.push(ch);
        }
    }
    result
}

fn split_manifest_assignment(line: &str) -> Option<(String, String)> {
    let bytes = line.as_bytes();
    let mut in_string = false;
    let mut escaped = false;
    let mut depth = 0usize;
    for (index, byte) in bytes.iter().enumerate() {
        if in_string {
            if escaped {
                escaped = false;
            } else if *byte == b'\\' {
                escaped = true;
            } else if *byte == b'"' {
                in_string = false;
            }
            continue;
        }
        match *byte {
            b'"' => in_string = true,
            b'{' | b'[' => depth += 1,
            b'}' | b']' => depth = depth.saturating_sub(1),
            b'=' if depth == 0 => {
                let key = line[..index].trim().to_owned();
                let value = line[index + 1..].trim().to_owned();
                return if key.is_empty() {
                    None
                } else {
                    Some((key, value))
                };
            }
            _ => {}
        }
    }
    None
}

fn brackets_balanced(value: &str) -> bool {
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    for ch in value.chars() {
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => in_string = true,
            '[' | '{' => depth += 1,
            ']' | '}' => depth = depth.saturating_sub(1),
            '#' => break,
            _ => {}
        }
    }
    depth == 0 && !in_string
}

fn extract_quoted_strings(value: &str) -> Vec<String> {
    let mut strings = Vec::new();
    let mut bytes = value.char_indices().peekable();
    while let Some((_, ch)) = bytes.next() {
        if ch != '"' {
            continue;
        }
        let mut literal = String::new();
        let mut closed = false;
        for (_, inner) in bytes.by_ref() {
            if inner == '\\' {
                continue;
            }
            if inner == '"' {
                closed = true;
                break;
            }
            literal.push(inner);
        }
        if closed {
            strings.push(literal);
        }
    }
    strings
}

fn inline_table_string(value: &str, key: &str) -> Option<String> {
    let needle = format!("{key} =");
    let search_from = value.find(&needle)?;
    let remainder = &value[search_from + needle.len()..];
    extract_quoted_strings(remainder).first().cloned()
}

fn inline_table_contains_workspace(value: &str) -> bool {
    let patterns = ["workspace = true", "workspace=true"];
    patterns.iter().any(|pattern| value.contains(pattern))
}

// ---------------------------------------------------------------------------
// Bounded package.json reader
// ---------------------------------------------------------------------------

/// Result of the bounded `package.json` read.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct NodePackage {
    /// `name` field, if present.
    pub name: Option<String>,
    /// Raw `workspaces` patterns (glob strings included verbatim).
    pub workspaces: Vec<String>,
    /// Dependency keys (internal package names only, resolved later).
    pub dependency_names: Vec<String>,
}

/// Parses a `package.json` file through `serde_json` with bounded extract.
pub(crate) fn parse_node_package(bytes: &[u8]) -> Result<NodePackage, ()> {
    let value: serde_json::Value = serde_json::from_slice(bytes).map_err(|_| ())?;
    let name = value
        .get("name")
        .and_then(serde_json::Value::as_str)
        .map(sanitize_schema_string);
    let mut workspaces = Vec::new();
    match value.get("workspaces") {
        Some(serde_json::Value::Array(items)) => {
            for item in items {
                if let Some(pattern) = item.as_str() {
                    workspaces.push(pattern.to_owned());
                }
            }
        }
        Some(serde_json::Value::Object(map)) => {
            if let Some(items) = map.get("packages").and_then(serde_json::Value::as_array) {
                for item in items {
                    if let Some(pattern) = item.as_str() {
                        workspaces.push(pattern.to_owned());
                    }
                }
            }
        }
        _ => {}
    }
    let mut dependency_names = Vec::new();
    for field in ["dependencies", "devDependencies"] {
        if let Some(map) = value.get(field).and_then(serde_json::Value::as_object) {
            for key in map.keys() {
                dependency_names.push(key.clone());
            }
        }
    }
    Ok(NodePackage {
        name,
        workspaces,
        dependency_names,
    })
}

// ---------------------------------------------------------------------------
// Repository fingerprint (bounded cache signature)
// ---------------------------------------------------------------------------

/// One entry of the bounded recursive repository fingerprint: a directory
/// summary or a manifest file record, canonically sorted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RepoFingerprintEntry {
    /// Normalized relative POSIX path of the fingerprinted item.
    pub relative_path: String,
    /// For directories: zero; for observed regular files: byte size.
    pub entry_count: usize,
    /// Modification time in Unix milliseconds (`0` when unavailable).
    pub modified_at_ms: i64,
    /// Whether the entry is one of the recognized manifest files.
    pub is_manifest: bool,
}

/// Bounded cache signature of a repository: directory mtime, and regular file
/// size/mtime. This is a change hint, not a byte-content hash; same-size edits
/// with restored/coarse timestamps may not change it. Partial signatures fail closed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RepoFingerprint {
    /// Canonically sorted fingerprint entries.
    pub entries: Vec<RepoFingerprintEntry>,
}

const MANIFEST_NAMES: &[&str] = &[
    "cargo.toml",
    "package.json",
    "pyproject.toml",
    "go.mod",
    "settings.gradle",
    "settings.gradle.kts",
    "build.gradle",
    "build.gradle.kts",
];

fn is_manifest_name(file_name: &str) -> bool {
    let lower = file_name.to_ascii_lowercase();
    MANIFEST_NAMES.contains(&lower.as_str())
        || lower.ends_with(".sln")
        || lower.ends_with(".csproj")
}

/// Computes the bounded fingerprint of a repository (read-only walk, same
/// skip rules and limits as the scanner).
pub fn repository_fingerprint(
    repo_root: &Path,
) -> Result<RepoFingerprint, CityIslandUnavailableReason> {
    repository_fingerprint_with_deadline(repo_root, None)
}

/// Computes only a complete bounded fingerprint; a timed-out/oversized
/// traversal must never be treated as an unchanged repository signature.
pub fn repository_fingerprint_with_deadline(
    repo_root: &Path,
    deadline: Option<Instant>,
) -> Result<RepoFingerprint, CityIslandUnavailableReason> {
    let coverage = Cell::new(None);
    let budget = ScanBudget {
        deadline,
        coverage: Some(&coverage),
    };
    if budget.expired() {
        return Err(CityIslandUnavailableReason::ScanTimeout);
    }
    let metadata = fs::symlink_metadata(repo_root).map_err(map_walk_error)?;
    if !metadata.is_dir() {
        return Err(CityIslandUnavailableReason::RepoNotFound);
    }
    let canonical = fs::canonicalize(repo_root).map_err(map_walk_error)?;
    let mut entries = Vec::new();
    fingerprint_recursive(&canonical, "", 0, &mut entries, budget)?;
    if budget.expired() {
        return Err(CityIslandUnavailableReason::ScanTimeout);
    }
    if let Some(reason) = coverage.get() {
        return Err(reason);
    }
    entries.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    Ok(RepoFingerprint { entries })
}

fn fingerprint_recursive(
    dir: &Path,
    relative: &str,
    depth: usize,
    out: &mut Vec<RepoFingerprintEntry>,
    budget: ScanBudget<'_>,
) -> Result<(), CityIslandUnavailableReason> {
    const MAX_FINGERPRINT_ENTRIES: usize = MAX_FILES_PER_REPO * 2;
    if depth > MAX_SCAN_DEPTH {
        return Err(CityIslandUnavailableReason::ScanLimit);
    }
    if budget.expired() {
        return Err(CityIslandUnavailableReason::ScanTimeout);
    }
    if out.len() >= MAX_FINGERPRINT_ENTRIES {
        return Err(CityIslandUnavailableReason::ScanLimit);
    }
    let items = bounded_sorted_entries(dir, budget)?;
    if let Some(reason) = budget.coverage.and_then(Cell::get) {
        return Err(reason);
    }
    let dotnet_here = items.0.iter().any(|(name, _)| {
        let lower = name.to_ascii_lowercase();
        lower.ends_with(".sln") || lower.ends_with(".csproj")
    });
    let within_src = relative.split('/').any(|part| part == "src");
    for (name, path) in &items.0 {
        if budget.expired() {
            return Err(CityIslandUnavailableReason::ScanTimeout);
        }
        if out.len() >= MAX_FINGERPRINT_ENTRIES {
            return Err(CityIslandUnavailableReason::ScanLimit);
        }
        let meta = fs::symlink_metadata(path).map_err(map_walk_error)?;
        if meta.is_symlink() {
            continue;
        }
        let child_relative = join_relative(relative, Path::new(name).as_os_str());
        if meta.is_dir() {
            if is_manifest_name(name) {
                return Err(CityIslandUnavailableReason::InvalidManifest);
            }
            if !is_skipped_dir_name(name, dotnet_here, within_src) {
                fingerprint_recursive(path, &child_relative, depth + 1, out, budget)?;
            }
        } else if meta.is_file() {
            let is_manifest = is_manifest_name(name);
            if is_manifest && meta.len() > MAX_MANIFEST_BYTES {
                return Err(CityIslandUnavailableReason::ScanLimit);
            }
            let modified_at_ms = meta.modified().map_err(map_walk_error).and_then(|time| {
                system_time_to_unix_ms(time).ok_or(CityIslandUnavailableReason::RepoUnreadable)
            })?;
            out.push(RepoFingerprintEntry {
                relative_path: child_relative,
                entry_count: usize::try_from(meta.len())
                    .map_err(|_| CityIslandUnavailableReason::ScanLimit)?,
                modified_at_ms,
                is_manifest,
            });
        }
    }
    if budget.expired() {
        return Err(CityIslandUnavailableReason::ScanTimeout);
    }
    if out.len() >= MAX_FINGERPRINT_ENTRIES {
        return Err(CityIslandUnavailableReason::ScanLimit);
    }
    let modified_at_ms = fs::symlink_metadata(dir)
        .and_then(|meta| meta.modified())
        .map_err(map_walk_error)
        .and_then(|time| {
            system_time_to_unix_ms(time).ok_or(CityIslandUnavailableReason::RepoUnreadable)
        })?;
    out.push(RepoFingerprintEntry {
        relative_path: relative.to_owned(),
        entry_count: 0,
        modified_at_ms,
        is_manifest: false,
    });
    Ok(())
}

fn system_time_to_unix_ms(time: SystemTime) -> Option<i64> {
    let duration = time.duration_since(std::time::UNIX_EPOCH).ok()?;
    i64::try_from(duration.as_millis()).ok()
}

fn map_walk_error(error: io::Error) -> CityIslandUnavailableReason {
    match error.kind() {
        io::ErrorKind::NotFound => CityIslandUnavailableReason::RepoNotFound,
        io::ErrorKind::PermissionDenied => CityIslandUnavailableReason::PermissionDenied,
        _ => CityIslandUnavailableReason::RepoUnreadable,
    }
}

// ---------------------------------------------------------------------------
// Island scanner
// ---------------------------------------------------------------------------

/// Read of one manifest file bounded by [`MAX_MANIFEST_BYTES`].
fn read_bounded_file(
    path: &Path,
    max_bytes: u64,
    budget: ScanBudget<'_>,
    expected: bool,
) -> Option<Vec<u8>> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if !expected && error.kind() == io::ErrorKind::NotFound => return None,
        Err(error) => {
            budget.mark(map_walk_error(error));
            return None;
        }
    };
    if metadata.is_symlink() {
        return None;
    }
    if !metadata.is_file() {
        if expected {
            budget.mark(CityIslandUnavailableReason::RepoUnreadable);
        }
        return None;
    }
    if metadata.len() > max_bytes {
        budget.mark(CityIslandUnavailableReason::ScanLimit);
        return None;
    }
    match bounded_read_and_parse(path, max_bytes) {
        Ok(bytes) => Some(bytes),
        Err(error) => {
            budget.mark(if error.kind() == io::ErrorKind::InvalidData {
                CityIslandUnavailableReason::ScanLimit
            } else {
                map_walk_error(error)
            });
            None
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ModuleCandidate {
    /// Normalized relative POSIX path of the module root (`""` = repo root).
    relative_path: String,
    /// Display name (package name or last path segment).
    name: String,
    kind: CityBuildingKind,
    district: CityDistrictKind,
    language: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct EcosystemFlags {
    rust: bool,
    node: bool,
    python: bool,
    go: bool,
    dotnet: bool,
}

impl EcosystemFlags {
    fn count(self) -> usize {
        usize::from(self.rust)
            + usize::from(self.node)
            + usize::from(self.python)
            + usize::from(self.go)
            + usize::from(self.dotnet)
    }

    fn resolve(self) -> CityEcosystem {
        match self.count() {
            0 => CityEcosystem::Generic,
            1 if self.rust => CityEcosystem::Rust,
            1 if self.node => CityEcosystem::Node,
            1 if self.python => CityEcosystem::Python,
            1 if self.go => CityEcosystem::Go,
            1 => CityEcosystem::Dotnet,
            _ => CityEcosystem::Mixed,
        }
    }
}

/// Classification of a module into building kind and district. Deterministic,
/// name-driven heap of the documented EvoHime domains; unknown modules are
/// `Library` in `core` (or `Module` in `other` for the generic fallback).
fn classify_crate(
    relative_path: &str,
    package_name: &str,
    has_bins: bool,
) -> (CityBuildingKind, CityDistrictKind) {
    let haystack = format!("{relative_path}|{package_name}");
    if haystack.contains("evohime-core") || haystack.contains("evohime-hive") {
        return (CityBuildingKind::Citadel, CityDistrictKind::Core);
    }
    if haystack.contains("local-storage") {
        return (CityBuildingKind::Storage, CityDistrictKind::Memory);
    }
    if haystack.contains("listener") {
        return (CityBuildingKind::Worker, CityDistrictKind::Voice);
    }
    if haystack.contains("tool-runtime") {
        return (CityBuildingKind::Library, CityDistrictKind::Tools);
    }
    if haystack.contains("supervisor") {
        return (CityBuildingKind::Worker, CityDistrictKind::Runtime);
    }
    if haystack.contains("desktop-ipc") || haystack.contains("model-gateway") {
        return (CityBuildingKind::Gateway, CityDistrictKind::Runtime);
    }
    if haystack.contains("updater") || haystack.contains("update-agent") {
        return (CityBuildingKind::Worker, CityDistrictKind::App);
    }
    if haystack.ends_with("-cli") || haystack.contains("/evohime-cli-") {
        return (CityBuildingKind::Service, CityDistrictKind::App);
    }
    if haystack.contains("electron") || haystack.contains("-ui") {
        return (CityBuildingKind::Ui, CityDistrictKind::Shell);
    }
    if has_bins {
        return (CityBuildingKind::Service, CityDistrictKind::App);
    }
    (CityBuildingKind::Library, CityDistrictKind::Core)
}

fn classify_node(relative_path: &str, package_name: &str) -> (CityBuildingKind, CityDistrictKind) {
    let haystack = format!("{relative_path}|{package_name}");
    if haystack.contains("electron")
        || haystack.contains("renderer")
        || haystack.contains("preload")
    {
        (CityBuildingKind::Ui, CityDistrictKind::Shell)
    } else {
        (CityBuildingKind::Library, CityDistrictKind::Packages)
    }
}

/// Deadline provider shared through the bounded walk.
#[derive(Debug, Clone, Copy)]
struct ScanBudget<'a> {
    deadline: Option<Instant>,
    coverage: Option<&'a Cell<Option<CityIslandUnavailableReason>>>,
}

impl ScanBudget<'_> {
    fn mark(self, reason: CityIslandUnavailableReason) {
        if let Some(coverage) = self.coverage {
            // Prefer a concrete unreadable/invalid result over a numeric cap,
            // and the time budget over either when the scan actually expired.
            let priority = |reason| match reason {
                CityIslandUnavailableReason::ScanTimeout => 3,
                CityIslandUnavailableReason::ScanLimit => 1,
                _ => 2,
            };
            if coverage
                .get()
                .is_none_or(|old| priority(reason) > priority(old))
            {
                coverage.set(Some(reason));
            }
        }
    }

    fn expired(self) -> bool {
        let expired = self
            .deadline
            .is_some_and(|deadline| Instant::now() >= deadline);
        if expired {
            self.mark(CityIslandUnavailableReason::ScanTimeout);
        }
        expired
    }
}

/// A single walked source file pending attribution to a module.
#[derive(Debug, Clone)]
struct WalkedFile {
    relative_path: String,
    absolute_path: PathBuf,
    extension: String,
}

/// Read-only single-repository scan producing a ready island structure.
///
/// `deadline` is the cooperative wall deadline. If useful modules or files
/// were observed, exhaustion produces a Partial island; without evidence it
/// returns ScanTimeout. Individual filesystem calls cannot be preempted.
pub fn scan_island(
    repo_root: &Path,
    island_id: String,
    display_name: &str,
    role: CityIslandRole,
    deadline: Option<Instant>,
) -> Result<CityIsland, CityIslandUnavailableReason> {
    scan_island_with_deadlines(repo_root, island_id, display_name, role, deadline, deadline)
}

// Separate deadline inputs make the manifest-only/partial path deterministic
// in tests without sleeps or artificial filesystem speed assumptions.
fn scan_island_with_deadlines(
    repo_root: &Path,
    island_id: String,
    display_name: &str,
    role: CityIslandRole,
    discovery_deadline: Option<Instant>,
    detail_deadline: Option<Instant>,
) -> Result<CityIsland, CityIslandUnavailableReason> {
    let metadata = fs::symlink_metadata(repo_root).map_err(map_walk_error)?;
    if !metadata.is_dir() {
        return Err(CityIslandUnavailableReason::RepoNotFound);
    }
    let canonical = fs::canonicalize(repo_root).map_err(map_walk_error)?;
    let coverage = Cell::new(None);
    let budget = ScanBudget {
        deadline: discovery_deadline,
        coverage: Some(&coverage),
    };

    // 1. Ecosystem detection from the bounded root listing.
    let root_entries = bounded_sorted_entries(&canonical, budget)?;
    let mut flags = EcosystemFlags {
        rust: manifest_exists(&root_entries, &canonical, "Cargo.toml"),
        node: manifest_exists(&root_entries, &canonical, "package.json"),
        python: manifest_exists(&root_entries, &canonical, "pyproject.toml"),
        go: manifest_exists(&root_entries, &canonical, "go.mod"),
        dotnet: root_entries.0.iter().any(|(name, _)| {
            let lower = name.to_ascii_lowercase();
            lower.ends_with(".sln") || lower.ends_with(".csproj")
        }),
    };

    // 2. Building candidates: explicit manifests first, generic fallback last.
    let root_cargo = read_bounded_file(
        &canonical.join("Cargo.toml"),
        MAX_MANIFEST_BYTES,
        budget,
        flags.rust,
    )
    .map(|bytes| parse_cargo_manifest_subset(&bytes));
    if root_cargo
        .as_ref()
        .is_some_and(|manifest| !manifest.is_workspace && manifest.package_name.is_none())
    {
        budget.mark(CityIslandUnavailableReason::InvalidManifest);
    }
    if root_cargo
        .as_ref()
        .is_some_and(|manifest| manifest.is_workspace)
    {
        flags.rust = true;
    }
    let mut candidates = Vec::new();
    let mut node_dependency_edges: Vec<(String, String)> = Vec::new();
    let mut partial = false;
    // Keep completed manifest discovery stages when a later stage times out.
    // Other errors remain failures; a timeout with no evidence is unavailable.
    macro_rules! discover {
        ($items:expr) => {
            if !partial {
                match $items {
                    Ok(items) => candidates.extend(items),
                    Err(CityIslandUnavailableReason::ScanTimeout) => partial = true,
                    Err(reason) => budget.mark(reason),
                }
            }
        };
    }
    match rust_module_candidates(&canonical, root_cargo.as_ref(), &mut candidates, budget) {
        Ok(()) => {}
        Err(CityIslandUnavailableReason::ScanTimeout) => partial = true,
        Err(reason) => budget.mark(reason),
    }
    discover!(node_module_candidates(
        &canonical,
        &root_entries,
        &mut node_dependency_edges,
        budget
    ));
    discover!(python_module_candidates(&canonical, budget));
    discover!(go_module_candidates(&canonical, budget));
    discover!(dotnet_module_candidates(&canonical, &root_entries, budget));
    // Documentation alone must not suppress the generic source-tree fallback.
    if candidates.is_empty() {
        discover!(fallback_module_candidates(&canonical, budget));
    }
    // Compute before mutating candidates, since docs attribution checks the existing modules.
    if !partial {
        let docs = docs_module_candidates(&canonical, &candidates, budget);
        discover!(docs);
    }
    if partial && candidates.is_empty() {
        return Err(CityIslandUnavailableReason::ScanTimeout);
    }
    if candidates.len() > MAX_BUILDINGS_PER_ISLAND {
        budget.mark(CityIslandUnavailableReason::ScanLimit);
    }
    candidates.truncate(MAX_BUILDINGS_PER_ISLAND);
    candidates.sort_by(|a, b| {
        (b.relative_path.len(), a.relative_path.as_str())
            .cmp(&(a.relative_path.len(), b.relative_path.as_str()))
    });

    let budget = ScanBudget {
        deadline: detail_deadline,
        coverage: Some(&coverage),
    };
    // 3. Walk source files once and attribute them to the longest-prefix module.
    // Line counting reads file bytes, so it checks the same deadline: a project
    // with a few very large files must not hold the worker past its budget.
    let mut walked = Vec::new();
    if !partial {
        match walk_source_files(&canonical, "", 0, &mut walked, budget) {
            Ok(()) => {}
            Err(CityIslandUnavailableReason::ScanTimeout) => partial = true,
            Err(reason) => budget.mark(reason),
        }
    }
    let mut buildings: Vec<CityBuilding> = Vec::new();
    let mut districts: BTreeMap<String, CityDistrict> = BTreeMap::new();
    let mut total_files = 0u64;
    let mut total_lines = 0u64;
    let mut building_stats: BTreeMap<String, (u64, u64)> = BTreeMap::new();
    let mut building_file_houses: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for file in &walked {
        // File paths were already observed. Their bounded in-memory attribution
        // is safe even if no time remains for reading text. Line counts are
        // explicitly a lower bound while the result is Partial.
        total_files += 1;
        let lines = if budget.expired() {
            partial = true;
            0
        } else {
            count_file_lines(&file.absolute_path, &file.extension, budget)
                .ok()
                .flatten()
                .unwrap_or(0)
        };
        total_lines += lines;
        let owner = candidates
            .iter()
            .filter(|candidate| !candidate.relative_path.is_empty())
            .find(|candidate| {
                file.relative_path
                    .starts_with(&format!("{}/", candidate.relative_path))
            })
            .or_else(|| {
                candidates
                    .iter()
                    .find(|candidate| candidate.relative_path.is_empty())
            });
        if let Some(owner) = owner {
            let entry = building_stats
                .entry(owner.relative_path.clone())
                .or_insert((0, 0));
            entry.0 += 1;
            entry.1 += lines;
            let houses = building_file_houses
                .entry(owner.relative_path.clone())
                .or_default();
            if houses.len() < MAX_FILES_PER_MODULE {
                houses.push(file.relative_path.clone());
            }
        }
    }
    for candidate in &candidates {
        let stats = building_stats
            .get(&candidate.relative_path)
            .copied()
            .unwrap_or((0, 0));
        let district = districts
            .entry(district_kind_label(candidate.district))
            .or_insert_with(|| CityDistrict {
                id: district_kind_label(candidate.district),
                label: district_label(candidate.district),
                kind: candidate.district,
            });
        let district_id = district.id.clone();
        let mut houses = building_file_houses
            .remove(&candidate.relative_path)
            .unwrap_or_default();
        houses.sort();
        houses.dedup();
        buildings.push(CityBuilding {
            id: if candidate.relative_path.is_empty() {
                ".".to_owned()
            } else {
                candidate.relative_path.clone()
            },
            name: sanitize_schema_string(&candidate.name),
            district_id,
            kind: candidate.kind,
            relative_path: if candidate.relative_path.is_empty() {
                ".".to_owned()
            } else {
                candidate.relative_path.clone()
            },
            file_count: u32::try_from(stats.0).unwrap_or(u32::MAX),
            line_count: stats.1,
            height_weight_bp: 150,
            language: candidate.language.clone(),
            file_houses: houses,
        });
    }

    // 4. Edges between modules (cargo path/workspace deps, node internal deps).
    let mut edges = Vec::new();
    if !partial {
        match cargo_edges(root_cargo.as_ref(), &candidates, &canonical, budget) {
            Ok(found) => edges.extend(found),
            Err(CityIslandUnavailableReason::ScanTimeout) => partial = true,
            Err(reason) => budget.mark(reason),
        }
    }
    partial |= budget.expired();
    if partial && candidates.is_empty() && walked.is_empty() {
        return Err(CityIslandUnavailableReason::ScanTimeout);
    }
    edges.extend(node_edges(&node_dependency_edges, &candidates));
    if edges.len() > MAX_EDGES_PER_ISLAND {
        budget.mark(CityIslandUnavailableReason::ScanLimit);
    }
    edges.truncate(MAX_EDGES_PER_ISLAND);
    let reason = coverage
        .get()
        .or(partial.then_some(CityIslandUnavailableReason::ScanTimeout));
    if let Some(reason) = reason {
        if candidates.is_empty() && walked.is_empty() {
            return Err(reason);
        }
    }

    let mut island = CityIsland {
        id: island_id,
        name: sanitize_schema_string(display_name),
        role,
        source: CityIslandSource::LiveWorkspace,
        workspace_key: None,
        status: if reason.is_some() {
            CityIslandStatus::Partial
        } else {
            CityIslandStatus::Ready
        },
        reason,
        ecosystem: flags.resolve(),
        structure_hash: String::new(),
        revision_hash: String::new(),
        accent_hue: 0,
        districts: Vec::new(),
        buildings,
        edges: edges
            .into_iter()
            .map(|(from_id, to_id, kind)| CityEdge {
                from_id,
                to_id,
                kind,
                weight: saturate_weight(0, if kind == CityEdgeKind::Ipc { 60 } else { 30 }),
            })
            .collect(),
        total_files: u32::try_from(total_files).unwrap_or(u32::MAX),
        total_lines,
    };
    island.districts = std::mem::take(&mut districts).into_values().collect();
    finalize_island(&mut island);
    island.revision_hash = compute_revision_hash(&island);
    Ok(island)
}

struct SortedEntries(Vec<(String, PathBuf)>);

fn bounded_sorted_entries(
    dir: &Path,
    budget: ScanBudget<'_>,
) -> Result<SortedEntries, CityIslandUnavailableReason> {
    if budget.expired() {
        return Err(CityIslandUnavailableReason::ScanTimeout);
    }
    let read = fs::read_dir(dir).map_err(map_walk_error)?;
    let mut items = BTreeSet::new();
    for entry in read {
        if budget.expired() {
            return Err(CityIslandUnavailableReason::ScanTimeout);
        }
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                budget.mark(map_walk_error(error));
                continue;
            }
        };
        items.insert((
            entry.file_name().to_string_lossy().trim().to_owned(),
            entry.path(),
        ));
        if items.len() > MAX_ENTRIES_PER_DIR {
            budget.mark(CityIslandUnavailableReason::ScanLimit);
            items.pop_last();
        }
    }
    Ok(SortedEntries(items.into_iter().collect()))
}

fn manifest_exists(entries: &SortedEntries, _root: &Path, name: &str) -> bool {
    entries
        .0
        .iter()
        .any(|(entry_name, _)| entry_name.eq_ignore_ascii_case(name))
}

fn bounded_read_and_parse(path: &Path, max_bytes: u64) -> io::Result<Vec<u8>> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.is_symlink() || !metadata.is_file() || metadata.len() > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "file size exceeds manifest bound",
        ));
    }
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(max_bytes + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "file size exceeds manifest bound",
        ));
    }
    Ok(bytes)
}

/// Resolves actual members of the root Cargo manifest. Append each verified
/// module before the next filesystem operation so a later timeout keeps it.
fn rust_module_candidates(
    root: &Path,
    root_manifest: Option<&CargoManifest>,
    candidates: &mut Vec<ModuleCandidate>,
    budget: ScanBudget<'_>,
) -> Result<(), CityIslandUnavailableReason> {
    let Some(manifest) = root_manifest else {
        return Ok(());
    };
    let mut add_module = |relative_path: String, package_name: String, has_bins: bool| {
        let (kind, district) = classify_crate(&relative_path, &package_name, has_bins);
        candidates.push(ModuleCandidate {
            relative_path,
            name: package_name,
            kind,
            district,
            language: "rust".to_owned(),
        });
    };
    if manifest.is_workspace {
        for raw_member in &manifest.members {
            if budget.expired() {
                return Err(CityIslandUnavailableReason::ScanTimeout);
            }
            for member_rel in resolve_member_path(raw_member, root, budget)? {
                if budget.expired() {
                    return Err(CityIslandUnavailableReason::ScanTimeout);
                }
                let member_abs = root.join(&member_rel);
                if !safe_member_directory(root, &member_abs, budget) {
                    continue;
                }
                let Some(manifest_bytes) = read_bounded_file(
                    &member_abs.join("Cargo.toml"),
                    MAX_MANIFEST_BYTES,
                    budget,
                    true,
                ) else {
                    continue;
                };
                let member_manifest = parse_cargo_manifest_subset(&manifest_bytes);
                let package_name = member_manifest
                    .package_name
                    .clone()
                    .unwrap_or_else(|| last_segment(&canonical_path_string(&member_rel)));
                let has_bins = member_abs.join("src").join("bin").is_dir();
                add_module(canonical_path_string(&member_rel), package_name, has_bins);
            }
        }
    } else if let Some(name) = &manifest.package_name {
        if budget.expired() {
            return Err(CityIslandUnavailableReason::ScanTimeout);
        }
        let has_bins = root.join("src").join("bin").is_dir();
        add_module(String::new(), name.clone(), has_bins);
    }
    if budget.expired() {
        return Err(CityIslandUnavailableReason::ScanTimeout);
    }
    Ok(())
}

// Check every ancestor of a manifest member below the registered canonical
// root, not merely the last component. Manifest-defined links cannot escape.
fn safe_member_directory(root: &Path, path: &Path, budget: ScanBudget<'_>) -> bool {
    let Ok(relative) = path.strip_prefix(root) else {
        return false;
    };
    let mut current = root.to_path_buf();
    for component in relative.components() {
        let std::path::Component::Normal(name) = component else {
            return false;
        };
        if is_skipped_dir_name(&name.to_string_lossy(), false, false) {
            return false;
        }
        current.push(name);
        let meta = match fs::symlink_metadata(&current) {
            Ok(meta) => meta,
            Err(error) => {
                budget.mark(map_walk_error(error));
                return false;
            }
        };
        if !meta.is_dir() || meta.is_symlink() {
            return false;
        }
    }
    true
}

/// Expands a raw member entry: supports a single-level trailing glob
/// (`crates/*`) against the repository root and normalizes separators.
fn resolve_member_path(
    raw: &str,
    root: &Path,
    budget: ScanBudget<'_>,
) -> Result<Vec<String>, CityIslandUnavailableReason> {
    let normalized = canonical_path_string(raw);
    if normalized.is_empty()
        || normalized.contains("..")
        || normalized.starts_with('/')
        || Path::new(&normalized).is_absolute()
        || normalized.contains(':')
    {
        return Ok(Vec::new());
    }
    if normalized.contains('*') {
        let Some((glob_prefix, glob_suffix)) = normalized.split_once('*') else {
            return Ok(Vec::new());
        };
        let glob_suffix = glob_suffix.trim_start_matches('/');
        if glob_suffix.contains('/') {
            return Ok(Vec::new());
        }
        let (parent_dir, name_prefix) = glob_prefix.rsplit_once('/').unwrap_or(("", glob_prefix));
        let scan_dir = root.join(parent_dir);
        if !safe_member_directory(root, &scan_dir, budget) {
            return Ok(Vec::new());
        }
        let entries = match bounded_sorted_entries(&scan_dir, budget) {
            Ok(entries) => entries,
            Err(CityIslandUnavailableReason::ScanTimeout) => {
                return Err(CityIslandUnavailableReason::ScanTimeout)
            }
            Err(reason) => {
                budget.mark(reason);
                return Ok(Vec::new());
            }
        };
        let mut matches = Vec::new();
        for (name, path) in entries.0 {
            if budget.expired() {
                return Err(CityIslandUnavailableReason::ScanTimeout);
            }
            if !name.starts_with(name_prefix) || !safe_member_directory(root, &path, budget) {
                continue;
            }
            if !optional_regular_file(&path.join("Cargo.toml"), budget) {
                continue;
            }
            let member = if parent_dir.is_empty() {
                name
            } else {
                format!("{parent_dir}/{name}")
            };
            let member = canonical_path_string(&member);
            if glob_suffix.is_empty() || member.ends_with(glob_suffix) {
                matches.push(member);
            }
        }
        matches.sort();
        matches.dedup();
        return Ok(matches);
    }
    let member = root.join(&normalized);
    if !safe_member_directory(root, &member, budget) {
        return Ok(Vec::new());
    }
    match fs::symlink_metadata(member.join("Cargo.toml")) {
        Ok(meta) if meta.is_file() && !meta.is_symlink() => Ok(vec![normalized]),
        Ok(meta) if meta.is_symlink() => Ok(Vec::new()),
        Ok(_) => {
            budget.mark(CityIslandUnavailableReason::InvalidManifest);
            Ok(Vec::new())
        }
        Err(error) => {
            budget.mark(map_walk_error(error));
            Ok(Vec::new())
        }
    }
}

fn last_segment(canonical: &str) -> String {
    canonical.rsplit('/').next().unwrap_or(canonical).to_owned()
}

fn cargo_edges(
    root_manifest: Option<&CargoManifest>,
    candidates: &[ModuleCandidate],
    root: &Path,
    budget: ScanBudget<'_>,
) -> Result<Vec<(String, String, CityEdgeKind)>, CityIslandUnavailableReason> {
    if candidates.is_empty() {
        return Ok(Vec::new());
    }
    // Map module root dirs to candidate indices.
    let module_by_path: BTreeMap<&str, usize> = candidates
        .iter()
        .enumerate()
        .map(|(index, candidate)| (candidate.relative_path.as_str(), index))
        .collect();
    // Per-candidate manifests: reparse from the crate manifests collected in
    // the candidate pass — candidates carry only names, so manifests are read
    // again here (bounded, cheap).
    let mut edges = Vec::new();
    for (index, candidate) in candidates.iter().enumerate() {
        if candidate.language != "rust" {
            continue;
        }
        let manifest_dir = if candidate.relative_path.is_empty() {
            root.to_path_buf()
        } else {
            root.join(&candidate.relative_path)
        };
        let Some(bytes) = read_bounded_file(
            &manifest_dir.join("Cargo.toml"),
            MAX_MANIFEST_BYTES,
            budget,
            true,
        ) else {
            continue;
        };
        if budget.expired() {
            return Err(CityIslandUnavailableReason::ScanTimeout);
        }
        let manifest = parse_cargo_manifest_subset(&bytes);
        let root_workspace_paths = root_manifest.map(|m| m.workspace_dependency_paths.as_slice());
        for (dep_name, reference) in &manifest.dependency_paths {
            let target_index = match reference {
                CargoDependencyRef::Path(path) => {
                    let dep_path = canonical_path_string(path);
                    // Path is relative to this manifest directory.
                    let joined = if candidate.relative_path.is_empty() {
                        dep_path.clone()
                    } else {
                        format!("{}/{}", candidate.relative_path, dep_path)
                    };
                    let joined = resolve_dot_segments(&joined);
                    module_by_path.get(joined.as_str()).copied()
                }
                CargoDependencyRef::Workspace => root_workspace_paths
                    .unwrap_or(&[])
                    .iter()
                    .find(|(key, _)| key == dep_name)
                    .and_then(|(_, path)| {
                        let joined = resolve_dot_segments(&canonical_path_string(path));
                        module_by_path.get(joined.as_str()).copied()
                    }),
                CargoDependencyRef::Spec => None,
            };
            if let Some(target_index) = target_index {
                if target_index == index {
                    continue;
                }
                let to_candidate = &candidates[target_index];
                let kind = if dep_name.contains("desktop-ipc")
                    || to_candidate.relative_path.contains("desktop-ipc")
                {
                    CityEdgeKind::Ipc
                } else {
                    CityEdgeKind::Dependency
                };
                let from_id = candidate_module_id(candidate);
                let to_id = candidate_module_id(to_candidate);
                if from_id != to_id {
                    edges.push((from_id, to_id, kind));
                }
            }
        }
    }
    Ok(edges)
}

fn candidate_module_id(candidate: &ModuleCandidate) -> String {
    if candidate.relative_path.is_empty() {
        ".".to_owned()
    } else {
        candidate.relative_path.clone()
    }
}

/// Resolves `../` segments in an already-normalized canonical relative path.
fn resolve_dot_segments(input: &str) -> String {
    let mut stack: Vec<&str> = Vec::new();
    for segment in input.split('/') {
        if segment == ".." {
            stack.pop();
        } else if segment == "." || segment.is_empty() {
            continue;
        } else {
            stack.push(segment);
        }
    }
    stack.join("/")
}

fn node_module_candidates(
    _root: &Path,
    root_entries: &SortedEntries,
    dependency_edges: &mut Vec<(String, String)>,
    budget: ScanBudget<'_>,
) -> Result<Vec<ModuleCandidate>, CityIslandUnavailableReason> {
    let mut candidates = Vec::new();
    let mut collected: Vec<(String, NodePackage)> = Vec::new();
    // Nested package.json at depth 1 (their children give depth 2 paths).
    for (name, path) in &root_entries.0 {
        if budget.expired() {
            return Err(CityIslandUnavailableReason::ScanTimeout);
        }
        if is_skipped_dir_name(name, false, false) {
            continue;
        }
        let meta = match fs::symlink_metadata(path) {
            Ok(meta) => meta,
            Err(error) => {
                budget.mark(map_walk_error(error));
                continue;
            }
        };
        if !meta.is_dir() || meta.is_symlink() {
            continue;
        }
        let package_path = path.join("package.json");
        let Some(bytes) = read_bounded_file(&package_path, MAX_MANIFEST_BYTES, budget, false)
        else {
            continue;
        };
        if budget.expired() {
            return Err(CityIslandUnavailableReason::ScanTimeout);
        }
        if let Ok(package) = parse_node_package(&bytes) {
            let relative = canonical_path_string(name);
            dependency_edges.extend(
                package
                    .dependency_names
                    .iter()
                    .cloned()
                    .map(|dep| (relative.clone(), dep)),
            );
            collected.push((relative, package));
        } else {
            budget.mark(CityIslandUnavailableReason::InvalidManifest);
        }
    }
    for (relative, package) in collected {
        let name = package
            .name
            .clone()
            .unwrap_or_else(|| last_segment(&relative));
        let (kind, district) = classify_node(&relative, &name);
        candidates.push(ModuleCandidate {
            relative_path: relative,
            name,
            kind,
            district,
            language: "typescript".to_owned(),
        });
    }
    Ok(candidates)
}

fn node_edges(
    dependency_edges: &[(String, String)],
    candidates: &[ModuleCandidate],
) -> Vec<(String, String, CityEdgeKind)> {
    let id_by_relative: BTreeMap<&str, String> = candidates
        .iter()
        .map(|candidate| {
            (
                candidate.relative_path.as_str(),
                if candidate.relative_path.is_empty() {
                    ".".to_owned()
                } else {
                    candidate.relative_path.clone()
                },
            )
        })
        .collect();
    let id_by_package_name: BTreeMap<&str, String> = candidates
        .iter()
        .map(|candidate| {
            (
                candidate.name.as_str(),
                if candidate.relative_path.is_empty() {
                    ".".to_owned()
                } else {
                    candidate.relative_path.clone()
                },
            )
        })
        .collect();
    let mut edges = Vec::new();
    for (from_relative, dep_name) in dependency_edges {
        let Some(from_id) = id_by_relative.get(from_relative.as_str()) else {
            continue;
        };
        let Some(to_id) = id_by_package_name.get(dep_name.as_str()) else {
            continue;
        };
        if from_id != to_id {
            edges.push((from_id.clone(), to_id.clone(), CityEdgeKind::Dependency));
        }
    }
    edges
}

fn optional_regular_file(path: &Path, budget: ScanBudget<'_>) -> bool {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_symlink() => false,
        Ok(meta) if meta.is_file() => true,
        Ok(_) => {
            budget.mark(CityIslandUnavailableReason::InvalidManifest);
            false
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => {
            budget.mark(map_walk_error(error));
            false
        }
    }
}

fn python_module_candidates(
    root: &Path,
    budget: ScanBudget<'_>,
) -> Result<Vec<ModuleCandidate>, CityIslandUnavailableReason> {
    if !optional_regular_file(&root.join("pyproject.toml"), budget) {
        return Ok(Vec::new());
    }
    if budget.expired() {
        return Err(CityIslandUnavailableReason::ScanTimeout);
    }
    let mut candidates = vec![ModuleCandidate {
        relative_path: String::new(),
        name: last_segment(&canonical_path_string(&root.to_string_lossy())),
        kind: CityBuildingKind::Library,
        district: CityDistrictKind::Packages,
        language: "python".to_owned(),
    }];
    let items = bounded_sorted_entries(root, budget)?;
    {
        for (name, path) in items.0 {
            if budget.expired() {
                return Err(CityIslandUnavailableReason::ScanTimeout);
            }
            if is_skipped_dir_name(&name, false, false)
                || !safe_member_directory(root, &path, budget)
            {
                continue;
            }
            if !optional_regular_file(&path.join("__init__.py"), budget) {
                continue;
            }
            candidates.push(ModuleCandidate {
                relative_path: canonical_path_string(&name),
                name: name.trim().to_owned(),
                kind: CityBuildingKind::Module,
                district: CityDistrictKind::Packages,
                language: "python".to_owned(),
            });
        }
    }
    Ok(candidates)
}

fn go_module_candidates(
    root: &Path,
    budget: ScanBudget<'_>,
) -> Result<Vec<ModuleCandidate>, CityIslandUnavailableReason> {
    if !optional_regular_file(&root.join("go.mod"), budget) {
        return Ok(Vec::new());
    }
    if budget.expired() {
        return Err(CityIslandUnavailableReason::ScanTimeout);
    }
    let mut candidates = vec![ModuleCandidate {
        relative_path: String::new(),
        name: last_segment(&canonical_path_string(&root.to_string_lossy())),
        kind: CityBuildingKind::Service,
        district: CityDistrictKind::Runtime,
        language: "go".to_owned(),
    }];
    let cmd_directory = match fs::symlink_metadata(root.join("cmd")) {
        Ok(meta) => meta.is_dir() && !meta.is_symlink(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => {
            budget.mark(map_walk_error(error));
            false
        }
    };
    if cmd_directory {
        candidates.push(ModuleCandidate {
            relative_path: "cmd".to_owned(),
            name: "cmd".to_owned(),
            kind: CityBuildingKind::Service,
            district: CityDistrictKind::App,
            language: "go".to_owned(),
        });
    }
    Ok(candidates)
}

fn dotnet_module_candidates(
    _root: &Path,
    root_entries: &SortedEntries,
    budget: ScanBudget<'_>,
) -> Result<Vec<ModuleCandidate>, CityIslandUnavailableReason> {
    if budget.expired() {
        return Err(CityIslandUnavailableReason::ScanTimeout);
    }
    let mut candidates = Vec::new();
    for (name, path) in &root_entries.0 {
        if budget.expired() {
            return Err(CityIslandUnavailableReason::ScanTimeout);
        }
        let lower = name.to_ascii_lowercase();
        let meta = match fs::symlink_metadata(path) {
            Ok(meta) => meta,
            Err(error) => {
                budget.mark(map_walk_error(error));
                continue;
            }
        };
        if lower.ends_with(".csproj") && !meta.is_file() && !meta.is_symlink() {
            budget.mark(CityIslandUnavailableReason::InvalidManifest);
            continue;
        }
        if lower.ends_with(".csproj") && meta.is_file() && !meta.is_symlink() {
            candidates.push(ModuleCandidate {
                relative_path: String::new(),
                name: name.trim_end_matches(".csproj").to_owned(),
                kind: CityBuildingKind::Library,
                district: CityDistrictKind::App,
                language: "csharp".to_owned(),
            });
        } else {
            // Depth-2 .csproj search inside top-level directories.
            if is_skipped_dir_name(name, true, false) || !meta.is_dir() || meta.is_symlink() {
                continue;
            }
            let entries = match bounded_sorted_entries(path, budget) {
                Ok(entries) => entries,
                Err(CityIslandUnavailableReason::ScanTimeout) => {
                    return Err(CityIslandUnavailableReason::ScanTimeout)
                }
                Err(reason) => {
                    budget.mark(reason);
                    continue;
                }
            };
            {
                for (child_name, child_path) in entries.0 {
                    if budget.expired() {
                        return Err(CityIslandUnavailableReason::ScanTimeout);
                    }
                    if !child_name.to_ascii_lowercase().ends_with(".csproj") {
                        continue;
                    }
                    let meta = match fs::symlink_metadata(&child_path) {
                        Ok(meta) => meta,
                        Err(error) => {
                            budget.mark(map_walk_error(error));
                            continue;
                        }
                    };
                    if meta.is_symlink() || !meta.is_file() {
                        continue;
                    }
                    let dir_relative = canonical_path_string(name);
                    let project_relative = canonical_path_string(&child_name)
                        .trim_end_matches(".csproj")
                        .to_owned();
                    candidates.push(ModuleCandidate {
                        relative_path: format!("{dir_relative}/{project_relative}"),
                        name: child_name.trim_end_matches(".csproj").to_owned(),
                        kind: CityBuildingKind::Library,
                        district: CityDistrictKind::App,
                        language: "csharp".to_owned(),
                    });
                }
            }
        }
    }
    Ok(candidates)
}

/// Documentation tree (`docs/`) as its own Docs-district module.
///
/// The repository's documentation has no manifest of its own, so manifest
/// based detection never sees it; without this candidate the hive map
/// renders no documentation cluster at all. Skipped when another candidate
/// already owns the `docs` prefix.
fn docs_module_candidates(
    root: &Path,
    existing: &[ModuleCandidate],
    budget: ScanBudget<'_>,
) -> Result<Vec<ModuleCandidate>, CityIslandUnavailableReason> {
    if budget.expired() {
        return Err(CityIslandUnavailableReason::ScanTimeout);
    }
    let docs_dir = root.join("docs");
    let meta = match fs::symlink_metadata(&docs_dir) {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            budget.mark(map_walk_error(error));
            return Ok(Vec::new());
        }
    };
    if !meta.is_dir() {
        return Ok(Vec::new());
    }
    let owned_elsewhere = existing.iter().any(|candidate| {
        candidate.relative_path == "docs" || candidate.relative_path.starts_with("docs/")
    });
    if owned_elsewhere {
        return Ok(Vec::new());
    }
    Ok(vec![ModuleCandidate {
        relative_path: "docs".to_owned(),
        name: "Документация".to_owned(),
        kind: CityBuildingKind::Docs,
        district: CityDistrictKind::Docs,
        language: "markdown".to_owned(),
    }])
}

fn fallback_module_candidates(
    root: &Path,
    budget: ScanBudget<'_>,
) -> Result<Vec<ModuleCandidate>, CityIslandUnavailableReason> {
    if budget.expired() {
        return Err(CityIslandUnavailableReason::ScanTimeout);
    }
    let mut candidates = Vec::new();
    for source_dir in FALLBACK_SOURCE_DIR_NAMES {
        let dir = root.join(source_dir);
        let meta = match fs::symlink_metadata(&dir) {
            Ok(meta) => meta,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => {
                budget.mark(map_walk_error(error));
                continue;
            }
        };
        if meta.is_symlink() || !meta.is_dir() {
            continue;
        }
        candidates.push(ModuleCandidate {
            relative_path: (*source_dir).to_owned(),
            name: (*source_dir).to_owned(),
            kind: CityBuildingKind::Module,
            district: CityDistrictKind::Other,
            language: "generic".to_owned(),
        });
    }
    Ok(candidates)
}

/// Single bounded walk over the repository collecting regular source files.
fn walk_source_files(
    dir: &Path,
    relative: &str,
    depth: usize,
    out: &mut Vec<WalkedFile>,
    budget: ScanBudget<'_>,
) -> Result<(), CityIslandUnavailableReason> {
    if depth > MAX_SCAN_DEPTH || out.len() >= MAX_FILES_PER_REPO {
        budget.mark(CityIslandUnavailableReason::ScanLimit);
        return Ok(());
    }
    let entries = bounded_sorted_entries(dir, budget)?;
    let dotnet_here = entries.0.iter().any(|(name, _)| {
        let lower = name.to_ascii_lowercase();
        lower.ends_with(".sln") || lower.ends_with(".csproj")
    });
    let within_src = relative.split('/').any(|part| part == "src");
    for (name, path) in entries.0 {
        let meta = match fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(error) => {
                budget.mark(map_walk_error(error));
                continue;
            }
        };
        if meta.is_symlink() {
            continue;
        }
        let child_relative = join_relative(relative, Path::new(&name).as_os_str());
        if meta.is_dir() {
            if is_skipped_dir_name(&name, dotnet_here, within_src) {
                continue;
            }
            match walk_source_files(&path, &child_relative, depth + 1, out, budget) {
                Ok(()) => {}
                Err(CityIslandUnavailableReason::ScanTimeout) => {
                    return Err(CityIslandUnavailableReason::ScanTimeout)
                }
                Err(reason) => budget.mark(reason),
            }
        } else if meta.is_file() {
            if out.len() >= MAX_FILES_PER_REPO {
                budget.mark(CityIslandUnavailableReason::ScanLimit);
                return Ok(());
            }
            let extension = extension_of(&name);
            out.push(WalkedFile {
                relative_path: child_relative,
                absolute_path: path,
                extension,
            });
        }
        if budget.expired() {
            return Err(CityIslandUnavailableReason::ScanTimeout);
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Archipelago orchestration
// ---------------------------------------------------------------------------

/// Inputs of the archipelago build; the scanner never mutates them.
pub struct CityMapInputs<'a> {
    /// Watched repository roots (absolute paths). The first repository is the
    /// capital city; the rest are satellites. The Hive has no special
    /// "Eva sources" path — every project is an ordinary checkout.
    pub watched_repositories: &'a [String],
    /// Previously published satellites keyed by public island id; reused when
    /// the scan budget is exhausted or the repository fingerprint is
    /// unchanged at the caller level.
    pub cached_satellites: &'a BTreeMap<String, CityIsland>,
}

/// Builds the full archipelago with the documented scan budgets.
pub fn build_archipelago(inputs: &CityMapInputs, now_ms: i64) -> HiveCityMapSnapshot {
    build_archipelago_with_budgets(
        inputs,
        now_ms,
        MAX_REPO_SCAN_DURATION,
        MAX_TOTAL_SCAN_DURATION,
    )
}

/// Testable variant with explicit budgets; the contract matches
/// [`build_archipelago`].
pub fn build_archipelago_with_budgets(
    inputs: &CityMapInputs,
    now_ms: i64,
    repo_budget: Duration,
    total_budget: Duration,
) -> HiveCityMapSnapshot {
    let started = Instant::now();
    // The first configured project is scanned as the capital. The embedded
    // EvoHime manifest is used only when no project checkout is configured.
    let capital_path = inputs
        .watched_repositories
        .first()
        .map(|raw| raw.trim())
        .filter(|path| !path.is_empty());
    let capital = match capital_path {
        Some(path) => {
            let deadline = Instant::now() + repo_budget.min(total_budget);
            match scan_island(
                Path::new(path),
                CAPITAL_ISLAND_ID.to_owned(),
                &last_segment(&canonical_path_string(path)),
                CityIslandRole::Capital,
                Some(deadline),
            ) {
                Ok(island) => island,
                Err(reason) => unavailable_island(
                    CAPITAL_ISLAND_ID.to_owned(),
                    last_segment(&canonical_path_string(path)),
                    CityIslandRole::Capital,
                    reason,
                ),
            }
        }
        _ => embedded_capital_island(),
    };
    let _ = started;

    // Satellites: canonical order by public id, budget shared.
    // The capital already renders the first project checkout: a satellite
    // pointing at the same directory must not duplicate it as a second city.
    let capital_canonical = capital_path.map(resolve_repo_root);
    let mut entries: Vec<(String, String, PathBuf)> = Vec::new();
    let mut seen_canonical: BTreeSet<String> = BTreeSet::new();
    for raw in inputs.watched_repositories.iter().skip(1) {
        let canonical = resolve_repo_root(raw);
        if canonical.is_empty()
            || Some(canonical.as_str()) == capital_canonical.as_deref()
            || !seen_canonical.insert(canonical.clone())
        {
            continue;
        }
        let id = satellite_id_for(&canonical);
        let name = last_segment(&canonical);
        entries.push((id, name, PathBuf::from(raw)));
    }
    entries.sort_by(|a, b| (a.0.as_str(), a.1.as_str()).cmp(&(b.0.as_str(), b.1.as_str())));
    entries.truncate(MAX_SATELLITES);

    let mut satellites = Vec::with_capacity(entries.len());
    for (id, name, root) in entries {
        let elapsed = started.elapsed();
        let remaining = total_budget.saturating_sub(elapsed);
        if remaining.is_zero() {
            satellites.push(
                inputs
                    .cached_satellites
                    .get(&id)
                    .cloned()
                    .unwrap_or_else(|| {
                        unavailable_island(
                            id,
                            name,
                            CityIslandRole::Satellite,
                            CityIslandUnavailableReason::ScanTimeout,
                        )
                    }),
            );
            continue;
        }
        let budget = repo_budget.min(remaining);
        let deadline = Instant::now() + budget;
        match scan_island(
            &root,
            id.clone(),
            &name,
            CityIslandRole::Satellite,
            Some(deadline),
        ) {
            Ok(island) => satellites.push(island),
            Err(reason) => satellites.push(
                inputs
                    .cached_satellites
                    .get(&id)
                    .cloned()
                    .unwrap_or_else(|| {
                        unavailable_island(id, name, CityIslandRole::Satellite, reason)
                    }),
            ),
        }
    }
    assemble_snapshot(capital, satellites, now_ms)
}

/// Canonicalized repository root used for satellite identity: an fs-resolved
/// canonical path when possible, a normalized string otherwise. The daemon
/// reuse-cache keys repositories by exactly this value.
pub fn resolve_repo_root(raw: &str) -> String {
    if raw.trim().is_empty() {
        return String::new();
    }
    match fs::canonicalize(raw) {
        Ok(path) => canonical_path_string(&path.to_string_lossy()),
        Err(_) => canonical_path_string(raw),
    }
}

/// Instantly builds the cold-start snapshot without touching the file system:
/// the embedded capital and no satellites. Used while the first background
/// scan of [`build_archipelago`] is still in flight.
pub fn offline_snapshot(now_ms: i64) -> HiveCityMapSnapshot {
    let capital = embedded_capital_island();
    HiveCityMapSnapshot {
        schema_version: HIVE_CITY_MAP_SCHEMA_VERSION,
        generated_at_ms: now_ms,
        revision_hash: compute_snapshot_revision_hash(&capital, &[]),
        capital,
        satellites: Vec::new(),
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn write_file(path: &Path, contents: &str) {
        fs::create_dir_all(path.parent().expect("parent exists in fixtures"))
            .expect("fixture mkdir");
        fs::write(path, contents).expect("fixture write");
    }

    #[test]
    fn manifest_only_timeout_retains_real_module_and_marks_counts_partial() {
        let temp = tempfile::tempdir().expect("tempdir");
        write_file(
            &temp.path().join("Cargo.toml"),
            "[workspace]\nmembers = [\"crates/api\"]\n",
        );
        write_file(
            &temp.path().join("crates/api/Cargo.toml"),
            "[package]\nname = \"api\"\n",
        );
        write_file(
            &temp.path().join("crates/api/src/lib.rs"),
            "pub fn api() {}\n",
        );
        let island = scan_island_with_deadlines(
            temp.path(),
            CAPITAL_ISLAND_ID.to_owned(),
            "fixture",
            CityIslandRole::Capital,
            None,
            Some(Instant::now()),
        )
        .expect("manifest evidence survives detail timeout");
        assert_eq!(island.status, CityIslandStatus::Partial);
        assert_eq!(
            island.reason,
            Some(CityIslandUnavailableReason::ScanTimeout)
        );
        assert!(island
            .buildings
            .iter()
            .any(|building| building.relative_path == "crates/api"));
        assert_eq!(island.total_lines, 0);
        validate_island(&island).expect("partial island contract");
        let full = scan_island(
            temp.path(),
            CAPITAL_ISLAND_ID.to_owned(),
            "fixture",
            CityIslandRole::Capital,
            None,
        )
        .expect("full scan");
        assert_eq!(full.status, CityIslandStatus::Ready);
        assert!(full.total_lines > island.total_lines);
        assert_ne!(island.revision_hash, full.revision_hash);
        assert_eq!(
            scan_island(
                temp.path(),
                CAPITAL_ISLAND_ID.to_owned(),
                "fixture",
                CityIslandRole::Capital,
                Some(Instant::now())
            ),
            Err(CityIslandUnavailableReason::ScanTimeout)
        );
        assert_eq!(
            repository_fingerprint_with_deadline(temp.path(), Some(Instant::now())),
            Err(CityIslandUnavailableReason::ScanTimeout)
        );
    }

    #[test]
    fn bounded_directory_and_depth_cannot_be_ready_or_cached() {
        let temp = tempfile::tempdir().expect("tempdir");
        for index in 0..=MAX_ENTRIES_PER_DIR {
            write_file(
                &temp.path().join(format!("src/f{index:04}.rs")),
                "fn observed() {}\n",
            );
        }
        let island = scan_island(
            temp.path(),
            CAPITAL_ISLAND_ID.to_owned(),
            "fixture",
            CityIslandRole::Capital,
            None,
        )
        .expect("bounded map");
        assert_eq!(island.status, CityIslandStatus::Partial);
        assert_eq!(island.reason, Some(CityIslandUnavailableReason::ScanLimit));
        assert_eq!(island.total_files as usize, MAX_ENTRIES_PER_DIR);
        assert_eq!(
            repository_fingerprint(temp.path()),
            Err(CityIslandUnavailableReason::ScanLimit)
        );

        let deep = tempfile::tempdir().expect("deep fixture");
        let mut path = deep.path().join("src");
        for _ in 0..=MAX_SCAN_DEPTH {
            path.push("nested");
        }
        write_file(&path.join("file.rs"), "fn deep() {}\n");
        let island = scan_island(
            deep.path(),
            CAPITAL_ISLAND_ID.to_owned(),
            "fixture",
            CityIslandRole::Capital,
            None,
        )
        .expect("depth-limited map");
        assert_eq!(island.status, CityIslandStatus::Partial);
        assert_eq!(island.reason, Some(CityIslandUnavailableReason::ScanLimit));
        assert_eq!(
            repository_fingerprint(deep.path()),
            Err(CityIslandUnavailableReason::ScanLimit)
        );
    }

    #[test]
    fn file_cap_and_missing_observed_file_remain_explicit() {
        let temp = tempfile::tempdir().expect("fixture");
        let coverage = Cell::new(None);
        let budget = ScanBudget {
            deadline: None,
            coverage: Some(&coverage),
        };
        let mut files = vec![
            WalkedFile {
                relative_path: "observed.rs".to_owned(),
                absolute_path: temp.path().join("observed.rs"),
                extension: "rs".to_owned()
            };
            MAX_FILES_PER_REPO
        ];
        walk_source_files(temp.path(), "", 0, &mut files, budget).expect("bounded traversal");
        assert_eq!(coverage.get(), Some(CityIslandUnavailableReason::ScanLimit));
        assert_eq!(files.len(), MAX_FILES_PER_REPO);
        coverage.set(None);
        assert!(count_file_lines(&temp.path().join("vanished.rs"), "rs", budget).is_err());
        assert_eq!(
            coverage.get(),
            Some(CityIslandUnavailableReason::RepoNotFound)
        );
    }

    #[test]
    fn oversized_text_is_partial_but_intentionally_binary_files_are_not() {
        let temp = tempfile::tempdir().expect("fixture");
        write_file(&temp.path().join("src/lib.rs"), "fn observed() {}\n");
        let bytes = vec![b'a'; (MAX_SOURCE_FILE_BYTES + 1) as usize];
        std::fs::write(temp.path().join("src/binary.png"), &bytes).expect("binary fixture");
        let scan = || {
            scan_island(
                temp.path(),
                CAPITAL_ISLAND_ID.to_owned(),
                "fixture",
                CityIslandRole::Capital,
                None,
            )
            .expect("scan")
        };
        assert_eq!(scan().status, CityIslandStatus::Ready);
        let before = repository_fingerprint(temp.path()).expect("metadata signature");
        write_file(
            &temp.path().join("src/lib.rs"),
            "fn observed() {}\nfn additional() {}\n",
        );
        let changed = repository_fingerprint(temp.path()).expect("changed source signature");
        assert_ne!(before, changed);
        std::fs::write(temp.path().join("src/oversize.rs"), &bytes).expect("text fixture");
        let island = scan();
        assert_eq!(island.status, CityIslandStatus::Partial);
        assert_eq!(island.reason, Some(CityIslandUnavailableReason::ScanLimit));
        assert_eq!(island.total_files, 3);
    }

    #[test]
    fn invalid_manifest_path_does_not_claim_complete_structure() {
        let temp = tempfile::tempdir().expect("fixture");
        std::fs::create_dir(temp.path().join("Cargo.toml")).expect("invalid manifest path");
        write_file(&temp.path().join("src/lib.rs"), "fn observed() {}\n");
        let island = scan_island(
            temp.path(),
            CAPITAL_ISLAND_ID.to_owned(),
            "fixture",
            CityIslandRole::Capital,
            None,
        )
        .expect("partial map");
        assert_eq!(island.status, CityIslandStatus::Partial);
        assert_eq!(
            island.reason,
            Some(CityIslandUnavailableReason::RepoUnreadable)
        );
        assert!(!island.buildings.is_empty());
        assert_eq!(
            repository_fingerprint(temp.path()),
            Err(CityIslandUnavailableReason::InvalidManifest)
        );
    }

    #[test]
    fn workspace_binding_changes_revision_even_for_same_basename() {
        let island = unavailable_island(
            CAPITAL_ISLAND_ID.to_owned(),
            "repo".to_owned(),
            CityIslandRole::Capital,
            CityIslandUnavailableReason::ScanTimeout,
        );
        let first = bind_island_to_workspace(island.clone(), "G:/one/repo");
        let other = bind_island_to_workspace(island, "G:/two/repo");
        assert_eq!(
            first.workspace_key.as_deref(),
            Some("27e384a80ac9d0cbba9621f3231aa3e0")
        );
        assert_ne!(first.workspace_key, other.workspace_key);
        assert_ne!(first.revision_hash, other.revision_hash);
    }

    #[test]
    fn fnv_is_deterministic_and_input_sensitive() {
        let a = fnv1a_128(b"crates/evohime-hive");
        let b = fnv1a_128(b"crates/evohime-hive");
        let c = fnv1a_128(b"crates/evohime-permissions");
        assert_eq!(a, b);
        assert_ne!(a, c);
        // FNV-1a 128 of the empty message equals the offset basis.
        assert_eq!(fnv1a_128(b""), 0x6c62272e_07bb0142_62b82175_6295c58d);
        assert_eq!(fnv_hex(fnv1a_128(b"")).len(), 32);
    }

    #[test]
    fn canonical_path_string_normalizes_separators_and_unc_prefix() {
        // Both expectations are lowercased on both sides so the test is
        // independent of the host file-system case sensitivity.
        assert_eq!(
            canonical_path_string(r"\\?\C:\Repo\Sub").to_ascii_lowercase(),
            "c:/repo/sub"
        );
        assert_eq!(canonical_path_string("/tmp/repo/"), "/tmp/repo");
        assert_eq!(canonical_path_string("a//b///c"), "a/b/c");
        // `..` is not resolved here by contract (it is forbidden downstream).
        assert!(canonical_path_string("a/b/../c").contains(".."));
    }

    #[test]
    fn satellite_id_is_stable_and_hex_shaped() {
        let id = satellite_id_for("d:/github/evohime");
        assert!(id.starts_with("sat-"));
        assert_eq!(id.len(), 4 + 16);
        // Case- and separator-insensitive identity on Windows.
        if cfg!(windows) {
            assert_eq!(
                satellite_id_for(&canonical_path_string("D:\\GitHub\\EvoHime")),
                satellite_id_for("d:/github/evohime")
            );
        }
        assert_ne!(
            satellite_id_for("d:/github/evohime"),
            satellite_id_for("d:/github/evohime-eva")
        );
    }

    #[test]
    fn parses_real_evohime_workspace_cargo_toml() {
        let manifest_dir = std::env::var("CARGO_MANIFEST_DIR")
            .map(PathBuf::from)
            .expect("CARGO_MANIFEST_DIR is set by cargo");
        // CARGO_MANIFEST_DIR points at crates/evohime-hive; the repository
        // root is two ancestors above it.
        let repo_root = manifest_dir.ancestors().nth(2).expect("repo root ancestor");
        let bytes = fs::read(repo_root.join("Cargo.toml")).expect("root Cargo.toml exists");
        let manifest = parse_cargo_manifest_subset(&bytes);
        assert!(manifest.is_workspace);
        assert!(manifest
            .members
            .iter()
            .any(|member| member == "crates/evohime-hive"));
        assert!(manifest
            .members
            .iter()
            .any(|member| member == "crates/evohime-core"));
        assert!(manifest.members.len() >= 20);
    }

    #[test]
    fn parses_comments_strings_and_workspace_deps() {
        let sample = r#"
[package]
name = "demo-worker" # package name
description = "a = b # c"

[dependencies]
serde = { workspace = true }
tracing = { workspace = true, features = ["fmt"] }
desktop-bridge = { path = "../desktop-bridge" }
plain-dep = "1.2"

[dev-dependencies]
tempfile = { workspace = true }

[target.'cfg(windows)'.dependencies]
windows-svc = "0.1"

[workspace]
members = [
    "crates/alpha", # comment inside array
    "crates/beta",
]

[workspace.dependencies]
serde = { version = "1", features = ["derive"] }
desktop-bridge = { path = "crates/desktop-bridge" }
"#;
        let manifest = parse_cargo_manifest_subset(sample.as_bytes());
        assert!(manifest.is_workspace);
        assert_eq!(manifest.package_name.as_deref(), Some("demo-worker"));
        assert_eq!(manifest.members.len(), 2);
        assert!(manifest.members.contains(&"crates/alpha".to_owned()));
        assert!(manifest
            .dependency_paths
            .iter()
            .any(|(name, reference)| name == "desktop-bridge"
                && reference == &CargoDependencyRef::Path("../desktop-bridge".to_owned())));
        assert!(manifest.dependency_paths.iter().any(
            |(name, reference)| name == "serde" && *reference == CargoDependencyRef::Workspace
        ));
        assert!(manifest
            .workspace_dependency_paths
            .iter()
            .any(|(name, path)| name == "desktop-bridge" && path == "crates/desktop-bridge"));
    }

    #[test]
    fn scans_rust_workspace_with_internal_dependency_edges() {
        let tmp = tempfile::TempDir::new().expect("tempdir");
        let root = tmp.path();
        let root_manifest = "\
[workspace]\nmembers = [\"crates/alpha\", \"crates/beta\", \"crates/gamma\"]\n\n[workspace.dependencies]\ngamma = { path = \"crates/gamma\" }\n";
        write_file(&root.join("Cargo.toml"), root_manifest);
        write_file(
            &root.join("crates/alpha/Cargo.toml"),
            "[package]\nname = \"alpha\"\n\n[dependencies]\nbeta = { path = \"../beta\" }\ngamma = { workspace = true }\n",
        );
        write_file(&root.join("crates/alpha/src/lib.rs"), "pub fn alpha() {}\n");
        write_file(
            &root.join("crates/beta/Cargo.toml"),
            "[package]\nname = \"beta\"\n",
        );
        write_file(&root.join("crates/beta/src/lib.rs"), "pub fn beta() {}\n");
        write_file(
            &root.join("crates/gamma/Cargo.toml"),
            "[package]\nname = \"gamma\"\n",
        );
        write_file(&root.join("crates/gamma/src/lib.rs"), "pub fn gamma() {}\n");

        let island = scan_island(
            root,
            "sat-abc".to_owned(),
            "alpha",
            CityIslandRole::Satellite,
            Some(Instant::now() + MAX_REPO_SCAN_DURATION),
        )
        .expect("scan succeeds");

        assert_eq!(island.ecosystem, CityEcosystem::Rust);
        assert_eq!(island.status, CityIslandStatus::Ready);
        assert_eq!(island.buildings.len(), 3);
        assert!(island
            .buildings
            .iter()
            .all(|building| building.file_count >= 1));
        // alpha -> beta (path dep) and alpha -> gamma (workspace dep).
        assert_eq!(island.edges.len(), 2);
        let ab = island
            .edges
            .iter()
            .find(|edge| edge.from_id == "crates/alpha" && edge.to_id == "crates/beta")
            .expect("alpha->beta edge");
        assert_eq!(ab.kind, CityEdgeKind::Dependency);
        let ag = island
            .edges
            .iter()
            .find(|edge| edge.from_id == "crates/alpha" && edge.to_id == "crates/gamma")
            .expect("alpha->gamma edge");
        assert_eq!(ag.kind, CityEdgeKind::Dependency);
        validate_island(&island).expect("island valid");
    }

    #[test]
    fn scanning_is_deterministic() {
        let tmp = tempfile::TempDir::new().expect("tempdir");
        let root = tmp.path();
        write_file(&root.join("Cargo.toml"), "[package]\nname = \"loan\"\n");
        write_file(&root.join("src/lib.rs"), "pub struct Loan;\n");
        write_file(&root.join("src/main.rs"), "fn main() {}\n");
        let run = |label: &str| {
            scan_island(
                root,
                "sat-det".to_owned(),
                label,
                CityIslandRole::Satellite,
                Some(Instant::now() + MAX_REPO_SCAN_DURATION),
            )
            .expect("scan succeeds")
        };
        let island_a = run("loan");
        let island_b = run("loan");
        assert_eq!(island_a, island_b);
        assert!(!island_a.structure_hash.is_empty());
        assert!(!island_a.revision_hash.is_empty());
        assert!(island_a.accent_hue <= 360);
        // Root single-package building is always present.
        assert_eq!(island_a.buildings.len(), 1);
        assert_eq!(island_a.buildings[0].id, ".");
        assert_eq!(island_a.buildings[0].file_count, 3);
    }

    #[test]
    fn scans_node_monorepo_with_internal_dep_edges() {
        let tmp = tempfile::TempDir::new().expect("tempdir");
        let root = tmp.path();
        write_file(
            &root.join("package.json"),
            r#"{"name":"monorepo","workspaces":["*"]}"#,
        );
        write_file(&root.join("src/main.ts"), "console.log('hi');\n");
        write_file(
            &root.join("shared/package.json"),
            r#"{"name":"shared-lib"}"#,
        );
        write_file(&root.join("shared/index.js"), "export {};\n");
        // `apps` is the depth-1 package that declares the dependency.
        let apps_dir = root.join("apps");
        fs::create_dir_all(&apps_dir).expect("mkdir");
        write_file(
            &apps_dir.join("package.json"),
            r#"{"name":"client","dependencies":{"shared-lib":"1.0.0"}}"#,
        );

        let island = scan_island(
            root,
            "sat-node".to_owned(),
            "monorepo",
            CityIslandRole::Satellite,
            Some(Instant::now() + MAX_REPO_SCAN_DURATION),
        )
        .expect("scan succeeds");
        assert_eq!(island.ecosystem, CityEcosystem::Node);
        // Depth-1 packages become module buildings.
        let ids: Vec<&str> = island.buildings.iter().map(|b| b.id.as_str()).collect();
        assert!(ids.contains(&"shared"));
        assert!(ids.contains(&"apps"));
        // apps -> shared via the declared dependency name.
        assert_eq!(island.edges.len(), 1);
        assert_eq!(island.edges[0].from_id, "apps");
        assert_eq!(island.edges[0].to_id, "shared");
    }

    #[test]
    fn falls_back_to_top_level_dirs_without_manifests() {
        let tmp = tempfile::TempDir::new().expect("tempdir");
        let root = tmp.path();
        write_file(&root.join("src/util.py"), "print('x')\n");
        write_file(&root.join("app/main.go"), "package main\n");
        let island = scan_island(
            root,
            "sat-gen".to_owned(),
            "generic",
            CityIslandRole::Satellite,
            Some(Instant::now() + MAX_REPO_SCAN_DURATION),
        )
        .expect("scan succeeds");
        assert_eq!(island.ecosystem, CityEcosystem::Generic);
        let ids: Vec<&str> = island.buildings.iter().map(|b| b.id.as_str()).collect();
        assert!(ids.contains(&"src"));
        assert!(ids.contains(&"app"));
    }

    #[test]
    fn android_project_keeps_app_and_docs_with_deep_kotlin_sources() {
        let tmp = tempfile::TempDir::new().expect("tempdir");
        let root = tmp.path();
        write_file(&root.join("settings.gradle.kts"), "include(\":app\")\n");
        write_file(&root.join("app/build.gradle.kts"), "plugins {}\n");
        write_file(
            &root.join("app/src/main/java/com/example/sweetcolony/Picture.kt"),
            "object Picture {}\n",
        );
        write_file(
            &root.join("app/src/test/java/com/example/sweetcolony/PictureTest.kt"),
            "class PictureTest {}\n",
        );
        write_file(&root.join("docs/gdd.md"), "# Game design\n");
        write_file(&root.join("app/build/generated/Generated.kt"), "ignore\n");
        let island = scan_island(
            root,
            "sat-android".to_owned(),
            "android",
            CityIslandRole::Satellite,
            Some(Instant::now() + MAX_REPO_SCAN_DURATION),
        )
        .expect("scan succeeds");
        let app = island
            .buildings
            .iter()
            .find(|building| building.id == "app")
            .expect("application module");
        assert_eq!(app.file_count, 3);
        assert!(app
            .file_houses
            .iter()
            .any(|path| path.ends_with("Picture.kt")));
        assert!(app
            .file_houses
            .iter()
            .any(|path| path.ends_with("PictureTest.kt")));
        assert!(!app
            .file_houses
            .iter()
            .any(|path| path.contains("Generated.kt")));
        let docs = island
            .buildings
            .iter()
            .find(|building| building.id == "docs")
            .expect("docs module");
        assert_eq!(docs.file_count, 1);
        assert!(is_manifest_name("settings.gradle.kts"));
        assert!(is_manifest_name("build.gradle"));
    }

    #[test]
    fn docs_tree_becomes_docs_district_module() {
        let tmp = tempfile::TempDir::new().expect("tempdir");
        let root = tmp.path();
        write_file(
            &root.join("Cargo.toml"),
            "[workspace]\nmembers = [\"crates/alpha\"]\n",
        );
        write_file(
            &root.join("crates/alpha/Cargo.toml"),
            "[package]\nname = \"alpha\"\n",
        );
        write_file(&root.join("crates/alpha/src/lib.rs"), "pub struct A;\n");
        write_file(&root.join("docs/README.md"), "# Guide\n");
        write_file(&root.join("docs/architecture.md"), "# Architecture\n");

        let island = scan_island(
            root,
            "sat-docs".to_owned(),
            "with-docs",
            CityIslandRole::Satellite,
            Some(Instant::now() + MAX_REPO_SCAN_DURATION),
        )
        .expect("scan succeeds");
        let docs = island
            .buildings
            .iter()
            .find(|building| building.id == "docs")
            .expect("docs building present");
        assert_eq!(docs.kind, CityBuildingKind::Docs);
        assert_eq!(docs.district_id, "docs");
        assert_eq!(docs.language, "markdown");
        // Both markdown files are counted for the docs module.
        assert_eq!(docs.file_count, 2);
        // Documentation owns no dependency edges.
        assert!(island
            .edges
            .iter()
            .all(|edge| edge.from_id != "docs" && edge.to_id != "docs"));
        let district = island
            .districts
            .iter()
            .find(|district| district.id == "docs")
            .expect("docs district present");
        assert_eq!(district.kind, CityDistrictKind::Docs);
        validate_island(&island).expect("island valid");
    }

    #[test]
    fn docs_candidate_is_skipped_when_prefix_owned_elsewhere() {
        let tmp = tempfile::TempDir::new().expect("tempdir");
        let root = tmp.path();
        fs::create_dir_all(root.join("docs")).expect("mkdir docs");
        let owned = vec![ModuleCandidate {
            relative_path: "docs/generator".to_owned(),
            name: "docs-generator".to_owned(),
            kind: CityBuildingKind::Service,
            district: CityDistrictKind::App,
            language: "rust".to_owned(),
        }];
        assert!(docs_module_candidates(
            root,
            &owned,
            ScanBudget {
                deadline: None,
                coverage: None
            }
        )
        .expect("no error")
        .is_empty());
        // Without an owner of the `docs` prefix the candidate is proposed.
        let free = docs_module_candidates(
            root,
            &[],
            ScanBudget {
                deadline: None,
                coverage: None,
            },
        )
        .expect("no error");
        assert_eq!(free.len(), 1);
        assert_eq!(free[0].relative_path, "docs");
    }

    #[test]
    fn embedded_capital_matches_real_crate_names() {
        let capital = embedded_capital_island();
        assert_eq!(capital.id, CAPITAL_ISLAND_ID);
        assert_eq!(capital.role, CityIslandRole::Capital);
        assert_eq!(capital.source, CityIslandSource::EmbeddedManifest);
        assert_eq!(capital.ecosystem, CityEcosystem::Mixed);
        assert!(capital
            .buildings
            .iter()
            .any(|building| building.id == "crates/evohime-core"
                && building.kind == CityBuildingKind::Citadel));
        assert!(capital
            .buildings
            .iter()
            .any(|building| building.id == "desktop/evohime-electron"
                && building.kind == CityBuildingKind::Ui));
        assert!(capital.buildings.len() <= MAX_BUILDINGS_PER_ISLAND);
        assert!(capital
            .edges
            .iter()
            .any(|edge| edge.from_id == "desktop/evohime-electron"
                && edge.to_id == "crates/desktop-ipc"));
        validate_island(&capital).expect("embedded capital valid");
    }

    #[test]
    fn missing_live_capital_is_reported_instead_of_showing_unrelated_embedded_map() {
        let inputs = CityMapInputs {
            watched_repositories: &["Z:\\definitely\\missing\\capital".to_owned()],
            cached_satellites: &BTreeMap::new(),
        };
        let snapshot = build_archipelago(&inputs, 42);
        assert_eq!(snapshot.capital.source, CityIslandSource::LiveWorkspace);
        assert_eq!(snapshot.capital.name, "capital");
        assert_eq!(snapshot.capital.status, CityIslandStatus::Unavailable);
        assert_eq!(
            snapshot.capital.reason,
            Some(CityIslandUnavailableReason::RepoNotFound)
        );
        assert!(snapshot.satellites.is_empty());
        assert_eq!(snapshot.generated_at_ms, 42);
    }

    #[test]
    fn duplicate_spellings_of_the_capital_never_become_satellites() {
        let tmp = tempfile::TempDir::new().expect("tempdir");
        let live = tmp.path().join("EvoHime");
        write_file(&live.join("src/lib.rs"), "pub fn eva() {}\n");
        let live_path = live.to_string_lossy().into_owned();
        // Several spellings of the same checkout (raw, trailing separator,
        // doubled separator) must all collapse into the capital alone.
        let watched = [
            live_path.clone(),
            format!("{live_path}/"),
            format!("{live_path}//"),
        ];
        let inputs = CityMapInputs {
            watched_repositories: &watched,
            cached_satellites: &BTreeMap::new(),
        };
        let snapshot = build_archipelago(&inputs, 11);

        assert_eq!(snapshot.capital.source, CityIslandSource::LiveWorkspace);
        assert_eq!(snapshot.capital.role, CityIslandRole::Capital);
        assert!(
            snapshot.satellites.is_empty(),
            "a repository pointing at the capital checkout must not become a satellite"
        );
    }

    #[test]
    fn watched_repository_without_disk_becomes_unavailable_island() {
        let tmp = tempfile::TempDir::new().expect("tempdir");
        let live = tmp.path().join("live-repo");
        write_file(&live.join("src/lib.rs"), "pub fn x() {}\n");
        let live_path = live.to_string_lossy().into_owned();
        let watched = [live_path, "C:\\definitely\\missing\\satellite".to_owned()];
        let inputs = CityMapInputs {
            watched_repositories: &watched,
            cached_satellites: &BTreeMap::new(),
        };
        let snapshot = build_archipelago(&inputs, 7);
        assert_eq!(snapshot.satellites.len(), 1);
        let satellite = &snapshot.satellites[0];
        assert_eq!(satellite.status, CityIslandStatus::Unavailable);
        assert_eq!(
            satellite.reason,
            Some(CityIslandUnavailableReason::RepoNotFound)
        );
        assert!(satellite.buildings.is_empty());
        assert_eq!(snapshot.capital.source, CityIslandSource::LiveWorkspace);
    }

    #[test]
    fn satellites_are_capped_and_sorted_canonically() {
        let tmp = tempfile::TempDir::new().expect("tempdir");
        let capital = tmp.path().join("capital");
        write_file(&capital.join("src/lib.rs"), "pub fn c() {}\n");
        let mut repos: Vec<String> = vec![capital.to_string_lossy().into_owned()];
        for index in 0..(MAX_SATELLITES + 4) {
            let dir = tmp.path().join(format!("repo_{index:02}"));
            write_file(&dir.join("src/lib.rs"), "pub fn f() {}\n");
            repos.push(dir.to_string_lossy().into_owned());
        }
        repos.reverse();
        let inputs = CityMapInputs {
            watched_repositories: &repos,
            cached_satellites: &BTreeMap::new(),
        };
        let snapshot = build_archipelago(&inputs, 0);
        assert_eq!(snapshot.satellites.len(), MAX_SATELLITES);
        let mut sorted = snapshot.satellites.clone();
        sorted.sort_by(|a, b| {
            (a.id.as_str(), a.name.as_str()).cmp(&(b.id.as_str(), b.name.as_str()))
        });
        assert_eq!(snapshot.satellites, sorted);
    }

    #[test]
    fn budget_exhaustion_uses_cache_then_reports_timeout() {
        let tmp = tempfile::TempDir::new().expect("tempdir");
        let repo = tmp.path().join("repo");
        write_file(&repo.join("src/lib.rs"), "pub fn r() {}\n");
        let canonical = resolve_repo_root(&repo.to_string_lossy());
        let cached_id = satellite_id_for(&canonical);
        let mut cached_island = embedded_capital_island();
        cached_island.id = cached_id.clone();
        cached_island.role = CityIslandRole::Satellite;
        cached_island.name = "repo".to_owned();
        let cached_island = prepare_island(cached_island);
        let mut cached = BTreeMap::new();
        cached.insert(cached_id.clone(), cached_island);
        // The first repository is the capital (missing on disk), the second
        // is the satellite.
        let watched = [
            "Z:\\definitely\\missing\\capital".to_owned(),
            repo.to_string_lossy().into_owned(),
        ];
        // Total budget exactly zero: the satellite is served from the cache.
        let inputs_cached = CityMapInputs {
            watched_repositories: &watched,
            cached_satellites: &cached,
        };
        let snapshot = build_archipelago_with_budgets(
            &inputs_cached,
            0,
            MAX_REPO_SCAN_DURATION,
            Duration::ZERO,
        );
        assert_eq!(snapshot.satellites.len(), 1);
        assert_eq!(snapshot.satellites[0].id, cached_id);
        assert_eq!(
            snapshot.satellites[0].source,
            CityIslandSource::EmbeddedManifest
        );
        // Without cache the timeout reason is explicit.
        let inputs_no_cache = CityMapInputs {
            watched_repositories: &watched,
            cached_satellites: &BTreeMap::new(),
        };
        let snapshot = build_archipelago_with_budgets(
            &inputs_no_cache,
            0,
            MAX_REPO_SCAN_DURATION,
            Duration::ZERO,
        );
        assert_eq!(
            snapshot.satellites[0].reason,
            Some(CityIslandUnavailableReason::ScanTimeout)
        );
    }

    #[test]
    fn worst_case_full_archipelago_fits_payload_budget() {
        // Maximal nominal configuration: 12 satellites x 48 buildings with
        // saturated edge graphs each.
        let mut satellites = Vec::new();
        for satellite_index in 0..MAX_SATELLITES {
            let mut buildings = Vec::new();
            for building_index in 0..MAX_BUILDINGS_PER_ISLAND {
                let building_id = format!(
                    "services/area-{satellite_index:02}/module-{building_index:03}-with-a-long-descriptive-name"
                );
                buildings.push(CityBuilding {
                    id: building_id.clone(),
                    name: format!("service module {building_index:03} display name"),
                    district_id: "core".to_owned(),
                    kind: CityBuildingKind::Module,
                    relative_path: building_id,
                    file_count: u32::try_from(building_index + 1).unwrap_or(1),
                    line_count: u64::try_from(10_000 + building_index).unwrap_or(10_000),
                    height_weight_bp: 500,
                    language: "rust".to_owned(),
                    file_houses: Vec::new(),
                });
            }
            let mut edges = Vec::new();
            for edge_index in 0..MAX_EDGES_PER_ISLAND {
                let from_id = buildings[edge_index % buildings.len()].id.clone();
                let to_id = buildings[(edge_index + 7) % buildings.len()].id.clone();
                edges.push(CityEdge {
                    from_id,
                    to_id,
                    kind: CityEdgeKind::Dependency,
                    weight: 80,
                });
            }
            let island = CityIsland {
                id: format!("sat-{satellite_index:016x}"),
                name: format!("satellite city {satellite_index:02} with a long display name"),
                role: CityIslandRole::Satellite,
                source: CityIslandSource::LiveWorkspace,
                workspace_key: None,
                status: CityIslandStatus::Ready,
                reason: None,
                ecosystem: CityEcosystem::Generic,
                structure_hash: String::new(),
                revision_hash: String::new(),
                accent_hue: 0,
                districts: vec![CityDistrict {
                    id: "core".to_owned(),
                    label: "Core".to_owned(),
                    kind: CityDistrictKind::Core,
                }],
                buildings,
                edges,
                total_files: 4_000,
                total_lines: 120_000,
            };
            satellites.push(prepare_island(island));
        }
        let snapshot = assemble_snapshot(embedded_capital_island(), satellites, 0);
        assert!(!snapshot.capital.buildings.is_empty());
        assert!(serialized_len(&snapshot) <= MAX_CITY_MAP_PAYLOAD_BYTES);
    }

    #[test]
    fn truncation_keeps_citadels_and_drops_low_weight_modules_first() {
        let mut satellites = Vec::new();
        for satellite_index in 0..MAX_SATELLITES {
            let mut buildings = Vec::new();
            buildings.push(CityBuilding {
                id: "crates/citadel".to_owned(),
                name: "citadel".to_owned(),
                district_id: "core".to_owned(),
                kind: CityBuildingKind::Citadel,
                relative_path: "crates/citadel".to_owned(),
                file_count: 900,
                line_count: 900_000,
                height_weight_bp: 1000,
                language: "rust".to_owned(),
                file_houses: Vec::new(),
            });
            for building_index in 0..150 {
                let id = format!("mod/{satellite_index:02}/{building_index:03}-module-row");
                buildings.push(CityBuilding {
                    id: id.clone(),
                    name: format!("module {building_index:03} of satellite {satellite_index:02}"),
                    district_id: "core".to_owned(),
                    kind: CityBuildingKind::Module,
                    relative_path: id,
                    file_count: 1,
                    line_count: u64::try_from(building_index).unwrap_or(0),
                    height_weight_bp: 150,
                    language: "rust".to_owned(),
                    file_houses: Vec::new(),
                });
            }
            let island = CityIsland {
                id: format!("sat-{satellite_index:016x}"),
                name: format!("satellite {satellite_index:02}"),
                role: CityIslandRole::Satellite,
                source: CityIslandSource::LiveWorkspace,
                workspace_key: None,
                status: CityIslandStatus::Ready,
                reason: None,
                ecosystem: CityEcosystem::Generic,
                structure_hash: String::new(),
                revision_hash: String::new(),
                accent_hue: 0,
                districts: vec![CityDistrict {
                    id: "core".to_owned(),
                    label: "Core".to_owned(),
                    kind: CityDistrictKind::Core,
                }],
                buildings,
                edges: Vec::new(),
                total_files: 151,
                total_lines: 900_000,
            };
            satellites.push(prepare_island(island));
        }
        let total_before: usize = satellites.iter().map(|island| island.buildings.len()).sum();
        let snapshot = assemble_snapshot(embedded_capital_island(), satellites, 0);
        assert!(serialized_len(&snapshot) <= MAX_CITY_MAP_PAYLOAD_BYTES);
        assert!(snapshot.satellites.iter().all(|island| island
            .buildings
            .iter()
            .any(|building| building.kind == CityBuildingKind::Citadel)));
        let total_after: usize = snapshot
            .satellites
            .iter()
            .map(|island| island.buildings.len())
            .sum();
        assert!(total_after < total_before, "modules were pruned");
    }

    #[test]
    fn service_directories_are_skipped_at_any_depth() {
        let tmp = tempfile::TempDir::new().expect("tempdir");
        let root = tmp.path();
        write_file(&root.join("Cargo.toml"), "[package]\nname = \"r\"\n");
        write_file(&root.join("src/lib.rs"), "pub fn r() {}\n");
        write_file(&root.join("src/bin/daemon.rs"), "fn main() {}\n");
        write_file(&root.join("target/debug/junk.rs"), "junk\n");
        write_file(&root.join("node_modules/pkg/index.js"), "x\n");
        write_file(&root.join(".evohime/state.json"), "{}\n");
        write_file(&root.join(".evohime-cargo/registry/junk.txt"), "junk\n");
        write_file(&root.join(".git/config"), "[core]\n");
        let island = scan_island(
            root,
            "sat-skip".to_owned(),
            "r",
            CityIslandRole::Satellite,
            Some(Instant::now() + MAX_REPO_SCAN_DURATION),
        )
        .expect("scan succeeds");
        // Cargo.toml + src/lib.rs + src/bin/daemon.rs; target, node_modules,
        // dot-directories are skipped; Rust src/bin stays visible.
        assert_eq!(island.total_files, 3);
        assert_eq!(island.buildings[0].file_count, 3);
        validate_island(&island).expect("island valid");
    }

    #[test]
    fn standalone_dotnet_project_without_solution_builds_a_city_module() {
        let tmp = tempfile::TempDir::new().expect("tempdir");
        let root = tmp.path();
        write_file(
            &root.join("BluetoothBatteryTray.csproj"),
            "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><TargetFramework>net8.0</TargetFramework></PropertyGroup></Project>\n",
        );
        write_file(
            &root.join("Program.cs"),
            "internal static class Program {}\n",
        );
        write_file(&root.join("bin/Debug/generated.cs"), "generated\n");
        write_file(&root.join("obj/project.assets.cs"), "generated\n");

        let island = scan_island(
            root,
            "sat-dotnet".to_owned(),
            "dotnet-project",
            CityIslandRole::Satellite,
            Some(Instant::now() + MAX_REPO_SCAN_DURATION),
        )
        .expect("scan succeeds");

        assert_eq!(island.ecosystem, CityEcosystem::Dotnet);
        assert!(island.buildings.iter().any(|building| {
            building.name == "BluetoothBatteryTray" && building.relative_path == "."
        }));
        assert_eq!(island.total_files, 2);
    }

    #[test]
    fn architect_blueprint_preserves_selected_sectors_roles_and_relations() {
        let tmp = tempfile::TempDir::new().expect("tempdir");
        let root = tmp.path();
        write_file(
            &root.join("Cargo.toml"),
            "[workspace]\nmembers = [\"crates/api\", \"crates/app\"]\n",
        );
        write_file(
            &root.join("crates/api/Cargo.toml"),
            "[package]\nname = \"api\"\nversion = \"0.1.0\"\n",
        );
        write_file(
            &root.join("crates/app/Cargo.toml"),
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\n",
        );
        let summary = r#"Report <hive_city_blueprint>{"schema_version":2,"modules":[{"path":"crates/api","name":"Контракт","kind":"protocol_core","sector_id":"platform","language":"rust"},{"path":"crates/app","name":"Приложение","kind":"android_surface","sector_id":"client","language":"typescript"}],"sectors":[{"id":"platform","label":"Платформа","accent_hue":210},{"id":"client","label":"Клиент","accent_hue":160}],"worker_groups":[{"role_id":"api_review","label":"Проверка API","objective":"Проверять контракты API","module_paths":["crates/api"],"capacity":4},{"role_id":"app_build","label":"Разработка приложения","objective":"Разрабатывать приложение","module_paths":["crates/app"],"capacity":2}],"edges":[{"from":"crates/app","to":"crates/api","kind":"renders"}]}</hive_city_blueprint>"#;
        let blueprint = parse_hive_city_blueprint(summary).expect("blueprint parses");
        let inventory =
            inspect_hive_city_blueprint(root, &blueprint).expect("blueprint matches checkout");

        assert_eq!(blueprint.modules[0].sector_id, "platform");
        assert_eq!(blueprint.sectors[1].label, "Клиент");
        assert_eq!(blueprint.worker_groups[0].role_id, "api_review");
        assert_eq!(
            blueprint.worker_groups[0].module_paths,
            vec!["crates/api".to_owned()]
        );
        assert_eq!(blueprint.edges[0].kind, "renders");
        assert_eq!(inventory.modules.len(), 2);
        assert_eq!(inventory.modules[0].path, "crates/api");

        let mut forged = blueprint;
        forged.modules[0].path = "../../outside".to_owned();
        assert!(inspect_hive_city_blueprint(root, &forged).is_none());
    }

    #[test]
    fn architect_blueprint_tolerates_cosmetic_path_deviations() {
        let tmp = tempfile::TempDir::new().expect("tempdir");
        let root = tmp.path();
        write_file(
            &root.join("crates/api/Cargo.toml"),
            "[package]\nname = \"api\"\nversion = \"0.1.0\"\n",
        );
        write_file(&root.join("crates/api/src/lib.rs"), "pub fn api() {}\n");
        let summary = r#"Report <hive_city_blueprint>{"schema_version":2,"modules":[{"path":"crates/api/","name":"Контракт","kind":"protocol_core","sector_id":"platform","language":"rust"}],"sectors":[{"id":"platform","label":"Платформа","accent_hue":210}],"worker_groups":[{"role_id":"api_review","label":"Проверка API","objective":"Проверять контракты API","module_paths":["crates\\api"],"capacity":4}],"edges":[]}</hive_city_blueprint>"#;
        let blueprint = parse_hive_city_blueprint(summary).expect("blueprint parses");
        let inventory = inspect_hive_city_blueprint(root, &blueprint)
            .expect("cosmetic path deviations are accepted");
        assert_eq!(inventory.modules.len(), 1);
        assert_eq!(inventory.modules[0].path, "crates/api");
        assert!(inventory.modules[0].file_count > 0);

        let normalized = normalized_blueprint_paths(&blueprint).expect("blueprint normalizes");
        assert_eq!(normalized.modules[0].path, "crates/api");
        assert_eq!(
            normalized.worker_groups[0].module_paths,
            vec!["crates/api".to_owned()]
        );

        // Safety constraints stay strict: traversal, absolute, drive and `./`
        // paths are still rejected.
        for bad in ["../outside", "/etc", "C:/tmp", "a/..", "./x", ""] {
            let mut forged = blueprint.clone();
            forged.modules[0].path = bad.to_owned();
            assert!(normalized_blueprint_paths(&forged).is_none(), "{bad}");
        }
    }

    #[test]
    fn fingerprint_reflects_manifest_changes() {
        let tmp = tempfile::TempDir::new().expect("tempdir");
        let root = tmp.path();
        write_file(&root.join("Cargo.toml"), "[package]\nname = \"r\"\n");
        write_file(&root.join("src/lib.rs"), "pub fn r() {}\n");
        let fingerprint_a = repository_fingerprint(root).expect("fingerprint");
        let fingerprint_b = repository_fingerprint(root).expect("fingerprint");
        assert_eq!(fingerprint_a, fingerprint_b);
        write_file(&root.join("package.json"), "{}\n");
        let fingerprint_c = repository_fingerprint(root).expect("fingerprint");
        assert_ne!(fingerprint_a, fingerprint_c);
    }

    #[test]
    fn snapshot_roundtrips_and_rejects_unknown_fields() {
        let snapshot = offline_snapshot(12_345);
        let bytes = serde_json::to_vec(&snapshot).expect("serialize");
        let back: HiveCityMapSnapshot = serde_json::from_slice(&bytes).expect("roundtrip");
        assert_eq!(back, snapshot);
        assert_eq!(back.schema_version, HIVE_CITY_MAP_SCHEMA_VERSION);
        // deny_unknown_fields on the top-level snapshot.
        let mut enemy = bytes.clone();
        enemy.truncate(enemy.len() - 1);
        enemy.extend_from_slice(b",\"injected\":1}");
        let result: Result<HiveCityMapSnapshot, _> = serde_json::from_slice(&enemy);
        assert!(result.is_err());
    }

    #[test]
    fn validation_rejects_self_edges_and_dangling_references() {
        let mut island = embedded_capital_island();
        let first = island.buildings[0].id.clone();
        island.edges.push(CityEdge {
            from_id: first.clone(),
            to_id: first,
            kind: CityEdgeKind::Dependency,
            weight: 10,
        });
        assert!(validate_island(&island).is_err());
        island.edges.clear();
        island.edges.push(CityEdge {
            from_id: "ghost".to_owned(),
            to_id: island.buildings[0].id.clone(),
            kind: CityEdgeKind::Ipc,
            weight: 10,
        });
        assert!(validate_island(&island).is_err());
    }

    #[test]
    fn schema_validates_ranges() {
        let mut island = embedded_capital_island();
        island.accent_hue = 361;
        assert!(validate_island(&island).is_err());
        island.accent_hue = 0;
        let core = island
            .buildings
            .iter_mut()
            .find(|building| building.id == "crates/evohime-core")
            .expect("core building");
        core.height_weight_bp = 149;
        assert!(validate_island(&island).is_err());
    }

    #[test]
    fn schema_json_field_names_are_snake_case() {
        let snapshot = offline_snapshot(1);
        let json = serde_json::to_value(&snapshot).expect("json value");
        assert!(json.get("schema_version").is_some());
        assert!(json.get("generated_at_ms").is_some());
        assert!(json.get("revision_hash").is_some());
        assert!(json.get("capital").is_some());
        assert!(json.get("satellites").is_some());
        let capital = json.get("capital").expect("capital object");
        assert!(capital.get("structure_hash").is_some());
        assert!(capital.get("accent_hue").is_some());
        assert!(capital.get("reason").is_some());
        assert!(capital.get("total_lines").is_some());
    }

    #[cfg(unix)]
    #[test]
    fn symlink_escape_is_skipped() {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::TempDir::new().expect("tempdir");
        let root = tmp.path().join("repo");
        let outside = tmp.path().join("outside");
        write_file(&root.join("Cargo.toml"), "[package]\nname = \"r\"\n");
        write_file(&root.join("src/lib.rs"), "pub fn r() {}\n");
        write_file(&outside.join("secret.rs"), "SECRET\n");
        symlink(&outside, root.join("linked-dir")).expect("symlink");
        symlink(&outside.join("secret.rs"), root.join("linked-file.rs")).expect("symlink");
        let island = scan_island(
            &root,
            "sat-sym".to_owned(),
            "r",
            CityIslandRole::Satellite,
            Some(Instant::now() + MAX_REPO_SCAN_DURATION),
        )
        .expect("scan succeeds");
        assert_eq!(island.total_files, 2);
        // No leaked absolute paths or symlink names.
        assert!(island
            .buildings
            .iter()
            .all(|building| !building.relative_path.contains("linked")));
    }
}
