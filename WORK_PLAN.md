# Work Plan

Backlog snapshot from current GitHub label state, maintained by the Guide role.
Direction lives in the hand-written roadmap: [`ROADMAP.md`](ROADMAP.md).

The body below is a snapshot of GitHub label state as of the last merged docs-maintenance PR — it may lag live labels until the next one merges. The `_Generated:` stamp at the top of the generated region dates the snapshot; `git log -1 -- WORK_PLAN.md` finds the merge that wrote it.

<!-- Maintained automatically by the Guide triage agent. Manual edits are fine but may be overwritten. -->

<!-- guide:plan-body:start -->
_Generated: 2026-12-29T00:59:52Z (snapshot; compare against live labels)_
## Operator Attention: Merge-Risk-Hold Pileup

Judge-approved PRs under a hold (`loom:blocked` or `loom:operator`) — a human merge decision, or the prerequisite shown, is missing.

- **#116**: Compile @(initial_step) event blocks *(held: champion merge-risk hold)*

## Very Important

`loom:very-important` (one counts per workspace); every stage takes these first.

- **#14**: Verify native OSDI portability and ngspice DC, AC and transient parity *(held)*

## Important

`loom:important`; taken before unlabelled work.

- **#111**: Compile loops whose iteration count depends on a parameter
- **#112**: Shrink the generated C so large device models build in reasonable time

## Ready

Human-approved issues (`loom:issue`) ready for implementation — excluding held (`loom:blocked`/`loom:operator`/`loom:frozen`), `loom:building`, and issues with an open linked PR (native admission `OPEN_PR`; listed under Issues with Open PRs).

- **#111**: Compile loops whose iteration count depends on a parameter

## Issues with Open PRs (Not Dispatchable)

`loom:issue` issues an open linked PR already holds — native admission would refuse them (`OPEN_PR`); listed with the PR and its stage, not counted above.

_None._

## In Progress

Issues currently being built (`loom:building`).

- **#112**: Shrink the generated C so large device models build in reasonable time
- **#113**: Compile `@(initial_step)` event blocks, which VBIC 1.3 needs

## PRs Awaiting Review

PRs waiting on Judge (`loom:review-requested`).

- **#117**: Split eval so large device models build in reasonable time

## Approved (Awaiting Merge)

PRs that passed review (`loom:pr`); unmarked PRs are queued for Champion auto-merge, PRs marked `*(held …)*` are not (the hold decides), and PRs marked `*(draft: not queued)*` are drafts the Champion queue skips.

- **#116**: Compile @(initial_step) event blocks — closes #113 *(held: champion merge-risk hold)*

## Proposed

Issues carrying `loom:curated`.

- **#111**: Compile loops whose iteration count depends on a parameter *(curated)*
- **#112**: Shrink the generated C so large device models build in reasonable time *(curated)*
- **#113**: Compile `@(initial_step)` event blocks, which VBIC 1.3 needs *(curated)*

## Proposed (Architect / Hermit)

- **#46**: Remove the uncalled Library::set_log_callback and the read lock it requires *(hermit)* *(held)*
- **#55**: Remove redundant error counters from front-end diagnostics *(hermit)* *(held)*
- **#82**: Let the in-process OSDI loader tests reclaim their synthetic fixture *(hermit)* *(held)*
- **#89**: Define operator spellings once on UnaryOp and BinaryOp instead of three copies per function *(hermit)*
- **#104**: Share the place, table_power and relative test helpers instead of copying them per test binary *(hermit)*
- **#106**: Remove the uncalled public wrapper Differentiated::with_expressions *(hermit)*
- **#119**: Share OSDI fixture compilation and loading across codegen and opvars tests *(hermit)*

## Epics

_None._

## Backlog Balance

| Bucket | Count |
|------|-------|
| Operator merge-risk holds | 1 |
| Very important | 1 |
| Important | 2 |
| Ready (`loom:issue`, net of holds/building/open-linked-PRs) | 1 |
| In Progress (`loom:building`) | 2 |
| Held, no other bucket | 4 |
| PRs awaiting review | 1 |
| Approved PRs awaiting merge | 1 |
| Curated | 3 |
| Architect / Hermit proposals | 7 |
| Active epics | 0 |
<!-- guide:plan-body:end -->
