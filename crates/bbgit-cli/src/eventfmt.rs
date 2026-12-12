//! Reading events: stored JSON (owners, inputs, changes) turned into text a commissioner can
//! scan. Presentation only; nothing here changes what events record.

use bbgit_core::event::{self, Action, Change, Event, Op, Owner, expr};
use bbgit_core::id;
use bbgit_core::team;
use bbgit_core::{Db, Money, ObjectId, Role};
use serde_json::{Map, Value};

use crate::render::{self, Out};

/// Fields whose numbers are gold pieces.
const MONEY: [&str; 7] = ["treasury", "fee", "cost", "price", "budget", "cv", "tv"];

fn is_money_key(key: &str) -> bool {
    let last = key.rsplit('.').next().unwrap_or(key);
    MONEY.contains(&last)
}

/// A stored object or user id (32 hex characters).
fn is_object_id(s: &str) -> bool {
    s.len() == 32 && s.chars().all(|c| c.is_ascii_hexdigit())
}

/// Formats stored values against one database: ids become handles and names.
pub struct Fmt<'a> {
    pub db: &'a Db,
    pub out: Out,
    /// The event being shown, for resolving the rule references it stores.
    at: Option<event::Explained>,
}

/// An expression as text: `-2 × teams.json#teams/dwarf/reroll_cost`.
pub fn expr_text(v: &Value) -> String {
    match v {
        Value::Object(m) if m.contains_key("$rule") => {
            m["$rule"].as_str().unwrap_or("?").to_owned()
        }
        Value::Object(m) if m.contains_key("$mul") => {
            let factors = m["$mul"].as_array().cloned().unwrap_or_default();
            let mut sign = "";
            let mut parts = Vec::new();
            for f in &factors {
                match f.as_i64() {
                    Some(-1) => sign = "-",
                    Some(1) => {}
                    _ => parts.push(expr_text(f)),
                }
            }
            let mut text = format!("{sign}{}", parts.join(" × "));
            if let Some(d) = m.get("div").and_then(Value::as_i64) {
                text = format!("{text} / {d}");
            }
            text
        }
        Value::Object(m) if m.contains_key("$sum") => {
            let terms: Vec<String> = m["$sum"]
                .as_array()
                .map(|a| a.iter().map(expr_text).collect())
                .unwrap_or_default();
            format!("({})", terms.join(" + "))
        }
        Value::Object(m) if m.contains_key("$div") => {
            let terms: Vec<String> = m["$div"]
                .as_array()
                .map(|a| a.iter().map(expr_text).collect())
                .unwrap_or_default();
            format!("({})", terms.join(" / "))
        }
        Value::Object(m) if m.contains_key("$of") => {
            let of = &m["$of"];
            format!(
                "e:{}/{} change {}",
                id::short(of["event"].as_str().unwrap_or("")),
                of["action"].as_u64().unwrap_or(0) + 1,
                of["change"].as_u64().unwrap_or(0) + 1
            )
        }
        other => other.to_string(),
    }
}

impl<'a> Fmt<'a> {
    pub fn new(db: &'a Db, out: Out) -> Self {
        Fmt { db, out, at: None }
    }

    /// A formatter that also shows what the rule references `e` stores give.
    pub fn for_event(db: &'a Db, out: Out, e: &Event) -> Self {
        Fmt {
            db,
            out,
            at: event::explain(db, e).ok(),
        }
    }

    /// An action's inputs, rule references followed by what they give at the event.
    pub fn inputs(&self, a: &Action) -> String {
        let mut inputs = a.inputs.clone();
        if let (Some(at), Some(m)) = (&self.at, inputs.as_object_mut()) {
            for (key, v) in m.iter_mut() {
                if let (Some(r), Some(obj)) =
                    (at.inputs.get(&(a.idx, key.clone())), v.as_object_mut())
                {
                    obj.entry("value").or_insert_with(|| r.clone());
                }
            }
        }
        self.fields(&inputs, &[])
    }

    /// A number with the field's unit.
    fn number(&self, key: &str, n: i64, signed: bool) -> String {
        let text = if is_money_key(key) {
            Money::gp(n).to_string()
        } else {
            n.to_string()
        };
        if signed && n >= 0 {
            format!("+{text}")
        } else {
            text
        }
    }

    /// A user's handle, or an object as `@xxxxxxxx Name`.
    pub fn object(&self, object: &str) -> String {
        let handle = team::handle_of(self.db, object);
        if !handle.as_str().starts_with('@') {
            return handle.into_string();
        }
        let short = self.out.dim(&format!("@{}", id::short(object)));
        match self.name_of(object) {
            Some(name) => format!("{short} {name}"),
            None => short,
        }
    }

    fn name_of(&self, object: &str) -> Option<String> {
        let state = event::current_state(self.db, object).ok()?;
        state["name"]
            .as_str()
            .or_else(|| state["slug"].as_str())
            .map(str::to_owned)
    }

    /// The person or rule that decided an action: `alice (coach)`, `rule casualty_table (roll
    /// 13, 6)`.
    pub fn owner(&self, owner: &Owner) -> String {
        match owner {
            Owner::Rule { rule, inputs } => {
                let inputs = self.fields(inputs, &[]);
                if inputs.is_empty() {
                    format!("rule {rule}")
                } else {
                    format!("rule {rule} ({inputs})")
                }
            }
            Owner::Person { role, user } => {
                format!("{} ({role})", team::handle_of(self.db, user.as_str()))
            }
        }
    }

    /// The owner, when someone or something other than the event's actor decided the action.
    pub fn other_owner(
        &self,
        actor_user: &ObjectId,
        actor_role: Role,
        a: &Action,
    ) -> Option<String> {
        let same = matches!(&a.owner, Owner::Person { role, user } if *role == actor_role && user == actor_user);
        (!same).then(|| self.owner(&a.owner))
    }

    /// A value under `key`, or `None` when there is nothing worth showing (null, empty, an
    /// untouched adjustment cell).
    pub fn value(&self, key: &str, v: &Value) -> Option<String> {
        match v {
            Value::Null => None,
            // `false` flags (dead, niggling) are the default: only `true` is news.
            Value::Bool(b) => b.then(|| "yes".into()),
            Value::Number(n) => Some(match n.as_i64() {
                Some(i) if is_money_key(key) => Money::gp(i).to_string(),
                _ => n.to_string(),
            }),
            Value::String(s) if is_object_id(s) => Some(if key == "event" {
                format!("e:{}", id::short(s))
            } else {
                self.object(s)
            }),
            Value::String(s) => Some(s.clone()),
            Value::Array(items) => {
                let parts: Vec<String> = items.iter().filter_map(|i| self.value(key, i)).collect();
                (!parts.is_empty()).then(|| parts.join(", "))
            }
            Value::Object(m) => self.object_value(key, m),
        }
    }

    fn object_value(&self, key: &str, m: &Map<String, Value>) -> Option<String> {
        // A rule reference: where the value comes from, then what it gives at this event.
        if let Some(rule) = m.get("rule").and_then(Value::as_str) {
            let money = !rule.contains("spp")
                && ["cost", "budget", "price"].iter().any(|w| rule.contains(w));
            let value = m.get("value").cloned();
            let shown = value.map(|value| match value.as_i64() {
                Some(i) if money => Money::gp(i).to_string(),
                _ => self.value(key, &value).unwrap_or_else(|| "-".into()),
            });
            return Some(match shown {
                Some(v) => format!("{rule} ({v})"),
                None => rule.to_owned(),
            });
        }
        // An expression inside a stored element whose value is not to hand: its text.
        if m.keys().any(|k| k.starts_with('$')) {
            return Some(expr_text(&Value::Object(m.clone())));
        }
        // An adjustment cell `{set?, add}`.
        if m.keys().all(|k| k == "set" || k == "add") && !m.is_empty() {
            let add = m.get("add").and_then(Value::as_i64).unwrap_or(0);
            let set = m.get("set").filter(|v| !v.is_null());
            let num = |n: i64| {
                if is_money_key(key) {
                    Money::gp(n).to_string()
                } else {
                    n.to_string()
                }
            };
            return match (set.and_then(Value::as_i64), add) {
                (None, 0) => None,
                (None, a) => Some(format!("{}{}", if a > 0 { "+" } else { "" }, num(a))),
                (Some(s), 0) => Some(format!("= {}", num(s))),
                (Some(s), a) => Some(format!("= {} {:+}", num(s), a)),
            };
        }
        let inner = self.joined(&Value::Object(m.clone()), &[], ", ");
        (!inner.is_empty()).then(|| format!("({inner})"))
    }

    /// `key value · key value`, skipping what [`Fmt::value`] skips and the `skip` keys.
    pub fn fields(&self, v: &Value, skip: &[&str]) -> String {
        self.joined(v, skip, " · ")
    }

    /// Like [`Fmt::fields`] with another separator.
    pub fn joined(&self, v: &Value, skip: &[&str], sep: &str) -> String {
        match v {
            Value::Object(m) => m
                .iter()
                .filter(|(k, _)| k.as_str() != "summary" && !skip.contains(&k.as_str()))
                .filter_map(|(k, v)| self.value(k, v).map(|t| format!("{k} {t}")))
                .collect::<Vec<_>>()
                .join(sep),
            other => self.value("", other).unwrap_or_default(),
        }
    }

    /// One change: `add      @32502b77 Reavers · treasury -100k`. A create gives a second
    /// line with the new object's fields. A change that refers to the rules shows the reference
    /// and then what it gives (`treasury -teams.json#…/cost (-100k)`); a created object or
    /// pushed element shows its resolved fields and a line naming the rules they came from.
    pub fn change(&self, action: usize, c: &Change) -> Vec<String> {
        let op = c.op.as_str();
        let target = self.object(c.object_id.as_str());
        let field = c.field.as_str();
        let resolved = self
            .at
            .as_ref()
            .and_then(|at| at.changes.get(&(action, c.idx)));
        let value = resolved.unwrap_or(&c.value);
        let rules_line = |lines: &mut Vec<String>| {
            let refs = expr::references(&c.value);
            if !refs.is_empty() {
                lines.push(format!(
                    "{:<8} {}",
                    "",
                    self.out.dim(&format!("from {}", refs.join(", ")))
                ));
            }
        };
        let body = match c.op {
            Op::Create => {
                let kind = value["kind"].as_str().unwrap_or("object");
                // The label already names the object, unless it was renamed since.
                let mut skip = vec!["kind"];
                if value["name"].as_str() == self.name_of(c.object_id.as_str()).as_deref() {
                    skip.push("name");
                }
                let fields = self.fields(value, &skip);
                let mut lines = vec![
                    format!("{op:<8} {kind} {target}"),
                    format!("{:<8} {fields}", ""),
                ];
                rules_line(&mut lines);
                return lines;
            }
            Op::Add | Op::CellAdd if expr::has_expr(&c.value) => {
                let shown = value
                    .as_i64()
                    .map(|n| format!(" ({})", self.number(field, n, true)))
                    .unwrap_or_default();
                format!("{field} {}{shown}", signed_expr(&expr_text(&c.value)))
            }
            Op::Add | Op::CellAdd => {
                let n = c.value.as_i64().unwrap_or(0);
                format!("{field} {}", self.number(field, n, true))
            }
            Op::Push => {
                let element = match value {
                    Value::Object(_) => self.fields(value, &["id"]),
                    other => self.value(field, other).unwrap_or_default(),
                };
                let mut lines = vec![format!("{op:<8} {target} · {field} + {element}")];
                rules_line(&mut lines);
                return lines;
            }
            Op::Pull => format!(
                "{field} - {}",
                self.value(field, &c.value).unwrap_or_default()
            ),
            Op::Unset => field.to_owned(),
            Op::Set | Op::CellSet => {
                // A replaced value shows `false` too: here it is the news.
                let shown = |v: &Value| match v {
                    Value::Bool(b) => Some(if *b { "yes" } else { "no" }.to_owned()),
                    v => self.value(field, v),
                };
                let value = shown(&c.value).unwrap_or_else(|| "-".into());
                match shown(&c.prev) {
                    Some(prev) => {
                        format!("{field} {value} {}", self.out.dim(&format!("(was {prev})")))
                    }
                    None => format!("{field} {value}"),
                }
            }
        };
        vec![format!("{op:<8} {target} · {body}")]
    }
}

/// `+x` for an expression that adds, `-x` as it stands.
fn signed_expr(text: &str) -> String {
    if text.starts_with('-') {
        text.to_owned()
    } else {
        format!("+{text}")
    }
}

/// An action as one line of a list: `3. Reavers.Lance.injuries +Broken Shoulder · owner rule
/// casualty_table (roll 13, 6)`.
pub fn action_line(fmt: &Fmt<'_>, actor_user: &ObjectId, actor_role: Role, a: &Action) -> String {
    let mut line = format!("{}. {}", a.idx + 1, a.summary());
    if let Some(owner) = fmt.other_owner(actor_user, actor_role, a) {
        line.push_str(&fmt.out.dim(&format!(" · owner {owner}")));
    }
    line
}

/// The stored time of an event, to the minute, in UTC.
pub fn time(e: &Event) -> String {
    format!("{} UTC", render::when(&e.created_at))
}
