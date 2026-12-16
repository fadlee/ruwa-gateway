-- `ruwa waha`: per-session WAHA settings. A device slot is a WAHA session.
-- `autostart` is NULL until WAHA starts or stops the session; NULL follows
-- the `ruwa rest` rule (paired slots reconnect).
CREATE TABLE IF NOT EXISTS waha_sessions (
    device_id TEXT PRIMARY KEY NOT NULL REFERENCES devices (device_id) ON DELETE CASCADE,
    config TEXT NOT NULL DEFAULT '{}',
    autostart BOOLEAN,
    updated_at BIGINT NOT NULL
);
