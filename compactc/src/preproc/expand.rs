//! The include-only pass: it expands every `include` a file holds, directly
//! or through the files it includes, and maps the result back to its sources.

use std::fmt;
use std::ops::Range;
use std::path::Path;

use super::diag::{Diagnostic, Diagnostics, Kind};
use super::scan::{self, Directive, Item};
use super::search::{self, FileKey, Options};
use super::source::{BytePos, FileId, Loc, SourceMap, Span};

/// Text produced by a preprocessing pass, with a map from each of its bytes
/// to the source it came from.
#[derive(Debug)]
pub struct Preprocessed {
    text: String,
    anchors: Vec<Anchor>,
    map: SourceMap,
}

/// Where a run of output bytes starts in the source it came from. A run
/// continues to the next anchor, or to the end of the text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Anchor {
    out: usize,
    src: BytePos,
}

impl Preprocessed {
    /// The text of the pass's output.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Every file the output came from.
    pub fn source_map(&self) -> &SourceMap {
        &self.map
    }

    /// The byte of source the output byte at `offset` came from, or `None`
    /// when `offset` is past the end of the text.
    pub fn origin(&self, offset: usize) -> Option<BytePos> {
        if offset > self.text.len() {
            return None;
        }
        let anchor = self.anchors.get(
            self.anchors
                .partition_point(|anchor| anchor.out <= offset)
                .checked_sub(1)?,
        )?;
        Some(BytePos(anchor.src.0 + offset - anchor.out))
    }

    /// The file, line and column the output byte at `offset` came from.
    pub fn locate(&self, offset: usize) -> Option<Loc> {
        self.map.lookup(self.origin(offset)?)
    }

    /// The range of source the output range came from, or `None` when the
    /// range leaves the text or crosses from one run of source into another,
    /// as the two sides of an expanded `include` do.
    pub fn span_of(&self, range: Range<usize>) -> Option<Span> {
        if range.end > self.text.len() {
            return None;
        }
        let next = self
            .anchors
            .partition_point(|anchor| anchor.out <= range.start);
        let run_end = self
            .anchors
            .get(next)
            .map_or(self.text.len(), |anchor| anchor.out);
        if range.end > run_end {
            return None;
        }
        let lo = self.origin(range.start)?;
        let hi = if range.is_empty() {
            lo
        } else {
            BytePos(self.origin(range.end - 1)?.0 + 1)
        };
        Some(Span::new(lo, hi))
    }
}

/// Why a pass produced no text: the diagnostics it found, with the source
/// map that locates them.
#[derive(Debug)]
pub struct Failure {
    diags: Diagnostics,
    map: SourceMap,
}

impl Failure {
    /// The diagnostics of the failed pass.
    pub fn diagnostics(&self) -> &Diagnostics {
        &self.diags
    }

    /// Every file the pass had read when it failed.
    pub fn source_map(&self) -> &SourceMap {
        &self.map
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.diags.render(&self.map))
    }
}

impl std::error::Error for Failure {}

/// Expands every `include` in the file at `root`, and in the files those
/// include, under [`Options`].
pub fn expand_includes(root: &Path, options: &Options) -> Result<Preprocessed, Failure> {
    let mut pass = Pass::new(options);
    let name = root.display().to_string();
    match search::read(root) {
        Ok(text) => pass.start(name, text, FileKey::disk(root)),
        Err(cause) => {
            pass.diags.push(Diagnostic::error(
                Kind::UnreadableFile,
                None,
                format!("cannot read {name:?}: {cause}"),
            ));
            pass.finish()
        }
    }
}

/// Expands every `include` in `text`, a file called `name`, under
/// [`Options`]. Relative `include` files are searched for beside `name`.
pub fn expand_includes_source(
    name: &str,
    text: &str,
    options: &Options,
) -> Result<Preprocessed, Failure> {
    Pass::new(options).start(
        name.to_owned(),
        text.to_owned(),
        FileKey::disk(Path::new(name)),
    )
}

struct Pass<'o> {
    options: &'o Options,
    map: SourceMap,
    diags: Diagnostics,
    text: String,
    anchors: Vec<Anchor>,
    /// Where in the source the next output byte continues from.
    open: Option<BytePos>,
    /// The files being expanded, the root first. The last is the one the
    /// pass is in.
    stack: Vec<ActiveFile>,
}

/// A file the pass is in, and what it is known as for cycle detection.
struct ActiveFile {
    id: FileId,
    key: FileKey,
}

impl<'o> Pass<'o> {
    fn new(options: &'o Options) -> Self {
        Self {
            options,
            map: SourceMap::new(),
            diags: Diagnostics::with_limit(options.max_diagnostics),
            text: String::new(),
            anchors: Vec::new(),
            open: None,
            stack: Vec::new(),
        }
    }

    fn start(mut self, name: String, text: String, key: FileKey) -> Result<Preprocessed, Failure> {
        let root = self.map.add_file(name, text, None);
        let start = self.map.file(root).span().lo;
        self.anchors.push(Anchor { out: 0, src: start });
        self.open = Some(start);
        self.stack.push(ActiveFile { id: root, key });
        self.expand_current(0);
        self.finish()
    }

    /// Copies the file the pass is in, replacing each of its `include`
    /// directives with the expansion of the file it names. `depth` is how
    /// many `include` directives lie above the file.
    fn expand_current(&mut self, depth: usize) {
        let (file, base) = match self.stack.last() {
            Some(active) => (active.id, self.map.file(active.id).span().lo),
            None => return,
        };
        let source = self.map.file(file).share();
        let source: &str = &source;
        let mut copied = 0;
        for item in scan::scan(source, base) {
            let Item::Directive(directive) = item else {
                continue;
            };
            if directive.name != "include" {
                continue;
            }
            let directive_range = relative(directive.span(), base);
            self.emit(base, source, copied..directive_range.start);
            self.include(&directive, source, base, depth);
            copied = directive_range.end;
        }
        self.emit(base, source, copied..source.len());
    }

    /// Appends a range of the file that starts at `base` to the output.
    fn emit(&mut self, base: BytePos, source: &str, range: Range<usize>) {
        if range.is_empty() {
            return;
        }
        let end = range.end;
        let start = BytePos(base.0 + range.start);
        if self.open != Some(start) {
            self.anchors.push(Anchor {
                out: self.text.len(),
                src: start,
            });
        }
        self.text.push_str(&source[range]);
        self.open = Some(BytePos(base.0 + end));
    }

    /// Expands the file one `include` directive of the file the pass is in
    /// names, or records why it cannot.
    fn include(&mut self, directive: &Directive<'_>, source: &str, base: BytePos, depth: usize) {
        let span = directive.span();
        let operand = &source[relative(directive.operand, base)];
        let trimmed = operand.trim_start_matches([' ', '\t']);
        let name = match trimmed
            .strip_prefix('"')
            .and_then(|rest| rest.strip_suffix('"'))
        {
            Some("") => {
                self.error(
                    Kind::MalformedInclude,
                    span,
                    "`include names no file: its file name is empty",
                );
                return;
            }
            Some(name) => name,
            None => {
                let message = if trimmed.starts_with('"') {
                    "the file name of `include is not closed on its line"
                } else {
                    "`include is not followed by a quoted file name"
                };
                self.error(Kind::MalformedInclude, span, message);
                return;
            }
        };
        if depth >= self.options.max_include_depth {
            self.error(
                Kind::IncludeDepthExceeded,
                span,
                format!(
                    "include nesting reaches {}, deeper than the limit of {}",
                    depth + 1,
                    self.options.max_include_depth
                ),
            );
            return;
        }
        let target = match search::resolve(name, self.current_dir(), self.options) {
            Ok(target) => target,
            Err(searched) => {
                self.error(
                    Kind::IncludeNotFound,
                    span,
                    format!(
                        "cannot find include file {name:?}; searched {}",
                        searched.join(", ")
                    ),
                );
                return;
            }
        };
        let key = target.key();
        if let Some(first) = self.stack.iter().position(|active| active.key == key) {
            let mut chain: Vec<String> = self.stack[first..]
                .iter()
                .map(|active| self.map.file(active.id).name().to_owned())
                .collect();
            chain.push(target.name());
            self.error(
                Kind::IncludeCycle,
                span,
                format!(
                    "cyclic include of {name:?}: the file is already being included ({})",
                    chain.join(" -> ")
                ),
            );
            return;
        }
        let text = match target.load() {
            Ok(text) => text,
            Err(cause) => {
                self.error(
                    Kind::UnreadableFile,
                    span,
                    format!("cannot read {:?}: {cause}", target.name()),
                );
                return;
            }
        };
        let included = self.map.add_file(target.name(), text, Some(span));
        self.stack.push(ActiveFile { id: included, key });
        self.expand_current(depth + 1);
        self.stack.pop();
    }

    /// The directory of the file the pass is in, or `None` when that is a
    /// header bundled with compactc.
    fn current_dir(&self) -> Option<&Path> {
        let active = self.stack.last()?;
        match active.key {
            FileKey::Bundled(_) => None,
            FileKey::Disk(_) => Path::new(self.map.file(active.id).name()).parent(),
        }
    }

    fn error(&mut self, kind: Kind, span: Span, message: impl Into<String>) {
        self.diags
            .push(Diagnostic::error(kind, Some(span), message));
    }

    fn finish(self) -> Result<Preprocessed, Failure> {
        if self.diags.has_errors() {
            Err(Failure {
                diags: self.diags,
                map: self.map,
            })
        } else {
            Ok(Preprocessed {
                text: self.text,
                anchors: self.anchors,
                map: self.map,
            })
        }
    }
}

fn relative(span: Span, base: BytePos) -> Range<usize> {
    span.lo.0 - base.0..span.hi.0 - base.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preproc::testutil::TempDir;
    use crate::preproc::{Diagnostic, Severity};
    use std::path::PathBuf;

    fn options(paths: &[PathBuf], depth: usize) -> Options {
        Options {
            search_paths: paths.to_vec(),
            max_include_depth: depth,
            ..Options::default()
        }
    }

    fn diags(failure: &Failure) -> Vec<&Diagnostic> {
        failure.diagnostics().iter().collect()
    }

    /// Where each diagnostic is, as `(file name, line, column)`.
    fn places(failure: &Failure) -> Vec<(String, usize, usize)> {
        diags(failure)
            .into_iter()
            .map(|diagnostic| {
                let loc = failure
                    .source_map()
                    .lookup(diagnostic.span.expect("a span").lo)
                    .expect("located");
                (
                    failure.source_map().file(loc.file).name().to_owned(),
                    loc.line,
                    loc.column,
                )
            })
            .collect()
    }

    fn messages(failure: &Failure) -> Vec<String> {
        diags(failure)
            .into_iter()
            .map(|diagnostic| diagnostic.message.clone())
            .collect()
    }

    fn failure_of(name: &str, text: &str, options: &Options) -> Failure {
        expand_includes_source(name, text, options).expect_err("the pass fails")
    }

    fn shown(path: &std::path::Path) -> String {
        path.display().to_string()
    }

    #[test]
    fn other_directives_stay_while_includes_expand_in_place() {
        let temp = TempDir::new("in-place");
        temp.write("leaf.va", "from leaf\n");
        let root = temp.write(
            "top.va",
            "`define TWO 2\na = `TWO; `include \"leaf.va\" b = 1;\n`ifdef X\n`endif\n",
        );
        let out = expand_includes(&root, &Options::default()).expect("no diagnostic");
        assert_eq!(
            out.text(),
            "`define TWO 2\na = `TWO; from leaf\n b = 1;\n`ifdef X\n`endif\n"
        );
        assert_eq!(out.source_map().files().len(), 2);
    }

    #[test]
    fn output_positions_map_back_to_file_line_and_column() {
        let temp = TempDir::new("mapping");
        temp.write("mid/leaf.va", "// leaf 1\n  // leaf 2\n");
        let root = temp.write(
            "top.va",
            "// top 1\n    `include \"mid/leaf.va\"\n// top 3\n",
        );
        let out = expand_includes(&root, &Options::default()).expect("no diagnostic");
        assert_eq!(
            out.text(),
            "// top 1\n    // leaf 1\n  // leaf 2\n\n// top 3\n"
        );
        let locate = |needle: &str| {
            out.locate(out.text().find(needle).expect("needle"))
                .expect("located")
        };
        let top = locate("// top 1");
        assert_eq!(out.source_map().file(top.file).name(), shown(&root));
        assert_eq!((top.line, top.column), (1, 1));

        let leaf = locate("// leaf 2");
        assert_eq!(
            out.source_map().file(leaf.file).name(),
            shown(&temp.path().join("mid/leaf.va"))
        );
        assert_eq!((leaf.line, leaf.column), (2, 3));
        let indented = locate("  // leaf 2");
        assert_eq!(
            (indented.file, indented.line, indented.column),
            (leaf.file, 2, 1)
        );

        let after = locate("// top 3");
        assert_eq!((after.file, after.line, after.column), (top.file, 3, 1));
        assert_eq!(
            out.locate(out.text().len()).map(|loc| loc.file),
            Some(top.file)
        );
        assert_eq!(out.locate(out.text().len() + 1), None);
        assert_eq!(
            out.origin(out.text().len()),
            Some(out.source_map().file(top.file).span().hi)
        );

        let leaf_1 = out.text().find("// leaf 1").expect("needle");
        assert_eq!(
            out.span_of(leaf_1..leaf_1 + "// leaf 1".len())
                .and_then(|span| out.source_map().snippet(span)),
            Some("// leaf 1")
        );
        assert_eq!(
            out.span_of(leaf_1..leaf_1)
                .and_then(|span| out.source_map().lookup(span.lo)),
            Some(locate("// leaf 1"))
        );
        // A range that ends where the included file begins stays in the top file.
        let before_leaf = out.span_of(0..leaf_1).expect("in the top file");
        assert_eq!(before_leaf, Span::new(BytePos(0), BytePos(leaf_1)));
        assert_eq!(out.span_of(0..leaf_1 + 1), None);
        assert_eq!(out.span_of(0..out.text().len()), None);
        assert_eq!(out.span_of(0..out.text().len() + 1), None);
        let whole_top = out.span_of(0..8).expect("first run");
        assert_eq!(
            out.source_map()
                .lookup(whole_top.lo)
                .map(|loc| (loc.file, loc.line, loc.column)),
            Some((top.file, 1, 1))
        );
        assert_eq!(
            out.source_map().lookup(whole_top.hi).map(|loc| loc.line),
            Some(1)
        );
    }

    #[test]
    fn a_missing_file_is_reported_at_its_directive() {
        let failure = failure_of(
            "dir/top.va",
            "line 1\n  `include \"nowhere.va\"\nline 3\n",
            &Options::default(),
        );
        let [diagnostic] = diags(&failure)[..] else {
            panic!("one diagnostic")
        };
        assert_eq!(diagnostic.kind, Kind::IncludeNotFound);
        assert_eq!(diagnostic.severity, Severity::Error);
        assert_eq!(places(&failure), [("dir/top.va".to_owned(), 2, 3)]);
        assert_eq!(
            diagnostic.message,
            "cannot find include file \"nowhere.va\"; searched dir/nowhere.va, <builtin>/nowhere.va"
        );
        assert_eq!(
            failure.to_string(),
            "dir/top.va:2:3: error: cannot find include file \"nowhere.va\"; searched dir/nowhere.va, <builtin>/nowhere.va\n"
        );
        assert_eq!(failure.source_map().files().len(), 1);
    }

    #[test]
    fn a_direct_cycle_is_reported_where_it_closes() {
        let temp = TempDir::new("cycle");
        temp.write("self.va", "line 1\n`include \"./self.va\"\n");
        let root = temp.path().join("self.va");
        let failure = expand_includes(&root, &Options::default()).expect_err("the pass fails");
        let [diagnostic] = diags(&failure)[..] else {
            panic!("one diagnostic")
        };
        assert_eq!(diagnostic.kind, Kind::IncludeCycle);
        assert_eq!(places(&failure), [(shown(&root), 2, 1)]);
        assert_eq!(
            diagnostic.message,
            format!(
                "cyclic include of \"./self.va\": the file is already being included ({} -> {})",
                shown(&root),
                shown(&temp.path().join("./self.va"))
            )
        );
    }

    #[test]
    fn an_indirect_cycle_is_reported_in_the_file_that_closes_it_with_its_chain() {
        let temp = TempDir::new("indirect");
        temp.write("a.va", "`include \"b.va\"\n");
        temp.write("b.va", "`include \"c.va\"\n");
        temp.write("c.va", "`include \"a.va\"\n");
        let failure =
            expand_includes(&temp.path().join("a.va"), &Options::default()).expect_err("cycle");
        let [diagnostic] = diags(&failure)[..] else {
            panic!("one diagnostic")
        };
        assert_eq!(diagnostic.kind, Kind::IncludeCycle);
        assert_eq!(places(&failure), [(shown(&temp.path().join("c.va")), 1, 1)]);
        assert_eq!(
            failure.to_string(),
            format!(
                "{c}:1:1: error: cyclic include of \"a.va\": the file is already being included ({a} -> {b} -> {c} -> {a})\n  included from {b}:1:1\n  included from {a}:1:1\n",
                a = shown(&temp.path().join("a.va")),
                b = shown(&temp.path().join("b.va")),
                c = shown(&temp.path().join("c.va"))
            )
        );
    }

    #[test]
    fn a_diamond_is_not_a_cycle() {
        let temp = TempDir::new("diamond");
        temp.write("top.va", "`include \"left.va\"\n`include \"right.va\"\n");
        temp.write("left.va", "L `include \"shared.va\"\n");
        temp.write("right.va", "R `include \"shared.va\"\n");
        temp.write("shared.va", "S\n");
        let out =
            expand_includes(&temp.path().join("top.va"), &Options::default()).expect("no cycle");
        assert_eq!(out.text(), "L S\n\n\nR S\n\n\n");
        let names: Vec<&str> = out
            .source_map()
            .files()
            .iter()
            .map(|file| file.name())
            .collect();
        assert_eq!(names.len(), 5);
        assert_eq!(
            names
                .iter()
                .filter(|name| name.ends_with("shared.va"))
                .count(),
            2
        );
    }

    #[test]
    fn malformed_includes_are_reported_without_being_expanded() {
        let failure = failure_of(
            "top.va",
            concat!(
                "`include\n",
                "`include bare.va\n",
                "`include \"unterminated.va\n",
                "`include \"\"\n",
                "`include `HEADER\n",
                "`include <angled.va>\n"
            ),
            &Options::default(),
        );
        let found = diags(&failure);
        assert_eq!(found.len(), 6);
        assert!(found
            .iter()
            .all(|diagnostic| diagnostic.kind == Kind::MalformedInclude));
        assert_eq!(
            places(&failure),
            [
                ("top.va".to_owned(), 1, 1),
                ("top.va".to_owned(), 2, 1),
                ("top.va".to_owned(), 3, 1),
                ("top.va".to_owned(), 4, 1),
                ("top.va".to_owned(), 5, 1),
                ("top.va".to_owned(), 6, 1)
            ]
        );
        assert_eq!(
            messages(&failure),
            [
                "`include is not followed by a quoted file name",
                "`include is not followed by a quoted file name",
                "the file name of `include is not closed on its line",
                "`include names no file: its file name is empty",
                "`include is not followed by a quoted file name",
                "`include is not followed by a quoted file name"
            ]
        );
        let spans: Vec<&str> = found
            .iter()
            .map(|diagnostic| {
                failure
                    .source_map()
                    .snippet(diagnostic.span.expect("a span"))
                    .expect("snippet")
            })
            .collect();
        assert_eq!(
            spans,
            [
                "`include",
                "`include bare.va",
                "`include \"unterminated.va",
                "`include \"\"",
                "`include `HEADER",
                "`include <angled.va>"
            ]
        );
    }

    #[test]
    fn nesting_is_bounded() {
        let temp = TempDir::new("depth");
        for n in 0..8 {
            temp.write(
                &format!("f{n}.va"),
                &format!("`include \"f{}.va\"\n", n + 1),
            );
        }
        temp.write("f8.va", "");
        let root = temp.path().join("f0.va");
        let failure = expand_includes(&root, &options(&[], 3)).expect_err("too deep");
        let [diagnostic] = diags(&failure)[..] else {
            panic!("one diagnostic")
        };
        assert_eq!(diagnostic.kind, Kind::IncludeDepthExceeded);
        assert_eq!(
            diagnostic.message,
            "include nesting reaches 4, deeper than the limit of 3"
        );
        assert_eq!(
            places(&failure),
            [(shown(&temp.path().join("f3.va")), 1, 1)]
        );
        assert!(expand_includes(&root, &options(&[], 8)).is_ok());
        assert!(expand_includes(&root, &options(&[], 0)).is_err());
    }

    #[test]
    fn a_file_that_is_not_utf_8_is_reported_at_its_directive() {
        let temp = TempDir::new("unreadable");
        std::fs::write(temp.path().join("latin.va"), [0xff, b'\n']).expect("bytes");
        let top = shown(&temp.path().join("top.va"));
        let latin = shown(&temp.path().join("latin.va"));
        let failure = failure_of(&top, "`include \"latin.va\"\n", &Options::default());
        let [diagnostic] = diags(&failure)[..] else {
            panic!("one diagnostic")
        };
        assert_eq!(diagnostic.kind, Kind::UnreadableFile);
        assert_eq!(
            messages(&failure),
            [format!(
                "cannot read {latin:?}: the file is not UTF-8 from byte 0 on"
            )]
        );
        assert_eq!(places(&failure), [(top, 1, 1)]);
    }

    #[test]
    fn a_root_file_that_cannot_be_read_is_reported_without_a_location() {
        let missing = std::path::Path::new("no-such-root.va");
        let failure = expand_includes(missing, &Options::default()).expect_err("no root");
        let [diagnostic] = diags(&failure)[..] else {
            panic!("one diagnostic")
        };
        assert_eq!(diagnostic.kind, Kind::UnreadableFile);
        assert_eq!(diagnostic.span, None);
        assert_eq!(
            failure.to_string(),
            "error: cannot read \"no-such-root.va\": No such file or directory (os error 2)\n"
        );
    }

    #[test]
    fn diagnostics_are_bounded_by_the_options() {
        let mut text = String::new();
        for _ in 0..6 {
            text.push_str("`include \"nowhere.va\"\n");
        }
        let failure = failure_of(
            "top.va",
            &text,
            &Options {
                max_diagnostics: 2,
                ..Options::default()
            },
        );
        assert_eq!(failure.diagnostics().len(), 2);
        assert_eq!(failure.diagnostics().suppressed(), 4);
        assert!(failure.to_string().ends_with("the limit being 2\n"));
    }

    #[test]
    fn a_pass_fails_however_few_diagnostics_it_may_record() {
        let failing = Options {
            max_diagnostics: 0,
            ..Options::default()
        };
        let failure = failure_of("top.va", "`include \"nowhere.va\"\n", &failing);
        assert!(failure.diagnostics().is_empty());
        assert!(failure.diagnostics().has_errors());
        assert_eq!(
            failure.to_string(),
            "error: 1 further diagnostic was not recorded, the limit being 0\n"
        );
        let clean = expand_includes_source("top.va", "a = 1;\n", &failing).expect("no diagnostic");
        assert_eq!(clean.text(), "a = 1;\n");
    }

    #[test]
    fn an_empty_output_is_located_at_the_start_of_its_file() {
        let out =
            expand_includes_source("empty.va", "", &Options::default()).expect("no diagnostic");
        assert_eq!(out.text(), "");
        let start = out.locate(0).expect("located");
        assert_eq!(
            (start.file, start.line, start.column),
            (out.source_map().files()[0].id(), 1, 1)
        );
        assert_eq!(out.locate(1), None);
        assert_eq!(out.span_of(0..0), Some(Span::new(BytePos(0), BytePos(0))));
        assert_eq!(out.span_of(0..1), None);
    }

    #[test]
    fn an_include_at_the_very_start_is_located_in_the_included_file() {
        let temp = TempDir::new("leading");
        temp.write("leaf.va", "// leaf\n");
        let top = shown(&temp.path().join("top.va"));
        let out =
            expand_includes_source(&top, "`include \"leaf.va\"\na = 1;\n", &Options::default())
                .expect("no diagnostic");
        assert_eq!(out.text(), "// leaf\n\na = 1;\n");
        let leaf = out.locate(0).expect("located");
        assert_eq!(
            out.source_map().file(leaf.file).name(),
            shown(&temp.path().join("leaf.va"))
        );
        assert_eq!((leaf.line, leaf.column), (1, 1));
        let after = out
            .locate(out.text().find("a = 1;").expect("needle"))
            .expect("located");
        assert_eq!(
            (after.file, after.line, after.column),
            (out.source_map().files()[0].id(), 2, 1)
        );
        assert_eq!(out.span_of(0..out.text().len()), None);
        assert_eq!(out.span_of(0..9), None);
        let leaf_run = out.span_of(0..8).expect("the leaf's run");
        assert_eq!(out.source_map().snippet(leaf_run), Some("// leaf\n"));
    }
}
