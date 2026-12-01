//! Transitional re-export: the consent-gated free-access probe coordinator
//! lives in the isolated `model-router` service crate; the Core journal
//! implements the [`evohime_model_router::EvidenceJournal`] port.

pub use evohime_model_router::free_access_probe::*;
