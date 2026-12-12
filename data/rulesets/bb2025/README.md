# Blood Bowl 2025 (Third Season) ruleset data

Structured data compiled on **2026-12-11**.
It holds names, numbers and references only. No rulebook prose is stored (bbgit goal G6).
Every file has a header with `ruleset` and `scraped` (the date the data was compiled). Ids are stable snake_case.
JSON is pretty-printed with a 2-space indent.

## Files

| File | Contents |
|---|---|
| `ruleset.json` | Manifest: the two derivable versions (`bb2025_base`, `bb2025_e1_2026_12_09`) and the data file list. |
| `teams.json` | `leagues`, team `special_rules`, `favoured_of_choices`, and 31 `teams` with 165 positionals. |
| `skills.json` | 110 skills and traits: category, active/passive, mandatory (`*`), elite, parameter kind, skill-table position, `requires_any_of`, `incompatible_with`. |
| `star_players.json` | 64 star players: cost, mega-star flag, one or more profiles (pairs), special rule name, `plays_for`. |
| `inducements.json` | 18 inducements (max, cost, conditional max and cost, eligibility, named options) and the Prayers to Nuffle D16 names. |
| `league.json` | Draft limits, TV/CTV rules, SPP awards and overrides, advancement SPP costs, value increases, D8 characteristic table, caps, winnings, dedicated fans, expensive mistakes, journeymen, petty cash, conceding, league points, prizes, re-draft. |
| `injuries.json` | Injury, stunty injury, casualty (D16) and lasting injury (D6) tables as codes and effects. |
| `matched_play.json` | Skill points and limits by tier, and the mega-star list. |
| `errata.json` | The official errata releases (`documents`, each with publisher, date and announcement URL), an index of every entry and a flat list of every structured change. |

### Key conventions

- **Characteristics.** `ma` and `st` are plain integers. `ag`, `pa` and `av` hold the target number N of "N+". `pa: null` means the site shows "-" (no PA).
- **Skill references.** `{"skill": "<skill id>", "param": "4+" | "Troll" | null}`. `param` fills the X of a parameterised skill (Loner (X+), Hatred (X), Animosity (X), Bloodlust (X+)).
- **Positional ids** are unique within a team only. To refer to one globally, use `team_id` + positional `id`. Skill categories are written as full ids (`agility`, `general`...), not letters.
- **Leagues.** `league_choice: "one_of"` means the coach picks exactly one league at draft time. On `favoured_of`, `choice` lists the gods allowed. `choice_is_any` marks "Favoured of..." (any god). `requires_league` (Norse) means the rule applies only when that league is chosen.
- **Roster constraints.** For example `{"type": "max_combined", "positionals": [...], "max": 1}` comes from the site footnotes ("may have a single Big Guy, chosen from...").
- **Stars.** `plays_for` entries are `{"league": id}`, `{"special_rule": "favoured_of", "choice": god}` or `{"any_team": true, "except_teams"/"except_leagues": [...]}`. A star is eligible if any entry matches. `hired_as_group` marks pairs that are hired together.
- **Inducements.** `cost_variants` and `max_variants` carry a `condition` (`special_rule` or `team`). Costs are in gold pieces. `price_varies: true` means the cost lives in `options` (named referee, coaching staff or wizard), or in the mercenary and star player rules.
- **Site-derived lists.** `site_star_player_list`, `site_inducement_list` (on teams), `site_accepts_teams` (on stars) and `site_member_teams` (on leagues and rules) are the site's own convenience lists, kept for cross-checking only. They are not authoritative (see gaps).

## Schema

Every file has a JSON Schema (draft 2020-12) in [`../schema/`](../schema/), named after it:
`teams.json` → `teams.schema.json`, and so on. The schemas describe the format, not bb2025's values,
so other editions validate against the same files. Shared pieces live in `common.schema.json`: ids,
money, dice, the characteristic block, skill references, the errata step and the correction step.

- Records are closed (`additionalProperties` / `unevaluatedProperties: false`), so a misspelled or
  unexpected field fails validation.
- Enums are kept to closed sets: errata ops, skill categories, characteristic names and activation.
- `null` is allowed only where it means something (e.g. `tier`, `pa`, a `price_varies` cost).
- `errata` and `corrections` arrays are optional on every record.

The schemas check structure only. Cross-references (does a skill id exist?) are checked by the
scraper's validation, described under Method.

## Errata scheme

The errata here come from one official release, Games Workshop's **Blood Bowl December Update**
(FAQ and errata), announced on 2026-12-09.

**Naming.** An errata release is named `<ruleset>_e<sequence>_<YYYY>_<MM>_<DD>`: the ruleset, the
release's place among the ruleset's errata (from 1, in `documents` order) and its publication
date. The December Update is `bb2025_e1_2026_12_09`. A ruleset version is named after the last
release it applies (`bb2025_e1_2026_12_09` is `bb2025` with that release), or `<ruleset>_base`
before any. The schemas and the importer refuse any other name. `errata.json` → `documents` names it with its
publisher, publication date, announcement URL and download page; every errata release added later
must carry the same, so each change can be traced to an official announcement.

The compiled source marks the errata inline:

- `<del>…</del>` marks the struck-out (pre-errata) text.
- `<span style="color: darkmagenta">…</span>` marks new text. It appears either as a replacement right after a `<del>`, or on its own as a pure addition (for example a skill added to a positional).

No `<s>`, `<strike>` or CSS line-through is used. The scraper renders every page twice: "pre" drops the magenta spans and keeps `<del>`, "post" drops `<del>` and keeps the magenta. It parses both renderings and diffs them.

**Every field holds the post-errata value.** An object that changed carries an `errata` array. Each change is one of:

```json
{"op": "set",    "field": "cost", "previous": 95000, "current": 100000, "source": "bb2025_e1_2026_12_09", "ref": "Page 162 - Bretonnian Teams - Grail Knight"}
{"op": "set",    "field": "skills", "key": {"skill": "loner"}, "attr": "param", "previous": "4+", "current": "3+", ...}
{"op": "add",    "field": "skills", "value": {"skill": "hit_and_run", "param": null}, ...}
{"op": "remove", "field": "secondary", "value": "mutation", ...}
```

`remove_entry` and `add_entry` (with no field) are reserved for a whole object that errata removed or added. The current site has none.

To build **pre-errata** data, apply each object's `errata` in reverse order: `set` puts back `previous`, `add` removes `value`, and `remove` appends `value` again (list order carries no meaning). The scraper does this round-trip for every positional and checks that it matches the parsed pre-errata page.
The **post-errata** data is the files as they are. `source` points to `errata.json` → `documents[].id` (`bb2025_e1_2026_12_09`), and `ref` is the exact heading of the errata entry.

`errata.json` → `entries` lists every entry of the release, with these `kind` values:

- `data`: changes structured values, which are listed in `changes` with their location.
- `rules_text`: changes prose only (dice modifiers, turnover, fumbled pass, traits paragraph, Ball & Chain, Steady Footing, Team Captain). Only the affected ids are kept. Skills and special rules whose text changed have `rules_text_errata: true`.
- `data+rules_text`: Bullseye and Strong Arm. The prose changed, and so did their prerequisite (`requires_any_of` gained `kick_team_mate`).

There are 19 structured changes in all. The Prayers to Nuffle cost change (10,000 → 25,000) is also repeated on each team's `site_inducement_list`.

## Method

- 117 pages were fetched with curl at 1 request per second: the index plus every nav page (core rules, 31 teams, 64 stars, Spike! Journal issues). The pages were parsed with Python's stdlib `html.parser`.
- Tables are parsed from HTML. Values that only appear in prose (budgets, limits, SPP awards, formula constants) are written as constants in the scraper. Each one is asserted against a literal phrase in the scraped page (138 checks), so a re-scrape fails if the site's wording changes.
- Validation checks that every file parses and that every cross-reference resolves: skills, leagues, special rules, positionals in constraints, stars, inducements and prayers. It also cross-checks team tiers against the FAQ tier table and mega-stars against the FAQ list. Star eligibility derived from `plays_for` matches every star page's "accept to play for" list.

## Local corrections

The scraped values are fixed by hand in a few places where the site is wrong. Each fixed object carries a `corrections` array whose steps have the same shape as errata steps (`op`, `field`, plus `key`/`attr`/`previous`/`current` for `set` or `value` for `add`/`remove`), with a `reason` instead of `source`/`ref`. `previous` holds the site's value. Corrections are part of the data itself; they are not errata, so they do not change the pre/post-errata scheme. **A re-scrape overwrites them, so re-apply them afterwards.**

| Object | Correction |
|---|---|
| `ooligan` (teams.json) | Dirty Player param `+1` → `null` (the site uses the legacy BB2020 notation) |
| `the_black_gobbo` profile (star_players.json) | + Stunty (missing on the site) |

Checked and left as is: Swiftvine Glimmershard's keyword is "Spite", which matches the rulebook spelling.

## Known gaps and ambiguities

- **Night Goblin tier is `null`.** The team page shows no tier, and the team is missing from the FAQ "Team Tiers - May 2026" table.
- **Lizardmen staff.** The team page lists only Re-roll and Apothecary. Cheerleaders and assistant coaches are general rules (`league.json` → `draft.sideline_staff`), so this is treated as a site omission.
- **Team-page star lists are incomplete** for chaos_chosen, chaos_dwarf, chaos_renegades, gnome, goblin, halfling, norse, ogre and wood_elf. Use `plays_for` instead.
- **Team-page inducement lists disagree with the core inducement rules:**
  - Wandering Apothecary is listed for teams that cannot hire an Apothecary (nurgle, undead teams).
  - Plague Doctor is listed for bretonnian and gnome.
  - Riotous Rookies is listed for old_world_alliance, at 100K.
  - Infamous Coaching Staff is missing for bretonnian, gnome, necromantic_horror and tomb_kings.
  - Mortuary Assistant is missing for shambling_undead.

  The eligibility in `inducements.json` follows the core rules.
- **Halfling Master Chef discount.** It is keyed to `team: halfling`, from the text "Halfling teams". Whether other teams with Halfling players qualify is not stated.
- **Chaos Renegades** lists five separate "Favoured of" rules. These are read as a choice of one. **Chaos Chosen** has "Favoured of..." (any), expanded to the six gods named in the rule text.
- **Lasting injury.** The site prints "-1 MV" for Smashed Knee, which is recorded as `ma`.
- **Ball & Chain errata** (p124) is marked only as added magenta text, with no `<del>`. It is captured as rules-text-only.
- **Winnings** carry no rounding rule (the site's example produces 65,000 from a .5 attendance). `winnings.rounding` is `null`.
- **Deliberately left out:**
  - Weather, kick-off, Frog (Zap!) and other in-game tables.
  - Prayer and inducement effect text.
  - Special rule texts (names only).
  - Spike! Journal content (tournament-specific inducements, prizes and special rules, and the Blood Bowl Sevens variant, which would be its own ruleset).
  - FAQ Q&A, and the Sevens tier list.
