//! Rule references inside change values.
//!
//! A normal action does not store the rule values it used; it stores where they come from.
//! Buying a Grail Knight records `treasury += {"$mul": [-1, {"$rule":
//! "teams.json#teams/bretonnian/positionals/grail_knight/cost"}]}`, and the value is looked up
//! in the rules in force at that position, both when the event is built and whenever history
//! is replayed. The same facts replayed under other versions give those versions' values, which
//! is what copying a team between rulesets needs. Commissioner overrides and what people type
//! (names, numbers, dice) stay literal.
//!
//! Expressions, anywhere inside a change value:
//! - `{"$rule": "doc#a/b/c", "default"?: v}`: a value of the effective rules. Path segments name
//!   object keys; inside an array they match an element's `id`, `result`, `advancement_number`
//!   or `event`, never a position, so a reference stays valid in another version.
//! - `{"$mul": [e, ...], "div"?: n}`: the integer product, divided by `n` (rounded towards zero).
//! - `{"$sum": [e, ...]}`: the integer sum.
//! - `{"$div": [a, b]}`: `a / b` exactly; a remainder is an error, so nothing is ever rounded
//!   that the rules do not say to round (winnings keep the half).
//! - `{"$of": {"event": id, "action": a, "change": c}}`: the value change `c` of action `a` of
//!   an earlier event resolved to. Corrections invert through it, so an inverse undoes exactly
//!   what the original did, whatever the rules in force when the correction is made.

use std::collections::{BTreeMap, HashMap};

use serde_json::{Map, Value, json};

use crate::{Db, Error, EventId, Result, preset};

/// Effective rule documents by file name, as [`preset::effective_docs`] gives them.
pub type Docs = BTreeMap<String, Value>;

/// Which change a resolved value belongs to: (event id, action index, change index).
pub type ChangeKey = (EventId, usize, usize);

const ARRAY_KEYS: [&str; 4] = ["id", "result", "advancement_number", "event"];

/// Look up a rule reference `doc#a/b/c` in effective docs.
pub fn lookup<'a>(docs: &'a Docs, reference: &str) -> Option<&'a Value> {
    let (doc, path) = reference.split_once('#')?;
    let mut cur = docs.get(doc)?;
    for seg in path.split('/').filter(|s| !s.is_empty()) {
        cur = match cur {
            Value::Object(m) => m.get(seg)?,
            Value::Array(a) => a.iter().find(|e| matches_segment(e, seg))?,
            _ => return None,
        };
    }
    Some(cur)
}

pub(crate) fn matches_segment(e: &Value, seg: &str) -> bool {
    ARRAY_KEYS.iter().any(|k| match e.get(*k) {
        Some(Value::String(s)) => s == seg,
        Some(Value::Number(n)) => n.to_string() == seg,
        _ => false,
    })
}

/// The key naming an array element in a reference, if it has one of the keys [`lookup`] matches.
fn element_key(e: &Value) -> Option<String> {
    ARRAY_KEYS.iter().find_map(|k| match e.get(*k) {
        Some(Value::String(s)) => Some(s.clone()),
        Some(Value::Number(n)) => Some(n.to_string()),
        _ => None,
    })
}

/// Write `value` at a rule reference, or remove what is there when `value` is `None`: the writer
/// matching [`lookup`]. A missing object key is created; a missing array element is added when
/// it is the last segment (`value` must then carry its key). Returns whether anything was
/// written.
pub fn set_at(docs: &mut Docs, reference: &str, value: Option<&Value>) -> bool {
    let Some((doc, path)) = reference.split_once('#') else {
        return false;
    };
    match docs.get_mut(doc) {
        Some(root) => set_in(root, path, value),
        None => false,
    }
}

/// [`set_at`] within one document, `path` being the part after `#`.
pub fn set_in(root: &mut Value, path: &str, value: Option<&Value>) -> bool {
    let segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let mut cur = root;
    let Some((last, init)) = segs.split_last() else {
        match value {
            Some(v) => *cur = v.clone(),
            None => return false,
        }
        return true;
    };
    for seg in init {
        cur = match cur {
            Value::Object(m) => m
                .entry(seg.to_string())
                .or_insert_with(|| Value::Object(Map::new())),
            Value::Array(a) => match a.iter_mut().find(|e| matches_segment(e, seg)) {
                Some(e) => e,
                None => return false,
            },
            _ => return false,
        };
    }
    match cur {
        Value::Object(m) => match value {
            Some(v) => {
                m.insert(last.to_string(), v.clone());
                true
            }
            None => m.remove(*last).is_some(),
        },
        Value::Array(a) => {
            let at = a.iter().position(|e| matches_segment(e, last));
            match (at, value) {
                (Some(i), Some(v)) => a[i] = v.clone(),
                (Some(i), None) => {
                    a.remove(i);
                }
                (None, Some(v)) => a.push(v.clone()),
                (None, None) => return false,
            }
            true
        }
        _ => false,
    }
}

/// Every leaf that differs between two sets of effective rules, as `(reference, old, new)`
/// (`None`: absent on that side). Leaves use [`lookup`]'s reference form: array elements are
/// named by their `id`, `result`, `advancement_number` or `event`; an array whose elements lack those
/// keys is one leaf. Errata and correction annotations are not values and are skipped.
pub fn changed_leaves(old: &Docs, new: &Docs) -> Vec<(String, Option<Value>, Option<Value>)> {
    fn walk(
        path: &str,
        l: Option<&Value>,
        r: Option<&Value>,
        out: &mut Vec<(String, Option<Value>, Option<Value>)>,
    ) {
        if l == r {
            return;
        }
        let sep = if path.ends_with('#') { "" } else { "/" };
        match (l, r) {
            (Some(Value::Object(lm)), Some(Value::Object(rm))) => {
                let keys: std::collections::BTreeSet<&String> =
                    lm.keys().chain(rm.keys()).collect();
                for k in keys {
                    if k == "errata" || k == "corrections" {
                        continue;
                    }
                    walk(&format!("{path}{sep}{k}"), lm.get(k), rm.get(k), out);
                }
            }
            (Some(Value::Array(la)), Some(Value::Array(ra)))
                if la.iter().chain(ra).all(|e| element_key(e).is_some()) =>
            {
                let mut keys: Vec<String> = Vec::new();
                for e in la.iter().chain(ra) {
                    let k = element_key(e).expect("checked");
                    if !keys.contains(&k) {
                        keys.push(k);
                    }
                }
                let find = |a: &'_ [Value], k: &str| -> Option<Value> {
                    a.iter()
                        .find(|e| element_key(e).as_deref() == Some(k))
                        .cloned()
                };
                for k in keys {
                    let (le, re) = (find(la, &k), find(ra, &k));
                    walk(&format!("{path}{sep}{k}"), le.as_ref(), re.as_ref(), out);
                }
            }
            _ => out.push((path.to_owned(), l.cloned(), r.cloned())),
        }
    }
    let mut out = Vec::new();
    let names: std::collections::BTreeSet<&String> = old.keys().chain(new.keys()).collect();
    for name in names {
        walk(&format!("{name}#"), old.get(name), new.get(name), &mut out);
    }
    out
}

/// A rule value, with a fallback when the rules lack it.
pub fn rule(reference: &str, default: Option<Value>) -> Value {
    match default {
        Some(d) => json!({ "$rule": reference, "default": d }),
        None => json!({ "$rule": reference }),
    }
}

/// The expression for a rule input as [`crate::team::rules::rule_ref`] records it.
pub fn of_input(input: &Value) -> Value {
    rule(
        input["rule"].as_str().unwrap_or_default(),
        input.get("default").cloned(),
    )
}

pub fn mul(factors: Vec<Value>) -> Value {
    json!({ "$mul": factors })
}

pub fn mul_div(factors: Vec<Value>, div: i64) -> Value {
    json!({ "$mul": factors, "div": div })
}

pub fn sum(terms: Vec<Value>) -> Value {
    json!({ "$sum": terms })
}

/// `a / b`, exactly.
pub fn div(a: Value, b: Value) -> Value {
    json!({ "$div": [a, b] })
}

/// `-e`.
pub fn neg(e: Value) -> Value {
    mul(vec![json!(-1), e])
}

/// The value an earlier change resolved to.
pub fn of(key: &ChangeKey) -> Value {
    json!({ "$of": { "event": key.0, "action": key.1, "change": key.2 } })
}

fn is_expr_object(m: &Map<String, Value>) -> bool {
    m.keys().any(|k| k.starts_with('$'))
}

/// Whether a value holds any expression.
pub fn has_expr(v: &Value) -> bool {
    match v {
        Value::Object(m) => is_expr_object(m) || m.values().any(has_expr),
        Value::Array(a) => a.iter().any(has_expr),
        _ => false,
    }
}

/// Every rule reference a value uses, in order.
pub fn references(v: &Value) -> Vec<String> {
    fn walk(v: &Value, out: &mut Vec<String>) {
        match v {
            Value::Object(m) => {
                if let Some(r) = m.get("$rule").and_then(Value::as_str)
                    && !out.iter().any(|x| x == r)
                {
                    out.push(r.to_owned());
                }
                m.values().for_each(|x| walk(x, out));
            }
            Value::Array(a) => a.iter().for_each(|x| walk(x, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(v, &mut out);
    out
}

/// Resolves expressions against the rules in force, caching the documents per version pair and
/// remembering what each change resolved to (for `$of`).
pub struct Resolver<'a> {
    db: &'a Db,
    docs: HashMap<(String, String), Docs>,
    versions: Option<(String, String)>,
    /// What each change holding an expression resolved to.
    pub resolved: HashMap<ChangeKey, Value>,
}

impl<'a> Resolver<'a> {
    /// Resolve under the versions the league state names at each position.
    pub fn new(db: &'a Db) -> Self {
        Resolver {
            db,
            docs: HashMap::new(),
            versions: None,
            resolved: HashMap::new(),
        }
    }

    /// Resolve every expression under these versions instead.
    pub fn under(db: &'a Db, ruleset_version: &str, preset_version: &str) -> Self {
        let mut r = Self::new(db);
        r.versions = Some((ruleset_version.to_owned(), preset_version.to_owned()));
        r
    }

    fn docs(&mut self, league: Option<&Value>) -> Result<&Docs> {
        let pair = match (&self.versions, league) {
            (Some(v), _) => v.clone(),
            (None, Some(l)) => (
                l["ruleset_version"].as_str().unwrap_or_default().to_owned(),
                l["preset_version"].as_str().unwrap_or_default().to_owned(),
            ),
            (None, None) => {
                return Err(Error::Invalid(
                    "a rule reference needs a league's rules".into(),
                ));
            }
        };
        if !self.docs.contains_key(&pair) {
            let (docs, _) = preset::effective_docs(self.db, &pair.0, &pair.1)?;
            self.docs.insert(pair.clone(), docs);
        }
        Ok(&self.docs[&pair])
    }

    /// Resolve every expression in `v`. `league` is the league's state at this position.
    pub fn resolve(&mut self, league: Option<&Value>, v: &Value) -> Result<Value> {
        match v {
            Value::Object(m) if is_expr_object(m) => self.eval(league, m),
            Value::Object(m) => {
                let mut out = Map::new();
                for (k, x) in m {
                    out.insert(k.clone(), self.resolve(league, x)?);
                }
                Ok(Value::Object(out))
            }
            Value::Array(a) => a
                .iter()
                .map(|x| self.resolve(league, x))
                .collect::<Result<Vec<_>>>()
                .map(Value::Array),
            other => Ok(other.clone()),
        }
    }

    fn int(&mut self, league: Option<&Value>, v: &Value) -> Result<i64> {
        let r = self.resolve(league, v)?;
        r.as_i64()
            .ok_or_else(|| Error::Invalid(format!("{r} is not a whole number")))
    }

    fn eval(&mut self, league: Option<&Value>, m: &Map<String, Value>) -> Result<Value> {
        if let Some(r) = m.get("$rule") {
            let reference = r
                .as_str()
                .ok_or_else(|| Error::Invalid(format!("bad rule reference {r}")))?;
            let docs = self.docs(league)?;
            return match lookup(docs, reference) {
                Some(found) => Ok(found.clone()),
                None => m.get("default").cloned().ok_or_else(|| {
                    Error::Invalid(format!("the rules in force have no {reference}"))
                }),
            };
        }
        if let Some(Value::Array(factors)) = m.get("$mul") {
            let mut product = 1i64;
            for f in factors {
                product = product.saturating_mul(self.int(league, f)?);
            }
            let div = m.get("div").and_then(Value::as_i64).unwrap_or(1);
            if div == 0 {
                return Err(Error::Invalid("division by zero in a rule value".into()));
            }
            return Ok(json!(product / div));
        }
        if let Some(Value::Array(terms)) = m.get("$sum") {
            let mut total = 0i64;
            for t in terms {
                total = total.saturating_add(self.int(league, t)?);
            }
            return Ok(json!(total));
        }
        if let Some(Value::Array(ab)) = m.get("$div") {
            let [a, b] = ab.as_slice() else {
                return Err(Error::Invalid("$div takes two terms".into()));
            };
            let (a, b) = (self.int(league, a)?, self.int(league, b)?);
            if b == 0 || a % b != 0 {
                return Err(Error::Invalid(format!(
                    "{a} / {b} is not a whole number; the rules round nothing here"
                )));
            }
            return Ok(json!(a / b));
        }
        if let Some(of) = m.get("$of") {
            let key: ChangeKey = (
                EventId::from(of["event"].as_str().unwrap_or_default()),
                of["action"].as_u64().unwrap_or(0) as usize,
                of["change"].as_u64().unwrap_or(0) as usize,
            );
            return self.resolved.get(&key).cloned().ok_or_else(|| {
                Error::Invalid(format!(
                    "the value of change {}/{}/{} is not known here",
                    key.0, key.1, key.2
                ))
            });
        }
        Err(Error::Invalid(format!(
            "unknown expression {}",
            Value::Object(m.clone())
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn docs() -> Docs {
        Docs::from([(
            "teams.json".to_owned(),
            json!({
                "teams": [
                    {"id": "bretonnian", "positionals": [
                        {"id": "grail_knight", "cost": 95000},
                        {"id": "squire", "cost": 50000}
                    ]}
                ],
                "spp": [{"advancement_number": 2, "chosen_primary": 8}],
                "errata": ["a note"],
                "plain": [1, 2, 3]
            }),
        )])
    }

    const KNIGHT: &str = "teams.json#teams/bretonnian/positionals/grail_knight/cost";

    // ---- References ----------------------------------------------------------------------

    #[test]
    fn lookup_names_array_elements_by_key_never_by_position() {
        let d = docs();
        assert_eq!(lookup(&d, KNIGHT), Some(&json!(95000)));
        assert_eq!(
            lookup(&d, "teams.json#spp/2/chosen_primary"),
            Some(&json!(8))
        );
        assert_eq!(lookup(&d, "teams.json#plain/0"), None);
        assert_eq!(lookup(&d, "teams.json#teams/orc"), None);
        assert_eq!(lookup(&d, "other.json#teams"), None);
        assert_eq!(lookup(&d, "no hash"), None);
        assert_eq!(lookup(&d, "teams.json#"), d.get("teams.json"));
    }

    #[test]
    fn set_in_writes_what_lookup_reads() {
        let mut d = docs();
        assert!(set_at(&mut d, KNIGHT, Some(&json!(100000))));
        assert_eq!(lookup(&d, KNIGHT), Some(&json!(100000)));
        // A missing object key is made along the way.
        assert!(set_at(&mut d, "teams.json#new/deep/key", Some(&json!(1))));
        assert_eq!(lookup(&d, "teams.json#new/deep/key"), Some(&json!(1)));
        // A missing array element is added only as the last segment.
        let squire = "teams.json#teams/bretonnian/positionals/lineman";
        assert!(set_at(
            &mut d,
            squire,
            Some(&json!({"id": "lineman", "cost": 1}))
        ));
        assert_eq!(lookup(&d, &format!("{squire}/cost")), Some(&json!(1)));
        assert!(!set_at(
            &mut d,
            "teams.json#teams/orc/positionals",
            Some(&json!([]))
        ));
        // Removal, and removing what is not there.
        assert!(set_at(&mut d, squire, None));
        assert_eq!(lookup(&d, squire), None);
        assert!(!set_at(&mut d, squire, None));
        assert!(!set_at(&mut d, "other.json#x", Some(&json!(1))));
    }

    #[test]
    fn set_in_with_an_empty_path_replaces_the_root() {
        let mut root = json!({"a": 1});
        assert!(set_in(&mut root, "", Some(&json!(2))));
        assert_eq!(root, json!(2));
        assert!(!set_in(&mut root, "", None));
    }

    #[test]
    fn changed_leaves_names_each_difference_by_reference() {
        let old = docs();
        let mut new = docs();
        set_at(&mut new, KNIGHT, Some(&json!(100000)));
        set_at(
            &mut new,
            "teams.json#teams/bretonnian/positionals/squire",
            None,
        );
        set_at(
            &mut new,
            "teams.json#errata",
            Some(&json!(["another note"])),
        );
        set_at(&mut new, "teams.json#plain", Some(&json!([1, 2])));
        new.insert("league.json".into(), json!({"budget": 1000000}));
        let changed = changed_leaves(&old, &new);
        let squire = old["teams.json"]["teams"][0]["positionals"][1].clone();
        assert_eq!(
            changed,
            [
                (
                    "league.json#".to_owned(),
                    None,
                    Some(json!({"budget": 1000000}))
                ),
                (
                    "teams.json#plain".to_owned(),
                    Some(json!([1, 2, 3])),
                    Some(json!([1, 2]))
                ),
                (KNIGHT.to_owned(), Some(json!(95000)), Some(json!(100000))),
                (
                    "teams.json#teams/bretonnian/positionals/squire".to_owned(),
                    Some(squire),
                    None
                ),
            ]
        );
        assert!(changed_leaves(&old, &old).is_empty());
    }

    #[test]
    fn references_are_listed_once_in_order() {
        let v = json!({"treasury": sum(vec![
            neg(rule(KNIGHT, None)),
            mul(vec![json!(2), rule("league.json#rerolls", Some(json!(0)))]),
            rule(KNIGHT, None),
        ])});
        assert_eq!(references(&v), [KNIGHT, "league.json#rerolls"]);
        assert!(has_expr(&v));
        assert!(!has_expr(&json!({"name": "Sir Gawain", "spp": [1, 2]})));
        assert!(references(&json!(5)).is_empty());
    }

    // ---- Evaluation ----------------------------------------------------------------------

    /// A resolver on an empty database, its rules preloaded with [`docs`].
    fn resolve(v: Value) -> Result<Value> {
        let db = Db::open_in_memory().unwrap();
        let mut r = Resolver::under(&db, "rules", "preset");
        r.docs.insert(("rules".into(), "preset".into()), docs());
        r.resolved
            .insert((EventId::from("e1"), 0, 1), json!(-50000));
        r.resolve(None, &v)
    }

    #[test]
    fn rules_resolve_with_their_default_as_a_fallback() {
        assert_eq!(resolve(rule(KNIGHT, None)).unwrap(), json!(95000));
        assert_eq!(
            resolve(rule("league.json#x", Some(json!(7)))).unwrap(),
            json!(7)
        );
        assert!(resolve(rule("league.json#x", None)).is_err());
        assert!(resolve(json!({"$rule": 5})).is_err());
    }

    #[test]
    fn a_rule_needs_a_league_or_versions() {
        let db = Db::open_in_memory().unwrap();
        assert!(
            Resolver::new(&db)
                .resolve(None, &rule(KNIGHT, None))
                .is_err()
        );
    }

    #[test]
    fn arithmetic_is_whole_and_exact() {
        assert_eq!(resolve(neg(rule(KNIGHT, None))).unwrap(), json!(-95000));
        assert_eq!(
            resolve(sum(vec![json!(1), json!(2), json!(-4)])).unwrap(),
            json!(-1)
        );
        // `div` on a product rounds towards zero.
        assert_eq!(resolve(mul_div(vec![json!(-7)], 2)).unwrap(), json!(-3));
        assert!(resolve(mul_div(vec![json!(1)], 0)).is_err());
        // `$div` refuses to round.
        assert_eq!(resolve(div(json!(90), json!(2))).unwrap(), json!(45));
        assert!(resolve(div(json!(91), json!(2))).is_err());
        assert!(resolve(div(json!(1), json!(0))).is_err());
        assert!(resolve(json!({"$div": [1]})).is_err());
        assert!(resolve(mul(vec![json!("ten")])).is_err());
        // Overflow saturates instead of wrapping.
        assert_eq!(
            resolve(mul(vec![json!(i64::MAX), json!(2)])).unwrap(),
            json!(i64::MAX)
        );
    }

    #[test]
    fn of_refers_to_what_an_earlier_change_resolved_to() {
        let key = (EventId::from("e1"), 0, 1);
        assert_eq!(resolve(neg(of(&key))).unwrap(), json!(50000));
        assert!(resolve(of(&(EventId::from("e2"), 0, 1))).is_err());
    }

    #[test]
    fn expressions_resolve_anywhere_inside_a_value() {
        let v =
            json!({"name": "Sir Gawain", "fees": [rule(KNIGHT, None), 3], "n": {"x": sum(vec![])}});
        assert_eq!(
            resolve(v).unwrap(),
            json!({"name": "Sir Gawain", "fees": [95000, 3], "n": {"x": 0}})
        );
        assert!(resolve(json!({"$nope": 1})).is_err());
    }
}
