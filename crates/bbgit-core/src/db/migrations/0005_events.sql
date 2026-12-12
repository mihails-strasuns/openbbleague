-- Events and layers (G2, G4). Objects have no data columns: their state is the fold of the
-- changes in their layers. Events, actions and changes are append-only.

CREATE TABLE object (
    id          TEXT PRIMARY KEY,                  -- random 128-bit id, 32 hex characters
    kind        TEXT NOT NULL,
    chain       TEXT NOT NULL,                     -- league object id, or 'site'
    created_by  TEXT NOT NULL                      -- the event that created it
) STRICT;

CREATE INDEX object_chain ON object (chain, kind);

CREATE TABLE event (
    id           TEXT PRIMARY KEY,
    chain        TEXT NOT NULL,
    seq          INTEGER NOT NULL CHECK (seq >= 1),
    type         TEXT NOT NULL,
    actor_user   TEXT NOT NULL,                    -- the actor's user object id
    actor_role   TEXT NOT NULL,
    reason       TEXT,
    corrects     TEXT NOT NULL CHECK (json_valid(corrects)),
    created_at   TEXT NOT NULL,
    hash_v       INTEGER NOT NULL,
    parent_hash  TEXT NOT NULL,
    hash         TEXT NOT NULL,
    UNIQUE (chain, seq),
    UNIQUE (chain, parent_hash)
) STRICT;

CREATE TABLE action (
    event_id       TEXT NOT NULL REFERENCES event (id),
    idx            INTEGER NOT NULL,
    verb           TEXT NOT NULL,
    target_object  TEXT,
    target_field   TEXT NOT NULL,
    typed_path     TEXT NOT NULL,
    inputs         TEXT NOT NULL CHECK (json_valid(inputs)),
    owner          TEXT NOT NULL CHECK (json_valid(owner)),
    warnings       TEXT NOT NULL CHECK (json_valid(warnings)),
    PRIMARY KEY (event_id, idx)
) STRICT;

CREATE TABLE change (
    event_id    TEXT NOT NULL REFERENCES event (id),
    action_idx  INTEGER NOT NULL,
    idx         INTEGER NOT NULL,
    object_id   TEXT NOT NULL REFERENCES object (id),
    op          TEXT NOT NULL CHECK (op IN ('create', 'set', 'unset', 'add', 'push', 'pull',
                                            'cell_set', 'cell_add')),
    field       TEXT NOT NULL,
    value       TEXT NOT NULL CHECK (json_valid(value)),
    prev        TEXT NOT NULL CHECK (json_valid(prev)),
    inverts     TEXT CHECK (inverts IS NULL OR json_valid(inverts)),
    PRIMARY KEY (event_id, action_idx, idx)
) STRICT;

CREATE INDEX change_object ON change (object_id);

-- Signatures sit outside the hashed content, so co-signers can be added later (EVENT-015).
CREATE TABLE event_signature (
    event_id   TEXT NOT NULL REFERENCES event (id),
    user       TEXT NOT NULL,                      -- user object id
    signature  BLOB NOT NULL CHECK (length(signature) = 64),
    PRIMARY KEY (event_id, user)
) STRICT;

-- Cache of every object's current state; rebuildable from the layers (EVENT-001).
CREATE TABLE object_state (
    object_id  TEXT PRIMARY KEY REFERENCES object (id),
    event_id   TEXT NOT NULL REFERENCES event (id),
    state      TEXT NOT NULL CHECK (json_valid(state))
) STRICT;

CREATE TRIGGER event_no_update BEFORE UPDATE ON event
BEGIN SELECT RAISE(ABORT, 'events are immutable'); END;
CREATE TRIGGER event_no_delete BEFORE DELETE ON event
BEGIN SELECT RAISE(ABORT, 'events are immutable'); END;
CREATE TRIGGER action_no_update BEFORE UPDATE ON action
BEGIN SELECT RAISE(ABORT, 'events are immutable'); END;
CREATE TRIGGER action_no_delete BEFORE DELETE ON action
BEGIN SELECT RAISE(ABORT, 'events are immutable'); END;
CREATE TRIGGER change_no_update BEFORE UPDATE ON change
BEGIN SELECT RAISE(ABORT, 'events are immutable'); END;
CREATE TRIGGER change_no_delete BEFORE DELETE ON change
BEGIN SELECT RAISE(ABORT, 'events are immutable'); END;
CREATE TRIGGER object_no_update BEFORE UPDATE ON object
BEGIN SELECT RAISE(ABORT, 'objects are immutable'); END;

ALTER TABLE app_user ADD COLUMN object_id TEXT REFERENCES object (id);
ALTER TABLE league ADD COLUMN object_id TEXT REFERENCES object (id);
