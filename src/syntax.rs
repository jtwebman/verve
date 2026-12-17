//! Lexer, AST and parser for the Rust/Verus-like text view.

use std::fmt;

#[derive(Clone, Debug, PartialEq)]
pub enum Ty {
    Bool,
    I64,
    Named(String), // distinct type over i64 (`type Cents = i64;`)
    Pair(Box<Ty>, Box<Ty>),
}

impl Ty {
    pub fn is_int(&self) -> bool {
        matches!(self, Ty::I64 | Ty::Named(_))
    }
}

impl fmt::Display for Ty {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Ty::Bool => write!(f, "bool"),
            Ty::I64 => write!(f, "i64"),
            Ty::Named(n) => write!(f, "{n}"),
            Ty::Pair(a, b) => write!(f, "({a}, {b})"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    /// Truncating division (rounds toward zero), like Rust's `i64` `/`.
    Div,
    /// Remainder with the sign of the left side, like Rust's `i64` `%`.
    Rem,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
    Implies,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum UnOp {
    Not,
    Neg,
}

#[derive(Clone, Debug)]
pub enum ExprKind {
    Int(i128),
    Bool(bool),
    Var(String),
    Result,
    Hole,
    Call(String, Vec<Expr>),
    Unary(UnOp, Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    Pair(Box<Expr>, Box<Expr>),
    Field(Box<Expr>, u8),
    If(Box<Expr>, Box<Expr>, Box<Expr>),
    Block(Vec<Let>, Box<Expr>),
}

#[derive(Clone, Debug)]
pub struct Expr {
    pub kind: ExprKind,
    pub lo: usize, // byte offsets into the source, for diagnostics
    pub hi: usize,
    pub ty: Option<Ty>, // filled in by the type checker
}

#[derive(Clone, Debug)]
pub struct Let {
    pub name: String,
    pub ty: Ty,
    pub value: Expr,
}

#[derive(Clone, Debug)]
pub struct Func {
    pub name: String,
    pub params: Vec<(String, Ty)>,
    pub ret: Ty,
    pub requires: Vec<Expr>,
    pub ensures: Vec<Expr>,
    /// Clause labels (`ensures name: expr`), parallel to `requires` / `ensures`.
    pub requires_labels: Vec<String>,
    pub ensures_labels: Vec<String>,
    pub body: Expr,
    pub lo: usize,
    /// End of the signature and contract: the last token before the body.
    pub head_hi: usize,
}

impl Func {
    /// Stable name of `requires` clause i: `requires.label`.
    pub fn requires_name(&self, i: usize) -> String {
        format!("requires.{}", self.requires_labels[i])
    }
    /// Stable name of `ensures` clause i: `ensures.label`.
    pub fn ensures_name(&self, i: usize) -> String {
        format!("ensures.{}", self.ensures_labels[i])
    }
}

/// Names are camelCase (`takeTen`), types PascalCase (`Cents`): no `_`. Returns the error
/// message, with the fixed name, for a name that breaks the rule.
fn bad_name(s: &str, upper: bool) -> Option<String> {
    let first = s.chars().next()?;
    if !s.contains('_') && first.is_ascii_uppercase() == upper {
        return None;
    }
    let mut fixed = String::new();
    let mut up = upper;
    for c in s.chars() {
        if c == '_' {
            up = upper || !fixed.is_empty();
        } else if up {
            fixed.extend(c.to_uppercase());
            up = false;
        } else if fixed.is_empty() {
            fixed.extend(c.to_lowercase());
        } else {
            fixed.push(c);
        }
    }
    if fixed.is_empty() {
        fixed = if upper { "Name" } else { "name" }.into();
    }
    let kind = if upper {
        "type names are PascalCase"
    } else {
        "names are camelCase"
    };
    Some(format!("{kind} without `_`: write `{fixed}`, not `{s}`"))
}

#[derive(Debug, Default)]
pub struct Program {
    pub types: Vec<String>,
    pub funcs: Vec<Func>,
}

impl Program {
    pub fn func(&self, name: &str) -> Option<&Func> {
        self.funcs.iter().find(|f| f.name == name)
    }
}

#[derive(Debug)]
pub struct Error {
    pub at: usize,
    pub msg: String,
}

pub fn line_col(src: &str, at: usize) -> (usize, usize) {
    let before = &src[..at.min(src.len())];
    let line = before.matches('\n').count() + 1;
    let col = before.len() - before.rfind('\n').map(|i| i + 1).unwrap_or(0) + 1;
    (line, col)
}

// ---------------------------------------------------------------- lexer

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Ident(String),
    Int(i128),
    Punct(&'static str),
    Eof,
}

const PUNCT: [&str; 24] = [
    "==>", "->", "==", "!=", "<=", ">=", "&&", "||", "(", ")", "{", "}", ",", ";", ":", ".", "+",
    "-", "*", "/", "%", "!", "<", ">",
];

fn lex(src: &str) -> Result<Vec<(Tok, usize, usize)>, Error> {
    let b = src.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    'outer: while i < b.len() {
        let c = b[i];
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if src[i..].starts_with("//") {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if c.is_ascii_alphabetic() || c == b'_' {
            let s = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            out.push((Tok::Ident(src[s..i].to_string()), s, i));
            continue;
        }
        if c.is_ascii_digit() {
            let s = i;
            while i < b.len() && (b[i].is_ascii_digit() || b[i] == b'_') {
                i += 1;
            }
            let digits: String = src[s..i].chars().filter(|c| *c != '_').collect();
            let n = digits.parse::<i128>().map_err(|_| Error {
                at: s,
                msg: "number too large".into(),
            })?;
            out.push((Tok::Int(n), s, i));
            continue;
        }
        if c == b'=' && !src[i..].starts_with("==") {
            out.push((Tok::Punct("="), i, i + 1));
            i += 1;
            continue;
        }
        for p in PUNCT {
            if src[i..].starts_with(p) {
                out.push((Tok::Punct(p), i, i + p.len()));
                i += p.len();
                continue 'outer;
            }
        }
        return Err(Error {
            at: i,
            msg: format!("unexpected character `{}`", c as char),
        });
    }
    out.push((Tok::Eof, src.len(), src.len()));
    Ok(out)
}

// ---------------------------------------------------------------- parser

const KEYWORDS: [&str; 13] = [
    "fn", "type", "let", "if", "else", "requires", "ensures", "true", "false", "result", "todo",
    "bool", "i64",
];

struct Parser {
    toks: Vec<(Tok, usize, usize)>,
    pos: usize,
}

type PResult<T> = Result<T, Error>;

impl Parser {
    fn peek(&self) -> &Tok {
        &self.toks[self.pos].0
    }
    fn at(&self) -> usize {
        self.toks[self.pos].1
    }
    fn prev_end(&self) -> usize {
        self.toks[self.pos.saturating_sub(1)].2
    }
    fn bump(&mut self) -> Tok {
        let t = self.toks[self.pos].0.clone();
        if self.pos + 1 < self.toks.len() {
            self.pos += 1;
        }
        t
    }
    fn is(&self, p: &str) -> bool {
        matches!(self.peek(), Tok::Punct(q) if *q == p)
            || matches!(self.peek(), Tok::Ident(s) if s == p)
    }
    fn eat(&mut self, p: &str) -> bool {
        if self.is(p) {
            self.bump();
            true
        } else {
            false
        }
    }
    fn expect(&mut self, p: &str) -> PResult<()> {
        if self.eat(p) {
            Ok(())
        } else {
            Err(self.err(&format!("expected `{p}`")))
        }
    }
    fn err(&self, msg: &str) -> Error {
        let found = match self.peek() {
            Tok::Ident(s) => format!("`{s}`"),
            Tok::Int(n) => format!("`{n}`"),
            Tok::Punct(p) => format!("`{p}`"),
            Tok::Eof => "end of file".into(),
        };
        Error {
            at: self.at(),
            msg: format!("{msg}, found {found}"),
        }
    }
    /// A name being declared: camelCase, or PascalCase for a type.
    fn new_name(&mut self, upper: bool) -> PResult<String> {
        let at = self.at();
        let s = self.ident()?;
        match bad_name(&s, upper) {
            Some(msg) => Err(Error { at, msg }),
            None => Ok(s),
        }
    }
    fn ident(&mut self) -> PResult<String> {
        match self.peek().clone() {
            Tok::Ident(s) if !KEYWORDS.contains(&s.as_str()) => {
                self.bump();
                Ok(s)
            }
            _ => Err(self.err("expected a name")),
        }
    }

    fn program(&mut self) -> PResult<Program> {
        let mut p = Program::default();
        while *self.peek() != Tok::Eof {
            if self.eat("type") {
                let name = self.new_name(true)?;
                self.expect("=")?;
                self.expect("i64")?;
                self.expect(";")?;
                p.types.push(name);
            } else if self.is("fn") {
                p.funcs.push(self.func()?);
            } else {
                return Err(self.err("expected `fn` or `type`"));
            }
        }
        Ok(p)
    }

    fn func(&mut self) -> PResult<Func> {
        let lo = self.at();
        self.expect("fn")?;
        let name = self.new_name(false)?;
        self.expect("(")?;
        let mut params = Vec::new();
        while !self.is(")") {
            let n = self.new_name(false)?;
            self.expect(":")?;
            params.push((n, self.ty()?));
            if !self.eat(",") {
                break;
            }
        }
        self.expect(")")?;
        self.expect("->")?;
        let ret = self.ty()?;
        let (mut requires, mut ensures) = (Vec::new(), Vec::new());
        let (mut requires_labels, mut ensures_labels) = (Vec::new(), Vec::new());
        loop {
            let (exprs, labels) = if self.eat("requires") {
                (&mut requires, &mut requires_labels)
            } else if self.eat("ensures") {
                (&mut ensures, &mut ensures_labels)
            } else {
                break;
            };
            // Every clause has a label, `name:` before the expression: its stable name.
            let at = self.at();
            if !matches!(
                (self.peek(), self.toks.get(self.pos + 1).map(|t| &t.0)),
                (Tok::Ident(_), Some(Tok::Punct(":")))
            ) {
                return Err(self.err(
                    "expected a label before the clause, like `ensures noLoss: result >= 0`",
                ));
            }
            let label = self.new_name(false)?;
            if labels.contains(&label) {
                return Err(Error {
                    at,
                    msg: "this label is already used in this function".into(),
                });
            }
            self.expect(":")?;
            labels.push(label);
            exprs.push(self.expr()?);
        }
        let head_hi = self.prev_end();
        let body = self.block()?;
        Ok(Func {
            name,
            params,
            ret,
            requires,
            ensures,
            requires_labels,
            ensures_labels,
            body,
            lo,
            head_hi,
        })
    }

    fn ty(&mut self) -> PResult<Ty> {
        if self.eat("bool") {
            return Ok(Ty::Bool);
        }
        if self.eat("i64") {
            return Ok(Ty::I64);
        }
        if self.eat("(") {
            let a = self.ty()?;
            self.expect(",")?;
            let b = self.ty()?;
            self.expect(")")?;
            return Ok(Ty::Pair(Box::new(a), Box::new(b)));
        }
        Ok(Ty::Named(self.ident()?))
    }

    fn block(&mut self) -> PResult<Expr> {
        let lo = self.at();
        self.expect("{")?;
        let mut lets = Vec::new();
        while self.eat("let") {
            let name = self.new_name(false)?;
            self.expect(":")?;
            let ty = self.ty()?;
            self.expect("=")?;
            let value = self.expr()?;
            self.expect(";")?;
            lets.push(Let { name, ty, value });
        }
        let e = self.expr()?;
        self.expect("}")?;
        if lets.is_empty() {
            return Ok(e);
        }
        Ok(mk(ExprKind::Block(lets, Box::new(e)), lo, self.prev_end()))
    }

    fn expr(&mut self) -> PResult<Expr> {
        self.binary(0)
    }

    // Precedence, low to high: ==> (right), ||, &&, comparisons (non-assoc), + -, *.
    fn binary(&mut self, level: usize) -> PResult<Expr> {
        const LEVELS: [&[(&str, BinOp)]; 5] = [
            &[("==>", BinOp::Implies)],
            &[("||", BinOp::Or)],
            &[("&&", BinOp::And)],
            &[
                ("==", BinOp::Eq),
                ("!=", BinOp::Ne),
                ("<=", BinOp::Le),
                (">=", BinOp::Ge),
                ("<", BinOp::Lt),
                (">", BinOp::Gt),
            ],
            &[("+", BinOp::Add), ("-", BinOp::Sub)],
        ];
        if level == LEVELS.len() {
            return self.product();
        }
        let lo = self.at();
        let mut lhs = self.binary(level + 1)?;
        loop {
            let Some(&(_, op)) = LEVELS[level].iter().find(|(p, _)| self.is(p)) else {
                return Ok(lhs);
            };
            self.bump();
            let rhs = if op == BinOp::Implies {
                self.binary(level)?
            } else {
                self.binary(level + 1)?
            };
            lhs = mk(
                ExprKind::Binary(op, Box::new(lhs), Box::new(rhs)),
                lo,
                self.prev_end(),
            );
            if level == 3 && LEVELS[3].iter().any(|(p, _)| self.is(p)) {
                return Err(self.err("comparisons can't be chained; use `&&`"));
            }
            if op == BinOp::Implies {
                return Ok(lhs);
            }
        }
    }

    fn product(&mut self) -> PResult<Expr> {
        let lo = self.at();
        let mut lhs = self.unary()?;
        loop {
            let op = if self.eat("*") {
                BinOp::Mul
            } else if self.eat("/") {
                BinOp::Div
            } else if self.eat("%") {
                BinOp::Rem
            } else {
                break;
            };
            let rhs = self.unary()?;
            lhs = mk(
                ExprKind::Binary(op, Box::new(lhs), Box::new(rhs)),
                lo,
                self.prev_end(),
            );
        }
        Ok(lhs)
    }

    fn unary(&mut self) -> PResult<Expr> {
        let lo = self.at();
        if self.eat("!") {
            let e = self.unary()?;
            return Ok(mk(
                ExprKind::Unary(UnOp::Not, Box::new(e)),
                lo,
                self.prev_end(),
            ));
        }
        if self.eat("-") {
            let e = self.unary()?;
            if let ExprKind::Int(n) = e.kind {
                return Ok(mk(ExprKind::Int(-n), lo, self.prev_end()));
            }
            return Ok(mk(
                ExprKind::Unary(UnOp::Neg, Box::new(e)),
                lo,
                self.prev_end(),
            ));
        }
        self.postfix()
    }

    fn postfix(&mut self) -> PResult<Expr> {
        let lo = self.at();
        let mut e = self.primary()?;
        while self.eat(".") {
            match self.bump() {
                Tok::Int(n @ (0 | 1)) => {
                    e = mk(ExprKind::Field(Box::new(e), n as u8), lo, self.prev_end())
                }
                _ => {
                    return Err(Error {
                        at: self.prev_end(),
                        msg: "expected `.0` or `.1`".into(),
                    });
                }
            }
        }
        Ok(e)
    }

    fn primary(&mut self) -> PResult<Expr> {
        let lo = self.at();
        let kind = match self.peek().clone() {
            Tok::Int(n) => {
                self.bump();
                ExprKind::Int(n)
            }
            Tok::Ident(s) if s == "true" || s == "false" => {
                self.bump();
                ExprKind::Bool(s == "true")
            }
            Tok::Ident(s) if s == "result" => {
                self.bump();
                ExprKind::Result
            }
            Tok::Ident(s) if s == "todo" => {
                self.bump();
                ExprKind::Hole
            }
            Tok::Ident(s) if s == "if" => {
                self.bump();
                let c = self.expr()?;
                let t = self.block()?;
                self.expect("else")?;
                let f = if self.is("if") {
                    self.primary()?
                } else {
                    self.block()?
                };
                ExprKind::If(Box::new(c), Box::new(t), Box::new(f))
            }
            Tok::Punct("{") => return self.block(),
            Tok::Punct("(") => {
                self.bump();
                let a = self.expr()?;
                if self.eat(",") {
                    let b = self.expr()?;
                    self.expect(")")?;
                    ExprKind::Pair(Box::new(a), Box::new(b))
                } else {
                    self.expect(")")?;
                    return Ok(Expr {
                        lo,
                        hi: self.prev_end(),
                        ..a
                    });
                }
            }
            Tok::Ident(_) => {
                let name = self.ident()?;
                if self.eat("(") {
                    let mut args = Vec::new();
                    while !self.is(")") {
                        args.push(self.expr()?);
                        if !self.eat(",") {
                            break;
                        }
                    }
                    self.expect(")")?;
                    ExprKind::Call(name, args)
                } else {
                    ExprKind::Var(name)
                }
            }
            _ => return Err(self.err("expected an expression")),
        };
        Ok(mk(kind, lo, self.prev_end()))
    }
}

fn mk(kind: ExprKind, lo: usize, hi: usize) -> Expr {
    Expr {
        kind,
        lo,
        hi,
        ty: None,
    }
}

pub fn parse(src: &str) -> Result<Program, Error> {
    let mut p = Parser {
        toks: lex(src)?,
        pos: 0,
    };
    p.program()
}
