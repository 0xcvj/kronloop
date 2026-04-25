ALTER TABLE jobs ADD COLUMN post_run_hook TEXT;
UPDATE settings SET value = '3' WHERE key = 'schema_version';
