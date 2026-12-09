//! Statements (spec §1.4) and expressions (§1.5): tokens to a syntax tree.

use crate::lex::{Tok, Token};
use crate::library::is_builtin;
use crate::value::{Call, Node, Op};

/// A statement as split from the tokens: `name = …`.
#[derive(Clone, Debug)]
pub struct Raw {
    pub id: String,
    /// Written as `$name`.
    pub state: bool,
    pub tokens: Vec<Token>,
    /// Byte offsets: the name, and the newline (or end) closing the statement.
    pub start: usize,
    pub end: usize,
}

/// The statements in `tokens`. A line without the `name =` shape is skipped.
pub fn split(tokens: &[Token]) -> Vec<Raw> {
    let mut out = Vec::new();
    let mut pos = 0;
    let len = tokens.len();
    while pos < len {
        while pos < len && tokens[pos].t == Tok::Newline {
            pos += 1;
        }
        if pos >= len || tokens[pos].t == Tok::Eof {
            break;
        }
        let head = &tokens[pos];
        let (id, state) = match &head.t {
            Tok::Ident(n) | Tok::Type(n) => (n.clone(), false),
            Tok::State(n) => (n.clone(), true),
            _ => {
                while pos < len && !matches!(tokens[pos].t, Tok::Newline | Tok::Eof) {
                    pos += 1;
                }
                continue;
            }
        };
        pos += 1;
        if pos >= len || tokens[pos].t != Tok::Equals {
            while pos < len && !matches!(tokens[pos].t, Tok::Newline | Tok::Eof) {
                pos += 1;
            }
            continue;
        }
        pos += 1;
        let mut expr = Vec::new();
        let mut depth: i32 = 0;
        let mut ternary: i32 = 0;
        while pos < len && tokens[pos].t != Tok::Eof {
            let t = &tokens[pos].t;
            if *t == Tok::Newline && depth <= 0 && ternary <= 0 {
                let mut peek = pos + 1;
                while peek < len && tokens[peek].t == Tok::Newline {
                    peek += 1;
                }
                let next = tokens.get(peek).map(|t| &t.t);
                if next == Some(&Tok::Question) || (next == Some(&Tok::Colon) && ternary > 0) {
                    pos += 1;
                    continue;
                }
                break;
            }
            if *t == Tok::Newline {
                pos += 1;
                continue;
            }
            match t {
                Tok::LParen | Tok::LBrack | Tok::LBrace => depth += 1,
                Tok::RParen | Tok::RBrack | Tok::RBrace if depth > 0 => depth -= 1,
                Tok::Question if depth == 0 => ternary += 1,
                Tok::Colon if depth == 0 && ternary > 0 => ternary -= 1,
                _ => {}
            }
            expr.push(tokens[pos].clone());
            pos += 1;
        }
        if !expr.is_empty() {
            let end = tokens.get(pos).map_or(head.start, |t| t.start);
            out.push(Raw { id, state, tokens: expr, start: head.start, end });
        }
    }
    out
}

/// How deep an expression may nest (brackets, operators, a chain of `.field`s). Deeper text is
/// cut off and reported, so a hostile program cannot exhaust the stack.
pub const MAX_DEPTH: usize = 64;

const PREC_TERNARY: u8 = 1;
const PREC_UNARY: u8 = 8;
const PREC_MEMBER: u8 = 9;

struct Parser<'a> {
    tokens: &'a [Token],
    pos: usize,
    depth: usize,
}

const EOF: Tok = Tok::Eof;

impl Parser<'_> {
    fn cur(&self) -> &Tok {
        self.tokens.get(self.pos).map_or(&EOF, |t| &t.t)
    }

    fn peek(&self, ahead: usize) -> &Tok {
        self.tokens.get(self.pos + ahead).map_or(&EOF, |t| &t.t)
    }

    fn adv(&mut self) -> Tok {
        let t = self.cur().clone();
        self.pos += 1;
        t
    }

    fn eat(&mut self, t: &Tok) {
        if self.cur() == t {
            self.pos += 1;
        }
    }

    fn infix(&self) -> u8 {
        match self.cur() {
            Tok::Question => PREC_TERNARY,
            Tok::Or => 2,
            Tok::And => 3,
            Tok::EqEq | Tok::NotEq => 4,
            Tok::Gt | Tok::Lt | Tok::Ge | Tok::Le => 5,
            Tok::Plus | Tok::Minus => 6,
            Tok::Star | Tok::Slash | Tok::Percent => 7,
            Tok::Dot | Tok::LBrack => PREC_MEMBER,
            _ => 0,
        }
    }

    fn expr(&mut self, min: u8) -> Node {
        if self.depth >= MAX_DEPTH {
            self.pos = self.tokens.len();
            return Node::TooDeep;
        }
        self.depth += 1;
        let mut left = self.prefix();
        let mut chain = 0;
        while self.infix() > min {
            chain += 1;
            if self.depth + chain >= MAX_DEPTH {
                self.pos = self.tokens.len();
                left = Node::TooDeep;
                break;
            }
            left = self.postfix(left);
        }
        self.depth -= 1;
        left
    }

    fn prefix(&mut self) -> Node {
        match self.cur().clone() {
            Tok::Str(s) => {
                self.adv();
                Node::Str(s)
            }
            Tok::Num(n) => {
                self.adv();
                Node::Num(n)
            }
            Tok::True => {
                self.adv();
                Node::Bool(true)
            }
            Tok::False => {
                self.adv();
                Node::Bool(false)
            }
            Tok::Null => {
                self.adv();
                Node::Null
            }
            Tok::LBrack => self.list(),
            Tok::LBrace => self.map(),
            Tok::State(name) => {
                self.adv();
                if *self.cur() == Tok::Equals {
                    self.adv();
                    let value = self.expr(0);
                    return Node::Assign(name, Box::new(value));
                }
                Node::State(name)
            }
            Tok::Type(name) => {
                // Built-ins need their `@`; only Action works without it.
                if *self.peek(1) == Tok::LParen && (!is_builtin(&name) || name == "Action") {
                    return self.call(false);
                }
                self.adv();
                Node::Ref(name)
            }
            Tok::At(name) => {
                if *self.peek(1) == Tok::LParen {
                    let func = !is_builtin(&name);
                    return self.call(func);
                }
                self.adv();
                Node::Ref(name)
            }
            Tok::Ident(name) => {
                self.adv();
                Node::Ref(name)
            }
            Tok::Not => {
                self.adv();
                Node::Not(Box::new(self.expr(PREC_UNARY)))
            }
            Tok::Minus => {
                self.adv();
                Node::Neg(Box::new(self.expr(PREC_UNARY)))
            }
            Tok::LParen => {
                self.adv();
                let inner = self.expr(0);
                self.eat(&Tok::RParen);
                inner
            }
            _ => {
                self.adv();
                Node::Null
            }
        }
    }

    fn postfix(&mut self, left: Node) -> Node {
        let op = match self.cur() {
            Tok::Plus => Some(Op::Add),
            Tok::Minus => Some(Op::Sub),
            Tok::Star => Some(Op::Mul),
            Tok::Slash => Some(Op::Div),
            Tok::Percent => Some(Op::Rem),
            Tok::EqEq => Some(Op::Eq),
            Tok::NotEq => Some(Op::Ne),
            Tok::Gt => Some(Op::Gt),
            Tok::Lt => Some(Op::Lt),
            Tok::Ge => Some(Op::Ge),
            Tok::Le => Some(Op::Le),
            Tok::And => Some(Op::And),
            Tok::Or => Some(Op::Or),
            _ => None,
        };
        if let Some(op) = op {
            self.adv();
            let right = self.expr(op.precedence());
            return Node::Bin(op, Box::new(left), Box::new(right));
        }
        match self.cur() {
            Tok::Question => {
                self.adv();
                let then = self.expr(0);
                self.eat(&Tok::Colon);
                let other = self.expr(0);
                Node::Cond(Box::new(left), Box::new(then), Box::new(other))
            }
            Tok::Dot => {
                self.adv();
                let field = match self.adv() {
                    Tok::Ident(s) | Tok::Type(s) | Tok::Str(s) => s,
                    Tok::Num(n) => crate::js::number_to_string(n),
                    Tok::State(s) => s.trim_start_matches('$').to_string(),
                    _ => "?".into(),
                };
                Node::Member(Box::new(left), field)
            }
            Tok::LBrack => {
                self.adv();
                let index = self.expr(0);
                self.eat(&Tok::RBrack);
                Node::Index(Box::new(left), Box::new(index))
            }
            _ => left,
        }
    }

    fn call(&mut self, func: bool) -> Node {
        let name = match self.adv() {
            Tok::Type(n) | Tok::At(n) => n,
            _ => String::new(),
        };
        self.eat(&Tok::LParen);
        let mut args = Vec::new();
        while !matches!(self.cur(), Tok::RParen | Tok::Eof) {
            args.push(self.expr(0));
            if *self.cur() == Tok::Comma {
                self.adv();
            }
        }
        self.eat(&Tok::RParen);
        Node::Call(Call { name, args, named: None, func })
    }

    fn list(&mut self) -> Node {
        self.adv();
        let mut items = Vec::new();
        while !matches!(self.cur(), Tok::RBrack | Tok::Eof) {
            items.push(self.expr(0));
            if *self.cur() == Tok::Comma {
                self.adv();
            }
        }
        self.eat(&Tok::RBrack);
        Node::List(items)
    }

    fn map(&mut self) -> Node {
        self.adv();
        let mut entries = Vec::new();
        while !matches!(self.cur(), Tok::RBrace | Tok::Eof) {
            let key = match self.adv() {
                Tok::Ident(s) | Tok::Str(s) | Tok::Type(s) => s,
                Tok::Num(n) => crate::js::number_to_string(n),
                Tok::State(s) => s.trim_start_matches('$').to_string(),
                _ => "?".into(),
            };
            self.eat(&Tok::Colon);
            entries.push((key, self.expr(0)));
            if *self.cur() == Tok::Comma {
                self.adv();
            }
        }
        self.eat(&Tok::RBrace);
        Node::Map(entries)
    }
}

/// The expression in `tokens`.
pub fn expression(tokens: &[Token]) -> Node {
    Parser { tokens, pos: 0, depth: 0 }.expr(0)
}
