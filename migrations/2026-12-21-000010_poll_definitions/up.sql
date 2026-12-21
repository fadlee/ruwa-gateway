-- `ruwa gowa`: poll catalogues per account and chat (GOWA `poll_definitions`),
-- plus the creator and message secret that open votes and poll updates.
CREATE TABLE IF NOT EXISTS poll_definitions (
    device_id TEXT NOT NULL,
    chat_jid TEXT NOT NULL,
    poll_message_id TEXT NOT NULL,
    question TEXT NOT NULL DEFAULT '',
    -- JSON array of {"name", "hash"} (hash = hex SHA-256 of the name).
    options_json TEXT NOT NULL DEFAULT '[]',
    selectable_option_count INTEGER NOT NULL DEFAULT 0,
    version TEXT NOT NULL DEFAULT '',
    creator_jid TEXT NOT NULL DEFAULT '',
    secret BLOB NOT NULL DEFAULT X'',
    created_at BIGINT NOT NULL,
    -- Milliseconds: an edit only replaces an older definition.
    updated_at BIGINT NOT NULL,
    PRIMARY KEY (device_id, chat_jid, poll_message_id)
);
CREATE INDEX IF NOT EXISTS idx_poll_definitions_id ON poll_definitions (device_id, poll_message_id);
