# Work Plan

Backlog snapshot from current GitHub label state, maintained by the Guide role.
Direction lives in the hand-written roadmap: [`ROADMAP.md`](ROADMAP.md).

The body below is a snapshot of GitHub label state as of the last merged docs-maintenance PR — it may lag live labels until the next one merges. The `_Generated:` stamp at the top of the generated region dates the snapshot; `git log -1 -- WORK_PLAN.md` finds the merge that wrote it.

<!-- Maintained automatically by the Guide triage agent. Manual edits are fine but may be overwritten. -->

<!-- guide:plan-body:start -->
_Generated: 2026-12-30T12:27:05Z (snapshot; compare against live labels)_
## Operator Attention: Merge-Risk-Hold Pileup

Judge-approved PRs under a hold (`loom:blocked` or `loom:operator`) — a human merge decision, or the prerequisite shown, is missing.

_None._

## Very Important

`loom:very-important` (one counts per workspace); every stage takes these first.

_None._

## Important

`loom:important`; taken before unlabelled work.

_None._

## Ready

Human-approved issues (`loom:issue`) ready for implementation — excluding held (`loom:blocked`/`loom:operator`/`loom:frozen`), `loom:building`, and issues with an open linked PR (native admission `OPEN_PR`; listed under Issues with Open PRs).

_None._

## Issues with Open PRs (Not Dispatchable)

`loom:issue` issues an open linked PR already holds — native admission would refuse them (`OPEN_PR`); listed with the PR and its stage, not counted above.

_None._

## In Progress

Issues currently being built (`loom:building`).

_None._

## PRs Awaiting Review

PRs waiting on Judge (`loom:review-requested`).

_None._

## Approved (Awaiting Merge)

PRs that passed review (`loom:pr`); unmarked PRs are queued for Champion auto-merge, PRs marked `*(held …)*` are not (the hold decides), and PRs marked `*(draft: not queued)*` are drafts the Champion queue skips.

_None._

## Proposed

Issues carrying `loom:curated`.

_None._

## Proposed (Architect / Hermit)

- **#46**: Remove the uncalled Library::set_log_callback and the read lock it requires *(hermit)* *(held)*
- **#55**: Remove redundant error counters from front-end diagnostics *(hermit)* *(held)*
- **#82**: Let the in-process OSDI loader tests reclaim their synthetic fixture *(hermit)* *(held)*
- **#106**: Remove the uncalled public wrapper Differentiated::with_expressions *(hermit)* *(held)*
- **#132**: Share nature and discipline name lookups between Analyzer and Analyzed *(hermit)*
- **#146**: Remove descriptor-index round trips from OSDI limiting gradients *(hermit)*
- **#149**: Derive C compiler failure diagnostics from the launched command *(hermit)*
- **#153**: Share the direct ngspice version and batch-run code across integration tests *(hermit)*
- **#160**: Share the OSDI evaluator’s paired residual load checks *(hermit)*
- **#165**: Share the port-name lookup between Analyzer::port and $port_connected *(hermit)*
- **#169**: Use one Rust evaluator for Verilog-A math builtins *(hermit)*
- **#175**: Share the DAG roots for message tasks and step bounds *(hermit)*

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
| Architect / Hermit proposals | 12 |
| Active epics | 0 |
<!-- guide:plan-body:end -->
