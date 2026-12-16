-- `ruwa waha`: polls seen by a session (sent or received), so votes can be
-- decrypted (`poll.vote`) and cast (`POST /api/sendPollVote`).
CREATE TABLE IF NOT EXISTS waha_polls (
    device_id TEXT NOT NULL REFERENCES devices (device_id) ON DELETE CASCADE,
    message_id TEXT NOT NULL,
    chat_jid TEXT NOT NULL,
    creator_jid TEXT NOT NULL,
    from_me BOOLEAN NOT NULL,
    secret BLOB NOT NULL,
    -- JSON array of option names.
    options TEXT NOT NULL,
    created_at BIGINT NOT NULL,
    PRIMARY KEY (device_id, message_id)
);
