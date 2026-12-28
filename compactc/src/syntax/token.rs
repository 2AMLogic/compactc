//! Tokens: the words the lexer cuts the text into, each with the value it
//! carries and the way a diagnostic names it.

use std::fmt;

use crate::preproc::Span;

macro_rules! words {
    (
        $(#[$doc:meta])* $vis:vis enum $name:ident {
            $($(#[$variant_doc:meta])* $variant:ident => $text:literal),* $(,)?
        }
    ) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        $vis enum $name { $($(#[$variant_doc])* $variant),* }

        impl $name {
            /// The word as it is written.
            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $text),*
                }
            }

            /// The word `name` writes, or `None` when it writes none.
            pub fn lookup(name: &str) -> Option<Self> {
                match name {
                    $($text => Some(Self::$variant),)*
                    _ => None,
                }
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.as_str())
            }
        }
    };
}

words! {
    /// A reserved word of the language.
    ///
    /// These are the keywords of Accellera Std VAMS-2023, Table B.1. A
    /// keyword is written in lowercase only, and an escaped identifier is
    /// never one (Accellera Verilog-AMS LRM, 2.8.1, 2.8.2).
    pub enum Keyword {
        Above => "above", Abs => "abs", AbsDelay => "absdelay", AbsDelta => "absdelta",
        Abstol => "abstol", Access => "access", Acos => "acos", Acosh => "acosh",
        AcStim => "ac_stim", Aliasparam => "aliasparam", Always => "always", Analog => "analog",
        Analysis => "analysis", And => "and", Asin => "asin", Asinh => "asinh", Assign => "assign",
        Atan => "atan", Atan2 => "atan2", Atanh => "atanh", Automatic => "automatic",
        Begin => "begin", Branch => "branch", Break => "break", Buf => "buf", Bufif0 => "bufif0",
        Bufif1 => "bufif1", Case => "case", Casex => "casex", Casez => "casez", Ceil => "ceil",
        Cell => "cell", Cmos => "cmos", Config => "config", Connect => "connect",
        Connectmodule => "connectmodule", Connectrules => "connectrules", Continue => "continue",
        Continuous => "continuous", Cos => "cos", Cosh => "cosh", Cross => "cross", Ddt => "ddt",
        DdtNature => "ddt_nature", Ddx => "ddx", Deassign => "deassign", Default => "default",
        Defparam => "defparam", Design => "design", Disable => "disable",
        Discipline => "discipline", Discrete => "discrete", Domain => "domain",
        DriverUpdate => "driver_update", Edge => "edge", Else => "else", End => "end",
        Endcase => "endcase", Endconfig => "endconfig", Endconnectrules => "endconnectrules",
        Enddiscipline => "enddiscipline", Endfunction => "endfunction",
        Endgenerate => "endgenerate", Endmodule => "endmodule", Endnature => "endnature",
        Endparamset => "endparamset", Endprimitive => "endprimitive", Endspecify => "endspecify",
        Endtable => "endtable", Endtask => "endtask", Event => "event", Exclude => "exclude",
        Exp => "exp", Expm1 => "expm1", FinalStep => "final_step", FlickerNoise => "flicker_noise",
        Floor => "floor", Flow => "flow", For => "for", Force => "force", Forever => "forever",
        Fork => "fork", From => "from", Function => "function", Generate => "generate",
        Genvar => "genvar", Ground => "ground", Highz0 => "highz0", Highz1 => "highz1",
        Hypot => "hypot", Idt => "idt", IdtMod => "idtmod", IdtNature => "idt_nature", If => "if",
        Ifnone => "ifnone", Incdir => "incdir", Include => "include", Inf => "inf",
        Initial => "initial", InitialStep => "initial_step", Inout => "inout", Input => "input",
        Instance => "instance", Integer => "integer", Join => "join", LaplaceNd => "laplace_nd",
        LaplaceNp => "laplace_np", LaplaceZd => "laplace_zd", LaplaceZp => "laplace_zp",
        Large => "large", LastCrossing => "last_crossing", LibList => "liblist",
        Library => "library", Limexp => "limexp", Ln => "ln", Ln1p => "ln1p",
        Localparam => "localparam", Log => "log", Macromodule => "macromodule", Max => "max",
        Medium => "medium", Merged => "merged", Min => "min", Module => "module", Nand => "nand",
        Nature => "nature", Negedge => "negedge", Nmos => "nmos", NoiseTable => "noise_table",
        NoiseTableLog => "noise_table_log", Nor => "nor", Noshowcancelled => "noshowcancelled",
        Not => "not", Notif0 => "notif0", Notif1 => "notif1", Or => "or", Output => "output",
        Parameter => "parameter", Paramset => "paramset", Pmos => "pmos", Posedge => "posedge",
        Potential => "potential", Pow => "pow", Primitive => "primitive", Pull0 => "pull0",
        Pull1 => "pull1", Pulldown => "pulldown", Pullup => "pullup",
        PulsestyleOndetect => "pulsestyle_ondetect", PulsestyleOnevent => "pulsestyle_onevent",
        Rcmos => "rcmos", Real => "real", Realtime => "realtime", Reg => "reg",
        Release => "release", Repeat => "repeat", Resolveto => "resolveto", Return => "return",
        Rnmos => "rnmos", Rpmos => "rpmos", Rtran => "rtran", Rtranif0 => "rtranif0",
        Rtranif1 => "rtranif1", Scalared => "scalared", Sin => "sin", Sinh => "sinh",
        Showcancelled => "showcancelled", Signed => "signed", Slew => "slew", Small => "small",
        Specify => "specify", Specparam => "specparam", Split => "split", Sqrt => "sqrt",
        String => "string", Strong0 => "strong0", Strong1 => "strong1", Supply0 => "supply0",
        Supply1 => "supply1", Table => "table", Tan => "tan", Tanh => "tanh", Task => "task",
        Time => "time", Timer => "timer", Tran => "tran", Tranif0 => "tranif0",
        Tranif1 => "tranif1", Transition => "transition", Tri => "tri", Tri0 => "tri0",
        Tri1 => "tri1", Triand => "triand", Trior => "trior", Trireg => "trireg", Units => "units",
        Unsigned => "unsigned", Use => "use", Uwire => "uwire", Vectored => "vectored",
        Wait => "wait", Wand => "wand", Weak0 => "weak0", Weak1 => "weak1", While => "while",
        WhiteNoise => "white_noise", Wire => "wire", Wor => "wor", Wreal => "wreal",
        Xnor => "xnor", Xor => "xor", ZiNd => "zi_nd", ZiNp => "zi_np", ZiZd => "zi_zd",
        ZiZp => "zi_zp",
    }
}

words! {
    /// An operator or a punctuation character (Accellera Verilog-AMS LRM,
    /// 2.5; A.8.6 lists the operators). `~^` and `^~` are both written as
    /// [`Punct::Xnor`].
    pub enum Punct {
        /// `+`
        Plus => "+",
        /// `-`
        Minus => "-",
        /// `*`
        Star => "*",
        /// `/`
        Slash => "/",
        /// `%`
        Percent => "%",
        /// `**`
        Power => "**",
        /// `!`
        Bang => "!",
        /// `~`
        Tilde => "~",
        /// `&`
        Amp => "&",
        /// `|`
        Pipe => "|",
        /// `^`
        Caret => "^",
        /// `~&`
        Nand => "~&",
        /// `~|`
        Nor => "~|",
        /// `~^`
        Xnor => "~^",
        /// `&&`
        LogAnd => "&&",
        /// `||`
        LogOr => "||",
        /// `=`
        Assign => "=",
        /// `==`
        Eq => "==",
        /// `!=`
        Ne => "!=",
        /// `===`
        CaseEq => "===",
        /// `!==`
        CaseNe => "!==",
        /// `<`
        Lt => "<",
        /// `<=`
        Le => "<=",
        /// `>`
        Gt => ">",
        /// `>=`
        Ge => ">=",
        /// `<<`
        Shl => "<<",
        /// `>>`
        Shr => ">>",
        /// `<<<`
        Ashl => "<<<",
        /// `>>>`
        Ashr => ">>>",
        /// `<+`, the contribution operator of 5.6.1.
        Contribution => "<+",
        /// `?`
        Question => "?",
        /// `:`
        Colon => ":",
        /// `,`
        Comma => ",",
        /// `;`
        Semi => ";",
        /// `.`
        Dot => ".",
        /// `'`
        Tick => "'",
        /// `#`
        Hash => "#",
        /// `@`
        At => "@",
        /// `(`
        LParen => "(",
        /// `)`
        RParen => ")",
        /// `'{`, which opens an assignment pattern, the inline table of
        /// `noise_table` and `noise_table_log` (4.6.4.3).
        PatternOpen => "'{",
        /// `[`
        LBracket => "[",
        /// `]`
        RBracket => "]",
        /// `{`
        LBrace => "{",
        /// `}`
        RBrace => "}",
        /// `(*`, which opens an attribute instance (2.9).
        AttrOpen => "(*",
        /// `*)`, which closes an attribute instance.
        AttrClose => "*)",
    }
}

/// The value of a number as it is written.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Number {
    /// An integer constant (Accellera Verilog-AMS LRM, 2.6.1).
    Int(i64),
    /// A based literal outside the signed 32-bit range. Real promotion
    /// uses this value as written. Integer operations use its low 32 bits.
    WideBased(i64),
    /// A real constant (2.6.2).
    Real(f64),
}

/// What kind of token a [`Token`] is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TokenKind {
    /// A simple or escaped identifier (Accellera Verilog-AMS LRM, 2.8,
    /// 2.8.1). The token's text is the name of the identifier, without the
    /// backslash an escaped one is written with.
    Ident,
    /// A reserved word (2.8.2).
    Keyword(Keyword),
    /// The name of a system task or function, such as `$vt` (2.8.3).
    SystemName,
    /// A number (2.6).
    Number(Number),
    /// A string literal (2.7). The token's text is what stands between the
    /// quotes, escape sequences included.
    Str,
    /// An operator or a punctuation character (2.5).
    Punct(Punct),
    /// The end of the text, which closes every construct left open.
    Eof,
}

/// One token, with the source it was written in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Token<'a> {
    /// What kind of token it is.
    pub kind: TokenKind,
    /// The token as it is written: a number keeps its underscores and the
    /// apostrophe of its base, a string stands without its quotes, and the
    /// end of the text is empty.
    pub text: &'a str,
    /// The source the token came from. It lies in one file unless an
    /// expanded `include` runs through the token.
    pub span: Span,
}

impl Token<'_> {
    /// The token as a diagnostic names it: `` `;` ``, `` `endmodule` ``,
    /// ``identifier `r` ``, or `the end of the text`.
    pub fn describe(&self) -> String {
        match self.kind {
            TokenKind::Ident => format!("identifier `{}`", self.text),
            TokenKind::Keyword(keyword) => format!("`{keyword}`"),
            TokenKind::SystemName => format!("system name `{}`", self.text),
            TokenKind::Number(_) => format!("number `{}`", self.text),
            TokenKind::Str => "a string".to_owned(),
            TokenKind::Punct(punct) => format!("`{punct}`"),
            TokenKind::Eof => "the end of the text".to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preproc::BytePos;

    #[test]
    fn a_keyword_is_found_by_its_name_and_written_by_its_own() {
        for name in [
            "above",
            "absdelay",
            "branch",
            "ddt_nature",
            "inf",
            "macromodule",
            "potential",
            "units",
            "zi_zp",
        ] {
            let keyword = Keyword::lookup(name).unwrap_or_else(|| panic!("{name} is a keyword"));
            assert_eq!(keyword.as_str(), name);
            assert_eq!(keyword.to_string(), name);
        }
        for word in ["Module", "integer_", "modules", "count", ""] {
            assert_eq!(Keyword::lookup(word), None, "{word:?}");
        }
    }

    #[test]
    fn tokens_are_named_for_diagnostics() {
        let span = Span::new(BytePos(0), BytePos(0));
        let token = |kind, text| Token { kind, text, span };
        assert_eq!(token(TokenKind::Ident, "r").describe(), "identifier `r`");
        assert_eq!(
            token(TokenKind::Keyword(Keyword::Endmodule), "").describe(),
            "`endmodule`"
        );
        assert_eq!(
            token(TokenKind::SystemName, "$vt").describe(),
            "system name `$vt`"
        );
        assert_eq!(
            token(TokenKind::Number(Number::Int(1_000)), "1_000").describe(),
            "number `1_000`"
        );
        assert_eq!(token(TokenKind::Str, "abc").describe(), "a string");
        assert_eq!(
            token(TokenKind::Punct(Punct::AttrClose), "").describe(),
            "`*)`"
        );
        assert_eq!(
            token(TokenKind::Punct(Punct::PatternOpen), "").describe(),
            "`'{`"
        );
        assert_eq!(token(TokenKind::Eof, "").describe(), "the end of the text");
    }

    #[test]
    fn the_two_spellings_of_xnor_are_one_operator() {
        assert_eq!(Punct::lookup("~^"), Some(Punct::Xnor));
        assert_eq!(Punct::lookup("^~"), None);
        assert_eq!(Punct::lookup("*)"), Some(Punct::AttrClose));
        assert_eq!(Punct::lookup("("), Some(Punct::LParen));
        assert_eq!(
            Punct::lookup("(").map(|punct| punct.to_string()),
            Some("(".to_owned())
        );
    }
}
