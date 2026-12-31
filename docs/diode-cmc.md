# DIODE_CMC in ngspice 47

This comparison compiles the same unmodified `diode_cmc_160823/diode_cmc.va`
and its includes with compactc and OpenVAF-Reloaded. Each library runs in the
same ngspice executable with identical netlists apart from the `pre_osdi`
path. DIODE_CMC was developed by NXP Semiconductors, Hiroshima University and
the Silicon Integration Initiative (Si2). The model and its licence notice
stay in the downloaded archive.

**All 20 cells passed.** 1,205 of 2,508 samples agreed bit for bit,
including every AC capacitance and noise sample.

## Reproduce

On Linux x86_64 with Rust, a C compiler, curl and ngspice 47 with OSDI support:

```sh
NGSPICE_BIN=/absolute/path/to/ngspice-47 scripts/diode-cmc.sh
```

Use the simulator executable itself to identify it by its SHA-256. The
[ngspice 47 build recipe](bsimcmg.md#get-ngspice-47) includes the pinned
source archive hash. The runner downloads and verifies both archives before
use, builds the ignored Rust integration test in release mode and prints the
hashes of the simulator, reference compiler and test executable containing
compactc. The downloads and generated OSDI libraries live in scratch space.

| Download | Revision | Archive SHA-256 |
|---|---|---|
| [CMC.jl](https://github.com/CedarEDA/CMC.jl) | `548cc7aec3fabcc6765b38eaa8ecef1b2630607a` | `7be9a1b7d7bff2c14d5391be4670ecd85cb5c266b55273c09d821055fcefc116` |
| [OpenVAF-Reloaded](https://github.com/OpenVAF/OpenVAF-Reloaded/releases/tag/v24.0.2mob) Linux x86_64 | `v24.0.2mob` | `b12b7b1726d103e18c2588c3a1f91f8475cf03df8a3bde14d919797d221e3110` |

## Measurement protocol

Run each analysis at **27 °C and 85 °C** on both of these cards, using
the default instance geometry and grounding the cathode.

```spice
.model specimen diode_cmc
.model specimen diode_cmc vbrbot=6 vbrsti=7 cjorbot=0.002 tt=5e-10 kf=1e-22
```

The second card lowers the bottom and STI-edge breakdown voltages and
changes the bottom junction capacitance, transit time and flicker noise.
All decks set `tnom=27 reltol=1e-6 abstol=1e-15 vntol=1e-9 chgtol=1e-18`.
Each starts from its DC operating point.

| Analysis | Bias and sampling grid | Observable | Absolute limit | Relative limit |
|---|---|---|---:|---:|
| Forward DC | 0 to +0.8 V directly across the diode, 25 mV steps (33 points) | Anode current `-I(VB)`, A | 1e-15 | 1e-6 |
| Reverse DC | 0 to −12 V directly across the diode, −0.1 V steps (121 points), through the 10 V default and 6/7 V custom breakdown thresholds | Anode current, A | 1e-15 | 1e-6 |
| AC capacitance | −1 V DC, 1 V AC directly across the diode, 1 kHz to 1 GHz at 5 points/decade (31 points) | Junction capacitance `-Im(I(VB))/(2πf)`, F | 1e-21 | 1e-6 |
| Noise | +0.65 V through a noiseless 1 kΩ resistor, AC 1 V, 1 Hz to 100 MHz at 5 points/decade (41 points) | Anode voltage noise `onoise_spectrum`, V/√Hz | 1e-15 | 1e-6 |
| Switching | `PULSE(0.7 -1 2n 0.5n 0.5n 4n 12n)` V through 100 Ω, 0 to 10 ns at 25 ps using `.option interp` (401 points) | Anode current, A | 1e-9 | 1e-4 |

For every sample, deviation is `abs(compactc − OpenVAF)` and the bound is
`absolute limit + relative limit × abs(OpenVAF)`. Each cell reports the
deviation and bound at the sample with the largest ratio. A ratio ≤ 1
passes. The exact count compares the IEEE 754 bits of the reported
observables, after unit conversion and ngspice raw-file output. The
harness uses binary output except for its interpolated ASCII transient.

Both plots must contain every finite sample on the declared grid (relative
coordinate tolerance 1e-9), and AC must supply complex data. Missing or
invalid data, compilation, library load or simulation errors, a run without
comparisons, and any out-of-bound measurement make the command fail.

## Recorded run

Measured on 2026-12-31 on Linux x86_64 (Intel Xeon Platinum 8488C, 16 logical
CPUs). The grids and limits were committed at `2adb30f` before the first
comparison. The command below ran the full matrix at compactc revision
`2b7d9e59d0efb1271ecdf36f92e43ae8b04a1714`.

```sh
CARGO_TARGET_DIR="$PWD/target" NGSPICE_BIN=/opt/eda/ngspice-47/ngspice/bin/ngspice scripts/diode-cmc.sh
```

| Executable | Version | SHA-256 |
|---|---|---|
| ngspice | 47 | `8b94cdad49b3cf0e3ff5ce20421ac44e9051e6aa4f1756d1d6144542ac3aaa3c` |
| openvaf-r | v24.0.2mob release (`--version` prints `OpenVAF-reloaded unknown`) | `ca1037be094cbfecb1249a1f220c9c390bc265015dd177ec27800ed365d6ef3a` |
| diode_cmc test, including compactc | Cargo release build, rustc 1.99.0 | `b315730527b7423a8f419b55e0e5e35b20ab2ec0259d28957dc9e0def427927a` |
| cc | GCC 13.3.0 (Ubuntu 13.3.0-6ubuntu2~24.04.2) | `d32b775cee11c3940d0ae8ca0cac87a0ff7d0506792b036100172134e8c0337c` |

Deviation and bound use the units in the protocol above. The largest fraction
of any bound was 4.718433e-9, for the default card during switching at 85 °C.

| Card | °C | Analysis | Deviation | Bound | Ratio | Bit-exact samples | Result |
|---|---:|---|---:|---:|---:|---:|---|
| default | 27 | forward DC | 0.000000e0 | 1.000000e-15 | 0.000000e0 | 33/33 | pass |
| default | 27 | reverse DC | 8.470329e-22 | 1.060912e-12 | 7.984004e-10 | 120/121 | pass |
| default | 27 | AC capacitance | 0.000000e0 | 2.427328e-21 | 0.000000e0 | 31/31 | pass |
| default | 27 | noise | 0.000000e0 | 1.013452e-15 | 0.000000e0 | 41/41 | pass |
| default | 27 | switching | 3.395100e-18 | 1.000186e-9 | 3.394470e-9 | 102/401 | pass |
| default | 85 | forward DC | 5.169879e-26 | 1.122683e-15 | 4.604932e-11 | 31/33 | pass |
| default | 85 | reverse DC | 1.110223e-16 | 6.923736e-8 | 1.603503e-9 | 120/121 | pass |
| default | 85 | AC capacitance | 0.000000e0 | 2.447476e-21 | 0.000000e0 | 31/31 | pass |
| default | 85 | noise | 0.000000e0 | 1.007424e-15 | 0.000000e0 | 41/41 | pass |
| default | 85 | switching | 7.719011e-18 | 1.635927e-9 | 4.718433e-9 | 103/401 | pass |
| custom | 27 | forward DC | 2.067952e-25 | 1.330326e-15 | 1.554470e-10 | 30/33 | pass |
| custom | 27 | reverse DC | 1.654361e-24 | 6.171897e-15 | 2.680474e-10 | 119/121 | pass |
| custom | 27 | AC capacitance | 0.000000e0 | 3.140992e-21 | 0.000000e0 | 31/31 | pass |
| custom | 27 | noise | 0.000000e0 | 1.013454e-15 | 0.000000e0 | 41/41 | pass |
| custom | 27 | switching | 7.091360e-18 | 2.533789e-9 | 2.798718e-9 | 103/401 | pass |
| custom | 85 | forward DC | 0.000000e0 | 1.000000e-15 | 0.000000e0 | 33/33 | pass |
| custom | 85 | reverse DC | 5.293956e-23 | 1.088526e-13 | 4.863418e-10 | 117/121 | pass |
| custom | 85 | AC capacitance | 0.000000e0 | 3.171214e-21 | 0.000000e0 | 31/31 | pass |
| custom | 85 | noise | 0.000000e0 | 1.007402e-15 | 0.000000e0 | 41/41 | pass |
| custom | 85 | switching | 9.520650e-18 | 2.797442e-9 | 3.403342e-9 | 6/401 | pass |
