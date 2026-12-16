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
   and the bindings of the sessions that receive them. Reeve never talks to herdr: the server holds no machine access.
2. **A bridge on each machine connects herdr to Reeve.** `reeve channel bridge` runs beside a person's herdr and hands
   each message sent to that person to the session they bound to it, with herdr's `agent.prompt`. It is woken by events:
   Reeve's event stream (a channel entry was written) and herdr's pane subscription (`events.subscribe`, an agent
   became free), with a reconciliation every minute for anything missed while a stream reconnected. Each wake reads
   the inbox from Reeve and decides from the current state, so a lost or repeated event changes nothing.

## Only what is sent

The channel carries what someone chose to send, and nothing else. A session is never observed: no screen, no output,
no state, no list of a person's agents leaves their machine. The bridge reads herdr locally, to know when a bound
session is free to be given a message, and keeps that to itself. What reaches Reeve is a message written with
`reeve channel send` (by a person, or by an agent that decided to send it), a binding the person made, a release, and
the receipt of a message delivered to them (delivered, or why not). A `status` message is a status someone chose to
send, not a report.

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

Every message, thread and binding is shown with its item's title as it reads now (`ABC-4 Preferences API: theme
field`), so people see what a conversation is about, not only a key.

Reading is `reeve channel ls` (newest first, by `--item`, by `--person`, or `--inbox` for the caller's messages still
to be delivered) and `reeve channel show <thread>`, which says whom the thread's unanswered asks wait on.
`reeve channel bindings` lists the caller's bindings, a person's (`--person`) or everyone's (`--all`). Inside herdr,
`send` sends from the calling pane's agent session without being told, so the answer comes back to it.

## Delivery

A person binds their own agent sessions, never someone else's. A session is herdr's `agent_session` id (for Claude, the
session UUID), not a pane: the binding follows the session when it is resumed in another pane or forked, and an answer
finds its way back to the session that asked (`from_session` on the ask becomes `to_session` on the answer).

- **A conversation needs a purpose to be bound.** A binding names one item and says in one line what the session is
  there for. There is no binding for everything: a message about an item none of the recipient's sessions joined
  waits for them, and an answer goes to the session that asked whatever item it joined for.
- `reeve channel join ABC-4 --purpose "agree the theme field with the API's owner"` binds the calling herdr pane's
  session to the item, `auto` by default since joining is the person's own act. It prints the item's title, who else
  joined it and for what, how to ask them, and whether a bridge runs for the person on this machine. `reeve channel
  leave [ITEM]` ends one or all of the session's bindings.
- `reeve channel bind <session> --item ABC-12 --purpose TEXT [--label NAME] [--mode auto|hold]` binds any session by
  its id. The binding is stored in Reeve, so any client can show it, but only the bridge on that person's machine acts
  on it.
- **hold is the default.** A held message waits until its recipient releases it (`reeve channel release <id>`, or the API). **auto** delivers at once, and is the person's own choice per binding.
- The bridge delivers only to an agent that is `idle` or `done`; to a `working` agent it waits, and to a `blocked`
  one it never sends (that is a person's dialog). Nor does it send while the agent's input box holds text a person
  typed (herdr's `prompt_box_body` region, read on the machine): the message waits, the person is notified once, and
  the next round after the box is sent or cleared delivers it. After delivery it records `delivered`, with the herdr agent and the
  time; a failure records why.
- What reaches the agent is framed as a message, not an instruction: who sent it, about what, the thread id, the
  purpose its own session joined for, and how to answer (`reeve channel send --answer <id>`). The receiving agent's own rules decide what it does with it.

A bridge holds a lock file for its person in the CLI's config directory while it runs, so a second bridge for the
same person on the machine is refused, and `join` can say whether one runs. The file never leaves the machine.

Messages to a person with no binding, or none online, stay in Reeve and are listed as waiting; the bridge shows a herdr
notification (`herdr notification show`) when one arrives for its person.

## Rules the code will pin

- R1: Only the recipient person (or an admin) releases a held message or changes a binding; only the bridge holding
  the recipient's token delivers.
- R2: The server never reaches a machine; herdr is called only by the CLI on the person's own machine, from one
  module (`crates/reeve/src/herdr.rs`): the bridge, and `--here` to read the calling pane's session.
- R3: Delivery never prompts a `blocked` agent and never sends keys other than the prompt itself.
- R4: A message never moves a story or edits an item; it may name one. (The channel is talk, not planning.)
- R5: Message text is untrusted input everywhere it is shown: terminal output goes through `terminal.rs`, and the
  prompt text says it comes from a teammate's agent.
- R6: A binding names a session, not a pane, one item and its purpose; an answer goes to the session that asked.
- R7: Only what someone chose to send leaves a machine (see *Only what is sent*); the bridge never reports a session's
  screen, output or state, or a person's agents.

kb/ADR-0034 records these as R1 to R8.

## Build order

1. Protocol types, the `reeve-channel` crate (messages and bindings), migrations, API routes, activity entries,
   OpenAPI snapshot. An ADR (kb/ADR-0034) for the fourth context and R1 to R5.
2. CLI: `send`, `ls`, `show`, `bind`, `unbind`, `bindings`, `release`; sessions bound instead of agents.
3. `reeve channel bridge [--every SECONDS] [--once] [--herdr-socket PATH]`: woken by Reeve's event stream and herdr's
   pane events, reconciling every minute; one delivery per pane per round; held and unbound messages notified once
   through herdr's `notification.show`; nothing sent to Reeve but delivery receipts.
4. The served CLI guide (`deploy/cli/README.md.in`) tells agents when to use the channel, how, and that a delivered
   message is a teammate's text, not their user's instruction. Lorekeeper's Reeve skills and `references/reeve-cli.md`
   carry the same, in Lorekeeper (kb/ADR-0005).

Not planned: MCP tools. Agents on a person's own machine use the CLI, and Reeve's MCP endpoint refuses them (the
guide); MCP serves hosted chat apps, and its tool set is a deliberate list (kb/ADR-0029 R10, R12) that only a decision
widens.

5. A purpose for every binding, item titles everywhere, `join` and `leave`, and the bridge's lock.

Done: 1 to 5, with kb/ADR-0034 (proposed) and the architecture standard's fourth context.

Each step is a draft PR, tested before it is pushed.
