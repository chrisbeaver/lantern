-- Accounts imported from another BBS (Phase 5).
-- The old system's password hash, e.g. 'searchlight:521ca6', kept in case it can be
-- verified later. Imported accounts get password_hash '!locked' (never a valid argon2
-- hash) until the sysop sets a password.
ALTER TABLE users ADD COLUMN legacy_password TEXT;
