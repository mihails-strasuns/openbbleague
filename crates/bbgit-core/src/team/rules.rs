//! `LeagueRules`: the typed view of a league's effective rules (ruleset version + preset).
//!
//! Every lookup that feeds a stored action also gives a rule reference
//! (`{"rule": "teams.json#teams/bretonnian/positionals/grail_knight/cost"}`). Events store the
//! reference, never the value it gives (see [`crate::event::expr`]), so the same facts evaluate
//! under whatever rules are in force.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::{Value, json};

use crate::{Db, Error, Result, preset};
use crate::{Money, Spp, TeamPhase};

/// The four characteristics a player has, plus AV.
pub const STATS: [&str; 5] = ["ma", "st", "ag", "pa", "av"];

/// Advancement kinds the league's SPP cost table prices.
pub const KINDS: [&str; 4] = [
    "random_primary",
    "chosen_primary",
    "chosen_secondary",
    "characteristic",
];

/// The effective rules of one (ruleset version, preset version) pair.
#[derive(Clone, Debug)]
pub struct LeagueRules {
    pub ruleset_version: String,
    pub preset_version: String,
    /// Each document shared, so overlaying an object's frozen values copies only what it
    /// changes.
    docs: BTreeMap<String, Arc<Value>>,
}

/// An object's frozen rule values (`frozen` in its state), which a forward-only merge records so
/// the object keeps its valuation under new rules.
pub fn frozen_of(state: &Value) -> Option<&serde_json::Map<String, Value>> {
    state.get("frozen").and_then(Value::as_object)
}

/// Where a rule value comes from, with the fallback used when the rules lack it.
pub fn rule_ref(doc: &str, path: &str, default: Option<Value>) -> Value {
    let mut r = json!({ "rule": format!("{doc}#{path}") });
    if let Some(d) = default {
        r["default"] = d;
    }
    r
}

/// The expression for a rule reference (see [`crate::event::expr`]).
pub fn expr(reference: &Value) -> Value {
    crate::event::expr::of_input(reference)
}

fn int(v: Option<&Value>) -> Option<i64> {
    v.and_then(Value::as_i64)
}

impl LeagueRules {
    pub fn load(db: &Db, ruleset_version: &str, preset_version: &str) -> Result<Self> {
        let (docs, _) = preset::effective_docs(db, ruleset_version, preset_version)?;
        Ok(LeagueRules {
            ruleset_version: ruleset_version.to_owned(),
            preset_version: preset_version.to_owned(),
            docs: docs.into_iter().map(|(k, v)| (k, Arc::new(v))).collect(),
        })
    }

    /// These rules with an object's frozen rule values written over them (see
    /// [`frozen_of`]): what values that object. `None` in the map means the value did not exist.
    pub fn with_frozen(&self, frozen: &serde_json::Map<String, Value>) -> LeagueRules {
        let mut out = self.clone();
        for (reference, value) in frozen {
            let Some((doc, path)) = reference.split_once('#') else {
                continue;
            };
            if let Some(d) = out.docs.get_mut(doc) {
                let v = (!value.is_null()).then_some(value);
                crate::event::expr::set_in(Arc::make_mut(d), path, v);
            }
        }
        out
    }

    /// The rules that value an object: these, overlaid with its frozen values if it has any.
    pub fn for_object<'a>(&'a self, state: &Value) -> std::borrow::Cow<'a, LeagueRules> {
        match frozen_of(state) {
            Some(f) if !f.is_empty() => std::borrow::Cow::Owned(self.with_frozen(f)),
            _ => std::borrow::Cow::Borrowed(self),
        }
    }

    /// The effective documents, by file name.
    pub fn docs(&self) -> BTreeMap<String, Value> {
        self.docs
            .iter()
            .map(|(k, v)| (k.clone(), (**v).clone()))
            .collect()
    }

    /// A rule value by reference (`doc#a/b`), as [`crate::event::expr::lookup`] finds it.
    pub fn value_at(&self, reference: &str) -> Option<&Value> {
        let (doc, path) = reference.split_once('#')?;
        let mut cur: &Value = self.docs.get(doc)?;
        for seg in path.split('/').filter(|s| !s.is_empty()) {
            cur = match cur {
                Value::Object(m) => m.get(seg)?,
                Value::Array(a) => a
                    .iter()
                    .find(|e| crate::event::expr::matches_segment(e, seg))?,
                _ => return None,
            };
        }
        Some(cur)
    }

    fn doc(&self, name: &str) -> &Value {
        self.docs.get(name).map(|d| &**d).unwrap_or(&Value::Null)
    }

    fn league(&self) -> &Value {
        self.doc("league.json")
    }

    // ---- rosters -------------------------------------------------------------------------

    pub fn roster(&self, id: &str) -> Option<&Value> {
        self.doc("teams.json")["teams"]
            .as_array()?
            .iter()
            .find(|t| t["id"] == id)
    }

    /// The positional ids of a roster, in roster order.
    pub fn positional_ids(&self, roster: &str) -> Vec<String> {
        self.roster(roster)
            .and_then(|r| r["positionals"].as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|p| p["id"].as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn roster_ids(&self) -> Vec<String> {
        self.doc("teams.json")["teams"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|t| t["id"].as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn roster_name<'a>(&'a self, id: &'a str) -> &'a str {
        self.roster(id)
            .and_then(|r| r["name"].as_str())
            .unwrap_or(id)
    }

    pub fn positional(&self, roster: &str, id: &str) -> Option<&Value> {
        self.roster(roster)?["positionals"]
            .as_array()?
            .iter()
            .find(|p| p["id"] == id)
    }

    pub fn positional_name<'a>(&'a self, roster: &str, id: &'a str) -> &'a str {
        self.positional(roster, id)
            .and_then(|p| p["name"].as_str())
            .unwrap_or(id)
    }

    /// The positional's hiring fee, with its rule reference.
    pub fn hiring_fee(&self, roster: &str, positional: &str) -> Option<(Money, Value)> {
        let fee = Money::gp(int(self.positional(roster, positional)?.get("cost"))?);
        Some((
            fee,
            rule_ref(
                "teams.json",
                &format!("teams/{roster}/positionals/{positional}/cost"),
                None,
            ),
        ))
    }

    /// The positional's base value of a characteristic (`None`: it has none, e.g. PA -).
    pub fn base_stat(&self, roster: &str, positional: &str, stat: &str) -> Option<i64> {
        int(self.positional(roster, positional)?.get(stat))
    }

    pub fn reroll_cost(&self, roster: &str) -> Option<(Money, Value)> {
        let c = Money::gp(int(self.roster(roster)?.get("reroll_cost"))?);
        Some((
            c,
            rule_ref("teams.json", &format!("teams/{roster}/reroll_cost"), None),
        ))
    }

    /// The roster's league or favoured-of choices, if it has to choose.
    pub fn choices(&self, roster: &str) -> Vec<String> {
        let Some(r) = self.roster(roster) else {
            return vec![];
        };
        let ids = |v: &Value| -> Vec<String> {
            v.as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().or_else(|| x["id"].as_str()).map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default()
        };
        let mut out = Vec::new();
        if r["league_choice"].as_str().is_some() {
            out.extend(ids(&r["leagues"]));
        }
        let favoured = r["special_rules"].as_array().is_some_and(|a| {
            a.iter()
                .any(|s| s["id"] == "favoured_of" || s == "favoured_of")
        });
        if favoured {
            out.extend(ids(&self.doc("teams.json")["favoured_of_choices"]));
        }
        out
    }

    pub fn has_special_rule(&self, roster: &str, rule: &str) -> bool {
        self.roster(roster)
            .and_then(|r| r["special_rules"].as_array())
            .is_some_and(|a| a.iter().any(|s| s["id"] == rule || s == rule))
    }

    pub fn apothecary_allowed(&self, roster: &str) -> bool {
        self.roster(roster)
            .and_then(|r| r["apothecary_allowed"].as_bool())
            .unwrap_or(true)
    }

    // ---- skills --------------------------------------------------------------------------

    pub fn skill(&self, id: &str) -> Option<&Value> {
        self.doc("skills.json")["skills"]
            .as_array()?
            .iter()
            .find(|s| s["id"] == id)
    }

    pub fn skill_name<'a>(&'a self, id: &'a str) -> &'a str {
        self.skill(id)
            .and_then(|s| s["name"].as_str())
            .unwrap_or(id)
    }

    pub fn skill_ids(&self) -> Vec<String> {
        self.doc("skills.json")["skills"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|s| s["id"].as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// `primary`, `secondary` or `None` (outside the positional's access).
    pub fn access(&self, roster: &str, positional: &str, skill: &str) -> Option<&'static str> {
        let p = self.positional(roster, positional)?;
        let cat = self.skill(skill)?["category"].as_str()?;
        let has = |k: &str| p[k].as_array().is_some_and(|a| a.iter().any(|c| c == cat));
        if has("primary") {
            Some("primary")
        } else if has("secondary") {
            Some("secondary")
        } else {
            None
        }
    }

    pub fn positional_skills(&self, roster: &str, positional: &str) -> Vec<String> {
        self.positional(roster, positional)
            .and_then(|p| p["skills"].as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|s| s["skill"].as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// A skill as a player of this positional has it: its name, with the roster's parameter
    /// when it gives one (`Loner (4+)`, `Mighty Blow (+1)`).
    pub fn skill_label(&self, roster: &str, positional: &str, skill: &str) -> String {
        let param = self
            .positional(roster, positional)
            .and_then(|p| p["skills"].as_array())
            .and_then(|a| a.iter().find(|s| s["skill"] == skill))
            .and_then(|s| s["param"].as_str());
        match param {
            Some(p) => format!("{} ({p})", self.skill_name(skill)),
            None => self.skill_name(skill).to_owned(),
        }
    }

    /// Does a random-skill roll (two D6) land on this skill?
    pub fn random_roll_matches(&self, skill: &str, first: i64, second: i64) -> bool {
        let Some(t) = self.skill(skill).map(|s| &s["random_table"]) else {
            return false;
        };
        let range = t["first_d6"].as_str().unwrap_or("");
        let in_first = match range.split_once('-') {
            Some((a, b)) => {
                a.parse::<i64>().is_ok_and(|a| first >= a)
                    && b.parse::<i64>().is_ok_and(|b| first <= b)
            }
            None => range.parse::<i64>().is_ok_and(|a| a == first),
        };
        in_first && t["second_d6"].as_i64() == Some(second)
    }

    /// The skill of `category` a random-skill roll of (`first`, `second`) gives.
    pub fn random_skill(&self, category: &str, first: i64, second: i64) -> Option<String> {
        self.doc("skills.json")["skills"]
            .as_array()?
            .iter()
            .filter(|s| s["category"] == category)
            .find(|s| {
                s["id"]
                    .as_str()
                    .is_some_and(|id| self.random_roll_matches(id, first, second))
            })
            .and_then(|s| s["id"].as_str().map(str::to_owned))
    }

    /// Whether a positional has `category` as a primary skill category.
    pub fn is_primary(&self, roster: &str, positional: &str, category: &str) -> bool {
        self.positional(roster, positional)
            .and_then(|p| p["primary"].as_array())
            .is_some_and(|a| a.iter().any(|c| c == category))
    }

    // ---- draft, staff, fans --------------------------------------------------------------

    pub fn draft_budget(&self) -> (Money, Value) {
        let b = Money::gp(int(self.league().pointer("/draft/budget")).unwrap_or(1_000_000));
        (
            b,
            rule_ref("league.json", "draft/budget", Some(json!(1_000_000))),
        )
    }

    pub fn max_players(&self) -> i64 {
        int(self.league().pointer("/draft/max_players")).unwrap_or(16)
    }

    pub fn min_players(&self) -> i64 {
        int(self.league().pointer("/draft/min_players")).unwrap_or(11)
    }

    pub fn reroll_max(&self) -> i64 {
        int(self.league().pointer("/draft/rerolls/max")).unwrap_or(8)
    }

    pub fn reroll_multiplier(&self) -> (i64, Value) {
        let m = int(self
            .league()
            .pointer("/draft/rerolls/mid_league_cost_multiplier"))
        .unwrap_or(2);
        (
            m,
            rule_ref(
                "league.json",
                "draft/rerolls/mid_league_cost_multiplier",
                Some(json!(2)),
            ),
        )
    }

    pub fn staff_ids(&self) -> Vec<String> {
        self.league()
            .pointer("/draft/sideline_staff")
            .and_then(Value::as_object)
            .map(|m| m.keys().cloned().collect())
            .unwrap_or_default()
    }

    pub fn staff(&self, id: &str) -> Option<&Value> {
        self.league()
            .pointer(&format!("/draft/sideline_staff/{id}"))
    }

    pub fn staff_cost(&self, id: &str) -> Option<(Money, Value)> {
        let c = Money::gp(int(self.staff(id)?.get("cost"))?);
        Some((
            c,
            rule_ref(
                "league.json",
                &format!("draft/sideline_staff/{id}/cost"),
                None,
            ),
        ))
    }

    pub fn fans(&self) -> &Value {
        self.league()
            .pointer("/draft/dedicated_fans")
            .unwrap_or(&Value::Null)
    }

    pub fn fan_cost(&self) -> (Money, Value) {
        let c = Money::gp(int(self.fans().get("cost_per_point")).unwrap_or(5000));
        (
            c,
            rule_ref(
                "league.json",
                "draft/dedicated_fans/cost_per_point",
                Some(json!(5000)),
            ),
        )
    }

    /// The share of the price refunded when selling in a team phase, in percent, and its rule
    /// reference. The preset keys the policy by `drafting`/`ready`; a league without the rule
    /// for the phase cannot sell rather than guess a refund.
    pub fn refund_percent(&self, phase: TeamPhase) -> Result<(i64, Value)> {
        let key = match phase {
            TeamPhase::Draft => "drafting",
            TeamPhase::Ready | TeamPhase::Postgame => "ready",
        };
        let path = format!("draft/sell_refund_percent/{key}");
        let p = int(self.league().pointer(&format!("/{path}"))).ok_or_else(|| {
            crate::Error::Invalid(format!(
                "the league's rules give no refund for selling in the {phase} phase \
                 (league.json#{path})"
            ))
        })?;
        Ok((p, rule_ref("league.json", &path, None)))
    }

    // ---- advancement ---------------------------------------------------------------------

    /// SPP cost of advancement number `n` of a kind. Beyond the table, the last row applies.
    pub fn advancement_cost(&self, n: i64, kind: &str) -> Option<(Spp, Value)> {
        let rows = self.league()["advancement_spp_cost"].as_array()?;
        let idx = rows
            .iter()
            .position(|r| r["advancement_number"].as_i64() == Some(n))
            .unwrap_or(rows.len().checked_sub(1)?);
        let c = Spp(int(rows[idx].get(kind))?);
        Some((
            c,
            rule_ref(
                "league.json",
                &format!(
                    "advancement_spp_cost/{}/{kind}",
                    rows[idx]["advancement_number"]
                ),
                None,
            ),
        ))
    }

    pub fn max_advancements(&self) -> i64 {
        self.league()["advancement_spp_cost"]
            .as_array()
            .map(|a| a.len() as i64)
            .unwrap_or(6)
    }

    pub fn value_increase(&self, key: &str) -> Money {
        Money::gp(int(self.league().pointer(&format!("/value_increase/{key}"))).unwrap_or(0))
    }

    /// The characteristics a D8 roll allows.
    pub fn characteristic_options(&self, roll: i64) -> Vec<String> {
        self.league()
            .pointer("/characteristic_improvement/table")
            .and_then(Value::as_array)
            .and_then(|t| {
                t.iter().find(|r| {
                    let lo = r["roll"][0].as_i64().unwrap_or(0);
                    let hi = r["roll"][1].as_i64().unwrap_or(lo);
                    roll >= lo && roll <= hi
                })
            })
            .and_then(|r| r["options"].as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|s| s.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn max_improvements_per_stat(&self) -> i64 {
        int(self
            .league()
            .pointer("/characteristic_caps/max_improvements_per_characteristic"))
        .unwrap_or(2)
    }

    /// (best, worst) display values of a characteristic.
    pub fn stat_limits(&self, stat: &str) -> (i64, i64) {
        let l = self
            .league()
            .pointer(&format!("/characteristic_caps/limits/{stat}"))
            .unwrap_or(&Value::Null);
        (
            int(l.get("maximum")).unwrap_or(99),
            int(l.get("minimum")).unwrap_or(-99),
        )
    }

    /// Lower display values are better for target-number stats (AG, PA).
    pub fn lower_is_better(&self, stat: &str) -> bool {
        let (best, worst) = self.stat_limits(stat);
        best < worst
    }

    // ---- team value ----------------------------------------------------------------------

    pub fn rerolls_at_base_for_tv(&self) -> bool {
        self.league()
            .pointer("/draft/rerolls/mid_league_counts_at_base_value_for_tv")
            .and_then(Value::as_bool)
            .unwrap_or(true)
    }

    // ---- injuries ------------------------------------------------------------------------

    fn table_row(table: &Value, roll: i64) -> Option<&Value> {
        table["table"].as_array()?.iter().find(|r| {
            let lo = r["roll"][0].as_i64().unwrap_or(0);
            let hi = r["roll"][1].as_i64().unwrap_or(lo);
            roll >= lo && roll <= hi
        })
    }

    pub fn casualty(&self, roll: i64) -> Option<&Value> {
        Self::table_row(&self.doc("injuries.json")["casualty_table"], roll)
    }

    pub fn lasting(&self, roll: i64) -> Option<&Value> {
        Self::table_row(&self.doc("injuries.json")["lasting_injury_table"], roll)
    }

    /// An injury element by id: a casualty result or a lasting injury.
    pub fn injury(&self, id: &str) -> Option<Value> {
        let inj = self.doc("injuries.json");
        if let Some(l) = inj["lasting_injury_table"]["table"]
            .as_array()
            .and_then(|a| a.iter().find(|r| r["id"] == id))
        {
            let lasting = inj["casualty_table"]["table"]
                .as_array()
                .and_then(|a| a.iter().find(|r| r["result"] == "lasting_injury"));
            let miss = lasting
                .map(|r| r["effects"]["miss_next_game"].as_bool().unwrap_or(true))
                .unwrap_or(true);
            return Some(json!({
                "injury": id,
                "name": l["name"],
                "result": "lasting_injury",
                "stat": l["characteristic"],
                "change": l["change"],
                "miss_next_game": miss,
                "niggling": false,
                "dead": false,
            }));
        }
        let c = inj["casualty_table"]["table"]
            .as_array()?
            .iter()
            .find(|r| r["result"] == id && id != "lasting_injury")?;
        let e = &c["effects"];
        Some(json!({
            "injury": id,
            "name": c["name"],
            "result": id,
            "miss_next_game": e["miss_next_game"].as_bool().unwrap_or(false),
            "niggling": e["niggling_injury"].as_bool().unwrap_or(false),
            "dead": e["dead"].as_bool().unwrap_or(false),
        }))
    }

    /// An injury element by id, as [`Self::injury`] gives it, but with every value the
    /// injury tables supply as a rule reference: what a stored change records.
    pub fn injury_expr(&self, id: &str) -> Option<Value> {
        use crate::event::expr::rule;
        self.injury(id)?;
        let inj = self.doc("injuries.json");
        let is_lasting = inj["lasting_injury_table"]["table"]
            .as_array()
            .is_some_and(|a| a.iter().any(|r| r["id"] == id));
        Some(if is_lasting {
            let row = format!("injuries.json#lasting_injury_table/table/{id}");
            json!({
                "injury": id,
                "name": rule(&format!("{row}/name"), None),
                "result": "lasting_injury",
                "stat": rule(&format!("{row}/characteristic"), Some(Value::Null)),
                "change": rule(&format!("{row}/change"), Some(Value::Null)),
                "miss_next_game": rule(
                    "injuries.json#casualty_table/table/lasting_injury/effects/miss_next_game",
                    Some(json!(true)),
                ),
                "niggling": false,
                "dead": false,
            })
        } else {
            let row = format!("injuries.json#casualty_table/table/{id}");
            json!({
                "injury": id,
                "name": rule(&format!("{row}/name"), None),
                "result": id,
                "miss_next_game": rule(&format!("{row}/effects/miss_next_game"), Some(json!(false))),
                "niggling": rule(&format!("{row}/effects/niggling_injury"), Some(json!(false))),
                "dead": rule(&format!("{row}/effects/dead"), Some(json!(false))),
            })
        })
    }

    pub fn injury_ids(&self) -> Vec<String> {
        let inj = self.doc("injuries.json");
        let mut out: Vec<String> = inj["casualty_table"]["table"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|r| r["result"].as_str())
                    .filter(|r| *r != "lasting_injury")
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        out.extend(
            inj["lasting_injury_table"]["table"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|r| r["id"].as_str().map(str::to_owned))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default(),
        );
        out
    }
}

/// Refuses an unknown id with the list of valid ones.
pub fn unknown(what: &str, id: &str, valid: &[String]) -> Error {
    Error::NotFound(format!(
        "{what} '{id}' (expected one of: {})",
        valid.join(", ")
    ))
}
