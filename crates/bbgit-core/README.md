# bbgit: the data model

bbgit is the proof of concept for openbbleague's event and object model: how league state is
stored, versioned, traced and signed. Its library, `bbgit-core`, is meant to sit under every
future UI; its CLI, `bbgit`, exists to exercise the model.

## Status

The model covers rulesets and presets (versioned, immutable, mergeable mid-season), leagues and
members, team drafting and management, hash-chained events with point-in-time views and traces,
signatures and pending multi-party events, corrections, matches with the post-game sequence and
server-rolled dice.

The project's [goals](../../docs/goals.md) and [requirements](../../docs/requirements/README.md)
were written for this proof of concept, before the project vision existed. Expect the vision to
revise them. Until then they are the contract the code is tested against.

Deliberately not built yet (each waits on the vision): standings and league structure
(divisions, rounds, playoffs), per-league rule overlays, inducements, journeymen, conceding,
redraft, team transfer between leagues, authentication and hosting.
