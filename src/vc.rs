//! Verification-condition generator: one SMT-LIB (LIA) problem per obligation.
//!
//! Encoding (chosen in M1): machine ints are unbounded SMT Ints plus an explicit
//! i64 range obligation on every operation the code executes, under its path condition.
//! Calls are modular: the caller proves the callee's `requires` and assumes its `ensures`.

use crate::check::{walk, I64_MAX, I64_MIN};
use crate::syntax::*;
use std::collections::HashMap;

/// Bumped whenever the meaning of an obligation changes; part of every evidence hash.
pub const SEMANTICS: &str = "verve-ir-0";

#[derive(Clone, Debug)]
enum T {
    S(String),
    P(Box<T>, Box<T>),
}

impl T {
    fn s(&self) -> &str {
        match self {
            T::S(s) => s,
            T::P(..) => unreachable!("pair used as a scalar"),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    /// `requires` must admit at least one input (expect sat).
    Vacuity,
    /// `ensures` clause i.
    Ensures(usize),
    /// An executed arithmetic operation stays in i64.
    Range,
    /// A call meets the callee's `requires` clause i.
    CallPre(String, usize),
}

#[derive(Clone, Debug)]
pub struct Obligation {
    pub func: String,
    pub name: String,
    pub kind: Kind,
    pub lo: usize, // source span the obligation is about
    pub hi: usize,
    pub smt: String,
}

#[derive(Clone, Debug)]
pub struct Hole {
    pub func: String,
    pub lo: usize,
    pub ty: Ty,
    pub whole_body: bool,
    pub in_scope: Vec<(String, Ty)>,
}

fn lit(n: i128) -> String {
    if n < 0 { format!("(- {})", -n) } else { n.to_string() }
}

fn and(xs: &[String]) -> String {
    match xs.len() {
        0 => "true".into(),
        1 => xs[0].clone(),
        _ => format!("(and {})", xs.join(" ")),
    }
}

fn in_range(t: &str) -> String {
    format!("(and (<= {} {t}) (<= {t} {}))", lit(I64_MIN), lit(I64_MAX))
}

struct Gen<'a> {
    prog: &'a Program,
    decls: Vec<String>,
    defs: Vec<String>,
    goals: Vec<(Kind, usize, usize, Vec<String>, String)>, // kind, span, path condition, goal
    holes: Vec<Hole>,
    fresh: usize,
    nonlinear: bool,
}

impl Gen<'_> {
    fn declare(&mut self, base: &str, ty: &Ty) -> T {
        match ty {
            Ty::Pair(a, b) => T::P(Box::new(self.declare(&format!("{base}_0"), a)), Box::new(self.declare(&format!("{base}_1"), b))),
            _ => {
                self.fresh += 1;
                let name = format!("{base}_{}", self.fresh);
                let sort = if *ty == Ty::Bool { "Bool" } else { "Int" };
                self.decls.push(format!("(declare-const {name} {sort})"));
                T::S(name)
            }
        }
    }

    fn define(&mut self, base: &str, ty: &Ty, value: &T) -> T {
        let v = self.declare(base, ty);
        self.equate(&v, value);
        v
    }

    fn equate(&mut self, a: &T, b: &T) {
        match (a, b) {
            (T::P(a0, a1), T::P(b0, b1)) => {
                self.equate(a0, b0);
                self.equate(a1, b1);
            }
            _ => self.defs.push(format!("(assert (= {} {}))", a.s(), b.s())),
        }
    }

    fn ite(c: &str, a: &T, b: &T) -> T {
        match (a, b) {
            (T::P(a0, a1), T::P(b0, b1)) => T::P(Box::new(Self::ite(c, a0, b0)), Box::new(Self::ite(c, a1, b1))),
            _ => T::S(format!("(ite {c} {} {})", a.s(), b.s())),
        }
    }

    /// Translate `e`. In code (`code = true`) every arithmetic result gets a range goal under `pc`.
    fn tr(&mut self, f: &Func, e: &Expr, env: &HashMap<String, T>, pc: &[String], code: bool) -> T {
        match &e.kind {
            ExprKind::Int(n) => T::S(lit(*n)),
            ExprKind::Bool(b) => T::S(b.to_string()),
            ExprKind::Var(n) => env[n].clone(),
            ExprKind::Result => env["result"].clone(),
            ExprKind::Hole => {
                let ty = e.ty.clone().unwrap();
                let in_scope = f.params.iter().cloned().collect();
                self.holes.push(Hole { func: f.name.clone(), lo: e.lo, ty: ty.clone(), whole_body: std::ptr::eq(e, &f.body), in_scope });
                self.declare("hole", &ty)
            }
            ExprKind::Call(name, args) => {
                let callee = self.prog.func(name).unwrap();
                let mut cenv = HashMap::new();
                for ((pn, _), a) in callee.params.iter().zip(args) {
                    let t = self.tr(f, a, env, pc, code);
                    cenv.insert(pn.clone(), t);
                }
                let mut reqs = Vec::new();
                for (i, r) in callee.requires.iter().enumerate() {
                    let t = self.tr(callee, r, &cenv, pc, false).s().to_string();
                    self.goals.push((Kind::CallPre(name.clone(), i), e.lo, e.hi, pc.to_vec(), t.clone()));
                    reqs.push(t);
                }
                let r = self.declare(&format!("call_{name}"), &callee.ret);
                cenv.insert("result".into(), r.clone());
                let ens: Vec<String> = callee.ensures.iter().map(|q| self.tr(callee, q, &cenv, pc, false).s().to_string()).collect();
                // Assume the callee's contract only where the call runs and its `requires` hold.
                let mut prem = pc.to_vec();
                prem.extend(reqs);
                self.defs.push(format!("(assert (=> {} {}))", and(&prem), and(&ens)));
                r
            }
            ExprKind::Unary(UnOp::Not, a) => T::S(format!("(not {})", self.tr(f, a, env, pc, code).s())),
            ExprKind::Unary(UnOp::Neg, a) => {
                let t = format!("(- {})", self.tr(f, a, env, pc, code).s());
                self.range(code, e, pc, &t);
                T::S(t)
            }
            ExprKind::Binary(op, a, b) => {
                let x = self.tr(f, a, env, pc, code).s().to_string();
                let mut pc2 = pc.to_vec();
                match op {
                    BinOp::And | BinOp::Implies => pc2.push(x.clone()),
                    BinOp::Or => pc2.push(format!("(not {x})")),
                    _ => {}
                }
                let y = self.tr(f, b, env, &pc2, code).s().to_string();
                let sym = match op {
                    BinOp::Add => "+", BinOp::Sub => "-", BinOp::Mul => "*",
                    BinOp::Eq => "=", BinOp::Lt => "<", BinOp::Le => "<=", BinOp::Gt => ">", BinOp::Ge => ">=",
                    BinOp::And => "and", BinOp::Or => "or", BinOp::Implies => "=>",
                    BinOp::Ne => return T::S(format!("(not (= {x} {y}))")),
                };
                let t = format!("({sym} {x} {y})");
                if matches!(op, BinOp::Add | BinOp::Sub | BinOp::Mul) {
                    if *op == BinOp::Mul && !is_const(&x) && !is_const(&y) {
                        self.nonlinear = true;
                    }
                    self.range(code, e, pc, &t);
                }
                T::S(t)
            }
            ExprKind::Pair(a, b) => T::P(Box::new(self.tr(f, a, env, pc, code)), Box::new(self.tr(f, b, env, pc, code))),
            ExprKind::Field(a, i) => match self.tr(f, a, env, pc, code) {
                T::P(x, y) => if *i == 0 { *x } else { *y },
                T::S(_) => unreachable!(),
            },
            ExprKind::If(c, t, e2) => {
                let c = self.tr(f, c, env, pc, code).s().to_string();
                let mut pt = pc.to_vec();
                pt.push(c.clone());
                let mut pf = pc.to_vec();
                pf.push(format!("(not {c})"));
                let a = self.tr(f, t, env, &pt, code);
                let b = self.tr(f, e2, env, &pf, code);
                Self::ite(&c, &a, &b)
            }
            ExprKind::Block(lets, body) => {
                let mut env = env.clone();
                for l in lets {
                    let v = self.tr(f, &l.value, &env, pc, code);
                    let v = self.define(&format!("let_{}", l.name), &l.ty, &v);
                    env.insert(l.name.clone(), v);
                }
                self.tr(f, body, &env, pc, code)
            }
        }
    }

    fn range(&mut self, code: bool, e: &Expr, pc: &[String], t: &str) {
        if code {
            self.goals.push((Kind::Range, e.lo, e.hi, pc.to_vec(), in_range(t)));
        }
    }
}

fn is_const(s: &str) -> bool {
    s.parse::<i128>().is_ok() || (s.starts_with("(- ") && s[3..s.len() - 1].parse::<i128>().is_ok())
}

pub struct FuncVcs {
    pub obligations: Vec<Obligation>,
    pub holes: Vec<Hole>,
    pub callees: Vec<String>,
}

pub fn generate(p: &Program, f: &Func) -> FuncVcs {
    let mut g = Gen { prog: p, decls: vec![], defs: vec![], goals: vec![], holes: vec![], fresh: 0, nonlinear: false };
    let mut env = HashMap::new();
    let mut header = Vec::new();
    for (n, ty) in &f.params {
        let v = g.declare(&format!("v_{n}"), ty);
        if ty.is_int() {
            header.push(format!("(assert {})", in_range(v.s())));
        }
        env.insert(n.clone(), v);
    }
    let reqs: Vec<String> = f.requires.iter().map(|r| g.tr(f, r, &env, &[], false).s().to_string()).collect();
    header.extend(reqs.iter().map(|r| format!("(assert {r})")));

    let body = g.tr(f, &f.body, &env, &[], true);
    env.insert("result".into(), body);
    for (i, q) in f.ensures.iter().enumerate() {
        let t = g.tr(f, q, &env, &[], false).s().to_string();
        g.goals.push((Kind::Ensures(i), q.lo, q.hi, vec![], t));
    }

    let logic = if g.nonlinear { "QF_NIA" } else { "QF_LIA" };
    let pre = format!("(set-logic {logic})\n{}\n{}\n", g.decls.join("\n"), header.join("\n"));
    let defs = g.defs.join("\n");
    let mut obligations = vec![Obligation {
        func: f.name.clone(),
        name: format!("{}.requires", f.name),
        kind: Kind::Vacuity,
        lo: f.lo,
        hi: f.lo,
        smt: format!("{pre}(check-sat)\n"),
    }];
    let mut ranges = 0;
    for (kind, lo, hi, pc, goal) in g.goals {
        let name = match &kind {
            Kind::Ensures(i) => format!("{}.ensures[{i}]", f.name),
            Kind::Range => {
                ranges += 1;
                format!("{}.range[{}]", f.name, ranges - 1)
            }
            Kind::CallPre(c, i) => format!("{}.call({c}).requires[{i}]", f.name),
            Kind::Vacuity => unreachable!(),
        };
        let claim = if pc.is_empty() { goal } else { format!("(=> {} {goal})", and(&pc)) };
        let smt = format!("{pre}{defs}\n(assert (not {claim}))\n(check-sat)\n");
        obligations.push(Obligation { func: f.name.clone(), name, kind, lo, hi, smt });
    }
    let mut callees = Vec::new();
    walk(&f.body, &mut |e| {
        if let ExprKind::Call(n, _) = &e.kind {
            if !callees.contains(n) {
                callees.push(n.clone());
            }
        }
    });
    FuncVcs { obligations, holes: g.holes, callees }
}
