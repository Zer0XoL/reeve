pub mod apply;
pub mod attachment;
pub mod auth;
pub mod comment;
pub mod decision;
pub mod epic;
pub mod export;
pub mod goal;
pub mod import;
pub mod initiative;
pub mod link;
pub mod search;
pub mod sprint;
pub mod story;
pub mod template;
pub mod update;
pub mod war_room;
pub mod bridge;
pub mod channel;
use crate::client::{Client, Outcome};
use crate::glyphs::Level;
use clap::Subcommand;
use reeve_protocol::{ErrorCode, ItemRefDto, Key, MarkUrgent, PromiseShortcut, UrgentMarkDto};
use serde::Serialize;
use serde::de::DeserializeOwned;

/// Whether `reeve initiative create` and `reeve epic create` ask the server for the level's default brief template
/// (`default_template: true`): only when the person named nothing, that is no brief flag, no --template and no
/// --no-template. A brief flag counts whatever it holds, so `--brief ""` is a brief given and starts empty.
/// --no-template sends nothing: a create that asks for no template gets none. Written once, for both levels.
pub fn asks_for_default(
    brief: &Option<String>,
    template: &Option<String>,
    no_template: bool,
) -> bool {
    brief.is_none() && template.is_none() && !no_template
}

/// A text argument (a brief, a description) given inline, or read from a file whose contents are sent unchanged, so no
/// shell quoting stands between an agent's Markdown and the server; the path `-` reads stdin. Clap keeps the two
/// exclusive.
pub fn text_arg(
    inline: Option<String>,
    file: Option<std::path::PathBuf>,
) -> anyhow::Result<Option<String>> {
    use anyhow::Context;
    use std::io::Read;
    match file {
        None => Ok(inline),
        Some(p) if p.as_os_str() == "-" => {
            let mut s = String::new();
            std::io::stdin()
                .read_to_string(&mut s)
                .context("reading stdin")?;
            Ok(Some(s))
        }
        Some(p) => std::fs::read_to_string(&p)
            .with_context(|| format!("reading {}", p.display()))
            .map(Some),
    }
}

#[derive(Subcommand)]
pub enum Cmd {
    /// Configure and inspect the server connection.
    #[command(subcommand)]
    Auth(auth::Auth),
    /// Initiatives: the largest planning unit (key prefix per instance).
    #[command(subcommand)]
    Initiative(initiative::Initiative),
    /// Epics group stories and belong to an initiative.
    #[command(subcommand)]
    Epic(epic::Epic),
    /// Stories, bugs and chores: create, list, move through delivery, read context.
    #[command(subcommand)]
    Story(story::Story),
    /// Required decisions that gate stories until a record is accepted.
    #[command(subcommand)]
    Decision(decision::Decision),
    /// Sprints: time boxes holding the team's goals; work counts in the sprint it was completed in.
    #[command(subcommand)]
    Sprint(sprint::Sprint),
    /// Team goals in a sprint: add, edit, link work, record or suggest confidence.
    #[command(subcommand)]
    Goal(goal::Goal),
    /// Item links and web links: say that an item follows, duplicates or relates to another, or attach a titled
    /// URL to it (informational, never a gate).
    #[command(subcommand)]
    Link(link::Link),
    /// Brief templates: the named Markdown texts a new initiative's or epic's brief can start from. Everyone
    /// lists and reads them; admins create, edit, remove and mark the default.
    #[command(subcommand)]
    Template(template::Template),
    /// Comments on stories and decisions.
    #[command(subcommand)]
    Comment(comment::Comment),
    /// Attachments (screenshots) on initiatives, epics and stories: download one to a file.
    #[command(subcommand)]
    Attachment(attachment::Attachment),
    // No doc comment here: one on the variant would replace the `Apply` struct's, which is this command's help.
    Apply(apply::Apply),
    /// Find items by text in their title, brief, description or Jira reference.
    Search(search::Search),
    /// Write the whole instance as one JSON document (admins with an interactive token only).
    Export(export::Export),
    /// Import from another tracker (admins with an interactive token only). Rehearses unless --apply.
    #[command(subcommand)]
    Import(import::Import),
    /// The war room: every urgent mark, fresh, stale and on done stories.
    #[command(subcommand)]
    WarRoom(war_room::WarRoom),
    /// The agent channel: messages between team members' agents about items, bindings of your agent sessions.
    #[command(subcommand)]
    Channel(channel::Channel),
    /// The terminal board for your own work (uses your `reeve auth login`, never REEVE_TOKEN).
    Tui,
    /// Replace this executable with the build the server offers (older or newer), verified by SHA-256. Run it between
    /// commands.
    Update(update::Update),
}

pub async fn run(cmd: Cmd, json: bool) -> anyhow::Result<i32> {
    match cmd {
        Cmd::Auth(a) => auth::run(a, json).await,
        // The TUI resolves its own credential (kb/ADR-0011 R7), so it branches before `resolve()`.
        Cmd::Tui if json => {
            crate::terminal::err("error: --json is not supported by `reeve tui`");
            Ok(1)
        }
        Cmd::Tui => Ok(crate::tui::main().await),
        Cmd::Update(u) => update::run(u, json).await,
        other => {
            let r = crate::config::resolve()?;
            let c = Client::new(r.url, r.token);
            match other {
                Cmd::Initiative(x) => initiative::run(&c, x, json).await,
                Cmd::Epic(x) => epic::run(&c, x, json).await,
                Cmd::Story(x) => story::run(&c, x, json).await,
                Cmd::Decision(x) => decision::run(&c, x, json).await,
                Cmd::Sprint(x) => sprint::run(&c, x, json).await,
                Cmd::Goal(x) => goal::run(&c, x, json).await,
                Cmd::Link(x) => link::run(&c, x, json).await,
                Cmd::Template(x) => template::run(&c, x, json).await,
                Cmd::Comment(x) => comment::run(&c, x, json).await,
                Cmd::Attachment(x) => attachment::run(&c, x, json).await,
                Cmd::Apply(x) => apply::run(&c, x, json).await,
                Cmd::Search(x) => search::run(&c, x, json).await,
                Cmd::Export(x) => export::run(&c, x, json).await,
                Cmd::Import(x) => import::run(&c, x, json).await,
                Cmd::WarRoom(x) => war_room::run(&c, x, json).await,
                Cmd::Channel(x) => channel::run(&c, x, json).await,
                Cmd::Auth(_) | Cmd::Tui | Cmd::Update(_) => unreachable!(),
            }
        }
    }
}

/// The caller's email, from `GET /me`. Any other answer comes back as the server's outcome (never `Ok`), for the caller
/// to `finish` with: a refused caller (`unauthenticated`, `forbidden`) then exits 2 like every other command.
pub async fn whoami(c: &Client) -> anyhow::Result<Result<String, Outcome<()>>> {
    Ok(match c.get::<reeve_protocol::Me>("/me").await? {
        Outcome::Ok(me) => Ok(me.email),
        Outcome::Refused {
            reasons,
            overridable,
        } => Err(Outcome::Refused {
            reasons,
            overridable,
        }),
        Outcome::Error {
            code,
            message,
            envelope,
            retry_after,
            current,
        } => Err(Outcome::Error {
            code,
            message,
            envelope,
            retry_after,
            current,
        }),
    })
}

/// What `urgent` reads of an initiative, epic or story: its level and key, its own mark and its urgent sources.
pub struct UrgentView<'a> {
    pub level: Level,
    pub key: &'a Key,
    pub own: Option<&'a UrgentMarkDto>,
    pub sources: &'a [ItemRefDto],
}

/// `urgent` for all three levels, on the item at `item` (`/{initiatives|epics|stories}/{key}`), read through `view`:
/// `--clear` is a bodiless DELETE of its `/urgent` route and prints one fixed line; otherwise a POST prints the mark
/// line then the urgent lines (`render::urgent_answer`). The reason is trimmed and a blank one is `null`, as the web
/// sends it; with no `--reason` at all the item is read first and its own mark's reason resent, so marking again keeps
/// it, as the TUI and the web do. A read that is not Ok is the outcome and nothing is posted. No version is sent either
/// way.
pub async fn urgent<T: Serialize + DeserializeOwned>(
    c: &Client,
    item: String,
    reason: Option<String>,
    clear: bool,
    json: bool,
    view: impl Fn(&T) -> UrgentView<'_>,
) -> anyhow::Result<i32> {
    let path = format!("{item}/urgent");
    if clear {
        return Ok(finish(c.delete::<T>(&path).await?, json, |v| {
            format!("urgent mark cleared on {}", view(v).key)
        }));
    }
    let reason = match reason {
        Some(r) => Some(r),
        None => match c.get::<T>(&item).await? {
            Outcome::Ok(v) => view(&v).own.and_then(|m| m.reason.clone()),
            other => return Ok(finish(other, json, |_| String::new())),
        },
    };
    let reason = reason
        .map(|r| r.trim().to_string())
        .filter(|r| !r.is_empty());
    let body = serde_json::to_value(MarkUrgent { reason })?;
    let out = c.post::<T>(&path, body).await?;
    Ok(finish(out, json, |v| {
        let u = view(v);
        crate::render::urgent_answer(u.level, u.key, u.own, u.sources)
    }))
}

/// `--on`: a sprint shortcut (`this-sprint`, `next-sprint`) or a calendar date (`YYYY-MM-DD`). Anything else is a usage
/// error, so it never reaches the server.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PromiseOn {
    Shortcut(PromiseShortcut),
    Date(chrono::NaiveDate),
}

/// The arguments of `story promise` and `epic promise`: one of `--on`, `--to` or `--clear` at least, and `--clear`
/// alone.
#[derive(clap::Args)]
#[group(required = true, multiple = true)]
pub struct PromiseArgs {
    /// The date: `this-sprint` or `next-sprint` (the sprint's planned end, kept as it is when saved) or YYYY-MM-DD.
    /// Left out, only the recipient of the current promise changes.
    #[arg(long, value_parser = parse_promise_on, value_name = "this-sprint|next-sprint|YYYY-MM-DD")]
    pub on: Option<PromiseOn>,
    /// Who it is promised to; left out, the current recipient is kept; --to '' clears it.
    #[arg(long)]
    pub to: Option<String>,
    /// Remove the promise (clearing none changes nothing).
    #[arg(long, conflicts_with_all = ["on", "to"])]
    pub clear: bool,
}

/// Clap's parser for `--on`.
pub fn parse_promise_on(s: &str) -> Result<PromiseOn, String> {
    match s {
        "this-sprint" => Ok(PromiseOn::Shortcut(PromiseShortcut::ThisSprint)),
        "next-sprint" => Ok(PromiseOn::Shortcut(PromiseShortcut::NextSprint)),
        // Exactly YYYY-MM-DD: chrono alone would also take `2026-1-5`.
        _ if s.len() == 10
            && s.bytes().enumerate().all(|(i, b)| match i {
                4 | 7 => b == b'-',
                _ => b.is_ascii_digit(),
            }) =>
        {
            chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d")
                .map(PromiseOn::Date)
                .map_err(|_| format!("`{s}` is not a calendar date"))
        }
        _ => Err(format!(
            "`{s}` is neither this-sprint, next-sprint nor a date (YYYY-MM-DD)"
        )),
    }
}

/// `promise` for stories and epics, on the item at `item` (`/{epics|stories}/{key}`): `--clear` sends a bodiless DELETE
/// of its `/promise` route and prints `cleared` of its answer (whether it cleared, and the item after); otherwise a POST
/// of only the fields given (a missing `to` keeps the recipient, `""` clears it; the server refuses unknown fields)
/// prints `answer`. No version is sent, and nothing about the promise is computed here: the answer shows the server's
/// values.
pub async fn promise<T: Serialize + DeserializeOwned, C: Serialize + DeserializeOwned>(
    c: &Client,
    item: String,
    PromiseArgs { on, to, clear }: PromiseArgs,
    json: bool,
    cleared: impl Fn(&C) -> String,
    answer: impl Fn(&T) -> String,
) -> anyhow::Result<i32> {
    let path = format!("{item}/promise");
    if clear {
        return Ok(finish(c.delete::<C>(&path).await?, json, cleared));
    }
    let mut body = serde_json::Map::new();
    match on {
        Some(PromiseOn::Shortcut(s)) => {
            body.insert("shortcut".into(), serde_json::to_value(s)?);
        }
        Some(PromiseOn::Date(d)) => {
            body.insert("on".into(), serde_json::to_value(d)?);
        }
        None => {}
    }
    if let Some(t) = to {
        body.insert("to".into(), t.into());
    }
    Ok(finish(
        c.post::<T>(&path, serde_json::Value::Object(body)).await?,
        json,
        answer,
    ))
}

/// Print an outcome and return the exit code. JSON mode prints the whole envelope, exactly; text mode renders, and
/// what it renders passes the guard (`terminal::out`, `terminal::err`). An answer on standard output, text or envelope,
/// that cannot be written (other than to a reader that went away) makes the status 1 (`terminal::status`).
pub fn finish<T: Serialize>(out: Outcome<T>, json: bool, render: impl Fn(&T) -> String) -> i32 {
    use crate::terminal;
    let written = match &out {
        Outcome::Ok(v) => {
            if json {
                terminal::exact(&serde_json::json!({"outcome":"ok","value":v}).to_string())
            } else {
                terminal::out(&render(v))
            }
        }
        Outcome::Refused {
            reasons,
            overridable,
        } => {
            if json {
                terminal::exact(
                    &serde_json::json!({"outcome":"refused","reasons":reasons,"overridable":overridable})
                        .to_string(),
                )
            } else {
                terminal::err(&format!("refused:\n{}", crate::render::reasons(reasons)));
                Ok(())
            }
        }
        Outcome::Error {
            code,
            message,
            retry_after,
            current,
            ..
        } => {
            if json {
                let mut v = serde_json::json!({"outcome":"error","code":code,"message":message});
                if let Some(s) = retry_after {
                    v["retry_after_secs"] = (*s).into();
                }
                // A conflict carries the version to re-read from, exactly as the server sent it (-1 included).
                if let Some(c) = current {
                    v["current"] = (*c).into();
                }
                terminal::exact(&v.to_string())
            } else {
                // The message is long text: its further lines continue two spaces in, clear of a line's start.
                terminal::err(&format!(
                    "error ({code:?}): {}",
                    crate::render::continued(message, "  ")
                ));
                if let (ErrorCode::Conflict, Some(c)) = (code, current)
                    && *c >= 0
                {
                    terminal::err(&format!("current version: {c}"))
                }
                Ok(())
            }
        }
    };
    terminal::status(written, out.exit_code())
}

#[cfg(test)]
mod tests {
    use super::asks_for_default;

    #[test]
    fn the_default_template_is_asked_for_only_when_nothing_was_named() {
        let some = |s: &str| Some(s.to_string());
        // Nothing named: ask.
        assert!(asks_for_default(&None, &None, false));
        // A brief given, an empty one included: it is the brief.
        assert!(!asks_for_default(&some("Mine"), &None, false));
        assert!(!asks_for_default(&some(""), &None, false));
        // A template named: the server is asked for that one, not for the default.
        assert!(!asks_for_default(&None, &some("Scenario"), false));
        // --no-template: ask for none.
        assert!(!asks_for_default(&None, &None, true));
    }
}
