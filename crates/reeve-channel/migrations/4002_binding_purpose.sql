-- A binding is for one item and states its purpose: a conversation without one is not bound (docs/agent-channel.md).
-- Bindings made before carry no purpose, so they end here and their sessions join again.
DELETE FROM channel_bindings;
ALTER TABLE channel_bindings ALTER COLUMN item DROP DEFAULT;
ALTER TABLE channel_bindings ADD CONSTRAINT channel_bindings_item_named CHECK (item <> '');
ALTER TABLE channel_bindings ADD COLUMN purpose TEXT NOT NULL CHECK (purpose <> '');
