//! Typed read views over ruleset documents. They deserialize only what clients need today;
//! everything else stays raw JSON until something needs it.

use std::collections::HashSet;

use serde::Deserialize;
use serde_json::Value;

use super::document;
use crate::{Db, Error, Money, PositionalId, Result, RosterId, SkillId};

/// A skill reference on a positional, e.g. `Loner (4+)`.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct SkillRef {
    pub skill: SkillId,
    pub param: Option<String>,
}

/// A positional on a team roster.
#[derive(Clone, Debug, Deserialize)]
pub struct Positional {
    pub id: PositionalId,
    pub name: String,
    pub qty_min: u32,
    pub qty_max: u32,
    pub cost: Money,
    pub ma: u8,
    pub st: u8,
    pub ag: u8,
    pub pa: Option<u8>,
    pub av: u8,
    #[serde(default)]
    pub keywords: Vec<String>,
    #[serde(default)]
    pub skills: Vec<SkillRef>,
    #[serde(default)]
    pub primary: Vec<String>,
    #[serde(default)]
    pub secondary: Vec<String>,
    #[serde(default)]
    errata: Vec<Value>,
}

impl Positional {
    /// Fields changed by any of the given errata documents.
    pub fn errata_fields(&self, errata_applied: &[String]) -> HashSet<String> {
        self.errata
            .iter()
            .filter(|s| {
                s.get("source")
                    .and_then(Value::as_str)
                    .is_some_and(|src| errata_applied.iter().any(|e| e == src))
            })
            .filter_map(|s| s.get("field").and_then(Value::as_str).map(str::to_owned))
            .collect()
    }
}

impl Positional {
    /// Skills added or re-parameterised by any of the given errata documents.
    pub fn errata_skills(&self, errata_applied: &[String]) -> HashSet<String> {
        self.errata
            .iter()
            .filter(|s| {
                s.get("field").and_then(Value::as_str) == Some("skills")
                    && s.get("source")
                        .and_then(Value::as_str)
                        .is_some_and(|src| errata_applied.iter().any(|e| e == src))
            })
            .filter_map(|s| {
                s.get("value")
                    .or_else(|| s.get("key"))
                    .and_then(|v| v.get("skill"))
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .collect()
    }
}

/// A team roster.
#[derive(Clone, Debug, Deserialize)]
pub struct Team {
    pub id: RosterId,
    pub name: String,
    pub tier: Option<u8>,
    pub reroll_cost: Money,
    pub apothecary_allowed: bool,
    #[serde(default)]
    pub leagues: Vec<String>,
    #[serde(default)]
    pub special_rules: Vec<Value>,
    pub positionals: Vec<Positional>,
}

/// A skill or trait.
#[derive(Clone, Debug, Deserialize)]
pub struct Skill {
    pub id: SkillId,
    pub name: String,
    pub category: String,
    pub kind: String,
    #[serde(default)]
    pub elite: bool,
}

/// A skill category, e.g. `agility` with letter `A`.
#[derive(Clone, Debug, Deserialize)]
pub struct Category {
    pub id: String,
    pub letter: Option<String>,
}

/// Skill categories of a ruleset version, in document order.
pub fn categories(db: &Db, version_id: &str) -> Result<Vec<Category>> {
    let doc = document(db, version_id, "skills.json")?;
    Ok(serde_json::from_value(
        doc.get("categories").cloned().unwrap_or_default(),
    )?)
}

/// All teams of a ruleset version, sorted by name.
pub fn teams(db: &Db, version_id: &str) -> Result<Vec<Team>> {
    let doc = document(db, version_id, "teams.json")?;
    let mut teams: Vec<Team> =
        serde_json::from_value(doc.get("teams").cloned().unwrap_or_default())?;
    teams.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(teams)
}

/// One team by id.
pub fn team(db: &Db, version_id: &str, team_id: &str) -> Result<Team> {
    teams(db, version_id)?
        .into_iter()
        .find(|t| t.id == team_id)
        .ok_or_else(|| {
            Error::NotFound(format!(
                "team '{team_id}' in ruleset version '{version_id}'"
            ))
        })
}

/// All skills of a ruleset version, sorted by category then name.
pub fn skills(db: &Db, version_id: &str) -> Result<Vec<Skill>> {
    let doc = document(db, version_id, "skills.json")?;
    let mut skills: Vec<Skill> =
        serde_json::from_value(doc.get("skills").cloned().unwrap_or_default())?;
    skills.sort_by(|a, b| (&a.category, &a.name).cmp(&(&b.category, &b.name)));
    Ok(skills)
}

/// The skills of a version, only one category's when `category` is given.
pub fn skills_in(db: &Db, version_id: &str, category: Option<&str>) -> Result<Vec<Skill>> {
    Ok(skills(db, version_id)?
        .into_iter()
        .filter(|s| category.is_none_or(|c| c == s.category))
        .collect())
}
