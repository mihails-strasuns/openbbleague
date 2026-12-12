# openbbleague

An open league manager for private Blood Bowl leagues. Today the repository holds one component,
**bbgit**: the proof of concept of the event and object model (`crates/bbgit-core`) and a thin
CLI over it (`crates/bbgit-cli`). Web UIs come later and will build on `bbgit-core`.

## Layout

- `crates/` holds the Rust crates of one Cargo workspace: `bbgit-core` (library: SQLite schema
  and migrations, rulesets, presets, users, leagues, teams, events, matches, merges) and
  `bbgit-cli` (the `bbgit` binary; usage in `crates/bbgit-cli/README.md`).
- `data/rulesets/` holds the ruleset JSON, with JSON Schemas under `data/rulesets/schema/`.
- `docs/` holds the project-wide docs, for every component; `docs/README.md` explains the
  layers. `docs/goals.md` is loaded below. `docs/stories/` holds user stories,
  `docs/requirements/` the requirements no test carries yet, one file per component, and
  `docs/research/` domain notes (start with `docs/research/blood-bowl-domain.md`).
- `scripts/check.sh` runs fmt, clippy, tests and the requirement report. Run it before landing.
- `.github/workflows/ci.yml` runs fmt, clippy and the tests on every push and pull request. The
  requirement report is not run in CI (no agent there); run it locally before landing.

## Technical decisions

- **Rust, stable toolchain, edition 2024.** `unsafe` is forbidden workspace-wide.
- **Schema changes are forward-only migrations** in `crates/bbgit-core/src/db/`, tracked with
  `PRAGMA user_version`. Never edit a shipped migration; add a new one.
- **Storage is SQLite.** Complex queries are expected.
- **Rulesets are authored as JSON** under `data/rulesets/` and imported into SQLite from there.
  They hold names, numbers and references only, never rulebook prose.
- **The CLI is a thin UI layer.** Every domain decision lives in `bbgit-core`: permissions,
  defaults (who acts, which ruleset is in scope, a coach's own team), lookups such as `last`,
  log filtering and trace reasons, corrections, multi-step drafts and integrity checks. The CLI
  only parses arguments, calls the library and formats what it returns, so another UI built on
  `bbgit-core` behaves the same. A new CLI feature that needs logic adds a library function
  first.
- **Tests come in three layers.** Pure algorithms (parsers, expressions, id and dice handling)
  have inline `#[cfg(test)]` unit tests in their module. Spec scenarios (sequences of actions and
  what they leave behind) are integration tests in `crates/bbgit-core/tests/`, one file per topic,
  through the public API only, mostly via `common::world::World`. `crates/bbgit-cli/tests/` only
  smoke-tests the CLI: argument parsing, output formatting and exit codes.
- **Meaningful values are typed.** Ids, handles, versions, money and SPP are newtypes, and
  statuses, phases, owners, verbs and event kinds are enums (`crates/bbgit-core/src/types.rs`).
  Their JSON stays as it was, so stored events and their hashes are unchanged. Text a user types
  stays `&str` until the library resolves it.

## Goals

Binding for every change; read its opening rules, above all: a goal changes only with the user's
explicit approval.

@docs/goals.md

## Requirements and user stories

Rules in full: `docs/requirements/README.md` and `docs/stories/README.md`. In short:

- **A requirement a test can check deterministically lives only in that test**, named
  `req_<component>_<nnn>_<slug>` with a doc comment that states it, starting `COMPONENT-NNN:`.
  Never write it in `docs/requirements/` as well. Those files hold only requirements whose
  feature is not built yet and ones that need judgment; when a test is written for one, move its
  statement into the test and delete the entry. IDs are stable and never reused.
- Requirements are grouped by component (`MODEL` data model, `EVENT` event flow; UIs get their
  own when built), not by goal. Load only the requirement file of the component you are working
  on, and find its test-borne requirements with `git grep 'fn req_<component>_'`.
- A user story (`docs/stories/*.md`) is free-form: a prolonged experience the system must carry
  a person through. Tests named `story_<stem>_*` exercise it.
- `scripts/verify-requirements.py` (run by `scripts/check.sh`) checks both and fails on a
  failing test, a test-borne requirement without its statement, or a requirement written in the
  docs that a test already checks. `--agent` asks `claude -p` to judge untested requirements and
  user stories; those verdicts are labelled as judgment. Run it before landing.

## Plans

A plan exists only while its branch is worked on: write it on the feature branch, and remove it
before the branch merges. Move whatever it settled that is still worth knowing into the goals (with
approval), a requirement, a test, a code comment or the commit message. The default branch never
holds plans.

## Workflow

Work on one feature at a time: settle its requirements, then plan it on its branch, then build it
with tests, then remove the plan and land it.
