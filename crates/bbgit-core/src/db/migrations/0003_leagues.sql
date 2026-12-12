-- Leagues pin one ruleset version; membership links site users to a league in a role.

CREATE TABLE league (
    id                  INTEGER PRIMARY KEY,
    slug                TEXT NOT NULL UNIQUE,
    name                TEXT NOT NULL,
    ruleset_version_id  TEXT NOT NULL REFERENCES ruleset_version (id),
    created_at          TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
) STRICT;

CREATE TABLE league_member (
    league_id  INTEGER NOT NULL REFERENCES league (id),
    user_id    INTEGER NOT NULL REFERENCES app_user (id),
    role       TEXT NOT NULL CHECK (role IN ('commissioner', 'coach')),
    added_at   TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    PRIMARY KEY (league_id, user_id, role)
) STRICT;

CREATE INDEX league_member_user ON league_member (user_id);
