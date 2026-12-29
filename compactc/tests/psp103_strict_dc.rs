//! The strict DC gate sweep of #143: a long-channel IHP SG13G2 PMOS driven
//! through the IHP `sg13_lv_pmos` subcircuit, compiled by compactc and by
//! OpenVAF from the same unmodified source, in one ngspice, under simulator
//! options that send the sweep into ngspice's transient operating point
//! fallback.
//!
//! The model, the PDK model cards and the reference compiler are external
//! downloads, so the test is ignored by default. `scripts/psp103-strict-dc.sh`
//! fetches them, checks their hashes and runs it; `docs/psp103-strict-dc.md`
//! describes the setup and records a run.
//!
//! Each library runs three decks. The relaxed sweep is the control that has
//! to pass: both libraries must give the same 25 points of all four terminal
//! currents. The standalone strict operating point at each bias is the second
//! control: where both converge they must agree, and every timeout is
//! reported by bias and library. The strict sweep with compactc is the
//! recorded baseline: ngspice's Newton iteration may not converge on it
//! (docs/psp103-strict-dc.md), so it runs under a bound and fails the test
//! only where it completes and disagrees with the reference.

mod common;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use common::Scratch;
use compactc::codegen;
use compactc_harness::{
    compile_openvaf, Analysis, Deck, Error, Harness, Ngspice, RawData, Tolerance,
};

/// The deck-specific bound on `|compactc - openvaf|` at each point:
/// 1e-13 A plus 1e-6 of the reference current.
const LIMIT: Tolerance = Tolerance::new(1e-13, 1e-6);

/// The simulator options of #143.
const STRICT_OPTIONS: &str = "temp=27 tnom=27 reltol=1e-6 abstol=1e-15 vntol=1e-9 gmin=1e-15";
/// The same with the ngspice default `abstol`, `vntol` and `gmin`.
const RELAXED_OPTIONS: &str = "temp=27 tnom=27 reltol=1e-6 abstol=1e-12 vntol=1e-6 gmin=1e-12";

/// The four branch currents, in the order every comparison reads them.
const CURRENTS: [&str; 4] = ["i(vd)", "i(vg)", "i(vs)", "i(vb)"];
const POINTS: usize = 25;

/// The bound on the strict sweeps: the one the issue names.
const STRICT_BOUND: Duration = Duration::from_secs(500);
/// The bound on one standalone operating point.
const OP_BOUND: Duration = Duration::from_secs(10);

/// The gate voltage of sweep point `index`.
fn bias(index: usize) -> f64 {
    -0.05 * index as f64
}

/// The path an environment variable must name.
fn required(name: &str) -> PathBuf {
    std::env::var_os(name)
        .map(PathBuf::from)
        .unwrap_or_else(|| panic!("set {name}; see docs/psp103-strict-dc.md"))
}

/// The bound `name` gives in seconds, else `fallback`.
fn bound(name: &str, fallback: Duration) -> Duration {
    match std::env::var(name) {
        Ok(text) => Duration::from_secs(
            text.parse()
                .unwrap_or_else(|_| panic!("{name} is a number of seconds")),
        ),
        Err(_) => fallback,
    }
}

/// The deck of #143 around `library`: `options` and `vg` on the gate, the
/// four currents saved.
fn deck(library: &Path, models: &Path, options: &str, vg: f64) -> Deck {
    Deck::new("psp103 transient-op fallback")
        .pre_osdi(library)
        .line(format!(
            ".lib \"{}\" mos_tt",
            models.join("cornerMOSlv.lib").display()
        ))
        .line(format!(".options {options}"))
        .line("VD d 0 dc -1.2")
        .line(format!("VG g 0 dc {vg}"))
        .line("VS s 0 dc 0")
        .line("VB b 0 dc 0.6")
        .line("X1 d g s b sg13_lv_pmos w=10u l=10u")
        .saves(CURRENTS)
}

/// One run under a bound: how long it took, the tail of ngspice's output, and
/// either its plot or why there is none.
struct Run {
    elapsed: Duration,
    output: String,
    plot: Result<RawData, String>,
}

impl Run {
    /// Runs `analysis` on `deck` under `bound`.
    fn new(harness: &Harness, bound: Duration, deck: &Deck, analysis: &Analysis) -> Self {
        let started = Instant::now();
        let run = harness
            .clone()
            .timeout(bound)
            .run_with_output(deck, analysis);
        let elapsed = started.elapsed();
        let (plot, output) = match run {
            Ok((plot, output)) => (Ok(plot), output),
            Err(Error::Timeout { output, .. }) => (
                Err(format!("timed out after {bound:?}; last output\n{output}")),
                output,
            ),
            Err(other) => {
                let text = other.to_string();
                (Err(text.clone()), text)
            }
        };
        Self {
            elapsed,
            output,
            plot,
        }
    }

    /// The plot, or a panic naming `what` and saying why there is none.
    fn plot(&self, what: &str) -> &RawData {
        match &self.plot {
            Ok(plot) => plot,
            Err(err) => panic!("{what}: {err}"),
        }
    }
}

/// The `Total analysis time` ngspice printed, in seconds.
fn analysis_time(output: &str) -> Option<f64> {
    output.lines().find_map(|line| {
        line.trim()
            .strip_prefix("Total analysis time (seconds) = ")?
            .trim()
            .parse()
            .ok()
    })
}

/// The solver messages in the tail of a run: the notes and warnings about
/// convergence, without the model cards ngspice ignores.
fn solver_messages(output: &str) -> Vec<String> {
    output
        .lines()
        .map(str::trim)
        .filter(|line| {
            let lower = line.to_ascii_lowercase();
            (lower.starts_with("note:") || lower.starts_with("warning:"))
                && !lower.contains("compatibility mode")
                && !lower.contains("model issue")
        })
        .map(|line| {
            line.trim_start_matches("Note: ")
                .trim_start_matches("Warning: ")
                .to_owned()
        })
        .collect()
}

/// A sweep plot: its gate voltages checked against the grid, and the four
/// currents at each of them, each finite.
fn sweep(plot: &RawData, what: &str) -> Vec<Vec<f64>> {
    let sweep = plot
        .sweep()
        .unwrap_or_else(|| panic!("{what}: no sweep vector"));
    assert_eq!(sweep.len(), POINTS, "{what}: {} samples", sweep.len());
    for (index, &got) in sweep.iter().enumerate() {
        let want = bias(index);
        assert!(
            (got - want).abs() < 1e-9,
            "{what}: point {index} is at {got:e} V, expected {want:e} V"
        );
    }
    currents(plot, what)
}

/// The four currents of a plot, one vector per current in `CURRENTS` order,
/// each sample finite.
fn currents(plot: &RawData, what: &str) -> Vec<Vec<f64>> {
    CURRENTS
        .iter()
        .map(|name| {
            let signal = plot
                .signal(name)
                .unwrap_or_else(|| panic!("{what}: {name} is not saved"));
            assert_eq!(signal.samples.len(), plot.points(), "{what}: {name} length");
            signal
                .samples
                .iter()
                .enumerate()
                .map(|(index, sample)| {
                    assert!(
                        sample.re.is_finite(),
                        "{what}: {name} at point {index} is {}",
                        sample.re
                    );
                    sample.re
                })
                .collect()
        })
        .collect()
}

/// How far `candidate` is from `reference` under [`LIMIT`]: `Err` at the first
/// sample outside the bound, else the sample closest to it.
fn deviation(
    reference: &[Vec<f64>],
    candidate: &[Vec<f64>],
    biases: &[f64],
) -> Result<String, String> {
    assert_eq!(
        reference.len(),
        CURRENTS.len(),
        "the reference has four currents"
    );
    assert_eq!(
        candidate.len(),
        CURRENTS.len(),
        "the candidate has four currents"
    );
    let mut closest = (0.0, String::from("every current is identical"));
    for (current, (want, got)) in reference.iter().zip(candidate).enumerate() {
        assert_eq!(
            want.len(),
            got.len(),
            "{}: sample counts differ",
            CURRENTS[current]
        );
        for (index, (&a, &b)) in want.iter().zip(got).enumerate() {
            let difference = (a - b).abs();
            let bound = LIMIT.abs_tol + LIMIT.rel_tol * a.abs();
            let at = format!(
                "{} at Vg = {:.2} V",
                CURRENTS[current],
                biases.get(index).copied().unwrap_or(0.0)
            );
            if difference > bound {
                return Err(format!(
                    "{at}: {b:.6e} against {a:.6e} A, |difference| {difference:.3e} > {bound:.3e}"
                ));
            }
            let share = difference / bound;
            if share > closest.0 {
                closest = (
                    share,
                    format!("{at}: |difference| {difference:.3e} A, {share:.2} of the bound"),
                );
            }
        }
    }
    Ok(closest.1)
}

/// The compactc and the OpenVAF library, compiled from `source`, and their
/// build times and sizes.
fn libraries(source: &Path, openvaf: &Path, scratch: &Scratch) -> [PathBuf; 2] {
    let candidate = scratch.path().join("compactc.osdi");
    let reference = scratch.path().join("openvaf.osdi");
    let text = std::fs::read_to_string(source).expect("read the model");
    let name = source.to_str().expect("a UTF-8 path");
    let started = Instant::now();
    codegen::compile_source(name, &text, &candidate, &codegen::Options::default())
        .unwrap_or_else(|err| panic!("compactc: {err:?}"));
    println!(
        "compactc: compiled in {:.1} s to {} bytes",
        started.elapsed().as_secs_f64(),
        std::fs::metadata(&candidate)
            .expect("the compactc library")
            .len()
    );
    let started = Instant::now();
    compile_openvaf(openvaf, source, &reference).expect("OpenVAF compiles the model");
    println!(
        "openvaf: compiled in {:.1} s to {} bytes",
        started.elapsed().as_secs_f64(),
        std::fs::metadata(&reference)
            .expect("the OpenVAF library")
            .len()
    );
    [reference, candidate]
}

#[test]
#[ignore = "needs external downloads; run scripts/psp103-strict-dc.sh"]
fn strict_sweep_baseline_and_controls() {
    let source = required("PSP103_SOURCE");
    let models = required("PSP103_MODELS");
    let openvaf = required("OPENVAF_BIN");
    let harness = Harness::new(Ngspice::new(required("NGSPICE_BIN")));
    let strict_bound = bound("PSP103_STRICT_BOUND", STRICT_BOUND);
    let op_bound = bound("PSP103_OP_BOUND", OP_BOUND);

    let scratch = Scratch::new("psp103-strict");
    let [reference, candidate] = libraries(&source, &openvaf, &scratch);
    let sides = [("openvaf", &reference), ("compactc", &candidate)];
    let biases: Vec<f64> = (0..POINTS).map(bias).collect();
    let gate_sweep = Analysis::Dc {
        source: "VG".to_owned(),
        start: 0.0,
        stop: -1.2,
        step: -0.05,
    };
    let fine_sweep = Analysis::Dc {
        source: "VG".to_owned(),
        start: 0.0,
        stop: -0.5,
        step: -0.00005,
    };
    let long = Duration::from_secs(600);
    let mut failed: Vec<String> = Vec::new();

    // The cost of one point in each library: a relaxed sweep of 10001 points
    // that both take without a fallback, by ngspice's own analysis time, which
    // leaves out loading the libraries.
    let mut per_point = [0.0f64; 2];
    for (index, (side, library)) in sides.iter().enumerate() {
        let what = format!("fine relaxed sweep, {side}");
        let run = Run::new(
            &harness,
            long,
            &deck(library, &models, RELAXED_OPTIONS, 0.0),
            &fine_sweep,
        );
        assert_eq!(run.plot(&what).points(), 10_001, "{what}");
        per_point[index] = analysis_time(&run.output)
            .unwrap_or_else(|| panic!("{what}: ngspice printed no analysis time"))
            / 10_001.0;
        println!(
            "{what}: 10001 points in {:.3} s wall time, {:.1} us of analysis time per point",
            run.elapsed.as_secs_f64(),
            per_point[index] * 1e6
        );
    }
    println!(
        "per point, compactc takes {:.0} times openvaf",
        per_point[1] / per_point[0]
    );

    // The control: the relaxed sweep, both libraries.
    let mut relaxed = Vec::new();
    for (side, library) in &sides {
        let run = Run::new(
            &harness,
            long,
            &deck(library, &models, RELAXED_OPTIONS, 0.0),
            &gate_sweep,
        );
        let what = format!("relaxed sweep, {side}");
        relaxed.push(sweep(run.plot(&what), &what));
        println!(
            "{what}: {POINTS} samples in {:.3} s",
            run.elapsed.as_secs_f64()
        );
    }
    match deviation(&relaxed[0], &relaxed[1], &biases) {
        Ok(text) => println!("relaxed sweep, compactc against openvaf: {text}"),
        Err(text) => failed.push(format!("relaxed sweep, compactc against openvaf: {text}")),
    }

    // The reference under the strict options.
    let run = Run::new(
        &harness,
        strict_bound,
        &deck(&reference, &models, STRICT_OPTIONS, 0.0),
        &gate_sweep,
    );
    let mut reference_strict: Option<Vec<Vec<f64>>> = None;
    match &run.plot {
        Ok(plot) => {
            let what = "strict sweep, openvaf";
            reference_strict = Some(sweep(plot, what));
            println!(
                "{what}: {POINTS} samples in {:.3} s; solver messages: {:?}",
                run.elapsed.as_secs_f64(),
                solver_messages(&run.output)
            );
        }
        Err(err) => failed.push(format!("strict sweep, openvaf, did not complete: {err}")),
    }

    // The second control: the standalone strict operating point at each bias.
    let mut standalone: Vec<Vec<Option<Vec<f64>>>> = vec![vec![None; POINTS]; 2];
    for (index, (side, library)) in sides.iter().enumerate() {
        let mut timeouts = Vec::new();
        let mut messages = Vec::new();
        for (point, &vg) in biases.iter().enumerate() {
            let what = format!("standalone strict op, {side}, Vg = {vg:.2} V");
            let run = Run::new(
                &harness,
                op_bound,
                &deck(library, &models, STRICT_OPTIONS, vg),
                &Analysis::Op,
            );
            match &run.plot {
                Ok(plot) => {
                    assert_eq!(plot.points(), 1, "{what}: {} samples", plot.points());
                    standalone[index][point] = Some(
                        currents(plot, &what)
                            .iter()
                            .map(|values| values[0])
                            .collect(),
                    );
                    for message in solver_messages(&run.output) {
                        if !messages.contains(&message) {
                            messages.push(message);
                        }
                    }
                }
                Err(err) => timeouts.push(format!("Vg = {vg:.2} V: {err}")),
            }
        }
        println!(
            "{side}: standalone strict op converged at {} of {POINTS} biases in at most {op_bound:?} each; \
             timeouts: {}",
            POINTS - timeouts.len(),
            if timeouts.is_empty() {
                "none".to_owned()
            } else {
                format!("\n{}", timeouts.join("\n"))
            }
        );
        println!("{side}: solver messages of the standalone strict op: {messages:?}");
    }

    // The four currents of sweep `values` at `point`, one sample each.
    let at = |values: &[Vec<f64>], point: usize| -> Vec<Vec<f64>> {
        values.iter().map(|values| vec![values[point]]).collect()
    };
    // The standalone op of `side` at `point`, one sample per current.
    let standalone_at = |side: usize, point: usize| -> Option<Vec<Vec<f64>>> {
        standalone[side][point]
            .as_ref()
            .map(|values| values.iter().map(|value| vec![*value]).collect())
    };
    let both = (0..POINTS).filter(|&p| standalone[0][p].is_some() && standalone[1][p].is_some());
    println!(
        "standalone strict op: {} biases converge on both sides",
        both.clone().count()
    );
    for point in both {
        let want = standalone_at(0, point).expect("openvaf converged");
        let got = standalone_at(1, point).expect("compactc converged");
        if let Err(text) = deviation(&want, &got, &[biases[point]]) {
            failed.push(format!(
                "standalone strict op, compactc against openvaf: {text}"
            ));
        }
    }
    if let Some(strict) = &reference_strict {
        for (point, &vg) in biases.iter().enumerate() {
            if let Some(want) = standalone_at(0, point) {
                if let Err(text) = deviation(&want, &at(strict, point), &[vg]) {
                    failed.push(format!(
                        "strict sweep against the standalone strict op, openvaf: {text}"
                    ));
                }
            }
        }
    }

    // The baseline: the strict sweep with compactc.
    let run = Run::new(
        &harness,
        strict_bound,
        &deck(&candidate, &models, STRICT_OPTIONS, 0.0),
        &gate_sweep,
    );
    match &run.plot {
        Ok(plot) => {
            let what = "strict sweep, compactc";
            let strict = sweep(plot, what);
            println!(
                "{what}: {POINTS} samples in {:.3} s; solver messages: {:?}",
                run.elapsed.as_secs_f64(),
                solver_messages(&run.output)
            );
            if let Some(want) = &reference_strict {
                if let Err(text) = deviation(want, &strict, &biases) {
                    failed.push(format!("{what} against openvaf: {text}"));
                }
            }
            for (point, &vg) in biases.iter().enumerate() {
                if let Some(want) = standalone_at(1, point) {
                    if let Err(text) = deviation(&want, &at(&strict, point), &[vg]) {
                        failed.push(format!("{what} against the standalone strict op: {text}"));
                    }
                }
            }
        }
        Err(err) => println!(
            "compactc: strict sweep did not complete in {strict_bound:?}, the baseline of \
             docs/psp103-strict-dc.md; solver messages: {:?}\n{err}",
            solver_messages(&run.output)
        ),
    }

    assert!(failed.is_empty(), "\n{}", failed.join("\n"));
}
