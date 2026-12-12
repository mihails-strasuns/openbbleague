# MODEL: data model

Test-borne requirements of this component: `req_model_*` tests (see [README](README.md)).

- **MODEL-006**: League A overlays post-errata `bb2025` to price Prayers to Nuffle at 10k; league
  B uses the base unchanged. A sees 10k, B sees 25k, every other value is identical between them,
  and A's overlay holds only the changed value.
- **MODEL-009**: Two leagues share a preset. League A's commissioner overlays its draft budget
  to 1,100k. Rosters drafted in A start with 1,100k, rosters drafted in B with 1,000k, and the
  shared preset is unchanged.
- **MODEL-012**: Two leagues on the same ruleset, one scoring W3/D1/L0 with TD bonuses and one
  W2/D1/L0 without, compute different standings from identical match results.
