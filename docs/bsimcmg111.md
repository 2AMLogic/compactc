# BSIM-CMG 111.2.1: build, Jacobian and comparisons with OpenVAF

An opt-in run that compiles the unmodified BSIM-CMG 111.2.1 source with
`compactc`, checks the library's analytical Jacobian against finite
differences, and compares it in ngspice with the OpenVAF build of the same
source. It is not part of `cargo test`: the inputs are external downloads and
neither they nor any binary is committed. Only the shipped defaults and the
parameter changes listed below are covered; no foundry model card is.

**The run recorded below passed.** `compactc` needed no change to build the
model or to pass these checks. BSIM-CMG 107 is covered separately in
[`bsimcmg.md`](bsimcmg.md).

## Run it

Linux x86_64, with a Rust toolchain, a C compiler, `curl` and ngspice 47:

```sh
NGSPICE_BIN=/absolute/path/to/ngspice scripts/bsimcmg111.sh
```

The script downloads the release archive and OpenVAF-Reloaded, extracts the
eight model sources, and verifies each against
[`scripts/bsimcmg111.sha256`](../scripts/bsimcmg111.sha256) before anything is
compiled. A mismatch stops the run. It then runs
`compactc/tests/bsimcmg111.rs` in the release profile, which exits non-zero if
any required case fails or is missing. `BSIMCMG_PRINT_DECKS=1` prints the
matrix decks.

The build check runs the `compactc` executable and requires exit status 0 and
no output at all, so that a warning fails it. The library is OSDI v0.3.

## Inputs and record

| Input | Source | SHA-256 |
|---|---|---|
| BSIM-CMG 111.2.1 release | <https://www.bsim.berkeley.edu/BSIMCMG/BSIM-CMG_111.2.1_06062022.tar.gz> | `39f9ab340b24e51d56488b64b5d689314e0583d111a7c1c297ca0db2e013e266` |
| OpenVAF-Reloaded v24.0.2mob, Linux x86_64 archive | [GitHub release](https://github.com/OpenVAF/OpenVAF-Reloaded/releases/tag/v24.0.2mob) | `b12b7b1726d103e18c2588c3a1f91f8475cf03df8a3bde14d919797d221e3110` |

The eight model files, all under `code/` in the release:

| File | SHA-256 |
|---|---|
| `bsimcmg.va` | `d090ecea4fae4ee61346f2394181bd521d25767aedd5b22702540274a20349b2` |
| `bsimcmg_macros.include` | `99932b19ad387b93f1da4d3dbae0f760adbada96c2099138e759dcabbab4c7ad` |
| `bsimcmg_parameters.include` | `33eed6409965c9584f7362bc4e64c9f54a10fff513bc78f43c10741310350697` |
| `bsimcmg_variables.include` | `a686d7b0213b3f978d9077358bcaa801a6a1e50e38d80aaa5529853758947385` |
| `bsimcmg_body.include` | `dab813cdba774b6f2d3a5c5013e918c599202fb71e6fd4c13fcaaa5d17190d3d` |
| `bsimcmg_initialization.include` | `b2972d0a41b5120365a5bf465c5725abaa84b6b93f50b6c18ea2ee684fd33433` |
| `bsimcmg_checking.include` | `65f6d187f84b541639d1c0c8dd112553633bfa8f0d06a44352d48d5461e8f978` |
| `bsimcmg_noise.include` | `6cba02abc7bc3be43d620f67c532e0ab9b61ee1bf710f6ec2b97657566ba9664` |

Recorded on 2026-12-31 with `compactc` at commit `25f7257`:

| Item | Value |
|---|---|
| ngspice | 47 (build dated 2026-12-07), executable SHA-256 `b53a1e335ff21d2f323fcc433dc74e6d3f28f8e1004ed3525c8511c3cf784c9e` |
| `openvaf-r` executable (prints its version as `unknown`) | SHA-256 `ca1037be094cbfecb1249a1f220c9c390bc265015dd177ec27800ed365d6ef3a` |
| Test executable, which holds the matrix and Jacobian code | SHA-256 `82d09cc76846cb9b9384ab55493df636019788133d0ac98c164050dfcb275a9d` |
| C compiler | `cc` (Ubuntu 13.3.0-6ubuntu2~24.04.2) 13.3.0 |
| Hardware | Intel Xeon Platinum 8488C, 16 logical CPUs, Linux x86_64 |

## Jacobian

In-process, at 300.15 K, with `Device::check_jacobian_by_part`: every
`dI/dV` and `dQ/dV` entry over the device's unknowns, including entries that
must be zero. An entry passes if
`|analytical - finite difference| <= abs + 1e-6 * |value|`. A mismatch, a
missing entry, or an inconclusive one (non-finite, or not resolved by the
differences) fails, as does a checked count below `2 n²`.

| Bound | `abs` | Why |
|---|---|---|
| `dI/dV`, off and near threshold | 1e-15 S | The bound of the 107 check. |
| `dI/dV`, on | 1e-14 S | A 3e-5 A residual rounds at about 7e-21 A, which over a difference step of about 6e-6 V is about 1e-15 S. |
| `dQ/dV` | 1e-24 F | The capacitances are of order 1e-17 F. |

The on-state bound was not fixed in advance. An exploratory run at 1e-15 S
left one entry per polarity inconclusive with gate current enabled
(`dI_s/dV_e`, analytical values 5.3e-16 and 8.0e-16 S, no mismatch).

Bias: `|Vds|` = 0.7 V, source and bulk at 0, the thermal node at 0. With
`RDSMOD = 1` the internal nodes `di` and `si` are 2 mV inside their terminals.
`|Vgs|` is 0 (off), 0.4 V n / 0.35 V p (near threshold) and 0.8 V (on), with
the sign of the polarity. The test also requires the drain current to rise by
more than 100 times from off to near threshold and more than 10 times again
to on.

Drain current in A at off / near threshold / on:

| Setting (besides `TYPE` = ±1) | Entries per point | n | p |
|---|---|---|---|
| defaults | 72 | 2.1e-13 / 2.1e-7 / 2.8e-5 | 1.0e-12 / 1.8e-7 / 3.4e-5 |
| geometry: `L=20n TFIN=12n NFIN=4` | 72 | 5.5e-12 / 2.2e-6 / 1.3e-4 | 2.4e-11 / 1.9e-6 / 1.5e-4 |
| series resistance: `RDSMOD=1` | 128 | 2.1e-13 / 2.1e-7 / 3.8e-5 | 1.0e-12 / 1.8e-7 / 4.8e-5 |
| gate current: `IGCMOD=1 IGBMOD=1` | 72 | 2.1e-13 / 2.1e-7 / 2.8e-5 | 1.0e-12 / 1.8e-7 / 3.4e-5 |

All 24 points had 0 mismatches and 0 inconclusive entries. The check reports
values only for failing entries, so no worst passing discrepancy is recorded.

## ngspice comparisons

Both libraries get identical decks, run by the same ngspice executable, at
27 °C with `reltol=1e-6 abstol=1e-15 vntol=1e-9 chgtol=1e-18`. The model card
sets only `type`. A sample passes if
`|compactc - openvaf| <= abs + rel * |openvaf|`, real and imaginary parts
separately. Every run must give the full grid with finite values, and every
analysis but noise a reference drain current of at least 100 nA.

| Analysis, for each polarity | Settings (magnitudes; signs follow the polarity) | Points | `abs`, `rel` |
|---|---|---|---|
| DC gate sweep | `Vg` 0 to 0.8 V, `Vd` 0.7 V | 17 | 1e-15 A, 1e-6 |
| DC drain sweep | `Vd` 0 to 0.8 V, `Vg` 0.7 V | 17 | 1e-15 A, 1e-6 |
| AC admittance, gate and drain drive | `Vd` 0.7 V, `Vg` 0.5 V, 1 kHz to 100 GHz | 41 | 1e-15 A/V, 1e-6 |
| Noise | 10 kΩ noiseless drain load, `Vdd` 0.7 V, `Vg` 0.5 V, 1 Hz to 10 GHz | 101 | 1e-15 V/√Hz, 1e-6 |
| Switching transient | `Vd` 0.7 V, gate pulse 0 to 0.7 V, 50 ps edges, 5 ps output step, 1 ns | 201 | 1e-9 A, 1e-4 |

The limits are those of the 107 matrix, unchanged. DC, AC and noise solve the
same equations at the same operating point, so the relative term leaves room
for solver tolerance and no more. The transient limit is wider because the
time steps of the two runs need not coincide.

The noise run must also show both regimes in each build: the output density
at 1 Hz over that at 100 Hz between 8 and 12 (flicker, `1/√f` gives 10), and
at 1 GHz over 10 GHz between 0.95 and 1.05 (thermal). Both builds gave 9.998
and 1.0001 for n, and 9.999 and 1.0002 for p.

### Results

All rows passed. "Worst" is the sample furthest along its bound, over both
polarities. Exact agreement is the number of bit-identical samples and is not
a pass criterion.

| Analysis | Worst difference | Allowed there | Ratio | Where | Bit-identical samples |
|---|---|---|---|---|---|
| DC | 3.7e-22 A | 1.8e-13 A | 2.0e-9 | p gate sweep, `i(vs)`, -0.35 V | 172 / 272 |
| AC | 8.6e-23 A | 5.7e-14 A | 1.5e-9 | p drain drive, `i(vs)` imaginary, 40 GHz | 294 / 656 |
| Noise | 1.0e-20 V/√Hz | 8.6e-12 V/√Hz | 1.2e-9 | p input-referred, 2.5 Hz | 111 / 404 |
| Transient | 6.4e-19 A | 1.5e-9 A | 4.4e-10 | n, `i(vs)`, 560 ps | 1201 / 1608 |

At these settings the gate and bulk currents of the DC sweeps and the bulk
current elsewhere are zero in both builds; those samples count as
bit-identical and say little. Gate current is exercised by the Jacobian check
only.

## Ring oscillator

Nine CMOS stages, one n and one p device each, 1 fF on every node,
`Vdd` 0.7 V, 27 °C, a 6 ns transient with 1 ps steps started by
`.ic v(n1)=0`. After 1.5 ns each build must show at least 5 full periods
between rising crossings of `Vdd/2`, periods within 0.5 % of their mean,
every cycle above 0.9 `Vdd` and below 0.1 `Vdd`, swings within 1 % of their
mean, and crossings through to the end. The builds must then agree to 1e-3 in
both period and swing, the frequency bound of the 107 ring applied to both.

| Build | Period | Periods | Swing |
|---|---|---|---|
| OpenVAF | 722.0109667 ps | 5 | 0.714788222 V |
| `compactc` | 722.0109667 ps | 5 | 0.714788222 V |

Relative difference: 2.2e-16 in period and 6.7e-16 in swing.
