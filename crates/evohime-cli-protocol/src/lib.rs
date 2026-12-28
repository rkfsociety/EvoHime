#![cfg_attr(
    not(test),
    deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)
)]
#![deny(missing_docs)]
//! Platform-neutral Core protocol client used by the Windows transport.
//!
//! Keeping framing, authentication and command envelopes independent from the
//! operating-system endpoint lets Linux CI exercise the real CLI/Core
//! contract without pretending that the Windows named pipe is portable.

mod auth;
mod client;
mod event_stream;
mod local_assistant;
mod snapshot;
mod task_commands;
mod workflow_commands;

#[cfg(test)]
mod tests;

/// Authenticated, sequenced client for headless Core commands and events.
pub use client::CoreClient;
