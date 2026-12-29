# BSIM-CMG 107 single-device transient

Issue [#155](https://github.com/2AMLogic/compactc/issues/155) reduces the
failing ASAP7 n-channel transient in the [#139 matrix](https://github.com/2AMLogic/compactc/issues/139)
to the stock model with `devtype=1 pvag=0`.

## Validation protocol

Keep the original pulse, bias, tolerances, initial operating point and 5 ps
output grid. Limit the internal step to 0.05 ps (1/100 of the output step
and 1/1000 of the gate rise time), then halve it to 0.025 ps. This limits
the spacing of the accepted points between which ngspice interpolates.
Compare both compilers at each cap. Also compare each compiler with itself
across caps, taking its finer run as the reference. All four comparisons
must satisfy the following bound at **every** point from 0 through 1 ns.

```text
abs(i_observed - i_reference) <= 1e-9 A + 1e-4 * abs(i_reference)
```

In the cross-compiler comparisons the reference is OpenVAF. Record the
original comparison, with its default internal step limit, alongside these results.

## Reproduce

On Linux x86_64, point `NGSPICE_BIN` at the ngspice 47 executable. Use the
same hash-checked BSIM-CMG 107.0.0 archive and OpenVAF-Reloaded v24.0.2mob
binary as the DC check. [Input pins and ngspice build instructions](bsimcmg.md#run-it)

```sh
NGSPICE_BIN=/absolute/path/to/ngspice scripts/bsimcmg-transient.sh
```

The script prints the results directory and keeps `report.log`, the libraries
and each run's `deck.cir`, `ngspice.log` and `tran.raw` there. The original
deck sets VD to 0.7 V, VG to `pulse(0 0.7 100p 50p 50p 400p 1n)`, and
ties source and bulk to ground. It uses 27 °C, `reltol=1e-6 abstol=1e-15
vntol=1e-9 chgtol=1e-18`, and `.tran 5p 1n` with `.option interp`.
Each library runs in the same simulator with `OMP_THREAD_LIMIT=1`.
Every deck runs with `-n` and `SPICE_SCRIPTS=.` from its own directory.
Its `spinit` prints a line that the runner requires in `ngspice.log`.
This keeps site and user startup files from registering a model ahead of the deck.
[Exact deck and comparisons](../compactc/tests/bsimcmg_tran.rs)

## First different step

Removing only `.option interp` exposes the accepted times. Up to index 52
(zero-based), the two runs agree to 1e-21 s in time and 1.14e-13 A in
drain current. At that index both are at 126.200683 ps. The next accepted
time is 126.246597 ps for OpenVAF and 126.688741 ps for compactc.

A separate device with no current or charge contributions prints `$abstime`
and the gate voltage on every evaluation. Both accepted traces (time and
current) reproduce exactly with the probe attached. The successive trial
times after index 52 are visible even for steps that ngspice rejects.

| Trial time (ps) | OpenVAF evaluations, outcome | compactc evaluations, outcome |
|---:|---|---|
| 126.754224 | 4, rejected | 3, rejected |
| 126.688741 | 101, rejected | 4, accepted |
| 126.261690 | 3, rejected | |
| 126.246597 | 3, accepted | |

In the results directory, this command counts probe evaluations in the
OpenVAF log. The same command applies to `attempts-compactc/ngspice.log`.

```sh
awk '/trial t=/ {t=substr($4,3)*1e12; if (t>126.2 && t<126.8) printf "%.6f ps\n", t}' \
  attempts-openvaf/ngspice.log | uniq -c
```

For a control with the OpenVAF library held fixed, spell the same nominal
drain voltage as `0.7000000000000000` instead of `0.7`. With 20 digits of
precision, ngspice reports `@vd[dc]` as 0.699999999999999955591 V and
0.700000000000000066613 V respectively, one binary64 step apart.
The run with the longer spelling accepts
126.688741 ps just as the original compactc run does. All 320 accepted
times then agree with compactc to 5.01e-22 s. At 135 ps the spelling change
alone shifts OpenVAF's interpolated current by 9.426 nA. Across the output
grid the perturbed OpenVAF and original compactc currents differ by at
most 1.46e-13 A.

In the original runs the accepted times bracketing 135 ps are
133.678659 and 135.087565 ps for OpenVAF, and 134.649866 and 135.875585 ps
for compactc. Linear interpolation of each pair gives the two reported
currents below. The same-library control reproduces the step selection and
the size of the current discrepancy. This supports limiting the spacing of
the internal steps for this comparison. The black-box trace identifies
the rejected trial and its iteration count.

## Validation record

Commit `0250cab` declared the caps and refinement rule before validation.
Each row covers all 201 samples on the same 0–1 ns grid. The bound in the
last column is evaluated at the point of maximum absolute error.

| Comparison | Samples over bound | Worst time (ps) | Reference (A) | Observed (A) | Max error (A) | Bound (A) |
|---|---:|---:|---:|---:|---:|---:|
| Original (fail) | **4** | 135 | -2.0240737404e-6 | -2.0334997555e-6 | 9.4260e-9 | 1.2024e-9 |
| 0.05 ps cap | 0 | 560 | -6.9302108303e-6 | -6.9302106952e-6 | 1.3512e-13 | 1.6930e-9 |
| 0.025 ps cap | 0 | 600 | -1.8941284452e-7 | -1.8942546376e-7 | 1.2619e-11 | 1.0189e-9 |
| OpenVAF refinement | 0 | 550 | -2.1624490614e-5 | -2.1624457872e-5 | 3.2742e-11 | 3.1624e-9 |
| compactc refinement | 0 | 550 | -2.1624488568e-5 | -2.1624457872e-5 | 3.0695e-11 | 3.1624e-9 |

| Internal step | OpenVAF accepted / rejected | compactc accepted / rejected |
|---|---:|---:|
| Original | 323 / 35 | 320 / 32 |
| 0.05 ps cap | 20027 / 4 | 20027 / 4 |
| 0.025 ps cap | 40027 / 6 | 40031 / 8 |

Measured on 2026-12-29 on Linux x86_64, Intel Xeon Platinum 8488C, at
`b18e319` (compiler sources at `6f06284`). The release test executable
containing compactc had SHA-256
`e5f1b108b069e2114eed255a8193b242566fef33623edd06d943178cc5340479`.
GCC 13.3.0 compiled the generated C with the default flags
`-std=c99 -O2 -fPIC -shared -ffp-contract=off -fmath-errno` and `-lm`.
OpenVAF compiled the same stock model using only `-o`. Its executable SHA-256 was
`ca1037be094cbfecb1249a1f220c9c390bc265015dd177ec27800ed365d6ef3a`.
The ngspice 47 executable SHA-256 was
`8b94cdad49b3cf0e3ff5ce20421ac44e9051e6aa4f1756d1d6144542ac3aaa3c`.
The `ac0358a1…` hash in #155 identifies the launcher for that executable.
The four passing comparisons apply to this reduced deck. The original
parameter-card result is recorded in [#139](https://github.com/2AMLogic/compactc/issues/139).
