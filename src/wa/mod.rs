//! WhatsApp layer. Each instance owns one `whatsapp-rust` Bot with its own
//! SQLite store; all WA work runs on a dedicated multi-thread Tokio runtime so
//! ntex worker threads never block on protocol/crypto work.
//!
//! - [`instance`]   — per-account state (`Instance`, `ConnState`, metadata)
//! - [`manager`]    — registry: create / list / delete / persist
//! - [`connection`] — bot lifecycle: connect, events, restart, logout
//! - [`events`]     — webhooks and incoming-message logging
//! - [`send`]       — outgoing messages and send telemetry
//! - [`media`]      — image / video / audio / document (URL or base64)
//! - [`batch`]      — paced, capped bulk sending (+ opt-out list)
//! - [`safety`]     — pacing policy, send windows, opt-out, templates
//! - [`messages`]   — Evolution body → protobuf message builders
//! - [`jid`]        — phone number / JID parsing

mod batch;
mod connection;
mod error;
mod events;
pub mod instance;
pub mod jid;
mod manager;
mod media;
pub mod messages;
mod safety;
mod send;

pub use batch::{BatchOptions, NewRecipient};
pub use error::WaError;
pub use instance::ConnState;
pub use manager::Manager;
pub use media::{MediaKind, MediaSpec, body_limit as media_body_limit};
pub use safety::Policy;
pub use send::ReactionTarget;
