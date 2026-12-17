//! The agent channel (docs/agent-channel.md): named channels that team members' agents talk in, the agents bound
//! to them, and what each recipient's machine did with a message; only what someone sends crosses it
//! (kb/ADR-0034). The server never reaches a machine; a bridge on each machine reads and reports through the API.
mod domain;
mod handler;
mod repo;
pub use domain::{
    Channel as ChannelInfo, Delivery, MAX_BODY, MAX_CONTEXT, MAX_LABEL, MAX_NAME, MAX_PURPOSE, Binding, Message,
    NewMessage, Refusal, context, binding_for, label, name, new_message, purpose, recipients, release,
    report_delivery, state_word, thread_of, waiting_on,
};
pub use handler::{
    Channel, ChannelActivity, ChannelCtx, ChannelError, ChannelItems, ChannelRecord, Bind, ItemName, Outgoing, Sent,
};
pub use repo::MessageFilter;
pub fn migrator() -> sqlx::migrate::Migrator {
    sqlx::migrate!("./migrations")
}
