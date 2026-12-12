-- League rule presets (G8): named, versioned, immutable sets of steps over a ruleset's league
-- rules. Each version pins its parent version; the standard preset of a ruleset has no parent.

CREATE TABLE preset (
    id          TEXT PRIMARY KEY,
    name        TEXT NOT NULL,
    ruleset_id  TEXT NOT NULL REFERENCES ruleset (id)
) STRICT;

CREATE TABLE preset_version (
    id                 TEXT PRIMARY KEY,           -- '<preset>@<version>'
    preset_id          TEXT NOT NULL REFERENCES preset (id),
    version            INTEGER NOT NULL CHECK (version >= 1),
    parent_version_id  TEXT REFERENCES preset_version (id),
    steps_hash         TEXT NOT NULL REFERENCES blob (hash),
    content_hash       TEXT NOT NULL,
    created_at         TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    UNIQUE (preset_id, version)
) STRICT;

CREATE TRIGGER preset_version_no_update BEFORE UPDATE ON preset_version
BEGIN SELECT RAISE(ABORT, 'preset versions are immutable'); END;
CREATE TRIGGER preset_version_no_delete BEFORE DELETE ON preset_version
BEGIN SELECT RAISE(ABORT, 'preset versions are immutable'); END;

ALTER TABLE league ADD COLUMN preset_version_id TEXT REFERENCES preset_version (id);
