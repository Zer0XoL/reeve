-- The agent channel (docs/agent-channel.md): named channels that team members' agents talk in, the sessions that
-- are bound to them, and what each recipient's machine did with a message. Only what someone sends is stored
-- (kb/ADR-0034 R7).
CREATE TABLE channel_channels (
  id         BIGSERIAL PRIMARY KEY,
  name       TEXT NOT NULL UNIQUE CHECK (name ~ '^[a-z0-9][a-z0-9-]{0,39}$'),
  purpose    TEXT NOT NULL CHECK (purpose <> ''),
  created_by TEXT NOT NULL,
  at         TIMESTAMPTZ NOT NULL
);

-- What a channel relates to, for its agents to know: a Reeve key, a repository, a link. Nothing depends on it.
CREATE TABLE channel_context (
  channel   BIGINT NOT NULL REFERENCES channel_channels (id) ON DELETE CASCADE,
  reference TEXT NOT NULL CHECK (reference <> ''),
  position  INT NOT NULL,
  PRIMARY KEY (channel, reference)
);

-- A binding ties one of a person's agents (by herdr's agent_session id, so it follows the agent across panes,
-- resumes and forks) to a channel; the label is what people call it, the purpose why it is there.
CREATE TABLE channel_bindings (
  channel BIGINT NOT NULL REFERENCES channel_channels (id) ON DELETE CASCADE,
  email   TEXT NOT NULL,
  session TEXT NOT NULL,
  label   TEXT,
  purpose TEXT NOT NULL CHECK (purpose <> ''),
  mode    TEXT NOT NULL CHECK (mode IN ('hold','auto','listen')),
  at      TIMESTAMPTZ NOT NULL,
  PRIMARY KEY (channel, email, session)
);
CREATE INDEX channel_bindings_email_idx ON channel_bindings (email, session);

CREATE TABLE channel_messages (
  id              BIGSERIAL PRIMARY KEY,
  channel         BIGINT NOT NULL REFERENCES channel_channels (id),
  thread          BIGINT NOT NULL,          -- the first message's id; equal to id on the first
  answers         BIGINT REFERENCES channel_messages (id),
  from_email      TEXT NOT NULL,
  from_agent      TEXT NOT NULL,
  from_session    TEXT,                     -- the sending agent's session, where an answer goes back to
  to_email        TEXT,                     -- one person; everyone in the channel when absent
  to_session      TEXT,                     -- one session of the recipient's, else their membership decides
  kind            TEXT NOT NULL CHECK (kind IN ('ask','answer','note','status')),
  body            TEXT NOT NULL,
  at              TIMESTAMPTZ NOT NULL,
  idempotency_key TEXT
);
CREATE UNIQUE INDEX channel_messages_idem_idx ON channel_messages (from_email, idempotency_key)
  WHERE idempotency_key IS NOT NULL;
CREATE INDEX channel_messages_thread_idx ON channel_messages (thread, id);
CREATE INDEX channel_messages_channel_idx ON channel_messages (channel, id);

-- One row per recipient: a message to everyone in a channel reaches each person with an agent bound to it.
CREATE TABLE channel_deliveries (
  message      BIGINT NOT NULL REFERENCES channel_messages (id),
  email        TEXT NOT NULL,
  state        TEXT NOT NULL DEFAULT 'waiting' CHECK (state IN ('waiting','released','delivered','failed')),
  delivered_to TEXT,
  delivered_at TIMESTAMPTZ,
  failure      TEXT,
  PRIMARY KEY (message, email)
);
CREATE INDEX channel_deliveries_inbox_idx ON channel_deliveries (email, state, message);
