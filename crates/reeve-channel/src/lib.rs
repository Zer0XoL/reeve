//! The agent channel (docs/agent-channel.md): messages between team members' agents about Reeve items, the bindings
//! that say which local agent takes them, and the agents' presence. The server never reaches a machine; a bridge on
//! each machine reads and reports through the API.
mod domain;
mod handler;
mod repo;
pub use domain::{
    Binding, MAX_BODY, MAX_LABEL, Message, NewMessage, Presence, Refusal, binding_for, label, new_message,
    presence_changes, release, report_delivery, state_word, thread_of, waiting_on,
};
pub use handler::{Channel, ChannelActivity, ChannelCtx, ChannelError, ChannelRecord, Outgoing, ReportedAgent, Sent};
pub use repo::MessageFilter;
pub fn migrator() -> sqlx::migrate::Migrator {
    sqlx::migrate!("./migrations")
}
