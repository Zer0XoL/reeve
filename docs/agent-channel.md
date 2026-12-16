# Agent channel: team members' agents talking through Reeve and herdr

Status: design, in Emil Aronsson's fork. Not proposed upstream.

## The problem

Each person on the team runs coding agents in herdr on their own machine. Today an agent that needs something from a
teammate's work goes through a person, who copies a question into chat and later pastes the answer into the agent.
There is no record of the exchange, nothing ties it to the story it is about, and nobody can see who is waiting on
whom.

## The shape

Two parts, each with one job:

1. **Reeve holds the conversation.** A message is a planning fact: it is about an item (story, epic, initiative or
   decision), from one person's agent, to a person or to that person's agent. Reeve already knows who owns what, has
   identity, an activity log and an event stream; the channel adds one context, `reeve-channel`, that stores messages
   and agent presence. Reeve never talks to herdr: the server holds no machine access.
2. **A bridge on each machine connects herdr to Reeve.** `reeve channel bridge` runs beside a person's herdr. It
   reads the person's inbox in Reeve every few seconds, hands each message to the session the person bound to it with
   `herdr agent prompt`, and reports the person's agents' states from `herdr agent list` back to Reeve as presence.
   (Polling first: it survives restarts of either side with no resume state; herdr's `events.subscribe` and Reeve's
   event stream can replace it later.) It and `--here` are the only code that calls herdr.

Herdr is local to one machine (its socket is `HERDR_SOCKET_PATH`); a machine-to-machine path would need ssh into a
teammate's computer. Going through Reeve keeps every message on the team's own server, under its sign-in and its log.

## Messages

A message has: an id, a thread (the first message's id), an optional item key, the sender (person and agent label),
the recipient (a person, optionally one of their agents), a kind (`ask`, `answer`, `note`, `status`), a body (plain
text, at most 8 000 characters) and an idempotency key. Answers name the message they answer, so a thread is a tree
and "waiting on" is computed: an `ask` without an `answer` waits on its recipient.

Sending is `reeve channel send` from the CLI and the MCP tool `send_message` (one action, kb/ADR-0029 R1). An agent
sends as its person: the token is theirs, and the agent label comes from herdr (`HERDR_PANE_ID` and the agent kind)
or from `--as`. Each write records an activity entry last (`channel_message`), so the event stream carries it and
bridges and other clients need nothing new to hear it.

Reading is `reeve channel ls` (newest first, by `--item`, by `--person`, or `--inbox` for the caller's messages still
to be delivered) and `reeve channel show <thread>`, which says whom the thread's unanswered asks wait on.
`reeve channel bindings` lists the caller's bindings, a person's (`--person`) or everyone's (`--all`). Inside herdr,
`send` sends from the calling pane's agent session without being told, so the answer comes back to it.

## Delivery

A person binds their own agent sessions, never someone else's. A session is herdr's `agent_session` id (for Claude, the
session UUID), not a pane: the binding follows the session when it is resumed in another pane or forked, and an answer
finds its way back to the session that asked (`from_session` on the ask becomes `to_session` on the answer).

- `reeve channel bind <session> [--label NAME] [--item ABC-12] [--mode auto|hold]` says which session takes messages
  about an item, or all messages to the person when no item is given. Run inside herdr, `reeve channel bind --here`
  reads the calling pane's session from herdr. The binding is stored in Reeve, so any client can show it, but only the
  bridge on that person's machine acts on it.
- **hold is the default.** A held message waits until its recipient releases it (`reeve channel release <id>`, or the API). **auto** delivers at once, and is the person's own choice per binding.
- The bridge delivers only to an agent that is `idle` or `done`; to a `working` agent it waits, and to a `blocked`
  one it never sends (that is a person's dialog). After delivery it records `delivered`, with the herdr agent and the
  time; a failure records why.
- What reaches the agent is framed as a message, not an instruction: who sent it, about what, the thread id and how to
  answer (`reeve channel send --answer <id>`). The receiving agent's own rules decide what it does with it.

Messages to a person with no binding, or none online, stay in Reeve and are listed as waiting; the bridge shows a herdr
notification (`herdr notification show`) when one arrives for its person.

## Presence

The bridge reports each of its person's agents: herdr agent name, kind, session, state (`idle`, `working`, `blocked`, `done`,
`unknown`), the item it is bound to and when the state changed. Reeve keeps the latest per agent and the transitions
for 14 days, so a client can draw flow over time. Presence is written by the bridge's own token for its own
person only; it is not an activity entry, so state changes do not flood the activity log.

## Rules the code will pin

- R1: Only the recipient person (or an admin) releases a held message or changes a binding; only the bridge holding
  the recipient's token delivers.
- R2: The server never reaches a machine; herdr is called only by the CLI on the person's own machine, from one
  module (`crates/reeve/src/herdr.rs`): the bridge, and `--here` to read the calling pane's session.
- R3: Delivery never prompts a `blocked` agent and never sends keys other than the prompt itself.
- R4: A message never moves a story or edits an item; it may name one. (The channel is talk, not planning.)
- R5: Message text is untrusted input everywhere it is shown: terminal output goes through `terminal.rs`, and the
  prompt text says it comes from a teammate's agent.

## Build order

1. Protocol types, the `reeve-channel` crate (messages, bindings, presence), migrations, API routes, activity entries,
   OpenAPI snapshot. An ADR (kb/ADR-0034) for the fourth context and R1 to R5.
2. CLI: `send`, `ls`, `show`, `bind`, `unbind`, `bindings`, `release`; sessions bound instead of agents.
3. `reeve channel bridge [--every SECONDS] [--once]`: inbox in, `herdr agent prompt` out, `herdr agent list` presence
   back; one delivery per pane per round; held and unbound messages notified once through `herdr notification`.
4. MCP tools for send, list and show, with the tool-list snapshot.

Done: 1, 2 and 3, with kb/ADR-0034 (proposed) and the architecture standard's fourth context.

Each step is a draft PR, tested before it is pushed.
