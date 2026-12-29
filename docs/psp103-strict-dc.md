# PSP103 in ngspice: the strict DC gate sweep and its stall

An opt-in check of the strict DC gate sweep of #143: a long-channel IHP
SG13G2 PMOS driven through the IHP `sg13_lv_pmos` subcircuit, with the PSP103
source compiled by `compactc` and by OpenVAF, in one ngspice. Under the
simulator options of the issue, the sweep reaches ngspice's transient
operating point fallback, which the OpenVAF library completes and the
`compactc` library does not. The check records that baseline with two
controls, and this document records what causes the stall. It is not part of
`cargo test`: the inputs are external downloads and neither they nor any
binary is committed. The broader PSP103 comparison is #135.

## Run it

Linux x86_64, with a Rust toolchain, a C compiler, `curl` and ngspice 47:

```sh
NGSPICE_BIN=/absolute/path/to/ngspice scripts/psp103-strict-dc.sh
```

The script downloads and hash-checks the inputs below, prints the hashes of
the OpenVAF, ngspice and test executables (the test executable contains the
`compactc` compiler), and runs `compactc/tests/psp103_strict_dc.rs`. Give
`NGSPICE_BIN` the ngspice executable itself rather than a wrapper script. The
strict sweeps are killed after `PSP103_STRICT_BOUND` seconds, 60 by default;
the issue's bound is 500, which a sweep that does not complete spends in full.

| Input | Source | SHA-256 |
|---|---|---|
| PSP103 source and its includes; `cornerMOSlv.lib` and the model files it reads | [IHP-Open-PDK `e73adb40`](https://github.com/IHP-GmbH/IHP-Open-PDK/tree/e73adb4045731ddec21634146d536380057f6a26/ihp-sg13g2/libs.tech); per file in [`scripts/psp103-strict-dc.sha256`](../scripts/psp103-strict-dc.sha256), each checked against the Git blob ID of that revision | per file |
| Reference compiler | [OpenVAF-Reloaded v24.0.2mob](https://github.com/OpenVAF/OpenVAF-Reloaded/releases/tag/v24.0.2mob), `openvaf-r-v24.0.2mob-linux-x86_64.tar.gz` | `b12b7b1726d103e18c2588c3a1f91f8475cf03df8a3bde14d919797d221e3110` |

ngspice 47 is built as in [`docs/bsimcmg.md`](bsimcmg.md#get-ngspice-47). The
PSP103 source carries its own notices; read them in the downloaded files.
OpenVAF is run as a black box ([`CONTRIBUTING.md`](../CONTRIBUTING.md)).

## The decks

Both libraries run the deck of the issue, with `WORK` the directory of the
PDK files:

```spice
.lib "WORK/pdk/ngspice/models/cornerMOSlv.lib" mos_tt
.options temp=27 tnom=27 reltol=1e-6 <abstol, vntol and gmin>
VD d 0 dc -1.2
VG g 0 dc 0
VS s 0 dc 0
VB b 0 dc 0.6
X1 d g s b sg13_lv_pmos w=10u l=10u
.dc VG 0 -1.2 -0.05
```

| Deck | `abstol`, `vntol`, `gmin` | Analysis |
|---|---|---|
| Strict sweep | `1e-15`, `1e-9`, `1e-15` | `.dc VG 0 -1.2 -0.05` |
| Relaxed sweep, the control | `1e-12`, `1e-6`, `1e-12` | `.dc VG 0 -1.2 -0.05` |
| Standalone strict op, the second control | `1e-15`, `1e-9`, `1e-15` | `.op` with `VG` at each of the 25 gate voltages |

All four branch currents, `i(vd)`, `i(vg)`, `i(vs)` and `i(vb)`, are saved.

## Pass rule

A sample passes iff `|compactc - openvaf| <= 1e-13 A + 1e-6 * |openvaf|`. The
limit is a constant of the test. A missing, misplaced or non-finite sample
fails. The test fails on:

- a relaxed sweep without 25 finite samples on either side, or a relaxed
  sample of the two libraries outside the limit;
- a strict OpenVAF sweep that does not complete under the bound, or whose
  samples disagree, where the standalone strict op of OpenVAF converges,
  with it;
- a standalone strict op where both libraries converge but disagree;
- a strict `compactc` sweep that completes but disagrees with the strict
  OpenVAF sweep or, where its standalone strict op converges, with it.

A standalone strict op that does not converge within `PSP103_OP_BOUND`
seconds, 10 by default, is reported by bias and library and does not fail the
test: it is the second control's finding. A strict `compactc` sweep that does
not complete under the bound is reported with ngspice's solver messages and
does not fail the test either: it is the recorded baseline, and the relaxed
sweep is the control that has to pass.

## Recorded run (2026-12-29)

### Identities and host

- compactc: `main` at `27fd69b` (the compiler is unchanged by the PR that
  adds this check), release build; `rustc 1.101.0 (4fe83d837 2026-12-22)`
- C compiler: `cc (Ubuntu 13.3.0-6ubuntu2~24.04.2) 13.3.0`, with the flags of
  `compactc/src/codegen/toolchain.rs`
- openvaf: openvaf-r-v24.0.2mob-linux-x86_64 (archive SHA-256
  `b12b7b1726d103e18c2588c3a1f91f8475cf03df8a3bde14d919797d221e3110`);
  `--version` says "OpenVAF-reloaded unknown"; SHA-256
  `ca1037be094cbfecb1249a1f220c9c390bc265015dd177ec27800ed365d6ef3a`
- ngspice: ngspice-47, "Compiled with KLU Direct Linear Solver", build dated
  Mon Dec 7 11:16:27 UTC 2026; SHA-256
  `b53a1e335ff21d2f323fcc433dc74e6d3f28f8e1004ed3525c8511c3cf784c9e`
- cpu: Intel(R) Xeon(R) Platinum 8488C, 16 CPUs visible, load average above 20
  throughout
- kernel: Linux 7.0.0-1021-aws
- `OMP_THREAD_LIMIT=1` for every ngspice run

The host was shared and heavily loaded, so every wall time below is a single
observation, not a benchmark.

### Compilation

| Compiler | Wall time (s) | Library (bytes) | Library SHA-256 |
|---|---|---|---|
| openvaf | 9.7 | 810448 | `994fccc96f6c5ab8dbba9cf8e1e11685a41c3b640b19ae07daad2702c888974e` |
| compactc | 167.6 | 6696240 | `b8f7e608a43fd57641c9b398bbda10e7f84332edbd7d19b1d8ae1badc720925d` |

The `compactc` time is the compiler, the C compilation included.

### The strict sweep: the baseline

| Library | Bound (s) | Elapsed (s) | ngspice analysis time (s) | Raw samples | Solver messages after the model cards |
|---|---|---|---|---|---|
| openvaf | 500 | 2.80 | 2.66 | 25 | dynamic gmin stepping failed; true gmin stepping failed; source stepping failed; transient op finished successfully; dynamic gmin stepping completed; dynamic gmin stepping failed; true gmin stepping failed; source stepping failed; transient op finished successfully |
| compactc | 500 | 500 (killed, exit 124) | - | 0 | dynamic gmin stepping failed; true gmin stepping failed; source stepping failed; transient op started |

The OpenVAF library needs the transient op twice, at the steps to Vg = -0.55 V
and Vg = -1.05 V; a sweep that stops at -0.50 V converges directly. The
`compactc` library enters the transient op at the step to Vg = -0.55 V, the
12th point, and never leaves it; killed there, ngspice writes a raw file of
its header alone. Both libraries fail the direct Newton iteration, dynamic
gmin stepping, true gmin stepping and source stepping at that step in the
same way.

### The relaxed sweep: the control

| Library | Elapsed (s) | ngspice analysis time (s) | Raw samples |
|---|---|---|---|
| openvaf | 0.20 | 0.0033 | 25 |
| compactc | 0.59 | 0.261 | 25 |

No fallback on either side. Over the 100 samples of the four currents the
largest `|compactc - openvaf|` is 6.78e-21 A, on `i(vd)` and `i(vs)` at Vg =
-1.10 V; `i(vg)` and `v(n.x1.nsg13_lv_pmos#GP)` are identical to the last
digit. The limit is 1e-13 A + 1e-6 of the reference, at least 1e-13 A.

The relaxed options are not neutral: against the strict sweep of the same
library, `gmin` of 1e-12 S adds 2.40e-12 A to `i(vb)` from Vg = -0.65 V on
and moves `i(vd)` by up to 1.80e-12 A, identically on both sides. So the
control compares the two libraries under one set of options, and the strict
sweep and the standalone strict op under the other; the two sets are not
compared with each other.

### The standalone strict op: the second control

| Library | Converged | Timed out (10 s) |
|---|---|---|
| openvaf | 24 of 25 | Vg = -1.05 V |
| compactc | 24 of 25 | Vg = -0.40 V |

23 biases converge on both sides and agree within the limit. Each library
hangs in the transient op at the bias where the other completes it: with the
OpenVAF library at Vg = -1.05 V the transient op does not finish in 15 s,
with the `compactc` library it finishes in 1.85 s; at Vg = -0.40 V the
`compactc` library does not finish and OpenVAF finishes in 0.26 s.

### What the test prints

With `PSP103_STRICT_BOUND=30`, the test passed in 341 s, 225 s of them the two
compilations: both fine relaxed sweeps, both relaxed sweeps of 25 samples with
a worst `|difference|` of 1.69e-21 A, the strict OpenVAF sweep of 25 samples
with the solver messages above, the standalone strict op with the timeouts
above and 23 biases on both sides, and the strict `compactc` sweep killed at
30 s after "dynamic gmin stepping failed; true gmin stepping failed; source
stepping failed; transient op started".

### Extra solver work or per-evaluation cost

A relaxed sweep of 10001 points from 0 to -0.50 V, which both libraries take
without a fallback, takes 15 to 29 us of ngspice analysis time per point with
OpenVAF and 1.1 to 2.3 ms with `compactc` over three runs on the loaded host:
a factor of 66 to 77. The trace of the `compactc` library counts 2284
evaluations for a 1001-point sweep, 0.86 ms each. So the `compactc` library
is slower per evaluation, and a sweep that completes still costs it 0.26 s.

The stall is not that. In 30 s of the strict `compactc` sweep, 49985
evaluations ran, 0.6 ms apart, every one at the same `abstime` of the
transient op and every one at the same node voltages: ngspice repeats the
Newton iteration of one operating point without the convergence test ever
passing. A transient op that completes, the standalone strict op at Vg =
-1.05 V with the `compactc` library, takes 2630 evaluations. The 500 s of the
baseline are about 8e5 evaluations of one time point, 300 times the work of
a completing sweep.

### The condition that prevents completion

The trace of the evaluations comes from the C `compactc` emits
(`compactc psp103.va --emit-c`) with a print of `info->abstime`,
`in->last_solve[5]` and `in->resist_residual[1]` at the end of `m0_eval`,
compiled with the flags of `codegen/toolchain.rs` and loaded by the same
deck. Node 5 is the model's internal gate node `GP`.

At the step to Vg = -0.55 V, consecutive Newton iterates hold two adjacent
doubles at `GP`:

| `v(GP)` (V) | `v(G) - v(GP)` (V) | gate current (A) |
|---|---|---|
| -0.54999999999899962 | -1.000311e-12 | -1.009975618026615e-10 |
| -0.54999999999899951 | -1.000422e-12 | -1.01008771298977e-10 |

The gate resistance of the instance is `RG_i` = 9.904 mΩ, so its conductance
`MULT * ggate` is 100.966 S. One ulp of `v(GP)`, 1.1e-16 V, is a step of
1.12e-14 A in the current through it, which is the current `i(vg)` of the
gate source, and the iteration alternates between the two rows: the voltage
change is below `vntol` and the current change is not below the current
bound of the convergence test, `abstol + reltol * |i(vg)|` = 1e-15 + 1.01e-16
= 1.1e-15 A. The same alternation appears in the direct iteration and in
dynamic gmin, true gmin and source stepping, which is why all four fail, and
again in the transient op, which never gives up.

The condition is `G * ulp(v) > abstol + reltol * |i|`: it is a property of
the deck and its options, not of either library. With the ngspice default
`abstol` of 1e-12 the bound is 1.0e-12 A and the sweep completes; with
`abstol` of 2e-14 it completes in 0.19 s, with 1e-14 in 4.7 s, and with
5e-15 it does not complete in 60 s.

### Why the libraries differ

The two libraries evaluate the same device to the last digit at this bias:
the relaxed sweep gives identical `i(vg)` and `v(GP)`, the other currents
within 6.8e-21 A; an AC analysis at Vg = -0.55 V gives complex terminal
currents within 3.7e-16 relative; a 10 ns transient agrees within 6.7e-18 A.
Whether the Newton iteration of ngspice's linear solve lands on two adjacent
doubles depends on the last bit of the matrix entries and of the right-hand
side, which differ between the libraries at the 1e-16 level. So the two
libraries fail at different gate voltages: the `compactc` library at the
step to -0.55 V of this sweep and at -0.40 V of the standalone op, the
OpenVAF library at -1.05 V of the standalone op. A compiler cannot remove
the alternation without changing the device; the options can, and the
relaxed sweep is the control that shows it.

## Reproduce the baseline without the test

With both libraries built from the same source and `WORK` as above, the deck
of the strict sweep and

```sh
OMP_THREAD_LIMIT=1 timeout 500s ngspice -n -b -r sweep.raw deck.cir
```

give the solver messages above on the console, the sample count in
`sweep.raw`, and exit status 124 for the `compactc` library. For the
standalone op, replace the sweep with `.op` and set `VG` to the bias.
