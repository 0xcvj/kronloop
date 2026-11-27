-- A11 (2026-11-28): the memory trust policy defaults to standard again.
-- Migration 0013 turned every bot to 'strict', and no owner could choose a
-- policy (there was no setter), so every 'strict' value came from 0013.
-- New bots get 'standard' from the create code.
UPDATE kronbots SET memory_trust_policy = 'standard' WHERE memory_trust_policy = 'strict';

UPDATE settings SET value = '14' WHERE key = 'schema_version';
