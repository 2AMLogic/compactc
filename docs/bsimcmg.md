# BSIM-CMG 107 in ngspice: compactc against OpenVAF

An opt-in matrix that compiles the unmodified BSIM-CMG 107.0.0 source with
`compactc` and with OpenVAF, and runs both libraries on the same decks in one
ngspice. It covers DC, AC, noise and single-device transient, both
polarities, at the shipped defaults and with one public FinFET parameter set.
It is not part of `cargo test`: the inputs are external downloads and neither
they nor any binary is committed.

**Overall result: FAIL.** Two cells fail (below), so no parity claim is made.
The limits apply to this experiment only. A [ring oscillator](#ring-oscillator)
comparison is separate; the Jacobian qualification is tracked in #140.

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
above and ngspice's default solver options.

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
