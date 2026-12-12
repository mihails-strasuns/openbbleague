-- Rulesets: immutable versions, each a set of JSON documents stored content-addressed.

CREATE TABLE blob (
    hash TEXT PRIMARY KEY,
    json TEXT NOT NULL CHECK (json_valid(json))
) STRICT;

CREATE TABLE ruleset (
    id   TEXT PRIMARY KEY,
    name TEXT NOT NULL
) STRICT;

CREATE TABLE ruleset_version (
    id              TEXT PRIMARY KEY,
    ruleset_id      TEXT NOT NULL REFERENCES ruleset (id),
    kind            TEXT NOT NULL CHECK (kind IN ('base', 'errata')),
    parent_id       TEXT REFERENCES ruleset_version (id),
    description     TEXT NOT NULL,
    errata_applied  TEXT NOT NULL CHECK (json_valid(errata_applied)),
    content_hash    TEXT NOT NULL,
    created_at      TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
) STRICT;

CREATE TABLE ruleset_doc (
    version_id TEXT NOT NULL REFERENCES ruleset_version (id),
    name       TEXT NOT NULL,
    hash       TEXT NOT NULL REFERENCES blob (hash),
    PRIMARY KEY (version_id, name)
) STRICT;

-- RULES-001: a published version never changes.
CREATE TRIGGER ruleset_version_no_update BEFORE UPDATE ON ruleset_version
BEGIN SELECT RAISE(ABORT, 'ruleset versions are immutable'); END;
CREATE TRIGGER ruleset_version_no_delete BEFORE DELETE ON ruleset_version
BEGIN SELECT RAISE(ABORT, 'ruleset versions are immutable'); END;
CREATE TRIGGER ruleset_doc_no_update BEFORE UPDATE ON ruleset_doc
BEGIN SELECT RAISE(ABORT, 'ruleset versions are immutable'); END;
CREATE TRIGGER ruleset_doc_no_delete BEFORE DELETE ON ruleset_doc
BEGIN SELECT RAISE(ABORT, 'ruleset versions are immutable'); END;
CREATE TRIGGER blob_no_update BEFORE UPDATE ON blob
BEGIN SELECT RAISE(ABORT, 'blobs are immutable'); END;
