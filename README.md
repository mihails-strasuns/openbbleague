# openbbleague

An open league manager for private Blood Bowl leagues: rosters, matches, post-game sequences,
ruleset errata and league rules, with every change traceable to who or what made it.

**Status: early.** The repository holds one proof-of-concept crate pair, **bbgit**, which settles
the event and object model underneath. Web UIs and hosting come later and will build on it. A
project-wide vision document is being written; it may revise the goals and requirements bbgit
was built against.

## What is here

| Path | What |
|---|---|
| [`crates/bbgit-core`](crates/bbgit-core) | The data model library ([status](crates/bbgit-core/README.md)): SQLite storage, versioned rulesets and presets, leagues, teams, hash-chained events with layered state, signing, matches and the post-game sequence, ruleset merges. |
| [`crates/bbgit-cli`](crates/bbgit-cli) | `bbgit`, a thin CLI over `bbgit-core` for exercising the model. Usage is in its [README](crates/bbgit-cli/README.md). |
| [`data/rulesets`](data/rulesets) | Blood Bowl 2025 ruleset data (names, numbers and references only) with its JSON Schemas. |
| [`docs`](docs) | Goals, requirements, user stories and research. Start at [`docs/README.md`](docs/README.md). |
| [`scripts`](scripts) | `check.sh` (the local gate) and `verify-requirements.py` (the requirement report). |

## Build and check

Needs a stable Rust toolchain (edition 2024) and Python 3 for the requirement report.

```sh
cargo build                 # binary at target/debug/bbgit
cargo test --workspace
scripts/check.sh            # fmt, clippy, tests and the requirement report
```

CI runs formatting, clippy and the tests (including every requirement-tagged test) on every push
and pull request. The requirement report itself is local only: it may ask an agent to judge
untested requirements, and CI has none.

## The data model in one paragraph

Every change to a league is an **event** on a hash-chained log. An event holds **actions**, each
with an **owner** (a coach, the commissioner, or a rule with its dice), and each action holds the
field-level **changes** it makes. Team state at any point is the draft plus the layers up to that
point, so a match always shows both rosters as they were when it was played, and any value can be
traced back to the layers that produced it. Rule values are stored as references into an
immutable ruleset version, so an errata is a new version a commissioner merges in, never an edit
to history. Multi-party events such as a match result are signed by each party and stay pending
and locked until they are. See [`docs/goals.md`](docs/goals.md) for the full set.

## Rules content

Blood Bowl is a trademark of Games Workshop. This project is unofficial and not endorsed by
Games Workshop. The ruleset data holds names, numbers and references only, never rulebook text.

## License

[Apache-2.0](LICENSE).
