# Roadmap

`compactc` is a from-scratch, MIT-licensed Rust compiler that turns Verilog-A
compact device models into OSDI shared objects and into in-process batched
SIMD evaluation kernels, with analytical automatic-differentiation Jacobians
([`README.md`](README.md)). It is driving toward compiling the CMC standard
models (nonlinear R/C/diode, EKV, PSP 103, BSIM-CMG 107/111) to portable
native builds on x86_64 and arm64, Linux and macOS, with zero copyleft compiler
dependency, and toward a structure-of-arrays multi-instance kernel backend for
[capsaicin](https://github.com/2AMLogic/capsaicin) and
[chronos](https://github.com/2AMLogic/chronos). Every stage is checked against
cases with known exact answers and differentially against ngspice and OpenVAF
run strictly as external black-box binaries, sharing no oracle source code.

Status as of 2026-12-21, `main` @ `1062d1b`. This file orders the work. It is
not the plan of record and not the backlog: the plan is
[`README.md` §The plan](README.md#the-plan), the licence boundary is
[`CONTRIBUTING.md`](CONTRIBUTING.md), the working rules are
[`CLAUDE.md`](CLAUDE.md), and acceptance criteria live in the issues linked
below. `WORK_PLAN.md` is a generated snapshot of tracker labels, not direction.

## Where it stands

Seed skeleton only, as the README says.

- **On `main`:** the five-item plan ([`README.md`](README.md)), the clean-room
  licence rule and the spec route for copyleft sources
  ([`CONTRIBUTING.md`](CONTRIBUTING.md)), the specification header format
  ([`docs/specs/README.md`](docs/specs/README.md)), a one-crate Cargo
  workspace whose only code is a placeholder test
  ([`compactc/src/lib.rs`](compactc/src/lib.rs)), and CI running fmt, strict
  clippy and tests on Linux x86_64 and Linux arm64
  ([`.github/workflows/ci.yml`](.github/workflows/ci.yml)).
- **Not on `main`:** any compiler code. There is no preprocessor, lexer,
  parser, type-checker, differentiator, OSDI backend or SIMD backend, no
  licence gate in CI, no differential harness, no specification under
  `docs/specs/`, and no macOS runner in CI.
- **No measurements exist.** Nothing in this repository may yet claim a speed
  or an accuracy figure ([`CLAUDE.md`](CLAUDE.md), "No unmeasured performance
  claims").

## Now

Plan item 1: the licence gate and the black-box differential harness.

- **#1** (`loom:important`, the only prioritised issue): `cargo-deny`, the
  copyleft notice scan, spec-route PR isolation, and a `compactc-harness`
  crate that drives an external ngspice. Implemented by PR **#16**, which is
  approved and not yet merged; see
  [Blocked and waiting](#blocked-and-waiting). Every other open issue depends
  on it, directly or through a chain.

## Next

Each of these is filed and parked behind the issue named. They are listed in
dependency order, which is the order to build them.

Plan item 2, the Verilog-AMS analog front end (parent **#2**):

1. **#4** source mapping, `` `include `` resolution and clean-room standard
   headers. Waits on #1.
2. **#5** macros and nested conditional directives. Waits on #4.
3. **#6** lexer and declaration parsing (natures, disciplines, modules,
   parameters). Waits on #4.
4. **#8** analog statements, branch contributions and expressions. Waits on
   #5 and #6.
5. **#9** resolution and type-checking into a typed HIR with branch
   orientation. Waits on #8.

Plan items 3 and 4, scoped to two-terminal resistor, capacitor and diode
models on OSDI v0.3 (parent **#3**):

6. **#10** lower contributions to static and dynamic expression DAGs with
   common-subexpression elimination. Waits on #9.
7. **#11** differentiate the DAGs and extract sparse Jacobian stamps. Waits
   on #10.
8. **#12** OSDI v0.3 ABI declarations, descriptor exports and an in-process
   loader. Waits only on #1, so it can proceed alongside the front end.
9. **#13** compile resistor, capacitor and diode models to native OSDI
   libraries. Waits on #11 and #12.
10. **#14** native OSDI portability and ngspice DC, AC and transient parity,
    including a macOS arm64 CI job. Waits on #1 and #13.

## Later

In the README plan, with no issue filed yet. An Architect proposal here should
cite the plan item it advances.

- **Noise derivatives and numerical conditioning guards** beyond `limexp`
  (smooth clamping), from plan item 3. #3 and its children cover `dI/dV` and
  `dQ/dV` only.
- **CMC standard models beyond R/C/diode** (EKV, PSP 103, BSIM-CMG 107/111),
  verified in ngspice, from plan item 4.
- **OSDI v0.4**, named beside v0.3 in plan item 4. Every filed issue targets
  v0.3; see the open questions.
- **Batched SIMD Rust kernel backend**, plan item 5: structure-of-arrays
  multi-instance evaluation for capsaicin and chronos.
- **Spec-route specifications** under `docs/specs/`. None exists and no
  `Spec:` issue is open; one is written only when an implementation needs
  behaviour that is documented nowhere but a copyleft source
  ([`CONTRIBUTING.md`](CONTRIBUTING.md#the-spec-route-for-copyleft-sources)).

## Blocked and waiting

- **PR #16 (closes #1)** is approved and held by the merge-risk check for
  touching a `Cargo.toml` (digest in #15). It needs a human merge decision.
  This one hold gates the whole backlog: #4 and #12 wait on #1 directly and
  everything else waits on them.
- **#17** corrects an OSDI version claim in `compactc-harness/README.md`, a
  file that exists only in PR #16. It waits on #16 merging.
- **#15** is an auto-maintained digest of held pull requests, not a work item.

## Not planned

Ruled out by the repository's own rules:

- Copying or translating code, comments, grammars, lookup tables, error
  messages or test fixtures from another EDA tool
  ([`CONTRIBUTING.md`](CONTRIBUTING.md)).
- Any copyleft compiler dependency, or linking or sharing source with an oracle.
  ngspice and OpenVAF are run as external black-box programs only
  ([`README.md`](README.md), [`CONTRIBUTING.md`](CONTRIBUTING.md)).
- Engine code written by a session that has read a copyleft source. Such a
  session writes a specification and nothing else
  ([`CONTRIBUTING.md`](CONTRIBUTING.md#the-spec-route-for-copyleft-sources)).
- Speed or accuracy claims without the benchmark, hardware, reference version
  and reproducing command ([`CLAUDE.md`](CLAUDE.md)).
- Ad-hoc interchange schemas that duplicate what a sibling project already
  defines ([`CLAUDE.md`](CLAUDE.md), "Siblings first").

## Open direction questions

1. Is OSDI v0.4 still a target? Plan item 4 in `README.md` says "v0.3/v0.4",
   every filed issue (#3, #12, #13, #14) targets v0.3 only, and #17 reports
   that the ngspice builds it measured reject a v0.4 library. If v0.4 stays,
   which external binary is its oracle?
2. In what order do the CMC models follow resistor, capacitor and diode?
   Plan item 4 lists EKV, PSP 103 and BSIM-CMG 107/111 without ordering them,
   and `README.md` §Why build this also names VBIC, HICUM and MEXTRAM, which
   plan item 4 does not: are those three in scope?
3. What is the acceptance bar for ngspice parity? Plan item 4 says "verified
   bit-for-bit", while #14 accepts 1e-9 V / 1e-9 A absolute error against
   built-in primitives. Which one governs, and does it differ for the larger
   models?
4. When does the batched SIMD backend (plan item 5) start: after the OSDI
   backend handles the CMC models, or as soon as the differentiator (#11)
   lands? And where is its interface to capsaicin and chronos to be agreed,
   given the "Siblings first" rule in `CLAUDE.md`?
5. Where do noise derivatives (plan item 3) land: before the first CMC model
   beyond the diode, or after DC, AC and transient parity is established for
   all of them?
