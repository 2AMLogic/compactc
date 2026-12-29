# PSP103 on IHP SG13G2: compactc against OpenVAF

The unmodified `psp103.va` of the IHP SG13G2 PDK, compiled by compactc and by
OpenVAF (run as an external black box), then simulated on the same cases in the
same ngspice build. This compares two compilers. It does not check either
against silicon or against the PSP reference equations.

## Reproduce

```sh
scripts/psp103-compare.sh
```

Linux x86_64 with `curl`, `make`, a C/C++ compiler, `bison`, `flex` and
`cargo`. It works in `target/psp103/` (override with `PSP103_WORK`), exits
non-zero on any failure, and writes `report.md` and `report.json` (schema
`compactc.psp103-compare.v1`; at most 50 failures listed, all counted). The
ordinary `cargo test` skips the comparison and downloads nothing.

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
modulus of the complex difference for AC. Where both magnitudes are at most
`abs`, the point is excluded from the relative statistics. DC, AC and noise are
compared point by point on the same sweep; transient on the grid `0, h, ...,
800 h` (`.option interp`). A missing, misplaced or non-finite sample fails.

| Quantity | abs | rel |
|---|---|---|
| DC current | 1e-15 A | 1e-6 |
| AC current | 1e-15 A | 1e-6 |
| Output noise | 1e-20 V/√Hz | 1e-6 |
| Input-referred noise | 1e-12 V/√Hz | 1e-6 |
| Transient voltage | 1e-3 V | 1e-3 |
| Transient supply current | 1e-7 A | 1e-2 |

## Recorded run (2026-12-29)

**0 failures.** The text below is the run's `report.md`. The host was shared
and heavily loaded and the process was limited to one CPU, so the wall times
are single observations, not a benchmark. Library hashes can differ between
builds.

### Identities and host

- openvaf: openvaf-r-v24.0.2mob-linux-x86_64 (archive sha256 b12b7b1726d103e18c2588c3a1f91f8475cf03df8a3bde14d919797d221e3110); --version says "OpenVAF-reloaded unknown"; sha256 ca1037be094cbfecb1249a1f220c9c390bc265015dd177ec27800ed365d6ef3a
- compactc_sha256: 4fbbb53ddfe958287dfba27e342be86bf4e8c550dac927a8ea907389b381bc54
- cc: cc (Ubuntu 13.3.0-6ubuntu2~24.04.2) 13.3.0
- rustc: rustc 1.100.0 (0ef1bc386 2026-11-09)
- ngspice: ngspice-47 : Circuit level simulation program; configure --enable-osdi --with-x=no --with-readline=no --disable-openmp --disable-debug; sha256 d66ff33fca86d9f89ca574c467d1bb7813a61139d730f05067406366b0801b30
- cpu: Intel(R) Xeon(R) Platinum 8488C
- cpus_available: 1
- memory: 32306588 kB
- kernel: Linux 7.0.0-1021-aws
- load_average: 13.56 26.88 36.81 9/1815 3752136

### Compilation

| Compiler | Wall time (s) | Library (bytes) | Library sha256 |
|---|---|---|---|
| openvaf | 14.3 | 810448 | `994fccc96f6c5ab8dbba9cf8e1e11685a41c3b640b19ae07daad2702c888974e` |
| compactc | 111.2 | 6696176 | `64229f26a9f05008bc929dcbcfabb069c5219b527065675fc46b7582cc2c60b0` |

### Simulation wall time

Sum over runs, one ngspice process each, including model loading.

| Analysis | Runs per library | openvaf (s) | compactc (s) |
|---|---|---|---|
| ac | 216 | 25.4 | 26.0 |
| dc | 216 | 25.4 | 32.2 |
| noise | 72 | 8.7 | 8.8 |
| tran | 18 | 2.4 | 33.7 |

### Deviations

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

## Above-limit cases seen with tighter solver settings

The limits above were fixed before the matrix first ran and were not changed.
That first attempt used, for DC, AC and noise,
`abstol=1e-15 vntol=1e-9 gmin=1e-15` (transient: `abstol=1e-14 vntol=1e-7
chgtol=1e-17`). It reported above-limit DC samples on `sg13_lv_pmos`
W=10 µm, L=10 µm, and one timeout; it was stopped there, so it says nothing
about the rest of the matrix.

**Wrong samples in both libraries.** At -40 °C, Vd=-1.2 V, Vb=0,
`.dc VG 0 -1.2 -0.05` fails gmin and source stepping on its first point. At
Vg=-0.35 V the sweep then gives:

| Run | i(vd) (A) | i(vg) (A) |
|---|---|---|
| `.op`, either library | 3.030e-8 | 2.0e-12 |
| `.dc`, OpenVAF | 2.403e-8 | 3.3e-8 |
| `.dc`, compactc | 4.674e-9 | 1.3e-7 |

Neither sweep value matches the operating point. With `abstol=1e-12
vntol=1e-6 gmin=1e-12` there are no stepping failures and both sweeps give
`i(vd) = 3.030353687e-8`. So these samples are unconverged solutions that
ngspice accepted, not a difference in the model equations.

**Timeout with compactc only.** At 27 °C, Vb=+0.6 V, the same sweep finishes
in 1.4 s with the OpenVAF library and did not finish in 500 s with compactc's.
`.op` there agrees exactly. This difference is not explained and is tracked in
[#143](https://github.com/2AMLogic/compactc/issues/143), which has the
one-device deck.

The comparison does not inspect ngspice's convergence messages: a point where
both libraries were equally unconverged would pass.
