//! Directive-level scanning.
//!
//! [`scan`] splits the text of one file into runs of ordinary source and the
//! compiler directives between them. A directive is a grave accent followed by
//! an identifier (Accellera Verilog-AMS LRM, 2.8.4). A grave accent inside a
//! comment (2.4), a string literal (2.7) or an escaped identifier (2.8.1) is
//! ordinary source. The text a `define directive covers is consumed whole, so
//! nothing in it is scanned as a directive.
//!
//! A string literal is either a double-quoted string that stays on one line
//! (2.7) or a `" string, which the grave accent and a double quote open and
//! which may span lines. Both are left alone whole.
//!
//! The directive pass walks a file through these items again for each piece
//! of text it expands, so the functions that tell code from comments, strings
//! and escaped identifiers are shared here: [`non_code_at`] is the one test.

use super::source::{BytePos, Span};

/// One run of a file's text, as [`scan`] splits it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item<'a> {
    /// Source that holds no directive: code, white space, comments and
    /// string literals.
    Text {
        /// The run's range.
        span: Span,
    },
    /// A compiler directive.
    Directive(Directive<'a>),
}

impl Item<'_> {
    pub(super) fn span(&self) -> Span {
        match self {
            Self::Text { span } => *span,
            Self::Directive(directive) => directive.span(),
        }
    }
}

/// A compiler directive: a grave accent, its name, and what the name takes
/// with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Directive<'a> {
    /// The name after the grave accent, such as `include`.
    pub name: &'a str,
    /// The grave accent and the name.
    pub keyword: Span,
    /// What follows the name and belongs to the directive: the quoted file
    /// name or macro use of an `include, or the rest of its line when the
    /// file name is malformed; the macro a `define defines, up to the end of
    /// its last continued line; the macro name of an `ifdef, `ifndef, `elsif or `undef,
    /// when one follows the keyword on its line; nothing for any other
    /// directive, so the use of a macro and its arguments are separate items.
    pub operand: Span,
}

impl Directive<'_> {
    /// Whether the name is written as an escaped identifier, which names a
    /// macro and never one of the compiler directives.
    pub(super) fn is_escaped(&self) -> bool {
        self.keyword.hi.0 - self.keyword.lo.0 == self.name.len() + 2
    }

    /// The whole directive, from its grave accent to the end of its operand.
    pub fn span(&self) -> Span {
        Span::new(self.keyword.lo, self.operand.hi)
    }
}

/// Splits `text`, which begins at `base` in its source map, into runs of
/// ordinary source and directives.
pub fn scan<'a>(text: &'a str, base: BytePos) -> Vec<Item<'a>> {
    let mut offset = 0;
    std::iter::from_fn(|| {
        let item = next(&text[offset..], BytePos(base.0 + offset), Operands::All)?;
        offset = item.span().hi.0 - base.0;
        Some(item)
    })
    .collect()
}

pub(super) enum Operands {
    All,
    /// The expansion pass reads operands from the substituted input stream.
    Keywords,
}

/// Read one item so expansion can resume at the first byte left after a
/// call, including when its arguments consumed text from another piece.
pub(super) fn next(text: &str, base: BytePos, operands: Operands) -> Option<Item<'_>> {
    Scanner {
        text,
        bytes: text.as_bytes(),
        base,
        operands,
    }
    .first()
}

struct Scanner<'a> {
    text: &'a str,
    bytes: &'a [u8],
    base: BytePos,
    operands: Operands,
}

/// Whether `byte` may begin an identifier (Accellera Verilog-AMS LRM,
/// 2.8.1).
pub(super) fn is_ident_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_'
}

/// Whether `byte` may continue an identifier (Accellera Verilog-AMS LRM,
/// 2.8.1).
pub(super) fn is_ident_continue(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'$'
}

pub(super) fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\r' | b'\n' | 0x0c)
}

/// Where the identifier that starts at `i` ends.
pub(super) fn ident_end(bytes: &[u8], mut i: usize) -> usize {
    while bytes.get(i).is_some_and(|byte| is_ident_continue(*byte)) {
        i += 1;
    }
    i
}

/// The macro name at `i`, as the range of the identifier it denotes: a simple
/// identifier, or an escaped one without its backslash, which is not part of
/// the name (Accellera Verilog-AMS LRM, 2.8.1).
pub(super) fn macro_name(bytes: &[u8], i: usize) -> Option<(usize, usize)> {
    match bytes.get(i) {
        Some(&byte) if is_ident_start(byte) => Some((i, ident_end(bytes, i))),
        Some(b'\\') if bytes.get(i + 1).is_some_and(|&byte| !is_space(byte)) => {
            Some((i + 1, escaped_identifier(bytes, i, false)))
        }
        _ => None,
    }
}

/// Where the line comment that ends at `end` carries on to the next line: at
/// the backslash that continues it, when one does.
pub(super) fn comment_continuation(bytes: &[u8], end: usize) -> Option<usize> {
    (line_break(bytes, end) > 0 && bytes[..end].ends_with(b"\\")).then(|| end - 1)
}

/// How many bytes the line break at `i` takes: one for `\n`, two for
/// `\r\n`, none when `i` is not at a line break.
pub(super) fn line_break(bytes: &[u8], i: usize) -> usize {
    match (bytes.get(i), bytes.get(i + 1)) {
        (Some(b'\r'), Some(b'\n')) => 2,
        (Some(b'\n'), _) => 1,
        _ => 0,
    }
}

/// Where the line that contains `from` ends: at its line break, or at the
/// end of the text.
fn line_end(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && line_break(bytes, i) == 0 {
        i += 1;
    }
    i
}

/// The end of the block comment that starts at `i`, if it has a closing delimiter.
fn block_comment(bytes: &[u8], i: usize) -> Option<usize> {
    let mut j = i + 2;
    while j < bytes.len() {
        if bytes[j] == b'*' && bytes.get(j + 1) == Some(&b'/') {
            return Some(j + 2);
        }
        j += 1;
    }
    None
}

/// Where the string literal whose opening quote is at `i` ends, and whether a
/// closing quote ends it. A string literal ends at its line break when no
/// closing quote comes first.
pub(super) fn string(bytes: &[u8], i: usize) -> (usize, bool) {
    let mut j = i + 1;
    while j < bytes.len() {
        match bytes[j] {
            b'\\' if line_break(bytes, j + 1) == 0 => j += 2,
            b'"' => return (j + 1, true),
            _ if line_break(bytes, j) > 0 => return (j, false),
            _ => j += 1,
        }
    }
    (bytes.len(), false)
}

/// Where the `" string that opens at `i` ends: after its closing `"`, or at
/// its line break when no closing `"` comes first. A line that a backslash
/// continues does not end it.
fn macro_string(bytes: &[u8], i: usize) -> usize {
    let mut j = i + 2;
    while j < bytes.len() {
        match bytes[j] {
            b'\\' => j += 1 + line_break(bytes, j + 1).max(1),
            _ if line_break(bytes, j) > 0 => return j,
            b'`' if bytes.get(j + 1) == Some(&b'"') => return j + 2,
            _ => j += 1,
        }
    }
    bytes.len()
}

/// Where the escaped identifier that starts at `i` ends. In replacement text,
/// a token separator also ends the run so the next token can be substituted.
fn escaped_identifier(bytes: &[u8], i: usize, replacement: bool) -> usize {
    let mut j = i + 1;
    while j < bytes.len() && !is_space(bytes[j]) {
        if replacement && bytes[j..].starts_with(b"``") {
            break;
        }
        j += 1;
    }
    j
}

/// Where the construct at `i` that holds no directive ends, when `i` is at
/// one: a comment (2.4), a string literal (2.7), a `" string, or an escaped
/// identifier (2.8.1). Such text is skipped whole wherever a directive or
/// bracket could hide. The two grave accents of a macro token separator
/// also form one unit: its second accent cannot introduce a directive.
pub(super) fn non_code_at(bytes: &[u8], i: usize) -> Option<usize> {
    match bytes.get(i) {
        Some(b'/') if bytes.get(i + 1) == Some(&b'/') => Some(line_end(bytes, i)),
        Some(b'/') if bytes.get(i + 1) == Some(&b'*') => {
            Some(block_comment(bytes, i).unwrap_or(bytes.len()))
        }
        Some(b'"') => Some(string(bytes, i).0),
        Some(b'`') if bytes.get(i + 1) == Some(&b'`') => Some(i + 2),
        Some(b'`') if bytes.get(i + 1) == Some(&b'"') => Some(macro_string(bytes, i)),
        Some(b'\\') => Some(escaped_identifier(bytes, i, false)),
        _ => None,
    }
}

/// Return the token's end and the start of its name, after the backslash
/// in an escaped identifier. A digit or dollar can start a larger token
/// containing what looks like a formal.
pub(super) fn macro_text_token(
    bytes: &[u8],
    start: usize,
    replacement: bool,
) -> (usize, Option<usize>) {
    if bytes[start] == b'\\' {
        let name = start + 1;
        let end = escaped_identifier(bytes, start, replacement);
        return (end, (name < end).then_some(name));
    }
    if let Some(end) = non_code_at(bytes, start) {
        return (end, None);
    }
    if bytes[start] == b'\'' {
        if let Some(end) = based_number_end(bytes, start) {
            return (end, None);
        }
    }
    if is_ident_continue(bytes[start]) {
        let name = is_ident_start(bytes[start]).then_some(start);
        return (ident_end(bytes, start), name);
    }
    (start + 1, None)
}

/// Skip the base of a based literal and the digits attached to it
/// (Accellera Verilog-AMS LRM, 2.6.1). Digits set apart from the base are a
/// token of their own, which can name a formal parameter.
fn based_number_end(bytes: &[u8], quote: usize) -> Option<usize> {
    let mut i = quote + 1;
    if matches!(bytes.get(i), Some(b's' | b'S')) {
        i += 1;
    }
    if !matches!(
        bytes.get(i),
        Some(b'b' | b'B' | b'd' | b'D' | b'h' | b'H' | b'o' | b'O')
    ) {
        return None;
    }
    i += 1;
    while bytes
        .get(i)
        .is_some_and(|&byte| is_ident_continue(byte) || byte == b'?')
    {
        i += 1;
    }
    Some(i)
}

/// Whitespace, comments and continued line breaks between macro tokens.
pub(super) fn skip_trivia(bytes: &[u8], mut i: usize) -> usize {
    loop {
        i = skip_inline_trivia(bytes, i);
        let newline = line_break(bytes, i);
        if newline == 0 {
            return i;
        }
        i += newline;
    }
}

/// Trivia on a directive's logical line. An ordinary newline stays on the stream.
pub(super) fn skip_inline_trivia(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && line_break(bytes, i) == 0 {
        i = match bytes[i] {
            byte if is_space(byte) => i + 1,
            b'/' if bytes.get(i + 1) == Some(&b'/') => line_end(bytes, i),
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                block_comment(bytes, i).unwrap_or(bytes.len())
            }
            b'\\' if line_break(bytes, i + 1) > 0 => i + 1 + line_break(bytes, i + 1),
            _ => break,
        };
    }
    i
}

/// Where the file name of an `include` whose name ends at `from` is, and
/// where the directive ends. A string or macro use leaves any following
/// whitespace and comments in the surrounding text.
pub(super) fn include_operand(bytes: &[u8], from: usize) -> (usize, usize) {
    let mut quote = from;
    while matches!(bytes.get(quote), Some(b' ' | b'\t')) {
        quote += 1;
    }
    if bytes.get(quote) == Some(&b'"') {
        let (close, closed) = string(bytes, quote);
        if closed {
            return (quote, close);
        }
    }
    if bytes.get(quote) == Some(&b'`') {
        if let Some((_, end)) = macro_name(bytes, quote + 1) {
            return (from, include_macro_end(bytes, end));
        }
    }
    (from, malformed_include_end(bytes, quote))
}

/// A malformed `include, or one whose file name follows a comment or comes
/// from a formal, takes the rest of its line up to any conditional directive.
fn malformed_include_end(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && line_break(bytes, i) == 0 {
        if let Some(end) = non_code_at(bytes, i) {
            i = end;
            continue;
        }
        if bytes[i] == b'`' {
            if let Some((lo, hi)) = macro_name(bytes, i + 1) {
                let name = &bytes[lo..hi];
                let conditionals: [&[u8]; 5] = [b"ifdef", b"ifndef", b"elsif", b"else", b"endif"];
                if lo == i + 1 && conditionals.contains(&name) {
                    break;
                }
            }
        }
        i += 1;
    }
    i
}

/// A macro supplying a filename can have a parenthesized argument list.
/// Stop at its closing parenthesis, on whichever line that is, skipping
/// quoted and commented text. A list that is never closed ends with its first
/// line, so it takes no later directive with it.
fn include_macro_end(bytes: &[u8], name_end: usize) -> usize {
    let mut i = skip_trivia(bytes, name_end);
    if bytes.get(i) != Some(&b'(') {
        return name_end;
    }
    let mut depth = 0;
    let open = i;
    while i < bytes.len() {
        if let Some(end) = non_code_at(bytes, i) {
            i = end;
            continue;
        }
        match bytes[i] {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return i + 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    line_end(bytes, open)
}

/// Where the operand of a `define` that is read from `from` ends: at the
/// first line break that no backslash precedes. An unterminated block comment
/// returns the position of its opening delimiter as an error.
pub(super) fn define_end(bytes: &[u8], from: usize) -> Result<usize, usize> {
    match definition_chunk(bytes, from, false, |_| false) {
        ChunkEnd::End(end) => Ok(end),
        ChunkEnd::UnclosedComment(i) => Err(i),
        ChunkEnd::Binding(_) | ChunkEnd::Separator(_) => unreachable!("literal definition"),
    }
}

/// A literal run ends at the logical line end, an invalid comment, or a
/// formal whose actual must be read before continuing with this line.
pub(super) enum ChunkEnd {
    End(usize),
    UnclosedComment(usize),
    Binding(std::ops::Range<usize>),
    /// A token separator in the replacement currently being substituted.
    Separator(usize),
}

/// Read the spelling following a substituted backslash. Whitespace ends the
/// resulting identifier, including whitespace inside a substituted argument.
pub(super) fn escaped_name_chunk(
    bytes: &[u8],
    from: usize,
    is_bound: impl Fn(&std::ops::Range<usize>) -> bool,
) -> ChunkEnd {
    let mut i = from;
    while i < bytes.len() && !is_space(bytes[i]) {
        let (end, name) = macro_text_token(bytes, i, false);
        if let Some(word) = name.map(|start| start..end).filter(&is_bound) {
            return ChunkEnd::Binding(word);
        }
        if let Some(space) = bytes[i..end].iter().position(|&b| is_space(b)) {
            return ChunkEnd::End(i + space);
        }
        i = end;
    }
    ChunkEnd::End(i)
}

pub(super) fn definition_chunk(
    bytes: &[u8],
    from: usize,
    replacement: bool,
    is_bound: impl Fn(&std::ops::Range<usize>) -> bool,
) -> ChunkEnd {
    let mut i = from;
    while i < bytes.len() {
        let newline = line_break(bytes, i);
        if newline > 0 {
            if i == from || bytes[i - 1] != b'\\' {
                break;
            }
            i += newline;
        } else if bytes[i..].starts_with(b"/*") {
            let Some(end) = block_comment(bytes, i) else {
                return ChunkEnd::UnclosedComment(i);
            };
            i = end;
        } else if bytes[i..].starts_with(b"//") {
            i = line_end(bytes, i);
        } else if replacement && bytes[i..].starts_with(b"``") {
            return ChunkEnd::Separator(i);
        } else {
            let (end, name) = macro_text_token(bytes, i, replacement);
            if let Some(word) = name.map(|start| start..end).filter(&is_bound) {
                return ChunkEnd::Binding(word);
            }
            i = end;
        }
    }
    ChunkEnd::End(i)
}

impl<'a> Scanner<'a> {
    fn first(&self) -> Option<Item<'a>> {
        let mut i = 0;
        while i < self.bytes.len() {
            if let Some(end) = non_code_at(self.bytes, i) {
                i = end;
            } else if self.bytes[i] == b'`' && macro_name(self.bytes, i + 1).is_some() {
                if i == 0 {
                    return Some(Item::Directive(self.directive()));
                }
                break;
            } else {
                i += 1;
            }
        }
        (i > 0).then(|| Item::Text {
            span: Span::new(self.base, self.pos(i)),
        })
    }

    fn pos(&self, i: usize) -> BytePos {
        BytePos(self.base.0 + i)
    }

    /// Where the macro name of an `ifdef, `ifndef, `elsif or `undef whose
    /// keyword ends at `from` is: an identifier that follows the keyword on
    /// its line, after optional spaces, tabs, block comments and line
    /// continuations. Without one, the operand is empty.
    fn name_operand(&self, from: usize) -> (usize, usize) {
        let i = skip_inline_trivia(self.bytes, from);
        macro_name(self.bytes, i).unwrap_or((from, from))
    }

    /// The grave accent and identifier at the start of this piece, plus
    /// the operand that belongs to this directive.
    fn directive(&self) -> Directive<'a> {
        let (name_start, name_end) = macro_name(self.bytes, 1).expect("a directive has a name");
        let name = &self.text[name_start..name_end];
        let keyword_name = if name_start == 1 { name } else { "" };
        let (operand_start, end) = match keyword_name {
            _ if matches!(self.operands, Operands::Keywords) => (name_end, name_end),
            "include" => include_operand(self.bytes, name_end),
            "define" => (
                name_end,
                define_end(self.bytes, name_end).unwrap_or(self.bytes.len()),
            ),
            "ifdef" | "ifndef" | "elsif" | "undef" => self.name_operand(name_end),
            _ => (name_end, name_end),
        };
        Directive {
            name,
            keyword: Span::new(self.base, self.pos(name_end)),
            operand: Span::new(self.pos(operand_start), self.pos(end)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: usize = 100;

    fn base() -> BytePos {
        BytePos(BASE)
    }

    /// A compact rendering of the items of `text`: `text ".."` for a run of
    /// ordinary source, `<name "..">` for a directive and its operand.
    fn items(text: &str) -> Vec<String> {
        scan(text, base())
            .into_iter()
            .map(|item| match item {
                Item::Text { span } => {
                    format!("text {:?}", &text[span.lo.0 - BASE..span.hi.0 - BASE])
                }
                Item::Directive(directive) => {
                    let operand =
                        &text[directive.operand.lo.0 - BASE..directive.operand.hi.0 - BASE];
                    format!("<{} {:?}>", directive.name, operand)
                }
            })
            .collect()
    }

    fn text(run: &str) -> String {
        format!("text {run:?}")
    }

    fn dir(name: &str, operand: &str) -> String {
        format!("<{name} {operand:?}>")
    }

    #[test]
    fn plain_source_is_one_run_of_text() {
        let source = "module m;\n  V(a, b) <+ 1 / 2;\nendmodule\n";
        assert_eq!(items(source), [text(source)]);
        assert!(items("").is_empty());
    }

    #[test]
    fn an_include_directive_is_its_keyword_and_its_quoted_file_name() {
        assert_eq!(
            items("`include \"a.va\"\n"),
            [dir("include", "\"a.va\""), text("\n")]
        );
        assert_eq!(
            items("x = 1; `include\t\"sub/b.vams\" // note\n"),
            [
                text("x = 1; "),
                dir("include", "\"sub/b.vams\""),
                text(" // note\n")
            ]
        );
        let [Item::Directive(directive)] = scan("`include\"a.va\"", base())[..] else {
            panic!("one directive")
        };
        assert_eq!(directive.name, "include");
        assert_eq!(directive.span(), Span::new(BytePos(100), BytePos(114)));
        assert_eq!(directive.keyword, Span::new(BytePos(100), BytePos(108)));
        assert_eq!(directive.operand, Span::new(BytePos(108), BytePos(114)));
    }

    #[test]
    fn include_text_in_comments_strings_and_escaped_identifiers_is_ordinary_source() {
        let source = "`define N 1\n\
                      // `include \"comment.va\"\n\
                      /* `include \"block.va\" */ `define A /* `include \"x\" */ 2\n\
                      s = \"`include \\\"string.va\\\"\";\n\
                      \\`include \"escaped.va\"\n\
                      `define B \"`include \\\"macro.va\\\"\"\n";
        assert_eq!(
            items(source),
            [
                dir("define", " N 1"),
                text("\n// `include \"comment.va\"\n/* `include \"block.va\" */ "),
                dir("define", " A /* `include \"x\" */ 2"),
                text("\ns = \"`include \\\"string.va\\\"\";\n\\`include \"escaped.va\"\n"),
                dir("define", " B \"`include \\\"macro.va\\\"\""),
                text("\n"),
            ]
        );
    }

    #[test]
    fn unterminated_comments_and_strings_are_ordinary_source_to_the_end() {
        assert_eq!(
            items("/* `include \"a.va\""),
            [text("/* `include \"a.va\"")]
        );
        assert_eq!(items("// `define X"), [text("// `define X")]);
        assert_eq!(items("\"`include \\\""), [text("\"`include \\\"")]);
    }

    #[test]
    fn a_grave_accent_without_a_name_is_ordinary_source() {
        assert_eq!(items("a ` b"), [text("a ` b")]);
        assert_eq!(items("``FOO"), [text("``FOO")]);
        assert_eq!(items("```FOO"), [text("``"), dir("FOO", "")]);
        assert_eq!(items("`1x"), [text("`1x")]);
        assert_eq!(items("`"), [text("`")]);
        assert_eq!(
            items("é = `P_Q;"),
            [text("é = "), dir("P_Q", ""), text(";")]
        );
    }

    #[test]
    fn a_macro_string_is_left_whole_across_continued_lines_only() {
        let open =
            "`\" first `include \"inside.va\"\\\n  line \"quoted `include \"also.va\"\"\\\r\n`\"\n";
        assert_eq!(
            items(&format!("{open}`include \"after.va\"\n")),
            [text(open), dir("include", "\"after.va\""), text("\n")]
        );
        let unclosed = "`\" never closed `include \"inside.va\"";
        assert_eq!(items(unclosed), [text(unclosed)]);
        assert_eq!(
            items(&format!("{unclosed}\n`include \"after.va\"\n")),
            [
                text(&format!("{unclosed}\n")),
                dir("include", "\"after.va\""),
                text("\n")
            ]
        );
        assert_eq!(
            items("`define U `\"open\nx `\"\n"),
            [dir("define", " U `\"open"), text("\nx `\"\n")]
        );
    }

    #[test]
    fn a_string_ends_at_its_line_break_even_after_a_backslash() {
        assert_eq!(
            items("\"abc\\\n`include \"taken.va\"\n"),
            [
                text("\"abc\\\n"),
                dir("include", "\"taken.va\""),
                text("\n")
            ]
        );
    }

    #[test]
    fn a_malformed_include_takes_the_rest_of_its_line() {
        assert_eq!(items("`include\n"), [dir("include", ""), text("\n")]);
        assert_eq!(items("`include"), [dir("include", "")]);
        assert_eq!(
            items("`include a.va\nnext\n"),
            [dir("include", " a.va"), text("\nnext\n")]
        );
        assert_eq!(
            items("`include \"unterminated.va\nnext\n"),
            [dir("include", " \"unterminated.va"), text("\nnext\n")]
        );
        assert_eq!(
            items("`include \"a.va\"\\\nnext\n"),
            [dir("include", "\"a.va\""), text("\\\nnext\n")]
        );
        assert_eq!(
            items("`include <angled.va>\n"),
            [dir("include", " <angled.va>"), text("\n")]
        );
    }

    #[test]
    fn a_define_takes_its_continued_lines_and_skips_what_lies_within() {
        assert_eq!(
            items("`define F(a) a + \\\n  `include \"kept.va\"\n`include \"taken.va\"\n"),
            [
                dir("define", " F(a) a + \\\n  `include \"kept.va\""),
                text("\n"),
                dir("include", "\"taken.va\""),
                text("\n")
            ]
        );
        assert_eq!(
            items("`define G 1 // `include \"kept.va\"\n`include \"taken.va\"\n"),
            [
                dir("define", " G 1 // `include \"kept.va\""),
                text("\n"),
                dir("include", "\"taken.va\""),
                text("\n")
            ]
        );
        assert_eq!(
            items("`define H /* two\nlines */ `include \"kept.va\"\n`include \"taken.va\"\n"),
            [
                dir("define", " H /* two\nlines */ `include \"kept.va\""),
                text("\n"),
                dir("include", "\"taken.va\""),
                text("\n")
            ]
        );
        assert_eq!(items("`define I"), [dir("define", " I")]);
        assert_eq!(items("`define J 1\\"), [dir("define", " J 1\\")]);
        assert_eq!(
            items("`define K \"a\\\"\n`include \"a.va\"\n"),
            [
                dir("define", " K \"a\\\""),
                text("\n"),
                dir("include", "\"a.va\""),
                text("\n")
            ]
        );
    }

    #[test]
    fn a_define_continues_over_a_backslash_before_a_windows_line_break() {
        assert_eq!(
            items("`define L 1 \\\r\n  2\r\n`include \"a.va\"\r\n"),
            [
                dir("define", " L 1 \\\r\n  2"),
                text("\r\n"),
                dir("include", "\"a.va\""),
                text("\r\n")
            ]
        );
    }

    #[test]
    fn a_conditional_or_undef_takes_the_macro_name_that_follows_it() {
        assert_eq!(
            items("`ifdef FOO `include \"a.va\"\n`undef\tFOO\n`ifndef\n`elsif 1\n"),
            [
                dir("ifdef", "FOO"),
                text(" "),
                dir("include", "\"a.va\""),
                text("\n"),
                dir("undef", "FOO"),
                text("\n"),
                dir("ifndef", ""),
                text("\n"),
                dir("elsif", ""),
                text(" 1\n")
            ]
        );
    }

    #[test]
    fn the_use_of_a_macro_is_its_name_alone() {
        assert_eq!(
            items("`P_Q + `P_K"),
            [dir("P_Q", ""), text(" + "), dir("P_K", "")]
        );
        assert_eq!(items("`F(a, b)"), [dir("F", ""), text("(a, b)")]);
    }
}
