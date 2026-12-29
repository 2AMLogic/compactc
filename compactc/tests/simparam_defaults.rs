//! Parameter defaults that read `$simparam` (Accellera Verilog-AMS LRM,
//! 9.15), on `fixtures/osdi/simparam_resistor.va` and small sources written
//! here: resolved when the model is set up, in-process. When `OPENVAF_BIN`
//! is set, ngspice also compares the fixture with the same source compiled by
//! that compiler; without ngspice that test skips unless
//! `COMPACTC_REQUIRE_NGSPICE` is set.

mod common;

use std::path::{Path, PathBuf};

use common::Scratch;
use compactc::codegen;
use compactc::osdi::{Device, EvalError, Library};
use compactc_harness::{compile_openvaf, Analysis, Deck, Error, Harness, Tolerance};

const MODEL: &str = include_str!("fixtures/osdi/simparam_resistor.va");

fn compiled(source: &str) -> (Scratch, PathBuf) {
    let scratch = Scratch::new("simparam");
    let library = scratch.path().join("model.osdi");
    codegen::compile_source("model.va", source, &library, &codegen::Options::default()).unwrap();
    (scratch, library)
}

/// A module of one conductance, `g`, after the declarations.
fn module(declarations: &str, g: &str) -> String {
    format!(
        "`include \"disciplines.vams\"\nmodule m(p, n);\n inout p, n;\n electrical p, n;\n\
         {declarations}\n analog I(p, n) <+ V(p, n) * ({g});\nendmodule\n"
    )
}

type Values<'a> = &'a [(&'a str, f64)];

/// The conductance of the device set up with the values of the model and the
/// instance and the simulation parameters, or why the setup failed.
fn conductance(
    library: &Library,
    model: Values<'_>,
    instance: Values<'_>,
    sim_params: Values<'_>,
) -> Result<f64, String> {
    let descriptor = library.descriptor(0).unwrap();
    match Device::setup_with(descriptor, 300.15, model, instance, sim_params) {
        Ok(mut device) => {
            Ok(device.evaluate(&[1.0, 0.0]).unwrap().residuals().unwrap()[0].resistive)
        }
        Err(EvalError::Setup {
            errors, messages, ..
        }) => {
            let out_of_range = errors.iter().filter_map(|error| error.parameter_id);
            let mut why: Vec<String> = out_of_range
                .filter_map(|id| descriptor.param_opvar().nth(id as usize))
                .map(|entry| format!("out of range: {}", entry.name().unwrap()))
                .collect();
            why.extend(messages.into_iter().map(|(message, _)| message));
            Err(why.join("\n"))
        }
        Err(error) => Err(error.to_string()),
    }
}

fn close(found: Result<f64, String>, expected: f64) {
    let found = found.unwrap();
    assert!(
        Tolerance::new(0.0, 1e-12).allows(found, expected),
        "{found}, expected {expected}"
    );
}

#[test]
fn the_fallback_a_supplied_value_and_a_given_value_take_precedence_in_turn() {
    let (_scratch, path) = compiled(MODEL);
    let library = Library::open(path).unwrap();
    let g = |model: Values<'_>, instance: Values<'_>, sim: Values<'_>| {
        conductance(&library, model, instance, sim)
    };
    // gain = 2 * 0.5, r = 100 * 1; gmin is excluded from r, not reached, and
    // its fallback 0 is outside its range.
    let supplied_gmin = [("gmin", 1e-3)];
    close(g(&[], &[], &supplied_gmin), 1.0 / 100.0 + 1e-3);
    let supplied = [("gmin", 1e-3), ("scale", 4.0), ("gain", 2.0)];
    close(g(&[], &[], &supplied), 4.0 / 400.0 + 1e-3);
    close(
        g(
            &[("scale", 2.0), ("gmin", 5e-3), ("gain", 3.0)],
            &[],
            &supplied,
        ),
        3.0 / 200.0 + 5e-3,
    );
    close(
        g(&[("gain", 3.0)], &[("gain", 8.0)], &supplied),
        8.0 / 400.0 + 1e-3,
    );
}

#[test]
fn ranges_apply_to_the_resolved_value() {
    let (_scratch, path) = compiled(MODEL);
    let library = Library::open(path).unwrap();
    let why =
        |model: Values<'_>, sim: Values<'_>| conductance(&library, model, &[], sim).unwrap_err();
    // The fallback of `gmin`.
    assert!(why(&[], &[]).contains("out of range: gmin"));
    assert!(why(&[], &[("gmin", 1.0), ("scale", -1.0)]).contains("out of range: scale"));
    assert!(why(&[], &[("gmin", 1.0), ("gain", 6.0)]).contains("out of range: gain"));
    // `r` excludes the resolved `gmin`.
    assert!(why(&[], &[("gmin", 100.0)]).contains("out of range: r"));
}

#[test]
fn param_given_is_false_for_a_default_from_either_source() {
    let (_scratch, path) = compiled(&module(
        " parameter real a = $simparam(\"a\", 2.0);",
        "$param_given(a) ? 100.0 + a : a",
    ));
    let library = Library::open(path).unwrap();
    close(conductance(&library, &[], &[], &[]), 2.0);
    close(conductance(&library, &[], &[], &[("a", 3.0)]), 3.0);
    close(
        conductance(&library, &[("a", 4.0)], &[], &[("a", 3.0)]),
        104.0,
    );
}

#[test]
fn a_missing_simulation_parameter_is_named_only_where_a_default_needs_it() {
    let (_scratch, path) = compiled(&module(
        " parameter real a = $simparam(\"need_a\") from (0:inf);\n\
         parameter real twice = 2.0 * a from (0:inf);\n\
         (* type = \"instance\" *) parameter real b = $simparam(\"need_b\") from (0:inf);\n\
         parameter integer pick = 0;\n\
         parameter real c = pick ? $simparam(\"need_c\") : 1.0;",
        "a + twice + b + c",
    ));
    let library = Library::open(path).unwrap();
    let g = |model: Values<'_>, instance: Values<'_>, sim: Values<'_>| {
        conductance(&library, model, instance, sim)
    };
    let all = [("need_a", 1.0), ("need_b", 10.0)];
    close(g(&[], &[], &all), 14.0);
    // Given on the model or the instance, the name is not needed.
    close(g(&[("a", 1.0), ("b", 10.0)], &[], &[]), 14.0);
    close(g(&[("a", 1.0)], &[("b", 10.0)], &[]), 14.0);
    for (model, instance, name) in [
        (&[("b", 10.0)][..], &[][..], "need_a"),
        (&[("a", 1.0)][..], &[][..], "need_b"),
        (
            &[("a", 1.0), ("b", 1.0), ("pick", 1.0)][..],
            &[][..],
            "need_c",
        ),
    ] {
        let why = g(model, instance, &[]).expect_err(name);
        assert!(why.contains(&format!("$simparam(\"{name}\")")), "{why}");
        assert!(!why.contains("out of range"), "{why}");
    }
    // `twice` still reads the default of `a` where `twice` alone is left out.
    let why = g(&[("b", 1.0), ("twice", 1.0)], &[], &[]).unwrap_err();
    assert!(why.contains("need_a"), "{why}");
}

#[test]
fn a_default_that_reads_the_circuit_or_a_local_parameter_that_reads_simparam_is_refused() {
    for (declarations, expected) in [
        (
            " parameter real a = $simparam(\"a\", 1.0) + V(p, n);",
            "not a constant expression",
        ),
        (
            " parameter real a = $simparam(\"a\", I(p, n));",
            "not a constant expression",
        ),
        (
            " parameter real a = $simparam(\"a\", $temperature);",
            "not a constant expression",
        ),
        (
            " localparam real a = $simparam(\"a\", 1.0);",
            "the local parameter `a` reads `$simparam`",
        ),
        (
            " parameter real a = 1.0 from (0:$simparam(\"a\", 2.0));",
            "not a constant expression",
        ),
    ] {
        let scratch = Scratch::new("simparam-refused");
        let library = scratch.path().join("model.osdi");
        let error = codegen::compile_source(
            "model.va",
            &module(declarations, "a"),
            &library,
            &codegen::Options::default(),
        )
        .expect_err(declarations);
        let text = format!("{error}");
        assert!(text.contains(expected), "{declarations}: {text}");
        assert!(text.contains("model.va:5:"), "{declarations}: {text}");
    }
}

#[test]
fn a_local_parameter_may_read_a_parameter_that_depends_on_the_simulator() {
    let (_scratch, path) = compiled(&module(
        " parameter real a = $simparam(\"a\", 2.0);\n\
         localparam real b = 10.0 * a from (0:inf);\n\
         parameter real c = b + 1.0;",
        "b + c",
    ));
    let library = Library::open(path).unwrap();
    close(conductance(&library, &[], &[], &[]), 41.0);
    close(conductance(&library, &[], &[], &[("a", 3.0)]), 61.0);
}

/// The current into the resistor at 1 V with the fixture of `library`.
fn current(harness: &Harness, library: &Path, options: &str) -> Result<f64, Error> {
    let deck = Deck::new("simparam")
        .line(format!(".option {options}"))
        .pre_osdi(library)
        .line("N1 a 0 res")
        .line(".model res simparam_resistor")
        .line("V1 a 0 1")
        .saves(["i(v1)"]);
    let plot = harness.run(
        &deck,
        &Analysis::Dc {
            source: "V1".to_owned(),
            start: 1.0,
            stop: 1.0,
            step: 1.0,
        },
    )?;
    Ok(-plot.signal("i(v1)").expect("the source").samples[0].re)
}

#[test]
fn the_reference_compiler_gives_the_same_current() {
    let Some(compiler) = std::env::var_os("OPENVAF_BIN") else {
        eprintln!("skipping: set OPENVAF_BIN to an external OpenVAF executable");
        return;
    };
    let Some(harness) = Harness::for_test() else {
        return;
    };
    let (scratch, library) = compiled(MODEL);
    let source = scratch.write("reference/simparam_resistor.va", MODEL);
    let external = scratch.path().join("reference/simparam_resistor.osdi");
    compile_openvaf(compiler, &source, &external).expect("run OPENVAF_BIN");
    for options in ["gmin=1e-12", "gmin=1e-6 scale=3"] {
        let expected = match current(&harness, &external, options) {
            Err(Error::Failed { status, output })
                if output.contains("NGSPICE only supports OSDI") =>
            {
                eprintln!("skipping: ngspice cannot load the OSDI version: {status}\n{output}");
                return;
            }
            result => result.unwrap(),
        };
        let found = current(&harness, &library, options).unwrap();
        assert!(
            Tolerance::new(1e-20, 1e-9).allows(found, expected),
            "{options}: compactc {found} A, OPENVAF_BIN {expected} A"
        );
    }
}

#[test]
fn info_shows_the_fallbacks_and_names_what_has_none() {
    let listing = |declarations: &str| {
        let (_scratch, path) = compiled(&module(declarations, "a"));
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_compactc"))
            .arg("info")
            .arg(path)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    let text = listing(" parameter real a = 2.0 * $simparam(\"need_a\", 3.0);");
    assert!(text.contains("\"setup_error\": null"), "{text}");
    assert!(text.contains("\"default\": 6.0, "), "{text}");
    let text = listing(" parameter real a = $simparam(\"need_a\");");
    assert!(text.contains("$simparam(\\\"need_a\\\")"), "{text}");
    assert!(text.contains("\"default\": null"), "{text}");
}
