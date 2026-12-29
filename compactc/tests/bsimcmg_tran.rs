//! Reduced #155 BSIM-CMG transient and step refinement. Run with
//! `scripts/bsimcmg-transient.sh`; see `docs/bsimcmg-transient.md`.

mod common;

use compactc::codegen;
use compactc_harness::{compile_openvaf, Compare, Harness, RawData, Signal, Tolerance};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const LIMIT: Tolerance = Tolerance::new(1e-9, 1e-4);
const STEP: f64 = 5e-12;
const POINTS: usize = 201;
const TIME_EPS: f64 = 1e-21;

fn required(name: &str) -> PathBuf {
    std::env::var_os(name)
        .unwrap_or_else(|| panic!("set {name} with scripts/bsimcmg-transient.sh"))
        .into()
}

#[derive(Clone, Copy)]
enum Trace {
    Accepted,
    Attempts,
    /// Interpolated output every 5 ps, with an optional internal step cap.
    FivePs(Option<&'static str>),
}

fn deck(build: &str, drain: &str, trace: Trace) -> String {
    let (interp, cap) = match trace {
        Trace::Accepted | Trace::Attempts => ("", None),
        Trace::FivePs(max_step) => (".option interp\n", max_step),
    };
    let (probe_lib, probe_device) = if matches!(trace, Trace::Attempts) {
        (
            "pre_osdi ../probe.osdi\n",
            ".model scope trial\nNprobe g scope\n",
        )
    } else {
        ("", "")
    };
    let cap = cap.map(|dt| format!(" 0 {dt}")).unwrap_or_default();
    format!(
        "smallest failing tran deck
.control
pre_osdi ../{build}.osdi
{probe_lib}set filetype=ascii
run
write tran.raw i(vd)
rusage all
set numdgt=20
print @vd[dc]
quit
.endc
{interp}.temp 27
.option reltol=1e-6 abstol=1e-15 vntol=1e-9 chgtol=1e-18
.model cmg bsimcmg devtype=1
+ pvag=0
N1 d g 0 0 cmg
{probe_device}VD d 0 {drain}
VG g 0 pulse(0 0.7 100p 50p 50p 400p 1n)
.tran 5p 1n{cap}
.save i(vd)
.end
"
    )
}

fn timepoints(log: &str, field: &str) -> usize {
    log.lines()
        .find_map(|line| line.strip_prefix(field))
        .and_then(|value| value.trim().parse().ok())
        .unwrap_or_else(|| panic!("missing ngspice count '{field}'"))
}

fn simulate(command: &mut Command, dir: &Path) -> String {
    // -n skips user startup, but ngspice still sources a site spinit. Give
    // each deck its own, so a site-installed OSDI model cannot take precedence.
    const STARTUP: &str = "compactc transient startup";
    fs::write(dir.join("spinit"), format!("echo {STARTUP}\n")).unwrap();
    let log = fs::File::create(dir.join("ngspice.log")).unwrap();
    let status = command
        .args(["-n", "-b", "deck.cir"])
        .env("SPICE_SCRIPTS", ".")
        .env("OMP_THREAD_LIMIT", "1")
        .current_dir(dir)
        .stderr(log.try_clone().unwrap())
        .stdout(log)
        .status()
        .expect("start ngspice");
    let log = fs::read_to_string(dir.join("ngspice.log")).unwrap();
    assert!(
        status.success(),
        "{status}, see {}/ngspice.log",
        dir.display()
    );
    assert!(
        log.lines().any(|line| line == STARTUP),
        "ngspice did not read {}/spinit",
        dir.display()
    );
    // A failed load or aborted transient can still return zero and write a plot.
    for line in log.lines() {
        let lower = line.to_ascii_lowercase();
        assert!(
            ![
                "error",
                "fatal",
                "aborted",
                "interrupted",
                "no such command"
            ]
            .iter()
            .any(|msg| lower.contains(msg)),
            "{}: {line}",
            dir.display()
        );
    }
    log
}

fn run(results: &Path, case: &str, build: &str, drain: &str, trace: Trace) -> Signal {
    let name = format!("{case}-{build}");
    let dir = results.join(&name);
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("deck.cir"), deck(build, drain, trace)).unwrap();
    let log = simulate(
        Command::new("timeout")
            .arg("600")
            .arg(required("NGSPICE_BIN")),
        &dir,
    );
    let accepted = timepoints(&log, "Accepted timepoints =");
    let rejected = timepoints(&log, "Rejected timepoints =");
    assert!(accepted > 0, "{name}: no accepted timepoints");
    let bytes = fs::read(dir.join("tran.raw")).expect("read transient raw file");
    let plot = RawData::parse(&bytes).expect("parse transient raw file");
    assert_eq!(plot.plot_name(), "Transient Analysis", "{name}");
    assert!(!plot.is_complex(), "{name}: expected real samples");
    assert_eq!(plot.sweep_variable().unwrap().name, "time", "{name}");
    let signal = plot.signal("i(vd)").expect("missing drain current");
    let times = &signal.sweep;
    let interp = matches!(trace, Trace::FivePs(_));
    assert_eq!(
        times.len(),
        if interp { POINTS } else { accepted },
        "{name}"
    );
    assert_eq!(times.first(), Some(&0.0), "{name}");
    assert!(
        (times.last().unwrap() - 1e-9).abs() <= TIME_EPS,
        "{name}: incomplete transient"
    );
    assert!(
        times.windows(2).all(|w| w[0] < w[1]),
        "{name}: unordered times"
    );
    for (i, (&t, current)) in times.iter().zip(&signal.samples).enumerate() {
        assert!(
            t.is_finite() && current.re.is_finite(),
            "{name}: non-finite sample {i}"
        );
        if interp {
            assert!(
                (t - i as f64 * STEP).abs() <= TIME_EPS,
                "{name}: off-grid time {t:e} at {i}"
            );
        }
    }
    println!(
        "{name}: {} samples through {:.9e} s, accepted {accepted}, rejected {rejected}",
        times.len(),
        times.last().unwrap()
    );
    signal
}

/// Report the largest absolute error even when the comparison passes.
fn compare(name: &str, reference: &Signal, observed: &Signal) -> bool {
    assert_eq!(
        reference.sweep, observed.sweep,
        "{name}: different output grids"
    );
    let result = Compare::new(LIMIT).signals(reference, observed).unwrap();
    let (index, error) = reference
        .samples
        .iter()
        .zip(&observed.samples)
        .map(|(r, o)| (r.re - o.re).abs())
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .unwrap();
    let expected = reference.samples[index].re;
    println!(
        "{name}: {} of {} over bound ({}), max |error| {error:.9e} A at {:.9e} s, ref {expected:.12e} A, observed {:.12e} A, bound {:.9e} A",
        result.mismatch_count, result.points, if result.passes() { "PASS" } else { "FAIL" },
        reference.sweep[index], observed.samples[index].re, LIMIT.bound(expected)
    );
    result.passes()
}

fn pair(dir: &Path, case: &str, trace: Trace) -> [Signal; 2] {
    ["openvaf", "compactc"].map(|build| run(dir, case, build, "0.7", trace))
}

fn diagnose(dir: &Path, reference: &Signal, observed: &Signal) {
    let [adaptive_ref, adaptive_obs] = pair(dir, "adaptive", Trace::Accepted);
    // This separate device stamps nothing. Its debug output records each
    // evaluation at the attempted time, including retries between accepted points.
    let probe = dir.join("probe.va");
    fs::write(
        &probe,
        r#"`include "disciplines.vams"
module trial(g);
  inout g;
  electrical g;
  analog $debug("trial t=%.16e vg=%.16e", $abstime, V(g));
endmodule
"#,
    )
    .unwrap();
    compile_openvaf(required("OPENVAF_BIN"), &probe, &dir.join("probe.osdi")).unwrap();
    let [traced_ref, traced_obs] = pair(dir, "attempts", Trace::Attempts);
    assert!(
        adaptive_ref == traced_ref && adaptive_obs == traced_obs,
        "probe changed an accepted time or drain current"
    );
    // Same nominal VD. The log records how ngspice parsed each spelling.
    let control = |case, grid| run(dir, case, "openvaf", "0.7000000000000000", grid);
    let adaptive_control = control("control", Trace::Accepted);
    let interpolated_control = control("control-grid", Trace::FivePs(None));
    compare("OpenVAF VD spelling", reference, &interpolated_control);
    compare(
        "OpenVAF control vs original compactc",
        &interpolated_control,
        observed,
    );
    if adaptive_control.sweep.len() == adaptive_obs.sweep.len() {
        let max_dt = adaptive_control
            .sweep
            .iter()
            .zip(&adaptive_obs.sweep)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f64::max);
        println!("OpenVAF control vs compactc: max accepted-time difference {max_dt:.6e} s");
    }
    if let Some(i) = adaptive_ref
        .sweep
        .iter()
        .zip(&adaptive_obs.sweep)
        .position(|(r, o)| (r - o).abs() > TIME_EPS)
    {
        println!("First accepted times differing by > {TIME_EPS:e} s at index {i}");
        for (name, s) in [
            ("openvaf", adaptive_ref),
            ("compactc", adaptive_obs),
            ("openvaf control", adaptive_control),
        ] {
            for j in [i - 1, i] {
                if let (Some(t), Some(v)) = (s.sweep.get(j), s.samples.get(j)) {
                    println!("{name}[{j}]: {t:.15e} s, {:.12e} A", v.re);
                }
            }
        }
    } else {
        println!("No accepted times differ by > {TIME_EPS:e} s in the common prefix");
    }
}

#[test]
fn site_spinit_cannot_shadow_the_model_in_the_deck() {
    let Some(harness) = Harness::for_test() else {
        return;
    };
    let scratch = common::Scratch::new("transient-spinit");
    let dir = scratch.path();
    // Both libraries register the same device name. Its current identifies
    // which one ngspice actually instantiated.
    for (library, amps) in [("site", 1), ("requested", 2)] {
        let source = format!(
            r#"`include "disciplines.vams"
module startup_probe(p, n);
    inout p, n;
    electrical p, n;
    analog I(p, n) <+ {amps};
endmodule
"#
        );
        codegen::compile_source(
            "probe.va",
            &source,
            &dir.join(format!("{library}.osdi")),
            &codegen::Options::default(),
        )
        .unwrap();
    }
    scratch.write("scripts/spinit", "osdi ./site.osdi\n");
    scratch.write(
        "deck.cir",
        "Startup probe
.control
pre_osdi ./requested.osdi
op
set filetype=ascii
write probe.raw i(vd)
quit
.endc
.model m startup_probe
N1 d 0 m
Vd d 0 1
.end
",
    );
    simulate(
        Command::new(harness.ngspice().path())
            .env("SPICE_LIB_DIR", dir)
            .env("SPICE_SCRIPTS", dir.join("scripts")),
        dir,
    );
    let plot = RawData::parse(&fs::read(dir.join("probe.raw")).unwrap()).unwrap();
    assert_eq!(plot.signal("i(vd)").unwrap().samples[0].re, -2.0);
}

#[test]
#[ignore = "needs external downloads; run scripts/bsimcmg-transient.sh"]
fn reduced_transient_and_refinement() {
    let source = required("BSIMCMG_SOURCE");
    let dir = required("BSIMCMG_RESULTS");
    let text = fs::read_to_string(&source).unwrap();
    codegen::compile_source(
        source.to_str().unwrap(),
        &text,
        &dir.join("compactc.osdi"),
        &codegen::Options::default(),
    )
    .unwrap_or_else(|err| panic!("compactc: {err:?}"));
    compile_openvaf(required("OPENVAF_BIN"), &source, &dir.join("openvaf.osdi")).unwrap();

    let [reference, observed] = pair(&dir, "original", Trace::FivePs(None));
    compare("original", &reference, &observed);

    diagnose(&dir, &reference, &observed);

    let [coarse_ref, coarse_obs] = pair(&dir, "cap", Trace::FivePs(Some("0.05p")));
    let [fine_ref, fine_obs] = pair(&dir, "refined", Trace::FivePs(Some("0.025p")));
    let checks = [
        compare("0.05 ps", &coarse_ref, &coarse_obs),
        compare("0.025 ps", &fine_ref, &fine_obs),
        compare("OpenVAF refinement", &fine_ref, &coarse_ref),
        compare("compactc refinement", &fine_obs, &coarse_obs),
    ];
    assert!(
        checks.iter().all(|&pass| pass),
        "capped transient or refinement exceeded the current bound"
    );
}
