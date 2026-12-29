use std::f64::consts::TAU;
use std::path::{Path, PathBuf};
use std::process::{id, Command};
use std::time::{Duration, Instant};

use compactc_harness::{Analysis, Compare, Deck, Error, Harness, Ngspice, RawFormat, Tolerance};

fn harness() -> Option<Harness> {
    let harness = Harness::for_test()?;
    eprintln!("running with {}", harness.ngspice().path().display());
    Some(harness)
}

fn rc_low_pass(source: &str, resistor: &str) -> Deck {
    Deck::new("rc low-pass")
        .line(source)
        .line(resistor)
        .line("C1 out 0 1u")
        .saves(["v(out)", "i(v1)"])
}

fn close(actual: f64, expected: f64, tolerance: f64) -> bool {
    (actual - expected).abs() <= tolerance
}

#[test]
fn missing_ngspice_only_fails_when_required() {
    // Run a real test in isolation without changing the other tests' environment.
    let mut test = Command::new(std::env::current_exe().unwrap());
    test.args(["--exact", "dc_ac_and_op_runs_parse", "--nocapture"])
        .env_remove("NGSPICE_BIN")
        .env_remove("COMPACTC_REQUIRE_NGSPICE")
        .env("PATH", "");

    let optional = test.output().unwrap();
    let stderr = String::from_utf8_lossy(&optional.stderr);
    assert!(optional.status.success(), "{stderr}");
    assert!(stderr.contains("skipping: no ngspice"), "{stderr}");

    let required = test.env("COMPACTC_REQUIRE_NGSPICE", "1").output().unwrap();
    let stderr = String::from_utf8_lossy(&required.stderr);
    assert!(!required.status.success(), "{stderr}");
    assert!(stderr.contains("COMPACTC_REQUIRE_NGSPICE"), "{stderr}");
}

#[test]
fn a_transient_run_parses_the_time_grid_and_the_saved_vectors() {
    let Some(harness) = harness() else { return };
    let deck = rc_low_pass("V1 in 0 PULSE(0 1 0 1n 1n 10m 20m)", "R1 in out 1k")
        .line(".option reltol=1e-6 abstol=1e-12");
    let plot = harness
        .run(
            &deck,
            &Analysis::Tran {
                step: 1e-3,
                stop: 1e-2,
            },
        )
        .unwrap();
    assert_eq!(plot.plot_name(), "Transient Analysis");
    assert!(!plot.is_complex());
    assert_eq!(plot.points(), 11);
    let sweep = plot.sweep().unwrap();
    assert!(close(sweep[0], 0.0, 1e-15));
    assert!(close(sweep[10], 1e-2, 1e-12));
    let out = plot.signal("v(out)").unwrap();
    let current = plot.signal("i(v1)").unwrap();
    let tau = 1e-3;
    for (index, time) in sweep.iter().enumerate() {
        let expected = 1.0 - (-time / tau).exp();
        assert!(
            close(out.samples[index].re, expected, 5e-4),
            "v(out) at {time}: {}",
            out.samples[index].re
        );
        if index == 0 {
            assert!(close(out.samples[0].re, 0.0, 1e-12));
            assert!(close(current.samples[0].re, 0.0, 1e-12));
            continue;
        }
        assert!(
            close(
                current.samples[index].re.abs(),
                (1.0 - expected) / 1e3,
                5e-7
            ),
            "i(v1) at {time}: {}",
            current.samples[index].re
        );
    }
}

#[test]
fn dc_ac_and_op_runs_parse() {
    let Some(harness) = harness() else { return };

    let divider = Deck::new("divider")
        .line("V1 in 0 1")
        .line("R1 in out 1k")
        .line("R2 out 0 1k")
        .saves(["v(out)", "i(v1)"]);
    let plot = harness
        .run(
            &divider,
            &Analysis::Dc {
                source: "V1".to_owned(),
                start: 0.0,
                stop: 5.0,
                step: 1.0,
            },
        )
        .unwrap();
    assert_eq!(plot.plot_name(), "DC transfer characteristic");
    assert_eq!(plot.points(), 6);
    let sweep = plot.sweep().unwrap();
    assert_eq!(sweep, [0.0, 1.0, 2.0, 3.0, 4.0, 5.0]);
    let out = plot.signal("v(out)").unwrap();
    for (index, value) in sweep.iter().enumerate() {
        assert!(close(out.samples[index].re, 0.5 * value, 1e-12));
    }

    let descending = harness
        .run(
            &divider,
            &Analysis::Dc {
                source: "V1".to_owned(),
                start: 1.0,
                stop: 0.0,
                step: -0.5,
            },
        )
        .unwrap();
    assert_eq!(descending.sweep().unwrap(), [1.0, 0.5, 0.0]);
    assert_eq!(
        descending
            .signal("v(out)")
            .unwrap()
            .samples
            .iter()
            .map(|sample| sample.re)
            .collect::<Vec<_>>(),
        [0.5, 0.25, 0.0]
    );

    let plot = harness.run(&divider, &Analysis::Op).unwrap();
    assert_eq!(plot.plot_name(), "Operating Point");
    assert_eq!(plot.points(), 1);
    assert_eq!(plot.sweep(), None);
    assert!(close(
        plot.signal("v(out)").unwrap().samples[0].re,
        0.5,
        1e-12
    ));
    assert!(close(
        plot.signal("i(v1)").unwrap().samples[0].re,
        -5e-4,
        1e-12
    ));

    let deck = rc_low_pass("V1 in 0 AC 1", "R1 in out 1k");
    let plot = harness
        .run(
            &deck,
            &Analysis::Ac {
                scale: compactc_harness::AcScale::Dec,
                points: 2,
                start: 1e3,
                stop: 1e5,
            },
        )
        .unwrap();
    assert_eq!(plot.plot_name(), "AC Analysis");
    assert!(plot.is_complex());
    assert_eq!(plot.points(), 5);
    let sweep = plot.sweep().unwrap();
    assert!(close(sweep[0], 1e3, 1e-9));
    assert!(close(sweep[4], 1e5, 1e-3));
    let out = plot.signal("v(out)").unwrap();
    for (index, frequency) in sweep.iter().enumerate() {
        let expected = 1.0 / (1.0 + (TAU * frequency * 1e-3).powi(2)).sqrt();
        let sample = out.samples[index];
        assert!(
            close(sample.re.hypot(sample.im), expected, 1e-6),
            "v(out) at {frequency} Hz: {sample:?}"
        );
        assert!(sample.im < 0.0 && sample.re > 0.0);
    }
}

#[test]
fn ascii_and_binary_runs_of_one_deck_agree() {
    let Some(harness) = harness() else { return };
    let ascii_harness = harness.clone().raw_format(RawFormat::Ascii);

    let deck = rc_low_pass("V1 in 0 AC 1", "R1 in out 1k");
    let analysis = Analysis::Ac {
        scale: compactc_harness::AcScale::Dec,
        points: 10,
        start: 1.0,
        stop: 1e6,
    };
    let compare = Compare::new(Tolerance::new(1e-15, 1e-12));
    let report = compare
        .plots(
            &harness.run(&deck, &analysis).unwrap(),
            &ascii_harness.run(&deck, &analysis).unwrap(),
        )
        .unwrap();
    assert!(report.passes(), "{report}");

    let divider = Deck::new("divider")
        .line("V1 in 0 1")
        .line("R1 in out 1k")
        .line("R2 out 0 1k")
        .saves(["v(out)", "i(v1)"]);
    let analysis = Analysis::Dc {
        source: "V1".to_owned(),
        start: 0.0,
        stop: 5.0,
        step: 0.5,
    };
    let report = compare
        .plots(
            &harness.run(&divider, &analysis).unwrap(),
            &ascii_harness.run(&divider, &analysis).unwrap(),
        )
        .unwrap();
    assert!(report.passes(), "{report}");
    let report = compare
        .plots(
            &harness.run(&divider, &Analysis::Op).unwrap(),
            &ascii_harness.run(&divider, &Analysis::Op).unwrap(),
        )
        .unwrap();
    assert!(report.passes(), "{report}");
}

#[test]
fn a_transient_run_reports_the_interpolated_grid_whatever_the_format_asked_for() {
    let Some(harness) = harness() else { return };
    let deck = rc_low_pass("V1 in 0 PULSE(0 1 0 1n 1n 10m 20m)", "R1 in out 1k");
    let analysis = Analysis::Tran {
        step: 1e-3,
        stop: 1e-2,
    };
    let reference = harness.run(&deck, &analysis).unwrap();
    let binary_asked = harness
        .clone()
        .raw_format(RawFormat::Binary)
        .run(&deck, &analysis)
        .unwrap();
    let report = Compare::new(Tolerance::new(0.0, 0.0))
        .plots(&reference, &binary_asked)
        .unwrap();
    assert!(report.passes(), "{report}");
    assert!(reference
        .signal("v(out)")
        .unwrap()
        .samples
        .iter()
        .any(|sample| sample.re > 0.9));
}

#[test]
fn a_differential_run_passes_for_identical_decks_and_fails_for_a_changed_resistor() {
    let Some(harness) = harness() else { return };
    let source = "V1 in 0 PULSE(0 1 0 1n 1n 10m 20m)";
    let reference = rc_low_pass(source, "R1 in out 1k");
    let candidate = rc_low_pass(source, "R1 in out 2k");
    let analysis = Analysis::Tran {
        step: 1e-3,
        stop: 1e-2,
    };
    let compare = Compare::new(Tolerance::new(1e-9, 1e-6));

    let report = harness
        .compare(&reference, &reference, &analysis, &compare)
        .unwrap();
    assert!(report.passes(), "{report}");
    assert_eq!(report.mismatch_count(), 0);

    let report = harness
        .compare(&reference, &candidate, &analysis, &compare)
        .unwrap();
    assert!(!report.passes());
    let names: Vec<&str> = report
        .signals
        .iter()
        .map(|signal| signal.name.as_str())
        .collect();
    assert_eq!(names, ["v(out)", "i(v1)"]);
    assert!(
        report
            .signals
            .iter()
            .all(|signal| signal.mismatch_count > 0),
        "{report}"
    );
    assert!(report.to_string().contains("FAIL"));
}

#[test]
fn missing_requested_vectors_fail_on_either_deck() {
    let Some(harness) = harness() else { return };
    let divider = Deck::new("divider")
        .line("V1 in 0 1")
        .line("R1 in out 1k")
        .line("R2 out 0 1k");
    let correct = divider.clone().saves(["V(IN)", "v(out)"]);
    let compare = Compare::new(Tolerance::new(1e-9, 1e-6));
    for name in ["v(ouut)", "i(not_a_source)"] {
        let misspelled = divider.clone().saves(["v(in)", name]);
        for (reference, candidate) in [(&misspelled, &correct), (&correct, &misspelled)] {
            let err = harness
                .compare(reference, candidate, &Analysis::Op, &compare)
                .unwrap_err();
            assert!(
                matches!(&err, Error::MissingSavedVector { name: missing } if missing == name),
                "{err}"
            );
        }
    }
    let misspelled = divider.line(".save v(in) v(ouut)");
    let err = harness.run(&misspelled, &Analysis::Op).unwrap_err();
    assert!(matches!(err, Error::MissingSavedVector { .. }), "{err}");
}

#[cfg(unix)]
fn relative_to_caller(path: &Path) -> PathBuf {
    let absolute = std::path::absolute(path).unwrap();
    let caller = std::env::current_dir().unwrap();
    let mut relative = PathBuf::new();
    for _ in caller.components().skip(1) {
        relative.push("..");
    }
    relative.join(absolute.strip_prefix("/").unwrap())
}

#[cfg(unix)]
#[test]
fn relative_binary_and_path_entries_work_from_the_scratch_directory() {
    let Some(harness) = harness() else { return };
    let binary = relative_to_caller(harness.ngspice().path());
    let deck = Deck::new("relative binary")
        .line("V1 in 0 1")
        .line("R1 in 0 1k")
        .saves(["v(in)"]);
    let explicit = Ngspice::discover(Some(binary.as_os_str()), None)
        .unwrap()
        .unwrap();
    assert!(Harness::new(explicit).run(&deck, &Analysis::Op).is_ok());
    if binary.file_name().unwrap() == "ngspice" {
        let path = std::env::join_paths([binary.parent().unwrap()]).unwrap();
        let found = Ngspice::discover(None, Some(&path)).unwrap().unwrap();
        assert!(Harness::new(found).run(&deck, &Analysis::Op).is_ok());
    }
}

#[test]
fn a_missing_osdi_library_is_a_failure_not_a_hang() {
    let Some(harness) = harness() else { return };
    let missing = std::env::temp_dir().join(format!("compactc-harness-missing-{}.osdi", id()));
    assert!(!missing.exists());
    let deck = Deck::new("osdi probe")
        .pre_osdi(&missing)
        .line("V1 in 0 1")
        .line("R1 in 0 1k")
        .saves(["v(in)"]);
    let started = Instant::now();
    let err = harness.run(&deck, &Analysis::Op).unwrap_err();
    assert!(matches!(err, Error::Failed { .. }), "{err}");
    assert!(err.to_string().contains("OSDI load failure"), "{err}");
    assert!(err.to_string().contains("Error opening osdi lib"), "{err}");
    assert!(err.to_string().contains("set NGSPICE_BIN"), "{err}");
    assert!(err.to_string().contains("exit code 0"), "{err}");
    assert!(err.to_string().contains("output tail:"), "{err}");
    assert!(started.elapsed() < Duration::from_secs(30));
    #[cfg(unix)]
    {
        let relative = relative_to_caller(&missing);
        let deck = Deck::new("relative missing library")
            .pre_osdi(relative)
            .line("V1 in 0 1")
            .line("R1 in 0 1k");
        let err = harness.run(&deck, &Analysis::Op).unwrap_err();
        assert!(err.to_string().contains("OSDI load failure"), "{err}");
        assert!(
            err.to_string()
                .contains(missing.file_name().unwrap().to_str().unwrap()),
            "{err}"
        );
    }
}

#[test]
fn a_simulator_that_dies_is_a_failure() {
    let Some(harness) = harness() else { return };
    let deck = Deck::new("bad deck")
        .line("X1 in 0 no-such-model")
        .saves(["v(in)"]);
    let err = harness.run(&deck, &Analysis::Op).unwrap_err();
    assert!(
        matches!(err, Error::Failed { .. } | Error::NoRawFile { .. }),
        "{err}"
    );
}

#[test]
fn a_run_that_outlives_the_timeout_is_killed() {
    let Some(harness) = harness() else { return };
    let harness = harness.timeout(Duration::from_millis(500));
    let deck = Deck::new("slow")
        .line("V1 in 0 SIN(0 1 1k)")
        .line("R1 in 0 1k")
        .saves(["v(in)"]);
    let started = Instant::now();
    let err = harness
        .run(
            &deck,
            &Analysis::Tran {
                step: 1.0,
                stop: 1e12,
            },
        )
        .unwrap_err();
    assert!(matches!(err, Error::Timeout { .. }), "{err}");
    assert!(started.elapsed() < Duration::from_secs(20));
}
