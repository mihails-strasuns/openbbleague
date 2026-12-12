# Requirements

A requirement is a concrete scenario the system must handle: a specific situation, an edge case
or an interaction between goals that a goal does not already say outright. Each has a stable ID,
`COMPONENT-NNN`, numbered within its component. IDs are never reused or renumbered.

## Where a requirement lives

**A test, whenever one can check it deterministically.** The test is the requirement: it is named
`req_<component>_<nnn>_<slug>` (e.g. `req_model_013_mid_season_errata` is MODEL-013), and its
doc comment states the requirement in full, starting with `COMPONENT-NNN:`. A requirement a test checks
is never also written in these files: the duplicate costs context and drifts. Several tests can
share one ID; the statement goes on one of them, and the others say `Also checks COMPONENT-NNN`.

**These files, only for what no test checks yet:**

- **Not built yet:** the feature it needs does not exist, so no test can check it.
- **Judgment:** cannot be checked deterministically. `scripts/verify-requirements.py --agent`
  asks an agent to judge it, and the report labels that verdict as judgment.

When a test is written for an entry here, move the statement into the test's doc comment and
delete the entry. To retire a requirement, delete its test or its entry; git keeps the history,
so there are no status markers. A retired ID is never reused.

Each entry is one bullet, wrapped lines indented by two spaces:

```
- **COMPONENT-NNN**: statement
```

## Components

Requirements are grouped by the component that has to meet them, not by goal: a requirement
usually serves several goals, and a goal spans several components. One file per component, so
only the component being worked on needs loading. A component with nothing left outside tests
has no file; find its requirements with `git grep 'fn req_<component>_'`.

| Component | Scope | File |
|---|---|---|
| MODEL | Data model: rulesets, errata, presets and overlays as data, league configuration, ruleset and preset migrations (merges) | [`model.md`](model.md) |
| EVENT | Event flow: layers, replay and positions, corrections, traces, provenance and signatures, server rolls, matches and the post-game | [`event.md`](event.md) |

A requirement that fits both goes where the change it describes would be made. A new component
(a league UI, a match UI) gets a row here when its first requirement is written, and a file once
it has an entry no test checks.

## Checking

`scripts/verify-requirements.py --out report.md` (also run by `scripts/check.sh`) collects the
requirements from the tests and from these files, runs every `req_*` test and reports each
requirement as holds, fails or unverified. It fails the gate on a failing test, on a
test-borne requirement without its statement, and on a requirement written here that a test
already checks. `--strict` also fails on unverified ones. It checks [user stories](../stories)
in the same run.
