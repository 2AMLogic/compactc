# BSIM-CMG 107 in ngspice: comparisons with OpenVAF

An opt-in check that the unmodified BSIM-CMG 107.0.0 source, compiled by
`compactc` and by OpenVAF, gives the same default-parameter DC gate sweep in
one ngspice. It is not part of `cargo test`: the inputs are external
downloads and neither they nor any binary is committed.

The DC check and the [ring oscillator](#ring-oscillator) both use default
model parameters and 27 °C. AC, noise, single-device transient, other
parameter sets and the Jacobian qualification are tracked in #139 and #140.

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

## Single-device transient

The reduced `devtype=1 pvag=0` pulse test records the original drain-current
failure, the attempted steps where the two runs separate, and a comparison
at two internal step caps. [Experiment and reproducing command](bsimcmg-transient.md)
