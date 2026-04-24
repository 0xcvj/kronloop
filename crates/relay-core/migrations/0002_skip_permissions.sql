ALTER TABLE jobs ADD COLUMN dangerously_skip_permissions INTEGER NOT NULL DEFAULT 0;
UPDATE settings SET value = '2' WHERE key = 'schema_version';
