//! Corrections (G2, EVENT-003): a new event whose layer inverts an earlier event or one of its
//! actions, optionally followed by replacement actions. Nothing is retroactive: positions before
//! the correction still show what was recorded.

use serde_json::{Value, json};

use super::{Event, Op, Workspace, chain_events, find, ops, owner_user, require_corrector};
use crate::actor::Actor;
use crate::{ActionVerb, EventKind};
use crate::{Error, Result, id};

/// What to correct: a whole event, or one of its actions (0-based internally; typed and shown
/// 1-based, as `e:ID/1`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CorrectTarget {
    pub event: String,
    pub action: Option<usize>,
}

impl CorrectTarget {
    /// Parse `e:ID` or `e:ID/N`.
    pub fn parse(spec: &str) -> Result<Self> {
        let (event, action) = match spec.split_once('/') {
            Some((e, n)) => (
                e,
                Some(
                    n.parse::<usize>()
                        .ok()
                        .and_then(|n| n.checked_sub(1))
                        .ok_or_else(|| {
                            Error::Invalid(format!(
                                "'{n}' is not an action number (actions count from 1)"
                            ))
                        })?,
                ),
            ),
            None => (spec, None),
        };
        Ok(CorrectTarget {
            event: event.to_owned(),
            action,
        })
    }
}

impl CorrectTarget {
    /// Parse a target on `chain`, where `last` (or `last/N`) names its latest event.
    pub fn resolve(db: &crate::Db, chain: &str, spec: &str) -> Result<Self> {
        let (head, rest) = match spec.split_once('/') {
            Some((h, n)) => (h, Some(n)),
            None => (spec, None),
        };
        if head.strip_prefix("e:").unwrap_or(head) != "last" {
            return Self::parse(spec);
        }
        let last = find(db, chain, "last")?;
        Self::parse(&match rest {
            Some(n) => format!("{}/{n}", last.id),
            None => last.id.into_string(),
        })
    }
}

/// Builds replacement actions inside a correction, against the state after the inverse.
pub type Replacement<'r> = &'r mut dyn FnMut(&mut Workspace<'_>) -> Result<()>;

fn overlaps(a: Option<usize>, b: Option<usize>) -> bool {
    match (a, b) {
        (Some(x), Some(y)) => x == y,
        _ => true,
    }
}

/// Log a correction of `target` on the actor's league chain. `replace` may add replacement
/// actions to the same event, built against the state after the inverse.
pub fn correct(
    ws: Workspace<'_>,
    actor: &Actor,
    target: &CorrectTarget,
    reason: &str,
    replace: Option<Replacement<'_>>,
) -> Result<Event> {
    let mut ws = ws;
    require_corrector(actor)?;
    if reason.trim().is_empty() {
        return Err(Error::Invalid("a correction needs a --reason".into()));
    }
    let db = ws.db();
    let original = find(db, ws.chain(), &target.event)?;
    if let Some(n) = target.action
        && n >= original.actions.len()
    {
        return Err(Error::Invalid(format!(
            "event e:{} has {} action(s); there is no action {}",
            original.short_id(),
            original.actions.len(),
            n + 1
        )));
    }
    // A pending event is corrected whole or not at all: a part of it would leave the rest
    // locked with nothing to complete it (EVENT-032).
    if target.action.is_some()
        && matches!(super::status(db, &original)?, super::Status::Pending { .. })
    {
        return Err(Error::Invalid(format!(
            "e:{} ({}) is pending; correct the whole event, not one action",
            original.short_id(),
            original.kind
        )));
    }
    // Refuse a second correction of the same action.
    for e in chain_events(db, ws.chain())? {
        let Some(list) = e.corrects.as_array() else {
            continue;
        };
        for c in list {
            let same_event = c.get("event").and_then(Value::as_str) == Some(original.id.as_str());
            let action = c.get("action").and_then(Value::as_u64).map(|n| n as usize);
            if same_event && overlaps(action, target.action) {
                return Err(Error::Conflict(format!(
                    "event e:{} is already corrected by e:{}",
                    original.short_id(),
                    e.short_id()
                )));
            }
        }
    }

    let what = match target.action {
        Some(n) => format!("e:{}/{}", original.short_id(), n + 1),
        None => format!("e:{}", original.short_id()),
    };
    ws.action(
        ActionVerb::Correct,
        None,
        "",
        &what,
        json!({ "corrects": { "event": original.id, "action": target.action } }),
        owner_user(actor)?,
    );
    ws.summarize(format!("corrects {what} ({})", original.kind))?;

    let actions: Vec<_> = original
        .actions
        .iter()
        .filter(|a| target.action.is_none_or(|n| n == a.idx))
        .collect();
    // What the original's rule references resolved to, so its inverse undoes exactly that.
    let resolved = super::resolved_values(db, &original)?;
    for action in actions.iter().rev() {
        for change in action.changes.iter().rev() {
            let inverts =
                json!({ "event": original.id, "action": action.idx, "change": change.idx });
            let was = resolved.get(&(action.idx, change.idx)).map(|v| {
                let key = (original.id.clone(), action.idx, change.idx);
                ws.know(key.clone(), v.clone());
                (key, v.clone())
            });
            invert(&mut ws, change, inverts, was)?;
        }
    }
    if let Some(replace) = replace {
        replace(&mut ws)?;
    }
    ws.commit(
        EventKind::EventCorrect,
        actor,
        Some(reason),
        json!([{ "event": original.id, "action": target.action }]),
    )
}

fn invert(
    ws: &mut Workspace<'_>,
    c: &super::Change,
    inverts: Value,
    was: Option<(super::expr::ChangeKey, Value)>,
) -> Result<()> {
    // The value the change applied: its literal, or what its rule references resolved to.
    let applied = was.as_ref().map(|w| w.1.clone()).unwrap_or(c.value.clone());
    let object = c.object_id.clone();
    let current = ws.state(object.as_str())?.clone();
    let now = ops::get(&current, &c.field).cloned();
    let skip = |ws: &mut Workspace<'_>, why: String| {
        ws.warn(format!(
            "could not undo a change to @{}.{}: {why}",
            id::short(object.as_str()),
            c.field
        ))
    };
    match c.op {
        Op::Create => {
            if current.get("status").and_then(Value::as_str) == Some("void") {
                return skip(ws, "already void".into());
            }
            ws.inverse(
                object.as_str(),
                Op::Set,
                "status",
                json!("void"),
                Value::Null,
                inverts,
            )
        }
        Op::Set => {
            if now.as_ref() != Some(&applied) {
                return skip(ws, "it has changed since".into());
            }
            if c.prev.is_null() {
                ws.inverse(
                    object.as_str(),
                    Op::Unset,
                    &c.field,
                    Value::Null,
                    Value::Null,
                    inverts,
                )
            } else {
                ws.inverse(
                    object.as_str(),
                    Op::Set,
                    &c.field,
                    c.prev.clone(),
                    Value::Null,
                    inverts,
                )
            }
        }
        Op::Unset => {
            if now.is_some() {
                return skip(ws, "it has been set again since".into());
            }
            ws.inverse(
                object.as_str(),
                Op::Set,
                &c.field,
                c.prev.clone(),
                Value::Null,
                inverts,
            )
        }
        Op::Add => {
            // An inverse of a rule-valued change refers to what the original resolved to.
            let value = match &was {
                Some((key, _)) => super::expr::neg(super::expr::of(key)),
                None => json!(-c.value.as_i64().unwrap_or(0)),
            };
            ws.inverse(
                object.as_str(),
                Op::Add,
                &c.field,
                value,
                Value::Null,
                inverts,
            )
        }
        Op::CellAdd => {
            let n = c.value.as_i64().unwrap_or(0);
            ws.inverse(
                object.as_str(),
                Op::CellAdd,
                &c.field,
                json!(-n),
                Value::Null,
                inverts,
            )
        }
        Op::CellSet => {
            let pinned = now.as_ref().and_then(|v| v.get("set")).cloned();
            if pinned.as_ref() != Some(&c.value) {
                return skip(ws, "it has been pinned again since".into());
            }
            let adds_since = now
                .as_ref()
                .and_then(|v| v.get("add"))
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let prev_add = c.prev.get("add").and_then(Value::as_i64).unwrap_or(0);
            let mut cell = json!({ "add": prev_add + adds_since });
            if let Some(set) = c.prev.get("set") {
                cell["set"] = set.clone();
            }
            ws.inverse(
                object.as_str(),
                Op::Set,
                &c.field,
                cell,
                Value::Null,
                inverts,
            )
        }
        Op::Push => {
            let element_id = c.value.get("id").and_then(Value::as_str).unwrap_or("");
            let present = now.as_ref().and_then(Value::as_array).is_some_and(|l| {
                l.iter()
                    .any(|e| e.get("id").and_then(Value::as_str) == Some(element_id))
            });
            if !present {
                return skip(ws, "the element is already gone".into());
            }
            ws.inverse(
                object.as_str(),
                Op::Pull,
                &c.field,
                json!(element_id),
                Value::Null,
                inverts,
            )
        }
        Op::Pull => {
            let element = c.prev.get("element").cloned().unwrap_or(Value::Null);
            let element_id = element.get("id").and_then(Value::as_str).unwrap_or("");
            let present = now.as_ref().and_then(Value::as_array).is_some_and(|l| {
                l.iter()
                    .any(|e| e.get("id").and_then(Value::as_str) == Some(element_id))
            });
            if present {
                return skip(ws, "the element is back already".into());
            }
            let index = c.prev.get("index").cloned().unwrap_or(Value::Null);
            ws.inverse(object.as_str(), Op::Push, &c.field, element, index, inverts)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::CorrectTarget;

    #[test]
    fn a_target_is_an_event_with_an_optional_action_counted_from_one() {
        let t = CorrectTarget::parse("e:3e9b").unwrap();
        assert_eq!((t.event.as_str(), t.action), ("e:3e9b", None));
        let t = CorrectTarget::parse("e:3e9b/2").unwrap();
        assert_eq!((t.event.as_str(), t.action), ("e:3e9b", Some(1)));
        for bad in ["e:3e9b/0", "e:3e9b/x", "e:3e9b/", "e:3e9b/-1", "e:3e9b/1/2"] {
            assert!(CorrectTarget::parse(bad).is_err(), "{bad:?}");
        }
    }
}
