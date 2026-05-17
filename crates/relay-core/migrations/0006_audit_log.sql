CREATE TABLE audit_log (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    ts              INTEGER NOT NULL,
    action          TEXT    NOT NULL,
    key_name        TEXT,
    principal       TEXT    NOT NULL DEFAULT 'local',
    context_kind    TEXT    NOT NULL,
    job_id          TEXT,
    run_id          TEXT,
    detail          TEXT,
    success         INTEGER NOT NULL,
    error           TEXT
);

CREATE INDEX idx_audit_log_ts        ON audit_log(ts DESC);
CREATE INDEX idx_audit_log_key_name  ON audit_log(key_name);
CREATE INDEX idx_audit_log_job_run   ON audit_log(job_id, run_id);

UPDATE settings SET value = '6' WHERE key = 'schema_version';
