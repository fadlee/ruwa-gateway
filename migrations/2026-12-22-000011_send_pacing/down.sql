DROP INDEX IF EXISTS idx_messages_outgoing;
ALTER TABLE devices DROP COLUMN paired_at;
ALTER TABLE devices DROP COLUMN last_paired_jid;
