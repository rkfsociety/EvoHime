//! Transitional re-export: provider free-access/reliability routing lives in
//! the isolated `model-router` service crate. The Core implements the
//! [`evohime_model_router::EvidenceJournal`] port for its journal and keeps the
//! journal-bound integration tests.

pub use evohime_model_router::free_provider_reliability_routing::*;

impl evohime_model_router::EvidenceJournal for crate::EventJournal {
    fn database(
        &self,
    ) -> &std::sync::Arc<tokio::sync::Mutex<evohime_local_storage::LocalDatabase>> {
        self.database()
    }

    fn route_tokens_since<'a>(
        &'a self,
        start_ms: i64,
        route_scope: &'a str,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<Output = Result<u64, evohime_local_storage::StorageError>>
                + Send
                + 'a,
        >,
    > {
        Box::pin(crate::EventJournal::route_tokens_since(
            self,
            start_ms,
            route_scope,
        ))
    }

    fn route_model_tokens_since<'a>(
        &'a self,
        start_ms: i64,
        route_scope: &'a str,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = Result<
                        Vec<evohime_local_storage::context_ledger_store::RouteModelTokens>,
                        evohime_local_storage::StorageError,
                    >,
                > + Send
                + 'a,
        >,
    > {
        Box::pin(crate::EventJournal::route_model_tokens_since(
            self,
            start_ms,
            route_scope,
        ))
    }
}

#[cfg(test)]
#[path = "free_provider_reliability_routing_tests.rs"]
mod tests;
