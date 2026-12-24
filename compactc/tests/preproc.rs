//! `compactc::preproc` through its public interface: the headers bundled with
//! compactc, where an included file is looked for, how repeated inclusions
//! are told apart, and what is left alone.
//!
//! The directives inside the bundled headers are not interpreted until macros
//! and conditionals are processed, so their content is asserted textually.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use compactc::preproc::{
    bundled_header, expand_includes, expand_includes_source, Loc, Options, BUNDLED_DIR,
};

/// A directory under the system temporary directory that is removed when
/// dropped.
struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = Self {
            path: std::env::temp_dir().join(format!(
                "compactc-preproc-{tag}-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            )),
        };
        std::fs::create_dir_all(&dir.path).expect("create the temporary directory");
        dir
    }

    /// Writes `text` to the file `name` under the directory, creating the
    /// directories it needs, and returns the file's path.
    fn write(&self, name: &str, text: &str) -> PathBuf {
        let path = self.path.join(name);
        std::fs::create_dir_all(path.parent().expect("a parent directory"))
            .expect("create a directory");
        std::fs::write(&path, text).expect("write a file");
        path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn shown(path: &Path) -> String {
    path.display().to_string()
}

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
    let temp = TempDir::new("bundled");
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
    let temp = TempDir::new("order");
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
    let path = |name: &str| temp.path.join(name);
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
    let temp = TempDir::new("order-bundled");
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
    let temp = TempDir::new("repeated");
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
    let temp = TempDir::new("left-alone");
    let top = temp.write("top.va", &format!("{LEFT_ALONE}{INCLUDED}"));

    // None of the six files exists, so trying to include any other would fail.
    let failure = expand_includes(&top, &Options::default()).expect_err("real.va is missing");
    let message = format!(
        "cannot find include file \"real.va\"; searched {}, {BUNDLED_DIR}/real.va",
        shown(&temp.path.join("real.va"))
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
        [shown(&top), shown(&temp.path.join("real.va"))]
    );
}

/// A small deterministic generator, so that the test below is repeatable.
struct Sequence(u64);

impl Sequence {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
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
    let temp = TempDir::new("arbitrary");
    let root = shown(&temp.path.join("top.va"));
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
