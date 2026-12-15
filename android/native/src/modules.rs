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
            "listMemory" if id.is_empty() && content.is_empty() => Ok(Self::ListMemory),
            "saveMemory" if valid_note_id(&id) && !content.trim().is_empty() && content.len() <= MAX_NOTE_BYTES =>
                Ok(Self::SaveMemory { id, content }),
            "forgetMemory" if valid_note_id(&id) && content.is_empty() => Ok(Self::ForgetMemory { id }),
            _ => Err("Неверный запрос модуля".into()),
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

async fn snapshot(journal: &EventJournal, hive: &HoneycombEngine, registry:&evohime_core::module_registry::ModuleRegistry) -> Value {
    let world = hive.world();
    let mut cities = Vec::new();
    let mut agents = Vec::new();
    let mut agent_count = 0usize;
    let mut busy_count = 0usize;
    for city in &world.cities {
        let count = city.sectors.iter().map(|s| s.agents.len()).sum::<usize>();
        if cities.len() < 100 {
            cities.push(json!({"name": city.project_name, "primary": city.is_primary,
                "sectors": city.sectors.len(), "modules": city.modules.len(), "agents": count,
                "queen_working": city.queen_working}));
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

pub(super) async fn handle(journal: &EventJournal, hive: &HoneycombEngine, registry:&evohime_core::module_registry::ModuleRegistry, action: Action) -> Result<String, String> {
    let value = match action {
        Action::Snapshot => snapshot(journal, hive, registry).await,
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
