//! Mobile adapter for the existing Core memory store and Hive world owner.
use evohime_core::EventJournal;
use evohime_hive::honeycomb_engine::HoneycombEngine;
use evohime_core::portable_memory::{PortableMemory,MAX_NOTE_BYTES};
use evohime_local_storage::domains::memory::{MemoryRecord,MemoryScope};
#[cfg(test)]
use evohime_local_storage::domains::memory::{MemoryPrivacy,MemoryRecordInput};
use serde_json::{json, Value};

const SCOPE_ID: &str = "android-local";
const PROVENANCE: &str = "android-user-note";
const MEMORY:PortableMemory<'static>=PortableMemory{scope_id:SCOPE_ID,provenance:PROVENANCE,id_prefix:"android-memory-"};

pub(super) enum Action {
    Snapshot,
    SyncProjects(Vec<(String, String)>),
    ListMemory,
    SaveMemory { id: String, content: String },
    ForgetMemory { id: String },
}

fn valid_note_id(id: &str) -> bool {
    MEMORY.valid_id(id)
}

impl Action {
    pub(super) fn parse(action: &str, id: String, content: String) -> Result<Self, String> {
        match action {
            "snapshot" if id.is_empty() && content.is_empty() => Ok(Self::Snapshot),
            "syncProjects" if id.is_empty() => Ok(Self::SyncProjects(parse_projects(&content)?)),
            "listMemory" if id.is_empty() && content.is_empty() => Ok(Self::ListMemory),
            "saveMemory" if valid_note_id(&id) && !content.trim().is_empty() && content.len() <= MAX_NOTE_BYTES =>
                Ok(Self::SaveMemory { id, content }),
            "forgetMemory" if valid_note_id(&id) && content.is_empty() => Ok(Self::ForgetMemory { id }),
            _ => Err("Неверный запрос модуля".into()),
        }
    }
}

fn valid_project_id(id: &str) -> bool {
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

// CHAT_LOCK serializes native turns. The guard never stores prompts or credentials.
static FOREGROUND_PROJECT: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
pub(super) struct ForegroundWork;
impl ForegroundWork {
    pub(super) fn begin(project_id: &str) -> Self {
        if let Ok(mut slot) = FOREGROUND_PROJECT.lock() {
            *slot = valid_project_id(project_id).then(|| format!("city-logical-{project_id}"));
        }
        Self
    }
}
impl Drop for ForegroundWork {
    fn drop(&mut self) {
        if let Ok(mut slot) = FOREGROUND_PROJECT.lock() { *slot = None; }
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
pub(super) async fn capture_preference(journal:&EventJournal,prompt:&str)->Result<(),String>{
    let Some((note,id,group))=preference_candidate(prompt) else{return Ok(());};
    let existing=notes(journal).await?;
    if existing.iter().any(|record| PREFERENCES.iter().any(|(_,_,other,category)|*category==group && record.id==preference_id(*other))){
        return Ok(());
    }
    save(journal,preference_id(id),note.into()).await
}
pub(super) fn explicit_public_search(prompt:&str)->bool{
    let value=prompt.to_lowercase();
    ["найди в интернете","поищи в интернете","проверь в интернете","найди в сети",
     "поищи информацию в интернете","найди информацию в интернете","поищи в сети",
     "посмотри в интернете","посмотри в сети","проверь в сети","загугли","поищи информацию",
     "поиск в интернете","погугли","найди сайт","найди ссылку","посмотри сайт",
     "проверь сайт","актуальные новости","последние новости","курс валют",
     "погода","https://","http://","search the web","search online","look up online",
     "latest news","weather forecast"].iter().any(|word|value.contains(*word))
}
async fn snapshot(journal: &EventJournal, hive: &HoneycombEngine, registry:&evohime_core::module_registry::ModuleRegistry) -> Value {
    let world = hive.world();
    let foreground = FOREGROUND_PROJECT.lock().ok().and_then(|slot| slot.clone());
    let mut cities = Vec::new();
    let mut agents = Vec::new();
    let mut agent_count = 0usize;
    let mut busy_count = 0usize;
    for city in &world.cities {
        let count = city.sectors.iter().map(|s| s.agents.len()).sum::<usize>();
        if cities.len() < 100 {
            cities.push(json!({"name": city.project_name, "primary": city.is_primary,
                "sectors": city.sectors.len(), "modules": city.modules.len(), "agents": count,
                "queen_working": city.queen_working,
                "foreground_working": foreground.as_deref() == Some(city.id.as_str())}));
        }
        for sector in &city.sectors {
            for agent in &sector.agents {
                agent_count += 1;
                if agent.busy { busy_count += 1; }
                if agents.len() < 200 {
                    agents.push(json!({"name": agent.name, "role": agent.role,
                        "city": city.project_name, "sector": sector.label, "busy": agent.busy}));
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
        "dispatch_enabled": false, "cities": cities, "agents": agents, "memory_ready": memory_ready,"linked_modules":linked})
}

pub(super) async fn handle(journal: &EventJournal, hive: &mut HoneycombEngine, registry:&evohime_core::module_registry::ModuleRegistry, action: Action) -> Result<String, String> {
    let value = match action {
        Action::Snapshot => snapshot(journal, hive, registry).await,
        Action::SyncProjects(projects) => {
            hive.sync_logical_projects(&projects).map_err(|_| "Не удалось связать проекты с Ульем")?;
            snapshot(journal, hive, registry).await
        }
        Action::ListMemory => Value::Array(notes(journal).await?.into_iter()
            .map(|note| json!({"id": note.id, "content": note.content})).collect()),
        Action::SaveMemory { id, content } => { save(journal, id, content).await?; json!({}) }
        Action::ForgetMemory { id } => { forget(journal, &id).await?; json!({}) }
    };
    serde_json::to_string(&value).map_err(|_| "Не удалось подготовить данные модуля".into())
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
            assert_eq!(FOREGROUND_PROJECT.lock().unwrap().as_deref(), Some("city-logical-local"));
        }
        assert!(FOREGROUND_PROJECT.lock().unwrap().is_none());
    }
    #[test]
    fn automatic_capture_is_narrow_and_never_uses_arbitrary_text(){
        assert_eq!(preference_candidate("Я предпочитаю короткие ответы.").map(|(_,id,_)|id),Some(1));
        assert!(preference_candidate("Переведи: я предпочитаю короткие ответы").is_none());
        assert!(preference_candidate("Я предпочитаю короткие ответы?").is_none());
        assert!(preference_candidate("Мой пароль 123").is_none());
        assert!(preference_candidate("Я предпочитаю чай").is_none());
        assert!(explicit_public_search("Найди в интернете документацию"));
        assert!(explicit_public_search("Попробуй ещё раз. Поищи в интернете информацию про локального агента Яндекса"));
        assert!(explicit_public_search("Поищи информацию в интернете про обновление"));
        assert!(explicit_public_search("Посмотри в сети последние новости"));
        assert!(explicit_public_search("Search online for the release"));
        assert!(!explicit_public_search("Что я предпочитаю?"));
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
}
