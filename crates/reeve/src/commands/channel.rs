use super::finish;
use crate::client::{Client, Outcome};
use crate::herdr;
use crate::terminal::{block, line};
use clap::{Subcommand, ValueEnum};
use reeve_protocol::*;

/// What a message is for, as the command line names it.
#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum Kind {
    Ask,
    Note,
    Status,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum Mode {
    Hold,
    Auto,
}

#[derive(Subcommand)]
pub enum Channel {
    /// Send a message to a person's agent, about an item; inside herdr it is sent from this pane's agent session, so
    /// the answer comes back here. Prints the message.
    Send {
        /// The recipient's email.
        #[arg(long, required_unless_present = "answer")]
        to: Option<String>,
        /// The item it is about (a story, an epic or an initiative key).
        #[arg(long)]
        item: Option<String>,
        /// ask (waits for an answer), note or status.
        #[arg(long, value_enum, default_value = "note", conflicts_with = "answer")]
        kind: Kind,
        /// Answer this message: its sender is the recipient and its thread and item are kept.
        #[arg(long)]
        answer: Option<i64>,
        /// One of the recipient's sessions; an answer goes to the asking session without it.
        #[arg(long)]
        session: Option<String>,
        /// The message text.
        #[arg(long, allow_hyphen_values = true)]
        body: String,
        /// Caller-chosen key that makes a retried send safe.
        #[arg(long)]
        idempotency_key: Option<String>,
    },
    /// List messages, newest first: about an item, from or to a person, or your own still to be delivered (--inbox).
    Ls {
        #[arg(long)]
        item: Option<String>,
        #[arg(long, conflicts_with = "inbox")]
        person: Option<String>,
        #[arg(long)]
        inbox: bool,
        #[arg(long, default_value_t = 50)]
        limit: i64,
    },
    /// Show a thread, oldest first, and whom its unanswered asks wait on.
    Show { id: i64 },
    /// Bind one of your agent sessions to take your messages, about one item or all of them. Inside herdr, --here binds
    /// this pane's session.
    Bind {
        /// herdr's agent_session id (a Claude session's UUID).
        #[arg(required_unless_present = "here", conflicts_with = "here")]
        session: Option<String>,
        #[arg(long)]
        here: bool,
        /// What people call it; inside herdr the agent's name by default.
        #[arg(long)]
        label: Option<String>,
        #[arg(long)]
        item: Option<String>,
        /// hold waits for your release; auto delivers at once.
        #[arg(long, value_enum, default_value = "hold")]
        mode: Mode,
    },
    /// Remove one of your bindings.
    Unbind {
        #[arg(required_unless_present = "here", conflicts_with = "here")]
        session: Option<String>,
        #[arg(long)]
        here: bool,
        #[arg(long)]
        item: Option<String>,
    },
    /// List bindings: yours, a person's, or everyone's (--all).
    Bindings {
        #[arg(long, conflicts_with = "all")]
        person: Option<String>,
        #[arg(long)]
        all: bool,
    },
    /// Release a message held for you, so your bridge delivers it.
    Release { id: i64 },
    /// On your own machine, beside herdr: hand the messages sent to you to the sessions you bound. Woken by Reeve's
    /// event stream and herdr's pane events; sends Reeve nothing but the receipts of what it delivered. Runs until
    /// stopped.
    Bridge {
        /// Seconds between reconciliations, which catch anything missed while a stream reconnected (at least 10).
        #[arg(long, default_value_t = 60)]
        every: u64,
        /// One round, then exit.
        #[arg(long)]
        once: bool,
        /// herdr's socket, for a named herdr session; the pane's or the default session's without it.
        #[arg(long)]
        herdr_socket: Option<std::path::PathBuf>,
    },
}

fn refuse<T>(message: &str) -> Outcome<T> {
    Outcome::Error {
        code: ErrorCode::Validation,
        message: message.into(),
        envelope: false,
        retry_after: None,
        current: None,
    }
}

fn kind_word(k: MessageKind) -> &'static str {
    match k {
        MessageKind::Ask => "ask",
        MessageKind::Answer => "answer",
        MessageKind::Note => "note",
        MessageKind::Status => "status",
        MessageKind::Unknown => "?",
    }
}

fn delivery_word(d: ChannelDelivery) -> &'static str {
    match d {
        ChannelDelivery::Waiting => "held",
        ChannelDelivery::Released => "released",
        ChannelDelivery::Delivered => "delivered",
        ChannelDelivery::Failed => "failed",
        ChannelDelivery::Unknown => "?",
    }
}

/// One message as a row: `#id kind from -> to [item] delivery`, then its first line.
pub fn message_row(m: &ChannelMessageDto) -> String {
    let item = m.item.as_deref().map(|i| format!(" [{}]", line(i))).unwrap_or_default();
    let first = m.body.lines().next().unwrap_or("");
    format!(
        "#{} {} {} ({}) -> {}{} {}\n    {}",
        m.id,
        kind_word(m.kind),
        line(&m.from),
        line(&m.from_agent),
        line(&m.to),
        item,
        delivery_word(m.delivery),
        line(first)
    )
}

pub fn thread_text(t: &ChannelThreadDto) -> String {
    let mut out = format!(
        "Thread #{}{}",
        t.thread,
        t.item.as_deref().map(|i| format!(" about {}", line(i))).unwrap_or_default()
    );
    if !t.waiting_on.is_empty() {
        let who: Vec<_> = t.waiting_on.iter().map(|w| line(w).into_owned()).collect();
        out.push_str(&format!("\nWaiting on {}", who.join(", ")));
    }
    for m in &t.messages {
        out.push_str(&format!(
            "\n\n#{} {} {} ({}) -> {} · {} · {}\n{}",
            m.id,
            kind_word(m.kind),
            line(&m.from),
            line(&m.from_agent),
            line(&m.to),
            m.at.format("%Y-%m-%d %H:%M"),
            delivery_word(m.delivery),
            block(&m.body)
        ));
    }
    out
}

fn binding_row(b: &ChannelBindingDto) -> String {
    format!(
        "{} {}{} {} {}",
        line(&b.person),
        line(&b.session),
        b.label.as_deref().map(|l| format!(" ({})", line(l))).unwrap_or_default(),
        b.item.as_deref().map(line).unwrap_or("all".into()),
        if b.mode == BindingMode::Auto { "auto" } else { "hold" }
    )
}

fn rows<T>(list: &[T], empty: &str, row: impl Fn(&T) -> String) -> String {
    if list.is_empty() {
        empty.into()
    } else {
        list.iter().map(row).collect::<Vec<_>>().join("\n")
    }
}

pub async fn run(c: &Client, cmd: Channel, json: bool) -> anyhow::Result<i32> {
    match cmd {
        Channel::Send { to, item, kind, answer, session, body, idempotency_key } => {
            let here = herdr::here().await;
            // An answer goes to the sender of what it answers.
            let to = match (to, answer) {
                (Some(to), _) => to,
                (None, Some(id)) => match c.get::<ChannelThreadDto>(&format!("/channel/threads/{id}")).await? {
                    Outcome::Ok(t) => match t.messages.iter().find(|m| m.id == id) {
                        Some(m) => m.from.clone(),
                        None => return Ok(finish(refuse::<()>("no such message"), json, |_| String::new())),
                    },
                    other => return Ok(finish(other, json, |_| String::new())),
                },
                (None, None) => unreachable!("clap requires --to without --answer"),
            };
            let kind = match (answer, kind) {
                (Some(_), _) => MessageKind::Answer,
                (None, Kind::Ask) => MessageKind::Ask,
                (None, Kind::Note) => MessageKind::Note,
                (None, Kind::Status) => MessageKind::Status,
            };
            let msg = SendMessage {
                to,
                to_session: session,
                item,
                kind,
                body,
                from_agent: here.as_ref().map_or("person".into(), |h| h.label.clone()),
                from_session: here.and_then(|h| h.session),
                answers: answer,
                idempotency_key,
            };
            let sent = c.post::<ChannelMessageDto>("/channel/messages", serde_json::to_value(msg)?).await?;
            Ok(finish(sent, json, message_row))
        }
        Channel::Ls { item, person, inbox, limit } => {
            let mut q: Vec<(&str, String)> = vec![("limit", limit.to_string())];
            if let Some(i) = item {
                q.push(("item", i));
            }
            if let Some(p) = person {
                q.push(("person", p));
            }
            if inbox {
                q.push(("inbox", "true".into()));
            }
            let listed = c.get_query::<Vec<ChannelMessageDto>>("/channel/messages", &q).await?;
            Ok(finish(listed, json, |l| rows(l, "No messages.", message_row)))
        }
        Channel::Show { id } => {
            let t = c.get::<ChannelThreadDto>(&format!("/channel/threads/{id}")).await?;
            Ok(finish(t, json, thread_text))
        }
        Channel::Bind { session, here, label, item, mode } => {
            let (session, label) = match (session, here) {
                (Some(s), _) => (s, label),
                (None, true) => match herdr::here().await {
                    Some(herdr::Agent { session: Some(s), label: l, .. }) => (s, label.or(Some(l))),
                    _ => {
                        return Ok(finish(
                            refuse::<()>("--here needs a herdr pane that holds an agent session"),
                            json,
                            |_| String::new(),
                        ));
                    }
                },
                (None, false) => unreachable!("clap requires a session without --here"),
            };
            let body = BindAgent {
                session,
                label,
                item,
                mode: match mode {
                    Mode::Hold => BindingMode::Hold,
                    Mode::Auto => BindingMode::Auto,
                },
            };
            let bound = c.post::<ChannelBindingDto>("/channel/bindings", serde_json::to_value(body)?).await?;
            Ok(finish(bound, json, |b| format!("Bound {}", binding_row(b))))
        }
        Channel::Unbind { session, here, item } => {
            let session = match (session, here) {
                (Some(s), _) => s,
                (None, _) => match herdr::here().await {
                    Some(herdr::Agent { session: Some(s), .. }) => s,
                    _ => {
                        return Ok(finish(
                            refuse::<()>("--here needs a herdr pane that holds an agent session"),
                            json,
                            |_| String::new(),
                        ));
                    }
                },
            };
            let mut q = vec![("session", session)];
            if let Some(i) = item {
                q.push(("item", i));
            }
            let left = c.delete_query::<Vec<ChannelBindingDto>>("/channel/bindings", &q).await?;
            Ok(finish(left, json, |l| rows(l, "No bindings left.", binding_row)))
        }
        Channel::Bindings { person, all } => {
            let q: Vec<(&str, String)> = match (person, all) {
                (Some(p), _) => vec![("person", p)],
                (None, true) => vec![],
                (None, false) => match super::whoami(c).await? {
                    Ok(me) => vec![("person", me)],
                    Err(o) => return Ok(finish(o, json, |_| String::new())),
                },
            };
            let listed = c.get_query::<Vec<ChannelBindingDto>>("/channel/bindings", &q).await?;
            Ok(finish(listed, json, |l| rows(l, "No bindings.", binding_row)))
        }
        Channel::Bridge { every, once, herdr_socket } => {
            super::bridge::run(c, every, once, herdr_socket, json).await
        }
        Channel::Release { id } => {
            let released = c
                .post::<ChannelMessageDto>(&format!("/channel/messages/{id}/release"), serde_json::json!({}))
                .await?;
            Ok(finish(released, json, message_row))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn msg(id: i64, kind: MessageKind, body: &str) -> ChannelMessageDto {
        ChannelMessageDto {
            id,
            thread: 1,
            answers: None,
            item: Some("ABC-12".into()),
            from: "ada@example.com".into(),
            from_agent: "claude".into(),
            from_session: None,
            to: "bo@example.com".into(),
            to_session: None,
            kind,
            body: body.into(),
            at: chrono::Utc.with_ymd_and_hms(2026, 12, 16, 12, 0, 0).unwrap(),
            delivery: ChannelDelivery::Waiting,
            delivered_to: None,
            delivered_at: None,
            failure: None,
        }
    }

    #[test]
    fn a_row_shows_who_to_whom_about_what_and_cannot_drive_the_terminal() {
        let row = message_row(&msg(3, MessageKind::Ask, "Which table?\nsecond line"));
        assert_eq!(row, "#3 ask ada@example.com (claude) -> bo@example.com [ABC-12] held\n    Which table?");
        let hostile = message_row(&msg(4, MessageKind::Note, "\u{1b}[2Jgone"));
        assert!(!hostile.contains('\u{1b}'));
    }

    #[test]
    fn a_thread_says_whom_it_waits_on_and_lists_its_messages() {
        let t = ChannelThreadDto {
            thread: 1,
            item: Some("ABC-12".into()),
            messages: vec![msg(1, MessageKind::Ask, "Which table?")],
            waiting_on: vec!["bo@example.com".into()],
        };
        let text = thread_text(&t);
        assert!(text.starts_with("Thread #1 about ABC-12\nWaiting on bo@example.com"));
        assert!(text.contains("#1 ask ada@example.com (claude) -> bo@example.com · 2026-12-16 12:00 · held\nWhich table?"));
    }
}
