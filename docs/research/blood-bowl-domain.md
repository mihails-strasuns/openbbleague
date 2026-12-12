# Blood Bowl league management — domain research

Snapshot taken 2026-12-11, before any specs were written. Numbers come from fan rules mirrors and
reviews, not from the official rulebook. **Check every figure against the book before it goes into
a spec.**

## Editions

| Name | Year | Notes |
|---|---|---|
| BB2020 ("Second Edition"/Season 1) | 2020 | The first edition with today's league structure: SPP spending, CTV and petty cash |
| Second Season | 2023 | A revision of BB2020: changed rosters, tiers and skills |
| Third Season ("BB2025") | Nov 2025 | Rewrote the rules text. Adds Secure the Ball, removes deflections, adds the Devious skill category. Position limits match the team box. Random primary is now "roll twice, pick one". Random secondary is gone. Secondary and characteristic advances cost fewer SPP. Adds the **Brawlin' Brutes** team rule (CAS = 3 SPP, TD = 2 SPP; Black Orc, Dwarf, Khorne, Nurgle, Ogre, Orc). Adds Tomb Kings and Bretonnians |

Takeaway: the rules change roughly every 2–3 years, and every change touches league bookkeeping:
SPP values, advancement costs, roster caps and team rules. **Treat the ruleset as versioned data,
not code.**

## Core entities (from the League Play chapter)

- **League → Season → Division → Fixture/Round → Match.** A division has at least 4 teams and plays a
  round robin. Playoffs take 4, 8 or 16 teams in a knockout. Prizes are 100k/60k/30k, plus the
  trophy, which gives a free re-roll.
- **Team:** roster (race), treasury, dedicated fans (1–7, start 1, can buy up to 3 at draft for 5k
  each), team re-rolls (price set by the roster, max 8, double cost after the draft but valued at
  base price), sideline staff (assistant coaches and cheerleaders at 10k each, max 6 each; apothecary
  at 50k, max 1, only if the roster allows it).
- **Player:** positional, hiring fee, SPP (earned/spent), advancements (ordered, each with a type and
  a value increase), stat changes (each stat max +2, capped at its maximum), lasting injuries (stat
  reductions, niggling), Miss Next Game, temporarily retired, dead. Journeymen can be hired
  permanently after a game. A hired journeyman loses Loner and keeps their SPP.
- **Values:** TV = Σ player CV + staff + re-rolls. Excludes the treasury and dedicated fans. CTV = TV
  minus players missing the next game and temporarily retired players. Player CV = hiring fee + Σ
  value increases.

## Match lifecycle (where most of the business logic lives)

**Pre-game:** compare CTV. The higher-CTV side may spend from its treasury. The lower side gets
petty cash = the CTV gap + the other side's treasury spend, and may add up to 50k of its own.
Unspent petty cash is lost. Inducements come from a catalogue with per-game limits and some
roster-gated prices: prayers, bribes, wizard, wandering apothecaries, mercenaries, up to 2 star
players, and so on. Fill in journeymen to reach 11.

**Post-game, in a fixed order:**
1. Result and winnings. Winnings = (combined fan factor ÷ 2 + own TDs + 1 if the team did not stall)
   × 10k.
2. Dedicated fans. A win raises them by one on D6 ≥ DF; a loss lowers them by one on D6 < DF.
3. Advancement. SPP: completion 1, safe landing after a throw 1, superb throw 1, interception 2,
   block CAS 2, TD 3, MVP 4. Brutes swap the TD and CAS values. Star players earn no SPP.
4. Hire, fire and retire. Remove the dead, hire, fire (keeping at least 11 eligible), change staff,
   decide on journeymen.
5. Expensive mistakes. Only applies with a treasury of at least 100k. Roll on a D6 table banded by
   treasury size.
6. Recompute TV and CTV.

**Advancement cost table (SPP)** from the BB2025 mirror. Random primary / chosen primary / chosen
secondary / characteristic:
3/6/10/14 → 4/8/12/16 → 6/12/16/20 → 8/16/20/24 → 10/20/24/28 → 15/30/34/38.
Value increases: primary +20k, secondary +40k, elite skills +10k more, AV +10k, MA/PA +20k, AG +30k,
ST +60k. A characteristic advance rolls D8 and the table limits which stats are allowed.

**League points (default):** W3/D1/L0. There are optional +1 bonuses for scoring 3+ TDs, conceding
0 TDs, or causing 3+ CAS. The commissioner chooses the tiebreaker order (TD diff, TDs, CAS).

**Redraft between seasons:** roll off niggling injuries, hatred and retirement stat drops (4+ each).
Budget = 1M + leftover treasury + 20k per fixture played + 20k per win + 10k per draw, with a
recommended cap of 1.3M. Rehiring a player costs CV + 20k per previous season. The team keeps its
SPP and injuries.

## Existing tools

| Tool | Model | Notes |
|---|---|---|
| **TourPlay** | Paid SaaS, priced by league size | The de-facto standard. Handles scheduling, live-match logging (auto-dice or manual), automated post-game, redraft flow and challenge friendlies. Pain points reported: irreversible actions (firing has no undo), easy to forget logging an injury, redraft edge cases need admin intervention, the commissioner rolls injury recoveries by hand, and some leagues say it is "easiest to teach in person". The site is a JS app, so its public docs are thin |
| **OBBLM / NAFLM** | Free and open source (PHP), NAF-hosted | Supports BB2020 rosters since the end of 2022. Old-school UI. Useful as a data-model reference: [obblm/core](https://github.com/obblm/core), [TheNAF/naflm](https://github.com/TheNAF/naflm) |
| Google Sheets templates | Free | Manual. The maintainers lag behind new editions |
| BB3 (Cyanide) league tools | Video game | Only for the digital game. Not relevant except as UX inspiration |
| NAF tournament software | Tournaments only | Swiss pairing. Resurrection format; no persistent progression |

## Design implications

1. **Ruleset-as-data.** Version rosters, skills, SPP tables, inducements and team special rules
   per edition. A league pins one ruleset version. House rules are overlays on top of it.
2. **Event-sourced ledger.** Team state is a fold over events (drafted, match result, SPP awarded,
   advancement taken, injury, hire, fire, redraft). This fixes TourPlay's "no undo" problem for
   free, gives an audit trail for disputes, and lets you replay a season after a rules correction.
3. **Dice are inputs, not side effects.** Every random step (fan roll, D8 characteristic, skill
   rolls, expensive mistakes, MVP, niggling recovery) takes the rolled value as an argument, with an
   optional RNG to supply it. This keeps everything deterministic and testable by agents.
4. **Match report ≠ live play.** A minimal match record (score, SPP events, casualties, MVP,
   inducements) covers leagues that play on a table and enter results afterwards. Logging moves
   live is a separate feature that may never be needed.
5. **Workflow states with two-party confirmation.** Results submitted by one coach, confirmed by the
   other, and overridable by the commissioner. This is a UI concern for later, but the model needs
   a slot for it.
6. **IP.** Rules text, skill descriptions, star player names and so on are Games Workshop IP.
   TourPlay and OBBLM ship them anyway. For a private tool, keep ruleset data in a separate data
   directory, not code, and store names, numbers and references, not descriptive text.

## Sources

- https://nufflezone.com/en/blood-bowl-news-en/tokens-skills-and-rosters-whats-actually-changing-in-the-new-blood-bowl-season/
- https://www.tabletopbattles.com/blood-bowl-season-3-core-rules-changes
- https://www.newrecruit.eu/wiki/bloodbowl-third-season/blood-bowl-3rd-season/blood-bowl/0d8a-9c12-8664-38e8/brawlin'-brutes
- https://lyracian.blogspot.com/2022/03/tourplay-redrafting-guide.html
- https://sites.google.com/view/bombbl/tourplay-help
- https://thenaf.net/leagues/2020-league-trackers
