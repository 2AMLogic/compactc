# BSIM-CMG 107 comparisons with OpenVAF and the Jacobian check

An opt-in matrix that compiles the unmodified BSIM-CMG 107.0.0 source with
`compactc` and with OpenVAF, and runs both libraries on the same decks in one
ngspice. It covers DC, AC, noise and single-device transient, both
polarities, at the shipped defaults and with one public FinFET parameter set.
It is not part of `cargo test`: the inputs are external downloads and neither
they nor any binary is committed.

**Matrix result: FAIL.** OpenVAF rejects the published ASAP7 nMOS card. With
the adjusted card, the drain and source current differences exceed the
transient limit.
The [standalone DC sweep](#standalone-dc-smoke-check) and
[ring oscillator](#ring-oscillator) use default parameters at 27 °C. The
[Jacobian check](#jacobian) runs in-process with only the model download.
Its three subthreshold bias points have inconclusive entries (#161).

## Run it

Linux x86_64, with a Rust toolchain, a C compiler, `curl` and ngspice 47:

```sh
NGSPICE_BIN=/absolute/path/to/ngspice scripts/bsimcmg.sh
```

The script downloads and hash-checks the three inputs below, prints the hashes
of the OpenVAF, ngspice and test executables (the test executable contains the
`compactc` compiler), and runs `compactc/tests/bsimcmg.rs`, which prints one
report row per device, analysis and quantity. It exits non-zero while any cell
fails. Give `NGSPICE_BIN` the ngspice executable itself so the recorded hash
identifies the simulator.

Set `BSIMCMG_PRINT_DECKS=1` to print every matrix deck, including the
published-card check. To replay a deck, save its netlist to `deck.cir`,
replace `/path/to/bsimcmg.osdi` on the `pre_osdi` line with the path to
either compiled library, and run `"$NGSPICE_BIN" -n -b -r plot.raw deck.cir`.
The printed transient decks select ASCII and include `.option interp`, as
in the matrix run.

| Input | Source | SHA-256 |
|---|---|---|
| BSIM-CMG 107.0.0, with its includes | [CMC.jl](https://github.com/CedarEDA/CMC.jl) at `548cc7aec3fabcc6765b38eaa8ecef1b2630607a`, source archive | `7be9a1b7d7bff2c14d5391be4670ecd85cb5c266b55273c09d821055fcefc116` |
| Reference compiler | [OpenVAF-Reloaded v24.0.2mob](https://github.com/OpenVAF/OpenVAF-Reloaded/releases/tag/v24.0.2mob), `openvaf-r-v24.0.2mob-linux-x86_64.tar.gz` | `b12b7b1726d103e18c2588c3a1f91f8475cf03df8a3bde14d919797d221e3110` |
| ASAP7 TT model cards | [asap7_pdk_r1p7](https://github.com/The-OpenROAD-Project/asap7_pdk_r1p7) at `58d72c9d291e186a77468586ab0c43d8a21eda6a`, `models/hspice/7nm_TT_160803.pm` | `684708eec0f7d5960be1df6a045de811c8dd2d6b0e1ed7d0f805a3f697f262fc` |

The model carries its own UC Berkeley notice; read it in the downloaded
source. The ASAP7 cards are under the BSD 3-Clause licence, copyright 2020
Lawrence T. Clark, Vinay Vashishtha, or Arizona State University; the notice
is in the file. OpenVAF is run as a black box
([`CONTRIBUTING.md`](../CONTRIBUTING.md)).

## Get ngspice 47

The reference library is OSDI 0.4, which the ngspice 42 package of Ubuntu
24.04 refuses. Build ngspice 47 from the upstream release
[`ngspice-47.tar.gz`](https://sourceforge.net/projects/ngspice/files/ng-spice-rework/47/)
(SHA-256
`894e649651f1838a14095e5a5439e7d3aa63e87ede14d283173fda4fcdef675f`):

```sh
curl -fsSLO https://downloads.sourceforge.net/project/ngspice/ng-spice-rework/47/ngspice-47.tar.gz
echo "894e649651f1838a14095e5a5439e7d3aa63e87ede14d283173fda4fcdef675f  ngspice-47.tar.gz" | sha256sum -c -
tar -xzf ngspice-47.tar.gz
mkdir build && cd build
../ngspice-47/configure --prefix="$PWD/../inst" --enable-osdi --with-x=no --disable-debug
make -j2 && make install
```

The simulator is then `inst/bin/ngspice`. An executable built this way is not
reproducible bit for bit, so its hash is recorded by each run rather than
pinned here.

## Setup

Every matrix deck has `.temp 27` and
`.option reltol=1e-6 abstol=1e-15 vntol=1e-9 chgtol=1e-18`. Other options are
ngspice defaults. No initial condition is set: every analysis starts from the
DC operating point.

Geometry is whatever the model card or the model's defaults give; no instance
parameter is set.

| Device | `devtype` | Parameters |
|---|---|---|
| `default-n`, `default-p` | 1, 0 | shipped defaults |
| `asap7-n` | 1 | ASAP7 `nmos_rvt` without `level` and `version`, `eotacc` adjusted (below) |
| `asap7-p` | 0 | ASAP7 `pmos_rvt` without `level` and `version` |

The test rejects a card parameter that the model does not have.

Voltages are for n-type; p-type negates them. Each of `d`, `g`, `s` and `e`
has its own source, `s` and `e` at 0 V.

| Analysis | Stimulus | Grid | Points | Signals |
|---|---|---|---|---|
| `dc-gate` | `VD` 0.7 V | `VG` 0 to 0.8 V, step 0.05 V | 17 | `i(vd)`, `i(vg)`, `i(vs)`, `i(ve)` |
| `dc-drain` | `VG` 0.7 V | `VD` 0 to 0.8 V, step 0.05 V | 17 | the same |
| `ac-gate` | `VD` 0.7 V, `VG` 0.5 V with AC 1 V | 1 kHz to 100 GHz, 5 per decade | 41 | real and imaginary parts of the same |
| `ac-drain` | `VD` 0.7 V with AC 1 V, `VG` 0.5 V | the same | 41 | the same |
| `noise` | `v(d)` for source `VG` at 0.5 V; drain fed from 0.7 V through a noiseless 10 kΩ | 1 Hz to 10 GHz, 10 per decade | 101 | `onoise_spectrum`, `inoise_spectrum` |
| `tran` | `VD` 0.7 V, `VG` `pulse(0 0.7 100p 50p 50p 400p 1n)` | 0 to 1 ns, both on the 5 ps grid of `.option interp` | 201 | the four currents |

## Limits

A sample passes iff
`|compactc - openvaf| <= absolute + relative * |openvaf|`, real and imaginary
parts separately. A cell passes iff every sample does. The limits and grids
were committed before the matrix was first run.

| Quantity | Unit | Absolute | Relative |
|---|---|---|---|
| DC terminal current | A | 1e-15 | 1e-6 |
| AC terminal current per 1 V | A | 1e-15 | 1e-6 |
| Noise spectrum | V/√Hz | 1e-15 | 1e-6 |
| Transient terminal current | A | 1e-9 | 1e-4 |

A library that does not load, a run that aborts, a missing vector and a
non-finite sample all fail the cell. Both plots must have the declared
point count and match every declared sweep coordinate within a relative
tolerance of 1e-9. Each AC plot must contain complex samples.

## Results

Measured on 2026-12-29 with the command above on Linux x86_64 (Intel Xeon
Platinum 8488C), ngspice 47 built as above, C compiler GCC 13.3.0, against
OpenVAF-Reloaded v24.0.2mob. Each entry is the largest deviation divided by its
allowed bound over every quantity of the analysis; a cell passes at 1 or below.

The run was at compactc revision `9e8f65b`. SHA-256 of the executables:
`openvaf-r`
`ca1037be094cbfecb1249a1f220c9c390bc265015dd177ec27800ed365d6ef3a`, ngspice
`61d61098c605e6e5260d9f7d4502f504460015d56baea339dbf4bf57ddd276b3`, test
executable
`baaca4ede39d211b70cfafdebee892f91f3096a7dba7abfa09f71a952eb5f6fe`.

| Device | dc-gate | dc-drain | ac-gate | ac-drain | noise | tran |
|---|---|---|---|---|---|---|
| `default-n` | 1.0e-8 | 9.7e-10 | 4.4e-10 | 9.7e-10 | 1.4e-9 | 1.1e-4 |
| `default-p` | 7.0e-9 | 1.0e-9 | 8.6e-10 | 1.4e-9 | 1.3e-9 | 1.1e-2 |
| `asap7-n` | 8.9e-10 | 4.0e-10 | 2.6e-10 | 3.1e-10 | 5.1e-10 | **5.9 FAIL** |
| `asap7-p` | 1.0e-9 | 4.1e-10 | 6.0e-10 | 4.0e-10 | 1.5e-3 | 6.7e-3 |

Some quantities are zero or far below the absolute limit in both builds (for
example the default device's gate and body DC currents), so their pass says
only that neither build produces a current there. The report's
`max abs openvaf` column shows which.

### Failing: published ASAP7 nMOS card (#154)

The card sets `eotacc = 1e-10`, the closed lower bound of the model's
`EOTACC from [0.1n:inf)`. The compactc build runs; the OpenVAF build reports
`Parameter EOTACC is out of bounds!`. This is one failed cell, and the
reproducer is in #154. So that the other `asap7-n` cells can be measured, both
libraries get `eotacc=1.000000000000001e-10` in those decks. The pMOS card
(`eotacc = 3e-10`) is unchanged.

### Failing: `asap7-n` transient (#155)

| Quantity | Time | compactc | openvaf |
|---|---|---|---|
| `i(vd)` | 565 ps | -1.489036725e-5 A | -1.490450270e-5 A |
| `i(vs)` | 565 ps | 1.423363727e-5 A | 1.424790044e-5 A |

The two builds take different time steps under `chgtol=1e-18`. The smallest
failing deck found has one non-default parameter, `pvag=0`; it and the
comparison at default tolerances are in #155. The declared options were not
changed after seeing this.

## Standalone DC smoke check

```sh
NGSPICE_BIN=/absolute/path/to/ngspice scripts/bsimcmg-dc.sh
```

This runs the default-parameter gate sweep from #138 at 27 °C with the
source and body grounded. It downloads the model and OpenVAF and reports
its own result. The 17 drain-current samples per polarity use the DC limit
above and ngspice's default solver options. Setting `BSIMCMG_TEST` to a Cargo
integration target makes this command run that target's ignored tests instead.

| Polarity | `devtype` | `VD` | `.dc VG` |
|---|---|---|---|
| n | 1 | 0.7 | `0 0.8 0.05` |
| p | 0 | -0.7 | `0 -0.8 -0.05` |

## Ring oscillator

A circuit-level transient check: a nine-stage CMOS ring oscillator, run with
each library on the same ngspice.

```sh
NGSPICE_BIN=/absolute/path/to/ngspice scripts/bsimcmg-ring.sh
```

It uses the same model and OpenVAF downloads as the standalone DC check,
prints the hashes, and runs `compactc/tests/bsimcmg_ring.rs`.

### Circuit and solver settings

One function builds both decks; only the `pre_osdi` path differs.

- Nine inverters of one n-type (`devtype=1`) and one p-type (`devtype=0`)
  device, bulk tied to the source, default geometry and model parameters.
- `VDD` = 0.7 V, 1 fF from each stage output to ground, `.temp 27`.
- Startup: `.ic v(n1)=0`, applied to the operating point (no `uic`).
- `.tran 1e-12 6e-9` with `.option interp`; the 1 ps step is also the largest
  internal step. Other ngspice options keep their defaults, and the harness
  sets `OMP_THREAD_LIMIT=1` unless the caller sets it.

### Measurement and pass rules

- **Window:** 1.5 ns to 6 ns. The start-up before it is discarded.
- **Frequency:** the rising crossings of `v(n1)` through `VDD/2` in the window,
  each placed by linear interpolation; the frequency is the number of periods
  between the first and last crossing divided by the time they span.
- **Steady oscillation**, required of each build:
  - at least 5 full periods in the window;
  - every period within 0.5 % of the mean period;
  - every cycle reaching above 0.63 V and below 0.07 V (90 % and 10 % of
    `VDD`);
  - every peak-to-peak amplitude within 1 % of the mean amplitude;
  - no more than 1.005 mean periods after the last rising crossing.
- **Frequency limit:**
  `|f compactc - f openvaf| / f openvaf <= 1e-3`.

The command fails on a library that does not load, a run that aborts, stops
early or exceeds the harness's 600 s timeout, a non-finite sample, a build
that is not in steady oscillation, or a frequency difference above the limit.
A failure prints the deck. Wall time is printed but never fails the command.

### Record (2026-12-29)

| Build | Frequency | Periods, spread | Amplitude, spread | Simulator wall time, runs 1 and 2 |
|---|---|---|---|---|
| OpenVAF | 1.736655399 GHz | 7, 3.2e-5 | 0.718478 V, 6.0e-5 | 1.85 s, 0.98 s |
| compactc | 1.736655398 GHz | 7, 3.2e-5 | 0.718478 V, 6.0e-5 | 83.5 s, 79.2 s |

The relative frequency difference was 2.7e-10 in both runs: **pass**.

Wall time is for one whole run as the test sees it: the ngspice process,
including the library load and the ASCII raw file, plus the harness reading
that file. It does not include compiling the model. The host was heavily
loaded by other work (1-minute load average 34 to 46 on 16 logical CPUs), so
these times are not a benchmark. The gap between the builds is tracked in
#151.

| Item | Value |
|---|---|
| Command | `NGSPICE_BIN=/absolute/path/to/ngspice scripts/bsimcmg-ring.sh` |
| compactc revision | `8c8c92e` (compiler and harness sources identical to `27fd69b`) |
| C compiler | `cc (Ubuntu 13.3.0-6ubuntu2~24.04.2) 13.3.0` |
| OpenVAF | OpenVAF-Reloaded v24.0.2mob (`--version` prints `OpenVAF-reloaded unknown`), `openvaf-r` SHA-256 `ca1037be094cbfecb1249a1f220c9c390bc265015dd177ec27800ed365d6ef3a` |
| ngspice | 47, built by the [recipe above](#get-ngspice-47), executable SHA-256 `7e8ba9c5eb18766cb757c522305c99d5cb82c36ab408d2d7d743c157ddcbadb7` |
| Test executable (run 1) | SHA-256 `7187b8a1d17c2201a937cd9fd92bc7890dbd10438a5d29b1442816fd70511f1d` |
| Hardware | Intel Xeon Platinum 8488C, 16 logical CPUs, virtual machine, Linux x86_64 |

## EOTACC at its closed lower bound

BSIM-CMG 107.0.0 declares `EOTACC` in metres with `from [0.1n:inf)`.
The ASAP7 160803 typical-corner nMOS card sets `eotacc = 1e-010`.
[Model declaration](https://github.com/CedarEDA/CMC.jl/blob/548cc7aec3fabcc6765b38eaa8ecef1b2630607a/cmc_models/bsimcmg107/bsimcmg_body.include#L491) · [Published card](https://github.com/The-OpenROAD-Project/asap7_pdk_r1p7/blob/58d72c9d291e186a77468586ab0c43d8a21eda6a/models/hspice/7nm_TT_160803.pm#L35-L44)

With just `devtype=1 eotacc=1e-10` overridden, drain and gate at 0.7 V,
and source and bulk grounded, the unmodified model compiled by compactc
(`6f06284`) completes the operating point in ngspice 47. With the same model
compiled by OpenVAF-Reloaded v24.0.2mob, ngspice reports `EOTACC` out of
bounds during model setup. [Operating point and executable hashes](https://github.com/2AMLogic/compactc/issues/154)

To reproduce the difference with one parameter, save this as `bound.va`.

```verilog
`include "disciplines.vams"
module bound(a, b);
    inout a, b;
    electrical a, b;
    parameter real r = 1.0 from [0.1n:inf);
    analog I(a, b) <+ V(a, b) / r;
endmodule
```

Compile with `compactc bound.va -o compactc.osdi` and
`openvaf-r bound.va -o openvaf.osdi`. Save the deck below as `bound.cir`.
For each library, substitute its absolute path for `LIB.osdi` and run
`ngspice -n -b -r bound.raw bound.cir`.

```spice
Closed lower bound operating point
.control
pre_osdi LIB.osdi
.endc
.model m bound r=1e-10
N1 a 0 m
v1 a 0 1e-10
.op
.save i(v1)
.end
```

As a diagnostic control, change only `0.1n` to `1e-10` in `bound.va`,
recompile and repeat. The `.model` overrides give these results in ngspice 47.

| `r` override | compactc, `[0.1n:inf)` | OpenVAF, `[0.1n:inf)` | Both, `[1e-10:inf)` |
|---|---|---|---|
| `0.99e-10` | Out of bounds | Out of bounds | Out of bounds |
| `1e-10` | `i(v1) = -1 A` | Out of bounds | `i(v1) = -1 A` |
| `1.000000000000001e-10` | Accepted | Accepted | Accepted |

The `n` suffix scales a real literal by 10⁻⁹, so `0.1n` and `1e-10`
denote the same decimal value. The opening bracket includes the endpoint.
compactc folds the suffix into the decimal exponent before converting once
to binary64. [Verilog-AMS 2023 §2.6.2 and Table 2-1](https://www.accellera.org/images/downloads/standards/v-ams/VAMS-LRM-2023.pdf#page=28) · [§3.4.2 on parameter ranges](https://www.accellera.org/images/downloads/standards/v-ams/VAMS-LRM-2023.pdf#page=42)

To measure the literal itself, use `analog I(a, b) <+ 0.1n;`, remove the
`r` override and recompile both libraries. The magnitude of `i(v1)` in the
binary raw file was `0x1.b7cdfd9d7bdbbp-34` A with compactc and
`0x1.b7cdfd9d7bdbcp-34` A with OpenVAF, one binary64 step higher.
Multiplying separately rounded `0.1` and `1e-9` would give the OpenVAF
value. The black-box measurement leaves its internal calculation unknown.

When comparing BSIM-CMG results, record any change to the model spelling or
card value. For example, report a run with `eotacc=1.000000000000001e-10`
as a modified card alongside the result at the published `1e-010`.

## Single-device transient

The reduced `devtype=1 pvag=0` pulse test records the original drain-current
failure, the attempted steps where the two runs separate, and a comparison
at two internal step caps. [Experiment and reproducing command](bsimcmg-transient.md)

## Jacobian

The analytical Jacobian of the `compactc` build against finite differences of
its own residuals (`Device::check_jacobian_by_part`), for `dI/dV` and `dQ/dV`,
at ten bias points. It takes the same pinned model, a Rust toolchain, a C
compiler and `curl`:

```sh
scripts/bsimcmg-jacobian.sh
```

It runs `compactc/tests/bsimcmg_jacobian.rs`.

### Points

Temperature is 300.15 K. Every point sets `DEVTYPE` (1 n-type, 0 p-type),
`NRS=1`, `NRD=1` and `RSHS=1000`, that is 1 kOhm of source and drain diffusion
resistance, and leaves every other parameter at its default. The default
resistance is 1 mOhm, which would drive amperes at these `di` and `si` and put
1e3 S on their diagonal entries, hiding the channel from a relative bound.
Voltages are in V. The bias is prescribed, not a solved operating point. The
channel current is that printed by the command.

| Point | `DEVTYPE` | `d` | `g` | `s` | `e` | `di` | `si` | Channel current (A) | Inconclusive of 72 |
|---|---|---|---|---|---|---|---|---|---|
| n subthreshold forward | 1 | 0.7 | 0.05 | 0 | 0 | 0.699 | 0.001 | 1.103e-12 | **4** |
| n near-threshold forward | 1 | 0.7 | 0.35 | 0 | 0 | 0.698 | 0.002 | 4.204e-8 | 0 |
| n saturation forward | 1 | 0.8 | 0.8 | 0 | 0 | 0.78 | 0.02 | 3.240e-5 | 0 |
| n linear reverse | 1 | 0 | 0.8 | 0.05 | 0 | 0.004 | 0.046 | -1.081e-5 | 0 |
| n subthreshold reverse | 1 | 0.1 | 0.15 | 0.6 | -0.2 | 0.101 | 0.599 | -8.078e-13 | **4** |
| p subthreshold forward | 0 | -0.7 | -0.05 | 0 | 0 | -0.699 | -0.001 | -5.400e-12 | **4** |
| p near-threshold reverse | 0 | 0 | -0.35 | -0.7 | 0 | -0.002 | -0.698 | 1.906e-7 | 0 |
| p saturation forward | 0 | -0.8 | -0.8 | 0 | 0 | -0.78 | -0.02 | -3.946e-5 | 0 |
| p linear forward | 0 | -0.05 | -0.8 | 0 | 0 | -0.046 | -0.004 | -1.229e-5 | 0 |
| p saturation reverse | 0 | 0 | -0.6 | -0.6 | 0.2 | -0.01 | -0.59 | 1.295e-5 | 0 |

### Tolerances, step and pass rule

A comparison is bounded by `absolute + relative * max(|stamp|, |difference|)`.
The values are constants in the test, committed before its first run and not
changed since:

| Part | `absolute` | `relative` |
|---|---|---|
| `dI/dV` | 1e-15 S | 1e-6 |
| `dQ/dV` | 1e-24 F | 1e-6 |

The `dQ/dV` term is its own because the largest capacitance at these points is
below 1e-16 F: the 1e-15 of `dI/dV` would accept any value.

The step of a column is `cbrt(EPSILON) * max(|v|, 1)`, about 6.1e-6 V here,
with a second sample at half of it. A comparison that the rounding estimate
leaves undecided is repeated at 1024 times that step.

Each point reports checked, mismatch and inconclusive counts. The command
exits non-zero unless every point has a nonzero checked count, no mismatch and
no inconclusive entry.

### Record (2026-12-29)

**Does not pass.** No point has a mismatch and every `dQ/dV` comparison passes.
The three subthreshold points each have 4 inconclusive `dI/dV` entries in the
rows `di` and `si`. The residual noise there is comparable to the tolerance at
the fixed step; #161 has the measurements and blocks #140.

The first run, with the default 1 mOhm resistances and the same bias vectors,
had no mismatch but inconclusive entries at all ten points.

| Item | Value |
|---|---|
| Command | `scripts/bsimcmg-jacobian.sh` |
| compactc revision | `9891092` |
| Test executable | SHA-256 `85ce68cd8bb6f4462f2d0514f7214c9cb3663efc30be8a7471fa7f3713982766` |
| C compiler | `cc (Ubuntu 13.3.0-6ubuntu2~24.04.2) 13.3.0` |
| Hardware | Intel Xeon Platinum 8488C, 16 logical CPUs, virtual machine, Linux x86_64 |
