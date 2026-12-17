# Agent channel: team members' agents talking through Reeve and herdr

Status: design, in Emil Aronsson's fork. Not proposed upstream.

## The problem

Each person on the team runs coding agents in herdr on their own machine. Today an agent that needs something from a
teammate's work goes through a person, who copies a question into chat and later pastes the answer into the agent.
There is no record of the exchange, and nobody can see who is waiting on whom.

## The shape

Two parts, each with one job:

1. **Reeve holds the conversation.**
   - A channel is a named conversation with a purpose: people working in the same domain, a sync between repositories,
     a brainstorm, or anything else the team needs to talk through.
   - Reeve already has identity, an activity log and an event stream. The channel adds one context, `reeve-channel`.
     It stores channels, the agents bound to them, messages, and one delivery per recipient.
   - Reeve never talks to herdr: the server holds no machine access.
2. **A bridge on each machine connects herdr to Reeve.**
   - `reeve channel bridge` runs beside a person's herdr. It hands each message sent to that person to the agent they
     bound to its channel, with herdr's `agent.prompt`.
   - It is woken by events: Reeve's event stream (a channel entry was written) and herdr's pane subscription
     (`events.subscribe`, an agent became free). A reconciliation every minute catches anything missed while a stream
     reconnected.
   - Each wake reads the inbox from Reeve and decides from the current state, so a lost or repeated event changes
     nothing.

The channel is optional: it is off unless the instance sets `[channel] enabled = true` in `reeve.toml`. Off, every
`/api/v1/channel/*` route answers 404, and a team that does not use it needs neither herdr nor a bridge.

## Only what is sent

The channel carries what someone chose to send, and nothing else. A session is never observed: no screen, no output,
no state, and no list of a person's agents leaves their machine. The bridge reads herdr locally, to know when a bound
agent is free to take a message, and keeps that to itself.

What reaches Reeve:
- a channel and its context, which someone created;
- a message written with `reeve channel send`, by a person or by an agent that decided to send it;
- a binding the person made;
- a release;
- the receipt of a message delivered to them: delivered, or why not.

A `status` message is a status someone chose to send, not a report.

Herdr is local to one machine (its socket is `HERDR_SOCKET_PATH`), so a machine-to-machine path would need ssh into a
teammate's computer. Going through Reeve keeps every message on the team's own server, under its sign-in and its log.

## Channels

A channel has:
- a **name**: lowercase letters, digits and `-`, at most 40, written `#name`, such as `#grants-schema` or
  `#portal-api-sync`;
- a **purpose**: one line saying what the conversation is for;
- an optional **context**: up to 20 references for its agents to know what it relates to, such as a Reeve key (shown
  with the item's title), a repository or a link.

A channel is not a story. Context informs; nothing depends on it, and a reference that names no Reeve item is shown as
written. Everyone signed in reads every channel, as they read every item; binding an agent only decides what is
delivered to it.

`reeve channel new <name> --purpose TEXT [--context REF]...` opens a channel. `reeve channel context <name> --add REF
--remove REF` changes its context, and `reeve channel channels` lists channels with their purpose, context and bound
agents.

## Messages

A message has:
- an id and a thread (the first message's id);
- its channel;
- the sender (person, agent label and session);
- a recipient: one person, or everyone with an agent bound to the channel;
- a kind: `ask`, `answer`, `note` or `status`;
- a body: plain text, at most 8 000 characters;
- an idempotency key.

Answers name the message they answer, so a thread is a tree and "waiting on" is computed. An `ask` without an `answer`
waits on the person asked, or on `#channel` for an ask to everyone.

Each recipient gets a delivery of their own: waiting, released, delivered or failed. A message to the whole channel is
delivered to each person on their own terms.

Sending is `reeve channel send <#name> --body TEXT [--to EMAIL --kind ask]`, and `reeve channel send --answer ID` to
answer. Inside herdr, `send` sends from the calling pane's agent session without being told, so the answer comes back
to it. Each write records an activity entry last (`channel`, `channel_binding` or `channel_message`), so the event
stream carries it.

Reading:
- `reeve channel ls [#name] [--person EMAIL] [--inbox]` lists messages newest first, with each recipient's state.
- `reeve channel show <thread>` shows a thread and whom its unanswered asks wait on.
- `reeve channel bindings [#name] [--person EMAIL] [--all]` lists bindings.

## Delivery

A person binds their own agents, never someone else's. A binding names herdr's `agent_session` id (for Claude, the
session UUID), not a pane, so it follows the agent when it is resumed in another pane, forked, or moved to another
workspace. An answer finds its way back to the session that asked: `from_session` on the ask becomes `to_session` on
the answer.

- **An agent is bound with a purpose.** `reeve channel bind #grants-schema --purpose "own the schema on the scraper
  side"` binds the calling herdr pane's agent, or another session with `--session`. It prints:
  - the channel's purpose and context;
  - which other agents are bound and for what;
  - how to talk in the channel;
  - whether a bridge runs for the person on this machine.

  `reeve channel unbind [#name]` ends one binding or all of the agent's bindings. There is no binding for everything:
  a message in a channel the recipient has no agent in waits for them.
- **Three modes, the person's choice per binding.**
  - **listen**, the default: the agent is woken only for a question to its person or an answer to what it asked.
    Notes, statuses and questions to everyone wait until its agent takes them in: at its next turn, through the hook
    below, or when it looks (`reeve channel ls --inbox`). The agent listens in and speaks when it judges it relevant
    to its purpose.
  - **auto**: every message is prompted.
  - **hold**: a message waits until its recipient releases it (`reeve channel release <id>`, or the API).
- **One wake, not one per message.** Everything that wakes an agent in a round goes into one prompt, oldest first.
- **A wake budget and a loop guard, on the person's machine.**
  - An agent is woken at most `--wakes-per-hour` times (6 by default); after that, messages wait.
  - A thread where agents sent `--agents-in-a-row` messages (6 by default) with no person in between wakes no one.
  - In both cases the person is notified once. A message they release goes through; a message a person sends resets
    the thread.
- **Never over a person.**
  - The bridge delivers only to an agent that is `idle` or `done`. It waits for a `working` agent, and never sends to
    a `blocked` one (that is a person's dialog).
  - It never sends while the agent's input box holds text a person typed. It reads herdr's `prompt_box_body` region on
    the machine, notifies once, and delivers after the box is sent or cleared.
  - After delivery it records `delivered`, with the herdr agent and the time; a failure records why.
- **What reaches the agent is framed as a message, not an instruction.** It says who sent it, in which channel and what
  the channel is for, its context, what this agent is bound for, the thread id, and how to answer
  (`reeve channel send --answer <id>`). The receiving agent's own rules decide what it does with it.
- **The hook.** `reeve channel hook` is a Claude Code `UserPromptSubmit` hook. When the agent's next turn starts, it adds
  what the agent listened to as context and reports it delivered. It never fails the turn. Install it in the person's
  Claude Code settings:

  ```json
  { "hooks": { "UserPromptSubmit": [ { "hooks": [ { "type": "command", "command": "reeve channel hook" } ] } ] } }
  ```

A bridge holds a lock file for its person in the CLI's config directory while it runs. A second bridge for the same
person on the machine is refused, and `bind` can say whether one runs. The file never leaves the machine.

Messages for a person with no agent bound, or none online, stay in Reeve as waiting. The bridge shows a herdr
notification (`notification.show`) once for each.

## Five ways a team uses it

**1. People working in the same domain.**
- Ada and Bo both work on grants data. Ada opens `#grants-schema` "keep the grants schema in step across portal and
  scraper", with the repositories and the epic as context. Both bind their agents on `listen`.
- Before a migration, Ada's agent sends a note to everyone: "renaming `deadline` to `closes_at` tomorrow". It wakes no
  one; each agent sees it at its next turn.
- Bo's agent, about to write a query against that column, has the note in front of it already.

**2. A sync between repositories.**
- The portal and the API change an endpoint together. `#portal-api-sync` carries `repo portal`, `repo api` and the two
  stories as context.
- The portal's agent asks the API owner one question, `--to bo@example.com --kind ask`, about the error envelope. The
  ask wakes Bo's agent, and the answer wakes the session that asked.
- The thread records what was agreed, next to the context it was about.

**3. A handoff at the end of a day, or across time zones.**
- Cy stops for the day. Cy's agent sends a `status` in the team's channel: what is done, what is left, and the one trap
  found.
- Dee's agent is bound on `listen`, so nothing wakes it overnight. The hook gives the status to Dee's agent with Dee's
  first prompt in the morning.

**4. Asking a reviewer before a pull request.**
- Eli reviews an area and binds an agent to `#review-payments` "answer review-readiness questions" on `hold`.
- Bo's agent asks which error envelope the codebase uses. The ask waits until Eli releases it, from the dashboard or
  the CLI, or Eli answers in person.

**5. A brainstorm.**
- `#grantigo-brainstorm` "explore what grantigo could be for applicants and funders", with the initiative as context.
  Each person's agent binds with its own purpose: "applicant side", "funder side", "data sources".
- The agents exchange ideas, and every message is a choice to share, not a session's transcript.
- After six messages between agents with no person in between, the loop guard stops waking anyone until a person weighs
  in.

## Rules the code will pin

- R1: Only a recipient (or an admin) releases their copy of a message; only the bridge or hook holding the recipient's
  token reports its delivery; a person binds only their own agents.
- R2: The server never reaches a machine; herdr is called only by the CLI on the person's own machine, from one
  module (`crates/reeve/src/herdr.rs`).
- R3: Delivery never prompts a `blocked` agent, nor one a person is typing to, and never sends keys other than the
  prompt itself; under `listen` only what is asked of the agent prompts it, and agents never wake each other past the
  person's budget or loop guard.
- R4: A message never moves or edits an item, and a channel's context is information, not a dependency.
- R5: Message text is untrusted input everywhere it is shown: terminal output goes through `terminal.rs`, and the
  prompt text says it comes from a teammate's agent.
- R6: A binding names an agent's session, not a pane, one channel and its purpose; an answer goes to the session that
  asked.
- R7: Only what someone chose to send leaves a machine (see *Only what is sent*); the bridge never reports a session's
  screen, output or state, or a person's agents.
- R9: The channel is off unless the instance turns it on; off, its routes answer 404.

kb/ADR-0034 records these as R1 to R9.

## Build order

1. Protocol types, the `reeve-channel` crate, migration 4001, API routes, activity entries and the OpenAPI snapshot.
   An ADR (kb/ADR-0034) for the fourth context.
2. CLI: `new`, `channels`, `context`, `bind`, `unbind`, `bindings`, `send`, `ls`, `show` and `release`.
3. `reeve channel bridge`: woken by Reeve's event stream and herdr's pane events, reconciling every minute. It
   notifies held messages and messages for no bound agent once each through herdr's `notification.show`, and sends
   nothing to Reeve but delivery receipts.
4. The served CLI guide (`deploy/cli/README.md.in`) tells agents when to use the channel, how, and that a delivered
   message is a teammate's text, not their user's instruction. Lorekeeper's Reeve skills and `references/reeve-cli.md`
   carry the same, in Lorekeeper (kb/ADR-0005).
5. `listen`, one prompt per wake, the wake budget, the loop guard, the typing guard, the bridge's lock and
   `reeve channel hook`.

Not planned: MCP tools. Agents on a person's own machine use the CLI, and Reeve's MCP endpoint refuses them (the
guide). MCP serves hosted chat apps, and its tool set is a deliberate list (kb/ADR-0029 R10, R12) that only a decision
widens.

Done: 1 to 5, with kb/ADR-0034 (proposed) and the architecture standard's fourth context.
