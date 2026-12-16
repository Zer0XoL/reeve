-- listen: a binding whose session is prompted only for an ask to its person or an answer to it (docs/agent-channel.md).
ALTER TABLE channel_bindings DROP CONSTRAINT channel_bindings_mode_check;
ALTER TABLE channel_bindings ADD CONSTRAINT channel_bindings_mode_check CHECK (mode IN ('hold','auto','listen'));
