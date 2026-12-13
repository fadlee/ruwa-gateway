CREATE TABLE IF NOT EXISTS call_logs (
    id TEXT PRIMARY KEY NOT NULL,
    device_id TEXT NOT NULL,
    call_id TEXT NOT NULL,
    chat_jid TEXT NOT NULL,
    sender_jid TEXT NOT NULL,
    timestamp BIGINT NOT NULL,
    is_from_me BOOLEAN NOT NULL DEFAULT 0,
    auto_rejected BOOLEAN NOT NULL DEFAULT 0,
    remote_platform TEXT NOT NULL DEFAULT '',
    remote_version TEXT NOT NULL DEFAULT '',
    group_jid TEXT NOT NULL DEFAULT ''
);

CREATE INDEX IF NOT EXISTS idx_call_logs_device_ts ON call_logs (device_id, timestamp DESC, id DESC);
