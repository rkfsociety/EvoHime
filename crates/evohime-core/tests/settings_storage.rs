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

#[tokio::test]
async fn stale_regular_settings_writes_cannot_change_project_pause() {
    let directory = tempfile::tempdir().expect("temporary settings directory");
    let journal = EventJournal::open(directory.path().join("events.db")).unwrap();
    let mut settings = HiveSettings::default();
    let project = settings
        .register_project(
            &directory.path().to_string_lossy(),
            Some("project"),
            Default::default(),
        )
        .unwrap()
        .clone();
    journal.save_hive_settings(&settings).await.unwrap();
    let stale_enabled = journal.hive_settings().await.unwrap();

    journal
        .set_hive_project_paused(&project.project_id, true)
        .await
        .unwrap();
    journal.save_hive_settings(&stale_enabled).await.unwrap();
    journal
        .save_hive_settings_payload(&String::from_utf8(stale_enabled.to_json().unwrap()).unwrap())
        .await
        .unwrap();
    let stale_paused = journal.hive_settings().await.unwrap();
    assert!(stale_paused.is_project_paused(&project.project_id));
    // A daemon/full snapshot that predates registration cannot silently erase
    // the paused project or replace its identity.
    assert!(journal
        .save_hive_settings(&HiveSettings::default())
        .await
        .is_err());
    assert!(journal
        .save_hive_settings_payload(
            &String::from_utf8(HiveSettings::default().to_json().unwrap()).unwrap()
        )
        .await
        .is_err());

    assert_eq!(stale_paused.projects(), std::slice::from_ref(&project));

    journal
        .set_hive_project_paused(&project.project_id, false)
        .await
        .unwrap();
    journal.save_hive_settings(&stale_paused).await.unwrap();
    let restored = journal.hive_settings().await.unwrap();
    assert!(!restored.is_project_paused(&project.project_id));
    assert_eq!(restored.projects(), &[project]);
}
