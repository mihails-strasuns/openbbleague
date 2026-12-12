//! Site-wide user accounts.
//!
//! Users belong to the site as a whole; leagues only record memberships of existing users. Each
//! account gets an Ed25519 key pair when it is created (G4). The key is a sanity check against
//! accidents, not a security mechanism, so the secret key is stored next to the account.

use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use rusqlite::{OptionalExtension, params};

use serde_json::json;

use crate::actor::{Actor, Role};
use crate::event::{SITE_CHAIN, Workspace, owner_user};
use crate::ruleset::sha256_hex;
use crate::{ActionVerb, EventKind};
use crate::{Db, Error, Handle, ObjectId, Result, UserId};

/// A site user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct User {
    pub id: UserId,
    pub handle: Handle,
    pub display_name: String,
    pub is_site_admin: bool,
    pub public_key: [u8; 32],
    pub created_at: String,
    /// The user's object in the event store; set at account creation.
    pub object_id: Option<ObjectId>,
    /// A system account (the server): never a member, never acted as.
    pub is_system: bool,
}

impl User {
    /// The user's object id as text, for lookups in object state.
    pub fn object_str(&self) -> Option<&str> {
        self.object_id.as_ref().map(ObjectId::as_str)
    }

    /// Short, human-comparable fingerprint of the public key.
    pub fn fingerprint(&self) -> String {
        let hex = sha256_hex(&self.public_key);
        format!(
            "{}:{}:{}:{}",
            &hex[0..4],
            &hex[4..8],
            &hex[8..12],
            &hex[12..16]
        )
    }

    /// Check a signature made with this user's key.
    pub fn verify(&self, message: &[u8], signature: &[u8; 64]) -> bool {
        VerifyingKey::from_bytes(&self.public_key)
            .map(|key| {
                key.verify(message, &Signature::from_bytes(signature))
                    .is_ok()
            })
            .unwrap_or(false)
    }
}

const USER_SELECT: &str = "SELECT id, handle, display_name, is_site_admin, public_key, \
                           created_at, object_id, is_system FROM app_user";

fn user_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<User> {
    let key: Vec<u8> = row.get(4)?;
    Ok(User {
        id: row.get(0)?,
        handle: row.get(1)?,
        display_name: row.get(2)?,
        is_site_admin: row.get(3)?,
        public_key: key.try_into().unwrap_or([0; 32]),
        created_at: row.get(5)?,
        object_id: row.get(6)?,
        is_system: row.get(7)?,
    })
}

/// Handles are short lowercase identifiers: `[a-z][a-z0-9_-]{0,31}`.
pub fn validate_handle(handle: &str) -> Result<()> {
    validate_name("handle", handle)
}

/// Names (user handles, league slugs) may be any text: quote it on the command line when it has
/// spaces. They must be non-empty, have no surrounding whitespace or control characters, and be
/// at most 64 characters.
pub fn validate_name(kind: &str, name: &str) -> Result<()> {
    let problem = if name.is_empty() {
        Some("must not be empty")
    } else if name.trim() != name {
        Some("must not start or end with whitespace")
    } else if name.chars().any(char::is_control) {
        Some("must not contain control characters")
    } else if name.chars().count() > 64 {
        Some("must be at most 64 characters")
    } else {
        None
    };
    match problem {
        Some(p) => Err(Error::Invalid(format!("invalid {kind} '{name}': {p}"))),
        None => Ok(()),
    }
}

fn insert(
    db: &Db,
    creator: Option<&Actor>,
    handle: &str,
    display_name: &str,
    site_admin: bool,
) -> Result<User> {
    validate_handle(handle)?;
    validate_name("display name", display_name)?;
    if handle.starts_with('@') {
        return Err(Error::Invalid(format!(
            "invalid handle '{handle}': must not start with '@'"
        )));
    }
    insert_account(db, creator, handle, display_name, site_admin, false)
}

/// The server's handle. Ordinary handles cannot start with `@`, so it cannot be taken.
pub const SERVER_HANDLE: &str = "@server";

/// The server's account, created on first use: the identity that rolls dice away from the
/// table and signs those layers . Call it before opening a workspace.
pub fn server(db: &Db) -> Result<User> {
    if let Some(u) = find(db, SERVER_HANDLE)? {
        return Ok(u);
    }
    insert_account(db, None, SERVER_HANDLE, "bbgit server", false, true)
}

fn insert_account(
    db: &Db,
    creator: Option<&Actor>,
    handle: &str,
    display_name: &str,
    site_admin: bool,
    system: bool,
) -> Result<User> {
    if find(db, handle)?.is_some() {
        return Err(Error::Conflict(format!("user '{handle}' already exists")));
    }
    let mut secret = [0u8; 32];
    getrandom::fill(&mut secret)
        .map_err(|e| Error::Invalid(format!("no system randomness: {e}")))?;
    let signing = SigningKey::from_bytes(&secret);
    let mut ws = Workspace::begin(db, SITE_CHAIN)?;
    db.conn.execute(
        "INSERT INTO app_user (handle, display_name, is_site_admin, public_key, secret_key, \
         is_system) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            handle,
            display_name,
            site_admin,
            signing.verifying_key().to_bytes().to_vec(),
            secret.to_vec(),
            system
        ],
    )?;
    let row_id = db.conn.last_insert_rowid();
    attach_object(db, &mut ws, row_id, creator, handle, display_name)?;
    let actor = match creator {
        Some(a) => a.clone(),
        None if system => Actor::server(get_by_id(db, row_id)?, None),
        None => Actor::site_admin(get_by_id(db, row_id)?),
    };
    ws.commit(EventKind::UserNew, &actor, None, json!([]))?;
    get(db, handle)
}

/// Create a user's object through a `user.new` event on the site chain and link it.
fn attach_object(
    db: &Db,
    ws: &mut Workspace<'_>,
    row_id: i64,
    creator: Option<&Actor>,
    handle: &str,
    display_name: &str,
) -> Result<()> {
    let object: ObjectId = db.new_id()?;
    db.conn.execute(
        "UPDATE app_user SET object_id = ?1 WHERE id = ?2",
        params![object, row_id],
    )?;
    let user = get_by_id(db, row_id)?;
    let actor = match creator {
        Some(a) => a.clone(),
        None if user.is_system => Actor::server(user.clone(), None),
        None => Actor::site_admin(user.clone()),
    };
    ws.action(
        ActionVerb::New,
        Some(object.as_str()),
        "",
        handle,
        json!({}),
        owner_user(&actor)?,
    );
    ws.summarize(format!("user {handle} ({display_name})"))?;
    ws.create_with_id(
        "user",
        object,
        json!({ "handle": handle, "name": display_name }),
    )?;
    Ok(())
}

/// Give every account created before events existed its user object (run on open).
pub(crate) fn backfill(db: &Db) -> Result<()> {
    let missing: Vec<(i64, String, String)> = {
        let mut stmt = db.conn.prepare(
            "SELECT id, handle, display_name FROM app_user WHERE object_id IS NULL ORDER BY id",
        )?;
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?
    };
    for (row_id, handle, name) in missing {
        let mut ws = Workspace::begin(db, SITE_CHAIN)?;
        attach_object(db, &mut ws, row_id, None, &handle, &name)?;
        let user = get_by_id(db, row_id)?;
        ws.commit(
            EventKind::UserBackfill,
            &Actor::site_admin(user),
            None,
            json!([]),
        )?;
    }
    Ok(())
}

/// `user set HANDLE.FIELD VALUE` as a site user: only `HANDLE.name` can be set, by that user or
/// the site admin ([`rename`]).
pub fn set(db: &Db, actor: &Actor, path: &str, value: &str) -> Result<crate::event::Event> {
    let p = crate::team::Path::parse(path)?;
    let segs: Vec<&str> = p.segs.iter().map(|x| x.text.as_str()).collect();
    let [handle, "name"] = segs.as_slice() else {
        return Err(Error::NotFound(format!(
            "user field in '{path}' (only HANDLE.name can be set)"
        )));
    };
    rename(db, actor, handle, value)
}

/// Rename a user through a `user.set` event: the user themselves or the site admin.
pub fn rename(
    db: &Db,
    actor: &Actor,
    handle: &str,
    display_name: &str,
) -> Result<crate::event::Event> {
    let target = get(db, handle)?;
    if actor.user.id != target.id && actor.role != Role::SiteAdmin {
        return Err(Error::PermissionDenied(format!(
            "only {handle} or the site admin can rename {handle}"
        )));
    }
    validate_name("display name", display_name)?;
    let object = crate::event::user_object(&target)?;
    let mut ws = Workspace::begin(db, SITE_CHAIN)?;
    ws.action(
        ActionVerb::Set,
        Some(object.as_str()),
        "name",
        &format!("{handle}.name"),
        json!({}),
        owner_user(actor)?,
    );
    ws.summarize(format!("{handle}.name = {display_name}"))?;
    ws.set(object.as_str(), "name", json!(display_name))?;
    db.conn.execute(
        "UPDATE app_user SET display_name = ?1 WHERE id = ?2",
        params![display_name, target.id],
    )?;
    ws.commit(EventKind::UserSet, actor, None, json!([]))
}

/// Create the first account of a fresh site, as site admin. Refused once any user exists.
pub fn bootstrap_admin(db: &Db, handle: &str, display_name: &str) -> Result<User> {
    let count: i64 = db.conn.query_row(
        "SELECT count(*) FROM app_user WHERE is_system = 0",
        [],
        |r| r.get(0),
    )?;
    if count > 0 {
        return Err(Error::Conflict(
            "the site already has users; the site admin exists".into(),
        ));
    }
    let user = insert(db, None, handle, display_name, true)?;
    Ok(user)
}

/// Create a site account. Only the site admin can do this (for now).
pub fn create(db: &Db, actor: &Actor, handle: &str, display_name: &str) -> Result<User> {
    actor.require(Role::SiteAdmin, "creating users")?;
    insert(db, Some(actor), handle, display_name, false)
}

/// A user by handle, if present.
pub fn find(db: &Db, handle: &str) -> Result<Option<User>> {
    Ok(db
        .conn
        .query_row(
            &format!("{USER_SELECT} WHERE handle = ?1"),
            [handle],
            user_from_row,
        )
        .optional()?)
}

/// A user by handle.
pub fn get(db: &Db, handle: &str) -> Result<User> {
    find(db, handle)?.ok_or_else(|| Error::NotFound(format!("user '{handle}'")))
}

/// A user by id.
pub fn get_by_id(db: &Db, id: i64) -> Result<User> {
    db.conn
        .query_row(&format!("{USER_SELECT} WHERE id = ?1"), [id], user_from_row)
        .optional()?
        .ok_or_else(|| Error::NotFound(format!("user #{id}")))
}

/// Every site user, by handle (system accounts left out).
pub fn list(db: &Db) -> Result<Vec<User>> {
    let mut stmt = db.conn.prepare(&format!(
        "{USER_SELECT} WHERE is_system = 0 ORDER BY handle"
    ))?;
    Ok(stmt
        .query_map([], user_from_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?)
}

/// The first site admin, if any.
pub fn site_admin(db: &Db) -> Result<Option<User>> {
    Ok(db
        .conn
        .query_row(
            &format!("{USER_SELECT} WHERE is_site_admin = 1 ORDER BY id LIMIT 1"),
            [],
            user_from_row,
        )
        .optional()?)
}

/// Sign `message` with the user's key.
pub fn sign(db: &Db, user: &User, message: &[u8]) -> Result<[u8; 64]> {
    let secret: Vec<u8> = db.conn.query_row(
        "SELECT secret_key FROM app_user WHERE id = ?1",
        [user.id],
        |r| r.get(0),
    )?;
    let secret: [u8; 32] = secret
        .try_into()
        .map_err(|_| Error::Invalid(format!("corrupt key for '{}'", user.handle)))?;
    Ok(SigningKey::from_bytes(&secret).sign(message).to_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handles_are_validated() {
        for ok in [
            "alice",
            "Alice",
            "2fast",
            "with space",
            "émile",
            "Ира К.",
            &"a".repeat(64),
        ] {
            assert!(validate_handle(ok).is_ok(), "{ok}");
        }
        for bad in ["", " alice", "alice ", "a\tb", &"a".repeat(65)] {
            assert!(validate_handle(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn bootstrap_only_once() {
        let db = Db::open_in_memory().unwrap();
        let admin = bootstrap_admin(&db, "admin", "Admin").unwrap();
        assert!(admin.is_site_admin);
        assert!(matches!(
            bootstrap_admin(&db, "other", "Other"),
            Err(Error::Conflict(_))
        ));
    }

    #[test]
    fn only_site_admin_creates_users() {
        let db = Db::open_in_memory().unwrap();
        let admin = bootstrap_admin(&db, "admin", "Admin").unwrap();
        let alice = create(&db, &Actor::site_admin(admin), "alice", "Alice").unwrap();
        let err = create(&db, &Actor::site_user(alice), "bob", "Bob").unwrap_err();
        assert!(matches!(err, Error::PermissionDenied(_)), "{err}");
    }

    /// EVENT-013: A user's signing key exists from account creation, so a new user can submit a
    /// signed layer with no manual key setup.
    #[test]
    fn req_event_013_key_from_account_creation() {
        let db = Db::open_in_memory().unwrap();
        let admin = bootstrap_admin(&db, "admin", "Admin").unwrap();
        let alice = create(&db, &Actor::site_admin(admin.clone()), "alice", "Alice").unwrap();
        assert_ne!(alice.public_key, [0; 32]);
        assert_ne!(alice.public_key, admin.public_key);
        let sig = sign(&db, &alice, b"match result").unwrap();
        assert!(alice.verify(b"match result", &sig));
        assert!(!alice.verify(b"tampered result", &sig));
        assert!(!admin.verify(b"match result", &sig));
    }
}
