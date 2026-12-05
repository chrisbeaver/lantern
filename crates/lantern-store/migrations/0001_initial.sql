-- Users, node table and call log.
-- Timestamps are RFC 3339 UTC strings.

CREATE TABLE users (
    id                 INTEGER PRIMARY KEY,
    name               TEXT    NOT NULL UNIQUE COLLATE NOCASE,
    password_hash      TEXT    NOT NULL,
    location           TEXT    NOT NULL DEFAULT '',
    system_type        TEXT    NOT NULL DEFAULT '',
    phone              TEXT    NOT NULL DEFAULT '',
    bbs_access         INTEGER NOT NULL CHECK (bbs_access BETWEEN 0 AND 255),
    files_access       INTEGER NOT NULL CHECK (files_access BETWEEN 0 AND 255),
    time_limit_minutes INTEGER NOT NULL CHECK (time_limit_minutes >= 0),
    help_level         TEXT    NOT NULL DEFAULT 'novice' CHECK (help_level IN ('novice', 'intermediate', 'expert')),
    ansi               TEXT    NOT NULL DEFAULT 'full' CHECK (ansi IN ('none', 'generic', 'full')),
    screen_length      INTEGER NOT NULL DEFAULT 24,
    first_call         TEXT    NOT NULL,
    last_call          TEXT,
    total_calls        INTEGER NOT NULL DEFAULT 0
);

-- One row per configured node, updated as callers come and go.
CREATE TABLE nodes (
    number       INTEGER PRIMARY KEY,
    last_user_id INTEGER REFERENCES users(id) ON DELETE SET NULL,
    last_call    TEXT
);

CREATE TABLE call_log (
    id         INTEGER PRIMARY KEY,
    user_id    INTEGER REFERENCES users(id) ON DELETE SET NULL,
    user_name  TEXT    NOT NULL,
    node       INTEGER NOT NULL,
    transport  TEXT    NOT NULL,
    login_at   TEXT    NOT NULL,
    logout_at  TEXT,
    quote      TEXT
);

CREATE INDEX call_log_login_at ON call_log(login_at);
