//! `compactc::syntax` through its public interface: the tokens and the
//! source they are located in, the declarations of the bundled nature and
//! discipline header, and what is reported of malformed text.
//!
//! The directives inside the bundled header are not interpreted until macros
//! and conditionals are processed, so the header is parsed from a form of it
//! this test frees of directives itself, and once as it is.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use compactc::preproc::{
    bundled_header, expand_includes, expand_includes_source, Options as SourceOptions,
};
use compactc::syntax::{
    self, BytePos, DisciplineItem, ExprKind, Item, Kind, ModuleItem, NatureDecl, Number, Side,
    TokenKind, ValueRange,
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
                "compactc-syntax-{tag}-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            )),
        };
        std::fs::create_dir_all(&dir.path).expect("create the temporary directory");
        dir
    }

    /// Writes `text` to the file `name` under the directory and returns its
    /// path.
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

const MODEL: &str = concat!(
    "`include \"disciplines.vams\"\n",
    "module model(a);\n",
    "  inout a;\n",
    "  electrical a;\n",
    "endmodule\n",
);

/// The header as a preprocessor that reads `ifndef`, `define`, `ifdef`,
/// `else` and `endif` hands it on: every directive is dropped, and so is the
/// inactive branch of every conditional.
fn without_directives(header: &str) -> String {
    let mut out = String::new();
    let mut defined = Vec::new();
    let mut branches: Vec<bool> = Vec::new();
    for line in header.lines() {
        let mut words = line.split_whitespace();
        match words.next() {
            Some("`ifndef") => branches.push(!defined.contains(&words.next().unwrap_or(""))),
            Some("`ifdef") => branches.push(defined.contains(&words.next().unwrap_or(""))),
            Some("`else") => {
                if let Some(top) = branches.last_mut() {
                    *top = !*top;
                }
            }
            Some("`endif") => {
                branches.pop();
            }
            Some(word) if word.starts_with('`') => defined.push(words.next().unwrap_or("")),
            _ => {
                if branches.iter().all(|active| *active) {
                    out.push_str(line);
                    out.push('\n');
                }
            }
        }
    }
    out
}

fn parse(
    text: &str,
    options: &syntax::Options,
) -> (compactc::preproc::Preprocessed, syntax::Parsed) {
    let out =
        expand_includes_source("model.va", text, &SourceOptions::default()).expect("no include");
    let parsed = syntax::parse(&out, options);
    (out, parsed)
}

/// The one-based line and column of the first place `needle` is in `text`.
fn place(text: &str, needle: &str) -> (usize, usize) {
    let at = text
        .find(needle)
        .unwrap_or_else(|| panic!("{needle:?} is in the text"));
    let before = &text[..at];
    (
        before.lines().count() + 1,
        before.rsplit('\n').next().unwrap_or("").chars().count() + 1,
    )
}

fn messages(parsed: &syntax::Parsed) -> Vec<String> {
    parsed
        .diagnostics()
        .iter()
        .map(|diagnostic| diagnostic.message.clone())
        .collect()
}

#[test]
fn the_bundled_disciplines_header_parses_into_its_natures_and_disciplines() {
    let header = bundled_header("disciplines.vams").expect("bundled");
    let text = without_directives(header);
    assert!(!text.contains('`'), "{text}");
    assert!(text.contains("abstol = 1e-14;"));
    assert!(!text.contains("`CHARGE_ABSTOL"));

    let temp = TempDir::new("disciplines");
    let included = temp.write("disciplines.vams", &text);
    let root = temp.write("model.va", MODEL);
    let out = expand_includes(&root, &SourceOptions::default()).expect("no diagnostic");
    let parsed = syntax::parse(&out, &syntax::Options::default());
    assert!(!parsed.has_errors(), "{}", parsed.render(&out));
    assert_eq!(parsed.items().len(), 11);

    let map = out.source_map();
    let natures: Vec<&NatureDecl> = parsed
        .items()
        .iter()
        .filter_map(|item| match item {
            Item::Nature(nature) => Some(nature),
            _ => None,
        })
        .collect();
    assert_eq!(
        natures
            .iter()
            .map(|nature| nature.name.name.as_str())
            .collect::<Vec<_>>(),
        [
            "Charge",
            "Current",
            "Flux",
            "Voltage",
            "Power",
            "Temperature"
        ]
    );
    let fields = [
        (
            "Charge",
            "coul",
            "Q",
            Some(("ddt_nature", "Current")),
            "1e-14",
        ),
        ("Current", "A", "I", Some(("idt_nature", "Charge")), "1e-12"),
        ("Flux", "Wb", "Phi", Some(("ddt_nature", "Voltage")), "1e-9"),
        ("Voltage", "V", "V", Some(("idt_nature", "Flux")), "1e-6"),
        ("Power", "W", "Pwr", None, "1e-9"),
        ("Temperature", "K", "Temp", None, "1e-4"),
    ];
    for (name, units, access, related, abstol) in fields {
        let nature = natures
            .iter()
            .find(|nature| nature.name.name == name)
            .unwrap_or_else(|| panic!("{name} is declared"));
        assert_eq!(nature.parent, None, "{name}");
        let units_attribute = nature
            .attribute("units")
            .unwrap_or_else(|| panic!("{name}: units"));
        assert_eq!(
            units_attribute.value.kind,
            ExprKind::Str(units.to_owned()),
            "{name}"
        );
        assert_eq!(
            map.snippet(units_attribute.value.span),
            Some(format!("\"{units}\"").as_str()),
            "{name}"
        );
        let access_attribute = nature
            .attribute("access")
            .unwrap_or_else(|| panic!("{name}: access"));
        assert!(
            matches!(&access_attribute.value.kind, ExprKind::Ident(ident) if ident.name == access),
            "{name}"
        );
        if let Some((attribute, nature_name)) = related {
            let found = nature
                .attribute(attribute)
                .unwrap_or_else(|| panic!("{name}: {attribute}"));
            assert_eq!(found.name.name, attribute, "{name}");
            assert!(
                matches!(&found.value.kind, ExprKind::Ident(ident) if ident.name == nature_name),
                "{name}"
            );
        }
        let abstol_attribute = nature
            .attribute("abstol")
            .unwrap_or_else(|| panic!("{name}: abstol"));
        assert_eq!(
            abstol_attribute.value.kind,
            ExprKind::Number(Number::Real(abstol.parse().expect("a real"))),
            "{name}"
        );
        assert_eq!(
            map.snippet(abstol_attribute.span),
            Some(format!("abstol = {abstol};").as_str()),
            "{name}"
        );
        assert_eq!(
            nature.attributes.len(),
            if related.is_some() { 4 } else { 3 },
            "{name}"
        );
    }
    assert_eq!(
        natures
            .iter()
            .map(|nature| {
                let loc = map.lookup(nature.name.span.lo).expect("located");
                let (line, column) = place(&text, &format!("nature {};", nature.name.name));
                (
                    loc.line,
                    loc.column,
                    map.file(loc.file).name() == shown(&included),
                    line,
                    column + "nature ".chars().count(),
                )
            })
            .collect::<Vec<_>>(),
        fields
            .iter()
            .map(|(name, ..)| {
                let (line, column) = place(&text, &format!("nature {name};"));
                let column = column + "nature ".chars().count();
                (line, column, true, line, column)
            })
            .collect::<Vec<_>>()
    );
    let charge = &natures[0];
    assert_eq!(
        map.snippet(charge.span)
            .map(|snippet| snippet.starts_with("nature Charge;") && snippet.ends_with("endnature")),
        Some(true)
    );

    let disciplines: Vec<&compactc::syntax::DisciplineDecl> = parsed
        .items()
        .iter()
        .filter_map(|item| match item {
            Item::Discipline(discipline) => Some(discipline),
            _ => None,
        })
        .collect();
    assert_eq!(
        disciplines
            .iter()
            .map(|d| d.name.name.as_str())
            .collect::<Vec<_>>(),
        ["electrical", "current", "voltage", "thermal"]
    );
    let bindings = [
        ("electrical", Some("Voltage"), Some("Current")),
        ("current", None, Some("Current")),
        ("voltage", Some("Voltage"), None),
        ("thermal", Some("Temperature"), Some("Power")),
    ];
    for (name, potential, flow) in bindings {
        let discipline = disciplines
            .iter()
            .find(|d| d.name.name == name)
            .unwrap_or_else(|| panic!("{name} is declared"));
        assert_eq!(
            (
                discipline.potential().map(|n| n.name.as_str()),
                discipline.flow().map(|n| n.name.as_str())
            ),
            (potential, flow),
            "{name}"
        );
        assert_eq!(discipline.domain(), None, "{name}");
        for item in &discipline.items {
            match item {
                DisciplineItem::Binding { side, nature, span } => {
                    assert!(map.snippet(*span).is_some(), "{name}");
                    assert!(matches!(
                        (side, nature.name.as_str()),
                        (Side::Potential, "Voltage" | "Temperature")
                            | (Side::Flow, "Current" | "Power")
                    ));
                }
                other => panic!("{name}: only nature bindings, found {other:?}"),
            }
        }
        let loc = map.lookup(discipline.name.span.lo).expect("located");
        assert_eq!(map.file(loc.file).name(), shown(&included));
    }

    let [Item::Module(module)] = &parsed.items()[10..] else {
        panic!("the model")
    };
    assert_eq!(module.name.name, "model");
    assert_eq!(
        module
            .ports
            .iter()
            .map(|port| port.name.name.as_str())
            .collect::<Vec<_>>(),
        ["a"]
    );
    let [ModuleItem::Port(ports), ModuleItem::Node(nodes)] = &module.items[..] else {
        panic!("the items of the model: {:?}", module.items)
    };
    assert_eq!(ports.ports.len(), 1);
    assert_eq!(nodes.discipline.name, "electrical");
    assert_eq!(
        map.snippet(module.span),
        Some("module model(a);\n  inout a;\n  electrical a;\nendmodule")
    );
}

#[test]
fn directives_left_in_the_text_are_reported_and_the_declarations_are_still_read() {
    // The preprocessor does not read conditionals and macros yet, so the
    // header reaches the parser as it is written.
    let header = bundled_header("disciplines.vams").expect("bundled");
    let directives = header
        .lines()
        .filter(|line| line.trim_start().starts_with('`'))
        .count();
    let uses = header.matches("abstol = `").count();
    assert_eq!((directives, uses), (21, 6));

    let out = expand_includes_source("model.va", MODEL, &SourceOptions::default())
        .expect("no diagnostic");
    let parsed = syntax::parse(&out, &syntax::Options::default());
    assert!(parsed.has_errors());
    let reported: Vec<Kind> = parsed.diagnostics().iter().map(|d| d.kind).collect();
    assert_eq!(
        reported
            .iter()
            .filter(|kind| **kind == Kind::CompilerDirective)
            .count(),
        directives + uses
    );
    assert!(reported
        .iter()
        .all(|kind| matches!(kind, Kind::CompilerDirective | Kind::UnexpectedToken)));

    // Every directive is reported over its own source; what the directives
    // leave behind gives the rest of the errors.
    let map = out.source_map();
    let left: Vec<&str> = parsed
        .diagnostics()
        .iter()
        .filter(|diagnostic| diagnostic.kind == Kind::CompilerDirective)
        .map(|diagnostic| {
            map.snippet(diagnostic.span.expect("a span"))
                .expect("in one file")
        })
        .collect();
    assert_eq!(
        &left[..4],
        ["`ifndef", "`define", "`ifdef", "`CHARGE_ABSTOL"]
    );
    assert!(left.contains(&"`else"));
    assert_eq!(left.last(), Some(&"`endif"));
    assert!(left.iter().all(|directive| directive.starts_with('`')));
    let rendered = parsed.render(&out);
    assert!(
        rendered.contains(
            ": error: the text still holds the compiler directive `ifndef, which the parser cannot read\n"
        ),
        "{rendered}"
    );

    // The declarations are all there.
    assert_eq!(parsed.items().len(), 11);
    let natures: Vec<&NatureDecl> = parsed
        .items()
        .iter()
        .filter_map(|item| match item {
            Item::Nature(nature) => Some(nature),
            _ => None,
        })
        .collect();
    assert_eq!(
        natures
            .iter()
            .map(|nature| nature.name.name.as_str())
            .collect::<Vec<_>>(),
        [
            "Charge",
            "Current",
            "Flux",
            "Voltage",
            "Power",
            "Temperature"
        ]
    );
    // The `else` branches are still there, so each abstol is its default.
    let abstols: Vec<f64> = natures
        .iter()
        .map(
            |nature| match &nature.attribute("abstol").expect("abstol").value.kind {
                ExprKind::Number(Number::Real(abstol)) => *abstol,
                kind => panic!("{}: {kind:?}", nature.name.name),
            },
        )
        .collect();
    assert_eq!(abstols, [1e-14, 1e-12, 1e-9, 1e-6, 1e-9, 1e-4]);
    for nature in &natures {
        assert!(nature.attribute("units").is_some(), "{}", nature.name.name);
        assert!(nature.attribute("access").is_some(), "{}", nature.name.name);
    }
    assert_eq!(
        parsed
            .items()
            .iter()
            .filter(|item| matches!(item, Item::Discipline(_)))
            .count(),
        4
    );
}

#[test]
fn a_diagnostic_in_an_included_file_names_that_file_and_its_line_and_column() {
    let temp = TempDir::new("included");
    let header = temp.write(
        "dir/sub/disciplines.vams",
        concat!(
            "// a nature that lacks the value of its abstol\n",
            "nature Voltage;\n",
            "  units = \"V\";\n",
            "  access = V;\n",
            "  abstol = ;\n",
            "endnature\n",
            "discipline electrical;\n",
            "  potential;\n",
            "enddiscipline\n",
        ),
    );
    let root = temp.write(
        "dir/model.va",
        "`include \"sub/disciplines.vams\"\nmodule m(a);\n  inout a\nendmodule\n",
    );
    let out = expand_includes(&root, &SourceOptions::default()).expect("no diagnostic");
    let parsed = syntax::parse(&out, &syntax::Options::default());
    assert_eq!(
        messages(&parsed),
        [
            "expected a value for the nature attribute, found `;`",
            "expected the name of a nature, found `;`",
            "expected `,` or `;` after the ports, found `endmodule`",
        ]
    );
    assert_eq!(
        parsed
            .diagnostics()
            .iter()
            .map(|d| d.kind)
            .collect::<Vec<_>>(),
        [Kind::UnexpectedToken; 3]
    );
    assert_eq!(
        parsed.render(&out),
        format!(
            "{}:5:12: error: expected a value for the nature attribute, found `;`\n\
             \x20 included from {}:1:1\n\
             {}:8:12: error: expected the name of a nature, found `;`\n\
             \x20 included from {}:1:1\n\
             {}:4:1: error: expected `,` or `;` after the ports, found `endmodule`\n",
            shown(&header),
            shown(&root),
            shown(&header),
            shown(&root),
            shown(&root),
        )
    );
    assert_eq!(parsed.diagnostics().len(), 3);

    let map = out.source_map();
    let places: Vec<(String, usize, usize, &str)> = parsed
        .diagnostics()
        .iter()
        .map(|diagnostic| {
            let loc = map
                .lookup(diagnostic.span.expect("a span").lo)
                .expect("located");
            (
                map.file(loc.file).name().to_owned(),
                loc.line,
                loc.column,
                map.snippet(diagnostic.span.unwrap()).expect("in one file"),
            )
        })
        .collect();
    assert_eq!(
        places,
        [
            (shown(&header), 5, 12, ";"),
            (shown(&header), 8, 12, ";"),
            (shown(&root), 4, 1, "endmodule"),
        ]
    );
    let [Item::Nature(nature), Item::Discipline(discipline), Item::Module(module)] = parsed.items()
    else {
        panic!("three declarations: {:?}", parsed.items())
    };
    assert!(map.snippet(nature.span).is_some());
    assert_eq!(discipline.potential().map(|n| n.name.as_str()), Some(""));
    assert_eq!(module.ports.len(), 1);
}

#[test]
fn diagnostics_are_bounded_and_the_rest_is_counted() {
    let text = "module m;\n".to_owned() + &"wire w;\n".repeat(10) + "endmodule\n";
    let out = expand_includes_source("m.va", &text, &SourceOptions::default()).expect("no include");
    let parsed = syntax::parse(&out, &syntax::Options { max_diagnostics: 4 });
    assert_eq!(parsed.diagnostics().len(), 4);
    assert_eq!(parsed.diagnostics().suppressed(), 6);
    assert!(parsed.has_errors());
    assert!(parsed.items().len() == 1);
    assert_eq!(
        messages(&parsed),
        ["expected a declaration, found `wire`"; 4]
    );

    let stray = "é".repeat(7);
    let out =
        expand_includes_source("m.va", &stray, &SourceOptions::default()).expect("no include");
    let lexed = syntax::lex(&out, &syntax::Options { max_diagnostics: 2 });
    assert_eq!(lexed.tokens().len(), 1);
    assert_eq!(lexed.diagnostics().len(), 2);
    assert_eq!(lexed.diagnostics().suppressed(), 5);
    assert!(lexed.has_errors());
    assert_eq!(lexed.into_tokens().len(), 1);

    let out =
        expand_includes_source("m.va", &stray, &SourceOptions::default()).expect("no include");
    let parsed = syntax::parse(&out, &syntax::Options { max_diagnostics: 0 });
    assert!(parsed.diagnostics().is_empty());
    assert_eq!(parsed.diagnostics().suppressed(), 7);
    assert!(parsed.has_errors());
    assert!(parsed.items().is_empty());
    assert!(parsed
        .render(&out)
        .ends_with("error: 7 further diagnostics were not recorded, the limit being 0\n"));
}

#[test]
fn tokens_carry_the_source_they_were_written_in() {
    let temp = TempDir::new("tokens");
    let leaf = temp.write("leaf.va", "(* units = \"A\" *)\nparameter real r = 1.5p;\n");
    let root = temp.write("top.va", "`include \"leaf.va\"module m(a);\nendmodule\n");
    let out = expand_includes(&root, &SourceOptions::default()).expect("no diagnostic");
    let lexed = syntax::lex(&out, &syntax::Options::default());
    assert!(!lexed.has_errors());
    let map = out.source_map();
    let files = [shown(&leaf), shown(&root)];

    // Every token starts and ends at a real position of one of the two
    // files, and lies in one of them.
    for token in lexed.tokens() {
        let start = map
            .lookup(token.span.lo)
            .expect("every token starts somewhere");
        assert!(
            files.contains(&map.file(start.file).name().to_owned()),
            "{token:?}"
        );
        if token.kind == TokenKind::Eof {
            assert!(token.span.is_empty());
            assert_eq!(token.span.lo, out.source_map().files()[0].span().hi);
            continue;
        }
        let end = map
            .lookup(BytePos(token.span.hi.0 - 1))
            .expect("every token ends somewhere");
        assert_eq!(start.file, end.file, "{token:?}");
    }
    assert_eq!(
        lexed.tokens().last().map(|token| token.kind),
        Some(TokenKind::Eof)
    );

    // A token of the included file is located in that file, at the line
    // and column it is written on.
    let located: Vec<(&str, String, usize, usize)> = lexed
        .tokens()
        .iter()
        .filter(|token| matches!(token.kind, TokenKind::Number(_) | TokenKind::Str))
        .map(|token| {
            let loc = map.lookup(token.span.lo).expect("located");
            (
                map.snippet(token.span).expect("in one file"),
                map.file(loc.file).name().to_owned(),
                loc.line,
                loc.column,
            )
        })
        .collect();
    assert_eq!(
        located,
        [
            ("\"A\"", shown(&leaf), 1, 12),
            ("1.5p", shown(&leaf), 2, 20),
        ]
    );
    assert_eq!(
        lexed
            .tokens()
            .iter()
            .filter_map(|token| match token.kind {
                TokenKind::Number(number) => Some(number),
                _ => None,
            })
            .collect::<Vec<_>>(),
        [Number::Real(1.5e-12)]
    );

    // The parameter before the module is not a declaration of the top level.
    let parsed = syntax::parse(&out, &syntax::Options::default());
    assert_eq!(
        messages(&parsed),
        [
            "expected `nature`, `discipline` or `module`, found `parameter`",
            "expected `nature`, `discipline` or `module`, found `real`",
        ]
    );
    let [Item::Module(module)] = parsed.items() else {
        panic!("one module")
    };
    assert_eq!(module.name.name, "m");
}

#[test]
fn a_module_keeps_its_attributes_ports_nodes_parameters_variables_and_branches() {
    let text = concat!(
        "(* desc = \"a resistor\", units = \"Ohms\" *)\n",
        "module resistor #(-1) (p, n);\n",
        "endmodule\n",
    );
    let (out, parsed) = parse(text, &syntax::Options::default());
    assert_eq!(
        messages(&parsed),
        ["expected `parameter`, which opens a parameter of the module header, found `-`"]
    );
    let [Item::Module(module)] = parsed.items() else {
        panic!("one module")
    };
    assert_eq!(module.ports.len(), 2);
    assert_eq!(
        out.source_map().snippet(module.span),
        Some("module resistor #(-1) (p, n);\nendmodule")
    );

    let text = concat!(
        "(* desc = \"a resistor\" *)\n",
        "module resistor(p, n);\n",
        "  (* desc = \"resistance\", units = \"Ohms\" *)\n",
        "  parameter real r = 1k from (0:inf);\n",
        "  (* desc = \"temperature coefficient\" *)\n",
        "  parameter real tc1 = 0 from [-10:10] exclude 0, tc2 = 0;\n",
        "  branch (p, n) pn;\n",
        "  real i;\n",
        "endmodule\n",
    );
    let (out, parsed) = parse(text, &syntax::Options::default());
    assert!(!parsed.has_errors(), "{}", parsed.render(&out));
    let [Item::Module(module)] = parsed.items() else {
        panic!("one module")
    };
    let map = out.source_map();
    assert_eq!(module.attributes.len(), 1);
    assert_eq!(module.attributes[0].name.name, "desc");
    assert_eq!(
        module.attributes[0].value.as_ref().map(|v| &v.kind),
        Some(&ExprKind::Str("a resistor".to_owned()))
    );
    let [ModuleItem::Parameter(r), ModuleItem::Parameter(tc), ModuleItem::Branch(pn), ModuleItem::Variable(i)] =
        &module.items[..]
    else {
        panic!("the items: {:?}", module.items)
    };
    assert_eq!(
        r.attributes
            .iter()
            .map(|a| a.name.name.as_str())
            .collect::<Vec<_>>(),
        ["desc", "units"]
    );
    assert_eq!(map.snippet(r.attributes[1].span), Some("units = \"Ohms\""));
    let [r] = &r.params[..] else {
        panic!("one parameter")
    };
    assert_eq!(r.name.name, "r");
    assert_eq!(r.default.kind, ExprKind::Number(Number::Real(1000.0)));
    assert_eq!(map.snippet(r.default.span), Some("1k"));
    let [ValueRange::From(range)] = &r.ranges[..] else {
        panic!("one `from` range")
    };
    assert_eq!((range.lo.inclusive, range.hi.inclusive), (false, false));
    assert_eq!(map.snippet(range.span), Some("(0:inf)"));
    assert_eq!(tc.params.len(), 2);
    assert_eq!(tc.attributes[0].name.name, "desc");
    assert_eq!(tc.params[0].ranges.len(), 2);
    assert!(tc.params[1].ranges.is_empty());
    assert_eq!(
        map.snippet(tc.params[0].span),
        Some("tc1 = 0 from [-10:10] exclude 0")
    );
    assert!(
        matches!(&pn.terminals, compactc::syntax::BranchTerminals::Nets { from, to } if from.name == "p" && to.as_ref().map(|t| t.name.as_str()) == Some("n"))
    );
    assert_eq!((i.ty.as_str(), i.vars.len()), ("real", 1));
}

#[test]
fn malformed_text_reports_its_span_and_never_panics() {
    let cases: &[(&str, &[Kind], &str)] = &[
        (
            "module m;\n  electrical a\nendmodule",
            &[Kind::UnexpectedToken],
            "endmodule",
        ),
        (
            "module m;\n  parameter real r = 1 from [0 1];\nendmodule",
            &[Kind::UnexpectedToken],
            "1",
        ),
        (
            "module m;\n  parameter real r = 1 from [0:1] exclude;\nendmodule",
            &[Kind::UnexpectedToken],
            ";",
        ),
        (
            "module m;\n  parameter real r = 1 from 0:1];\nendmodule",
            &[Kind::UnexpectedToken],
            "0",
        ),
        (
            "nature n;\n  access = ;\nendnature",
            &[Kind::UnexpectedToken],
            ";",
        ),
        (
            "discipline d;\n  potential = Voltage;\nenddiscipline",
            &[Kind::UnexpectedToken],
            "=",
        ),
        (
            "(* desc = \"x\" module m;\nendmodule",
            &[Kind::UnterminatedAttribute, Kind::UnexpectedToken],
            "(* desc = \"x\" module m;\nendmodule",
        ),
        (
            "module m;\n  /* a comment left open\nendmodule",
            &[Kind::UnterminatedComment, Kind::UnexpectedToken],
            "/* a comment left open\nendmodule",
        ),
        (
            "module m;\n  (* desc = \"left open *)\nendmodule",
            &[Kind::UnterminatedString, Kind::UnterminatedAttribute],
            "\"left open *)",
        ),
        (
            "module m;\n  parameter real r = 9.;\nendmodule",
            &[Kind::MalformedNumber],
            "9.",
        ),
        (
            "module m;\n  parameter real r = 1.5pF;\nendmodule",
            &[Kind::MalformedNumber],
            "1.5pF",
        ),
        (
            "module m;\n  parameter real r = `P_Q;\nendmodule",
            &[Kind::CompilerDirective, Kind::UnexpectedToken],
            "`P_Q",
        ),
        (
            "module m;\n  parameter real r = é;\nendmodule",
            &[Kind::StrayCharacter, Kind::UnexpectedToken],
            "é",
        ),
    ];
    for (text, kinds, anchor) in cases {
        let (out, parsed) = parse(text, &syntax::Options::default());
        let found: Vec<Kind> = parsed.diagnostics().iter().map(|d| d.kind).collect();
        assert_eq!(&found[..kinds.len().min(found.len())], *kinds, "{text:?}");
        let diagnostic = &parsed.diagnostics().iter().next().expect("one diagnostic");
        let span = diagnostic.span.expect("a span");
        assert_eq!(out.source_map().snippet(span), Some(*anchor), "{text:?}");
        assert!(out.source_map().lookup(span.lo).is_some(), "{text:?}");
        assert!(!parsed.items().is_empty(), "{text:?}");
    }

    // Empty text, and text that stops in the middle of a declaration.
    let (out, parsed) = parse("", &syntax::Options::default());
    assert!(parsed.items().is_empty());
    assert!(parsed.diagnostics().is_empty());
    assert_eq!(parsed.render(&out), "");
    for cut in [
        "module",
        "module m",
        "module m(",
        "module m(#",
        "module m;",
        "nature",
        "nature n;",
        "discipline d",
        "(*",
    ] {
        let (out, parsed) = parse(cut, &syntax::Options::default());
        assert!(parsed.has_errors(), "{cut:?}");
        let rendered = parsed.render(&out);
        assert!(
            rendered.starts_with("model.va:1:") && rendered.contains(": error: expected "),
            "{cut:?}: {rendered}"
        );
    }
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
    // Fragments of tokens and declarations, put together at random: every
    // kind of token, tokens left open, and declarations cut off.
    let fragments = [
        "module",
        "endmodule",
        "macromodule",
        "nature",
        "endnature",
        "discipline",
        "enddiscipline",
        "potential",
        "flow",
        "domain",
        "continuous",
        "abstol",
        "access",
        "units",
        "inf",
        "from",
        "exclude",
        "parameter",
        "real",
        "integer",
        "branch",
        "ground",
        "electrical",
        "a",
        "b",
        "=",
        "(",
        ")",
        "[",
        "]",
        "{",
        "}",
        ",",
        ";",
        ":",
        "?",
        "<",
        ">",
        "<+",
        "-",
        "+",
        "*",
        "/",
        "~^",
        "===",
        "**",
        "#",
        "@",
        "'",
        ".",
        "1",
        "1.5p",
        "8'hFF",
        "1e",
        ".5",
        "9.",
        "1_0",
        "\"abc\"",
        "\"open",
        "\"",
        "\\bus",
        "\\",
        "$vt",
        "$",
        "`define",
        "`\"",
        "`",
        "é",
        "中",
        "(*",
        "*)",
        "(*)",
        "/*",
        "*/",
        "//",
        "\n",
        " ",
        "\r\n",
        "\t",
        "end",
        "begin",
        "analog",
    ];
    let mut sequence = Sequence(0x9e37_79b9_7f4a_7c15);
    let (mut clean, mut failed, mut items) = (0, 0, 0);
    for _ in 0..20_000 {
        let mut text = String::new();
        for _ in 0..sequence.next() % 16 {
            text.push_str(fragments[(sequence.next() % fragments.len() as u64) as usize]);
            if sequence.next().is_multiple_of(3) {
                text.push('\n');
            }
        }
        let options = syntax::Options {
            max_diagnostics: (sequence.next() % 6) as usize,
        };
        let out =
            expand_includes_source("top.va", &text, &SourceOptions::default()).expect("no include");
        let lexed = syntax::lex(&out, &options);
        let map = out.source_map();
        let mut position = 0;
        for token in lexed.tokens() {
            assert!(token.span.lo.0 >= position, "{text:?}: {token:?}");
            position = token.span.lo.0;
            assert!(map.lookup(token.span.lo).is_some(), "{text:?}: {token:?}");
        }
        for diagnostic in lexed.diagnostics().iter() {
            assert!(
                map.lookup(diagnostic.span.expect("a span").lo).is_some(),
                "{text:?}: {diagnostic}"
            );
        }
        let parsed = syntax::parse(&out, &options);
        assert!(parsed.diagnostics().len() <= options.max_diagnostics);
        for diagnostic in parsed.diagnostics().iter() {
            let span = diagnostic.span.expect("a span");
            assert!(map.lookup(span.lo).is_some(), "{text:?}: {diagnostic}");
            if !span.is_empty() {
                let last = BytePos(span.hi.0 - 1);
                assert!(
                    map.files()
                        .iter()
                        .any(|file| file.span().lo <= last && last <= file.span().hi),
                    "{text:?}: {diagnostic}"
                );
            }
            assert!(!diagnostic.message.is_empty());
        }
        let rendered = parsed.render(&out);
        assert_eq!(
            rendered.lines().count(),
            parsed.diagnostics().len() + usize::from(parsed.diagnostics().suppressed() > 0)
        );
        items += parsed.items().len();
        if parsed.has_errors() {
            failed += 1;
        } else {
            clean += 1;
        }
    }
    assert!(
        clean > 1000 && failed > 1000,
        "{clean} clean, {failed} failed, {items} items"
    );
}
