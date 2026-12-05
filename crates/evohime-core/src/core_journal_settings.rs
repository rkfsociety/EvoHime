use super::*;

impl EventJournal {
    pub(crate) async fn schema_configuration(
        &self,
        scope: &str,
    ) -> Result<
        Option<
            evohime_local_storage::schema_driven_agent_configuration_store::ConfigurationStorageRow,
        >,
        String,
    > {
        let database = self.settings_database.lock().await;
        evohime_local_storage::schema_driven_agent_configuration_store::load(
            database.connection(),
            scope,
        )
        .map_err(|error| error.to_string())
    }

    pub(crate) async fn save_schema_configuration(
        &self,
        scope: &str,
        schema: &[u8],
        snapshot: &[u8],
        revision: u64,
        updated_at_ms: i64,
        expected_revision: u64,
    ) -> Result<bool, String> {
        let saved = {
            let database = self.settings_database.lock().await;
            evohime_local_storage::schema_driven_agent_configuration_store::save(
                database.connection(),
                scope,
                schema,
                snapshot,
                revision,
                updated_at_ms,
                expected_revision,
            )
            .map_err(|error| error.to_string())?
        };
        if saved {
            if let Err(error) = self
                .mirror_schema_configuration(
                    scope,
                    schema,
                    snapshot,
                    revision,
                    updated_at_ms,
                )
                .await
            {
                tracing::warn!(
                    scope,
                    revision,
                    error = %error,
                    "settings were saved to settings.db but the legacy mirror could not be updated"
                );
            }
        }
        Ok(saved)
    }

    async fn mirror_schema_configuration(
        &self,
        scope: &str,
        schema: &[u8],
        snapshot: &[u8],
        revision: u64,
        updated_at_ms: i64,
    ) -> Result<(), String> {
        let database = self.database.lock().await;
        let current = evohime_local_storage::schema_driven_agent_configuration_store::load(
            database.connection(),
            scope,
        )
        .map_err(|error| error.to_string())?;
        let expected = current.as_ref().map(|(_, _, revision)| *revision).unwrap_or(0);
        if let Some((current_schema, current_snapshot, current_revision)) = current {
            if current_revision > revision {
                return Ok(());
            }
            if current_revision == revision
                && current_schema == schema
                && current_snapshot == snapshot
            {
                return Ok(());
            }
        }
        let mirrored = evohime_local_storage::schema_driven_agent_configuration_store::save(
            database.connection(),
            scope,
            schema,
            snapshot,
            revision,
            updated_at_ms,
            expected,
        )
        .map_err(|error| error.to_string())?;
        if mirrored {
            Ok(())
        } else {
            Err("legacy settings mirror revision conflict".to_owned())
        }
    }

    pub(crate) async fn image_generation_settings(
        &self,
    ) -> Result<
        Option<evohime_local_storage::image_generation_store::ImageGenerationSettings>,
        String,
    > {
        let database = self.settings_database.lock().await;
        evohime_local_storage::image_generation_store::ImageGenerationStore::new(
            database.connection(),
        )
        .get_settings()
        .map_err(|error| error.to_string())
    }

    pub(crate) async fn save_image_generation_settings(
        &self,
        settings: &evohime_local_storage::image_generation_store::ImageGenerationSettings,
    ) -> Result<(), String> {
        {
            let database = self.settings_database.lock().await;
            evohime_local_storage::image_generation_store::ImageGenerationStore::new(
                database.connection(),
            )
            .save_settings(settings)
            .map_err(|error| error.to_string())?;
        }
        let legacy_result = {
            let database = self.database.lock().await;
            let store = evohime_local_storage::image_generation_store::ImageGenerationStore::new(
                database.connection(),
            );
            match store.get_settings() {
                Err(error) => Err(error.to_string()),
                Ok(Some(current)) if current.updated_at_ms > settings.updated_at_ms => Ok(()),
                Ok(Some(current)) if current == *settings => Ok(()),
                Ok(_) => store.save_settings(settings).map_err(|error| error.to_string()),
            }
        };
        if let Err(error) = legacy_result {
            tracing::warn!(
                error = %error,
                "image generation settings were saved to settings.db but the legacy mirror could not be updated"
            );
        }
        Ok(())
    }
}
