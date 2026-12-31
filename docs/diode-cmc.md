# DIODE_CMC in ngspice 47

This comparison compiles the same unmodified `diode_cmc_160823/diode_cmc.va`
and its includes with compactc and OpenVAF-Reloaded. Each library runs in the
same ngspice executable with identical netlists apart from the `pre_osdi`
path. DIODE_CMC was developed by NXP Semiconductors, Hiroshima University and
the Silicon Integration Initiative (Si2). The model and its licence notice
stay in the downloaded archive.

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
