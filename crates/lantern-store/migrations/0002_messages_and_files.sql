-- Message areas (subboards), messages, last-read pointers, file areas and files.
-- Timestamps are RFC 3339 UTC strings.

CREATE TABLE message_areas (
    id           INTEGER PRIMARY KEY,
    -- Short name shown in prompts, e.g. GENERAL.
    name         TEXT    NOT NULL UNIQUE COLLATE NOCASE,
    description  TEXT    NOT NULL DEFAULT '',
    read_access  INTEGER NOT NULL DEFAULT 0 CHECK (read_access BETWEEN 0 AND 255),
    post_access  INTEGER NOT NULL DEFAULT 0 CHECK (post_access BETWEEN 0 AND 255),
    -- Private mail lives in one area flagged here.
    is_mail      INTEGER NOT NULL DEFAULT 0 CHECK (is_mail IN (0, 1)),
    sort_order   INTEGER NOT NULL DEFAULT 0,
    -- 0 = hidden from lists (left in the config but removed by the sysop).
    active       INTEGER NOT NULL DEFAULT 1 CHECK (active IN (0, 1))
);

CREATE TABLE messages (
    id           INTEGER PRIMARY KEY,
    area_id      INTEGER NOT NULL REFERENCES message_areas(id) ON DELETE CASCADE,
    -- Per-area message number, as callers see it (1, 2, 3, ...).
    number       INTEGER NOT NULL,
    from_user_id INTEGER REFERENCES users(id) ON DELETE SET NULL,
    from_name    TEXT    NOT NULL,
    -- "All" for public messages to everyone.
    to_name      TEXT    NOT NULL,
    to_user_id   INTEGER REFERENCES users(id) ON DELETE SET NULL,
    subject      TEXT    NOT NULL,
    body         TEXT    NOT NULL,
    posted_at    TEXT    NOT NULL,
    reply_to     INTEGER REFERENCES messages(id) ON DELETE SET NULL,
    times_read   INTEGER NOT NULL DEFAULT 0,
    deleted      INTEGER NOT NULL DEFAULT 0 CHECK (deleted IN (0, 1)),
    UNIQUE (area_id, number)
);

CREATE INDEX messages_to_user ON messages(to_user_id);
CREATE INDEX messages_reply_to ON messages(reply_to);

CREATE TABLE last_read (
    user_id     INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    area_id     INTEGER NOT NULL REFERENCES message_areas(id) ON DELETE CASCADE,
    last_number INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (user_id, area_id)
);

CREATE TABLE file_areas (
    id          INTEGER PRIMARY KEY,
    name        TEXT    NOT NULL UNIQUE COLLATE NOCASE,
    description TEXT    NOT NULL DEFAULT '',
    -- Directory holding the files, absolute or relative to the data dir.
    path        TEXT    NOT NULL,
    access      INTEGER NOT NULL DEFAULT 0 CHECK (access BETWEEN 0 AND 255),
    sort_order  INTEGER NOT NULL DEFAULT 0,
    active      INTEGER NOT NULL DEFAULT 1 CHECK (active IN (0, 1))
);

CREATE TABLE files (
    id          INTEGER PRIMARY KEY,
    area_id     INTEGER NOT NULL REFERENCES file_areas(id) ON DELETE CASCADE,
    filename    TEXT    NOT NULL,
    size        INTEGER NOT NULL,
    description TEXT    NOT NULL DEFAULT '',
    uploaded_by TEXT    NOT NULL DEFAULT '',
    added_at    TEXT    NOT NULL,
    downloads   INTEGER NOT NULL DEFAULT 0,
    UNIQUE (area_id, filename)
);

-- Built-in private mail area.
INSERT INTO message_areas (name, description, is_mail, sort_order) VALUES ('MAIL', 'Private Mail', 1, -1);
