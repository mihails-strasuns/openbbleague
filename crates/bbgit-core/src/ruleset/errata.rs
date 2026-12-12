//! Applying and reverting errata steps on ruleset documents.
//!
//! Data files hold the latest (post-errata) values. Each changed object carries an `errata`
//! array of `set` / `add` / `remove` steps (see `data/rulesets/bb2025/README.md`). Reverting the
//! steps of a set of errata documents rebuilds the earlier version; applying them goes forward.

use std::collections::HashSet;

use serde_json::Value;

use crate::{Error, Result};

/// Which way to move through the errata steps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    /// Undo the steps: post-errata -> pre-errata.
    Revert,
    /// Redo the steps: pre-errata -> post-errata.
    Apply,
}

/// One step that was applied, with the JSON path of the object that carries it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppliedStep {
    pub path: String,
    pub op: String,
    pub field: String,
}

/// Apply or revert every step whose `source` is in `sources`, in place.
/// Returns the steps that were applied, in document order.
pub fn transform(
    doc: &mut Value,
    sources: &HashSet<String>,
    direction: Direction,
) -> Result<Vec<AppliedStep>> {
    let mut applied = Vec::new();
    walk(doc, "$", sources, direction, &mut applied)?;
    Ok(applied)
}

fn walk(
    node: &mut Value,
    path: &str,
    sources: &HashSet<String>,
    direction: Direction,
    applied: &mut Vec<AppliedStep>,
) -> Result<()> {
    match node {
        Value::Object(map) => {
            let steps: Vec<Value> = match map.get("errata") {
                Some(Value::Array(steps)) => steps.clone(),
                _ => Vec::new(),
            };
            let selected: Vec<&Value> = steps
                .iter()
                .filter(|s| {
                    s.get("source")
                        .and_then(Value::as_str)
                        .is_some_and(|src| sources.contains(src))
                })
                .collect();
            let ordered: Vec<&Value> = match direction {
                Direction::Revert => selected.into_iter().rev().collect(),
                Direction::Apply => selected,
            };
            for step in ordered {
                apply_step(node, step, direction, path)?;
                applied.push(AppliedStep {
                    path: path.to_owned(),
                    op: str_field(step, "op").unwrap_or_default().to_owned(),
                    field: str_field(step, "field").unwrap_or_default().to_owned(),
                });
            }
            let Value::Object(map) = node else {
                unreachable!()
            };
            for (key, child) in map.iter_mut() {
                if key == "errata" || key == "corrections" {
                    continue;
                }
                walk(child, &format!("{path}.{key}"), sources, direction, applied)?;
            }
        }
        Value::Array(items) => {
            for (i, child) in items.iter_mut().enumerate() {
                let label = child
                    .get("id")
                    .and_then(Value::as_str)
                    .map(|id| format!("{path}[{id}]"))
                    .unwrap_or_else(|| format!("{path}[{i}]"));
                walk(child, &label, sources, direction, applied)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn str_field<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}

fn apply_step(obj: &mut Value, step: &Value, direction: Direction, path: &str) -> Result<()> {
    let bad = |why: &str| Error::Invalid(format!("errata step at {path}: {why}: {step}"));
    let op = str_field(step, "op").ok_or_else(|| bad("missing op"))?;
    let field = str_field(step, "field").ok_or_else(|| bad("missing field"))?;
    let (old, new) = (step.get("previous"), step.get("current"));
    let target = obj.get_mut(field).ok_or_else(|| bad("field not present"))?;
    match op {
        "set" => {
            let (from, to) = match direction {
                Direction::Revert => (new, old),
                Direction::Apply => (old, new),
            };
            let to = to
                .ok_or_else(|| bad("set without previous/current"))?
                .clone();
            let slot = match step.get("key") {
                None => target,
                Some(Value::Object(key)) => {
                    let attr = str_field(step, "attr").ok_or_else(|| bad("key without attr"))?;
                    let items = target
                        .as_array_mut()
                        .ok_or_else(|| bad("keyed set on non-list"))?;
                    let item = items
                        .iter_mut()
                        .find(|item| key.iter().all(|(k, v)| item.get(k) == Some(v)))
                        .ok_or_else(|| bad("no list item matches key"))?;
                    item.get_mut(attr).ok_or_else(|| bad("attr not present"))?
                }
                Some(_) => return Err(bad("key is not an object")),
            };
            if let Some(from) = from
                && slot != from
            {
                return Err(bad(&format!("expected {from}, found {slot}")));
            }
            *slot = to;
        }
        "add" | "remove" => {
            let value = step.get("value").ok_or_else(|| bad("missing value"))?;
            let items = target
                .as_array_mut()
                .ok_or_else(|| bad("add/remove on non-list"))?;
            let insert = (op == "add") == (direction == Direction::Apply);
            if insert {
                if items.contains(value) {
                    return Err(bad("value already present"));
                }
                insert_in_order(items, value.clone());
            } else {
                let pos = items
                    .iter()
                    .position(|v| v == value)
                    .ok_or_else(|| bad("value not present"))?;
                items.remove(pos);
            }
        }
        other => return Err(bad(&format!("unsupported op {other}"))),
    }
    Ok(())
}

/// Sort key for list items: a skill or id when present, otherwise the JSON text.
fn sort_key(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other
            .get("skill")
            .or_else(|| other.get("id"))
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| other.to_string()),
    }
}

/// Lists in the data carry no meaningful order, but most are kept sorted. Insert at the sorted
/// position when the list is sorted, so apply/revert round trips reproduce the source exactly.
fn insert_in_order(items: &mut Vec<Value>, value: Value) {
    let keys: Vec<String> = items.iter().map(sort_key).collect();
    if keys.windows(2).all(|w| w[0] <= w[1]) {
        let key = sort_key(&value);
        let pos = keys.partition_point(|k| *k <= key);
        items.insert(pos, value);
    } else {
        items.push(value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn src() -> HashSet<String> {
        HashSet::from(["rs_e1_2026_01_01".to_owned()])
    }

    #[test]
    fn set_add_remove_round_trip() {
        let post = json!({"items": [{
            "id": "knight", "cost": 100, "skills": [{"skill": "block"}, {"skill": "loner", "param": "3+"}],
            "secondary": ["a"],
            "errata": [
                {"op": "set", "field": "cost", "previous": 95, "current": 100, "source": "rs_e1_2026_01_01", "ref": "r"},
                {"op": "set", "field": "skills", "key": {"skill": "loner"}, "attr": "param",
                 "previous": "4+", "current": "3+", "source": "rs_e1_2026_01_01", "ref": "r"},
                {"op": "add", "field": "skills", "value": {"skill": "block"}, "source": "rs_e1_2026_01_01", "ref": "r"},
                {"op": "remove", "field": "secondary", "value": "m", "source": "rs_e1_2026_01_01", "ref": "r"},
                {"op": "set", "field": "cost", "previous": 1, "current": 2, "source": "other", "ref": "r"}
            ]
        }]});
        let mut base = post.clone();
        let steps = transform(&mut base, &src(), Direction::Revert).unwrap();
        assert_eq!(steps.len(), 4);
        assert_eq!(steps[0].path, "$.items[knight]");
        let k = &base["items"][0];
        assert_eq!(k["cost"], 95);
        assert_eq!(k["skills"], json!([{"skill": "loner", "param": "4+"}]));
        assert_eq!(k["secondary"], json!(["a", "m"]));
        // The skill list was sorted, so re-adding "block" puts it back first.
        let mut again = base.clone();
        transform(&mut again, &src(), Direction::Apply).unwrap();
        assert_eq!(again, post);
    }

    #[test]
    fn mismatched_current_value_is_an_error() {
        let mut doc = json!({"cost": 7, "errata": [
            {"op": "set", "field": "cost", "previous": 1, "current": 2, "source": "rs_e1_2026_01_01", "ref": "r"}]});
        assert!(transform(&mut doc, &src(), Direction::Revert).is_err());
    }
}
