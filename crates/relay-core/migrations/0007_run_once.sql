ALTER TABLE jobs ADD COLUMN run_once INTEGER NOT NULL DEFAULT 0;

UPDATE settings SET value = '7' WHERE key = 'schema_version';
