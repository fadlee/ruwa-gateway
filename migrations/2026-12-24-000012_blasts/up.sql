-- GOWA Blast (migrations 62 and 63). Times are unix milliseconds: the send
-- interval is measured from the end of the previous attempt.
CREATE TABLE blasts (
    id TEXT PRIMARY KEY NOT NULL,
    device_id TEXT NOT NULL,
    account TEXT NOT NULL,
    name TEXT NOT NULL,
    message_type TEXT NOT NULL,
    asset_json TEXT NOT NULL,
    request_hash TEXT NOT NULL,
    interval_seconds INTEGER NOT NULL CHECK (interval_seconds BETWEEN 2 AND 60),
    scheduled_at BIGINT NOT NULL,
    created_at BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    status TEXT NOT NULL DEFAULT 'queued',
    last_error TEXT NOT NULL DEFAULT '',
    pending INTEGER NOT NULL,
    sending INTEGER NOT NULL DEFAULT 0,
    sent INTEGER NOT NULL DEFAULT 0,
    failed INTEGER NOT NULL DEFAULT 0,
    unknown INTEGER NOT NULL DEFAULT 0,
    cancelled INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX idx_blasts_device ON blasts (device_id, created_at DESC, id);
CREATE INDEX idx_blasts_queue ON blasts (device_id, (sending + sent + failed + unknown > 0) DESC, scheduled_at, created_at, id)
    WHERE status IN ('queued', 'running', 'paused');
CREATE INDEX idx_blasts_due ON blasts (scheduled_at, created_at, id) WHERE status IN ('queued', 'running');
CREATE UNIQUE INDEX idx_blasts_sending ON blasts (account) WHERE sending = 1;

-- When an account may attempt its next Blast recipient. Survives a purge: the
-- same account can be paired again before the deadline.
CREATE TABLE blast_cooldowns (
    account TEXT PRIMARY KEY NOT NULL,
    next_at BIGINT NOT NULL
);

CREATE TABLE blast_recipients (
    blast_id TEXT NOT NULL REFERENCES blasts (id) ON DELETE CASCADE,
    row_num INTEGER NOT NULL,
    phone TEXT NOT NULL,
    message TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'pending',
    message_id TEXT NOT NULL DEFAULT '',
    last_error TEXT NOT NULL DEFAULT '',
    sent_at BIGINT,
    -- Distinct CSV numbers can resolve to the same WhatsApp recipient.
    resolved_jid TEXT,
    PRIMARY KEY (blast_id, row_num)
);
CREATE INDEX idx_blast_recipients_status ON blast_recipients (blast_id, status, row_num);
CREATE UNIQUE INDEX idx_blast_recipients_resolved ON blast_recipients (blast_id, resolved_jid)
    WHERE resolved_jid IS NOT NULL;
