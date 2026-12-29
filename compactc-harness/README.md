# compactc-harness

Black-box differential test harness for `compactc`. It drives an external
`ngspice` binary, loads compiled `.osdi` shared objects with `pre_osdi`, runs
operating-point, DC, AC, noise and transient analyses, parses the `.raw`
plots
ngspice writes, and compares node voltages and branch currents.

See the [workspace README](../README.md) for the architecture and plan.

## The ngspice binary

`Harness::from_env` finds the binary named by `NGSPICE_BIN`, or the first
`ngspice` on `PATH`, and returns `Ok(None)` when there is none.
`Harness::for_test` uses that lookup and prints a skip notice if ngspice is
absent. When `COMPACTC_REQUIRE_NGSPICE` is set to any value, a missing binary
fails the test.

```rust
let Some(harness) = Harness::for_test() else { return };
```

A run gives ngspice `OMP_THREAD_LIMIT=1` unless the caller has set the
variable. The `spinit` of an OpenMP build sets a thread count for device
evaluation, and on a busy host the spinning threads slow a small deck with an
OSDI device by orders of magnitude. A library that fails to load is reported
as `OSDI load failure` with ngspice's own line, and names the binary to check.

A macOS arm64 CI job compiles and loads the libraries in-process without
ngspice, so the external checks skip there.

Both Linux CI runners (x86_64 and arm64) install ngspice from Ubuntu 24.04
(currently ngspice 42, package `42+ds-3build1`). CI logs the package version,
the binary used by each harness test and the values returned by the OSDI
layout check. To reproduce the test step with that package installed, run

```sh
NGSPICE_BIN=/usr/bin/ngspice COMPACTC_REQUIRE_NGSPICE=1 cargo test --workspace -- --show-output
```

A `NGSPICE_BIN` that names no file is an error, never a silent fallback to
`PATH`. ngspice is executed and nothing more: the harness reads its output,
never its sources. Relative executable paths, PATH entries and OSDI library
paths are resolved against the caller's working directory before ngspice
runs in its scratch directory.

OpenVAF remains optional. To run the library-loading integration test, set
`OPENVAF_BIN` to an external OpenVAF executable that emits an OSDI version
supported by the selected ngspice. The test compiles a small resistor model
and checks the simulated current.

Measured on 2026-12-24 with each program run as a black box: OpenVAF-Reloaded
v24.0.2mob emits OSDI 0.4, which the ngspice 47 build below loads and the
ngspice 42 build refuses. Its Linux x86_64 binary (`openvaf-r` in
`openvaf-r-v24.0.2mob-linux-x86_64.tar.gz`) compiles the test's resistor model
to a library whose `OSDI_VERSION_MAJOR` and `OSDI_VERSION_MINOR` are 0 and 4.
With that binary as `OPENVAF_BIN`, run from the repository root:

```sh
cargo test -p compactc-harness --lib an_external_osdi_resistor
NGSPICE_BIN=/usr/bin/ngspice cargo test -p compactc-harness --lib an_external_osdi_resistor
```

The first command passes with ngspice 47 (`ngspice-47`, created Fri Nov 13
23:19:32 UTC 2026). The second fails with ngspice 42 (`ngspice-42`, Ubuntu
package `42+ds-3build1`, created Sun Mar 31 20:15:14 UTC 2024): the test
reports `OSDI load failure: Error: Library <path> couldn't be loaded!`, and
ngspice's output names both versions, `NGSPICE only supports OSDI v0.3 but
"<path>" targets v0.4!`. `ngspice -v` prints each creation date.

A stub that exports only the version symbols does not predict what a build
loads, so do not probe a build with one. To see why, compile this stub and
load it, then again with `OSDI_VERSION_MINOR = 3`, and a third time with `4`
plus one more line, `uint32_t OSDI_DESCRIPTOR_SIZE = 360;`, which the
compiled library also exports:

```sh
cd "$(mktemp -d)"
cat > probe.c <<'C'
#include <stdint.h>
uint32_t OSDI_VERSION_MAJOR = 0;
uint32_t OSDI_VERSION_MINOR = 4;
uint32_t OSDI_NUM_DESCRIPTORS = 0;
char OSDI_DESCRIPTORS[1] = {0};
C
gcc -shared -fPIC -o probe.osdi probe.c
printf 'osdi probe\n.control\npre_osdi %s/probe.osdi\n.endc\nV1 in 0 1\nR1 in 0 1k\n.op\n.save v(in)\n.end\n' "$PWD" > deck.cir
ngspice -n -b -r plot.raw deck.cir
```

| Stub | ngspice 47 | ngspice 42 |
| --- | --- | --- |
| `OSDI_VERSION_MINOR = 3` | loads | loads |
| `OSDI_VERSION_MINOR = 4` | refuses | refuses |
| 0.4 with `OSDI_DESCRIPTOR_SIZE` | loads | refuses |

A refusal does not fail the ngspice run, which exits 0 and writes a plot, so
read its diagnostic instead: `Error: Library <path> couldn't be loaded!`, then
`NGSPICE only supports OSDI v0.3 but "<path>" uses v0.4!` on ngspice 47 and
`targets v0.4!` on ngspice 42.

## Differential run

```rust
let reference = Deck::new("rc low-pass")
    .pre_osdi("/models/reference.osdi")
    .line(".model ref reference_model")
    .line("V1 in 0 PULSE(0 1 0 1n 1n 1m 2m)")
    .line("N1 in out ref")
    .line("C1 out 0 1u")
    .saves(["v(out)", "i(v1)"]);
let candidate = Deck::new("rc low-pass")
    .pre_osdi("/models/compactc.osdi")
    .line(".model candidate compactc_model")
    .line("V1 in 0 PULSE(0 1 0 1n 1n 1m 2m)")
    .line("N1 in out candidate")
    .line("C1 out 0 1u")
    .saves(["v(out)", "i(v1)"]);
let analysis = Analysis::Tran { step: 1e-6, stop: 1e-3 };
let compare = Compare::new(Tolerance::new(1e-6, 1e-3));
let report = harness.compare(&reference, &candidate, &analysis, &compare).unwrap();
assert!(report.passes(), "{report}");
```

## Noise analysis

`Analysis::Noise` renders `.noise v(out) V1 dec|oct|lin points start stop`,
the noise spectrum at a voltage for an input source that has an AC value.
ngspice makes two plots of it, the spectral density curves and the
integrated noise, and the `.raw` file of a batch run holds the first:
`onoise_spectrum` and `inoise_spectrum`, in units of the output over the
square root of a hertz, swept over `frequency` (measured with ngspice 42 and
47). Save them with `.saves(["onoise_spectrum"])` as any other vector; the
names carry no `v(` or `i(`.

```rust
let analysis = Analysis::Noise {
    output: "v(out)".to_owned(),
    source: "V1".to_owned(),
    scale: AcScale::Dec,
    points: 10,
    start: 1.0,
    stop: 1.0e6,
};
let plot = harness.run(&deck, &analysis).unwrap();
let spectrum = plot.signal("onoise_spectrum").unwrap();
```

## Tolerance rule

A candidate value `a` is within tolerance of a reference value `b` iff
`|a - b| <= abs_tol + rel_tol * |b|`. Non-finite values fail comparison.
Complex values are held to the rule part by part. Explicitly saved voltage
and current vectors must appear in each returned plot. Point `i` of a vector is compared with point `i` of its reference,
so both plots must share a sweep grid, which `compare` verifies under the same
tolerance. A transient analysis adds `.option interp` so that both runs report
on the `step` grid whatever their internal timesteps were, and is written in
ASCII: ngspice streams binary rows while a transient simulation runs and leaves
more of them in the file than its header announces once the output is
interpolated (measured with ngspice 42 and 47), so the binary form cannot be
read back point for point. Every other analysis is written in binary unless
`Harness::raw_format` says otherwise.

At most `Compare::max_reported` mismatches per vector are listed; the rest are
only counted, in `SignalComparison::mismatch_count`.

## Licence

MIT. See [`LICENSE`](LICENSE) and [`CONTRIBUTING.md`](../CONTRIBUTING.md).
