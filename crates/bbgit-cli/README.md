# bbgit CLI

`bbgit` is a thin command-line client over `bbgit-core`, openbbleague's data model. It exists to
exercise the model: every rule, permission and default lives in the library, so any other UI
built on it behaves the same. See the [repository README](../../README.md) for the layout and
[`bbgit-core`](../bbgit-core/README.md) for the model's status.

## Build

```sh
cargo build            # binary at target/debug/bbgit
scripts/check.sh       # fmt, clippy, tests, requirement report
```

## Quick start

```sh
export BBGIT_DB=league.db                       # default: ./bbgit.db
bbgit init --admin bob --admin-name Bob      # schema, rulesets from data/rulesets, site admin
bbgit user new alice --name "Alice"                  # accounts belong to the site, not a league
bbgit league new nuffle-cup --commissioner bob --name "Nuffle Cup"
bbgit -L nuffle-cup member add alice coach
bbgit -L nuffle-cup member                       # lists members (same as `member list`)
```

Browsing rulesets:

```sh
bbgit ruleset versions
bbgit ruleset teams
bbgit ruleset team bretonnian                    # errata-changed values marked with *
bbgit ruleset team bretonnian -r bb2025_base      # pick a version with -r
bbgit ruleset skills --category agility
bbgit ruleset diff bb2025_base bb2025_e1_2026_12_09
```

## Interactive shell

`bbgit open <league>` (or `bbgit -L <league>`) opens a shell focused on that league, acting as
its commissioner. If the league does not exist, the shell offers to create it.

```
nuffle-cup · bob (commissioner) > as alice
nuffle-cup · alice (coach) > member add bob coach
error: adding members needs the commissioner role; alice is acting as coach (...)
nuffle-cup · alice (coach) > as bob
nuffle-cup · bob (commissioner) > role coach      # same user, coach hat on
```

Every command from the one-shot CLI works in the shell, plus the shell-only `as`, `role` and
`exit`. Tab completes commands, flags, user handles, league names, ruleset versions, teams and
roles. A user may hold several roles in one
league, but acts with exactly one at a time, so an ordinary coach change is distinguishable from
a commissioner override. Global flags `--as` and `--role` do the same for one-shot commands.

User handles and league names can be any text; quote them when they contain spaces, e.g.
`bbgit user new "Big Mike"`.

Output is coloured on a terminal; `--color never|always` overrides.

## Teams, events and presets

A league runs on a ruleset version and a league rule preset (`bb2025-standard` unless
`league new … --preset ID[@VERSION]` names another; `preset list`, `preset show ID`). Presets
live in `data/rulesets/<ruleset>/presets/` and are imported with the ruleset.

Teams change through five verbs on paths. Every command logs one event and prints
`✔ e:ID TYPE · SUMMARY`; rule breaches warn on stderr and still go ahead.

```sh
bbgit -L nuffle-cup --as alice team new Reavers bretonnian
bbgit -L nuffle-cup --as alice team buy hire.grail_knight "Sir Gawain"
bbgit -L nuffle-cup --as alice team buy staff.apothecary
bbgit -L nuffle-cup team add "Reavers.'Sir Gawain'.spp" 6 --reason "touchdown, friendly"
bbgit -L nuffle-cup --as alice team buy "players.'Sir Gawain'.skills.dodge"
bbgit -L nuffle-cup --as alice team ready
```

- **Paths.** `Team.field`, `Team.staff.<id>`, `Team.hire.<positional>`, `Team.players.<player>`
  (or just `Team.<player>`), then `.name .number .status .spp .cv .fee .ma .st .ag .pa .av
  .skills.<skill> .advancements .injuries.<id>`. A segment with a dot is quoted (`'Dr. Gore'`);
  from bash, quote the whole path. An object id (`@f86fb910`, any 4+ character prefix) can start
  a path. A coach with one team may leave the team off.
- **Verbs.** `buy` and `sell` charge and refund at league prices (coaches, on their own team);
  `set` replaces a value (coaches: names and numbers); `add`/`sub` adjust a number or add/remove a
  skill or injury. Commissioner `set`/`add`/`sub` are overrides and need `--reason`. Derived
  values (CV, TV, effective skills) cannot be set.
- **Advancements.** `buy <player>.skills.<skill>` picks a chosen primary or secondary skill from
  the positional's access. Random advancements are the server's dice: `team roll <player>
  characteristic` (or `random_primary --category general`) has the server roll in a layer of its
  own that changes nothing, then `buy <player>.pa` (or `.skills.<skill>`) takes what the roll
  allows, spending the SPP in one layer. Until it is taken, that player's next advancement can
  only be the one rolled for, and `team ready` waits for it. A coach's `--roll` is refused; a
  commissioner's is an override with `--reason`. SPP costs come from the preset.
- **Injuries.** `add <player>.injuries.casualty --roll 13,6` rolls the casualty and lasting-injury
  tables; `add <player>.injuries.broken_shoulder` is a commissioner's choice.

Several team commands can go into **one event**, as a real draft or a post-game session does.
One-shot, pipe them into `team batch` (one per line, `team` optional, `#` comments); every step
is checked against the ones before it, and if any step fails nothing is recorded:

```sh
bbgit -L nuffle-cup --as alice team batch --reason "draft night" <<'END'
new Reavers bretonnian
buy hire.grail_knight "Sir Gawain"
buy staff.apothecary
ready
END
```

`--dry-run` shows the actions without recording them. In the shell, `team begin [--reason R]`
opens an event: the team commands after it are checked and queued (the prompt shows
`[N pending]`), `team pending` lists them, `team commit` records them as one event and
`team abort` drops them. `as`, `role` and `open` wait until the event is committed or aborted.
A batch's reason also serves commissioner overrides that give none of their own.

Reading:

```sh
bbgit -L nuffle-cup team show Reavers                 # roster with ids, stats, CV, TV
bbgit -L nuffle-cup team show "Reavers.'Sir Gawain'.st" --at e:950c
bbgit -L nuffle-cup event log "Reavers.'Sir Gawain'"  # every event that touched the player
bbgit -L nuffle-cup event log "Reavers.'Sir Gawain'.st"   # why ST is what it is
bbgit -L nuffle-cup event log Reavers.tv              # every TV contributor with its event
bbgit -L nuffle-cup event log --actor-role commissioner   # also --by HANDLE, --owner-kind rule
bbgit -L nuffle-cup event show e:0298
bbgit -L nuffle-cup event show last                   # the league's latest event
```

`event log` prints one line per event (`e:ID TYPE · SUMMARY — actor (role) · reason: …`) under
a date heading; a multi-action event lists its actions indented below, and an action decided by
someone or something other than the actor (a casualty roll) names its owner. On a team or player
path, a multi-action event shows only the actions about that path. `event show` gives the
header, signatures, then each action with its owner, inputs (with the rule each value came
from) and changes, with user handles and object names instead of raw ids.

Corrections invert an event (or its action N) as a new event; nothing is rewritten (`last`
and `last/N` name the latest event):

```sh
bbgit -L nuffle-cup event correct e:0298 --reason "wrong player" -- team add Reavers.Lancelot.spp 6
bbgit -L nuffle-cup event verify                      # hash chain, signatures, state rebuild
```

Every command that opens a league first checks its hash chain, so a hand-edited database is
refused with the first bad event named.

## Matches

A result is one layer, entered by a coach of either team (or a commissioner) from the table's
facts on stdin; everything else is derived from the rules (SPP awards, Brawlin' Brutes included,
casualties from the dice, winnings, unrounded):

```sh
bbgit -L nuffle-cup --as alice match submit Reavers Dwarfs <<'END'
score 2 1
fan_factor 2 2                # each side's D3; fan factor = D3 + Dedicated Fans
stalled Dwarfs
Reavers.'Sir Gawain' touchdown
Dwarfs.Grimli touchdown
Dwarfs.Bomber casualty Reavers.Lance --roll 13,3
casualty Reavers.Kay --roll 4 # a casualty nobody earns SPP for
mvp Reavers 'Sir Gawain' Lance Kay Percival Tristan Gareth
mvp Dwarfs Bomber Grimli Thorin Balin Dwalin Gloin
END
bbgit -L nuffle-cup --as kate match sign       # completes it; the server rolls fans and MVP
bbgit -L nuffle-cup --as alice team ready        # ends the post-game; expensive mistakes
```

- **Pending and locked.** A result needs a coach of each team. Until the other coach signs it,
  it is pending and every value it changed is locked (`'Sir Gawain'.spp is locked by the
  pending e:…`); what it did not change stays open. Signing records no event. A commissioner's
  signature, or a commissioner's result, completes it at once.
- **The server's dice.** The signature that completes a result has the server roll each team's
  dedicated fans and MVP (D6 over the numbered nominees, rolled again when it names nobody) in
  one `match.rolls` layer, which names the signatures that completed the result. Dice rolled away
  from the table are always the server's; `BBGIT_DICE_SEED` makes them repeatable (tests only).
- **Contest.** `match contest --reason R` by the other coach records the dispute without changing
  anything; the commissioner then signs the result as entered, or corrects it whole.
- **Post-game.** Both teams enter phase `postgame` with the result; advancements, hiring and
  firing work as when ready. `team ready` ends it: players who missed this match are fit again,
  and the server rolls expensive mistakes when the treasury is 100k or more. A team plays again
  only once its last result is complete and its post-game is over.
- **Corrections.** `match correct e:ID/N --reason R -- Reavers.Lance touchdown` moves one fact;
  the server's rolls stay as rolled.

```sh
bbgit -L nuffle-cup match list                 # every result with its status
bbgit -L nuffle-cup match show last            # kick-off, status, after each post-game, layers
bbgit -L nuffle-cup event log @13841d65        # every layer of a match
```

`match show` reads both teams just before the result and each at the end of its own post-game,
so later layers never change it; only the status is as of now.

## Merging new rules

A commissioner moves a league to another ruleset version (an errata) or preset with one merge
event. History is never rewritten; the merge is a layer on top, and the mode is required:

```sh
bbgit -L nuffle-cup league merge bb2025_e1_2026_12_09 --mode retro --dry-run   # preview, records nothing
bbgit -L nuffle-cup league merge bb2025_e1_2026_12_09 --mode retro --reason "December update errata"
bbgit -L nuffle-cup league merge --preset house --mode forward
```

- **`--mode retro`** (retro-active): the league becomes what its whole history gives under the
  new rules. A Deathroller hired at 170k is worth 120k and the 50k comes back to the treasury;
  the merge records each difference explicitly. A history that cannot be replayed (a rule it
  uses is gone) is refused, naming the event.
- **`--mode forward`** (forward-only): every existing player and team keeps its value. The merge
  freezes the old rule values each one needs (a Grail Knight keeps 95k and ST 3); purchases
  after it follow the new rules. A value it cannot keep is listed as a warning.

Traces name the merge: `event log "Reavers.Gawain.st"` shows `base (Grail Knight) · merge: 3 → 4`
after a retro-active merge, or `merge kept 3 (the new rules: 4)` after a forward-only one, with
the merge's event and reason; a skill the new rules add but a forward merge withheld is listed
as not held. Either way the merge lists constraints the league now breaks, events before it still show what
they showed, and `event correct` on the merge undoes it. A merge waits while any result is
pending, since it would rewrite locked values.
