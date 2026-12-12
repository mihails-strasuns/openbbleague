# Documentation

The docs are project-wide: they hold for every component, today's data model and the UIs to come.
They come in layers. A lower layer must agree with the ones above it; when they conflict, the
higher layer wins and the lower one is revised on purpose.

1. **Project vision** (to be written). What openbbleague is for, who uses it, and how leagues
   and commissioners work with it.
2. **[Goals](goals.md).** The broad goals every design decision is checked against. Loaded into
   every agent session; they change only with the user's explicit approval.
3. **[User stories](stories/README.md).** Free-form accounts of prolonged experiences the system
   must carry a person through, from start to end.
4. **[Requirements](requirements/README.md).** Concrete scenarios with stable IDs. A requirement
   a test can check lives in that test; the per-component files hold only the rest.
5. **[Research](research).** Domain notes: start with
   [`research/blood-bowl-domain.md`](research/blood-bowl-domain.md).

`scripts/verify-requirements.py` checks requirements and user stories together and reports what
holds, fails or is unverified.

## Plans

An implementation plan exists only while its branch is being worked on. It lives on that branch,
and the branch removes it before it merges: whatever the plan settled that is still worth knowing
belongs in the goals, a requirement, a test, a code comment or the commit message. The default
branch never holds plans.

## Components

| Component | Status |
|---|---|
| [bbgit](../crates/bbgit-core/README.md) (data model) | Proof of concept of the event and object model. |
