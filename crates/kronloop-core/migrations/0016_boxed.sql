-- "Boxed, ask first": Claude Code runs in its own sandbox. Existing jobs stay
-- unboxed (Boxed spec B6); `box_folders` is a JSON array of extra folders
-- the box may change besides the job's working folder.

ALTER TABLE jobs ADD COLUMN boxed INTEGER NOT NULL DEFAULT 0;
ALTER TABLE jobs ADD COLUMN box_folders TEXT NOT NULL DEFAULT '[]';

UPDATE settings SET value = '16' WHERE key = 'schema_version';
