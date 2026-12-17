//! Type checker. Fills in `Expr::ty` and enforces the M2 rules.

use crate::syntax::*;
use std::collections::HashMap;

pub const I64_MIN: i128 = i64::MIN as i128;
pub const I64_MAX: i128 = i64::MAX as i128;

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Body,
    Requires,
    Ensures,
}

struct Checker<'a> {
    types: &'a [String],
    sigs: HashMap<String, (Vec<Ty>, Ty)>,
    ret: Ty,
    mode: Mode,
}

type CResult<T> = Result<T, Error>;

fn err(at: usize, msg: String) -> Error {
    Error { at, msg }
}

/// An integer literal, possibly negated: its type adapts to the other side.
fn is_lit(e: &Expr) -> bool {
    matches!(e.kind, ExprKind::Int(_))
}

impl Checker<'_> {
    fn known(&self, t: &Ty, at: usize) -> CResult<()> {
        match t {
            Ty::Named(n) if !self.types.contains(n) => Err(Error {
                at,
                msg: format!("unknown type `{n}`"),
            }),
            Ty::Pair(a, b) => {
                self.known(a, at)?;
                self.known(b, at)
            }
            _ => Ok(()),
        }
    }

    /// Check `e` against an expected type, then record it.
    fn check(&self, e: &mut Expr, want: &Ty, env: &HashMap<String, Ty>) -> CResult<()> {
        let at = e.lo;
        match &mut e.kind {
            ExprKind::Int(n) if want.is_int() => {
                if !(I64_MIN..=I64_MAX).contains(n) {
                    return Err(err(at, format!("{n} doesn't fit in i64")));
                }
                e.ty = Some(want.clone());
                Ok(())
            }
            ExprKind::Hole => {
                if self.mode != Mode::Body {
                    return Err(err(at, "`todo` can only appear in a function body".into()));
                }
                e.ty = Some(want.clone());
                Ok(())
            }
            ExprKind::If(c, t, f) => {
                self.check(c, &Ty::Bool, env)?;
                self.check(t, want, env)?;
                self.check(f, want, env)?;
                e.ty = Some(want.clone());
                Ok(())
            }
            ExprKind::Pair(a, b) => match want {
                Ty::Pair(wa, wb) => {
                    self.check(a, wa, env)?;
                    self.check(b, wb, env)?;
                    e.ty = Some(want.clone());
                    Ok(())
                }
                _ => Err(err(at, format!("expected `{want}`, found a pair"))),
            },
            ExprKind::Block(lets, body) => {
                let mut env = env.clone();
                for l in lets.iter_mut() {
                    self.known(&l.ty, l.value.lo)?;
                    self.check(&mut l.value, &l.ty, &env)?;
                    env.insert(l.name.clone(), l.ty.clone());
                }
                self.check(body, want, &env)?;
                e.ty = Some(want.clone());
                Ok(())
            }
            _ => {
                let got = self.synth(e, env)?;
                if &got != want {
                    return Err(err(at, format!("expected `{want}`, found `{got}`")));
                }
                Ok(())
            }
        }
    }

    /// Work out the type of `e`, then record it.
    fn synth(&self, e: &mut Expr, env: &HashMap<String, Ty>) -> CResult<Ty> {
        let at = e.lo;
        let t = match &mut e.kind {
            ExprKind::Int(_) => {
                self.check(e, &Ty::I64, env)?;
                return Ok(Ty::I64);
            }
            ExprKind::Bool(_) => Ty::Bool,
            ExprKind::Var(n) => env
                .get(n.as_str())
                .cloned()
                .ok_or_else(|| err(at, format!("unknown name `{n}`")))?,
            ExprKind::Result => {
                if self.mode != Mode::Ensures {
                    return Err(err(at, "`result` can only appear in `ensures`".into()));
                }
                self.ret.clone()
            }
            ExprKind::Hole => {
                return Err(err(
                    at,
                    "can't tell the type of `todo` here; bind it with a typed `let`".into(),
                ));
            }
            ExprKind::Call(name, args) => {
                if self.mode != Mode::Body {
                    return Err(err(at, "calls aren't allowed in contracts yet".into()));
                }
                let (ps, r) = self
                    .sigs
                    .get(name.as_str())
                    .ok_or_else(|| err(at, format!("unknown function `{name}`")))?;
                if ps.len() != args.len() {
                    return Err(err(
                        at,
                        format!(
                            "`{name}` takes {} argument(s), got {}",
                            ps.len(),
                            args.len()
                        ),
                    ));
                }
                for (a, p) in args.iter_mut().zip(ps) {
                    self.check(a, p, env)?;
                }
                r.clone()
            }
            ExprKind::Unary(UnOp::Not, a) => {
                self.check(a, &Ty::Bool, env)?;
                Ty::Bool
            }
            ExprKind::Unary(UnOp::Neg, a) => {
                let t = self.synth(a, env)?;
                if !t.is_int() {
                    return Err(err(at, format!("can't negate `{t}`")));
                }
                t
            }
            ExprKind::Binary(op, a, b) => {
                let op = *op;
                match op {
                    BinOp::And | BinOp::Or | BinOp::Implies => {
                        self.check(a, &Ty::Bool, env)?;
                        self.check(b, &Ty::Bool, env)?;
                        Ty::Bool
                    }
                    _ => {
                        // Type the non-literal side first, so literals take its type.
                        let t = if is_lit(a) && !is_lit(b) {
                            let t = self.synth(b, env)?;
                            self.check(a, &t, env)?;
                            t
                        } else {
                            let t = self.synth(a, env)?;
                            self.check(b, &t, env)?;
                            t
                        };
                        match op {
                            BinOp::Div | BinOp::Rem if self.mode != Mode::Body => {
                                return Err(err(
                                    at,
                                    "`/` and `%` aren't allowed in contracts yet".into(),
                                ));
                            }
                            BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem
                                if t.is_int() =>
                            {
                                t
                            }
                            BinOp::Eq | BinOp::Ne if t.is_int() || t == Ty::Bool => Ty::Bool,
                            BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge if t.is_int() => Ty::Bool,
                            _ => return Err(err(at, format!("operator not defined for `{t}`"))),
                        }
                    }
                }
            }
            ExprKind::Pair(a, b) => {
                let ta = self.synth(a, env)?;
                let tb = self.synth(b, env)?;
                Ty::Pair(Box::new(ta), Box::new(tb))
            }
            ExprKind::Field(a, i) => {
                let i = *i;
                match self.synth(a, env)? {
                    Ty::Pair(x, y) => {
                        if i == 0 {
                            *x
                        } else {
                            *y
                        }
                    }
                    t => return Err(err(at, format!("`.{i}` needs a pair, found `{t}`"))),
                }
            }
            ExprKind::If(c, t, f) => {
                self.check(c, &Ty::Bool, env)?;
                let ty = self.synth(t, env)?;
                self.check(f, &ty, env)?;
                ty
            }
            ExprKind::Block(..) => return Err(err(at, "a block needs a known type here".into())),
        };
        e.ty = Some(t.clone());
        Ok(t)
    }
}

pub fn check(p: &mut Program) -> Result<(), Error> {
    let mut sigs = HashMap::new();
    for (i, t) in p.types.iter().enumerate() {
        if p.types[..i].contains(t) {
            return Err(Error {
                at: 0,
                msg: format!("type `{t}` is defined twice"),
            });
        }
    }
    for f in &p.funcs {
        if sigs
            .insert(
                f.name.clone(),
                (
                    f.params.iter().map(|(_, t)| t.clone()).collect(),
                    f.ret.clone(),
                ),
            )
            .is_some()
        {
            return Err(Error {
                at: f.lo,
                msg: format!("function `{}` is defined twice", f.name),
            });
        }
    }
    let types = p.types.clone();
    for f in &mut p.funcs {
        let mut c = Checker {
            types: &types,
            sigs: sigs.clone(),
            ret: f.ret.clone(),
            mode: Mode::Body,
        };
        let mut env = HashMap::new();
        for (n, t) in &f.params {
            c.known(t, f.lo)?;
            if env.insert(n.clone(), t.clone()).is_some() {
                return Err(Error {
                    at: f.lo,
                    msg: format!("parameter `{n}` is listed twice"),
                });
            }
        }
        c.known(&f.ret, f.lo)?;
        c.mode = Mode::Requires;
        for r in &mut f.requires {
            c.check(r, &Ty::Bool, &env)?;
        }
        c.mode = Mode::Ensures;
        for r in &mut f.ensures {
            c.check(r, &Ty::Bool, &env)?;
        }
        c.mode = Mode::Body;
        c.check(&mut f.body, &f.ret.clone(), &env)?;
    }
    no_recursion(p)
}

/// Verve rejects call-graph cycles (see plan: no recursion at first).
fn no_recursion(p: &Program) -> Result<(), Error> {
    fn calls(e: &Expr, out: &mut Vec<String>) {
        walk(e, &mut |e| {
            if let ExprKind::Call(n, _) = &e.kind {
                out.push(n.clone());
            }
        });
    }
    fn visit(
        p: &Program,
        name: &str,
        stack: &mut Vec<String>,
        done: &mut Vec<String>,
    ) -> Result<(), Error> {
        if done.iter().any(|d| d == name) {
            return Ok(());
        }
        if let Some(i) = stack.iter().position(|s| s == name) {
            let f = p.func(name).unwrap();
            let cycle = stack[i..].join(" -> ");
            return Err(Error {
                at: f.lo,
                msg: format!("recursion isn't allowed: {cycle} -> {name}"),
            });
        }
        stack.push(name.to_string());
        let mut cs = Vec::new();
        calls(&p.func(name).unwrap().body, &mut cs);
        for c in cs {
            visit(p, &c, stack, done)?;
        }
        stack.pop();
        done.push(name.to_string());
        Ok(())
    }
    let mut done = Vec::new();
    for f in &p.funcs {
        visit(p, &f.name, &mut Vec::new(), &mut done)?;
    }
    Ok(())
}

/// Pre-order walk over an expression tree.
pub fn walk(e: &Expr, f: &mut dyn FnMut(&Expr)) {
    f(e);
    match &e.kind {
        ExprKind::Call(_, args) => args.iter().for_each(|a| walk(a, f)),
        ExprKind::Unary(_, a) | ExprKind::Field(a, _) => walk(a, f),
        ExprKind::Binary(_, a, b) | ExprKind::Pair(a, b) => {
            walk(a, f);
            walk(b, f);
        }
        ExprKind::If(c, t, e2) => {
            walk(c, f);
            walk(t, f);
            walk(e2, f);
        }
        ExprKind::Block(lets, b) => {
            lets.iter().for_each(|l| walk(&l.value, f));
            walk(b, f);
        }
        _ => {}
    }
}
