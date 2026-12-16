//! The channel's rules as pure functions: what a message may say, who may move it, what an unanswered ask waits on,
//! and which binding takes a message. The handler loads the facts and calls these; nothing here reads the
//! clock, the caller or the database.
use chrono::{DateTime, Utc};
use reeve_protocol::{BindingMode, ChannelDelivery, MessageKind, normalise_email};

/// The longest body a message may have.
pub const MAX_BODY: usize = 8_000;
/// The longest agent label or machine name.
pub const MAX_LABEL: usize = 64;
/// A binding's purpose: one line saying what the conversation is for.
pub const MAX_PURPOSE: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    #[error("the message is empty")]
    EmptyBody,
    #[error("the message is longer than {MAX_BODY} characters")]
    LongBody,
    #[error("{0} is not a label: letters, digits, '-', '_', '.' and ':', at most {MAX_LABEL}")]
    BadLabel(String),
    #[error("a message needs a recipient")]
    NoRecipient,
    #[error("an answer names the message it answers")]
    AnswerWithoutAsk,
    #[error("message {0} is not in this channel")]
    UnknownMessage(i64),
    #[error("only the recipient may do that")]
    NotRecipient,
    #[error("a message that is {0} cannot be {1}")]
    WrongState(&'static str, &'static str),
    #[error("{0} is not a kind or state this server knows")]
    Unknown(&'static str),
    #[error("a binding states its purpose in one line of at most {MAX_PURPOSE} characters")]
    NoPurpose,
    #[error("a binding names the item it is about")]
    NoItem,
    #[error("{0} names no initiative, epic or story")]
    UnknownItem(String),
}

/// A message as the handler will store it, after the rules.
#[derive(Debug, Clone, PartialEq)]
pub struct NewMessage {
    pub answers: Option<i64>,
    pub item: Option<String>,
    pub from_email: String,
    pub from_agent: String,
    /// The sending agent's session; an answer goes back to it.
    pub from_session: Option<String>,
    pub to_email: String,
    pub to_session: Option<String>,
    pub kind: MessageKind,
    pub body: String,
}

/// A stored message.
#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    pub id: i64,
    pub thread: i64,
    pub answers: Option<i64>,
    pub item: Option<String>,
    pub from_email: String,
    pub from_agent: String,
    /// The sending agent's session; an answer goes back to it.
    pub from_session: Option<String>,
    pub to_email: String,
    pub to_session: Option<String>,
    pub kind: MessageKind,
    pub body: String,
    pub at: DateTime<Utc>,
    pub delivery: ChannelDelivery,
    pub delivered_to: Option<String>,
    pub delivered_at: Option<DateTime<Utc>>,
    pub failure: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Binding {
    pub email: String,
    /// herdr's agent_session id: the binding follows the session across panes, resumes and forks.
    pub session: String,
    pub label: Option<String>,
    /// The item it takes messages about; there is no binding for everything.
    pub item: String,
    /// What the conversation is for.
    pub purpose: String,
    pub mode: BindingMode,
    pub at: DateTime<Utc>,
}

/// A label names an agent or a machine: short, and free of anything a terminal or a prompt could read as more.
pub fn label(value: &str) -> Result<String, Refusal> {
    let ok = !value.is_empty()
        && value.chars().count() <= MAX_LABEL
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':'));
    if ok {
        Ok(value.to_string())
    } else {
        Err(Refusal::BadLabel(reeve_protocol::echo(value)))
    }
}

/// A purpose is one line a person or agent can read at a glance: no line breaks or other control characters.
pub fn purpose(value: &str) -> Result<String, Refusal> {
    let value = value.trim();
    let ok = !value.is_empty() && value.chars().count() <= MAX_PURPOSE && !value.chars().any(char::is_control);
    if ok { Ok(value.to_string()) } else { Err(Refusal::NoPurpose) }
}

/// The rules of a new message from `from` (an email). `answers` is the message it answers, loaded by the handler
/// when the body names one; an answer goes to the session that asked unless it names another.
#[allow(clippy::too_many_arguments)]
pub fn new_message(
    from: &str,
    from_agent: &str,
    from_session: Option<&str>,
    to: &str,
    to_session: Option<&str>,
    item: Option<&str>,
    kind: MessageKind,
    body: &str,
    answers: Option<&Message>,
) -> Result<NewMessage, Refusal> {
    let body = body.trim();
    if body.is_empty() {
        return Err(Refusal::EmptyBody);
    }
    if body.chars().count() > MAX_BODY {
        return Err(Refusal::LongBody);
    }
    // An answer goes to the sender of what it answers, whatever the body says.
    let to_email = answers.map_or_else(|| normalise_email(to), |m| m.from_email.clone());
    if to_email.is_empty() {
        return Err(Refusal::NoRecipient);
    }
    if kind == MessageKind::Unknown {
        return Err(Refusal::Unknown("kind"));
    }
    if kind == MessageKind::Answer && answers.is_none() {
        return Err(Refusal::AnswerWithoutAsk);
    }
    Ok(NewMessage {
        answers: answers.map(|m| m.id),
        // An answer stays on its thread's item whatever the body says.
        item: answers
            .and_then(|m| m.item.clone())
            .or_else(|| item.map(str::to_string)),
        from_email: normalise_email(from),
        from_agent: label(from_agent)?,
        from_session: from_session.map(label).transpose()?,
        to_email,
        to_session: match to_session {
            Some(session) => Some(label(session)?),
            None => answers.and_then(|m| m.from_session.clone()),
        },
        kind,
        body: body.to_string(),
    })
}

/// The thread a new message joins: its answer's thread, or its own (the caller passes the new id).
pub fn thread_of(answers: Option<&Message>, own_id: i64) -> i64 {
    answers.map_or(own_id, |m| m.thread)
}

/// R1: only the recipient releases a held message, and only one still waiting.
pub fn release(message: &Message, actor: &str, is_admin: bool) -> Result<(), Refusal> {
    if !is_admin && normalise_email(actor) != message.to_email {
        return Err(Refusal::NotRecipient);
    }
    match message.delivery {
        ChannelDelivery::Waiting => Ok(()),
        _ => Err(Refusal::WrongState(state_word(message.delivery), "released")),
    }
}

/// R1: only the recipient's bridge reports a delivery. A waiting message is delivered only through an `auto`
/// binding; a released one through any; a delivered or failed one is final.
pub fn report_delivery(
    message: &Message,
    actor: &str,
    binding: Option<BindingMode>,
) -> Result<(), Refusal> {
    if normalise_email(actor) != message.to_email {
        return Err(Refusal::NotRecipient);
    }
    match (message.delivery, binding) {
        (ChannelDelivery::Released, _) => Ok(()),
        (ChannelDelivery::Waiting, Some(BindingMode::Auto | BindingMode::Listen)) => Ok(()),
        (ChannelDelivery::Waiting, _) => Err(Refusal::WrongState("held", "delivered")),
        (state, _) => Err(Refusal::WrongState(state_word(state), "delivered")),
    }
}

/// The binding that takes a message: the recipient's binding for its item. A message that names a session (an
/// answer goes to the session that asked, R6) is that session's whatever item it was bound for. Nothing else is
/// bound: a message about another item, or about none, waits for its recipient.
pub fn binding_for<'a>(message: &Message, bindings: &'a [Binding]) -> Option<&'a Binding> {
    let candidates: Vec<&Binding> = bindings
        .iter()
        .filter(|b| b.email == message.to_email)
        .filter(|b| message.to_session.as_deref().is_none_or(|s| s == b.session))
        .collect();
    candidates
        .iter()
        .find(|b| message.item.as_deref() == Some(b.item.as_str()))
        .or_else(|| message.to_session.is_some().then(|| candidates.first()).flatten())
        .copied()
}

/// The people an unanswered ask in a thread waits on, in the order they were asked.
pub fn waiting_on(thread: &[Message]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for ask in thread.iter().filter(|m| m.kind == MessageKind::Ask) {
        let answered = thread
            .iter()
            .any(|m| m.kind == MessageKind::Answer && m.answers == Some(ask.id));
        if !answered && !out.contains(&ask.to_email) {
            out.push(ask.to_email.clone());
        }
    }
    out
}

pub fn state_word(state: ChannelDelivery) -> &'static str {
    match state {
        ChannelDelivery::Waiting => "waiting",
        ChannelDelivery::Released => "released",
        ChannelDelivery::Delivered => "delivered",
        ChannelDelivery::Failed => "failed",
        ChannelDelivery::Unknown => "unknown",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn at() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 16, 12, 0, 0).unwrap()
    }

    fn message(id: i64, kind: MessageKind, to: &str, answers: Option<i64>) -> Message {
        Message {
            id,
            thread: 1,
            answers,
            item: Some("ABC-12".into()),
            from_email: "ada@example.com".into(),
            from_agent: "claude".into(),
            from_session: Some("s-ada".into()),
            to_email: to.into(),
            to_session: None,
            kind,
            body: "Which table holds it?".into(),
            at: at(),
            delivery: ChannelDelivery::Waiting,
            delivered_to: None,
            delivered_at: None,
            failure: None,
        }
    }

    fn binding(item: &str, session: &str, mode: BindingMode) -> Binding {
        Binding {
            email: "bo@example.com".into(),
            session: session.into(),
            label: None,
            item: item.into(),
            purpose: "agree the theme field".into(),
            mode,
            at: at(),
        }
    }

    #[test]
    fn a_message_needs_a_body_a_recipient_and_labels_a_prompt_cannot_misread() {
        let send = |body: &str, agent: &str, to: &str| {
            new_message("Ada@Example.com", agent, None, to, None, None, MessageKind::Note, body, None)
        };
        assert_eq!(send("  ", "claude", "bo@example.com"), Err(Refusal::EmptyBody));
        assert_eq!(
            send(&"x".repeat(MAX_BODY + 1), "claude", "bo@example.com"),
            Err(Refusal::LongBody)
        );
        assert_eq!(send("hi", "claude", " "), Err(Refusal::NoRecipient));
        assert!(matches!(send("hi", "claude code", "bo@example.com"), Err(Refusal::BadLabel(_))));
        assert!(matches!(send("hi", "a\nb", "bo@example.com"), Err(Refusal::BadLabel(_))));
        let ok = send(" hi ", "w5:p1", "Bo@Example.com").unwrap();
        assert_eq!((ok.from_email.as_str(), ok.to_email.as_str()), ("ada@example.com", "bo@example.com"));
        assert_eq!(ok.body, "hi");
    }

    #[test]
    fn an_answer_names_its_ask_and_stays_on_the_asks_item_and_thread() {
        let ask = message(4, MessageKind::Ask, "bo@example.com", None);
        let answer = |answers| {
            new_message(
                "bo@example.com",
                "codex",
                Some("s-bo"),
                "ada@example.com",
                None,
                Some("ABC-99"),
                MessageKind::Answer,
                "In plans.",
                answers,
            )
        };
        assert_eq!(answer(None), Err(Refusal::AnswerWithoutAsk));
        let ok = answer(Some(&ask)).unwrap();
        assert_eq!((ok.answers, ok.item.as_deref()), (Some(4), Some("ABC-12")));
        // Back to the session that asked, and the answering session is kept for the next round.
        assert_eq!(ok.to_session.as_deref(), Some("s-ada"));
        assert_eq!(ok.from_session.as_deref(), Some("s-bo"));
        // The recipient is the asker, not whoever the body names.
        let elsewhere = new_message(
            "bo@example.com",
            "codex",
            None,
            "eve@example.com",
            None,
            None,
            MessageKind::Answer,
            "In plans.",
            Some(&ask),
        )
        .unwrap();
        assert_eq!(elsewhere.to_email, "ada@example.com");
        assert_eq!(thread_of(Some(&ask), 9), 1);
        assert_eq!(thread_of(None, 9), 9);
    }

    #[test]
    fn only_the_recipient_releases_and_only_a_waiting_message() {
        let mut m = message(1, MessageKind::Ask, "bo@example.com", None);
        assert_eq!(release(&m, "ada@example.com", false), Err(Refusal::NotRecipient));
        assert_eq!(release(&m, "ada@example.com", true), Ok(()));
        assert_eq!(release(&m, "Bo@example.com", false), Ok(()));
        m.delivery = ChannelDelivery::Delivered;
        assert!(matches!(release(&m, "bo@example.com", false), Err(Refusal::WrongState(..))));
    }

    #[test]
    fn a_held_message_is_delivered_only_after_release_unless_the_binding_is_auto() {
        let mut m = message(1, MessageKind::Ask, "bo@example.com", None);
        assert_eq!(
            report_delivery(&m, "ada@example.com", Some(BindingMode::Auto)),
            Err(Refusal::NotRecipient)
        );
        assert!(report_delivery(&m, "bo@example.com", Some(BindingMode::Hold)).is_err());
        assert!(report_delivery(&m, "bo@example.com", None).is_err());
        assert_eq!(report_delivery(&m, "bo@example.com", Some(BindingMode::Auto)), Ok(()));
        assert_eq!(report_delivery(&m, "bo@example.com", Some(BindingMode::Listen)), Ok(()));
        m.delivery = ChannelDelivery::Released;
        assert_eq!(report_delivery(&m, "bo@example.com", None), Ok(()));
        m.delivery = ChannelDelivery::Failed;
        assert!(report_delivery(&m, "bo@example.com", Some(BindingMode::Auto)).is_err());
    }

    #[test]
    fn only_the_items_binding_or_the_named_session_takes_a_message() {
        let bindings = [
            binding("ABC-3", "main", BindingMode::Hold),
            binding("ABC-12", "abc12", BindingMode::Auto),
        ];
        let mut m = message(1, MessageKind::Ask, "bo@example.com", None);
        assert_eq!(binding_for(&m, &bindings).unwrap().session, "abc12");
        m.item = Some("ABC-7".into());
        assert!(binding_for(&m, &bindings).is_none(), "no binding is for everything");
        m.item = None;
        assert!(binding_for(&m, &bindings).is_none());
        m.to_session = Some("other".into());
        assert!(binding_for(&m, &bindings).is_none());
        m.to_session = Some("abc12".into());
        assert_eq!(binding_for(&m, &bindings).unwrap().session, "abc12");
        m.to_email = "cy@example.com".into();
        m.to_session = None;
        assert!(binding_for(&m, &bindings).is_none());
    }

    #[test]
    fn a_purpose_is_one_short_line() {
        assert_eq!(purpose("  agree the theme field ").unwrap(), "agree the theme field");
        assert_eq!(purpose(""), Err(Refusal::NoPurpose));
        assert_eq!(purpose("   "), Err(Refusal::NoPurpose));
        assert_eq!(purpose("two\nlines"), Err(Refusal::NoPurpose));
        assert_eq!(purpose(&"x".repeat(MAX_PURPOSE + 1)), Err(Refusal::NoPurpose));
        assert!(purpose(&"x".repeat(MAX_PURPOSE)).is_ok());
    }

    #[test]
    fn an_ask_waits_on_its_recipient_until_it_is_answered() {
        let ask = message(1, MessageKind::Ask, "bo@example.com", None);
        let other = message(2, MessageKind::Ask, "cy@example.com", None);
        let note = message(3, MessageKind::Note, "dee@example.com", None);
        assert_eq!(
            waiting_on(&[ask.clone(), other.clone(), note.clone()]),
            ["bo@example.com", "cy@example.com"]
        );
        let answer = message(4, MessageKind::Answer, "ada@example.com", Some(1));
        assert_eq!(waiting_on(&[ask, other, note, answer]), ["cy@example.com"]);
    }
}
