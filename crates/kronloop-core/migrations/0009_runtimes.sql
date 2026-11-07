ALTER TABLE jobs ADD COLUMN runtime TEXT;
ALTER TABLE kronbots ADD COLUMN default_runtime TEXT;
UPDATE settings SET value = '9' WHERE key = 'schema_version';
