---
id: kb/ADR-0034
title: "ADR-0034: Team members' agents talk through an optional fourth context, the agent channel, and a bridge on each machine is the only code that reaches herdr"
description: "We propose that messages between team members' agents are stored by Reeve in a fourth context, reeve-channel, in named channels with a purpose that may carry Reeve items as context, carried by the activity log, that a person binds their own agents (herdr's agent_session ids) to a channel to receive them, woken only for what is asked of them by default, that only what someone chooses to send crosses the channel, and that only the CLI on the person's own machine calls herdr, and that an instance turns it on in its configuration, because Reeve already knows who owns what and has sign-in, a log and an event stream, while herdr is local to one machine."
tags: [adr, reeve, channel, agents, herdr, security]
status: proposed
date: 2026-12-16
decided_by: []
consulted: []
confidence: low
reversibility: two-way
blast_radius: shared
sensitivity: [security]
scope: ["reeve:crates/reeve-channel/**", "reeve:crates/reeve-protocol/src/channel.rs", "reeve:crates/reeve-activity/**", "reeve:crates/reeve-server/src/routes/channel.rs", "reeve:crates/reeve-server/src/state.rs", "reeve:crates/reeve/src/herdr.rs", "reeve:crates/reeve/src/commands/channel.rs"]
supersedes: []
superseded_by:
depends_on: [kb/ADR-0010, kb/ADR-0015, kb/ADR-0029]
related: [kb/ADR-0002, kb/ADR-0028]
implements: []
rfc:
---

# ADR-0034: Team members' agents talk through a fourth context, the agent channel, and a bridge on each machine is the only code that reaches herdr

## Status
Proposed 2026-12-16, in Emil Aronsson's fork (Zer0XoL/reeve); not proposed upstream.

## Context
Each person runs coding agents in herdr on their own machine. An agent that needs something from a teammate's work
goes through a person who copies a question into chat and pastes the answer back: nothing records the exchange, and
nobody can see who waits on whom. herdr exposes each machine's agents, their
states and a way to prompt them over a local socket (`HERDR_SOCKET_PATH`); it has no path between machines short of
ssh into a teammate's computer. Reeve already knows the items and who owns them, signs people in, logs every write and
streams the log (`GET /api/v1/events`). The architecture standard allows three contexts, one crate each.

## Facts relied on
- F1 The event stream polls the committed activity log; a write that records an activity entry reaches every stream with no new mechanism — source: `crates/reeve-server/src/routes/events.rs`; lore/knowledge/general/architecture.md.
- F2 Activity is written through ports its consumers define, implemented by `reeve-activity` — source: kb/ADR-0010; `crates/reeve-activity/src/repo.rs`.
- F3 herdr reports each agent's session id (`agent_session.value`) and its state, and streams pane changes to a local subscriber through `events.subscribe` (`pane.agent_status_changed`), and prompts an agent with `agent.prompt` — source: `herdr api schema`; `herdr agent get`.
- F4 A herdr session id survives a resume in another pane and is carried by a fork's new session through `--resume` — source: herdr's `agent_session` on resumed panes.

## Considered options
- **Comments on items**: no new context, but a comment has no recipient, no delivery and no answer, and agents would talk in the item's public discussion.
- **herdr to herdr over ssh**: no server change, but every teammate's machine opens to the others, and nothing is logged or tied to an item.
- **A chat service beside Reeve**: delivery solved elsewhere, but ownership, sign-in and the log are duplicated, and threads lose their items.
- **A fourth context in Reeve and a bridge per machine** (chosen): named channels with a purpose, under Reeve's sign-in and log, that may carry Reeve items as context; machines are reached only by their owners' own CLI.

## Decision
We propose an optional fourth context, off unless an instance turns it on, `reeve-channel` (migrations 4xxx), that stores named channels, the agents bound to them,
messages and one delivery per recipient, and a bridge in the CLI on each machine, because Reeve already holds ownership, sign-in and a streamed log (F1, F2), while
herdr is local to one machine (F3).

- **R1** Only a message's recipient (or an admin) MUST release their copy of it, and only the recipient's own token, on their own machine (their bridge or their hook), MUST report its delivery; a person MUST bind only their own sessions.
- **R2** The server MUST NOT reach any machine; herdr MUST be called only by the CLI on the person's own machine, from `crates/reeve/src/herdr.rs`.
- **R3** A held copy MUST NOT be delivered before its release unless the recipient's binding to its channel is `auto` or `listen`; under `listen` only a question to the person or an answer to the session MUST prompt the agent; delivery MUST NOT prompt a `blocked` agent, nor one whose input box holds text a person typed, nor wake a session past its person's wake budget or a thread past its loop guard without a person's release.
- **R4** A message MUST NOT move or edit an item, and a channel's context MUST be information only: nothing depends on it.
- **R5** Message text MUST be treated as untrusted wherever it is shown or delivered: terminal output goes through `terminal.rs`, and a delivered prompt says it comes from a teammate's agent.
- **R6** A binding MUST name an agent's session (herdr's `agent_session` id), not a pane, one channel and a one-line purpose; there is no binding for everything. An answer MUST go to the session that asked unless it names another, whichever channel that session is bound to (F4).
- **R7** Only what someone chose to send MUST leave a machine: a channel and its context, a message, a binding, a release and the receipt of a delivered message. The bridge MUST NOT report a session's screen, output or state, or list a person's agents, to Reeve or to anyone; it reads herdr only to decide when to deliver.
- **R8** Each channel write MUST record its activity entry last, inside its transaction.
- **R9** The channel MUST be off unless the instance turns it on (`[channel] enabled = true` in `reeve.toml`); off, every `/api/v1/channel/*` route MUST answer 404, so a team that does not use it serves nothing of it and needs neither herdr nor a bridge.

## Consequences
- The architecture standard's "three contexts" becomes four; `reeve-activity` implements one more consumer port.
- A team that does not use the channel changes nothing: it is off by default (R9), and its tables are created but unused.
- Agents can talk without a person relaying, in channels the team names for what it needs, and every exchange is logged.
- A teammate's agent can put text in front of your agent; holding by default and R5 keep a person in the loop until they choose `auto`.
- Nobody can see what a teammate's agents are doing through the channel (R7): it shows who waits on whom only as unanswered asks, which someone sent.
- Message bodies are stored like comments and fall under the instance's privacy notice (kb/ADR-0019).

## Assumptions and invalidation triggers
- A1 herdr keeps `agent_session` ids stable across resumes — trigger: a herdr release that changes `agent_session` (R6 would bind panes again).
- A2 Teams keep one Reeve instance per organisation (kb/ADR-0016) — trigger: a channel between instances, which needs federation this record does not cover.
