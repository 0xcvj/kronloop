-- Per-job allow-list of secret names this job receives at run time.
-- JSON array of strings, e.g. '["GITHUB_TOKEN","NTFY_TOPIC"]'.
ALTER TABLE jobs ADD COLUMN secret_keys TEXT NOT NULL DEFAULT '[]';

-- Mirror of secret names that exist in the OS keyring. The keyring itself
-- has no portable enumeration API, so we keep the names (NOT the values)
-- here so the Editor can show a checkbox per known secret without ever
-- reading the keyring on render.
CREATE TABLE known_secret_keys (
  id          INTEGER PRIMARY KEY AUTOINCREMENT,
  name        TEXT NOT NULL UNIQUE,
  created_at  INTEGER NOT NULL
);

CREATE INDEX idx_known_secret_keys_name ON known_secret_keys(name);

UPDATE settings SET value = '5' WHERE key = 'schema_version';
