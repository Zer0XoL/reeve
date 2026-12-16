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

#[cfg(test)]
mod tests {
    use super::*;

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
