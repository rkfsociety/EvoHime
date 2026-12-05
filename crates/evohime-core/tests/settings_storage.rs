use evohime_core::EventJournal;
use evohime_hive_contract::settings::{HiveSettings, HIVE_SETTINGS_SCOPE};

#[tokio::test]
async fn hive_settings_are_read_from_the_separate_settings_database() {
    let directory = tempfile::tempdir().expect("temporary settings directory");
    let journal =
        EventJournal::open(directory.path().join("events.db")).expect("Core journal opens");
    let settings = HiveSettings {
        proactive_evolution_enabled: true,
        ..HiveSettings::default()
    };
    journal
        .save_hive_settings(&settings)
        .await
        .expect("Hive settings save");

    {
        let database = journal.settings_database().lock().await;
        assert!(
            evohime_local_storage::schema_driven_agent_configuration_store::load(
                database.connection(),
                HIVE_SETTINGS_SCOPE,
            )
            .expect("settings database read")
            .is_some()
        );
    }

    {
        let database = journal.database().lock().await;
        database
            .connection()
            .execute(
                "DELETE FROM schema_agent_configurations WHERE scope=?1",
                [HIVE_SETTINGS_SCOPE],
            )
            .expect("remove the legacy compatibility mirror");
    }

    let loaded = journal.hive_settings().await.expect("Hive settings reload");
    assert!(loaded.proactive_evolution_enabled);
}
