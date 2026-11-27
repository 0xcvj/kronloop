-- VULN-003: the memory trust policy defaults to strict. No owner has chosen
-- a policy yet, so every 'standard' value is the old column default.
-- New bots get 'strict' from the create code; the column default stays
-- (changing it means rebuilding kronbots, which has foreign keys).
UPDATE kronbots SET memory_trust_policy = 'strict' WHERE memory_trust_policy = 'standard';

UPDATE settings SET value = '13' WHERE key = 'schema_version';
