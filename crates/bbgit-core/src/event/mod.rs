//! Events and layers (G2, G3, G4).
//!
//! Every command that changes state builds one event in a [`Workspace`]: one or more actions,
//! each with its changes. Committing appends the event to its chain (a league, or the site),
//! hashes it together with its parent's hash, signs it with the actor's key and updates the
//! state cache. Objects have no data columns: their state at any position is the fold of their
//! changes up to it.

mod correct;
pub mod expr;
pub mod ops;
mod sign;

use std::collections::{BTreeMap, BTreeSet, HashMap};

use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

pub use correct::{CorrectTarget, Replacement, correct};
pub use ops::{Op, cell_value, get as ops_get};
pub use sign::{
    Lock, Signature, Signed, Status, completion, locks, pending, sign, signed_by, status,
};

use crate::actor::{Actor, Role};
use crate::ruleset::{canonical, sha256_hex};
use crate::user::{self, User};
use crate::{ActionVerb, ChainId, Db, Error, EventId, EventKind, ObjectId, Result, id};

/// The chain of events outside any league (user accounts).
pub const SITE_CHAIN: &str = "site";
/// Version of the hashed encoding. Version 2 adds the required signers.
const HASH_V: i64 = 2;
const GENESIS: &str = "0000000000000000000000000000000000000000000000000000000000000000";

/// Who decided an action (G4): a person in a role, or a rule with the inputs it ran on.
///
/// Stored as `{"kind": <role>, "user": <object>}` or `{"kind": "rule", "rule": .., "inputs": ..}`.
#[derive(Clone, Debug, PartialEq)]
pub enum Owner {
    Person { role: Role, user: ObjectId },
    Rule { rule: String, inputs: Value },
}

impl Owner {
    /// The stored kind: the person's role, or `rule`.
    pub fn kind(&self) -> &'static str {
        match self {
            Owner::Person { role, .. } => role.as_str(),
            Owner::Rule { .. } => "rule",
        }
    }

    pub fn user(&self) -> Option<&ObjectId> {
        match self {
            Owner::Person { user, .. } => Some(user),
            Owner::Rule { .. } => None,
        }
    }

    pub fn rule(&self) -> Option<&str> {
        match self {
            Owner::Rule { rule, .. } => Some(rule),
            Owner::Person { .. } => None,
        }
    }

    /// A rule's inputs (`Null` for a person).
    pub fn inputs(&self) -> &Value {
        match self {
            Owner::Rule { inputs, .. } => inputs,
            Owner::Person { .. } => &Value::Null,
        }
    }

    pub fn to_value(&self) -> Value {
        match self {
            Owner::Person { role, user } => json!({ "kind": role.as_str(), "user": user }),
            Owner::Rule { rule, inputs } => {
                json!({ "kind": "rule", "rule": rule, "inputs": inputs })
            }
        }
    }

    /// An owner as stored; `None` for anything else.
    pub fn from_value(v: &Value) -> Option<Self> {
        match v["kind"].as_str()? {
            "rule" => Some(Owner::Rule {
                rule: v["rule"].as_str()?.to_owned(),
                inputs: v["inputs"].clone(),
            }),
            kind => Some(Owner::Person {
                role: Role::from_stored(kind)?,
                user: ObjectId::from(v["user"].as_str()?),
            }),
        }
    }
}

impl serde::Serialize for Owner {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        self.to_value().serialize(s)
    }
}

/// The acting person as an action's owner.
pub fn owner_user(actor: &Actor) -> Result<Owner> {
    Ok(Owner::Person {
        role: actor.role,
        user: user_object(&actor.user)?,
    })
}

/// An owner that is a rule, e.g. the casualty table with its rolls.
pub fn owner_rule(rule: &str, inputs: Value) -> Owner {
    Owner::Rule {
        rule: rule.to_owned(),
        inputs,
    }
}

pub(crate) fn user_object(user: &User) -> Result<ObjectId> {
    user.object_id.clone().ok_or_else(|| {
        Error::Invalid(format!(
            "user '{}' has no object yet; reopen the database to backfill it",
            user.handle
        ))
    })
}

/// One stored change.
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    pub idx: usize,
    pub object_id: ObjectId,
    pub op: Op,
    pub field: String,
    pub value: Value,
    pub prev: Value,
    pub inverts: Option<Value>,
}

/// One stored action: a step of an event with its own owner, inputs and warnings.
#[derive(Clone, Debug, PartialEq)]
pub struct Action {
    pub idx: usize,
    pub verb: ActionVerb,
    pub target_object: Option<ObjectId>,
    pub target_field: String,
    pub typed_path: String,
    pub inputs: Value,
    pub owner: Owner,
    /// Warnings as stored: each a plain string or a template like a summary's (see
    /// [`render_summary`]), so the rule values it mentions are references.
    pub warning_parts: Vec<Value>,
    /// The warnings rendered under the rules in force (not stored).
    pub warnings: Vec<String>,
    pub changes: Vec<Change>,
    /// The summary rendered under the rules in force (not stored: see [`Action::summary`]).
    pub text: String,
}

impl Action {
    /// Whether the action targets `object`.
    pub fn targets(&self, object: &str) -> bool {
        self.target_object.as_ref().is_some_and(|t| t == object)
    }

    /// The human summary of the action. A summary is stored as a template (see
    /// [`render_summary`]) whose rule values are filled in when the event is built or loaded;
    /// an old or literal-only summary is a plain string.
    pub fn summary(&self) -> &str {
        if !self.text.is_empty() {
            return &self.text;
        }
        self.inputs
            .get("summary")
            .and_then(Value::as_str)
            .unwrap_or("")
    }
}

/// One rendered part of a summary template.
fn format_part(v: &Value, fmt: Option<&str>) -> String {
    match (fmt, v.as_i64()) {
        (Some("money"), Some(n)) => crate::Money::gp(n).to_string(),
        (Some("signed_money"), Some(n)) => crate::Money::gp(n).signed(),
        (Some("signed"), Some(n)) => format!("{n:+}"),
        _ => match v {
            Value::String(s) => s.clone(),
            Value::Null => "?".into(),
            other => other.to_string(),
        },
    }
}

/// Render a stored summary or warning template. Parts are literal strings, rule references
/// `{"$rule": ref, "default"?, "fmt"?}` or other expressions over rule values, and `{"$change": i, "field"?, "fmt"?}`: what change `i`
/// of the same action applied (a field of it, for a created object or pushed element). `fmt` is
/// `money`, `signed_money` or `signed`.
pub fn render_summary(
    parts: &[Value],
    mut rule: impl FnMut(&Value) -> Option<Value>,
    change: impl Fn(usize) -> Option<Value>,
) -> String {
    let mut out = String::new();
    for part in parts {
        let fmt = part.get("fmt").and_then(Value::as_str);
        match part {
            Value::String(s) => out.push_str(s),
            Value::Object(m) if m.contains_key("$change") => {
                let i = m["$change"].as_u64().unwrap_or(0) as usize;
                let v = change(i).map(|v| match m.get("field").and_then(Value::as_str) {
                    Some(f) => ops::get(&v, f).cloned().unwrap_or(Value::Null),
                    None => v,
                });
                out.push_str(&format_part(&v.unwrap_or(Value::Null), fmt));
            }
            // A rule reference or any expression over rule values (`$mul`, `$sum`).
            Value::Object(m) if m.keys().any(|k| k.starts_with('$')) => {
                let mut expr = m.clone();
                expr.remove("fmt");
                let v = rule(&Value::Object(expr)).unwrap_or(Value::Null);
                out.push_str(&format_part(&v, fmt));
            }
            other => out.push_str(&other.to_string()),
        }
    }
    out
}

/// One stored event with its layer.
#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    pub id: EventId,
    pub chain: ChainId,
    pub seq: i64,
    pub kind: EventKind,
    /// The acting user's object.
    pub actor_user: ObjectId,
    pub actor_role: Role,
    pub reason: Option<String>,
    pub corrects: Value,
    pub created_at: String,
    pub parent_hash: String,
    pub hash: String,
    /// Version of the hashed encoding this event was stored with.
    pub hash_v: i64,
    /// Users (objects) who must sign the event for it to be complete, besides the actor; empty
    /// for an event only its actor decides. See [`status`].
    pub signers: Vec<ObjectId>,
    pub actions: Vec<Action>,
}

impl Event {
    pub fn short_id(&self) -> &str {
        self.id.short()
    }

    pub fn warnings(&self) -> impl Iterator<Item = &String> {
        self.actions.iter().flat_map(|a| a.warnings.iter())
    }

    /// Every object a change of this event touched.
    pub fn objects(&self) -> BTreeSet<&str> {
        self.actions
            .iter()
            .flat_map(|a| a.changes.iter().map(|c| c.object_id.as_str()))
            .collect()
    }

    fn hashed(&self) -> Value {
        let mut v = json!({
            "hash_v": self.hash_v,
            "id": self.id,
            "chain": self.chain,
            "seq": self.seq,
            "type": self.kind,
            "actor_user": self.actor_user,
            "actor_role": self.actor_role,
            "reason": self.reason,
            "corrects": self.corrects,
            "created_at": self.created_at,
            "parent_hash": self.parent_hash,
            "actions": self.actions.iter().map(|a| json!({
                "idx": a.idx,
                "verb": a.verb,
                "target_object": a.target_object,
                "target_field": a.target_field,
                "typed_path": a.typed_path,
                "inputs": a.inputs,
                "owner": a.owner,
                "warnings": a.warning_parts,
                "changes": a.changes.iter().map(|c| json!({
                    "idx": c.idx,
                    "object_id": c.object_id,
                    "op": c.op.as_str(),
                    "field": c.field,
                    "value": c.value,
                    "prev": c.prev,
                    "inverts": c.inverts,
                })).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
        });
        if self.hash_v >= 2 {
            v["signers"] = json!(self.signers);
        }
        v
    }

    fn compute_hash(&self) -> String {
        sha256_hex(canonical(&self.hashed()).as_bytes())
    }
}

/// An open transaction that builds one event. Every change is applied to a working copy of the
/// touched objects' states as it is added, so later changes see earlier ones, and nonsense is
/// refused before anything is stored. Dropping a workspace without committing rolls back.
pub struct Workspace<'a> {
    db: &'a Db,
    chain: ChainId,
    event_id: EventId,
    states: HashMap<String, Value>,
    kinds: HashMap<String, String>,
    created: Vec<String>,
    actions: Vec<Action>,
    elements: usize,
    open: bool,
    /// Part of a [`Db::transaction`]: the transaction is the caller's.
    nested: bool,
    signers: Vec<ObjectId>,
    resolver: expr::Resolver<'a>,
}

impl<'a> Workspace<'a> {
    /// Start building an event on `chain`. Takes the write lock (`BEGIN IMMEDIATE`).
    pub fn begin(db: &'a Db, chain: &str) -> Result<Self> {
        let nested = db.in_tx.get();
        if !nested {
            db.conn
                .execute_batch("BEGIN IMMEDIATE; PRAGMA defer_foreign_keys = ON;")?;
        }
        let event_id = match db.new_id() {
            Ok(id) => id,
            Err(e) => {
                if !nested {
                    let _ = db.conn.execute_batch("ROLLBACK");
                }
                return Err(e);
            }
        };
        Ok(Workspace {
            db,
            chain: chain.into(),
            event_id,
            states: HashMap::new(),
            kinds: HashMap::new(),
            created: Vec::new(),
            actions: Vec::new(),
            elements: 0,
            open: true,
            nested,
            signers: Vec::new(),
            resolver: expr::Resolver::new(db),
        })
    }

    /// Users (objects) who must also sign this event before it is complete (G4). Until they
    /// have, the event is pending and the values it changes are locked.
    pub fn require_signers(&mut self, signers: Vec<ObjectId>) {
        self.signers = signers;
    }

    pub fn db(&self) -> &'a Db {
        self.db
    }

    pub fn chain(&self) -> &str {
        self.chain.as_str()
    }

    /// The current working state of an object.
    pub fn state(&mut self, object: impl AsRef<str>) -> Result<&Value> {
        let object = object.as_ref();
        if !self.states.contains_key(object) {
            let row: Option<(String, String)> = self
                .db
                .conn
                .query_row(
                    "SELECT s.state, o.kind FROM object_state s JOIN object o ON o.id = s.object_id \
                     WHERE s.object_id = ?1",
                    [object],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let (state, kind) =
                row.ok_or_else(|| Error::NotFound(format!("object @{}", id::short(object))))?;
            self.states
                .insert(object.to_owned(), serde_json::from_str(&state)?);
            self.kinds.insert(object.to_owned(), kind);
        }
        Ok(&self.states[object])
    }

    /// Objects this event has loaded or changed, with their working states.
    pub fn working_states(&self) -> impl Iterator<Item = (&String, &Value)> {
        self.states.iter()
    }

    /// The actions built so far.
    pub fn actions(&self) -> &[Action] {
        &self.actions
    }

    /// Start a new action; the changes that follow belong to it.
    pub fn action(
        &mut self,
        verb: ActionVerb,
        target: Option<&str>,
        field: &str,
        typed_path: &str,
        inputs: Value,
        owner: Owner,
    ) {
        self.actions.push(Action {
            idx: self.actions.len(),
            verb,
            target_object: target.map(ObjectId::from),
            target_field: field.to_owned(),
            typed_path: typed_path.to_owned(),
            inputs,
            owner,
            warning_parts: Vec::new(),
            warnings: Vec::new(),
            changes: Vec::new(),
            text: String::new(),
        });
    }

    fn current(&mut self) -> Result<&mut Action> {
        self.actions
            .last_mut()
            .ok_or_else(|| Error::Invalid("a change needs an action".into()))
    }

    /// Set the summary of the current action.
    pub fn summarize(&mut self, summary: impl Into<String>) -> Result<()> {
        let a = self.current()?;
        if let Value::Object(m) = &mut a.inputs {
            m.insert("summary".into(), Value::String(summary.into()));
        } else {
            a.inputs = json!({ "summary": summary.into() });
        }
        Ok(())
    }

    /// Set the summary of the current action as a template (see [`render_summary`]): what is
    /// stored refers to the rules, and the text is rendered under the rules in force here.
    pub fn summarize_parts(&mut self, parts: Vec<Value>) -> Result<()> {
        let text = self.render_now(&parts)?;
        let a = self.current()?;
        if !a.inputs.is_object() {
            a.inputs = json!({});
        }
        a.inputs
            .as_object_mut()
            .expect("just made an object")
            .insert("summary".into(), Value::Array(parts));
        a.text = text;
        Ok(())
    }

    fn resolver_value(&self, event: &EventId, action: usize, change: usize) -> Option<Value> {
        self.resolver
            .resolved
            .get(&(event.clone(), action, change))
            .cloned()
    }

    /// The index of the current action's latest change, for a summary part that shows it.
    pub fn last_change(&self) -> Result<usize> {
        self.actions
            .last()
            .and_then(|a| a.changes.len().checked_sub(1))
            .ok_or_else(|| Error::Invalid("no change to refer to".into()))
    }

    /// Record an input of the current action (dice, choices, rule values used).
    pub fn input(&mut self, key: &str, value: Value) -> Result<()> {
        let a = self.current()?;
        if !a.inputs.is_object() {
            a.inputs = json!({});
        }
        a.inputs
            .as_object_mut()
            .expect("just made an object")
            .insert(key.to_owned(), value);
        Ok(())
    }

    fn action_at(&mut self, action: usize) -> Result<&mut Action> {
        self.actions
            .get_mut(action)
            .ok_or_else(|| Error::Invalid(format!("no action {action} in this event")))
    }

    /// [`Workspace::input`] on an earlier action of this event.
    pub fn input_at(&mut self, action: usize, key: &str, value: Value) -> Result<()> {
        let a = self.action_at(action)?;
        if !a.inputs.is_object() {
            a.inputs = json!({});
        }
        a.inputs
            .as_object_mut()
            .expect("just made an object")
            .insert(key.to_owned(), value);
        Ok(())
    }

    /// A literal summary on an earlier action of this event.
    pub fn summarize_at(&mut self, action: usize, summary: String) -> Result<()> {
        let a = self.action_at(action)?;
        a.text = summary.clone();
        if !a.inputs.is_object() {
            a.inputs = json!({});
        }
        a.inputs
            .as_object_mut()
            .expect("just made an object")
            .insert("summary".into(), Value::String(summary));
        Ok(())
    }

    /// A plain-text warning on an earlier action of this event.
    pub fn warn_at(&mut self, action: usize, warning: String) -> Result<()> {
        let a = self.action_at(action)?;
        a.warning_parts.push(Value::String(warning.clone()));
        a.warnings.push(warning);
        Ok(())
    }

    /// Record a warning on the current action: a rule breach that was waved through. Plain text;
    /// a warning that mentions rule values uses [`Workspace::warn_parts`].
    pub fn warn(&mut self, warning: impl Into<String>) -> Result<()> {
        let text = warning.into();
        let a = self.current()?;
        a.warning_parts.push(Value::String(text.clone()));
        a.warnings.push(text);
        Ok(())
    }

    /// Record a warning as a template (see [`render_summary`]): what is stored refers to the
    /// rules, and the text is rendered under the rules in force here.
    pub fn warn_parts(&mut self, parts: Vec<Value>) -> Result<()> {
        let text = self.render_now(&parts)?;
        let a = self.current()?;
        a.warning_parts.push(Value::Array(parts));
        a.warnings.push(text);
        Ok(())
    }

    /// Render a template for the current action under the rules in force here.
    fn render_now(&mut self, parts: &[Value]) -> Result<String> {
        let chain = self.chain.clone();
        let league = self.state(chain.as_str()).ok().cloned();
        let event = self.event_id.clone();
        let action = self.current()?.clone();
        let resolved: HashMap<usize, Value> = action
            .changes
            .iter()
            .map(|c| {
                let r = self.resolver_value(&event, action.idx, c.idx);
                (c.idx, r.unwrap_or_else(|| c.value.clone()))
            })
            .collect();
        let resolver = &mut self.resolver;
        Ok(render_summary(
            parts,
            |part| resolver.resolve(league.as_ref(), part).ok(),
            |i| resolved.get(&i).cloned(),
        ))
    }

    fn record(
        &mut self,
        object: &str,
        op: Op,
        field: &str,
        value: Value,
        prev_in: Value,
        inverts: Option<Value>,
    ) -> Result<Value> {
        let (action_idx, change_idx) = {
            let a = self.current()?;
            (a.idx, a.changes.len())
        };
        // Rule references resolve under the rules in force here, exactly as replay resolves them.
        let resolved = if expr::has_expr(&value) {
            let chain = self.chain.clone();
            let league = self.state(chain.as_str()).ok().cloned();
            let r = self.resolver.resolve(league.as_ref(), &value)?;
            self.resolver
                .resolved
                .insert((self.event_id.clone(), action_idx, change_idx), r.clone());
            Some(r)
        } else {
            None
        };
        let applied = resolved.as_ref().unwrap_or(&value);
        let state = if op == Op::Create {
            self.states.entry(object.to_owned()).or_insert(json!({}))
        } else {
            self.state(object)?;
            self.states.get_mut(object).expect("loaded above")
        };
        let prev = ops::apply(state, op, field, applied, &prev_in)?;
        let action = self.current()?;
        let idx = action.changes.len();
        action.changes.push(Change {
            idx,
            object_id: object.into(),
            op,
            field: field.to_owned(),
            value,
            prev: prev.clone(),
            inverts,
        });
        Ok(prev)
    }

    /// Create an object of `kind` with an initial state; returns its id.
    pub fn create(&mut self, kind: &str, initial: Value) -> Result<ObjectId> {
        let object = self.db.new_id()?;
        self.create_with_id(kind, object, initial)
    }

    /// Create an object whose id was drawn in advance (a league, whose id names its chain).
    pub fn create_with_id(
        &mut self,
        kind: &str,
        object: ObjectId,
        initial: Value,
    ) -> Result<ObjectId> {
        self.kinds
            .insert(object.as_str().to_owned(), kind.to_owned());
        self.created.push(object.as_str().to_owned());
        let mut initial = initial;
        if let Value::Object(m) = &mut initial {
            m.insert("kind".into(), Value::String(kind.to_owned()));
        }
        self.record(object.as_str(), Op::Create, "", initial, Value::Null, None)?;
        Ok(object)
    }

    pub fn set(&mut self, object: impl AsRef<str>, field: &str, value: Value) -> Result<()> {
        let object = object.as_ref();
        self.record(object, Op::Set, field, value, Value::Null, None)
            .map(drop)
    }

    pub fn unset(&mut self, object: impl AsRef<str>, field: &str) -> Result<()> {
        let object = object.as_ref();
        self.record(object, Op::Unset, field, Value::Null, Value::Null, None)
            .map(drop)
    }

    pub fn add(&mut self, object: impl AsRef<str>, field: &str, n: i64) -> Result<()> {
        let object = object.as_ref();
        self.record(object, Op::Add, field, json!(n), Value::Null, None)
            .map(drop)
    }

    /// Adjust a number by an expression over rule values (see [`expr`]); returns what it
    /// resolved to here.
    pub fn add_expr(&mut self, object: impl AsRef<str>, field: &str, e: Value) -> Result<i64> {
        let object = object.as_ref();
        let mut resolver_key = None;
        if let Some(a) = self.actions.last() {
            resolver_key = Some((self.event_id.clone(), a.idx, a.changes.len()));
        }
        self.record(object, Op::Add, field, e, Value::Null, None)?;
        Ok(resolver_key
            .and_then(|k| self.resolver.resolved.get(&k))
            .and_then(Value::as_i64)
            .unwrap_or(0))
    }

    /// Resolve an expression under the rules in force now, without recording anything.
    pub fn eval(&mut self, e: &Value) -> Result<Value> {
        let chain = self.chain.clone();
        let league = self.state(chain.as_str()).ok().cloned();
        self.resolver.resolve(league.as_ref(), e)
    }

    /// Make an earlier change's resolved value known, for an inverse that refers to it.
    pub(crate) fn know(&mut self, key: expr::ChangeKey, value: Value) {
        self.resolver.resolved.insert(key, value);
    }

    /// Append an element (an object); it gets a fresh element id, which is returned.
    pub fn push(&mut self, object: impl AsRef<str>, field: &str, element: Value) -> Result<String> {
        let object = object.as_ref();
        let mut element = element;
        let element_id = format!("{}-{}", &self.event_id.as_str()[..12], self.elements);
        self.elements += 1;
        element
            .as_object_mut()
            .ok_or_else(|| Error::Invalid("a list element must be an object".into()))?
            .insert("id".into(), Value::String(element_id.clone()));
        self.record(object, Op::Push, field, element, Value::Null, None)?;
        Ok(element_id)
    }

    pub fn pull(&mut self, object: impl AsRef<str>, field: &str, element_id: &str) -> Result<()> {
        let object = object.as_ref();
        self.record(
            object,
            Op::Pull,
            field,
            json!(element_id),
            Value::Null,
            None,
        )
        .map(drop)
    }

    pub fn cell_set(&mut self, object: impl AsRef<str>, field: &str, value: i64) -> Result<()> {
        let object = object.as_ref();
        self.record(object, Op::CellSet, field, json!(value), Value::Null, None)
            .map(drop)
    }

    pub fn cell_add(&mut self, object: impl AsRef<str>, field: &str, n: i64) -> Result<()> {
        let object = object.as_ref();
        self.record(object, Op::CellAdd, field, json!(n), Value::Null, None)
            .map(drop)
    }

    /// Record an inverse change (corrections only).
    pub(crate) fn inverse(
        &mut self,
        object: &str,
        op: Op,
        field: &str,
        value: Value,
        prev: Value,
        inverts: Value,
    ) -> Result<()> {
        self.record(object, op, field, value, prev, Some(inverts))
            .map(drop)
    }

    /// Append the event. `kind` is the event type, e.g. `team.buy`.
    pub fn commit(
        mut self,
        kind: EventKind,
        actor: &Actor,
        reason: Option<&str>,
        corrects: Value,
    ) -> Result<Event> {
        let result = self.commit_inner(kind, actor, reason, corrects);
        if result.is_err() && !self.nested {
            let _ = self.db.conn.execute_batch("ROLLBACK");
        }
        if !self.nested || result.is_ok() {
            self.db.reset_issued();
        }
        self.open = false;
        result
    }

    fn commit_inner(
        &mut self,
        kind: EventKind,
        actor: &Actor,
        reason: Option<&str>,
        corrects: Value,
    ) -> Result<Event> {
        if self.actions.is_empty() {
            return Err(Error::Invalid("an event needs at least one action".into()));
        }
        self.check_locks(&corrects)?;
        let conn = &self.db.conn;
        let head: Option<(i64, String)> = conn
            .query_row(
                "SELECT seq, hash FROM event WHERE chain = ?1 ORDER BY seq DESC LIMIT 1",
                [&self.chain],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let (seq, parent_hash) = match head {
            Some((s, h)) => (s + 1, h),
            None => (1, GENESIS.to_owned()),
        };
        let created_at: String =
            conn.query_row("SELECT strftime('%Y-%m-%dT%H:%M:%fZ', 'now')", [], |r| {
                r.get(0)
            })?;
        let mut event = Event {
            id: self.event_id.clone(),
            chain: self.chain.clone(),
            seq,
            kind,
            actor_user: user_object(&actor.user)?,
            actor_role: actor.role,
            reason: reason.map(str::to_owned),
            corrects,
            created_at,
            parent_hash,
            hash: String::new(),
            hash_v: HASH_V,
            signers: self.signers.clone(),
            actions: std::mem::take(&mut self.actions),
        };
        event.hash = event.compute_hash();
        let signature = user::sign(self.db, &actor.user, event.hash.as_bytes())?;

        conn.execute(
            "INSERT INTO event (id, chain, seq, type, actor_user, actor_role, reason, corrects, \
             created_at, hash_v, parent_hash, hash, signers) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![
                event.id,
                event.chain,
                event.seq,
                event.kind,
                event.actor_user,
                event.actor_role,
                event.reason,
                event.corrects.to_string(),
                event.created_at,
                HASH_V,
                event.parent_hash,
                event.hash,
                serde_json::to_string(&event.signers)?
            ],
        )?;
        for object in &self.created {
            conn.execute(
                "INSERT INTO object (id, kind, chain, created_by) VALUES (?1, ?2, ?3, ?4)",
                params![object, self.kinds[object], event.chain, event.id],
            )?;
        }
        for a in &event.actions {
            conn.execute(
                "INSERT INTO action (event_id, idx, verb, target_object, target_field, \
                 typed_path, inputs, owner, warnings) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    event.id,
                    a.idx as i64,
                    a.verb,
                    a.target_object,
                    a.target_field,
                    a.typed_path,
                    a.inputs.to_string(),
                    a.owner.to_value().to_string(),
                    serde_json::to_string(&a.warning_parts)?
                ],
            )?;
            for c in &a.changes {
                conn.execute(
                    "INSERT INTO change (event_id, action_idx, idx, object_id, op, field, value, \
                     prev, inverts) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                    params![
                        event.id,
                        a.idx as i64,
                        c.idx as i64,
                        c.object_id,
                        c.op.as_str(),
                        c.field,
                        c.value.to_string(),
                        c.prev.to_string(),
                        c.inverts.as_ref().map(Value::to_string)
                    ],
                )?;
            }
        }
        conn.execute(
            "INSERT INTO event_signature (event_id, user, signature, role, signed_at) \
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                event.id,
                event.actor_user,
                signature.to_vec(),
                event.actor_role,
                event.created_at
            ],
        )?;
        for object in event.objects() {
            conn.execute(
                "INSERT INTO object_state (object_id, event_id, state) VALUES (?1, ?2, ?3) \
                 ON CONFLICT (object_id) DO UPDATE SET event_id = ?2, state = ?3",
                params![object, event.id, self.states[object].to_string()],
            )?;
        }
        if !self.nested {
            conn.execute_batch("COMMIT")?;
        }
        Ok(event)
    }

    /// Refuse a change to a value a pending event changed (EVENT-031), unless this event is the
    /// correction of that whole pending event.
    fn check_locks(&self, corrects: &Value) -> Result<()> {
        let corrected: BTreeSet<&str> = corrects
            .as_array()
            .into_iter()
            .flatten()
            .filter(|c| c.get("action").is_none_or(Value::is_null))
            .filter_map(|c| c.get("event").and_then(Value::as_str))
            .collect();
        let locks = locks(self.db, self.chain.as_str())?;
        if locks.is_empty() {
            return Ok(());
        }
        for c in self.actions.iter().flat_map(|a| &a.changes) {
            if c.op == Op::Create {
                continue;
            }
            if let Some(l) = locks.iter().find(|l| {
                !corrected.contains(l.event.as_str())
                    && l.object == c.object_id
                    && fields_overlap(&l.field, &c.field)
            }) {
                let name = self
                    .states
                    .get(c.object_id.as_str())
                    .and_then(|s| s.get("name"))
                    .and_then(Value::as_str)
                    .map(|n| format!("'{n}'"))
                    .unwrap_or_else(|| format!("@{}", c.object_id.short()));
                let field = if c.field.is_empty() {
                    String::new()
                } else {
                    format!(".{}", c.field)
                };
                return Err(Error::Conflict(format!(
                    "{name}{field} is locked by the pending e:{} ({}) until it is signed",
                    id::short(l.event.as_str()),
                    l.kind
                )));
            }
        }
        Ok(())
    }
}

/// Whether two field paths name the same value or one lies under the other; the empty path is
/// the whole object.
fn fields_overlap(a: &str, b: &str) -> bool {
    a.is_empty()
        || b.is_empty()
        || a == b
        || b.strip_prefix(a).is_some_and(|r| r.starts_with('.'))
        || a.strip_prefix(b).is_some_and(|r| r.starts_with('.'))
}

impl Drop for Workspace<'_> {
    fn drop(&mut self) {
        if self.open && !self.nested {
            let _ = self.db.conn.execute_batch("ROLLBACK");
            self.db.reset_issued();
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Reading history

fn load_actions(db: &Db, event_id: &str) -> Result<Vec<Action>> {
    let mut stmt = db.conn.prepare(
        "SELECT idx, verb, target_object, target_field, typed_path, inputs, owner, warnings \
         FROM action WHERE event_id = ?1 ORDER BY idx",
    )?;
    let mut actions: Vec<Action> = stmt
        .query_map([event_id], |r| {
            let inputs: String = r.get(5)?;
            let owner: String = r.get(6)?;
            let warnings: String = r.get(7)?;
            Ok(Action {
                idx: r.get::<_, i64>(0)? as usize,
                verb: r.get(1)?,
                target_object: r.get(2)?,
                target_field: r.get(3)?,
                typed_path: r.get(4)?,
                inputs: serde_json::from_str(&inputs).unwrap_or(Value::Null),
                owner: serde_json::from_str(&owner)
                    .ok()
                    .as_ref()
                    .and_then(Owner::from_value)
                    .ok_or_else(|| {
                        rusqlite::Error::FromSqlConversionFailure(
                            6,
                            rusqlite::types::Type::Text,
                            format!("'{owner}' is not an action owner").into(),
                        )
                    })?,
                warning_parts: serde_json::from_str(&warnings).unwrap_or_default(),
                warnings: Vec::new(),
                changes: Vec::new(),
                text: String::new(),
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let mut stmt = db.conn.prepare(
        "SELECT action_idx, idx, object_id, op, field, value, prev, inverts FROM change \
         WHERE event_id = ?1 ORDER BY action_idx, idx",
    )?;
    let rows = stmt
        .query_map([event_id], |r| {
            Ok((
                r.get::<_, i64>(0)? as usize,
                r.get::<_, i64>(1)? as usize,
                r.get::<_, ObjectId>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, String>(6)?,
                r.get::<_, Option<String>>(7)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (a, idx, object_id, op, field, value, prev, inverts) in rows {
        let action = actions
            .get_mut(a)
            .ok_or_else(|| Error::Integrity(format!("change of a missing action in {event_id}")))?;
        action.changes.push(Change {
            idx,
            object_id,
            op: Op::parse(&op)?,
            field,
            value: serde_json::from_str(&value)?,
            prev: serde_json::from_str(&prev)?,
            inverts: inverts.map(|i| serde_json::from_str(&i)).transpose()?,
        });
    }
    Ok(actions)
}

const EVENT_SELECT: &str = "SELECT id, chain, seq, type, actor_user, actor_role, reason, \
                            corrects, created_at, parent_hash, hash, hash_v, signers FROM event";

fn event_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Event> {
    let corrects: String = row.get(7)?;
    Ok(Event {
        id: row.get(0)?,
        chain: row.get(1)?,
        seq: row.get(2)?,
        kind: row.get(3)?,
        actor_user: row.get(4)?,
        actor_role: row.get(5)?,
        reason: row.get(6)?,
        corrects: serde_json::from_str(&corrects).unwrap_or(Value::Null),
        created_at: row.get(8)?,
        parent_hash: row.get(9)?,
        hash: row.get(10)?,
        hash_v: row.get(11)?,
        signers: serde_json::from_str(&row.get::<_, String>(12)?).unwrap_or_default(),
        actions: Vec::new(),
    })
}

fn with_actions(db: &Db, events: Vec<Event>) -> Result<Vec<Event>> {
    let mut events = with_actions_raw(db, events)?;
    render_summaries(db, &mut events)?;
    Ok(events)
}

fn with_actions_raw(db: &Db, mut events: Vec<Event>) -> Result<Vec<Event>> {
    for e in &mut events {
        e.actions = load_actions(db, e.id.as_str())?;
    }
    Ok(events)
}

/// Render the summary and warning templates of loaded events under the rules in force at each,
/// with one replay per chain. Plain-string warnings are used as they are.
fn render_summaries(db: &Db, events: &mut [Event]) -> Result<()> {
    for a in events.iter_mut().flat_map(|e| e.actions.iter_mut()) {
        a.warnings = a
            .warning_parts
            .iter()
            .map(|w| w.as_str().unwrap_or("").to_owned())
            .collect();
    }
    let templated = |e: &Event| {
        e.actions.iter().any(|a| {
            a.inputs.get("summary").is_some_and(Value::is_array)
                || a.warning_parts.iter().any(Value::is_array)
        })
    };
    let mut chains: BTreeMap<ChainId, i64> = BTreeMap::new();
    for e in events.iter().filter(|e| templated(e)) {
        let seq = chains.entry(e.chain.clone()).or_insert(0);
        *seq = (*seq).max(e.seq);
    }
    for (chain, seq) in chains {
        let mut resolver = expr::Resolver::new(db);
        let mut starts = HashMap::new();
        replay_full(db, chain.as_str(), seq, &mut resolver, Some(&mut starts))?;
        for e in events.iter_mut().filter(|e| e.chain == chain) {
            let league: Option<Value> = starts.get(&e.id).cloned().flatten();
            for a in &mut e.actions {
                let summary = match a.inputs.get("summary") {
                    Some(Value::Array(parts)) => Some(parts.clone()),
                    _ => None,
                };
                if summary.is_none() && !a.warning_parts.iter().any(Value::is_array) {
                    continue;
                }
                let changes: HashMap<usize, Value> = a
                    .changes
                    .iter()
                    .map(|c| {
                        let v = resolver
                            .resolved
                            .get(&(e.id.clone(), a.idx, c.idx))
                            .cloned()
                            .unwrap_or_else(|| c.value.clone());
                        (c.idx, v)
                    })
                    .collect();
                let mut render = |parts: &[Value]| {
                    render_summary(
                        parts,
                        |part| resolver.resolve(league.as_ref(), part).ok(),
                        |i| changes.get(&i).cloned(),
                    )
                };
                if let Some(parts) = summary {
                    a.text = render(&parts);
                }
                let parts = a.warning_parts.clone();
                for (w, text) in parts.iter().zip(a.warnings.iter_mut()) {
                    if let Value::Array(parts) = w {
                        *text = render(parts);
                    }
                }
            }
        }
    }
    Ok(())
}

/// Every event of a chain, oldest first.
pub fn chain_events(db: &Db, chain: &str) -> Result<Vec<Event>> {
    let mut stmt = db
        .conn
        .prepare(&format!("{EVENT_SELECT} WHERE chain = ?1 ORDER BY seq"))?;
    let events = stmt
        .query_map([chain], event_from_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    with_actions(db, events)
}

/// Events of a chain that changed any of `objects`, oldest first.
pub fn touching(db: &Db, chain: &str, objects: &[String]) -> Result<Vec<Event>> {
    let wanted: BTreeSet<&str> = objects.iter().map(String::as_str).collect();
    Ok(chain_events(db, chain)?
        .into_iter()
        .filter(|e| e.objects().iter().any(|o| wanted.contains(o)))
        .collect())
}

/// Resolve an event id or prefix (`e:` optional) within a chain.
pub fn find(db: &Db, chain: &str, spec: &str) -> Result<Event> {
    let spec = spec.strip_prefix("e:").unwrap_or(spec);
    if spec == "last" {
        let seq = head(db, chain)?
            .ok_or_else(|| Error::NotFound("the league has no events yet".into()))?;
        let mut stmt = db
            .conn
            .prepare(&format!("{EVENT_SELECT} WHERE chain = ?1 AND seq = ?2"))?;
        let e = stmt.query_row(params![chain, seq], event_from_row)?;
        return Ok(with_actions(db, vec![e])?.remove(0));
    }
    let prefix = id::check_prefix(spec)?;
    let mut stmt = db.conn.prepare(&format!(
        "{EVENT_SELECT} WHERE id LIKE ?1 || '%' ORDER BY chain, seq"
    ))?;
    let found = stmt
        .query_map([&prefix], event_from_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let in_chain: Vec<&Event> = found.iter().filter(|e| e.chain == chain).collect();
    match (in_chain.len(), found.len()) {
        (1, _) => {
            let e = in_chain[0].clone();
            let mut one = with_actions(db, vec![e])?;
            Ok(one.remove(0))
        }
        (0, 0) => Err(Error::NotFound(format!("event e:{prefix}"))),
        (0, _) => Err(Error::Invalid(format!(
            "event e:{prefix} belongs to another league"
        ))),
        _ => Err(Error::Invalid(format!(
            "event prefix e:{prefix} is ambiguous: {}",
            in_chain
                .iter()
                .map(|e| format!("e:{}", &e.id.as_str()[..12]))
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

/// The kind of an object, if it exists.
pub fn object_kind(db: &Db, object: &str) -> Result<Option<(String, String)>> {
    Ok(db
        .conn
        .query_row(
            "SELECT kind, chain FROM object WHERE id = ?1",
            [object],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?)
}

/// The event that created an object.
pub fn created_by(db: &Db, object: &str) -> Result<EventId> {
    db.conn
        .query_row(
            "SELECT created_by FROM object WHERE id = ?1",
            [object],
            |r| r.get(0),
        )
        .optional()?
        .ok_or_else(|| Error::NotFound(format!("object @{}", id::short(object))))
}

/// A created value worth a log entry: not null, zero, false or empty.
fn is_something(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(m) => !m.is_empty(),
    }
}

/// Events of a chain up to `upto` (inclusive) with a change to `field` (or below it) of
/// `object`, oldest first. The object's creation counts when it set the field to something.
pub fn field_events(
    db: &Db,
    chain: &str,
    object: &str,
    field: &str,
    upto: Option<i64>,
) -> Result<Vec<Event>> {
    let below = format!("{field}.");
    Ok(chain_events(db, chain)?
        .into_iter()
        .filter(|e| upto.is_none_or(|u| e.seq <= u))
        .filter(|e| {
            e.actions.iter().flat_map(|a| &a.changes).any(|c| {
                c.object_id == object
                    && (field.is_empty()
                        || c.field == field
                        || c.field.starts_with(&below)
                        || (c.op == Op::Create
                            && ops::get(&c.value, field).is_some_and(is_something)))
            })
        })
        .collect())
}

/// Current state of an object, from the cache.
pub fn current_state(db: &Db, object: &str) -> Result<Value> {
    let state: String = db
        .conn
        .query_row(
            "SELECT state FROM object_state WHERE object_id = ?1",
            [object],
            |r| r.get(0),
        )
        .optional()?
        .ok_or_else(|| Error::NotFound(format!("object @{}", id::short(object))))?;
    Ok(serde_json::from_str(&state)?)
}

/// Objects of a chain with a given kind, with their current state.
pub fn objects_of_kind(db: &Db, chain: &str, kind: &str) -> Result<Vec<(String, Value)>> {
    let mut stmt = db.conn.prepare(
        "SELECT o.id, s.state FROM object o JOIN object_state s ON s.object_id = o.id \
         JOIN event e ON e.id = o.created_by WHERE o.chain = ?1 AND o.kind = ?2 ORDER BY e.seq",
    )?;
    let rows = stmt
        .query_map(params![chain, kind], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    rows.into_iter()
        .map(|(id, s)| Ok((id, serde_json::from_str(&s)?)))
        .collect()
}

/// State of every object of a chain after the event at `seq` (inclusive), replayed from the
/// layers. Objects created later are absent.
pub fn states_at(db: &Db, chain: &str, seq: i64) -> Result<BTreeMap<String, Value>> {
    replay(db, chain, seq, &mut expr::Resolver::new(db))
}

/// Like [`states_at`], but every rule reference resolves under the given versions instead of
/// those in force: the same facts evaluated under other rules.
pub fn states_under(
    db: &Db,
    chain: &str,
    seq: i64,
    ruleset_version: &str,
    preset_version: &str,
) -> Result<BTreeMap<String, Value>> {
    replay(
        db,
        chain,
        seq,
        &mut expr::Resolver::under(db, ruleset_version, preset_version),
    )
}

/// What each change of `event` that refers to the rules resolved to, by (action, change).
pub fn resolved_values(db: &Db, event: &Event) -> Result<BTreeMap<(usize, usize), Value>> {
    let mut resolver = expr::Resolver::new(db);
    replay(db, event.chain.as_str(), event.seq, &mut resolver)?;
    Ok(resolver
        .resolved
        .into_iter()
        .filter(|(k, _)| k.0 == event.id)
        .map(|(k, v)| ((k.1, k.2), v))
        .collect())
}

/// What the rule references an event stores give, under the rules in force at it: for a
/// client showing the event.
#[derive(Clone, Debug, Default)]
pub struct Explained {
    /// What each change holding an expression applied, by (action, change).
    pub changes: BTreeMap<(usize, usize), Value>,
    /// What each rule input (`{"rule": …}`) gives, by (action, input key).
    pub inputs: BTreeMap<(usize, String), Value>,
}

/// Resolve everything `event` refers to, with one replay of its chain.
pub fn explain(db: &Db, event: &Event) -> Result<Explained> {
    let mut resolver = expr::Resolver::new(db);
    let mut starts = HashMap::new();
    let states = replay_full(
        db,
        event.chain.as_str(),
        event.seq,
        &mut resolver,
        Some(&mut starts),
    )?;
    let league = match starts.get(&event.id) {
        Some(l) => l.clone(),
        None => states.get(event.chain.as_str()).cloned(),
    };
    let mut out = Explained::default();
    for ((e, a, c), v) in &resolver.resolved {
        if *e == event.id {
            out.changes.insert((*a, *c), v.clone());
        }
    }
    for a in &event.actions {
        let Some(inputs) = a.inputs.as_object() else {
            continue;
        };
        for (key, v) in inputs {
            if v.get("rule").and_then(Value::as_str).is_some()
                && let Ok(r) = resolver.resolve(league.as_ref(), &expr::of_input(v))
            {
                out.inputs.insert((a.idx, key.clone()), r);
            }
        }
    }
    Ok(out)
}

fn replay(
    db: &Db,
    chain: &str,
    seq: i64,
    resolver: &mut expr::Resolver<'_>,
) -> Result<BTreeMap<String, Value>> {
    replay_full(db, chain, seq, resolver, None)
}

/// The league's history replayed with every rule reference resolved under the given versions,
/// leaving out what earlier merges changed only to reconcile their rules (their `revalue`
/// actions) and every change that inverts one of those: what a retro-active merge aims for
///. A change that cannot apply is an error naming its event.
pub fn states_retro(
    db: &Db,
    chain: &str,
    seq: i64,
    ruleset_version: &str,
    preset_version: &str,
) -> Result<BTreeMap<String, Value>> {
    let mut resolver = expr::Resolver::under(db, ruleset_version, preset_version);
    replay_with(db, chain, seq, &mut resolver, None, true)
        .map_err(|e| Error::Invalid(e.to_string()))
}

/// [`replay`], also noting the league's state as each event starts (by event id).
fn replay_full(
    db: &Db,
    chain: &str,
    seq: i64,
    resolver: &mut expr::Resolver<'_>,
    starts: Option<&mut HashMap<EventId, Option<Value>>>,
) -> Result<BTreeMap<String, Value>> {
    replay_with(db, chain, seq, resolver, starts, false)
}

fn replay_with(
    db: &Db,
    chain: &str,
    seq: i64,
    resolver: &mut expr::Resolver<'_>,
    mut starts: Option<&mut HashMap<EventId, Option<Value>>>,
    skip_reconciliation: bool,
) -> Result<BTreeMap<String, Value>> {
    let mut stmt = db.conn.prepare(
        "SELECT c.event_id, c.action_idx, c.idx, c.object_id, c.op, c.field, c.value, c.prev, \
         c.inverts, e.type = ?3 AND a.verb = ?4 \
         FROM change c JOIN event e ON e.id = c.event_id \
         JOIN action a ON a.event_id = c.event_id AND a.idx = c.action_idx \
         WHERE e.chain = ?1 AND e.seq <= ?2 ORDER BY e.seq, c.action_idx, c.idx",
    )?;
    let rows = stmt
        .query_map(
            params![chain, seq, EventKind::LeagueMerge, ActionVerb::Revalue],
            |r| {
                Ok((
                    (
                        r.get::<_, EventId>(0)?,
                        r.get::<_, i64>(1)? as usize,
                        r.get::<_, i64>(2)? as usize,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, String>(5)?,
                        r.get::<_, String>(6)?,
                        r.get::<_, String>(7)?,
                    ),
                    r.get::<_, Option<String>>(8)?,
                    r.get::<_, bool>(9)?,
                ))
            },
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut states: BTreeMap<String, Value> = BTreeMap::new();
    // Changes left out, so that a change inverting one of them is left out too.
    let mut skipped: std::collections::HashSet<expr::ChangeKey> = Default::default();
    for ((event, action, idx, object, op, field, value, prev), inverts, revalue) in rows {
        if let Some(starts) = starts.as_deref_mut()
            && !starts.contains_key(&event)
        {
            starts.insert(event.clone(), states.get(chain).cloned());
        }
        if skip_reconciliation {
            let inverts_skipped = inverts
                .as_deref()
                .and_then(|i| serde_json::from_str::<Value>(i).ok())
                .and_then(|i| {
                    Some((
                        EventId::from(i["event"].as_str()?),
                        i["action"].as_u64()? as usize,
                        i["change"].as_u64()? as usize,
                    ))
                })
                .is_some_and(|k| skipped.contains(&k));
            if revalue || inverts_skipped {
                skipped.insert((event, action, idx));
                continue;
            }
        }
        let short_event = event.short().to_owned();
        let fail = |e: Error| {
            Error::Integrity(format!(
                "replaying e:{short_event} on @{} fails: {e}",
                id::short(&object)
            ))
        };
        let mut value: Value = serde_json::from_str(&value)?;
        if expr::has_expr(&value) {
            value = resolver.resolve(states.get(chain), &value).map_err(fail)?;
            resolver
                .resolved
                .insert((event, action, idx), value.clone());
        }
        let state = states.entry(object.clone()).or_insert(json!({}));
        ops::apply(
            state,
            Op::parse(&op)?,
            &field,
            &value,
            &serde_json::from_str(&prev)?,
        )
        .map_err(fail)?;
    }
    Ok(states)
}

/// The latest position of a chain, if it has any events.
pub fn head(db: &Db, chain: &str) -> Result<Option<i64>> {
    Ok(db.conn.query_row(
        "SELECT max(seq) FROM event WHERE chain = ?1",
        [chain],
        |r| r.get(0),
    )?)
}

// ---------------------------------------------------------------------------------------------
// Integrity

/// Recompute every hash of a chain and check the links (EVENT-014). Returns the event count.
pub fn check_chain(db: &Db, chain: &str) -> Result<usize> {
    let mut stmt = db
        .conn
        .prepare(&format!("{EVENT_SELECT} WHERE chain = ?1 ORDER BY seq"))?;
    let events = stmt
        .query_map([chain], event_from_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let events = with_actions_raw(db, events)?;
    let mut parent = GENESIS.to_owned();
    for (i, e) in events.iter().enumerate() {
        if e.seq != i as i64 + 1 {
            return Err(Error::Integrity(format!(
                "event e:{} is out of sequence (position {}, expected {})",
                e.short_id(),
                e.seq,
                i + 1
            )));
        }
        if e.parent_hash != parent {
            return Err(Error::Integrity(format!(
                "event e:{} does not follow the event before it",
                e.short_id()
            )));
        }
        if e.compute_hash() != e.hash {
            return Err(Error::Integrity(format!(
                "event e:{} ({}) was changed outside bbgit: its content no longer matches its hash",
                e.short_id(),
                e.kind
            )));
        }
        parent = e.hash.clone();
    }
    Ok(events.len())
}

/// What [`verify`] found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Verification {
    pub events: usize,
    pub signatures: usize,
    pub objects: usize,
}

/// One signature on an event and whether it verifies against the signer's key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignatureCheck {
    /// The signer's user object.
    pub user: String,
    pub valid: bool,
}

fn signature_valid(hash: &str, sig: Vec<u8>, key: Option<Vec<u8>>) -> bool {
    match (
        key.and_then(|k| <[u8; 32]>::try_from(k).ok()),
        <[u8; 64]>::try_from(sig),
    ) {
        (Some(key), Ok(sig)) => {
            use ed25519_dalek::{Signature, Verifier, VerifyingKey};
            VerifyingKey::from_bytes(&key)
                .map(|k| {
                    k.verify(hash.as_bytes(), &Signature::from_bytes(&sig))
                        .is_ok()
                })
                .unwrap_or(false)
        }
        _ => false,
    }
}

/// The signatures on one event (EVENT-013), each checked against its signer's key.
pub fn signatures(db: &Db, event_id: &str) -> Result<Vec<SignatureCheck>> {
    let mut stmt = db.conn.prepare(
        "SELECT s.user, e.hash, s.signature, u.public_key FROM event_signature s \
         JOIN event e ON e.id = s.event_id LEFT JOIN app_user u ON u.object_id = s.user \
         WHERE s.event_id = ?1 ORDER BY s.rowid",
    )?;
    let rows = stmt
        .query_map([event_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Vec<u8>>(2)?,
                r.get::<_, Option<Vec<u8>>>(3)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows
        .into_iter()
        .map(|(user, hash, sig, key)| SignatureCheck {
            valid: signature_valid(&hash, sig, key),
            user,
        })
        .collect())
}

/// Check a chain's hashes and signatures, and rebuild every state from scratch against the
/// cache (EVENT-001).
/// Signatures sit outside the hash, so the completion of a multi-party event is covered by the
/// layer it triggered: that layer's `completes` input names the event and the signatures that
/// completed it. Every complete multi-party event must have exactly one such layer, naming
/// exactly its signatures; a signature added by hand shows up here.
fn verify_completions(db: &Db, chain: &str) -> Result<()> {
    let events = chain_events(db, chain)?;
    for e in events.iter().filter(|e| !e.signers.is_empty()) {
        if status(db, e)? != Status::Complete {
            continue;
        }
        let records: Vec<&Event> = events
            .iter()
            .filter(|x| {
                x.actions
                    .iter()
                    .any(|a| a.inputs["completes"]["result"] == e.id.as_str())
            })
            .collect();
        let [record] = records.as_slice() else {
            return Err(Error::Integrity(format!(
                "e:{} ({}) is complete, but {} layers record its completion",
                e.short_id(),
                e.kind,
                records.len()
            )));
        };
        let recorded = record
            .actions
            .iter()
            .map(|a| &a.inputs["completes"])
            .find(|c| !c.is_null());
        if recorded != Some(&completion(db, e)?) {
            return Err(Error::Integrity(format!(
                "the signatures of e:{} ({}) differ from those e:{} recorded completing it",
                e.short_id(),
                e.kind,
                record.short_id()
            )));
        }
    }
    Ok(())
}

pub fn verify(db: &Db, chain: &str) -> Result<Verification> {
    let events = check_chain(db, chain)?;
    let mut signatures = 0;
    let mut stmt = db.conn.prepare(
        "SELECT s.event_id, e.hash, s.signature, u.public_key FROM event_signature s \
         JOIN event e ON e.id = s.event_id LEFT JOIN app_user u ON u.object_id = s.user \
         WHERE e.chain = ?1",
    )?;
    let rows = stmt
        .query_map([chain], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Vec<u8>>(2)?,
                r.get::<_, Option<Vec<u8>>>(3)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (event, hash, sig, key) in rows {
        if !signature_valid(&hash, sig, key) {
            return Err(Error::Integrity(format!(
                "the signature of event e:{} does not verify",
                id::short(&event)
            )));
        }
        signatures += 1;
    }
    if signatures < events {
        return Err(Error::Integrity(format!(
            "{} events of this chain are unsigned",
            events - signatures
        )));
    }
    verify_completions(db, chain)?;
    let rebuilt = match head(db, chain)? {
        Some(seq) => states_at(db, chain, seq)?,
        None => BTreeMap::new(),
    };
    for (object, state) in &rebuilt {
        let cached = current_state(db, object)?;
        if cached != *state {
            return Err(Error::Integrity(format!(
                "the cached state of @{} differs from its replayed history",
                id::short(object)
            )));
        }
    }
    Ok(Verification {
        events,
        signatures,
        objects: rebuilt.len(),
    })
}

/// Fail unless the actor may correct events in this chain.
pub(crate) fn require_corrector(actor: &Actor) -> Result<()> {
    actor.require(Role::Commissioner, "correcting events")
}
