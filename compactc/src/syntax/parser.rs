//! Recursive-descent parsing of the declarations and the analog behavior of
//! a source text.
//!
//! The parser reads one declaration after another, top to bottom, by the
//! productions of the Accellera Verilog-AMS LRM each function cites. It
//! reads what is in scope of this stage: natures and disciplines, the
//! declarations of a module with the constant expressions they hold, and the
//! analog block of the module: its statements, the blocks and conditions
//! that nest them, and the contributions and expressions they hold. An
//! assignment pattern `'{ ... }` is read as an expression that holds its
//! entries as a list (Accellera Verilog-AMS LRM, 4.6.4.3). Which name
//! stands for what, and of what type it is, and where a pattern may stand,
//! is for the stage that resolves them.
//!
//! # What is wrong
//!
//! A token other than the one a production needs is reported where it
//! stands, as `expected ..., found ...`. The parser then goes on with what
//! it can still read: it skips to the end of the declaration or the
//! statement it is in, or past one it cannot read at all, and reports each
//! of them once. A construct of the analog language it does not read, such
//! as a `forever` loop, is reported as [`Kind::Unsupported`] where it
//! starts, skipped whole, and kept in the tree. Nothing it reads makes it
//! panic or loop: every step either consumes a token or ends a construct.
//! An expression is not followed when it nests deeper than [`MAX_DEPTH`]
//! or holds more than [`MAX_OPERATORS`] binary operators, and a statement
//! that nests deeper than [`MAX_STATEMENT_DEPTH`] is not read; together
//! these bound both the recursion of the parser and the height of the tree
//! it builds.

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

/// How deep statements may nest before the parser stops reading them, as
/// [`MAX_DEPTH`] bounds expressions: a block, an `if` or a `case` inside
/// another counts a level. An `else if` is part of the `if` it continues
/// and counts none.
const MAX_STATEMENT_DEPTH: u32 = 128;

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
        statement_depth: 0,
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

/// Reserved function and operator names that may start an analog primary
/// (Accellera Verilog-AMS LRM, A.8.2, A.8.4). Event functions belong to
/// the event-control grammar (A.6.5).
fn is_analog_callee(keyword: Keyword) -> bool {
    use Keyword::*;
    matches!(
        keyword,
        // Mathematical functions
        Ln | Ln1p | Log | Exp | Expm1 | Sqrt | Min | Max | Abs | Pow | Floor | Ceil
            | Sin | Cos | Tan | Asin | Acos | Atan | Atan2 | Hypot | Sinh | Cosh | Tanh
            | Asinh | Acosh | Atanh
            // Filters and derivatives
            | Ddt | Ddx | Idt | IdtMod | AbsDelay | Transition | Slew | LastCrossing
            | Limexp | LaplaceZd | LaplaceZp | LaplaceNp | LaplaceNd | ZiZp | ZiZd | ZiNp | ZiNd
            // Analysis, small-signal and branch access functions
            | Analysis | AcStim | WhiteNoise | FlickerNoise | NoiseTable | NoiseTableLog
            | Potential | Flow
    )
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

/// Whether a keyword closes the statements the parser reads, or ends the
/// construct they stand in: the parser stops at one without consuming it,
/// and the construct that is open reports what it found.
fn closes_statements(keyword: Keyword) -> bool {
    matches!(keyword, Keyword::End | Keyword::Else | Keyword::Endcase) || ends_analog_item(keyword)
}

/// Boundaries outside the statement grammar. Even an incomplete analog
/// function or compound statement must leave these for the enclosing parser.
fn ends_analog_item(keyword: Keyword) -> bool {
    matches!(
        keyword,
        Keyword::Module
            | Keyword::Macromodule
            | Keyword::Nature
            | Keyword::Discipline
            | Keyword::Endmodule
            | Keyword::Analog
            | Keyword::Endfunction
            | Keyword::Endtask
            | Keyword::Endgenerate
            | Keyword::Endnature
            | Keyword::Enddiscipline
            | Keyword::Endprimitive
    )
}

/// Whether a keyword ends the statements of a block or of a case: one that
/// closes them, or one that begins or closes a declaration, which no
/// statement starts with and up to which a statement left unread is
/// skipped. `begin` begins a statement, a block. At such a keyword the
/// parser stops asking for statements, so it never asks twice at one token.
fn ends_statements(keyword: Keyword) -> bool {
    closes_statements(keyword) || (structures_declarations(keyword) && keyword != Keyword::Begin)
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
    /// The statements the parser is inside.
    statement_depth: u32,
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
                TokenKind::Keyword(Keyword::Parameter | Keyword::Localparam) => {
                    Some(ModuleItem::Parameter(self.parameter(attributes, false)))
                }
                TokenKind::Keyword(Keyword::Aliasparam) => {
                    Some(ModuleItem::Alias(self.alias(attributes)))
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
                TokenKind::Keyword(Keyword::Analog)
                    if self.peek_kind(1) == TokenKind::Keyword(Keyword::Function) =>
                {
                    Some(self.analog_function(attributes))
                }
                TokenKind::Keyword(Keyword::Analog) => {
                    Some(ModuleItem::Analog(self.analog(attributes)))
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

    /// `aliasparam alias_identifier = parameter_identifier ;` (Accellera
    /// Verilog-AMS LRM, 3.4.7). A system parameter as the target is not read.
    fn alias(&mut self, attributes: Vec<Attribute>) -> AliasDecl {
        let start = self.pos;
        self.bump();
        let name = self.ident("a name for the alias");
        let mut target = Ident {
            name: String::new(),
            span: self.span(),
        };
        if self.expect_punct(Punct::Assign, "`=` after the name of the alias") {
            target = self.ident("the name of a parameter of the module");
        }
        if target.name.is_empty() {
            self.synchronize(&[Punct::Semi]);
            self.eat_punct(Punct::Semi);
        } else {
            self.expect_punct(Punct::Semi, "`;` after the alias declaration");
        }
        AliasDecl {
            attributes,
            name,
            target,
            span: self.since(start),
        }
    }

    /// A `parameter` or `localparam` declaration (Accellera Verilog-AMS LRM,
    /// 3.4). In a
    /// module header, where `header` is set, the declaration ends at the
    /// comma that precedes another `parameter`, or at the closing
    /// parenthesis, which the caller reads.
    fn parameter(&mut self, attributes: Vec<Attribute>, header: bool) -> ParameterDecl {
        let start = self.pos;
        let local = self.bump().kind == TokenKind::Keyword(Keyword::Localparam);
        let ty = match scalar_type(self.kind()) {
            Some(ty) => {
                self.bump();
                ty
            }
            None => {
                self.expected(if local {
                    "`integer` or `real` after `localparam`"
                } else {
                    "`integer` or `real` after `parameter`"
                });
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
            local,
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

    /// `analog_construct ::= analog analog_statement | analog initial
    /// analog_function_statement` (Accellera Verilog-AMS LRM, 5.2, A.6.2).
    /// The statement is read the same way in both; that an `analog initial`
    /// block holds no contribution and no access function (5.2.1) is for
    /// resolution to check.
    fn analog(&mut self, attributes: Vec<Attribute>) -> AnalogBlock {
        let start = self.pos;
        self.bump();
        let initial = self.eat_keyword(Keyword::Initial);
        let statement = self.statement();
        AnalogBlock {
            attributes,
            initial,
            statement,
            span: self.since(start),
        }
    }

    /// An `analog function` declaration (Accellera Verilog-AMS LRM,
    /// 4.7.1, A.2.6): `analog function`, the type of the return value when
    /// it is written, the name of the function and a semicolon; then the
    /// declarations of the arguments, of the parameters and of the
    /// variables; then the one statement of the body; then `endfunction`.
    /// The type of an argument is the one a declaration of the body gives
    /// its name (4.7.1), which is for resolution to find.
    fn analog_function(&mut self, attributes: Vec<Attribute>) -> ModuleItem {
        let start = self.pos;
        self.bump();
        self.bump();
        let returns = match scalar_type(self.kind()) {
            Some(ty) => {
                self.bump();
                ty
            }
            None => Type::Real,
        };
        let name = self.ident("a function name");
        if !self.expect_punct(Punct::Semi, "`;` after the name of the analog function") {
            // A list in parentheses is no analog header (A.2.6): it is
            // skipped with the rest of the header, and the body is read
            // after it.
            while self.at_punct(Punct::LParen) {
                let mut open = 0usize;
                while !self.at_eof() {
                    match self.kind() {
                        TokenKind::Punct(Punct::LParen) => open += 1,
                        TokenKind::Punct(Punct::RParen) => open -= 1,
                        _ => {}
                    }
                    self.bump();
                    if open == 0 {
                        break;
                    }
                }
            }
            self.synchronize(&[Punct::Semi]);
            self.eat_punct(Punct::Semi);
        }
        let mut arguments = Vec::new();
        let mut declarations = Vec::new();
        let mut statement = None;
        while !self.at_eof() && !matches!(self.kind(), TokenKind::Keyword(k) if ends_analog_item(k))
        {
            let attributes = self.attributes();
            let kind = self.kind();
            if !(port_direction(kind).is_some()
                || matches!(kind, TokenKind::Keyword(Keyword::Parameter))
                || scalar_type(kind).is_some())
            {
                statement = Some(self.statement_with_attributes(attributes));
                break;
            }
            match kind {
                _ if port_direction(kind).is_some() => {
                    let at = self.pos;
                    let direction = port_direction(self.bump().kind).unwrap_or(Direction::Inout);
                    loop {
                        let name = self.ident("an argument name");
                        let span = self.since(at);
                        if name.name.is_empty() {
                            self.synchronize(&[Punct::Comma]);
                        } else {
                            arguments.push(FunctionArgument {
                                direction,
                                name,
                                span,
                            });
                        }
                        if !self.eat_punct(Punct::Comma) {
                            break;
                        }
                    }
                    self.expect_punct(Punct::Semi, "`,` or `;` after the arguments");
                }
                TokenKind::Keyword(Keyword::Parameter) => {
                    declarations.push(BlockItem::Parameter(self.parameter(attributes, false)));
                }
                _ => declarations.push(BlockItem::Variable(self.variable(attributes))),
            }
        }
        let statement = statement.unwrap_or_else(|| {
            if !self.at_eof() {
                self.expected("the statement of the analog function");
            }
            let span = self.span();
            Stmt {
                kind: StmtKind::Invalid,
                span: Span::new(span.lo, span.lo),
                attributes: Vec::new(),
            }
        });
        self.expect_keyword(
            Keyword::Endfunction,
            "`endfunction` to close the analog function",
        );
        ModuleItem::Function(AnalogFunction {
            attributes,
            returns,
            name,
            arguments,
            declarations,
            statement,
            span: self.since(start),
        })
    }

    /// An `analog_statement_or_null`: an `analog_statement`, or `;`
    /// (Accellera Verilog-AMS LRM, 5.2, A.6.4), with the attributes written
    /// before it. A statement that nests deeper than [`MAX_STATEMENT_DEPTH`]
    /// is reported where it starts and skipped.
    fn statement(&mut self) -> Stmt {
        let attributes = self.attributes();
        self.statement_with_attributes(attributes)
    }

    /// Dispatches an attributed analog statement (A.6.4). A block reads
    /// attributes before it can tell a declaration from its first statement.
    fn statement_with_attributes(&mut self, attributes: Vec<Attribute>) -> Stmt {
        if self.statement_depth == MAX_STATEMENT_DEPTH {
            let span = self.span();
            self.error(
                Kind::NestingTooDeep,
                span,
                format!(
                    "the statements nest more than {MAX_STATEMENT_DEPTH} levels deep, deeper than the parser follows"
                ),
            );
            self.skip_statement();
            return Stmt {
                kind: StmtKind::Invalid,
                span,
                attributes,
            };
        }
        self.statement_depth += 1;
        let start = self.pos;
        let kind = match self.kind() {
            TokenKind::Punct(Punct::Semi) => {
                self.bump();
                StmtKind::Null
            }
            TokenKind::Keyword(Keyword::Begin) => self.seq_block(),
            TokenKind::Keyword(Keyword::If) => self.conditional(),
            TokenKind::Keyword(Keyword::Case | Keyword::Casex | Keyword::Casez) => {
                self.case_statement()
            }
            TokenKind::Keyword(Keyword::For) => self.for_loop(),
            TokenKind::Keyword(Keyword::While) => self.while_loop(),
            TokenKind::Keyword(Keyword::Repeat) => self.repeat_loop(),
            TokenKind::Keyword(Keyword::Forever) => {
                self.unsupported(Unsupported::Forever, "a `forever` loop")
            }
            TokenKind::Keyword(Keyword::Return) => {
                self.unsupported(Unsupported::Return, "a `return` statement")
            }
            TokenKind::Ident | TokenKind::Keyword(Keyword::Potential | Keyword::Flow)
                if self.peek_kind(1) == TokenKind::Punct(Punct::LParen) =>
            {
                let function = self.word("an access function");
                self.contribution(function)
            }
            TokenKind::Ident => {
                let target = self.ident("a variable");
                self.assignment(target)
            }
            TokenKind::Punct(Punct::At) if self.at_initial_step() => self.initial_step(),
            TokenKind::Punct(Punct::At) => {
                self.unsupported(Unsupported::EventControl, "an analog event control")
            }
            TokenKind::SystemName => self.system_task(),
            _ => {
                self.expected("an analog statement");
                self.skip_statement();
                StmtKind::Invalid
            }
        };
        self.statement_depth -= 1;
        Stmt {
            kind,
            span: self.since(start),
            attributes,
        }
    }

    /// Whether `@ ( initial_step )` or `@ ( initial_step ( ... ) )` follows:
    /// the one analog event control the parser reads. An event expression
    /// that combines it with another event is not one of them.
    fn at_initial_step(&self) -> bool {
        self.peek_kind(1) == TokenKind::Punct(Punct::LParen)
            && self.peek_kind(2) == TokenKind::Keyword(Keyword::InitialStep)
            && matches!(
                self.peek_kind(3),
                TokenKind::Punct(Punct::LParen | Punct::RParen)
            )
    }

    /// `@ ( initial_step [ ( "analysis" { , "analysis" } ) ] )
    /// analog_statement` (Accellera Verilog-AMS LRM, 5.10.2, A.6.5).
    fn initial_step(&mut self) -> StmtKind {
        let start = self.pos;
        // `@`, `(` and `initial_step`.
        self.bump();
        self.bump();
        self.bump();
        let mut analyses = Vec::new();
        let mut list = None;
        if self.eat_punct(Punct::LParen) {
            loop {
                if self.kind() != TokenKind::Str {
                    self.expected("the name of an analysis, as a string");
                    self.skip_statement();
                    return StmtKind::Invalid;
                }
                analyses.push(unescape(self.token().text));
                self.bump();
                if !self.eat_punct(Punct::Comma) {
                    break;
                }
            }
            if !self.expect_punct(Punct::RParen, "`)` after the analysis names") {
                self.skip_statement();
                return StmtKind::Invalid;
            }
            list = Some(analyses);
        }
        if !self.expect_punct(Punct::RParen, "`)` after the event") {
            self.skip_statement();
            return StmtKind::Invalid;
        }
        let control = self.since(start);
        StmtKind::InitialStep(InitialStep {
            analyses: list,
            control,
            statement: Box::new(self.statement()),
        })
    }

    /// `repeat ( analog_expression ) analog_statement` (Accellera
    /// Verilog-AMS LRM, 5.9.1, A.6.8): the statement runs as many times as
    /// the expression says, which is read once, before the loop.
    fn repeat_loop(&mut self) -> StmtKind {
        self.bump();
        let Some(condition) = self.loop_head("repeat") else {
            return StmtKind::Invalid;
        };
        StmtKind::Loop(LoopStmt {
            kind: LoopKind::Repeat,
            initial: None,
            condition,
            step: None,
            body: Box::new(self.statement()),
        })
    }

    /// `while ( analog_expression ) analog_statement` (Accellera
    /// Verilog-AMS LRM, 5.9.1, A.6.8): the statement runs again while the
    /// expression is not zero.
    fn while_loop(&mut self) -> StmtKind {
        self.bump();
        let Some(condition) = self.loop_head("while") else {
            return StmtKind::Invalid;
        };
        StmtKind::Loop(LoopStmt {
            kind: LoopKind::While,
            initial: None,
            condition,
            step: None,
            body: Box::new(self.statement()),
        })
    }

    /// `for ( analog_variable_assignment ; analog_expression ;
    /// analog_variable_assignment ) analog_statement` (Accellera
    /// Verilog-AMS LRM, 5.9.2, A.6.8): the first assignment runs once, then
    /// the statement and the last assignment run again while the expression
    /// is not zero.
    fn for_loop(&mut self) -> StmtKind {
        self.bump();
        if !self.expect_punct(Punct::LParen, "`(` after `for`") {
            self.skip_statement();
            return StmtKind::Invalid;
        }
        let Some((initial, condition, step)) = self.for_head() else {
            return StmtKind::Invalid;
        };
        StmtKind::Loop(LoopStmt {
            kind: LoopKind::For,
            initial: Some(initial),
            condition,
            step: Some(step),
            body: Box::new(self.statement()),
        })
    }

    /// The parenthesized expression a `repeat` or `while` loop is
    /// headed by; `None`, with the loop skipped whole, when it cannot be
    /// read.
    fn loop_head(&mut self, keyword: &str) -> Option<Expr> {
        if !self.expect_punct(Punct::LParen, &format!("`(` after `{keyword}`")) {
            self.skip_statement();
            return None;
        }
        let condition = self.expr(&format!("how many times the `{keyword}` loop runs"));
        if condition.is_missing() {
            self.skip_loop_head(0);
            self.skip_statement();
            return None;
        }
        if !self.expect_punct(
            Punct::RParen,
            &format!("`)` after the expression of the `{keyword}` loop"),
        ) {
            self.skip_loop_head(0);
            self.skip_statement();
            return None;
        }
        Some(condition)
    }

    /// The three clauses of the header of a `for` loop, up to the `)` that
    /// closes them: `None`, reported and with the loop skipped whole, when
    /// one of them cannot be read.
    fn for_head(&mut self) -> Option<(Assignment, Expr, Assignment)> {
        let initial = match self.header_assignment("the first value of the loop variable") {
            Some(initial) => initial,
            None => return self.abandon_loop(2),
        };
        if !self.expect_punct(
            Punct::Semi,
            "`;` after the first assignment of the `for` loop",
        ) {
            return self.abandon_loop(2);
        }
        let condition = self.expr("the condition of the `for` loop");
        if condition.is_missing() {
            return self.abandon_loop(1);
        }
        if !self.expect_punct(Punct::Semi, "`;` after the condition of the `for` loop") {
            return self.abandon_loop(1);
        }
        let step = match self
            .header_assignment("the value the loop variable takes after each iteration")
        {
            Some(step) => step,
            None => return self.abandon_loop(0),
        };
        if !self.expect_punct(
            Punct::RParen,
            "`)` after the last assignment of the `for` loop",
        ) {
            return self.abandon_loop(0);
        }
        Some((initial, condition, step))
    }

    /// Skips the rest of the header of a `for` loop, past the `separators`
    /// semicolons it may still hold, up to and including the `)` that
    /// closes it, or up to a `;` or a keyword that ends the statement,
    /// which it leaves; then skips the statement of the loop.
    fn abandon_loop(&mut self, separators: usize) -> Option<(Assignment, Expr, Assignment)> {
        self.skip_loop_head(separators);
        self.skip_statement();
        None
    }

    /// An `analog_variable_assignment` without its `;` (Accellera
    /// Verilog-AMS LRM, A.6.2), as the header of a `for` loop holds it:
    /// `i = 0`. `None`, reported, when none stands here.
    fn header_assignment(&mut self, what: &str) -> Option<Assignment> {
        let target = self.ident("a variable");
        if target.name.is_empty() {
            return None;
        }
        if !self.expect_punct(Punct::Assign, "`=` after the variable") {
            return None;
        }
        let value = self.expr(what);
        Some(Assignment { target, value })
    }

    /// Skips the rest of the header of a loop, past the `separators`
    /// semicolons it may still hold at its outer level, up to and including
    /// the `)` that closes it, or up to a `;` or a keyword that ends the
    /// statement, which it leaves: the statement of the loop is what
    /// follows.
    fn skip_loop_head(&mut self, mut separators: usize) {
        let mut open = 0usize;
        while !self.at_eof() {
            match self.kind() {
                TokenKind::Punct(Punct::LParen) => open += 1,
                TokenKind::Punct(Punct::RParen) => {
                    self.bump();
                    if open == 0 {
                        return;
                    }
                    open -= 1;
                    continue;
                }
                TokenKind::Punct(Punct::Semi) if open == 0 && separators == 0 => return,
                TokenKind::Punct(Punct::Semi) if open == 0 => separators -= 1,
                TokenKind::Keyword(keyword)
                    if structures_declarations(keyword) || closes_statements(keyword) =>
                {
                    return
                }
                _ => {}
            }
            self.bump();
        }
    }

    /// `system_task_enable ::= system_identifier [ ( expression { ,
    /// expression } ) ] ;` (Accellera Verilog-AMS LRM, A.6.9). The task is
    /// kept with its arguments, read as expressions; which tasks the stages
    /// after this one lower is for them to say. A missing `)` or `;` is
    /// reported, and what stands in its place is skipped up to the `;`.
    fn system_task(&mut self) -> StmtKind {
        let token = self.bump();
        let name = Ident {
            name: token.text.to_owned(),
            span: token.span,
        };
        let mut args = Vec::new();
        let mut closed = true;
        if self.eat_punct(Punct::LParen) {
            while !self.at_punct(Punct::RParen) && !self.at_eof() {
                args.push(self.sub_expr(0));
                if self.overflow || !self.eat_punct(Punct::Comma) {
                    break;
                }
            }
            closed = self.expect_punct(Punct::RParen, "`,` or `)` after the arguments of the task");
        }
        if closed {
            // The task ended at its `)` or at its name: what follows is the
            // next statement, with or without the `;`.
            self.expect_punct(Punct::Semi, "`;` after the system task");
        } else {
            // An unclosed list leaves its `;` for the statement to consume.
            self.synchronize(&[]);
            self.eat_punct(Punct::Semi);
        }
        StmtKind::SystemTask(SystemTask { name, args })
    }

    /// Reads none of a construct the parser does not support: it is reported
    /// where it starts, skipped whole, and kept in the tree.
    fn unsupported(&mut self, what: Unsupported, construct: &str) -> StmtKind {
        self.error(
            Kind::Unsupported,
            self.span(),
            format!("the parser does not read {construct} yet, and skips it"),
        );
        self.skip_statement();
        StmtKind::Unsupported(what)
    }

    /// `begin [ : analog_block_identifier { analog_block_item_declaration }
    /// ] { analog_statement } end` (Accellera Verilog-AMS LRM, 5.3.1,
    /// A.6.3). The `analog_block_item_declaration` (A.2.8) are the
    /// `parameter`, `integer` and `real` declarations of a named block
    /// (5.3.2); in a block without a name they are reported and still read.
    fn seq_block(&mut self) -> StmtKind {
        self.bump();
        let name = if self.eat_punct(Punct::Colon) {
            Some(self.ident("a block name after `:`"))
        } else {
            None
        };
        let mut declarations = Vec::new();
        let mut statements = Vec::new();
        loop {
            let attributes = self.attributes();
            let item = match self.kind() {
                TokenKind::Keyword(Keyword::Integer | Keyword::Real) if statements.is_empty() => {
                    BlockItem::Variable(self.variable(attributes))
                }
                TokenKind::Keyword(Keyword::Parameter) if statements.is_empty() => {
                    BlockItem::Parameter(self.parameter(attributes, false))
                }
                _ if self.at_eof() || self.at_statements_end() => {
                    if !attributes.is_empty() {
                        self.expected("a statement after the attributes");
                    }
                    break;
                }
                _ => {
                    statements.push(self.statement_with_attributes(attributes));
                    continue;
                }
            };
            if name.is_none() {
                self.error(
                    Kind::UnexpectedToken,
                    item.span(),
                    "a block declares a parameter or a variable only when it is named, as in `begin : name`",
                );
            }
            declarations.push(item);
        }
        self.expect_keyword(Keyword::End, "`end` to close the block");
        StmtKind::Block(Block {
            name,
            declarations,
            statements,
        })
    }

    /// `if ( analog_expression ) analog_statement_or_null { else if (
    /// analog_expression ) analog_statement_or_null } [ else
    /// analog_statement_or_null ]` (Accellera Verilog-AMS LRM, 5.8.1,
    /// A.6.6). An `else` belongs to the nearest `if` that lacks one
    /// (5.8.2): an `if` written inside another takes the `else` itself.
    fn conditional(&mut self) -> StmtKind {
        self.bump();
        let mut arms = Vec::new();
        let mut otherwise = None;
        let mut open = self.expect_punct(Punct::LParen, "`(` after `if`");
        while open {
            let condition = self.expr("a condition");
            self.close_parenthesized(&condition, "`)` after the condition");
            let statement = self.statement();
            arms.push(IfArm {
                condition,
                statement,
            });
            if !self.eat_keyword(Keyword::Else) {
                break;
            }
            if !self.eat_keyword(Keyword::If) {
                otherwise = Some(Box::new(self.statement()));
                break;
            }
            open = self.expect_punct(Punct::LParen, "`(` after `else if`");
            if !open {
                self.skip_statement();
            }
        }
        if arms.is_empty() {
            StmtKind::Invalid
        } else {
            StmtKind::If(IfStmt { arms, otherwise })
        }
    }

    /// `case ( analog_expression ) analog_case_item { analog_case_item }
    /// endcase`, and the same for `casex` and `casez` (Accellera
    /// Verilog-AMS LRM, 5.8.3, A.6.7). An item is `analog_expression { ,
    /// analog_expression } : analog_statement_or_null` or `default [ : ]
    /// analog_statement_or_null`.
    fn case_statement(&mut self) -> StmtKind {
        let kind = match self.bump().kind {
            TokenKind::Keyword(Keyword::Casex) => CaseKind::Casex,
            TokenKind::Keyword(Keyword::Casez) => CaseKind::Casez,
            _ => CaseKind::Case,
        };
        let keyword = kind.as_str();
        if !self.expect_punct(Punct::LParen, &format!("`(` after `{keyword}`")) {
            self.skip_statement();
            return StmtKind::Invalid;
        }
        let selector = self.expr("the expression a label of the case is compared with");
        self.close_parenthesized(
            &selector,
            &format!("`)` after the expression of the `{keyword}`"),
        );
        let mut items = Vec::new();
        if self.at_keyword(Keyword::Endcase) {
            self.expected("a case item before `endcase`");
        }
        while !self.at_eof() && !self.at_statements_end() {
            if self.eat_keyword(Keyword::Default) {
                self.eat_punct(Punct::Colon);
                items.push(CaseItem::Default(self.statement()));
                continue;
            }
            let mut labels = Vec::new();
            let mut missing = false;
            loop {
                let label = self.expr("a value the case compares with, or `default`");
                missing |= label.is_missing();
                labels.push(label);
                if !self.eat_punct(Punct::Comma) {
                    break;
                }
            }
            if missing {
                self.eat_punct(Punct::Colon);
            } else {
                self.expect_punct(Punct::Colon, "`:` after the values of the case item");
            }
            items.push(CaseItem::Labels {
                labels,
                statement: self.statement(),
            });
        }
        self.expect_keyword(Keyword::Endcase, "`endcase` to close the case statement");
        StmtKind::Case(CaseStmt {
            kind,
            selector,
            items,
        })
    }

    /// `analog_procedural_assignment ::= analog_variable_assignment ;`, a
    /// scalar one being `variable_identifier = analog_expression ;`
    /// (Accellera Verilog-AMS LRM, 5.7, A.6.2).
    fn assignment(&mut self, target: Ident) -> StmtKind {
        if self.at_punct(Punct::LBracket) {
            return self.unsupported(
                Unsupported::ArrayElement,
                "the assignment to an element of an array",
            );
        }
        if !self.expect_punct(Punct::Assign, "`=` and a value after the variable") {
            self.skip_statement();
            return StmtKind::Invalid;
        }
        let value = self.expr("a value for the variable");
        self.end_statement(&value, "`;` after the assignment");
        StmtKind::Assignment(Assignment { target, value })
    }

    /// `contribution_statement ::= branch_lvalue <+ analog_expression ;`,
    /// the `branch_lvalue` being a `branch_probe_function_call`:
    /// `nature_access_function ( branch_reference )` or
    /// `nature_access_function ( analog_net_reference [ , analog_net_reference
    /// ] )` (Accellera Verilog-AMS LRM, 5.6.1, A.6.10, A.8.2). A port
    /// probe `I(<p>)` is no `branch_lvalue`: it cannot be contributed to
    /// (5.4.3).
    fn contribution(&mut self, function: Ident) -> StmtKind {
        let open = self.pos - 1;
        self.bump();
        if self.at_punct(Punct::Lt) {
            self.error(
                Kind::UnexpectedToken,
                self.span(),
                "expected the name of a branch, or of a net, found `<`: the flow through a port is a probe alone and cannot be contributed to",
            );
            self.skip_statement();
            return StmtKind::Invalid;
        }
        let first = self.ident("the name of a branch, or of a net");
        let branch = if self.eat_punct(Punct::Comma) {
            AccessBranch::Nets {
                from: first,
                to: self.ident("the name of a second net, or port"),
            }
        } else {
            AccessBranch::One(first)
        };
        if !self.expect_punct(Punct::RParen, "`)` after the branch") {
            self.skip_statement();
            return StmtKind::Invalid;
        }
        let span = self.since(open);
        if self.eat_punct(Punct::Colon) {
            // An `indirect_contribution_statement` (5.6.7, A.6.10).
            self.error(
                Kind::Unsupported,
                span,
                "the parser does not read an indirect contribution yet, and skips it",
            );
            self.skip_statement();
            return StmtKind::Unsupported(Unsupported::IndirectContribution);
        }
        let target = SignalAccess {
            function,
            branch,
            span,
        };
        if !self.expect_punct(
            Punct::Contribution,
            "`<+` and a value after the branch of the contribution",
        ) {
            self.skip_statement();
            return StmtKind::Invalid;
        }
        let value = self.expr("the value contributed to the branch");
        self.end_statement(&value, "`;` after the contribution");
        StmtKind::Contribution(Contribution { target, value })
    }

    /// Reads the `)` that closes the parenthesized expression of an `if` or
    /// of a `case`, once `expr` is read. When the expression is missing,
    /// what stands in its place is skipped up to it without another report.
    fn close_parenthesized(&mut self, expr: &Expr, what: &str) {
        if expr.is_missing() {
            self.synchronize(&[Punct::RParen]);
            self.eat_punct(Punct::RParen);
        } else {
            self.expect_punct(Punct::RParen, what);
        }
    }

    /// Reads the `;` that ends a statement, once its expression `expr` is
    /// read. When the expression is missing, what stands in its place is
    /// skipped up to the `;` without another report.
    fn end_statement(&mut self, expr: &Expr, what: &str) {
        if expr.is_missing() {
            self.synchronize(&[]);
            self.eat_punct(Punct::Semi);
        } else {
            self.expect_punct(Punct::Semi, what);
        }
    }

    /// Whether a keyword that ends the statements the parser reads stands
    /// here, a closing one or one that begins a declaration.
    fn at_statements_end(&self) -> bool {
        match self.kind() {
            TokenKind::Keyword(keyword) => ends_statements(keyword),
            _ => false,
        }
    }

    /// Skip one statement (A.6.3–A.6.8), including its controlled body.
    /// Only an unmatched `if` in this statement can take a trailing `else`.
    /// This path also handles the nesting limit, so it must stay iterative.
    fn skip_statement(&mut self) {
        let mut unmatched_ifs = 0usize;
        loop {
            match self.kind() {
                TokenKind::Keyword(
                    control @ (Keyword::If | Keyword::For | Keyword::While | Keyword::Repeat),
                ) => {
                    self.bump();
                    if control == Keyword::If {
                        unmatched_ifs += 1;
                    }
                    if self.at_punct(Punct::LParen) {
                        // A for header has two separators between its three clauses.
                        let separators = if control == Keyword::For { 2 } else { 0 };
                        self.skip_enclosed(Punct::RParen, separators);
                    }
                    continue;
                }
                TokenKind::Keyword(Keyword::Forever) => {
                    self.bump();
                    continue;
                }
                TokenKind::Punct(Punct::At) => {
                    self.skip_event_control();
                    continue;
                }
                TokenKind::Punct(Punct::AttrOpen) => {
                    self.attributes();
                    continue;
                }
                TokenKind::Keyword(
                    Keyword::Begin | Keyword::Case | Keyword::Casex | Keyword::Casez,
                ) => {
                    self.skip_compound_statement();
                }
                _ => {
                    // No simple analog statement contains an internal semicolon.
                    self.synchronize(&[]);
                    self.eat_punct(Punct::Semi);
                }
            }
            if unmatched_ifs == 0 || !self.eat_keyword(Keyword::Else) {
                return;
            }
            unmatched_ifs -= 1;
        }
    }

    /// Skip the event control itself (A.6.5), leaving its statement. An
    /// unparenthesized event is a hierarchical identifier (A.9.3).
    fn skip_event_control(&mut self) {
        self.bump();
        if self.at_punct(Punct::LParen) {
            self.skip_enclosed(Punct::RParen, 0);
            return;
        }
        if self.token().text == "$root" {
            self.bump();
            if !self.eat_punct(Punct::Dot) {
                return;
            }
        }
        while self.kind() == TokenKind::Ident {
            self.bump();
            if self.at_punct(Punct::LBracket) {
                self.skip_enclosed(Punct::RBracket, 0);
            }
            if !self.eat_punct(Punct::Dot) {
                break;
            }
        }
    }

    /// Skip a delimited expression in a control header, subscript, or
    /// expression recovery (A.6.5, A.6.8, A.8). Leave its caller's delimiter in place.
    /// Only a for header permits semicolons, and only at its outer level.
    fn skip_enclosed(&mut self, close: Punct, mut separators: usize) {
        self.bump();
        let mut closers = vec![close];
        while let Some(&expected) = closers.last() {
            match self.kind() {
                TokenKind::Punct(Punct::LParen) => closers.push(Punct::RParen),
                TokenKind::Punct(Punct::LBracket) => closers.push(Punct::RBracket),
                TokenKind::Punct(Punct::LBrace | Punct::PatternOpen) => closers.push(Punct::RBrace),
                TokenKind::Punct(punct) if punct == expected => {
                    closers.pop();
                }
                TokenKind::Punct(Punct::Semi) if separators > 0 && closers.len() == 1 => {
                    separators -= 1;
                }
                TokenKind::Punct(
                    Punct::Semi
                    | Punct::RParen
                    | Punct::RBracket
                    | Punct::RBrace
                    | Punct::AttrClose,
                )
                | TokenKind::Eof => return,
                TokenKind::Punct(Punct::Comma) if expected == Punct::RBracket => return,
                TokenKind::Keyword(k) if structures_declarations(k) || closes_statements(k) => {
                    return
                }
                _ => {}
            }
            self.bump();
        }
    }

    /// A skipped block or case owns its local declarations and the statements
    /// of its nested blocks and case arms (A.6.3, A.6.7).
    fn skip_compound_statement(&mut self) {
        let mut closers = Vec::new();
        loop {
            match self.kind() {
                TokenKind::Keyword(Keyword::Begin) => closers.push(Keyword::End),
                TokenKind::Keyword(Keyword::Case | Keyword::Casex | Keyword::Casez) => {
                    closers.push(Keyword::Endcase);
                }
                TokenKind::Keyword(close @ (Keyword::End | Keyword::Endcase)) => {
                    if closers.pop() != Some(close) {
                        return;
                    }
                }
                TokenKind::Keyword(k) if ends_analog_item(k) => return,
                TokenKind::Eof => return,
                TokenKind::Punct(Punct::AttrOpen) => {
                    self.attributes();
                    continue;
                }
                _ => {}
            }
            self.bump();
            if closers.is_empty() {
                return;
            }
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
                self.synchronize(&[Punct::AttrClose]);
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
        while !self.at_eof() {
            match self.kind() {
                TokenKind::Punct(Punct::LParen) => self.skip_enclosed(Punct::RParen, 0),
                TokenKind::Punct(Punct::LBracket) => self.skip_enclosed(Punct::RBracket, 0),
                TokenKind::Punct(Punct::LBrace | Punct::PatternOpen) => {
                    self.skip_enclosed(Punct::RBrace, 0)
                }
                TokenKind::Punct(
                    Punct::Semi
                    | Punct::Comma
                    | Punct::RParen
                    | Punct::RBracket
                    | Punct::RBrace
                    | Punct::AttrClose,
                ) => return,
                TokenKind::Keyword(keyword)
                    if structures_declarations(keyword) || closes_statements(keyword) =>
                {
                    return
                }
                _ => {
                    self.bump();
                }
            }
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
            TokenKind::Keyword(keyword)
                if is_analog_callee(keyword)
                    && self.peek_kind(1) == TokenKind::Punct(Punct::LParen) =>
            {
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
            TokenKind::Punct(Punct::PatternOpen) => {
                let span = self.span();
                self.nested(Self::assignment_pattern)
                    .unwrap_or_else(|| Expr::missing(span))
            }
            _ => {
                self.expected(what);
                Expr::missing(Span::new(token.span.lo, token.span.lo))
            }
        }
    }

    /// An assignment pattern `'{ expression, expression, ... }` (Accellera
    /// Verilog-AMS LRM, 4.6.4.3): the entries as the parser reads
    /// expressions, in the order they are written. The stage that resolves
    /// them says where a pattern may stand. A `}` that does not close it is
    /// reported, and the parser goes on after the last entry it read.
    fn assignment_pattern(&mut self) -> Expr {
        let start = self.pos;
        self.bump();
        let mut entries = Vec::new();
        if !self.at_punct(Punct::RBrace) {
            loop {
                entries.push(self.sub_expr(0));
                if self.overflow || !self.eat_punct(Punct::Comma) {
                    break;
                }
            }
        }
        self.expect_punct(
            Punct::RBrace,
            "`,` or `}` after an entry of the assignment pattern",
        );
        let span = self.since(start);
        Expr {
            kind: ExprKind::List(entries),
            span,
        }
    }

    /// A name on its own, or the call of the function it names, whose
    /// arguments are separated by commas, or an access function applied to a
    /// port between angle brackets, as in `I(<p>)` (Accellera Verilog-AMS
    /// LRM, 5.4.3, A.8.2). An element of an array, `x[i]`, is not read: it
    /// is reported, and the element is left out of the expression.
    fn name_or_call(&mut self, name: Token<'t>) -> Expr {
        let name = Ident {
            name: name.text.to_owned(),
            span: name.span,
        };
        let span = name.span;
        let start = self.pos - 1;
        if !self.at_punct(Punct::LParen) {
            if self.at_punct(Punct::LBracket) {
                self.error(
                    Kind::Unsupported,
                    self.span(),
                    "the parser does not read an element of an array yet, and skips it",
                );
                while self.at_punct(Punct::LBracket) {
                    self.skip_enclosed(Punct::RBracket, 0);
                }
                return Expr::missing(self.since(start));
            }
            return Expr {
                span,
                kind: ExprKind::Ident(name),
            };
        }
        self.nested(|parser| {
            parser.bump();
            if parser.at_punct(Punct::Lt) {
                // A `port_probe_function_call` (A.8.2).
                parser.bump();
                let port = parser.ident("a port name after `<`");
                if port.name.is_empty() {
                    parser.eat_punct(Punct::Gt);
                } else {
                    parser.expect_punct(Punct::Gt, "`>` after the port name");
                }
                parser.expect_punct(Punct::RParen, "`)` after the port of the access");
                let whole = parser.since(start);
                return Expr {
                    kind: ExprKind::PortAccess(Box::new(SignalAccess {
                        function: name,
                        branch: AccessBranch::Port(port),
                        span: whole,
                    })),
                    span: whole,
                };
            }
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
                TokenKind::Keyword(keyword)
                    if structures_declarations(keyword) || closes_statements(keyword) =>
                {
                    return
                }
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
    use crate::preproc::BytePos;
    use crate::preproc::{expand_includes, Options as SourceOptions, Preprocessed, Severity};
    use crate::scratch::Scratch;

    use super::super::token::Number;
    use Number::{Int, Real};

    fn preprocessed(text: &str) -> Preprocessed {
        expand_includes_source("test.va", text, &SourceOptions::default()).expect("no include")
    }

    struct Parsed {
        source: Preprocessed,
        parsed: super::super::Parsed,
    }

    impl Parsed {
        fn new(source: Preprocessed) -> Self {
            let parsed = super::super::parse(&source, &super::super::Options::default());
            Self { source, parsed }
        }

        fn items(&self) -> &[Item] {
            self.parsed.items()
        }

        fn diagnostics(&self) -> &Diagnostics {
            self.parsed.diagnostics()
        }

        fn render(&self) -> String {
            self.parsed.render(&self.source)
        }

        /// The only module of the text, which holds no diagnostic.
        fn module(&self) -> ModuleDecl {
            assert!(self.diagnostics().is_empty(), "{:?}", self.messages());
            match self.items() {
                [Item::Module(module)] => module.clone(),
                items => panic!("one module: {items:?}"),
            }
        }

        fn messages(&self) -> Vec<String> {
            self.diagnostics()
                .iter()
                .map(|diagnostic| diagnostic.message.clone())
                .collect()
        }

        fn kinds(&self) -> Vec<Kind> {
            self.diagnostics()
                .iter()
                .map(|diagnostic| diagnostic.kind)
                .collect()
        }

        /// The source each diagnostic is anchored to.
        fn anchors(&self) -> Vec<&str> {
            self.diagnostics()
                .iter()
                .map(|diagnostic| self.snippet(diagnostic.span.expect("a span")))
                .collect()
        }

        /// The lines and columns the diagnostics are anchored to.
        fn places(&self) -> Vec<(usize, usize)> {
            let map = self.source.source_map();
            self.diagnostics()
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
        Parsed::new(preprocessed(text))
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
            ExprKind::PortAccess(access) => ExprKind::PortAccess(Box::new(access_shape(access))),
            ExprKind::List(entries) => ExprKind::List(entries.iter().map(shape).collect()),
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
            ExprKind::List(entries) => entries.iter().any(holds_missing),
            ExprKind::PortAccess(_) => false,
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

    /// The signal access without the spans of its nodes.
    fn access_shape(access: &SignalAccess) -> SignalAccess {
        SignalAccess {
            function: ident(&access.function.name),
            branch: match &access.branch {
                AccessBranch::One(name) => AccessBranch::One(ident(&name.name)),
                AccessBranch::Nets { from, to } => AccessBranch::Nets {
                    from: ident(&from.name),
                    to: ident(&to.name),
                },
                AccessBranch::Port(port) => AccessBranch::Port(ident(&port.name)),
            },
            span: zero(),
        }
    }

    /// The statement without the spans of its nodes, to compare it with one
    /// written in a test.
    fn stmt_shape(statement: &Stmt) -> Stmt {
        let kind = match &statement.kind {
            StmtKind::Null | StmtKind::Invalid => statement.kind.clone(),
            StmtKind::Unsupported(what) => StmtKind::Unsupported(*what),
            StmtKind::InitialStep(event) => StmtKind::InitialStep(InitialStep {
                analyses: event.analyses.clone(),
                control: zero(),
                statement: Box::new(stmt_shape(&event.statement)),
            }),
            StmtKind::SystemTask(task) => StmtKind::SystemTask(SystemTask {
                name: ident(&task.name.name),
                args: task.args.iter().map(shape).collect(),
            }),
            StmtKind::Block(block) => StmtKind::Block(Block {
                name: block.name.as_ref().map(|name| ident(&name.name)),
                declarations: block
                    .declarations
                    .iter()
                    .map(|item| match item {
                        BlockItem::Parameter(declaration) => BlockItem::Parameter(ParameterDecl {
                            attributes: Vec::new(),
                            local: declaration.local,
                            ty: declaration.ty,
                            params: declaration
                                .params
                                .iter()
                                .map(|parameter| Parameter {
                                    name: ident(&parameter.name.name),
                                    default: shape(&parameter.default),
                                    ranges: shapes(&parameter.ranges),
                                    span: zero(),
                                })
                                .collect(),
                            span: zero(),
                        }),
                        BlockItem::Variable(declaration) => BlockItem::Variable(VarDecl {
                            attributes: Vec::new(),
                            ty: declaration.ty,
                            vars: declaration
                                .vars
                                .iter()
                                .map(|variable| Declarator {
                                    name: ident(&variable.name.name),
                                    initial: variable.initial.as_ref().map(shape),
                                    span: zero(),
                                })
                                .collect(),
                            span: zero(),
                        }),
                    })
                    .collect(),
                statements: block.statements.iter().map(stmt_shape).collect(),
            }),
            StmtKind::Assignment(assignment) => StmtKind::Assignment(Assignment {
                target: ident(&assignment.target.name),
                value: shape(&assignment.value),
            }),
            StmtKind::Contribution(contribution) => StmtKind::Contribution(Contribution {
                target: access_shape(&contribution.target),
                value: shape(&contribution.value),
            }),
            StmtKind::If(conditional) => StmtKind::If(IfStmt {
                arms: conditional
                    .arms
                    .iter()
                    .map(|arm| IfArm {
                        condition: shape(&arm.condition),
                        statement: stmt_shape(&arm.statement),
                    })
                    .collect(),
                otherwise: conditional
                    .otherwise
                    .as_ref()
                    .map(|statement| Box::new(stmt_shape(statement))),
            }),
            StmtKind::Case(case) => StmtKind::Case(CaseStmt {
                kind: case.kind,
                selector: shape(&case.selector),
                items: case
                    .items
                    .iter()
                    .map(|item| match item {
                        CaseItem::Labels { labels, statement } => CaseItem::Labels {
                            labels: labels.iter().map(shape).collect(),
                            statement: stmt_shape(statement),
                        },
                        CaseItem::Default(statement) => CaseItem::Default(stmt_shape(statement)),
                    })
                    .collect(),
            }),
            StmtKind::Loop(loop_stmt) => StmtKind::Loop(LoopStmt {
                kind: loop_stmt.kind,
                initial: loop_stmt.initial.as_ref().map(|assignment| Assignment {
                    target: ident(&assignment.target.name),
                    value: shape(&assignment.value),
                }),
                condition: shape(&loop_stmt.condition),
                step: loop_stmt.step.as_ref().map(|assignment| Assignment {
                    target: ident(&assignment.target.name),
                    value: shape(&assignment.value),
                }),
                body: Box::new(stmt_shape(&loop_stmt.body)),
            }),
        };
        Stmt {
            kind,
            span: zero(),
            attributes: statement
                .attributes
                .iter()
                .map(|attribute| Attribute {
                    name: ident(&attribute.name.name),
                    value: attribute.value.as_ref().map(shape),
                    span: zero(),
                })
                .collect(),
        }
    }

    fn stmt(kind: StmtKind) -> Stmt {
        Stmt {
            kind,
            span: zero(),
            attributes: Vec::new(),
        }
    }

    fn id(name: &str) -> Expr {
        expr(ExprKind::Ident(ident(name)))
    }

    fn bin(op: BinaryOp, lhs: Expr, rhs: Expr) -> Expr {
        expr(ExprKind::Binary {
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
        })
    }

    fn un(op: UnaryOp, operand: Expr) -> Expr {
        expr(ExprKind::Unary {
            op,
            operand: Box::new(operand),
        })
    }

    fn fcn(name: &str, args: Vec<Expr>) -> Expr {
        expr(ExprKind::Call {
            callee: ident(name),
            args,
        })
    }

    fn choice(condition: Expr, then: Expr, otherwise: Expr) -> Expr {
        expr(ExprKind::Conditional {
            condition: Box::new(condition),
            then: Box::new(then),
            otherwise: Box::new(otherwise),
        })
    }

    /// The flow through a port, `I(<p>)`, as an expression without spans.
    fn port(function: &str, name: &str) -> Expr {
        expr(ExprKind::PortAccess(Box::new(SignalAccess {
            function: ident(function),
            branch: AccessBranch::Port(ident(name)),
            span: zero(),
        })))
    }

    fn assign(target: &str, value: Expr) -> StmtKind {
        StmtKind::Assignment(Assignment {
            target: ident(target),
            value,
        })
    }

    fn contribute(function: &str, branch: AccessBranch, value: Expr) -> StmtKind {
        StmtKind::Contribution(Contribution {
            target: SignalAccess {
                function: ident(function),
                branch,
                span: zero(),
            },
            value,
        })
    }

    fn nets(from: &str, to: &str) -> AccessBranch {
        AccessBranch::Nets {
            from: ident(from),
            to: ident(to),
        }
    }

    fn one(name: &str) -> AccessBranch {
        AccessBranch::One(ident(name))
    }

    fn seq_block(
        name: Option<&str>,
        declarations: Vec<BlockItem>,
        statements: Vec<StmtKind>,
    ) -> StmtKind {
        StmtKind::Block(Block {
            name: name.map(ident),
            declarations,
            statements: statements.into_iter().map(stmt).collect(),
        })
    }

    fn declared(ty: Type, names: &[(&str, Option<Expr>)]) -> BlockItem {
        BlockItem::Variable(VarDecl {
            attributes: Vec::new(),
            ty,
            vars: names
                .iter()
                .map(|(name, initial)| Declarator {
                    name: ident(name),
                    initial: initial.clone(),
                    span: zero(),
                })
                .collect(),
            span: zero(),
        })
    }

    fn arm(condition: Expr, statement: StmtKind) -> IfArm {
        IfArm {
            condition,
            statement: stmt(statement),
        }
    }

    fn if_stmt(arms: Vec<IfArm>, otherwise: Option<StmtKind>) -> StmtKind {
        StmtKind::If(IfStmt {
            arms,
            otherwise: otherwise.map(|statement| Box::new(stmt(statement))),
        })
    }

    /// A loop without the spans of its nodes: its keyword, the condition,
    /// the statement of each iteration, and the two assignments of a `for`
    /// loop when it has them.
    fn loop_stmt(
        kind: LoopKind,
        initial: Option<(&str, Expr)>,
        condition: Expr,
        step: Option<(&str, Expr)>,
        body: StmtKind,
    ) -> StmtKind {
        let assignment = |(target, value): (&str, Expr)| Assignment {
            target: ident(target),
            value,
        };
        StmtKind::Loop(LoopStmt {
            kind,
            initial: initial.map(assignment),
            condition,
            step: step.map(assignment),
            body: Box::new(stmt(body)),
        })
    }

    fn labels(values: Vec<Expr>, statement: StmtKind) -> CaseItem {
        CaseItem::Labels {
            labels: values,
            statement: stmt(statement),
        }
    }

    /// A parse of a module that holds nothing but the analog behavior
    /// written in `body`, which follows `analog`.
    fn behavior(body: &str) -> Parsed {
        parse(&format!("module m;\n  analog {body}\nendmodule\n"))
    }

    /// The analog blocks of the one module of `parsed`, whatever its
    /// diagnostics.
    fn analogs(parsed: &Parsed) -> Vec<AnalogBlock> {
        let [Item::Module(module)] = parsed.items() else {
            panic!("one module: {:?}", parsed.items())
        };
        module
            .items
            .iter()
            .filter_map(|item| match item {
                ModuleItem::Analog(block) => Some(block.clone()),
                _ => None,
            })
            .collect()
    }

    /// The one analog block of a parse, which holds no diagnostic.
    /// The one analog block of the one module of `parsed`.
    fn one_analog(parsed: &Parsed) -> AnalogBlock {
        let [analog] = &analogs(parsed)[..] else {
            panic!("one analog block")
        };
        analog.clone()
    }

    /// The one analog block of a parse, which holds no diagnostic.
    fn analog(parsed: &Parsed) -> AnalogBlock {
        assert!(parsed.diagnostics().is_empty(), "{:?}", parsed.messages());
        one_analog(parsed)
    }

    /// The statements of the one block of a parse, without spans.
    fn statement_shapes(parsed: &Parsed) -> Vec<Stmt> {
        let StmtKind::Block(block) = one_analog(parsed).statement.kind else {
            panic!("a block")
        };
        block.statements.iter().map(stmt_shape).collect()
    }

    fn value_of(statement: &Stmt) -> &Expr {
        match &statement.kind {
            StmtKind::Assignment(assignment) => &assignment.value,
            StmtKind::Contribution(contribution) => &contribution.value,
            kind => panic!("neither an assignment nor a contribution: {kind:?}"),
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
        assert!(parsed.diagnostics().is_empty(), "{:?}", parsed.messages());
        let [Item::Nature(base), Item::Nature(alias), Item::Nature(derived)] = parsed.items()
        else {
            panic!("three natures: {:?}", parsed.items())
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
        assert!(parsed.diagnostics().is_empty(), "{:?}", parsed.messages());
        let [Item::Discipline(electrical), Item::Discipline(domainless)] = parsed.items() else {
            panic!("two disciplines: {:?}", parsed.items())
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
                other => panic!("a declaration: {other:?}"),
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
        assert!(parsed.diagnostics().is_empty(), "{:?}", parsed.messages());
        assert_eq!(parsed.items().len(), 2);
        assert_eq!(
            parsed
                .items()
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
        assert!(parsed.diagnostics().is_empty(), "{:?}", parsed.messages());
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
        assert!(parsed.diagnostics().is_empty(), "{:?}", parsed.messages());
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
                    .diagnostics()
                    .iter()
                    .all(|diagnostic| diagnostic.severity == Severity::Error),
                "{text}"
            );
            assert_eq!(parsed.anchors().len(), parsed.diagnostics().len(), "{text}");
            let map = parsed.source.source_map();
            for diagnostic in parsed.diagnostics().iter() {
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
        let [Item::Module(m), Item::Module(broken), Item::Module(good)] = parsed.items() else {
            panic!("three modules: {:?}", parsed.items())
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
            let [Item::Module(module)] = parsed.items() else {
                panic!("one module: {:?}", parsed.items())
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
        assert!(parsed.diagnostics().is_empty(), "{:?}", parsed.messages());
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
            let [Item::Module(module)] = parsed.items() else {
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
        assert!(parsed.diagnostics().is_empty(), "{:?}", parsed.messages());
        // Walking the highest tree the parser builds does not overflow.
        assert!(!format!("{:?}", parsed.items().to_vec()).is_empty());
    }

    #[test]
    fn an_expression_too_deep_does_not_change_how_the_next_ones_are_read() {
        let deep = format!("{}1{}", "(".repeat(200), ")".repeat(200));
        let text = format!(
            "module m;\n{}  parameter real ok = (-f((1)));\nendmodule\n",
            format!("  parameter real r = {deep};\n").repeat(130)
        );
        let parsed = parse(&text);
        let [Item::Module(module)] = parsed.items() else {
            panic!("one module")
        };
        let params = parameters(module);
        assert_eq!(params.len(), 131);
        assert!(!holds_missing(&params[130].default));
    }

    #[test]
    fn a_declaration_an_include_runs_through_keeps_both_of_its_ends() {
        let temp = Scratch::new("parser-split");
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
        let parsed = Parsed::new(out);
        assert!(parsed.diagnostics().is_empty(), "{:?}", parsed.messages());
        let [Item::Module(module)] = parsed.items() else {
            panic!("one module: {:?}", parsed.items())
        };
        let map = parsed.source.source_map();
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
        let temp = Scratch::new("parser-included");
        let header = temp.write(
            "disc.vams",
            "discipline electrical;\n  potential;\nenddiscipline\n",
        );
        let root = temp.write("top.va", "`include \"disc.vams\"\nmodule m;\nendmodule\n");
        let out = expand_includes(&root, &SourceOptions::default()).expect("no diagnostic");
        let parsed = Parsed::new(out);
        assert_eq!(parsed.items().len(), 2);
        let diagnostics: Vec<Diagnostic> = parsed.diagnostics().iter().cloned().collect();
        let [diagnostic] = &diagnostics[..] else {
            panic!("one diagnostic: {diagnostics:?}")
        };
        assert_eq!(diagnostic.kind, Kind::UnexpectedToken);
        assert_eq!(
            diagnostic.message,
            "expected the name of a nature, found `;`"
        );
        let map = parsed.source.source_map();
        let loc = map
            .lookup(diagnostic.span.expect("a span").lo)
            .expect("located");
        assert_eq!(map.file(loc.file).name(), header.display().to_string());
        assert_eq!((loc.line, loc.column), (2, 12));
        assert_eq!(map.snippet(diagnostic.span.unwrap()), Some(";"));
        assert_eq!(
            parsed.render(),
            format!(
                "{}:2:12: error: expected the name of a nature, found `;`\n  included from {}:1:1\n",
                header.display(),
                root.display()
            )
        );
    }

    #[test]
    fn an_analog_block_keeps_its_statements() {
        let source = concat!(
            "module m(p, n, ctl);\n",
            "  inout p, n, ctl;\n",
            "  electrical p, n, ctl;\n",
            "  branch (p, n) ab;\n",
            "  parameter real r = 1k;\n",
            "  real x, y;\n",
            "  (* note = \"the behavior\" *)\n",
            "  analog begin : behavior\n",
            "    real v, i;\n",
            "    integer count;\n",
            "    parameter real limit = 1.0;\n",
            "    v = V(p, n);\n",
            "    (* counted = 1 *) count = 0;\n",
            "    i = I(ab);\n",
            "    I(p, n) <+ v / r + ddt(i);\n",
            "    if (v > limit) begin : high\n",
            "      real peak;\n",
            "      peak = v;\n",
            "      count = count + 1;\n",
            "    end else if (v < -limit) x = -1;\n",
            "    else y = 1;\n",
            "    case (count)\n",
            "      0, 1: V(ab) <+ 0;\n",
            "      default: ;\n",
            "    endcase\n",
            "  end\n",
            "  analog initial x = 0;\n",
            "  analog V(n) <+ x;\n",
            "endmodule\n",
        );
        let parsed = parse(source);
        let module = parsed.module();
        let [ModuleItem::Port(_), ModuleItem::Node(_), ModuleItem::Branch(_), ModuleItem::Parameter(_), ModuleItem::Variable(_), ModuleItem::Analog(behavior), ModuleItem::Analog(initial), ModuleItem::Analog(single)] =
            &module.items[..]
        else {
            panic!("the items of the module: {:?}", module.items)
        };

        assert_eq!(attribute_names(&behavior.attributes), ["note"]);
        assert!(!behavior.initial);
        let from = source.find("analog begin").expect("the block");
        let to = source.find("\n  analog initial").expect("what follows");
        assert_eq!(parsed.snippet(behavior.span), &source[from..to]);
        let StmtKind::Block(block) = &behavior.statement.kind else {
            panic!("a sequential block")
        };
        assert_eq!(
            parsed.snippet(behavior.statement.span),
            &source[from + "analog ".len()..to]
        );

        assert_eq!(name(block.name.as_ref().expect("named")), "behavior");
        let [BlockItem::Variable(reals), BlockItem::Variable(integers), BlockItem::Parameter(limit)] =
            &block.declarations[..]
        else {
            panic!("the declarations: {:?}", block.declarations)
        };
        assert_eq!(
            (
                reals.ty,
                reals.vars.iter().map(|v| name(&v.name)).collect::<Vec<_>>(),
                integers.ty,
                integers
                    .vars
                    .iter()
                    .map(|v| name(&v.name))
                    .collect::<Vec<_>>(),
                limit.ty,
                limit
                    .params
                    .iter()
                    .map(|p| name(&p.name))
                    .collect::<Vec<_>>(),
                shape(&limit.params[0].default),
            ),
            (
                Type::Real,
                vec!["v", "i"],
                Type::Integer,
                vec!["count"],
                Type::Real,
                vec!["limit"],
                real(1.0)
            )
        );
        assert_eq!(
            (
                parsed.snippet(reals.span),
                parsed.snippet(integers.span),
                parsed.snippet(limit.span)
            ),
            (
                "real v, i;",
                "integer count;",
                "parameter real limit = 1.0;"
            )
        );

        let shapes: Vec<Stmt> = block.statements.iter().map(stmt_shape).collect();
        assert_eq!(
            shapes,
            vec![
                stmt(assign("v", fcn("V", vec![id("p"), id("n")]))),
                Stmt {
                    kind: assign("count", int(0)),
                    span: zero(),
                    attributes: vec![Attribute {
                        name: ident("counted"),
                        value: Some(int(1)),
                        span: zero(),
                    }],
                },
                stmt(assign("i", fcn("I", vec![id("ab")]))),
                stmt(contribute(
                    "I",
                    nets("p", "n"),
                    bin(
                        BinaryOp::Add,
                        bin(BinaryOp::Div, id("v"), id("r")),
                        fcn("ddt", vec![id("i")])
                    )
                )),
                stmt(if_stmt(
                    vec![
                        // A named block nested in a named block declares a
                        // variable of its own.
                        arm(
                            bin(BinaryOp::Gt, id("v"), id("limit")),
                            seq_block(
                                Some("high"),
                                vec![declared(Type::Real, &[("peak", None)])],
                                vec![
                                    assign("peak", id("v")),
                                    assign("count", bin(BinaryOp::Add, id("count"), int(1))),
                                ]
                            )
                        ),
                        arm(
                            bin(BinaryOp::Lt, id("v"), minus(id("limit"))),
                            assign("x", minus(int(1)))
                        ),
                    ],
                    Some(assign("y", int(1)))
                )),
                stmt(StmtKind::Case(CaseStmt {
                    kind: CaseKind::Case,
                    selector: id("count"),
                    items: vec![
                        labels(vec![int(0), int(1)], contribute("V", one("ab"), int(0))),
                        CaseItem::Default(stmt(StmtKind::Null)),
                    ],
                })),
            ]
        );
        assert_eq!(
            block
                .statements
                .iter()
                .map(|statement| parsed.snippet(statement.span))
                .collect::<Vec<_>>(),
            [
                "v = V(p, n);",
                "count = 0;",
                "i = I(ab);",
                "I(p, n) <+ v / r + ddt(i);",
                "if (v > limit) begin : high\n      real peak;\n      peak = v;\n      count = count + 1;\n    end else if (v < -limit) x = -1;\n    else y = 1;",
                "case (count)\n      0, 1: V(ab) <+ 0;\n      default: ;\n    endcase",
            ]
        );
        let StmtKind::Contribution(contribution) = &block.statements[3].kind else {
            panic!("a contribution")
        };
        assert_eq!(
            (
                parsed.snippet(contribution.target.span),
                parsed.snippet(contribution.target.function.span),
                name(&contribution.target.function),
            ),
            ("I(p, n)", "I", "I")
        );
        match &contribution.target.branch {
            AccessBranch::Nets { from, to } => {
                assert_eq!(
                    (name(from), name(to), parsed.snippet(from.span)),
                    ("p", "n", "p")
                );
            }
            other => panic!("a branch from one net to another: {other:?}"),
        }
        let StmtKind::If(conditional) = &block.statements[4].kind else {
            panic!("a conditional statement")
        };
        assert_eq!(
            (
                parsed.snippet(conditional.arms[1].condition.span),
                parsed.snippet(conditional.arms[1].statement.span),
                parsed.snippet(conditional.otherwise.as_ref().expect("else").span),
            ),
            ("v < -limit", "x = -1;", "y = 1;")
        );
        let StmtKind::Block(high) = &conditional.arms[0].statement.kind else {
            panic!("a named block inside the block")
        };
        assert_eq!(
            (
                name(high.name.as_ref().expect("named")),
                parsed.snippet(high.declarations[0].span()),
                parsed.snippet(high.statements[0].span),
            ),
            ("high", "real peak;", "peak = v;")
        );
        let StmtKind::Case(case) = &block.statements[5].kind else {
            panic!("a case statement")
        };
        assert_eq!(parsed.snippet(case.selector.span), "count");
        let [CaseItem::Labels { labels, statement }, CaseItem::Default(_)] = &case.items[..] else {
            panic!("two items: {:?}", case.items)
        };
        assert_eq!(
            (
                labels
                    .iter()
                    .map(|l| parsed.snippet(l.span))
                    .collect::<Vec<_>>(),
                parsed.snippet(statement.span)
            ),
            (vec!["0", "1"], "V(ab) <+ 0;")
        );

        assert!(initial.initial);
        assert!(initial.attributes.is_empty());
        assert_eq!(
            (stmt_shape(&initial.statement), parsed.snippet(initial.span)),
            (stmt(assign("x", int(0))), "analog initial x = 0;")
        );
        assert!(!single.initial);
        assert_eq!(
            (
                stmt_shape(&single.statement),
                parsed.snippet(single.span),
                parsed.snippet(single.statement.span)
            ),
            (
                stmt(contribute("V", one("n"), id("x"))),
                "analog V(n) <+ x;",
                "V(n) <+ x;"
            )
        );
        match &single.statement.kind {
            StmtKind::Contribution(contribution) => {
                match &contribution.target.branch {
                    AccessBranch::One(net) => assert_eq!(name(net), "n"),
                    other => panic!("a net and the ground: {other:?}"),
                }
                assert_eq!(parsed.snippet(contribution.target.span), "V(n)");
            }
            other => panic!("a contribution: {other:?}"),
        }
    }

    #[test]
    fn a_dangling_else_binds_to_the_nearest_if() {
        let parsed = behavior(
            "begin\n  \
             if (a) if (b) x = 1; else y = 2;\n  \
             if (a) begin if (b) x = 1; end else y = 2;\n\
             end",
        );
        let shapes = statement_shapes(&parsed);
        assert_eq!(
            shapes,
            vec![
                stmt(if_stmt(
                    vec![arm(
                        id("a"),
                        if_stmt(
                            vec![arm(id("b"), assign("x", int(1)))],
                            Some(assign("y", int(2)))
                        )
                    )],
                    None
                )),
                stmt(if_stmt(
                    vec![arm(
                        id("a"),
                        seq_block(
                            None,
                            vec![],
                            vec![if_stmt(vec![arm(id("b"), assign("x", int(1)))], None)]
                        )
                    )],
                    Some(assign("y", int(2)))
                )),
            ]
        );
        let analog = one_analog(&parsed);
        let StmtKind::Block(block) = &analog.statement.kind else {
            panic!("a block")
        };
        let [bare, braced] = &block.statements[..] else {
            panic!("two conditional statements")
        };
        let StmtKind::If(bare_if) = &bare.kind else {
            panic!("an `if`")
        };
        let StmtKind::If(braced_if) = &braced.kind else {
            panic!("an `if`")
        };
        assert!(bare_if.otherwise.is_none());
        assert_eq!(
            (
                parsed.snippet(bare.span),
                parsed.snippet(bare_if.arms[0].statement.span),
                parsed.snippet(braced.span),
                parsed.snippet(braced_if.arms[0].statement.span),
                parsed.snippet(braced_if.otherwise.as_ref().expect("else").span),
            ),
            (
                "if (a) if (b) x = 1; else y = 2;",
                "if (b) x = 1; else y = 2;",
                "if (a) begin if (b) x = 1; end else y = 2;",
                "begin if (b) x = 1; end",
                "y = 2;",
            )
        );
    }

    #[test]
    fn expressions_in_analog_statements_follow_the_precedence_of_the_lrm() {
        use BinaryOp::*;
        let cases: Vec<(&str, Expr)> = vec![
            (
                "x = a + b * c;",
                bin(Add, id("a"), bin(Mul, id("b"), id("c"))),
            ),
            (
                "x = (a + b) * c;",
                bin(Mul, bin(Add, id("a"), id("b")), id("c")),
            ),
            (
                "x = a - b - c;",
                bin(Sub, bin(Sub, id("a"), id("b")), id("c")),
            ),
            (
                // As in a parameter, the power operator binds left to right.
                "x = 2 ** 3 ** 2;",
                bin(Pow, bin(Pow, int(2), int(3)), int(2)),
            ),
            (
                "x = a || b && c | d ^ e & f == g < h << i + j * k ** l;",
                bin(
                    LogOr,
                    id("a"),
                    bin(
                        LogAnd,
                        id("b"),
                        bin(
                            BitOr,
                            id("c"),
                            bin(
                                BitXor,
                                id("d"),
                                bin(
                                    BitAnd,
                                    id("e"),
                                    bin(
                                        Eq,
                                        id("f"),
                                        bin(
                                            Lt,
                                            id("g"),
                                            bin(
                                                Shl,
                                                id("h"),
                                                bin(
                                                    Add,
                                                    id("i"),
                                                    bin(Mul, id("j"), bin(Pow, id("k"), id("l"))),
                                                ),
                                            ),
                                        ),
                                    ),
                                ),
                            ),
                        ),
                    ),
                ),
            ),
            (
                "x = a ? 1 : b ? 2 : 3;",
                choice(id("a"), int(1), choice(id("b"), int(2), int(3))),
            ),
            (
                "x = -a * +b;",
                bin(Mul, minus(id("a")), un(UnaryOp::Plus, id("b"))),
            ),
            // The lexer reads `~&` as the nand operator, the longest match.
            (
                "x = !~&a;",
                un(UnaryOp::LogicalNot, un(UnaryOp::Nand, id("a"))),
            ),
            ("x = - -a;", minus(minus(id("a")))),
            (
                "x = sqrt(2) + exp(1) * $vt;",
                bin(
                    Add,
                    fcn("sqrt", vec![int(2)]),
                    bin(Mul, fcn("exp", vec![int(1)]), id("$vt")),
                ),
            ),
            (
                "x = -ln(P_K / P_Q);",
                minus(fcn("ln", vec![bin(Div, id("P_K"), id("P_Q"))])),
            ),
            (
                "x = pow(a, 2) - hypot(a, b);",
                bin(
                    Sub,
                    fcn("pow", vec![id("a"), int(2)]),
                    fcn("hypot", vec![id("a"), id("b")]),
                ),
            ),
            (
                "x = tanh(a) + limexp(a) + $temperature;",
                bin(
                    Add,
                    bin(
                        Add,
                        fcn("tanh", vec![id("a")]),
                        fcn("limexp", vec![id("a")]),
                    ),
                    id("$temperature"),
                ),
            ),
            (
                "x = $vt(t) + $param_given(r);",
                bin(
                    Add,
                    fcn("$vt", vec![id("t")]),
                    fcn("$param_given", vec![id("r")]),
                ),
            ),
            (
                "I(p, n) <+ ddt(V(p, n)) + $param_given(c);",
                bin(
                    Add,
                    fcn("ddt", vec![fcn("V", vec![id("p"), id("n")])]),
                    fcn("$param_given", vec![id("c")]),
                ),
            ),
            ("V(p, n) <+ a ? b : c;", choice(id("a"), id("b"), id("c"))),
        ];
        for (text, expected) in &cases {
            let parsed = behavior(text);
            let analog = analog(&parsed);
            assert_eq!(shape(value_of(&analog.statement)), *expected, "{text}");
            let statement = text.strip_suffix(';').expect("the semicolon");
            let value = statement
                .split_once(" <+ ")
                .or_else(|| statement.split_once(" = "))
                .map(|(_, value)| value)
                .expect("the value");
            assert_eq!(
                parsed.snippet(value_of(&analog.statement).span),
                value,
                "{text}"
            );
            assert_eq!(parsed.snippet(analog.statement.span), *text, "{text}");
        }

        // The same operators in the condition of a statement, and in the
        // parameter the statements read.
        let parsed = parse(concat!(
            "module m;\n",
            "  parameter real p = 1 + 2 * 3, q = -(1 + 2);\n",
            "  analog if (a + b * c > -p ? q : !r) x = 1;\n",
            "endmodule\n",
        ));
        assert!(parsed.diagnostics().is_empty(), "{:?}", parsed.messages());
        let module = parsed.module();
        let [.., q] = parameters(&module)[..] else {
            panic!("two parameters")
        };
        assert_eq!(shape(&q.default), minus(bin(BinaryOp::Add, int(1), int(2))));
        let analog = one_analog(&parsed);
        let StmtKind::If(conditional) = &analog.statement.kind else {
            panic!("a conditional statement")
        };
        assert_eq!(
            shape(&conditional.arms[0].condition),
            choice(
                bin(
                    Gt,
                    bin(Add, id("a"), bin(Mul, id("b"), id("c"))),
                    minus(id("p"))
                ),
                id("q"),
                un(UnaryOp::LogicalNot, id("r"))
            )
        );
        assert_eq!(
            parsed.snippet(conditional.arms[0].condition.span),
            "a + b * c > -p ? q : !r"
        );
    }

    #[test]
    fn an_assignment_pattern_is_read_as_a_list_of_its_entries() {
        // The inline table of the noise functions (4.6.4.3), with the
        // optional name of the source after it; and a pattern anywhere an
        // expression stands, which the stage after this one reports.
        let parsed = behavior(concat!(
            "begin\n",
            "    I(p, n) <+ k * noise_table('{1.0, 1e-20, 1e3, 1e-22}, \"table\")\n",
            "      + noise_table_log('{10, 2e-20,\n",
            "                         -3});\n",
            "    x = '{a, f(b), c ? 1 : 2, (d)};\n",
            "    y = '{1, '{2, 3}};\n",
            "    z = '{};\n",
            "end",
        ));
        assert!(parsed.diagnostics().is_empty(), "{:?}", parsed.messages());
        use BinaryOp::{Add, Mul};
        let list = |entries: Vec<Expr>| expr(ExprKind::List(entries));
        let table = fcn(
            "noise_table",
            vec![
                list(vec![real(1.0), real(1e-20), real(1e3), real(1e-22)]),
                expr(ExprKind::Str("table".to_owned())),
            ],
        );
        let logarithmic = fcn(
            "noise_table_log",
            vec![list(vec![int(10), real(2e-20), minus(int(3))])],
        );
        assert_eq!(
            statement_shapes(&parsed),
            vec![
                stmt(contribute(
                    "I",
                    nets("p", "n"),
                    bin(Add, bin(Mul, id("k"), table.clone()), logarithmic.clone()),
                )),
                stmt(assign(
                    "x",
                    list(vec![
                        id("a"),
                        fcn("f", vec![id("b")]),
                        choice(id("c"), int(1), int(2)),
                        id("d"),
                    ])
                )),
                stmt(assign("y", list(vec![int(1), list(vec![int(2), int(3)])]))),
                stmt(assign("z", list(Vec::new()))),
            ]
        );
        // A pattern covers its `'{` and its `}`, over the lines it is
        // written on, and each entry the text it is written in.
        let StmtKind::Block(block) = one_analog(&parsed).statement.kind else {
            panic!("a block")
        };
        let (pattern, name_arg) = {
            let (_, product, _) = binary(value_of(&block.statements[0]));
            let (_, _, product) = binary(product);
            let (_, args) = call(product);
            (&args[0], &args[1])
        };
        assert_eq!(parsed.snippet(pattern.span), "'{1.0, 1e-20, 1e3, 1e-22}");
        assert_eq!(parsed.snippet(name_arg.span), "\"table\"");
        let ExprKind::List(entries) = &pattern.kind else {
            panic!("a pattern")
        };
        for (entry, written) in entries.iter().zip(["1.0", "1e-20", "1e3", "1e-22"]) {
            assert_eq!(parsed.snippet(entry.span), written);
        }
        let (_, _, parsed_logarithmic) = binary(value_of(&block.statements[0]));
        let (_, args) = call(parsed_logarithmic);
        assert_eq!(
            parsed.snippet(args[0].span),
            "'{10, 2e-20,\n                         -3}"
        );
        let ExprKind::List(entries) = &args[0].kind else {
            panic!("a pattern")
        };
        assert_eq!(parsed.snippet(entries[2].span), "-3");

        // A pattern that is not closed is reported where its `}` should
        // stand, once; the entries read are kept, and the `;` that ends the
        // statement ends it too.
        let parsed = behavior("begin x = '{1, 2; y = 3; end");
        assert_eq!(
            parsed.messages(),
            ["expected `,` or `}` after an entry of the assignment pattern, found `;`"]
        );
        assert_eq!(parsed.anchors(), [";"]);
        assert_eq!(
            statement_shapes(&parsed),
            vec![
                stmt(assign("x", list(vec![int(1), int(2)]))),
                stmt(assign("y", int(3))),
            ]
        );
        let parsed = behavior("x = '{1, 2");
        assert_eq!(
            parsed.messages(),
            [
                "expected `,` or `}` after an entry of the assignment pattern, found `endmodule`",
                "expected `;` after the assignment, found `endmodule`",
            ]
        );
        // An entry that is missing is reported, and so is a comma that is;
        // what stands in the place of the `}` is left for what follows.
        let parsed = behavior("x = '{1, , 2 3};");
        assert_eq!(
            parsed.messages(),
            [
                "expected an expression, found `,`",
                "expected `,` or `}` after an entry of the assignment pattern, found number `3`",
                "expected `;` after the assignment, found number `3`",
                "expected a declaration, found number `3`",
            ]
        );
        assert_eq!(parsed.anchors(), [",", "3", "3", "3"]);
        // A trailing comma asks for another entry.
        let parsed = behavior("x = '{1, 2,");
        assert_eq!(
            parsed.messages(),
            [
                "expected an expression, found `endmodule`",
                "expected `,` or `}` after an entry of the assignment pattern, found `endmodule`",
                "expected `;` after the assignment, found `endmodule`",
            ]
        );
        // An apostrophe apart from a brace is no token of an expression.
        let parsed = behavior("x = ' {1};");
        assert_eq!(
            parsed.messages(),
            ["expected a value for the variable, found `'`"]
        );

        // A pattern nests a level, as a parenthesized expression does.
        let parsed = behavior(&format!("x = {}1{};", "'{".repeat(200), "}".repeat(200)));
        assert_eq!(parsed.kinds(), [Kind::NestingTooDeep]);
        assert!(holds_missing(value_of(&one_analog(&parsed).statement)));
        let parsed = behavior(&format!("x = {}1{};", "'{".repeat(128), "}".repeat(128)));
        assert!(parsed.diagnostics().is_empty(), "{:?}", parsed.messages());
        assert!(!value_of(&one_analog(&parsed).statement).is_missing());

        // A pattern inside a statement the parser skips is skipped with it,
        // its braces counted.
        let parsed = behavior("forever begin x = '{1, 2}; end");
        assert_eq!(parsed.kinds(), [Kind::Unsupported]);
        assert_eq!(parsed.anchors(), ["forever"]);
        // A loop is parsed, and so are the patterns in its header and body.
        let parsed = behavior("for (i = '{1, 2}; i < 2; i = i + 1) x = '{3, 4};");
        assert!(parsed.diagnostics().is_empty(), "{:?}", parsed.messages());
    }

    #[test]
    fn a_port_access_is_read_in_an_expression_alone() {
        let parsed = behavior(
            "begin\n  \
             if (I(<p>) > 0) x = 1;\n  \
             y = potential(<p>) + flow(<p>);\n  \
             potential(p) <+ flow(p) * r;\n  \
             I(<p>) <+ 1;\n\
             end",
        );
        assert_eq!(
            parsed.messages(),
            ["expected the name of a branch, or of a net, found `<`: the flow through a port is a probe alone and cannot be contributed to"]
        );
        assert_eq!(parsed.anchors(), ["<"]);
        assert_eq!(
            statement_shapes(&parsed),
            vec![
                stmt(if_stmt(
                    vec![arm(
                        bin(BinaryOp::Gt, port("I", "p"), int(0)),
                        assign("x", int(1))
                    )],
                    None
                )),
                stmt(assign(
                    "y",
                    bin(BinaryOp::Add, port("potential", "p"), port("flow", "p"))
                )),
                stmt(contribute(
                    "potential",
                    one("p"),
                    bin(BinaryOp::Mul, fcn("flow", vec![id("p")]), id("r"))
                )),
                stmt(StmtKind::Invalid),
            ]
        );
        let analog = one_analog(&parsed);
        let StmtKind::Block(block) = &analog.statement.kind else {
            panic!("a block")
        };
        let [StmtKind::If(conditional), StmtKind::Assignment(read), StmtKind::Contribution(source), _] =
            &block.statements.iter().map(|s| &s.kind).collect::<Vec<_>>()[..]
        else {
            panic!("four statements")
        };
        let source_span = block.statements[2].span;
        let ExprKind::Binary { lhs, .. } = &conditional.arms[0].condition.kind else {
            panic!("a comparison")
        };
        let ExprKind::PortAccess(access) = &lhs.kind else {
            panic!("a port access: {lhs:?}")
        };
        assert_eq!(
            (
                parsed.snippet(lhs.span),
                parsed.snippet(access.function.span),
                name(&access.function),
            ),
            ("I(<p>)", "I", "I")
        );
        match &access.branch {
            AccessBranch::Port(name_) => assert_eq!(parsed.snippet(name_.span), "p"),
            other => panic!("a port: {other:?}"),
        }
        let ExprKind::Binary { lhs, rhs, .. } = &read.value.kind else {
            panic!("a sum")
        };
        for (expr, function) in [(lhs, "potential"), (rhs, "flow")] {
            let ExprKind::PortAccess(access) = &expr.kind else {
                panic!("a port access: {expr:?}")
            };
            let expected = format!("{function}(<p>)");
            assert_eq!(
                (name(&access.function), parsed.snippet(expr.span)),
                (function, expected.as_str())
            );
        }
        assert_eq!(
            (
                parsed.snippet(source.target.span),
                name(&source.target.function),
                parsed.snippet(source_span)
            ),
            ("potential(p)", "potential", "potential(p) <+ flow(p) * r;")
        );
    }

    #[test]
    fn a_statement_error_is_anchored_to_its_line_and_column() {
        let source = "module m;\n  analog begin\n    I(p, n) <+ ;\n    x = ;\n  end\nendmodule\n";
        let parsed = parse(source);
        assert_eq!(
            parsed.messages(),
            [
                "expected the value contributed to the branch, found `;`",
                "expected a value for the variable, found `;`"
            ]
        );
        assert_eq!(parsed.kinds(), [Kind::UnexpectedToken; 2]);
        assert_eq!(parsed.anchors(), [";", ";"]);
        assert_eq!(parsed.places(), [(3, 16), (4, 9)]);
        // What could be read of each statement is kept.
        assert_eq!(
            statement_shapes(&parsed),
            vec![
                stmt(contribute("I", nets("p", "n"), expr(ExprKind::Missing))),
                stmt(assign("x", expr(ExprKind::Missing))),
            ]
        );
    }

    #[test]
    fn a_malformed_statement_is_reported_once_and_where_it_is() {
        let cases: &[(&str, Vec<&str>)] = &[
            (
                "analog",
                vec!["expected an analog statement, found `endmodule`"],
            ),
            (
                "analog begin",
                vec!["expected `end` to close the block, found `endmodule`"],
            ),
            (
                "analog begin x = 1",
                vec![
                    "expected `;` after the assignment, found `endmodule`",
                    "expected `end` to close the block, found `endmodule`",
                ],
            ),
            (
                "analog begin x = ; y = 2; end",
                vec!["expected a value for the variable, found `;`"],
            ),
            (
                "analog begin I(p, n) <+ ; V(q) <+ 1; end",
                vec!["expected the value contributed to the branch, found `;`"],
            ),
            (
                "analog begin x 1; end",
                vec!["expected `=` and a value after the variable, found number `1`"],
            ),
            (
                "analog begin V(a) = 1; end",
                vec!["expected `<+` and a value after the branch of the contribution, found `=`"],
            ),
            (
                "analog begin V(a.b) <+ 1; end",
                vec!["expected `)` after the branch, found `.`"],
            ),
            (
                "analog begin V(a, ) <+ 1; end",
                vec!["expected the name of a second net, or port, found `)`"],
            ),
            (
                "analog begin I(<p>) <+ 1; end",
                vec!["expected the name of a branch, or of a net, found `<`: the flow through a port is a probe alone and cannot be contributed to"],
            ),
            (
                "analog x = I(<);",
                vec!["expected a port name after `<`, found `)`"],
            ),
            (
                "analog x = I(<p);",
                vec!["expected `>` after the port name, found `)`"],
            ),
            (
                "analog begin if x = 1; y = 2; end",
                vec!["expected `(` after `if`, found identifier `x`"],
            ),
            (
                "analog begin if (x y = 1; end",
                vec!["expected `)` after the condition, found identifier `y`"],
            ),
            (
                "analog begin if (x) else y = 2; end",
                vec!["expected an analog statement, found `else`"],
            ),
            (
                "analog begin if (x) y = 1; else if z = 2; end",
                vec!["expected `(` after `else if`, found identifier `z`"],
            ),
            (
                "analog begin if () x = 1; end",
                vec!["expected a condition, found `)`"],
            ),
            (
                "analog begin case end",
                vec!["expected `(` after `case`, found `end`"],
            ),
            (
                "analog begin casex (x) 1: x = 1;",
                vec![
                    "expected `endcase` to close the case statement, found `endmodule`",
                    "expected `end` to close the block, found `endmodule`",
                ],
            ),
            (
                "analog begin case (x) 1 y = 2; endcase end",
                vec!["expected `:` after the values of the case item, found identifier `y`"],
            ),
            (
                "analog begin case (x) : y = 1; endcase end",
                vec!["expected a value the case compares with, or `default`, found `:`"],
            ),
            (
                "analog begin case (x) 1: ;",
                vec![
                    "expected `endcase` to close the case statement, found `endmodule`",
                    "expected `end` to close the block, found `endmodule`",
                ],
            ),
            (
                "analog begin x = 1",
                vec![
                    "expected `;` after the assignment, found `endmodule`",
                    "expected `end` to close the block, found `endmodule`",
                ],
            ),
            (
                "analog begin real v; v = 1; end",
                vec!["a block declares a parameter or a variable only when it is named, as in `begin : name`"],
            ),
            (
                "analog begin + ; end",
                vec!["expected an analog statement, found `+`"],
            ),
            (
                "analog begin endcase end",
                vec![
                    "expected `end` to close the block, found `endcase`",
                    "expected a declaration, found `endcase`",
                    "expected a declaration, found `end`",
                ],
            ),
            (
                "analog begin case (x)",
                vec![
                    "expected `endcase` to close the case statement, found `endmodule`",
                    "expected `end` to close the block, found `endmodule`",
                ],
            ),
        ];
        for (body, messages) in cases {
            let parsed = parse(&format!("module m;\n  {body}\nendmodule\n"));
            assert_eq!(parsed.messages(), *messages, "{body}");
            assert!(
                parsed
                    .diagnostics()
                    .iter()
                    .all(|diagnostic| diagnostic.severity == Severity::Error),
                "{body}"
            );
            assert_eq!(parsed.anchors().len(), parsed.diagnostics().len(), "{body}");
            let map = parsed.source.source_map();
            for diagnostic in parsed.diagnostics().iter() {
                assert!(
                    map.lookup(diagnostic.span.expect("a span").lo).is_some(),
                    "{body}: {diagnostic}"
                );
            }
        }
    }

    #[test]
    fn a_statement_cut_short_by_a_declaration_never_makes_the_parser_ask_twice() {
        // A statement that cannot be read is skipped up to the `;` that
        // ends it or to a keyword that begins a declaration, which it leaves.
        // Where that keyword stands the statements of the block end too: the
        // parser does not ask it for a statement again and again.
        let cases: &[(&str, Vec<&str>)] = &[
            (
                "analog begin x real y; end",
                vec![
                    "expected `=` and a value after the variable, found `real`",
                    "expected `end` to close the block, found `real`",
                    "expected a declaration, found `end`",
                ],
            ),
            (
                "analog begin for real y; end",
                vec![
                    "expected `(` after `for`, found `real`",
                    "expected `end` to close the block, found `real`",
                    "expected a declaration, found `end`",
                ],
            ),
            (
                "analog begin case (x) integer i; endcase end",
                vec![
                    "expected `endcase` to close the case statement, found `integer`",
                    "expected `end` to close the block, found `integer`",
                    "expected a declaration, found `endcase`",
                    "expected a declaration, found `end`",
                ],
            ),
            (
                "analog if (c) parameter real p = 1;",
                vec!["expected an analog statement, found `parameter`"],
            ),
        ];
        for (body, messages) in cases {
            let parsed = parse(&format!("module m;\n  {body}\nendmodule\n"));
            assert_eq!(parsed.messages(), *messages, "{body}");
        }
    }

    #[test]
    fn the_parser_goes_on_after_a_statement_it_cannot_read() {
        let source = concat!(
            "module m;\n",
            "  analog begin\n",
            "    + x;\n",
            "    I(p, n) <+ ;\n",
            "    y = 2;\n",
            "  end\n",
            "  parameter real r = 1;\n",
            "  analog V(q) <+ r;\n",
            "endmodule\n",
        );
        let parsed = parse(source);
        assert_eq!(
            parsed.messages(),
            [
                "expected an analog statement, found `+`",
                "expected the value contributed to the branch, found `;`",
            ]
        );
        let blocks = analogs(&parsed);
        let [first, second] = &blocks[..] else {
            panic!("two analog blocks: {}", blocks.len())
        };
        let StmtKind::Block(block) = &first.statement.kind else {
            panic!("a block")
        };
        let shapes: Vec<Stmt> = block.statements.iter().map(stmt_shape).collect();
        assert_eq!(
            shapes,
            vec![
                stmt(StmtKind::Invalid),
                stmt(contribute("I", nets("p", "n"), expr(ExprKind::Missing))),
                stmt(assign("y", int(2))),
            ]
        );
        assert_eq!(
            (
                parsed.snippet(block.statements[0].span),
                parsed.snippet(block.statements[1].span)
            ),
            ("+ x;", "I(p, n) <+ ;")
        );
        let [Item::Module(module)] = parsed.items() else {
            panic!("one module")
        };
        assert_eq!(
            module
                .items
                .iter()
                .map(|item| match item {
                    ModuleItem::Analog(_) => "analog",
                    ModuleItem::Parameter(declaration) => declaration.params[0].name.name.as_str(),
                    other => panic!("unexpected item: {other:?}"),
                })
                .collect::<Vec<_>>(),
            ["analog", "r", "analog"]
        );
        assert_eq!(
            stmt_shape(&second.statement),
            stmt(contribute("V", one("q"), id("r")))
        );
    }

    #[test]
    fn statements_nesting_too_deep_are_reported_once_and_left() {
        let deep = |body: String| {
            format!("module m;\n  analog {body}\n  parameter real r = 1;\nendmodule\n")
        };
        let n = 5000;
        let texts = [
            format!(
                "begin {} x = 1; {} end",
                "begin ".repeat(n),
                "end ".repeat(n)
            ),
            format!("{} x = 1;", "if (c) ".repeat(n)),
            format!(
                "{} x = 1; {}",
                "if (c) ".repeat(n),
                "else x = 2; ".repeat(n / 2)
            ),
            format!("{} ; {}", "case (c) 1: ".repeat(n), "endcase ".repeat(n)),
            format!(
                "case (c) 1: {} x = 1; {} endcase",
                "begin ".repeat(n),
                "end ".repeat(n)
            ),
        ];
        for text in &texts {
            let parsed = parse(&deep(text.clone()));
            assert_eq!(
                parsed.kinds(),
                [Kind::NestingTooDeep],
                "{}",
                &text[..40.min(text.len())]
            );
            assert_eq!(
                parsed.messages(),
                ["the statements nest more than 128 levels deep, deeper than the parser follows"]
            );
            let [Item::Module(module)] = parsed.items() else {
                panic!("one module")
            };
            let [.., ModuleItem::Parameter(parameters)] = &module.items[..] else {
                panic!("the declaration after the analog block is read too")
            };
            assert_eq!(
                (
                    name(&parameters.params[0].name),
                    shape(&parameters.params[0].default)
                ),
                ("r", int(1))
            );
            // Walking the deepest tree the parser builds does not overflow.
            assert!(!format!("{:?}", module).is_empty());
        }

        // The deepest statements the parser still reads, each holding the
        // deepest expression it still reads.
        let nested = format!(
            "begin {} x = 1; {} end",
            "begin ".repeat(126),
            "end ".repeat(126)
        );
        let deepest = format!(
            "begin {} x = {}1{}; {} end",
            "begin ".repeat(126),
            "(".repeat(128),
            ")".repeat(128),
            "end ".repeat(126)
        );
        for text in [nested, deepest] {
            let parsed = parse(&deep(text));
            assert!(parsed.diagnostics().is_empty(), "{:?}", parsed.messages());
            let analog = one_analog(&parsed);
            let mut statement = &analog.statement;
            let mut levels = 1;
            while let StmtKind::Block(block) = &statement.kind {
                let [inner] = &block.statements[..] else {
                    panic!("one statement in each block")
                };
                statement = inner;
                levels += 1;
            }
            assert_eq!(
                (
                    levels,
                    shape(value_of(statement)),
                    holds_missing(value_of(statement))
                ),
                (128, int(1), false)
            );
            assert!(!format!("{:?}", analog).is_empty());
        }
        // One level more, and the innermost statement is reported and left
        // unread: an invalid statement stands where it was written.
        let parsed = parse(&deep(format!(
            "begin {} x = 1; {} end",
            "begin ".repeat(127),
            "end ".repeat(127)
        )));
        assert_eq!(parsed.kinds(), [Kind::NestingTooDeep]);
        assert_eq!(parsed.anchors(), ["x"]);
        let analog = one_analog(&parsed);
        let mut statement = &analog.statement;
        let mut levels = 1;
        while let StmtKind::Block(block) = &statement.kind {
            let [inner] = &block.statements[..] else {
                panic!("one statement in each block")
            };
            statement = inner;
            levels += 1;
        }
        assert_eq!(
            (
                levels,
                matches!(statement.kind, StmtKind::Invalid),
                parsed.snippet(statement.span)
            ),
            (129, true, "x")
        );

        // A ladder of `else if` is one statement, however long.
        let ladder = format!("if (c) x = 1; {}", "else if (c) x = 1; ".repeat(10_000));
        let parsed = parse(&deep(ladder));
        assert!(parsed.diagnostics().is_empty(), "{:?}", parsed.messages());
        let analog = one_analog(&parsed);
        let StmtKind::If(conditional) = &analog.statement.kind else {
            panic!("a conditional statement")
        };
        assert_eq!(
            (conditional.arms.len(), conditional.otherwise.is_none()),
            (10_001, true)
        );
    }

    #[test]
    fn block_attributes_belong_to_the_following_declaration_or_statement() {
        for prefix in ["", ": b (* local *) real x;"] {
            let parsed = behavior(&format!(
                "begin {prefix} (* first *) x=1; (* second *) x=2; end"
            ));
            let StmtKind::Block(block) = analog(&parsed).statement.kind else {
                panic!("expected a block")
            };
            if !prefix.is_empty() {
                let [BlockItem::Variable(decl)] = &block.declarations[..] else {
                    panic!("expected one block variable")
                };
                assert_eq!(attribute_names(&decl.attributes), ["local"]);
            }
            let [first, second] = &block.statements[..] else {
                panic!("expected two statements")
            };
            assert_eq!(attribute_names(&first.attributes), ["first"]);
            assert_eq!(attribute_names(&second.attributes), ["second"]);
            assert_eq!(parsed.snippet(first.span), "x=1;");
        }
    }

    #[test]
    fn skipped_controls_consume_one_complete_statement() {
        for (control, kind) in [
            ("@(cross(V(clk)))", Unsupported::EventControl),
            ("@clock.rising", Unsupported::EventControl),
            ("@$root.bank[2].tick", Unsupported::EventControl),
        ] {
            for body in [
                "if (c) x=1; else x=2;",
                "(* tag *) if (c) if (d) x=1; else x=2; else x=3;",
                "case (c) 0: if (d) x=1; else x=2; default: begin x=3; end endcase",
                "begin : nested real x; case (c) 0: ; endcase if (d) ; else ; end",
                "repeat (2) @(tick) if (c) x=1; else x=2;",
            ] {
                let skipped = format!("{control} {body}");
                let parsed = behavior(&format!("begin if (a) {skipped} else y=4; I(p) <+ 3; end"));
                assert_eq!(parsed.kinds(), [Kind::Unsupported], "{skipped}");
                let StmtKind::Block(block) = one_analog(&parsed).statement.kind else {
                    panic!("expected a block")
                };
                let [outer, sibling] = &block.statements[..] else {
                    panic!("expected the outer if and its sibling after {skipped}")
                };
                let StmtKind::If(outer) = &outer.kind else {
                    panic!("expected if")
                };
                let then = &outer.arms[0].statement;
                assert_eq!(then.kind, StmtKind::Unsupported(kind));
                assert_eq!(parsed.snippet(then.span), skipped);
                assert_eq!(
                    stmt_shape(outer.otherwise.as_ref().expect("outer else")),
                    stmt(assign("y", int(4)))
                );
                assert_eq!(stmt_shape(sibling), stmt(contribute("I", one("p"), int(3))));
            }
        }
    }

    #[test]
    fn an_unclosed_delimiter_preserves_the_next_statement_and_module() {
        for (broken, kind) in [
            ("x = arr[0;", Kind::Unsupported),
            ("$display(x;", Kind::UnexpectedToken),
            ("x = arr[g(2);", Kind::Unsupported),
            ("$display({1, 2;", Kind::UnexpectedToken),
            ("begin x = arr[0 end", Kind::Unsupported),
            ("while (b) (* +;", Kind::UnterminatedAttribute),
            ("for (i=0; i<n; i=i+1;", Kind::UnexpectedToken),
            ("for (i=0; i<n; i=i+1 (* +;", Kind::UnterminatedAttribute),
        ] {
            let parsed = parse(&format!(
                "module m; analog begin {broken} I(p) <+ 3; end endmodule module next; endmodule"
            ));
            assert!(
                parsed.kinds().contains(&kind),
                "{broken}: {:?}",
                parsed.messages()
            );
            let [Item::Module(first), Item::Module(second)] = parsed.items() else {
                panic!("lost a module after {broken}")
            };
            assert_eq!(second.name.name, "next");
            let [ModuleItem::Analog(analog)] = &first.items[..] else {
                panic!("expected analog")
            };
            let StmtKind::Block(block) = &analog.statement.kind else {
                panic!("expected a block")
            };
            let [malformed, sibling] = &block.statements[..] else {
                panic!("lost sibling after {broken}")
            };
            assert_eq!(parsed.snippet(malformed.span), broken);
            assert_eq!(stmt_shape(sibling), stmt(contribute("I", one("p"), int(3))));
        }
    }

    #[test]
    fn a_deep_expression_leaves_the_statement_delimiters_for_its_caller() {
        let parsed = behavior(&format!(
            "begin x = {}0; if ({}1) y=2; I(p) <+ 3; end",
            "(".repeat(200),
            "-".repeat(200)
        ));
        assert_eq!(parsed.kinds(), [Kind::NestingTooDeep; 2]);
        assert_eq!(
            statement_shapes(&parsed),
            [
                stmt(assign("x", expr(ExprKind::Missing))),
                stmt(if_stmt(
                    vec![arm(expr(ExprKind::Missing), assign("y", int(2)))],
                    None
                )),
                stmt(contribute("I", one("p"), int(3))),
            ]
        );
    }

    #[test]
    fn an_analog_function_keeps_its_arguments_its_declarations_and_its_statement() {
        for body in [
            "begin f=a; end",
            "if (a) f=a; else begin f = 1.0; end",
            "case (a) 1: f=1; default: f=0; endcase",
        ] {
            let function = format!("analog function real f; input a; real a; {body} endfunction");
            let parsed = parse(&format!("module m; {function} analog I(p) <+ 1; endmodule"));
            assert!(
                parsed.diagnostics().is_empty(),
                "{body}: {:?}",
                parsed.messages()
            );
            let [Item::Module(module)] = parsed.items() else {
                panic!("expected one module")
            };
            let [ModuleItem::Function(decl), ModuleItem::Analog(next)] = &module.items[..] else {
                panic!("expected the function and the following contribution")
            };
            assert_eq!(parsed.snippet(decl.span), function);
            assert_eq!((name(&decl.name), decl.returns), ("f", Type::Real));
            assert_eq!(
                decl.arguments
                    .iter()
                    .map(|argument| name(&argument.name))
                    .collect::<Vec<_>>(),
                ["a"]
            );
            assert_eq!(decl.arguments[0].direction, Direction::Input);
            assert_eq!(parsed.snippet(decl.arguments[0].span), "input a");
            assert!(decl.attributes.is_empty());
            assert_eq!(
                stmt_shape(&next.statement),
                stmt(contribute("I", one("p"), int(1)))
            );
        }
    }

    #[test]
    fn an_analog_function_keeps_its_type_its_arguments_in_order_and_its_declarations() {
        let source = concat!(
            "module m;\n",
            "  (* desc = \"helper\" *)\n",
            "  analog function integer geom;\n",
            "    input l, w;\n",
            "    output area;\n",
            "    inout perim;\n",
            "    (* units = \"m\" *) parameter real k = 2.0;\n",
            "    integer i;\n",
            "    real l, w, area, perim;\n",
            "    begin geom = 3; i = k; end\n",
            "  endfunction\n",
            "  analog V(p) <+ 1;\n",
            "endmodule\n",
        );
        let parsed = parse(source);
        assert!(parsed.diagnostics().is_empty(), "{:?}", parsed.messages());
        let [Item::Module(module)] = parsed.items() else {
            panic!("one module")
        };
        let [ModuleItem::Function(decl), ModuleItem::Analog(_)] = &module.items[..] else {
            panic!("the function and the analog block: {:?}", module.items)
        };
        assert_eq!(parsed.snippet(decl.span).lines().count(), 9);
        assert_eq!(name(&decl.name), "geom");
        assert_eq!(decl.returns, Type::Integer);
        assert_eq!(attribute_names(&decl.attributes), ["desc"]);
        let arguments: Vec<(&str, Direction, &str)> = decl
            .arguments
            .iter()
            .map(|argument| {
                (
                    name(&argument.name),
                    argument.direction,
                    parsed.snippet(argument.span),
                )
            })
            .collect();
        assert_eq!(
            arguments,
            [
                ("l", Direction::Input, "input l"),
                ("w", Direction::Input, "input l, w"),
                ("area", Direction::Output, "output area"),
                ("perim", Direction::Inout, "inout perim"),
            ]
        );
        assert_eq!(decl.declarations.len(), 3);
        let [BlockItem::Parameter(parameters), BlockItem::Variable(index), BlockItem::Variable(reals)] =
            &decl.declarations[..]
        else {
            panic!("the declarations of the body: {:?}", decl.declarations)
        };
        assert_eq!(attribute_names(&parameters.attributes), ["units"]);
        assert_eq!(shape(&parameters.params[0].default), real(2.0));
        assert_eq!(index.ty, Type::Integer);
        assert_eq!(
            names(
                &index
                    .vars
                    .iter()
                    .map(|var| var.name.clone())
                    .collect::<Vec<_>>()
            ),
            ["i"]
        );
        assert_eq!(reals.ty, Type::Real);
        assert_eq!(
            names(
                &reals
                    .vars
                    .iter()
                    .map(|var| var.name.clone())
                    .collect::<Vec<_>>()
            ),
            ["l", "w", "area", "perim"]
        );
        let StmtKind::Block(block) = &decl.statement.kind else {
            panic!("a block")
        };
        assert_eq!(block.statements.len(), 2);
        assert_eq!(
            parsed.snippet(block.statements[1].span),
            "i = k;",
            "every statement is written in the function"
        );

        // Without a type, the function returns a real; without a body, the
        // parser reports where the statement should stand.
        let parsed = parse("module m; analog function f; input a; real a; endfunction endmodule");
        assert_eq!(parsed.kinds(), [Kind::UnexpectedToken]);
        assert_eq!(parsed.anchors(), ["endfunction"]);
        let [Item::Module(module)] = parsed.items() else {
            panic!("one module")
        };
        let [ModuleItem::Function(decl)] = &module.items[..] else {
            panic!("the function: {:?}", module.items)
        };
        assert_eq!(decl.returns, Type::Real);
        assert!(matches!(decl.statement.kind, StmtKind::Invalid));
    }

    #[test]
    fn an_analog_function_cut_short_leaves_what_follows_it() {
        for (cut, anchors) in [
            (
                "analog function real f; input a; real a; f = a; ",
                vec!["endmodule"],
            ),
            (
                "analog function real f; input a; real a; ",
                vec!["endmodule", "endmodule"],
            ),
            (
                "analog function real f; input a; real a; begin f = a; ",
                vec!["endmodule", "endmodule"],
            ),
        ] {
            let parsed = parse(&format!("module m; {cut}endmodule"));
            assert_eq!(
                parsed.kinds(),
                vec![Kind::UnexpectedToken; anchors.len()],
                "{cut}: {:?}",
                parsed.messages()
            );
            assert_eq!(parsed.anchors(), anchors, "{cut}");
            let [Item::Module(module)] = parsed.items() else {
                panic!("one module")
            };
            let [ModuleItem::Function(_)] = &module.items[..] else {
                panic!("the function alone: {:?}", module.items)
            };
        }
        // The header is not the one of a digital function.
        let parsed =
            parse("module m; analog function real f(in real a); f = a; endfunction endmodule");
        assert_eq!(parsed.kinds(), [Kind::UnexpectedToken]);
        assert_eq!(parsed.anchors(), ["("]);
        let [Item::Module(module)] = parsed.items() else {
            panic!("one module")
        };
        let [ModuleItem::Function(decl)] = &module.items[..] else {
            panic!("the function alone: {:?}", module.items)
        };
        assert_eq!(name(&decl.name), "f");
        assert!(decl.arguments.is_empty(), "{:?}", decl.arguments);
        assert_eq!(
            stmt_shape(&decl.statement),
            stmt(assign("f", id("a"))),
            "the body is read after the header is skipped"
        );
    }

    #[test]
    fn loops_keep_their_keyword_their_expressions_and_their_statement() {
        for (text, expected) in [
            (
                "repeat (3) x = 1;",
                loop_stmt(LoopKind::Repeat, None, int(3), None, assign("x", int(1))),
            ),
            (
                "while (x > 0) x = x - 1;",
                loop_stmt(
                    LoopKind::While,
                    None,
                    bin(BinaryOp::Gt, id("x"), int(0)),
                    None,
                    assign("x", bin(BinaryOp::Sub, id("x"), int(1))),
                ),
            ),
            (
                "for (i = 0; i < n; i = i + 1) begin x = x + 1; y = 2; end",
                loop_stmt(
                    LoopKind::For,
                    Some(("i", int(0))),
                    bin(BinaryOp::Lt, id("i"), id("n")),
                    Some(("i", bin(BinaryOp::Add, id("i"), int(1)))),
                    seq_block(
                        None,
                        vec![],
                        vec![
                            assign("x", bin(BinaryOp::Add, id("x"), int(1))),
                            assign("y", int(2)),
                        ],
                    ),
                ),
            ),
            (
                "for (i = 0; i < 2; i = i + 1) for (j = i; j > 0; j = j - 1) ;",
                loop_stmt(
                    LoopKind::For,
                    Some(("i", int(0))),
                    bin(BinaryOp::Lt, id("i"), int(2)),
                    Some(("i", bin(BinaryOp::Add, id("i"), int(1)))),
                    loop_stmt(
                        LoopKind::For,
                        Some(("j", id("i"))),
                        bin(BinaryOp::Gt, id("j"), int(0)),
                        Some(("j", bin(BinaryOp::Sub, id("j"), int(1)))),
                        StmtKind::Null,
                    ),
                ),
            ),
        ] {
            let parsed = behavior(&format!("begin {text} V(p) <+ 1; end"));
            assert!(
                parsed.diagnostics().is_empty(),
                "{text}: {:?}",
                parsed.messages()
            );
            let shapes = statement_shapes(&parsed);
            assert_eq!(shapes[0], stmt(expected), "{text}");
            assert_eq!(shapes[1], stmt(contribute("V", one("p"), int(1))));
        }
        let parsed = behavior("for (i = 0; i < 2; i = i + 1) x = i;");
        assert!(parsed.diagnostics().is_empty(), "{:?}", parsed.messages());
        assert_eq!(
            parsed.snippet(one_analog(&parsed).statement.span),
            "for (i = 0; i < 2; i = i + 1) x = i;"
        );

        // Attributes before a loop belong to it.
        let parsed = behavior("(* keep *) repeat (2) x = 1;");
        assert!(parsed.diagnostics().is_empty(), "{:?}", parsed.messages());
        let looped = &one_analog(&parsed).statement;
        assert_eq!(attribute_names(&looped.attributes), ["keep"]);
        assert!(matches!(looped.kind, StmtKind::Loop(_)));
    }

    #[test]
    fn a_loop_the_parser_cannot_read_is_reported_once_and_skipped_whole() {
        // Without its `(`, or with what follows it unreadable up to a `;`,
        // the loop takes the statement that follows for the statement it
        // cannot read, and leaves what comes after it.
        for (bad, anchor, message) in [
            (
                "repeat x = 1; ",
                "x",
                "expected `(` after `repeat`, found identifier `x`",
            ),
            (
                "repeat (2 x = 1; ",
                "x",
                "expected `)` after the expression of the `repeat` loop, found identifier `x`",
            ),
            (
                "for i = 0; ",
                "i",
                "expected `(` after `for`, found identifier `i`",
            ),
        ] {
            let parsed = behavior(&format!("begin {bad}y = 2; end"));
            assert_eq!(
                parsed.kinds(),
                [Kind::UnexpectedToken],
                "{bad}: {:?}",
                parsed.messages()
            );
            assert_eq!(parsed.anchors(), [anchor], "{bad}");
            assert_eq!(parsed.messages(), [message], "{bad}");
            assert_eq!(
                statement_shapes(&parsed),
                vec![stmt(StmtKind::Invalid), stmt(assign("y", int(2))),],
                "{bad}"
            );
        }
        // With a header it cannot read, the loop is skipped with the one
        // statement that is its body, whatever it holds, and reported once.
        for (bad, anchor, message) in [
            (
                "while () ",
                ")",
                "expected how many times the `while` loop runs, found `)`",
            ),
            (
                "for (i 0; i < 2; i = i + 1) ",
                "0",
                "expected `=` after the variable, found number `0`",
            ),
            (
                "for (i = 0 i < 2; i = i + 1) ",
                "i",
                "expected `;` after the first assignment of the `for` loop, found identifier `i`",
            ),
            (
                "for (i = 0; ; i = i + 1) ",
                ";",
                "expected the condition of the `for` loop, found `;`",
            ),
            (
                "for (i = 0; i < 2 i = i + 1) ",
                "i",
                "expected `;` after the condition of the `for` loop, found identifier `i`",
            ),
            (
                "for (i = 0; i < 2; i + 1) ",
                "+",
                "expected `=` after the variable, found `+`",
            ),
            (
                "for (i = 0; i < 2; i = i + 1 x = 1) ",
                "x",
                "expected `)` after the last assignment of the `for` loop, found identifier `x`",
            ),
        ] {
            for body in [
                "x = 1;",
                "if (c) x=1; else x=2;",
                "case (c) 0: x=1; default: begin x=2; end endcase",
                "begin : nested real x; x = 1; end",
                "for (j = 0; j < 2; j = j + 1) begin x = 1; end",
            ] {
                let parsed = behavior(&format!("begin {bad}{body} y = 2; end"));
                assert_eq!(
                    parsed.kinds(),
                    [Kind::UnexpectedToken],
                    "{bad}{body}: {:?}",
                    parsed.messages()
                );
                assert_eq!(parsed.anchors(), [anchor], "{bad}{body}");
                assert_eq!(parsed.messages(), [message], "{bad}{body}");
                let shapes = statement_shapes(&parsed);
                assert_eq!(shapes.len(), 2, "{bad}{body}: {shapes:?}");
                assert_eq!(shapes[0].kind, StmtKind::Invalid, "{bad}{body}");
                assert_eq!(shapes[1], stmt(assign("y", int(2))), "{bad}{body}");
            }
        }
    }

    #[test]
    fn forever_and_return_are_reported_and_skipped_as_one_statement() {
        let parsed = behavior(
            "begin forever begin x = 1; end if (c) return x; else y = 1; return; V(p) <+ 1; end",
        );
        assert_eq!(parsed.kinds(), [Kind::Unsupported; 3]);
        assert_eq!(
            parsed.messages(),
            [
                "the parser does not read a `forever` loop yet, and skips it",
                "the parser does not read a `return` statement yet, and skips it",
                "the parser does not read a `return` statement yet, and skips it",
            ]
        );
        assert_eq!(parsed.anchors(), ["forever", "return", "return"]);
        let shapes = statement_shapes(&parsed);
        assert_eq!(
            shapes,
            vec![
                stmt(StmtKind::Unsupported(Unsupported::Forever)),
                stmt(if_stmt(
                    vec![arm(id("c"), StmtKind::Unsupported(Unsupported::Return))],
                    Some(assign("y", int(1)))
                )),
                stmt(StmtKind::Unsupported(Unsupported::Return)),
                stmt(contribute("V", one("p"), int(1))),
            ]
        );
    }

    #[test]
    fn an_empty_case_reports_its_missing_item_at_endcase() {
        for keyword in ["case", "casex", "casez"] {
            let parsed = behavior(&format!("begin {keyword} (x) endcase y=1; end"));
            assert_eq!(parsed.kinds(), [Kind::UnexpectedToken]);
            assert_eq!(parsed.anchors(), ["endcase"]);
            let shapes = statement_shapes(&parsed);
            let [case, next] = &shapes[..] else {
                panic!("expected case and assignment")
            };
            assert!(matches!(&case.kind, StmtKind::Case(case) if case.items.is_empty()));
            assert_eq!(next, &stmt(assign("y", int(1))));
        }
    }

    #[test]
    fn reserved_words_in_assignments_must_be_valid_callees() {
        for (bad, anchor) in [
            ("potential = 1;", "potential"),
            ("flow[0] = 1;", "flow"),
            ("x = if(a);", "if"),
            ("x = cross(a);", "cross"),
        ] {
            let parsed = behavior(&format!("begin {bad} x = ddt(a) + potential(p); end"));
            assert_eq!(parsed.kinds(), [Kind::UnexpectedToken], "{bad}");
            assert_eq!(parsed.anchors(), [anchor]);
            let shapes = statement_shapes(&parsed);
            let [bad_stmt, good] = &shapes[..] else {
                panic!("expected two statements")
            };
            if bad.starts_with("x =") {
                assert_eq!(bad_stmt, &stmt(assign("x", expr(ExprKind::Missing))));
            } else {
                assert_eq!(bad_stmt.kind, StmtKind::Invalid);
            }
            assert_eq!(
                good,
                &stmt(assign(
                    "x",
                    bin(
                        BinaryOp::Add,
                        fcn("ddt", vec![id("a")]),
                        fcn("potential", vec![id("p")])
                    )
                ))
            );
        }
    }

    #[test]
    fn unsupported_analog_constructs_are_reported_and_kept() {
        let source = concat!(
            "module m;\n",
            "  analog begin\n",
            "    forever x = 1;\n",
            "    @(cross(V(clk) - vth, +1)) begin x = 0; end\n",
            "    V(out): V(in) == 0;\n",
            "    x[0] = 1;\n",
            "    y = x[0] + 1;\n",
            "    V(p) <+ 1;\n",
            "  end\n",
            "endmodule\n",
        );
        let parsed = parse(source);
        assert_eq!(parsed.kinds(), [Kind::Unsupported; 5]);
        assert_eq!(
            parsed.messages(),
            [
                "the parser does not read a `forever` loop yet, and skips it",
                "the parser does not read an analog event control yet, and skips it",
                "the parser does not read an indirect contribution yet, and skips it",
                "the parser does not read the assignment to an element of an array yet, and skips it",
                "the parser does not read an element of an array yet, and skips it",
            ]
        );
        assert_eq!(parsed.anchors(), ["forever", "@", "V(out)", "[", "["]);
        assert_eq!(parsed.places(), [(3, 5), (4, 5), (5, 5), (6, 6), (7, 10)]);
        let shapes = statement_shapes(&parsed);
        assert_eq!(
            shapes,
            vec![
                stmt(StmtKind::Unsupported(Unsupported::Forever)),
                stmt(StmtKind::Unsupported(Unsupported::EventControl)),
                stmt(StmtKind::Unsupported(Unsupported::IndirectContribution)),
                stmt(StmtKind::Unsupported(Unsupported::ArrayElement)),
                stmt(assign(
                    "y",
                    bin(BinaryOp::Add, expr(ExprKind::Missing), int(1))
                )),
                stmt(contribute("V", one("p"), int(1))),
            ]
        );
        let analog = one_analog(&parsed);
        let StmtKind::Block(block) = &analog.statement.kind else {
            panic!("a block")
        };
        assert_eq!(
            block
                .statements
                .iter()
                .map(|statement| parsed.snippet(statement.span))
                .collect::<Vec<_>>(),
            [
                "forever x = 1;",
                "@(cross(V(clk) - vth, +1)) begin x = 0; end",
                "V(out): V(in) == 0;",
                "x[0] = 1;",
                "y = x[0] + 1;",
                "V(p) <+ 1;",
            ]
        );
    }

    #[test]
    fn system_tasks_are_read_with_their_arguments() {
        let parsed = behavior(concat!(
            "begin\n",
            "    $strobe(\"x is %g\", x);\n",
            "    $display;\n",
            "    $fatal(1, \"bad\", 2.5);\n",
            "    $finish;\n",
            "    $stop(2);\n",
            "    $unknown_task(a, b + 1, \"s\");\n",
            "    I(p) <+ 3;\n",
            "  end\n"
        ));
        assert!(parsed.diagnostics().is_empty(), "{:?}", parsed.messages());
        let task = |name: &str, args: Vec<Expr>| {
            stmt(StmtKind::SystemTask(SystemTask {
                name: ident(name),
                args,
            }))
        };
        assert_eq!(
            statement_shapes(&parsed),
            [
                task(
                    "$strobe",
                    vec![expr(ExprKind::Str("x is %g".to_owned())), id("x")]
                ),
                task("$display", Vec::new()),
                task(
                    "$fatal",
                    vec![int(1), expr(ExprKind::Str("bad".to_owned())), real(2.5)]
                ),
                task("$finish", Vec::new()),
                task("$stop", vec![int(2)]),
                task(
                    "$unknown_task",
                    vec![
                        id("a"),
                        bin(BinaryOp::Add, id("b"), int(1)),
                        expr(ExprKind::Str("s".to_owned()))
                    ]
                ),
                stmt(contribute("I", one("p"), int(3))),
            ]
        );
        let block = &one_analog(&parsed).statement;
        let StmtKind::Block(block) = &block.kind else {
            panic!("a block")
        };
        assert_eq!(
            block
                .statements
                .iter()
                .map(|statement| parsed.snippet(statement.span))
                .collect::<Vec<_>>(),
            [
                "$strobe(\"x is %g\", x);",
                "$display;",
                "$fatal(1, \"bad\", 2.5);",
                "$finish;",
                "$stop(2);",
                "$unknown_task(a, b + 1, \"s\");",
                "I(p) <+ 3;",
            ]
        );
    }

    #[test]
    fn a_system_task_with_its_end_missing_keeps_what_follows() {
        // A missing `;` is reported where the next token stands, and the
        // task keeps what follows the missing one.
        let parsed = behavior("begin $display(1) $display(2); I(p) <+ 3; end");
        assert_eq!(parsed.kinds(), [Kind::UnexpectedToken]);
        assert_eq!(parsed.anchors(), ["$display"]);
        assert_eq!(
            statement_shapes(&parsed),
            [
                task_shape("$display", vec![int(1)]),
                task_shape("$display", vec![int(2)]),
                stmt(contribute("I", one("p"), int(3)))
            ]
        );
        // An unclosed argument list ends at the `;`, reported once.
        let parsed = behavior("begin $display(1, ; I(p) <+ 3; end");
        assert_eq!(parsed.kinds(), [Kind::UnexpectedToken; 2]);
        assert_eq!(
            statement_shapes(&parsed)[1..],
            [stmt(contribute("I", one("p"), int(3)))]
        );
    }

    fn task_shape(name: &str, args: Vec<Expr>) -> Stmt {
        stmt(StmtKind::SystemTask(SystemTask {
            name: ident(name),
            args,
        }))
    }
}
