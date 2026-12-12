//! Multi-party events (G4).
//!
//! An event can name users who must sign it besides its actor. Until each has signed, or a
//! commissioner has, it is **pending**: its values are in the state but locked, so no later
//! event can build on them. Signing adds a signature over the event's hash, which sits outside
//! the hash, so it appends no event: an event is pending or complete, never in between. A
//! commissioner's correction of the whole pending event releases its locks.

use std::collections::BTreeSet;

use rusqlite::params;
use serde_json::Value;

use super::{EVENT_SELECT, Event, event_from_row, find, user_object, with_actions_raw};
use crate::EventKind;
use crate::actor::{Actor, Role};
use crate::{Db, Error, EventId, ObjectId, Result, id, user};

/// Where a multi-party event stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    /// Every required party signed, or a commissioner did (or only the actor was needed).
    Complete,
    /// Waiting for these users (objects) to sign.
    Pending { missing: Vec<ObjectId> },
    /// Inverted as a whole by the correction event `by`.
    Corrected { by: EventId },
}

/// A value a pending event changed: `field` of `object` (the empty field is the whole object).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lock {
    pub event: EventId,
    pub kind: EventKind,
    pub object: ObjectId,
    pub field: String,
}

/// Who signed an event, in which role, and when.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signature {
    pub user: ObjectId,
    pub role: Option<Role>,
    pub signed_at: Option<String>,
}

fn signed(db: &Db, event_id: &str) -> Result<Vec<Signature>> {
    let mut stmt = db.conn.prepare(
        "SELECT user, role, signed_at FROM event_signature WHERE event_id = ?1 ORDER BY rowid",
    )?;
    Ok(stmt
        .query_map([event_id], |r| {
            Ok(Signature {
                user: r.get(0)?,
                role: r.get(1)?,
                signed_at: r.get(2)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}

/// The correction that inverted `event` as a whole, if any.
fn corrected_by(db: &Db, chain: &str, event: &str) -> Result<Option<EventId>> {
    let mut stmt = db.conn.prepare(
        "SELECT id, corrects FROM event WHERE chain = ?1 AND corrects != '[]' ORDER BY seq",
    )?;
    let rows = stmt
        .query_map([chain], |r| {
            Ok((r.get::<_, EventId>(0)?, r.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (id, corrects) in rows {
        let list: Value = serde_json::from_str(&corrects)?;
        let whole = list.as_array().into_iter().flatten().any(|c| {
            c.get("event").and_then(Value::as_str) == Some(event)
                && c.get("action").is_none_or(Value::is_null)
        });
        if whole {
            return Ok(Some(id));
        }
    }
    Ok(None)
}

/// Where `event` stands now.
pub fn status(db: &Db, event: &Event) -> Result<Status> {
    if event.signers.is_empty() {
        return Ok(Status::Complete);
    }
    if let Some(by) = corrected_by(db, event.chain.as_str(), event.id.as_str())? {
        return Ok(Status::Corrected { by });
    }
    let signatures = signed(db, event.id.as_str())?;
    if signatures
        .iter()
        .any(|s| s.role == Some(Role::Commissioner))
    {
        return Ok(Status::Complete);
    }
    let have: BTreeSet<&str> = signatures.iter().map(|s| s.user.as_str()).collect();
    let missing: Vec<ObjectId> = event
        .signers
        .iter()
        .filter(|u| !have.contains(u.as_str()))
        .cloned()
        .collect();
    Ok(if missing.is_empty() {
        Status::Complete
    } else {
        Status::Pending { missing }
    })
}

/// The signatures on an event, with role and time, in the order they were given.
pub fn signed_by(db: &Db, event_id: &str) -> Result<Vec<Signature>> {
    signed(db, event_id)
}

/// The pending events of a chain, oldest first, with their actions.
pub fn pending(db: &Db, chain: &str) -> Result<Vec<Event>> {
    let mut stmt = db.conn.prepare(&format!(
        "{EVENT_SELECT} WHERE chain = ?1 AND signers != '[]' ORDER BY seq"
    ))?;
    let events = stmt
        .query_map([chain], event_from_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut out = Vec::new();
    for e in events {
        if matches!(status(db, &e)?, Status::Pending { .. }) {
            out.push(e);
        }
    }
    with_actions_raw(db, out)
}

/// Every value locked by a pending event of the chain.
pub fn locks(db: &Db, chain: &str) -> Result<Vec<Lock>> {
    Ok(pending(db, chain)?
        .iter()
        .flat_map(|e| {
            e.actions.iter().flat_map(|a| &a.changes).map(|c| Lock {
                event: e.id.clone(),
                kind: e.kind,
                object: c.object_id.clone(),
                field: if c.op == super::Op::Create {
                    String::new()
                } else {
                    c.field.clone()
                },
            })
        })
        .collect())
}

/// The `completes` input of the layer a completed event triggers: the event and the signatures
/// that completed it. Signatures sit outside the hash; this puts the completion inside the chain,
/// and `event verify` requires it of every complete multi-party event.
pub fn completion(db: &Db, event: &Event) -> Result<Value> {
    let signatures: Vec<Value> = signed(db, event.id.as_str())?
        .into_iter()
        .map(|s| serde_json::json!({ "user": s.user, "role": s.role, "signed_at": s.signed_at }))
        .collect();
    Ok(serde_json::json!({ "result": event.id, "signatures": signatures }))
}

/// The outcome of [`sign`].
#[derive(Clone, Debug)]
pub struct Signed {
    pub event: Event,
    /// This signature completed the event: its follow-up (the server's rolls for a match) is
    /// due now, in the same transaction, with [`completion`] as an input.
    pub completed: bool,
}

/// Sign a pending event on `chain`. A required signer may sign once; a commissioner may sign
/// any pending event, which completes it as recorded. Signing appends no event.
pub fn sign(db: &Db, actor: &Actor, chain: &str, spec: &str) -> Result<Signed> {
    let event = find(db, chain, spec)?;
    let me = user_object(&actor.user)?;
    match status(db, &event)? {
        Status::Complete => {
            return Err(Error::Conflict(format!(
                "e:{} ({}) is complete already; nothing to sign",
                event.short_id(),
                event.kind
            )));
        }
        Status::Corrected { by } => {
            return Err(Error::Conflict(format!(
                "e:{} ({}) was corrected by e:{}; it cannot be signed",
                event.short_id(),
                event.kind,
                id::short(by.as_str())
            )));
        }
        Status::Pending { missing } => {
            let already = signed(db, event.id.as_str())?.iter().any(|s| s.user == me);
            if already && actor.role != Role::Commissioner {
                return Err(Error::Conflict(format!(
                    "{} has signed e:{} already",
                    actor.user.handle,
                    event.short_id()
                )));
            }
            if !missing.contains(&me) && actor.role != Role::Commissioner {
                return Err(Error::PermissionDenied(format!(
                    "{} is not asked to sign e:{} ({})",
                    actor.user.handle,
                    event.short_id(),
                    event.kind
                )));
            }
        }
    }
    let signature = user::sign(db, &actor.user, event.hash.as_bytes())?;
    let now: String =
        db.conn
            .query_row("SELECT strftime('%Y-%m-%dT%H:%M:%fZ', 'now')", [], |r| {
                r.get(0)
            })?;
    // A commissioner who submitted the event and now signs again replaces nothing: the row is
    // keyed by user, so their signature is updated to the commissioner role.
    db.conn.execute(
        "INSERT INTO event_signature (event_id, user, signature, role, signed_at) \
         VALUES (?1, ?2, ?3, ?4, ?5) \
         ON CONFLICT (event_id, user) DO UPDATE SET role = ?4, signed_at = ?5",
        params![event.id, me, signature.to_vec(), actor.role.as_str(), now],
    )?;
    let completed = status(db, &event)? == Status::Complete;
    Ok(Signed { event, completed })
}
