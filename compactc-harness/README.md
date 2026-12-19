# compactc-harness

Black-box differential test harness for `compactc`. It drives an external
`ngspice` binary, loads compiled `.osdi` shared objects with `pre_osdi`, runs
operating-point, DC, AC and transient analyses, parses the `.raw` plots
ngspice writes, and compares node voltages and branch currents.

See the [workspace README](../README.md) for the architecture and plan.

## The ngspice binary

`Harness::from_env` runs the binary named by `NGSPICE_BIN`, or the first
`ngspice` on `PATH`, and returns `Ok(None)` when there is none, so a test that
needs ngspice skips cleanly:

```rust
let Some(harness) = Harness::from_env().unwrap() else {
    eprintln!("skipping: no ngspice binary found; set NGSPICE_BIN or put ngspice on PATH");
    return;
};
```

A `NGSPICE_BIN` that names no file is an error, never a silent fallback to
`PATH`. ngspice is executed and nothing more: the harness reads its output,
never its sources.

## Differential run

```rust
let reference = Deck::new("rc low-pass")
    .pre_osdi("/models/reference.osdi")
    .line("X1 in out 0 reference_model")
    .saves(["v(out)", "i(v1)"]);
let candidate = Deck::new("rc low-pass")
    .pre_osdi("/models/compactc.osdi")
    .line("X1 in out 0 compactc_model")
    .saves(["v(out)", "i(v1)"]);
let analysis = Analysis::Tran { step: 1e-6, stop: 1e-3 };
let compare = Compare::new(Tolerance::new(1e-6, 1e-3));
let report = harness.compare(&reference, &candidate, &analysis, &compare).unwrap();
assert!(report.passes(), "{report}");
```

## Tolerance rule

A candidate value `a` is within tolerance of a reference value `b` iff
`|a - b| <= abs_tol + rel_tol * |b|`. Complex values are held to the rule part
by part. Point `i` of a vector is compared with point `i` of its reference,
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
