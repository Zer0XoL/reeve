-- The agent channel (docs/agent-channel.md): messages between team members' agents, the bindings that say which
-- local agent takes them, and the agents' presence.
CREATE TABLE channel_messages (
  id              BIGSERIAL PRIMARY KEY,
  thread          BIGINT NOT NULL,          -- the first message's id; equal to id on the first
  answers         BIGINT REFERENCES channel_messages (id),
  item            TEXT,                     -- an item key, or a decision's number as text
  from_email      TEXT NOT NULL,
  from_agent      TEXT NOT NULL,
  from_session    TEXT,                     -- the sending agent's session, where an answer goes back to
  to_email        TEXT NOT NULL,
  to_session      TEXT,                     -- one session of the recipient's, else their binding decides
  kind            TEXT NOT NULL CHECK (kind IN ('ask','answer','note','status')),
  body            TEXT NOT NULL,
  at              TIMESTAMPTZ NOT NULL,
  delivery        TEXT NOT NULL DEFAULT 'waiting' CHECK (delivery IN ('waiting','released','delivered','failed')),
  delivered_to    TEXT,
  delivered_at    TIMESTAMPTZ,
  failure         TEXT,
  idempotency_key TEXT
);
CREATE UNIQUE INDEX channel_messages_idem_idx ON channel_messages (from_email, idempotency_key)
  WHERE idempotency_key IS NOT NULL;
CREATE INDEX channel_messages_thread_idx ON channel_messages (thread, id);
CREATE INDEX channel_messages_to_idx ON channel_messages (to_email, delivery, id);
CREATE INDEX channel_messages_item_idx ON channel_messages (item, id);

-- A binding names an agent session (herdr's agent_session id), so it follows the session across panes, resumes and
-- forks; the label is what people call it.
CREATE TABLE channel_bindings (
  email   TEXT NOT NULL,
  session TEXT NOT NULL,
  label   TEXT,
  item    TEXT NOT NULL DEFAULT '',        -- '' binds every message to the person
  mode    TEXT NOT NULL CHECK (mode IN ('hold','auto')),
  at      TIMESTAMPTZ NOT NULL,
  PRIMARY KEY (email, item, session)
);

CREATE TABLE channel_presence (
  email   TEXT NOT NULL,
  machine TEXT NOT NULL,
  agent   TEXT NOT NULL,
  kind    TEXT NOT NULL,
  session TEXT,
  state   TEXT NOT NULL CHECK (state IN ('idle','working','blocked','done','offline','unknown')),
  item    TEXT,
  since   TIMESTAMPTZ NOT NULL,
  seen    TIMESTAMPTZ NOT NULL,
  PRIMARY KEY (email, machine, agent)
);

-- State changes, kept 14 days, for flow over time.
CREATE TABLE channel_presence_changes (
  id      BIGSERIAL PRIMARY KEY,
  email   TEXT NOT NULL,
  machine TEXT NOT NULL,
  agent   TEXT NOT NULL,
  state   TEXT NOT NULL,
  at      TIMESTAMPTZ NOT NULL
);
CREATE INDEX channel_presence_changes_at_idx ON channel_presence_changes (at);
