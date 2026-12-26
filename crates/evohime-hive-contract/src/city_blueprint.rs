//! Shared structural contract for an architect's Survey artifact. A valid shape
//! is not a Queen approval, a Git receipt, or evidence of actual file paths.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

/// Maximum number of buildings inside one island.
pub const MAX_BUILDINGS_PER_ISLAND: usize = 128;

/// Maximum number of edges inside one island.
pub const MAX_EDGES_PER_ISLAND: usize = 256;

/// Maximum number of model-authored project sectors in one city.
pub const MAX_AI_CITY_SECTORS: usize = 64;

/// Maximum number of model-authored worker groups in one city.
pub const MAX_AI_WORKER_GROUPS: usize = 64;

/// Maximum requested group capacity before it is clamped to the Hive budget.
pub const MAX_AI_WORKER_GROUP_CAPACITY: u16 = 256;

/// Maximum length of a user-facing schema label.
pub const MAX_SCHEMA_STRING_CHARS: usize = 128;
/// Maximum length of a proposed worker's objective.
pub const MAX_OBJECTIVE_CHARS: usize = 1024;

/// Required structural output for a Survey architect, not an ordinary architect.
pub const SURVEY_BLUEPRINT_REQUIREMENTS: &str = "Верни ровно один блок <hive_city_blueprint>...</hive_city_blueprint> с полным JSON schema_version: 2, без Markdown внутри блока. Краткое пояснение вне блока допустимо, но не повторяй и не описывай сами теги. JSON поля: modules: [{path,name,kind,sector_id,language}], sectors: [{id,label,accent_hue}], worker_groups: [{role_id,label,objective,module_paths,capacity}], edges: [{from,to,kind}]. Необходимы 1–128 модулей, 1–64 использованных секторов и 1–64 предложенных рабочих групп (это специализации, не утверждение о числе существующих сотрудников). Каждый сектор имеет уникальный slug 1–48 символов (латиница в нижнем регистре, цифры, _ и -), accent_hue 0–359, все секторы используются. Каждая группа имеет уникальный role_id 2–48 символов по тем же правилам, уникальную подпись, непустой список существующих путей modules, objective 1–1024 символов без управляющих символов и capacity 1–256. Остальные подписи и типы 1–128 символов без управляющих символов. Пути модулей уникальные существующие каталоги проекта, POSIX /, корень '.', без абсолютных путей или '..'. edges до 256, допустим пустой список при отсутствии подтверждённых связей; не выдумывай связи. Используй уже проверенные отчёты и только уточняй недостающие данные. Если достоверная карта невозможна, честно сообщи причину. Не повторяй исследование ради исправления формы.";

/// Architect-authored proposed plan for one project's city and workers.
/// Approval and checkout provenance are established separately by the Hive.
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

/// Parses and shape-checks the tagged Survey map, without certifying the checkout or approval.
pub fn checked_city_blueprint(summary: &str) -> Result<HiveCityBlueprint, String> {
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

/// Validates the blueprint schema, bounds, and internal references without accessing a checkout.
pub fn validate_hive_city_blueprint_shape(blueprint: &HiveCityBlueprint) -> Result<(), String> {
    if blueprint.schema_version != 2
        || blueprint.modules.is_empty()
        || blueprint.modules.len() > MAX_BUILDINGS_PER_ISLAND
        || blueprint.sectors.is_empty()
        || blueprint.sectors.len() > MAX_AI_CITY_SECTORS
        || blueprint.worker_groups.len() > MAX_AI_WORKER_GROUPS
        || blueprint.edges.len() > MAX_EDGES_PER_ISLAND
    {
        return Err("invalid blueprint version or collection size".to_owned());
    }
    if blueprint.worker_groups.is_empty() {
        return Err(
            "worker_groups must contain at least one proposed group with module_paths".to_owned(),
        );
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
        if group.module_paths.is_empty()
            || group.module_paths.iter().any(|path| {
                normalized_blueprint_path(path)
                    .is_none_or(|normalized| !module_paths.contains(&normalized))
            })
        {
            return Err(format!(
                "worker_groups[{index}].module_paths must reference existing modules"
            ));
        }
        if !valid_role_id(&group.role_id)
            || !valid_blueprint_label(&group.label)
            || group.capacity == 0
            || group.capacity > MAX_AI_WORKER_GROUP_CAPACITY
            || !role_ids.insert(group.role_id.as_str())
            || !worker_group_labels.insert(group.label.trim())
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
pub fn normalized_blueprint_path(raw: &str) -> Option<String> {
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
/// path normalized using the shared blueprint path rules. Rechecking the actual checkout remains
/// the caller's responsibility. Returns `None` when any path is invalid.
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

fn unique_blueprint_json(summary: &str) -> Result<&str, String> {
    const OPEN: &str = "<hive_city_blueprint>";
    const CLOSE: &str = "</hive_city_blueprint>";
    let start = summary.find(OPEN).ok_or("missing blueprint opening tag")? + OPEN.len();
    let end = summary[start..]
        .find(CLOSE)
        .ok_or("missing blueprint closing tag")?
        + start;
    // Reject malformed additional map markers as well as duplicate exact blocks.
    if summary.matches("<hive_city_blueprint").count() != 1
        || summary.matches("</hive_city_blueprint").count() != 1
    {
        return Err("multiple or ambiguous blueprint tags".to_owned());
    }
    Ok(&summary[start..end])
}

/// Checks a Queen summary for exactly one complete blueprint block, with
/// optional prose outside it. Existing stored summaries may use fenced JSON.
pub fn checked_unique_city_blueprint(summary: &str) -> Result<HiveCityBlueprint, String> {
    unique_blueprint_json(summary)?;
    checked_city_blueprint(summary)
}

/// Validates exactly one complete, unambiguous bounded architect artifact.
/// The original Survey parser remains compatible with existing stored summaries.
pub fn checked_survey_architect_artifact(
    summary: &str,
    max_bytes: usize,
) -> Result<HiveCityBlueprint, String> {
    if summary.len() > max_bytes {
        return Err("blueprint exceeds the bounded child report; shorten labels or report only verified modules".to_owned());
    }
    let encoded = match unique_blueprint_json(summary) {
        Ok(encoded) => encoded,
        Err(error) => {
            // Raw JSON can explain why a repair is required, but never passes
            // the tagged contract. Surrounding prose is not part of the map.
            if let Ok(blueprint) = serde_json::from_str::<HiveCityBlueprint>(summary.trim()) {
                if let Err(reason) = validate_hive_city_blueprint_shape(&blueprint) {
                    return Err(format!("{error}; {reason}"));
                }
            }
            return Err(error);
        }
    };
    let blueprint = serde_json::from_str::<HiveCityBlueprint>(encoded).map_err(|error| {
        format!(
            "invalid blueprint JSON or schema at line {}, column {}",
            error.line(),
            error.column()
        )
    })?;
    validate_hive_city_blueprint_shape(&blueprint)?;
    Ok(blueprint)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid() -> serde_json::Value {
        serde_json::json!({
            "schema_version": 2,
            "modules": [{"path":"src","name":"Source","kind":"code","sector_id":"src","language":"Rust"}],
            "sectors": [{"id":"src","label":"Sources","accent_hue":180}],
            "worker_groups": [{"role_id":"source_review","label":"Source review","objective":"Inspect current code","module_paths":["src"],"capacity":1}],
            "edges": []
        })
    }

    fn tagged(value: &serde_json::Value) -> String {
        format!("<hive_city_blueprint>{value}</hive_city_blueprint>")
    }

    #[test]
    fn live_style_partial_architect_map_accepts_one_tagged_block_and_suffix() {
        let mut blueprint = valid();
        blueprint["modules"] = serde_json::Value::Array((0..9).map(|index| serde_json::json!({
            "path": format!("component-{index}"), "name": format!("Component {index}"),
            "kind": "code", "sector_id": format!("sector-{}", index % 5), "language": "Rust"
        })).collect());
        blueprint["sectors"] = serde_json::Value::Array((0..5).map(|index| serde_json::json!({
            "id": format!("sector-{index}"), "label": format!("Sector {index}"), "accent_hue": index * 36
        })).collect());
        blueprint["worker_groups"][0]["module_paths"] = serde_json::Value::Array(
            (0..9)
                .map(|index| serde_json::json!(format!("component-{index}")))
                .collect(),
        );
        let block = tagged(&blueprint);
        let suffix = "x".repeat(174);
        let raw = format!("{block}{suffix}");
        let map = checked_survey_architect_artifact(&raw, 24 * 1024).unwrap();
        assert_eq!(
            (
                map.modules.len(),
                map.sectors.len(),
                map.worker_groups.len(),
                map.edges.len()
            ),
            (9, 5, 1, 0)
        );
        assert_eq!(
            map,
            checked_survey_architect_artifact(&block, 24 * 1024).unwrap()
        );
    }

    #[test]
    fn survey_architect_requires_group_and_exact_tags_without_inventing_edges() {
        let valid = valid();
        let good = tagged(&valid);
        assert!(checked_survey_architect_artifact(&good, good.len()).is_ok());
        assert!(checked_survey_architect_artifact(&good, good.len() - 1).is_err());
        assert!(checked_survey_architect_artifact(&format!("{good}{good}"), 24 * 1024).is_err());
        assert!(checked_unique_city_blueprint(&format!("report\n{good}\nmetrics")).is_ok());
        assert!(checked_unique_city_blueprint(&format!("{good}{good}")).is_err());
        let with_prose = format!("report\n{good}\nLimited coverage; further work needed.");
        assert_eq!(
            checked_survey_architect_artifact(&with_prose, 24 * 1024).unwrap(),
            checked_survey_architect_artifact(&good, 24 * 1024).unwrap()
        );
        assert!(checked_survey_architect_artifact(&with_prose, with_prose.len() - 1).is_err());
        assert!(checked_survey_architect_artifact(
            &format!("{good}<hive_city_blueprint incomplete>"),
            24 * 1024
        )
        .is_err());
        assert!(checked_survey_architect_artifact(
            &good.replace("</hive_city_blueprint>", ""),
            24 * 1024
        )
        .is_err());
        assert!(checked_survey_architect_artifact(&valid.to_string(), 24 * 1024).is_err());
        let mut missing = valid.clone();
        missing["worker_groups"] = serde_json::json!([]);
        let raw_error =
            checked_survey_architect_artifact(&missing.to_string(), 24 * 1024).unwrap_err();
        assert!(
            raw_error.contains("missing blueprint opening tag")
                && raw_error.contains("worker_groups")
        );
        assert!(
            checked_survey_architect_artifact(&tagged(&missing), 24 * 1024)
                .unwrap_err()
                .contains("worker_groups")
        );
        missing = valid.clone();
        missing["worker_groups"][0]["module_paths"] = serde_json::json!([]);
        assert!(checked_survey_architect_artifact(&tagged(&missing), 24 * 1024).is_err());
    }
}
