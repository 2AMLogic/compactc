# IHP SG13G2: VBIC 1.3, R3_CMC, MOSVAR and MoM capacitors compiled by compactc and by OpenVAF-Reloaded

Five models of the open IHP SG13G2 PDK, each compiled from the same
unmodified Verilog-A by `compactc` and by OpenVAF-Reloaded, run in one
ngspice build on the PDK's own cards, and compared. The comparison is the
opt-in test [`compactc/tests/pdk_sg13g2.rs`](../../compactc/tests/pdk_sg13g2.rs);
this page records its inputs, limits, cases and the results of a run; the
command at the end reproduces it. The PDK's two MoM capacitor models were
added later and have [their own section](#mom-capacitors-cap_cmomi-and-cap_cmomf)
with its own run and tool record. Numbers outside that section are from the
first run, made before the fix for #147 and before the change to the
transient load described there.

## Result

- **R3_CMC and MOSVAR agree to rounding.** Over 27 DC sweeps, three noise
  spectra and 45 AC cases, the largest relative difference between the two
  libraries is 3.7e-8 (a resistor current of 2.6e-17 A at zero bias, where
  the floor applies); everywhere else it is below 1e-8, and the varactor
  currents and capacitances agree to 4.2e-16.
- **VBIC 1.3 agrees to rounding once both builds take the same temperature
  mapping** (the *aligned* decks below): 1e-13 or better in DC, AC and the
  operating point, 1e-8 in the transients, 8.4e-10 in the noise spectrum.
  At 27 °C without self-heating the as-compiled libraries agree the same way.
- **As compiled with default settings, the VBIC libraries differ off the
  nominal temperature**, by up to 2.4e-3 in Ic with self-heating and 3.7 %
  in a switching transient at −40 °C. The cause is not the model code: the
  CMC macro file selects its compact-modeling definitions with
  `` `ifdef __VAMS_COMPACT_MODELING__ ``, which OpenVAF-Reloaded predefines
  and compactc does not, and refuses on the command line. Setting the
  override exponents the gate selects on the card removes the difference
  entirely. Filed as [#147](https://github.com/2AMLogic/compactc/issues/147)
  with a one-device reproducer; the as-compiled cases off temperature are
  reported and excused, the aligned ones are held to the limits.

## Inputs

| Input | Identity |
|---|---|
| PDK | `IHP-GmbH/IHP-Open-PDK` at `e73adb4045731ddec21634146d536380057f6a26`, files under `ihp-sg13g2/libs.tech/` |
| Reference compiler | OpenVAF-Reloaded `v24.0.2mob`, Linux x86_64 archive `openvaf-r-v24.0.2mob-linux-x86_64.tar.gz`, SHA-256 `b12b7b1726d103e18c2588c3a1f91f8475cf03df8a3bde14d919797d221e3110` |
| Candidate compiler | `compactc` at the commit of this page, debug build, default options (`-D fiveTerminal` for the five-terminal module only) |
| Simulator | `ngspice-47`, build of Mon Dec 7 11:16:27 UTC 2026, `OMP_THREAD_LIMIT=1` |

The test fetches 47 PDK files from `raw.githubusercontent.com` at the pinned
revision and checks each against a pinned SHA-256 before it is used; the
hashes are in the test's `FILES` table. The whole `ngspice/models` directory
is pinned because ngspice follows the includes of every section while it
scans a corner library, and stops on a missing one. Each library is loaded
and instantiated once before any case runs; ngspice exits 0 after refusing
a library, so the test reads its diagnostic instead
(`compactc-harness/README.md`). No PDK file or card is committed.

The four sources compile unmodified with both compilers. OpenVAF emits
OSDI 0.4 and compactc 0.3; ngspice-47 loads both. Build times and sizes of
the run (debug `compactc`, shared host, 8 vCPU):

| Source | Module | compactc | OpenVAF |
|---|---|---|---|
| `vbic_1p3.va` | `vbic13_4t` | 8.7 s, 600 992 B | 0.84 s, 171 160 B |
| `vbic_1p3.va`, `-D fiveTerminal` | `vbic13_5t` | 8.8 s, 600 992 B | 0.76 s, 171 168 B |
| `r3_cmc.va` | `r3_cmc` | 10.2 s, 730 512 B | 0.54 s, 139 696 B |
| `mosvar.va` | `mosvar` | 16.9 s, 1 160 288 B | 0.54 s, 111 832 B |

The 235 cases took 26 s of simulation.

## The decks

Every deck is the PDK's own subcircuit and corner section, run twice with
only the `pre_osdi` library changed. The test prints one rendered deck per
case family with the report.

- **VBIC, four terminals.** The PDK declares `npn13G2` for ngspice's
  built-in VBIC (`level = 9`, instantiated with `Q`). The test rewrites
  that subcircuit at run time: the instance becomes an `N` instance on
  `c b e s`, the model type becomes `vbic13_4t`, the built-in-only
  `level`, `vbe_max`, `vbc_max` and `vce_max` are dropped, the `Rt` dummy
  on the removed thermal node goes, and the instance's `dtemp` argument
  moves to the model card as `trise`. The `hbt_typ` parameters of
  `cornerHBT.lib` and `.param temper=27` complete the card. Instance
  settings are the PDK's own: `Nx=1`, `selft` 0 or 1 (self-heating: the
  card scales `rth` by it), `sw_nqs` 0 or 1 (excess phase: the card sets
  `td = sw_nqs*2.80E-13*(Nx*0.25)**0`, so on means `td` = 0.28 ps).
  A zero-resistance deck appends `re=0 rcx=0 rbx=0 rs=0` to the card; an
  aligned deck appends `xrcx=xrc xrci=xrc xrbp=xrc xrbx=xrb xrbi=xrb` with
  the card's own `xrc` and `xrb`.
- **VBIC, five terminals.** `npn13G2_5t` and `vbic13_5t`, same rewrite,
  thermal node `t` exposed.
- **Resistors.** `.lib cornerRES.lib res_typ` and `X1 1 2 bn <rsil|rppd|rhigh>
  w=<w> l=<l>`; the PDK card keeps `sw_et=0`.
- **Varactor.** `.lib cornerMOShv.lib mos_tt` and
  `X1 g1 w g2 bn sg13_hv_svaricap l=600e-9 w=3e-6`, the PDK card's `mosvar`
  model with `version = 1.3` resolved by the loaded library.

Solver settings: DC, AC and noise `.option reltol=1e-9 abstol=1e-15
vntol=1e-12`; transient `.option reltol=1e-8 abstol=1e-15 vntol=1e-12`.
Temperatures are −40, 27 and 125 °C, the ends of the range the HBT card is
valid for and its nominal temperature.

| Family | Circuit | Analysis | Compared |
|---|---|---|---|
| `gummel` | Vce 1.5 V, base swept | `.dc Vb 0.3 1.0 0.005` | `i(vc)`, `i(vb)`, current gain `|Ic|/|Ib|` where `|Ib|` ≥ 1e-10 A |
| `output` | Vbe 0.85 V, collector swept | `.dc Vc 0 2 0.02` | `i(vc)`, `i(vb)` |
| `ac` | Vce 1.5 V, Vbe 0.85 V with AC 1 V | `.ac dec 10 1e7 1e12` | `i(vc)`, `i(vb)`, and `fT`, the frequency where `|i(vc)/i(vb)|` falls through 1, by log-log interpolation |
| `noise` | 1.5 kΩ collector load, base 0.85 V with AC 1 V | `.noise v(c) Vb dec 10 1 1e9` | `onoise_spectrum` |
| `switch` | 1.5 kΩ collector load, 50 kΩ base resistor, 0 → 2.5 V pulse, 0.1 ns edges, 2 ns wide | `.tran 5p 5n` | `v(c)`, `i(vvcc)`, `v(bi)` |
| `thermal` | same, 10 µs pulse, 10 ns edges | `.tran 20n 20u` | `v(c)`, `i(vvcc)` |
| `thermal-node-5t` | Vbe 1.0 V, Vce 1.5 V, self-heating on | `.op` with the node free, and held at 50 K | `i(vc)`, `i(vb)`, `v(t)` (and `i(vt)`) |
| resistor DC | 0 Ω substrate contact, −2 to 2 V | `.dc V1 -2 2 0.1` | `i(v1)` |
| resistor noise | 1 mA through the device, `V1 out 0 1 ac 1` returning it | `.noise v(in) V1 dec 10 1 1e7` | `onoise_spectrum` |
| varactor | well and substrate grounded, both gates at Vg with AC 1 V | `.ac dec 1 1e6 1e8` | `i(vg1)`, `i(vg2)`, `i(vw)`, and `|imag i(vg1)|/(2 pi f)` at 1, 10 and 100 MHz |

The matrix: VBIC four terminals over {as compiled, aligned} × {−40, 27,
125 °C} × {self-heating off, on} × {PDK resistances, zero} × {excess phase
off, on} for `ac` and `switch`, the other families without the excess-phase
loop; the transients with the PDK resistances only (see below).
Resistors: three devices × three sizes (w, l = 0.5/0.5, 1/2, 2/10 µm) × three
temperatures, and noise at 27 °C and the default size. Varactor: 15 gate
voltages from −0.5 to 3 V × three temperatures.

## Limits, written before the run

A value is within its limit when `|compactc − OpenVAF|` is at most
`abs + rel·|OpenVAF|`; complex currents part by part, transient points on the
common output grid (`.option interp`), missing or non-finite values fail.

| Quantity | abs | rel | Why |
|---|---|---|---|
| terminal current, PDK resistances | 1e-15 A | 1e-6 | the `abstol` of the decks; 1e-4 of the smallest current held to its relative part |
| terminal current, zero resistances | 1e-11 A | 1e-6 | the model clamps a zero resistance at 1 mΩ; a current through 1e3 S picks up the node-voltage resolution (1e-15 V) as 1e-12 A, and the floor is ten times that |
| node voltage, thermal node | 1e-12 V | 1e-6 | the `vntol` of the decks |
| noise spectrum | 1e-16 V/√Hz | 1e-6 | far below the smallest spectrum compared |
| current gain | `gain·floor·(1/|Ic| + 1/|Ib|)` | 1e-6 | the gain inherits the current floor of its deck |
| `fT`, capacitance | 0 | 1e-6 | |

The rule near zero is the absolute part. The as-compiled VBIC decks at
−40 and 125 °C and those with self-heating are excused from these limits by
#147 and reported; every other case, including every aligned deck, must be
within them.

## Results

Largest relative deviation per quantity over the cases held to the limits.
The relative figure is the largest over all points; where it sits on a
reference near the floor, the absolute difference and the reference are
given.

| Model, family | Quantity | Largest relative | At |
|---|---|---|---|
| R3_CMC `rsil`, `rppd`, `rhigh`, DC | `i(v1)` | 1.0e-8, 3.1e-8, 3.7e-8 | 2.6e-17 A, 1.6e-18 A, 4.5e-19 A at V = 0 |
| R3_CMC noise | `onoise_spectrum` | 0 (`rsil`, `rppd`), 4.2e-16 (`rhigh`) | |
| MOSVAR | `i(vg1)`, `i(vg2)`, `i(vw)`, capacitance | 4.2e-16, 4.0e-16, 3.4e-16, 3.9e-16 | 1 MHz, Vg = −0.25 V, 27 °C |
| VBIC `gummel`, aligned | `i(vc)`, `i(vb)` | 5.5e-12 A, 1.6e-12 A absolute | zero resistances; below 1e-16 A absolute at every point with the PDK resistances (3e-5 relative at the 1e-12 A floor) |
| VBIC `output`, aligned | `i(vc)`, `i(vb)` | 6.7e-8, 2.0e-12 A absolute | −40 °C |
| VBIC `ac`, 27 °C, as compiled | `i(vc)`, `i(vb)`, `fT` | 9.4e-8, 5.7e-9, 5.9e-10 | fT = 310.8 GHz (`sw_nqs=0`), 333.6 GHz (`sw_nqs=1`), to 2.2e-15 in the aligned decks |
| VBIC `noise`, 27 °C, as compiled | `onoise_spectrum` | 8.4e-10 | 1 Hz, 8.4e-7 V/√Hz |
| VBIC `switch`, aligned | `v(c)`, `i(vvcc)`, `v(bi)` | 8.3e-11, 6.1e-6, 1.0e-7 | `i(vvcc)`: 2.9e-15 A on −8.9e-4 A at 3.28 ns, −40 °C |
| VBIC `thermal`, aligned | `v(c)`, `i(vvcc)` | 5.8e-11, 1.1e-5 | `i(vvcc)`: 6.0e-17 A on −5.7e-12 A at 10.2 µs, the device off |
| VBIC `thermal-node-5t`, aligned | `i(vc)`, `i(vb)`, `v(t)`, `i(vt)` | 3.2e-15, 4.4e-13, 0, 8.1e-15 | |

The current gain in the zero-resistance Gummel sweeps deviates by up to
1.1e-2 relative at Vbe 0.64 V, where `|Ib|` is 7.9e-11 A and a gain of 3009
is the ratio of two currents at the floor; with the PDK resistances the
largest deviation of the gain is 5.5e-8.

The excused cases, as compiled, show the size of #147: with the five-terminal
thermal node held 50 K above ambient, Ic differs by 7.4e-4 and Ib by 1.1e-3;
with the node free and self-heating on, the temperature rise is 84.35 K
against 84.15 K and Ic differs by 2.4e-3; a switching transient at −40 °C
differs by 31 mV at the collector at 3.4 ns (3.7 %) and by up to 35 % in
`i(vvcc)`; the AC sweep at −40 °C differs by 7.5 % in `i(vc)` at 794 GHz.
The aligned decks run the same circuits to the limits above.

## What the zero-resistance decks showed

- The model clamps a zero resistance at 1 mΩ (`Gcx = rcx_t > 1e-3 ?
  1/rcx_t : 1e3`, and the same for `re`, `rci`, `rbx`, `rbi`, `rbp`, `rs`),
  and the two libraries then agree only to about 5e-12 A in DC, the floor
  above. This is the same in both.
- With `rbp`, `rbi` or `rci` at zero as well, ngspice stops over part of the
  Gummel and output sweeps for one library or the other (`singular matrix`
  and `Transient op failed, timestep too small`), which is why the
  zero-resistance decks zero the other four.
- With the zero resistances, neither library has an operating point for the
  transient decks, so they run with the PDK resistances only.
- With the zero resistances and self-heating on, both libraries settle at
  Ic ≈ 48 mA and Vbe 1 V, a thermal runaway, where the as-compiled
  difference of #147 grows to tens of percent and the aligned decks still
  agree to 5e-12 A.
- A 0 Ω resistor between the base source and the device made `i(vb)`
  meaningless in both libraries (ngspice raises it to 1e-12 Ω and the
  current is the ratio of two node voltages at their resolution); the base
  is driven directly.

## Built-in models

- **VBIC, `level = 9`: left out.** The ngspice-47 manual (§7.3.4, "VBIC
  Model", and its parameter table) names no VBIC version, lists none of the
  additions that the header of `vbic_1p3.va` records for 1.3 (`avcx1`,
  `avcx2`, `bbk`, `ibk0`, `abk`, `tcrth`, `tcvef`, `tcver`), takes self-heating
  as the model parameter `selft` where 1.3 has the instance parameter
  `sw_et`, and has no `sw_noise`. The two are therefore not the same
  equations and the built-in is not a reference here. For orientation only,
  at Vbe 0.85 V and Vce 1.5 V both compiled libraries give Ic = 617.3 µA with
  the card's default self-heating on (617.35 µA compactc, 617.31 µA
  OpenVAF, the temperature rise 10.5 K) and 514.4 µA with it off; the issue
  records 617 µA for the built-in.
- **R3_CMC: left out.** ngspice-47 has no built-in R3_CMC; its manual
  (§3.3.5) makes the model available through OSDI only, and the PDK card
  fails to parse without the library.
- **MOSVAR: left out.** The ngspice-47 manual documents no MOSVAR model,
  and a `.model ... mosvar` capacitor card is rejected by the binary
  (`model type mismatch`); the PDK card names `mosvar` with `version = 1.3`
  for the OSDI library.

## MoM capacitors: `cap_cmomi` and `cap_cmomf`

The interdigitated capacitor `cap_cmomi` (series resistance, skin-effect and
series inductance branches, substrate shunt) and the fringe capacitor
`cap_cmomf` (a capacitance and a 1e-12 S leak), each in its unmodified PDK
subcircuit, `ngspice/models/cap_cmomi.lib` or `cap_cmomf.lib`. All 72 cases
are within the suite's current limit, 1e-15 A + 1e-6 relative, on both ports.

### Run

| Input | Identity |
|---|---|
| PDK | the revision above |
| `verilog-a/cap_cmomi/cap_cmomi.va` | SHA-256 `f8618465b9aa74d596983ded0e10780a9bccba3103b3a2daf58a44243ab5c210` |
| `verilog-a/cap_cmomf/cap_cmomf.va` | SHA-256 `f0f8c3c3c31a6b553c365f36ec04e6f1a5870d3ff06b6eba90ddefbc2f48cc6e` |
| Reference compiler | OpenVAF-Reloaded `v24.0.2mob`, the archive above |
| Candidate compiler | `compactc` at the commit of this section, debug build, default options; C compiler GCC 13.3.0, rustc 1.100.0 |
| Simulator | `ngspice-47`, build of Fri Nov 13 23:19:32 UTC 2026, `OMP_THREAD_LIMIT=1` |
| Host | Linux x86_64 |

Tool prerequisites: `curl`, `sha256sum`, `tar`, a C compiler and an ngspice
that loads OSDI 0.3 and 0.4. The 72 cases took 5 s of simulation.

```sh
COMPACTC_PDK_SG13G2=1 COMPACTC_PDK_ONLY=cmom NGSPICE_BIN=/path/to/ngspice \
  cargo test -p compactc --test pdk_sg13g2 -- --nocapture
```

### Decks

Matrix: {`cap_cmomi`, `cap_cmomf`} × four geometry and stack settings ×
{−40, 27, 125 °C} × {DC, AC, transient}.

| w, l (µm) | `mmin`–`mmax` | `feed` (`cap_cmomi` only) |
|---|---|---|
| 5, 5 | 1–5 | `double` |
| 30, 30 | 1–5 | `double` |
| 10, 60 | 3–5 | `double` |
| 20, 10 | 2–3 | `same` |

`MINUS` is held at 0.5 V, so that both ports carry a DC current. The wrapper
of `cap_cmomi` ties `SUB` to ground. Both port currents, `i(v1)` and `i(v2)`,
are compared, both parts in AC.

| Family | Drive on `PLUS` | Analysis | Solver settings |
|---|---|---|---|
| `dc` | voltage source | `.dc V1 -3 3 0.25` | the DC settings above |
| `ac` | 0 V, AC 1 V | `.ac dec 40 1e6 1e11` | the DC settings above |
| `tran` | `PULSE(0 1 100p 300p 300p 1n 3n)` behind 50 Ω | `.tran 0.5p 2n` with `.option interp` | `reltol=1e-5 abstol=1e-15 vntol=1e-12`, default (trapezoidal) integration |

The limit is the suite's limit for currents; no MoM-specific tolerance is
needed. The transient settings are MoM-specific. The 0.5 ps output step is
also ngspice's largest internal step, and `reltol=1e-5` leaves that limit,
not the truncation-error estimate, in charge of the steps, so that both
libraries solve on one time grid. At `reltol=1e-8`, the setting of the other
transient decks, the estimate is made of rounding noise at some settings, the
two builds take different steps, and the interpolated currents differ by up
to about 1e-8 A: a difference of time grids, not of the models. The source
resistance damps the ringing of the inductive branches. Each build's plot is
checked by itself: a DC, AC or noise sweep must have every point of the grid
its analysis declares, an AC plot must be complex, every transient must reach
its stop time (2 ns here) and every value must be finite. The two plots must
also be on one sweep grid. These checks apply to the whole suite.

### Resonance

With `feed=double`, two geometries resonate below 100 GHz. The test requires
`imag i(v1)` to be negative (capacitive; `i(v1)` is the port current negated)
at the first frequency and positive at the second, for each library by
itself. The values are the same from both and at all three temperatures (the
model has no temperature dependence).

| Geometry | Bracket (GHz) | `imag i(v1)` at the ends (A per V) | Estimate, linear interpolation |
|---|---|---|---|
| 30 × 30 µm, 1–5 | 42.17 – 44.67 | −0.6397, +0.1445 | 44.2 GHz |
| 10 × 60 µm, 3–5 | 37.58 – 39.81 | −0.0693, +0.1515 | 38.3 GHz |

The PDK's own note says that the two-sided series inductance has not been
validated against a measured resonance; this is agreement between compilers,
not with silicon. `cap_cmomf` is capacitive (`imag i(v1) < 0`) at all 201
frequencies on every geometry.

### Largest discrepancies

Largest absolute difference over both ports, all geometries and temperatures.

| Model | Analysis | Largest absolute difference | At |
|---|---|---|---|
| `cap_cmomi` | DC | 8.9e-16 A | on the 1.25e-12 A leak current, 5 × 5 µm, V = −1.25 V (8.9e-4 relative, held by the 1e-15 A floor) |
| `cap_cmomi` | AC | 0 | |
| `cap_cmomi` | transient | 1.05e-15 A | on 3.8 mA, 30 × 30 µm, 0.40 ns (the largest relative difference, 0.125, is on a current near zero) |
| `cap_cmomf` | DC, AC, transient | 0 | |

### The defect the transient found

`compactc`'s `load_spice_rhs_tran` scaled each charge derivative by `alpha`
(the reciprocal of the time step, times a constant) before adding it, mixed
with the conductances. The two terms of a branch charge nearly cancel, so at
a small step the right-hand side carried a rounding error of order
`alpha·C·v·ε`, above `abstol`, and ngspice stopped with `Timestep too small`.
With `cap_cmomi` behind 50 Ω, over output steps 0.2, 0.25, 0.4, 0.5, 0.7, 1, 2
and 5 ps × `reltol` 2e-7, 5e-7, 1e-6 and 2e-6 × the four geometries (with
`feed=double`, 27 °C), 32 of the 128 `compactc` runs stopped early and none
of the OpenVAF runs did; after the fix none of either does. The load now sums
the charge terms of a row and scales the sum once. A test without the PDK,
`the_transient_load_scales_the_sum_of_the_charge_terms_once` in
`compactc/tests/codegen.rs`, fails on the previous code.

## Reproduce

Needs `curl`, `sha256sum`, `tar` and an ngspice build that loads both OSDI
0.3 and 0.4 (ngspice 42 refuses 0.4). The first run downloads about 26 MB.

```sh
COMPACTC_PDK_SG13G2=1 NGSPICE_BIN=/path/to/ngspice \
  cargo test -p compactc --test pdk_sg13g2 -- --nocapture
```

`OPENVAF_BIN` names another OpenVAF binary instead of the pinned release;
`COMPACTC_OPENVAF_ARCHIVE` a copy of the pinned archive on disk;
`COMPACTC_PDK_CACHE` the download directory; `COMPACTC_PDK_ONLY=<text>`
runs the cases whose name contains `<text>`, for example
`COMPACTC_PDK_ONLY=thermal-node-5t` for the reproducer of #147 and
`COMPACTC_PDK_ONLY=cmom` for the MoM capacitors. The
report, with one deck per family and every case's widest deviations, goes
to the test's output.
