//! `compactc::preproc` through its public interface: the headers bundled with
//! compactc, where an included file is looked for, how repeated inclusions
//! are told apart, what is left alone, and what the pass makes of macros and
//! conditional directives.
//!
//! The include stage alone, `expand_includes`, does not interpret the
//! directives inside the bundled headers, so their content is asserted
//! textually there; `preprocess` is asserted on what it makes of them, and on
//! a model that a header and macros write (`tests/fixtures/parameterized`).

mod common;

use common::{crate_dir, shown, Scratch, Sequence};
use compactc::preproc::{
    bundled_header, expand_includes, expand_includes_source, preprocess, preprocess_source, Kind,
    Loc, Options, BUNDLED_DIR, MAX_MACRO_DEPTH,
};
use compactc::syntax::{self, BinaryOp, ExprKind, Item, ModuleItem, Number, ValueRange};
use std::path::PathBuf;

/// The names of every file the output came from, in the order they were read.
fn names(out: &compactc::preproc::Preprocessed) -> Vec<String> {
    out.source_map()
        .files()
        .iter()
        .map(|file| file.name().to_owned())
        .collect()
}

/// The one-based number of the line `needle` first starts on.
fn line_of(text: &str, needle: &str) -> usize {
    let before = &text[..text.find(needle).expect("a needle")];
    before.lines().count() + 1
}

/// The block of lines from the one equal to `opening` to the next one equal
/// to `closing` after it, both included.
fn block<'a>(text: &'a str, opening: &str, closing: &str) -> &'a str {
    let mut offset = 0;
    let mut start = None;
    for line in text.lines() {
        if start.is_none() && line == opening {
            start = Some(offset);
        } else if start.is_some() && line == closing {
            return &text[start.expect("an open block")..offset + line.len()];
        }
        offset += line.len() + 1;
    }
    panic!("no block from {opening:?} to {closing:?}")
}

/// The lines inside a block, trimmed, without the empty ones and comments.
fn inside(block: &str) -> Vec<&str> {
    let lines: Vec<&str> = block.lines().collect();
    lines[1..lines.len() - 1]
        .iter()
        .map(|line| line.trim())
        .filter(|line| !line.is_empty() && !line.starts_with("//"))
        .collect()
}

/// The names declared by lines of the form `<keyword> <name>;`, in order.
fn declared<'a>(text: &'a str, keyword: &str) -> Vec<&'a str> {
    text.lines()
        .filter_map(|line| {
            line.strip_prefix(keyword)
                .and_then(|rest| rest.strip_suffix(';'))
        })
        .map(str::trim)
        .collect()
}

/// The names of the macros a header defines, in order.
fn defines(text: &str) -> Vec<&str> {
    text.lines()
        .filter_map(|line| line.strip_prefix("`define "))
        .map(|rest| rest.split_whitespace().next().expect("a macro name"))
        .collect()
}

/// The text a header writes `name` as, and its value.
fn constant<'a>(text: &'a str, name: &str) -> (&'a str, f64) {
    let definitions: Vec<&str> = text
        .lines()
        .filter(|line| line.starts_with(&format!("`define {name} ")))
        .collect();
    assert_eq!(
        definitions.len(),
        1,
        "{name} is defined once: {definitions:?}"
    );
    let literal = definitions[0]
        .strip_prefix(&format!("`define {name} "))
        .expect("the definition");
    (literal, literal.parse::<f64>().expect("a real number"))
}

/// `parts` as an `include` expansion emits them: each part on its own line.
fn expanded(parts: &[&str]) -> String {
    parts.iter().map(|part| format!("{part}\n")).collect()
}

const MODEL: &str = concat!(
    "`include \"disciplines.vams\"\n",
    "`include \"constants.vams\"\n",
    "module model(a);\n",
    "  electrical a;\n",
    "endmodule\n",
);

#[test]
fn bundled_headers_resolve_with_no_search_path_configured() {
    let disciplines = bundled_header("disciplines.vams").expect("bundled");
    let constants = bundled_header("constants.vams").expect("bundled");
    let text =
        format!("{disciplines}\n{constants}\nmodule model(a);\n  electrical a;\nendmodule\n");
    let expected = [
        "model.va".to_owned(),
        format!("{BUNDLED_DIR}/disciplines.vams"),
        format!("{BUNDLED_DIR}/constants.vams"),
    ];

    let out =
        expand_includes_source("model.va", MODEL, &Options::default()).expect("no diagnostic");
    assert_eq!(names(&out), expected);
    assert_eq!(out.text(), text);
    let map = out.source_map();
    assert_eq!(map.file(map.files()[1].id()).text(), disciplines);
    assert_eq!(map.file(map.files()[2].id()).text(), constants);

    // Text from each header is located in that header, on its own line; the
    // model after them is located in the model.
    let locate = |needle: &str| {
        out.locate(out.text().find(needle).expect("a needle"))
            .expect("located")
    };
    assert_eq!(
        locate("discipline electrical;").line,
        line_of(disciplines, "discipline electrical;")
    );
    assert_eq!(
        locate("`define P_K ").line,
        line_of(constants, "`define P_K ")
    );
    assert_eq!(
        locate("endmodule"),
        Loc {
            file: map.files()[0].id(),
            line: 5,
            column: 1,
        }
    );
    assert_eq!(map.files()[0].included_from(), None);
    let first = map.files()[1].included_from().expect("included");
    let second = map.files()[2].included_from().expect("included");
    assert_ne!(first, second);
    assert_eq!(map.snippet(first), Some("`include \"disciplines.vams\""));
    assert_eq!(map.snippet(second), Some("`include \"constants.vams\""));

    // The same from a file on disk.
    let temp = Scratch::new("bundled");
    let root = temp.write("deep/model.va", MODEL);
    let out = expand_includes(&root, &Options::default()).expect("no diagnostic");
    assert_eq!(
        names(&out),
        [shown(&root), expected[1].clone(), expected[2].clone()]
    );
    assert_eq!(out.text(), text);
}

#[test]
fn each_header_skips_its_later_inclusions() {
    for name in ["disciplines.vams", "constants.vams"] {
        let text = bundled_header(name).expect("bundled");
        let stem = name.strip_suffix(".vams").expect("a .vams header");
        let guard = format!("{}_VAMS", stem.to_ascii_uppercase());
        let opens = format!("`ifndef {guard}");
        let closes = format!("`define {guard} 1");
        let directives: Vec<&str> = text.lines().filter(|line| line.starts_with('`')).collect();
        assert_eq!(
            &directives[..2],
            [opens.as_str(), closes.as_str()],
            "in {name}"
        );
        assert_eq!(directives.last(), Some(&"`endif"), "in {name}");
        assert_eq!(defines(text)[0], guard, "in {name}");
    }
}

#[test]
fn the_older_header_names_resolve_to_the_bundled_headers() {
    let temp = Scratch::new("old-names");
    let root = temp.write(
        "root.va",
        "`include \"discipline.h\"\n`include \"disciplines.vams\"\n\
         `include \"constants.vams\"\n`include \"constants.h\"\n",
    );
    let expanded = preprocess(&root, &Options::default()).expect("no diagnostic");
    let text = expanded.text();
    assert_eq!(text.matches("nature Voltage").count(), 1, "{text}");

    // A file of the old name beside the source, or in a search path, wins.
    for (place, options) in [
        ("discipline.h", Options::default()),
        (
            "path/discipline.h",
            Options {
                search_paths: vec![temp.path().join("path")],
                ..Options::default()
            },
        ),
    ] {
        let mine = temp.write(place, "my_disciplines\n");
        let root = temp.write("own.va", "`include \"discipline.h\"\n");
        let expanded = preprocess(&root, &options).expect("no diagnostic");
        assert_eq!(expanded.text().trim(), "my_disciplines");
        std::fs::remove_file(mine).expect("remove the file");
    }
}

#[test]
fn disciplines_vams_defines_the_standard_natures_with_units_access_and_abstol() {
    let text = bundled_header("disciplines.vams").expect("bundled");
    assert_eq!(
        declared(text, "nature "),
        [
            "Charge",
            "Current",
            "Flux",
            "Voltage",
            "Power",
            "Temperature"
        ]
    );
    let natures = [
        (
            "Charge",
            "coul",
            "Q",
            "1e-14",
            "CHARGE_ABSTOL",
            "ddt_nature = Current;",
        ),
        (
            "Current",
            "A",
            "I",
            "1e-12",
            "CURRENT_ABSTOL",
            "idt_nature = Charge;",
        ),
        (
            "Flux",
            "Wb",
            "Phi",
            "1e-9",
            "FLUX_ABSTOL",
            "ddt_nature = Voltage;",
        ),
        (
            "Voltage",
            "V",
            "V",
            "1e-6",
            "VOLTAGE_ABSTOL",
            "idt_nature = Flux;",
        ),
        ("Power", "W", "Pwr", "1e-9", "POWER_ABSTOL", ""),
        ("Temperature", "K", "Temp", "1e-4", "TEMPERATURE_ABSTOL", ""),
    ];
    for (nature, units, access, abstol, over, related) in natures {
        let mut expected = vec![
            format!("units = \"{units}\";"),
            format!("access = {access};"),
        ];
        if !related.is_empty() {
            expected.push(related.to_owned());
        }
        expected.extend([
            format!("`ifdef {over}"),
            format!("abstol = `{over};"),
            "`else".to_owned(),
            format!("abstol = {abstol};"),
            "`endif".to_owned(),
        ]);
        assert_eq!(
            inside(block(text, &format!("nature {nature};"), "endnature")),
            expected,
            "in nature {nature}"
        );
    }
}

#[test]
fn disciplines_vams_binds_electrical_and_thermal_to_their_natures() {
    let text = bundled_header("disciplines.vams").expect("bundled");
    assert_eq!(
        declared(text, "discipline "),
        ["electrical", "current", "voltage", "thermal"]
    );
    let attributes = |discipline: &str| {
        inside(block(
            text,
            &format!("discipline {discipline};"),
            "enddiscipline",
        ))
    };
    assert_eq!(
        attributes("electrical"),
        ["potential Voltage;", "flow Current;"]
    );
    assert_eq!(
        attributes("thermal"),
        ["potential Temperature;", "flow Power;"]
    );
    assert_eq!(attributes("current"), ["flow Current;"]);
    assert_eq!(attributes("voltage"), ["potential Voltage;"]);
}

#[test]
fn constants_vams_defines_the_standard_constants() {
    let text = bundled_header("constants.vams").expect("bundled");
    assert_eq!(
        defines(text),
        [
            "CONSTANTS_VAMS",
            "M_E",
            "M_LOG2E",
            "M_LOG10E",
            "M_LN2",
            "M_LN10",
            "M_PI",
            "M_TWO_PI",
            "M_PI_2",
            "M_PI_4",
            "M_1_PI",
            "M_2_PI",
            "M_2_SQRTPI",
            "M_SQRT2",
            "M_SQRT1_2",
            "P_Q",
            "P_K",
            "P_H",
            "P_C",
            "P_EPS0",
            "P_U0",
            "P_CELSIUS0",
        ]
    );
    let written = [
        ("P_Q", "1.602176634e-19"),
        ("P_K", "1.380649e-23"),
        ("P_H", "6.62607015e-34"),
        ("P_C", "2.99792458e8"),
        ("P_EPS0", "8.8541878188e-12"),
        ("P_U0", "1.25663706127e-6"),
        ("P_CELSIUS0", "273.15"),
    ];
    let mut value = std::collections::BTreeMap::new();
    for (name, literal) in written {
        let (as_written, number) = constant(text, name);
        assert_eq!(as_written, literal, "{name}");
        value.insert(name, number);
    }

    // The constants agree with each other as the SI defines them: k/q is the
    // Boltzmann constant in eV/K, and eps0*u0*c*c is 1.
    let near = |found: f64, expected: f64| {
        assert!(
            (found - expected).abs() <= 1e-9 * expected.abs(),
            "{found} is not {expected}"
        )
    };
    near(value["P_K"] / value["P_Q"], 8.617_333_262e-5);
    near(value["P_EPS0"] * value["P_U0"] * value["P_C"].powi(2), 1.0);
    assert_eq!(value["P_CELSIUS0"], 273.15);

    // The mathematical constants are the numbers they are named after.
    assert_eq!(constant(text, "M_SQRT2").1, 2.0f64.sqrt());
    assert_eq!(constant(text, "M_PI").1, std::f64::consts::PI);
}

#[test]
fn a_file_is_looked_for_beside_its_includer_then_in_the_search_paths_then_among_the_bundled_headers(
) {
    let temp = Scratch::new("order");
    let model = temp.write(
        "here/model.va",
        concat!(
            "`include \"shared.vams\"\n",
            "`include \"constants.vams\"\n",
            "`include \"disciplines.vams\"\n",
        ),
    );
    temp.write("here/shared.vams", "// shared, beside the model");
    temp.write("one/shared.vams", "// shared, first search path");
    temp.write("one/constants.vams", "// constants, first search path");
    temp.write("two/shared.vams", "// shared, second search path");
    temp.write("two/constants.vams", "// constants, second search path");
    let path = |name: &str| temp.path().join(name);
    let options = |names: &[&str]| Options {
        search_paths: names.iter().map(|name| path(name)).collect(),
        ..Options::default()
    };
    let bundled = |name: &str| format!("{BUNDLED_DIR}/{name}");
    let disciplines = bundled_header("disciplines.vams").expect("bundled");

    // A file beside the model wins over every search path. A file in a search
    // path wins over the bundled header of the same name, and the bundled
    // header is used when no search path holds one.
    let out = expand_includes(&model, &options(&["one", "two"])).expect("no diagnostic");
    assert_eq!(
        names(&out),
        [
            shown(&model),
            shown(&path("here/shared.vams")),
            shown(&path("one/constants.vams")),
            bundled("disciplines.vams"),
        ]
    );
    assert_eq!(
        out.text(),
        expanded(&[
            "// shared, beside the model",
            "// constants, first search path",
            disciplines,
        ])
    );

    // Search paths are tried in the order given, and a bundled header ranks
    // after all of them.
    temp.write("two/disciplines.vams", "// disciplines, second search path");
    let out = expand_includes(&model, &options(&["two", "one"])).expect("no diagnostic");
    assert_eq!(
        names(&out),
        [
            shown(&model),
            shown(&path("here/shared.vams")),
            shown(&path("two/constants.vams")),
            shown(&path("two/disciplines.vams")),
        ]
    );
    assert_eq!(
        out.text(),
        expanded(&[
            "// shared, beside the model",
            "// constants, second search path",
            "// disciplines, second search path",
        ])
    );
    let on_last_path = expand_includes(&model, &options(&["one", "two"])).expect("no diagnostic");
    assert_eq!(
        names(&on_last_path)[3..],
        [shown(&path("two/disciplines.vams"))]
    );
    std::fs::remove_file(path("two/disciplines.vams")).expect("remove the file");

    // Without the file beside the model, the first search path supplies it.
    std::fs::remove_file(path("here/shared.vams")).expect("remove the file");
    let out = expand_includes(&model, &options(&["one", "two"])).expect("no diagnostic");
    assert_eq!(
        names(&out),
        [
            shown(&model),
            shown(&path("one/shared.vams")),
            shown(&path("one/constants.vams")),
            bundled("disciplines.vams"),
        ]
    );
    assert_eq!(
        out.text(),
        expanded(&[
            "// shared, first search path",
            "// constants, first search path",
            disciplines,
        ])
    );
    let shared = out.locate(out.text().find("// shared").expect("a needle"));
    assert_eq!(
        shared,
        Some(Loc {
            file: out.source_map().files()[1].id(),
            line: 1,
            column: 1,
        })
    );

    // With nothing of the user's on the way, both headers come from compactc.
    let temp = Scratch::new("order-bundled");
    let model = temp.write(
        "elsewhere/model.va",
        concat!(
            "`include \"constants.vams\"\n",
            "`include \"disciplines.vams\"\n",
        ),
    );
    let out = expand_includes(&model, &Options::default()).expect("no diagnostic");
    assert_eq!(
        names(&out),
        [
            shown(&model),
            bundled("constants.vams"),
            bundled("disciplines.vams"),
        ]
    );
}

#[test]
fn two_inclusions_of_one_file_are_told_apart_by_their_include_chains() {
    let temp = Scratch::new("repeated");
    let top = temp.write("top.va", "`include \"a.va\"\n`include \"a.va\"\n");
    temp.write("a.va", "// a\n`include \"b.va\"\n");
    temp.write("b.va", "// b\n");
    let out = expand_includes(&top, &Options::default()).expect("no diagnostic");
    assert_eq!(
        out.text(),
        "// a\n// b\n\n\n// a\n// b\n\n\n",
        "each copy is expanded once"
    );
    let map = out.source_map();
    let ids: Vec<compactc::preproc::FileId> = map.files().iter().map(|file| file.id()).collect();
    let [top_id, a1, b1, a2, b2]: [compactc::preproc::FileId; 5] =
        ids.try_into().expect("five files");
    let file_names = |out: &compactc::preproc::Preprocessed| {
        names(out)
            .iter()
            .map(|name| name.rsplit('/').next().expect("a file name").to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(file_names(&out), ["top.va", "a.va", "b.va", "a.va", "b.va"]);

    // Each copy is located in a file of its own.
    let first_b = out.text().find("// b").expect("a needle");
    let second_b = out.text().rfind("// b").expect("a needle");
    assert_eq!(out.locate(first_b).map(|loc| loc.file), Some(b1));
    assert_eq!(out.locate(second_b).map(|loc| loc.file), Some(b2));
    assert_ne!(a1, a2);

    // and reached by its own chain of `include` directives.
    let at = |file, line| Loc {
        file,
        line,
        column: 1,
    };
    let chain = |file| map.includers(file).collect::<Vec<_>>();
    assert_eq!(chain(b1), [at(a1, 2), at(top_id, 1)]);
    assert_eq!(chain(b2), [at(a2, 2), at(top_id, 2)]);
    assert_eq!(chain(a1), [at(top_id, 1)]);
    assert_eq!(chain(a2), [at(top_id, 2)]);
    assert_eq!(chain(top_id), Vec::<Loc>::new());
    assert_ne!(map.file(a1).included_from(), map.file(a2).included_from());
}

#[test]
fn an_include_inside_a_comment_or_a_string_literal_is_not_expanded() {
    const LEFT_ALONE: &str = concat!(
        "// `include \"comment.va\"\n",
        "/* `include \"block.va\" */\n",
        "s = \"`include \\\"string.va\\\"\";\n",
        "`\" a string with \"quoted `include \"macro.va\"\" text\n",
        "over two lines `\"\n",
        "\\`include \"escaped.va\"\n",
    );
    const INCLUDED: &str = "`include \"real.va\"\n";
    let temp = Scratch::new("left-alone");
    let top = temp.write("top.va", &format!("{LEFT_ALONE}{INCLUDED}"));

    // None of the six files exists, so trying to include any other would fail.
    let failure = expand_includes(&top, &Options::default()).expect_err("real.va is missing");
    let message = format!(
        "cannot find include file \"real.va\"; searched {}, {BUNDLED_DIR}/real.va",
        shown(&temp.path().join("real.va"))
    );
    assert_eq!(failure.diagnostics().len(), 1);
    assert_eq!(
        failure.diagnostics().iter().next().map(|d| &d.message),
        Some(&message)
    );
    assert_eq!(
        failure.to_string(),
        format!("{}:7:1: error: {message}\n", shown(&top))
    );

    temp.write("real.va", "// real\n");
    let out = expand_includes(&top, &Options::default()).expect("no diagnostic");
    assert_eq!(out.text(), format!("{LEFT_ALONE}// real\n\n"));
    assert_eq!(
        names(&out),
        [shown(&top), shown(&temp.path().join("real.va"))]
    );
}

#[test]
fn arbitrary_text_neither_panics_nor_yields_an_unspanned_diagnostic() {
    // Fragments of directives, comments, strings and escapes, put together at
    // random: well-formed and malformed `include` directives, self-inclusions,
    // directives left open and text cut off in the middle.
    let fragments = [
        "`include \"x.va\"",
        "`include \"\"",
        "`include",
        "`include \"unterminated",
        "`include bare.va",
        "`include `HEADER",
        "`include <a.va>",
        "`include\t\"self.va\"",
        "`include \"a\\\"b.va\"",
        "`define A 1",
        "`define B(a) a + \\",
        "`define C \"x",
        "`ifdef X",
        "`else",
        "`endif",
        "/*",
        "*/",
        "//",
        "\"",
        "`\"",
        "\\",
        "\\`include \"esc.va\"",
        "é",
        "中",
        "`P_Q",
        "`1",
        "``FOO",
        "\r\n",
        "\n",
        " ",
        "\"a\\\"",
        "x = 1;",
        "a/*b*/c",
        "\"`include \\\"s.va\\\"",
    ];
    let temp = Scratch::new("arbitrary");
    let root = shown(&temp.path().join("top.va"));
    let mut sequence = Sequence(0x9e37_79b9_7f4a_7c15);
    let (mut clean, mut failed) = (0, 0);
    for _ in 0..20_000 {
        let mut text = String::new();
        for _ in 0..sequence.next() % 14 {
            let fragment = (sequence.next() % fragments.len() as u64) as usize;
            text.push_str(fragments[fragment]);
            if sequence.next().is_multiple_of(4) {
                text.push('\n');
            }
        }
        let options = Options {
            max_include_depth: (sequence.next() % 4) as usize,
            max_diagnostics: (sequence.next() % 5) as usize,
            ..Options::default()
        };
        match expand_includes_source(&root, &text, &options) {
            Ok(out) => {
                for offset in 0..out.text().len() + 2 {
                    let _ = out.locate(offset);
                    let _ = out.span_of(0..offset);
                }
                for file in out.source_map().files() {
                    assert!(out.source_map().snippet(file.span()) == Some(file.text()));
                    if let Some(directive) = file.included_from() {
                        assert!(out.source_map().snippet(directive).is_some());
                    }
                }
                clean += 1;
            }
            Err(failure) => {
                let diagnostics = failure.diagnostics();
                assert!(diagnostics.len() <= options.max_diagnostics);
                assert!(diagnostics.has_errors());
                for diagnostic in diagnostics.iter() {
                    let span = diagnostic.span.expect("a span");
                    assert!(failure.source_map().snippet(span).is_some());
                }
                assert!(failure.to_string().contains("error:"));
                failed += 1;
            }
        }
    }
    assert!(
        clean > 1000 && failed > 1000,
        "{clean} clean, {failed} failed"
    );
}

/// The model of `tests/fixtures/parameterized` and its header, copied into
/// a directory of their own under `dir`, and the path of the model.
fn fixture(temp: &Scratch, dir: &str) -> PathBuf {
    let from = crate_dir().join("tests/fixtures/parameterized");
    let to = temp.path().join(dir);
    std::fs::create_dir_all(&to).expect("create the directory");
    for file in ["limits.vams", "parameterized.va"] {
        std::fs::copy(from.join(file), to.join(file)).expect("copy the fixture");
    }
    to.join("parameterized.va")
}

/// The part of `text` from the module on: what the model itself becomes,
/// once the headers it includes have had their say.
fn model_part(text: &str) -> &str {
    &text[text.find("module parameterized").expect("the module")..]
}

const NARROW: &str = concat!(
    "module parameterized(a, b);\n",
    "  inout a, b;\n",
    "  electrical a, b;\n",
    "\n",
    "  parameter real w = 1e-6 from ( 1e-6 : 1e-4 );\n",
    "\n",
    "  parameter real area = ((w) * (w));\n",
    "endmodule\n",
);

const WIDE: &str = concat!(
    "module parameterized(a, b);\n",
    "  inout a, b;\n",
    "  electrical a, b;\n",
    "\n",
    "  parameter real w = 2 * 1e-4 from ( 1e-6 : 1e-4 );\n",
    "\n",
    "  parameter real area = ((w) * (w));\n",
    "endmodule\n",
);

#[test]
fn concatenated_macro_arguments_name_the_parsed_parameters() {
    let source = concat!(
        "`define UNIT 9\n",
        "`define JOIN(prefix,suffix) prefix``suffix\n",
        "`define SENSE(pin) sense_``pin``_dc\n",
        "module probe;\n",
        "  parameter real `JOIN(p,UNIT)=1, `JOIN(of,fset)=2, `SENSE(out)=3;\n",
        "endmodule\n",
    );
    let out = preprocess_source("probe.va", source, &Options::default()).unwrap();
    let parsed = syntax::parse(&out, &syntax::Options::default());
    assert!(!parsed.has_errors(), "{}", parsed.render(&out));
    let [Item::Module(module)] = parsed.items() else {
        panic!("expected the probe module")
    };
    let [ModuleItem::Parameter(decl)] = &module.items[..] else {
        panic!("expected one parameter declaration")
    };
    let names: Vec<_> = decl.params.iter().map(|p| p.name.name.as_str()).collect();
    assert_eq!(names, ["pUNIT", "offset", "sense_out_dc"]);

    let joined = out.text().find("pUNIT").unwrap();
    let actuals = source.find("p,UNIT").unwrap();
    assert_eq!(out.origin(joined).unwrap().0, actuals);
    assert_eq!(out.origin(joined + 1).unwrap().0, actuals + 2);
    assert_eq!(
        out.source_map().snippet(decl.params[0].name.span),
        Some("`JOIN(p,UNIT)")
    );
}

#[test]
fn parameter_macros_preserve_the_exponent_and_the_rest_of_the_declaration() {
    let source = concat!(
        "`define FACTOR(e) (1e-3 * e)\n",
        "`define N 5 // nominal\n",
        "module device;\n",
        "  parameter real gain = `FACTOR(2);\n",
        "  parameter real n = `N + 1;\n",
        "endmodule\n",
    );
    let out = preprocess_source("model.va", source, &Options::default()).unwrap();
    let parsed = syntax::parse(&out, &syntax::Options::default());
    assert!(!parsed.has_errors(), "{}", parsed.render(&out));
    let [Item::Module(module)] = parsed.items() else {
        panic!("expected a module")
    };
    let [ModuleItem::Parameter(gain), ModuleItem::Parameter(n)] = &module.items[..] else {
        panic!("expected two parameter declarations")
    };
    for (param, operator, left, right) in [
        (gain, BinaryOp::Mul, Number::Real(1e-3), Number::Int(2)),
        (n, BinaryOp::Add, Number::Int(5), Number::Int(1)),
    ] {
        let ExprKind::Binary { op, lhs, rhs } = &param.params[0].default.kind else {
            panic!("expected a binary expression")
        };
        assert_eq!(*op, operator);
        assert_eq!(lhs.kind, ExprKind::Number(left));
        assert_eq!(rhs.kind, ExprKind::Number(right));
    }
}

#[test]
fn a_macro_name_uses_the_actual_argument_in_the_callers_scope() {
    let source = concat!(
        "`define scale 0.1\n",
        "`define MILLI 0.001\n",
        "`define COEFF(scale) `scale\n",
        "`define FORWARD(unit) `COEFF(unit)\n",
        "module m; parameter real k = `FORWARD(MILLI); endmodule",
    );
    let out = preprocess_source("model.va", source, &Options::default()).unwrap();
    let parsed = syntax::parse(&out, &syntax::Options::default());
    assert!(!parsed.has_errors(), "{}", parsed.render(&out));
    let [Item::Module(module)] = parsed.items() else {
        panic!("expected a module")
    };
    let [ModuleItem::Parameter(param)] = &module.items[..] else {
        panic!("expected a parameter")
    };
    assert_eq!(
        param.params[0].default.kind,
        ExprKind::Number(Number::Real(0.001))
    );
}

#[test]
fn split_conditional_and_forwarded_escaped_name_select_the_same_parameter_value() {
    let source = concat!(
        "`define key 2\n`define FAST 7\n",
        "`define READ(name) `name\n`define WRAP(key) `READ(\\key )\n",
        "`define CONTROL(op,name) op name\n",
        "module m;\n",
        "parameter integer direct = `READ(\\FAST );\n",
        "`CONTROL(`ifdef, FAST)\nparameter integer forwarded = `WRAP(FAST);\n",
        "`else\nparameter integer forwarded = 2;\n`endif\nendmodule\n",
    );
    let out = preprocess_source("model.va", source, &Options::default()).unwrap();
    let parsed = syntax::parse(&out, &syntax::Options::default());
    assert!(!parsed.has_errors(), "{}", parsed.render(&out));
    let [Item::Module(module)] = parsed.items() else {
        panic!("expected a module")
    };
    let [ModuleItem::Parameter(direct), ModuleItem::Parameter(forwarded)] = &module.items[..]
    else {
        panic!("expected both parameter declarations")
    };
    for parameter in [direct, forwarded] {
        let default = &parameter.params[0].default;
        assert_eq!(default.kind, ExprKind::Number(Number::Int(7)));
        assert_eq!(out.source_map().snippet(default.span), Some("7"));
    }
}

#[test]
fn line_comments_in_arguments_end_before_the_caller_resumes() {
    for newline in ["\n", "\r\n"] {
        let source = format!("`define ID(x) x\nmodule m; parameter real k = `ID(2 // nominal{newline}  ) + 1\n; endmodule");
        let out = preprocess_source("model.va", &source, &Options::default()).unwrap();
        let parsed = syntax::parse(&out, &syntax::Options::default());
        assert!(!parsed.has_errors(), "{}", parsed.render(&out));
        let [Item::Module(module)] = parsed.items() else {
            panic!("expected a module")
        };
        let [ModuleItem::Parameter(param)] = &module.items[..] else {
            panic!("expected a parameter")
        };
        let ExprKind::Binary {
            op: BinaryOp::Add,
            lhs,
            rhs,
        } = &param.params[0].default.kind
        else {
            panic!("expected the addition to survive")
        };
        assert_eq!(out.source_map().snippet(lhs.span), Some("2"));
        assert_eq!(out.source_map().snippet(rhs.span), Some("1"));
    }
}

#[test]
fn a_generated_macro_binds_its_substituted_body_at_its_own_call() {
    let temp = Scratch::new("generated-macro");
    temp.write(
        "defs.vh",
        "`define DEF(name, formal, value) `define name(formal) value\n",
    );
    let path = temp.write(
        "model.va",
        concat!(
            "`include \"defs.vh\"\n",
            "`DEF(ADD_ONE, x, x+1)\n",
            "module m;\n",
            "parameter integer x = 2;\n",
            "parameter integer p = `ADD_ONE(7);\n",
            "endmodule\n",
        ),
    );
    let out = preprocess(&path, &Options::default()).unwrap();
    let parsed = syntax::parse(&out, &syntax::Options::default());
    assert!(!parsed.has_errors(), "{}", parsed.render(&out));
    let [Item::Module(module)] = parsed.items() else {
        panic!("expected a module")
    };
    let [_, ModuleItem::Parameter(param)] = &module.items[..] else {
        panic!("expected two parameter declarations")
    };
    let expr = &param.params[0].default;
    let ExprKind::Binary {
        op: BinaryOp::Add,
        lhs,
        rhs,
    } = &expr.kind
    else {
        panic!("expected a sum")
    };
    assert_eq!(lhs.kind, ExprKind::Number(Number::Int(7)));
    assert_eq!(rhs.kind, ExprKind::Number(Number::Int(1)));
    assert_eq!(out.source_map().snippet(expr.span), Some("`ADD_ONE(7)"));
    let expanded = out.text().find("7+1").unwrap();
    assert_eq!(out.locate(expanded).unwrap().line, 5);
    assert_eq!(out.locate(expanded + 2).unwrap().line, 2);
}

#[test]
fn an_argument_can_select_a_branch_from_inactive_replacement_text() {
    let source = concat!(
        "`define CHOOSE(alternative) `ifdef FAST parameter integer p=2; alternative `endif\n",
        "module m;\n",
        "`CHOOSE(`else parameter integer p=7;)\n",
        "endmodule\n",
    );
    let fast = format!("`define FAST\n{source}");
    for (source, expected) in [(source, 7), (&fast, 2)] {
        let out = preprocess_source("model.va", source, &Options::default()).unwrap();
        let parsed = syntax::parse(&out, &syntax::Options::default());
        assert!(!parsed.has_errors(), "{}", parsed.render(&out));
        let [Item::Module(module)] = parsed.items() else {
            panic!("expected a module")
        };
        let [ModuleItem::Parameter(param)] = &module.items[..] else {
            panic!("expected one parameter declaration")
        };
        assert_eq!(
            param.params[0].default.kind,
            ExprKind::Number(Number::Int(expected))
        );
    }
}

#[test]
fn an_expanded_include_reads_its_filename_after_comments_and_maps_the_tail() {
    let temp = Scratch::new("include-operand-trivia");
    temp.write(
        "pars.vh",
        "`define ADD(v) v+1\nparameter integer p=`ADD(6);\n",
    );
    let path = temp.write(
        "model.va",
        concat!(
            "`define ID(x) x\n",
            "module m;\n",
            "`include `ID(/* fake filename: \"wrong.vh\" */ \"pars.vh\" parameter integer q=9;)\n",
            "endmodule\n",
        ),
    );
    let out = preprocess(&path, &Options::default()).unwrap();
    let parsed = syntax::parse(&out, &syntax::Options::default());
    assert!(!parsed.has_errors(), "{}", parsed.render(&out));
    let [Item::Module(module)] = parsed.items() else {
        panic!("expected a module")
    };
    let [ModuleItem::Parameter(p), ModuleItem::Parameter(q)] = &module.items[..] else {
        panic!("expected two parameter declarations")
    };
    let expression = &p.params[0].default;
    let ExprKind::Binary {
        op: BinaryOp::Add,
        lhs,
        rhs,
    } = &expression.kind
    else {
        panic!("expected the included macro's addition")
    };
    assert_eq!(lhs.kind, ExprKind::Number(Number::Int(6)));
    assert_eq!(rhs.kind, ExprKind::Number(Number::Int(1)));
    assert_eq!(out.source_map().snippet(expression.span), Some("`ADD(6)"));
    assert_eq!(q.params[0].default.kind, ExprKind::Number(Number::Int(9)));
    let header = out.locate(out.text().find("p=6+1").unwrap()).unwrap();
    let tail = out.locate(out.text().find("q=9").unwrap()).unwrap();
    assert_eq!(
        out.source_map().file(header.file).name(),
        shown(&temp.path().join("pars.vh"))
    );
    assert_eq!(out.source_map().file(tail.file).name(), shown(&path));
    assert_eq!(tail.line, 3);
}

#[test]
fn an_expanded_include_updates_macros_before_rescanning_its_tail() {
    let temp = Scratch::new("include-before-tail");
    let header = temp.write("config.vh", "`undef GAIN\n`define GAIN 7\n");
    let path = temp.write(
        "model.va",
        concat!(
            "`define GAIN 2\n",
            "`define HEADER \"config.vh\" parameter integer p = `GAIN;\n",
            "module m;\n",
            "`include `HEADER\n",
            "endmodule\n",
        ),
    );
    let out = preprocess(&path, &Options::default()).unwrap();
    let parsed = syntax::parse(&out, &syntax::Options::default());
    assert!(!parsed.has_errors(), "{}", parsed.render(&out));
    let [Item::Module(module)] = parsed.items() else {
        panic!("expected a module")
    };
    let [ModuleItem::Parameter(param)] = &module.items[..] else {
        panic!("expected one parameter declaration")
    };
    assert_eq!(
        param.params[0].default.kind,
        ExprKind::Number(Number::Int(7))
    );
    let tail = out
        .locate(out.text().find("parameter integer p").unwrap())
        .unwrap();
    let value = out.locate(out.text().find('7').unwrap()).unwrap();
    assert_eq!(out.source_map().file(tail.file).name(), shown(&path));
    assert_eq!(tail.line, 2);
    assert_eq!(out.source_map().file(value.file).name(), shown(&header));
    assert_eq!(value.line, 2);
}

#[test]
fn half_open_parameter_ranges_survive_macro_argument_splitting() {
    let source = concat!(
        "`define PARAM(n,v,r) parameter real n=v r;\n",
        "module m;\n",
        "`PARAM(a,1,from (0:2])\n",
        "`PARAM(b,1,from [0:2))\n",
        "endmodule\n",
    );
    let out = preprocess_source("model.va", source, &Options::default()).unwrap();
    let parsed = syntax::parse(&out, &syntax::Options::default());
    assert!(!parsed.has_errors(), "{}", parsed.render(&out));
    let [Item::Module(module)] = parsed.items() else {
        panic!("expected a module")
    };
    let [ModuleItem::Parameter(a), ModuleItem::Parameter(b)] = &module.items[..] else {
        panic!("expected two parameter declarations")
    };
    for (param, lo_inclusive, hi_inclusive) in [(a, false, true), (b, true, false)] {
        let [ValueRange::From(range)] = &param.params[0].ranges[..] else {
            panic!("expected one range")
        };
        assert_eq!(range.lo.inclusive, lo_inclusive);
        assert_eq!(range.hi.inclusive, hi_inclusive);
        assert_eq!(range.lo.value.kind, ExprKind::Number(Number::Int(0)));
        assert_eq!(range.hi.value.kind, ExprKind::Number(Number::Int(2)));
    }
}

#[test]
fn a_forwarded_empty_argument_matches_a_zero_formal_macro() {
    let source = concat!(
        "`define DEFAULT() 7\n",
        "`define WRAP(arg) `DEFAULT(arg)\n",
        "`define FORWARD(value) `WRAP(value)\n",
        "module m;\n",
        "parameter integer a = `DEFAULT();\n",
        "parameter integer b = `WRAP();\n",
        "parameter integer c = `FORWARD(/* empty */);\n",
        "endmodule\n",
    );
    let out = preprocess_source("model.va", source, &Options::default()).unwrap();
    let parsed = syntax::parse(&out, &syntax::Options::default());
    assert!(!parsed.has_errors(), "{}", parsed.render(&out));
    let [Item::Module(module)] = parsed.items() else {
        panic!("expected a module")
    };
    assert_eq!(module.items.len(), 3);
    for item in &module.items {
        let ModuleItem::Parameter(param) = item else {
            panic!("expected a parameter declaration")
        };
        assert_eq!(
            param.params[0].default.kind,
            ExprKind::Number(Number::Int(7))
        );
    }
    let nonempty = source.replace("/* empty */", "8");
    let failure = preprocess_source("model.va", &nonempty, &Options::default()).unwrap_err();
    let [diagnostic] = failure.diagnostics().iter().collect::<Vec<_>>()[..] else {
        panic!("expected an arity error: {failure}")
    };
    assert_eq!(diagnostic.kind, Kind::MalformedMacroUse);
    assert!(diagnostic.message.contains("1 is given"));
}

#[test]
fn composite_macro_expressions_locate_the_call_and_each_operand() {
    let temp = Scratch::new("macro-expression-spans");
    temp.write(
        "ops.vams",
        "`define LEFT(x) x + 1\n`define RIGHT(x) 1 + x\n`define ALIAS `LEFT\n",
    );
    let path = temp.write(
        "top.va",
        concat!(
            "`include \"ops.vams\"\nmodule m;\n",
            "parameter real a = `LEFT(2);\n",
            "parameter real b = `RIGHT(3);\n",
            "parameter real c = `ALIAS(4);\nendmodule",
        ),
    );
    let out = preprocess(&path, &Options::default()).unwrap();
    let parsed = syntax::parse(&out, &syntax::Options::default());
    assert!(!parsed.has_errors(), "{}", parsed.render(&out));
    let [Item::Module(module)] = parsed.items() else {
        panic!("expected a module")
    };
    assert_eq!(module.items.len(), 3);
    for (item, (call, left, right)) in module.items.iter().zip([
        ("`LEFT(2)", "2", "1"),
        ("`RIGHT(3)", "1", "3"),
        ("`ALIAS(4)", "4", "1"),
    ]) {
        let ModuleItem::Parameter(param) = item else {
            panic!("expected a parameter")
        };
        let expr = &param.params[0].default;
        assert_eq!(out.source_map().snippet(expr.span), Some(call));
        let ExprKind::Binary { lhs, rhs, .. } = &expr.kind else {
            panic!("expected a sum")
        };
        assert_eq!(out.source_map().snippet(lhs.span), Some(left));
        assert_eq!(out.source_map().snippet(rhs.span), Some(right));
    }
}

#[test]
fn an_expression_continues_from_an_included_macro_into_its_caller() {
    let temp = Scratch::new("included-macro-expression");
    temp.write("operand.va", "`define PLUS(v) v + 1\n`PLUS(2)");
    let path = temp.write(
        "model.va",
        "module m; parameter real k = `include \"operand.va\" + 9; endmodule",
    );
    let out = preprocess(&path, &Options::default()).unwrap();
    let parsed = syntax::parse(&out, &syntax::Options::default());
    assert!(!parsed.has_errors(), "{}", parsed.render(&out));
    let [Item::Module(module)] = parsed.items() else {
        panic!("expected a module")
    };
    let [ModuleItem::Parameter(param)] = &module.items[..] else {
        panic!("expected a parameter")
    };
    let expr = &param.params[0].default;
    let ExprKind::Binary { lhs, rhs, .. } = &expr.kind else {
        panic!("expected a sum")
    };
    let map = out.source_map();
    assert_eq!(map.snippet(expr.span), Some("`include \"operand.va\" + 9"));
    assert_eq!(map.snippet(lhs.span), Some("`PLUS(2)"));
    assert_eq!(map.snippet(rhs.span), Some("9"));
}

#[test]
fn a_macro_parameterized_model_preprocesses_to_the_text_the_parser_reads() {
    let temp = Scratch::new("parameterized");
    let root = fixture(&temp, "model");
    let limits = shown(&temp.path().join("model/limits.vams"));
    let out = preprocess(&root, &Options::default()).expect("no diagnostic");
    assert_eq!(
        names(&out),
        [
            shown(&root),
            format!("{BUNDLED_DIR}/disciplines.vams"),
            limits.clone()
        ]
    );
    let text = out.text();

    // The standard header is interpreted: each abstol is the default, as no
    // *_ABSTOL macro is defined, and the output holds no directive.
    assert!(!text.contains('`'), "{text}");
    for (declaration, count) in [
        ("discipline electrical;", 1),
        ("discipline current;", 1),
        ("discipline voltage;", 1),
        ("discipline thermal;", 1),
        ("  abstol = 1e-14;", 1),
        ("  abstol = 1e-12;", 1),
        ("  abstol = 1e-9;", 2),
        ("  abstol = 1e-6;", 1),
        ("  abstol = 1e-4;", 1),
    ] {
        assert_eq!(text.matches(declaration).count(), count, "{declaration}");
    }

    // The model takes its range from the header and its declarations from
    // its macros, and its own conditional takes the branch for the width it
    // was not given.
    assert_eq!(model_part(text), NARROW);
    assert!(text.contains("// The least and the greatest width a finger may have, in metres.\n"));

    // Every piece of the declarations is located where it was written: the
    // constants in the header, the text of a macro where it is defined, and
    // an argument where the macro is used.
    let located = |at: usize| {
        let loc = out.locate(at).expect("located");
        (
            out.source_map().file(loc.file).name().to_owned(),
            loc.line,
            loc.column,
        )
    };
    let default = text.find("w = 1e-6").expect("the default") + "w = ".len();
    assert_eq!(located(default), (limits.clone(), 11, 15));
    let low = text.find("( 1e-6 :").expect("the lower bound") + 2;
    assert_eq!(located(low), (limits.clone(), 11, 15));
    let high = text.find(": 1e-4 )").expect("the upper bound") + 2;
    assert_eq!(located(high), (limits, 12, 15));
    let square = text.find("area = ((w) * (w))").expect("the square") + "area = ".len();
    assert_eq!(located(square), (shown(&root), 11, 19));
    assert_eq!(located(square + 1), (shown(&root), 11, 20));
    assert_eq!(located(square + 2), (shown(&root), 22, 33));

    // The parser reads it: the natures and disciplines of the standard
    // header, then the module with the parameters the macros wrote.
    let parsed = syntax::parse(&out, &syntax::Options::default());
    assert!(!parsed.has_errors(), "{}", parsed.render(&out));
    let items = parsed.items();
    assert_eq!(items.len(), 11);
    let [.., Item::Module(module)] = items else {
        panic!("the module comes last: {} items", items.len())
    };
    assert_eq!(module.name.name, "parameterized");
    let [ModuleItem::Parameter(parameters)] = &module.items[3..] else {
        panic!(
            "the parameters follow the ports, the nets and `w`: {:?}",
            module.items.len()
        )
    };
    let names: Vec<&str> = parameters
        .params
        .iter()
        .map(|p| p.name.name.as_str())
        .collect();
    assert_eq!(names, ["area"]);
}

#[test]
fn a_conditional_of_the_model_takes_the_other_branch_once_a_macro_is_defined() {
    let temp = Scratch::new("parameterized-wide");
    let model = fixture(&temp, "model");
    let top = temp.write(
        "model/top.va",
        "`define WIDE\n`include \"parameterized.va\"\n",
    );
    let out = preprocess(&top, &Options::default()).expect("no diagnostic");
    assert_eq!(
        names(&out),
        [
            shown(&top),
            shown(&model),
            format!("{BUNDLED_DIR}/disciplines.vams"),
            shown(&temp.path().join("model/limits.vams")),
        ]
    );
    assert_eq!(model_part(out.text()), format!("{WIDE}\n"));
    let parsed = syntax::parse(&out, &syntax::Options::default());
    assert!(!parsed.has_errors(), "{}", parsed.render(&out));
}

#[test]
fn a_header_with_an_include_guard_defines_its_macros_once_over_two_inclusions() {
    let temp = Scratch::new("twice");
    let from = crate_dir().join("tests/fixtures/parameterized/limits.vams");
    let header = temp.path().join("limits.vams");
    std::fs::copy(&from, &header).expect("copy the header");
    let top = temp.write(
        "top.va",
        "`include \"limits.vams\"\n`include \"limits.vams\"\nw = `W_MIN; `W_MAX;\n",
    );
    let out = preprocess(&top, &Options::default()).expect("no diagnostic");
    assert_eq!(names(&out), [shown(&top), shown(&header), shown(&header)]);
    // The first inclusion writes the whole header and defines the macros;
    // the second writes the comment that lies before the guard and the line
    // break after the `endif, and nothing the guard covers. Both copies are
    // located in a file of their own.
    let lead = concat!(
        "// compactc test fixture: the range of a width, for parameterized.va.\n",
        "//\n",
        "// A header with an include guard that defines macros, so that a model can\n",
        "// take constants from a file it includes. Written from scratch for the\n",
        "// compactc tests.\n",
        "\n",
    );
    let once = concat!(
        "\n\n\n",
        "// The least and the greatest width a finger may have, in metres.\n",
        "\n\n\n\n",
    );
    assert_eq!(
        out.text(),
        format!("{lead}{once}\n{lead}\n\nw = 1e-6; 1e-4;\n")
    );
    let second = lead.len() + once.len() + 1;
    let (first, again) = (
        out.locate(0).expect("located"),
        out.locate(second).expect("located"),
    );
    assert_eq!((first.line, first.column), (again.line, again.column));
    assert_ne!(first.file, again.file);
    let (min, max) = (
        out.text().find("w = 1e-6").expect("the minimum") + 4,
        out.text().find("1e-4;").expect("the maximum"),
    );
    let (min, max) = (
        out.locate(min).expect("located"),
        out.locate(max).expect("located"),
    );
    assert_eq!((min.line, min.column), (11, 15));
    assert_eq!((max.line, max.column), (12, 15));
    assert_eq!(min.file, max.file);
    assert_ne!(min.file, again.file);
}

#[test]
fn the_bundled_headers_are_interpreted_when_a_model_includes_them() {
    let model = concat!(
        "`define VOLTAGE_ABSTOL 1e-7\n",
        "`include \"disciplines.vams\"\n",
        "`include \"constants.vams\"\n",
        "k = `P_K; pi = `M_PI;\n",
    );
    let out = preprocess_source("model.va", model, &Options::default()).expect("no diagnostic");
    let text = out.text();
    assert!(!text.contains('`'), "{text}");
    assert!(text.ends_with("k = 1.380649e-23; pi = 3.1415926535897932385;\n"));
    // The abstol the model defined before the header replaces the default of
    // the Voltage nature, and of that nature alone.
    assert!(text.contains("  abstol = 1e-7;\n"));
    assert!(!text.contains("  abstol = 1e-6;\n"));
    for (nature, abstol) in [
        ("Charge;", "1e-14"),
        ("Current;", "1e-12"),
        ("Flux;", "1e-9"),
        ("Power;", "1e-9"),
        ("Temperature;", "1e-4"),
    ] {
        let lines = inside(block(text, &format!("nature {nature}"), "endnature"));
        let found = lines
            .iter()
            .find(|line| line.starts_with("abstol = "))
            .expect("an abstol");
        assert_eq!(*found, format!("abstol = {abstol};"), "{nature}");
    }
    let at = text.find("abstol = 1e-7;").expect("the override") + "abstol = ".len();
    let loc = out.locate(at).expect("located");
    assert_eq!(
        (out.source_map().file(loc.file).name(), loc.line, loc.column),
        ("model.va", 1, 24)
    );
}

#[test]
fn a_macro_used_undefined_is_reported_where_it_is_used_with_the_chain_of_includes() {
    let temp = Scratch::new("undefined");
    let header = temp.write("head.va", "// head\nx = `NOPE;\n");
    let top = temp.write("top.va", "`include \"head.va\"\n");
    let failure = preprocess(&top, &Options::default()).expect_err("undefined macro");
    let [diagnostic] = failure.diagnostics().iter().collect::<Vec<_>>()[..] else {
        panic!("one diagnostic")
    };
    assert_eq!(diagnostic.kind, Kind::UndefinedMacro);
    assert_eq!(diagnostic.message, "undefined macro `NOPE");
    assert_eq!(
        failure.to_string(),
        format!(
            "{}:2:5: error: undefined macro `NOPE\n  included from {}:1:1\n",
            shown(&header),
            shown(&top)
        )
    );
}

#[test]
fn a_chain_of_macros_that_doubles_ends_in_a_diagnostic() {
    let mut text = String::from("`define D0 1234567890\n");
    for n in 1..40 {
        text.push_str(&format!("`define D{n} `D{} + `D{}\n", n - 1, n - 1));
    }
    text.push_str("a = `D39;\n");
    // With the bounds as they come, the number of macro uses is what runs
    // out first; with that bound lifted, it is the size of the output. The
    // chain is not recursive, and nests 40 levels deep, well within the
    // depth the pass follows.
    let options = Options::default();
    assert_eq!((MAX_MACRO_DEPTH, options.max_expansions), (128, 1 << 20));
    let failure = preprocess_source("top.va", &text, &options).expect_err("too many");
    let [diagnostic] = failure.diagnostics().iter().collect::<Vec<_>>()[..] else {
        panic!("one diagnostic")
    };
    assert_eq!(diagnostic.kind, Kind::ExpansionsExceeded);
    assert_eq!(
        diagnostic.message,
        format!(
            "macro expansion reaches {}, the limit of {}, in the expansion of `D39",
            options.max_expansions, options.max_expansions
        )
    );
    assert_eq!(failure.source_map().files().len(), 1);

    let options = Options {
        max_output_bytes: 1 << 20,
        max_expansions: usize::MAX,
        ..Options::default()
    };
    let failure = preprocess_source("top.va", &text, &options).expect_err("too large");
    let [diagnostic] = failure.diagnostics().iter().collect::<Vec<_>>()[..] else {
        panic!("one diagnostic")
    };
    assert_eq!(diagnostic.kind, Kind::OutputTooLarge);
    assert!(
        diagnostic
            .message
            .starts_with("the preprocessed text would pass 10485"),
        "{}",
        diagnostic.message
    );
    assert!(
        diagnostic.message.ends_with(" bytes, the limit of 1048576"),
        "{}",
        diagnostic.message
    );
}

#[test]
fn a_directive_out_of_scope_stays_in_the_text_for_the_lexer_to_report() {
    let text =
        "`timescale 1ns/1ps\n`resetall\nmodule m(a);\n  inout a;\n  electrical a;\nendmodule\n";
    let out = preprocess_source("model.va", text, &Options::default()).expect("no diagnostic");
    assert_eq!(out.text(), text);
    // The lexer reports the directives, and what follows them as the tokens
    // of the language, which `1ns` and `1ps` are not.
    let lexed = syntax::lex(&out, &syntax::Options::default());
    let kinds: Vec<Kind> = lexed.diagnostics().iter().map(|d| d.kind).collect();
    assert_eq!(
        kinds,
        [
            Kind::CompilerDirective,
            Kind::MalformedNumber,
            Kind::MalformedNumber,
            Kind::CompilerDirective
        ]
    );
    let directives: Vec<_> = lexed
        .diagnostics()
        .iter()
        .filter(|diagnostic| diagnostic.kind == Kind::CompilerDirective)
        .collect();
    assert_eq!(
        directives
            .iter()
            .map(|diagnostic| diagnostic.message.as_str())
            .collect::<Vec<_>>(),
        [
            "the text still holds the compiler directive `timescale, which the parser cannot read",
            "the text still holds the compiler directive `resetall, which the parser cannot read"
        ]
    );
}

#[test]
fn an_undefined_macro_in_the_text_of_one_is_reported_at_the_use() {
    let text = "`define F(a) a + `MISSING\n`include \"disciplines.vams\"\nx = `F(1);\n";
    let failure = preprocess_source("model.va", text, &Options::default()).expect_err("undefined");
    assert_eq!(
        failure.to_string(),
        "model.va:3:5: error: undefined macro `MISSING, in the text of macro `F\n"
    );
    let span = failure
        .diagnostics()
        .iter()
        .next()
        .expect("one diagnostic")
        .span
        .expect("a span");
    assert_eq!(failure.source_map().snippet(span), Some("`F(1)"));
    assert_eq!(
        failure.source_map().lookup(span.lo),
        Some(Loc {
            file: failure.source_map().files()[0].id(),
            line: 3,
            column: 5
        })
    );
}
#[test]
fn a_skipped_include_leaves_the_conditionals_after_it_on_its_line() {
    for source in [
        "`define GAIN 2\n`ifdef HAS_HEADER\n`include /* optional */ \"missing.vh\" `else\n`undef GAIN\n`define GAIN 7\n`endif\nmodule m; parameter integer p=`GAIN; endmodule\n",
        "`define PICK(f) `ifdef HAS_HEADER `include f `else parameter integer p=7; `endif\nmodule m; `PICK(\"missing.vh\") endmodule\n",
        "`define FILE(x) x\n`define PICK(f) `ifdef HAS_HEADER `include `FILE(f) `else parameter integer p=7; `endif\nmodule m; `PICK(\"missing.vh\") endmodule\n",
        "`ifdef HAS_HEADER\n`include /* a\n `endif */ \"missing.vh\" `else\nmodule m; parameter integer p=7; endmodule\n`endif\n",
    ] {
        let out = preprocess_source("skip.va", source, &Options::default())
            .unwrap_or_else(|failure| panic!("{source}: {failure}"));
        let squeezed: String = out.text().split_whitespace().collect();
        assert!(squeezed.contains("p=7;"), "{source}: {squeezed}");
    }
}

#[test]
fn a_skipped_include_leaves_the_fallback_argument_on_the_stream() {
    let temp = Scratch::new("skipped-include-argument");
    temp.write("values.vh", "+ 7\n");
    let source = concat!(
        "`define SELECT(file,fallback) `ifdef HAVE_HEADER `include file fallback `endif\n",
        "`define FORWARD(file,fallback) `SELECT(file, fallback)\n",
        "module m;\n",
        "  parameter real p = 2 `FORWARD(\"values.vh\", `else + 5);\n",
        "endmodule\n",
    );
    let with_header = format!("`define HAVE_HEADER\n{source}");
    for (source, expected, files) in [(source, 5, 1), (&with_header, 7, 2)] {
        let top = temp.write("model.va", source);
        let out = preprocess(&top, &Options::default()).unwrap();
        assert_eq!(out.source_map().files().len(), files);
        let parsed = syntax::parse(&out, &syntax::Options::default());
        assert!(!parsed.has_errors(), "{}", parsed.render(&out));
        let [Item::Module(module)] = parsed.items() else {
            panic!("expected a module")
        };
        let [ModuleItem::Parameter(param)] = &module.items[..] else {
            panic!("expected a parameter")
        };
        let ExprKind::Binary {
            op: BinaryOp::Add,
            lhs,
            rhs,
        } = &param.params[0].default.kind
        else {
            panic!("expected a sum, got {}", out.text())
        };
        assert_eq!(lhs.kind, ExprKind::Number(Number::Int(2)));
        assert_eq!(rhs.kind, ExprKind::Number(Number::Int(expected)));
    }
}

#[test]
fn an_escaped_formal_substitutes_its_identifier_in_replacement_text() {
    let source = concat!(
        "`define VALUE(name) \\name + 1\n",
        "`define CAPTURE(name) `define SAVED \\name + 1\n",
        "`CAPTURE(gain)\n",
        "module m;\n",
        "  parameter integer name=2, gain=7;\n",
        "  parameter integer p=`VALUE(gain);\n",
        "  parameter integer q=`SAVED;\n",
        "endmodule\n",
    );
    let out = preprocess_source("escaped.va", source, &Options::default()).unwrap();
    let parsed = syntax::parse(&out, &syntax::Options::default());
    assert!(!parsed.has_errors(), "{}", parsed.render(&out));
    let [Item::Module(module)] = parsed.items() else {
        panic!("expected a module")
    };
    let [_, ModuleItem::Parameter(p), ModuleItem::Parameter(q)] = &module.items[..] else {
        panic!("expected the parameter declarations")
    };
    for param in [p, q] {
        let ExprKind::Binary {
            op: BinaryOp::Add,
            lhs,
            rhs,
        } = &param.params[0].default.kind
        else {
            panic!("expected a sum")
        };
        let ExprKind::Ident(ident) = &lhs.kind else {
            panic!("expected an identifier")
        };
        assert_eq!(&*ident.name, "gain");
        assert_eq!(rhs.kind, ExprKind::Number(Number::Int(1)));
    }
    assert_eq!(out.text().matches("\\gain + 1").count(), 2);
}

#[test]
fn an_unclosed_comment_in_an_unused_definition_is_reported_at_its_opening() {
    for tail in [
        "/* nominal\nmodule m; parameter real p=7; endmodule\n",
        "/*/",
    ] {
        let source = format!("`define GAIN 7 {tail}");
        let failure = preprocess_source("definition.va", &source, &Options::default()).unwrap_err();
        let [diagnostic] = failure.diagnostics().iter().collect::<Vec<_>>()[..] else {
            panic!("expected one diagnostic: {failure}")
        };
        assert_eq!(diagnostic.kind, Kind::UnterminatedComment);
        let span = diagnostic.span.unwrap();
        assert_eq!(failure.source_map().snippet(span), Some("/*"));
        let loc = failure.source_map().lookup(span.lo).unwrap();
        assert_eq!((loc.line, loc.column), (1, 16));
    }
    let closed = "`define GAIN 7 /* nominal */";
    assert!(preprocess_source("definition.va", closed, &Options::default()).is_ok());
}

#[test]
fn a_directive_reads_its_macro_name_past_a_block_comment() {
    for body in [
        "`ifdef /* selector */ flag yes `else no `endif",
        "`ifndef /* selector */ flag no `else yes `endif",
        "`ifdef NEVER no `elsif /* selector */ flag yes `else no `endif",
        "`undef /* selector */ flag `ifdef FAST no `else yes `endif",
        "`ifdef \\\n flag yes `else no `endif",
    ] {
        let source = format!("`define FAST\n`define WHEN(flag) {body}\n`WHEN(FAST)\n");
        let out = preprocess_source("name.va", &source, &Options::default())
            .unwrap_or_else(|failure| panic!("{source}: {failure}"));
        assert_eq!(out.text().trim(), "yes", "{source}");
    }
}

#[test]
fn text_after_a_macro_supplied_include_name_keeps_the_invocation_span() {
    let dir = std::env::temp_dir().join(format!("compactc-include-tail-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("empty.vh"), "// nothing\n").unwrap();
    let source = "`define HEADER(a,b) \"empty.vh\" parameter integer gain=b+a;\nmodule m;\n`include `HEADER(2,7)\nendmodule\n";
    let top = dir.join("top.va");
    let out = preprocess_source(top.to_str().unwrap(), source, &Options::default());
    std::fs::remove_dir_all(&dir).unwrap();
    let out = out.unwrap_or_else(|failure| panic!("{failure}"));
    let parsed = syntax::parse(&out, &syntax::Options::default());
    assert!(!parsed.has_errors(), "{}", parsed.render(&out));
    let [Item::Module(module)] = parsed.items() else {
        panic!("expected a module")
    };
    let [ModuleItem::Parameter(param)] = &module.items[..] else {
        panic!("expected a parameter")
    };
    assert_eq!(
        out.source_map().snippet(param.params[0].default.span),
        Some("`HEADER(2,7)")
    );
}

#[test]
fn an_unclosed_macro_quote_ends_with_the_line_of_its_definition() {
    for text in [
        "module first; endmodule\n`define UNUSED `\"unclosed\nmodule second; endmodule\n",
        "module first; endmodule\r\n`define UNUSED `\"unclosed\r\nmodule second; endmodule\r\n",
        "module first; endmodule\n`define UNUSED `\"unclosed\nmodule second; endmodule\n`define V `\"x`\"\n",
    ] {
        let out = preprocess_source("t.va", text, &Options::default()).expect("expands");
        let unit = syntax::parse(&out, &syntax::Options::default());
        assert!(!unit.has_errors(), "{}", unit.render(&out));
        assert_eq!(unit.items().len(), 2, "{:?}", out.text());
    }
}

#[test]
fn a_call_whose_name_an_argument_supplies_is_not_its_own_recursion() {
    let text = "`define N 7\n`define READ(x) `x\n\
                module m; parameter integer v=`READ(READ(N)); endmodule\n";
    let out = preprocess_source("t.va", text, &Options::default()).expect("expands");
    assert!(out.text().contains("v=7;"), "{:?}", out.text());

    for text in [
        "`define READ(x) `x\n`define A `READ(A)\n`A\n",
        "`define READ(x) `x\n`define A `READ(READ(A))\n`A\n",
    ] {
        let failure = preprocess_source("t.va", text, &Options::default()).expect_err("recurses");
        let kinds: Vec<_> = failure.diagnostics().iter().map(|d| d.kind).collect();
        assert_eq!(kinds, [Kind::RecursiveMacro], "{text:?}");
    }
}

#[test]
fn a_declaration_begun_in_a_header_has_an_ordered_span_in_the_includer() {
    let temp = Scratch::new("header-span");
    temp.write("module.vh", "module m; parameter real x=4;\n");
    let root = temp.write("top.va", "`include \"module.vh\"\nendmodule\n");
    for pass in [preprocess, expand_includes] {
        let out = pass(&root, &Options::default()).expect("expands");
        let unit = syntax::parse(&out, &syntax::Options::default());
        assert!(!unit.has_errors(), "{}", unit.render(&out));
        let [Item::Module(module)] = unit.items() else {
            panic!("expected a module")
        };
        let span = module.span;
        let text = out.source_map().snippet(span).expect("an ordered span");
        assert!(text.starts_with("`include"), "{text:?}");
        assert!(text.ends_with("endmodule"), "{text:?}");
    }
}

#[test]
fn include_operands_reject_compiler_directives_before_they_take_effect() {
    let temp = Scratch::new("include-directive-operand");
    temp.write("empty.vh", "");
    for (operand, spelling) in [
        ("`undef FAST \"empty.vh\"", "`undef"),
        ("`WRAP(\"empty.vh\")", "`undef"),
        ("`APPLY(undef) FAST \"empty.vh\"", "undef"),
        ("`include \"empty.vh\"", "`include"),
        ("`timescale \"empty.vh\"", "`timescale"),
    ] {
        let path = temp.write(
            "model.va",
            &format!(
                "`define FAST\n\
                 `define WRAP(file) `undef FAST file\n\
                 `define APPLY(op) `op\n\
                 `include {operand}\n\
                 `ifndef FAST\n`include \"wrong-branch.vh\"\n`endif\n"
            ),
        );
        let failure = preprocess(&path, &Options::default()).expect_err(operand);
        let [diagnostic] = failure.diagnostics().iter().collect::<Vec<_>>()[..] else {
            panic!("expected one diagnostic for {operand}: {failure}");
        };
        assert_eq!(diagnostic.kind, Kind::MalformedInclude);
        assert_eq!(
            failure.source_map().snippet(diagnostic.span.unwrap()),
            Some(spelling)
        );
        assert_eq!(failure.source_map().files().len(), 1);
    }
}

#[test]
fn a_macro_can_use_its_new_definition_after_an_include() {
    let temp = Scratch::new("include-redefines-macro");
    let root = temp.write(
        "model.va",
        concat!(
            "`define LOAD(file) `include file\n",
            "`define GAIN `LOAD(\"redefine.vh\") `GAIN\n",
            "module m; parameter integer gain=`GAIN; endmodule\n",
        ),
    );
    for header in ["`define GAIN 7\n", "`undef GAIN\n`define GAIN 7\n"] {
        let spelling = temp.write("redefine.vh", header);
        let out = preprocess(&root, &Options::default()).unwrap();
        let parsed = syntax::parse(&out, &syntax::Options::default());
        assert!(!parsed.has_errors(), "{}", parsed.render(&out));
        let [Item::Module(module)] = parsed.items() else {
            panic!("expected a module");
        };
        let [ModuleItem::Parameter(param)] = &module.items[..] else {
            panic!("expected a parameter");
        };
        let gain = &param.params[0].default;
        assert_eq!(gain.kind, ExprKind::Number(Number::Int(7)));
        let map = out.source_map();
        let loc = map.lookup(gain.span.lo).unwrap();
        assert_eq!(map.file(loc.file).name(), shown(&spelling));
    }
}

#[test]
fn an_include_generated_by_a_macro_keeps_the_headers_diagnostic_locations() {
    let temp = Scratch::new("include-generated-by-macro");
    let header = temp.write(
        "params.vh",
        "`define ID(x) x\nparameter real gain=`ID(2)q;\n",
    );
    for include in ["`include \"params.vh\"", "`LOAD(\"params.vh\")"] {
        let root = temp.write(
            "model.va",
            &format!("`define LOAD(file) `include file\nmodule m;\n{include}\nendmodule\n"),
        );
        let out = preprocess(&root, &Options::default()).unwrap();
        let parsed = syntax::parse(&out, &syntax::Options::default());
        let malformed = parsed
            .diagnostics()
            .iter()
            .find(|diagnostic| diagnostic.kind == Kind::MalformedNumber)
            .expect("malformed literal");
        let span = malformed.span.unwrap();
        let map = out.source_map();
        let loc = map.lookup(span.lo).unwrap();
        assert_eq!(map.file(loc.file).name(), shown(&header));
        assert_eq!((loc.line, loc.column), (2, 21));
        assert_eq!(map.snippet(span), Some("`ID(2)q"));
        assert!(parsed
            .render(&out)
            .contains(&format!("included from {}:3:1", shown(&root))));
    }
}

#[test]
fn macro_output_on_both_sides_of_inclusions_keeps_its_call_span() {
    let temp = Scratch::new("include-between-macro-output");
    let header = temp.write("params.vh", "parameter real gain=`ID(2)q;\n");
    let root = temp.write(
        "model.va",
        concat!(
            "`define ID(x) x\n",
            "`define PARTS(file) parameter real before=`ID(3)q; \\\n",
            "    `include file `include file parameter real after=`ID(4)q;\n",
            "module m;\n`PARTS(\"params.vh\")\nendmodule\n",
        ),
    );
    let out = preprocess(&root, &Options::default()).unwrap();
    let lexed = syntax::lex(&out, &syntax::Options::default());
    let map = out.source_map();
    let sites: Vec<_> = lexed
        .diagnostics()
        .iter()
        .map(|diagnostic| {
            assert_eq!(diagnostic.kind, Kind::MalformedNumber);
            let span = diagnostic.span.unwrap();
            let loc = map.lookup(span.lo).unwrap();
            (map.file(loc.file).name(), map.snippet(span).unwrap())
        })
        .collect();
    assert_eq!(
        sites,
        [
            (shown(&root).as_str(), "`PARTS(\"params.vh\")"),
            (shown(&header).as_str(), "`ID(2)q"),
            (shown(&header).as_str(), "`ID(2)q"),
            (shown(&root).as_str(), "`PARTS(\"params.vh\")"),
        ]
    );
}

#[test]
fn a_generated_reserved_definition_names_its_spelling_and_invocation() {
    let temp = Scratch::new("generated-reserved-name");
    let defs = temp.write("controls.vh", "`define INSTALL `define __VAMS_TEST__ 7\n");
    let root = temp.write(
        "model.va",
        "`include \"controls.vh\"\nmodule m;\n  `INSTALL\nendmodule\n",
    );
    let failure = preprocess(&root, &Options::default()).unwrap_err();
    let [diagnostic] = failure.diagnostics().iter().collect::<Vec<_>>()[..] else {
        panic!("expected one diagnostic: {failure}");
    };
    assert_eq!(diagnostic.kind, Kind::MalformedDefine);
    let span = diagnostic.span.unwrap();
    let map = failure.source_map();
    assert_eq!(map.snippet(span), Some("__VAMS_TEST__"));
    let loc = map.lookup(span.lo).unwrap();
    assert_eq!(map.file(loc.file).name(), shown(&defs));
    let rendered = failure.to_string();
    assert!(
        rendered.contains(&format!("{}:3:3", shown(&root))),
        "{rendered}"
    );
}

#[test]
fn joins_past_argument_comments_and_into_macro_uses_parse_as_written() {
    let source = "`define FAST_DC\n\
                  `define GAIN 7\n\
                  `define CHOOSE(s) `ifdef FAST_``s 8 `else 2 `endif\n\
                  `define CAT(a,b) a``b\n\
                  module m;\n\
                  parameter real plain=`CHOOSE(DC), annotated=`CHOOSE(/*corner*/ DC);\n\
                  parameter real p=`CAT(`,GAIN), `CAT(ga/*nominal*/,in)=3;\n\
                  endmodule\n";
    let out = preprocess_source("model.va", source, &Options::default()).unwrap();
    let parsed = syntax::parse(&out, &syntax::Options::default());
    assert!(!parsed.has_errors(), "{}", parsed.render(&out));
    let [Item::Module(module)] = parsed.items() else {
        panic!("expected a module")
    };
    let [ModuleItem::Parameter(first), ModuleItem::Parameter(second)] = &module.items[..] else {
        panic!("expected both parameter declarations")
    };
    let values: Vec<_> = first
        .params
        .iter()
        .chain(&second.params)
        .map(|param| param.default.kind.clone())
        .collect();
    assert_eq!(
        values,
        [8, 8, 7, 3].map(|value| ExprKind::Number(Number::Int(value)))
    );
    assert!(out.text().contains(" gain=3;"), "{}", out.text());
}

#[test]
fn joins_in_escaped_identifiers_preserve_names_and_suffix_origins() {
    let source = concat!(
        "`define PIN(n) \\sense.``n\n",
        "`define INSTALL(name, n) `define name \\sense.``n\n",
        "`INSTALL(GATE, gate)\n",
        "`INSTALL(BULK, bulk)\n",
        "module m;\n",
        "  parameter real `PIN(drain) = 7, `PIN(source) = 2;\n",
        "  parameter real `GATE = 3, `BULK = 4;\n",
        "endmodule\n",
    );
    let out = preprocess_source("model.va", source, &Options::default()).unwrap();
    let parsed = syntax::parse(&out, &syntax::Options::default());
    assert!(!parsed.has_errors(), "{}", parsed.render(&out));
    let [Item::Module(module)] = parsed.items() else {
        panic!("expected a module");
    };
    let [ModuleItem::Parameter(direct), ModuleItem::Parameter(generated)] = &module.items[..]
    else {
        panic!("expected two parameter declarations");
    };
    assert_eq!(direct.params.len(), 2);
    assert_eq!(generated.params.len(), 2);
    let sites = [
        ("drain", "PIN(drain)"),
        ("source", "PIN(source)"),
        ("gate", "INSTALL(GATE, gate)"),
        ("bulk", "INSTALL(BULK, bulk)"),
    ];
    for (param, (suffix, call)) in direct.params.iter().chain(&generated.params).zip(sites) {
        assert_eq!(param.name.name, format!("sense.{suffix}"));
        let expanded = out.text().find(&format!("\\sense.{suffix} ")).unwrap() + "\\sense.".len();
        let written = source.find(call).unwrap() + call.find(suffix).unwrap();
        for offset in 0..suffix.len() {
            assert_eq!(out.origin(expanded + offset).unwrap().0, written + offset);
        }
    }
}

#[test]
fn a_macro_name_is_rescanned_at_each_join() {
    let source = concat!(
        "`define SCALE2 5\n",
        "`define SCALE20 8\n",
        "`define CORNER20 9\n",
        "`define PICK(a,b) `SCALE``a``b\n",
        "`define LOOKUP(a,b) `CORNER``a``b\n",
        "`define APPEND(a,b) a``b\n",
        "module m;\n",
        "  parameter real direct=`APPEND(`SCALE2,0), selected=`PICK(2,0), fallback=`LOOKUP(2,0);\n",
        "endmodule\n",
    );
    let out = preprocess_source("model.va", source, &Options::default()).unwrap();
    let parsed = syntax::parse(&out, &syntax::Options::default());
    assert!(!parsed.has_errors(), "{}", parsed.render(&out));
    let [Item::Module(module)] = parsed.items() else {
        panic!("expected a module")
    };
    let [ModuleItem::Parameter(decl)] = &module.items[..] else {
        panic!("expected a parameter declaration")
    };
    assert_eq!(decl.params.len(), 3);
    for (param, value) in decl.params.iter().zip([50, 50, 9]) {
        assert_eq!(param.default.kind, ExprKind::Number(Number::Int(value)));
    }
    let joined = out.text().find("selected=50").unwrap() + "selected=".len();
    let value = source.find("SCALE2 5").unwrap() + "SCALE2 ".len();
    let suffix = source.find("PICK(2,0)").unwrap() + "PICK(2,".len();
    assert_eq!(out.origin(joined).unwrap().0, value);
    assert_eq!(out.origin(joined + 1).unwrap().0, suffix);
}

#[test]
fn a_joined_macro_name_keeps_its_callers_scope() {
    let source = concat!(
        "`define JOIN(a,b) a``b\n",
        "module m;\n",
        "  parameter real direct=`JOIN(7,0), nested=`JOIN(`,JOIN)(7,0);\n",
        "endmodule\n",
    );
    let out = preprocess_source("model.va", source, &Options::default()).unwrap();
    let parsed = syntax::parse(&out, &syntax::Options::default());
    assert!(!parsed.has_errors(), "{}", parsed.render(&out));
    let [Item::Module(module)] = parsed.items() else {
        panic!("expected a module")
    };
    let [ModuleItem::Parameter(decl)] = &module.items[..] else {
        panic!("expected a parameter declaration")
    };
    assert_eq!(decl.params.len(), 2);
    for param in &decl.params {
        assert_eq!(param.default.kind, ExprKind::Number(Number::Int(70)));
    }

    let recursive = "`define JOIN(a,b) a``b\n`define LOOP `JOIN(`,LOOP)\n`LOOP\n";
    let failure = preprocess_source("model.va", recursive, &Options::default()).unwrap_err();
    let [diagnostic] = failure.diagnostics().iter().collect::<Vec<_>>()[..] else {
        panic!("expected one diagnostic: {failure}");
    };
    assert_eq!(diagnostic.kind, Kind::RecursiveMacro);
    let map = failure.source_map();
    let span = diagnostic.span.unwrap();
    assert_eq!(map.snippet(span), Some("`LOOP"));
    assert_eq!(map.lookup(span.lo).unwrap().line, 3);
}

#[test]
fn a_joined_macro_error_in_a_header_keeps_the_include_chain() {
    let temp = Scratch::new("joined-header-diagnostic");
    let header = temp.write(
        "config.vh",
        "`define JOIN(a,b) a``b\nmodule m; parameter real p=`JOIN(`,MISSING); endmodule\n",
    );
    for include in ["`include \"config.vh\"", "`LOAD"] {
        let root = temp.write(
            "model.va",
            &format!("`define LOAD `include \"config.vh\"\n{include}\n"),
        );
        let failure = preprocess(&root, &Options::default()).unwrap_err();
        let [diagnostic] = failure.diagnostics().iter().collect::<Vec<_>>()[..] else {
            panic!("expected one diagnostic: {failure}");
        };
        assert_eq!(diagnostic.kind, Kind::UndefinedMacro);
        assert!(diagnostic.message.contains("`MISSING"), "{failure}");
        let map = failure.source_map();
        let span = diagnostic.span.unwrap();
        let loc = map.lookup(span.lo).unwrap();
        assert_eq!(map.file(loc.file).name(), shown(&header));
        assert_eq!((loc.line, loc.column), (2, 28));
        assert_eq!(map.snippet(span), Some("`JOIN(`,MISSING)"));
        let rendered = failure.to_string();
        assert!(
            rendered.contains(&format!("included from {}:2:1", shown(&root))),
            "{rendered}"
        );
    }
}
