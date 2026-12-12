# Goals

The project's broad functional goals, across every component. They are loaded into every agent
session through `CLAUDE.md`.

- **Check every design decision against all of them**, however small the change.
- **Goals change only with the user's explicit approval.** When an instruction, a design or the
  implementation conflicts with a goal, stop and put the conflict to the user: name the goal,
  the conflict and the options. Never edit a goal, reinterpret it or work around it without
  that approval, and never treat approval of a feature as approval of a goal change it implies.
- The goals predate the project vision, which is still to be written. When it lands, it may
  revise them, through the same approval.

## G1. Versioned rulesets, several at once

- The baseline ruleset is Blood Bowl 2025 (Third Season).
- A ruleset version is immutable once published. An errata, FAQ or new season is a new version;
  it never edits an existing one.
- Several ruleset versions can be live at the same time. For example, an errata may land in the
  middle of a season while finished matches stay on the old version.
- Every roster state, match and state change names the ruleset version it was evaluated under.
- Moving a league to another ruleset version is the commissioner's decision, recorded as an event.
  It is never implied by a newer version existing. Migrating an existing league is a **merge**:
  one new layer that switches the versions in force and records, as explicit changes, how the
  league's values change with them. History is never rewritten, so every view before the merge
  keeps the values it was evaluated with (G3). The commissioner picks one of two modes:
  - **Retro-active:** the league's values become what its whole history gives under the new
    rules. The merge replays the history under the new versions and records the difference
    from the current state (a Deathroller bought at 170k now costing 120k returns 50k to the
    treasury, and its CV is 120k).
  - **Forward-only:** existing values stay as they are and the new rules apply from the merge
    on. The merge records, on each existing player and team, the old rule values its valuation
    needs, so its CV, characteristics, skills and TV do not move; anything bought later is
    priced by the new rules.
- A commissioner can keep an original value, such as a player's price at hire, with an overlay
  applied with the migration.
- A normal action records **references** to the rule values it uses (a positional's hiring fee,
  an advancement's SPP cost, an injury's effect), never the values themselves. They are looked
  up in the rules in force at the action's position, so history keeps the values it was
  evaluated with, and the same facts can be evaluated under other rules. That is what the
  retro-active merge's replay and a later rebase-like copy of a team into a new league (out of scope
  for now) need. Commissioner overrides and what people enter (names, numbers, dice) stay
  literal.

## G2. Layered rosters

- A team's state is its initial draft plus an ordered stack of layers. Each layer is an atomic set
  of changes tied to one event: a match, a ruleset update, a coach's team management, a
  commissioner's manual update, and so on. The changes inside it are the individual effects: SPP
  earned, a skill bought, an injury rolled, a player hired, gold spent.
- The base and the layers are append-only. Fixing a mistake means appending a layer that reverts or
  supersedes an earlier one, like an overlayfs whiteout. History is never rewritten.
- A played match is a fact and is never changed afterwards. A correction is a new commissioner
  event, recorded when it is made. It takes effect from that point on, never retroactively.
- Every derived value is traceable: asking why a player has some ST, CV or skill list returns the
  exact layers that produced it.

## G3. Point-in-time views

- A match always shows both rosters exactly as they were when it was played: players, skills,
  injuries, TV/CTV, treasury, inducements. The view does not change after the match.
- More generally, team state can be rebuilt at any point in its history, not only at matches.
- Later layers and newer ruleset versions never change how past states look.

## G4. Provenance of every change

- Every change has one clear, verifiable owner: the person who decided it, or the rule and inputs
  that produced it. Which owner kinds exist is left to design. Examples: a coach buying a skill,
  an injury roll fired by a rule with its dice values, a commissioner's price override.
- Commissioner changes to the rules, such as house rules or price tweaks for one league, are
  themselves versioned overlays on top of a base ruleset. They follow G1 and G4 and do not edit
  the base.
- Layers carry lightweight signatures, as a sanity check against accidents rather than a security
  mechanism. Each user gets a key when their account is created, stored on the server, and signs
  the layers they submit. A layer that involves several parties, such as a match result, is
  signed by each of them (both coaches).
- A multi-party layer that is not yet signed by every party is pending. Its values are in place
  but locked: no later layer can change them until every party has signed or the commissioner
  resolves it, so nothing is ever built on an unconfirmed fact. Signing is not a layer of its own:
  a layer is either pending or complete, never in between. If a party explicitly contests it, the
  teams involved can play no further matches until the commissioner resolves it.
- No layer leaves a value undefined. A procedure that needs another party's input before a value
  is settled (a server roll before a coach's choice) records that input first, in a layer that
  changes no value, and settles every affected value in one later layer.
- Dice rolled away from the table (a post-game MVP, dedicated fans or expensive mistakes roll,
  the dice of a random advancement) are rolled by the server, never entered by a party. Each
  such roll is a layer of its own, owned by the rule that calls for it and signed by the server,
  so no one can roll again by resubmitting or rewording their own layer. Dice rolled at the
  table during a match are facts the coaches enter with the result.

## G5. UI-agnostic building blocks

- The data model assumes no particular roster screen, match-entry flow or user workflow.
- State changes go through a small set of general, composable operations. Rule procedures
  (post-game sequence, redraft, inducement purchase) are built from those operations, not separate
  special-purpose mutation paths.
- The library works headless; the CLI is just one client of its public API.

## G6. Rules content as data, separate from code

- Rosters, skills, SPP tables, advancement costs, inducements and team special rules live in
  ruleset data files, not in code.
- Ruleset data holds names, numbers and references only, never rulebook prose; the rules text is
  Games Workshop's IP.

## G7. Per-league configuration

- League setup is configured per league: structure (divisions, rounds, playoffs, open ladders,
  challenges), scoring and tiebreakers, and which ruleset version, league rules preset (G8) and
  overlays apply.
- The model assumes no single league format.

## G8. Reusable league rule presets

- League rules are kept apart from game rules. Game rules are the ruleset: rosters, skills,
  injuries. League rules govern a campaign around them: draft budget, SPP awards and advancement
  costs, value increases, winnings, expensive mistakes, redraft, and scoring.
- League rules come as named, reusable presets, such as the rulebook's standard league rules, a
  group's house rules or a variant tried in an earlier season. Several presets exist side by
  side, and many leagues can share one.
- A league selects its preset when it is created, from the presets made for its ruleset.
- A preset can derive from another preset and holds only what it changes.
- Presets are versioned data like rulesets (G1, G6). A published preset version is immutable.
  A league moves to a newer preset version only by its commissioner's decision, recorded as an
  event.
- Per-league tweaks on top of a preset are commissioner overlays (G4), never edits to the
  shared preset.
