//! Transitional re-export: local Agentic RAG logic lives in the isolated
//! `rag-memory` service crate. The Core keeps SQLite ownership and passes its
//! journal connection through the same call surface as before.

pub use evohime_rag_memory::workspace_rag::*;
