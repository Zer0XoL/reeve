//! The channel's rules as pure functions: what a channel, a binding and a message may say, who receives a message,
//! who may move a recipient's copy, which binding takes it, and what an unanswered ask waits on. The handler loads
//! the facts and calls these; nothing here reads the clock, the caller or the database.
use chrono::{DateTime, Utc};
use reeve_protocol::{BindingMode, ChannelDelivery, MessageKind, normalise_email};

/// The longest body a message may have.
pub const MAX_BODY: usize = 8_000;
/// The longest agent label or machine name.
pub const MAX_LABEL: usize = 64;
/// A channel's or a binding's purpose: one line saying what it is for.
pub const MAX_PURPOSE: usize = 200;
/// The longest channel name.
pub const MAX_NAME: usize = 40;
/// The most context references a channel carries, and the longest one.
pub const MAX_CONTEXT: usize = 20;
pub const MAX_REFERENCE: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    #[error("the message is empty")]
    EmptyBody,
    #[error("the message is longer than {MAX_BODY} characters")]
    LongBody,
    #[error("{0} is not a label: letters, digits, '-', '_', '.' and ':', at most {MAX_LABEL}")]
    BadLabel(String),
    #[error("{0} is not a channel name: lowercase letters, digits and '-', starting with a letter or digit, at most {MAX_NAME}")]
    BadName(String),
    #[error("a channel named {0} already exists")]
    NameTaken(String),
    #[error("no channel is named {0}")]
    UnknownChannel(String),
    #[error("a message goes to a channel, or answers one that did")]
    NoChannel,
    #[error("an answer names the message it answers")]
    AnswerWithoutAsk,
    #[error("message {0} is not in this channel")]
    UnknownMessage(i64),
    #[error("no one else is in this channel to receive it")]
    NoRecipient,
    #[error("only the recipient may do that")]
    NotRecipient,
    #[error("a message that is {0} cannot be {1}")]
    WrongState(&'static str, &'static str),
    #[error("{0} is not a kind or state this server knows")]
    Unknown(&'static str),
    #[error("a purpose is one line of at most {MAX_PURPOSE} characters")]
    NoPurpose,
    #[error("context is at most {MAX_CONTEXT} references of one line and at most {MAX_REFERENCE} characters each")]
    BadContext,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Channel {
    pub id: i64,
    pub name: String,
    pub purpose: String,
    /// What the conversation relates to, for its agents to know, in the order given.
    pub context: Vec<String>,
    pub created_by: String,
    pub at: DateTime<Utc>,
}

/// One of a person's agents bound to a channel.
#[derive(Debug, Clone, PartialEq)]
pub struct Binding {
    pub channel: i64,
    pub email: String,
    /// herdr's agent_session id: the binding follows the agent across panes, resumes and forks.
    pub session: String,
    pub label: Option<String>,
    /// Why this agent is bound to the channel.
    pub purpose: String,
    pub mode: BindingMode,
    pub at: DateTime<Utc>,
}

/// A message as the handler will store it, after the rules.
#[derive(Debug, Clone, PartialEq)]
pub struct NewMessage {
    pub channel: i64,
    pub answers: Option<i64>,
    pub from_email: String,
    pub from_agent: String,
    /// The sending agent's session; an answer goes back to it.
    pub from_session: Option<String>,
    /// One person, or everyone in the channel.
    pub to_email: Option<String>,
    pub to_session: Option<String>,
    pub kind: MessageKind,
    pub body: String,
}

/// What one recipient's machine did with a message.
#[derive(Debug, Clone, PartialEq)]
pub struct Delivery {
    pub email: String,
    pub state: ChannelDelivery,
    pub delivered_to: Option<String>,
    pub delivered_at: Option<DateTime<Utc>>,
    pub failure: Option<String>,
}

/// A stored message, with one delivery per recipient.
#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    pub id: i64,
    pub channel: i64,
    pub thread: i64,
    pub answers: Option<i64>,
    pub from_email: String,
    pub from_agent: String,
    pub from_session: Option<String>,
    pub to_email: Option<String>,
    pub to_session: Option<String>,
    pub kind: MessageKind,
    pub body: String,
    pub at: DateTime<Utc>,
    pub deliveries: Vec<Delivery>,
}

impl Message {
    /// The copy of the message `email` receives, if they are a recipient.
    pub fn delivery_of(&self, email: &str) -> Option<&Delivery> {
        self.deliveries.iter().find(|d| d.email == email)
    }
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

/// A channel's name as people write it, with or without its `#`: lowercase letters, digits and '-'.
pub fn name(value: &str) -> Result<String, Refusal> {
    let bare = value.trim().trim_start_matches('#');
    let ok = !bare.is_empty()
        && bare.len() <= MAX_NAME
        && bare.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && bare
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if ok {
        Ok(bare.to_string())
    } else {
        Err(Refusal::BadName(reeve_protocol::echo(value)))
    }
}

/// A purpose is one line a person or agent can read at a glance: no line breaks or other control characters.
pub fn purpose(value: &str) -> Result<String, Refusal> {
    let value = value.trim();
    let ok = !value.is_empty() && value.chars().count() <= MAX_PURPOSE && !value.chars().any(char::is_control);
    if ok { Ok(value.to_string()) } else { Err(Refusal::NoPurpose) }
}

/// A channel's context: one-line references, each once, in the order given.
pub fn context(values: &[String]) -> Result<Vec<String>, Refusal> {
    let mut out: Vec<String> = Vec::new();
    for v in values {
        let v = v.trim();
        if v.is_empty() || v.chars().count() > MAX_REFERENCE || v.chars().any(char::is_control) {
            return Err(Refusal::BadContext);
        }
        if !out.iter().any(|o| o == v) {
            out.push(v.to_string());
        }
    }
    if out.len() > MAX_CONTEXT {
        return Err(Refusal::BadContext);
    }
    Ok(out)
}

/// The rules of a new message from `from` (an email) in `channel`. `answers` is the message it answers, loaded by
/// the handler when the body names one: an answer stays in its ask's channel and thread and goes to the asker's
/// session, whatever the body says.
#[allow(clippy::too_many_arguments)]
pub fn new_message(
    from: &str,
    from_agent: &str,
    from_session: Option<&str>,
    channel: Option<i64>,
    to: Option<&str>,
    to_session: Option<&str>,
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
    if kind == MessageKind::Unknown {
        return Err(Refusal::Unknown("kind"));
    }
    if kind == MessageKind::Answer && answers.is_none() {
        return Err(Refusal::AnswerWithoutAsk);
    }
    let channel = answers.map(|m| m.channel).or(channel).ok_or(Refusal::NoChannel)?;
    let to_email = match answers {
        Some(m) => Some(m.from_email.clone()),
        None => to.map(normalise_email).filter(|t| !t.is_empty()),
    };
    Ok(NewMessage {
        channel,
        answers: answers.map(|m| m.id),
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

/// Who receives a message: the one person it names, or every other person with an agent bound to its channel.
pub fn recipients(message: &NewMessage, bindings: &[Binding]) -> Result<Vec<String>, Refusal> {
    if let Some(to) = &message.to_email {
        return Ok(vec![to.clone()]);
    }
    let mut out: Vec<String> = Vec::new();
    for m in bindings.iter().filter(|m| m.channel == message.channel) {
        if m.email != message.from_email && !out.contains(&m.email) {
            out.push(m.email.clone());
        }
    }
    if out.is_empty() {
        return Err(Refusal::NoRecipient);
    }
    Ok(out)
}

/// The thread a new message joins: its answer's thread, or its own (the caller passes the new id).
pub fn thread_of(answers: Option<&Message>, own_id: i64) -> i64 {
    answers.map_or(own_id, |m| m.thread)
}

/// R1: only a recipient releases their own copy, and only one still waiting; an admin may release anyone's.
pub fn release(message: &Message, recipient: &str, actor: &str, is_admin: bool) -> Result<(), Refusal> {
    if !is_admin && normalise_email(actor) != recipient {
        return Err(Refusal::NotRecipient);
    }
    match message.delivery_of(recipient).map(|d| d.state) {
        Some(ChannelDelivery::Waiting) => Ok(()),
        Some(state) => Err(Refusal::WrongState(state_word(state), "released")),
        None => Err(Refusal::NotRecipient),
    }
}

/// R1: only a recipient's own machine reports their copy delivered. A waiting copy is delivered only through an
/// `auto` or `listen` binding; a released one through any; a delivered or failed one is final.
pub fn report_delivery(message: &Message, actor: &str, mode: Option<BindingMode>) -> Result<(), Refusal> {
    let Some(delivery) = message.delivery_of(&normalise_email(actor)) else {
        return Err(Refusal::NotRecipient);
    };
    match (delivery.state, mode) {
        (ChannelDelivery::Released, _) => Ok(()),
        (ChannelDelivery::Waiting, Some(BindingMode::Auto | BindingMode::Listen)) => Ok(()),
        (ChannelDelivery::Waiting, _) => Err(Refusal::WrongState("held", "delivered")),
        (state, _) => Err(Refusal::WrongState(state_word(state), "delivered")),
    }
}

/// The binding that takes `recipient`'s copy of a message: their agent bound to its channel. A message that names a
/// session (an answer goes to the session that asked, R6) is that session's, whichever channel it is bound to.
pub fn binding_for<'a>(message: &Message, recipient: &str, bindings: &'a [Binding]) -> Option<&'a Binding> {
    let theirs: Vec<&Binding> = bindings
        .iter()
        .filter(|m| m.email == recipient)
        .filter(|m| message.to_session.as_deref().is_none_or(|s| s == m.session))
        .collect();
    theirs
        .iter()
        .find(|m| m.channel == message.channel)
        .or_else(|| message.to_session.is_some().then(|| theirs.first()).flatten())
        .copied()
}

/// Whom the unanswered asks in a thread wait on, in the order they were asked: the person asked, or `#channel` for
/// an ask to everyone in it, until anyone answers.
pub fn waiting_on(thread: &[Message], channel_name: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for ask in thread.iter().filter(|m| m.kind == MessageKind::Ask) {
        let answered = thread
            .iter()
            .any(|m| m.kind == MessageKind::Answer && m.answers == Some(ask.id));
        let who = ask.to_email.clone().unwrap_or_else(|| format!("#{channel_name}"));
        if !answered && !out.contains(&who) {
            out.push(who);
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

    fn delivery(email: &str, state: ChannelDelivery) -> Delivery {
        Delivery { email: email.into(), state, delivered_to: None, delivered_at: None, failure: None }
    }

    fn message(id: i64, kind: MessageKind, to: Option<&str>, answers: Option<i64>) -> Message {
        Message {
            id,
            channel: 1,
            thread: 1,
            answers,
            from_email: "ada@example.com".into(),
            from_agent: "claude".into(),
            from_session: Some("s-ada".into()),
            to_email: to.map(str::to_string),
            to_session: None,
            kind,
            body: "Which table holds it?".into(),
            at: at(),
            deliveries: vec![delivery(to.unwrap_or("bo@example.com"), ChannelDelivery::Waiting)],
        }
    }

    fn binding(channel: i64, email: &str, session: &str, mode: BindingMode) -> Binding {
        Binding {
            channel,
            email: email.into(),
            session: session.into(),
            label: None,
            purpose: "own the grants schema".into(),
            mode,
            at: at(),
        }
    }

    #[test]
    fn a_channel_name_is_short_lowercase_and_may_be_written_with_its_hash() {
        assert_eq!(name("#portal-api-sync").unwrap(), "portal-api-sync");
        assert_eq!(name(" payments ").unwrap(), "payments");
        for bad in ["", "#", "-lead", "Upper", "has space", "dot.ted", &"x".repeat(MAX_NAME + 1)] {
            assert!(matches!(name(bad), Err(Refusal::BadName(_))), "{bad}");
        }
    }

    #[test]
    fn a_purpose_is_one_short_line_and_context_is_short_lines_once_each() {
        assert_eq!(purpose("  sync the portal and the API ").unwrap(), "sync the portal and the API");
        assert_eq!(purpose("   "), Err(Refusal::NoPurpose));
        assert_eq!(purpose("two\nlines"), Err(Refusal::NoPurpose));
        assert_eq!(purpose(&"x".repeat(MAX_PURPOSE + 1)), Err(Refusal::NoPurpose));
        let refs = |v: &[&str]| context(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(refs(&["ABC-4", " repo portal ", "ABC-4"]).unwrap(), ["ABC-4", "repo portal"]);
        assert_eq!(refs(&["a\nb"]), Err(Refusal::BadContext));
        assert_eq!(refs(&[" "]), Err(Refusal::BadContext));
        let many: Vec<String> = (0..=MAX_CONTEXT).map(|i| format!("r{i}")).collect();
        assert_eq!(context(&many), Err(Refusal::BadContext));
    }

    #[test]
    fn a_message_needs_a_body_a_channel_and_labels_a_prompt_cannot_misread() {
        let send = |body: &str, agent: &str, channel: Option<i64>| {
            new_message("Ada@Example.com", agent, None, channel, None, None, MessageKind::Note, body, None)
        };
        assert_eq!(send("  ", "claude", Some(1)), Err(Refusal::EmptyBody));
        assert_eq!(send(&"x".repeat(MAX_BODY + 1), "claude", Some(1)), Err(Refusal::LongBody));
        assert_eq!(send("hi", "claude", None), Err(Refusal::NoChannel));
        assert!(matches!(send("hi", "claude code", Some(1)), Err(Refusal::BadLabel(_))));
        let ok = send(" hi ", "w5:p1", Some(1)).unwrap();
        assert_eq!((ok.from_email.as_str(), ok.to_email, ok.body.as_str()), ("ada@example.com", None, "hi"));
    }

    #[test]
    fn a_message_to_the_channel_reaches_every_other_person_in_it_once() {
        let bindings = [
            binding(1, "ada@example.com", "s-ada", BindingMode::Listen),
            binding(1, "bo@example.com", "s-bo", BindingMode::Listen),
            binding(1, "bo@example.com", "s-bo2", BindingMode::Auto),
            binding(2, "cy@example.com", "s-cy", BindingMode::Listen),
        ];
        let to_all = new_message("ada@example.com", "claude", None, Some(1), None, None, MessageKind::Note, "hi", None)
            .unwrap();
        assert_eq!(recipients(&to_all, &bindings).unwrap(), ["bo@example.com"]);
        let to_one = new_message(
            "ada@example.com",
            "claude",
            None,
            Some(1),
            Some("Dee@example.com"),
            None,
            MessageKind::Ask,
            "hi",
            None,
        )
        .unwrap();
        assert_eq!(recipients(&to_one, &bindings).unwrap(), ["dee@example.com"]);
        let alone = NewMessage { channel: 2, from_email: "cy@example.com".into(), ..to_all };
        assert_eq!(recipients(&alone, &bindings), Err(Refusal::NoRecipient));
    }

    #[test]
    fn an_answer_stays_in_its_asks_channel_and_thread_and_goes_to_the_asking_session() {
        let ask = message(4, MessageKind::Ask, None, None);
        let answer = |answers| {
            new_message(
                "bo@example.com",
                "codex",
                Some("s-bo"),
                Some(9),
                Some("eve@example.com"),
                None,
                MessageKind::Answer,
                "In plans.",
                answers,
            )
        };
        assert_eq!(answer(None), Err(Refusal::AnswerWithoutAsk));
        let ok = answer(Some(&ask)).unwrap();
        assert_eq!((ok.channel, ok.answers), (1, Some(4)));
        assert_eq!(ok.to_email.as_deref(), Some("ada@example.com"));
        assert_eq!(ok.to_session.as_deref(), Some("s-ada"));
        assert_eq!(ok.from_session.as_deref(), Some("s-bo"));
        assert_eq!(thread_of(Some(&ask), 9), 1);
        assert_eq!(thread_of(None, 9), 9);
    }

    #[test]
    fn only_a_recipient_releases_or_reports_their_own_copy() {
        let mut m = message(1, MessageKind::Ask, Some("bo@example.com"), None);
        assert_eq!(release(&m, "bo@example.com", "ada@example.com", false), Err(Refusal::NotRecipient));
        assert_eq!(release(&m, "bo@example.com", "ada@example.com", true), Ok(()));
        assert_eq!(release(&m, "bo@example.com", "Bo@example.com", false), Ok(()));
        assert_eq!(release(&m, "cy@example.com", "cy@example.com", false), Err(Refusal::NotRecipient));
        assert_eq!(report_delivery(&m, "ada@example.com", Some(BindingMode::Auto)), Err(Refusal::NotRecipient));
        assert!(report_delivery(&m, "bo@example.com", Some(BindingMode::Hold)).is_err());
        assert!(report_delivery(&m, "bo@example.com", None).is_err());
        assert_eq!(report_delivery(&m, "bo@example.com", Some(BindingMode::Auto)), Ok(()));
        assert_eq!(report_delivery(&m, "bo@example.com", Some(BindingMode::Listen)), Ok(()));
        m.deliveries[0].state = ChannelDelivery::Released;
        assert_eq!(report_delivery(&m, "bo@example.com", None), Ok(()));
        m.deliveries[0].state = ChannelDelivery::Delivered;
        assert!(release(&m, "bo@example.com", "bo@example.com", false).is_err());
        assert!(report_delivery(&m, "bo@example.com", Some(BindingMode::Auto)).is_err());
    }

    #[test]
    fn the_channels_binding_or_the_named_session_takes_a_copy() {
        let bindings = [
            binding(2, "bo@example.com", "s-other", BindingMode::Hold),
            binding(1, "bo@example.com", "s-here", BindingMode::Auto),
        ];
        let mut m = message(1, MessageKind::Ask, None, None);
        assert_eq!(binding_for(&m, "bo@example.com", &bindings).unwrap().session, "s-here");
        assert!(binding_for(&m, "cy@example.com", &bindings).is_none());
        m.channel = 3;
        assert!(binding_for(&m, "bo@example.com", &bindings).is_none(), "no binding is for everything");
        m.to_session = Some("s-other".into());
        assert_eq!(binding_for(&m, "bo@example.com", &bindings).unwrap().session, "s-other");
        m.to_session = Some("s-gone".into());
        assert!(binding_for(&m, "bo@example.com", &bindings).is_none());
    }

    #[test]
    fn an_ask_waits_on_its_person_or_its_channel_until_it_is_answered() {
        let ask = message(1, MessageKind::Ask, Some("bo@example.com"), None);
        let to_all = message(2, MessageKind::Ask, None, None);
        let note = message(3, MessageKind::Note, Some("dee@example.com"), None);
        assert_eq!(
            waiting_on(&[ask.clone(), to_all.clone(), note.clone()], "grants"),
            ["bo@example.com", "#grants"]
        );
        let answer = message(4, MessageKind::Answer, Some("ada@example.com"), Some(2));
        assert_eq!(waiting_on(&[ask, to_all, note, answer], "grants"), ["bo@example.com"]);
    }
}
