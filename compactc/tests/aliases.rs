//! `aliasparam` and `localparam` (Accellera Verilog-AMS LRM, 3.4.5 and
//! 3.4.7): the names a parameter is set by, the value a local parameter
//! takes, and what is refused. The ngspice test skips without ngspice unless
//! `COMPACTC_REQUIRE_NGSPICE` is set.

mod common;

use common::Scratch;
use compactc::codegen;
use compactc::osdi::{Descriptor, Device, Library};
use compactc::preproc::{preprocess_source, Options as SourceOptions};
use compactc::sema::{self, Kind};
use compactc::syntax;
use compactc_harness::{Analysis, Deck, Harness};

/// A conductance that depends on every feature: two local parameters, one of
/// which a public default reads, a parameter with one alias for each of two
/// names on the model, one with two on the instance, and `$param_given`.
const ALIASED: &str = r#"
`include "disciplines.vams"

module aliased(p, n);
  inout p, n;
  electrical p, n;
  parameter real r = 1k from (0:inf);
  aliasparam res = r;
  aliasparam resistance = r;
  (* type = "instance" *) parameter real trise = 0.0;
  aliasparam dtemp = trise;
  aliasparam dta = trise;
  localparam real g0 = 1.0 / r;
  localparam integer k = 1.6, twice = 2 * k;
  localparam real scaled = g0 * (1.0 + trise) from [0:inf);
  parameter real gx = g0 * twice;

  analog I(p, n) <+ V(p, n) * (scaled * k * ($param_given(r) ? 1.0 : 3.0) + gx);
endmodule
"#;

/// The conductance of [`ALIASED`]: `k` is 2 and `twice` is 4.
fn conductance(r: f64, given: bool, trise: f64) -> f64 {
    let select = if given { 1.0 } else { 3.0 };
    (1.0 + trise) / r * 2.0 * select + 4.0 / r
}

fn compile(scratch: &Scratch) -> std::path::PathBuf {
    let library = scratch.path().join("aliased.osdi");
    codegen::compile_source(
        "aliased.va",
        ALIASED,
        &library,
        &codegen::Options::default(),
    )
    .unwrap_or_else(|err| panic!("the fixture compiles: {err}"));
    library
}

/// The current from `p` to `n` at 1 V across the device.
fn current(descriptor: Descriptor<'_>, model: &[(&str, f64)], instance: &[(&str, f64)]) -> f64 {
    let mut device = Device::setup(descriptor, 300.15, model, instance).unwrap();
    let mut point = device.evaluate(&[1.0, 0.0]).unwrap();
    point.residuals().unwrap()[0].resistive
}

#[test]
fn a_parameter_is_set_by_its_own_name_or_by_any_alias_of_it() {
    let scratch = Scratch::new("aliases-loader");
    let library = Library::open(compile(&scratch)).unwrap();
    let descriptor = library.descriptor(0).unwrap();

    // The table: the canonical name first, and no entry for a local.
    let table: Vec<Vec<String>> = descriptor
        .param_opvar()
        .map(|entry| entry.names().map(|name| name.unwrap().to_owned()).collect())
        .collect();
    assert_eq!(
        table,
        [
            vec!["trise", "dtemp", "dta"],
            vec!["m"],
            vec!["r", "res", "resistance"],
            vec!["gx"],
        ]
    );

    let near = |found: f64, expected: f64| {
        assert!(
            (found - expected).abs() <= 1e-12 * expected.abs(),
            "{found} vs {expected}"
        );
    };
    near(current(descriptor, &[], &[]), conductance(1e3, false, 0.0));
    // The local parameters follow `r`, and `$param_given(r)` holds
    // whichever name set it.
    for name in ["r", "res", "resistance"] {
        near(
            current(descriptor, &[(name, 500.0)], &[]),
            conductance(500.0, true, 0.0),
        );
    }
    for name in ["trise", "dtemp", "dta"] {
        near(
            current(descriptor, &[], &[(name, 0.5)]),
            conductance(1e3, false, 0.5),
        );
        near(
            current(descriptor, &[(name, 0.25)], &[]),
            conductance(1e3, false, 0.25),
        );
    }
}

#[test]
fn ngspice_sets_a_parameter_by_its_alias() {
    let Some(harness) = Harness::for_test() else {
        return;
    };
    let scratch = Scratch::new("aliases-ngspice");
    let library = compile(&scratch);
    let deck = |model: &str, instance: &str| {
        Deck::new("aliases")
            .pre_osdi(&library)
            .line("V1 a 0 1")
            .line(format!("N1 a 0 d {instance}"))
            .line(format!(".model d aliased {model}"))
            .saves(["i(v1)"])
    };
    let run = |model: &str, instance: &str| {
        let plot = harness.run(&deck(model, instance), &Analysis::Op).unwrap();
        plot.signal("i(v1)").unwrap().samples[0].re
    };
    let expected = -conductance(500.0, true, 0.5);
    let canonical = run("r=500", "trise=0.5");
    assert!(
        (canonical - expected).abs() <= 1e-9 * expected.abs(),
        "{canonical} vs {expected}"
    );
    for (model, instance) in [
        ("res=500", "dtemp=0.5"),
        ("resistance=500", "dta=0.5"),
        ("res=500 dta=0.5", ""),
    ] {
        assert_eq!(run(model, instance), canonical, "{model} / {instance}");
    }
}

/// The diagnostics of a module with the body `body`: the kind of each, the
/// text it is anchored at, and what it says.
fn refused(body: &str) -> Vec<(Kind, String, String)> {
    let text = format!(
        "`include \"disciplines.vams\"\nmodule m(p);\n  inout p;\n  electrical p;\n{body}\nendmodule\n"
    );
    let out = preprocess_source("m.va", &text, &SourceOptions::default()).unwrap();
    let parsed = syntax::parse(&out, &syntax::Options::default());
    assert!(!parsed.has_errors(), "{}", parsed.render(&out));
    let analyzed = sema::analyze(parsed.items(), &sema::Options::default());
    analyzed
        .diagnostics()
        .iter()
        .map(|diagnostic| {
            let span = diagnostic.span.expect("a located error");
            let map = out.source_map();
            let loc = map.lookup(span.lo).expect("the span starts in a file");
            let file = map.file(loc.file);
            let base = file.span().lo.0;
            let at = file.text()[span.lo.0 - base..span.hi.0 - base].to_owned();
            (diagnostic.kind, at, diagnostic.message.clone())
        })
        .collect()
}

#[test]
fn an_alias_is_used_nowhere_but_in_its_declaration() {
    for used in [
        "analog I(p) <+ V(p) / a;",
        "parameter real q = a; analog I(p) <+ V(p) * q;",
        "parameter real q = 1 from (0:a); analog I(p) <+ V(p) * q;",
        "localparam real q = a; analog I(p) <+ V(p) * q;",
        "analog I(p) <+ V(p) * $param_given(a);",
        "analog a = 1;",
        "analog function real f; input x; real x; f = x * a; endfunction\n analog I(p) <+ f(V(p));",
    ] {
        let found = refused(&format!(
            "  parameter real r = 1;\n  aliasparam a = r;\n  {used}"
        ));
        let [(Kind::Undeclared, at, message)] = &found[..] else {
            panic!("{used}: {found:?}");
        };
        assert_eq!(at, "a", "{used}");
        assert!(message.contains("is an alias of `r`"), "{used}: {message}");
    }
}

#[test]
fn an_alias_names_a_public_parameter_by_a_name_of_its_own() {
    for (body, kind, anchor) in [
        ("aliasparam a = nothing;", Kind::Undeclared, "nothing"),
        ("real v;\n aliasparam a = v;", Kind::Undeclared, "v"),
        (
            "parameter real r = 1; aliasparam a = r; aliasparam b = a;",
            Kind::Undeclared,
            "a",
        ),
        (
            "localparam real q = 1; aliasparam a = q;",
            Kind::Undeclared,
            "q",
        ),
        (
            "parameter real r = 1, s = 2; aliasparam s = r;",
            Kind::Redeclared,
            "s",
        ),
        (
            "parameter real r = 1; aliasparam p = r;",
            Kind::Redeclared,
            "p",
        ),
        (
            "parameter real r = 1; aliasparam v = r; real v;",
            Kind::Redeclared,
            "v",
        ),
        (
            "parameter real r = 1, s = 2; aliasparam a = r; aliasparam a = s;",
            Kind::Redeclared,
            "a",
        ),
    ] {
        let found = refused(body);
        let [(found_kind, at, _)] = &found[..] else {
            panic!("{body}: {found:?}");
        };
        assert_eq!((*found_kind, at.as_str()), (kind, anchor), "{body}");
    }
}

#[test]
fn a_local_parameter_is_not_assigned() {
    let found = refused("  localparam real q = 1;\n  analog q = 2;");
    let [(Kind::InvalidAssignment, at, message)] = &found[..] else {
        panic!("{found:?}");
    };
    assert_eq!(at, "q");
    assert!(message.contains("local parameter"), "{message}");
}

#[test]
fn a_system_parameter_alias_and_an_untyped_local_parameter_are_located_errors() {
    for body in ["aliasparam x = $mfactor;", "localparam q = 1;"] {
        let text = format!("module m;\n  {body}\nendmodule\n");
        let out = preprocess_source("m.va", &text, &SourceOptions::default()).unwrap();
        let parsed = syntax::parse(&out, &syntax::Options::default());
        assert!(parsed.has_errors(), "{body}");
        let rendered = parsed.render(&out);
        assert!(rendered.contains("m.va:2:"), "{body}: {rendered}");
    }
}

/// A module whose two branches differ in the parameter table and in the
/// current: an instance attribute, an alias and a `$param_given` choice are
/// in the compact branch alone.
const GATED: &str = r#"
`include "disciplines.vams"

module gated(p, n);
  inout p, n;
  electrical p, n;
  parameter real g = 1.0;
  parameter real gc = 2.0;
`ifdef __VAMS_COMPACT_MODELING__
  (* type = "instance" *) parameter real trise = 0.0;
  aliasparam dtemp = trise;
  analog I(p, n) <+ V(p, n) * (1.0 + trise) * ($param_given(gc) ? gc : g);
`else
  parameter real trise = 0.0;
  analog I(p, n) <+ V(p, n) * (1.0 + trise) * gc;
`endif
endmodule
"#;

#[test]
fn a_compiled_module_holds_the_compact_modeling_branch() {
    let (_scratch, library) = common::compiled("aliases", "gated", GATED);
    let descriptor = library.descriptor(0).unwrap();
    let trise = descriptor
        .param_opvar()
        .find(|entry| entry.names().next().unwrap().unwrap() == "trise")
        .unwrap();
    let names: Vec<_> = trise.names().map(|name| name.unwrap()).collect();
    assert_eq!(names, ["trise", "dtemp"]);
    // `gc` is not given, so the compact branch takes `g`.
    assert_eq!(current(descriptor, &[], &[]), 1.0);
    assert_eq!(current(descriptor, &[("gc", 3.0)], &[("dtemp", 1.0)]), 6.0);
}
