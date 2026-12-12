//! Structural differences between two ruleset versions.

use serde_json::Value;

use super::documents;
use crate::{Db, Result};

/// One difference. `left`/`right` are `None` when the value exists on one side only.
#[derive(Clone, Debug, PartialEq)]
pub struct Difference {
    pub document: String,
    pub path: String,
    pub left: Option<Value>,
    pub right: Option<Value>,
}

/// Every value that differs between versions `a` and `b`. Errata and correction annotations
/// are ignored: they describe changes rather than being values themselves.
pub fn diff(db: &Db, a: &str, b: &str) -> Result<Vec<Difference>> {
    let (left, right) = (documents(db, a)?, documents(db, b)?);
    let mut out = Vec::new();
    let names: std::collections::BTreeSet<&String> = left.keys().chain(right.keys()).collect();
    for name in names {
        let mut sink = |path: String, l: Option<&Value>, r: Option<&Value>| {
            out.push(Difference {
                document: name.clone(),
                path,
                left: l.cloned(),
                right: r.cloned(),
            });
        };
        compare(left.get(name), right.get(name), "$".to_owned(), &mut sink);
    }
    Ok(out)
}

type Sink<'a> = dyn FnMut(String, Option<&Value>, Option<&Value>) + 'a;

/// A key that identifies items of both lists: every item is an object with a unique string
/// value under it. `id` is preferred; otherwise the first such key of the first item.
fn identity_key<'a>(la: &'a [Value], ra: &'a [Value]) -> Option<&'a str> {
    let first = la.first().or(ra.first())?.as_object()?;
    let unique = |items: &[Value], key: &str| {
        let mut seen = std::collections::HashSet::new();
        items.iter().all(|v| {
            v.get(key)
                .and_then(Value::as_str)
                .is_some_and(|s| seen.insert(s))
        })
    };
    std::iter::once("id")
        .chain(first.keys().map(String::as_str))
        .find(|key| unique(la, key) && unique(ra, key))
}

fn compare(l: Option<&Value>, r: Option<&Value>, path: String, sink: &mut Sink<'_>) {
    match (l, r) {
        (Some(Value::Object(lm)), Some(Value::Object(rm))) => {
            let keys: std::collections::BTreeSet<&String> = lm.keys().chain(rm.keys()).collect();
            for key in keys {
                if key == "errata" || key == "corrections" {
                    continue;
                }
                compare(lm.get(key), rm.get(key), format!("{path}.{key}"), sink);
            }
        }
        (Some(Value::Array(la)), Some(Value::Array(ra))) if la != ra => {
            if let Some(key) = identity_key(la, ra) {
                let id_of = |v: &Value| {
                    v.get(key)
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned()
                };
                for item in la {
                    let id = id_of(item);
                    let other = ra.iter().find(|o| id_of(o) == id);
                    compare(Some(item), other, format!("{path}[{id}]"), sink);
                }
                for item in ra
                    .iter()
                    .filter(|o| !la.iter().any(|i| id_of(i) == id_of(o)))
                {
                    compare(None, Some(item), format!("{path}[{}]", id_of(item)), sink);
                }
            } else {
                for item in la.iter().filter(|i| !ra.contains(i)) {
                    sink(path.clone(), Some(item), None);
                }
                for item in ra.iter().filter(|i| !la.contains(i)) {
                    sink(path.clone(), None, Some(item));
                }
            }
        }
        (l, r) if l != r => sink(path, l, r),
        _ => {}
    }
}
