//! The directives beyond `include`: macros, by `define, `undef and their
//! uses, and the conditional directives `ifdef, `ifndef, `elsif, `else and
//! `endif, as the Accellera Verilog-AMS LRM defines them (2.8.4).
//!
//! The pass walks a macro's replacement text where the macro is used. Each
//! formal parameter leads to the argument the use supplies. A definition
//! made by a macro stores the substituted spelling and its source origins,
//! ready to bind the new macro's own parameters when it is called. Output
//! bytes keep their source locations and errors are reported at the use.
//!
//! A macro can use another macro. The uses are expanded when the text they
//! stand in is reached, and only there: a use in a branch that a conditional
//! directive leaves out is never expanded, and a macro is expanded as it is
//! defined at that moment. A definition whose text leads back to itself is
//! reported, and so is a chain that nests deeper than [`MAX_MACRO_DEPTH`] or
//! grows past the bounds of [`Options`](super::Options).
//!
//! Compiler directives have effect across the files of a pass (VAMS-2023,
//! 10.1): a macro is defined from its `define` to the end of the pass, and a
//! conditional can be opened in one file and closed in another. One that is
//! still open when the root file ends is reported where it was opened.
//!
//! A guard can protect a single include. On re-entry the same conditional
//! walk selects the branches using the definitions in effect at that point.

use std::ops::Range;
use std::sync::Arc;

use super::diag::Kind;
use super::expand::{Argument, Fragment, Frame, Macro, Output, Pass, MAX_MACRO_DEPTH, STANDING};
use super::scan::{
    comment_continuation, definition_chunk, escaped_name_chunk, ident_end, is_ident_start,
    is_space, line_break, macro_name, macro_text_token, non_code_at, skip_inline_trivia,
    skip_trivia, ChunkEnd, Directive,
};
use super::source::{BytePos, Span};

/// The predefined macros of Verilog-AMS (VAMS-2023, 10.5). `undef` has no
/// effect on them (10.4).
pub(super) const PREDEFINED: [&str; 2] = ["__VAMS_ENABLE__", "__VAMS_COMPACT_MODELING__"];

/// Which directive of a conditional a directive is.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Conditional {
    IfDef,
    IfNotDef,
    Elsif,
    Else,
    Endif,
}

impl Conditional {
    /// The conditional directive of the name `name`, when it is one.
    pub(super) fn of(name: &str) -> Option<Self> {
        match name {
            "ifdef" => Some(Self::IfDef),
            "ifndef" => Some(Self::IfNotDef),
            "elsif" => Some(Self::Elsif),
            "else" => Some(Self::Else),
            "endif" => Some(Self::Endif),
            _ => None,
        }
    }
}

pub(super) fn is_compiler_directive(name: &str) -> bool {
    matches!(name, "include" | "define" | "undef")
        || Conditional::of(name).is_some()
        || STANDING.contains(&name)
}

/// One `ifdef or `ifndef of a file that is still open, and which of its
/// branches have been taken so far.
pub(super) struct Open {
    /// Whether the text around the conditional is active: no branch of a
    /// conditional inside an inactive branch is ever taken.
    parent: bool,
    /// Whether a branch of the conditional has been taken.
    taken: bool,
    /// Whether the branch that is open now is active.
    pub(super) active: bool,
    /// Whether an `else has been seen.
    else_seen: bool,
    /// Where the conditional was opened: its keyword, or the use of the
    /// macro that produced it.
    pub(super) opening: Span,
    /// That keyword, and the macro name it names.
    pub(super) written: Box<str>,
    pub(super) name: Box<str>,
}

impl Pass<'_> {
    /// Interpret a literal or substituted directive name against the same
    /// unread stream. The caller rescans the tail after the directive takes effect.
    pub(super) fn control(&mut self, name: &str, keyword: Span, include_span: Span) -> bool {
        if let Some(kind) = Conditional::of(name) {
            let operand = match kind {
                Conditional::Else | Conditional::Endif => String::new(),
                _ => self.operand_name(),
            };
            if !self.stopped() {
                self.apply_conditional(kind, name, keyword, &operand);
            }
        } else if name == "define" {
            self.read_definition(keyword);
        } else if self.active() && name == "undef" {
            let operand = self.operand_name();
            if !self.stopped() {
                self.apply_undef(keyword, &operand);
            }
        } else if self.active() && name == "include" {
            self.include_from_stream(include_span);
        } else {
            return false;
        }
        true
    }

    fn apply_conditional(
        &mut self,
        directive: Conditional,
        spelled: &str,
        keyword: Span,
        name: &str,
    ) {
        match directive {
            Conditional::IfDef | Conditional::IfNotDef => {
                let parent = self.active();
                let on = !name.is_empty()
                    && self.macros.contains_key(name) == (directive == Conditional::IfDef);
                if name.is_empty() {
                    self.error(
                        Kind::MalformedDirective,
                        keyword,
                        format!("`{spelled} is not followed by a macro name"),
                    );
                }
                let opening = self.invocation.unwrap_or(keyword);
                self.conds.push(Open {
                    parent,
                    taken: on,
                    active: parent && on,
                    else_seen: false,
                    opening,
                    written: spelled.into(),
                    name: name.into(),
                });
            }
            Conditional::Elsif => {
                let Some(top) = self.conds.last_mut() else {
                    self.error(
                        Kind::UnbalancedConditional,
                        keyword,
                        "`elsif follows no `ifdef or `ifndef",
                    );
                    return;
                };
                if top.else_seen {
                    top.active = false;
                    let message =
                        format!("`elsif follows the `else of `{} {}", top.written, top.name);
                    self.error(Kind::UnbalancedConditional, keyword, message);
                } else if name.is_empty() {
                    top.active = false;
                    self.error(
                        Kind::MalformedDirective,
                        keyword,
                        "`elsif is not followed by a macro name",
                    );
                } else {
                    top.active = top.parent && !top.taken && self.macros.contains_key(name);
                    top.taken |= top.active;
                }
            }
            Conditional::Else => {
                let Some(top) = self.conds.last_mut() else {
                    self.error(
                        Kind::UnbalancedConditional,
                        keyword,
                        "`else follows no `ifdef or `ifndef",
                    );
                    return;
                };
                if top.else_seen {
                    top.active = false;
                    let message = format!(
                        "a second `else follows the `else of `{} {}",
                        top.written, top.name
                    );
                    self.error(Kind::UnbalancedConditional, keyword, message);
                } else {
                    top.active = top.parent && !top.taken;
                    top.taken = true;
                    top.else_seen = true;
                }
            }
            Conditional::Endif => {
                if self.conds.pop().is_none() {
                    self.error(
                        Kind::UnbalancedConditional,
                        keyword,
                        "`endif closes no `ifdef or `ifndef",
                    );
                }
            }
        }
    }

    /// Read a definition as a unit, even in an inactive branch, so directives
    /// in its replacement text are only seen when the macro is expanded.
    fn read_definition(&mut self, keyword: Span) {
        let active = self.active();
        let operand = self.read_spelling(0, active.then(Output::default), false, |piece| {
            definition_chunk(
                &piece.text.as_bytes()[..piece.range.end],
                piece.range.start,
                !piece.whole_file,
                |word| piece.binding(&piece.text[word.clone()]).is_some(),
            )
        });
        if let Some(operand) = operand {
            self.define(keyword, operand);
        }
    }

    /// Consume source runs and bound arguments until the requested boundary.
    /// Leave the rest on the stream with its original argument bindings.
    fn read_spelling(
        &mut self,
        floor: usize,
        mut output: Option<Output>,
        rescan_macro_names: bool,
        chunk: impl Fn(&Fragment) -> ChunkEnd,
    ) -> Option<Fragment> {
        let depth = self.inputs.len();
        let mut index = depth;
        while let Some(i) = (floor..index)
            .rev()
            .find(|&i| !self.inputs[i].range.is_empty())
        {
            let piece = self.inputs[i].clone();
            let start = piece.range.start;
            let limit = piece.range.end;
            let (end, binding) = match chunk(&piece) {
                ChunkEnd::Separator(at) => {
                    if let Some(output) = &mut output {
                        self.append_spelling(output, &piece, start..at)?;
                        if rescan_macro_names && self.macros.contains_key(output.as_str()) {
                            // Expand this prefix before consuming the next join.
                            self.inputs[i].range.start = at;
                            break;
                        }
                    }
                    self.inputs[i].range.start = at + 2;
                    index = i + 1;
                    continue;
                }
                ChunkEnd::UnclosedComment(open) => {
                    self.inputs[i].range.start = limit;
                    if output.is_some() {
                        self.error(
                            Kind::UnterminatedComment,
                            piece.spelling_span(open..open + 2),
                            "the block comment is never closed with `*/`",
                        );
                    }
                    return None;
                }
                ChunkEnd::End(end) => (end, None),
                ChunkEnd::Binding(word) => (word.start, Some(word)),
            };
            self.inputs[i].range.start = end;
            let finished = binding.is_none() && (end < limit || i == floor);
            if finished && output.as_ref().is_none_or(|out| out.as_str().is_empty()) {
                return output.map(|_| {
                    let mut literal = piece.part(start..end);
                    literal.env = None;
                    literal
                });
            }
            if let Some(output) = &mut output {
                self.append_spelling(output, &piece, start..end)?;
            }
            if let Some(word) = binding {
                self.inputs[i].range.start = word.end;
                let actual = piece.binding(&piece.text[word.clone()]).unwrap();
                if !self.push_binding(actual, &piece, word) {
                    return None;
                }
                index = self.inputs.len();
            } else if finished {
                break;
            } else {
                index = i;
                // Drop exhausted pieces pushed by this reader, keeping its callers' cursors.
                self.inputs.truncate(i.max(depth));
            }
        }
        output.map(Output::into_fragment)
    }

    pub(super) fn define(&mut self, keyword: Span, operand: Fragment) {
        let text = operand.remaining();
        let bytes = text.as_bytes();
        let at = |range: Range<usize>| {
            operand
                .spelling_span(operand.range.start + range.start..operand.range.start + range.end)
        };
        let Some((name, name_end)) = macro_name(bytes, skip_trivia(bytes, 0)) else {
            self.error(
                Kind::MalformedDefine,
                keyword,
                "`define is not followed by a macro name",
            );
            return;
        };
        let written = &text[name..name_end];
        // VAMS-2023 10.4–10.5 reserves the implementation prefix. A
        // compiler directive cannot be introduced as a user macro either.
        if written.starts_with("__VAMS_") || is_compiler_directive(written) {
            self.spelling_error(
                Kind::MalformedDefine,
                at(name..name_end),
                format!("macro name {written:?} is reserved"),
            );
            return;
        }
        let (params, after) = if bytes.get(name_end) == Some(&b'(') {
            match parse_parameters(text, name_end) {
                Ok((params, after)) => (Some(params.into()), after),
                Err(where_) => {
                    // The list, through the character that is out of place.
                    let mut end = (where_ + 1).min(bytes.len());
                    while bytes.get(end).is_some_and(|byte| byte & 0xc0 == 0x80) {
                        end += 1;
                    }
                    self.error(
                        Kind::MalformedDefine,
                        at(name_end..end),
                        format!("the parameter list of macro `{written} is malformed"),
                    );
                    return;
                }
            }
        } else {
            (None, name_end)
        };
        let body = body_range(bytes, after);
        let body = operand.part(operand.range.start + body.start..operand.range.start + body.end);
        Arc::make_mut(&mut self.macros).insert(written.into(), Arc::new(Macro { params, body }));
    }

    fn apply_undef(&mut self, keyword: Span, name: &str) {
        if name.is_empty() {
            self.error(
                Kind::MalformedDirective,
                keyword,
                "`undef is not followed by a macro name",
            );
            return;
        }
        if !PREDEFINED.contains(&name) {
            Arc::make_mut(&mut self.macros).remove(name);
        }
    }

    fn operand_name(&mut self) -> String {
        let Some((name, escaped)) = self.take_name(0) else {
            return String::new();
        };
        if escaped {
            return name.remaining().to_owned();
        }
        self.join_name(name, false)
            .map_or_else(String::new, |name| name.remaining().to_owned())
    }

    /// Read a pasted identifier across actual arguments and replacement text.
    /// Each separator joins within its own piece. Continue into a caller only
    /// at another separator, so adjacent caller text is not taken as a suffix.
    /// In a macro use, an already defined left operand expands first.
    pub(super) fn join_name(&mut self, mut name: Fragment, macro_use: bool) -> Option<Fragment> {
        while let Some(floor) = self.separator_index() {
            if macro_use && self.macros.contains_key(name.remaining()) {
                break;
            }
            let mut output = Output::default();
            self.append_spelling(&mut output, &name, name.range.clone())?;
            let parent = name.env;
            name = self.read_spelling(floor, Some(output), macro_use, |piece| {
                let start = piece.range.start;
                let bytes = &piece.text.as_bytes()[..piece.range.end];
                let end = ident_end(bytes, start);
                if end > start && piece.binding(&piece.text[start..end]).is_some() {
                    return ChunkEnd::Binding(start..end);
                }
                if !piece.whole_file && bytes[end..].starts_with(b"``") {
                    return ChunkEnd::Separator(end);
                }
                ChunkEnd::End(end)
            })?;
            name.env = parent;
        }
        Some(name)
    }

    pub(super) fn separator_index(&self) -> Option<usize> {
        self.inputs
            .iter()
            .rposition(|p| !p.range.is_empty())
            .filter(|&i| self.inputs[i].starts_with_separator())
    }

    pub(super) fn take_name(&mut self, floor: usize) -> Option<(Fragment, bool)> {
        let index = loop {
            let i = self.next_token(floor, skip_inline_trivia)?;
            if !self.inputs[i].starts_with_separator() {
                break i;
            }
            self.inputs[i].range.start += 2;
        };
        let piece = &mut self.inputs[index];
        if piece.remaining() == "\\" {
            // An escaped formal supplied this backslash. Its actual can
            // assemble a single identifier from several differently bound runs.
            piece.range.start += 1;
            let spelling = self.read_spelling(floor, Some(Output::default()), false, |p| {
                escaped_name_chunk(&p.text.as_bytes()[..p.range.end], p.range.start, |word| {
                    p.binding(&p.text[word.clone()]).is_some()
                })
            })?;
            return (!spelling.range.is_empty()).then_some((spelling, true));
        }
        let (lo, hi) = macro_name(piece.remaining().as_bytes(), 0)?;
        let word = piece.range.start + lo..piece.range.start + hi;
        piece.range.start = word.end;
        Some((piece.part(word), lo != 0))
    }

    /// Substitute leading formals in their own scopes. Name and filename
    /// operands stop at a logical newline. A call's parentheses can follow it.
    pub(super) fn next_token(
        &mut self,
        floor: usize,
        trivia: fn(&[u8], usize) -> usize,
    ) -> Option<usize> {
        let depth = self.inputs.len();
        loop {
            let index = (floor..self.inputs.len()).rev().find(|&i| {
                let p = &mut self.inputs[i];
                p.range.start = trivia(&p.text.as_bytes()[..p.range.end], p.range.start);
                !p.range.is_empty()
            })?;
            self.inputs.truncate(depth.max(index + 1));
            let piece = self.inputs[index].clone();
            let bytes = &piece.text.as_bytes()[..piece.range.end];
            if line_break(bytes, piece.range.start) != 0 {
                return None;
            }
            if let Some((lo, hi)) = macro_name(bytes, piece.range.start) {
                if let Some(actual) = piece.binding(&piece.text[lo..hi]) {
                    self.inputs[index].range.start = hi;
                    if !self.push_name_binding(actual, &piece, lo..hi, lo != piece.range.start) {
                        return None;
                    }
                    continue;
                }
            }
            return Some(index);
        }
    }

    /// Resolve a literal or substituted directive name before classifying it.
    /// A defined macro on the left of a separator expands in its own right.
    /// Otherwise rescan the joined spelling as the name of the directive.
    pub(super) fn directive_name(
        &mut self,
        found: Directive<'_>,
        fragment: &Fragment,
        actual: Option<&Argument>,
    ) -> Option<(Fragment, bool)> {
        let end = fragment.range_of(found.keyword).end;
        let word = end - found.name.len()..end;
        let (spelling, escaped) = if let Some(actual) = actual {
            let depth = self.inputs.len();
            if !self.push_name_binding(actual, fragment, word, found.is_escaped()) {
                return None;
            }
            let name = self.take_name(depth).or_else(|| {
                let floor = self.separator_index()?;
                self.take_name(floor)
            });
            let Some(name) = name else {
                if self.active() && !self.stopped() {
                    self.error(
                        Kind::MalformedMacroUse,
                        found.keyword,
                        "expected a macro name after substituting the argument",
                    );
                }
                return None;
            };
            name
        } else {
            (fragment.part(word), found.is_escaped())
        };
        if escaped {
            Some((spelling, true))
        } else {
            Some((self.join_name(spelling, true)?, false))
        }
    }

    /// Expands the macro called `name`. `parent` is the expansion in whose
    /// text that name was written.
    pub(super) fn expand_named(
        &mut self,
        name: &str,
        keyword: Span,
        fragment: &Fragment,
        parent: Option<Arc<Frame>>,
    ) {
        let Some(defined) = self.macros.get(name).cloned() else {
            let inside = self.inside();
            self.error(
                Kind::UndefinedMacro,
                keyword,
                format!("undefined macro `{name}{inside}"),
            );
            return;
        };
        let mut invocation = keyword;
        let mut arguments = Vec::new();
        if let Some(params) = &defined.params {
            let takes = params.len();
            let unit = if takes == 1 { "argument" } else { "arguments" };
            let open = self
                .next_token(0, skip_trivia)
                .filter(|&i| self.inputs[i].remaining().starts_with('('));
            if self.stopped() {
                return;
            }
            let Some(open) = open else {
                self.error(
                    Kind::MalformedMacroUse,
                    keyword,
                    format!("macro `{name} takes {takes} {unit}, but is used without any"),
                );
                return;
            };
            let Some((mut actuals, close)) = read_arguments(&mut self.inputs, open) else {
                self.error(
                    Kind::MalformedMacroUse,
                    keyword,
                    format!("the arguments of macro `{name} are not closed by a parenthesis"),
                );
                return;
            };
            if let Some(close) = close.filter(|&close| {
                close >= keyword.hi
                    && fragment
                        .file_position(fragment.range.end)
                        .is_some_and(|end| close <= end)
            }) {
                invocation.hi = close;
            }
            if takes == 0 && actuals.len() == 1 {
                // An empty list and one empty actual use the same syntax.
                // A forwarded formal can disappear or supply only trivia.
                let depth = self.inputs.len();
                self.inputs.extend(actuals[0].iter().rev().cloned());
                let empty = self.next_token(depth, skip_trivia).is_none();
                self.inputs.truncate(depth);
                if self.stopped() {
                    return;
                }
                if empty {
                    actuals.clear();
                }
            }
            let given = actuals.len();
            if takes != given {
                let verb = if given == 1 { "is" } else { "are" };
                self.error(
                    Kind::MalformedMacroUse,
                    invocation,
                    format!("macro `{name} takes {takes} {unit}, but {given} {verb} given"),
                );
                return;
            }
            arguments = actuals;
        }
        self.expand(defined, name, parent, arguments, invocation);
    }

    /// Expands one use of the macro `defined`: walks its text with the
    /// arguments bound to the formal parameters, after checking that the
    /// expansion neither recurses nor outgrows the bounds.
    fn expand(
        &mut self,
        defined: Arc<Macro>,
        name: &str,
        parent: Option<Arc<Frame>>,
        arguments: Vec<Argument>,
        invocation: Span,
    ) {
        if self.frames.len() >= MAX_MACRO_DEPTH {
            let outermost = ancestors(parent.as_deref())
                .last()
                .map_or(name, |frame| frame.name.as_ref());
            self.error(
                Kind::MacroDepthExceeded,
                invocation,
                format!(
                    "macro expansion nests deeper than {MAX_MACRO_DEPTH} levels in the expansion of `{outermost}"
                ),
            );
            return;
        }
        if !self.charge_expansion(invocation, name) {
            return;
        }
        if ancestors(parent.as_deref()).any(|frame| Arc::ptr_eq(&frame.definition, &defined)) {
            self.error(
                Kind::RecursiveMacro,
                invocation,
                format!("macro `{name} expands into itself"),
            );
            return;
        }
        let depth = 1 + arguments
            .iter()
            .flatten()
            .filter_map(|piece| piece.env.as_ref())
            .chain(&parent)
            .map(|frame| frame.depth)
            .max()
            .unwrap_or(0);
        if depth > MAX_MACRO_DEPTH {
            self.error(
                Kind::MacroDepthExceeded,
                invocation,
                format!("macro expansion nests deeper than {MAX_MACRO_DEPTH} levels in the expansion of `{name}"),
            );
            return;
        }
        let outermost_use = self.outermost_use;
        self.outermost_use.get_or_insert(invocation);
        let mut body = defined.body.clone();
        let env = Arc::new(Frame {
            name: name.into(),
            parent,
            definition: defined,
            arguments,
            depth,
        });
        self.frames.push(env.clone());
        body.env = Some(env);
        let outer = self.invocation;
        if self.invocation.is_none() {
            self.invocation = Some(invocation);
        }
        self.walk(body);
        self.invocation = outer;
        self.outermost_use = outermost_use;
        self.frames.pop();
    }

    fn charge_expansion(&mut self, span: Span, name: &str) -> bool {
        if self.expansions == self.options.max_expansions {
            if !self.stopped() {
                let outermost = self.frames.first().map_or(name, |frame| &frame.name);
                self.error(
                    Kind::ExpansionsExceeded,
                    span,
                    format!(
                        "macro expansion reaches {}, the limit of {}, in the expansion of `{outermost}",
                        self.expansions, self.options.max_expansions
                    ),
                );
            }
            self.exhausted = true;
            return false;
        }
        self.expansions += 1;
        true
    }

    /// Charge every visit, including lookahead and visits that emit no bytes.
    fn push_binding(&mut self, actual: &Argument, fragment: &Fragment, word: Range<usize>) -> bool {
        if !self.charge_expansion(fragment.spelling_span(word.clone()), &fragment.text[word]) {
            return false;
        }
        self.inputs.extend(actual.iter().rev().cloned());
        true
    }

    /// Keep a substituted escape on the stream so the name reader sees the
    /// exact same spelling as ordinary replacement text.
    fn push_name_binding(
        &mut self,
        actual: &Argument,
        piece: &Fragment,
        word: Range<usize>,
        escaped: bool,
    ) -> bool {
        let start = word.start;
        if !self.push_binding(actual, piece, word) {
            return false;
        }
        if escaped {
            self.inputs.push(piece.part(start - 1..start));
        }
        true
    }

    /// Substitute a run of replacement text or an actual argument. Separators
    /// disappear between source runs. In a macro body, a continued line emits
    /// one space located at its backslash.
    pub(super) fn emit_macro_text(&mut self, fragment: &Fragment, range: Range<usize>) {
        let bytes = &fragment.text.as_bytes()[..range.end];
        let mut i = range.start;
        let mut copied = i;
        while i < range.end && self.can_walk() {
            if bytes[i..].starts_with(b"``") {
                if self.active() {
                    self.emit(fragment, copied..i);
                }
                i += 2;
                copied = i;
                continue;
            }
            if fragment.env.is_some() && bytes[i] == b'\\' {
                let continued = line_break(bytes, i + 1);
                if continued > 0 {
                    if self.active() {
                        self.emit(fragment, copied..i);
                        self.emit_continuation(fragment, i);
                    }
                    i += 1 + continued;
                    copied = i;
                    continue;
                }
            }
            if fragment.env.is_some() && bytes[i..range.end].starts_with(b"//") {
                if self.active() {
                    self.emit(fragment, copied..i);
                }
                let end = non_code_at(bytes, i).unwrap_or(range.end).min(range.end);
                i = comment_continuation(bytes, end).unwrap_or(end);
                copied = i;
                continue;
            }
            let rest = &bytes[i + 1..];
            if bytes[i] == b'`' && (rest.is_empty() || rest.starts_with(b"``")) {
                // The cursor is past this run unless the separator is in it.
                self.inputs.last_mut().unwrap().range.start = i + 1;
                if self.separator_index().is_some() {
                    if self.active() {
                        self.emit(fragment, copied..i);
                    }
                    let depth = self.inputs.len();
                    self.joined_directive(fragment, i..i + 1);
                    i = self.inputs[depth - 1].range.start.max(i + 1);
                    copied = i;
                    continue;
                }
                self.inputs.last_mut().unwrap().range.start = range.end;
            }
            let (end, name_start) = macro_text_token(bytes, i, true);
            if let Some(name_start) = name_start {
                let word = &fragment.text[name_start..end];
                if let Some(argument) = fragment.binding(word) {
                    if self.active() {
                        self.emit(fragment, copied..name_start);
                    }
                    if !self.can_walk() {
                        return;
                    }
                    // An argument can open or close a branch. Rescan it
                    // even while inactive so its conditionals can take effect.
                    self.inputs.last_mut().unwrap().range.start = end;
                    let depth = self.inputs.len();
                    if !self.push_binding(argument, fragment, name_start..end) {
                        return;
                    }
                    self.walk_inputs(depth);
                    i = self.inputs.last().unwrap().range.start;
                    copied = i;
                    continue;
                }
            }
            i = end;
        }
        if copied < range.end && self.active() && self.can_walk() {
            self.emit(fragment, copied..range.end);
        }
        let cursor = self.inputs.last_mut().unwrap();
        cursor.range.start = cursor.range.start.max(range.end);
    }

    /// `, in the text of macro `M` or `, in an argument of macro `M`, when
    /// the pass is inside the expansion of one.
    fn inside(&self) -> String {
        if let Some(frame) = self.frames.last().filter(|_| self.invocation.is_some()) {
            return format!(", in the text of macro `{}", frame.name);
        }
        self.argument_of
            .as_deref()
            .map_or_else(String::new, |name| {
                format!(", in an argument of macro `{name}")
            })
    }
}

/// Follow the bodies containing a use, skipping calls that merely
/// substitute the argument in which it was written.
fn ancestors(env: Option<&Frame>) -> impl Iterator<Item = &Frame> {
    std::iter::successors(env, |frame| frame.parent.as_deref())
}

/// Split the list starting at the opening parenthesis in `inputs[open]`.
fn read_arguments(
    inputs: &mut [Fragment],
    open: usize,
) -> Option<(Vec<Argument>, Option<BytePos>)> {
    let mut arguments = Vec::new();
    let mut argument = Vec::new();
    // A nested group with a colon can be an interval. In Verilog-AMS
    // (LRM 3.4.2), the delimiters mark each bound independently.
    let mut closers = vec![(b')', false)];
    for index in (0..=open).rev() {
        let piece = &inputs[index];
        let bytes = &piece.text.as_bytes()[..piece.range.end];
        let mut i = piece.range.start + usize::from(index == open);
        let mut start = i;
        while i < bytes.len() {
            if let Some(end) = non_code_at(bytes, i) {
                i = end;
                continue;
            }
            match bytes[i] {
                b'(' => closers.push((b')', false)),
                b'[' => closers.push((b']', false)),
                b'{' => closers.push((b'}', false)),
                b':' if closers.len() > 1 => closers.last_mut().unwrap().1 = true,
                b',' if closers.len() == 1 => {
                    argument.push(piece.part(start..i));
                    arguments.push(trim_argument(std::mem::take(&mut argument)));
                    start = i + 1;
                }
                byte if closers.last().is_some_and(|&(expected, interval)| {
                    expected == byte
                        || interval && matches!((expected, byte), (b')', b']') | (b']', b')'))
                }) =>
                {
                    closers.pop();
                    if closers.is_empty() {
                        argument.push(piece.part(start..i));
                        arguments.push(trim_argument(argument));
                        let close = piece.file_position(i + 1);
                        inputs[index].range.start = i + 1;
                        for consumed in &mut inputs[index + 1..] {
                            consumed.range.start = consumed.range.end;
                        }
                        return Some((arguments, close));
                    }
                }
                _ => {}
            }
            i += 1;
        }
        if start < bytes.len() {
            argument.push(piece.part(start..bytes.len()));
        }
    }
    None
}

/// Trim the outer whitespace and comments, so that a separator joins the
/// tokens themselves. The first space ending an escaped identifier belongs
/// to that token.
fn trim_argument(mut pieces: Argument) -> Argument {
    for p in &mut pieces {
        p.range.start = skip_trivia(&p.text.as_bytes()[..p.range.end], p.range.start);
        if !p.range.is_empty() {
            break;
        }
    }
    for p in pieces.iter_mut().rev() {
        let text = &p.text[p.range.clone()];
        p.range.end = p.range.start + argument_end(text);
        if !p.range.is_empty() {
            break;
        }
    }
    pieces.retain(|p| !p.range.is_empty());
    pieces
}

/// Where the last token of `text` ends. Keep the terminator of an escaped
/// identifier, since the next byte after substitution can belong to the
/// caller.
fn argument_end(text: &str) -> usize {
    let bytes = text.as_bytes();
    let (mut i, mut end) = (0, 0);
    while i < bytes.len() {
        let after = skip_trivia(bytes, i);
        if after > i {
            i = after;
            continue;
        }
        i = non_code_at(bytes, i).unwrap_or(i + 1);
        end = i;
        if bytes[after] == b'\\' && i < bytes.len() {
            end = i + line_break(bytes, i).max(1);
            i = end;
        }
    }
    end
}

/// The formal parameters of a macro whose parameter list opens at `open`,
/// and where the list ends. `Err` is where the list departs from
/// `( )` or `( identifier { , identifier } )`.
fn parse_parameters(text: &str, open: usize) -> Result<(Vec<Box<str>>, usize), usize> {
    let bytes = text.as_bytes();
    let mut params = Vec::new();
    let mut i = open + 1;
    loop {
        i = skip_trivia(bytes, i);
        if params.is_empty() && bytes.get(i) == Some(&b')') {
            return Ok((params, i + 1));
        }
        let start = i;
        i = ident_end(bytes, i);
        if i == start || !is_ident_start(bytes[start]) {
            return Err(start);
        }
        params.push(text[start..i].into());
        i = skip_trivia(bytes, i);
        match bytes.get(i) {
            Some(b',') => i += 1,
            Some(b')') => return Ok((params, i + 1)),
            _ => return Err(i),
        }
    }
}

/// The range of the text of a macro in the operand of its `define`, which
/// begins at `from`: from its first token through its last, without the white
/// space, line continuations and line comments at either end. A line comment
/// is not replacement text, since copying it would comment out what follows.
fn body_range(bytes: &[u8], from: usize) -> Range<usize> {
    let mut body: Option<Range<usize>> = None;
    let mut i = from;
    while i < bytes.len() {
        if bytes[i] == b'\\' && line_break(bytes, i + 1) > 0 {
            i += 1 + line_break(bytes, i + 1);
        } else if bytes[i..].starts_with(b"//") {
            let end = non_code_at(bytes, i).unwrap_or(bytes.len());
            i = comment_continuation(bytes, end).unwrap_or(end);
        } else if is_space(bytes[i]) {
            i += 1;
        } else {
            let start = i;
            i = non_code_at(bytes, i).unwrap_or(i + 1);
            body.get_or_insert(start..i).end = i;
        }
    }
    body.unwrap_or(from..from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preproc::{
        preprocess, preprocess_source, Diagnostic, Failure, Kind, Loc, Options, Preprocessed,
        Severity, Span,
    };
    use crate::scratch::Scratch;
    use std::path::Path;

    fn preprocessed(text: &str) -> Result<Preprocessed, Failure> {
        preprocess_source("top.va", text, &Options::default())
    }

    /// The output of `text`, which holds no diagnostic.
    fn output(text: &str) -> Preprocessed {
        preprocessed(text).unwrap_or_else(|failure| panic!("{}", failure))
    }

    fn failing(text: &str) -> Failure {
        preprocessed(text).expect_err("the pass fails")
    }

    fn diags(failure: &Failure) -> Vec<&Diagnostic> {
        failure.diagnostics().iter().collect()
    }

    fn kinds(failure: &Failure) -> Vec<Kind> {
        diags(failure)
            .into_iter()
            .map(|diagnostic| diagnostic.kind)
            .collect()
    }

    fn messages(failure: &Failure) -> Vec<String> {
        diags(failure)
            .into_iter()
            .map(|diagnostic| diagnostic.message.clone())
            .collect()
    }

    /// The source each diagnostic is anchored to.
    fn snippets(failure: &Failure) -> Vec<&str> {
        diags(failure)
            .into_iter()
            .map(|diagnostic| {
                failure
                    .source_map()
                    .snippet(diagnostic.span.expect("a span"))
                    .expect("in one file")
            })
            .collect()
    }

    /// Where each diagnostic is, as `(line, column)` in its file.
    fn places(failure: &Failure) -> Vec<(usize, usize)> {
        diags(failure)
            .into_iter()
            .map(|diagnostic| {
                let loc = failure
                    .source_map()
                    .lookup(diagnostic.span.expect("a span").lo)
                    .expect("located");
                (loc.line, loc.column)
            })
            .collect()
    }

    /// The file, line and column the output byte at `offset` came from.
    fn place(out: &Preprocessed, offset: usize) -> (String, usize, usize) {
        let loc = out.locate(offset).expect("located");
        let name = out.source_map().file(loc.file).name().to_owned();
        (name, loc.line, loc.column)
    }

    /// The line and column the first byte of the first `needle` came from.
    fn line_column(out: &Preprocessed, needle: &str) -> (usize, usize) {
        let (_, line, column) = place(out, out.text().find(needle).expect("the needle"));
        (line, column)
    }

    fn shown(path: &Path) -> String {
        path.display().to_string()
    }

    #[test]
    fn an_object_like_macro_is_replaced_by_its_text() {
        let out = output("`define TWO 2\na = `TWO; `TWO;`TWO\n");
        assert_eq!(out.text(), "\na = 2; 2;2\n");
        let out = output("`define EMPTY\nx = 1; `EMPTY y = 2;\n");
        assert_eq!(out.text(), "\nx = 1;  y = 2;\n");
    }

    #[test]
    fn the_text_of_a_macro_is_trimmed_and_keeps_its_comments_and_strings() {
        let out = output("`define TEXT  \"a b\" /* c */  \n`TEXT\n");
        assert_eq!(out.text(), "\n\"a b\" /* c */\n");
        let out = output("`define URL \"a//b\" /* // */ // note\r\n`URL;\n");
        assert_eq!(out.text(), "\r\n\"a//b\" /* // */;\n");
        let out = output("`define N 5 // note\n`N + 1;\n");
        assert_eq!(out.text(), "\n5 + 1;\n");
    }

    #[test]
    fn a_macro_with_parameters_takes_its_arguments() {
        let out = output(concat!(
            "`define SQ(x) ((x) * (x))\n",
            "a = `SQ(b); c = `SQ(d + e); f = `SQ(g(1, 2));\n",
            "`define TWO(a, b) a - b\n",
            "h = `TWO(1, 2); i = `TWO( (3), (4) );\n",
            "j = `TWO (5,\n",
            "        6);\n",
        ));
        assert_eq!(
            out.text(),
            concat!(
                "\n",
                "a = ((b) * (b)); c = ((d + e) * (d + e)); f = ((g(1, 2)) * (g(1, 2)));\n",
                "\n",
                "h = 1 - 2; i = (3) - (4);\n",
                "j = 5 - 6;\n"
            )
        );
    }

    #[test]
    fn pasted_names_are_read_as_one_preprocessor_token() {
        let out = output(concat!(
            "`define READ(kind) `VALUE_``kind\n",
            "`define INSTALL(kind) `define VALUE_``kind 7\n",
            "`define TEST(kind) `ifdef VALUE_``kind present `else absent `endif\n",
            "`define DROP(kind) `undef VALUE_``kind\n",
            "`INSTALL(DC)\n`TEST(DC)\n`READ(DC)\n`DROP(DC)\n`TEST(DC)\n",
        ));
        assert_eq!(words(&out), ["present", "7", "absent"]);
    }

    #[test]
    fn joined_macro_uses_rescan_in_the_callers_scope() {
        let out = output(concat!(
            "`define GET(a,b) `a``b\n",
            "`define FORWARD(n) `GET(F``n,_LIMIT)\n",
            "`define ID(n) n\n",
            "`define DC 7\n",
            "`define ifdef_DC 8\n",
            "`define FC_LIMIT 12\n",
            "`GET(D,C)tail `GET(,DC) `ID(dc``_pin) `GET(ifdef,_DC)\n",
            "`FORWARD(C)\n",
            "`define D 3\n`GET(D,C)\n",
        ));
        assert_eq!(words(&out), ["7tail", "7", "dc_pin", "8", "12", "3C"]);
        let failure = failing("`define LOOP(n) `LO``n(OP)\n`LOOP(OP)\n");
        assert_eq!(kinds(&failure), [Kind::RecursiveMacro]);
        assert_eq!(snippets(&failure), ["`LOOP(OP)"]);
    }

    #[test]
    fn comments_at_the_edges_of_an_argument_are_not_part_of_a_joined_name() {
        let out = output(concat!(
            "`define FAST_DC\n",
            "`define CHOOSE(s) `ifdef FAST_``s 8 `else 2 `endif\n",
            "`define CAT(a,b) a``b\n",
            "`CHOOSE(DC) `CHOOSE(/*corner*/ DC) `CHOOSE(DC // corner\n)\n",
            "`CAT(ga/*nominal*/,in) `CAT(ga // nominal\n, /*a*/ /*b*/ in /*c*/)\n",
        ));
        assert_eq!(words(&out), ["8", "8", "8", "gain", "gain"]);
        assert_eq!(line_column(&out, "in"), (6, 20));
    }

    #[test]
    fn a_use_formed_by_a_join_is_expanded_or_reported_at_the_invocation() {
        let defines = concat!(
            "`define GAIN 7\n",
            "`define GLUE(a,b) a``b\n",
            "`define TRI(a,b,c) a``b``c\n",
        );
        let out = output(&format!(
            "{defines}p=`GLUE(`,GAIN); `TRI(`,GA,IN) `GLUE(x`,GAIN)\n"
        ));
        assert_eq!(words(&out), ["p=7;", "7", "x7"]);
        let out = output(&format!("{defines}`GLUE(`,ifdef) NOPE a `else b `endif\n"));
        assert_eq!(words(&out), ["b"]);

        let failure = failing(&format!("{defines}p=`GLUE(`,MISSING);\n"));
        assert_eq!(kinds(&failure), [Kind::UndefinedMacro]);
        assert_eq!(snippets(&failure), ["`GLUE(`,MISSING)"]);
        let failure = failing(&format!("{defines}`GLUE(`,)\n"));
        assert_eq!(kinds(&failure), [Kind::MalformedMacroUse]);
    }

    #[test]
    fn joins_preserve_quotes_comments_and_literal_source_identifiers() {
        let quoted = r#"`"port`\`"port``dc`" "port``dc" /* port``dc */"#;
        let source =
            format!("`define DESCRIBE(port) {quoted} \\port``dc\n`DESCRIBE(a)\n\\port``dc\n");
        let out = output(&source);
        assert_eq!(out.text().trim(), format!("{quoted} \\adc\n\\port``dc"));
    }

    #[test]
    fn arguments_are_read_past_comments_strings_and_escaped_identifiers() {
        let out = output(concat!(
            "`define FIRST(a, b) a\n",
            "`define OTHER(a, b) a + b\n",
            "x = `FIRST(/* , */ 1, 2);\n",
            "y = `FIRST(\"a,b\", 2);\n",
            "z = `FIRST(\\a,b 1, 2);\n",
            "w = `FIRST(`\"a, b`\", 2);\n",
            "v = `FIRST(`OTHER(1, 2), 3);\n",
        ));
        assert_eq!(
            out.text(),
            "\n\nx = 1;\ny = \"a,b\";\nz = \\a,b 1;\nw = `\"a, b`\";\nv = 1 + 2;\n"
        );
    }

    #[test]
    fn a_parameter_is_replaced_only_as_a_whole_identifier() {
        let out = output(concat!(
            "`define F(a) a + aa + a1 + \"a\" + /* a */ \\a + \\a.b + `\"a`\"\n",
            "b = `F(x);\n",
        ));
        assert_eq!(
            out.text(),
            "\nb = x + aa + a1 + \"a\" + /* a */ \\x + \\a.b + `\"a`\";\n"
        );
        let out = output("`define F(e) 1e-3 + 1.5e+2 + 8'h e + $e + e\n`F(2)\n");
        assert_eq!(out.text(), "\n1e-3 + 1.5e+2 + 8'h 2 + $e + 2\n");
        let out = output("`define F(m) 2m + m\n`F(3)\n");
        assert_eq!(out.text(), "\n2m + 3\n");
    }

    #[test]
    fn a_parameter_may_hold_a_macro_use_and_a_use_may_take_one_as_an_argument() {
        let out = output(concat!(
            "`define ONE 1\n",
            "`define ID(x) x\n",
            "`define TWICE(x) x, x\n",
            "a = `TWICE(`ID(`ONE));\n",
            "b = `ID(`TWICE(2));\n",
        ));
        assert_eq!(out.text(), "\n\n\na = 1, 1;\nb = 2, 2;\n");
    }

    #[test]
    fn a_formal_parameter_is_replaced_in_a_nested_use_but_not_in_its_own_argument() {
        let out = output("`define ID(x) x\n`define F(x) `ID(x) + x\nlet y = `F(z);\n");
        assert_eq!(out.text(), "\n\nlet y = z + z;\n");
    }

    #[test]
    fn replacement_text_and_arguments_rescan_with_the_callers_remaining_text() {
        let out = output(concat!(
            "`define DOUBLE(x) (2*(x))\n",
            "`define SCALE `DOUBLE\n",
            "`define TWICE `SCALE\n",
            "`define ID(x) x\n",
            "a = `TWICE(3); b = `ID(`DOUBLE)(4);\n",
        ));
        assert!(out.text().ends_with("a = (2*(3)); b = (2*(4));\n"));
        assert_eq!(line_column(&out, "3"), (5, 12));
        assert_eq!(line_column(&out, "4"), (5, 33));
    }

    #[test]
    fn a_formal_supplies_the_name_before_directive_classification() {
        let out = output(concat!(
            "`define VALUE 8\n",
            "`define CALL(include) `include + 1\n",
            "`define USE(name) `name\n",
            "x = `CALL(VALUE);\n",
            "`USE(default_nettype) wire\n",
        ));
        assert!(out.text().ends_with("x = 8 + 1;\n`default_nettype wire\n"));
        let temp = Scratch::new("substituted-include");
        temp.write("values.va", "values");
        let path = temp.write(
            "top.va",
            "`define FILE(op, path) `op path\n`FILE(include, \"values.va\") // end\n",
        );
        let out = preprocess(&path, &Options::default()).unwrap();
        assert_eq!(out.text(), "\nvalues // end\n");
    }

    #[test]
    fn arguments_can_span_replacement_boundaries() {
        let out = output(concat!(
            "`define SUM(a, b) (a + b)\n",
            "`define START `SUM(1, 2 +\n",
            "`define APPLY(op, args) `op args\n",
            "`define CALL(expr) `expr\n",
            "x = `START 3); y = `APPLY(SUM, (4, 5)); z = `CALL(/* sum */ SUM(6, 7));\n",
        ));
        assert!(out
            .text()
            .ends_with("x = (1 + 2 + 3); y = (4 + 5); z = (6 + 7);\n"));
        assert_eq!(line_column(&out, "1"), (2, 20));
        assert_eq!(line_column(&out, "3"), (5, 12));
    }

    #[test]
    fn macro_lists_accept_comments_and_continued_lines_as_whitespace() {
        let out = output(concat!(
            "`define WEIGHT(value /* v */, /* unit */ \\\r\n scale) (value * scale)\n",
            "`define WRAP(v) `WEIGHT /* units */ \\\n (v, 2)\n",
            "a = `WRAP(3);\n",
        ));
        assert!(out.text().ends_with("a = (3 * 2);\n"));
    }

    #[test]
    fn a_macro_is_expanded_as_it_is_defined_when_it_is_used() {
        let out = output(concat!(
            "`define N 1\n",
            "`define M `N\n",
            "a = `M;\n",
            "`define N 2\n",
            "b = `M;\n",
        ));
        assert_eq!(out.text(), "\n\na = 1;\n\nb = 2;\n");
        let failure = failing("`define N 1\n`undef N\n`N\n`undef MISSING\n`MISSING\n");
        assert_eq!(
            kinds(&failure),
            [Kind::UndefinedMacro, Kind::UndefinedMacro]
        );
        assert_eq!(
            messages(&failure),
            ["undefined macro `N", "undefined macro `MISSING"]
        );
    }

    #[test]
    fn a_use_in_source_text_is_not_recursion_but_a_use_in_macro_text_is() {
        let out = output("`define ID(x) x\na = `ID(`ID(1));\n");
        assert_eq!(out.text(), "\na = 1;\n");

        let failure = failing("`define A `A\n`A\n");
        assert_eq!(kinds(&failure), [Kind::RecursiveMacro]);
        assert_eq!(messages(&failure), ["macro `A expands into itself"]);
        assert_eq!(snippets(&failure), ["`A"]);

        let failure = failing("`define A `B\n`define B `A\nx = `A;\n");
        assert_eq!(kinds(&failure), [Kind::RecursiveMacro]);
        assert_eq!(snippets(&failure), ["`A"]);

        let failure = failing("`define A(x) x\n`define B `A(`B)\n`B\n");
        assert_eq!(kinds(&failure), [Kind::RecursiveMacro]);
        assert_eq!(messages(&failure), ["macro `B expands into itself"]);
    }

    #[test]
    fn nested_arguments_keep_their_callers_scope() {
        let out = output(concat!(
            "`define ID(x) x\n",
            "`define VALUE `ID(`ID(3))\n",
            "`define WRAP(x) `ID(`ID(x))\n",
            "`VALUE `WRAP(4) `ID({hi, lo}) `ID(bus[1, 2])\n",
        ));
        assert_eq!(out.text(), "\n\n\n3 4 {hi, lo} bus[1, 2]\n");
        let failure = failing("`define ID(x) x\n`define LOOP(x) `ID(`LOOP(x))\n`LOOP(3)\n");
        assert_eq!(kinds(&failure), [Kind::RecursiveMacro]);
        assert_eq!(snippets(&failure), ["`LOOP(3)"]);
    }

    #[test]
    fn a_chain_that_nests_too_deep_is_reported() {
        let mut text = String::from("`define L0 1\n");
        for n in 1..MAX_MACRO_DEPTH {
            text.push_str(&format!("`define L{n} `L{}\n", n - 1));
        }
        text.push_str(&format!("a = `L{};\n", MAX_MACRO_DEPTH - 1));
        let out = output(&text);
        assert_eq!(out.text().trim(), "a = 1;");
        text.push_str(&format!(
            "`define L{0} `L{1}\na = `L{0};\n",
            MAX_MACRO_DEPTH,
            MAX_MACRO_DEPTH - 1
        ));
        let failure = failing(&text);
        assert_eq!(kinds(&failure), [Kind::MacroDepthExceeded]);
        assert_eq!(
            messages(&failure),
            [format!(
                "macro expansion nests deeper than {MAX_MACRO_DEPTH} levels in the expansion of `L{MAX_MACRO_DEPTH}"
            )]
        );
        assert_eq!(snippets(&failure), ["`L128"]);
    }

    #[test]
    fn calls_nested_in_arguments_respect_the_macro_depth_limit() {
        let nested = |n| format!("`define ID(x) x\n{}7{}", "`ID(".repeat(n), ")".repeat(n));
        assert_eq!(output(&nested(MAX_MACRO_DEPTH)).text().trim(), "7");
        assert_eq!(
            kinds(&failing(&nested(MAX_MACRO_DEPTH + 1))),
            [Kind::MacroDepthExceeded]
        );
    }

    #[test]
    fn a_chain_that_doubles_is_bounded_by_the_size_of_the_output() {
        let mut text = String::from("`define D0 1234567890\n");
        for n in 1..40 {
            text.push_str(&format!("`define D{n} `D{} + `D{}\n", n - 1, n - 1));
        }
        text.push_str("a = `D39;\n");
        let options = Options {
            max_output_bytes: 1024,
            ..Options::default()
        };
        let failure = preprocess_source("top.va", &text, &options).expect_err("too large");
        assert_eq!(kinds(&failure), [Kind::OutputTooLarge]);
        let [message] = &messages(&failure)[..] else {
            panic!("one diagnostic")
        };
        assert!(
            message.starts_with("the preprocessed text would pass 10"),
            "{message}"
        );
        assert!(message.ends_with(" bytes, the limit of 1024"), "{message}");
        assert_eq!(snippets(&failure), ["`D39"]);
        assert_eq!(failure.source_map().files().len(), 1);
        // A shorter chain of the same kind ends as it should.
        let short = text.replace("a = `D39;", "a = `D6;");
        let out = preprocess_source("top.va", &short, &options).expect("within the bound");
        assert_eq!(
            out.text().trim_start_matches('\n'),
            format!("a = {};\n", vec!["1234567890"; 64].join(" + "))
        );
    }

    #[test]
    fn a_chain_that_doubles_into_nothing_is_bounded_by_the_number_of_expansions() {
        let mut text = String::from("`define E0\n");
        for n in 1..32 {
            text.push_str(&format!("`define E{n} `E{} `E{}\n", n - 1, n - 1));
        }
        text.push_str("a = `E31;\nb = 2;\n");
        let options = Options {
            max_expansions: 1000,
            ..Options::default()
        };
        let failure = preprocess_source("top.va", &text, &options).expect_err("too many");
        assert_eq!(kinds(&failure), [Kind::ExpansionsExceeded]);
        assert_eq!(
            messages(&failure),
            ["macro expansion reaches 1000, the limit of 1000, in the expansion of `E31"]
        );
        assert_eq!(snippets(&failure), ["`E31"]);
        // A chain within the bounds ends as it should: `E8 expands 511 times.
        let text = text.replace("a = `E31;", "a = `E8;");
        let out = preprocess_source("top.va", &text, &options).expect("within the bounds");
        assert_eq!(
            out.text().trim_start_matches('\n'),
            format!("a = {};\nb = 2;\n", " ".repeat(255))
        );
    }

    #[test]
    fn a_continued_line_of_a_macro_becomes_one_space_located_at_its_backslash() {
        let out = output("`define F(a) (a + \\\n        1)\nb = `F(2);\n");
        assert_eq!(out.text(), "\nb = (2 +          1);\n");
        let file = out.source_map().files()[0].id();
        let plus = out.text().find('+').expect("the plus");
        assert_eq!(
            out.locate(plus),
            Some(Loc {
                file,
                line: 1,
                column: 17
            })
        );
        // The space stands for the continuation, and is located at its
        // backslash.
        let space = out.text().find("+ ").expect("the space") + 2;
        let at = out.origin(space).expect("located");
        assert_eq!(
            out.source_map().snippet(Span::new(at, BytePos(at.0 + 1))),
            Some("\\")
        );
        assert_eq!(out.locate(space).map(|loc| loc.line), Some(1));
        // What follows the continuation is on the continued line, and the
        // argument is where the macro is used.
        let one = out.text().find("1)").expect("the one");
        assert_eq!(line_column(&out, &out.text()[one..one + 1]), (2, 9));
        let two = out.text().find("(2").expect("the two") + 1;
        assert_eq!(line_column(&out, &out.text()[two..two + 1]), (3, 8));
    }

    #[test]
    fn a_macro_text_that_ends_in_a_continuation_is_trimmed() {
        let out = output("`define X 1 \\\n\n`define Y(a) \\\n  a \\\n\na = `X; b = `Y(2);\n");
        assert_eq!(out.text(), "\n\na = 1; b = 2;\n");
    }

    #[test]
    fn output_bytes_from_the_text_of_a_macro_and_from_its_arguments_are_located_where_they_come_from(
    ) {
        let out = output("`define SUM(a, b) (a) + (b)\nq = `SUM(x, y);\n");
        assert_eq!(out.text(), "\nq = (x) + (y);\n");
        assert_eq!(line_column(&out, "q = ("), (2, 1));
        // Each parenthesis and the operator come from the text of the macro.
        for (needle, column) in [("(x)", 19), ("+ (", 23), ("(y)", 25)] {
            let at = out.text().find(needle).expect("a needle");
            assert_eq!(
                place(&out, at),
                ("top.va".to_owned(), 1, column),
                "{needle}"
            );
        }
        // Each argument comes from where the macro is used.
        for (needle, column) in [("(x)", 10), ("(y)", 13)] {
            let at = out.text().find(needle).expect("a needle") + 1;
            assert_eq!(
                place(&out, at),
                ("top.va".to_owned(), 2, column),
                "{needle}"
            );
        }
        assert_eq!(line_column(&out, ";"), (2, 15));
        assert_eq!(line_column(&out, "\n"), (1, 28));
        // Past the end of the text is past the last line break of the file.
        assert_eq!(place(&out, out.text().len()), ("top.va".to_owned(), 3, 1));
        assert_eq!(out.locate(out.text().len() + 1), None);
        // A token that an expansion splices together has its two ends in two
        // places, both real.
        let x = out.text().find('x').expect("x");
        let paren = out.text().find("(x)").expect("(x)");
        assert_eq!(out.span_of(paren..paren + 2), None);
        let body = out.span_of(paren..paren + 1).expect("the parenthesis");
        assert_eq!(out.source_map().snippet(body), Some("("));
        let argument = out.span_of(x..x + 1).expect("the argument");
        assert_eq!(out.source_map().snippet(argument), Some("x"));
        assert_eq!(out.span_of(x..x + 2), None);
    }

    #[test]
    fn every_output_byte_is_a_byte_of_a_file_or_the_space_of_a_continuation() {
        let text = concat!(
            "`define F(a, b) /* `NOT_A_MACRO */ (a) + \\\n  (b) \"s`NOT_EITHER\" end\n",
            "`define G `F(1, `H)\n",
            "`define H 3\n",
            "x = `G; y = `F(`G, `H);\n",
        );
        let out = output(text);
        assert_eq!(
            out.text(),
            concat!(
                "\n\n\n",
                "x = /* `NOT_A_MACRO */ (1) +    (3) \"s`NOT_EITHER\" end; ",
                "y = /* `NOT_A_MACRO */ (/* `NOT_A_MACRO */ (1) +    (3) \"s`NOT_EITHER\" end)",
                " +    (3) \"s`NOT_EITHER\" end;\n"
            )
        );
        let mut offset = 0;
        for byte in out.text().bytes() {
            let at = out.origin(offset).expect("located");
            let source = out
                .source_map()
                .snippet(Span::new(at, BytePos(at.0 + 1)))
                .expect("in a file");
            assert!(
                source.as_bytes()[0] == byte || (byte == b' ' && source == "\\"),
                "{offset}: {byte:?} maps to {source:?}"
            );
            offset += 1;
        }
        assert_eq!(offset, out.text().len());
    }

    #[test]
    fn a_diagnostic_inside_an_expansion_names_the_invocation() {
        let failure = failing(concat!(
            "`define F(a) a + `MISSING\n",
            "first = `F(1);\n",
            "second = `F(`ALSO_MISSING);\n",
        ));
        assert_eq!(kinds(&failure), [Kind::UndefinedMacro; 3]);
        assert_eq!(
            messages(&failure),
            [
                "undefined macro `MISSING, in the text of macro `F",
                "undefined macro `ALSO_MISSING, in an argument of macro `F",
                "undefined macro `MISSING, in the text of macro `F"
            ]
        );
        // What is wrong in the text of the macro is reported where the
        // macro is used. What is wrong in an argument is written in the
        // source text, and is reported where it is written.
        assert_eq!(
            snippets(&failure),
            ["`F(1)", "`ALSO_MISSING", "`F(`ALSO_MISSING)"]
        );
        assert_eq!(places(&failure), [(2, 9), (3, 13), (3, 10)]);

        let failure = failing("`define OUTER `INNER\n`define INNER `INNER\n`OUTER\n");
        assert_eq!(snippets(&failure), ["`OUTER"]);
        assert_eq!(
            failure.to_string(),
            "top.va:3:1: error: macro `INNER expands into itself\n"
        );
    }

    #[test]
    fn an_undefined_macro_is_reported_where_it_stands() {
        let failure = failing("a = `NOPE;\nb = `also_nope;\n");
        assert_eq!(
            kinds(&failure),
            [Kind::UndefinedMacro, Kind::UndefinedMacro]
        );
        assert_eq!(places(&failure), [(1, 5), (2, 5)]);
        assert_eq!(snippets(&failure), ["`NOPE", "`also_nope"]);
        assert_eq!(
            failure.diagnostics().iter().next().map(|d| d.severity),
            Some(Severity::Error)
        );
        assert_eq!(
            failure.to_string(),
            "top.va:1:5: error: undefined macro `NOPE\ntop.va:2:5: error: undefined macro `also_nope\n"
        );
    }

    #[test]
    fn malformed_uses_are_reported() {
        let failure = failing(concat!(
            "`define F(a, b) a\n",
            "x = `F;\n",
            "y = `F 1;\n",
            "z = `F(1);\n",
            "w = `F(1, 2, 3);\n",
            "v = `F(1,\n",
        ));
        assert_eq!(kinds(&failure), [Kind::MalformedMacroUse; 5]);
        assert_eq!(
            messages(&failure),
            [
                "macro `F takes 2 arguments, but is used without any",
                "macro `F takes 2 arguments, but is used without any",
                "macro `F takes 2 arguments, but 1 is given",
                "macro `F takes 2 arguments, but 3 are given",
                "the arguments of macro `F are not closed by a parenthesis"
            ]
        );
        assert_eq!(
            snippets(&failure),
            ["`F", "`F", "`F(1)", "`F(1, 2, 3)", "`F"]
        );
        assert_eq!(places(&failure), [(2, 5), (3, 5), (4, 5), (5, 5), (6, 5)]);
    }

    #[test]
    fn a_macro_with_one_parameter_takes_one_empty_argument() {
        let out = output("`define ONE(a) [a]\nx = `ONE(); y = `ONE( \t\n );\n");
        assert_eq!(out.text(), "\nx = []; y = [];\n");
        let out = output("`define NONE() 1\nx = `NONE();\n");
        assert_eq!(out.text(), "\nx = 1;\n");
        let failure = failing("`define NONE() 1\nx = `NONE(1);\n");
        assert_eq!(
            messages(&failure),
            ["macro `NONE takes 0 arguments, but 1 is given"]
        );
    }

    #[test]
    fn malformed_defines_are_reported_and_define_nothing() {
        let failure = failing(concat!(
            "`define\n",
            "`define 1X 2\n",
            "`define F(a b) 1\n",
            "`define G(a,) 1\n",
            "`define H(a\n",
            "`F\n",
        ));
        assert_eq!(
            kinds(&failure),
            [
                Kind::MalformedDefine,
                Kind::MalformedDefine,
                Kind::MalformedDefine,
                Kind::MalformedDefine,
                Kind::MalformedDefine,
                Kind::UndefinedMacro
            ]
        );
        assert_eq!(
            messages(&failure),
            [
                "`define is not followed by a macro name",
                "`define is not followed by a macro name",
                "the parameter list of macro `F is malformed",
                "the parameter list of macro `G is malformed",
                "the parameter list of macro `H is malformed",
                "undefined macro `F"
            ]
        );
        assert_eq!(
            places(&failure),
            [(1, 1), (2, 1), (3, 10), (4, 10), (5, 10), (6, 1)]
        );
        let spans: Vec<&str> = diags(&failure)
            .iter()
            .map(|diagnostic| {
                failure
                    .source_map()
                    .snippet(diagnostic.span.expect("a span"))
                    .expect("a span")
            })
            .collect();
        assert_eq!(&spans[2..5], ["(a b", "(a,)", "(a"]);
    }

    #[test]
    fn nested_conditionals_select_one_branch() {
        let out = output(concat!(
            "`define B\n",
            "`ifdef A\n",
            "  a\n",
            "`elsif B\n",
            "  `ifdef C\n",
            "    bc\n",
            "  `else\n",
            "    b-not-c\n",
            "  `endif\n",
            "`elsif D\n",
            "  d\n",
            "`else\n",
            "  neither\n",
            "`endif\n",
            "`ifndef B\n",
            "  not-b\n",
            "`else\n",
            "  b\n",
            "`endif\n",
            "`ifdef B `ifdef C c `else inside `endif `endif\n",
        ));
        // Only the white space and the text of the branches taken remain,
        // with the line break that follows each directive that is reached.
        assert_eq!(
            out.text(),
            "\n\n  \n    b-not-c\n  \n\n\n  b\n\n  inside  \n"
        );
        assert_eq!(line_column(&out, "b-not-c"), (8, 5));
        assert_eq!(line_column(&out, "inside"), (20, 27));
    }

    #[test]
    fn an_inactive_branch_expands_nothing_defines_nothing_and_reports_nothing() {
        let out = output(concat!(
            "`define OUTER 1\n",
            "`ifdef UNDEFINED\n",
            "`define HIDDEN 2\n",
            "a = `UNDEFINED_TOO;\n",
            "`include \"nowhere.va\"\n",
            "`define F(\n",
            "`elsif ALSO_UNDEFINED\n",
            "`include \"still-nowhere.va\"\n",
            "`else\n",
            "b = `OUTER; `define SHOWN 3\n",
            "`endif\n",
            "c = `SHOWN;\n",
        ));
        assert_eq!(out.text(), "\n\nb = 1; \n\nc = 3;\n");
        assert_eq!(out.source_map().files().len(), 1);
        // The definition inside the inactive branch was not made.
        let failure = failing(concat!(
            "`ifdef UNDEFINED\n",
            "`define HIDDEN 2\n",
            "`endif\n",
            "c = `HIDDEN;\n",
        ));
        assert_eq!(messages(&failure), ["undefined macro `HIDDEN"]);
    }

    #[test]
    fn a_branch_taken_earlier_leaves_the_later_ones_out_however_they_match() {
        let out = output("`define A\n`ifdef A\none\n`elsif A\none-again\n`else\nother\n`endif\n");
        assert_eq!(out.text(), "\n\none\n\n");
        let out = output("`define A\n`ifdef B\nb\n`elsif A\na\n`else\nother\n`endif\n");
        assert_eq!(out.text(), "\n\na\n\n");
        let out = output("`define A\n`ifndef A\nnot-a\n`else\na\n`endif\n");
        assert_eq!(out.text(), "\n\na\n\n");
    }

    #[test]
    fn unterminated_and_stray_conditionals_are_reported_at_their_directive() {
        let failure = failing("`ifdef A\n`ifndef B\nx\n`endif\ny\n");
        assert_eq!(kinds(&failure), [Kind::UnterminatedConditional]);
        assert_eq!(messages(&failure), ["`ifdef A is never closed by `endif"]);
        assert_eq!(snippets(&failure), ["`ifdef"]);
        assert_eq!(
            failure.to_string(),
            "top.va:1:1: error: `ifdef A is never closed by `endif\n"
        );

        let failure = failing("`else\n`elsif X\n`endif\n`ifdef Y\n`else\n`else\n`elsif Z\n");
        assert_eq!(
            kinds(&failure),
            [
                Kind::UnbalancedConditional,
                Kind::UnbalancedConditional,
                Kind::UnbalancedConditional,
                Kind::UnbalancedConditional,
                Kind::UnbalancedConditional,
                Kind::UnterminatedConditional
            ]
        );
        assert_eq!(
            messages(&failure),
            [
                "`else follows no `ifdef or `ifndef",
                "`elsif follows no `ifdef or `ifndef",
                "`endif closes no `ifdef or `ifndef",
                "a second `else follows the `else of `ifdef Y",
                "`elsif follows the `else of `ifdef Y",
                "`ifdef Y is never closed by `endif"
            ]
        );
        assert_eq!(
            places(&failure),
            [(1, 1), (2, 1), (3, 1), (6, 1), (7, 1), (4, 1)]
        );
    }

    #[test]
    fn a_conditional_without_a_macro_name_is_reported_and_still_nests() {
        let failure = failing(concat!(
            "`ifdef\n",
            "hidden\n",
            "`else\n",
            "shown\n",
            "`endif\n",
            "`ifndef 1X\n",
            "more\n",
            "`elsif\n",
            "x\n",
            "`endif\n",
        ));
        // Each one is reported once, and nothing else is: the branches
        // are still told apart and the conditionals are still closed.
        assert_eq!(kinds(&failure), [Kind::MalformedDirective; 3]);
        assert_eq!(
            messages(&failure),
            [
                "`ifdef is not followed by a macro name",
                "`ifndef is not followed by a macro name",
                "`elsif is not followed by a macro name"
            ]
        );
        assert_eq!(snippets(&failure), ["`ifdef", "`ifndef", "`elsif"]);
        let failure = failing("`undef\n");
        assert_eq!(
            messages(&failure),
            ["`undef is not followed by a macro name"]
        );
    }

    #[test]
    fn a_conditional_can_be_opened_in_one_file_and_closed_in_another() {
        let temp = Scratch::new("cond-files");
        temp.write("open.va", "`ifdef USE_FAST\n");
        for (defined, expected) in [("`define USE_FAST\n", "fast"), ("", "slow")] {
            let top = temp.write(
                "top.va",
                &format!("{defined}`include \"open.va\"\nfast\n`else\nslow\n`endif\n"),
            );
            let out = preprocess(&top, &Options::default()).expect("balanced");
            assert_eq!(out.text().trim(), expected);
        }
        let top = temp.write("top.va", "`include \"open.va\"\n");
        let failure = preprocess(&top, &Options::default()).expect_err("unclosed");
        assert_eq!(kinds(&failure), [Kind::UnterminatedConditional]);
        assert_eq!(
            failure.to_string(),
            format!(
                "{}:1:1: error: `ifdef USE_FAST is never closed by `endif\n  included from {}:1:1\n",
                shown(&temp.path().join("open.va")),
                shown(&top)
            )
        );
    }

    #[test]
    fn an_included_file_can_close_its_callers_conditional() {
        let temp = Scratch::new("cond-closed-in-header");
        temp.write("close.va", "selected\n`else\nskipped\n`endif\n");
        let top = temp.write("top.va", "`ifndef DISABLED\n`include \"close.va\"\nafter\n");
        let out = preprocess(&top, &Options::default()).expect("balanced");
        assert_eq!(words(&out), ["selected", "after"]);
    }

    #[test]
    fn definitions_are_shared_across_included_files() {
        let temp = Scratch::new("shared");
        temp.write(
            "head.va",
            "`ifndef HEAD_VA\n`define HEAD_VA\n`define FROM_HEAD 7\n`endif\n",
        );
        temp.write("uses.va", "u = `FROM_HEAD;\n`define FROM_USES 8\n");
        let top = temp.write(
            "top.va",
            "`include \"head.va\"\n`include \"uses.va\"\nt = `FROM_USES; `FROM_HEAD;\n`include \"head.va\"\n",
        );
        let out = preprocess(&top, &Options::default()).expect("no diagnostic");
        assert_eq!(out.text(), "\n\n\n\n\nu = 7;\n\n\nt = 8; 7;\n\n\n");
        let names: Vec<&str> = out
            .source_map()
            .files()
            .iter()
            .map(|file| file.name())
            .collect();
        assert_eq!(
            names,
            [
                shown(&top).as_str(),
                shown(&temp.path().join("head.va")).as_str(),
                shown(&temp.path().join("uses.va")).as_str(),
                shown(&temp.path().join("head.va")).as_str(),
            ]
        );
        // The 7 is located in the header, the 8 in the file that defines it.
        let seven = out.text().find("7;").expect("the seven");
        assert_eq!(
            place(&out, seven),
            (shown(&temp.path().join("head.va")), 3, 19)
        );
        let eight = out.text().find("8;").expect("the eight");
        assert_eq!(
            place(&out, eight),
            (shown(&temp.path().join("uses.va")), 2, 19)
        );
    }

    #[test]
    fn a_guarded_self_inclusion_succeeds_and_an_unguarded_one_is_a_cycle() {
        let temp = Scratch::new("guards");
        temp.write(
            "guarded.va",
            "// before the guard\n`ifndef GUARDED_VA\n`define GUARDED_VA\n`include \"guarded.va\"\ninside\n`endif\n// after the guard\n",
        );
        let top = temp.write("top.va", "`include \"guarded.va\"\n");
        let out = preprocess(&top, &Options::default()).expect("no diagnostic");
        // The second inclusion adds the comment before the guard and the
        // line break after the `endif, and nothing that the guard covers.
        assert_eq!(
            out.text(),
            "// before the guard\n\n\n// before the guard\n\n// after the guard\n\ninside\n\n// after the guard\n\n"
        );
        assert_eq!(out.source_map().files().len(), 3);
        assert_eq!(out.text().matches("inside").count(), 1);
        let inside = out.text().find("inside").expect("inside");
        assert_eq!(
            place(&out, inside),
            (shown(&temp.path().join("guarded.va")), 5, 1)
        );

        temp.write("a.va", "`include \"b.va\"\n");
        temp.write("b.va", "`include \"a.va\"\n");
        let failure =
            preprocess(&temp.path().join("a.va"), &Options::default()).expect_err("a cycle");
        assert_eq!(kinds(&failure), [Kind::IncludeCycle]);
        let (a, b) = (
            shown(&temp.path().join("a.va")),
            shown(&temp.path().join("b.va")),
        );
        assert_eq!(
            failure.to_string(),
            format!(
                "{b}:1:1: error: cyclic include of \"a.va\": the file is already being included ({a} -> {b} -> {a})\n  included from {a}:1:1\n"
            )
        );

        temp.write("unguarded.va", "`include \"unguarded.va\"\n");
        let failure = preprocess(&temp.path().join("unguarded.va"), &Options::default())
            .expect_err("a cycle");
        assert_eq!(kinds(&failure), [Kind::IncludeCycle]);
        assert_eq!(snippets(&failure), ["`include \"unguarded.va\""]);

        // A guard that is not engaged yet is no protection.
        temp.write(
            "later.va",
            "`ifndef LATER\n`include \"later.va\"\n`define LATER\n`endif\n",
        );
        let failure =
            preprocess(&temp.path().join("later.va"), &Options::default()).expect_err("a cycle");
        assert_eq!(kinds(&failure), [Kind::IncludeCycle]);
        assert_eq!(places(&failure), [(2, 1)]);

        // The include outside the guard remains active.
        temp.write(
            "early.va",
            "`ifndef EARLY\n`define EARLY\n`endif\n`include \"early.va\"\n",
        );
        let failure =
            preprocess(&temp.path().join("early.va"), &Options::default()).expect_err("a cycle");
        assert_eq!(kinds(&failure), [Kind::IncludeCycle]);
    }

    #[test]
    fn reentry_uses_the_current_macros_and_the_reloaded_source() {
        let temp = Scratch::new("reentry");
        let header = temp.write(
            "model.va",
            concat!(
                "`define PREFIX 1\n",
                "`ifndef MODEL_SEEN\n",
                "`define MODEL_SEEN\n",
                "`include \"model.va\"\n",
                "inside\n",
                "`endif\n",
                "`define SUFFIX 2\n",
                "`SUFFIX\n",
            ),
        );
        let out = preprocess(&header, &Options::default()).unwrap();
        assert_eq!(out.text().matches("inside").count(), 1);
        assert_eq!(out.text().matches('2').count(), 2);
        assert_eq!(out.source_map().files().len(), 2);

        // Only the second file guards its include. The first file is
        // entered twice, and its include of the second file is still active.
        let first = temp.write("first.va", "`include \"second.va\"\nfirst\n");
        temp.write(
            "second.va",
            "`ifndef SEEN\n`define SEEN\n`include \"first.va\"\n`endif\nsecond\n",
        );
        let out = preprocess(&first, &Options::default()).unwrap();
        assert_eq!(out.text().matches("first").count(), 2);
        assert_eq!(out.text().matches("second").count(), 2);

        let disk = temp.write("disk.va", "plain text\n");
        let out = preprocess_source(&shown(&disk), "`include \"disk.va\"\n", &Options::default())
            .unwrap();
        assert_eq!(out.text(), "plain text\n\n");
    }

    #[test]
    fn the_bundled_headers_included_twice_yield_their_definitions_once() {
        let text = concat!(
            "`define VOLTAGE_ABSTOL 1e-7\n",
            "`include \"disciplines.vams\"\n",
            "`include \"disciplines.vams\"\n",
            "`include \"constants.vams\"\n",
            "`include \"constants.vams\"\n",
            "k = `P_K; pi = `M_PI;\n",
            "model_abstol = `VOLTAGE_ABSTOL;\n",
        );
        let out = output(text);
        let files: Vec<&str> = out
            .source_map()
            .files()
            .iter()
            .map(|file| file.name())
            .collect();
        assert_eq!(files.len(), 5);
        assert_eq!(
            &files[1..],
            [
                "<builtin>/disciplines.vams",
                "<builtin>/disciplines.vams",
                "<builtin>/constants.vams",
                "<builtin>/constants.vams"
            ]
        );
        // The declarations of disciplines.vams reach the output once, from
        // its first inclusion; the second adds the comment before its guard
        // and nothing else. The constants are defined once and expand.
        assert_eq!(out.text().matches("discipline electrical;").count(), 1);
        assert_eq!(out.text().matches("abstol = 1e-6;").count(), 0);
        assert_eq!(out.text().matches(" abstol = 1e-7;").count(), 1);
        assert_eq!(out.text().matches("model_abstol = 1e-7;").count(), 1);
        assert_eq!(out.text().matches("abstol = 1e-12;").count(), 1);
        assert!(!out.text().contains('`'), "{}", out.text());
        assert!(out
            .text()
            .trim_end()
            .ends_with("k = 1.380649e-23; pi = 3.1415926535897932385;\nmodel_abstol = 1e-7;"));
        // The override in the header is the text the model wrote; the
        // comment of the header, in each copy of the header.
        let abstol = out.text().find("abstol = 1e-7;").expect("the override") + "abstol = ".len();
        assert_eq!(place(&out, abstol), ("top.va".to_owned(), 1, 24));
        let comment = out
            .text()
            .find("To replace a default abstol")
            .expect("the comment");
        let first = out.locate(comment).expect("located");
        let again = out.text()[comment + 1..]
            .find("To replace a default abstol")
            .expect("twice")
            + comment
            + 1;
        let second = out.locate(again).expect("located");
        assert_eq!((first.line, first.column), (25, 4));
        assert_eq!((second.line, second.column), (25, 4));
        assert_ne!(first.file, second.file);
        let k = out.text().find("k = 1.380649e-23").expect("k") + 4;
        assert_eq!(
            place(&out, k),
            ("<builtin>/constants.vams".to_owned(), 58, 13)
        );
    }

    #[test]
    fn an_include_file_name_a_macro_supplies_is_expanded() {
        let temp = Scratch::new("macro-include");
        temp.write("leaf.va", "// leaf\n");
        let top = temp.write(
            "top.va",
            "`define HEADER \"leaf.va\"\n`define WRAP(h) h\n`include `HEADER\n`include `WRAP(\"leaf.va\")\n`include \"leaf.va\"\n",
        );
        let out = preprocess(&top, &Options::default()).expect("no diagnostic");
        assert_eq!(out.text(), "\n\n// leaf\n\n// leaf\n\n// leaf\n\n");
        assert_eq!(out.source_map().files().len(), 4);
        assert_eq!(
            place(&out, out.text().find("// leaf").unwrap()),
            (shown(&temp.path().join("leaf.va")), 1, 1)
        );

        let failure = failing("`define BAD nowhere\n`include `BAD\n`include `UNDEFINED\n");
        assert_eq!(
            kinds(&failure),
            [Kind::MalformedInclude, Kind::UndefinedMacro]
        );
        assert_eq!(
            messages(&failure),
            [
                "`include is not followed by a quoted file name",
                "undefined macro `UNDEFINED"
            ]
        );
        // The operand that a macro supplies is source text: the macro is
        // reported where it stands.
        assert_eq!(snippets(&failure), ["`include `BAD", "`UNDEFINED"]);
    }

    #[test]
    fn macro_include_preserves_the_source_after_the_filename() {
        let temp = Scratch::new("include-tail");
        temp.write("leaf.va", "leaf");
        let top = temp.write(
            "top.va",
            concat!(
                "`define HEADER \"leaf.va\"\n",
                "`define WRAP(h) h\n",
                "`include `HEADER  \t\n",
                "`include `WRAP(`HEADER) // note \"quoted\"\n",
                "`include `HEADER /* multi\nline */\n",
                "`define ANNOTATED `HEADER /* from definition */\n",
                "`include `ANNOTATED\n",
            ),
        );
        let out = preprocess(&top, &Options::default()).unwrap();
        assert_eq!(
            out.text(),
            concat!(
                "\n\nleaf  \t\n",
                "leaf // note \"quoted\"\n",
                "leaf /* multi\nline */\n",
                "\nleaf /* from definition */\n",
            )
        );
        let offset = out.text().find("// note").unwrap();
        assert_eq!(place(&out, offset), (shown(&top), 4, 25));
        let offset = out.text().find("/* from definition */").unwrap();
        assert_eq!(place(&out, offset), (shown(&top), 7, 27));
    }

    #[test]
    fn a_macro_can_supply_an_include_directive() {
        let temp = Scratch::new("macro-include-directive");
        temp.write("leaf.va", "// leaf\n");
        let top = temp.write("top.va", "`define LEAF `include \"leaf.va\"\n`LEAF\n");
        let out = preprocess(&top, &Options::default()).expect("no diagnostic");
        assert_eq!(out.text(), "\n// leaf\n\n");
        assert_eq!(out.source_map().files().len(), 2);
    }

    #[test]
    fn directives_the_pass_does_not_read_stay_in_the_text_and_are_no_macros() {
        let out = output(concat!(
            "`timescale 1ns/1ps\n",
            "`resetall\n",
            "`default_discipline electrical\n",
            "module m; endmodule\n",
            "`line 5 \"x.va\" 0\n",
        ));
        assert_eq!(
            out.text(),
            "`timescale 1ns/1ps\n`resetall\n`default_discipline electrical\nmodule m; endmodule\n`line 5 \"x.va\" 0\n"
        );
        let failure = failing("`ifdef `timescale\n`endif\n");
        assert_eq!(kinds(&failure), [Kind::MalformedDirective]);
    }

    #[test]
    fn compact_modeling_is_predefined_and_undef_cannot_disable_it() {
        let out = output(concat!(
            "`ifdef __VAMS_COMPACT_MODELING__\ncompact\n`else\ngeneric\n`endif\n",
            "`undef __VAMS_COMPACT_MODELING__\n",
            "`ifndef __VAMS_COMPACT_MODELING__\ngeneric\n",
            "`elsif __VAMS_COMPACT_MODELING__\ncompact\n`endif\n",
        ));
        assert_eq!(words(&out), ["compact", "compact"]);
    }

    #[test]
    fn vams_is_predefined_and_undef_cannot_disable_it() {
        let out = output(concat!(
            "`ifdef __VAMS_ENABLE__\nanalog\n`else\ndigital\n`endif\n",
            "`undef __VAMS_ENABLE__\n",
            "`ifndef __VAMS_ENABLE__\ndigital\n`elsif __VAMS_ENABLE__\nanalog\n`endif\n",
            "`default_nettype none\n`__FILE__ `__LINE__\n",
        ));
        assert_eq!(out.text().matches("analog").count(), 2);
        assert!(!out.text().contains("digital"));
        assert!(out
            .text()
            .ends_with("`default_nettype none\n`__FILE__ `__LINE__\n"));
    }

    #[test]
    fn a_define_or_undef_produced_by_an_expansion_takes_effect_in_the_file() {
        let out = output(concat!(
            "`define SET `define FEATURE 1\n",
            "`SET\n",
            "`ifdef FEATURE\non\n`else\noff\n`endif\n",
            "`define ID(x) x\n",
            "`ID(`undef FEATURE)\n",
            "`ifdef FEATURE\non\n`else\noff\n`endif\n",
        ));
        let words: Vec<_> = out.text().split_whitespace().collect();
        assert_eq!(words, ["on", "off"]);
    }

    #[test]
    fn a_conditional_produced_by_an_expansion_is_closed_by_the_file() {
        for (defined, expected) in [("`define FEATURE\n", "a"), ("", "b")] {
            let out = output(&format!(
                "{defined}`define BEGIN `ifdef FEATURE\n`BEGIN\na\n`else\nb\n`endif\n"
            ));
            assert_eq!(out.text().trim(), expected);
        }
        let out = output(concat!(
            "`define IF(name) `ifdef name\n",
            "`define ON\n",
            "`IF(ON) a `endif `IF(OFF) b `endif\n",
        ));
        assert_eq!(out.text().split_whitespace().collect::<Vec<_>>(), ["a"]);
        let failure = failing("`define C `ifdef Y\nb = `C;\n");
        assert_eq!(kinds(&failure), [Kind::UnterminatedConditional]);
        assert_eq!(snippets(&failure), ["`C"]);
    }

    fn words(out: &Preprocessed) -> Vec<&str> {
        out.text().split_whitespace().collect()
    }

    #[test]
    fn a_forwarded_argument_names_the_macro_of_a_conditional_and_of_undef() {
        let out = output(concat!(
            "`define USE_FAST\n",
            "`define IF_ENABLED(key) `ifdef key\n",
            "`define WRAP(option) `IF_ENABLED(option)\n",
            "`WRAP(USE_FAST)\nfast\n`else\nslow\n`endif\n",
        ));
        assert_eq!(words(&out), ["fast"]);
        // The rest of the argument is scanned once the directive has applied.
        let out = output(concat!(
            "`define USE_FAST\n",
            "`define IF_ENABLED(key) `ifdef key\n",
            "`IF_ENABLED(USE_FAST 2 +) 5 `endif\n",
        ));
        assert_eq!(words(&out), ["2", "+", "5"]);
        let out = output(concat!(
            "`define FLAG\n",
            "`define DROP(key) `undef key\n",
            "`define WRAP(option) `DROP(option)\n",
            "`WRAP(FLAG)\n`ifdef FLAG\nkept\n`else\ngone\n`endif\n",
        ));
        assert_eq!(words(&out), ["gone"]);
    }

    #[test]
    fn a_produced_define_takes_the_formals_of_its_macro() {
        let out = output("`define SET_GAIN(v) `define GAIN v\n`SET_GAIN(7)\ngain = `GAIN;\n");
        assert_eq!(words(&out), ["gain", "=", "7;"]);
        // The substituted formal binds the produced macro's argument.
        let out = output(concat!(
            "`define MK(v, w) `define F(v) v + w\n",
            "`MK(x, 2)\n",
            "`F(3)\n",
        ));
        assert_eq!(words(&out), ["3", "+", "2"]);
        let failure = failing("`define MK(v) `define F(v) v\n`MK(1)\n");
        assert_eq!(kinds(&failure), [Kind::MalformedDefine]);
        assert_eq!(snippets(&failure), ["`MK(1)"]);
        let out = output("`define SET(n) `define n 4\n`SET(N)\n`N\n");
        assert_eq!(words(&out), ["4"]);
    }

    #[test]
    fn a_generated_definition_resolves_forwarded_formals_and_defers_macro_calls() {
        let out = output(concat!(
            "`define CREATE(name, value) `define F(x) value + `name\n",
            "`define FORWARD(n) `CREATE(OFFSET, x + n)\n",
            "`FORWARD(2)\n",
            "`define OFFSET 5\n",
            "`F(7)\n",
        ));
        assert_eq!(words(&out), ["7", "+", "2", "+", "5"]);
        assert_eq!(line_column(&out, "7"), (5, 4));
        assert_eq!(line_column(&out, "2"), (3, 10));
        assert_eq!(line_column(&out, "5"), (4, 16));
    }

    #[test]
    fn assembled_definitions_obey_the_byte_limit() {
        let failure = preprocess_source(
            "top.va",
            "`define MAKE(value) `define F value value\n`MAKE(1234567890)\n",
            &Options {
                max_output_bytes: 16,
                ..Options::default()
            },
        )
        .expect_err("substituted body exceeds the limit");
        assert_eq!(kinds(&failure), [Kind::OutputTooLarge]);
        assert_eq!(snippets(&failure), ["`MAKE(1234567890)"]);
    }

    #[test]
    fn arguments_change_branch_activity_without_running_disabled_macros_or_includes() {
        let out = output(concat!(
            "`define PICK(hidden, fallback) `ifdef UNSET hidden fallback `endif tail\n",
            "`PICK(`include \"missing.vh\" `MISSING, `else kept)\n",
            "`define PAIR(open, close) open suppressed close shown\n",
            "`PAIR(`ifdef UNSET, `endif)\n",
        ));
        assert_eq!(words(&out), ["kept", "tail", "shown"]);
        assert_eq!(out.source_map().files().len(), 1);
    }

    #[test]
    fn forwarded_escaped_names_resolve_in_the_callers_scope() {
        let out = output(concat!(
            "`define \\FAST.x 12\n`define \\\\FAST 13\n",
            "`define READ(n) `n\n`define WRAP(k) `READ(\\k )\n",
            "`define SUFFIX(k) `WRAP(k.x)\n`define PROXY(k) `WRAP(\\k )\n",
            "`define USE(k) `\\k\n",
            "`WRAP(FAST.x) `SUFFIX(FAST) `PROXY(FAST) `USE(FAST.x)\n",
        ));
        assert_eq!(words(&out), ["12", "12", "13", "12"]);
        // An escaped spelling that resolves to a directive name still denotes a macro.
        let failure = failing("`define READ(n) `n\n`define WRAP(k) `READ(\\k )\n`WRAP(else)\n");
        assert_eq!(kinds(&failure), [Kind::UndefinedMacro]);
    }

    #[test]
    fn directive_operands_continue_after_the_argument_that_supplies_the_keyword() {
        let temp = Scratch::new("stream-operands");
        temp.write("value.vh", "included\n");
        let top = temp.write(
            "model.va",
            concat!(
                "`define CONTROL(op,name) op name\n",
                "`define FAST\n",
                "`CONTROL(`ifdef, FAST)\nyes\n`endif\n",
                "`CONTROL(`ifndef, FAST)\nwrong\n`endif\n",
                "`define CHOOSE(op,flag) `ifdef MISSING wrong op flag yes `endif\n",
                "`CHOOSE(`elsif, FAST)\n",
                "`CONTROL(`include, \"value.vh\")\n",
                "`CONTROL(`undef, FAST)\n`ifdef FAST\nwrong\n`endif\n",
                "`CONTROL(`define GAIN, 7)\n`GAIN\n",
            ),
        );
        let out = preprocess(&top, &Options::default()).unwrap();
        assert_eq!(words(&out), ["yes", "yes", "included", "7"]);
        let loc = out.locate(out.text().find('7').unwrap()).unwrap();
        assert_eq!((loc.line, loc.column), (16, 24));
    }

    #[test]
    fn directive_operands_respect_logical_line_boundaries() {
        let out = output("`define ON\n`ifdef\x0cON\nyes\n`endif\n");
        assert_eq!(words(&out), ["yes"]);
        for (directive, next, kind) in [
            ("ifdef", "NEXT\n`endif", Kind::MalformedDirective),
            ("undef", "NEXT", Kind::MalformedDirective),
            ("include", "\"missing.vh\"", Kind::MalformedInclude),
            ("define", "NEXT 1", Kind::MalformedDefine),
        ] {
            for newline in ["\n", "\r\n"] {
                let source = format!("`define OP(x) x\n`OP(`{directive}){newline}{next}\n");
                assert_eq!(kinds(&failing(&source)), [kind], "{source}");
            }
        }
        let out = output(concat!(
            "`define CONTROL(op,arg) op arg\n",
            "`CONTROL(`define, GAIN 7\ntail)\n`GAIN\n",
            "`CONTROL(`define, NEXT) 8\n`NEXT\n",
        ));
        assert_eq!(words(&out), ["tail", "7", "8"]);
    }

    #[test]
    fn reserved_macro_names_are_diagnosed_at_their_spelling() {
        for name in [
            "ifdef",
            "include",
            "define",
            "undef",
            "timescale",
            "__VAMS_ENABLE__",
            "__VAMS_COMPACT_MODELING__",
        ] {
            for source in [
                format!("`define {name} 7\n"),
                format!("`define MAKE(n) `define n 7\n`MAKE({name})\n"),
            ] {
                let failure = failing(&source);
                assert_eq!(kinds(&failure), [Kind::MalformedDefine]);
                assert_eq!(snippets(&failure), [name]);
            }
        }
        let failure = failing(concat!(
            "`define __VAMS_COMPACT_MODELING__ 1\n",
            "`ifdef __VAMS_COMPACT_MODELING__\n`MISSING\n`endif\n",
        ));
        // The refused definition leaves the predefined macro in place.
        assert_eq!(
            kinds(&failure),
            [Kind::MalformedDefine, Kind::UndefinedMacro]
        );
    }

    #[test]
    fn binding_visits_share_the_macro_expansion_limit() {
        for (source, steps) in [
            ("`define SKIP(x) `ifdef ABSENT x x `endif\n`SKIP(7)", 3),
            (
                "`define READ(n) `n\n`define FLAG yes\n`define WRAP(k) `READ(k)\n`WRAP(FLAG)",
                5,
            ),
            ("`define MAKE(x) `define GAIN x x\n`MAKE(7)", 3),
        ] {
            for max_expansions in 0..=steps {
                let result = preprocess_source(
                    "budget.va",
                    source,
                    &Options {
                        max_expansions,
                        ..Options::default()
                    },
                );
                if max_expansions < steps {
                    assert_eq!(kinds(&result.unwrap_err()), [Kind::ExpansionsExceeded]);
                } else {
                    result.unwrap();
                }
            }
        }
    }

    #[test]
    fn a_directive_name_supplied_by_an_argument_takes_effect() {
        let code = "`define CODE(op, key) `op key\n";
        let out = output(&format!(
            "{code}`define USE_FAST\n`CODE(ifdef, USE_FAST)\nfast\n`else\nslow\n`endif\n"
        ));
        assert_eq!(words(&out), ["fast"]);
        let out = output(&format!(
            "{code}`define X\n`CODE(undef, X)\n`ifdef X a `else b `endif\n"
        ));
        assert_eq!(words(&out), ["b"]);
        let out = output("`define CODE(op) `op N 5\n`CODE(define)\n`N\n");
        assert_eq!(words(&out), ["5"]);
        // An `endif is followed in a branch that a macro body leaves out.
        let out = output(concat!(
            "`define SKIP(begin, end) `begin NEVER hidden `end shown\n",
            "`SKIP(ifdef, endif)\n",
        ));
        assert_eq!(words(&out), ["shown"]);
    }

    #[test]
    fn a_definition_reads_past_an_escaped_name_that_looks_like_a_comment() {
        let out = output("`define \\gain/*fast 7\nmodule m; g = `\\gain/*fast ; endmodule\n");
        assert_eq!(
            words(&out),
            ["module", "m;", "g", "=", "7", ";", "endmodule"]
        );
    }

    #[test]
    fn an_include_operand_takes_the_arguments_of_the_caller() {
        let temp = Scratch::new("include-alias");
        temp.write("values.vh", "loaded\n");
        let top = temp.write(
            "top.va",
            "`define ID(x) x\n`define FILE(x) x\n`include `ID(`FILE)(\"values.vh\") // c\nafter\n",
        );
        let out = preprocess(&top, &Options::default()).expect("loads");
        assert_eq!(words(&out), ["loaded", "//", "c", "after"]);
    }

    #[test]
    fn a_comment_only_expansion_can_precede_the_include_filename() {
        let temp = Scratch::new("include-comment-expansion");
        temp.write("values.vh", "loaded\n");
        let top = temp.write(
            "top.va",
            "`define COMMENT /* \"ignored.vh\" */\n`include `COMMENT \"values.vh\"\n",
        );
        let out = preprocess(&top, &Options::default()).expect("loads");
        assert_eq!(words(&out), ["loaded"]);
    }

    #[test]
    fn a_formal_set_apart_from_the_base_of_a_number_is_substituted() {
        let out = output("`define NIBBLE(A) 4'h A\ngain = `NIBBLE(3);\n");
        assert_eq!(out.text(), "\ngain = 4'h 3;\n");
        let out = output("`define NIBBLE(A) 4'hA\ngain = `NIBBLE(3);\n");
        assert_eq!(out.text(), "\ngain = 4'hA;\n");
    }

    #[test]
    fn a_line_comment_that_ends_in_a_backslash_continues_the_definition() {
        for newline in ["\n", "\r\n"] {
            let out = output(&format!(
                "`define LAYER(x) x // nominal \\{newline} + 2{newline}gain = `LAYER(3);{newline}"
            ));
            let words: Vec<_> = out.text().split_whitespace().collect();
            assert_eq!(words, ["gain", "=", "3", "+", "2;"]);
        }
        let out = output("`define N // only \\\n // notes \\\n 5\n`N;\n");
        assert_eq!(out.text(), "\n5;\n");
    }

    #[test]
    fn a_macro_name_can_be_an_escaped_identifier() {
        let out = output("`define \\gain.nom 2\nr = `\\gain.nom +1;\n");
        assert_eq!(out.text(), "\nr = 2 +1;\n");
        // The backslash is not part of the name, and an escaped name is
        // never a directive.
        let out = output(concat!(
            "`define \\N 2\n`ifdef \\N\n`N `\\N \n`endif\n",
            "`undef \\N\n`ifdef N\nno\n`endif\n",
        ));
        assert_eq!(
            out.text().split_whitespace().collect::<Vec<_>>(),
            ["2", "2"]
        );
        for source in ["`\\missing.one ;\n", "`\\include \"x\"\n"] {
            assert_eq!(kinds(&failing(source)), [Kind::UndefinedMacro], "{source}");
        }
    }

    #[test]
    fn the_arguments_of_a_file_name_macro_can_span_lines() {
        let dir = Scratch::new("include-lines");
        dir.write("header.vh", "`define GAIN 7\n");
        let root = dir.write(
            "top.va",
            "`define FILE(x) x\n`include `FILE(\n\"header.vh\"\n)\ngain = `GAIN;\n",
        );
        let out = preprocess(&root, &Options::default()).expect("preprocesses");
        assert!(out.text().ends_with("gain = 7;\n"), "{:?}", out.text());
    }

    #[test]
    fn the_include_chain_names_the_use_that_produced_an_include() {
        let dir = Scratch::new("include-use");
        dir.write("defs.vh", "`define IMPORT `include \"gain.vh\"\n");
        dir.write("gain.vh", "`MISSING\n");
        let root = dir.write("top.va", "`include \"defs.vh\"\n\n`IMPORT\n");
        let failure = preprocess(&root, &Options::default()).expect_err("fails");
        let shown = failure.to_string();
        assert!(shown.contains("top.va:3:1"), "{shown}");
        assert!(!shown.contains("defs.vh:1"), "{shown}");
    }

    #[test]
    fn a_directive_inside_a_comment_string_or_escaped_identifier_is_not_one() {
        let out = output(concat!(
            "`define X 1\n",
            "// `define X 2\n",
            "/* `define Y 2 */ `define Z 3\n",
            "s = \"`define Z 4\";\n",
            "\\`define Z 5\n",
            "`\" `define Z 6 `\"\n",
            "a = `X`Z;\n",
        ));
        assert_eq!(
            out.text(),
            "\n// `define X 2\n/* `define Y 2 */ \ns = \"`define Z 4\";\n\\`define Z 5\n`\" `define Z 6 `\"\na = 13;\n"
        );
    }

    #[test]
    fn a_macro_defined_in_an_included_file_is_located_there() {
        let temp = Scratch::new("located-macro");
        let header = temp.write("sub/head.va", "// header\n`define ANSWER 42\n");
        let top = temp.write("top.va", "`include \"sub/head.va\"\nx = `ANSWER;\n");
        let out = preprocess(&top, &Options::default()).expect("no diagnostic");
        assert_eq!(out.text(), "// header\n\n\nx = 42;\n");
        assert_eq!(
            place(&out, out.text().find("42").unwrap()),
            (shown(&header), 2, 16)
        );
        assert_eq!(place(&out, 0), (shown(&header), 1, 1));
        assert_eq!(place(&out, 10), (shown(&header), 2, 18));
        assert_eq!(place(&out, 11), (shown(&top), 1, 23));
        assert_eq!(line_column(&out, "x ="), (2, 1));
        assert_eq!(line_column(&out, ";"), (2, 12));
    }

    #[test]
    fn the_root_file_is_reported_once_it_is_not_read() {
        let missing = Path::new("no-such-root.va");
        let failure = preprocess(missing, &Options::default()).expect_err("no root");
        assert_eq!(
            failure.to_string(),
            "error: cannot read \"no-such-root.va\": No such file or directory (os error 2)\n"
        );
    }

    #[test]
    fn arbitrary_text_neither_panics_nor_yields_an_unlocated_byte_or_an_unspanned_diagnostic() {
        // Fragments of directives, macro uses and arguments, put together at
        // random: defines cut off, conditionals left open or stray, uses
        // without their arguments, and text cut off in the middle.
        let fragments = [
            "`define A 1",
            "`define B(a) a + \\",
            "`define C \"x",
            "`define D(",
            "`define E(a",
            "`define F `F",
            "`ifdef X",
            "`ifdef",
            "`ifndef Y",
            "`elsif Z",
            "`else",
            "`endif",
            "`undef A",
            "`undef",
            "`include \"x.va\"",
            "`include \"\"",
            "`include `A",
            "`include \"self.va\"",
            "`A",
            "`B(1, 2)",
            "`B(",
            "`B(`A)",
            "`B(\"a)b\", /* c */ 2)",
            "`F",
            "``FOO",
            "`1",
            "`timescale",
            "`\"a `A` macro `\"",
            "/*",
            "*/",
            "//",
            "\"",
            "\\",
            "\\`A escaped",
            "é",
            "中",
            "\r\n",
            "\n",
            " ",
            "x = 1;",
            "a/*b*/c",
        ];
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
                max_include_depth: (sequence.next() % 3) as usize,
                max_diagnostics: (sequence.next() % 5) as usize,
                max_output_bytes: 64 + 8 * (sequence.next() % 64) as usize,
                max_expansions: (sequence.next() % 64) as usize,
                ..Options::default()
            };
            match preprocess_source("top.va", &text, &options) {
                Ok(out) => {
                    assert!(out.text().len() <= options.max_output_bytes);
                    assert!(out.locate(out.text().len()).is_some());
                    assert_eq!(out.locate(out.text().len() + 1), None);
                    for offset in 0..out.text().len() + 2 {
                        let _ = out.span_of(0..offset);
                    }
                    // Every character is the character of the byte it is
                    // located at, except the one space that stands for a
                    // line continuation, which is located at its backslash.
                    let map = out.source_map();
                    let mut offset = 0;
                    for character in out.text().chars() {
                        let at = out.origin(offset).expect("located");
                        let width = character.len_utf8();
                        let source = map.snippet(Span::new(at, BytePos(at.0 + width)));
                        let continuation = character == ' '
                            && map.snippet(Span::new(at, BytePos(at.0 + 1))) == Some("\\");
                        assert!(
                            source == Some(character.to_string().as_str()) || continuation,
                            "{text:?}: {offset}: {character:?} is {source:?}"
                        );
                        offset += width;
                    }
                    for file in out.source_map().files() {
                        assert!(out.source_map().snippet(file.span()) == Some(file.text()));
                    }
                    clean += 1;
                }
                Err(pass) => {
                    let diagnostics = pass.diagnostics();
                    assert!(diagnostics.len() <= options.max_diagnostics);
                    assert!(diagnostics.has_errors());
                    for diagnostic in diagnostics.iter() {
                        let span = diagnostic.span.expect("a span");
                        assert!(pass.source_map().snippet(span).is_some(), "{text:?}");
                    }
                    assert!(pass.to_string().contains("error:"));
                    failed += 1;
                }
            }
        }
        assert!(
            clean > 1000 && failed > 1000,
            "{clean} clean, {failed} failed"
        );
    }

    /// A deterministic pseudo-random sequence.
    struct Sequence(u64);

    impl Sequence {
        fn next(&mut self) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            self.0 >> 11
        }
    }
}
