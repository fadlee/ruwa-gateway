-- GOWA send pacing: the account's age. Both columns outlive a logout, so the
-- same number paired again keeps its age and another number starts over.
ALTER TABLE devices ADD COLUMN last_paired_jid TEXT NOT NULL DEFAULT '';
ALTER TABLE devices ADD COLUMN paired_at BIGINT NOT NULL DEFAULT 0;
UPDATE devices SET last_paired_jid = jid, paired_at = created_at WHERE jid <> '';
-- Counting a day's own messages must not walk the account's whole history.
CREATE INDEX IF NOT EXISTS idx_messages_outgoing ON messages(device_id, timestamp) WHERE is_from_me;
