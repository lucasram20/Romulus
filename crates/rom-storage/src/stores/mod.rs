//! Typed repositories over the `statev2.sqlite` tables.
//!
//! Every function takes `&rusqlite::Connection` rather than a repository handle, matching
//! [`crate::StorageEngine::with_write_tx`]: one `BEGIN IMMEDIATE` transaction can commit an event,
//! its projection rows, its receipt, and its outbox effect together.

pub mod auth;
pub mod events;
pub mod peer_links;
pub mod projections;
pub mod receipts;
pub mod scheduled_tasks;
pub mod settings;
