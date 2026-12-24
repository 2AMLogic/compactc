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

/// A compiler directive: a grave accent, its name, and what the name takes
/// with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Directive<'a> {
    /// The name after the grave accent, such as `include`.
    pub name: &'a str,
    /// The grave accent and the name.
    pub keyword: Span,
    /// What follows the name and belongs to the directive: the quoted file
    /// name of an `include, or the rest of its line when the file name is
    /// malformed; the macro a `define defines, up to the end of its last
    /// continued line; nothing for any other directive.
    pub operand: Span,
}

impl Directive<'_> {
    /// The whole directive, from its grave accent to the end of its operand.
    pub fn span(&self) -> Span {
        Span::new(self.keyword.lo, self.operand.hi)
    }
}

/// Splits `text`, which begins at `base` in its source map, into runs of
/// ordinary source and directives.
pub fn scan<'a>(text: &'a str, base: BytePos) -> Vec<Item<'a>> {
    Scanner {
        text,
        bytes: text.as_bytes(),
        base,
        items: Vec::new(),
        text_start: 0,
    }
    .run()
}

struct Scanner<'a> {
    text: &'a str,
    bytes: &'a [u8],
    base: BytePos,
    items: Vec<Item<'a>>,
    /// Where the run of ordinary source that is still open begins.
    text_start: usize,
}

fn is_ident_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_'
}

fn is_ident_continue(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'$'
}

fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\r' | b'\n' | 0x0c)
}

impl<'a> Scanner<'a> {
    fn run(mut self) -> Vec<Item<'a>> {
        let mut i = 0;
        while i < self.bytes.len() {
            i = match self.bytes[i] {
                b'/' if self.bytes.get(i + 1) == Some(&b'/') => self.line_end(i),
                b'/' if self.bytes.get(i + 1) == Some(&b'*') => self.block_comment(i),
                b'"' => self.string(i).0,
                b'\\' => self.escaped_identifier(i),
                b'`' if self.bytes.get(i + 1) == Some(&b'"') => self.macro_string(i),
                b'`' => self.directive(i).unwrap_or(i + 1),
                _ => i + 1,
            };
        }
        self.flush(self.bytes.len());
        self.items
    }

    fn pos(&self, i: usize) -> BytePos {
        BytePos(self.base.0 + i)
    }

    /// Ends the run of ordinary source that is open at `end`.
    fn flush(&mut self, end: usize) {
        if end > self.text_start {
            self.items.push(Item::Text {
                span: Span::new(self.pos(self.text_start), self.pos(end)),
            });
        }
        self.text_start = end;
    }

    /// How many bytes the line break at `i` takes: one for `\n`, two for
    /// `\r\n`, none when `i` is not at a line break.
    fn line_break(&self, i: usize) -> usize {
        match (self.bytes.get(i), self.bytes.get(i + 1)) {
            (Some(b'\r'), Some(b'\n')) => 2,
            (Some(b'\n'), _) => 1,
            _ => 0,
        }
    }

    /// Where the line that contains `from` ends: at its line break, or at the
    /// end of the text.
    fn line_end(&self, from: usize) -> usize {
        let mut i = from;
        while i < self.bytes.len() && self.line_break(i) == 0 {
            i += 1;
        }
        i
    }

    /// Where the block comment that starts at `i` ends, at the end of the
    /// text when it is never closed.
    fn block_comment(&self, i: usize) -> usize {
        let mut j = i + 2;
        while j < self.bytes.len() {
            if self.bytes[j] == b'*' && self.bytes.get(j + 1) == Some(&b'/') {
                return j + 2;
            }
            j += 1;
        }
        self.bytes.len()
    }

    /// Where the string literal whose opening quote is at `i` ends, and
    /// whether a closing quote ends it. A string literal ends at its line
    /// break when no closing quote comes first.
    fn string(&self, i: usize) -> (usize, bool) {
        let mut j = i + 1;
        while j < self.bytes.len() {
            match self.bytes[j] {
                b'\\' if self.line_break(j + 1) == 0 => j += 2,
                b'"' => return (j + 1, true),
                _ if self.line_break(j) > 0 => return (j, false),
                _ => j += 1,
            }
        }
        (self.bytes.len(), false)
    }

    /// Where the `" string that opens at `i` ends: after its closing `"`, or
    /// at the end of the text when it is never closed.
    fn macro_string(&self, i: usize) -> usize {
        let mut j = i + 2;
        while j < self.bytes.len() {
            match self.bytes[j] {
                b'\\' => j += 2,
                b'`' if self.bytes.get(j + 1) == Some(&b'"') => return j + 2,
                _ => j += 1,
            }
        }
        self.bytes.len()
    }

    /// Where the escaped identifier that starts at `i` ends: at the white
    /// space that terminates it.
    fn escaped_identifier(&self, i: usize) -> usize {
        let mut j = i + 1;
        while j < self.bytes.len() && !is_space(self.bytes[j]) {
            j += 1;
        }
        j
    }

    /// The directive whose grave accent is at `i`, if a directive starts
    /// there, and where it ends.
    fn directive(&mut self, i: usize) -> Option<usize> {
        let name_start = i + 1;
        if !self
            .bytes
            .get(name_start)
            .is_some_and(|byte| is_ident_start(*byte))
        {
            return None;
        }
        let mut name_end = name_start + 1;
        while self
            .bytes
            .get(name_end)
            .is_some_and(|byte| is_ident_continue(*byte))
        {
            name_end += 1;
        }
        let name = &self.text[name_start..name_end];
        let (operand_start, end) = match name {
            "include" => self.include_operand(name_end),
            "define" => (name_end, self.macro_text_end(name_end)),
            _ => (name_end, name_end),
        };
        self.flush(i);
        self.items.push(Item::Directive(Directive {
            name,
            keyword: Span::new(self.pos(i), self.pos(name_end)),
            operand: Span::new(self.pos(operand_start), self.pos(end)),
        }));
        self.text_start = end;
        Some(end)
    }

    /// Where the file name of an `include` whose name ends at `from` is, and
    /// where the directive ends. A file name is a string literal that closes
    /// on the same line. Without one, the operand is the rest of the line.
    fn include_operand(&self, from: usize) -> (usize, usize) {
        let mut quote = from;
        while matches!(self.bytes.get(quote), Some(b' ' | b'\t')) {
            quote += 1;
        }
        if self.bytes.get(quote) == Some(&b'"') {
            let (close, closed) = self.string(quote);
            if closed {
                return (quote, close);
            }
        }
        (from, self.line_end(quote))
    }

    /// Where the macro text of a `define` whose name ends at `from` ends: at
    /// the first line break that no backslash precedes.
    fn macro_text_end(&self, from: usize) -> usize {
        let mut i = from;
        while i < self.bytes.len() {
            let line_break = self.line_break(i);
            i = match self.bytes[i] {
                b'\\' if self.line_break(i + 1) > 0 => i + 1,
                b'\\' => i + 2,
                _ if line_break > 0 && i > 0 && self.bytes[i - 1] == b'\\' => i + line_break,
                _ if line_break > 0 => return i,
                b'/' if self.bytes.get(i + 1) == Some(&b'/') => self.line_end(i),
                b'/' if self.bytes.get(i + 1) == Some(&b'*') => self.block_comment(i),
                b'"' => self.string(i).0,
                _ => i + 1,
            };
        }
        self.bytes.len()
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
        assert_eq!(items("``FOO"), [text("`"), dir("FOO", "")]);
        assert_eq!(items("`1x"), [text("`1x")]);
        assert_eq!(items("`"), [text("`")]);
        assert_eq!(
            items("é = `P_Q;"),
            [text("é = "), dir("P_Q", ""), text(";")]
        );
    }

    #[test]
    fn a_macro_string_is_left_whole_even_across_lines() {
        let open =
            "`\" first `include \"inside.va\"\n  line \"quoted `include \"also.va\"\"\n`\"\n";
        assert_eq!(
            items(&format!("{open}`include \"after.va\"\n")),
            [text(open), dir("include", "\"after.va\""), text("\n")]
        );
        let unclosed = "`\" never closed `include \"inside.va\"";
        assert_eq!(items(unclosed), [text(unclosed)]);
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
    fn every_other_directive_is_its_name_alone() {
        assert_eq!(
            items("`ifdef FOO `include \"a.va\"\n`undef FOO\n"),
            [
                dir("ifdef", ""),
                text(" FOO "),
                dir("include", "\"a.va\""),
                text("\n"),
                dir("undef", ""),
                text(" FOO\n")
            ]
        );
        assert_eq!(
            items("`P_Q + `P_K"),
            [dir("P_Q", ""), text(" + "), dir("P_K", "")]
        );
    }
}
