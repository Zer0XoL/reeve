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
    /// Open a channel: a named conversation with a purpose, about anything the team needs to talk through (a domain,
    /// a sync between repositories, a brainstorm). Context tells its agents what it relates to; nothing depends on it.
    New {
        /// Lowercase letters, digits and '-', with or without '#'.
        name: String,
        /// What the channel is for, in one line.
        #[arg(long)]
        purpose: String,
        /// Something it relates to, for its agents to know: a Reeve key, a repository, a link. Repeatable.
        #[arg(long)]
        context: Vec<String>,
    },
    /// List channels, with their purpose, context and the agents bound to them.
    Channels,
    /// Add to or remove from a channel's context.
    Context {
        name: String,
        #[arg(long)]
        add: Vec<String>,
        #[arg(long)]
        remove: Vec<String>,
    },
    /// Bind your agent to a channel, for a stated purpose: this herdr pane's agent, or another of your sessions with
    /// --session. Shows the channel's purpose and context, which other agents are bound to it, and whether your bridge
    /// runs.
    Bind {
        name: String,
        /// What this agent is there for, in one line ("own the grants schema").
        #[arg(long)]
        purpose: String,
        /// listen wakes the agent only for a question to you or an answer to it, and the rest waits until it reads it;
        /// auto delivers everything at once; hold waits for your release (reeve channel release).
        #[arg(long, value_enum, default_value = "listen")]
        mode: Mode,
        /// What people call it; the agent's herdr name by default.
        #[arg(long)]
        label: Option<String>,
        /// herdr's agent_session id (a Claude session's UUID) of another of your agents; this pane's without it.
        #[arg(long)]
        session: Option<String>,
    },
    /// Unbind your agent from a channel, or from every channel: this herdr pane's agent, or --session.
    Unbind {
        name: Option<String>,
        #[arg(long)]
        session: Option<String>,
    },
    /// List bindings: yours, a channel's, a person's, or everyone's (--all).
    Bindings {
        name: Option<String>,
        #[arg(long, conflicts_with = "all")]
        person: Option<String>,
        #[arg(long)]
        all: bool,
    },
    /// Send a message in a channel, to everyone in it or to one person; inside herdr it is sent from this pane's
    /// agent session, so an answer comes back here. Prints the message.
    Send {
        /// The channel; an answer stays in its ask's channel without it.
        #[arg(required_unless_present = "answer")]
        name: Option<String>,
        /// One person; everyone in the channel without it.
        #[arg(long, conflicts_with = "answer")]
        to: Option<String>,
        /// ask (waits for an answer), note or status.
        #[arg(long, value_enum, default_value = "note", conflicts_with = "answer")]
        kind: Kind,
        /// Answer this message: its sender is the recipient and its channel and thread are kept.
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
    /// List messages, newest first: in a channel, from or to a person, or your own still to be delivered (--inbox).
    Ls {
        name: Option<String>,
        #[arg(long, conflicts_with = "inbox")]
        person: Option<String>,
        #[arg(long)]
        inbox: bool,
        #[arg(long, default_value_t = 50)]
        limit: i64,
    },
    /// Show a thread, oldest first, and whom its unanswered asks wait on.
    Show { id: i64 },
    /// Release your held copy of a message, so your bridge delivers it.
    Release { id: i64 },
    /// On your own machine, beside herdr: hand the messages sent to you to the agents you bound to channels.
    /// Woken by Reeve's event stream and herdr's pane events; sends Reeve nothing but the receipts of what it
    /// delivered. Runs until stopped.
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

/// A channel's name for a URL path: the name without its `#`.
fn bare(name: &str) -> String {
    name.trim().trim_start_matches('#').to_string()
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

pub fn mode_word(m: BindingMode) -> &'static str {
    match m {
        BindingMode::Auto => "auto",
        BindingMode::Listen => "listen",
        _ => "hold",
    }
}

/// Where a message stands: one recipient's state, or how many of its recipients are at each.
pub fn deliveries_text(m: &ChannelMessageDto) -> String {
    if let [one] = m.deliveries.as_slice() {
        return delivery_word(one.state).into();
    }
    let mut counts: Vec<(&str, usize)> = Vec::new();
    for d in &m.deliveries {
        let w = delivery_word(d.state);
        match counts.iter_mut().find(|(k, _)| *k == w) {
            Some((_, n)) => *n += 1,
            None => counts.push((w, 1)),
        }
    }
    counts.iter().map(|(w, n)| format!("{n} {w}")).collect::<Vec<_>>().join(", ")
}

fn recipient(m: &ChannelMessageDto) -> String {
    m.to.as_deref().map_or_else(|| format!("#{}", line(&m.channel)), |t| line(t).into_owned())
}

/// One message as a row: `#id kind from (agent) -> to|#channel in #channel state`, then its first line.
pub fn message_row(m: &ChannelMessageDto) -> String {
    let first = m.body.lines().next().unwrap_or("");
    format!(
        "#{} {} {} ({}) -> {} in #{} {}\n    {}",
        m.id,
        kind_word(m.kind),
        line(&m.from),
        line(&m.from_agent),
        recipient(m),
        line(&m.channel),
        deliveries_text(m),
        line(first)
    )
}

pub fn thread_text(t: &ChannelThreadDto) -> String {
    let mut out = format!("Thread #{} in #{}", t.thread, line(&t.channel));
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
            recipient(m),
            m.at.format("%Y-%m-%d %H:%M"),
            deliveries_text(m),
            block(&m.body)
        ));
    }
    out
}

fn context_text(c: &ChannelContextDto) -> String {
    match &c.title {
        Some(t) => format!("{} {}", line(&c.reference), line(t)),
        None => line(&c.reference).into_owned(),
    }
}

/// `#channel person session (label) mode`, then the agent's purpose.
pub fn binding_row(m: &ChannelBindingDto) -> String {
    format!(
        "#{} {} {}{} {}\n    {}",
        line(&m.channel),
        line(&m.person),
        line(&m.session),
        m.label.as_deref().map(|l| format!(" ({})", line(l))).unwrap_or_default(),
        mode_word(m.mode),
        line(&m.purpose)
    )
}

/// A channel: its name and purpose, its context, and which agents are bound to it for what.
pub fn channel_text(c: &ChannelDto) -> String {
    let mut out = format!("#{}: {}", line(&c.name), line(&c.purpose));
    if !c.context.is_empty() {
        let ctx: Vec<String> = c.context.iter().map(context_text).collect();
        out.push_str(&format!("\n  context: {}", ctx.join("; ")));
    }
    if c.bindings.is_empty() {
        out.push_str("\n  no agent is bound");
    }
    for m in &c.bindings {
        out.push_str(&format!(
            "\n  {}{} {}: {}",
            line(&m.person),
            m.label.as_deref().map(|l| format!(" ({})", line(l))).unwrap_or_default(),
            mode_word(m.mode),
            line(&m.purpose)
        ));
    }
    out
}

/// What binding answers: the channel, how this agent is reached, which other agents are bound to it, how to talk,
/// and whether the bridge runs.
pub fn bound_text(m: &ChannelBindingDto, channel: Option<&ChannelDto>, bridge_runs: bool) -> String {
    let name = line(&m.channel);
    let mut out = format!("Bound to #{name} ({}): {}", mode_word(m.mode), line(&m.purpose));
    if let Some(c) = channel {
        out.push_str(&format!("\nThe channel is for: {}", line(&c.purpose)));
        if !c.context.is_empty() {
            let ctx: Vec<String> = c.context.iter().map(context_text).collect();
            out.push_str(&format!("\nContext: {}", ctx.join("; ")));
        }
    }
    out.push('\n');
    out.push_str(match m.mode {
        BindingMode::Listen => {
            "Questions to you and answers to what you ask wake this agent; anything else waits until you read it \
             (reeve channel ls --inbox), or your next turn shows it if the hook runs."
        }
        BindingMode::Auto => "Every message to you in it, and every answer to what you ask, is prompted here.",
        _ => "Messages to you in it wait for your release (reeve channel release <id>).",
    });
    let others: Vec<&ChannelBindingDto> = channel
        .map(|c| c.bindings.iter().filter(|o| o.person != m.person).collect())
        .unwrap_or_default();
    if others.is_empty() {
        out.push_str("\nNo one else's agent is bound to it yet.");
    } else {
        out.push_str("\nAlso bound:");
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
        "\nTalk: reeve channel send #{name} --body \"...\" (everyone), or --to <email> --kind ask (one person)"
    ));
    if !bridge_runs {
        out.push_str(
            "\nNo bridge runs for you on this machine, so nothing reaches this agent yet: start `reeve channel \
             bridge` in a pane of its own.",
        );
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

fn no_session(json: bool, what: &str) -> anyhow::Result<i32> {
    Ok(finish(
        refuse::<()>(&format!(
            "{what} without --session runs in a herdr pane that holds an agent session"
        )),
        json,
        |_| String::new(),
    ))
}

async fn bind_as(
    c: &Client,
    name: &str,
    body: BindAgent,
    json: bool,
) -> anyhow::Result<i32> {
    let path = format!("/channel/channels/{}/bindings", bare(name));
    let bound = match c.post::<ChannelBindingDto>(&path, serde_json::to_value(body)?).await? {
        Outcome::Ok(m) => m,
        other => return Ok(finish(other, json, |_| String::new())),
    };
    let channel = match c.get::<ChannelDto>(&format!("/channel/channels/{}", bare(name))).await? {
        Outcome::Ok(ch) => Some(ch),
        _ => None,
    };
    let runs = super::bridge::runs_here(&bound.person);
    Ok(finish(Outcome::Ok(bound), json, |m| bound_text(m, channel.as_ref(), runs)))
}

pub async fn run(c: &Client, cmd: Channel, json: bool) -> anyhow::Result<i32> {
    match cmd {
        Channel::New { name, purpose, context } => {
            let body = CreateChannel { name, purpose, context };
            let made = c.post::<ChannelDto>("/channel/channels", serde_json::to_value(body)?).await?;
            Ok(finish(made, json, channel_text))
        }
        Channel::Channels => {
            let listed = c.get::<Vec<ChannelDto>>("/channel/channels").await?;
            Ok(finish(listed, json, |l| rows(l, "No channels.", channel_text)))
        }
        Channel::Context { name, add, remove } => {
            let path = format!("/channel/channels/{}", bare(&name));
            let current = match c.get::<ChannelDto>(&path).await? {
                Outcome::Ok(ch) => ch,
                other => return Ok(finish(other, json, |_| String::new())),
            };
            let mut context: Vec<String> = current
                .context
                .into_iter()
                .map(|x| x.reference)
                .filter(|r| !remove.iter().any(|x| x.trim().eq_ignore_ascii_case(r)))
                .collect();
            context.extend(add);
            let body = SetChannelContext { context };
            let set = c.put::<ChannelDto>(&format!("{path}/context"), serde_json::to_value(body)?).await?;
            Ok(finish(set, json, channel_text))
        }
        Channel::Bind { name, purpose, mode, label, session } => {
            let (session, label) = match session {
                Some(s) => (s, label),
                None => match herdr::here().await {
                    Some(herdr::Agent { session: Some(s), label: agent, .. }) => (s, label.or(Some(agent))),
                    _ => return no_session(json, "bind"),
                },
            };
            let body = BindAgent { session, label, purpose, mode: binding_mode(mode) };
            bind_as(c, &name, body, json).await
        }
        Channel::Unbind { name, session } => {
            let session = match session {
                Some(s) => s,
                None => match herdr::here().await {
                    Some(herdr::Agent { session: Some(s), .. }) => s,
                    _ => return no_session(json, "unbind"),
                },
            };
            let mut q = vec![("session", session)];
            if let Some(n) = name {
                q.push(("channel", bare(&n)));
            }
            let left = c.delete_query::<Vec<ChannelBindingDto>>("/channel/bindings", &q).await?;
            Ok(finish(left, json, |l| rows(l, "No bindings left.", binding_row)))
        }
        Channel::Bindings { name, person, all } => {
            let mut q: Vec<(&str, String)> = Vec::new();
            if let Some(n) = &name {
                q.push(("channel", bare(n)));
            }
            match (person, all, name.is_some()) {
                (Some(p), _, _) => q.push(("person", p)),
                (None, true, _) | (None, false, true) => {}
                (None, false, false) => match super::whoami(c).await? {
                    Ok(me) => q.push(("person", me)),
                    Err(o) => return Ok(finish(o, json, |_| String::new())),
                },
            }
            let listed = c.get_query::<Vec<ChannelBindingDto>>("/channel/bindings", &q).await?;
            Ok(finish(listed, json, |l| rows(l, "No bindings.", binding_row)))
        }
        Channel::Send { name, to, kind, answer, session, body, idempotency_key } => {
            let here = herdr::here().await;
            let kind = match (answer, kind) {
                (Some(_), _) => MessageKind::Answer,
                (None, Kind::Ask) => MessageKind::Ask,
                (None, Kind::Note) => MessageKind::Note,
                (None, Kind::Status) => MessageKind::Status,
            };
            let msg = SendMessage {
                channel: name.as_deref().map(bare),
                to,
                to_session: session,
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
        Channel::Ls { name, person, inbox, limit } => {
            let mut q: Vec<(&str, String)> = vec![("limit", limit.to_string())];
            if let Some(n) = name {
                q.push(("channel", bare(&n)));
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
        Channel::Release { id } => {
            let released = c
                .post::<ChannelMessageDto>(&format!("/channel/messages/{id}/release"), serde_json::json!({}))
                .await?;
            Ok(finish(released, json, message_row))
        }
        Channel::Bridge { every, once, herdr_socket, wakes_per_hour, agents_in_a_row } => {
            let budget = super::bridge::Budget {
                wakes_per_hour: wakes_per_hour as usize,
                agents_in_a_row: agents_in_a_row as usize,
            };
            super::bridge::run(c, every, once, herdr_socket, budget, json).await
        }
        Channel::Hook => super::bridge::hook(c).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn at() -> chrono::DateTime<chrono::Utc> {
        chrono::Utc.with_ymd_and_hms(2026, 12, 16, 12, 0, 0).unwrap()
    }

    fn delivery(person: &str, state: ChannelDelivery) -> ChannelDeliveryDto {
        ChannelDeliveryDto { person: person.into(), state, delivered_to: None, delivered_at: None, failure: None }
    }

    fn msg(id: i64, kind: MessageKind, body: &str) -> ChannelMessageDto {
        ChannelMessageDto {
            id,
            channel: "grants".into(),
            thread: 1,
            answers: None,
            from: "ada@example.com".into(),
            from_agent: "claude".into(),
            from_session: None,
            to: Some("bo@example.com".into()),
            to_session: None,
            kind,
            body: body.into(),
            at: at(),
            deliveries: vec![delivery("bo@example.com", ChannelDelivery::Waiting)],
        }
    }

    fn bound(person: &str, label: &str, purpose: &str) -> ChannelBindingDto {
        ChannelBindingDto {
            channel: "grants".into(),
            person: person.into(),
            session: format!("s-{label}"),
            label: Some(label.into()),
            purpose: purpose.into(),
            mode: BindingMode::Listen,
            at: at(),
        }
    }

    fn channel(bindings: Vec<ChannelBindingDto>) -> ChannelDto {
        ChannelDto {
            name: "grants".into(),
            purpose: "keep the grants schema in step across portal and scraper".into(),
            context: vec![
                ChannelContextDto { reference: "ABC-4".into(), title: Some("Preferences API".into()) },
                ChannelContextDto { reference: "repo scraper".into(), title: None },
            ],
            created_by: "ada@example.com".into(),
            at: at(),
            bindings,
        }
    }

    #[test]
    fn a_row_shows_who_to_whom_in_which_channel_and_cannot_drive_the_terminal() {
        let row = message_row(&msg(3, MessageKind::Ask, "Which table?\nsecond line"));
        assert_eq!(
            row,
            "#3 ask ada@example.com (claude) -> bo@example.com in #grants held\n    Which table?"
        );
        let mut to_all = msg(4, MessageKind::Note, "\u{1b}[2Jgone");
        to_all.to = None;
        to_all.deliveries = vec![
            delivery("bo@example.com", ChannelDelivery::Delivered),
            delivery("cy@example.com", ChannelDelivery::Waiting),
            delivery("dee@example.com", ChannelDelivery::Delivered),
        ];
        let row = message_row(&to_all);
        assert!(row.starts_with("#4 note ada@example.com (claude) -> #grants in #grants 2 delivered, 1 held"));
        assert!(!row.contains('\u{1b}'));
    }

    #[test]
    fn a_thread_says_whom_it_waits_on_and_lists_its_messages() {
        let t = ChannelThreadDto {
            thread: 1,
            channel: "grants".into(),
            messages: vec![msg(1, MessageKind::Ask, "Which table?")],
            waiting_on: vec!["bo@example.com".into()],
        };
        let text = thread_text(&t);
        assert!(text.starts_with("Thread #1 in #grants\nWaiting on bo@example.com"));
        assert!(text.contains("#1 ask ada@example.com (claude) -> bo@example.com · 2026-12-16 12:00 · held\nWhich table?"));
    }

    #[test]
    fn a_channel_shows_its_purpose_context_and_bound_agents() {
        let text = channel_text(&channel(vec![bound("bo@example.com", "bo", "own the schema")]));
        assert_eq!(
            text,
            "#grants: keep the grants schema in step across portal and scraper\n  context: ABC-4 Preferences API; repo \
             scraper\n  bo@example.com (bo) listen: own the schema"
        );
        assert!(channel_text(&channel(vec![])).ends_with("no agent is bound"));
    }

    #[test]
    fn binding_says_what_the_channel_is_for_who_else_is_bound_and_whether_the_bridge_runs() {
        let me = bound("ada@example.com", "ada", "sync the scraper side");
        let ch = channel(vec![me.clone(), bound("bo@example.com", "bo", "own the schema")]);
        let text = bound_text(&me, Some(&ch), true);
        assert!(text.starts_with("Bound to #grants (listen): sync the scraper side\nThe channel is for: keep the grants"));
        assert!(text.contains("\nContext: ABC-4 Preferences API; repo scraper\n"));
        assert!(text.contains("Questions to you and answers to what you ask wake this agent"));
        assert!(text.contains("Also bound:\n  bo@example.com (bo): own the schema"));
        assert!(!text.contains("ada@example.com (ada):"), "not yourself");
        assert!(text.contains("reeve channel send #grants --body"));
        assert!(!text.contains("No bridge"));
        let alone = bound_text(&me, Some(&channel(vec![me.clone()])), false);
        assert!(alone.contains("No one else's agent is bound to it yet."));
        assert!(alone.contains("No bridge runs for you on this machine"));
    }

    #[test]
    fn a_binding_row_shows_its_channel_mode_and_purpose_on_clean_lines() {
        let row = binding_row(&bound("bo@example.com", "bo", "own the schema\u{1b}[2J"));
        assert!(row.starts_with("#grants bo@example.com s-bo (bo) listen\n    own the schema"));
        assert!(!row.contains('\u{1b}'));
    }
}
