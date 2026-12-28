//! The lexer: it cuts the text the preprocessor hands on into the tokens
//! the grammar is written in, skipping white space and comments (Accellera
//! Verilog-AMS LRM, 2.3, 2.4), and locates every token in the source it came
//! from.
//!
//! The lexer reads only what is in the text. A compiler directive still
//! standing there (2.8.4) is reported and left out: the preprocessor removes
//! the directives, and until it removes every one of them, nothing a
//! directive leaves behind can be read as a token.
//!
//! A token that is malformed is reported where it starts and is still
//! emitted, with the value that reads most naturally from what was written,
//! so that the parser can go on and report what else is wrong. Nothing in
//! the text makes the lexer panic or loop: it always moves forward, and it
//! ends every token at the end of the text.
//!
//! # Attributes
//!
//! `(*` and `*)` are tokens of their own (2.9), so that `a * ) b` is never
//! taken for the end of an attribute, and everything between them is lexed
//! as ordinary tokens for the parser to read. A `*)` is one token only
//! while an attribute instance is open. A `(*` inside an open instance is
//! a `(*` again, which the parser reports: attribute instances are not
//! nested.
//!
//! `'{` is one token, the apostrophe and the brace written together: it
//! opens an assignment pattern (4.6.4.3). An apostrophe with white space or
//! another character after it begins no based number, and is a token of
//! its own, which the parser reports.

use std::ops::Range;

use crate::preproc::{Diagnostic, Diagnostics, Kind, Preprocessed};

use super::token::{Keyword, Number, Punct, Token, TokenKind};

/// The operators and punctuation, the longest first, so that a longer one is
/// never cut into shorter ones.
const OPERATORS: &[(&[u8], Punct)] = &[
    (b"'{", Punct::PatternOpen),
    (b"<<<", Punct::Ashl),
    (b">>>", Punct::Ashr),
    (b"===", Punct::CaseEq),
    (b"!==", Punct::CaseNe),
    (b"**", Punct::Power),
    (b"&&", Punct::LogAnd),
    (b"||", Punct::LogOr),
    (b"==", Punct::Eq),
    (b"!=", Punct::Ne),
    (b"<=", Punct::Le),
    (b">=", Punct::Ge),
    (b"<<", Punct::Shl),
    (b">>", Punct::Shr),
    (b"<+", Punct::Contribution),
    (b"~&", Punct::Nand),
    (b"~|", Punct::Nor),
    (b"~^", Punct::Xnor),
    (b"^~", Punct::Xnor),
    (b"+", Punct::Plus),
    (b"-", Punct::Minus),
    (b"*", Punct::Star),
    (b"/", Punct::Slash),
    (b"%", Punct::Percent),
    (b"!", Punct::Bang),
    (b"~", Punct::Tilde),
    (b"&", Punct::Amp),
    (b"|", Punct::Pipe),
    (b"^", Punct::Caret),
    (b"<", Punct::Lt),
    (b">", Punct::Gt),
    (b"=", Punct::Assign),
    (b"?", Punct::Question),
    (b":", Punct::Colon),
    (b",", Punct::Comma),
    (b";", Punct::Semi),
    (b".", Punct::Dot),
    (b"'", Punct::Tick),
    (b"#", Punct::Hash),
    (b"@", Punct::At),
    (b"(", Punct::LParen),
    (b")", Punct::RParen),
    (b"[", Punct::LBracket),
    (b"]", Punct::RBracket),
    (b"{", Punct::LBrace),
    (b"}", Punct::RBrace),
];

/// Lexes the text of `source`, records what is malformed in `diags`, and
/// returns the tokens in order, the last of which is the end of the text.
pub(super) fn lex<'a>(source: &'a Preprocessed, diags: &mut Diagnostics) -> Vec<Token<'a>> {
    lexemes(source, diags)
        .into_iter()
        .map(|lexeme| lexeme.token)
        .collect()
}

/// Keep output offsets until the parser has located composite constructs.
/// A token's spelling span alone cannot identify which use of a macro
/// produced it.
pub(super) struct Lexeme<'a> {
    pub token: Token<'a>,
    pub output: Range<usize>,
}

pub(super) fn lexemes<'a>(source: &'a Preprocessed, diags: &mut Diagnostics) -> Vec<Lexeme<'a>> {
    Lexer {
        text: source.text(),
        source,
        pos: 0,
        tokens: Vec::new(),
        diags,
        attribute: None,
    }
    .run()
}

/// The value of the text of a string literal: each escape sequence of
/// Accellera Verilog-AMS LRM, 2.7 (Table 2-2) becomes the character it
/// stands for. A backslash before any other character stands as written.
pub(super) fn unescape(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut value = String::with_capacity(raw.len());
    let mut i = 0;
    while i < bytes.len() {
        let character = match bytes.get(i + 1) {
            _ if bytes[i] != b'\\' => raw[i..].chars().next().unwrap_or('\\'),
            Some(b'n') => {
                value.push('\n');
                i += 2;
                continue;
            }
            Some(b't') => {
                value.push('\t');
                i += 2;
                continue;
            }
            Some(b'\\') => {
                value.push('\\');
                i += 2;
                continue;
            }
            Some(b'"') => {
                value.push('"');
                i += 2;
                continue;
            }
            Some(b'0'..=b'7') => {
                let mut octal = 0u32;
                let mut digits = 0;
                while digits < 3 && matches!(bytes.get(i + 1 + digits), Some(b'0'..=b'7')) {
                    octal = 8 * octal + u32::from(bytes[i + 1 + digits] - b'0');
                    digits += 1;
                }
                value.push(char::from_u32(octal & 0xff).unwrap_or('\u{fffd}'));
                i += 1 + digits;
                continue;
            }
            _ => '\\',
        };
        value.push(character);
        i += character.len_utf8();
    }
    value
}

struct Lexer<'a, 'd> {
    text: &'a str,
    source: &'a Preprocessed,
    pos: usize,
    tokens: Vec<Lexeme<'a>>,
    diags: &'d mut Diagnostics,
    /// Where the attribute instance being lexed opened, while one is open.
    attribute: Option<usize>,
}

fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | 0x0c)
}

fn is_ident_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_'
}

fn is_ident_continue(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'$')
}

/// The power of ten a scale factor stands for, as the grammar of 2.6
/// writes the letters, case included (Accellera Verilog-AMS LRM, 2.6.2,
/// Table 2-1): `K` and `k` are both kilo, `M` is mega and `m` is milli.
fn scale_factor(byte: u8) -> Option<i64> {
    Some(match byte {
        b'T' => 12,
        b'G' => 9,
        b'M' => 6,
        b'K' | b'k' => 3,
        b'm' => -3,
        b'u' => -6,
        b'n' => -9,
        b'p' => -12,
        b'f' => -15,
        b'a' => -18,
        _ => return None,
    })
}

fn digit_value(byte: u8) -> Option<u32> {
    match byte {
        b'0'..=b'9' => Some(u32::from(byte - b'0')),
        b'a'..=b'f' => Some(u32::from(byte - b'a') + 10),
        b'A'..=b'F' => Some(u32::from(byte - b'A') + 10),
        _ => None,
    }
}

fn char_width(lead: u8) -> usize {
    match lead {
        0xf0..=0xf4 => 4,
        0xe0..=0xef => 3,
        0xc0..=0xdf => 2,
        _ => 1,
    }
}

impl<'a, 'd> Lexer<'a, 'd> {
    fn run(mut self) -> Vec<Lexeme<'a>> {
        while let Some(byte) = self.byte_at(self.pos) {
            let start = self.pos;
            match byte {
                b' ' | b'\t' | b'\n' | b'\r' | 0x0c => self.pos += 1,
                b'/' if self.byte_at(start + 1) == Some(b'/') => {
                    self.pos = self.line_end(start + 2);
                }
                b'/' if self.byte_at(start + 1) == Some(b'*') => self.block_comment(start),
                b'"' => self.string(start),
                b'\\' => self.escaped_identifier(start),
                b'`' => self.directive(start),
                b'$' => self.system_name(start),
                b'0'..=b'9' => self.number(start),
                b'.' if self
                    .byte_at(start + 1)
                    .is_some_and(|byte| byte.is_ascii_digit()) =>
                {
                    self.decimal_number(start);
                }
                b'\'' if self.base_at(start).is_some() => self.based_number(start, None, start),
                b'a'..=b'z' | b'A'..=b'Z' | b'_' => self.word(start),
                b'(' if self.byte_at(start + 1) == Some(b'*') => {
                    self.pos = start + 2;
                    self.push(TokenKind::Punct(Punct::AttrOpen), start);
                    self.attribute = Some(start);
                }
                b'*' if self.byte_at(start + 1) == Some(b')') && self.attribute.is_some() => {
                    self.pos = start + 2;
                    self.push(TokenKind::Punct(Punct::AttrClose), start);
                    self.attribute = None;
                }
                _ => self.operator(start),
            }
        }
        if let Some(open) = self.attribute {
            self.problem(
                Kind::UnterminatedAttribute,
                open..self.pos,
                "the attribute instance is never closed with `*)`",
            );
        }
        self.push(TokenKind::Eof, self.pos);
        self.tokens
    }

    fn byte_at(&self, i: usize) -> Option<u8> {
        self.text.as_bytes().get(i).copied()
    }

    /// Where the line that contains `from` ends: at its line break, or at
    /// the end of the text.
    fn line_end(&self, from: usize) -> usize {
        let mut i = from;
        while self.byte_at(i).is_some_and(|byte| byte != b'\n') {
            i += 1;
        }
        i
    }

    /// Emit a token with both its spelling and its position in the lexer's input.
    fn push_text(&mut self, kind: TokenKind, start: usize, text: &'a str) {
        let output = start..self.pos;
        let span = self.source.syntax_span(output.clone());
        self.tokens.push(Lexeme {
            token: Token { kind, text, span },
            output,
        });
    }

    fn push(&mut self, kind: TokenKind, start: usize) {
        self.push_text(kind, start, &self.text[start..self.pos]);
    }

    /// Adds the string whose opening quote is at `start`, which the lexer
    /// has just passed: its text is what stands between the quotes, or up
    /// to where an unclosed string ends, and its span covers the quotes.
    fn push_string(&mut self, start: usize, closed: bool) {
        let end = self.pos;
        let text_end = if closed { end - 1 } else { end };
        self.push_text(TokenKind::Str, start, &self.text[start + 1..text_end]);
    }

    fn problem(&mut self, kind: Kind, range: Range<usize>, message: impl Into<String>) {
        let span = self.source.syntax_span(range);
        self.diags
            .push(Diagnostic::error(kind, Some(span), message.into()));
    }

    fn block_comment(&mut self, start: usize) {
        let bytes = self.text.as_bytes();
        match bytes[start + 2..].windows(2).position(|pair| pair == b"*/") {
            Some(at) => self.pos = start + 2 + at + 2,
            None => {
                self.pos = bytes.len();
                self.problem(
                    Kind::UnterminatedComment,
                    start..self.pos,
                    "the block comment is never closed with `*/`",
                );
            }
        }
    }

    /// The string whose opening quote is at `start`: it ends after its
    /// closing quote, or at its line break, or the end of the text, when it
    /// is not closed on its line (Accellera Verilog-AMS LRM, 2.7).
    fn string(&mut self, start: usize) {
        let mut i = start + 1;
        let mut closed = false;
        while let Some(byte) = self.byte_at(i) {
            match byte {
                b'"' => {
                    i += 1;
                    closed = true;
                    break;
                }
                b'\n' => break,
                b'\\' if self.byte_at(i + 1).is_some_and(|next| next != b'\n') => {
                    i += 1 + self.byte_at(i + 1).map_or(1, char_width);
                }
                _ => i += 1,
            }
        }
        self.pos = i;
        if !closed {
            self.problem(
                Kind::UnterminatedString,
                start..i,
                "the string is not closed on its line",
            );
        }
        self.push_string(start, closed);
    }

    /// The escaped identifier whose backslash is at `start`, which ends at
    /// the white space or the end of the text after it (Accellera
    /// Verilog-AMS LRM, 2.8.1). Its token carries the name without the
    /// backslash.
    fn escaped_identifier(&mut self, start: usize) {
        let mut i = start + 1;
        while self.byte_at(i).is_some_and(|byte| !is_space(byte)) {
            i += 1;
        }
        self.pos = i;
        if i == start + 1 {
            self.problem(
                Kind::StrayCharacter,
                start..i,
                "the backslash names no identifier",
            );
            return;
        }
        let end = self.pos;
        self.push_text(TokenKind::Ident, start, &self.text[start + 1..end]);
    }

    /// The compiler directive whose grave accent is at `start`: it is
    /// reported and left out of the tokens.
    fn directive(&mut self, start: usize) {
        if self.byte_at(start + 1) == Some(b'"') {
            let bytes = self.text.as_bytes();
            let mut i = start + 2;
            while i < bytes.len() {
                match bytes[i] {
                    b'\\' => i += 2,
                    b'`' if self.byte_at(i + 1) == Some(b'"') => {
                        i += 2;
                        break;
                    }
                    _ => i += 1,
                }
            }
            self.pos = i.min(bytes.len());
            self.problem(
                Kind::CompilerDirective,
                start..self.pos,
                "the text still holds a macro string, which the parser cannot read",
            );
            return;
        }
        if self.byte_at(start + 1).is_some_and(is_ident_start) {
            self.pos = self.ident_end(start + 1);
            let name = &self.text[start..self.pos];
            self.problem(
                Kind::CompilerDirective,
                start..self.pos,
                format!("the text still holds the compiler directive {name}, which the parser cannot read"),
            );
            return;
        }
        self.pos = start + 1;
        self.problem(
            Kind::StrayCharacter,
            start..self.pos,
            "the grave accent names no directive",
        );
    }

    /// The system task or function name whose dollar is at `start`
    /// (Accellera Verilog-AMS LRM, 2.8.3).
    fn system_name(&mut self, start: usize) {
        self.pos = self.ident_end(start + 1);
        if self.pos == start + 1 {
            self.problem(
                Kind::StrayCharacter,
                start..self.pos,
                "the dollar names no system task or function",
            );
            return;
        }
        self.push(TokenKind::SystemName, start);
    }

    /// The simple identifier or keyword that starts at `start`.
    fn word(&mut self, start: usize) {
        self.pos = self.ident_end(start);
        let kind = match Keyword::lookup(&self.text[start..self.pos]) {
            Some(keyword) => TokenKind::Keyword(keyword),
            None => TokenKind::Ident,
        };
        self.push(kind, start);
    }

    fn ident_end(&self, from: usize) -> usize {
        let mut i = from;
        while self.byte_at(i).is_some_and(is_ident_continue) {
            i += 1;
        }
        i
    }

    /// The character at `start`, which begins no token.
    fn stray(&mut self, start: usize) {
        let character = self.text[start..].chars().next().unwrap_or('\u{0}');
        self.pos = start + character.len_utf8();
        self.problem(
            Kind::StrayCharacter,
            start..self.pos,
            format!("the character {character:?} begins no token"),
        );
    }

    fn operator(&mut self, start: usize) {
        let rest = &self.text.as_bytes()[start..];
        match OPERATORS.iter().find(|(text, _)| rest.starts_with(text)) {
            Some((text, punct)) => {
                self.pos = start + text.len();
                self.push(TokenKind::Punct(*punct), start);
            }
            None => self.stray(start),
        }
    }

    /// Where the digits and underscores that start at `from` end.
    fn digits(&self, from: usize) -> usize {
        let mut i = from;
        while matches!(self.byte_at(i), Some(b'0'..=b'9' | b'_')) {
            i += 1;
        }
        i
    }

    /// The base of the based number whose apostrophe is at `i`, if one
    /// stands there (Accellera Verilog-AMS LRM, 2.6.1).
    fn base_at(&self, i: usize) -> Option<u32> {
        if self.byte_at(i) != Some(b'\'') {
            return None;
        }
        let mut j = i + 1;
        if matches!(self.byte_at(j), Some(b's' | b'S')) {
            j += 1;
        }
        Some(match self.byte_at(j) {
            Some(b'd' | b'D') => 10,
            Some(b'o' | b'O') => 8,
            Some(b'h' | b'H') => 16,
            Some(b'b' | b'B') => 2,
            _ => return None,
        })
    }

    /// The digits of a number without their underscores.
    fn clean(&self, range: Range<usize>) -> String {
        let digits = &self.text[range];
        if digits.contains('_') {
            digits.replace('_', "")
        } else {
            digits.to_owned()
        }
    }

    fn report_number(&mut self, start: usize, problem: Option<&str>) {
        if let Some(what) = problem {
            self.problem(
                Kind::MalformedNumber,
                start..self.pos,
                format!(
                    "{} is not a number as the LRM writes them: {what}",
                    &self.text[start..self.pos]
                ),
            );
        }
    }

    /// The number that starts at `start` (Accellera Verilog-AMS LRM, 2.6):
    /// a decimal number, or a based one when an apostrophe follows the
    /// digits, as in `8'hFF`.
    fn number(&mut self, start: usize) {
        let end = self.digits(start);
        let mut quote = end;
        while matches!(self.byte_at(quote), Some(b' ' | b'\t')) {
            quote += 1;
        }
        if self.base_at(quote).is_some() {
            self.based_number(start, Some(start..end), quote);
        } else {
            self.decimal_number(start);
        }
    }

    /// A number in decimal, exponent or scaled notation, or a decimal
    /// integer (Accellera Verilog-AMS LRM, 2.6.2).
    fn decimal_number(&mut self, start: usize) {
        let integer_end = self.digits(start);
        let mut i = integer_end;
        let mut problem = (integer_end == start).then_some("no digit precedes its decimal point");
        let mut fraction = None;
        if self.byte_at(i) == Some(b'.') {
            let from = i + 1;
            let to = self.digits(from);
            if to == from {
                problem = problem.or(Some("no digit follows its decimal point"));
            } else if self.byte_at(from) == Some(b'_') {
                problem = problem.or(Some("an underscore follows its decimal point"));
            }
            fraction = Some(from..to);
            i = to;
        }
        let mut exponent = 0;
        let mut has_exponent = false;
        if matches!(self.byte_at(i), Some(b'e' | b'E')) {
            let mut digits_at = i + 1;
            let negative = match self.byte_at(digits_at) {
                Some(b'-') => {
                    digits_at += 1;
                    true
                }
                Some(b'+') => {
                    digits_at += 1;
                    false
                }
                _ => false,
            };
            let digits_end = self.digits(digits_at);
            has_exponent = true;
            if digits_end == digits_at {
                problem = problem.or(Some("its exponent has no digits"));
            } else {
                exponent = match self.clean(digits_at..digits_end).parse::<i64>() {
                    Ok(value) if negative => -value,
                    Ok(value) => value,
                    Err(_) => i64::MAX,
                };
                i = digits_end;
            }
        }
        let mut scale = None;
        if let Some(power) = self.byte_at(i).and_then(scale_factor) {
            scale = Some(power);
            i += 1;
        }
        if self.byte_at(i).is_some_and(is_ident_continue) {
            i = self.ident_end(i);
            problem = problem.or(Some("it runs into the characters of an identifier"));
        }
        self.pos = i;
        let number = if fraction.is_some() || has_exponent || scale.is_some() {
            let integer = self.clean(start..integer_end);
            let integer = if integer.is_empty() {
                "0".to_owned()
            } else {
                integer
            };
            let fraction = match &fraction {
                Some(range) if !range.is_empty() => self.clean(range.clone()),
                _ => "0".to_owned(),
            };
            let power = exponent.saturating_add(scale.unwrap_or(0));
            Number::Real(
                format!("{integer}.{fraction}e{power}")
                    .parse()
                    .unwrap_or(f64::INFINITY),
            )
        } else {
            match self.clean(start..integer_end).parse::<i64>() {
                Ok(value) => Number::Int(value),
                Err(_) => {
                    problem = problem.or(Some("it is too large for an integer"));
                    Number::Int(i64::MAX)
                }
            }
        };
        self.report_number(start, problem);
        self.push(TokenKind::Number(number), start);
    }

    /// A based number (Accellera Verilog-AMS LRM, 2.6.1) such as `8'hFF`:
    /// the digits after the apostrophe at `quote`, in the base it names,
    /// truncated to `size` bits when the digits before the apostrophe give a
    /// size, and read as a two's complement number when the base carries an
    /// `s`.
    fn based_number(&mut self, start: usize, size: Option<Range<usize>>, quote: usize) {
        let base = self.base_at(quote).unwrap_or(10);
        let mut i = quote + 1;
        let signed = matches!(self.byte_at(i), Some(b's' | b'S'));
        if signed {
            i += 1;
        }
        i += 1;
        let after_base = i;
        while self.byte_at(i).is_some_and(is_space) {
            i += 1;
        }
        let mut value = 0u128;
        let mut digits = 0;
        let mut unknown = false;
        while let Some(byte) = self.byte_at(i) {
            if byte == b'_' {
                i += 1;
                continue;
            }
            let digit = if let Some(digit) = digit_value(byte).filter(|digit| *digit < base) {
                u128::from(digit)
            } else if matches!(byte, b'x' | b'X' | b'z' | b'Z' | b'?') && base != 10 {
                unknown = true;
                0
            } else {
                break;
            };
            value = value.wrapping_mul(u128::from(base)).wrapping_add(digit);
            digits += 1;
            i += 1;
        }
        let mut problem = None;
        if digits == 0 {
            i = after_base;
            problem = Some("it has no digits in its base");
        } else {
            if unknown {
                problem = Some("its x and z digits stand for no analog value");
            }
            if self.byte_at(i).is_some_and(is_ident_continue) {
                i = self.ident_end(i);
                problem = problem.or(Some("it runs into the characters of an identifier"));
            }
        }
        self.pos = i;
        let bits = match size {
            Some(range) => match self.clean(range).parse::<u32>() {
                Ok(0) => {
                    problem = problem.or(Some("its size is zero"));
                    32
                }
                Ok(bits) => bits,
                Err(_) => {
                    problem = problem.or(Some("its size is too large"));
                    0
                }
            },
            None => 32,
        };
        if (1..=128).contains(&bits) {
            let mask = if bits == 128 {
                u128::MAX
            } else {
                (1u128 << bits) - 1
            };
            value &= mask;
            if signed && (value >> (bits - 1)) & 1 == 1 {
                value |= !mask;
            }
        }
        let number = match if signed {
            i64::try_from(value as i128)
        } else {
            i64::try_from(value)
        } {
            Ok(value) if i32::try_from(value).is_err() => Number::WideBased(value),
            Ok(value) => Number::Int(value),
            Err(_) => {
                problem = problem.or(Some("it is too large for an integer"));
                Number::Int(i64::MAX)
            }
        };
        self.report_number(start, problem);
        self.push(TokenKind::Number(number), start);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preproc::expand_includes_source;
    use crate::preproc::BytePos;
    use crate::preproc::{expand_includes, Options};
    use crate::scratch::Scratch;

    fn preprocessed(text: &str) -> Preprocessed {
        expand_includes_source("test.va", text, &Options::default()).expect("no include")
    }

    /// Lexes `source`: its tokens without the end of the text, and its
    /// diagnostics.
    fn lexed(source: &Preprocessed) -> (Vec<Token<'_>>, Vec<Diagnostic>) {
        let mut diags = Diagnostics::with_limit(100);
        let mut tokens = super::lex(source, &mut diags);
        tokens.pop();
        (tokens, diags.iter().cloned().collect())
    }

    fn kinds(text: &str) -> Vec<TokenKind> {
        let source = preprocessed(text);
        let (tokens, problems) = lexed(&source);
        assert!(problems.is_empty(), "{problems:?}");
        tokens.into_iter().map(|token| token.kind).collect()
    }

    fn texts(text: &str) -> Vec<String> {
        let source = preprocessed(text);
        let (tokens, problems) = lexed(&source);
        assert!(problems.is_empty(), "{problems:?}");
        tokens.iter().map(|token| token.text.to_owned()).collect()
    }

    fn numbers(text: &str) -> Vec<Number> {
        kinds(text)
            .into_iter()
            .map(|kind| match kind {
                TokenKind::Number(number) => number,
                kind => panic!("not a number: {kind:?}"),
            })
            .collect()
    }

    fn problems(text: &str) -> Vec<Diagnostic> {
        let source = preprocessed(text);
        lexed(&source).1
    }

    fn kinds_of(diagnostics: &[Diagnostic]) -> Vec<Kind> {
        diagnostics
            .iter()
            .map(|diagnostic| diagnostic.kind)
            .collect()
    }

    /// Where each token of `source` starts, and the source it is written
    /// in: `file:line:column "text"`.
    fn places(source: &Preprocessed) -> Vec<String> {
        let (tokens, _) = lexed(source);
        let map = source.source_map();
        tokens
            .iter()
            .map(|token| {
                let loc = map.lookup(token.span.lo).expect("located");
                format!(
                    "{}:{}:{} {:?}",
                    map.file(loc.file).name(),
                    loc.line,
                    loc.column,
                    map.snippet(token.span).expect("in one file")
                )
            })
            .collect()
    }

    fn snippets<'a>(source: &'a Preprocessed, diagnostics: &[Diagnostic]) -> Vec<&'a str> {
        let map = source.source_map();
        diagnostics
            .iter()
            .map(|diagnostic| {
                map.snippet(diagnostic.span.expect("a span"))
                    .expect("in one file")
            })
            .collect()
    }

    #[test]
    fn identifiers_keywords_and_system_names_are_told_apart() {
        use TokenKind::{Ident, Keyword as Kw, SystemName};
        let source =
            "module m2 _a x$y n$657 Module \\busa+index \\-clock \\a*(b+c) $vt $temperature x$vt";
        assert_eq!(
            kinds(source),
            [
                Kw(Keyword::Module),
                Ident,
                Ident,
                Ident,
                Ident,
                Ident,
                Ident,
                Ident,
                Ident,
                SystemName,
                SystemName,
                Ident,
            ]
        );
        assert_eq!(
            texts(source),
            [
                "module",
                "m2",
                "_a",
                "x$y",
                "n$657",
                "Module",
                "busa+index",
                "-clock",
                "a*(b+c)",
                "$vt",
                "$temperature",
                "x$vt",
            ]
        );
    }

    #[test]
    fn an_escaped_identifier_is_its_name_without_the_backslash() {
        let source = preprocessed("\\busa+index \\a*(b+c)\n\\net1/\\net2\r\n\\at-end");
        assert_eq!(
            places(&source),
            [
                "test.va:1:1 \"\\\\busa+index\"",
                "test.va:1:13 \"\\\\a*(b+c)\"",
                "test.va:2:1 \"\\\\net1/\\\\net2\"",
                "test.va:3:1 \"\\\\at-end\"",
            ]
        );
        assert_eq!(
            texts("\\busa+index \\a*(b+c)\n\\net1/\\net2\r\n\\at-end"),
            ["busa+index", "a*(b+c)", "net1/\\net2", "at-end"]
        );
    }

    #[test]
    fn a_number_is_an_integer_a_real_or_a_based_number() {
        use Number::{Int, Real};
        assert_eq!(
            numbers("42 1_000 27_195_000 0"),
            [Int(42), Int(1000), Int(27_195_000), Int(0)]
        );
        assert_eq!(
            numbers("1.2 0.1 2394.26331 1.2E12 1.30e-2 0.1e-0 23E10 29E-2 236.123_763_e-12 1e3"),
            [
                Real(1.2),
                Real(0.1),
                Real(2394.26331),
                Real(1.2e12),
                Real(1.30e-2),
                Real(0.1),
                Real(23e10),
                Real(29e-2),
                Real(236.123_763_e-12),
                Real(1000.0),
            ]
        );
        assert_eq!(
            numbers("1.3u 7k 24.7K 1.5p 5T 2G 3M 4m 6n 7f 8a"),
            [
                Real(1.3e-6),
                Real(7000.0),
                Real(24_700.0),
                Real(1.5e-12),
                Real(5e12),
                Real(2e9),
                Real(3e6),
                Real(4e-3),
                Real(6e-9),
                Real(7e-15),
                Real(8e-18),
            ]
        );
        assert_eq!(
            texts("1_000 236.123_763_e-12 8 'd 6"),
            ["1_000", "236.123_763_e-12", "8 'd 6"]
        );
    }

    #[test]
    fn a_based_number_is_read_in_its_base_with_its_size_and_sign() {
        use Number::Int;
        assert_eq!(
            numbers("8'hFF 4'b1001 'h837FF 'o7460 'D3 4'shF 4'sd15 8 'd 6 32'h12ab_f001 4'b10010"),
            [
                Int(255),
                Int(9),
                Int(0x837FF),
                Int(0o7460),
                Int(3),
                Int(-1),
                Int(-1),
                Int(6),
                Int(0x12ab_f001),
                Int(2),
            ]
        );
        assert_eq!(
            kinds("-4'sd15"),
            [TokenKind::Punct(Punct::Minus), TokenKind::Number(Int(-1))]
        );
    }

    #[test]
    fn a_malformed_number_is_reported_with_the_value_that_reads_from_it() {
        use Number::{Int, Real};
        let cases = [
            ("9.", Real(9.0), "no digit follows its decimal point"),
            (".12", Real(0.12), "no digit precedes its decimal point"),
            (".2e-7", Real(2e-8), "no digit precedes its decimal point"),
            ("4.E3", Real(4000.0), "no digit follows its decimal point"),
            ("34.M", Real(34e6), "no digit follows its decimal point"),
            ("1._5", Real(1.5), "an underscore follows its decimal point"),
            ("1.5e", Real(1.5), "its exponent has no digits"),
            ("5x", Int(5), "it runs into the characters of an identifier"),
            (
                "1.5pF",
                Real(1.5e-12),
                "it runs into the characters of an identifier",
            ),
            ("1P", Int(1), "it runs into the characters of an identifier"),
            (
                "99999999999999999999",
                Int(i64::MAX),
                "it is too large for an integer",
            ),
            ("8'h", Int(0), "it has no digits in its base"),
            ("'h", Int(0), "it has no digits in its base"),
            (
                "12'hx",
                Int(0),
                "its x and z digits stand for no analog value",
            ),
            (
                "4'b01x",
                Int(2),
                "its x and z digits stand for no analog value",
            ),
            (
                "16'sbz",
                Int(0),
                "its x and z digits stand for no analog value",
            ),
            ("0'd3", Int(3), "its size is zero"),
            ("4294967296'h1", Int(1), "its size is too large"),
            (
                "128'hffffffffffffffffffffffffffffffff",
                Int(i64::MAX),
                "it is too large for an integer",
            ),
        ];
        for (text, value, what) in cases {
            let source = preprocessed(text);
            let (tokens, diagnostics) = lexed(&source);
            let [Token {
                kind: TokenKind::Number(found),
                text: written,
                ..
            }] = tokens[..]
            else {
                panic!("{text}: one number token, found {tokens:?}")
            };
            assert_eq!(found, value, "{text}");
            assert_eq!(written, text, "{text}");
            let [diagnostic] = &diagnostics[..] else {
                panic!("{text}: one diagnostic, found {diagnostics:?}")
            };
            assert_eq!(diagnostic.kind, Kind::MalformedNumber, "{text}");
            assert_eq!(
                diagnostic.message,
                format!("{text} is not a number as the LRM writes them: {what}"),
                "{text}"
            );
            assert_eq!(snippets(&source, &diagnostics), [text], "{text}");
        }
    }

    #[test]
    fn a_string_keeps_its_escapes_as_written() {
        assert_eq!(
            texts("\"V\" \"a\\n\\t\\\\\\\"\\101 b\" \"\" \"a \\\" inside\" \"µ\" \"(* not an attribute *)\" \"a\\n\""),
            [
                "V",
                "a\\n\\t\\\\\\\"\\101 b",
                "",
                "a \\\" inside",
                "µ",
                "(* not an attribute *)",
                "a\\n",
            ]
        );
        assert_eq!(
            unescape("a\\n\\t\\\\\\\"\\101\\7 b\\q\\400"),
            "a\n\t\\\"A\u{7} b\\q\0"
        );
        let source = preprocessed("\"abc\" \"d\"");
        assert_eq!(
            places(&source),
            ["test.va:1:1 \"\\\"abc\\\"\"", "test.va:1:7 \"\\\"d\\\"\""]
        );
    }

    #[test]
    fn a_string_that_leaves_its_line_is_not_closed() {
        let source = preprocessed("\"abc\n\"closed\" // \"not a string, a comment\n\"next");
        let (tokens, diagnostics) = lexed(&source);
        assert_eq!(
            tokens.iter().map(|token| token.text).collect::<Vec<_>>(),
            ["abc", "closed", "next"]
        );
        assert_eq!(kinds_of(&diagnostics), [Kind::UnterminatedString; 2]);
        assert_eq!(snippets(&source, &diagnostics), ["\"abc", "\"next"]);
        assert!(problems("\"a\\\"b\" // ends at the escaped quote\n").is_empty());
        assert_eq!(texts("\"a\\\"b\" c"), ["a\\\"b", "c"]);
    }

    #[test]
    fn comments_and_white_space_carry_no_tokens() {
        assert_eq!(
            kinds("a /* one */ b // two\n/* `include \"x.va\" *) (* */ c\t\r\n/* (* *) */ d"),
            [TokenKind::Ident; 4]
        );
    }

    #[test]
    fn an_unterminated_block_comment_is_reported() {
        let source = preprocessed("a /* never closed");
        let (tokens, diagnostics) = lexed(&source);
        assert_eq!(
            tokens.iter().map(|token| token.kind).collect::<Vec<_>>(),
            [TokenKind::Ident]
        );
        assert_eq!(kinds_of(&diagnostics), [Kind::UnterminatedComment]);
        assert_eq!(snippets(&source, &diagnostics), ["/* never closed"]);
        assert!(problems("a /* closed */ b").is_empty());
        assert!(problems("/*/*/").is_empty());
    }

    #[test]
    fn operators_are_taken_as_long_as_possible() {
        let operators = [
            "'{", "<<<", ">>>", "===", "!==", "**", "&&", "||", "==", "!=", "<=", ">=", "<<", ">>",
            "<+", "~&", "~|", "~^", "^~", "+", "-", "*", "/", "%", "!", "~", "&", "|", "^", "<",
            ">", "=", "?", ":", ",", ";", ".", "'", "#", "@", "(", ")", "[", "]", "{", "}",
        ];
        assert_eq!(texts(&operators.join(" ")), operators);
        assert_eq!(
            texts("a<=b<<<c<+d"),
            ["a", "<=", "b", "<<<", "c", "<+", "d"]
        );
        assert_eq!(
            texts("a *) b (* c *)"),
            ["a", "*", ")", "b", "(*", "c", "*)"]
        );
    }

    #[test]
    fn an_attribute_instance_is_two_tokens_around_ordinary_ones() {
        use TokenKind::{Ident, Keyword as Kw, Punct as P, Str};
        assert_eq!(
            kinds("(* desc = \"a *) b\", units = \"V\", n = 1, flag *) wire ;"),
            [
                P(Punct::AttrOpen),
                Ident,
                P(Punct::Assign),
                Str,
                P(Punct::Comma),
                Kw(Keyword::Units),
                P(Punct::Assign),
                Str,
                P(Punct::Comma),
                Ident,
                P(Punct::Assign),
                TokenKind::Number(Number::Int(1)),
                P(Punct::Comma),
                Ident,
                P(Punct::AttrClose),
                Kw(Keyword::Wire),
                P(Punct::Semi),
            ]
        );
        assert_eq!(
            texts("(* desc = \"a *) b\", units = \"V\", n = 1, flag *)"),
            [
                "(*", "desc", "=", "a *) b", ",", "units", "=", "V", ",", "n", "=", "1", ",",
                "flag", "*)"
            ]
        );
        // `(*)` opens an attribute and does not close it: `)` is not `*)`.
        let source = preprocessed("(*)");
        let (tokens, diagnostics) = lexed(&source);
        assert_eq!(
            tokens.iter().map(|token| token.text).collect::<Vec<_>>(),
            ["(*", ")"]
        );
        assert_eq!(kinds_of(&diagnostics), [Kind::UnterminatedAttribute]);
    }

    #[test]
    fn a_nested_opener_opens_nothing_and_the_first_close_ends_the_attribute() {
        assert_eq!(
            texts("(* a (* b *) c *) d"),
            ["(*", "a", "(*", "b", "*)", "c", "*", ")", "d"]
        );
    }

    #[test]
    fn an_apostrophe_and_a_brace_written_together_open_an_assignment_pattern() {
        use Number as N;
        use TokenKind::{Keyword as Kw, Punct as P, Str};
        // `'{` is one token wherever it stands; what follows it is lexed as
        // the ordinary tokens of the expressions in the pattern.
        assert_eq!(
            kinds("noise_table_log('{1, 1e-20, 'hFF, -2, x}, \"t\")"),
            [
                Kw(Keyword::NoiseTableLog),
                P(Punct::LParen),
                P(Punct::PatternOpen),
                TokenKind::Number(N::Int(1)),
                P(Punct::Comma),
                TokenKind::Number(N::Real(1e-20)),
                P(Punct::Comma),
                TokenKind::Number(N::Int(255)),
                P(Punct::Comma),
                P(Punct::Minus),
                TokenKind::Number(N::Int(2)),
                P(Punct::Comma),
                TokenKind::Ident,
                P(Punct::RBrace),
                P(Punct::Comma),
                Str,
                P(Punct::RParen),
            ]
        );
        // An apostrophe apart from a brace is a token of its own, and a
        // based number keeps its reading.
        assert_eq!(
            texts("'{ ' { 'd3 'hFF '{"),
            ["'{", "'", "{", "'d3", "'hFF", "'{"]
        );
        assert_eq!(
            places(&preprocessed("x =\n  '{1, 2}")),
            [
                "test.va:1:1 \"x\"",
                "test.va:1:3 \"=\"",
                "test.va:2:3 \"'{\"",
                "test.va:2:5 \"1\"",
                "test.va:2:6 \",\"",
                "test.va:2:8 \"2\"",
                "test.va:2:9 \"}\"",
            ]
        );
    }

    #[test]
    fn an_attribute_instance_that_is_never_closed_is_reported() {
        let source = preprocessed("a;\n(* x = 1\nmodule m;\n");
        let (tokens, diagnostics) = lexed(&source);
        assert_eq!(
            tokens.iter().map(|token| token.kind).collect::<Vec<_>>(),
            [
                TokenKind::Ident,
                TokenKind::Punct(Punct::Semi),
                TokenKind::Punct(Punct::AttrOpen),
                TokenKind::Ident,
                TokenKind::Punct(Punct::Assign),
                TokenKind::Number(Number::Int(1)),
                TokenKind::Keyword(Keyword::Module),
                TokenKind::Ident,
                TokenKind::Punct(Punct::Semi),
            ]
        );
        assert_eq!(kinds_of(&diagnostics), [Kind::UnterminatedAttribute]);
        assert_eq!(snippets(&source, &diagnostics), ["(* x = 1\nmodule m;\n"]);
    }

    #[test]
    fn a_compiler_directive_left_in_the_text_is_reported_and_left_out() {
        let source = preprocessed(concat!(
            "`ifndef DISCIPLINES_VAMS\n",
            "abstol = `CHARGE_ABSTOL; `\"a `x` macro `\"\n",
            "`endif\n",
        ));
        let (tokens, diagnostics) = lexed(&source);
        assert_eq!(
            tokens.iter().map(|token| token.kind).collect::<Vec<_>>(),
            [
                TokenKind::Ident,
                TokenKind::Keyword(Keyword::Abstol),
                TokenKind::Punct(Punct::Assign),
                TokenKind::Punct(Punct::Semi),
            ]
        );
        assert_eq!(kinds_of(&diagnostics), [Kind::CompilerDirective; 4]);
        assert_eq!(
            diagnostics.iter().map(|d| d.message.as_str()).collect::<Vec<_>>(),
            [
                "the text still holds the compiler directive `ifndef, which the parser cannot read",
                "the text still holds the compiler directive `CHARGE_ABSTOL, which the parser cannot read",
                "the text still holds a macro string, which the parser cannot read",
                "the text still holds the compiler directive `endif, which the parser cannot read",
            ]
        );
        assert_eq!(
            snippets(&source, &diagnostics),
            ["`ifndef", "`CHARGE_ABSTOL", "`\"a `x` macro `\"", "`endif"]
        );
        assert!(problems("\"a string holds `include and `\" none").is_empty());
    }

    #[test]
    fn a_character_that_begins_no_token_is_reported_and_skipped() {
        let source = preprocessed("a é \u{1} b $ \\ `");
        let (tokens, diagnostics) = lexed(&source);
        assert_eq!(
            tokens.iter().map(|token| token.text).collect::<Vec<_>>(),
            ["a", "b"]
        );
        assert_eq!(kinds_of(&diagnostics), [Kind::StrayCharacter; 5]);
        assert_eq!(
            diagnostics
                .iter()
                .map(|d| d.message.as_str())
                .collect::<Vec<_>>(),
            [
                "the character 'é' begins no token",
                "the character '\\u{1}' begins no token",
                "the dollar names no system task or function",
                "the backslash names no identifier",
                "the grave accent names no directive",
            ]
        );
    }

    #[test]
    fn the_end_of_the_text_ends_every_token_left_open() {
        use TokenKind::{Ident, Keyword as Kw, Number as Num, Punct as P, Str, SystemName};
        let open = [
            ("", vec![], None),
            ("\"abc", vec![Str], Some(Kind::UnterminatedString)),
            ("\"a\\", vec![Str], Some(Kind::UnterminatedString)),
            ("/*", vec![], Some(Kind::UnterminatedComment)),
            (
                "(*",
                vec![P(Punct::AttrOpen)],
                Some(Kind::UnterminatedAttribute),
            ),
            ("\\", vec![], Some(Kind::StrayCharacter)),
            (
                "1e",
                vec![Num(Number::Real(1.0))],
                Some(Kind::MalformedNumber),
            ),
            (
                "8'h",
                vec![Num(Number::Int(0))],
                Some(Kind::MalformedNumber),
            ),
            ("`\"never closed", vec![], Some(Kind::CompilerDirective)),
            ("\\a", vec![Ident], None),
            ("$vt", vec![SystemName], None),
            ("module", vec![Kw(Keyword::Module)], None),
        ];
        for (text, kinds, problem) in open {
            let source = preprocessed(text);
            let mut diags = Diagnostics::with_limit(100);
            let tokens = super::lex(&source, &mut diags);
            let mut expected = kinds.clone();
            expected.push(TokenKind::Eof);
            let found: Vec<TokenKind> = tokens.iter().map(|token| token.kind).collect();
            assert_eq!(found, expected, "{text:?}");
            assert_eq!(
                kinds_of(diags.iter().cloned().collect::<Vec<_>>().as_slice()),
                problem.into_iter().collect::<Vec<_>>(),
                "{text:?}"
            );
            let end = tokens.last().expect("the end token");
            assert!(end.span.is_empty(), "{text:?}");
            assert_eq!(end.span.lo, BytePos(text.len()), "{text:?}");
            assert_eq!(end.text, "", "{text:?}");
        }
    }

    #[test]
    fn every_token_is_located_in_the_file_line_and_column_it_came_from() {
        let temp = Scratch::new("lexer-places");
        let leaf = temp.write("mid/leaf.va", "nature Voltage;\n  access = V;\nendnature\n");
        let root = temp.write(
            "top.va",
            "// top 1\n    `include \"mid/leaf.va\"\n// top 3\nmodule top(a);\nendmodule\n",
        );
        let out = expand_includes(&root, &Options::default()).expect("no diagnostic");
        let (tokens, problems) = lexed(&out);
        assert!(problems.is_empty(), "{problems:?}");
        let map = out.source_map();
        let shown = |path: &std::path::Path| path.display().to_string();
        assert_eq!(
            places(&out),
            [
                format!("{}:1:1 {:?}", shown(&leaf), "nature"),
                format!("{}:1:8 {:?}", shown(&leaf), "Voltage"),
                format!("{}:1:15 {:?}", shown(&leaf), ";"),
                format!("{}:2:3 {:?}", shown(&leaf), "access"),
                format!("{}:2:10 {:?}", shown(&leaf), "="),
                format!("{}:2:12 {:?}", shown(&leaf), "V"),
                format!("{}:2:13 {:?}", shown(&leaf), ";"),
                format!("{}:3:1 {:?}", shown(&leaf), "endnature"),
                format!("{}:4:1 {:?}", shown(&root), "module"),
                format!("{}:4:8 {:?}", shown(&root), "top"),
                format!("{}:4:11 {:?}", shown(&root), "("),
                format!("{}:4:12 {:?}", shown(&root), "a"),
                format!("{}:4:13 {:?}", shown(&root), ")"),
                format!("{}:4:14 {:?}", shown(&root), ";"),
                format!("{}:5:1 {:?}", shown(&root), "endmodule"),
            ]
        );
        assert_eq!(map.files().len(), 2);
        for token in &tokens {
            let start = map.lookup(token.span.lo).expect("located");
            let end = map.lookup(BytePos(token.span.hi.0 - 1)).expect("located");
            assert_eq!(start.file, end.file, "{}", token.text);
        }
    }

    #[test]
    fn a_token_an_include_runs_through_is_located_at_both_ends() {
        let temp = Scratch::new("lexer-split");
        let unit = temp.write("unit.va", ".5k");
        let root = temp.write("top.va", "parameter real r = 1`include \"unit.va\";\n");
        let out = expand_includes(&root, &Options::default()).expect("no diagnostic");
        assert_eq!(out.text(), "parameter real r = 1.5k;\n");
        let (tokens, problems) = lexed(&out);
        assert!(problems.is_empty(), "{problems:?}");
        let [.., number, semi] = tokens[..] else {
            panic!("tokens: {tokens:?}")
        };
        assert_eq!((number.text, semi.text), ("1.5k", ";"));
        assert_eq!(number.kind, TokenKind::Number(Number::Real(1500.0)));

        let map = out.source_map();
        let offset = out.text().find("1.5k").expect("the number");
        assert_eq!(out.span_of(offset..offset + 4), None);
        let start = map.lookup(number.span.lo).expect("located");
        let end = map.lookup(BytePos(number.span.hi.0 - 1)).expect("located");
        assert_eq!(map.file(start.file).name(), root.display().to_string());
        assert_eq!((start.line, start.column), (1, 20));
        assert_eq!(map.file(end.file).name(), unit.display().to_string());
        assert_eq!((end.line, end.column), (1, 3));

        let semi = map.lookup(semi.span.lo).expect("located");
        assert_eq!(map.file(semi.file).name(), root.display().to_string());
        assert_eq!((semi.line, semi.column), (1, 39));
    }
}
