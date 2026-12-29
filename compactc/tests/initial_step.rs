//! `@(initial_step)` through the public interface of the stages (Accellera
//! Verilog-AMS LRM, 5.10.2): what the block gives the analog block as setup
//! values, and where each case that setup cannot reproduce is reported.

use compactc::ad::{self, Input, Inputs, NodeKind};
use compactc::preproc::{preprocess_source, Options as SourceOptions};
use compactc::sema;
use compactc::syntax;

/// A module over the ports `a` and `b` with the analog block body `body`.
fn model(body: &str) -> String {
    format!(
        "`include \"disciplines.vams\"\n\
         module m(a, b);\n\
         inout a, b;\n\
         electrical a, b;\n\
         parameter real p = 2.0;\n\
         real x, y, z;\n\
         analog function real noisy; input v; real v; begin $strobe(\"v\"); noisy = v; end endfunction\n\
         analog function real half; input v; output w; real v, w; begin w = v / 2; half = w; end endfunction\n\
         analog begin\n{body}\nend\nendmodule\n"
    )
}

/// The diagnostics of the semantic stage and of the lowering, each with the
/// line and the column it stands at in the body.
fn diagnose(source: &str) -> Vec<(u32, String)> {
    let out = preprocess_source("m.va", source, &SourceOptions::default()).unwrap();
    let parsed = syntax::parse(&out, &syntax::Options::default());
    assert!(!parsed.has_errors(), "{}", parsed.render(&out));
    let analyzed = sema::analyze(parsed.items(), &sema::Options::default());
    let text = if analyzed.has_errors() {
        analyzed.render(&out)
    } else {
        let lowered = ad::lower(analyzed.modules().last().unwrap(), &ad::Options::default());
        lowered.render(&out)
    };
    text.lines()
        .filter_map(|line| {
            let rest = line.strip_prefix("m.va:")?;
            let (number, rest) = rest.split_once(':')?;
            let (_, message) = rest.split_once("error: ")?;
            Some((number.parse().ok()?, message.to_owned()))
        })
        .collect()
}

#[test]
fn what_the_block_assigns_is_a_setup_value_the_analog_block_reads() {
    for control in [
        "@(initial_step)",
        "@(initial_step(\"ac\", \"dc\", \"noise\", \"tran\"))",
        "@(initial_step(\"tran\", \"static\", \"noise\", \"dc\", \"ac\"))",
    ] {
        for statement in [
            "x = 3.0 * p;",
            "begin x = 3.0 * p; end",
            "begin : named real t; t = p; x = half(6.0 * t, y); end",
        ] {
            let source = model(&format!("{control} {statement}\nI(a, b) <+ x * V(a, b);"));
            assert_eq!(diagnose(&source), [], "{control} {statement}");
            let out = preprocess_source("m.va", &source, &SourceOptions::default()).unwrap();
            let parsed = syntax::parse(&out, &syntax::Options::default());
            let analyzed = sema::analyze(parsed.items(), &sema::Options::default());
            let lowered = ad::lower(&analyzed.modules()[0], &ad::Options::default());
            let [(_, value)] = lowered.setup_values().collect::<Vec<_>>()[..] else {
                panic!("one setup value")
            };
            let mut inputs = Inputs::default();
            for input in lowered.inputs() {
                if let Input::Param(_) = input {
                    inputs.set(*input, 2.0);
                }
            }
            assert_eq!(
                lowered.evaluate(&inputs).value(value),
                Some(6.0),
                "{statement}"
            );
            assert!(lowered
                .nodes()
                .iter()
                .any(|node| matches!(node.kind, NodeKind::Input(Input::Setup(_)))));
        }
    }
}

#[test]
fn what_setup_cannot_reproduce_is_reported_where_it_stands() {
    // The body of the analog block, which starts on line 10, the line
    // reported, and a part of the message. A task in a function is reported
    // where the function writes it.
    for (body, line, message) in [
        ("@(initial_step)\nx = V(a, b);", 11, "access function"),
        ("@(initial_step)\nI(a, b) <+ p;", 11, "contribution"),
        ("@(initial_step)\nx = ddt(p);", 11, "analog operator"),
        (
            "@(initial_step)\nx = $limit(V(a, b), \"pnjlim\", p, p);",
            11,
            "access function",
        ),
        (
            "@(initial_step)\n$strobe(\"hi\");",
            11,
            "`$strobe` in an `@(initial_step)` block",
        ),
        (
            "@(initial_step)\n$bound_step(p);",
            11,
            "`$bound_step` in an `@(initial_step)` block",
        ),
        ("@(initial_step)\nx = noisy(p);", 7, "`$strobe`"),
        (
            "@(initial_step(\"ac\", \"dc\"))\nx = p;",
            10,
            "omits \"noise\", \"tran\"",
        ),
        ("x = p;\n@(initial_step)\ny = x;", 12, "reads `x`"),
        ("x = V(a, b);\n@(initial_step)\ny = x;", 12, "reads `x`"),
        ("@(initial_step)\nx = p;\nx = x + 1.0;", 12, "assigned both"),
        (
            "@(initial_step)\nx = p;\nz = half(p, x);",
            12,
            "assigned both",
        ),
        ("y = x;\n@(initial_step)\nx = p;", 10, "read before"),
        // Setup would leave the last block's value for the first read.
        (
            "@(initial_step) x = 1.0;\nI(a, b) <+ x;\n@(initial_step) x = 2.0;\nI(a, b) <+ x;",
            11,
            "read before",
        ),
        (
            "@(initial_step)\nx = p;\nwhile (half(0, x) > 0) y = 1;",
            12,
            "assigned both",
        ),
        (
            "if (p > 0)\n@(initial_step) x = p;",
            11,
            "under a condition or in a loop",
        ),
        (
            "repeat (2)\n@(initial_step) x = p;",
            11,
            "under a condition or in a loop",
        ),
        (
            "@(initial_step)\n@(initial_step) x = p;",
            11,
            "shall not stand in",
        ),
    ] {
        let found = diagnose(&model(body));
        assert!(
            found
                .iter()
                .any(|(at, text)| *at == line && text.contains(message)),
            "{body}: {found:?}"
        );
    }
}

#[test]
fn an_empty_analysis_list_is_a_syntax_error() {
    let source = model("@(initial_step())\nx = p;");
    let out = preprocess_source("m.va", &source, &SourceOptions::default()).unwrap();
    let parsed = syntax::parse(&out, &syntax::Options::default());
    let text = parsed.render(&out);
    assert!(
        text.contains("m.va:10:16: error: expected the name of an analysis"),
        "{text}"
    );
}

#[test]
fn the_other_events_are_still_refused() {
    for control in [
        "@(final_step)",
        "@(cross(V(a, b)))",
        "@(timer(0))",
        "@(above(V(a, b)))",
        "@(initial_step or final_step)",
    ] {
        let source = model(&format!("{control} x = p;"));
        let out = preprocess_source("m.va", &source, &SourceOptions::default()).unwrap();
        let parsed = syntax::parse(&out, &syntax::Options::default());
        let text = parsed.render(&out);
        assert!(
            text.contains("m.va:10:1: error: the parser does not read an analog event control yet"),
            "{control}: {text}"
        );
    }
}
