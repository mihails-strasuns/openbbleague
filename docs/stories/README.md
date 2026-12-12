# User stories

A user story describes, in free form, a prolonged experience the system must be able to carry
someone through: a commissioner running a whole season, a coach's team from draft to retirement,
a league surviving a mid-season errata. Requirements pin down single scenarios; a story checks
that they add up to something a person can actually live through, across components.

## Format

One story per file, named for it in kebab case (`first-season.md`):

```
# Title

Status: draft | active | template

Free-form prose: who, what they want, what they do over time, and what they must be able to
rely on along the way.
```

- **draft:** still being written. Reported, never fails the gate.
- **active:** the system must fulfil it. A broken one fails the gate.
- **template:** an example of the format. Skipped.

## Checking

`scripts/verify-requirements.py` reports every story:

- Tests named `story_<file_stem>_*` (dashes become underscores, e.g. `story_first_season_*`)
  exercise the story. A failing one fails the story.
- With `--agent`, an agent reads the story, the [goals](../goals.md) and the code, and judges
  whether the system can carry it from start to end. The report labels that verdict as
  judgment.
- Without `--agent` and without a failing test, a story is unverified: tests alone check pieces
  of it, not the whole experience.
