# Roadmap

`compactc` is a from-scratch, MIT-licensed Rust compiler for Verilog-A compact
device models. It emits OSDI v0.3 shared libraries. The long-term targets
include portable native builds of the CMC standard models and an in-process
batched SIMD Rust backend for capsaicin and chronos.

Checked on 2026-12-31 against `origin/main` at
[`9277420`](https://github.com/2AMLogic/compactc/commit/927742009f7c09a47b262a878cbee1ba6e91fb4c)
and the issue tracker. The [README](README.md#the-plan) sets out the five
plan items. Issues hold the acceptance criteria, and [WORK_PLAN.md](WORK_PLAN.md)
is a generated tracker snapshot.

## Where it stands

The command line compiles a Verilog-A module to a native library with
`compactc model.va -o model.osdi`. The front end preprocesses, parses and
type-checks the model. The differentiator constructs sparse current and
charge Jacobians, and the C99 generator emits the OSDI descriptor, setup,
evaluation and load functions. The compiler also handles analog functions,
loops, setup-time initialization, white and flicker noise, and inline noise
tables. [Compiler guide](compactc/README.md)

The licence gate and black-box harness are in place. The primitive suite
compares compiled resistors, capacitors and diodes with ngspice’s built-in
devices in DC, AC and transient analyses (PR #128 closed #14). CI
requires ngspice on Linux x86_64 and arm64. The macOS arm64 job compiles
and loads libraries in-process and skips the external ngspice checks.
[Primitive test decks](compactc/tests/ngspice_primitives.rs) ·
[CI jobs](.github/workflows/ci.yml) · [Licence gate](scripts/licence-gate.sh)

### Model comparisons

- **MOSFET and EKV 2.6.** The four-terminal MOSFET fixture is compared with
  ngspice level 1 (#92). The long-channel EKV fixture (#96) implements a
  subset of the published equations. Its tests use an independent evaluation
  of those equations and an optional OpenVAF build of the same fixture.
  [MOSFET test](compactc/tests/ngspice_mosfet.rs) ·
  [EKV model, sweeps and reproduction commands](compactc/README.md#ekv-26)
- **PSP103 on IHP SG13G2.** The quasi-static PSP103VA (#135) and
  non-quasi-static PSPNQS103VA (#170) comparisons run the PDK models built
  by `compactc` and OpenVAF in the same ngspice executable. A separate strict DC gate sweep of
  a long-channel PMOS completed with the OpenVAF library. With the
  `compactc` library, ngspice timed out during its transient operating-point
  fallback. [PSP103 comparison runs](docs/psp103-verification.md) ·
  [Strict DC sweep and controls](docs/psp103-strict-dc.md)
- **BSIM-CMG 107.** The record includes a standalone DC sweep, a nine-stage
  ring oscillator, evaluation-cost measurements and an in-process check of
  the analytical Jacobian against finite differences. On 2026-12-31 all 24
  DC, AC, noise and transient cells passed, including the adjusted ASAP7 nMOS
  transient. Only the published-card load check failed. OpenVAF rejected the
  nMOS `EOTACC` value that compactc accepted (#154). A follow-up to the
  earlier transient result (#155) traced the different time steps ngspice
  accepted on a reduced deck. The currents met their bounds with two tighter
  step caps. [Matrix and device measurements](docs/bsimcmg.md) ·
  [Reduced transient](docs/bsimcmg-transient.md)
- **BSIM-CMG 111.2.1.** The unmodified model builds, and on 2026-12-31 its
  Jacobian check and its DC, AC, noise, transient and ring-oscillator
  comparisons with OpenVAF passed for both polarities at the shipped defaults
  (#202). No foundry card was run. [Checks and record](docs/bsimcmg111.md)
- **Other IHP SG13G2 devices.** The comparison covers VBIC 1.3, the R3_CMC
  resistor and the MOSVAR varactor (#137), plus two MoM capacitors (#172).
  With both compilers at their defaults, all 227 cases of the recorded run
  are within the written limits, including VBIC away from nominal temperature
  (#185). [PDK decks, results and reproduction
  commands](docs/pdk-comparisons/ihp-sg13g2.md)

### Batched evaluation

The opt-in `--experimental-batch` flag (#136, PR #167) adds a DC entry point
to the generated C. One call evaluates many instances of the same descriptor
using the existing scalar evaluator. The benchmark compares that call with
scalar OSDI calls on x86_64 and arm64. Which has higher throughput depends on
the fixture, batch size and host. The Rust SIMD backend in plan item 5
remains unimplemented. [Batch interface, benchmark and measured rates](compactc/README.md#experimental-batched-dc-evaluation)

## Now

The active model comparison is [#181](https://github.com/2AMLogic/compactc/issues/181).
It calls for compiling the same unmodified CMC `diode_cmc` model with
`compactc` and OpenVAF-Reloaded, then comparing forward and reverse DC, AC
junction capacitance, noise and switching transients in ngspice.

## Next

The tracker gives no ordered successor to #181. The primitive parity issue
[#14](https://github.com/2AMLogic/compactc/issues/14) is complete, and its
parent [#3](https://github.com/2AMLogic/compactc/issues/3) closed as
“not planned.”

## Later

The [README plan](README.md#the-plan) leaves work beyond the comparisons
above. No sequence has been set for these items.

- Plan item 3 includes numerical conditioning beyond `limexp`, such as
  smooth clamping. Correlated noise, table inputs from arrays or files, and
  the timing of noise derivatives also remain open.
- Plan item 4 names OSDI v0.4, and `compactc` emits OSDI v0.3. BSIM-CMG 111
  has been checked at its defaults only.
- Plan item 5 calls for a structure-of-arrays Rust SIMD backend. Its timing
  and the capsaicin/chronos interface remain undecided.

The [specification route](CONTRIBUTING.md#the-spec-route-for-copyleft-sources)
applies when an implementation needs behaviour documented only in a copyleft
source. The [specification directory](docs/specs/README.md) holds the format
for such a record.

## Blocked and waiting

The tracker lists no blocker for #181. The [merge-risk digest
(#15)](https://github.com/2AMLogic/compactc/issues/15) tracks pull requests.
Its December 28 entry concerned [PR #85](https://github.com/2AMLogic/compactc/pull/85),
which has since merged.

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

1. Is OSDI v0.4 still a target, and which external binary would serve as its
   oracle? Plan item 4 names v0.3/v0.4. The harness records an ngspice 47
   build that loads OpenVAF-Reloaded’s v0.4 output and an ngspice 42 build
   that refuses it. [Harness compatibility measurements](compactc-harness/README.md)
2. **Model scope (narrowed).** Work has already reached the long-channel EKV
   fixture, PSP103, BSIM-CMG 107 and 111 and VBIC. Do HICUM and MEXTRAM, named in the README’s motivation, also
   belong in the verification plan? [README](README.md#why-build-this)
3. What is the acceptance bar for ngspice parity? Plan item 4 says
   “verified bit-for-bit.” The primitive suite uses absolute bounds of
   1e-9 V and 1e-9 A. Which criterion governs, and does it differ for the
   larger models? [Primitive test criteria](compactc/tests/ngspice_primitives.rs)
4. **Batched backend (narrowed).** The C-generator experiment ran first.
   Issue #136 records an automatic choice under `--yolo`. When should the
   Rust backend start, and where will capsaicin and chronos agree on its
   interface? [Decision on the experiment](https://github.com/2AMLogic/compactc/issues/136#issuecomment-8197077540)
5. Where do noise derivatives (plan item 3) fit in the remaining model
   verification work?
