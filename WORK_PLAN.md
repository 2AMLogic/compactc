# Work Plan

Backlog snapshot from current GitHub label state, maintained by the Guide role.
Direction lives in the hand-written roadmap: [`ROADMAP.md`](ROADMAP.md).

The body below is a snapshot of GitHub label state as of the last merged docs-maintenance PR — it may lag live labels until the next one merges. The `_Generated:` stamp at the top of the generated region dates the snapshot; `git log -1 -- WORK_PLAN.md` finds the merge that wrote it.

<!-- Maintained automatically by the Guide triage agent. Manual edits are fine but may be overwritten. -->

<!-- guide:plan-body:start -->
_Generated: 2026-12-29T09:21:07Z (snapshot; compare against live labels)_
## Operator Attention: Merge-Risk-Hold Pileup

_None._

## Very Important

_None._

## Important

_None._

## Ready

_None._

## Issues with Open PRs (Not Dispatchable)

_None._

## In Progress

_None._

## PRs Awaiting Review

_None._

## Approved (Awaiting Merge)

_None._

## Proposed

_None._

## Proposed (Architect / Hermit)

- **#46**: Remove the uncalled Library::set_log_callback and the read lock it requires *(hermit)* *(held)*
- **#55**: Remove redundant error counters from front-end diagnostics *(hermit)* *(held)*
- **#82**: Let the in-process OSDI loader tests reclaim their synthetic fixture *(hermit)* *(held)*
- **#106**: Remove the uncalled public wrapper Differentiated::with_expressions *(hermit)* *(held)*
- **#132**: Share nature and discipline name lookups between Analyzer and Analyzed *(hermit)*

## Epics

_None._

## Backlog Balance

| Bucket | Count |
|------|-------|
| Operator merge-risk holds | 0 |
| Very important | 0 |
| Important | 0 |
| Ready (`loom:issue`, net of holds/building/open-linked-PRs) | 0 |
| In Progress (`loom:building`) | 0 |
| Held, no other bucket | 1 |
| PRs awaiting review | 0 |
| Approved PRs awaiting merge | 0 |
| Curated | 0 |
| Architect / Hermit proposals | 5 |
| Active epics | 0 |
<!-- guide:plan-body:end -->
