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

Status as of 2026-12-25, `main` @ `4947af9`. This file orders the work. It is
not the plan of record and not the backlog: the plan is
[`README.md` §The plan](README.md#the-plan), the licence boundary is
[`CONTRIBUTING.md`](CONTRIBUTING.md), the working rules are
[`CLAUDE.md`](CLAUDE.md), and acceptance criteria live in the issues linked
below. `WORK_PLAN.md` is a generated snapshot of tracker labels, not direction.

## Where it stands

Plan item 1 is on `main`, and so are the first two stages of the front end
of plan item 2. `compactc` does not compile a model yet.

- **On `main`:**
  - The five-item plan ([`README.md`](README.md)), the clean-room licence
    rule and the spec route for copyleft sources
    ([`CONTRIBUTING.md`](CONTRIBUTING.md)), and the specification header
    format ([`docs/specs/README.md`](docs/specs/README.md)).
  - **The licence gate**, plan item 1 (**#1**, closed by PR #16): the
    `cargo-deny` allow list ([`deny.toml`](deny.toml)), and the copyleft
    notice scan and the spec-route PR isolation
    ([`scripts/licence-gate.sh`](scripts/licence-gate.sh)).
  - **The black-box differential harness**, plan item 1 (**#1**): the
    `compactc-harness` crate, which runs an external ngspice and compares
    the plots it writes
    ([`compactc-harness/src/lib.rs`](compactc-harness/src/lib.rs)).
  - **Source mapping, `include` resolution and the clean-room standard
    headers**, plan item 2 (**#4**, closed by PR #27): the `include` stage
    of the preprocessor
    ([`compactc/src/preproc.rs`](compactc/src/preproc.rs)), with
    `disciplines.vams` and `constants.vams` bundled
    ([`compactc/include/disciplines.vams`](compactc/include/disciplines.vams)).
  - **The lexer and the declaration parser**, plan item 2 (**#6**, closed
    by PR #30): tokens, then natures, disciplines and modules as far as
    their declarations
    ([`compactc/src/syntax/mod.rs`](compactc/src/syntax/mod.rs)).
  - **The OSDI v0.3 ABI declarations and an in-process loader** (**#12**,
    closed by PR #28)
    ([`compactc/src/osdi/mod.rs`](compactc/src/osdi/mod.rs)).
  - A two-crate Cargo workspace, `compactc` and `compactc-harness`
    ([`Cargo.toml`](Cargo.toml)), and CI running fmt, strict clippy and
    tests on Linux x86_64 and Linux arm64, and the licence gate on Linux
    x86_64 ([`.github/workflows/ci.yml`](.github/workflows/ci.yml)).
- **Not on `main`:**
  - Macro expansion and conditional directives (**#5**).
  - The analog behavior of a module: analog statements, branch
    contributions and expressions (**#8**), and resolution and
    type-checking (**#9**).
  - Differentiation (**#10**, **#11**) and code generation: no native OSDI
    backend (**#13**) and no SIMD backend. No model is compiled by
    `compactc`. The OSDI tests load a synthetic fixture that `rustc`
    compiles ([`compactc/README.md`](compactc/README.md)), and the harness
    test that needs a compiled model takes it from an external OpenVAF.
  - An evaluator for a loaded device in the crate. The one that exists is
    private to a test
    ([`compactc/tests/osdi_loader.rs`](compactc/tests/osdi_loader.rs))
    (**#33**).
  - ngspice in CI: no job installs it, so every test that needs it skips
    (**#32**).
  - A macOS runner in CI (**#14**), and any specification under
    `docs/specs/` other than its [`README.md`](docs/specs/README.md).
- **No speed or accuracy figure exists for `compactc`.** The measurements on
  `main` are of external programs run as black boxes:
  [`compactc-harness/README.md`](compactc-harness/README.md) records which
  ngspice build loads an OSDI v0.4 library and what a transient plot file
  holds, and
  [`compactc/tests/fixtures/synthetic.rs`](compactc/tests/fixtures/synthetic.rs)
  records the residual sign conventions and the parameter table order that
  ngspice 42 and 47 accept. A speed or accuracy claim still has to cite the
  benchmark, hardware, reference version and reproducing command
  ([`CLAUDE.md`](CLAUDE.md), "No unmeasured performance claims").

## Now

Nothing is held, and three open issues have no blocker that is still open.

- **#5** (`loom:important`, the only `loom:issue`): macros and nested
  conditional directives, which the preprocessor does not interpret yet.
  Unblocked since #4 closed. See
  [Blocked and waiting](#blocked-and-waiting) for what waits on it.
- **#32** (`loom:building`): run the ngspice differential tests in CI, where
  each one skips today. Unblocked. It gives the harness tests and the OSDI
  layout check their first run in CI.
- **#33** (`loom:triage`): an in-process evaluator for a loaded OSDI device,
  and a check of each Jacobian entry against a finite difference of the
  residual. Unblocked since #12 closed. Its body names #13 and #14 as the
  users of that check.

## Next

Each of these is filed and parked behind an issue that is still open. They
are listed in dependency order, which is the order to build them. A blocker
that has closed is not named.

Plan item 2, the Verilog-AMS analog front end. Parent **#2** waits on #5, #8
and #9:

1. **#8** analog statements, branch contributions and expressions. Waits on
   #5.
2. **#9** resolution and type-checking into a typed HIR with branch
   orientation. Waits on #8.

Plan items 3 and 4, scoped to two-terminal resistor, capacitor and diode
models on OSDI v0.3. Parent **#3** waits on #10, #11, #13 and #14:

3. **#10** lower contributions to static and dynamic expression DAGs with
   common-subexpression elimination. Waits on #9.
4. **#11** differentiate the DAGs and extract sparse Jacobian stamps. Waits
   on #10.
5. **#13** compile resistor, capacitor and diode models to native OSDI
   libraries. Waits on #11.
6. **#14** native OSDI portability and ngspice DC, AC and transient parity,
   including a macOS arm64 CI job. Waits on #13.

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

- **Nothing is held.** PR #16 merged on 2026-12-24, and the #15 digest,
  last updated 2026-12-23, lists no held pull request.
- **#5 holds the chain in Next.** #8 waits on it alone, and #9, #10, #11,
  #13 and #14 wait on #8 through one another. The other blockers these
  issues were parked on have closed: #1, #4, #6 and #12.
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
   every filed issue (#3, #12, #13, #14) targets v0.3 only, and
   [`compactc-harness/README.md`](compactc-harness/README.md) records that
   the ngspice 47 build loads a v0.4 library compiled by OpenVAF-Reloaded
   while the ngspice 42 build refuses it. If v0.4 stays, which external
   binary is its oracle?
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
