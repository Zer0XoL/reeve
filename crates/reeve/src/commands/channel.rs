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
    Listen,
}

fn binding_mode(m: Mode) -> BindingMode {
    match m {
        Mode::Hold => BindingMode::Hold,
        Mode::Auto => BindingMode::Auto,
        Mode::Listen => BindingMode::Listen,
    }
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
    /// Join the conversation about an item from this herdr pane's agent session, for a stated purpose: messages to you
    /// about it, and answers to what this session asks, come here. Shows who else is on the item and whether your
    /// bridge runs.
    Join {
        /// The item: a story, an epic or an initiative key.
        item: String,
        /// What this session is there for, in one line ("agree the theme field with the API's owner").
        #[arg(long)]
        purpose: String,
        /// listen wakes this session only for a question to you or an answer to it, and the rest waits until its agent
        /// reads it; auto delivers everything at once; hold waits for your release (reeve channel release).
        #[arg(long, value_enum, default_value = "listen")]
        mode: Mode,
        /// What people call it; the agent's herdr name by default.
        #[arg(long)]
        label: Option<String>,
    },
    /// Leave the conversation about an item, or every one this herdr pane's session joined.
    Leave {
        item: Option<String>,
    },
    /// Bind any of your agent sessions by its id to an item, for a stated purpose (join does this for the pane you
    /// are in).
    Bind {
        /// herdr's agent_session id (a Claude session's UUID).
        #[arg(required_unless_present = "here", conflicts_with = "here")]
        session: Option<String>,
        #[arg(long)]
        here: bool,
        /// What people call it; inside herdr the agent's name by default.
        #[arg(long)]
        label: Option<String>,
        /// The item: a story, an epic or an initiative key.
        #[arg(long)]
        item: String,
        /// What the session is there for, in one line.
        #[arg(long)]
        purpose: String,
        /// hold waits for your release; auto delivers at once; listen wakes only for what is asked of the session.
        #[arg(long, value_enum, default_value = "hold")]
        mode: Mode,
    },
    /// Remove one of your bindings, or every binding of a session without --item.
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
        /// The most times one session is woken in an hour; then messages wait until you release them.
        #[arg(long, default_value_t = 6, value_parser = clap::value_parser!(u32).range(1..))]
        wakes_per_hour: u32,
        /// Messages agents may send in a row in a thread before it waits for a person.
        #[arg(long, default_value_t = 6, value_parser = clap::value_parser!(u32).range(2..))]
        agents_in_a_row: u32,
    },
    /// For a Claude Code UserPromptSubmit hook: adds what waits for this session under listen, which nothing
    /// prompted, as context to the agent's turn, and reports it delivered. Reads the hook's JSON on standard input;
    /// prints nothing when nothing waits, and never fails the turn.
    Hook,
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

/// An item as people read it: its key and, when it names one, its title.
pub fn item_text(item: &str, title: Option<&str>) -> String {
    match title {
        Some(t) => format!("{} {}", line(item), line(t)),
        None => line(item).into_owned(),
    }
}

/// One message as a row: `#id kind from -> to [item title] delivery`, then its first line.
pub fn message_row(m: &ChannelMessageDto) -> String {
    let item = m
        .item
        .as_deref()
        .map(|i| format!(" [{}]", item_text(i, m.item_title.as_deref())))
        .unwrap_or_default();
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
        t.item
            .as_deref()
            .map(|i| format!(" about {}", item_text(i, t.item_title.as_deref())))
            .unwrap_or_default()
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

fn mode_word(m: BindingMode) -> &'static str {
    match m {
        BindingMode::Auto => "auto",
        BindingMode::Listen => "listen",
        _ => "hold",
    }
}

/// `person session (label) item title mode`, then its purpose.
pub fn binding_row(b: &ChannelBindingDto) -> String {
    format!(
        "{} {}{} {} {}\n    {}",
        line(&b.person),
        line(&b.session),
        b.label.as_deref().map(|l| format!(" ({})", line(l))).unwrap_or_default(),
        item_text(&b.item, b.item_title.as_deref()),
        mode_word(b.mode),
        line(&b.purpose)
    )
}

/// What joining answers: the binding, who else is on the item, how to reach them, and whether the bridge runs.
pub fn joined_text(b: &ChannelBindingDto, others: &[ChannelBindingDto], bridge_runs: bool) -> String {
    let item = item_text(&b.item, b.item_title.as_deref());
    let reach = match b.mode {
        BindingMode::Listen => format!(
            "Questions to you about {} and answers to what you ask wake this session; anything else waits until you \
             read it (reeve channel ls --inbox), or your next turn shows it if the hook runs.",
            line(&b.item)
        ),
        BindingMode::Auto => format!(
            "Every message to you about {} and every answer to what you ask is prompted here.",
            line(&b.item)
        ),
        _ => format!(
            "Messages to you about {} wait for your release (reeve channel release <id>).",
            line(&b.item)
        ),
    };
    let mut out = format!(
        "Joined {item} ({}): {}\n{reach}",
        mode_word(b.mode),
        line(&b.purpose)
    );
    let others: Vec<&ChannelBindingDto> = others.iter().filter(|o| o.person != b.person).collect();
    if others.is_empty() {
        out.push_str("\nNo one else has joined it yet.");
    } else {
        out.push_str("\nAlso on it:");
        for o in others {
            out.push_str(&format!(
                "\n  {}{}: {}",
                line(&o.person),
                o.label.as_deref().map(|l| format!(" ({})", line(l))).unwrap_or_default(),
                line(&o.purpose)
            ));
        }
    }
    out.push_str(&format!(
        "\nAsk: reeve channel send --to <email> --item {} --kind ask --body \"...\"",
        line(&b.item)
    ));
    if !bridge_runs {
        out.push_str("\nNo bridge runs for you on this machine, so nothing reaches this session yet: start `reeve channel bridge` in a pane of its own.");
    }
    out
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
            // An answer goes to the sender of what it answers; the server decides that, not the body.
            let to = to.unwrap_or_default();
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
        Channel::Join { item, purpose, mode, label } => {
            let Some(herdr::Agent { session: Some(session), label: name, .. }) = herdr::here().await else {
                return Ok(finish(
                    refuse::<()>("join runs in a herdr pane that holds an agent session; outside one, use reeve channel bind <session>"),
                    json,
                    |_| String::new(),
                ));
            };
            let body = BindAgent {
                session,
                label: label.or(Some(name)),
                item,
                purpose,
                mode: binding_mode(mode),
            };
            let bound = match c.post::<ChannelBindingDto>("/channel/bindings", serde_json::to_value(body)?).await? {
                Outcome::Ok(b) => b,
                other => return Ok(finish(other, json, |_| String::new())),
            };
            let on_item = match c.get_query::<Vec<ChannelBindingDto>>("/channel/bindings", &[]).await? {
                Outcome::Ok(all) => all.into_iter().filter(|o| o.item == bound.item).collect(),
                _ => Vec::new(),
            };
            let runs = super::bridge::runs_here(&bound.person);
            Ok(finish(Outcome::Ok(bound), json, |b| joined_text(b, &on_item, runs)))
        }
        Channel::Leave { item } => {
            let Some(herdr::Agent { session: Some(session), .. }) = herdr::here().await else {
                return Ok(finish(
                    refuse::<()>("leave runs in a herdr pane that holds an agent session; outside one, use reeve channel unbind <session>"),
                    json,
                    |_| String::new(),
                ));
            };
            let mut q = vec![("session", session)];
            if let Some(i) = item {
                q.push(("item", i));
            }
            let left = c.delete_query::<Vec<ChannelBindingDto>>("/channel/bindings", &q).await?;
            Ok(finish(left, json, |l| rows(l, "No bindings left.", binding_row)))
        }
        Channel::Bind { session, here, label, item, mode, purpose } => {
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
                purpose,
                mode: binding_mode(mode),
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
        Channel::Bridge { every, once, herdr_socket, wakes_per_hour, agents_in_a_row } => {
            let budget = super::bridge::Budget {
                wakes_per_hour: wakes_per_hour as usize,
                agents_in_a_row: agents_in_a_row as usize,
            };
            super::bridge::run(c, every, once, herdr_socket, budget, json).await
        }
        Channel::Hook => super::bridge::hook(c).await,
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
            item_title: Some("Theme toggle".into()),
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
        assert_eq!(
            row,
            "#3 ask ada@example.com (claude) -> bo@example.com [ABC-12 Theme toggle] held\n    Which table?"
        );
        let hostile = message_row(&msg(4, MessageKind::Note, "\u{1b}[2Jgone"));
        assert!(!hostile.contains('\u{1b}'));
    }

    #[test]
    fn a_thread_says_whom_it_waits_on_and_lists_its_messages() {
        let t = ChannelThreadDto {
            thread: 1,
            item: Some("ABC-12".into()),
            item_title: Some("Theme toggle".into()),
            messages: vec![msg(1, MessageKind::Ask, "Which table?")],
            waiting_on: vec!["bo@example.com".into()],
        };
        let text = thread_text(&t);
        assert!(text.starts_with("Thread #1 about ABC-12 Theme toggle\nWaiting on bo@example.com"));
        assert!(text.contains("#1 ask ada@example.com (claude) -> bo@example.com · 2026-12-16 12:00 · held\nWhich table?"));
    }

    fn bound(person: &str, label: &str, purpose: &str) -> ChannelBindingDto {
        ChannelBindingDto {
            person: person.into(),
            session: format!("s-{label}"),
            label: Some(label.into()),
            item: "ABC-4".into(),
            item_title: Some("Preferences API: theme field".into()),
            purpose: purpose.into(),
            mode: BindingMode::Listen,
            at: chrono::Utc.with_ymd_and_hms(2026, 12, 16, 12, 0, 0).unwrap(),
        }
    }

    #[test]
    fn joining_says_what_it_is_about_who_else_is_on_it_and_whether_the_bridge_runs() {
        let me = bound("ada@example.com", "ada", "agree the theme field");
        let bo = bound("bo@example.com", "bo", "own the API's shape");
        let text = joined_text(&me, &[me.clone(), bo], true);
        assert!(text.starts_with("Joined ABC-4 Preferences API: theme field (listen): agree the theme field\nQuestions to you about ABC-4"));
        assert!(text.contains("Also on it:\n  bo@example.com (bo): own the API's shape"));
        assert!(!text.contains("ada@example.com (ada):"), "not yourself");
        assert!(text.contains("reeve channel send --to <email> --item ABC-4 --kind ask"));
        assert!(!text.contains("No bridge"));
        let alone = joined_text(&me, &[me.clone()], false);
        assert!(alone.contains("No one else has joined it yet."));
        assert!(alone.contains("No bridge runs for you on this machine"));
    }

    #[test]
    fn a_binding_row_shows_the_items_title_and_its_purpose() {
        let row = binding_row(&bound("bo@example.com", "bo", "own the API's shape\u{1b}[2J"));
        assert!(row.starts_with("bo@example.com s-bo (bo) ABC-4 Preferences API: theme field listen\n    own the API's shape"));
        assert!(!row.contains('\u{1b}'));
    }
}
