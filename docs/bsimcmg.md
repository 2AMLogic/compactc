# BSIM-CMG 107 comparisons with OpenVAF and the Jacobian check

An opt-in matrix that compiles the unmodified BSIM-CMG 107.0.0 source with
`compactc` and with OpenVAF, and runs both libraries on the same decks in one
ngspice. It covers DC, AC, noise and single-device transient, both
polarities, at the shipped defaults and with one public FinFET parameter set.
It is not part of `cargo test`: the inputs are external downloads and neither
they nor any binary is committed.

**All 24 analysis cells passed.** These include the transient with the adjusted
ASAP7 nMOS card. The separate load check failed because OpenVAF rejected the
published nMOS card, so the script reported an overall failure.
The [standalone DC sweep](#standalone-dc-smoke-check) and
[ring oscillator](#ring-oscillator) use default parameters at 27 °C. The
[Jacobian check](#jacobian) runs in-process with only the model download.
All ten qualification points and five default-resistance cases pass.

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

Measured on 2026-12-31 from a clean checkout of `main` at `6151d7f`, on
Linux x86_64 with an Intel Xeon Platinum 8488C (16 logical CPUs) and
GCC 13.3.0 (Ubuntu 13.3.0-6ubuntu2~24.04.2).

```sh
CARGO_TARGET_DIR="$PWD/target" \
SPICE_LIB_DIR=/opt/eda/ngspice-47/ngspice/share/ngspice \
NGSPICE_BIN=/opt/eda/ngspice-47/ngspice/bin/ngspice scripts/bsimcmg.sh
```

| Executable | SHA-256 |
|---|---|
| OpenVAF-Reloaded v24.0.2mob (`openvaf-r`) | `ca1037be094cbfecb1249a1f220c9c390bc265015dd177ec27800ed365d6ef3a` |
| ngspice 47 | `8b94cdad49b3cf0e3ff5ce20421ac44e9051e6aa4f1756d1d6144542ac3aaa3c` |
| `bsimcmg` release test executable containing compactc | `b021739214f93e8d538e1388bbd34e82917e60ec1d065896f2b1fe2d80e6756a` |

Each entry is the largest ratio of the reported `diff` to `allowed` over
all quantities in that cell, rounded to two significant figures. A cell
passes at 1 or below. All 120 quantity rows passed.

| Device | dc-gate | dc-drain | ac-gate | ac-drain | noise | tran |
|---|---|---|---|---|---|---|
| `default-n` | 1.0e-8 | 9.7e-10 | 4.4e-10 | 9.7e-10 | 1.4e-9 | 1.8e-5 |
| `default-p` | 7.0e-9 | 1.0e-9 | 8.6e-10 | 1.4e-9 | 1.3e-9 | 2.7e-7 |
| `asap7-n` | 8.9e-10 | 4.0e-10 | 2.6e-10 | 3.1e-10 | 5.1e-10 | 8.4e-12 |
| `asap7-p` | 1.0e-9 | 4.1e-10 | 6.0e-10 | 4.0e-10 | 1.5e-3 | 8.8e-12 |

Some quantities are zero or far below the absolute limit in both builds (for
example the default device's gate and body DC currents), so their pass says
only that neither build produces a current there. The report's
`max abs openvaf` column shows which.

### Oracle refusal on the published ASAP7 nMOS card (#154)

The card sets `eotacc = 1e-10`, the closed lower bound of the model's
`EOTACC from [0.1n:inf)`. The load check requires both builds to run.
The script reported the following results and exited with status 101.

```text
asap7-n published card: openvaf failed: Parameter EOTACC is out of bounds!; compactc ran: FAIL
overall: FAIL
```

All six `asap7-n` analyses in the table used `eotacc=1.000000000000001e-10`
in both libraries. The six `asap7-p` analyses used the published pMOS value
of `3e-10`. [Lower-bound reproducer](#eotacc-at-its-closed-lower-bound)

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
these times are not a benchmark. This record is from before the change in
[evaluation cost](#evaluation-cost-2026-12-29), which narrowed the gap.

| Item | Value |
|---|---|
| Command | `NGSPICE_BIN=/absolute/path/to/ngspice scripts/bsimcmg-ring.sh` |
| compactc revision | `8c8c92e` (compiler and harness sources identical to `27fd69b`) |
| C compiler | `cc (Ubuntu 13.3.0-6ubuntu2~24.04.2) 13.3.0` |
| OpenVAF | OpenVAF-Reloaded v24.0.2mob (`--version` prints `OpenVAF-reloaded unknown`), `openvaf-r` SHA-256 `ca1037be094cbfecb1249a1f220c9c390bc265015dd177ec27800ed365d6ef3a` |
| ngspice | 47, built by the [recipe above](#get-ngspice-47), executable SHA-256 `7e8ba9c5eb18766cb757c522305c99d5cb82c36ab408d2d7d743c157ddcbadb7` |
| Test executable (run 1) | SHA-256 `7187b8a1d17c2201a937cd9fd92bc7890dbd10438a5d29b1442816fd70511f1d` |
| Hardware | Intel Xeon Platinum 8488C, 16 logical CPUs, virtual machine, Linux x86_64 |

## Evaluation cost (2026-12-29)

With `compactc` at `e00ff11`, the library spent its time computing values on
demand. A value was computed in order only where no selection stood between
it and an output, so `if (c) x = f(x);` left everything before `x` to a
function per value, each with a flag saying whether it had run. In this model
that was 18717 of 19353 values. An instrumented copy of the generated C
counted 12326 calls of those functions and 7032 values computed by them in an
average evaluation.

The values that the residuals and the Jacobian read are now computed in order,
each under an `if` that states when it is read.

### Profile

```sh
compactc bsimcmg.va -o compactc.osdi
NGSPICE_BIN=/absolute/path/to/ngspice scripts/bsimcmg-profile.sh compactc.osdi
```

`bsimcmg.va` is the pinned source [above](#run-it). The script runs the ring
for 1 ns and samples the simulator's CPU time (`scripts/sampler.c`). The shares
are of all samples in the ngspice process.

| Part | `e00ff11` | With the values in order (`a580e04`) |
|---|---|---|
| Library: values computed on demand | 96.6 % | 44.4 % |
| Library: values computed in order | 0.6 % | 46.2 % |
| Library: `eval` itself and the rest | 0.3 % | 0.8 % |
| `libm` | 1.8 % | 6.5 % |
| ngspice, `libc`, `libgomp` | 0.6 % | 2.1 % |
| Matrix load time | 6.84 s | 2.18 s |
| Samples | 6855 | 2203 |

### Ring wall time

`scripts/bsimcmg-ring.sh`, the two revisions alternated on one host, 1-minute
load average 2.3 to 3.3:

| Build | Run 1 | Run 2 |
|---|---|---|
| OpenVAF, beside `e00ff11` | 0.489 s | 0.498 s |
| compactc `e00ff11` | 37.8 s | 38.7 s |
| OpenVAF, beside `a580e04` | 0.488 s | 0.482 s |
| compactc `a580e04` | 11.4 s | 11.1 s |

Both revisions gave 1.736655398 GHz, 2.7e-10 from OpenVAF.
`scripts/bsimcmg-dc.sh` at `a580e04` passed, with no difference from OpenVAF at
any of the 34 points.

Compiling the model, two alternated runs of each release build, took 32.4 s
and 35.5 s at `e00ff11` and 38.4 s and 45.2 s at `a580e04`. The library went
from 4.0 MB to 3.8 MB.

| Item | Value |
|---|---|
| Hardware | Intel Core Ultra 7 155H, 22 logical CPUs, Linux x86_64 |
| C compiler | `cc (Ubuntu 13.3.0-6ubuntu2~24.04.2) 13.3.0` |
| ngspice | 47, executable SHA-256 `e12148baf532d879d2e2053cecc5b498680bd4156a0dc3f69ce4f83e741e1314` |
| Reference compiler | OpenVAF-Reloaded v24.0.2mob, as above |

### What remained

At `a580e04`, `compactc` was still about 23 times slower than OpenVAF on this
ring. Close to half of the samples were still in values computed on demand,
because the guards of some values read one another. The next section removes
the largest such case.

## Conditions that depend on their own values (2026-12-30)

One value of this model is read under either of two conditions, and one of
those conditions depends on the value through the branch of the other. No
single place in an ordered evaluation is after both conditions and ahead of
every reader. The order broke the loop at a condition, which `eval` then
computed, with everything under it, by on-demand calls.

Such a value now has one entry for the alternatives whose conditions and
operands are already there, and later entries for the others. The same ring
at the base `da30340` and the change `2c64d98`, on one host:

### Profile

`scripts/bsimcmg-profile.sh`, the two libraries alternated:

| Part | Base, run 1 | Base, run 2 | Change, run 1 | Change, run 2 |
|---|---:|---:|---:|---:|
| Library: values computed on demand | 28.3 % | 30.5 % | 13.3 % | 14.4 % |
| Library: values computed in order | 56.1 % | 52.5 % | 68.6 % | 65.7 % |
| Library: `eval` itself and the rest | 1.4 % | 2.0 % | 1.9 % | 2.3 % |
| `libm` | 11.0 % | 10.4 % | 10.5 % | 12.4 % |
| Matrix load time | 1.693 s | 1.620 s | 0.921 s | 1.120 s |
| Samples | 1605 | 1573 | 932 | 1103 |

What is still computed on demand is mostly values that no ordered entry
covers, such as noise arguments, operating-point variables and values whose
guard is too large to keep.

### Ring wall time and checks

`scripts/bsimcmg-ring.sh`, alternated as base, change, in four rounds:

| Build | Run 1 | Run 2 | Run 3 | Run 4 |
|---|---:|---:|---:|---:|
| OpenVAF, beside base | 1.18 s | 0.79 s | 0.89 s | 0.79 s |
| compactc base | 15.4 s | 7.37 s | 7.16 s | 6.89 s |
| OpenVAF, beside change | 1.32 s | 0.87 s | 1.05 s | 1.10 s |
| compactc change | 10.4 s | 5.79 s | 7.90 s | 5.47 s |

The host was loaded by other work (1-minute load average 13 to 47 on 16
logical CPUs) and the process was limited to one CPU of time, so these wall
times vary too much to give a speed ratio. Every run passed, with a relative
frequency difference of 6.4e-11. `scripts/bsimcmg-dc.sh` at `2c64d98` passed
with no difference from OpenVAF at any of the 34 points.

### Compile time

`compactc bsimcmg.va -o compactc.osdi` with each already-built release
compiler, alternated:

| Build | Run 1 | Run 2 | Library size |
|---|---:|---:|---:|
| Base | 53.5 s | 52.9 s | 3458112 bytes |
| Change | 59.0 s | 54.9 s | 3430320 bytes |

| Item | Value |
|---|---|
| Hardware | Intel Xeon Platinum 8488C, 16 logical CPUs, virtual machine, Linux x86_64 |
| C compiler | `cc (Ubuntu 13.3.0-6ubuntu2~24.04.2) 13.3.0` |
| Rust compiler | `rustc 1.100.0 (0ef1bc386 2026-11-09)` |
| ngspice | 47, executable SHA-256 `e12148baf532d879d2e2053cecc5b498680bd4156a0dc3f69ce4f83e741e1314`, `OMP_THREAD_LIMIT=1` |
| Reference compiler | OpenVAF-Reloaded v24.0.2mob, `openvaf-r` SHA-256 `ca1037be094cbfecb1249a1f220c9c390bc265015dd177ec27800ed365d6ef3a` |
| `compactc` executables | base `3c0da1c107ff037574287ca1600ed5d62889f03dc478796f4f4dbad0a28fe5af`, change `992978b7b5dd0cd75410c9f2b788c1685893e09f4f5109480c751977c6f2c809` |

The commands, run from a checkout of each revision, with `NGSPICE_BIN` set:

```sh
cargo build --release -p compactc
target/release/compactc bsimcmg.va -o compactc.osdi
scripts/bsimcmg-profile.sh compactc.osdi
scripts/bsimcmg-ring.sh
scripts/bsimcmg-dc.sh
```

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

In the 2026-12-29 matrix at `9e8f65b`, the adjusted `asap7-n` transient
exceeded its drain and source current bounds at 565 ps (#155). The reduced
`devtype=1 pvag=0` pulse test recorded where ngspice selected different time
steps and how the currents compared at two tighter step caps.
[Experiment and reproducing command](bsimcmg-transient.md)

## Jacobian

The analytical Jacobian of the `compactc` build against finite differences of
its own residuals (`Device::check_jacobian_by_part`), for `dI/dV` and `dQ/dV`,
at ten qualification points and five default-resistance points. Run it with
the pinned model, a Rust toolchain, a C compiler and `curl`.

```sh
scripts/bsimcmg-jacobian.sh
```

It runs `compactc/tests/bsimcmg_jacobian.rs`.

### Points

Temperature is 300.15 K. Each qualification point sets `DEVTYPE` (1 n-type,
0 p-type), `NRS=1`, `NRD=1` and `RSHS=1000`, that is 1 kOhm of source and drain diffusion
resistance, and leaves every other parameter at its default. The default
resistance is 1 mOhm, which would drive amperes at these `di` and `si` and put
1e3 S on their diagonal entries, hiding the channel from a relative bound.
The table gives the prescribed voltages in V and the measured channel current.
The last column lists checked, mismatch and inconclusive counts.

| Point | `DEVTYPE` | `d` | `g` | `s` | `e` | `di` | `si` | Channel current (A) | Checked / mismatch / inconclusive |
|---|---|---|---|---|---|---|---|---|---|
| n subthreshold forward | 1 | 0.7 | 0.05 | 0 | 0 | 0.699 | 0.001 | 1.103e-12 | 72 / 0 / 0 |
| n near-threshold forward | 1 | 0.7 | 0.35 | 0 | 0 | 0.698 | 0.002 | 4.204e-8 | 72 / 0 / 0 |
| n saturation forward | 1 | 0.8 | 0.8 | 0 | 0 | 0.78 | 0.02 | 3.240e-5 | 72 / 0 / 0 |
| n linear reverse | 1 | 0 | 0.8 | 0.05 | 0 | 0.004 | 0.046 | -1.081e-5 | 72 / 0 / 0 |
| n subthreshold reverse | 1 | 0.1 | 0.15 | 0.6 | -0.2 | 0.101 | 0.599 | -8.078e-13 | 72 / 0 / 0 |
| p subthreshold forward | 0 | -0.7 | -0.05 | 0 | 0 | -0.699 | -0.001 | -5.400e-12 | 72 / 0 / 0 |
| p near-threshold reverse | 0 | 0 | -0.35 | -0.7 | 0 | -0.002 | -0.698 | 1.906e-7 | 72 / 0 / 0 |
| p saturation forward | 0 | -0.8 | -0.8 | 0 | 0 | -0.78 | -0.02 | -3.946e-5 | 72 / 0 / 0 |
| p linear forward | 0 | -0.05 | -0.8 | 0 | 0 | -0.046 | -0.004 | -1.229e-5 | 72 / 0 / 0 |
| p saturation reverse | 0 | 0 | -0.6 | -0.6 | 0.2 | -0.01 | -0.59 | 1.295e-5 | 72 / 0 / 0 |

The five regression points set only `DEVTYPE`, with the default 1 mΩ
resistances and zero voltage drop across each series resistor.

| Point | `DEVTYPE` | `d = di` | `g` | `s = si` | `e` | Checked / mismatch / inconclusive |
|---|---:|---:|---:|---:|---:|---:|
| n subthreshold forward | 1 | 0.7 | 0.05 | 0 | 0 | 72 / 0 / 0 |
| n subthreshold reverse | 1 | 0 | 0.05 | 0.7 | 0 | 72 / 0 / 0 |
| p subthreshold forward | 0 | -0.7 | -0.05 | 0 | 0 | 72 / 0 / 0 |
| n forward control | 1 | 0.7 | 0.4 | 0 | 0 | 72 / 0 / 0 |
| p forward control | 0 | -0.7 | -0.4 | 0 | 0 | 72 / 0 / 0 |

### Tolerances, step and pass rule

A comparison is bounded by `absolute + relative * max(|stamp|, |difference|)`.
The ten qualification points use the bounds below. The five default-resistance
points use `Tolerance::default()` for both parts (absolute 1e-15, relative
1e-6). Each run checks all 36 row/column pairs, including implicit zeros.

| Part | Absolute | Relative |
|---|---:|---:|
| `dI/dV` | 1e-15 S | 1e-6 |
| `dQ/dV` | 1e-24 F | 1e-6 |

The largest capacitance at the ten qualification points is below 1e-16 F,
which motivates their separate charge tolerance.

The initial outer step is `h₀ = cbrt(EPSILON) * max(|v|, 1)`, about 6.1e-6 V
here. The checker compares centered slopes at `h` and `h/2` and compares
the two extrapolated one-sided slopes. If the slopes agree but the rounding
of the stored residual alone leaves the result undecided, it retries at
`1024 h₀`.

If the slopes disagree, the checker samples three more voltages on each
side, spaced by `sqrt(EPSILON) * max(|v|, 1)`. Its estimate of residual
noise, `η`, is the greatest absolute departure of a midpoint from the line
through its two neighbours on the same side. An error of `η` per sample
can contribute up to `3η/h` to the centered slope gap and `16η/h` to the
one-sided gap. The checker doubles `h` only while that variation can
explain the excess over the bound or the error remains unresolved. Each
retry must satisfy the original slope agreement tests. For a pass,
`|fine − stamp|` plus residual roundoff and `2η/h` must fit inside the
declared bound. A resolved mismatch, nonfinite sample or unexplained gap
ends the comparison. The largest allowed step is `1024 h₀`.

### Jacobian results (2026-12-29)

**Pass.** The command exited zero with 1,080 comparisons. It requires
exactly 72 comparisons, zero mismatches and zero inconclusive entries per
point. At the baseline (`2670ea6`), it exited nonzero with four inconclusive
current entries at each subthreshold qualification point. An earlier run with
the ten qualification vectors and default 1 mΩ resistances found inconclusive
entries at all ten points.

The table shows the four previously inconclusive current entries. Each cell
gives `h/h₀` at the passing comparison and `|fine − stamp| / bound`. To
reproduce a cell, vary only its column voltage and read its row from
`Evaluation::residuals()`. Subtract the resistive residual at `v − h/2`
from that at `v + h/2` and divide by `h`. Read the stamp from the resistive
part of `Evaluation::jacobian()` at the unperturbed bias.

| Subthreshold point | (di, g) | (si, g) | (si, di) | (di, si) |
|---|---:|---:|---:|---:|
| Default n forward | 8 / .035 | 8 / .035 | 32 / .021 | 8 / .047 |
| Default n reverse | 8 / .035 | 8 / .035 | 8 / .156 | 32 / .021 |
| Default p forward | 8 / .078 | 8 / .078 | 16 / .303 | 8 / .283 |
| 1 kΩ n forward | 8 / .278 | 8 / .278 | 8 / .176 | 16 / .207 |
| 1 kΩ n reverse | 8 / .114 | 8 / .114 | 4 / .102 | 8 / .030 |
| 1 kΩ p forward | 16 / .097 | 16 / .097 | 8 / .012 | 8 / .071 |

For example, at default n forward, the `(di,g)` residual slope was
4.053795405e-11 S against a stamp of 4.053799024e-11 S. At default p
forward, `(si,di)` gave −8.134782718e-12 S against −8.134477697e-12 S.

| Item | Value |
|---|---|
| Command | `scripts/bsimcmg-jacobian.sh` |
| compactc revision | `4b1f478` |
| Test executable | SHA-256 `6493a15c687f3b65714d2e74ee4d11a59347e7b4f16f865ae5fbeea9c4a1e966` |
| C compiler | GCC 13.3.0, Ubuntu 24.04 |
| Hardware | Intel Xeon Platinum 8488C, 16 logical CPUs, Linux x86_64 |

### Source of the subthreshold variation

At the default gate and geometry settings, the channel-current equation
multiplies the source-to-drain inversion charge difference `dqi` by a
bias-dependent factor. The common gate and depletion terms cancel in that
difference, leaving `phid − phis`. At default n forward the two surface
potentials are −0.5068242821 and −0.5068242945 V. Their difference is only
1.2423e-8 V. A change of a few ulps in either surface potential is visible
in the current. [BSIM-CMG 107.0.0 charge difference](https://github.com/CedarEDA/CMC.jl/blob/548cc7aec3fabcc6765b38eaa8ecef1b2630607a/cmc_models/bsimcmg107/bsimcmg_body.include#L2990-L3000)
· [channel current](https://github.com/CedarEDA/CMC.jl/blob/548cc7aec3fabcc6765b38eaa8ecef1b2630607a/cmc_models/bsimcmg107/bsimcmg_body.include#L3243-L3252)

As a black-box control, ngspice 47 loaded the compactc OSDI 0.3 build and
the pinned OpenVAF-Reloaded OSDI 0.4 build separately. Both used the
unmodified source. The table gives the largest absolute second difference
`|(x[i+2] − x[i+1]) − (x[i+1] − x[i])|` over 40 DC gate samples spaced
1e-10 V apart. Here ngspice solves for `di` and `si` with default series
resistances. The signal is the device's intrinsic current `IDS`.

| Default device | compactc (A) | OpenVAF (A) |
|---|---:|---:|
| n forward | 5.12e-20 | 5.12e-20 |
| n reverse | 5.12e-20 | 5.12e-20 |
| p forward | 4.10e-20 | 4.61e-20 |

To reproduce, compile the pinned `bsimcmg.va` separately with
`compactc bsimcmg.va -o candidate.osdi` and
`openvaf-r bsimcmg.va -o reference.osdi`. Substitute each absolute
library path into this deck and run `ngspice -n -b sweep.cir`. The n reverse
case exchanges the drain and source voltages. For p forward, use
`devtype=0`, drain −0.7 V, and `dc VG -0.05 -0.0499999961 1e-10`.

```spice
Subthreshold gate sweep, n forward
.control
pre_osdi /absolute/path/to/candidate.osdi
set numdgt=17
set wr_singlescale
save @n1[ids]
dc VG 0.05 0.0500000039 1e-10
wrdata sweep.dat @n1[ids]
quit
.endc
.temp 27
VD d 0 0.7
VG g 0 0.05
VS s 0 0
.model m bsimcmg devtype=1
N1 d g s 0 m
.end
```

To trace the subtraction, copy the model directory to scratch space.
In its `bsimcmg_body.include`, prefix the two declarations starting with
`real phis,` and `real qia,` with `(* desc="trace" *)`. Recompile that
copy with compactc and append `@n1[phis] @n1[phid] @n1[dqi]` to both
`save` and `wrdata`. On every sample, subtracting the two recorded
potentials reproduced `dqi` exactly. With `K = IDS[0] / dqi[0]`, the
largest absolute second difference in `IDS − K * dqi` was 1.16e-26 A
or less for the n cases and 8.81e-26 A or less for p. Thus the fluctuations
in that model subtraction account for the observed current jitter in
compactc, and the independent compiler reproduces its scale.

The DC sweeps used the hardware and GCC above, OpenVAF-Reloaded
v24.0.2mob (executable SHA-256
`ca1037be094cbfecb1249a1f220c9c390bc265015dd177ec27800ed365d6ef3a`) and
ngspice 47 (executable SHA-256
`8b94cdad49b3cf0e3ff5ce20421ac44e9051e6aa4f1756d1d6144542ac3aaa3c`).
