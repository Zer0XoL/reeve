//! Agent channel wire types (docs/agent-channel.md): messages between team members' agents about Reeve items, the
//! bindings that say which of the recipient's sessions takes them. Only what someone sends crosses it (kb/ADR-0034).
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// What a message is for. An `ask` without an `answer` waits on its recipient.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MessageKind {
    Ask,
    Answer,
    Note,
    Status,
    /// A kind added after this client was built.
    #[serde(other)]
    Unknown,
}

/// Where a message is on its way to the recipient's agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ChannelDelivery {
    /// Stored; delivered only after the recipient releases it, unless their binding is `auto`.
    Waiting,
    /// Released by the recipient, for their bridge to deliver.
    Released,
    Delivered,
    Failed,
    #[serde(other)]
    Unknown,
}

/// How a binding delivers: `hold` waits for a release, `auto` delivers at once, `listen` prompts only for what is
/// asked of the session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum BindingMode {
    Hold,
    Auto,
    /// Nothing is prompted but an ask to the person or an answer to the session; the rest waits until the agent
    /// reads it, at its next turn or when it looks.
    Listen,
    #[serde(other)]
    Unknown,
}

/// One message.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct ChannelMessageDto {
    pub id: i64,
    /// The first message's id; equal to `id` on the first.
    pub thread: i64,
    /// The message this one answers.
    pub answers: Option<i64>,
    /// The item it is about, by key (a decision as its number).
    pub item: Option<String>,
    /// That item's title as it reads now, so people see what it is about.
    pub item_title: Option<String>,
    pub from: String,
    pub from_agent: String,
    /// The sending agent's session; an answer goes back to it.
    pub from_session: Option<String>,
    pub to: String,
    /// One session of the recipient's; without it their binding decides.
    pub to_session: Option<String>,
    pub kind: MessageKind,
    pub body: String,
    pub at: DateTime<Utc>,
    pub delivery: ChannelDelivery,
    /// The herdr agent it reached, and when; or why it failed.
    pub delivered_to: Option<String>,
    pub delivered_at: Option<DateTime<Utc>>,
    pub failure: Option<String>,
}

/// `POST /api/v1/channel/messages`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct SendMessage {
    pub to: String,
    /// One session of the recipient's; an answer goes to the asking session without it.
    pub to_session: Option<String>,
    pub item: Option<String>,
    pub kind: MessageKind,
    pub body: String,
    /// The sending agent's label (herdr agent name or kind); `person` when a person writes.
    pub from_agent: String,
    /// The sending agent's session (herdr's agent_session id), so an answer finds its way back.
    pub from_session: Option<String>,
    pub answers: Option<i64>,
    pub idempotency_key: Option<String>,
}

/// One thread: its messages oldest first, and whether an ask in it is unanswered.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct ChannelThreadDto {
    pub thread: i64,
    pub item: Option<String>,
    pub item_title: Option<String>,
    pub messages: Vec<ChannelMessageDto>,
    /// The people an unanswered ask in the thread waits on.
    pub waiting_on: Vec<String>,
}

/// `POST /api/v1/channel/bindings`: one of the caller's own agent sessions takes messages about one item, for a
/// stated purpose; a conversation without one is not bound. A session is herdr's agent_session id (a Claude
/// session's UUID): the binding follows it across panes, resumes and forks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct BindAgent {
    pub session: String,
    /// What people call it.
    pub label: Option<String>,
    /// The item's key: an initiative, an epic or a story.
    pub item: String,
    /// What the session is there for, in one line ("agree the theme field with the API's owner").
    pub purpose: String,
    pub mode: BindingMode,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct ChannelBindingDto {
    pub person: String,
    pub session: String,
    pub label: Option<String>,
    pub item: String,
    pub item_title: Option<String>,
    pub purpose: String,
    pub mode: BindingMode,
    pub at: DateTime<Utc>,
}

/// `POST /api/v1/channel/messages/{id}/delivery`: the recipient's bridge says what became of a message.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct ReportDelivery {
    pub delivered: bool,
    pub agent: Option<String>,
    pub failure: Option<String>,
}
