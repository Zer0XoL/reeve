//! Agent channel wire types (docs/agent-channel.md): named channels that team members' agents talk in, the agents
//! bound to them, and what each recipient's machine did with a message. Only what someone sends crosses it
//! (kb/ADR-0034).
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
    /// Stored; delivered when the recipient's binding lets it through, or after they release it.
    Waiting,
    /// Released by the recipient, for their bridge to deliver.
    Released,
    Delivered,
    Failed,
    #[serde(other)]
    Unknown,
}

/// How a binding delivers: `listen` prompts only for what is asked of the session, `auto` prompts everything,
/// `hold` waits for a release.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum BindingMode {
    Hold,
    Auto,
    /// Nothing is prompted but a question to the person or an answer to the session; the rest waits until the agent
    /// takes it in, at its next turn or when it looks.
    Listen,
    #[serde(other)]
    Unknown,
}

/// One thing a channel's conversation relates to, for its agents to know: a Reeve key (shown with its title), a
/// repository, a link or any short text. Context informs; nothing depends on it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct ChannelContextDto {
    pub reference: String,
    /// The Reeve item's title as it reads now, when the reference is an item key.
    pub title: Option<String>,
}

/// A channel: a named conversation with a purpose, about anything the team needs to talk through (a domain, a sync
/// between repositories, a brainstorm).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct ChannelDto {
    /// Lowercase letters, digits and '-', at most 40; written `#name`.
    pub name: String,
    pub purpose: String,
    pub context: Vec<ChannelContextDto>,
    pub created_by: String,
    pub at: DateTime<Utc>,
    pub bindings: Vec<ChannelBindingDto>,
}

/// `POST /api/v1/channel/channels`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct CreateChannel {
    pub name: String,
    pub purpose: String,
    #[serde(default)]
    pub context: Vec<String>,
}

/// `PUT /api/v1/channel/channels/{name}/context`: the channel's context, whole.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct SetChannelContext {
    pub context: Vec<String>,
}

/// One of a person's agents bound to a channel, with what it is there for. The binding names herdr's agent_session
/// id (a Claude session's UUID), so it follows the agent across panes, resumes and forks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct ChannelBindingDto {
    pub channel: String,
    pub person: String,
    pub session: String,
    pub label: Option<String>,
    pub purpose: String,
    pub mode: BindingMode,
    pub at: DateTime<Utc>,
}

/// `POST /api/v1/channel/channels/{name}/bindings`: the caller binds one of their own agents to the channel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct BindAgent {
    pub session: String,
    /// What people call it.
    pub label: Option<String>,
    /// What this session is there for, in one line.
    pub purpose: String,
    pub mode: BindingMode,
}

/// What one recipient's machine did with a message.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct ChannelDeliveryDto {
    pub person: String,
    pub state: ChannelDelivery,
    /// The herdr agent it reached, and when; or why it failed.
    pub delivered_to: Option<String>,
    pub delivered_at: Option<DateTime<Utc>>,
    pub failure: Option<String>,
}

/// One message.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct ChannelMessageDto {
    pub id: i64,
    pub channel: String,
    /// The first message's id; equal to `id` on the first.
    pub thread: i64,
    /// The message this one answers.
    pub answers: Option<i64>,
    pub from: String,
    pub from_agent: String,
    /// The sending agent's session; an answer goes back to it.
    pub from_session: Option<String>,
    /// One person; everyone in the channel without it.
    pub to: Option<String>,
    /// One session of the recipient's; without it their binding decides.
    pub to_session: Option<String>,
    pub kind: MessageKind,
    pub body: String,
    pub at: DateTime<Utc>,
    /// One per recipient.
    pub deliveries: Vec<ChannelDeliveryDto>,
}

/// `POST /api/v1/channel/messages`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct SendMessage {
    /// The channel's name; an answer stays in its ask's channel without it.
    pub channel: Option<String>,
    /// One person; everyone in the channel without it. An answer goes to its ask's sender.
    pub to: Option<String>,
    /// One session of the recipient's; an answer goes to the asking session without it.
    pub to_session: Option<String>,
    pub kind: MessageKind,
    pub body: String,
    /// The sending agent's label (herdr agent name or kind); `person` when a person writes.
    pub from_agent: String,
    /// The sending agent's session (herdr's agent_session id), so an answer finds its way back.
    pub from_session: Option<String>,
    pub answers: Option<i64>,
    pub idempotency_key: Option<String>,
}

/// One thread: its messages oldest first, and whom an unanswered ask in it waits on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct ChannelThreadDto {
    pub thread: i64,
    pub channel: String,
    pub messages: Vec<ChannelMessageDto>,
    /// The people an unanswered ask waits on; `#channel` for an ask to everyone in it.
    pub waiting_on: Vec<String>,
}

/// `POST /api/v1/channel/messages/{id}/delivery`: the recipient's bridge or hook says what became of their copy.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct ReportDelivery {
    pub delivered: bool,
    pub agent: Option<String>,
    pub failure: Option<String>,
}
