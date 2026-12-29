# PSP103 on IHP SG13G2: compactc against OpenVAF

The unmodified `psp103.va` of the IHP SG13G2 PDK, compiled by compactc and by
OpenVAF (run as an external black box), then simulated on the same cases in the
same ngspice build. This compares two compilers. It does not check either
against silicon or against the PSP reference equations.

## Reproduce

```sh
scripts/psp103-compare.sh
```

Linux x86_64 with `curl`, `flock`, `make`, a C/C++ compiler, `bison`, `flex`
and `cargo`. The script uses `target/psp103/` by default. For a different
location, set `PSP103_WORK` to a dedicated directory. On first use the
directory must be empty or absent. The script marks it for subsequent runs.
For an older, unmarked cache, choose a fresh directory.

The resolved work path must use only ASCII letters, digits, dots,
underscores, hyphens and slashes. ngspice splits library paths at whitespace
in its `pre_osdi` command.

The script exits non-zero on failure. The comparison writes `report.md` and
`report.json` (`compactc.psp103-compare.v2`). The Markdown shows up to 50
failures. JSON records every failure with its case and reason. The ordinary
`cargo test` skips the matrix and downloads nothing.

Each run copies only the PDK files in the manifest to a fresh directory and
verifies the copies. Both compilers read the staged Verilog-A source, and
ngspice reads the staged model libraries.

The ngspice cache entry is verified against a build stamp containing the
release archive hash, configure arguments and installed executable hash.
The script writes the stamp after a successful install and rebuilds ngspice
if the stamp is missing or differs from the current inputs or executable.
Set `CC` to select compactc's host C compiler. The report records the
selected program, its version and the flags compactc supplies.

| Input | Pin |
|---|---|
| PSP103 source, corner and model libraries | [IHP-Open-PDK `e73adb40`](https://github.com/IHP-GmbH/IHP-Open-PDK/tree/e73adb4045731ddec21634146d536380057f6a26/ihp-sg13g2/libs.tech); per-file SHA-256 in [`scripts/psp103.sha256`](../scripts/psp103.sha256) |
| OpenVAF | OpenVAF-Reloaded v24.0.2mob release archive, SHA-256 in the script |
| ngspice | 47, built by the script from the release tarball (SHA-256 in the script) |

## Matrix

Corner `mos_tt`; `-40`, `27` and `125` °C; `tnom=27`; `ng=1`, `m=1`,
`rfmode=0`. Source grounded; all voltages negated for PMOS. VDD is 1.2 V (lv)
or 3.3 V (hv). The sizes lie inside the ranges the PDK parameter files state.

| Device | W/L (µm) |
|---|---|
| `sg13_lv_nmos`, `sg13_lv_pmos` | 0.15/0.13, 1/0.13, 10/10 |
| `sg13_hv_nmos` | 0.3/0.45, 1/0.45, 10/10 |
| `sg13_hv_pmos` | 0.3/0.4, 1/0.4, 10/10 |

Per device, size and temperature (magnitudes):

| Analysis | Bias | Sweep |
|---|---|---|
| DC transfer | Vd = 0.05, VDD; Vb = 0, VDD/2 reverse | Vg 0 to VDD, 25 points |
| DC output | Vg = VDD/2, VDD; Vb = 0 | Vd 0 to VDD, 25 points |
| AC, 1 V on gate, then on drain | (Vd, Vg, Vb) = (VDD, VDD, 0), (0.05, VDD/2, 0), (VDD, VDD, VDD/2 reverse) | 1 kHz to 10 GHz, 3 per decade |
| Noise, input `VG` | (Vd, Vg) = (VDD, VDD), (VDD/2, VDD/3); Vb = 0 | 1 Hz to 1 GHz, 5 per decade |

DC and AC record all four terminal currents. Output noise is the drain supply
current through a noiseless 1 Ω transresistance.

Transient: an inverter for each voltage family at each size index and
temperature (18 cases), 1 fF load, input pulse with delay `0.1 T`, edges
`20 h`, width `0.4 T`, where `T = 800 h`. The step `h` is 5 ps (lv), 10 ps
(hv), 0.2 ns (lv 10/10) or 1 ns (hv 10/10).

Simulator options, otherwise ngspice defaults (SPARSE solver, trapezoidal):

- DC, AC, noise: `reltol=1e-6 abstol=1e-12 vntol=1e-6 gmin=1e-12`
- Transient: `reltol=1e-5 abstol=1e-12 vntol=1e-6 chgtol=1e-16`

## Pass rule

A sample passes iff `|compactc - openvaf| <= abs + rel * |openvaf|`, using the
modulus of the complex difference for AC. The table reports worst relative
deviation as `|compactc - openvaf| / max(|compactc|, |openvaf|)`. Points where
both magnitudes are at most `abs` are excluded from that statistic.

DC, AC and noise are compared point by point on the specified sweep.
Transient uses the grid `0, h, ..., 800 h` (`.option interp`). Each
simulator coordinate must match its expected value within `1e-9 * |x|` for a
nonzero coordinate `x` or `1e-15` in the axis units at zero. A missing,
misplaced or non-finite sample fails. A DC sweep also fails if ngspice reports
a failed stepping method or falls back to a transient operating point.

| Quantity | abs | rel |
|---|---|---|
| DC current | 1e-15 A | 1e-6 |
| AC current | 1e-15 A | 1e-6 |
| Output noise | 1e-20 V/√Hz | 1e-6 |
| Input-referred noise | 1e-12 V/√Hz | 1e-6 |
| Transient voltage | 1e-3 V | 1e-3 |
| Transient supply current | 1e-7 A | 1e-2 |

## Recorded run (2026-12-29)

**0 failures** in 90,486 sample comparisons across 522 cases per library.
The run used `CC=clang scripts/psp103-compare.sh` with the verified ngspice
cache. The wall times below are single observations from the shared host.
Library hashes can differ between builds.

### Identities and host

- openvaf: openvaf-r-v24.0.2mob-linux-x86_64 (archive sha256 b12b7b1726d103e18c2588c3a1f91f8475cf03df8a3bde14d919797d221e3110); --version says "OpenVAF-reloaded unknown"; sha256 ca1037be094cbfecb1249a1f220c9c390bc265015dd177ec27800ed365d6ef3a
- compactc_sha256: 33badefa01e26811a29411028397485151110695417f8eb4506aef38b82436c7
- cc: clang
- cc_version: Ubuntu clang version 18.1.3 (1ubuntu1)
- cc_flags: -std=c99 -O2 -fPIC -shared -ffp-contract=off -fmath-errno -lm
- rustc: rustc 1.99.0 (b940084d7 2026-09-28)
- ngspice: ngspice-47 : Circuit level simulation program; archive sha256 894e649651f1838a14095e5a5439e7d3aa63e87ede14d283173fda4fcdef675f; configure --enable-osdi --with-x=no --with-readline=no --disable-openmp --disable-debug; sha256 b2f0d66bfa0722cb01ba0364305b5a43de6d079c4b0e6741ace70bdc9f5e16c2
- cpu: Intel(R) Xeon(R) Platinum 8488C
- cpus_available: 16
- memory: 32306588 kB
- kernel: Linux 7.0.0-1021-aws
- load_average: 24.63 37.17 46.87 20/2310 860913

### Compilation

| Compiler | Wall time (s) | Library (bytes) | Library sha256 |
|---|---|---|---|
| openvaf | 12.3 | 810448 | `994fccc96f6c5ab8dbba9cf8e1e11685a41c3b640b19ae07daad2702c888974e` |
| compactc | 118.1 | 5968880 | `49235e0c23bad54b3059d3830175397d366bb88868f828b4a1b30c785a17a82c` |

### Simulation wall time

Sum over runs, one ngspice process each, including model loading.

| Analysis | Runs per library | openvaf (s) | compactc (s) |
|---|---|---|---|
| ac | 216 | 33.6 | 33.1 |
| dc | 216 | 34.4 | 41.1 |
| noise | 72 | 11.2 | 11.2 |
| tran | 18 | 3.2 | 34.4 |

### Deviations

Worst relative deviation divides the absolute difference by the larger magnitude. It excludes points where both magnitudes are at most the absolute limit.

| Quantity | Samples | Limit (abs, rel) | Above limit | Worst absolute | at | Worst relative | at |
|---|---|---|---|---|---|---|---|
| ac i(vb) | 4752 | 1e-15, 1e-6 | 0 | 3.60e-17 | sg13_lv_nmos W=10u L=10u T=125C ac on g Vd=1.2 Vg=1.2 Vb=0, f=1.0000e10 Hz | 6.87e-14 | sg13_hv_pmos W=0.3u L=0.4u T=27C ac on d Vd=-3.3 Vg=-3.3 Vb=1.65, f=1.0000e4 Hz |
| ac i(vd) | 4752 | 1e-15, 1e-6 | 0 | 4.64e-17 | sg13_hv_pmos W=10u L=10u T=27C ac on d Vd=-0.05 Vg=-1.65 Vb=0, f=1.0000e10 Hz | 7.53e-14 | sg13_hv_pmos W=10u L=10u T=-40C ac on d Vd=-3.3 Vg=-3.3 Vb=1.65, f=1.0000e3 Hz |
| ac i(vg) | 4752 | 1e-15, 1e-6 | 0 | 9.18e-17 | sg13_hv_pmos W=10u L=10u T=27C ac on d Vd=-0.05 Vg=-1.65 Vb=0, f=1.0000e10 Hz | 1.92e-14 | sg13_lv_nmos W=10u L=10u T=125C ac on d Vd=1.2 Vg=1.2 Vb=-0.6, f=1.0000e3 Hz |
| ac i(vs) | 4752 | 1e-15, 1e-6 | 0 | 4.59e-17 | sg13_hv_pmos W=10u L=10u T=27C ac on d Vd=-0.05 Vg=-1.65 Vb=0, f=1.0000e10 Hz | 2.48e-13 | sg13_hv_nmos W=10u L=10u T=125C ac on d Vd=3.3 Vg=3.3 Vb=-1.65, f=4.6416e8 Hz |
| dc i(vb) | 5400 | 1e-15, 1e-6 | 0 | 8.67e-18 | sg13_hv_nmos W=10u L=10u T=-40C transfer Vd=0.05 Vb=-1.65, VG=0.5500 V | 2.59e-6 | sg13_hv_nmos W=10u L=10u T=-40C transfer Vd=0.05 Vb=-1.65, VG=0.5500 V |
| dc i(vd) | 5400 | 1e-15, 1e-6 | 0 | 5.96e-18 | sg13_hv_nmos W=10u L=10u T=-40C transfer Vd=3.3 Vb=-1.65, VG=2.8875 V | 1.15e-9 | sg13_hv_nmos W=1u L=0.45u T=27C transfer Vd=3.3 Vb=-1.65, VG=0.4125 V |
| dc i(vg) | 5400 | 1e-15, 1e-6 | 0 | 3.23e-27 | sg13_lv_pmos W=10u L=10u T=27C transfer Vd=-1.2 Vb=0, VG=0.0000 V | 6.61e-16 | sg13_lv_nmos W=1u L=0.13u T=125C transfer Vd=1.2 Vb=0, VG=0.0000 V |
| dc i(vs) | 5400 | 1e-15, 1e-6 | 0 | 6.07e-18 | sg13_hv_nmos W=10u L=10u T=-40C transfer Vd=3.3 Vb=-1.65, VG=2.8875 V | 3.30e-8 | sg13_hv_nmos W=1u L=0.45u T=27C transfer Vd=3.3 Vb=-1.65, VG=0.4125 V |
| noise inoise_spectrum | 3312 | 1e-12, 1e-6 | 0 | 6.51e-19 | sg13_hv_pmos W=0.3u L=0.4u T=125C noise Vd=-3.3 Vg=-3.3 Vb=0, f=1.0000e0 Hz | 2.20e-15 | sg13_hv_pmos W=10u L=10u T=27C noise Vd=-3.3 Vg=-3.3 Vb=0, f=6.3096e8 Hz |
| noise onoise_spectrum | 3312 | 1e-20, 1e-6 | 0 | 1.32e-23 | sg13_lv_pmos W=1u L=0.13u T=27C noise Vd=-1.2 Vg=-1.2 Vb=0, f=1.0000e0 Hz | 3.58e-16 | sg13_hv_pmos W=10u L=10u T=27C noise Vd=-1.65 Vg=-1.0999999999999999 Vb=0, f=1.0000e9 Hz |
| tran i(vdd) | 14418 | 1e-7, 1e-2 | 0 | 4.33e-14 | inverter sg13_lv_nmos W=10u L=10u / sg13_lv_pmos W=10u L=10u T=125C Vdd=1.2, t=8.6000e-8 s | 4.54e-8 | inverter sg13_hv_nmos W=10u L=10u / sg13_hv_pmos W=10u L=10u T=125C Vdd=3.3, t=4.6300e-7 s |
| tran v(in) | 14418 | 1e-3, 1e-3 | 0 | 8.88e-15 | inverter sg13_hv_nmos W=10u L=10u / sg13_hv_pmos W=10u L=10u T=27C Vdd=3.3, t=4.2800e-7 s | 5.27e-14 | inverter sg13_hv_nmos W=10u L=10u / sg13_hv_pmos W=10u L=10u T=-40C Vdd=3.3, t=4.3900e-7 s |
| tran v(out) | 14418 | 1e-3, 1e-3 | 0 | 4.14e-11 | inverter sg13_hv_nmos W=10u L=10u / sg13_hv_pmos W=10u L=10u T=-40C Vdd=3.3, t=4.4100e-7 s | 1.89e-9 | inverter sg13_lv_nmos W=10u L=10u / sg13_lv_pmos W=10u L=10u T=125C Vdd=1.2, t=9.6000e-8 s |

### Failures: 0

## Above-limit cases seen with tighter solver settings

The limits above were fixed before the matrix first ran and were not changed.
That first attempt used, for DC, AC and noise,
`abstol=1e-15 vntol=1e-9 gmin=1e-15` (transient: `abstol=1e-14 vntol=1e-7
chgtol=1e-17`). It reported above-limit DC samples on `sg13_lv_pmos`
W=10 µm, L=10 µm, and one timeout; it was stopped there, so it says nothing
about the rest of the matrix.

**Wrong samples in both libraries.** At −40 °C, Vd = −1.2 V and Vb = 0,
the OpenVAF sweep through Vg = −0.30 V completes without a stepping failure.
Extending it to Vg = −0.35 V triggers failed gmin and source stepping and
transient operating-point fallback. The full `.dc VG 0 -1.2 -0.05` returns
25 rows and gives these values at Vg = −0.35 V:

| Run | i(vd) (A) | i(vg) (A) |
|---|---|---|
| `.op`, either library | 3.030e-8 | 2.0e-12 |
| `.dc`, OpenVAF | 2.403e-8 | 3.3e-8 |
| `.dc`, compactc | 4.674e-9 | 1.3e-7 |

Both sweep values disagree with their independent operating points.
With `abstol=1e-12 vntol=1e-6 gmin=1e-12`, both sweeps complete without a
stepping failure and give `i(vd) = 3.030353687e-8` at that bias.

**Timeout with compactc only.** At 27 °C, Vb=+0.6 V, the same sweep finishes
in 1.4 s with the OpenVAF library and did not finish in 500 s with compactc's.
At Vd = −1.2 V and Vg = −0.35 V under those same conditions, the independent
`.op` drain currents differed by 1.32e−23 A, within the DC tolerance.
[#143](https://github.com/2AMLogic/compactc/issues/143) tracks the unexplained
sweep timeout and includes the one-device deck.
