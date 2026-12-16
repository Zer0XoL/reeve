//! Agent channel wire types (docs/agent-channel.md): messages between team members' agents about Reeve items, the
//! bindings that say which local agent takes them, and the agents' presence.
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

/// How a binding delivers: `hold` waits for a release, `auto` delivers at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum BindingMode {
    Hold,
    Auto,
    #[serde(other)]
    Unknown,
}

/// An agent's state as herdr reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AgentState {
    Idle,
    Working,
    Blocked,
    Done,
    Offline,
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
    pub messages: Vec<ChannelMessageDto>,
    /// The people an unanswered ask in the thread waits on.
    pub waiting_on: Vec<String>,
}

/// `POST /api/v1/channel/bindings`: which of the caller's own agent sessions takes messages, about one item or all.
/// A session is herdr's agent_session id (a Claude session's UUID): the binding follows it across panes, resumes and
/// forks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct BindAgent {
    pub session: String,
    /// What people call it.
    pub label: Option<String>,
    pub item: Option<String>,
    pub mode: BindingMode,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct ChannelBindingDto {
    pub person: String,
    pub session: String,
    pub label: Option<String>,
    pub item: Option<String>,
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

/// `PUT /api/v1/channel/presence`: the caller's agents on one machine, as their bridge sees them now.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct ReportPresence {
    pub machine: String,
    pub agents: Vec<AgentPresence>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct AgentPresence {
    pub agent: String,
    pub kind: String,
    /// herdr's agent_session id, when the agent reports one.
    pub session: Option<String>,
    pub state: AgentState,
    pub item: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct PresenceDto {
    pub person: String,
    pub machine: String,
    pub agent: String,
    pub kind: String,
    pub session: Option<String>,
    pub state: AgentState,
    pub item: Option<String>,
    /// When the state last changed, and when the bridge last reported.
    pub since: DateTime<Utc>,
    pub seen: DateTime<Utc>,
}

/// One state change, for flow over time.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct PresenceChangeDto {
    pub person: String,
    pub machine: String,
    pub agent: String,
    pub state: AgentState,
    pub at: DateTime<Utc>,
}
