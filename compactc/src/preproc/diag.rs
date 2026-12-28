//! Structured diagnostics.

use std::fmt::{self, Write as _};

use super::source::{SourceMap, Span};

/// How serious a [`Diagnostic`] is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    /// A failure for which the pass produces no output.
    Error,
}

impl Severity {
    /// The word a rendered diagnostic is prefixed with.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
        }
    }
}

impl fmt::Display for Severity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// What a [`Diagnostic`] reports, for tests and tools that match on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// An `include` names a file that none of the places searched holds.
    IncludeNotFound,
    /// An `include` names a file that is already being expanded, directly or
    /// through other files.
    IncludeCycle,
    /// An `include` is not followed by a quoted file name on its line, or the
    /// file name is empty.
    MalformedInclude,
    /// An `include` would nest files deeper than
    /// [`Options::max_include_depth`](super::Options::max_include_depth)
    /// allows.
    IncludeDepthExceeded,
    /// A grave accent names a macro that is not defined, and is no compiler
    /// directive.
    UndefinedMacro,
    /// A macro definition has a missing or reserved name or a malformed parameter list.
    MalformedDefine,
    /// A macro with parameters is used without a well-formed argument list,
    /// or with another number of arguments than it has parameters.
    MalformedMacroUse,
    /// An `ifdef, `ifndef, `elsif or `undef is not followed by a macro name.
    MalformedDirective,
    /// An `else, `elsif or `endif has no `ifdef or `ifndef to close, or an
    /// `else or `elsif follows an `else.
    UnbalancedConditional,
    /// An `ifdef or `ifndef is never closed by an `endif`.
    UnterminatedConditional,
    /// A macro expands into text that uses the macro again, directly or
    /// through other macros.
    RecursiveMacro,
    /// Macro expansion nests deeper than the pass follows.
    MacroDepthExceeded,
    /// Macro calls and argument substitutions exceed
    /// [`Options::max_expansions`](super::Options::max_expansions).
    ExpansionsExceeded,
    /// The preprocessed text would be longer than
    /// [`Options::max_output_bytes`](super::Options::max_output_bytes)
    /// allows.
    OutputTooLarge,
    /// A file cannot be read, or its text is not UTF-8.
    UnreadableFile,
    /// A block comment is never closed.
    UnterminatedComment,
    /// A string is not closed on its line.
    UnterminatedString,
    /// An attribute instance `(* ... *)` is never closed.
    UnterminatedAttribute,
    /// A number is not written in a form the LRM defines.
    MalformedNumber,
    /// A character begins no token.
    StrayCharacter,
    /// The text the parser reads still holds a compiler directive, which
    /// the preprocessor has not removed.
    CompilerDirective,
    /// A token other than the one the grammar needs stands in the way.
    UnexpectedToken,
    /// A construct of the language that a stage does not support yet: a
    /// `forever` loop or an event control in an analog block for the parser,
    /// a filter, or a table given by a file or an array, for the semantic
    /// stage, or a loop the lowering cannot count for the differentiation.
    Unsupported,
    /// A name denotes nothing the construct needs: it is declared nowhere,
    /// or it is declared as another kind of thing.
    Undeclared,
    /// A name is declared a second time where its first declaration stands.
    Redeclared,
    /// An operand or an argument has a type the operator or the function
    /// does not take.
    TypeMismatch,
    /// The target of an assignment is not a variable.
    InvalidAssignment,
    /// An access function is applied to a branch whose discipline does not
    /// bind its nature, to a net without a discipline, or to nets of
    /// different disciplines.
    DisciplineMismatch,
    /// A call names no function of the language, or passes another number
    /// of arguments than the function takes.
    InvalidCall,
    /// The default of a parameter lies outside its range, or in a value or
    /// an interval it excludes.
    OutOfRange,
    /// A parameter default or range is malformed: not a constant
    /// expression, a lower bound above the upper bound, or of a type a
    /// bound cannot have.
    InvalidParameter,
    /// A construct stands where the language does not permit it, such as a
    /// contribution in an `analog initial` block.
    InvalidContext,
    /// An expression nests deeper, or chains more binary operators, than the
    /// parser follows, or statements nest deeper than it follows.
    NestingTooDeep,
}

/// One thing that went wrong.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    /// How serious the diagnostic is.
    pub severity: Severity,
    /// What the diagnostic reports.
    pub kind: Kind,
    /// The source the diagnostic is anchored to, or `None` when the failure
    /// happened before any file was read.
    pub span: Option<Span>,
    /// What went wrong, in one sentence that starts with a lowercase letter.
    pub message: String,
}

impl Diagnostic {
    /// An error anchored to `span`.
    pub(crate) fn error(kind: Kind, span: Option<Span>, message: impl Into<String>) -> Self {
        Self {
            severity: Severity::Error,
            kind,
            span,
            message: message.into(),
        }
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.severity, self.message)
    }
}

/// The diagnostics of one pass.
///
/// The list is bounded: a pass records at most
/// [`Options::max_diagnostics`](super::Options::max_diagnostics) of them, the
/// first in the order they were found, and counts the rest.
#[derive(Debug)]
pub struct Diagnostics {
    items: Vec<Diagnostic>,
    limit: usize,
    suppressed: usize,
    /// How many diagnostics, recorded or suppressed, are errors.
    errors: usize,
    /// How many of the suppressed diagnostics are errors.
    suppressed_errors: usize,
}

impl Diagnostics {
    pub(crate) fn with_limit(limit: usize) -> Self {
        Self {
            items: Vec::new(),
            limit,
            suppressed: 0,
            errors: 0,
            suppressed_errors: 0,
        }
    }

    /// Records a diagnostic, or counts it as suppressed once the limit is
    /// reached.
    pub(crate) fn push(&mut self, diagnostic: Diagnostic) {
        let is_error = diagnostic.severity == Severity::Error;
        self.errors += usize::from(is_error);
        if self.items.len() < self.limit {
            self.items.push(diagnostic);
        } else {
            self.suppressed += 1;
            self.suppressed_errors += usize::from(is_error);
        }
    }

    /// The recorded diagnostics, in the order they were found.
    pub fn iter(&self) -> impl Iterator<Item = &Diagnostic> + '_ {
        self.items.iter()
    }

    /// How many diagnostics were recorded.
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Whether no diagnostic was recorded.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Whether any diagnostic is an error, counted whether or not it was
    /// recorded.
    pub fn has_errors(&self) -> bool {
        self.errors > 0
    }

    /// How many diagnostics are errors, counted whether or not they were
    /// recorded.
    pub(crate) fn error_count(&self) -> usize {
        self.errors
    }

    /// How many diagnostics were not recorded because the limit was reached.
    pub fn suppressed(&self) -> usize {
        self.suppressed
    }

    /// The diagnostics as text: one line each, where it is in the source and
    /// the line of every `include` that led there, and a last line counting
    /// those not recorded. That line is an error when the ones it counts are
    /// errors, so a reader is told however few were recorded.
    pub fn render(&self, map: &SourceMap) -> String {
        let mut out = String::new();
        for diagnostic in &self.items {
            let location = diagnostic.span.and_then(|span| map.lookup(span.lo));
            match location {
                Some(loc) => {
                    let _ = writeln!(
                        out,
                        "{}:{}:{}: {}",
                        map.file(loc.file).name(),
                        loc.line,
                        loc.column,
                        diagnostic
                    );
                    for includer in map.includers(loc.file) {
                        let _ = writeln!(
                            out,
                            "  included from {}:{}:{}",
                            map.file(includer.file).name(),
                            includer.line,
                            includer.column
                        );
                    }
                }
                _ => {
                    let _ = writeln!(out, "{diagnostic}");
                }
            }
        }
        if self.suppressed > 0 {
            let severity = if self.suppressed == self.suppressed_errors {
                Severity::Error.as_str()
            } else {
                "note"
            };
            let _ = writeln!(
                out,
                "{severity}: {} further diagnostic{} not recorded, the limit being {}",
                self.suppressed,
                if self.suppressed == 1 {
                    " was"
                } else {
                    "s were"
                },
                self.limit
            );
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preproc::source::BytePos;

    fn error(kind: Kind) -> Diagnostic {
        Diagnostic::error(kind, None, format!("{kind:?}"))
    }

    #[test]
    fn diagnostics_render_with_their_location_and_include_chain() {
        let mut map = SourceMap::new();
        map.add_file("top.va", "`include \"mid.va\"\n", None);
        let directive = Span::new(BytePos(0), BytePos(18));
        let mid = map.add_file("sub/mid.va", "`include \"missing.va\"\n", Some(directive));
        let missing = map.file(mid).span();
        let mut diags = Diagnostics::with_limit(10);
        diags.push(Diagnostic::error(
            Kind::IncludeNotFound,
            Some(missing),
            "cannot find include file \"missing.va\"",
        ));
        diags.push(error(Kind::UnreadableFile));
        assert!(diags.has_errors());
        assert_eq!(
            diags.render(&map),
            "sub/mid.va:1:1: error: cannot find include file \"missing.va\"\n".to_owned()
                + "  included from top.va:1:1\n"
                + "error: UnreadableFile\n"
        );
    }

    #[test]
    fn diagnostics_beyond_the_limit_are_counted() {
        let mut diags = Diagnostics::with_limit(2);
        for _ in 0..5 {
            diags.push(error(Kind::MalformedInclude));
        }
        assert_eq!(diags.len(), 2);
        assert_eq!(diags.suppressed(), 3);
        let kinds: Vec<Kind> = diags.iter().map(|diagnostic| diagnostic.kind).collect();
        assert_eq!(kinds, [Kind::MalformedInclude; 2]);
        let rendered = diags.render(&SourceMap::new());
        assert_eq!(rendered.lines().count(), 3);
        assert!(
            rendered
                .ends_with("error: 3 further diagnostics were not recorded, the limit being 2\n"),
            "{rendered}"
        );
    }

    #[test]
    fn an_error_beyond_the_limit_still_counts_as_an_error() {
        let mut diags = Diagnostics::with_limit(1);
        assert!(!diags.has_errors());
        diags.push(error(Kind::IncludeNotFound));
        diags.push(error(Kind::IncludeCycle));
        diags.push(error(Kind::MalformedInclude));
        assert_eq!(diags.len(), 1);
        assert_eq!(diags.suppressed(), 2);
        assert!(diags.has_errors());
        let mut none = Diagnostics::with_limit(0);
        none.push(error(Kind::IncludeNotFound));
        assert!(none.is_empty());
        assert!(none.has_errors());
    }

    #[test]
    fn an_empty_list_has_no_errors() {
        let diags = Diagnostics::with_limit(0);
        assert!(diags.is_empty());
        assert!(!diags.has_errors());
        assert_eq!(diags.render(&SourceMap::new()), "");
    }
}
