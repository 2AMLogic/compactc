//! The optional terminal and the step bound in the external simulator, run
//! as a black box: ngspice tells `setup_instance` how many terminals it
//! connected, and `$port_connected` reads it; and it honours the step bound
//! a library stores through §5.1.20, where an infinite bound binds nothing.
//!
//! The transient runs here go through no `.option interp`, so that the plot
//! holds the time points the simulator accepted rather than a print grid.
//!
//! Without ngspice the test skips unless `COMPACTC_REQUIRE_NGSPICE` is set.
//! A simulator that refuses an OSDI instance line short of a terminal, as
//! ngspice 42 does, cannot leave a port open: the open-terminal legs are
//! skipped there, with a line that says so.

mod common;

use std::path::Path;
use std::process::Command;

use common::Scratch;
use compactc::codegen;
use compactc_harness::{Analysis, Deck, Harness, RawData, RawFormat};

/// A 1 kOhm resistor between `p` and `n` while `n` is connected, and of
/// twice the value from `p` to the ground while it is left open.
const OPTIONAL_TERMINAL: &str = concat!(
    "`include \"disciplines.vams\"\n",
    "module optional_load(p, n);\n",
    "  inout p, n;\n",
    "  electrical p, n;\n",
    "  analog begin\n",
    "    if ($port_connected(n)) begin\n",
    "      I(p, n) <+ V(p, n) / 1k;\n",
    "    end else begin\n",
    "      I(p) <+ V(p) / 2k;\n",
    "    end\n",
    "  end\n",
    "endmodule\n",
);

/// A 1 kOhm resistor whose analog block also holds `step`, a
/// `$bound_step` statement or nothing.
fn bounded_resistor(step: &str) -> String {
    format!(
        concat!(
            "`include \"disciplines.vams\"\n",
            "module bounded(p, n);\n",
            "  inout p, n;\n",
            "  electrical p, n;\n",
            "  analog begin\n",
            "    I(p, n) <+ V(p, n) / 1k;\n",
            "    {step}\n",
            "  end\n",
            "endmodule\n",
        ),
        step = step,
    )
}

/// Runs `deck` through ngspice as the harness does, but without the
/// `.option interp` the harness adds to a transient deck, so the plot holds
/// the time points the simulator accepted. The file is read in ASCII, as
/// ngspice streams binary rows while it runs.
fn accepted(harness: &Harness, deck: &Deck, analysis: &Analysis) -> RawData {
    let text = deck
        .render(analysis, RawFormat::Ascii)
        .unwrap()
        .replace(".option interp\n", "");
    assert!(!text.contains("interp"));
    let scratch = Scratch::new("ngspice-steps");
    let deck_path = scratch.write("deck.cir", &text);
    let raw_path = scratch.path().join("plot.raw");
    let output = Command::new(harness.ngspice().path())
        .args(["-n", "-b", "-r"])
        .arg(&raw_path)
        .arg(&deck_path)
        .output()
        .expect("run ngspice");
    assert!(
        output.status.success(),
        "ngspice failed on\n{text}\n{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let bytes = std::fs::read(&raw_path).expect("ngspice writes the plot");
    RawData::parse(&bytes).expect("the plot reads")
}

#[test]
fn ngspice_tells_the_library_which_terminals_it_connected() {
    let Some(harness) = Harness::for_test() else {
        return;
    };
    let scratch = Scratch::new("ngspice-port-connected");
    let library = scratch.path().join("optional_load.osdi");
    codegen::compile_source(
        "optional_load.va",
        OPTIONAL_TERMINAL,
        &library,
        &codegen::Options::default(),
    )
    .unwrap();
    // The source drives `p`; `n` is given, or left open at the end of the
    // instance line, which the simulator then connects to a node of its own.
    let deck = |terminals: &str| {
        Deck::new("optional terminal")
            .pre_osdi(&library)
            .line("V1 p 0 1")
            .line(format!("N1 {terminals} optional_load"))
            .line(".model optional_load optional_load")
            .saves(["i(v1)"])
    };
    // Connected: 1 V over 1 kOhm, leaving `p` for `n`.
    let plot = harness.run(&deck("p 0"), &Analysis::Op).unwrap();
    let current = plot.signal("i(v1)").unwrap().samples[0].re;
    eprintln!("port connected check: i(v1) = {current}");
    assert!((current + 1e-3).abs() < 1e-9, "{current}");
    let mut cases = vec![("p 0", -1e-3)];
    // Open: 1 V over 2 kOhm, from `p` to the ground. The library loaded and
    // ran above, so this refusal is of the short instance line alone.
    match harness.run(&deck("p"), &Analysis::Op) {
        Ok(plot) => {
            let current = plot.signal("i(v1)").unwrap().samples[0].re;
            eprintln!("port open check: i(v1) = {current}");
            assert!((current + 0.5e-3).abs() < 1e-9, "{current}");
            cases.push(("p", -0.5e-3));
        }
        Err(error)
            if error
                .to_string()
                .contains("could not find a valid modelname") =>
        {
            eprintln!(
                "port open check: SKIPPED, this ngspice refuses an OSDI instance line \
                 short of a terminal"
            );
        }
        Err(error) => panic!("the open terminal: {error}"),
    }
    // The same at every point of a transient run, where the simulator
    // evaluates the device again and again.
    for (terminals, expected) in cases {
        let plot = accepted(
            &harness,
            &deck(terminals),
            &Analysis::Tran {
                step: 1e-5,
                stop: 1e-4,
            },
        );
        let current = plot.signal("i(v1)").unwrap();
        assert_eq!(current.samples.len(), plot.points());
        for (time, sample) in current.sweep.iter().zip(&current.samples) {
            assert!(
                (sample.re - expected).abs() < 1e-9,
                "at {time} s: {} vs {expected}",
                sample.re
            );
        }
    }
}

#[test]
fn ngspice_honours_the_step_bound_the_library_stores() {
    let Some(harness) = Harness::for_test() else {
        return;
    };
    let scratch = Scratch::new("ngspice-bound-step");
    // The bound runs in every evaluation; never, as the bias stays at 1 V,
    // so the library stores an infinite bound; and no `$bound_step` at all.
    let mut libraries = Vec::new();
    for (name, step) in [
        ("always", "$bound_step(1e-6);"),
        ("never", "if (V(p, n) > 1e3) $bound_step(1e-6);"),
        ("plain", ""),
    ] {
        let library = scratch.path().join(format!("{name}.osdi"));
        codegen::compile_source(
            &format!("{name}.va"),
            &bounded_resistor(step),
            &library,
            &codegen::Options::default(),
        )
        .unwrap();
        libraries.push(library);
    }
    let deck = |library: &Path| {
        Deck::new("step bound")
            .pre_osdi(library)
            .line("V1 p 0 1")
            .line("N1 p 0 bounded")
            .line(".model bounded bounded")
            .saves(["v(p)"])
    };
    let analysis = Analysis::Tran {
        step: 1e-4,
        stop: 1e-3,
    };
    // The time points the simulator accepted: how many, and its largest step.
    let steps = |library: &Path| {
        let plot = accepted(&harness, &deck(library), &analysis);
        let time = plot.sweep().expect("the sweep is time");
        let largest = time
            .windows(2)
            .map(|pair| pair[1] - pair[0])
            .inspect(|&delta| assert!(delta > 0.0))
            .fold(0.0, f64::max);
        eprintln!(
            "{}: {} accepted points, largest step {largest:e}",
            library.file_stem().unwrap().to_string_lossy(),
            time.len()
        );
        (time.len(), largest)
    };
    let [always, never, plain] = &libraries[..] else {
        panic!("three libraries")
    };
    // Every step of the bounded run is at most the bound, so a millisecond
    // takes at least a thousand of them.
    let (points, largest) = steps(always);
    assert!(largest <= 1e-6 * (1.0 + 1e-9), "{largest:e}");
    assert!(points >= 1000, "{points}");
    // An infinite bound, which an evaluation that runs no call stores, binds
    // nothing: the simulator takes the steps it takes without a bound.
    let never = steps(never);
    let plain = steps(plain);
    assert!(never.1 > 1e-6, "{:e}", never.1);
    assert!(plain.1 > 1e-6, "{:e}", plain.1);
    assert_eq!(never, plain);
}
