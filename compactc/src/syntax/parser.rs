//! Recursive-descent parsing of the declarations of a source text.
//!
//! The parser reads one declaration after another, top to bottom, by the
//! productions of the Accellera Verilog-AMS LRM each function cites. It
//! reads what is in scope of this stage: natures and disciplines, and the
//! declarations of a module, with the constant expressions they hold. The
//! analog behavior of a module, which is not parsed yet, is reported where
//! it starts.
//!
//! # What is wrong
//!
//! A token other than the one a production needs is reported where it
//! stands, as `expected ..., found ...`. The parser then goes on with what
//! it can still read: it skips to the end of the declaration it is in, or
//! past a declaration it cannot read at all, and reports each of them at
//! most once. Nothing it reads makes it panic or loop: every step either
//! consumes a token or ends a construct. An expression is not followed when
//! it nests deeper than [`MAX_DEPTH`] or holds more than [`MAX_OPERATORS`]
//! binary operators, which together bound both the recursion of the parser
//! and the height of the tree it builds.

use crate::preproc::{Diagnostic, Diagnostics, Kind, Preprocessed, Span};

use super::ast::*;
use super::lexer::{unescape, Lexeme};
use super::token::{Keyword, Punct, Token, TokenKind};

/// How deep expressions may nest before the parser stops following them.
const MAX_DEPTH: u32 = 128;

/// How many binary operators one expression may hold before the parser stops
/// following it. A chain such as `a + b + c` is read without recursion but
/// builds a tree as high as it is long, which recursion over the tree, its
/// drop included, has to survive.
const MAX_OPERATORS: u32 = 512;

/// Parses `tokens`, which end with the end of the text, and records what is
/// wrong in `diags`. Returns the declarations, as much of each as it could
/// read.
pub(super) fn parse(
    source: &Preprocessed,
    tokens: &[Lexeme<'_>],
    diags: &mut Diagnostics,
) -> Vec<Item> {
    Parser {
        source,
        tokens,
        pos: 0,
        diags,
        depth: 0,
        operators: 0,
        overflow: false,
    }
    .source_text()
}

/// The precedence of a binary operator, the highest first, as Table 4-3 of
/// the Accellera Verilog-AMS LRM (4.2.2) orders them. The conditional
/// operator is lower than all of these.
fn binary_operator(punct: Punct) -> Option<(u8, BinaryOp)> {
    Some(match punct {
        Punct::Power => (11, BinaryOp::Pow),
        Punct::Star => (10, BinaryOp::Mul),
        Punct::Slash => (10, BinaryOp::Div),
        Punct::Percent => (10, BinaryOp::Rem),
        Punct::Plus => (9, BinaryOp::Add),
        Punct::Minus => (9, BinaryOp::Sub),
        Punct::Shl => (8, BinaryOp::Shl),
        Punct::Shr => (8, BinaryOp::Shr),
        Punct::Ashl => (8, BinaryOp::Ashl),
        Punct::Ashr => (8, BinaryOp::Ashr),
        Punct::Lt => (7, BinaryOp::Lt),
        Punct::Le => (7, BinaryOp::Le),
        Punct::Gt => (7, BinaryOp::Gt),
        Punct::Ge => (7, BinaryOp::Ge),
        Punct::Eq => (6, BinaryOp::Eq),
        Punct::Ne => (6, BinaryOp::Ne),
        Punct::CaseEq => (6, BinaryOp::CaseEq),
        Punct::CaseNe => (6, BinaryOp::CaseNe),
        Punct::Amp => (5, BinaryOp::BitAnd),
        Punct::Caret => (4, BinaryOp::BitXor),
        Punct::Xnor => (4, BinaryOp::BitXnor),
        Punct::Pipe => (3, BinaryOp::BitOr),
        Punct::LogAnd => (2, BinaryOp::LogAnd),
        Punct::LogOr => (1, BinaryOp::LogOr),
        _ => return None,
    })
}

fn unary_operator(punct: Punct) -> Option<UnaryOp> {
    Some(match punct {
        Punct::Plus => UnaryOp::Plus,
        Punct::Minus => UnaryOp::Minus,
        Punct::Bang => UnaryOp::LogicalNot,
        Punct::Tilde => UnaryOp::BitNot,
        Punct::Amp => UnaryOp::ReduceAnd,
        Punct::Nand => UnaryOp::Nand,
        Punct::Pipe => UnaryOp::ReduceOr,
        Punct::Nor => UnaryOp::Nor,
        Punct::Caret => UnaryOp::ReduceXor,
        Punct::Xnor => UnaryOp::Xnor,
        _ => return None,
    })
}

fn port_direction(kind: TokenKind) -> Option<Direction> {
    match kind {
        TokenKind::Keyword(Keyword::Inout) => Some(Direction::Inout),
        TokenKind::Keyword(Keyword::Input) => Some(Direction::Input),
        TokenKind::Keyword(Keyword::Output) => Some(Direction::Output),
        _ => None,
    }
}

fn scalar_type(kind: TokenKind) -> Option<Type> {
    match kind {
        TokenKind::Keyword(Keyword::Integer) => Some(Type::Integer),
        TokenKind::Keyword(Keyword::Real) => Some(Type::Real),
        _ => None,
    }
}

/// Whether a keyword begins, or closes, a declaration: the parser skips up
/// to one of them and no further.
fn structures_declarations(keyword: Keyword) -> bool {
    matches!(
        keyword,
        Keyword::Nature
            | Keyword::Discipline
            | Keyword::Module
            | Keyword::Macromodule
            | Keyword::Endmodule
            | Keyword::Endnature
            | Keyword::Enddiscipline
            | Keyword::Parameter
            | Keyword::Branch
            | Keyword::Inout
            | Keyword::Input
            | Keyword::Output
            | Keyword::Integer
            | Keyword::Real
            | Keyword::Ground
            | Keyword::Analog
            | Keyword::Begin
            | Keyword::End
            | Keyword::Generate
            | Keyword::Endgenerate
            | Keyword::Function
            | Keyword::Endfunction
            | Keyword::Task
            | Keyword::Endtask
            | Keyword::Initial
            | Keyword::Always
            | Keyword::Specify
            | Keyword::Endspecify
    )
}

struct Parser<'t> {
    source: &'t Preprocessed,
    tokens: &'t [Lexeme<'t>],
    pos: usize,
    diags: &'t mut Diagnostics,
    depth: u32,
    /// The binary operators read in the current expression.
    operators: u32,
    /// Set when an expression nests too deep, until the parser has left
    /// that expression: the errors of the levels it leaves are not reported.
    overflow: bool,
}

impl<'t> Parser<'t> {
    /// `source_text ::= { description }` (Accellera Verilog-AMS LRM, A.1.2)
    /// for the descriptions in scope. Attributes before a nature or a
    /// discipline are read and dropped: the grammar has none there
    /// (A.1.6, A.1.7).
    fn source_text(&mut self) -> Vec<Item> {
        let mut items = Vec::new();
        while !self.at_eof() {
            let attributes = self.attributes();
            let item = match self.kind() {
                TokenKind::Keyword(Keyword::Nature) => Some(Item::Nature(self.nature())),
                TokenKind::Keyword(Keyword::Discipline) => {
                    Some(Item::Discipline(self.discipline()))
                }
                TokenKind::Keyword(Keyword::Module | Keyword::Macromodule) => {
                    Some(Item::Module(self.module(attributes)))
                }
                _ => {
                    self.expected("`nature`, `discipline` or `module`");
                    self.skip_item();
                    None
                }
            };
            if let Some(item) = item {
                items.push(item);
            }
        }
        items
    }

    fn nature(&mut self) -> NatureDecl {
        let start = self.pos;
        self.bump();
        let name = self.ident("a nature name");
        let parent = if self.eat_punct(Punct::Colon) {
            Some(self.nature_parent())
        } else {
            None
        };
        self.eat_punct(Punct::Semi);
        let mut attributes = Vec::new();
        while !self.at_keyword(Keyword::Endnature) && !self.at_eof() {
            if let Some(attribute) = self.nature_attribute() {
                attributes.push(attribute);
            }
        }
        self.expect_keyword(Keyword::Endnature, "`endnature`");
        NatureDecl {
            name,
            parent,
            attributes,
            span: self.since(start),
        }
    }

    /// `nature_identifier : parent_nature`, the parent being a nature or
    /// the potential or the flow of a discipline (Accellera Verilog-AMS
    /// LRM, 3.6.1.1, 3.6.2.6).
    fn nature_parent(&mut self) -> NatureParent {
        let name = self
            .ident("the name of a nature, or of a discipline followed by `.potential` or `.flow`");
        if !self.eat_punct(Punct::Dot) {
            return NatureParent::Nature(name);
        }
        let side = if self.eat_keyword(Keyword::Potential) {
            Side::Potential
        } else if self.eat_keyword(Keyword::Flow) {
            Side::Flow
        } else {
            self.expected("`potential` or `flow` after the discipline");
            Side::Potential
        };
        NatureParent::Discipline { name, side }
    }

    /// `nature_attribute_identifier = nature_attribute_expression ;`
    /// (Accellera Verilog-AMS LRM, 3.6.1).
    fn nature_attribute(&mut self) -> Option<NatureAttribute> {
        let start = self.pos;
        let name = self.word("the name of a nature attribute, such as `units` or `abstol`");
        if name.name.is_empty() {
            self.skip_item();
            return None;
        }
        let value = if self.expect_punct(
            Punct::Assign,
            "`=` and a value after the name of the nature attribute",
        ) {
            self.expr("a value for the nature attribute")
        } else {
            self.synchronize(&[Punct::Semi]);
            Expr::missing(self.span())
        };
        self.expect_punct(Punct::Semi, "`;` after the nature attribute");
        Some(NatureAttribute {
            name,
            value,
            span: self.since(start),
        })
    }

    fn discipline(&mut self) -> DisciplineDecl {
        let start = self.pos;
        self.bump();
        let name = self.ident("a discipline name");
        self.eat_punct(Punct::Semi);
        let mut items = Vec::new();
        while !self.at_keyword(Keyword::Enddiscipline) && !self.at_eof() {
            let item = match self.kind() {
                TokenKind::Keyword(Keyword::Potential) => self.binding(Side::Potential),
                TokenKind::Keyword(Keyword::Flow) => self.binding(Side::Flow),
                TokenKind::Keyword(Keyword::Domain) => Some(self.domain_binding()),
                TokenKind::Ident => self.discipline_attribute(),
                _ => {
                    self.expected("a nature binding, `domain` or the name of an attribute");
                    self.skip_item();
                    None
                }
            };
            if let Some(item) = item {
                items.push(item);
            }
        }
        self.expect_keyword(Keyword::Enddiscipline, "`enddiscipline`");
        DisciplineDecl {
            name,
            items,
            span: self.since(start),
        }
    }

    /// `potential` or `flow` followed by the nature it binds, or by `.`,
    /// the attribute it overrides and the value it gives it (Accellera
    /// Verilog-AMS LRM, 3.6.2.1, 3.6.2.5).
    fn binding(&mut self, side: Side) -> Option<DisciplineItem> {
        let start = self.pos;
        self.bump();
        if !self.eat_punct(Punct::Dot) {
            let nature = self.ident("the name of a nature");
            if nature.name.is_empty() {
                self.synchronize(&[Punct::Semi]);
            }
            self.expect_punct(Punct::Semi, "`;` after the nature binding");
            return Some(DisciplineItem::Binding {
                side,
                nature,
                span: self.since(start),
            });
        }
        let attribute = self.word("the name of the nature attribute to override, such as `abstol`");
        if attribute.name.is_empty() {
            self.skip_item();
            return None;
        }
        let value = if self.expect_punct(
            Punct::Assign,
            "`=` and a value after the name of the attribute",
        ) {
            self.expr("a value for the attribute")
        } else {
            self.synchronize(&[Punct::Semi]);
            Expr::missing(self.span())
        };
        self.expect_punct(Punct::Semi, "`;` after the overridden attribute");
        Some(DisciplineItem::Override {
            side,
            attribute,
            value,
            span: self.since(start),
        })
    }

    /// `domain continuous;` or `domain discrete;` (Accellera Verilog-AMS
    /// LRM, 3.6.2.2).
    fn domain_binding(&mut self) -> DisciplineItem {
        let start = self.pos;
        self.bump();
        let value = if self.eat_keyword(Keyword::Continuous) {
            Domain::Continuous
        } else if self.eat_keyword(Keyword::Discrete) {
            Domain::Discrete
        } else {
            self.expected("`continuous` or `discrete` after `domain`");
            return DisciplineItem::Domain {
                value: Domain::Continuous,
                span: self.since(start),
            };
        };
        self.expect_punct(Punct::Semi, "`;` after the domain binding");
        DisciplineItem::Domain {
            value,
            span: self.since(start),
        }
    }

    /// An attribute the model defines for the discipline (Accellera
    /// Verilog-AMS LRM, 3.6.2.7).
    fn discipline_attribute(&mut self) -> Option<DisciplineItem> {
        let start = self.pos;
        let name = self.ident("the name of an attribute of the discipline");
        if name.name.is_empty() {
            self.skip_item();
            return None;
        }
        let value = if self.expect_punct(
            Punct::Assign,
            "`=` and a value after the name of the attribute",
        ) {
            self.expr("a value for the attribute")
        } else {
            self.synchronize(&[Punct::Semi]);
            Expr::missing(self.span())
        };
        self.expect_punct(Punct::Semi, "`;` after the attribute");
        Some(DisciplineItem::Attribute {
            name,
            value,
            span: self.since(start),
        })
    }

    fn module(&mut self, attributes: Vec<Attribute>) -> ModuleDecl {
        let start = self.pos;
        self.bump();
        let name = self.ident("a module name");
        let mut parameters = Vec::new();
        if self.eat_punct(Punct::Hash) {
            self.expect_punct(
                Punct::LParen,
                "`(` after `#`, which opens the parameters of the module header",
            );
            parameters = self.header_parameters();
        }
        let ports = if self.eat_punct(Punct::LParen) {
            self.port_list()
        } else {
            Vec::new()
        };
        if !self.expect_punct(Punct::Semi, "`;` after the module header") {
            self.synchronize(&[]);
        }
        let items = self.module_items();
        self.expect_keyword(Keyword::Endmodule, "`endmodule`");
        ModuleDecl {
            attributes,
            name,
            parameters,
            ports,
            items,
            span: self.since(start),
        }
    }

    /// The `parameter_declaration { , parameter_declaration }` of a module
    /// header (Accellera Verilog-AMS LRM, 6.2), without the parentheses.
    fn header_parameters(&mut self) -> Vec<ParameterDecl> {
        let mut parameters = Vec::new();
        while !self.at_punct(Punct::RParen) && !self.at_eof() {
            if !self.at_keyword(Keyword::Parameter) {
                self.expected("`parameter`, which opens a parameter of the module header");
                self.bump();
                self.synchronize(&[Punct::RParen]);
                continue;
            }
            parameters.push(self.parameter(Vec::new(), true));
            if !self.eat_punct(Punct::Comma) {
                break;
            }
        }
        self.expect_punct(
            Punct::RParen,
            "`)` to close the parameters of the module header",
        );
        parameters
    }

    /// The ports of a module header (Accellera Verilog-AMS LRM, 6.5.1,
    /// 6.5.2.2): bare names, or declarations by direction and discipline.
    /// A bare name that follows a declaration continues it, as the comma of
    /// `input a, b` separates two ports of one declaration.
    fn port_list(&mut self) -> Vec<Port> {
        let mut ports = Vec::new();
        let mut continued: Option<(Vec<Attribute>, Direction, Option<Ident>)> = None;
        while !self.at_punct(Punct::RParen) && !self.at_eof() {
            let mut attributes = self.attributes();
            let start = self.pos;
            let (direction, discipline) = match port_direction(self.kind()) {
                Some(direction) => {
                    self.bump();
                    let discipline = self.optional_discipline();
                    continued = Some((attributes.clone(), direction, discipline.clone()));
                    (Some(direction), discipline)
                }
                None => match &continued {
                    Some((inherited, direction, discipline)) => {
                        let mut all = inherited.clone();
                        all.extend(attributes);
                        attributes = all;
                        (Some(*direction), discipline.clone())
                    }
                    None => (None, None),
                },
            };
            let name = self.ident("a port name");
            ports.push(Port {
                name,
                attributes,
                direction,
                discipline,
                span: self.since(start),
            });
            if !self.eat_punct(Punct::Comma) {
                break;
            }
        }
        self.expect_punct(Punct::RParen, "`,` or `)` after the port");
        ports
    }

    fn module_items(&mut self) -> Vec<ModuleItem> {
        let mut items = Vec::new();
        while !self.at_keyword(Keyword::Endmodule) && !self.at_eof() {
            let attributes = self.attributes();
            let item = match self.kind() {
                kind if port_direction(kind).is_some() => {
                    Some(ModuleItem::Port(self.port_decl(attributes)))
                }
                TokenKind::Keyword(Keyword::Parameter) => {
                    Some(ModuleItem::Parameter(self.parameter(attributes, false)))
                }
                kind if scalar_type(kind).is_some() => {
                    Some(ModuleItem::Variable(self.variable(attributes)))
                }
                TokenKind::Keyword(Keyword::Branch) => {
                    Some(ModuleItem::Branch(self.branch(attributes)))
                }
                TokenKind::Keyword(Keyword::Ground) => {
                    Some(ModuleItem::Ground(self.ground(attributes)))
                }
                TokenKind::Ident if self.peek_kind(1) == TokenKind::Ident => {
                    Some(ModuleItem::Node(self.node_decl(attributes)))
                }
                _ => {
                    self.expected("a declaration");
                    self.skip_item();
                    None
                }
            };
            if let Some(item) = item {
                items.push(item);
            }
        }
        items
    }

    /// `inout`, `input` or `output`, an optional discipline, and the ports
    /// (Accellera Verilog-AMS LRM, 6.5.2.2).
    fn port_decl(&mut self, attributes: Vec<Attribute>) -> PortDecl {
        let start = self.pos;
        let direction = port_direction(self.bump().kind).unwrap_or(Direction::Inout);
        let discipline = self.optional_discipline();
        let ports = self.names("a port name");
        self.expect_punct(Punct::Semi, "`,` or `;` after the ports");
        PortDecl {
            attributes,
            direction,
            discipline,
            ports,
            span: self.since(start),
        }
    }

    /// `discipline_identifier list_of_net_decl_assignments ;` (Accellera
    /// Verilog-AMS LRM, 3.6.3).
    fn node_decl(&mut self, attributes: Vec<Attribute>) -> NodeDecl {
        let start = self.pos;
        let discipline = self.ident("a discipline name");
        let nodes = self.declarators("a node name");
        self.expect_punct(Punct::Semi, "`,` or `;` after the nodes");
        NodeDecl {
            attributes,
            discipline,
            nodes,
            span: self.since(start),
        }
    }

    /// `ground [discipline] list_of_net_identifiers ;` (Accellera
    /// Verilog-AMS LRM, 3.6.4).
    fn ground(&mut self, attributes: Vec<Attribute>) -> GroundDecl {
        let start = self.pos;
        self.bump();
        let discipline = self.optional_discipline();
        let nodes = self.names("a node name");
        self.expect_punct(Punct::Semi, "`,` or `;` after the nodes");
        GroundDecl {
            attributes,
            discipline,
            nodes,
            span: self.since(start),
        }
    }

    /// A `parameter` declaration (Accellera Verilog-AMS LRM, 3.4). In a
    /// module header, where `header` is set, the declaration ends at the
    /// comma that precedes another `parameter`, or at the closing
    /// parenthesis, which the caller reads.
    fn parameter(&mut self, attributes: Vec<Attribute>, header: bool) -> ParameterDecl {
        let start = self.pos;
        self.bump();
        let ty = match scalar_type(self.kind()) {
            Some(ty) => {
                self.bump();
                ty
            }
            None => {
                self.expected("`integer` or `real` after `parameter`");
                Type::Real
            }
        };
        let mut params = Vec::new();
        loop {
            if let Some(parameter) = self.parameter_assignment() {
                params.push(parameter);
            }
            if !self.at_punct(Punct::Comma) {
                break;
            }
            if header && self.peek_kind(1) == TokenKind::Keyword(Keyword::Parameter) {
                break;
            }
            self.bump();
        }
        if !header {
            self.expect_punct(Punct::Semi, "`,` or `;` after the parameter declaration");
        }
        ParameterDecl {
            attributes,
            ty,
            params,
            span: self.since(start),
        }
    }

    /// `parameter_identifier = constant_expression { value_range }`
    /// (Accellera Verilog-AMS LRM, 3.4).
    fn parameter_assignment(&mut self) -> Option<Parameter> {
        let start = self.pos;
        let name = self.ident("a parameter name");
        if name.name.is_empty() {
            self.synchronize(&[Punct::Comma]);
            return None;
        }
        let default = if self.expect_punct(
            Punct::Assign,
            "`=` and a default value after the parameter name",
        ) {
            self.expr("a default value for the parameter")
        } else {
            self.synchronize(&[Punct::Comma]);
            Expr::missing(self.span())
        };
        let ranges = self.value_ranges();
        Some(Parameter {
            name,
            default,
            ranges,
            span: self.since(start),
        })
    }

    fn value_ranges(&mut self) -> Vec<ValueRange> {
        let mut ranges = Vec::new();
        while !self.at_eof() {
            if self.at_keyword(Keyword::From) {
                self.bump();
                ranges.push(ValueRange::From(self.range()));
            } else if self.at_keyword(Keyword::Exclude) {
                self.bump();
                ranges.push(ValueRange::Exclude(self.exclusion()));
            } else {
                break;
            }
        }
        ranges
    }

    /// `value_range_type ( lo : hi )`, with `[` and `]` where the LRM
    /// includes an end (Accellera Verilog-AMS LRM, 3.4.2). Each bound is a
    /// constant expression, `inf` or `-inf`.
    fn range(&mut self) -> Range {
        let start = self.pos;
        let lo_inclusive = match self.kind() {
            TokenKind::Punct(Punct::LBracket) => {
                self.bump();
                Some(true)
            }
            TokenKind::Punct(Punct::LParen) => {
                self.bump();
                Some(false)
            }
            _ => {
                self.expected("`[` or `(` to open the range");
                None
            }
        };
        let Some(lo_inclusive) = lo_inclusive else {
            // Nothing of the range can be read with confidence: its end is
            // left for the declaration to report once.
            self.synchronize(&[Punct::RBracket, Punct::RParen]);
            self.eat_punct(Punct::RBracket);
            self.eat_punct(Punct::RParen);
            let missing = Expr::missing(self.span());
            return Range {
                lo: Bound {
                    value: missing.clone(),
                    inclusive: true,
                },
                hi: Bound {
                    value: missing,
                    inclusive: true,
                },
                span: self.since(start),
            };
        };
        let lo = self.expr("the lower bound of the range");
        if lo.is_missing() {
            self.synchronize(&[Punct::RBracket, Punct::RParen]);
            return Range {
                lo: Bound {
                    value: lo,
                    inclusive: lo_inclusive,
                },
                hi: Bound {
                    value: Expr::missing(self.span()),
                    inclusive: true,
                },
                span: self.since(start),
            };
        }
        let colon = self.expect_punct(Punct::Colon, "`:` between the bounds of the range");
        if !colon {
            self.synchronize(&[Punct::RBracket, Punct::RParen]);
        }
        let hi = if !colon && self.at_range_end() {
            Expr::missing(self.span())
        } else {
            self.expr("the upper bound of the range")
        };
        let hi_inclusive = match self.kind() {
            TokenKind::Punct(Punct::RBracket) => {
                self.bump();
                true
            }
            TokenKind::Punct(Punct::RParen) => {
                self.bump();
                false
            }
            _ if hi.is_missing() => true,
            _ => {
                self.expected("`]` or `)` to close the range");
                true
            }
        };
        Range {
            lo: Bound {
                value: lo,
                inclusive: lo_inclusive,
            },
            hi: Bound {
                value: hi,
                inclusive: hi_inclusive,
            },
            span: self.since(start),
        }
    }

    fn at_range_end(&self) -> bool {
        matches!(
            self.kind(),
            TokenKind::Punct(Punct::RBracket | Punct::RParen)
        )
    }

    /// `exclude constant_expression` or `exclude ( lo : hi )` (Accellera
    /// Verilog-AMS LRM, 3.4.2).
    fn exclusion(&mut self) -> Exclusion {
        if matches!(
            self.kind(),
            TokenKind::Punct(Punct::LBracket | Punct::LParen)
        ) {
            return Exclusion::Range(self.range());
        }
        Exclusion::Value(self.expr("a value after `exclude`"))
    }

    /// An `integer` or `real` declaration (Accellera Verilog-AMS LRM, 3.2).
    fn variable(&mut self, attributes: Vec<Attribute>) -> VarDecl {
        let start = self.pos;
        let ty = scalar_type(self.bump().kind).unwrap_or(Type::Real);
        let vars = self.declarators("a variable name");
        self.expect_punct(Punct::Semi, "`,` or `;` after the variables");
        VarDecl {
            attributes,
            ty,
            vars,
            span: self.since(start),
        }
    }

    /// `branch ( terminal [ , terminal ] ) list_of_branch_identifiers ;`
    /// or a port branch `branch ( < port > ) ...` (Accellera Verilog-AMS
    /// LRM, 3.12).
    fn branch(&mut self, attributes: Vec<Attribute>) -> BranchDecl {
        let start = self.pos;
        self.bump();
        if !self.expect_punct(
            Punct::LParen,
            "`(` and the terminals of the branch after `branch`",
        ) {
            self.synchronize(&[Punct::Semi]);
            self.expect_punct(Punct::Semi, "`;` after the branch declaration");
            return BranchDecl {
                attributes,
                terminals: BranchTerminals::Nets {
                    from: self.missing(),
                    to: None,
                },
                names: Vec::new(),
                span: self.since(start),
            };
        }
        let terminals = if self.eat_punct(Punct::Lt) {
            let port = self.ident("a port name");
            self.expect_punct(Punct::Gt, "`>` after the port name");
            BranchTerminals::Port(port)
        } else {
            let from = self.ident("a net name");
            let to = if self.eat_punct(Punct::Comma) {
                Some(self.ident("a net name"))
            } else {
                None
            };
            BranchTerminals::Nets { from, to }
        };
        if !self.expect_punct(Punct::RParen, "`)` after the terminals of the branch") {
            self.synchronize(&[Punct::Semi]);
            self.expect_punct(Punct::Semi, "`;` after the branch declaration");
            return BranchDecl {
                attributes,
                terminals,
                names: Vec::new(),
                span: self.since(start),
            };
        }
        let names = self.names("a branch name");
        self.expect_punct(Punct::Semi, "`,` or `;` after the branches");
        BranchDecl {
            attributes,
            terminals,
            names,
            span: self.since(start),
        }
    }

    /// The `{ attribute_instance }` before a declaration (Accellera
    /// Verilog-AMS LRM, 2.9.1), flattened in the order they are written.
    fn attributes(&mut self) -> Vec<Attribute> {
        let mut attributes = Vec::new();
        while self.at_punct(Punct::AttrOpen) {
            attributes.extend(self.attribute_instance());
        }
        attributes
    }

    /// `(* attr_spec { , attr_spec } *)`, an `attr_spec` being `attr_name`
    /// or `attr_name = constant_expression` (Accellera Verilog-AMS LRM,
    /// 2.9). An attribute name is any word, a keyword such as `units`
    /// included.
    fn attribute_instance(&mut self) -> Vec<Attribute> {
        self.bump();
        let mut attributes = Vec::new();
        loop {
            if self.at_punct(Punct::AttrClose) || self.at_eof() {
                break;
            }
            let start = self.pos;
            let name = self.word("the name of an attribute");
            if name.name.is_empty() {
                while !self.at_punct(Punct::AttrClose) && !self.at_eof() {
                    self.bump();
                }
                break;
            }
            let value = if self.eat_punct(Punct::Assign) {
                Some(self.expr("a value for the attribute"))
            } else {
                None
            };
            attributes.push(Attribute {
                name,
                value,
                span: self.since(start),
            });
            if !self.eat_punct(Punct::Comma) {
                break;
            }
        }
        self.expect_punct(Punct::AttrClose, "`,` or `*)` after the attribute");
        attributes
    }

    /// The comma-separated `list_of_net_identifiers` or
    /// `list_of_branch_identifiers` of a declaration.
    fn names(&mut self, what: &str) -> Vec<Ident> {
        let mut names = Vec::new();
        loop {
            let name = self.ident(what);
            if name.name.is_empty() {
                self.synchronize(&[Punct::Comma]);
            } else {
                names.push(name);
            }
            if !self.eat_punct(Punct::Comma) {
                break;
            }
        }
        names
    }

    /// The comma-separated declarators of a net or variable declaration,
    /// each with the value the declaration assigns to it (Accellera
    /// Verilog-AMS LRM, 3.2, 3.6.3).
    fn declarators(&mut self, what: &str) -> Vec<Declarator> {
        let mut declarators = Vec::new();
        loop {
            let start = self.pos;
            let name = self.ident(what);
            if name.name.is_empty() {
                self.synchronize(&[Punct::Comma]);
            } else {
                let initial = if self.eat_punct(Punct::Assign) {
                    Some(self.expr("an initial value"))
                } else {
                    None
                };
                declarators.push(Declarator {
                    name,
                    initial,
                    span: self.since(start),
                });
            }
            if !self.eat_punct(Punct::Comma) {
                break;
            }
        }
        declarators
    }

    /// A `constant_expression` (Accellera Verilog-AMS LRM, 4.2) as far as
    /// the declarations hold it: literals, names, calls, the unary and
    /// binary operators with the precedence of Table 4-3, and the
    /// conditional operator, which associates right to left. `what` names
    /// the expression where it is missing.
    fn expr(&mut self, what: &str) -> Expr {
        let start = self.pos;
        self.operators = 0;
        let operand = self.unary(what);
        let expr = self.binary_rest(start, operand, 0);
        if !self.overflow {
            return expr;
        }
        self.overflow = false;
        // Skip from where the expression starts, so that every bracket it
        // opens is counted and a `,` inside one does not end it.
        self.pos = start;
        let span = self.span();
        self.skip_unfollowed_expression();
        Expr::missing(span)
    }

    /// Skips an expression the parser stopped following: past the
    /// parentheses and brackets left open in it, up to the `;` or `,` that
    /// ends it, to a keyword that begins or closes a declaration, or to the
    /// end of the text, none of which it consumes.
    fn skip_unfollowed_expression(&mut self) {
        let mut open = 0usize;
        while !self.at_eof() {
            match self.kind() {
                TokenKind::Punct(Punct::LParen | Punct::LBracket | Punct::LBrace) => open += 1,
                TokenKind::Punct(Punct::RParen | Punct::RBracket | Punct::RBrace) => {
                    open = open.saturating_sub(1)
                }
                TokenKind::Punct(Punct::Semi | Punct::Comma) if open == 0 => return,
                TokenKind::Keyword(keyword) if structures_declarations(keyword) => return,
                _ => {}
            }
            self.bump();
        }
    }

    /// An expression whose binary operators bind at least as strongly as
    /// `min`.
    fn sub_expr(&mut self, min: u8) -> Expr {
        let start = self.pos;
        let operand = self.unary("an expression");
        self.binary_rest(start, operand, min)
    }

    /// Reads the binary operators after `operand`, as strongly as `min`
    /// lets them bind.
    fn binary_rest(&mut self, start: usize, operand: Expr, min: u8) -> Expr {
        let mut lhs = operand;
        while let TokenKind::Punct(punct) = self.kind() {
            if self.overflow {
                break;
            }
            if punct == Punct::Question {
                if min > 0 {
                    break;
                }
                self.bump();
                let then = self.conditional_arm();
                self.expect_punct(
                    Punct::Colon,
                    "`:` between the two alternatives of a conditional expression",
                );
                let otherwise = self.conditional_arm();
                let span = self.since(start);
                lhs = Expr {
                    kind: ExprKind::Conditional {
                        condition: Box::new(lhs),
                        then: Box::new(then),
                        otherwise: Box::new(otherwise),
                    },
                    span,
                };
                continue;
            }
            let Some((precedence, op)) = binary_operator(punct) else {
                break;
            };
            if precedence < min {
                break;
            }
            if self.operators == MAX_OPERATORS {
                self.give_up(format!(
                    "the expression has more than {MAX_OPERATORS} binary operators, more than the parser follows"
                ));
                break;
            }
            self.operators += 1;
            self.bump();
            let rhs = self.sub_expr(precedence + 1);
            let span = self.since(start);
            lhs = Expr {
                kind: ExprKind::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span,
            };
        }
        lhs
    }

    /// One of the two alternatives of a conditional expression, which
    /// nests a level: either may be a conditional in turn.
    fn conditional_arm(&mut self) -> Expr {
        let span = self.span();
        self.nested(|parser| parser.sub_expr(0))
            .unwrap_or_else(|| Expr::missing(span))
    }

    fn unary(&mut self, what: &str) -> Expr {
        let TokenKind::Punct(punct) = self.kind() else {
            return self.primary(what);
        };
        let Some(op) = unary_operator(punct) else {
            return self.primary(what);
        };
        let span = self.span();
        self.nested(|parser| {
            let start = parser.pos;
            parser.bump();
            let operand = parser.unary("an operand");
            Expr {
                kind: ExprKind::Unary {
                    op,
                    operand: Box::new(operand),
                },
                span: parser.since(start),
            }
        })
        .unwrap_or_else(|| Expr::missing(span))
    }

    fn primary(&mut self, what: &str) -> Expr {
        let token = self.token();
        match token.kind {
            TokenKind::Number(number) => {
                self.bump();
                Expr {
                    kind: ExprKind::Number(number),
                    span: token.span,
                }
            }
            TokenKind::Str => {
                self.bump();
                Expr {
                    kind: ExprKind::Str(unescape(token.text)),
                    span: token.span,
                }
            }
            TokenKind::Keyword(Keyword::Inf) => {
                self.bump();
                Expr {
                    kind: ExprKind::Inf,
                    span: token.span,
                }
            }
            TokenKind::Ident | TokenKind::SystemName => {
                self.bump();
                self.name_or_call(token)
            }
            TokenKind::Keyword(_) if self.peek_kind(1) == TokenKind::Punct(Punct::LParen) => {
                self.bump();
                self.name_or_call(token)
            }
            TokenKind::Punct(Punct::LParen) => {
                let span = self.span();
                self.nested(|parser| {
                    let open = parser.pos;
                    parser.bump();
                    let mut inner = parser.sub_expr(0);
                    parser.expect_punct(Punct::RParen, "`)` to close the parenthesized expression");
                    inner.span = parser.since(open);
                    inner
                })
                .unwrap_or_else(|| Expr::missing(span))
            }
            _ => {
                self.expected(what);
                Expr::missing(Span::new(token.span.lo, token.span.lo))
            }
        }
    }

    /// A name on its own, or the call of the function it names, whose
    /// arguments are separated by commas.
    fn name_or_call(&mut self, name: Token<'t>) -> Expr {
        let name = Ident {
            name: name.text.to_owned(),
            span: name.span,
        };
        if !self.at_punct(Punct::LParen) {
            return Expr {
                span: name.span,
                kind: ExprKind::Ident(name),
            };
        }
        let span = name.span;
        let start = self.pos - 1;
        self.nested(|parser| {
            parser.bump();
            let mut args = Vec::new();
            if !parser.at_punct(Punct::RParen) {
                loop {
                    args.push(parser.sub_expr(0));
                    if parser.overflow || !parser.eat_punct(Punct::Comma) {
                        break;
                    }
                }
            }
            parser.expect_punct(Punct::RParen, "`,` or `)` after the arguments of the call");
            let span = parser.since(start);
            Expr {
                kind: ExprKind::Call { callee: name, args },
                span,
            }
        })
        .unwrap_or_else(|| Expr::missing(span))
    }

    /// Reads with `read` what stands one level of nesting down. `None`,
    /// without reading, when that is deeper than [`MAX_DEPTH`]. This is the
    /// only place the depth changes, so every level counted is given back.
    fn nested<T>(&mut self, read: impl FnOnce(&mut Self) -> T) -> Option<T> {
        if self.depth == MAX_DEPTH {
            self.give_up(format!(
                "the expression nests more than {MAX_DEPTH} levels deep, deeper than the parser follows"
            ));
            return None;
        }
        self.depth += 1;
        let read = read(self);
        self.depth -= 1;
        Some(read)
    }

    /// Stops following the current expression, and reports why, once.
    fn give_up(&mut self, message: String) {
        if !self.overflow {
            self.overflow = true;
            let span = self.span();
            self.error(Kind::NestingTooDeep, span, message);
        }
    }

    fn token(&self) -> Token<'t> {
        self.tokens[self.pos].token
    }

    fn kind(&self) -> TokenKind {
        self.tokens[self.pos].token.kind
    }

    fn span(&self) -> Span {
        self.tokens[self.pos].token.span
    }

    /// The kind of the token `ahead` places after the current one; the end
    /// of the text for every token past it.
    fn peek_kind(&self, ahead: usize) -> TokenKind {
        self.tokens
            .get(self.pos + ahead)
            .map_or(TokenKind::Eof, |lexeme| lexeme.token.kind)
    }

    fn bump(&mut self) -> Token<'t> {
        let token = self.token();
        if token.kind != TokenKind::Eof {
            self.pos += 1;
        }
        token
    }

    /// Locate the consumed output range as a whole. Joining token spelling
    /// spans could join an actual argument to a different file's macro body.
    fn since(&self, start: usize) -> Span {
        let first = &self.tokens[start];
        if start == self.pos {
            return Span::new(first.token.span.lo, first.token.span.lo);
        }
        self.source
            .syntax_span(first.output.start..self.tokens[self.pos - 1].output.end)
    }

    /// The name that stands where an identifier is missing: empty, at the
    /// place it was expected.
    fn missing(&self) -> Ident {
        Ident {
            name: String::new(),
            span: Span::new(self.span().lo, self.span().lo),
        }
    }

    fn at_eof(&self) -> bool {
        self.kind() == TokenKind::Eof
    }

    fn at_punct(&self, punct: Punct) -> bool {
        self.kind() == TokenKind::Punct(punct)
    }

    fn at_keyword(&self, keyword: Keyword) -> bool {
        self.kind() == TokenKind::Keyword(keyword)
    }

    fn eat_punct(&mut self, punct: Punct) -> bool {
        if self.at_punct(punct) {
            self.bump();
            true
        } else {
            false
        }
    }

    fn eat_keyword(&mut self, keyword: Keyword) -> bool {
        if self.at_keyword(keyword) {
            self.bump();
            true
        } else {
            false
        }
    }

    fn expect_punct(&mut self, punct: Punct, what: &str) -> bool {
        if self.eat_punct(punct) {
            return true;
        }
        self.expected(what);
        false
    }

    fn expect_keyword(&mut self, keyword: Keyword, what: &str) -> bool {
        if self.eat_keyword(keyword) {
            return true;
        }
        self.expected(what);
        false
    }

    fn error(&mut self, kind: Kind, span: Span, message: impl Into<String>) {
        self.diags
            .push(Diagnostic::error(kind, Some(span), message.into()));
    }

    fn expected(&mut self, what: &str) {
        // What follows an expression given up on is skipped, not read, so
        // nothing missing from it is worth a report.
        if self.overflow {
            return;
        }
        let token = self.token();
        self.error(
            Kind::UnexpectedToken,
            token.span,
            format!("expected {what}, found {}", token.describe()),
        );
    }

    /// A simple identifier. Where none stands, the name is empty and the
    /// error is reported.
    fn ident(&mut self, what: &str) -> Ident {
        if self.kind() == TokenKind::Ident {
            let token = self.bump();
            return Ident {
                name: token.text.to_owned(),
                span: token.span,
            };
        }
        self.expected(what);
        self.missing()
    }

    /// An identifier or a keyword read as a name.
    fn word(&mut self, what: &str) -> Ident {
        if matches!(self.kind(), TokenKind::Ident | TokenKind::Keyword(_)) {
            let token = self.bump();
            return Ident {
                name: token.text.to_owned(),
                span: token.span,
            };
        }
        self.expected(what);
        self.missing()
    }

    /// The discipline that follows a direction or `ground`, when the next
    /// two tokens are both identifiers: the discipline and the first name
    /// after it.
    fn optional_discipline(&mut self) -> Option<Ident> {
        (self.kind() == TokenKind::Ident && self.peek_kind(1) == TokenKind::Ident)
            .then(|| self.ident("a discipline name"))
    }

    /// Skips what the parser cannot read inside a declaration, up to the
    /// next `;`, to any of `stops`, to a keyword that begins or closes a
    /// declaration, or to the end of the text, none of which it consumes.
    fn synchronize(&mut self, stops: &[Punct]) {
        while !self.at_eof() {
            match self.kind() {
                TokenKind::Punct(Punct::Semi) => return,
                TokenKind::Punct(punct) if stops.contains(&punct) => return,
                TokenKind::Keyword(keyword) if structures_declarations(keyword) => return,
                _ => {
                    self.bump();
                }
            }
        }
    }

    /// Skips past a declaration the parser cannot read at all: past the
    /// token in its way, up to the `;` that ends it, which it consumes
    /// too, or up to a keyword that begins another declaration or to the
    /// end of the text.
    fn skip_item(&mut self) {
        if self.at_eof() {
            return;
        }
        self.bump();
        self.synchronize(&[]);
        self.eat_punct(Punct::Semi);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::preproc::expand_includes_source;
    use crate::preproc::testutil::TempDir;
    use crate::preproc::BytePos;
    use crate::preproc::{expand_includes, Options as SourceOptions, Preprocessed, Severity};
    use crate::syntax::lexer;

    use super::super::token::Number;
    use Number::{Int, Real};

    fn preprocessed(text: &str) -> Preprocessed {
        expand_includes_source("test.va", text, &SourceOptions::default()).expect("no include")
    }

    struct Parsed {
        source: Preprocessed,
        items: Vec<Item>,
        diagnostics: Vec<Diagnostic>,
    }

    impl Parsed {
        /// The only module of the text, which holds no diagnostic.
        fn module(&self) -> ModuleDecl {
            assert!(self.diagnostics.is_empty(), "{:?}", self.messages());
            match self.items.as_slice() {
                [Item::Module(module)] => module.clone(),
                items => panic!("one module: {items:?}"),
            }
        }

        fn messages(&self) -> Vec<String> {
            self.diagnostics
                .iter()
                .map(|diagnostic| diagnostic.message.clone())
                .collect()
        }

        fn kinds(&self) -> Vec<Kind> {
            self.diagnostics
                .iter()
                .map(|diagnostic| diagnostic.kind)
                .collect()
        }

        /// The source each diagnostic is anchored to.
        fn anchors(&self) -> Vec<&str> {
            self.diagnostics
                .iter()
                .map(|diagnostic| self.snippet(diagnostic.span.expect("a span")))
                .collect()
        }

        /// The lines and columns the diagnostics are anchored to.
        fn places(&self) -> Vec<(usize, usize)> {
            let map = self.source.source_map();
            self.diagnostics
                .iter()
                .map(|diagnostic| {
                    let loc = map
                        .lookup(diagnostic.span.expect("a span").lo)
                        .expect("located");
                    (loc.line, loc.column)
                })
                .collect()
        }

        fn snippet(&self, span: Span) -> &str {
            self.source.source_map().snippet(span).expect("in one file")
        }
    }

    fn parse(text: &str) -> Parsed {
        let source = preprocessed(text);
        let mut diags = Diagnostics::with_limit(100);
        let items = parse_source(&source, &mut diags);
        Parsed {
            source,
            items,
            diagnostics: diags.iter().cloned().collect(),
        }
    }

    fn parse_source(source: &Preprocessed, diags: &mut Diagnostics) -> Vec<Item> {
        let tokens = lexer::lexemes(source, diags);
        super::parse(source, &tokens, diags)
    }

    fn zero() -> Span {
        Span::new(BytePos(0), BytePos(0))
    }

    fn ident(name: &str) -> Ident {
        Ident {
            name: name.to_owned(),
            span: zero(),
        }
    }

    fn name(ident: &Ident) -> &str {
        &ident.name
    }

    fn names(idents: &[Ident]) -> Vec<&str> {
        idents.iter().map(name).collect()
    }

    /// A port of the module header as one line: its name, direction,
    /// discipline and attribute names.
    fn port_summary(port: &Port) -> String {
        format!(
            "{} {:?} {:?} {:?}",
            name(&port.name),
            port.direction,
            port.discipline.as_ref().map(name),
            attribute_names(&port.attributes)
        )
    }

    fn attribute_names(attributes: &[Attribute]) -> Vec<&str> {
        attributes
            .iter()
            .map(|attribute| name(&attribute.name))
            .collect()
    }

    fn expr(kind: ExprKind) -> Expr {
        Expr { kind, span: zero() }
    }

    fn int(value: i64) -> Expr {
        expr(ExprKind::Number(Int(value)))
    }

    fn real(value: f64) -> Expr {
        expr(ExprKind::Number(Real(value)))
    }

    fn minus(operand: Expr) -> Expr {
        expr(ExprKind::Unary {
            op: UnaryOp::Minus,
            operand: Box::new(operand),
        })
    }

    /// The expression without the spans of its nodes, to compare it with
    /// one written in a test.
    fn shape(expression: &Expr) -> Expr {
        let kind = match &expression.kind {
            ExprKind::Number(number) => ExprKind::Number(*number),
            ExprKind::Str(value) => ExprKind::Str(value.clone()),
            ExprKind::Ident(named) => ExprKind::Ident(ident(&named.name)),
            ExprKind::Inf => ExprKind::Inf,
            ExprKind::Missing => ExprKind::Missing,
            ExprKind::Unary { op, operand } => ExprKind::Unary {
                op: *op,
                operand: Box::new(shape(operand)),
            },
            ExprKind::Binary { op, lhs, rhs } => ExprKind::Binary {
                op: *op,
                lhs: Box::new(shape(lhs)),
                rhs: Box::new(shape(rhs)),
            },
            ExprKind::Conditional {
                condition,
                then,
                otherwise,
            } => ExprKind::Conditional {
                condition: Box::new(shape(condition)),
                then: Box::new(shape(then)),
                otherwise: Box::new(shape(otherwise)),
            },
            ExprKind::Call { callee, args } => ExprKind::Call {
                callee: ident(&callee.name),
                args: args.iter().map(shape).collect(),
            },
        };
        expr(kind)
    }

    /// Whether the expression holds, or is, the expression the parser gave
    /// up on.
    fn holds_missing(expr: &Expr) -> bool {
        match &expr.kind {
            ExprKind::Missing => true,
            ExprKind::Unary { operand, .. } => holds_missing(operand),
            ExprKind::Binary { lhs, rhs, .. } => holds_missing(lhs) || holds_missing(rhs),
            ExprKind::Conditional {
                condition,
                then,
                otherwise,
            } => holds_missing(condition) || holds_missing(then) || holds_missing(otherwise),
            ExprKind::Call { args, .. } => args.iter().any(holds_missing),
            _ => false,
        }
    }

    fn number(expr: &Expr) -> Number {
        match &expr.kind {
            ExprKind::Number(number) => *number,
            kind => panic!("not a number: {kind:?}"),
        }
    }

    fn binary(expr: &Expr) -> (BinaryOp, &Expr, &Expr) {
        match &expr.kind {
            ExprKind::Binary { op, lhs, rhs } => (*op, lhs, rhs),
            kind => panic!("not a binary expression: {kind:?}"),
        }
    }

    fn unary(expr: &Expr) -> (UnaryOp, &Expr) {
        match &expr.kind {
            ExprKind::Unary { op, operand } => (*op, operand),
            kind => panic!("not a unary expression: {kind:?}"),
        }
    }

    fn call(expr: &Expr) -> (&Ident, &[Expr]) {
        match &expr.kind {
            ExprKind::Call { callee, args } => (callee, args),
            kind => panic!("not a call: {kind:?}"),
        }
    }

    fn referred(expr: &Expr) -> &str {
        match &expr.kind {
            ExprKind::Ident(ident) => &ident.name,
            kind => panic!("not a name: {kind:?}"),
        }
    }

    fn conditional(expr: &Expr) -> (&Expr, &Expr, &Expr) {
        match &expr.kind {
            ExprKind::Conditional {
                condition,
                then,
                otherwise,
            } => (condition, then, otherwise),
            kind => panic!("not a conditional expression: {kind:?}"),
        }
    }

    fn parameters(module: &ModuleDecl) -> Vec<&Parameter> {
        module
            .items
            .iter()
            .filter_map(|item| match item {
                ModuleItem::Parameter(declaration) => {
                    Some(declaration.params.iter().collect::<Vec<_>>())
                }
                _ => None,
            })
            .flatten()
            .collect()
    }

    fn bound(value: Expr, inclusive: bool) -> Bound {
        Bound { value, inclusive }
    }

    fn range(lo: Expr, lo_inclusive: bool, hi: Expr, hi_inclusive: bool) -> Range {
        Range {
            lo: bound(lo, lo_inclusive),
            hi: bound(hi, hi_inclusive),
            span: zero(),
        }
    }

    fn from(lo: Expr, lo_inclusive: bool, hi: Expr, hi_inclusive: bool) -> ValueRange {
        ValueRange::From(range(lo, lo_inclusive, hi, hi_inclusive))
    }

    /// The ranges of a parameter without the spans of their nodes.
    fn shapes(ranges: &[ValueRange]) -> Vec<ValueRange> {
        ranges
            .iter()
            .map(|value_range| match value_range {
                ValueRange::From(range) => ValueRange::From(shape_range(range)),
                ValueRange::Exclude(Exclusion::Value(value)) => {
                    ValueRange::Exclude(Exclusion::Value(shape(value)))
                }
                ValueRange::Exclude(Exclusion::Range(range)) => {
                    ValueRange::Exclude(Exclusion::Range(shape_range(range)))
                }
            })
            .collect()
    }

    fn shape_range(range: &Range) -> Range {
        Range {
            lo: bound(shape(&range.lo.value), range.lo.inclusive),
            hi: bound(shape(&range.hi.value), range.hi.inclusive),
            span: zero(),
        }
    }

    #[test]
    fn a_nature_keeps_its_name_its_parent_and_its_attributes() {
        let source = concat!(
            "nature ttl_curr;\n",
            "  units = \"A\";\n",
            "  access = I;\n",
            "  idt_nature = charge;\n",
            "  abstol = 1u;\n",
            "endnature\n",
            "nature ttl_net_curr : ttl_curr\n",
            "endnature\n",
            "nature v : ttl.potential;\n",
            "abstol = 1m;\n",
            "maxval = 12.3;\n",
            "endnature\n",
        );
        let parsed = parse(source);
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.messages());
        let [Item::Nature(base), Item::Nature(alias), Item::Nature(derived)] = &parsed.items[..]
        else {
            panic!("three natures: {:?}", parsed.items)
        };

        assert_eq!(name(&base.name), "ttl_curr");
        assert_eq!(base.parent, None);
        let units = base.attribute("units").expect("units");
        assert_eq!(name(&units.name), "units");
        assert_eq!(shape(&units.value), expr(ExprKind::Str("A".to_owned())));
        assert_eq!(
            base.attributes
                .iter()
                .map(|a| (name(&a.name), shape(&a.value)))
                .collect::<Vec<_>>(),
            [
                ("units", expr(ExprKind::Str("A".to_owned()))),
                ("access", expr(ExprKind::Ident(ident("I")))),
                ("idt_nature", expr(ExprKind::Ident(ident("charge")))),
                ("abstol", real(1e-6)),
            ]
        );
        assert_eq!(base.attribute("ddt_nature"), None);
        assert_eq!(
            (
                parsed.snippet(units.span),
                parsed.snippet(base.attributes[3].span),
                parsed.snippet(base.attributes[3].value.span),
                parsed.snippet(base.name.span),
                parsed.snippet(base.span),
            ),
            (
                "units = \"A\";",
                "abstol = 1u;",
                "1u",
                "ttl_curr",
                "nature ttl_curr;\n  units = \"A\";\n  access = I;\n  idt_nature = charge;\n  abstol = 1u;\nendnature",
            )
        );

        assert_eq!(name(&alias.name), "ttl_net_curr");
        assert!(matches!(
            &alias.parent,
            Some(NatureParent::Nature(parent)) if parent.name == "ttl_curr"
        ));
        assert!(alias.attributes.is_empty());
        assert_eq!(
            parsed.snippet(alias.span),
            "nature ttl_net_curr : ttl_curr\nendnature"
        );

        assert_eq!(name(&derived.name), "v");
        match &derived.parent {
            Some(NatureParent::Discipline { name, side }) => {
                assert_eq!((name.name.as_str(), *side), ("ttl", Side::Potential));
                assert_eq!(parsed.snippet(name.span), "ttl");
            }
            other => panic!("derived from the potential of a discipline: {other:?}"),
        }
        assert_eq!(
            derived
                .attributes
                .iter()
                .map(|a| (name(&a.name), shape(&a.value)))
                .collect::<Vec<_>>(),
            [("abstol", real(1e-3)), ("maxval", real(12.3))]
        );
    }

    #[test]
    fn a_discipline_keeps_its_bindings_its_domain_and_its_attributes() {
        let source = concat!(
            "discipline electrical;\n",
            "  domain continuous;\n",
            "  potential Voltage;\n",
            "  flow Current;\n",
            "  flow.abstol = 10u;\n",
            "  level = 2;\n",
            "enddiscipline\n",
            "discipline domainless\n",
            "enddiscipline\n",
        );
        let parsed = parse(source);
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.messages());
        let [Item::Discipline(electrical), Item::Discipline(domainless)] = &parsed.items[..] else {
            panic!("two disciplines: {:?}", parsed.items)
        };
        assert_eq!(name(&electrical.name), "electrical");
        assert_eq!(electrical.potential().map(name), Some("Voltage"));
        assert_eq!(electrical.flow().map(name), Some("Current"));
        assert_eq!(electrical.domain(), Some(Domain::Continuous));

        let described = |item: &DisciplineItem| match item {
            DisciplineItem::Domain { value, span } => (format!("domain {value:?}"), None, *span),
            DisciplineItem::Binding { side, nature, span } => {
                (format!("binding {side:?} {}", nature.name), None, *span)
            }
            DisciplineItem::Override {
                side,
                attribute,
                value,
                span,
            } => (
                format!("override {side:?} {}", attribute.name),
                Some(shape(value)),
                *span,
            ),
            DisciplineItem::Attribute { name, value, span } => (
                format!("attribute {}", name.name),
                Some(shape(value)),
                *span,
            ),
        };
        let items: Vec<(String, Option<Expr>, &str)> = electrical
            .items
            .iter()
            .map(|item| {
                let (what, value, span) = described(item);
                (what, value, parsed.snippet(span))
            })
            .collect();
        assert_eq!(
            items,
            [
                ("domain Continuous".to_owned(), None, "domain continuous;"),
                (
                    "binding Potential Voltage".to_owned(),
                    None,
                    "potential Voltage;"
                ),
                ("binding Flow Current".to_owned(), None, "flow Current;"),
                (
                    "override Flow abstol".to_owned(),
                    Some(real(1e-5)),
                    "flow.abstol = 10u;"
                ),
                ("attribute level".to_owned(), Some(int(2)), "level = 2;"),
            ]
        );
        assert_eq!(
            parsed.snippet(electrical.span),
            "discipline electrical;\n  domain continuous;\n  potential Voltage;\n  flow Current;\n  flow.abstol = 10u;\n  level = 2;\nenddiscipline"
        );

        assert_eq!(name(&domainless.name), "domainless");
        assert!(domainless.items.is_empty());
        assert_eq!(
            (
                domainless.potential(),
                domainless.flow(),
                domainless.domain()
            ),
            (None, None, None)
        );
    }

    #[test]
    fn a_module_keeps_its_ports_and_the_declarations_of_its_body() {
        let source = concat!(
            "(* desc = \"a resistor\" *)\n",
            "module resistor(p, n);\n",
            "  (* desc = \"positive terminal\" *) inout p, n;\n",
            "  input electrical in1, in2;\n",
            "  electrical p, n;\n",
            "  (* desc = \"an internal node\" *) electrical n1 = 0, n2;\n",
            "  ground gnd;\n",
            "  ground electrical gnd2;\n",
            "  parameter real r = 1k from (0:inf), temp = 27 from [-273.15:inf);\n",
            "  (* units = \"A\" *) integer n = 4, m;\n",
            "  real x, y = 0.5;\n",
            "  branch (p, n) pn;\n",
            "  branch (n1) to_gnd, also_gnd;\n",
            "  branch (<p>) probe_p;\n",
            "endmodule\n",
        );
        let parsed = parse(source);
        let module = parsed.module();
        assert_eq!(name(&module.name), "resistor");
        assert_eq!(
            parsed.snippet(module.span),
            &source[parsed.source.text().find("module").expect("the module")..source.len() - 1]
        );
        assert_eq!(
            module
                .attributes
                .iter()
                .map(|a| (name(&a.name), a.value.as_ref().map(shape)))
                .collect::<Vec<_>>(),
            [("desc", Some(expr(ExprKind::Str("a resistor".to_owned()))))]
        );
        assert!(module.parameters.is_empty());

        let ports: Vec<String> = module.ports.iter().map(port_summary).collect();
        assert_eq!(ports, ["p None None []", "n None None []"]);
        assert_eq!(parsed.snippet(module.ports[1].span), "n");

        let kinds: Vec<String> = module
            .items
            .iter()
            .map(|item| match item {
                ModuleItem::Port(declaration) => {
                    format!(
                        "ports {:?} {}",
                        declaration.direction,
                        names(&declaration.ports).join(",")
                    )
                }
                ModuleItem::Node(declaration) => {
                    format!(
                        "nodes {} {}",
                        declaration.discipline.name,
                        names(
                            &declaration
                                .nodes
                                .iter()
                                .map(|node| node.name.clone())
                                .collect::<Vec<_>>()
                        )
                        .join(",")
                    )
                }
                ModuleItem::Ground(declaration) => format!("ground {}", declaration.nodes.len()),
                ModuleItem::Parameter(declaration) => {
                    format!(
                        "parameter {} {}",
                        declaration.ty.as_str(),
                        declaration.params.len()
                    )
                }
                ModuleItem::Variable(declaration) => {
                    format!(
                        "variable {} {}",
                        declaration.ty.as_str(),
                        declaration.vars.len()
                    )
                }
                ModuleItem::Branch(declaration) => format!("branch {}", declaration.names.len()),
            })
            .collect();
        assert_eq!(
            kinds,
            [
                "ports Inout p,n".to_owned(),
                "ports Input in1,in2".to_owned(),
                "nodes electrical p,n".to_owned(),
                "nodes electrical n1,n2".to_owned(),
                "ground 1".to_owned(),
                "ground 1".to_owned(),
                "parameter real 2".to_owned(),
                "variable integer 2".to_owned(),
                "variable real 2".to_owned(),
                "branch 1".to_owned(),
                "branch 2".to_owned(),
                "branch 1".to_owned(),
            ]
        );
        let item = |index: usize| &module.items[index];
        let ModuleItem::Port(ports) = item(0) else {
            panic!("the ports")
        };
        assert_eq!(ports.discipline, None);
        assert_eq!(attribute_names(&ports.attributes), ["desc"]);
        assert_eq!(
            (
                parsed.snippet(ports.span),
                parsed.snippet(ports.attributes[0].span)
            ),
            ("inout p, n;", "desc = \"positive terminal\"")
        );
        let ModuleItem::Port(inputs) = item(1) else {
            panic!("the inputs")
        };
        assert_eq!(inputs.discipline.as_ref().map(name), Some("electrical"));

        let ModuleItem::Node(nodes) = item(2) else {
            panic!("the nodes")
        };
        assert_eq!(parsed.snippet(nodes.span), "electrical p, n;");
        let ModuleItem::Node(internal) = item(3) else {
            panic!("the internal nodes")
        };
        assert_eq!(attribute_names(&internal.attributes), ["desc"]);
        let [n1, n2] = &internal.nodes[..] else {
            panic!("two nodes")
        };
        assert_eq!(
            (
                name(&n1.name),
                n1.initial.as_ref().map(shape),
                parsed.snippet(n1.span),
            ),
            ("n1", Some(int(0)), "n1 = 0")
        );
        assert_eq!(
            (
                name(&n2.name),
                n2.initial.is_none(),
                parsed.snippet(n2.span)
            ),
            ("n2", true, "n2")
        );

        let ModuleItem::Ground(ground) = item(4) else {
            panic!("the ground")
        };
        assert_eq!(
            (ground.discipline.as_ref().map(name), names(&ground.nodes)),
            (None, vec!["gnd"])
        );
        assert_eq!(parsed.snippet(ground.span), "ground gnd;");
        let ModuleItem::Ground(ground2) = item(5) else {
            panic!("the second ground")
        };
        assert_eq!(
            (ground2.discipline.as_ref().map(name), names(&ground2.nodes)),
            (Some("electrical"), vec!["gnd2"])
        );
        assert_eq!(parsed.snippet(ground2.span), "ground electrical gnd2;");

        let ModuleItem::Parameter(parameters) = item(6) else {
            panic!("the parameters")
        };
        let [r, temp] = &parameters.params[..] else {
            panic!("two parameters")
        };
        assert_eq!(
            (name(&r.name), shape(&r.default), parsed.snippet(r.span)),
            ("r", real(1000.0), "r = 1k from (0:inf)")
        );
        assert_eq!(name(&temp.name), "temp");
        assert_eq!(temp.ranges.len(), 1);
        assert_eq!(
            parsed.snippet(parameters.span),
            "parameter real r = 1k from (0:inf), temp = 27 from [-273.15:inf);"
        );

        let ModuleItem::Variable(integers) = item(7) else {
            panic!("the integers")
        };
        assert_eq!(attribute_names(&integers.attributes), ["units"]);
        assert_eq!(
            integers
                .vars
                .iter()
                .map(|v| (name(&v.name), v.initial.as_ref().map(shape)))
                .collect::<Vec<_>>(),
            [("n", Some(int(4))), ("m", None)]
        );
        assert_eq!(parsed.snippet(integers.span), "integer n = 4, m;");
        let ModuleItem::Variable(reals) = item(8) else {
            panic!("the reals")
        };
        assert_eq!(
            names(
                &reals
                    .vars
                    .iter()
                    .map(|v| v.name.clone())
                    .collect::<Vec<_>>()
            ),
            ["x", "y"]
        );
        assert_eq!(reals.vars[1].initial.as_ref().map(shape), Some(real(0.5)));

        let ModuleItem::Branch(pn) = item(9) else {
            panic!("the branch pn")
        };
        match &pn.terminals {
            BranchTerminals::Nets { from, to } => {
                assert_eq!((name(from), to.as_ref().map(name)), ("p", Some("n")));
            }
            other => panic!("a branch between two nets: {other:?}"),
        }
        assert_eq!(
            (names(&pn.names), parsed.snippet(pn.span)),
            (vec!["pn"], "branch (p, n) pn;")
        );
        let ModuleItem::Branch(grounds) = item(10) else {
            panic!("the branches to ground")
        };
        match &grounds.terminals {
            BranchTerminals::Nets { from, to } => {
                assert_eq!((name(from), to.is_none()), ("n1", true));
            }
            other => panic!("a branch to ground: {other:?}"),
        }
        assert_eq!(names(&grounds.names), ["to_gnd", "also_gnd"]);
        let ModuleItem::Branch(probe) = item(11) else {
            panic!("the port branch")
        };
        assert!(matches!(&probe.terminals, BranchTerminals::Port(port) if port.name == "p"));
        assert_eq!(
            (names(&probe.names), parsed.snippet(probe.span)),
            (vec!["probe_p"], "branch (<p>) probe_p;")
        );
    }

    #[test]
    fn a_module_header_declares_directions_disciplines_and_parameters() {
        let source = concat!(
            "(* top = 1 *) module top #(",
            "parameter real W = 1, L = 2 from [0:inf), parameter integer N = 4",
            ") (input electrical a, (* y = 2 *) b, (* x = 1 *) output c, inout d, e);\n",
            "endmodule\n",
        );
        let parsed = parse(source);
        let module = parsed.module();
        assert_eq!(
            module
                .attributes
                .iter()
                .map(|a| (name(&a.name), a.value.as_ref().map(shape)))
                .collect::<Vec<_>>(),
            [("top", Some(int(1)))]
        );
        let [reals, integers] = &module.parameters[..] else {
            panic!("two parameter declarations: {:?}", module.parameters)
        };
        assert_eq!(
            (
                reals.ty,
                names(
                    &reals
                        .params
                        .iter()
                        .map(|p| p.name.clone())
                        .collect::<Vec<_>>()
                )
            ),
            (Type::Real, vec!["W", "L"])
        );
        assert_eq!(
            (
                integers.ty,
                names(
                    &integers
                        .params
                        .iter()
                        .map(|p| p.name.clone())
                        .collect::<Vec<_>>()
                )
            ),
            (Type::Integer, vec!["N"])
        );
        assert_eq!(reals.params[1].ranges.len(), 1);
        assert_eq!(
            parsed.snippet(reals.span),
            "parameter real W = 1, L = 2 from [0:inf)"
        );

        let ports: Vec<String> = module.ports.iter().map(port_summary).collect();
        assert_eq!(
            ports,
            [
                "a Some(Input) Some(\"electrical\") []",
                "b Some(Input) Some(\"electrical\") [\"y\"]",
                "c Some(Output) None [\"x\"]",
                "d Some(Inout) None []",
                "e Some(Inout) None []",
            ]
        );
        assert_eq!(
            module
                .ports
                .iter()
                .map(|port| parsed.snippet(port.span))
                .collect::<Vec<_>>(),
            ["input electrical a", "b", "output c", "inout d", "e"]
        );
        assert!(module.items.is_empty());
    }

    #[test]
    fn attributes_before_a_nature_or_a_discipline_are_read_and_dropped() {
        let parsed = parse(concat!(
            "(* note = \"x\" *)\n",
            "nature n;\n",
            "endnature\n",
            "(* note *) discipline d;\n",
            "enddiscipline\n",
        ));
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.messages());
        assert_eq!(parsed.items.len(), 2);
        assert_eq!(
            parsed
                .items
                .iter()
                .map(|item| match item {
                    Item::Nature(nature) => name(&nature.name).to_owned(),
                    Item::Discipline(discipline) => name(&discipline.name).to_owned(),
                    other => panic!("a nature and a discipline: {other:?}"),
                })
                .collect::<Vec<_>>(),
            ["n", "d"]
        );
    }

    #[test]
    fn a_module_needs_no_ports_and_may_be_a_macromodule() {
        let parsed = parse("macromodule m;\nendmodule\n");
        let module = parsed.module();
        assert_eq!(name(&module.name), "m");
        assert!(module.ports.is_empty());
        assert!(module.items.is_empty());
        assert!(module.parameters.is_empty());

        let parsed = parse("module m;\nendmodule\n");
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.messages());
        assert_eq!(parsed.snippet(parsed.module().span), "module m;\nendmodule");
    }

    #[test]
    fn attributes_precede_a_declaration_and_are_kept_in_order() {
        let parsed = parse("(* a, b = \"x\", c = -1 *)(* d = 2 *) module m;\n(* e *) parameter real r = 1;\nendmodule\n");
        let module = parsed.module();
        assert_eq!(
            module
                .attributes
                .iter()
                .map(|a| (name(&a.name), a.value.as_ref().map(shape)))
                .collect::<Vec<_>>(),
            [
                ("a", None),
                ("b", Some(expr(ExprKind::Str("x".to_owned())))),
                ("c", Some(minus(int(1)))),
                ("d", Some(int(2))),
            ]
        );
        assert_eq!(parsed.snippet(module.attributes[2].span), "c = -1");
        assert_eq!(parsed.snippet(module.attributes[0].span), "a");
        let [ModuleItem::Parameter(parameters)] = &module.items[..] else {
            panic!("the parameter: {:?}", module.items)
        };
        assert_eq!(attribute_names(&parameters.attributes), ["e"]);
        assert_eq!(parsed.snippet(parameters.attributes[0].span), "e");
        assert_eq!(parsed.snippet(parameters.span), "parameter real r = 1;");
    }

    #[test]
    fn parameters_keep_their_defaults_ranges_and_exclusions() {
        let source = concat!(
            "module m;\n",
            "  parameter real a = 0 from [0:inf) exclude (10:20) exclude 30.5;\n",
            "  parameter integer b = +1 from [-1:+1] exclude 0;\n",
            "  parameter real c = 1 from (1e-3:2*N];\n",
            "  parameter real d = 2 from [1:2] from [3:4];\n",
            "endmodule\n",
        );
        let parsed = parse(source);
        let module = parsed.module();
        let [a, b, c, d] = parameters(&module)[..] else {
            panic!("four parameters")
        };

        assert_eq!((name(&a.name), shape(&a.default)), ("a", int(0)));
        assert_eq!(
            shapes(&a.ranges),
            vec![
                from(int(0), true, expr(ExprKind::Inf), false),
                ValueRange::Exclude(Exclusion::Range(range(int(10), false, int(20), false))),
                ValueRange::Exclude(Exclusion::Value(real(30.5))),
            ]
        );
        let [ValueRange::From(outer), ValueRange::Exclude(Exclusion::Range(excluded)), ValueRange::Exclude(Exclusion::Value(value))] =
            &a.ranges[..]
        else {
            panic!("a `from` range, an excluded range and an excluded value")
        };
        assert_eq!(
            (
                parsed.snippet(outer.span),
                parsed.snippet(outer.lo.value.span),
                parsed.snippet(outer.hi.value.span),
                parsed.snippet(excluded.span),
                parsed.snippet(value.span),
                parsed.snippet(a.default.span),
                parsed.snippet(a.span),
            ),
            (
                "[0:inf)",
                "0",
                "inf",
                "(10:20)",
                "30.5",
                "0",
                "a = 0 from [0:inf) exclude (10:20) exclude 30.5",
            )
        );

        let plus_one = expr(ExprKind::Unary {
            op: UnaryOp::Plus,
            operand: Box::new(int(1)),
        });
        assert_eq!((name(&b.name), shape(&b.default)), ("b", plus_one.clone()));
        assert_eq!(
            shapes(&b.ranges),
            vec![
                from(minus(int(1)), true, plus_one, true),
                ValueRange::Exclude(Exclusion::Value(int(0))),
            ]
        );

        let twice_n = expr(ExprKind::Binary {
            op: BinaryOp::Mul,
            lhs: Box::new(int(2)),
            rhs: Box::new(expr(ExprKind::Ident(ident("N")))),
        });
        assert_eq!(
            shapes(&c.ranges),
            vec![from(real(1e-3), false, twice_n, true)]
        );
        assert_eq!(
            shapes(&d.ranges),
            vec![
                from(int(1), true, int(2), true),
                from(int(3), true, int(4), true)
            ]
        );
    }

    #[test]
    fn an_inverted_range_keeps_both_of_its_bounds() {
        let parsed = parse(concat!(
            "module m;\n",
            "  parameter real x = 1 from [5:1], y = 2 from (-inf:inf), z = 3 from (1:5);\n",
            "endmodule\n",
        ));
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.messages());
        let module = parsed.module();
        let [x, y, z] = parameters(&module)[..] else {
            panic!("three parameters")
        };
        assert_eq!(shapes(&x.ranges), vec![from(int(5), true, int(1), true)]);
        assert_eq!(
            shapes(&y.ranges),
            vec![from(
                minus(expr(ExprKind::Inf)),
                false,
                expr(ExprKind::Inf),
                false
            )]
        );
        assert_eq!(shapes(&z.ranges), vec![from(int(1), false, int(5), false)]);
    }

    #[test]
    fn expressions_follow_the_precedence_and_the_associativity_of_the_lrm() {
        let source = concat!(
            "module m;\n",
            "  parameter real a = 1 + 2 * 3,\n",
            "  b = (1 + 2) * 3,\n",
            "  c = 1 - 2 - 3,\n",
            "  d = 1 < 2 == 3 > 2,\n",
            "  e = 2 ** 3 ** 2,\n",
            "  f = x ? 1 : y ? 2 : 3,\n",
            "  g = sqrt(2) + exp(1) * $vt,\n",
            "  h = -ln(P_K / P_Q),\n",
            "  i = \"a\" == \"b\",\n",
            "  j = 1 & 2 | 3 ^ ~4,\n",
            "  k = !x && y || z;\n",
            "endmodule\n",
        );
        let parsed = parse(source);
        let module = parsed.module();
        let defaults: Vec<&Expr> = parameters(&module)
            .iter()
            .map(|parameter| &parameter.default)
            .collect();
        let [a, b, c, d, e, f, g, h, i, j, k] = defaults[..] else {
            panic!("eleven parameters")
        };

        let (op, lhs, rhs) = binary(a);
        assert_eq!((op, number(lhs)), (BinaryOp::Add, Int(1)));
        assert_eq!(
            (binary(rhs).0, number(binary(rhs).2)),
            (BinaryOp::Mul, Int(3))
        );
        assert_eq!(parsed.snippet(a.span), "1 + 2 * 3");

        let (op, lhs, rhs) = binary(b);
        assert_eq!((op, number(rhs)), (BinaryOp::Mul, Int(3)));
        assert_eq!(binary(lhs).0, BinaryOp::Add);
        assert_eq!(
            (
                parsed.snippet(lhs.span),
                parsed.snippet(binary(lhs).2.span),
                parsed.snippet(b.span)
            ),
            ("(1 + 2)", "2", "(1 + 2) * 3")
        );

        let (_, lhs, rhs) = binary(c);
        assert_eq!(number(rhs), Int(3));
        assert_eq!(
            (binary(lhs).0, number(binary(lhs).2)),
            (BinaryOp::Sub, Int(2))
        );

        let (op, lhs, rhs) = binary(d);
        assert_eq!(op, BinaryOp::Eq);
        assert_eq!((binary(lhs).0, binary(rhs).0), (BinaryOp::Lt, BinaryOp::Gt));

        let (op, lhs, rhs) = binary(e);
        assert_eq!((op, number(rhs)), (BinaryOp::Pow, Int(2)));
        assert_eq!(binary(lhs).0, BinaryOp::Pow);

        let (condition, then, otherwise) = conditional(f);
        assert_eq!((referred(condition), number(then)), ("x", Int(1)));
        assert!(
            matches!(conditional(otherwise).0.kind, ExprKind::Ident(ref ident) if ident.name == "y")
        );
        assert_eq!(parsed.snippet(f.span), "x ? 1 : y ? 2 : 3");

        let (op, lhs, rhs) = binary(g);
        assert_eq!(op, BinaryOp::Add);
        assert_eq!((name(call(lhs).0), call(lhs).1.len()), ("sqrt", 1));
        assert_eq!(number(&call(lhs).1[0]), Int(2));
        assert_eq!(
            (binary(rhs).0, name(call(binary(rhs).1).0)),
            (BinaryOp::Mul, "exp")
        );
        assert_eq!(referred(binary(rhs).2), "$vt");
        assert_eq!(parsed.snippet(call(lhs).0.span), "sqrt");

        let (op, operand) = unary(h);
        assert_eq!(op, UnaryOp::Minus);
        assert_eq!((name(call(operand).0), call(operand).1.len()), ("ln", 1));
        let (op, lhs, rhs) = binary(&call(operand).1[0]);
        assert_eq!(
            (op, referred(lhs), referred(rhs)),
            (BinaryOp::Div, "P_K", "P_Q")
        );
        assert_eq!(parsed.snippet(h.span), "-ln(P_K / P_Q)");

        let (op, lhs, rhs) = binary(i);
        assert_eq!(op, BinaryOp::Eq);
        assert_eq!(
            (&lhs.kind, &rhs.kind),
            (
                &ExprKind::Str("a".to_owned()),
                &ExprKind::Str("b".to_owned())
            )
        );

        let (op, lhs, rhs) = binary(j);
        assert_eq!(op, BinaryOp::BitOr);
        assert_eq!(binary(lhs).0, BinaryOp::BitAnd);
        assert_eq!(binary(rhs).0, BinaryOp::BitXor);
        assert_eq!(unary(binary(rhs).2).0, UnaryOp::BitNot);

        let (op, lhs, rhs) = binary(k);
        assert_eq!(op, BinaryOp::LogOr);
        assert_eq!(binary(lhs).0, BinaryOp::LogAnd);
        assert_eq!(
            (unary(binary(lhs).1).0, referred(unary(binary(lhs).1).1)),
            (UnaryOp::LogicalNot, "x")
        );
        assert_eq!(referred(binary(lhs).2), "y");
        assert_eq!(referred(rhs), "z");
    }

    #[test]
    fn a_malformed_declaration_is_reported_where_it_is() {
        let cases: &[(&str, Vec<&str>)] = &[
            (
                "module m(a",
                vec![
                    "expected `,` or `)` after the port, found the end of the text",
                    "expected `;` after the module header, found the end of the text",
                    "expected `endmodule`, found the end of the text",
                ],
            ),
            (
                "module m(a)\nendmodule",
                vec!["expected `;` after the module header, found `endmodule`"],
            ),
            (
                "module m(a, b;\nendmodule",
                vec!["expected `,` or `)` after the port, found `;`"],
            ),
            (
                "module m #(real W = 1) (a);\nendmodule",
                vec!["expected `parameter`, which opens a parameter of the module header, found `real`"],
            ),
            (
                "module m;\n  electrical a\nendmodule",
                vec!["expected `,` or `;` after the nodes, found `endmodule`"],
            ),
            (
                "module m;\n  electrical a, ;\nendmodule",
                vec!["expected a node name, found `;`"],
            ),
            (
                "module m;\n  inout;\nendmodule",
                vec!["expected a port name, found `;`"],
            ),
            (
                "module m;\n  parameter R = 1;\nendmodule",
                vec!["expected `integer` or `real` after `parameter`, found identifier `R`"],
            ),
            (
                "module m;\n  parameter real r from [0:1];\nendmodule",
                vec!["expected `=` and a default value after the parameter name, found `from`"],
            ),
            (
                "module m;\n  parameter real r = ;\nendmodule",
                vec!["expected a default value for the parameter, found `;`"],
            ),
            (
                "module m;\n  parameter real r = 1 from [0:1;\nendmodule",
                vec!["expected `]` or `)` to close the range, found `;`"],
            ),
            (
                "module m;\n  parameter real r = 1 from [0 1];\nendmodule",
                vec!["expected `:` between the bounds of the range, found number `1`"],
            ),
            (
                "module m;\n  parameter real r = 1 from [;\nendmodule",
                vec!["expected the lower bound of the range, found `;`"],
            ),
            (
                "module m;\n  parameter real r = 1 from [0:;\nendmodule",
                vec!["expected the upper bound of the range, found `;`"],
            ),
            (
                "module m;\n  parameter real r = 1 from 0:1];\nendmodule",
                vec!["expected `[` or `(` to open the range, found number `0`"],
            ),
            (
                "module m;\n  parameter real r = 1 from [0:1) from;\nendmodule",
                vec!["expected `[` or `(` to open the range, found `;`"],
            ),
            (
                "module m;\n  parameter real r = 1 from [0:1] exclude;\nendmodule",
                vec!["expected a value after `exclude`, found `;`"],
            ),
            (
                "module m;\n  parameter real r = 1 from [0:1] exclude",
                vec![
                    "expected a value after `exclude`, found the end of the text",
                    "expected `,` or `;` after the parameter declaration, found the end of the text",
                    "expected `endmodule`, found the end of the text",
                ],
            ),
            (
                "module m;\n  parameter real r = 1 from [0:1]];\nendmodule",
                vec![
                    "expected `,` or `;` after the parameter declaration, found `]`",
                    "expected a declaration, found `]`",
                ],
            ),
            (
                "module m;\n  branch (a, b, c) br;\nendmodule",
                vec!["expected `)` after the terminals of the branch, found `,`"],
            ),
            (
                "module m;\n  branch a b;\nendmodule",
                vec!["expected `(` and the terminals of the branch after `branch`, found identifier `a`"],
            ),
            (
                "module m;\n  analog begin\n    I(p) <+ 1;\n  end\nendmodule",
                vec![
                    "expected a declaration, found `analog`",
                    "expected a declaration, found `begin`",
                    "expected a declaration, found `end`",
                ],
            ),
            (
                "nature n;\n  units \"V\";\nendnature",
                vec!["expected `=` and a value after the name of the nature attribute, found a string"],
            ),
            (
                "nature n\n  units = \"V\"\nendnature",
                vec!["expected `;` after the nature attribute, found `endnature`"],
            ),
            (
                "nature n;\n  units;\nendnature",
                vec!["expected `=` and a value after the name of the nature attribute, found `;`"],
            ),
            (
                "discipline d;\n  potential;\nenddiscipline",
                vec!["expected the name of a nature, found `;`"],
            ),
            (
                "discipline d;\n  domain = 1;\nenddiscipline",
                vec![
                    "expected `continuous` or `discrete` after `domain`, found `=`",
                    "expected a nature binding, `domain` or the name of an attribute, found `=`",
                ],
            ),
            (
                "(* a = 1 b = 2 *) module m;\nendmodule",
                vec![
                    "expected `,` or `*)` after the attribute, found identifier `b`",
                    "expected `nature`, `discipline` or `module`, found identifier `b`",
                ],
            ),
            (
                "(* 1 *) module m;\nendmodule",
                vec!["expected the name of an attribute, found number `1`"],
            ),
            (
                "(* a = 1 module m;\nendmodule",
                vec![
                    "the attribute instance is never closed with `*)`",
                    "expected `,` or `*)` after the attribute, found `module`",
                ],
            ),
            (
                "endmodule module m;\nendmodule",
                vec!["expected `nature`, `discipline` or `module`, found `endmodule`"],
            ),
        ];
        for (text, messages) in cases {
            let parsed = parse(text);
            assert_eq!(parsed.messages(), *messages, "{text}");
            assert!(
                parsed
                    .diagnostics
                    .iter()
                    .all(|diagnostic| diagnostic.severity == Severity::Error),
                "{text}"
            );
            assert_eq!(parsed.anchors().len(), parsed.diagnostics.len(), "{text}");
            let map = parsed.source.source_map();
            for diagnostic in &parsed.diagnostics {
                assert!(
                    map.lookup(diagnostic.span.expect("a span").lo).is_some(),
                    "{text}: {diagnostic}"
                );
            }
        }
    }

    #[test]
    fn a_malformed_declaration_is_anchored_to_the_token_out_of_place() {
        let source = "module m;\n  parameter real r = 1 from [0:1;\n  electrical a b\nendmodule\n";
        let parsed = parse(source);
        assert_eq!(
            parsed.messages(),
            [
                "expected `]` or `)` to close the range, found `;`",
                "expected `,` or `;` after the nodes, found identifier `b`",
                "expected a declaration, found identifier `b`",
            ]
        );
        assert_eq!(parsed.kinds(), [Kind::UnexpectedToken; 3]);
        assert_eq!(parsed.anchors(), [";", "b", "b"]);
        assert_eq!(parsed.places(), [(2, 33), (3, 16), (3, 16)]);
    }

    #[test]
    fn the_parser_goes_on_after_a_declaration_it_cannot_read() {
        let source = concat!(
            "module m;\n",
            "  electrical a\n",
            "  parameter real r = 1;\n",
            "  wire w;\n",
            "  real x;\n",
            "endmodule\n",
            "module broken(a;\nendmodule\n",
            "module good;\nendmodule\n",
        );
        let parsed = parse(source);
        assert_eq!(
            parsed.messages(),
            [
                "expected `,` or `;` after the nodes, found `parameter`",
                "expected a declaration, found `wire`",
                "expected `,` or `)` after the port, found `;`",
            ]
        );
        let [Item::Module(m), Item::Module(broken), Item::Module(good)] = &parsed.items[..] else {
            panic!("three modules: {:?}", parsed.items)
        };
        assert_eq!(
            m.items
                .iter()
                .map(|item| match item {
                    ModuleItem::Node(declaration) =>
                        format!("node {}", declaration.discipline.name),
                    ModuleItem::Parameter(declaration) => format!(
                        "parameter {}",
                        declaration
                            .params
                            .iter()
                            .map(|p| p.name.name.as_str())
                            .collect::<Vec<_>>()
                            .join(",")
                    ),
                    ModuleItem::Variable(declaration) =>
                        format!("variable {}", declaration.ty.as_str()),
                    other => panic!("unexpected item: {other:?}"),
                })
                .collect::<Vec<_>>(),
            ["node electrical", "parameter r", "variable real"]
        );
        assert_eq!(name(&broken.name), "broken");
        assert_eq!(
            names(
                &broken
                    .ports
                    .iter()
                    .map(|port| port.name.clone())
                    .collect::<Vec<_>>()
            ),
            ["a"]
        );
        assert_eq!(name(&good.name), "good");
    }

    #[test]
    fn an_expression_nesting_too_deep_is_reported_once_and_left() {
        let deep = |open: &str, close: &str| {
            format!(
                "module m;\n  parameter real r = {}1{}, s = 2;\nendmodule\n",
                open.repeat(200),
                close.repeat(200)
            )
        };
        let texts = [
            deep("(", ")"),
            deep("f(", ")"),
            format!(
                "module m;\n  parameter real r = {}1, s = 2;\nendmodule\n",
                "-".repeat(200)
            ),
        ];
        for text in &texts {
            let parsed = parse(text);
            assert_eq!(
                parsed.kinds(),
                [Kind::NestingTooDeep],
                "{}",
                &text[..40.min(text.len())]
            );
            assert_eq!(
                parsed.messages(),
                ["the expression nests more than 128 levels deep, deeper than the parser follows"]
            );
            let [Item::Module(module)] = &parsed.items[..] else {
                panic!("one module: {:?}", parsed.items)
            };
            let [r, s] = parameters(module)[..] else {
                panic!("the declaration after the deep one is read too")
            };
            assert!(holds_missing(&r.default), "{}", &text[..40.min(text.len())]);
            assert_eq!((name(&s.name), shape(&s.default)), ("s", int(2)));
        }

        let shallow = format!(
            "module m;\n  parameter real r = {}1{};\nendmodule\n",
            "(".repeat(128),
            ")".repeat(128)
        );
        let parsed = parse(&shallow);
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.messages());
        assert!(!parameters(&parsed.module())[0].default.is_missing());
    }

    #[test]
    fn a_long_chain_of_conditionals_or_operators_is_reported_not_followed() {
        let n = 100_000;
        let texts = [
            format!("{}1{}", "1?".repeat(n), ":1".repeat(n)),
            format!("{}1", "1?1:".repeat(n)),
            format!("1{}", "+1".repeat(n)),
            format!("f(1{}, 3)", "+1".repeat(n)),
            // Within the depth limit, yet with every precedence level at
            // each depth.
            format!(
                "{}1{}",
                "1||1&&1|1^1&1==1<1<<1+1*1**(".repeat(128),
                ")".repeat(128)
            ),
        ];
        for text in &texts {
            let parsed = parse(&format!(
                "module m;\n  parameter real r = {text}, s = 2;\nendmodule\n"
            ));
            assert_eq!(parsed.kinds(), [Kind::NestingTooDeep], "{}", &text[..20]);
            let [Item::Module(module)] = &parsed.items[..] else {
                panic!("one module")
            };
            let [r, s] = parameters(module)[..] else {
                panic!("the declaration after the long one is read too")
            };
            assert!(r.default.is_missing(), "{}", &text[..20]);
            assert_eq!((name(&s.name), shape(&s.default)), ("s", int(2)));
        }

        let longest = format!(
            "module m;\n  parameter real r = 1{};\nendmodule\n",
            "+1".repeat(512)
        );
        let parsed = parse(&longest);
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.messages());
        // Walking the highest tree the parser builds does not overflow.
        assert!(!format!("{:?}", parsed.items.clone()).is_empty());
    }

    #[test]
    fn an_expression_too_deep_does_not_change_how_the_next_ones_are_read() {
        let deep = format!("{}1{}", "(".repeat(200), ")".repeat(200));
        let text = format!(
            "module m;\n{}  parameter real ok = (-f((1)));\nendmodule\n",
            format!("  parameter real r = {deep};\n").repeat(130)
        );
        let parsed = parse(&text);
        let [Item::Module(module)] = &parsed.items[..] else {
            panic!("one module")
        };
        let params = parameters(module);
        assert_eq!(params.len(), 131);
        assert!(!holds_missing(&params[130].default));
    }

    #[test]
    fn a_declaration_an_include_runs_through_keeps_both_of_its_ends() {
        let temp = TempDir::new("parser-split");
        let tail = temp.write("tail.va", " from [0:inf), s = 2;\nendmodule\n");
        let root = temp.write(
            "top.va",
            "module m;\n  parameter real r = 1`include \"tail.va\"",
        );
        let out = expand_includes(&root, &SourceOptions::default()).expect("no diagnostic");
        assert_eq!(
            out.text(),
            "module m;\n  parameter real r = 1 from [0:inf), s = 2;\nendmodule\n"
        );
        let mut diags = Diagnostics::with_limit(100);
        let items = parse_source(&out, &mut diags);
        assert!(diags.is_empty());
        let [Item::Module(module)] = &items[..] else {
            panic!("one module: {items:?}")
        };
        let map = out.source_map();
        assert_eq!(map.snippet(module.span), None);
        let ModuleItem::Parameter(declaration) = &module.items[0] else {
            panic!("the parameter: {:?}", module.items)
        };
        assert_eq!(map.snippet(declaration.span), None);
        let [r, s] = &declaration.params[..] else {
            panic!("two parameters")
        };
        let start = map.lookup(r.span.lo).expect("located");
        let end = map.lookup(BytePos(r.span.hi.0 - 1)).expect("located");
        assert_eq!(map.file(start.file).name(), root.display().to_string());
        assert_eq!((start.line, start.column), (2, 18));
        assert_eq!(map.file(end.file).name(), tail.display().to_string());
        assert_eq!((end.line, end.column), (1, 13));
        assert_eq!(map.snippet(r.default.span), Some("1"));
        let ValueRange::From(outer) = &r.ranges[0] else {
            panic!("a `from` range")
        };
        assert_eq!(map.snippet(outer.span), Some("[0:inf)"));
        assert_eq!(map.snippet(s.span), Some("s = 2"));
    }

    #[test]
    fn a_diagnostic_in_an_included_file_is_anchored_there() {
        let temp = TempDir::new("parser-included");
        let header = temp.write(
            "disc.vams",
            "discipline electrical;\n  potential;\nenddiscipline\n",
        );
        let root = temp.write("top.va", "`include \"disc.vams\"\nmodule m;\nendmodule\n");
        let out = expand_includes(&root, &SourceOptions::default()).expect("no diagnostic");
        let mut diags = Diagnostics::with_limit(100);
        let items = parse_source(&out, &mut diags);
        assert_eq!(items.len(), 2);
        let diagnostics: Vec<Diagnostic> = diags.iter().cloned().collect();
        let [diagnostic] = &diagnostics[..] else {
            panic!("one diagnostic: {diagnostics:?}")
        };
        assert_eq!(diagnostic.kind, Kind::UnexpectedToken);
        assert_eq!(
            diagnostic.message,
            "expected the name of a nature, found `;`"
        );
        let map = out.source_map();
        let loc = map
            .lookup(diagnostic.span.expect("a span").lo)
            .expect("located");
        assert_eq!(map.file(loc.file).name(), header.display().to_string());
        assert_eq!((loc.line, loc.column), (2, 12));
        assert_eq!(map.snippet(diagnostic.span.unwrap()), Some(";"));
        assert_eq!(
            diags.render(map),
            format!(
                "{}:2:12: error: expected the name of a nature, found `;`\n  included from {}:1:1\n",
                header.display(),
                root.display()
            )
        );
    }
}
