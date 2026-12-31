# compactc

A from-scratch, MIT-licensed Rust compiler for Verilog-A semiconductor compact device models, targeting both the Open Simulator Device Interface (OSDI) ABI and in-process batched SIMD evaluation kernels.

**Status: early development; `compactc` compiles two-terminal resistor,
capacitor and diode models and a four-terminal MOSFET to OSDI v0.3
libraries**, from the command line with `compactc model.va -o model.osdi`
([usage](compactc/README.md#command-line)). This repository holds
the plan, the clean-room MIT licence boundary and its CI gate, the `include`
stage of the preprocessor, the lexer and the parser for nature, discipline
and module declarations, for the analog functions and for the analog block
of a module (`compactc::syntax`), the semantic stage that resolves and
type-checks them
into a typed HIR with branch orientation (`compactc::sema`), the lowering of
contributions to static and charge expression DAGs and their analytical
differentiation into sparse node Jacobian stamps (`compactc::ad`), the code
generation of a module to standalone C that the host C compiler builds into
an OSDI v0.3 shared object (`compactc::codegen`), the OSDI v0.3 ABI
declarations with an in-process loader and evaluator (`compactc::osdi`), and
a black-box ngspice test harness
([`compactc-harness`](compactc-harness/README.md)).

## Why build this

Circuit simulation ([capsaicin](https://github.com/2AMLogic/capsaicin), ngspice) and multi-corner cell characterization ([chronos](https://github.com/2AMLogic/chronos)) depend on standard Verilog-A compact models (BSIM-CMG, PSP 103, VBIC, HICUM, MEXTRAM), while reproducible open-PDK setup ([pdks](https://github.com/2AMLogic/pdks)) needs portable native builds on both x86_64 and Linux/macOS arm64 with zero GPL compiler dependency. `compactc` compiles published compact-model equations directly to OSDI shared objects and vectorized evaluation kernels with analytical automatic-differentiation Jacobians.

## The plan

1. **Licence gate and black-box differential OSDI harness.** Enforce `cargo-deny`, copyleft notice checks, and spec-route PR isolation alongside an automated differential runner invoking external `ngspice`.
2. **Verilog-AMS analog subset front end.** Preprocessor (`\`include`, `\`define`, `\`ifdef`), lexer, parser, and semantic type-checker for disciplines, natures, parameters, internal nodes, and branch contributions (`I(a,b) <+ ...`, `ddt(...)`).
3. **Symbolic / automatic differentiation (`dI/dV`, `dQ/dV`, noise).** Exact derivative DAG construction with CSE, numerical conditioning guards (`limexp`, smooth clamping), and Stamp sparsity discovery.
4. **OSDI v0.3/v0.4 shared-library backend.** Portable C-ABI descriptor emission and native code generation verified bit-for-bit in `ngspice` on CMC standard models (nonlinear R/C/diode, EKV, PSP 103, BSIM-CMG 107/111).
5. **Batched SIMD Rust kernel backend.** Structure-of-arrays multi-instance device evaluation for [capsaicin](https://github.com/2AMLogic/capsaicin) and [chronos](https://github.com/2AMLogic/chronos).

## Correctness

Every module is tested against analytical / synthetic cases with known exact
answers and differentially checked against ngspice and OpenVAF run strictly as external black-box binaries — sharing zero
oracle source code. The opt-in PSP103 comparison on the IHP SG13G2
transistors, quasi-static and non-quasi-static, with its recorded runs, is in
[`docs/psp103-verification.md`](docs/psp103-verification.md).
The [strict DC sweep report](docs/psp103-strict-dc.md) explains why the gate
sweep of the IHP SG13G2 PMOS stalls in ngspice's transient operating point
fallback.

The [BSIM-CMG 107 comparisons](docs/bsimcmg.md) cover a standalone DC smoke
check, a ring oscillator, an in-process Jacobian check and a DC, AC, noise
and transient matrix. All 24 analysis cells passed, including the transient
with the adjusted ASAP7 nMOS card. Only the published-card load check failed.
OpenVAF rejected its `EOTACC` value and compactc accepted it.

The [BSIM-CMG 111.2.1 checks](docs/bsimcmg111.md) build the unmodified model,
check its Jacobian at 24 points and compare DC, AC, noise, transient and a
ring oscillator with the OpenVAF build for both polarities, at the shipped
defaults. The recorded run passed.

The [DIODE_CMC comparison](docs/diode-cmc.md) covers forward and reverse DC,
AC capacitance, noise and switching. Both cards passed all five checks at
27 °C and 85 °C.

## Licence

MIT. See [`LICENSE`](LICENSE) and [`CONTRIBUTING.md`](CONTRIBUTING.md).
