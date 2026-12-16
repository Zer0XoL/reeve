//! The CLI's only door to herdr, the terminal workspace for coding agents (docs/agent-channel.md): which agent session
//! the calling pane holds. Runs the `herdr` binary that herdr itself puts in every pane it manages; outside herdr
//! nothing here does anything.
use std::process::Command;

/// The calling pane's agent: herdr's label for it and its session id.
#[derive(Debug, Clone, PartialEq)]
pub struct Here {
    /// The agent's name in herdr when it has one, else its kind (`claude`, `codex`, ...).
    pub label: String,
    pub session: String,
}

/// What `herdr agent get <pane>` printed, read: `None` when the pane holds no agent with a session.
pub fn parse_agent(json: &str) -> Option<Here> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let agent = &v["result"]["agent"];
    let session = agent["agent_session"]["value"].as_str()?.to_string();
    let label = agent["name"]
        .as_str()
        .filter(|n| !n.is_empty())
        .or_else(|| agent["agent"].as_str())?
        .to_string();
    Some(Here { label, session })
}

/// The calling pane's agent, when this runs inside herdr and the pane holds one.
pub fn here() -> Option<Here> {
    if std::env::var("HERDR_ENV").ok().as_deref() != Some("1") {
        return None;
    }
    let pane = std::env::var("HERDR_PANE_ID").ok()?;
    let bin = std::env::var("HERDR_BIN_PATH").unwrap_or_else(|_| "herdr".into());
    let out = Command::new(bin).args(["agent", "get", &pane]).output().ok()?;
    out.status
        .success()
        .then(|| parse_agent(&String::from_utf8_lossy(&out.stdout)))
        .flatten()
}

/// One agent herdr knows on this machine.
#[derive(Debug, Clone, PartialEq)]
pub struct Agent {
    pub pane: String,
    /// Its name in herdr, else its pane id: what presence calls it.
    pub label: String,
    /// The kind (`claude`, `codex`, ...).
    pub kind: String,
    pub session: Option<String>,
    /// herdr's lifecycle word: idle, working, blocked, done or unknown.
    pub status: String,
}

/// What `herdr agent list` printed, read; an unreadable answer is no agents.
pub fn parse_agents(json: &str) -> Vec<Agent> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(json) else {
        return Vec::new();
    };
    v["result"]["agents"]
        .as_array()
        .map(|agents| {
            agents
                .iter()
                .filter_map(|a| {
                    let pane = a["pane_id"].as_str()?.to_string();
                    Some(Agent {
                        label: a["name"].as_str().filter(|n| !n.is_empty()).unwrap_or(&pane).to_string(),
                        kind: a["agent"].as_str().unwrap_or("unknown").to_string(),
                        session: a["agent_session"]["value"].as_str().map(str::to_string),
                        status: a["agent_status"].as_str().unwrap_or("unknown").to_string(),
                        pane,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn bin() -> String {
    std::env::var("HERDR_BIN_PATH").unwrap_or_else(|_| "herdr".into())
}

/// The agents on this machine; none when herdr does not answer.
pub fn agents() -> Vec<Agent> {
    match Command::new(bin()).args(["agent", "list"]).output() {
        Ok(out) if out.status.success() => parse_agents(&String::from_utf8_lossy(&out.stdout)),
        _ => Vec::new(),
    }
}

/// Puts `text` in front of the agent in `pane` as its next prompt. herdr refuses an agent waiting at a dialog
/// (`agent_blocked`) before sending anything. Answers why it failed.
pub fn prompt(pane: &str, text: &str) -> Result<(), String> {
    let out = Command::new(bin())
        .args(["agent", "prompt", pane, text])
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        let mut why = String::from_utf8_lossy(&out.stderr).trim().to_string();
        why.truncate(300);
        Err(if why.is_empty() { "herdr refused the prompt".into() } else { why })
    }
}

/// A herdr notification for the person at this machine; best effort.
pub fn notify(title: &str, body: &str) {
    let _ = Command::new(bin())
        .args(["notification", "show", title, "--body", body, "--sound", "request"])
        .output();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agents_are_read_with_their_session_and_status_and_named_by_pane_without_a_name() {
        let json = r#"{"result":{"agents":[
            {"agent":"claude","name":null,"pane_id":"w5:p1","agent_status":"done","agent_session":{"value":"s1"}},
            {"agent":"codex","name":"reviewer","pane_id":"w2:p3","agent_status":"working"},
            {"agent":"claude"}
        ],"type":"agent_list"}}"#;
        let agents = parse_agents(json);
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
        assert_eq!((agents[1].label.as_str(), agents[1].session.as_deref()), ("reviewer", None));
        assert!(parse_agents("nope").is_empty());
    }

    #[test]
    fn the_agent_is_read_by_name_or_kind_and_needs_a_session() {
        let named = r#"{"result":{"agent":{"agent":"claude","name":"reeve-channel","agent_session":{"value":"9251af16"}},"type":"agent"}}"#;
        assert_eq!(
            parse_agent(named),
            Some(Here { label: "reeve-channel".into(), session: "9251af16".into() })
        );
        let unnamed = r#"{"result":{"agent":{"agent":"codex","agent_session":{"value":"s1"}}}}"#;
        assert_eq!(parse_agent(unnamed).unwrap().label, "codex");
        assert_eq!(parse_agent(r#"{"result":{"agent":{"agent":"claude"}}}"#), None);
        assert_eq!(parse_agent("not json"), None);
    }
}
