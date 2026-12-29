//! `compactc::syntax` through its public interface: the tokens and the
//! source they are located in, the declarations of the bundled nature and
//! discipline header, the analog behavior of the model fixtures, and what is
//! reported of malformed text.
//!
//! The directives inside the bundled header are not interpreted until macros
//! and conditionals are processed, so the header is parsed from a form of it
//! this test frees of directives itself, and once as it is.

mod common;

use common::{shown, Scratch, Sequence};
use compactc::preproc::{
    bundled_header, expand_includes, expand_includes_source, preprocess, preprocess_source,
    Options as SourceOptions,
};
use compactc::syntax::{
    self, AccessBranch, AnalogBlock, BinaryOp, BytePos, CaseItem, Direction, DisciplineItem,
    ExprKind, Item, Kind, ModuleItem, NatureDecl, Number, Side, Stmt, StmtKind, TokenKind, Type,
    ValueRange,
};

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

    let temp = Scratch::new("disciplines");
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
    let temp = Scratch::new("included");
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
    let temp = Scratch::new("tokens");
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
        "analog initial",
        "if",
        "else",
        "case",
        "casex",
        "endcase",
        "default",
        "for",
        "while",
        "repeat",
        "forever",
        "@",
        "ddt(",
        "limexp(",
        "exp(",
        "$vt",
        "$param_given",
        "<+",
        ":",
        "<",
        ">",
        "[",
        "]",
        "V(",
        "I(<p>)",
        "x = 1;",
        "function",
        "endfunction",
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

/// The model `name`, read from `text`: the output of the preprocessor, and
/// what the parser makes of it. These are the two stages a file passes.
fn read_model(name: &str, text: &str) -> (compactc::preproc::Preprocessed, syntax::Parsed) {
    let out = preprocess_source(name, text, &SourceOptions::default())
        .expect("the preprocessor succeeds");
    let parsed = syntax::parse(&out, &syntax::Options::default());
    (out, parsed)
}

/// The analog blocks of the last module of a parse, the one a fixture
/// defines after the standard header.
fn analog_blocks(parsed: &syntax::Parsed) -> Vec<&AnalogBlock> {
    let [.., Item::Module(module)] = parsed.items() else {
        panic!("a module comes last: {} items", parsed.items().len())
    };
    module
        .items
        .iter()
        .filter_map(|item| match item {
            ModuleItem::Analog(block) => Some(block),
            _ => None,
        })
        .collect()
}

/// The statements of an analog block and of everything it nests, in the
/// order they are written.
fn statements<'a>(statement: &'a Stmt, out: &mut Vec<&'a Stmt>) {
    out.push(statement);
    match &statement.kind {
        StmtKind::Block(block) => block.statements.iter().for_each(|s| statements(s, out)),
        StmtKind::If(conditional) => {
            conditional
                .arms
                .iter()
                .for_each(|arm| statements(&arm.statement, out));
            if let Some(otherwise) = &conditional.otherwise {
                statements(otherwise, out);
            }
        }
        StmtKind::Loop(loop_stmt) => statements(&loop_stmt.body, out),
        StmtKind::Case(case) => case.items.iter().for_each(|item| match item {
            CaseItem::Labels { statement, .. } | CaseItem::Default(statement) => {
                statements(statement, out)
            }
        }),
        StmtKind::InitialStep(event) => statements(&event.statement, out),
        StmtKind::Null | StmtKind::Invalid | StmtKind::Unsupported(_) => {}
        StmtKind::Assignment(_) | StmtKind::Contribution(_) | StmtKind::SystemTask(_) => {}
    }
}

/// The names of the functions an expression calls, in order.
fn calls_in<'a>(expr: &'a compactc::syntax::Expr, out: &mut Vec<&'a str>) {
    match &expr.kind {
        ExprKind::Unary { operand, .. } => calls_in(operand, out),
        ExprKind::Binary { lhs, rhs, .. } => {
            calls_in(lhs, out);
            calls_in(rhs, out);
        }
        ExprKind::Conditional {
            condition,
            then,
            otherwise,
        } => {
            calls_in(condition, out);
            calls_in(then, out);
            calls_in(otherwise, out);
        }
        ExprKind::Call { callee, args } => {
            out.push(callee.name.as_str());
            args.iter().for_each(|arg| calls_in(arg, out));
        }
        ExprKind::List(entries) => entries.iter().for_each(|entry| calls_in(entry, out)),
        ExprKind::PortAccess(_)
        | ExprKind::Number(_)
        | ExprKind::Str(_)
        | ExprKind::Ident(_)
        | ExprKind::Inf
        | ExprKind::Missing => {}
    }
}

fn branch(branch: &AccessBranch) -> String {
    match branch {
        AccessBranch::One(name) => format!("One({})", name.name),
        AccessBranch::Nets { from, to } => format!("Nets({}, {})", from.name, to.name),
        AccessBranch::Port(port) => format!("Port({})", port.name),
    }
}

/// One line per statement of an analog block: what it is and, for the ones
/// that write, where it writes.
fn outline(analog: &AnalogBlock) -> Vec<String> {
    let mut found = Vec::new();
    statements(&analog.statement, &mut found);
    found
        .iter()
        .map(|statement| match &statement.kind {
            StmtKind::Null => ";".to_owned(),
            StmtKind::Invalid => "invalid".to_owned(),
            StmtKind::InitialStep(_) => "initial_step".to_owned(),
            StmtKind::Unsupported(what) => format!("unsupported {what:?}"),
            StmtKind::SystemTask(task) => {
                format!("{}({})", task.name.name, task.args.len())
            }
            StmtKind::Block(block) => format!(
                "block {}",
                block.name.as_ref().map_or("-", |name| name.name.as_str())
            ),
            StmtKind::Assignment(assignment) => format!("{} =", assignment.target.name),
            StmtKind::Contribution(contribution) => format!(
                "{}({}) <+",
                contribution.target.function.name,
                branch(&contribution.target.branch)
            ),
            StmtKind::If(conditional) => format!(
                "if {} {}",
                conditional.arms.len(),
                usize::from(conditional.otherwise.is_some())
            ),
            StmtKind::Case(case) => format!("{} {}", case.kind.as_str(), case.items.len()),
            StmtKind::Loop(loop_stmt) => format!(
                "{} {} {}",
                loop_stmt.kind.as_str(),
                usize::from(loop_stmt.initial.is_some()),
                usize::from(loop_stmt.step.is_some())
            ),
        })
        .collect()
}

const RESISTOR: &str = include_str!("fixtures/analog/resistor.va");
const PARALLEL_RC: &str = include_str!("fixtures/analog/parallel_rc.va");
const DIODE: &str = include_str!("fixtures/analog/diode.va");
const VCCS: &str = include_str!("fixtures/analog/vccs.va");

#[test]
fn the_analog_fixtures_preprocess_and_parse_with_no_diagnostic() {
    let fixtures: [(&str, &str, &[&str]); 4] = [
        ("resistor.va", RESISTOR, &["V(One(ab)) <+"]),
        (
            "parallel_rc.va",
            PARALLEL_RC,
            &[
                "block network",
                "v =",
                "I(Nets(p, n)) <+",
                "I(Nets(p, n)) <+",
            ],
        ),
        (
            "diode.va",
            DIODE,
            &[
                "block -",
                "vd =",
                "id =",
                "if 1 1",
                "block -",
                "qd =",
                "block -",
                "qd =",
                "I(One(junction)) <+",
                "I(One(capacitance)) <+",
            ],
        ),
        (
            "vccs.va",
            VCCS,
            &[
                "block -",
                "vc =",
                "case 4",
                "out =",
                "out =",
                "out =",
                "out =",
                "I(Nets(p, n)) <+",
            ],
        ),
    ];
    for (file, text, expected) in fixtures {
        let (out, parsed) = read_model(file, text);
        assert!(!parsed.has_errors(), "{file}: {}", parsed.render(&out));
        // The standard header is interpreted: no directive is left, and the
        // model comes after its natures and disciplines.
        assert!(!out.text().contains('`'), "{file}");
        assert_eq!(parsed.items().len(), 11, "{file}");
        let blocks = analog_blocks(&parsed);
        let [analog] = &blocks[..] else {
            panic!("{file}: one analog block, found {}", blocks.len())
        };
        assert!(!analog.initial, "{file}");
        assert!(analog.attributes.is_empty(), "{file}");
        assert_eq!(outline(analog), expected, "{file}");

        // Every statement is written in the model file, at a real place.
        let map = out.source_map();
        let mut found = Vec::new();
        statements(&analog.statement, &mut found);
        for statement in found {
            let loc = map.lookup(statement.span.lo).expect("located");
            assert_eq!(map.file(loc.file).name(), file, "{file}: {statement:?}");
            assert!(
                map.snippet(statement.span).is_some(),
                "{file}: {statement:?}"
            );
        }
        let loc = map.lookup(analog.span.lo).expect("located");
        assert_eq!(map.file(loc.file).name(), file);
        assert!(map
            .snippet(analog.span)
            .expect("in one file")
            .starts_with("analog"));
    }

    // The resistor, statement by statement.
    let (out, parsed) = read_model("resistor.va", RESISTOR);
    let [analog] = analog_blocks(&parsed)[..] else {
        panic!("one analog block")
    };
    let StmtKind::Contribution(contribution) = &analog.statement.kind else {
        panic!("a contribution: {:?}", analog.statement)
    };
    assert_eq!(contribution.target.function.name, "V");
    assert!(matches!(&contribution.target.branch, AccessBranch::One(name) if name.name == "ab"));
    let ExprKind::Binary { op, lhs, rhs } = &contribution.value.kind else {
        panic!("a product: {:?}", contribution.value)
    };
    assert_eq!(*op, BinaryOp::Mul);
    assert!(matches!(&lhs.kind, ExprKind::Ident(name) if name.name == "r"));
    assert!(
        matches!(&rhs.kind, ExprKind::Call { callee, args } if callee.name == "I"
            && matches!(&args[..], [arg] if matches!(&arg.kind, ExprKind::Ident(name) if name.name == "ab"))),
        "{rhs:?}"
    );
    let map = out.source_map();
    let loc = map.lookup(analog.span.lo).expect("located");
    assert_eq!(
        (map.file(loc.file).name(), map.snippet(analog.span)),
        ("resistor.va", Some("analog V(ab) <+ r * I(ab);"))
    );
    assert_eq!((loc.line, loc.column), (17, 3));
    assert_eq!(
        (
            map.snippet(contribution.target.span),
            map.snippet(contribution.target.function.span),
            map.snippet(lhs.span),
            map.snippet(rhs.span)
        ),
        (Some("V(ab)"), Some("V"), Some("r"), Some("I(ab)"))
    );
    let [Item::Module(module)] = &parsed.items()[10..] else {
        panic!("the model comes after the header")
    };
    assert_eq!(module.name.name, "resistor");
    assert_eq!(
        map.snippet(module.span),
        Some(
            "module resistor(p, n);\n  inout p, n;\n  electrical p, n;\n  branch (p, n) ab;\n  \
             parameter real r = 1k from (0:inf);\n\n  analog V(ab) <+ r * I(ab);\nendmodule"
        )
    );

    // The same file from disk, through `preprocess`.
    let path = common::crate_dir().join("tests/fixtures/analog/resistor.va");
    let from_disk = preprocess(&path, &SourceOptions::default()).expect("no diagnostic");
    let parsed = syntax::parse(&from_disk, &syntax::Options::default());
    assert!(!parsed.has_errors(), "{}", parsed.render(&from_disk));
    assert_eq!(analog_blocks(&parsed).len(), 1);
}

#[test]
fn the_parallel_rc_fixture_reads_a_named_block_and_two_contributions_to_one_branch() {
    let (out, parsed) = read_model("parallel_rc.va", PARALLEL_RC);
    assert!(!parsed.has_errors(), "{}", parsed.render(&out));
    let [analog] = analog_blocks(&parsed)[..] else {
        panic!("one analog block")
    };
    let StmtKind::Block(block) = &analog.statement.kind else {
        panic!("a block")
    };
    assert_eq!(
        block.name.as_ref().map(|name| name.name.as_str()),
        Some("network")
    );
    let [compactc::syntax::BlockItem::Variable(reals)] = &block.declarations[..] else {
        panic!("one declaration: {:?}", block.declarations)
    };
    assert_eq!(
        (
            reals.ty.as_str(),
            reals.vars.len(),
            reals.vars[0].name.name.as_str()
        ),
        ("real", 1, "v")
    );
    let [compactc::syntax::StmtKind::Assignment(voltage), conductance, capacitance] =
        &block.statements.iter().map(|s| &s.kind).collect::<Vec<_>>()[..]
    else {
        panic!("three statements: {:?}", block.statements)
    };
    assert!(matches!(&voltage.value.kind, ExprKind::Call { callee, .. } if callee.name == "V"));
    let map = out.source_map();
    for (statement, expression, calls) in [
        (conductance, "v / r", vec![]),
        (capacitance, "c * ddt(v)", vec!["ddt"]),
    ] {
        let StmtKind::Contribution(contribution) = statement else {
            panic!("a contribution: {statement:?}")
        };
        assert_eq!(
            (
                contribution.target.function.name.as_str(),
                map.snippet(contribution.target.span),
                map.snippet(contribution.value.span),
            ),
            ("I", Some("I(p, n)"), Some(expression))
        );
        let mut found = Vec::new();
        calls_in(&contribution.value, &mut found);
        assert_eq!(found, calls);
    }
}

#[test]
fn the_diode_fixture_reads_its_conditional_statement_and_its_functions() {
    let (out, parsed) = read_model("diode.va", DIODE);
    assert!(!parsed.has_errors(), "{}", parsed.render(&out));
    let [analog] = analog_blocks(&parsed)[..] else {
        panic!("one analog block")
    };
    let StmtKind::Block(block) = &analog.statement.kind else {
        panic!("a block")
    };
    assert!(block.name.is_none() && block.declarations.is_empty());

    // The current is a limited exponential of the branch voltage over
    // n times the thermal voltage.
    let StmtKind::Assignment(current) = &block.statements[1].kind else {
        panic!("the current: {:?}", block.statements[1])
    };
    assert_eq!(current.target.name, "id");
    // is * (limexp(vd / (n * $vt)) - 1.0)
    let ExprKind::Binary {
        op: BinaryOp::Mul,
        rhs,
        ..
    } = &current.value.kind
    else {
        panic!("a product: {:?}", current.value)
    };
    let ExprKind::Binary {
        op: BinaryOp::Sub,
        lhs,
        ..
    } = &rhs.kind
    else {
        panic!("a difference: {rhs:?}")
    };
    let ExprKind::Call { callee, args } = &lhs.kind else {
        panic!("a call: {lhs:?}")
    };
    assert_eq!((callee.name.as_str(), args.len()), ("limexp", 1));
    let mut found = Vec::new();
    calls_in(&current.value, &mut found);
    assert_eq!(found, ["limexp"]);
    let map = out.source_map();
    assert_eq!(map.snippet(args[0].span), Some("vd / (n * $vt)"));

    // The charge: a conditional statement whose two branches are blocks.
    let StmtKind::If(conditional) = &block.statements[2].kind else {
        panic!("the conditional statement: {:?}", block.statements[2])
    };
    assert_eq!(conditional.arms.len(), 1);
    assert_eq!(
        map.snippet(conditional.arms[0].condition.span),
        Some("vd < phi")
    );
    let StmtKind::Block(depleted) = &conditional.arms[0].statement.kind else {
        panic!("a block")
    };
    let StmtKind::Block(flat) = &conditional.otherwise.as_ref().expect("else").kind else {
        panic!("a block")
    };
    let [compactc::syntax::StmtKind::Assignment(low)] = &depleted
        .statements
        .iter()
        .map(|s| &s.kind)
        .collect::<Vec<_>>()[..]
    else {
        panic!("one assignment: {:?}", depleted.statements)
    };
    let [compactc::syntax::StmtKind::Assignment(high)] =
        &flat.statements.iter().map(|s| &s.kind).collect::<Vec<_>>()[..]
    else {
        panic!("one assignment: {:?}", flat.statements)
    };
    for (assignment, calls) in [(&low.value, vec!["sqrt"]), (&high.value, vec![])] {
        let mut found = Vec::new();
        calls_in(assignment, &mut found);
        assert_eq!(found, calls);
    }
    assert_eq!(
        (
            map.snippet(conditional.arms[0].statement.span),
            map.snippet(conditional.otherwise.as_ref().expect("else").span),
            map.snippet(block.statements[3].span),
            map.snippet(block.statements[4].span),
        ),
        (
            Some("begin\n      qd = tt * id + 2.0 * cjo * phi * (1.0 - sqrt(1.0 - vd / phi));\n    end"),
            Some("begin\n      qd = tt * id + 2.0 * cjo * phi;\n    end"),
            Some("I(junction) <+ id;"),
            Some("I(capacitance) <+ ddt(qd);"),
        )
    );
}

#[test]
fn the_vccs_fixture_reads_its_case_and_its_labels() {
    let (out, parsed) = read_model("vccs.va", VCCS);
    assert!(!parsed.has_errors(), "{}", parsed.render(&out));
    let [analog] = analog_blocks(&parsed)[..] else {
        panic!("one analog block")
    };
    let StmtKind::Block(block) = &analog.statement.kind else {
        panic!("a block")
    };
    let StmtKind::Case(case) = &block.statements[1].kind else {
        panic!("the case statement: {:?}", block.statements[1])
    };
    assert_eq!(case.kind, compactc::syntax::CaseKind::Case);
    let map = out.source_map();
    assert_eq!(map.snippet(case.selector.span), Some("law"));
    let [CaseItem::Labels {
        labels,
        statement: first,
    }, CaseItem::Labels {
        statement: second, ..
    }, CaseItem::Labels {
        statement: third, ..
    }, CaseItem::Default(fallback)] = &case.items[..]
    else {
        panic!("four items: {:?}", case.items)
    };
    assert_eq!(labels.len(), 1);
    assert_eq!(map.snippet(labels[0].span), Some("1"));
    for (item, calls) in [
        (first, vec![]),
        (second, vec!["tanh"]),
        (third, vec!["ln", "exp"]),
        (fallback, vec!["hypot"]),
    ] {
        let StmtKind::Assignment(assignment) = &item.kind else {
            panic!("an assignment: {item:?}")
        };
        assert_eq!(assignment.target.name, "out");
        let mut found = Vec::new();
        calls_in(&assignment.value, &mut found);
        assert_eq!(found, calls);
    }
    let whole = map
        .snippet(block.statements[1].span)
        .expect("in one file")
        .to_owned();
    assert!(
        whole.starts_with("case (law)") && whole.ends_with("endcase"),
        "{whole}"
    );
}

#[test]
fn an_assignment_pattern_is_read_as_a_list_of_its_entries() {
    // The inline table of `noise_table` (Accellera Verilog-AMS LRM,
    // 4.6.4.3): `'{` opens it, its entries are expressions, and the pattern
    // is one expression that covers them all. The same pattern in an
    // assignment is read the same way; where one may stand is for the
    // semantic stage.
    let (out, parsed) = read_model(
        "tables.va",
        concat!(
            "`include \"disciplines.vams\"\n",
            "module m(p, n);\n",
            "  inout p, n;\n",
            "  electrical p, n;\n",
            "  real x;\n",
            "  analog begin\n",
            "    I(p, n) <+ noise_table('{1.0, 1e-20, 1e3, 1e-22}, \"table\")\n",
            "      + noise_table_log('{10, -2e-20});\n",
            "    x = '{1, 2 * 3};\n",
            "  end\n",
            "endmodule\n",
        ),
    );
    assert!(!parsed.has_errors(), "{}", parsed.render(&out));
    let [analog] = analog_blocks(&parsed)[..] else {
        panic!("one analog block")
    };
    let StmtKind::Block(block) = &analog.statement.kind else {
        panic!("a block")
    };
    let [StmtKind::Contribution(contribution), StmtKind::Assignment(assignment)] =
        &block.statements.iter().map(|s| &s.kind).collect::<Vec<_>>()[..]
    else {
        panic!("a contribution and an assignment: {:?}", block.statements)
    };
    let map = out.source_map();
    // The value of the contribution is a sum of the two calls, each with
    // its pattern for the first argument.
    let ExprKind::Binary { lhs, rhs, .. } = &contribution.value.kind else {
        panic!("a sum: {:?}", contribution.value)
    };
    fn unpack(
        call: &compactc::syntax::Expr,
    ) -> (&str, &[compactc::syntax::Expr], &[compactc::syntax::Expr]) {
        let ExprKind::Call { callee, args } = &call.kind else {
            panic!("a call: {call:?}")
        };
        let ExprKind::List(entries) = &args[0].kind else {
            panic!("an assignment pattern: {:?}", args[0])
        };
        (callee.name.as_str(), args, entries)
    }
    let written = |entry: &compactc::syntax::Expr| map.snippet(entry.span);
    let (name, args, entries) = unpack(lhs);
    assert_eq!(name, "noise_table");
    assert_eq!(map.snippet(args[0].span), Some("'{1.0, 1e-20, 1e3, 1e-22}"));
    assert_eq!(
        entries.iter().map(written).collect::<Vec<_>>(),
        [Some("1.0"), Some("1e-20"), Some("1e3"), Some("1e-22")]
    );
    assert_eq!(args.len(), 2);
    assert!(matches!(&args[1].kind, ExprKind::Str(name) if name == "table"));
    let (name, args, entries) = unpack(rhs);
    assert_eq!(name, "noise_table_log");
    assert_eq!(map.snippet(args[0].span), Some("'{10, -2e-20}"));
    assert_eq!(args.len(), 1);
    assert_eq!(
        entries.iter().map(written).collect::<Vec<_>>(),
        [Some("10"), Some("-2e-20")]
    );
    assert!(matches!(entries[1].kind, ExprKind::Unary { .. }));
    // In an assignment, the pattern is the value: a list of two entries.
    let ExprKind::List(entries) = &assignment.value.kind else {
        panic!("an assignment pattern: {:?}", assignment.value)
    };
    assert_eq!(map.snippet(assignment.value.span), Some("'{1, 2 * 3}"));
    assert_eq!(
        entries.iter().map(written).collect::<Vec<_>>(),
        [Some("1"), Some("2 * 3")]
    );
    assert!(matches!(entries[1].kind, ExprKind::Binary { .. }));
}

#[test]
fn a_macro_writes_the_branches_of_the_stepped_source() {
    // A file beside the fixtures includes the model, so that the model finds
    // the header taps.vams next to it.
    let dir = common::crate_dir().join("tests/fixtures/analog");
    let top = dir.join("top.va");
    let top = top.to_str().expect("the path is UTF-8");
    for (defined, taps) in [("", 3), ("`define FOUR_TAPS\n", 4)] {
        let (out, parsed) = read_model(top, &format!("{defined}`include \"stepped_source.va\"\n"));
        assert!(!parsed.has_errors(), "{}", parsed.render(&out));
        assert!(!out.text().contains('`'));
        let blocks = analog_blocks(&parsed);
        let [analog] = &blocks[..] else {
            panic!("one analog block, found {}", blocks.len())
        };
        let outline = outline(analog);
        assert_eq!(outline.len(), taps + 2, "{outline:?}");
        assert_eq!(outline[1], "vctl =");
        for (k, line) in outline[2..].iter().enumerate() {
            assert_eq!(*line, format!("I(Nets(out{}, n)) <+", k + 1));
        }
        let StmtKind::Block(block) = &analog.statement.kind else {
            panic!("a block")
        };
        let map = out.source_map();
        for (k, statement) in block.statements[1..].iter().enumerate() {
            // What the macro writes: gm * (vctl - (k) * `STEP).
            let StmtKind::Contribution(contribution) = &statement.kind else {
                panic!("a contribution: {statement:?}")
            };
            let ExprKind::Binary { rhs, .. } = &contribution.value.kind else {
                panic!("a product: {:?}", contribution.value)
            };
            let ExprKind::Binary { rhs: step, .. } = &rhs.kind else {
                panic!("a difference: {rhs:?}")
            };
            let ExprKind::Binary { lhs: index, .. } = &step.kind else {
                panic!("a product: {step:?}")
            };
            let placed = |expr: &compactc::syntax::Expr| {
                let loc = map.lookup(expr.span.lo).expect("located");
                (
                    map.file(loc.file).name().to_owned(),
                    map.snippet(expr.span).map(str::to_owned),
                )
            };
            // The statement combines the text of the macro, its argument and
            // the header: it is located where the model uses the macro.
            let invocation = map.snippet(statement.span).map(str::to_owned);
            assert_eq!(invocation, Some(format!("`TAP(out{}, {})", k + 1, k + 1)));
            assert_eq!(
                (placed(index), placed(step)),
                (
                    (shown(&dir.join("stepped_source.va")), invocation.clone()),
                    (shown(&dir.join("stepped_source.va")), invocation),
                )
            );
            let loc = map.lookup(statement.span.lo).expect("located");
            assert_eq!(
                map.file(loc.file).name(),
                shown(&dir.join("stepped_source.va"))
            );
            // The three taps of the model, and the fourth behind `FOUR_TAPS`.
            assert_eq!(loc.line, [28, 29, 30, 32][k], "tap {}", k + 1);
        }
        // The fourth tap needs a node, which the model declares only when
        // the macro is defined.
        let has_out4 = parsed.items().iter().any(|item| {
            matches!(item, Item::Module(module) if module.items.iter().any(|item| matches!(
                item,
                ModuleItem::Node(nodes) if nodes.nodes.iter().any(|node| node.name.name == "out4")
            )))
        });
        assert_eq!(has_out4, !defined.is_empty());
    }
}

const SMOOTH_ABS: &str = include_str!("fixtures/analog/smooth_abs.va");
const HORNER: &str = include_str!("fixtures/analog/horner.va");
const SOFT_STEP: &str = include_str!("fixtures/analog/soft_step.va");
const FOR_SERIES: &str = include_str!("fixtures/analog/for_series.va");
const REPEAT_SERIES: &str = include_str!("fixtures/analog/repeat_series.va");
const WHILE_SERIES: &str = include_str!("fixtures/analog/while_series.va");

#[test]
fn the_function_and_loop_fixtures_preprocess_and_parse_with_no_diagnostic() {
    let fixtures: [(&str, &str, &[&str]); 6] = [
        (
            "smooth_abs.va",
            SMOOTH_ABS,
            &["block -", "v =", "magnitude =", "I(Nets(p, n)) <+"],
        ),
        (
            "horner.va",
            HORNER,
            &["block -", "v =", "travel =", "y =", "I(Nets(p, n)) <+"],
        ),
        (
            "soft_step.va",
            SOFT_STEP,
            &["block -", "v =", "I(Nets(p, n)) <+"],
        ),
        (
            "for_series.va",
            FOR_SERIES,
            &[
                "block -",
                "v =",
                "power =",
                "sum =",
                "for 1 1",
                "block -",
                "sum =",
                "power =",
                "I(Nets(p, n)) <+",
            ],
        ),
        (
            "repeat_series.va",
            REPEAT_SERIES,
            &[
                "block -",
                "v =",
                "sum =",
                "term =",
                "repeat 0 0",
                "block -",
                "sum =",
                "term =",
                "I(Nets(p, n)) <+",
            ],
        ),
        (
            "while_series.va",
            WHILE_SERIES,
            &[
                "block -",
                "v =",
                "terms =",
                "i =",
                "sum =",
                "term =",
                "while 0 0",
                "block -",
                "sum =",
                "term =",
                "i =",
                "I(Nets(p, n)) <+",
            ],
        ),
    ];
    for (file, text, expected) in fixtures {
        let (out, parsed) = read_model(file, text);
        assert!(!parsed.has_errors(), "{file}: {}", parsed.render(&out));
        assert!(!out.text().contains('`'), "{file}");
        let [analog] = analog_blocks(&parsed)[..] else {
            panic!("{file}: one analog block")
        };
        assert_eq!(outline(analog), expected, "{file}");
        let map = out.source_map();
        let mut found = Vec::new();
        statements(&analog.statement, &mut found);
        for statement in &found {
            let loc = map.lookup(statement.span.lo).expect("located");
            assert_eq!(map.file(loc.file).name(), file, "{file}: {statement:?}");
            assert!(map.snippet(statement.span).is_some(), "{file}");
        }
        let [Item::Module(module)] = &parsed.items()[10..] else {
            panic!("{file}: the model comes after the header")
        };
        // Every analog function is a declaration of the module, read from
        // `analog` to `endfunction`, with its statement and its declarations.
        let functions: Vec<&compactc::syntax::AnalogFunction> = module
            .items
            .iter()
            .filter_map(|item| match item {
                ModuleItem::Function(decl) => Some(decl),
                _ => None,
            })
            .collect();
        type Declared<'a> = (&'a str, Type, Vec<(&'a str, Direction)>, usize, usize);
        type Expected<'a> = (&'a str, Type, &'a [(&'a str, Direction)], usize, usize);
        let declared: Vec<Declared> = functions
            .iter()
            .map(|decl| {
                let mut body = Vec::new();
                statements(&decl.statement, &mut body);
                (
                    decl.name.name.as_str(),
                    decl.returns,
                    decl.arguments
                        .iter()
                        .map(|argument| (argument.name.name.as_str(), argument.direction))
                        .collect(),
                    decl.declarations.len(),
                    body.len(),
                )
            })
            .collect();
        let expected_functions: &[Expected] = match file {
            "smooth_abs.va" => &[(
                "smooth_abs",
                Type::Real,
                &[
                    ("x", Direction::Input),
                    ("width", Direction::Input),
                    ("slope", Direction::Output),
                ],
                1,
                11,
            )],
            "horner.va" => &[(
                "cubic",
                Type::Real,
                &[
                    ("x", Direction::Input),
                    ("b0", Direction::Input),
                    ("b1", Direction::Input),
                    ("b2", Direction::Input),
                    ("b3", Direction::Input),
                    ("total", Direction::Inout),
                ],
                2,
                7,
            )],
            "soft_step.va" => &[
                ("softplus", Type::Real, &[("x", Direction::Input)], 1, 2),
                ("step", Type::Real, &[("x", Direction::Input)], 1, 2),
            ],
            _ => &[],
        };
        assert_eq!(declared.len(), expected_functions.len(), "{file}");
        for (found, expected) in declared.iter().zip(expected_functions) {
            assert_eq!(found.0, expected.0, "{file}");
            assert_eq!(found.1, expected.1, "{file}");
            assert_eq!(found.2, expected.2, "{file}");
            assert_eq!((found.3, found.4), (expected.3, expected.4), "{file}");
        }
        for decl in functions {
            assert!(map.snippet(decl.span).is_some(), "{file}");
            let snippet = map.snippet(decl.span).expect("in one file");
            assert!(snippet.starts_with("analog function "), "{file}: {snippet}");
            assert!(snippet.ends_with("endfunction"), "{file}: {snippet}");
            let mut body = Vec::new();
            statements(&decl.statement, &mut body);
            for statement in body {
                assert!(
                    map.snippet(statement.span).is_some(),
                    "{file}: {statement:?}"
                );
            }
        }
        // The loops, where the fixture has one, as they are written.
        let loops: Vec<&compactc::syntax::LoopStmt> = found
            .iter()
            .copied()
            .filter_map(|statement| match &statement.kind {
                StmtKind::Loop(loop_stmt) => Some(loop_stmt),
                _ => None,
            })
            .collect();
        match file {
            "for_series.va" => {
                let [loop_stmt] = &loops[..] else {
                    panic!("one loop: {loops:?}")
                };
                assert_eq!(loop_stmt.kind, compactc::syntax::LoopKind::For);
                let (initial, step) = (
                    loop_stmt.initial.as_ref().unwrap(),
                    loop_stmt.step.as_ref().unwrap(),
                );
                assert_eq!(map.snippet(loop_stmt.condition.span), Some("i < 5"));
                assert_eq!(
                    (initial.target.name.as_str(), step.target.name.as_str()),
                    ("i", "i")
                );
                let loop_span = found
                    .iter()
                    .copied()
                    .find(|statement| matches!(statement.kind, StmtKind::Loop(_)))
                    .and_then(|statement| map.snippet(statement.span))
                    .expect("in one file");
                assert!(
                    loop_span.starts_with("for (i = 0; i < 5; i = i + 1) begin")
                        && loop_span.ends_with("end"),
                    "{loop_span}"
                );
                let ExprKind::Binary { op, lhs, rhs } = &loop_stmt.condition.kind else {
                    panic!("a comparison: {:?}", loop_stmt.condition)
                };
                assert_eq!(*op, BinaryOp::Lt);
                assert!(matches!(&lhs.kind, ExprKind::Ident(name) if name.name == "i"));
                assert_eq!(rhs.kind, ExprKind::Number(Number::Int(5)));
            }
            "repeat_series.va" => {
                let [loop_stmt] = &loops[..] else {
                    panic!("one loop: {loops:?}")
                };
                assert_eq!(loop_stmt.kind, compactc::syntax::LoopKind::Repeat);
                assert!(loop_stmt.initial.is_none() && loop_stmt.step.is_none());
                assert_eq!(
                    (
                        &loop_stmt.condition.kind,
                        map.snippet(loop_stmt.condition.span)
                    ),
                    (&ExprKind::Number(Number::Int(4)), Some("4"))
                );
            }
            "while_series.va" => {
                let [loop_stmt] = &loops[..] else {
                    panic!("one loop: {loops:?}")
                };
                assert_eq!(loop_stmt.kind, compactc::syntax::LoopKind::While);
                assert!(loop_stmt.initial.is_none() && loop_stmt.step.is_none());
                assert_eq!(map.snippet(loop_stmt.condition.span), Some("i < terms"));
            }
            _ => assert!(loops.is_empty(), "{file}: {loops:?}"),
        }
    }
}
