-- Site-wide user accounts. A key pair is generated at account creation (G4).

CREATE TABLE app_user (
    id             INTEGER PRIMARY KEY,
    handle         TEXT NOT NULL UNIQUE,
    display_name   TEXT NOT NULL,
    is_site_admin  INTEGER NOT NULL DEFAULT 0 CHECK (is_site_admin IN (0, 1)),
    public_key     BLOB NOT NULL CHECK (length(public_key) = 32),
    secret_key     BLOB NOT NULL CHECK (length(secret_key) = 32),
    created_at     TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
) STRICT;
