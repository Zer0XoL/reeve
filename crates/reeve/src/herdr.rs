//! The CLI's only door to herdr, the terminal workspace for coding agents (docs/agent-channel.md, kb/ADR-0034 R2).
//! herdr serves a local socket that speaks newline-delimited JSON: a request `{"id","method","params"}` gets one
//! answer `{"id","result"}` or `{"id","error":{"code","message"}}` and the connection closes, except
//! `events.subscribe`, which answers `subscription_started` and then streams `{"event","data"}` lines. The socket is
//! `HERDR_SOCKET_PATH` inside a herdr pane and `~/.config/herdr/herdr.sock` otherwise; a named herdr session has its
//! own, which `--herdr-socket` names.
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::sync::mpsc;

/// How long a request may take before herdr is taken to be gone. A prompt returns once herdr has sent it.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
/// The longest line read from herdr; a pane snapshot is a few kilobytes.
const MAX_LINE: u64 = 1 << 20;
/// Waits between reconnecting a subscription, as the event stream's.
const BACKOFF: [Duration; 5] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(5),
    Duration::from_secs(10),
    Duration::from_secs(30),
];

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum HerdrError {
    #[error("herdr is not reachable at {0}: {1}")]
    Unreachable(String, String),
    #[error("herdr refused: {0}")]
    Refused(String),
    #[error("herdr answered something unreadable: {0}")]
    Unreadable(String),
}

impl HerdrError {
    /// herdr no longer knows the pane or agent named: it closed or moved.
    pub fn agent_gone(&self) -> bool {
        matches!(self, HerdrError::Refused(why) if why.starts_with("agent_not_found") || why.starts_with("pane_not_found"))
    }
}

/// Where herdr's socket is: the one named, else the pane's, else the default session's.
pub fn socket_path(named: Option<&Path>) -> PathBuf {
    if let Some(p) = named {
        return p.to_path_buf();
    }
    if let Some(p) = std::env::var_os("HERDR_SOCKET_PATH") {
        return PathBuf::from(p);
    }
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    home.join(".config/herdr/herdr.sock")
}

/// One answer line read: the result, or herdr's own refusal.
pub fn parse_answer(line: &str) -> Result<serde_json::Value, HerdrError> {
    let v: serde_json::Value =
        serde_json::from_str(line).map_err(|e| HerdrError::Unreadable(e.to_string()))?;
    if let Some(err) = v.get("error") {
        let code = err["code"].as_str().unwrap_or("error");
        let message = err["message"].as_str().unwrap_or("");
        let mut why = format!("{code}: {message}");
        why.truncate(300);
        return Err(HerdrError::Refused(why));
    }
    v.get("result")
        .cloned()
        .ok_or_else(|| HerdrError::Unreadable("no result".into()))
}

fn unreachable(socket: &Path, e: impl ToString) -> HerdrError {
    HerdrError::Unreachable(socket.display().to_string(), e.to_string())
}

/// Opens the socket and sends one request. The connection stays whole: herdr ends a subscription when the client
/// closes its writing side.
async fn send(socket: &Path, body: serde_json::Value) -> Result<BufReader<UnixStream>, HerdrError> {
    let mut stream = UnixStream::connect(socket)
        .await
        .map_err(|e| unreachable(socket, e))?;
    stream
        .write_all(format!("{body}\n").as_bytes())
        .await
        .map_err(|e| unreachable(socket, e))?;
    Ok(BufReader::new(stream))
}

async fn read_line(reader: &mut BufReader<UnixStream>) -> Result<Option<String>, HerdrError> {
    let mut line = String::new();
    let n = (&mut *reader)
        .take(MAX_LINE)
        .read_line(&mut line)
        .await
        .map_err(|e| HerdrError::Unreadable(e.to_string()))?;
    Ok((n > 0).then_some(line))
}

/// One request, one answer.
pub async fn request(
    socket: &Path,
    method: &str,
    params: serde_json::Value,
) -> Result<serde_json::Value, HerdrError> {
    let call = async {
        let body = serde_json::json!({ "id": "reeve", "method": method, "params": params });
        let mut reader = send(socket, body).await?;
        match read_line(&mut reader).await? {
            Some(line) => parse_answer(&line),
            None => Err(HerdrError::Unreadable("closed without an answer".into())),
        }
    };
    tokio::time::timeout(REQUEST_TIMEOUT, call)
        .await
        .unwrap_or_else(|_| Err(unreachable(socket, "no answer")))
}

/// One agent herdr knows on this machine.
#[derive(Debug, Clone, PartialEq)]
pub struct Agent {
    pub pane: String,
    /// Its name in herdr, else its pane id.
    pub label: String,
    /// The kind (`claude`, `codex`, ...).
    pub kind: String,
    pub session: Option<String>,
    /// herdr's lifecycle word: idle, working, blocked, done or unknown.
    pub status: String,
}

/// One agent object as herdr describes it (in `agent.list`, `agent.get` and a `pane_updated` event); `None` for a
/// pane with no agent.
pub fn parse_agent(a: &serde_json::Value) -> Option<Agent> {
    let kind = a["agent"].as_str()?.to_string();
    let pane = a["pane_id"].as_str()?.to_string();
    Some(Agent {
        label: a["name"]
            .as_str()
            .filter(|n| !n.is_empty())
            .unwrap_or(&pane)
            .to_string(),
        kind,
        session: a["agent_session"]["value"].as_str().map(str::to_string),
        status: a["agent_status"].as_str().unwrap_or("unknown").to_string(),
        pane,
    })
}

/// `agent.list`'s result read; an unreadable entry is left out.
pub fn parse_agents(result: &serde_json::Value) -> Vec<Agent> {
    result["agents"]
        .as_array()
        .map(|agents| agents.iter().filter_map(parse_agent).collect())
        .unwrap_or_default()
}

pub async fn agents(socket: &Path) -> Result<Vec<Agent>, HerdrError> {
    Ok(parse_agents(
        &request(socket, "agent.list", serde_json::json!({})).await?,
    ))
}

/// The agent in `pane`, when it holds one.
pub async fn agent(socket: &Path, pane: &str) -> Result<Option<Agent>, HerdrError> {
    let result = request(socket, "agent.get", serde_json::json!({ "target": pane })).await?;
    Ok(parse_agent(&result["agent"]))
}

/// The calling pane's agent, when this runs inside herdr and the pane holds one with a session.
pub async fn here() -> Option<Agent> {
    if std::env::var("HERDR_ENV").ok().as_deref() != Some("1") {
        return None;
    }
    let pane = std::env::var("HERDR_PANE_ID").ok()?;
    let socket = socket_path(None);
    // A pane moved to another tab or workspace gets a new id; herdr still resolves the old one for panes, not agents.
    let current = request(&socket, "pane.get", serde_json::json!({ "pane_id": pane }))
        .await
        .ok()?;
    let pane = current["pane"]["pane_id"].as_str()?.to_string();
    agent(&socket, &pane)
        .await
        .ok()
        .flatten()
        .filter(|a| a.session.is_some())
}

/// Puts `text` in front of the agent in `pane` as its next prompt. herdr refuses an agent waiting at a dialog
/// (`agent_blocked`) before it sends anything.
pub async fn prompt(socket: &Path, pane: &str, text: &str) -> Result<(), HerdrError> {
    let params = serde_json::json!({ "target": pane, "text": text });
    request(socket, "agent.prompt", params).await.map(|_| ())
}

/// What the agent in `pane` shows in its input box, as herdr's detection rules for that agent kind read it
/// (`agent.explain`'s `prompt_box_body` region); `None` when herdr has no such region for the agent. Read on this
/// machine only, to see whether a person is typing there (R7).
pub async fn prompt_box(socket: &Path, pane: &str) -> Result<Option<String>, HerdrError> {
    let answer = request(socket, "agent.explain", serde_json::json!({ "target": pane })).await?;
    Ok(prompt_box_of(&answer))
}

fn prompt_box_of(answer: &serde_json::Value) -> Option<String> {
    answer["explain"]["evaluated_rules"]
        .as_array()?
        .iter()
        .find(|r| r["region"] == "prompt_box_body")
        .and_then(|r| r["evidence"]["region_preview"].as_str())
        .map(str::to_string)
}

/// Whether an input box holds text someone typed: anything beyond the prompt mark (`❯`, `›`, `>`) and blanks.
pub fn holds_typed_text(body: &str) -> bool {
    body.lines().any(|l| {
        !l.trim_start()
            .trim_start_matches(|c: char| !c.is_alphanumeric() && !c.is_whitespace() && !"\"'([{".contains(c))
            .trim()
            .is_empty()
    })
}

/// A herdr notification for the person at this machine.
pub async fn notify(socket: &Path, title: &str, body: &str) -> Result<(), HerdrError> {
    let params = serde_json::json!({ "title": title, "body": body, "sound": "request" });
    request(socket, "notification.show", params).await.map(|_| ())
}

/// What a subscription line says about agents.
#[derive(Debug, Clone, PartialEq)]
pub enum PaneEvent {
    /// The subscription is live; whatever happened before it is unknown.
    Started,
    /// A pane's agent as it is now (a pane without one is `None`).
    Updated { pane: String, agent: Option<Agent> },
    Closed { pane: String },
    /// A line about something else.
    Other,
}

/// One subscription line read.
pub fn parse_event(line: &str) -> Result<PaneEvent, HerdrError> {
    let v: serde_json::Value =
        serde_json::from_str(line).map_err(|e| HerdrError::Unreadable(e.to_string()))?;
    if v.get("error").is_some() {
        return parse_answer(line).map(|_| PaneEvent::Other);
    }
    if v["result"]["type"] == "subscription_started" {
        return Ok(PaneEvent::Started);
    }
    let pane = |d: &serde_json::Value| d["pane_id"].as_str().map(str::to_string);
    Ok(match v["event"].as_str() {
        Some("pane_updated" | "pane_agent_detected" | "pane_created") => {
            let p = &v["data"]["pane"];
            match pane(p) {
                Some(id) => PaneEvent::Updated {
                    pane: id,
                    agent: parse_agent(p),
                },
                None => PaneEvent::Other,
            }
        }
        Some("pane_closed" | "pane_exited") => {
            match pane(&v["data"]).or_else(|| pane(&v["data"]["pane"])) {
                Some(id) => PaneEvent::Closed { pane: id },
                None => PaneEvent::Other,
            }
        }
        _ => PaneEvent::Other,
    })
}

/// Subscribes to pane changes until `events` is dropped, reconnecting with backoff. Each connection starts with
/// `Started`, so the receiver knows to read the whole state again.
pub fn subscribe(socket: PathBuf, events: mpsc::Sender<PaneEvent>) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut attempt = 0usize;
        loop {
            let ended = follow(&socket, &events, &mut attempt).await;
            if events.is_closed() {
                return;
            }
            if let Err(e) = ended {
                crate::terminal::err(&format!("herdr: {e}; reconnecting"));
            }
            tokio::time::sleep(BACKOFF[attempt.min(BACKOFF.len() - 1)]).await;
            attempt += 1;
        }
    })
}

async fn follow(
    socket: &Path,
    events: &mpsc::Sender<PaneEvent>,
    attempt: &mut usize,
) -> Result<(), HerdrError> {
    let kinds = [
        "pane.created",
        "pane.updated",
        "pane.agent_detected",
        "pane.closed",
        "pane.exited",
    ];
    let subscriptions: Vec<_> = kinds
        .iter()
        .map(|k| serde_json::json!({ "type": k }))
        .collect();
    let body = serde_json::json!({
        "id": "reeve-bridge",
        "method": "events.subscribe",
        "params": { "subscriptions": subscriptions },
    });
    let mut reader = send(socket, body).await?;
    while let Some(line) = read_line(&mut reader).await? {
        let event = parse_event(&line)?;
        if event == PaneEvent::Started {
            *attempt = 0;
        }
        if event != PaneEvent::Other && events.send(event).await.is_err() {
            return Ok(());
        }
    }
    Err(unreachable(socket, "the subscription ended"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_socket_is_the_named_one_else_the_panes_else_the_default() {
        assert_eq!(
            socket_path(Some(Path::new("/tmp/h.sock"))),
            PathBuf::from("/tmp/h.sock")
        );
        assert!(socket_path(None).ends_with("herdr.sock"));
    }

    #[test]
    fn an_answer_is_its_result_or_herdrs_refusal() {
        assert_eq!(
            parse_answer(r#"{"id":"1","result":{"type":"pong"}}"#).unwrap()["type"],
            "pong"
        );
        assert_eq!(
            parse_answer(
                r#"{"id":"","error":{"code":"agent_blocked","message":"waiting at a dialog"}}"#
            ),
            Err(HerdrError::Refused(
                "agent_blocked: waiting at a dialog".into()
            ))
        );
        assert!(matches!(
            parse_answer("nope"),
            Err(HerdrError::Unreadable(_))
        ));
    }

    #[test]
    fn agents_are_read_with_their_session_and_status_and_named_by_pane_without_a_name() {
        let result = serde_json::json!({"agents":[
            {"agent":"claude","name":null,"pane_id":"w5:p1","agent_status":"done","agent_session":{"value":"s1"}},
            {"agent":"codex","name":"reviewer","pane_id":"w2:p3","agent_status":"working"},
            {"pane_id":"w9:p9"}
        ],"type":"agent_list"});
        let agents = parse_agents(&result);
        assert_eq!(agents.len(), 2);
        assert_eq!(
            agents[0],
            Agent {
                pane: "w5:p1".into(),
                label: "w5:p1".into(),
                kind: "claude".into(),
                session: Some("s1".into()),
                status: "done".into()
            }
        );
        assert_eq!(
            (agents[1].label.as_str(), agents[1].session.as_deref()),
            ("reviewer", None)
        );
    }

    #[test]
    fn an_input_box_with_only_its_prompt_mark_is_empty() {
        assert!(!holds_typed_text("❯\n"));
        assert!(!holds_typed_text("  ›  \n\n"));
        assert!(!holds_typed_text(""));
        assert!(holds_typed_text("❯ ja sökande först\n"));
        assert!(holds_typed_text("❯\n  second line typed\n"));
        assert!(holds_typed_text("> \"quoted\""));
        let explain = serde_json::json!({ "explain": { "evaluated_rules": [
            { "region": "osc_title", "evidence": { "region_preview": "✳ title" } },
            { "region": "prompt_box_body", "evidence": { "region_preview": "❯ half a sentence" } }
        ] } });
        assert_eq!(prompt_box_of(&explain).as_deref(), Some("❯ half a sentence"));
        assert_eq!(prompt_box_of(&serde_json::json!({ "explain": { "evaluated_rules": [] } })), None);
    }

    #[test]
    fn subscription_lines_become_pane_events() {
        assert_eq!(
            parse_event(r#"{"id":"reeve-bridge","result":{"type":"subscription_started"}}"#),
            Ok(PaneEvent::Started)
        );
        let updated = r#"{"event":"pane_updated","data":{"pane":{"pane_id":"w1:p1","agent":"claude","agent_status":"idle","agent_session":{"value":"s1"}}}}"#;
        match parse_event(updated).unwrap() {
            PaneEvent::Updated {
                pane,
                agent: Some(a),
            } => assert_eq!(
                (pane.as_str(), a.status.as_str(), a.session.as_deref()),
                ("w1:p1", "idle", Some("s1"))
            ),
            other => panic!("{other:?}"),
        }
        let shell = r#"{"event":"pane_updated","data":{"pane":{"pane_id":"w1:p2","agent":null}}}"#;
        assert_eq!(
            parse_event(shell),
            Ok(PaneEvent::Updated {
                pane: "w1:p2".into(),
                agent: None
            })
        );
        assert_eq!(
            parse_event(r#"{"event":"pane_closed","data":{"pane_id":"w1:p1"}}"#),
            Ok(PaneEvent::Closed {
                pane: "w1:p1".into()
            })
        );
        assert_eq!(
            parse_event(r#"{"event":"tab_renamed","data":{}}"#),
            Ok(PaneEvent::Other)
        );
        assert!(matches!(
            parse_event(r#"{"id":"","error":{"code":"invalid_request","message":"bad"}}"#),
            Err(HerdrError::Refused(_))
        ));
    }

    /// The socket protocol against a real herdr, when this runs inside one: herdr answers `agent.list`.
    #[tokio::test]
    #[ignore = "needs a running herdr"]
    async fn live_herdr_lists_its_agents() {
        let agents = agents(&socket_path(None)).await.expect("herdr answers");
        assert!(agents.iter().all(|a| !a.pane.is_empty()));
    }

    /// The subscription against a real herdr: it starts, and the task ends when the receiver is dropped.
    #[tokio::test]
    #[ignore = "needs a running herdr"]
    async fn live_herdr_subscription_starts() {
        let (tx, mut rx) = mpsc::channel(16);
        let task = subscribe(socket_path(None), tx);
        let first = tokio::time::timeout(Duration::from_secs(5), rx.recv()).await;
        assert_eq!(first.expect("an event within 5 s"), Some(PaneEvent::Started));
        // A subscription that ended would reconnect after a second and start again.
        let later = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                match rx.recv().await {
                    Some(PaneEvent::Started) | None => return,
                    Some(_) => {}
                }
            }
        })
        .await;
        assert!(later.is_err(), "the subscription ended and started again");
        drop(rx);
        task.abort();
    }
}
