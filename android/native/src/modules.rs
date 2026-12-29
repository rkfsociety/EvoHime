//! Mobile adapter for the existing Core memory store and Hive world owner.
use evohime_core::device_hub::{
    DeviceHubService, DeviceTransport, NewDeviceInput,
};
use evohime_core::EventJournal;
use evohime_hive::honeycomb_engine::HoneycombEngine;
use evohime_core::portable_memory::{PortableMemory,MAX_NOTE_BYTES};
use evohime_local_storage::device_hub_store::{
    is_valid_uuid, normalize_display_name, normalize_endpoint, MAX_DISPLAY_NAME_BYTES,
};
use evohime_local_storage::domains::memory::{MemoryRecord,MemoryScope};
#[cfg(test)]
use evohime_local_storage::domains::memory::{MemoryPrivacy,MemoryRecordInput};
use serde_json::{json, Value};

const MAX_DEVICE_PAYLOAD_BYTES: usize = 8 * 1024;

const SCOPE_ID: &str = "android-local";
const PROVENANCE: &str = "android-user-note";
const MEMORY:PortableMemory<'static>=PortableMemory{scope_id:SCOPE_ID,provenance:PROVENANCE,id_prefix:"android-memory-"};

pub(super) enum Action {
    Snapshot,
    SyncProjects(Vec<(String, String)>, Option<String>),
    ListMemory,
    SaveMemory { id: String, content: String },
    ForgetMemory { id: String },
    ListDevices,
    AddDevice {
        display_name: String,
        transport: DeviceTransport,
        endpoint: String,
        capabilities: Vec<String>,
    },
    RenameDevice {
        device_id: String,
        display_name: String,
    },
    RevokeDevice {
        device_id: String,
    },
    RemoveDevice {
        device_id: String,
    },
    SetDeviceEmergencyStop {
        enabled: bool,
    },
}

fn valid_note_id(id: &str) -> bool {
    MEMORY.valid_id(id)
}

impl Action {
    pub(super) fn parse(action: &str, id: String, content: String) -> Result<Self, String> {
        match action {
            "snapshot" if id.is_empty() && content.is_empty() => Ok(Self::Snapshot),
            "syncProjects" => {
                let projects = parse_projects(&content)?;
                let selected = if id.is_empty() { None } else {
                    if !valid_project_id(&id) || !projects.iter().any(|(project_id, _)| project_id == &id) {
                        return Err("Выбранный проект недоступен".into());
                    }
                    Some(id)
                };
                Ok(Self::SyncProjects(projects, selected))
            },
            "listMemory" if id.is_empty() && content.is_empty() => Ok(Self::ListMemory),
            "saveMemory" if valid_note_id(&id) && !content.trim().is_empty() && content.len() <= MAX_NOTE_BYTES =>
                Ok(Self::SaveMemory { id, content }),
            "forgetMemory" if valid_note_id(&id) && content.is_empty() => Ok(Self::ForgetMemory { id }),
            "listDevices" if id.is_empty() && content.is_empty() => Ok(Self::ListDevices),
            "addDevice" if id.is_empty() => parse_add_device(&content),
            "renameDevice" if is_valid_uuid(&id) && !content.trim().is_empty() && content.len() <= MAX_DISPLAY_NAME_BYTES => {
                let display_name = normalize_display_name(&content)
                    .map_err(|_| "Некорректное название устройства".to_owned())?;
                Ok(Self::RenameDevice {
                    device_id: id,
                    display_name,
                })
            }
            "revokeDevice" if is_valid_uuid(&id) && content.is_empty() => {
                Ok(Self::RevokeDevice { device_id: id })
            }
            "removeDevice" if is_valid_uuid(&id) && content.is_empty() => {
                Ok(Self::RemoveDevice { device_id: id })
            }
            "setDeviceEmergencyStop" if id.is_empty() && matches!(content.as_str(), "on" | "off") => {
                Ok(Self::SetDeviceEmergencyStop {
                    enabled: content == "on",
                })
            }
            _ => Err("Неверный запрос модуля".into()),
        }
    }
}

fn parse_add_device(content: &str) -> Result<Action, String> {
    if content.is_empty() || content.len() > MAX_DEVICE_PAYLOAD_BYTES {
        return Err("Некорректные данные устройства".into());
    }
    let value: Value =
        serde_json::from_str(content).map_err(|_| "Некорректные данные устройства")?;
    let name_raw = value["name"]
        .as_str()
        .ok_or("Укажите название устройства")?;
    let transport_raw = value["transport"]
        .as_str()
        .ok_or("Укажите тип подключения")?;
    let endpoint_raw = value["endpoint"]
        .as_str()
        .ok_or("Укажите адрес устройства")?;
    let display_name =
        normalize_display_name(name_raw).map_err(|_| "Некорректное название устройства")?;
    let transport =
        DeviceTransport::parse(transport_raw).map_err(|_| "Неподдерживаемый тип подключения")?;
    let endpoint =
        normalize_endpoint(endpoint_raw).map_err(|_| "Некорректный адрес устройства")?;
    let capabilities = match value.get("capabilities") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) if items.len() <= 32 => {
            let mut caps = Vec::with_capacity(items.len());
            for item in items {
                let cap = item
                    .as_str()
                    .ok_or("Некорректный список возможностей устройства")?;
                caps.push(cap.to_owned());
            }
            caps
        }
        _ => return Err("Некорректный список возможностей устройства".into()),
    };
    Ok(Action::AddDevice {
        display_name,
        transport,
        endpoint,
        capabilities,
    })
}

pub(super) fn valid_project_id(id: &str) -> bool {
    id == "local" || (id.len() == 36 && uuid::Uuid::parse_str(id).is_ok()
        && id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'))
}

fn parse_projects(content: &str) -> Result<Vec<(String, String)>, String> {
    if content.len() > 128 * 1024 { return Err("Слишком большой список проектов".into()); }
    let value: Value = serde_json::from_str(content).map_err(|_| "Неверный список проектов")?;
    let rows = value.as_array().filter(|v| !v.is_empty() && v.len() <= 256)
        .ok_or("Неверный список проектов")?;
    let mut ids = std::collections::BTreeSet::new();
    let mut projects = Vec::new();
    for row in rows {
        let id = row["id"].as_str().filter(|id| valid_project_id(id)).ok_or("Неверный ID проекта")?;
        let name = row["name"].as_str().filter(|name| !name.trim().is_empty() && name.len() <= 320
            && !name.chars().any(char::is_control)).ok_or("Неверное имя проекта")?;
        if !ids.insert(id) { return Err("Повтор проекта".into()); }
        projects.push((id.to_owned(), name.to_owned()));
    }
    if projects.first().map(|p| p.0.as_str()) != Some("local") {
        return Err("Отсутствует личный проект".into());
    }
    Ok(projects)
}

// Each foreground conversation owns one lease; multiple chats may share a city.
static FOREGROUND_PROJECTS:std::sync::Mutex<Vec<String>>=std::sync::Mutex::new(Vec::new());
pub(super) struct ForegroundWork{city:Option<String>}
impl ForegroundWork {
    pub(super) fn begin(project_id:&str)->Self{
        let city=valid_project_id(project_id).then(||format!("city-logical-{project_id}"));
        if let Some(id)=city.as_ref(){if let Ok(mut slots)=FOREGROUND_PROJECTS.lock(){slots.push(id.clone());}}
        Self{city}
    }
}
impl Drop for ForegroundWork {
    fn drop(&mut self){
        if let Some(city)=self.city.as_ref(){
            if let Ok(mut slots)=FOREGROUND_PROJECTS.lock(){
                if let Some(index)=slots.iter().position(|id|id==city){slots.remove(index);}
            }
        }
    }
}

pub(super) struct Request {
    pub(super) action: Action,
    pub(super) reply: std::sync::mpsc::Sender<Result<String, String>>,
}

async fn notes(journal:&EventJournal)->Result<Vec<MemoryRecord>,String>{MEMORY.list(journal).await}
async fn save(journal:&EventJournal,id:String,content:String)->Result<(),String>{MEMORY.save(journal,id,content).await}
async fn forget(journal:&EventJournal,id:&str)->Result<(),String>{MEMORY.forget(journal,id).await}
pub(super) async fn memory_context(journal:&EventJournal,query:&str)->Result<Option<String>,String>{
    MEMORY.context(journal,&super::linked_registry()?,query).await
}

// Conservative local capture of explicitly asserted enduring presentation preferences.
// No extra provider request, arbitrary personal text, credentials, or model-generated facts.
// Stable IDs respect the existing forget tombstones and avoid repeated inserts.
const PREFERENCES:&[(&str,&str,u128,u8)]=&[
    ("я предпочитаю короткие ответы","Пользователь предпочитает короткие ответы.",1,1),
    ("я предпочитаю краткие ответы","Пользователь предпочитает короткие ответы.",1,1),
    ("всегда отвечай кратко","Пользователь предпочитает короткие ответы.",1,1),
    ("я предпочитаю подробные ответы","Пользователь предпочитает подробные ответы.",2,1),
    ("всегда отвечай подробно","Пользователь предпочитает подробные ответы.",2,1),
    ("всегда отвечай по-русски","Пользователь предпочитает ответы на русском языке.",3,2),
    ("я предпочитаю русский язык","Пользователь предпочитает ответы на русском языке.",3,2),
    ("всегда отвечай на русском","Пользователь предпочитает ответы на русском языке.",3,2),
    ("всегда отвечай по-английски","Пользователь предпочитает ответы на английском языке.",4,2),
    ("i prefer concise answers","The user prefers concise answers.",5,1),
    ("i prefer detailed answers","The user prefers detailed answers.",6,1),
    ("я предпочитаю метрическую систему","Пользователь предпочитает метрические единицы.",7,3),
    ("всегда используй метрическую систему","Пользователь предпочитает метрические единицы.",7,3),
    ("я предпочитаю градусы цельсия","Пользователь предпочитает температуру в градусах Цельсия.",8,4),
];
fn preference_candidate(prompt:&str)->Option<(&'static str,u128,u8)>{
    let normalized=prompt.trim().trim_end_matches('.').trim().to_lowercase();
    PREFERENCES.iter().find(|(phrase,_,_,_)|*phrase==normalized.as_str())
        .map(|(_,note,id,group)|(*note,*id,*group))
}
fn preference_id(value:u128)->String{
    format!("android-memory-{}",uuid::Uuid::from_u128(0xe7010000000000000000000000000000u128|value))
}
static PREFERENCE_CAPTURE:tokio::sync::Mutex<()>=tokio::sync::Mutex::const_new(());
pub(super) async fn capture_preference(journal:&EventJournal,prompt:&str)->Result<(),String>{
    let Some((note,id,group))=preference_candidate(prompt) else{return Ok(());};
    let _capture=PREFERENCE_CAPTURE.lock().await;
    let existing=notes(journal).await?;
    if existing.iter().any(|record| PREFERENCES.iter().any(|(_,_,other,category)|*category==group && record.id==preference_id(*other))){
        return Ok(());
    }
    save(journal,preference_id(id),note.into()).await
}
// A bounded, read-only view of the selected logical city. The mobile app does
// not scan a remote repository or invent buildings; all coordinates and links
// below come from the same Honeycomb world that owns the actual agents.
fn visual_map(hive: &HoneycombEngine, project_id: &str) -> Value {
    const SECTORS: usize = 32;
    const MODULES: usize = 96;
    const AGENTS_PER_SECTOR: usize = 16;
    const EDGES: usize = 128;
    const DISPATCHES: usize = 64;
    let world = hive.world();
    let city_id = format!("city-logical-{project_id}");
    let Some(city) = world.cities.iter().find(|city| city.id == city_id) else { return Value::Null; };
    let sectors: Vec<_> = city.sectors.iter().take(SECTORS).map(|sector| {
        let agents: Vec<_> = sector.agents.iter().take(AGENTS_PER_SECTOR).map(|agent| json!({
            "id": agent.id, "name": agent.name, "role": agent.role, "busy": agent.busy
        })).collect();
        json!({"id": sector.id, "name": sector.label, "role": sector.role, "q": sector.coord.q,
            "r": sector.coord.r, "agent_count": sector.agents.len(), "agents": agents})
    }).collect();
    let modules: Vec<_> = city.modules.iter().take(MODULES).map(|module| json!({
        "id": module.id, "name": module.name, "district": module.sector_label, "hue": module.sector_hue,
        "q": module.coord.q, "r": module.coord.r, "files": module.file_count
    })).collect();
    let edges: Vec<_> = city.edges.iter().take(EDGES).map(|edge| json!({
        "from": edge.from_id, "to": edge.to_id, "active": edge.active
    })).collect();
    let dispatches: Vec<_> = world.active_dispatches.iter().filter(|pulse| !world.paused && pulse.city_id == city.id)
        .take(DISPATCHES).map(|pulse| json!({
            "id": pulse.id, "agent": pulse.agent_id, "from": pulse.from_node_id, "to": pulse.to_node_id,
            "kind": pulse.pulse_kind, "access": pulse.access_kind
        })).collect();
    let dispatch_count = world.active_dispatches.iter().filter(|pulse| !world.paused && pulse.city_id == city.id).count();
    let truncated = city.sectors.len() > SECTORS || city.modules.len() > MODULES || city.edges.len() > EDGES
        || dispatch_count > DISPATCHES || city.sectors.iter().any(|sector| sector.agents.len() > AGENTS_PER_SECTOR);
    json!({"schema_version": 1, "project_id": project_id, "city_id": city.id, "name": city.project_name,
        "has_queen": city.has_queen_citadel, "queen_working": city.queen_working, "paused": world.paused,
        "sector_count": city.sectors.len(), "module_count": city.modules.len(),
        "agent_count": city.sectors.iter().map(|sector| sector.agents.len()).sum::<usize>(),
        "dispatch_count": dispatch_count, "truncated": truncated,
        "sectors": sectors, "modules": modules, "edges": edges, "dispatches": dispatches})
}

async fn snapshot(journal: &EventJournal, hive: &HoneycombEngine, registry:&evohime_core::module_registry::ModuleRegistry, selected: Option<&str>) -> Value {
    let world = hive.world();
    let foreground = FOREGROUND_PROJECTS.lock().map(|slots|slots.clone()).unwrap_or_default();
    let mut cities = Vec::new();
    let mut agents = Vec::new();
    let mut agent_count = 0usize;
    let mut busy_count = 0usize;
    for city in &world.cities {
        let count = city.sectors.iter().map(|s| s.agents.len()).sum::<usize>();
        if cities.len() < 100 {
            cities.push(json!({"city_id": city.id, "name": city.project_name, "primary": city.is_primary,
                "sectors": city.sectors.len(), "modules": city.modules.len(), "agents": count,
                "queen_working": city.queen_working,
                "foreground_working": foreground.iter().any(|id|id==&city.id)}));
        }
        for sector in &city.sectors {
            for agent in &sector.agents {
                agent_count += 1;
                if agent.busy { busy_count += 1; }
                if agents.len() < 200 {
                    agents.push(json!({"name": agent.name, "role": agent.role,
                        "city_id": city.id, "city": city.project_name, "sector": sector.label, "busy": agent.busy}));
                }
            }
        }
    }
    let _=registry.refresh_health().await;
    let linked:Vec<_>=registry.list_modules().into_iter().map(|module|json!({
        "id":module.service_id,"version":module.version,"capabilities":module.capability_count,
        "registered":matches!(module.availability,evohime_core::module_registry::ModuleAvailability::Ready)
    })).collect();
    let memory_ready = journal.count_memory_by_state(MemoryScope::Workspace, SCOPE_ID).await.is_ok();
    json!({"city_count": world.cities.len(), "agent_count": agent_count, "busy_count": busy_count,
        "revision": world.revision, "paused": world.paused, "queen_working": world.queen_working,
        "dispatch_enabled": !world.paused && world.queen_working, "team_available": true, "cities": cities, "agents": agents, "memory_ready": memory_ready,"linked_modules":linked,
        "visual_map": selected.map_or(Value::Null, |project_id| visual_map(hive, project_id))})
}

pub(super) async fn handle(journal: &EventJournal, hive: &mut HoneycombEngine, registry:&evohime_core::module_registry::ModuleRegistry, action: Action) -> Result<String, String> {
    let value = match action {
        Action::Snapshot => snapshot(journal, hive, registry, None).await,
        Action::SyncProjects(projects, selected) => {
            hive.sync_logical_projects(&projects).map_err(|_| "Не удалось связать проекты с Ульем")?;
            snapshot(journal, hive, registry, selected.as_deref()).await
        }
        Action::ListMemory => Value::Array(notes(journal).await?.into_iter()
            .map(|note| json!({"id": note.id, "content": note.content})).collect()),
        Action::SaveMemory { id, content } => { save(journal, id, content).await?; json!({}) }
        Action::ForgetMemory { id } => { forget(journal, &id).await?; json!({}) }
        Action::ListDevices => device_hub_snapshot_json(journal).await?,
        Action::AddDevice {
            display_name,
            transport,
            endpoint,
            capabilities,
        } => {
            let now = evohime_core::task_memory::now_millis() as i64;
            let service = DeviceHubService::with_default_permissions(journal.clone());
            service
                .add_device(
                    &NewDeviceInput {
                        device_id: None,
                        display_name,
                        transport,
                        endpoint,
                        capabilities,
                    },
                    "android-user",
                    now,
                )
                .await
                .map_err(|_| "Не удалось добавить устройство")?;
            device_hub_snapshot_json(journal).await?
        }
        Action::RenameDevice {
            device_id,
            display_name,
        } => {
            let now = evohime_core::task_memory::now_millis() as i64;
            let service = DeviceHubService::with_default_permissions(journal.clone());
            service
                .rename_device(&device_id, &display_name, "android-user", now)
                .await
                .map_err(|_| "Не удалось переименовать устройство")?;
            device_hub_snapshot_json(journal).await?
        }
        Action::RevokeDevice { device_id } => {
            let now = evohime_core::task_memory::now_millis() as i64;
            let service = DeviceHubService::with_default_permissions(journal.clone());
            service
                .revoke_device(&device_id, "user_revoked_from_android", "android-user", now)
                .await
                .map_err(|_| "Не удалось отозвать доступ к устройству")?;
            device_hub_snapshot_json(journal).await?
        }
        Action::RemoveDevice { device_id } => {
            let now = evohime_core::task_memory::now_millis() as i64;
            let service = DeviceHubService::with_default_permissions(journal.clone());
            service
                .remove_device(&device_id, "user_removed_from_android", "android-user", now)
                .await
                .map_err(|_| "Не удалось удалить устройство")?;
            device_hub_snapshot_json(journal).await?
        }
        Action::SetDeviceEmergencyStop { enabled } => {
            let now = evohime_core::task_memory::now_millis() as i64;
            let service = DeviceHubService::with_default_permissions(journal.clone());
            service
                .set_emergency_stop(
                    enabled,
                    if enabled {
                        "user_emergency_stop"
                    } else {
                        "user_emergency_stop_cleared"
                    },
                    "android-user",
                    now,
                )
                .await
                .map_err(|_| "Не удалось обновить состояние аварийной остановки")?;
            device_hub_snapshot_json(journal).await?
        }
    };
    serde_json::to_string(&value).map_err(|_| "Не удалось подготовить данные модуля".into())
}

async fn device_hub_snapshot_json(journal: &EventJournal) -> Result<Value, String> {
    let now = evohime_core::task_memory::now_millis() as i64;
    let service = DeviceHubService::with_default_permissions(journal.clone());
    let snapshot = service
        .snapshot(now)
        .await
        .map_err(|_| "Реестр устройств недоступен")?;
    serde_json::to_value(snapshot).map_err(|_| "Не удалось подготовить список устройств".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    const ID: &str = "android-memory-12345678-1234-1234-1234-123456789abc";
    #[test]
    fn project_catalog_and_foreground_scope_are_bounded() {
        let input = r#"[{"id":"local","name":"Личные"},{"id":"12345678-1234-1234-1234-123456789abc","name":"Работа"}]"#;
        assert_eq!(parse_projects(input).unwrap().len(), 2);
        assert!(parse_projects(r#"[{"id":"local","name":"A"},{"id":"local","name":"B"}]"#).is_err());
        assert!(parse_projects(r#"[{"id":"../private","name":"A"}]"#).is_err());
        assert!(parse_projects("[]").is_err());
        {
            let _guard = ForegroundWork::begin("local");
            let other=ForegroundWork::begin("12345678-1234-1234-1234-123456789abc");
            let second=ForegroundWork::begin("local");
            drop(second);
            assert!(FOREGROUND_PROJECTS.lock().unwrap().iter().any(|id|id=="city-logical-local"));
            assert!(FOREGROUND_PROJECTS.lock().unwrap().iter().any(|id|id=="city-logical-12345678-1234-1234-1234-123456789abc"));
            drop(other);
            assert!(FOREGROUND_PROJECTS.lock().unwrap().iter().any(|id|id=="city-logical-local"));
        }
        assert!(FOREGROUND_PROJECTS.lock().unwrap().is_empty());
    }
    #[test]
    fn mobile_map_is_bound_to_the_selected_project_and_real_dispatches() {
        use evohime_hive::{honeycomb_db::HiveDatabase, honeycomb_engine::RelayStage};
        let root = tempfile::tempdir().unwrap();
        let db = HiveDatabase::open(&root.path().join("hive.db")).unwrap();
        let mut hive = HoneycombEngine::open_logical_world(db).unwrap();
        let project_id = "12345678-1234-1234-1234-123456789abc";
        hive.sync_logical_projects(&[("local".into(), "Personal".into()), (project_id.into(), "Work".into())]).unwrap();
        hive.set_active_mode(true, false, true).unwrap();
        hive.dispatch_relay_step_in_city(&format!("city-logical-{project_id}"), RelayStage::Analysis, "Review", None, 1000).unwrap();
        let selected = visual_map(&hive, project_id);
        assert_eq!(selected["project_id"], project_id);
        assert_eq!(selected["module_count"], 0);
        assert!(!selected["sectors"].as_array().unwrap().is_empty());
        assert!(!selected["dispatches"].as_array().unwrap().is_empty());
        assert_eq!(visual_map(&hive, "local")["dispatch_count"], 0);
        assert!(visual_map(&hive, "missing").is_null());
        let catalog = format!(r#"[{{"id":"local","name":"Personal"}},{{"id":"{project_id}","name":"Work"}}]"#);
        assert!(matches!(Action::parse("syncProjects", project_id.into(), catalog.clone()), Ok(Action::SyncProjects(_, Some(value))) if value == project_id));
        assert!(matches!(Action::parse("syncProjects", "".into(), catalog.clone()), Ok(Action::SyncProjects(_, None))));
        assert!(Action::parse("syncProjects", "missing".into(), catalog).is_err());
    }
    #[test]
    fn automatic_capture_is_narrow_and_never_uses_arbitrary_text(){
        assert_eq!(preference_candidate("Я предпочитаю короткие ответы.").map(|(_,id,_)|id),Some(1));
        assert!(preference_candidate("Переведи: я предпочитаю короткие ответы").is_none());
        assert!(preference_candidate("Я предпочитаю короткие ответы?").is_none());
        assert!(preference_candidate("Мой пароль 123").is_none());
        assert!(preference_candidate("Я предпочитаю чай").is_none());
        assert!(valid_note_id(&preference_id(1)));
    }
    #[test]
    fn rejects_unknown_actions_and_unscoped_note_ids() {
        assert!(Action::parse("saveMemory", "other".into(), "test".into()).is_err());
        assert!(Action::parse("saveMemory", ID.into(), " ".into()).is_err());
        assert!(Action::parse("saveMemory", ID.into(), "x".repeat(2001)).is_err());
        assert!(Action::parse("unknown", "".into(), "".into()).is_err());
    }
    #[test]
    fn memory_uses_shared_journal_and_forgets_only_mobile_notes() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("evohime.db");
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        runtime.block_on(async {
            let journal = EventJournal::open(&path).unwrap();
            capture_preference(&journal,"Я предпочитаю короткие ответы.").await.unwrap();
            capture_preference(&journal,"Всегда отвечай кратко").await.unwrap();
            assert_eq!(notes(&journal).await.unwrap().len(),1);
            forget(&journal,&preference_id(1)).await.unwrap();
            assert!(capture_preference(&journal,"Я предпочитаю короткие ответы.").await.is_err());
            assert!(notes(&journal).await.unwrap().is_empty());
            save(&journal, ID.into(), "Remember a test preference".into()).await.unwrap();
            save(&journal, ID.into(), "Remember a test preference".into()).await.unwrap();
            assert_eq!(notes(&journal).await.unwrap().len(), 1);
            let foreign_id = "android-memory-22345678-1234-1234-1234-123456789abc";
            let foreign = MemoryRecord::new(MemoryRecordInput {
                id: foreign_id.into(), scope: MemoryScope::Workspace, scope_id: "foreign".into(),
                title: "Other".into(), content: "Unrelated".into(), provenance: PROVENANCE.into(),
                privacy: MemoryPrivacy::Private, created_at: "1".into(), expires_at: None,
            }).unwrap();
            journal.save_memory(&foreign).await.unwrap();
            assert!(forget(&journal, foreign_id).await.is_err());
            let reopened = EventJournal::open(&path).unwrap();
            let context = memory_context(&reopened,"test preference").await.unwrap().unwrap();
            assert!(context.contains("Remember a test preference"));
            assert!(!context.contains("Unrelated"));
            forget(&reopened, ID).await.unwrap();
            assert!(notes(&reopened).await.unwrap().is_empty());
            assert!(memory_context(&reopened,"test preference").await.unwrap().is_none());
            assert!(!reopened.get_memory(foreign_id).await.unwrap().unwrap().forgotten);
        });
    }
    #[test]
    fn device_hub_actions_validate_persist_and_revoke_through_core_journal() {
        assert!(Action::parse("addDevice", "".into(), r#"{"name":"","transport":"lan","endpoint":"10.0.0.1"}"#.into()).is_err());
        assert!(Action::parse("addDevice", "".into(), r#"{"name":"Box","transport":"unknown","endpoint":"10.0.0.1"}"#.into()).is_err());
        assert!(Action::parse("renameDevice", "bad-uuid".into(), "Box".into()).is_err());
        assert!(Action::parse("revokeDevice", "bad-uuid".into(), "".into()).is_err());
        assert!(Action::parse("removeDevice", "bad-uuid".into(), "".into()).is_err());
        assert!(Action::parse("setDeviceEmergencyStop", "".into(), "maybe".into()).is_err());

        let root = tempfile::tempdir().unwrap();
        let db_path = root.path().join("evohime.db");
        let hive_path = root.path().join("hive.db");
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        runtime.block_on(async {
            let registry = evohime_core::module_registry::ModuleRegistry::linked_portable().unwrap();
            let mut hive = HoneycombEngine::open_logical_world(
                evohime_hive::honeycomb_db::HiveDatabase::open(&hive_path).unwrap(),
            ).unwrap();
            let journal = EventJournal::open(&db_path).unwrap();

            let add = Action::parse(
                "addDevice",
                "".into(),
                r#"{"name":"Home NAS","transport":"lan","endpoint":"192.168.1.25:7443"}"#.into(),
            ).unwrap();
            let added_raw = handle(&journal, &mut hive, &registry, add).await.unwrap();
            let added: Value = serde_json::from_str(&added_raw).unwrap();
            let devices = added["devices"].as_array().unwrap();
            assert_eq!(devices.len(), 1);
            let device_id = devices[0]["device_id"].as_str().unwrap().to_owned();
            assert_eq!(devices[0]["trust_state"], "unpaired");
            assert_eq!(devices[0]["connection_state"], "disconnected");
            assert_eq!(devices[0]["commands_allowed"], false);

            let rename = Action::parse("renameDevice", device_id.clone(), "Studio NAS".into()).unwrap();
            let renamed_raw = handle(&journal, &mut hive, &registry, rename).await.unwrap();
            let renamed: Value = serde_json::from_str(&renamed_raw).unwrap();
            assert_eq!(renamed["devices"][0]["display_name"], "Studio NAS");
            assert_eq!(renamed["devices"][0]["trust_state"], "unpaired");

            let revoke = Action::parse("revokeDevice", device_id.clone(), "".into()).unwrap();
            let revoked_raw = handle(&journal, &mut hive, &registry, revoke).await.unwrap();
            let revoked: Value = serde_json::from_str(&revoked_raw).unwrap();
            assert_eq!(revoked["devices"][0]["trust_state"], "revoked");

            let stop = Action::parse("setDeviceEmergencyStop", "".into(), "on".into()).unwrap();
            let stopped_raw = handle(&journal, &mut hive, &registry, stop).await.unwrap();
            let stopped: Value = serde_json::from_str(&stopped_raw).unwrap();
            assert_eq!(stopped["emergency_stop"], true);

            // Reopen journal to confirm persistence across restart.
            drop(journal);
            let reopened = EventJournal::open(db_path).unwrap();
            let listed_raw = handle(&reopened, &mut hive, &registry, Action::ListDevices).await.unwrap();
            let listed: Value = serde_json::from_str(&listed_raw).unwrap();
            assert_eq!(listed["emergency_stop"], true);
            assert_eq!(listed["devices"][0]["display_name"], "Studio NAS");
            assert_eq!(listed["devices"][0]["trust_state"], "revoked");

            let remove = Action::parse("removeDevice", device_id, "".into()).unwrap();
            let removed_raw = handle(&reopened, &mut hive, &registry, remove).await.unwrap();
            let removed: Value = serde_json::from_str(&removed_raw).unwrap();
            assert!(removed["devices"].as_array().unwrap().is_empty());
        });
    }
}
