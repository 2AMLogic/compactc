//! The preprocessing pass and its output: it walks a file and maps every
//! byte it writes back to the source it came from. [`expand_includes`] makes
//! the pass replace each `include` with the text of the file it names and
//! leave every other directive alone. [`preprocess`] makes it interpret the
//! other directives too, which is what [`directives`] adds.

use std::collections::BTreeMap;
use std::fmt::{self, Write as _};
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

use super::diag::{Diagnostic, Diagnostics, Kind};
use super::directives::{Open, PREDEFINED};
use super::scan::{self, Directive, Item};
use super::search::{self, FileKey, Options};
use super::source::{BytePos, FileId, Loc, SourceMap, Span};

/// How many macro uses one expansion may lie within. A macro whose text uses
/// another macro, which uses another, is expanded as deep as this and no
/// deeper; a chain that nests deeper is reported.
pub const MAX_MACRO_DEPTH: usize = 128;

/// Text produced by a preprocessing pass, with a map from each of its bytes
/// to the source it came from.
#[derive(Debug)]
pub struct Preprocessed {
    text: String,
    anchors: Vec<Anchor>,
    expansions: Vec<Expansion>,
    map: SourceMap,
}

/// Where a run of output bytes starts in the source it came from. A run
/// continues to the next anchor, or to the end of the text. A run is one
/// piece of source: a file the pass copies, the text of a macro, or one
/// argument of a macro use, each at the position it has in its own file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Anchor {
    out: usize,
    src: BytePos,
}

/// Disjoint output ranges produced by outermost calls. The byte anchors
/// give spelling locations within a call, even across different files.
#[derive(Debug)]
struct Expansion {
    output: Range<usize>,
    call: Span,
}

/// Output of an outermost call in the current file, split around inclusions.
struct CallOutput {
    start: usize,
    span: Span,
    /// Indices of segments written before included files.
    segments: Vec<usize>,
}

impl CallOutput {
    fn record(&self, end: usize, expansions: &mut Vec<Expansion>) {
        if self.start < end {
            expansions.push(Expansion {
                output: self.start..end,
                call: self.span,
            });
        }
    }
}

/// Mapped text assembled from source runs.
#[derive(Default)]
pub(super) struct Output {
    text: String,
    anchors: Vec<Anchor>,
    open: Option<BytePos>,
}

impl Output {
    pub(super) fn as_str(&self) -> &str {
        &self.text
    }

    fn append(&mut self, piece: &str, start: BytePos) {
        if self.open != Some(start) {
            self.anchors.push(Anchor {
                out: self.text.len(),
                src: start,
            });
        }
        self.text.push_str(piece);
        self.open = Some(BytePos(start.0 + piece.len()));
    }

    pub(super) fn into_fragment(self) -> Fragment {
        let end = self.text.len();
        Fragment {
            text: self.text.into(),
            base: BytePos(0),
            range: 0..end,
            env: None,
            whole_file: false,
            anchors: Some(self.anchors.into()),
        }
    }
}

fn mapped_runs<'a>(
    text: &'a str,
    anchors: &'a [Anchor],
    range: Range<usize>,
) -> impl Iterator<Item = (&'a str, BytePos)> {
    let first = anchors
        .partition_point(|anchor| anchor.out <= range.start)
        .saturating_sub(1);
    anchors[first..]
        .iter()
        .enumerate()
        .take_while(move |(_, anchor)| anchor.out < range.end)
        .filter_map(move |(i, anchor)| {
            let from = range.start.max(anchor.out);
            let to = anchors
                .get(first + i + 1)
                .map_or(range.end, |next| range.end.min(next.out));
            (from < to).then(|| (&text[from..to], BytePos(anchor.src.0 + from - anchor.out)))
        })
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
    /// as the two sides of an expanded `include` or of a macro use do.
    pub fn span_of(&self, range: Range<usize>) -> Option<Span> {
        if range.start > range.end || range.end > self.text.len() {
            return None;
        }
        let next = self
            .anchors
            .partition_point(|anchor| anchor.out <= range.start);
        if self
            .anchors
            .get(next)
            .is_some_and(|anchor| range.end > anchor.out)
        {
            return None;
        }
        let anchor = self.anchors.get(next.checked_sub(1)?)?;
        let lo = BytePos(anchor.src.0 + (range.start - anchor.out));
        Some(Span::new(lo, BytePos(lo.0 + range.len())))
    }

    fn call_at(&self, offset: usize) -> Option<Span> {
        let i = self
            .expansions
            .partition_point(|use_| use_.output.end <= offset);
        let expansion = self.expansions.get(i)?;
        expansion.output.contains(&offset).then_some(expansion.call)
    }

    /// A syntax construct wholly within one source run keeps its spelling.
    /// Across runs, macro-produced endpoints project to their invocation.
    /// An include splice retains both source ends when they are in order.
    /// One that begins in a header and ends after it has no such range, and
    /// is lifted to the nearest common includer.
    pub(crate) fn syntax_span(&self, range: Range<usize>) -> Span {
        if let Some(spelling) = self.span_of(range.clone()) {
            return spelling;
        }
        let lo = self
            .origin(range.start)
            .expect("syntax start in the output");
        let end = range.end - 1;
        let last_spelling = self.origin(end).expect("syntax end in the output");
        let hi = BytePos(last_spelling.0 + 1);
        match (self.call_at(range.start), self.call_at(end)) {
            (None, None) if lo < hi => Span::new(lo, hi),
            (first, last) => self.map.cover(
                first.unwrap_or(Span::new(lo, lo)),
                last.unwrap_or(Span::new(last_spelling, hi)),
            ),
        }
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
/// include, under [`Options`]. Every other compiler directive stays in the
/// text as it is written, as a conditional directive never hides an
/// `include`.
pub fn expand_includes(root: &Path, options: &Options) -> Result<Preprocessed, Failure> {
    Pass::new(options, Mode::Includes).start_root(root)
}

/// Expands every `include` in `text`, a file called `name`, under
/// [`Options`], as [`expand_includes`] does. Relative `include` files are
/// searched for beside `name`.
pub fn expand_includes_source(
    name: &str,
    text: &str,
    options: &Options,
) -> Result<Preprocessed, Failure> {
    Pass::new(options, Mode::Includes).start(
        name.to_owned(),
        text.to_owned(),
        FileKey::disk(Path::new(name)),
    )
}

/// Preprocesses the file at `root`: expands its `include` directives, its
/// macros and the conditional directives that select what reaches the
/// output, under [`Options`]. The text that comes out holds no directive the
/// pass interprets.
pub fn preprocess(root: &Path, options: &Options) -> Result<Preprocessed, Failure> {
    Pass::new(options, Mode::All).start_root(root)
}

/// Preprocesses `text`, a file called `name`, as [`preprocess`] does.
/// Relative `include` files are searched for beside `name`.
pub fn preprocess_source(
    name: &str,
    text: &str,
    options: &Options,
) -> Result<Preprocessed, Failure> {
    Pass::new(options, Mode::All).start(
        name.to_owned(),
        text.to_owned(),
        FileKey::disk(Path::new(name)),
    )
}

/// How much of the compiler directives a pass interprets.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// `include` alone: every other directive is copied as it stands.
    Includes,
    /// `include`, macros and conditional directives.
    All,
}

/// One piece of source text the pass walks: a whole file, the text of a
/// macro, or a part of either that a macro use or an `include` names.
#[derive(Clone)]
pub(super) struct Fragment {
    /// The text of the source file or a substituted definition.
    pub(super) text: Arc<str>,
    /// Where `text` begins in the source map for a file-backed piece.
    pub(super) base: BytePos,
    /// The bytes of `text` the piece covers.
    pub(super) range: Range<usize>,
    /// The expansion whose body contains this piece, including any arguments
    /// written there.
    pub(super) env: Option<Arc<Frame>>,
    /// Whether the piece is a whole file.
    pub(super) whole_file: bool,
    /// Source origins for a definition assembled from several pieces.
    /// Its scanner uses local offsets, and diagnostics use the invocation.
    anchors: Option<Arc<[Anchor]>>,
}

impl Fragment {
    pub(super) fn remaining(&self) -> &str {
        &self.text[self.range.clone()]
    }

    /// Separators are interpreted in replacement text and actual arguments.
    pub(super) fn starts_with_separator(&self) -> bool {
        !self.whole_file && self.remaining().starts_with("``")
    }

    pub(super) fn binding(&self, name: &str) -> Option<&Argument> {
        let frame = self.env.as_deref()?;
        frame
            .definition
            .params
            .as_deref()?
            .iter()
            .zip(&frame.arguments)
            .find(|(param, _)| param.as_ref() == name)
            .map(|(_, argument)| argument)
    }

    fn runs(&self, range: Range<usize>) -> impl Iterator<Item = (&str, BytePos)> {
        let file_run = (self.anchors.is_none() && !range.is_empty()).then(|| {
            (
                &self.text[range.clone()],
                BytePos(self.base.0 + range.start),
            )
        });
        file_run.into_iter().chain(
            self.anchors
                .iter()
                .flat_map(move |anchors| mapped_runs(&self.text, anchors, range.clone())),
        )
    }

    /// The first contiguous source run of a token in a mapped fragment.
    pub(super) fn spelling_span(&self, range: Range<usize>) -> Span {
        if let Some((text, start)) = self.runs(range.clone()).next() {
            Span::new(start, BytePos(start.0 + text.len()))
        } else {
            let at = BytePos(self.base.0 + range.start);
            Span::new(at, at)
        }
    }

    /// The closing offset of an argument list when it ends in file text.
    pub(super) fn file_position(&self, offset: usize) -> Option<BytePos> {
        self.anchors
            .is_none()
            .then(|| BytePos(self.base.0 + offset))
    }

    /// The byte of source the piece begins at.
    fn start(&self) -> BytePos {
        BytePos(self.base.0 + self.range.start)
    }

    /// The range of `span`, which lies in the piece, as a range of the
    /// piece's file.
    pub(super) fn range_of(&self, span: Span) -> Range<usize> {
        span.lo.0 - self.base.0..span.hi.0 - self.base.0
    }

    /// A subrange with the same source location and argument bindings.
    pub(super) fn part(&self, range: Range<usize>) -> Self {
        Self {
            range,
            whole_file: false,
            ..self.clone()
        }
    }
}

/// A macro as a `define leaves it.
pub(super) struct Macro {
    /// `None` for a macro without a parameter list, `Some([])` for an empty list.
    pub(super) params: Option<Box<[Box<str>]>>,
    /// Replacement text after resolving the arguments of a generated definition.
    pub(super) body: Fragment,
}

/// Compare definitions independently of the source map position assigned to
/// each inclusion of the same file.
impl PartialEq for Macro {
    fn eq(&self, other: &Self) -> bool {
        self.params == other.params && self.body.remaining() == other.body.remaining()
    }
}

/// The pieces of an actual argument, in reading order. A single argument
/// can begin in replacement text and end in the caller.
pub(super) type Argument = Vec<Fragment>;

/// One active call. Its parent is the expansion in which the call was
/// written, which can differ from the call that is currently using it.
pub(super) struct Frame {
    pub(super) name: Box<str>,
    pub(super) parent: Option<Arc<Frame>>,
    pub(super) definition: Arc<Macro>,
    pub(super) arguments: Vec<Argument>,
    /// The longest chain of frames this one keeps alive, itself included.
    pub(super) depth: usize,
}

pub(super) struct Pass<'o> {
    pub(super) options: &'o Options,
    mode: Mode,
    map: SourceMap,
    diags: Diagnostics,
    output: Output,
    macro_calls: Vec<Expansion>,
    call_output: Option<CallOutput>,
    /// The files being expanded, the root first. The last is the one the
    /// pass is in.
    stack: Vec<ActiveFile>,
    /// Unread pieces, next at the back. A replacement can read the caller's
    /// parentheses, even when another replacement lies between the two.
    pub(super) inputs: Vec<Fragment>,
    /// The conditionals open in the pass, innermost last. One can be opened
    /// in one file and closed in another.
    pub(super) conds: Vec<Open>,
    /// The macros defined so far.
    pub(super) macros: Arc<BTreeMap<Box<str>, Arc<Macro>>>,
    /// One frame per active call, including object-like macros.
    pub(super) frames: Vec<Arc<Frame>>,
    /// The macro whose argument, written in the source text, is being
    /// walked, when one is.
    pub(super) argument_of: Option<Box<str>>,
    /// The use in source text that began the expansion under way, where what
    /// goes wrong inside it is reported.
    pub(super) invocation: Option<Span>,
    /// The outermost active macro call in this file, even while walking a
    /// source argument whose own spelling supplies the diagnostic span.
    pub(super) outermost_use: Option<Span>,
    /// Macro calls and argument substitutions charged to the pass.
    pub(super) expansions: usize,
    /// Whether the pass has given up writing, the output being too large.
    overflowed: bool,
    /// Bytes assembled for definitions and names that substitute arguments.
    spelling_bytes: usize,
    /// Whether the pass has given up expanding, there having been too many.
    pub(super) exhausted: bool,
    /// An `include waiting for the first nontrivia token of its operand.
    include_operand: Option<IncludeOperand>,
}

#[derive(Clone, Copy)]
struct IncludeOperand {
    span: Span,
    errors_before: usize,
}

/// A file the pass is in, and what it is known as for cycle detection.
struct ActiveFile {
    id: FileId,
    key: FileKey,
    /// The definitions on entry, shared until a directive changes them.
    macros: Arc<BTreeMap<Box<str>, Arc<Macro>>>,
}

impl<'o> Pass<'o> {
    fn new(options: &'o Options, mode: Mode) -> Self {
        Self {
            options,
            mode,
            map: SourceMap::new(),
            diags: Diagnostics::with_limit(options.max_diagnostics),
            output: Output::default(),
            macro_calls: Vec::new(),
            call_output: None,
            stack: Vec::new(),
            inputs: Vec::new(),
            conds: Vec::new(),
            macros: Arc::default(),
            frames: Vec::new(),
            argument_of: None,
            invocation: None,
            outermost_use: None,
            expansions: 0,
            overflowed: false,
            spelling_bytes: 0,
            exhausted: false,
            include_operand: None,
        }
    }

    fn start_root(mut self, root: &Path) -> Result<Preprocessed, Failure> {
        let name = root.display().to_string();
        match search::read(root) {
            Ok(text) => self.start(name, text, FileKey::disk(root)),
            Err(cause) => {
                self.diags.push(Diagnostic::error(
                    Kind::UnreadableFile,
                    None,
                    format!("cannot read {name:?}: {cause}"),
                ));
                self.finish()
            }
        }
    }

    fn start(mut self, name: String, text: String, key: FileKey) -> Result<Preprocessed, Failure> {
        let root = self.map.add_file(name, text, None);
        let start = self.map.file(root).span().lo;
        self.output.append("", start);
        if self.mode == Mode::All {
            // VAMS-2023 10.5 specifies presence, with no replacement text.
            let body = self.file_fragment(root).part(0..0);
            let empty = Arc::new(Macro { params: None, body });
            for name in PREDEFINED {
                Arc::make_mut(&mut self.macros).insert(name.into(), empty.clone());
            }
            self.predefine();
        }
        self.stack.push(ActiveFile {
            id: root,
            key,
            macros: self.macros.clone(),
        });
        self.walk_file(root);
        if !self.stopped() {
            for cond in std::mem::take(&mut self.conds) {
                self.error(
                    Kind::UnterminatedConditional,
                    cond.opening,
                    format!("`{} {} is never closed by `endif", cond.written, cond.name),
                );
            }
        }
        self.finish()
    }

    /// Define the macros of [`Options::defines`]. Their text is a file of
    /// its own, added after the root, so that no line of the source moves.
    fn predefine(&mut self) {
        if self.options.defines.is_empty() {
            return;
        }
        let mut text = String::new();
        let mut operands = Vec::with_capacity(self.options.defines.len());
        for (name, value) in &self.options.defines {
            text.push_str("`define ");
            let start = text.len();
            text.push_str(name);
            text.push(' ');
            text.push_str(value);
            operands.push((start..text.len(), name, value));
            text.push('\n');
        }
        let file = self.map.add_file(search::COMMAND_LINE, text, None);
        let base = self.map.file(file).span().lo.0;
        for (operand, name, value) in operands {
            let keyword = Span::new(
                BytePos(base + operand.start - "`define ".len()),
                BytePos(base + operand.start - 1),
            );
            let simple = name.bytes().next().is_some_and(scan::is_ident_start)
                && scan::ident_end(name.as_bytes(), 0) == name.len();
            let problem = if !simple {
                Some(format!("macro name {name:?} is not a simple identifier"))
            } else if scan::define_end(value.as_bytes(), 0) != Ok(value.len()) {
                Some(format!(
                    "the text of macro {name:?} is not one line with its comments closed"
                ))
            } else {
                None
            };
            match problem {
                Some(message) => self.error(Kind::MalformedDefine, keyword, message),
                None => {
                    let fragment = self.file_fragment(file).part(operand);
                    self.define(keyword, fragment);
                }
            }
        }
    }

    fn file_fragment(&self, id: FileId) -> Fragment {
        let file = self.map.file(id);
        Fragment {
            text: file.share(),
            base: file.span().lo,
            range: 0..file.text().len(),
            env: None,
            whole_file: true,
            anchors: None,
        }
    }

    /// Give the file its own expansion scope. The caller's output mapping
    /// stops at the include and resumes after the included file.
    fn walk_file(&mut self, id: FileId) {
        let mut call_output = self.call_output.take();
        if let Some(call) = &mut call_output {
            let end = self.output.text.len();
            if call.start < end {
                call.segments.push(self.macro_calls.len());
                call.record(end, &mut self.macro_calls);
            }
        }
        let invocation = self.invocation.take();
        let argument_of = self.argument_of.take();
        let outermost_use = self.outermost_use.take();
        self.walk_isolated(self.file_fragment(id));
        self.outermost_use = outermost_use;
        self.argument_of = argument_of;
        self.invocation = invocation;
        if let Some(call) = &mut call_output {
            call.start = self.output.text.len();
        }
        self.call_output = call_output;
    }

    /// A file boundary ends the stream available to a call.
    fn walk_isolated(&mut self, fragment: Fragment) {
        let enclosing = std::mem::take(&mut self.inputs);
        self.walk(fragment);
        self.inputs = enclosing;
    }

    pub(super) fn walk(&mut self, fragment: Fragment) {
        let depth = self.inputs.len();
        self.inputs.push(fragment);
        self.walk_inputs(depth);
    }

    /// Walk the pieces just pushed. Argument parsing can advance any of
    /// these cursors and their callers before control returns here.
    pub(super) fn walk_inputs(&mut self, depth: usize) {
        while self.inputs.len() > depth {
            let fragment = self.inputs.last().unwrap().clone();
            if !fragment.range.is_empty() && self.can_walk() {
                // Errors in an actual written at the call site belong to
                // that spelling, even when it supplies a nested macro use.
                if fragment.env.is_none() && !fragment.whole_file && self.invocation.is_some() {
                    let invocation = self.invocation.take();
                    let argument_of = std::mem::replace(
                        &mut self.argument_of,
                        self.frames.last().map(|frame| frame.name.clone()),
                    );
                    self.walk_piece(&fragment);
                    self.argument_of = argument_of;
                    self.invocation = invocation;
                } else {
                    self.walk_piece(&fragment);
                }
            }
            self.inputs.pop();
        }
    }

    fn walk_piece(&mut self, fragment: &Fragment) {
        while self.can_walk() {
            let operands = if self.mode == Mode::Includes {
                scan::Operands::All
            } else {
                scan::Operands::Keywords
            };
            let cursor = self.inputs.last_mut().unwrap();
            let Some(item) = scan::next(
                &fragment.text[cursor.range.clone()],
                cursor.start(),
                operands,
            ) else {
                break;
            };
            let range = fragment.range_of(item.span());
            cursor.range.start = range.end;
            match item {
                Item::Text { .. } if !fragment.whole_file => {
                    self.emit_macro_text(fragment, range);
                }
                Item::Text { .. } if self.active() => self.emit(fragment, range),
                Item::Text { .. } => {}
                Item::Directive(directive) if self.mode == Mode::Includes => {
                    if directive.name == "include" && !directive.is_escaped() {
                        let operand = &fragment.text[fragment.range_of(directive.operand)];
                        self.include_literal(operand, directive.span());
                    } else {
                        self.emit(fragment, range);
                    }
                }
                Item::Directive(directive) => self.directive(directive, fragment),
            }
        }
    }

    /// Whether the text where the walk is is active: the branch of every
    /// conditional that is open is taken.
    pub(super) fn active(&self) -> bool {
        self.conds.last().is_none_or(|cond| cond.active)
    }

    /// Appends a range of `fragment` with its source origins.
    pub(super) fn emit(&mut self, fragment: &Fragment, mut range: Range<usize>) {
        if let Some(operand) = self.include_operand {
            let text = &fragment.text[range.clone()];
            let token = scan::skip_inline_trivia(text.as_bytes(), 0);
            if token == text.len() {
                return;
            }
            // Load the file before the walk resumes at the end of the
            // filename. The current fragment and its caller stay live.
            let invocation = self.invocation.take();
            let filename = self.quoted_name(&text[token..], operand.span);
            if let Some((name, _)) = filename {
                self.include_operand = None;
                self.include_file(name, operand.span);
            }
            self.invocation = invocation;
            let Some((_, tail)) = filename else { return };
            if !self.active() {
                return;
            }
            range.start = range.end - tail.len();
        }
        for (text, start) in fragment.runs(range) {
            if self.stopped() {
                break;
            }
            self.emit_piece(text, start);
        }
    }

    /// Appends `piece`, which begins at the byte `start` of a file.
    fn emit_piece(&mut self, piece: &str, start: BytePos) {
        if piece.is_empty() || !self.charge(piece.len(), start) {
            return;
        }
        self.output.append(piece, start);
    }

    /// Appends one space for the line continuation whose backslash is the
    /// byte `at` of the text of a macro.
    pub(super) fn emit_continuation(&mut self, fragment: &Fragment, at: usize) {
        if self.include_operand.is_some() || !self.active() {
            return;
        }
        for (_, start) in fragment.runs(at..at + 1) {
            self.emit_piece(" ", start);
        }
    }

    /// Bound the spelling assembled while substituting definitions and names.
    pub(super) fn append_spelling(
        &mut self,
        output: &mut Output,
        fragment: &Fragment,
        range: Range<usize>,
    ) -> Option<()> {
        let limit = self.options.max_output_bytes;
        if range.len() > limit - self.spelling_bytes {
            self.overflowed = true;
            self.error(
                Kind::OutputTooLarge,
                Span::new(fragment.start(), fragment.start()),
                format!("substituted macro text would pass {limit} bytes"),
            );
            return None;
        }
        self.spelling_bytes += range.len();
        for (text, start) in fragment.runs(range) {
            output.append(text, start);
        }
        Some(())
    }

    /// Charges `bytes` against the size of the output. `false` when the pass
    /// has given up: it records why once, where `at` is.
    fn charge(&mut self, bytes: usize, at: BytePos) -> bool {
        let written = self.output.text.len();
        if self.overflowed {
            return false;
        }
        if written + bytes > self.options.max_output_bytes {
            self.overflowed = true;
            self.error(
                Kind::OutputTooLarge,
                Span::new(at, at),
                format!(
                    "the preprocessed text would pass {} bytes, the limit of {}",
                    written + bytes,
                    self.options.max_output_bytes
                ),
            );
            return false;
        }
        true
    }

    /// Whether the pass has given up and every walk is to end.
    pub(super) fn stopped(&self) -> bool {
        self.overflowed || self.exhausted
    }

    /// An ill-formed filename also stops the current operand's expansion.
    pub(super) fn can_walk(&self) -> bool {
        !self.stopped()
            && self
                .include_operand
                .is_none_or(|operand| self.diags.error_count() == operand.errors_before)
    }

    pub(super) fn reject_include_directive(
        &mut self,
        name: &str,
        spelling: impl FnOnce() -> Span,
    ) -> bool {
        if self.include_operand.is_none() || !super::directives::is_compiler_directive(name) {
            return false;
        }
        self.spelling_error(
            Kind::MalformedInclude,
            spelling(),
            format!("expected an include filename, found compiler directive `{name}"),
        );
        true
    }

    /// Handles one directive with the cursor just past its keyword.
    fn directive(&mut self, directive: Directive<'_>, fragment: &Fragment) {
        let depth = self.inputs.len();
        let actual = fragment.binding(directive.name);
        let Some((spelling, escaped)) = self.directive_name(directive, fragment, actual) else {
            self.walk_inputs(depth);
            return;
        };
        let literal = actual.is_none() && spelling.remaining() == directive.name;
        self.run_directive(spelling, escaped, literal, directive.keyword, fragment);
        self.walk_inputs(depth);
    }

    /// A separator can join a grave accent that ends one run to a name in
    /// the next, as in ``a``b`` with `` ` `` for `a`. Rescan the two as one
    /// use or directive. What goes wrong is reported at the outermost use.
    pub(super) fn joined_directive(&mut self, fragment: &Fragment, grave: Range<usize>) {
        let keyword = fragment.spelling_span(grave);
        let depth = self.inputs.len();
        // The join belongs to this expansion, while its name keeps the scope
        // from which it was substituted.
        let invocation = std::mem::replace(&mut self.invocation, self.outermost_use);
        let argument_of = self.argument_of.take();
        let name = self.take_name(0).and_then(|(name, escaped)| {
            if escaped {
                Some((name, true))
            } else {
                Some((self.join_name(name, true)?, false))
            }
        });
        if let Some((spelling, escaped)) = name {
            self.run_directive(spelling, escaped, false, keyword, fragment);
        } else if self.active() && !self.stopped() {
            self.error(
                Kind::MalformedMacroUse,
                keyword,
                "expected a macro name after joining a grave accent",
            );
        }
        self.walk_inputs(depth);
        self.invocation = invocation;
        self.argument_of = argument_of;
    }

    /// Classifies and runs the directive or macro use called `spelling`,
    /// whose grave accent is at `at`. `literal` says that both are written
    /// together in `fragment`.
    fn run_directive(
        &mut self,
        spelling: Fragment,
        escaped: bool,
        literal: bool,
        at: Span,
        fragment: &Fragment,
    ) {
        let depth = self.inputs.len();
        let name = spelling.remaining();
        let keyword = if escaped { "" } else { name };
        if self.reject_include_directive(keyword, || {
            if literal {
                fragment.spelling_span(fragment.range_of(at))
            } else {
                spelling.spelling_span(spelling.range.clone())
            }
        }) {
            self.inputs.truncate(depth);
            return;
        }
        // Keep the contiguous include spelling for diagnostics. The operand
        // itself is consumed from the stream and may span several pieces.
        let include_span = if literal && keyword == "include" && self.active() {
            let from = fragment.range_of(at).end;
            let (_, end) =
                scan::include_operand(&fragment.text.as_bytes()[..fragment.range.end], from);
            fragment.spelling_span(fragment.range_of(at).start..end)
        } else {
            at
        };
        let mut outermost = false;
        if !self.control(keyword, at, include_span) && self.active() {
            if STANDING.contains(&keyword) {
                let tick = fragment.range_of(at).start;
                self.emit(fragment, tick..tick + 1);
                self.emit(&spelling, spelling.range.clone());
            } else {
                outermost = self.call_output.is_none();
                if outermost {
                    self.call_output = Some(CallOutput {
                        start: self.output.text.len(),
                        span: at,
                        segments: Vec::new(),
                    });
                }
                self.expand_named(name, at, fragment, spelling.env.clone());
            }
        }
        self.walk_inputs(depth);
        if outermost {
            let mut call = self.call_output.take().unwrap();
            let end = self.output.text.len();
            if call.start == end && call.segments.is_empty() {
                return;
            }
            // An alias may have consumed parentheses from this file. An
            // include operand can read them from a cursor below its own.
            call.span.hi = self
                .inputs
                .iter()
                .filter(|cursor| cursor.base == fragment.base)
                .map(Fragment::start)
                .fold(call.span.hi, Ord::max);
            for &index in &call.segments {
                self.macro_calls[index].call = call.span;
            }
            call.record(end, &mut self.macro_calls);
        }
    }

    fn include_literal(&mut self, operand: &str, span: Span) {
        if let Some((name, _)) = self.quoted_name(operand, span) {
            self.include_file(name, span);
        }
    }

    /// Expands the macro uses of an `include operand. The first nontrivia
    /// token emitted by that expansion names the file to process immediately.
    pub(super) fn include_from_stream(&mut self, span: Span) {
        let errors = self.diags.error_count();
        let depth = self.inputs.len();
        self.include_operand = Some(IncludeOperand {
            span: self.invocation.unwrap_or(span),
            errors_before: errors,
        });
        while self.include_operand.is_some() && self.can_walk() {
            let Some(index) = self.next_token(0, scan::skip_inline_trivia) else {
                break;
            };
            let piece = self.inputs[index].clone();
            let text = piece.remaining();
            if text.starts_with('"') {
                let (close, _) = scan::string(text.as_bytes(), 0);
                let end = piece.range.start + close;
                self.inputs[index].range.start = end;
                self.emit(&piece, piece.range.start..end);
                break;
            }
            if !text.starts_with('`') {
                break;
            }
            let Some(Item::Directive(use_)) =
                scan::next(text, piece.start(), scan::Operands::Keywords)
            else {
                break;
            };
            let end = piece.range_of(use_.keyword).end;
            self.inputs[index].range.start = end;
            let top = self.inputs.len();
            self.inputs.push(piece.part(end..end));
            self.directive(use_, &piece);
            self.walk_inputs(top);
        }
        if self.include_operand.is_some() && self.diags.error_count() == errors {
            self.error(
                Kind::MalformedInclude,
                span,
                "`include is not followed by a quoted file name",
            );
        }
        // After a valid filename, any remaining argument text follows the
        // included file. On error, discard the unfinished operand's pieces.
        self.walk_inputs(depth);
        self.include_operand = None;
    }

    fn include_file(&mut self, name: &str, span: Span) {
        let depth = self.stack.len() - 1;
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
        if self.mode == Mode::Includes {
            if let Some(first) = self.stack.iter().position(|active| active.key == key) {
                self.cycle(first, span, name, &target.name());
                return;
            }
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
        let target_name = target.name();
        // Repeating the same input with the same definitions repeats the
        // include chain. Otherwise let the normal conditional walk decide
        // which includes are reached, even inside a partial guard.
        if let Some(first) = self.stack.iter().position(|active| {
            active.key == key
                && self.map.file(active.id).text() == text
                && active.macros == self.macros
        }) {
            self.cycle(first, span, name, &target_name);
            return;
        }
        // A use of a macro that produced the include is what loaded the file.
        let from = self.invocation.unwrap_or(span);
        let included = self.map.add_file(target_name, text, Some(from));
        self.stack.push(ActiveFile {
            id: included,
            key,
            macros: self.macros.clone(),
        });
        self.walk_file(included);
        self.stack.pop();
    }

    /// Read one string token and leave the following text outside the name.
    fn quoted_name<'a>(&mut self, operand: &'a str, span: Span) -> Option<(&'a str, &'a str)> {
        let trimmed = operand.trim_start_matches([' ', '\t']);
        let name = if trimmed.starts_with('"') {
            let (end, closed) = scan::string(trimmed.as_bytes(), 0);
            closed.then(|| (&trimmed[1..end - 1], &trimmed[end..]))
        } else {
            None
        };
        match name {
            Some(("", _)) => {
                self.error(
                    Kind::MalformedInclude,
                    span,
                    "`include names no file: its file name is empty",
                );
                None
            }
            Some(token) => Some(token),
            None => {
                let message = if trimmed.starts_with('"') {
                    "the file name of `include is not closed on its line"
                } else {
                    "`include is not followed by a quoted file name"
                };
                self.error(Kind::MalformedInclude, span, message);
                None
            }
        }
    }

    /// Records that `include` names a file that is being included already,
    /// the `first` of the stack being that file.
    fn cycle(&mut self, first: usize, span: Span, name: &str, target: &str) {
        let mut chain: Vec<String> = self.stack[first..]
            .iter()
            .map(|active| self.map.file(active.id).name().to_owned())
            .collect();
        chain.push(target.to_owned());
        self.error(
            Kind::IncludeCycle,
            span,
            format!(
                "cyclic include of {name:?}: the file is already being included ({})",
                chain.join(" -> ")
            ),
        );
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

    /// Records an error. Inside an expansion, it is located where the source
    /// text invoked the macro, which is where the reader can do something.
    pub(super) fn error(&mut self, kind: Kind, span: Span, message: impl Into<String>) {
        let span = self.invocation.unwrap_or(span);
        self.diags
            .push(Diagnostic::error(kind, Some(span), message));
    }

    /// Keep the offending spelling as the primary span and show where the
    /// caller asked for it when it was generated by expansion.
    pub(super) fn spelling_error(&mut self, kind: Kind, span: Span, mut message: String) {
        let call = self
            .invocation
            .or_else(|| self.call_output.as_ref().map(|call| call.span));
        if let Some(loc) = call.and_then(|call| self.map.lookup(call.lo)) {
            let file = self.map.file(loc.file).name();
            let _ = write!(message, " (expanded at {file}:{}:{})", loc.line, loc.column);
        }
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
                text: self.output.text,
                anchors: self.output.anchors,
                expansions: self.macro_calls,
                map: self.map,
            })
        }
    }
}

/// The compiler directives the LRM defines (Accellera VAMS-2023, 10.1)
/// that the pass neither interprets nor treats as a macro: they stay
/// in the text where they stand, for the parser to report.
pub(super) const STANDING: &[&str] = &[
    "__FILE__",
    "__LINE__",
    "begin_keywords",
    "celldefine",
    "default_discipline",
    "default_nettype",
    "default_transition",
    "end_keywords",
    "endcelldefine",
    "line",
    "nounconnected_drive",
    "pragma",
    "resetall",
    "timescale",
    "unconnected_drive",
    "undefineall",
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preproc::{Diagnostic, Severity};
    use crate::scratch::Scratch;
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
    fn completed_calls_release_their_argument_bindings() {
        let options = Options::default();
        let mut pass = Pass::new(&options, Mode::All);
        let mut text = String::from("`define DROP(x, y)\n`define CALL(x) `DROP(x, x)\n");
        text.push_str(&"`CALL(1)".repeat(1000));
        let root = pass.map.add_file("top.va", text, None);
        pass.walk_file(root);
        assert_eq!(pass.expansions, 2000);
        assert!(pass.frames.is_empty());
        assert!(!pass.diags.has_errors());
    }

    #[test]
    fn other_directives_stay_while_includes_expand_in_place() {
        let temp = Scratch::new("in-place");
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
        let temp = Scratch::new("mapping");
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
        let temp = Scratch::new("cycle");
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
        let temp = Scratch::new("indirect");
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
        let temp = Scratch::new("diamond");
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
        let temp = Scratch::new("depth");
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
        let temp = Scratch::new("unreadable");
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
        let temp = Scratch::new("leading");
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
