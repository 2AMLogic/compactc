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

Status as of 2026-12-27, `main` @ `a39f455` with #13. This file orders the
work. It is not the plan of record and not the backlog: the plan is
[`README.md` §The plan](README.md#the-plan), the licence boundary is
[`CONTRIBUTING.md`](CONTRIBUTING.md), the working rules are
[`CLAUDE.md`](CLAUDE.md), and acceptance criteria live in the issues linked
below. `WORK_PLAN.md` is a generated snapshot of tracker labels, not direction.

## Where it stands

Plan items 1 and 2 are on `main`, and so is the first backend of plan item 3:
`compactc` compiles two-terminal resistor, capacitor and diode models and a
four-terminal MOSFET to OSDI v0.3 shared libraries and loads them
in-process. No speed or accuracy figure exists for the result.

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
    ([`compactc-harness/src/lib.rs`](compactc-harness/src/lib.rs)), with
    ngspice installed on both CI runners since **#32**.
  - **The preprocessor**, plan item 2: source mapping and `include`
    resolution (**#4**, closed by PR #27), then macros and conditional
    directives (**#5**)
    ([`compactc/src/preproc.rs`](compactc/src/preproc.rs)), with
    `disciplines.vams` and `constants.vams` bundled
    ([`compactc/include/disciplines.vams`](compactc/include/disciplines.vams)).
  - **The lexer and the parser**: declarations (**#6**, closed by PR #30),
    then the analog block of a module, its statements, contributions and
    expressions (**#8**)
    ([`compactc/src/syntax/mod.rs`](compactc/src/syntax/mod.rs)).
  - **Resolution and type checking** into a typed HIR with branch
    orientation (**#9**)
    ([`compactc/src/sema.rs`](compactc/src/sema.rs)).
  - **Lowering and differentiation**: contributions as static and charge
    expression DAGs (**#10**), their analytical derivatives and the sparse
    node Jacobian stamps (**#11**)
    ([`compactc/src/ad.rs`](compactc/src/ad.rs)).
  - **The OSDI v0.3 ABI declarations, an in-process loader and an
    evaluator** with a finite-difference check of every Jacobian entry
    (**#12**, closed by PR #28; **#33**)
    ([`compactc/src/osdi/mod.rs`](compactc/src/osdi/mod.rs)).
  - **Code generation**, plan item 3 (**#13**): standalone C99 that the
    host C compiler builds into an OSDI v0.3 library
    ([`compactc/src/codegen/mod.rs`](compactc/src/codegen/mod.rs)), with
    the parameter table, the setup routines and their range checks, the
    residuals, the exact Jacobians and the loads
    ([`compactc/README.md`](compactc/README.md)).
  - **Noise sources** (#67): `white_noise` and `flicker_noise` in a
    contribution to a flow, alone or multiplied by factors, are lowered to
    nodes of the DAG apart from the residuals
    ([`compactc/src/sema.rs`](compactc/src/sema.rs),
    [`compactc/src/ad.rs`](compactc/src/ad.rs)) and written as the noise
    source table of the descriptor with the densities `load_noise` gives
    ([`compactc/src/codegen/c.rs`](compactc/src/codegen/c.rs)); the harness
    runs a noise analysis and ngspice gives a compiled resistor the spectrum
    of its built-in one
    ([`compactc/tests/ngspice_noise.rs`](compactc/tests/ngspice_noise.rs)).
  - **Analog functions and loops** (#71): `analog function` declarations
    typed with their `input`, `output` and `inout` arguments and every call
    inlined, and `repeat`, `while` and `for` loops unrolled as the module is
    compiled, or run when an instance is set up where the count depends on
    parameters or temperature (#111), with their fixtures under
    `compactc/tests/fixtures/analog`
    ([`compactc/src/sema.rs`](compactc/src/sema.rs),
    [`compactc/src/ad.rs`](compactc/src/ad.rs)).
  - Noise tables (#94): `noise_table` and `noise_table_log` (4.6.4.3,
    4.6.4.4) with their table written inline as an assignment pattern
    `'{f1, p1, f2, p2, ...}`, which the lexer and the parser read
    ([`compactc/src/syntax/`](compactc/src/syntax/)), the semantic stage
    checks and sorts by frequency
    ([`compactc/src/sema.rs`](compactc/src/sema.rs)), and the lowering and
    the generated `load_noise` interpolate at the frequency, linearly or in
    the base-10 logarithms of both
    ([`compactc/src/ad.rs`](compactc/src/ad.rs),
    [`compactc/src/codegen/c.rs`](compactc/src/codegen/c.rs)); a file name
    or an array as the input is refused.
  - A four-terminal MOSFET (#92): the square law of Shichman and Hodges
    with the body effect, the channel-length modulation and three constant
    gate overlap capacitances, written from scratch as
    [`compactc/tests/fixtures/osdi/mosfet.va`](compactc/tests/fixtures/osdi/mosfet.va),
    compiles to a library whose residuals and Jacobians match the closed
    form and the finite differences in process
    ([`compactc/tests/codegen.rs`](compactc/tests/codegen.rs)), and which
    ngspice gives the drain current in DC, the terminal currents in AC and
    the output of a CMOS inverter in transient of its built-in level 1
    MOSFET
    ([`compactc/tests/ngspice_mosfet.rs`](compactc/tests/ngspice_mosfet.rs)).
  - Setup-time initialization (#79): the assignments of the `analog
    initial` blocks are lowered to values the analog block reads before it
    assigns their variables
    ([`compactc/src/ad.rs`](compactc/src/ad.rs)), and `setup_instance`
    computes each once per instance, from its parameters and its
    temperature, where `eval` reads it
    ([`compactc/src/codegen/c.rs`](compactc/src/codegen/c.rs)); two instances
    of one model hold a value each
    ([`compactc/tests/codegen.rs`](compactc/tests/codegen.rs)).
  - A two-crate Cargo workspace, `compactc` and `compactc-harness`
    ([`Cargo.toml`](Cargo.toml)), and CI running fmt, strict clippy and
    tests on Linux x86_64 and Linux arm64, and the licence gate on Linux
    x86_64 ([`.github/workflows/ci.yml`](.github/workflows/ci.yml)).
- **Not on `main`:**
  - ngspice DC, AC and transient parity of a generated library and its
    portability, including a macOS arm64 CI job (**#14**).
  - The batched SIMD kernel backend, plan item 5.
  - Any specification under `docs/specs/` other than its
    [`README.md`](docs/specs/README.md).
- **No speed or accuracy figure exists for `compactc`.** The measurements on
  `main` are of external programs run as black boxes:
  [`compactc-harness/README.md`](compactc-harness/README.md) records which
  ngspice build loads an OSDI v0.4 library and what a transient plot file
  holds,
  [`compactc/tests/fixtures/synthetic.rs`](compactc/tests/fixtures/synthetic.rs)
  records the residual sign conventions and the parameter table order that
  ngspice 42 and 47 accept, and
  [`compactc/README.md`](compactc/README.md) records what ngspice 47 needs
  of a generated library to instantiate it. A speed or accuracy claim still
  has to cite the benchmark, hardware, reference version and reproducing
  command ([`CLAUDE.md`](CLAUDE.md), "No unmeasured performance claims").

## Now

Nothing is held. **#14** is the one filed issue that waits on #13 alone: the
DC, AC and transient parity of the resistor, capacitor and diode libraries
in ngspice, and their portability, with a macOS arm64 CI job. Its bounds are
open question 3 below.

## Next

Each of these is filed and parked behind an issue that is still open. They
are listed in dependency order, which is the order to build them. A blocker
that has closed is not named.

Plan items 3 and 4, scoped to two-terminal resistor, capacitor and diode
models on OSDI v0.3. Parent **#3** waits on #14:

1. **#14** native OSDI portability and ngspice DC, AC and transient parity,
   including a macOS arm64 CI job. Waits on #13.

## Later

In the README plan, with no issue filed yet. An Architect proposal here should
cite the plan item it advances.

- **Numerical conditioning guards** beyond `limexp` (smooth clamping), and
  the noise #67 and #94 left out (correlated noise, and a `noise_table`
  input read from a file or an array), from plan item 3. #3 and its
  children cover `dI/dV` and `dQ/dV` only.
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
- **#14 waits on #13 alone.** The other blockers it was parked on have
  closed: #11 and #12.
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
