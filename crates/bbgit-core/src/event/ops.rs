//! The change operations: the event core's whole vocabulary over JSON object state.
//!
//! The same [`apply`] runs when an event is built and when history is replayed, so a replay
//! can only ever give the state that was stored (EVENT-001).

use serde_json::{Map, Value, json};

use crate::{Error, Result};

/// One change operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    /// New object; `value` is its initial state.
    Create,
    /// Replace a value.
    Set,
    /// Remove a value.
    Unset,
    /// Adjust a number by `value` (missing counts as 0).
    Add,
    /// Append the element `value` (an object with an `id`); `prev` may name an index.
    Push,
    /// Remove the element whose `id` is `value`.
    Pull,
    /// Pin an adjustment cell `{set?, add}` to `value`, resetting `add` to 0.
    CellSet,
    /// Adjust an adjustment cell's `add` by `value`.
    CellAdd,
}

impl Op {
    pub fn as_str(self) -> &'static str {
        match self {
            Op::Create => "create",
            Op::Set => "set",
            Op::Unset => "unset",
            Op::Add => "add",
            Op::Push => "push",
            Op::Pull => "pull",
            Op::CellSet => "cell_set",
            Op::CellAdd => "cell_add",
        }
    }

    pub fn parse(s: &str) -> Result<Self> {
        Ok(match s {
            "create" => Op::Create,
            "set" => Op::Set,
            "unset" => Op::Unset,
            "add" => Op::Add,
            "push" => Op::Push,
            "pull" => Op::Pull,
            "cell_set" => Op::CellSet,
            "cell_add" => Op::CellAdd,
            other => return Err(Error::Integrity(format!("unknown change op '{other}'"))),
        })
    }
}

/// Read a dotted field of a state.
pub fn get<'a>(state: &'a Value, field: &str) -> Option<&'a Value> {
    if field.is_empty() {
        return Some(state);
    }
    field.split('.').try_fold(state, |v, seg| v.get(seg))
}

fn parent_mut<'a>(
    state: &'a mut Value,
    field: &str,
    create: bool,
) -> Result<(&'a mut Map<String, Value>, String)> {
    let mut segs: Vec<&str> = field.split('.').collect();
    let last = segs
        .pop()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| Error::Invalid(format!("empty field name in '{field}'")))?;
    let mut cur = state;
    for seg in segs {
        let obj = cur
            .as_object_mut()
            .ok_or_else(|| Error::Invalid(format!("'{field}' does not lead through an object")))?;
        if !obj.contains_key(seg) {
            if !create {
                return Err(Error::Invalid(format!("no '{field}'")));
            }
            obj.insert(seg.to_owned(), json!({}));
        }
        cur = obj.get_mut(seg).expect("just inserted");
    }
    let obj = cur
        .as_object_mut()
        .ok_or_else(|| Error::Invalid(format!("'{field}' is not inside an object")))?;
    Ok((obj, last.to_owned()))
}

fn int(v: &Value, what: &str) -> Result<i64> {
    v.as_i64()
        .ok_or_else(|| Error::Invalid(format!("{what} must be a whole number, not {v}")))
}

/// The value of an adjustment cell given its rules base.
pub fn cell_value(cell: Option<&Value>, base: i64) -> i64 {
    let set = cell.and_then(|c| c.get("set")).and_then(Value::as_i64);
    let add = cell
        .and_then(|c| c.get("add"))
        .and_then(Value::as_i64)
        .unwrap_or(0);
    set.unwrap_or(base).saturating_add(add)
}

/// Apply one change to `state`. Returns what must be stored as `prev` for the change to be
/// invertible later. Refuses a change that does not make sense on the current state.
pub fn apply(state: &mut Value, op: Op, field: &str, value: &Value, prev: &Value) -> Result<Value> {
    match op {
        Op::Create => {
            if !value.is_object() {
                return Err(Error::Invalid(
                    "a new object's state must be an object".into(),
                ));
            }
            *state = value.clone();
            Ok(Value::Null)
        }
        Op::Set => {
            let (obj, key) = parent_mut(state, field, true)?;
            Ok(obj.insert(key, value.clone()).unwrap_or(Value::Null))
        }
        Op::Unset => {
            let (obj, key) = parent_mut(state, field, false)?;
            obj.remove(&key)
                .ok_or_else(|| Error::Invalid(format!("'{field}' is not set")))
        }
        Op::Add => {
            let n = int(value, "an adjustment")?;
            let (obj, key) = parent_mut(state, field, true)?;
            let current = match obj.get(&key) {
                None | Some(Value::Null) => 0,
                Some(v) => int(v, &format!("'{field}'"))?,
            };
            let next = current
                .checked_add(n)
                .ok_or_else(|| Error::Invalid(format!("'{field}' overflows")))?;
            obj.insert(key, json!(next));
            Ok(Value::Null)
        }
        Op::Push => {
            let id = value
                .get("id")
                .and_then(Value::as_str)
                .ok_or_else(|| Error::Invalid("a list element needs an id".into()))?
                .to_owned();
            let (obj, key) = parent_mut(state, field, true)?;
            let list = obj
                .entry(key)
                .or_insert_with(|| json!([]))
                .as_array_mut()
                .ok_or_else(|| Error::Invalid(format!("'{field}' is not a list")))?;
            if list
                .iter()
                .any(|e| e.get("id").and_then(Value::as_str) == Some(&id))
            {
                return Err(Error::Invalid(format!(
                    "'{field}' already holds element {id}"
                )));
            }
            match prev.as_u64() {
                Some(at) => list.insert((at as usize).min(list.len()), value.clone()),
                None => list.push(value.clone()),
            }
            Ok(prev.clone())
        }
        Op::Pull => {
            let id = value
                .as_str()
                .ok_or_else(|| Error::Invalid("pull needs an element id".into()))?;
            let (obj, key) = parent_mut(state, field, false)?;
            let list = obj
                .get_mut(&key)
                .and_then(Value::as_array_mut)
                .ok_or_else(|| Error::Invalid(format!("'{field}' is not a list")))?;
            let at = list
                .iter()
                .position(|e| e.get("id").and_then(Value::as_str) == Some(id))
                .ok_or_else(|| Error::Invalid(format!("'{field}' holds no element {id}")))?;
            let element = list.remove(at);
            Ok(json!({ "index": at, "element": element }))
        }
        Op::CellSet => {
            let v = int(value, "a pinned value")?;
            let (obj, key) = parent_mut(state, field, true)?;
            Ok(obj
                .insert(key, json!({ "set": v, "add": 0 }))
                .unwrap_or(Value::Null))
        }
        Op::CellAdd => {
            let n = int(value, "an adjustment")?;
            let (obj, key) = parent_mut(state, field, true)?;
            let cell = obj.entry(key).or_insert_with(|| json!({ "add": 0 }));
            let cell = cell
                .as_object_mut()
                .ok_or_else(|| Error::Invalid(format!("'{field}' is not an adjustment cell")))?;
            let add = cell.get("add").and_then(Value::as_i64).unwrap_or(0);
            let next = add
                .checked_add(n)
                .ok_or_else(|| Error::Invalid(format!("'{field}' overflows")))?;
            cell.insert("add".into(), json!(next));
            Ok(Value::Null)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ops_apply_and_report_prev() {
        let mut s = json!({});
        apply(
            &mut s,
            Op::Create,
            "",
            &json!({"spp": 0, "skills": []}),
            &Value::Null,
        )
        .unwrap();
        apply(&mut s, Op::Add, "spp", &json!(6), &Value::Null).unwrap();
        apply(&mut s, Op::Add, "staff.apothecary", &json!(1), &Value::Null).unwrap();
        let prev = apply(&mut s, Op::Set, "name", &json!("Gawain"), &Value::Null).unwrap();
        assert_eq!(prev, Value::Null);
        apply(
            &mut s,
            Op::Push,
            "skills",
            &json!({"id": "a", "skill": "block"}),
            &Value::Null,
        )
        .unwrap();
        let pulled = apply(&mut s, Op::Pull, "skills", &json!("a"), &Value::Null).unwrap();
        assert_eq!(pulled["index"], 0);
        apply(&mut s, Op::CellAdd, "st", &json!(1), &Value::Null).unwrap();
        apply(&mut s, Op::CellSet, "fee", &json!(170000), &Value::Null).unwrap();
        apply(&mut s, Op::CellAdd, "fee", &json!(-10000), &Value::Null).unwrap();
        assert_eq!(s["spp"], 6);
        assert_eq!(s["staff"]["apothecary"], 1);
        assert_eq!(cell_value(get(&s, "st"), 3), 4);
        assert_eq!(cell_value(get(&s, "fee"), 120000), 160000);
    }

    #[test]
    fn nonsense_is_refused() {
        let mut s = json!({"name": "x", "skills": []});
        assert!(apply(&mut s, Op::Add, "name", &json!(1), &Value::Null).is_err());
        assert!(apply(&mut s, Op::Pull, "skills", &json!("nope"), &Value::Null).is_err());
        assert!(apply(&mut s, Op::Unset, "missing", &Value::Null, &Value::Null).is_err());
        assert!(apply(&mut s, Op::Add, "spp", &json!("two"), &Value::Null).is_err());
    }
}
