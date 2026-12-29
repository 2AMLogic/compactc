# BSIM-CMG 107: comparisons with OpenVAF and the Jacobian check

An opt-in check that the unmodified BSIM-CMG 107.0.0 source, compiled by
`compactc` and by OpenVAF, gives the same default-parameter DC gate sweep in
one ngspice. It is not part of `cargo test`: the inputs are external
downloads and neither they nor any binary is committed.

The DC check and the [ring oscillator](#ring-oscillator) both use default
model parameters and 27 °C. AC, noise, single-device transient, other
parameter sets are tracked in #139. The [Jacobian check](#jacobian) is
in-process and needs neither ngspice nor OpenVAF; it does not pass yet (#161).

## Run it

Linux x86_64, with a Rust toolchain, a C compiler, `curl` and ngspice 47:

```sh
NGSPICE_BIN=/absolute/path/to/ngspice scripts/bsimcmg-dc.sh
```

The script downloads and hash-checks the two inputs below, prints the hashes
of the OpenVAF, ngspice and test executables (the test executable contains the
`compactc` compiler), and runs `compactc/tests/bsimcmg.rs`. Give
`NGSPICE_BIN` the ngspice executable itself rather than a wrapper script, so
that the recorded hash identifies the simulator.

| Input | Source | SHA-256 |
|---|---|---|
| BSIM-CMG 107.0.0, with its includes | [CMC.jl](https://github.com/CedarEDA/CMC.jl) at `548cc7aec3fabcc6765b38eaa8ecef1b2630607a`, source archive | `7be9a1b7d7bff2c14d5391be4670ecd85cb5c266b55273c09d821055fcefc116` |
| Reference compiler | [OpenVAF-Reloaded v24.0.2mob](https://github.com/OpenVAF/OpenVAF-Reloaded/releases/tag/v24.0.2mob), `openvaf-r-v24.0.2mob-linux-x86_64.tar.gz` | `b12b7b1726d103e18c2588c3a1f91f8475cf03df8a3bde14d919797d221e3110` |

The model carries its own UC Berkeley notice; read it in the downloaded
source. OpenVAF is run as a black box ([`CONTRIBUTING.md`](../CONTRIBUTING.md)).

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

## Cases and limits

Both libraries run these two decks, with `VG` swept in 17 points:

| Polarity | `devtype` | `VD` | `.dc VG` |
|---|---|---|---|
| n | 1 | 0.7 | `0 0.8 0.05` |
| p | 0 | -0.7 | `0 -0.8 -0.05` |

The command fails on a library that does not load, a run that aborts, a sweep
without 17 points or with a non-finite sample, and on any point where

```text
|i(vd) compactc - i(vd) openvaf| > 1e-15 A + 1e-6 * |i(vd) openvaf|
```

The limits are constants in the test. It prints the worst deviation of each
polarity.

## Ring oscillator

A circuit-level transient check: a nine-stage CMOS ring oscillator, run with
each library on the same ngspice.

```sh
NGSPICE_BIN=/absolute/path/to/ngspice scripts/bsimcmg-ring.sh
```

It takes the same downloads and prints the same hashes as the DC command, and
runs `compactc/tests/bsimcmg_ring.rs`.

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

### What remains

`compactc` is still about 23 times slower than OpenVAF on this ring. Close to
half of the samples are still in values computed on demand: the guards of some
values read one another, so no one order has every condition before its use,
and whatever is not yet there is computed by calls.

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
