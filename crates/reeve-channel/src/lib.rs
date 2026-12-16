//! The agent channel (docs/agent-channel.md): messages between team members' agents about Reeve items, the bindings
//! that say which of the recipient's sessions takes them; only what someone sends crosses it (kb/ADR-0034). The server never reaches a machine; a bridge on
//! each machine reads and reports through the API.
mod domain;
mod handler;
mod repo;
pub use domain::{
    Binding, MAX_BODY, MAX_LABEL, MAX_PURPOSE, Message, NewMessage, Refusal, binding_for, label, new_message, purpose,
    release, report_delivery, state_word, thread_of, waiting_on,
};
pub use handler::{Channel, ChannelActivity, ChannelCtx, ChannelError, ChannelItems, ChannelRecord, ItemName, Outgoing, Sent};
pub use repo::MessageFilter;
pub fn migrator() -> sqlx::migrate::Migrator {
    sqlx::migrate!("./migrations")
}
