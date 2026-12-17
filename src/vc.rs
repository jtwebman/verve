//! Verification-condition generator: one SMT-LIB (LIA) problem per obligation.
//!
//! Encoding (chosen in M1): machine ints are unbounded SMT Ints plus an explicit
//! i64 range obligation on every operation the code executes, under its path condition.
//! Calls are modular: the caller proves the callee's `requires` and assumes its `ensures`.

use crate::check::{I64_MAX, I64_MIN, walk};
use crate::syntax::*;
use std::collections::HashMap;
use std::rc::Rc;

/// Bumped whenever the meaning of an obligation changes; part of every evidence hash.
pub const SEMANTICS: &str = "verve-ir-4";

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
    /// The premise `A` of `ensures` clause i, `A ==> B`, holds on some run (expect sat).
    Premise(usize),
    /// A `/` or `%` that runs has a nonzero divisor.
    Divisor,
    /// A call meets the callee's `requires` clause i.
    /// (callee, clause, which call to that callee in this function: 1, 2, ...)
    CallPre(String, usize, usize),
}

/// Where a fact in an obligation comes from (for `verve why`). A callee is its index in
/// `Program::funcs`, so tags stay small however long its name is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Why {
    /// Defines a fresh constant (a `let`, an operation's result, a quotient, a named
    /// condition): always satisfiable, so never a reason.
    Def,
    /// The parameters are i64s (their types).
    Params,
    /// The function's own `requires` clause i.
    Requires(usize),
    /// An earlier operation in the body stayed in i64 (each has its own obligation).
    Arith,
    /// An earlier divisor in the body was nonzero (each has its own obligation).
    Divisor,
    /// An earlier divisor in the function's own contract was nonzero (its own obligation):
    /// (in `ensures`, clause).
    ContractDivisor(bool, usize),
    /// Call `nth` to the callee met its `requires` clause i (its own obligation):
    /// (callee, clause, nth).
    CallPre(usize, usize, usize),
    /// Call `nth` to the callee returned an i64: (callee, nth).
    CallResult(usize, usize),
    /// Call `nth` to the callee: its `ensures` clause i holds. (callee, clause, nth).
    CallEnsures(usize, usize, usize),
    /// The function's own `ensures` clause i had a value and held (assumed only by a later
    /// clause's divisor goals).
    Ensures(usize),
}

#[derive(Clone, Debug)]
pub struct Obligation {
    pub func: String,
    pub name: String,
    pub kind: Kind,
    pub lo: usize, // source span the obligation is about
    pub hi: usize,
    pub smt: String,
    /// Where each `assert` in `smt` comes from, in order, except the last (the claim or the
    /// premise; a `Vacuity` problem has no such last one).
    pub why: Vec<Why>,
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
    if n < 0 {
        format!("(- {})", -n)
    } else {
        n.to_string()
    }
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
    // kind, span, path condition, goal, how many `ran` facts held before it, and what else it
    // may assume (a contract divisor: the clauses and divisors before it)
    #[allow(clippy::type_complexity)]
    goals: Vec<(
        Kind,
        usize,
        usize,
        Vec<String>,
        String,
        usize,
        Vec<(Why, String)>,
    )>,
    /// Facts about what already ran, in evaluation order: `let` and op-result definitions, "this
    /// op's result was an i64" (under its path condition; running stops at the first overflow),
    /// and each call's result range and contract. A goal may assume only the facts from before it.
    ran: Vec<String>,
    /// Where each fact in `ran` comes from.
    why: Vec<Why>,
    /// Names of path conditions (see `when`), by the name of the path before and the last
    /// condition.
    paths: HashMap<(String, String), String>,
    holes: Vec<Hole>,
    /// `let`s in scope at the current point, innermost last.
    lets: Vec<(String, Ty)>,
    /// How many calls to each callee so far, to name repeated calls apart.
    calls: HashMap<String, usize>,
    fresh: usize,
    nonlinear: bool,
    /// While translating the function's own contract clause: what its divisor goals may
    /// assume (the clauses before it, and its divisors met so far), each with its origin. Its
    /// `/` and `%` then get a nonzero-divisor goal. `None` elsewhere (callee contracts,
    /// comparisons): there a zero divisor just leaves the result unknown.
    wd: Option<Vec<(Why, String)>>,
    /// The own contract clause being translated while `wd` is set: (in `ensures`, clause).
    wd_clause: (bool, usize),
    /// While translating a clause with `clause`: one `(=> path nonzero)` per divisor met.
    guards: Option<Vec<String>>,
}

impl Gen<'_> {
    fn fact(&mut self, why: Why, fact: String) {
        self.ran.push(fact);
        self.why.push(why);
    }

    fn declare(&mut self, base: &str, ty: &Ty) -> T {
        match ty {
            Ty::Pair(a, b) => T::P(
                // `.` can't appear in a Verve name, so `p.0` never collides with a param `p_0`.
                Box::new(self.declare(&format!("{base}.0"), a)),
                Box::new(self.declare(&format!("{base}.1"), b)),
            ),
            _ => {
                self.fresh += 1;
                let name = format!("{base}_{}", self.fresh);
                let sort = if *ty == Ty::Bool { "Bool" } else { "Int" };
                self.decls.push(format!("(declare-const {name} {sort})"));
                T::S(name)
            }
        }
    }

    /// A fresh constant equal to `value` where `pc` holds: a `let` in a branch that never runs
    /// can't then force a huge value into a model (as `op` does for code arithmetic). Every
    /// use of it is on the same path.
    fn define(&mut self, base: &str, ty: &Ty, value: &T, pc: &[String]) -> T {
        let v = self.declare(base, ty);
        self.equate(&v, value, pc);
        v
    }

    fn equate(&mut self, a: &T, b: &T, pc: &[String]) {
        match (a, b) {
            (T::P(a0, a1), T::P(b0, b1)) => {
                self.equate(a0, b0, pc);
                self.equate(a1, b1, pc);
            }
            _ => {
                let eq = format!("(= {} {})", a.s(), b.s());
                let fact = match self.when(pc) {
                    None => eq,
                    Some(w) => format!("(=> {w} {eq})"),
                };
                self.fact(Why::Def, fact)
            }
        }
    }

    /// The path condition `pc` as one short term, for guarding definitions: each path is named
    /// once, as the name of the path before it and its last condition, so many definitions on
    /// one long path don't each copy it. `None` for no condition.
    fn when(&mut self, pc: &[String]) -> Option<String> {
        let (last, before) = pc.split_last()?;
        let before = match self.when(before) {
            None if !last.contains([' ', '(']) => return Some(last.clone()),
            None => "true".to_string(),
            Some(b) => b,
        };
        let key = (before, last.clone());
        if let Some(n) = self.paths.get(&key) {
            return Some(n.clone());
        }
        let n = self.declare("on", &Ty::Bool).s().to_string();
        let t = if key.0 == "true" {
            last.clone()
        } else {
            format!("(and {} {last})", key.0)
        };
        self.fact(Why::Def, format!("(= {n} {t})"));
        self.paths.insert(key, n.clone());
        Some(n)
    }

    fn ite(c: &str, a: &T, b: &T) -> T {
        match (a, b) {
            (T::P(a0, a1), T::P(b0, b1)) => T::P(
                Box::new(Self::ite(c, a0, b0)),
                Box::new(Self::ite(c, a1, b1)),
            ),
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
                // Parameters, then the `let`s around the hole; a `let` hides an outer name.
                let mut in_scope: Vec<(String, Ty)> = Vec::new();
                for (n, t) in f.params.iter().chain(&self.lets) {
                    in_scope.retain(|(m, _)| m != n);
                    in_scope.push((n.clone(), t.clone()));
                }
                self.holes.push(Hole {
                    func: f.name.clone(),
                    lo: e.lo,
                    ty: ty.clone(),
                    whole_body: std::ptr::eq(e, &f.body),
                    in_scope,
                });
                self.declare("hole", &ty)
            }
            ExprKind::Call(name, args) => {
                let callee = self.prog.func(name).unwrap();
                let id = self
                    .prog
                    .funcs
                    .iter()
                    .position(|g| g.name == *name)
                    .unwrap();
                let nth = {
                    let n = self.calls.entry(name.clone()).or_insert(0);
                    *n += 1;
                    *n
                };
                let mut cenv = HashMap::new();
                // The callee's contract was proven for i64 inputs only, so it's assumed only for those.
                let mut reqs = Vec::new();
                for ((pn, pty), a) in callee.params.iter().zip(args) {
                    let t = self.tr(f, a, env, pc, code);
                    ranges(&t, pty, &mut reqs);
                    cenv.insert(pn.clone(), t);
                }
                for (i, r) in callee.requires.iter().enumerate() {
                    let t = self.clause(callee, r, &cenv);
                    self.goals.push((
                        Kind::CallPre(name.clone(), i, nth),
                        e.lo,
                        e.hi,
                        pc.to_vec(),
                        t.clone(),
                        self.ran.len(),
                        vec![],
                    ));
                    // A call stops at its first broken `requires`, so later ones may assume this held.
                    self.fact(Why::CallPre(id, i, nth), format!("(=> {} {t})", and(pc)));
                    reqs.push(t);
                }
                let r = self.declare(&format!("call_{name}"), &callee.ret);
                // Whatever the callee returns is an i64. Like the contract below, this is an
                // ordered fact: only goals after the call may use it, so a broken callee
                // contract can't make an earlier goal look proven.
                let mut rs = vec![];
                ranges(&r, &callee.ret, &mut rs);
                for fact in rs {
                    self.fact(Why::CallResult(id, nth), fact);
                }
                cenv.insert("result".into(), r.clone());
                let ens: Vec<String> = callee
                    .ensures
                    .iter()
                    .map(|q| self.clause(callee, q, &cenv))
                    .collect();
                // Assume the callee's contract only where the call runs and its `requires` hold,
                // one fact per clause so `verve why` can name the clause a proof uses.
                // With several clauses the premise is named once, not copied into each.
                let mut prem = pc.to_vec();
                prem.extend(reqs);
                let mut prem = and(&prem);
                if ens.len() > 1 {
                    let c = self.declare("prem", &Ty::Bool).s().to_string();
                    self.fact(Why::Def, format!("(= {c} {prem})"));
                    prem = c;
                }
                for (i, t) in ens.iter().enumerate() {
                    self.fact(Why::CallEnsures(id, i, nth), format!("(=> {prem} {t})"));
                }
                r
            }
            ExprKind::Unary(UnOp::Not, a) => {
                T::S(format!("(not {})", self.tr(f, a, env, pc, code).s()))
            }
            ExprKind::Unary(UnOp::Neg, a) => {
                let t = format!("(- {})", self.tr(f, a, env, pc, code).s());
                T::S(self.op(code, e, pc, t))
            }
            ExprKind::Binary(op, a, b) => {
                let mut x = self.tr(f, a, env, pc, code).s().to_string();
                if matches!(op, BinOp::And | BinOp::Or | BinOp::Implies) {
                    x = self.name(x, divides(b));
                }
                let pc2 = match op {
                    BinOp::And | BinOp::Implies => self.path(pc, x.clone(), divides(b)),
                    BinOp::Or => self.path(pc, format!("(not {x})"), divides(b)),
                    _ => pc.to_vec(),
                };
                let y = self.tr(f, b, env, &pc2, code).s().to_string();
                if matches!(op, BinOp::Div | BinOp::Rem) {
                    return T::S(self.div(e, pc, *op, &x, &y, code));
                }
                let sym = match op {
                    BinOp::Add => "+",
                    BinOp::Sub => "-",
                    BinOp::Mul => "*",
                    BinOp::Div | BinOp::Rem => unreachable!(),
                    BinOp::Eq => "=",
                    BinOp::Lt => "<",
                    BinOp::Le => "<=",
                    BinOp::Gt => ">",
                    BinOp::Ge => ">=",
                    BinOp::And => "and",
                    BinOp::Or => "or",
                    BinOp::Implies => "=>",
                    BinOp::Ne => return T::S(format!("(not (= {x} {y}))")),
                };
                let t = format!("({sym} {x} {y})");
                if matches!(op, BinOp::Add | BinOp::Sub | BinOp::Mul) {
                    if *op == BinOp::Mul && !is_const(&x) && !is_const(&y) {
                        self.nonlinear = true;
                    }
                    return T::S(self.op(code, e, pc, t));
                }
                T::S(t)
            }
            ExprKind::Pair(a, b) => T::P(
                Box::new(self.tr(f, a, env, pc, code)),
                Box::new(self.tr(f, b, env, pc, code)),
            ),
            ExprKind::Field(a, i) => match self.tr(f, a, env, pc, code) {
                T::P(x, y) => {
                    if *i == 0 {
                        *x
                    } else {
                        *y
                    }
                }
                T::S(_) => unreachable!(),
            },
            ExprKind::If(c, t, e2) => {
                let c = self.tr(f, c, env, pc, code).s().to_string();
                let c = self.name(c, divides(t) || divides(e2));
                let pt = self.path(pc, c.clone(), divides(t));
                let pf = self.path(pc, format!("(not {c})"), divides(e2));
                let a = self.tr(f, t, env, &pt, code);
                let b = self.tr(f, e2, env, &pf, code);
                Self::ite(&c, &a, &b)
            }
            ExprKind::Block(lets, body) => {
                let mut env = env.clone();
                let outer = self.lets.len();
                for l in lets {
                    let v = self.tr(f, &l.value, &env, pc, code);
                    let v = self.define(&format!("let_{}", l.name), &l.ty, &v, pc);
                    env.insert(l.name.clone(), v);
                    self.lets.push((l.name.clone(), l.ty.clone()));
                }
                let r = self.tr(f, body, &env, pc, code);
                self.lets.truncate(outer);
                r
            }
        }
    }

    /// A contract clause of `f` (a callee, either side of a comparison, or a consistency
    /// query; not the function being checked) as a term meaning "has a value and is true":
    /// every divisor it evaluates on its own, on its guarding path, is nonzero. That's what the
    /// interpreter checks when it evaluates the clause alone. For a whole contract it's the
    /// same as the function's own check (each clause's divisors given the clauses before it),
    /// which callers may therefore rely on. A clause that divides is named by a fresh Bool
    /// constant defined in `ran`, so later uses refer to it without copying it.
    /// Each divisor's guard is just its own path within the clause: as a conjunction that
    /// means the same as guarding each by the ones before it. Every use of the term is already
    /// under the caller's path condition, so that isn't repeated in each guard. With the
    /// short-circuit naming in `tr`, the clause stays linear in its size.
    fn clause(&mut self, f: &Func, e: &Expr, env: &HashMap<String, T>) -> String {
        let (wd, guards) = (self.wd.take(), self.guards.replace(vec![]));
        let t = self.tr(f, e, env, &[], false).s().to_string();
        let mut parts = std::mem::replace(&mut self.guards, guards).unwrap();
        self.wd = wd;
        if parts.is_empty() {
            return t;
        }
        parts.push(t);
        let c = self.declare("clause", &Ty::Bool).s().to_string();
        self.fact(Why::Def, format!("(= {c} {})", and(&parts)));
        c
    }

    /// `pc` extended by `cond`. Inside `clause` or the function's own contract, when the
    /// extended path guards a division (`guards_division`), the whole path becomes one fresh
    /// Bool constant, so each divisor's guard names it instead of copying it (`a1 && a2 && ...`
    /// or nested `if`s would otherwise be quadratic). Anything else is left as it was, so
    /// contracts without division translate exactly as before.
    /// The condition itself is named first (`name`), so neither copy is long.
    fn path(&mut self, pc: &[String], cond: String, guards_division: bool) -> Vec<String> {
        let mut out = pc.to_vec();
        out.push(cond);
        if out.len() == 1 {
            return out;
        }
        vec![self.name(and(&out), guards_division)]
    }

    /// A condition `t` that guards a division, as a fresh Bool constant (see `path`).
    fn name(&mut self, t: String, guards_division: bool) -> String {
        if (self.guards.is_none() && self.wd.is_none()) || !guards_division {
            return t;
        }
        let c = self.declare("path", &Ty::Bool).s().to_string();
        self.fact(Why::Def, format!("(= {c} {t})"));
        c
    }

    /// An arithmetic result. In code it gets its own constant (so facts and later terms stay
    /// small, not cubic in chained arithmetic) and a range goal under `pc`.
    fn op(&mut self, code: bool, e: &Expr, pc: &[String], t: String) -> String {
        if !code {
            return t;
        }
        let v = self.declare("op", &Ty::I64).s().to_string();
        // Defined only where it runs, so a dead branch can't force a huge value into models.
        let def = match self.when(pc) {
            None => format!("(= {v} {t})"),
            Some(w) => format!("(=> {w} (= {v} {t}))"),
        };
        self.fact(Why::Def, def);
        self.range(e, pc, &v);
        v
    }

    /// `x / y` or `x % y`. SMT `div`/`mod` can't be proof-checked (see rules/README.md), so
    /// the quotient `q` and remainder `r` are fresh constants defined by linear facts:
    /// x = y*q + r, |r| < |y|, and r is 0 or has x's sign. That is truncating division,
    /// exactly Rust's i64 `/` and `%`. In code (`code`) the divisor needs a proof and the
    /// quotient a range proof. In a contract the math is exact (no range goal), and the divisor
    /// needs a proof only in the function's own contract (`self.wd`); with a zero divisor, `q`
    /// and `r` are left unconstrained, which can only make a claim harder to prove.
    fn div(&mut self, e: &Expr, pc: &[String], op: BinOp, x: &str, y: &str, code: bool) -> String {
        let nonzero = format!("(not (= {y} 0))");
        let assume = if code { Some(vec![]) } else { self.wd.clone() };
        if let Some(assume) = assume {
            self.goals.push((
                Kind::Divisor,
                e.lo,
                e.hi,
                pc.to_vec(),
                nonzero.clone(),
                self.ran.len(),
                assume,
            ));
        }
        if !code {
            let guard = format!("(=> {} {nonzero})", and(pc));
            if let Some(before) = self.wd.as_mut() {
                // A clause is evaluated in order and stops at a zero divisor, so its later
                // divisor goals may assume this one wasn't zero (where it was evaluated).
                let (ens, i) = self.wd_clause;
                before.push((Why::ContractDivisor(ens, i), guard.clone()));
            }
            if let Some(guards) = self.guards.as_mut() {
                guards.push(guard);
            }
        }
        let mut here = pc.to_vec();
        here.push(nonzero);
        if code {
            // Running stops at a zero divisor, so later goals may assume it wasn't.
            self.fact(
                Why::Divisor,
                format!("(=> {} {})", and(pc), here.last().unwrap()),
            );
        }
        let q = self.declare("div_q", &Ty::I64).s().to_string();
        let r = self.declare("div_r", &Ty::I64).s().to_string();
        // q and r by their properties: x = y*q + r, |r| < |y|, r is 0 or has x's sign.
        let abs = |t: &str| format!("(ite (>= {t} 0) {t} (- {t}))");
        let mut facts = vec![
            format!("(= {x} (+ (* {y} {q}) {r}))"),
            format!("(< {} {})", abs(&r), abs(y)),
            format!("(or (= {r} 0) (and (> {x} 0) (> {r} 0)) (and (< {x} 0) (< {r} 0)))"),
        ];
        match const_val(y) {
            // A nonzero constant also gets q via SMT `div` by a positive constant (made
            // truncating). The same fact twice over, but cvc5 finds checkable proofs for
            // more goals with both (see rules/README.md on `div`).
            Some(c) if c != 0 => {
                let a = c.unsigned_abs();
                let t = format!("(ite (>= {x} 0) (div {x} {a}) (- (div (- {x}) {a})))");
                facts.push(format!(
                    "(= {q} {})",
                    if c > 0 { t } else { format!("(- {t})") }
                ));
            }
            _ => self.nonlinear = true,
        }
        for fact in facts {
            self.fact(Why::Def, format!("(=> {} {fact})", and(&here)));
        }
        if op == BinOp::Div {
            // Only i64::MIN / -1 leaves i64; a remainder always fits.
            if code {
                self.range(e, pc, &q);
            }
            q
        } else {
            r
        }
    }

    fn range(&mut self, e: &Expr, pc: &[String], t: &str) {
        let r = in_range(t);
        let n = self.ran.len();
        self.goals
            .push((Kind::Range, e.lo, e.hi, pc.to_vec(), r.clone(), n, vec![]));
        let fact = if pc.is_empty() {
            r
        } else {
            format!("(=> {} {r})", and(pc))
        };
        self.fact(Why::Arith, fact);
    }
}

/// Does `e` contain a `/` or `%`?
fn divides(e: &Expr) -> bool {
    let mut found = false;
    walk(e, &mut |e| {
        found |= matches!(e.kind, ExprKind::Binary(BinOp::Div | BinOp::Rem, ..));
    });
    found
}

fn const_val(s: &str) -> Option<i128> {
    match s.strip_prefix("(- ").and_then(|t| t.strip_suffix(')')) {
        Some(n) => n.parse::<i128>().ok().map(|n| -n),
        None => s.parse().ok(),
    }
}

fn is_const(s: &str) -> bool {
    s.parse::<i128>().is_ok() || (s.starts_with("(- ") && s[3..s.len() - 1].parse::<i128>().is_ok())
}

/// "Is an i64" for every integer inside a value of type `ty` (including pair components).
fn ranges(v: &T, ty: &Ty, out: &mut Vec<String>) {
    match (v, ty) {
        (T::P(a, b), Ty::Pair(ta, tb)) => {
            ranges(a, ta, out);
            ranges(b, tb, out);
        }
        (T::S(s), ty) if ty.is_int() => out.push(in_range(s)),
        _ => {}
    }
}

pub struct FuncVcs {
    pub obligations: Vec<Obligation>,
    pub holes: Vec<Hole>,
    pub callees: Vec<String>,
}

pub fn generate(p: &Program, f: &Func) -> FuncVcs {
    let mut g = Gen {
        prog: p,
        decls: vec![],
        goals: vec![],
        ran: vec![],
        why: vec![],
        holes: vec![],
        lets: vec![],
        calls: HashMap::new(),
        fresh: 0,
        nonlinear: false,
        paths: HashMap::new(),
        wd: None,
        wd_clause: (false, 0),
        guards: None,
    };
    let mut env = HashMap::new();
    let mut header = Vec::new();
    for (n, ty) in &f.params {
        let v = g.declare(&format!("v_{n}"), ty);
        let mut rs = vec![];
        ranges(&v, ty, &mut rs);
        header.extend(rs.iter().map(|r| format!("(assert {r})")));
        env.insert(n.clone(), v);
    }
    let param_ranges = header.len();
    // Each clause's divisors are checked assuming only the clauses before it: that they had
    // values (their divisors, collected in `g.wd` as they're met) and were true.
    let mut reqs: Vec<String> = vec![];
    let mut before = vec![];
    let mut req_guards = vec![];
    for (i, r) in f.requires.iter().enumerate() {
        g.wd = Some(before);
        g.wd_clause = (false, i);
        g.guards = Some(vec![]);
        let t = g.tr(f, r, &env, &[], false).s().to_string();
        before = g.wd.take().unwrap();
        req_guards.extend(g.guards.take().unwrap().into_iter().map(|gd| (i, gd)));
        before.push((Why::Requires(i), t.clone()));
        reqs.push(t);
    }
    // Contracts can't call functions, so every goal so far is a divisor in `requires`. Those
    // can't assume `requires` itself (the header below), so they are built apart.
    let req_goals = std::mem::take(&mut g.goals);
    // An input whose `requires` divides by zero is not accepted, so the vacuity query and
    // everything after it may assume those divisors (where evaluated) are nonzero. If one can
    // be zero, its own goal fails and so does the function. One `(=> path nonzero)` each: with
    // every clause asserted, that means the same as guarding each by the ones before it.
    for (i, gd) in req_guards {
        g.fact(Why::Requires(i), gd);
    }
    header.extend(reqs.iter().map(|r| format!("(assert {r})")));
    let mut header_why = vec![Why::Params; param_ranges];
    header_why.extend((0..reqs.len()).map(Why::Requires));
    let req_facts = g.ran.len(); // `let`s and divisions inside `requires`; the vacuity query needs them

    let body = g.tr(f, &f.body, &env, &[], true);
    env.insert("result".into(), body);
    let mut premises = vec![];
    let mut before = vec![];
    for (i, q) in f.ensures.iter().enumerate() {
        g.wd = Some(before);
        g.wd_clause = (true, i);
        let t = g.tr(f, q, &env, &[], false).s().to_string();
        before = g.wd.take().unwrap();
        before.push((Why::Ensures(i), t.clone()));
        // `ensures` is about normal returns, so every op the body ran stayed in range.
        g.goals
            .push((Kind::Ensures(i), q.lo, q.hi, vec![], t, usize::MAX, vec![]));
        // `A ==> B` checks nothing if no run makes `A` true.
        if let ExprKind::Binary(BinOp::Implies, a, _) = &q.kind {
            // Reachable means `A` has a value and is true on some run.
            let t = g.clause(f, a, &env);
            premises.push((i, a.lo, a.hi, t));
        }
    }

    let why = |n: usize, with_req: bool| -> Vec<Why> {
        let h = if with_req {
            header_why.len()
        } else {
            param_ranges
        };
        header_why[..h].iter().chain(&g.why[..n]).cloned().collect()
    };
    let logic = if g.nonlinear { "QF_NIA" } else { "QF_LIA" };
    let pre = format!(
        "(set-logic {logic})\n{}\n{}\n",
        g.decls.join("\n"),
        header.join("\n")
    );
    let pre_no_req = format!(
        "(set-logic {logic})\n{}\n{}\n",
        g.decls.join("\n"),
        header[..param_ranges].join("\n")
    );
    let mut obligations = vec![Obligation {
        func: f.name.clone(),
        name: format!("{}.requires", f.name),
        kind: Kind::Vacuity,
        lo: f.lo,
        hi: f.lo,
        smt: format!(
            "{pre}{}(check-sat)\n",
            g.ran[..req_facts]
                .iter()
                .map(|r| format!("(assert {r})\n"))
                .collect::<String>()
        ),
        why: why(req_facts, true),
    }];
    let mut ranges = 0;
    let mut divisors = 0;
    let n_req = req_goals.len();
    for (k, (kind, lo, hi, pc, goal, ran, assume)) in
        req_goals.into_iter().chain(g.goals).enumerate()
    {
        let name = match &kind {
            Kind::Ensures(i) => format!("{}.{}", f.name, f.ensures_name(*i)),
            Kind::Range => {
                ranges += 1;
                format!("{}.range[{}]", f.name, ranges - 1)
            }
            // The first call to `g` is `call(g)`; later ones are `call(g)#2`, `call(g)#3`, ...
            Kind::CallPre(c, i, nth) => format!(
                "{}.call({c}){}.{}",
                f.name,
                if *nth > 1 {
                    format!("#{nth}")
                } else {
                    String::new()
                },
                p.func(c).unwrap().requires_name(*i)
            ),
            Kind::Divisor => {
                divisors += 1;
                format!("{}.divisor[{}]", f.name, divisors - 1)
            }
            Kind::Vacuity | Kind::Premise(_) => unreachable!(),
        };
        let claim = if pc.is_empty() {
            goal
        } else {
            format!("(=> {} {goal})", and(&pc))
        };
        let ran = ran.min(g.ran.len());
        let earlier: String = g.ran[..ran]
            .iter()
            .chain(assume.iter().map(|(_, a)| a))
            .map(|r| format!("(assert {r})\n"))
            .collect();
        let pre = if k < n_req { &pre_no_req } else { &pre };
        let smt = format!("{pre}{earlier}(assert (not {claim}))\n(check-sat)\n");
        obligations.push(Obligation {
            func: f.name.clone(),
            name,
            kind,
            lo,
            hi,
            smt,
            why: why(ran, k >= n_req)
                .into_iter()
                .chain(assume.into_iter().map(|(w, _)| w))
                .collect(),
        });
    }
    let all: String = g.ran.iter().map(|r| format!("(assert {r})\n")).collect();
    for (i, lo, hi, t) in premises {
        obligations.push(Obligation {
            func: f.name.clone(),
            name: format!("{}.{}.premise", f.name, f.ensures_name(i)),
            kind: Kind::Premise(i),
            lo,
            hi,
            smt: format!("{pre}{all}(assert {t})\n(check-sat)\n"),
            why: why(g.ran.len(), true),
        });
    }
    let mut callees = Vec::new();
    walk(&f.body, &mut |e| {
        if let ExprKind::Call(n, _) = &e.kind
            && !callees.contains(n)
        {
            callees.push(n.clone());
        }
    });
    FuncVcs {
        obligations,
        holes: g.holes,
        callees,
    }
}

/// What an edge-case problem from `edges` asks for.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Edge {
    /// The comparison at this span with its left side minus its right side equal to `diff`
    /// (-1, 0 or 1).
    Cmp { lo: usize, hi: usize, diff: i128 },
    /// This integer parameter equal to this value.
    Param(String, i128),
}

/// Where a comparison is: in a `requires` clause, the body (code math) or an `ensures` clause.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Root {
    Requires,
    Body,
    Ensures,
}

/// Something that runs before a comparison on its way.
pub enum Step<'a> {
    /// A guard (`&&`, `||`, `==>`, `if`) that must have this value.
    Guard(&'a Expr, bool),
    /// An earlier operand or argument that must have a value.
    Ran(&'a Expr),
    /// A `let` whose value must exist; the name is bound from here on.
    Let(&'a str, &'a Expr),
}

/// The way to a comparison: its last step and the way before that. Comparisons share the
/// steps they have in common, so paths take memory in proportion to the program.
pub struct Path<'a> {
    pub step: Step<'a>,
    pub before: Option<Rc<Path<'a>>>,
}

// Dropped one link at a time: a long path dropped recursively would overflow the stack.
impl Drop for Path<'_> {
    fn drop(&mut self) {
        let mut next = self.before.take();
        while let Some(rc) = next {
            next = match Rc::try_unwrap(rc) {
                Ok(mut p) => p.before.take(),
                Err(_) => None,
            };
        }
    }
}

/// The steps of a path, first to last.
pub fn steps<'p, 'a>(mut at: Option<&'p Rc<Path<'a>>>) -> Vec<&'p Step<'a>> {
    let mut out = vec![];
    while let Some(p) = at {
        out.push(&p.step);
        at = p.before.as_ref();
    }
    out.reverse();
    out
}

/// A comparison's two sides, the way to it, and where it is.
#[derive(Clone)]
pub struct Comparison<'a> {
    pub a: &'a Expr,
    pub b: &'a Expr,
    pub path: Option<Rc<Path<'a>>>,
    pub root: Root,
}

/// One edge-case problem: its models are proposed inputs.
pub struct EdgeProblem<'a> {
    pub edge: Edge,
    /// Every other integer parameter limited to within the limit of zero (readable examples).
    pub small: bool,
    /// What it asks for, over the names in the shared start.
    pub want: String,
    pub cmp: Option<Comparison<'a>>,
}

/// The edge-case problems for one function. Each problem's text is built only when asked
/// for, so they take memory in proportion to the function.
pub struct Edges<'a> {
    /// What every problem starts with.
    pre: String,
    /// Each integer parameter and the name for "it's within the limit".
    limits: Vec<(String, String)>,
    pub problems: Vec<EdgeProblem<'a>>,
}

impl Edges<'_> {
    /// The full text of one problem.
    pub fn smt(&self, ep: &EdgeProblem) -> String {
        let mut s = self.pre.clone();
        if ep.small {
            for (n, c) in &self.limits {
                if !matches!(&ep.edge, Edge::Param(m, _) if m == n) {
                    s += &format!("(assert {c})\n");
                }
            }
        }
        s + &format!("(assert {})\n(check-sat)\n", ep.want)
    }
}

/// Walks a function for comparisons, with the solver's condition for reaching each. Every
/// node is visited once, and its value and the condition for it to have one are named
/// constants built from its parts' names, so the problems grow with the program.
struct EdgeWalk<'a> {
    g: Gen<'a>,
    /// The value of each name in scope: parameters, `let`s around (one the solver can't
    /// express is left out), and in `ensures`, `result`.
    env: HashMap<String, T>,
    /// Each comparison, its node, the condition for reaching it with both sides having
    /// values, and its sides.
    found: Vec<(Comparison<'a>, &'a Expr, String, String, String)>,
}

/// What a walked node gives: when it has a value (`true` where that can't be said), and the
/// value, if the solver can express it.
type Walked = (String, Option<T>);

impl<'a> EdgeWalk<'a> {
    /// `t` as a fresh named constant of type `ty` (an integer or a Boolean), equal to `t`
    /// where `when` holds. Integers are only defined where their node is reached and its
    /// operands have values: elsewhere the solver may pick any value, so code that never
    /// runs (repeated squaring under `if false`) can't force huge numbers into a model.
    fn name_as(&mut self, t: String, ty: &Ty, when: &str) -> String {
        let sort = if *ty == Ty::Bool { Ty::Bool } else { Ty::I64 };
        let c = self.g.declare("edge", &sort).s().to_string();
        let eq = format!("(= {c} {t})");
        self.g.fact(
            Why::Def,
            if when == "true" {
                eq
            } else {
                format!("(=> {when} {eq})")
            },
        );
        c
    }

    fn name(&mut self, t: String) -> String {
        self.name_as(t, &Ty::Bool, "true")
    }

    /// `if c { a } else { b }` for values of type `ty`, pairs part by part.
    fn ite(&mut self, c: &str, a: &T, b: &T, ty: &Ty, when: &str) -> T {
        match (a, b, ty) {
            (T::P(a0, a1), T::P(b0, b1), Ty::Pair(t0, t1)) => T::P(
                Box::new(self.ite(c, a0, b0, t0, when)),
                Box::new(self.ite(c, a1, b1, t1, when)),
            ),
            (T::S(a), T::S(b), _) => T::S(self.name_as(format!("(ite {c} {a} {b})"), ty, when)),
            _ => unreachable!("the type checker matched the branches"),
        }
    }

    /// All of `parts`, as one name (or `true`), so it's never copied as a whole.
    fn all(&mut self, parts: Vec<String>) -> String {
        let parts: Vec<String> = parts.into_iter().filter(|p| p != "true").collect();
        match parts.len() {
            0 => "true".into(),
            1 if !parts[0].contains([' ', '(']) => parts[0].clone(),
            _ => self.name(and(&parts)),
        }
    }

    /// The path and the solver's condition after `step`, whose expression has a value when
    /// `def` holds (and for a guard, has the value `val`). The condition is `None` once a
    /// guard's value can't be expressed: comparisons past it are skipped. Other steps the
    /// solver can't express are left to the interpreter's check.
    fn push(
        &mut self,
        step: Step<'a>,
        path: &Option<Rc<Path<'a>>>,
        cond: &Option<String>,
        (def, val): &Walked,
    ) -> (Option<Rc<Path<'a>>>, Option<String>) {
        let cond = match (cond, &step) {
            (None, _) => None,
            (Some(c), Step::Guard(_, v)) => val.as_ref().map(|t| {
                // It has a value, and that value is `v`.
                let t = t.s();
                let t = if *v {
                    t.to_string()
                } else {
                    format!("(not {t})")
                };
                self.all(vec![c.clone(), def.clone(), t])
            }),
            (Some(c), _) => Some(self.all(vec![c.clone(), def.clone()])),
        };
        let path = Some(Rc::new(Path {
            step,
            before: path.clone(),
        }));
        (path, cond)
    }

    /// Walks `e`, reached on `path` under `cond`. Something has a value when its divisors are
    /// nonzero, its guarded operands have values, and in the body every arithmetic result is
    /// within i64.
    fn walk(
        &mut self,
        e: &'a Expr,
        path: &Option<Rc<Path<'a>>>,
        cond: &Option<String>,
        root: Root,
    ) -> Walked {
        // A scalar value (an integer or a Boolean); a pair isn't one.
        let int = |t: &Option<T>| match t {
            Some(T::S(s)) => Some(s.clone()),
            _ => None,
        };
        match &e.kind {
            ExprKind::Int(n) => ("true".into(), Some(T::S(lit(*n)))),
            ExprKind::Bool(b) => ("true".into(), Some(T::S(b.to_string()))),
            ExprKind::Var(n) => ("true".into(), self.env.get(n).cloned()),
            ExprKind::Result => ("true".into(), self.env.get("result").cloned()),
            ExprKind::Binary(op, a, b) => {
                let wa = self.walk(a, path, cond, root);
                let step = match op {
                    BinOp::And | BinOp::Implies => Step::Guard(a, true),
                    BinOp::Or => Step::Guard(a, false),
                    _ => Step::Ran(a),
                };
                let (p2, c2) = self.push(step, path, cond, &wa);
                let wb = self.walk(b, &p2, &c2, root);
                let ((da, va), (db, vb)) = (wa, wb);
                let (x, y) = (int(&va), int(&vb));
                let is_int = a.ty.as_ref().is_some_and(Ty::is_int);
                let val = match (op, &x, &y, cond) {
                    (_, Some(x), Some(y), Some(c)) if is_int || a.ty == Some(Ty::Bool) => {
                        let t = match op {
                            BinOp::Div | BinOp::Rem => {
                                let when = self.all(vec![c.clone(), da.clone(), db.clone()]);
                                Some(self.g.div(e, &[when], *op, x, y, false))
                            }
                            BinOp::Add | BinOp::Sub | BinOp::Mul => {
                                if *op == BinOp::Mul && !is_const(x) && !is_const(y) {
                                    self.g.nonlinear = true;
                                }
                                let sym = match op {
                                    BinOp::Add => "+",
                                    BinOp::Sub => "-",
                                    _ => "*",
                                };
                                let when = self.all(vec![c.clone(), da.clone(), db.clone()]);
                                Some(self.name_as(format!("({sym} {x} {y})"), &Ty::I64, &when))
                            }
                            _ => {
                                let t = match op {
                                    BinOp::Eq => format!("(= {x} {y})"),
                                    BinOp::Ne => format!("(not (= {x} {y}))"),
                                    BinOp::Lt => format!("(< {x} {y})"),
                                    BinOp::Le => format!("(<= {x} {y})"),
                                    BinOp::Gt => format!("(> {x} {y})"),
                                    BinOp::Ge => format!("(>= {x} {y})"),
                                    BinOp::And => format!("(and {x} {y})"),
                                    BinOp::Or => format!("(or {x} {y})"),
                                    _ => format!("(or (not {x}) {y})"),
                                };
                                Some(self.name(t))
                            }
                        };
                        t.map(T::S)
                    }
                    _ => None,
                };
                let mut def = match op {
                    BinOp::And | BinOp::Implies | BinOp::Or if db != "true" => match &x {
                        Some(va) if *op == BinOp::Or => vec![da.clone(), format!("(or {va} {db})")],
                        Some(va) => vec![da.clone(), format!("(or (not {va}) {db})")],
                        // Whether the right side runs can't be said here.
                        None => vec![da.clone()],
                    },
                    BinOp::Div | BinOp::Rem => match &y {
                        Some(vb) => vec![da.clone(), db.clone(), format!("(not (= {vb} 0))")],
                        None => vec![da.clone(), db.clone()],
                    },
                    _ => vec![da.clone(), db.clone()],
                };
                if root == Root::Body
                    && matches!(op, BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div)
                    && let Some(t) = &val
                {
                    def.push(in_range(t.s()));
                }
                let def = self.all(def);
                if let Some(c) = cond
                    && matches!(
                        op,
                        BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge | BinOp::Eq | BinOp::Ne
                    )
                    && is_int
                    && let (Some(x), Some(y)) = (x, y)
                {
                    let reach = self.all(vec![c.clone(), def.clone()]);
                    let cmp = Comparison {
                        a,
                        b,
                        path: path.clone(),
                        root,
                    };
                    self.found.push((cmp, e, reach, x, y));
                }
                (def, val)
            }
            ExprKind::If(c, t, f) => {
                let wc = self.walk(c, path, cond, root);
                let mut ws = vec![];
                for (v, x) in [(true, t), (false, f)] {
                    let (p2, c2) = self.push(Step::Guard(c, v), path, cond, &wc);
                    ws.push(self.walk(x, &p2, &c2, root));
                }
                let (dc, vc) = wc;
                let ((dt, vt), (df, vf)) = (ws.remove(0), ws.remove(0));
                let branch = match &vc {
                    _ if dt == "true" && df == "true" => "true".into(),
                    Some(vc) => format!("(ite {} {dt} {df})", vc.s()),
                    None => "true".into(),
                };
                let val = match (&vc, &vt, &vf, &e.ty, cond) {
                    (Some(v), Some(a), Some(b), Some(ty), Some(c)) => {
                        let v = v.s().to_string();
                        let when = self.all(vec![c.clone(), dc.clone()]);
                        Some(self.ite(&v, a, b, ty, &when))
                    }
                    _ => None,
                };
                (self.all(vec![dc, branch]), val)
            }
            ExprKind::Unary(op, a) => {
                let (da, va) = self.walk(a, path, cond, root);
                let val = match (int(&va), cond) {
                    (Some(t), Some(c)) => Some(match op {
                        UnOp::Not => self.name(format!("(not {t})")),
                        UnOp::Neg => {
                            let when = self.all(vec![c.clone(), da.clone()]);
                            self.name_as(format!("(- {t})"), &Ty::I64, &when)
                        }
                    }),
                    _ => None,
                };
                let def = match (&val, op) {
                    (Some(t), UnOp::Neg) if root == Root::Body => self.all(vec![da, in_range(t)]),
                    _ => da,
                };
                (def, val.map(T::S))
            }
            ExprKind::Field(a, i) => {
                let (da, va) = self.walk(a, path, cond, root);
                let val = match va {
                    Some(T::P(x, y)) => Some(if *i == 0 { *x } else { *y }),
                    _ => None,
                };
                (da, val)
            }
            ExprKind::Pair(a, b) => {
                let wa = self.walk(a, path, cond, root);
                let (p2, c2) = self.push(Step::Ran(a), path, cond, &wa);
                let (db, vb) = self.walk(b, &p2, &c2, root);
                let (da, va) = wa;
                let val = match (va, vb) {
                    (Some(x), Some(y)) => Some(T::P(Box::new(x), Box::new(y))),
                    _ => None,
                };
                (self.all(vec![da, db]), val)
            }
            ExprKind::Call(name, args) => {
                let (mut p2, mut c2) = (path.clone(), cond.clone());
                let mut defs = vec![];
                let mut vals = vec![];
                for a in args {
                    let w = self.walk(a, &p2, &c2, root);
                    (p2, c2) = self.push(Step::Ran(a), &p2, &c2, &w);
                    defs.push(w.0);
                    vals.push(w.1);
                }
                let prog = self.g.prog;
                let callee = prog.func(name).expect("checked");
                let (Some(_), Some(vals)) = (cond, vals.into_iter().collect::<Option<Vec<T>>>())
                else {
                    return (self.all(defs), None);
                };
                // In the solver's view the call returns when its i64 arguments meet the
                // callee's `requires` (each clause having a value and holding), and then its
                // result is an i64 that meets `ensures`. All of that is the call's own condition
                // for having a value, not a fact every problem shares: it only constrains what
                // comes after the call (a callee whose contract can't be met at some input
                // mustn't hide other edges there).
                let mut cenv = HashMap::new();
                for ((pn, pty), v) in callee.params.iter().zip(vals) {
                    ranges(&v, pty, &mut defs);
                    cenv.insert(pn.clone(), v);
                }
                for r in &callee.requires {
                    let t = self.g.clause(callee, r, &cenv);
                    defs.push(t);
                }
                let r = self.g.declare(&format!("edge_{name}"), &callee.ret);
                ranges(&r, &callee.ret, &mut defs);
                cenv.insert("result".into(), r.clone());
                for q in &callee.ensures {
                    let t = self.g.clause(callee, q, &cenv);
                    defs.push(t);
                }
                (self.all(defs), Some(r))
            }
            ExprKind::Block(lets, body) => {
                let (mut path, mut cond) = (path.clone(), cond.clone());
                let mut defs = vec![];
                // Names the `let`s hide, to put back after the block.
                let mut hidden = vec![];
                for l in lets {
                    let w = self.walk(&l.value, &path, &cond, root);
                    (path, cond) = self.push(Step::Let(&l.name, &l.value), &path, &cond, &w);
                    let (d, v) = w;
                    hidden.push((l.name.clone(), self.env.remove(&l.name)));
                    if let Some(v) = v {
                        self.env.insert(l.name.clone(), v);
                    }
                    defs.push(d);
                }
                let (db, val) = self.walk(body, &path, &cond, root);
                defs.push(db);
                for (n, old) in hidden.into_iter().rev() {
                    self.env.remove(&n);
                    if let Some(old) = old {
                        self.env.insert(n, old);
                    }
                }
                (self.all(defs), val)
            }
            ExprKind::Hole => ("true".into(), None),
        }
    }
}

/// Problems whose models are edge-case inputs for `f` (for `verve examples`): inputs that meet
/// `requires` (as clauses with values) with one comparison reached (everything on its way has
/// a value, and its guards the right ones) exactly on its edge or one off, or one integer
/// parameter at an extreme. Each comes twice: first with every integer parameter within
/// `small` of zero, then without that limit. Only comparisons of integers whose sides and
/// guards the solver can express count. A call's result is a fresh value that meets the
/// callee's `ensures`, and the call has a value only when its `requires` hold. Returns the
/// start all problems share, and the problems. The models are proposals: the caller checks
/// every input, and every edge, in the interpreter.
pub fn edges<'a>(p: &'a Program, f: &'a Func, small: i128) -> Edges<'a> {
    let mut g = Gen {
        prog: p,
        decls: vec![],
        goals: vec![],
        ran: vec![],
        why: vec![],
        holes: vec![],
        lets: vec![],
        calls: HashMap::new(),
        fresh: 0,
        nonlinear: false,
        paths: HashMap::new(),
        wd: None,
        wd_clause: (false, 0),
        guards: None,
    };
    let mut env = HashMap::new();
    let mut facts = vec![];
    let mut ints = vec![];
    for (n, ty) in &f.params {
        let v = g.declare(&format!("v_{n}"), ty);
        ranges(&v, ty, &mut facts);
        if let T::S(c) = &v
            && ty.is_int()
        {
            ints.push((n.clone(), c.clone()));
        }
        env.insert(n.clone(), v);
    }
    for r in &f.requires {
        let t = g.clause(f, r, &env);
        facts.push(t);
    }
    let mut w = EdgeWalk {
        g,
        env,
        found: vec![],
    };
    let start = Some("true".to_string());
    for r in &f.requires {
        w.walk(r, &None, &start, Root::Requires);
    }
    // `ensures` is only reached when the body returns, and sees its value as `result`.
    let (returns, result) = w.walk(&f.body, &None, &start, Root::Body);
    if let Some(r) = result {
        w.env.insert("result".into(), r);
    }
    for q in &f.ensures {
        w.walk(q, &None, &Some(returns.clone()), Root::Ensures);
    }
    let mut wants: Vec<(Edge, String, Option<Comparison>)> = vec![];
    for (cmp, e, reach, x, y) in std::mem::take(&mut w.found) {
        for diff in [-1, 0, 1] {
            let want = [reach.clone(), format!("(= (- {x} {y}) {})", lit(diff))];
            let edge = Edge::Cmp {
                lo: e.lo,
                hi: e.hi,
                diff,
            };
            wants.push((edge, and(&want), Some(cmp.clone())));
        }
    }
    for (n, c) in &ints {
        for v in [I64_MIN, -1, 0, 1, I64_MAX] {
            let want = format!("(= {c} {})", lit(v));
            wants.push((Edge::Param(n.clone(), v), want, None));
        }
    }
    let mut g = w.g;
    let limits: Vec<(String, String)> = ints
        .iter()
        .map(|(n, c)| {
            let b = g.declare(&format!("small_{n}"), &Ty::Bool).s().to_string();
            let t = format!("(= {b} (<= {} {c} {}))", lit(-small), lit(small));
            g.fact(Why::Def, t);
            (n.clone(), b)
        })
        .collect();
    facts.extend(g.ran.iter().cloned());
    let logic = if g.nonlinear { "QF_NIA" } else { "QF_LIA" };
    let pre = format!("(set-logic {logic})\n{}\n", g.decls.join("\n"))
        + &facts
            .iter()
            .map(|f| format!("(assert {f})\n"))
            .collect::<String>();
    let mut problems = vec![];
    for (edge, want, cmp) in wants {
        for small in [true, false] {
            problems.push(EdgeProblem {
                edge: edge.clone(),
                small,
                want: want.clone(),
                cmp: cmp.clone(),
            });
        }
    }
    Edges {
        pre,
        limits,
        problems,
    }
}

/// SMT problems that compare two versions of one function's contract (bodies are ignored).
/// Each problem is unsat exactly when the property in its comment holds.
pub struct CompareVcs {
    /// Unsat iff every input the new `requires` allows, the old one allowed too.
    pub newly_allowed: String,
    /// Unsat iff every input the old `requires` allowed, the new one allows too.
    pub newly_rejected: String,
    /// Per old `ensures` clause (its name, problem): unsat iff, on inputs both allow, the new
    /// `ensures` together imply it (the old guarantee is kept).
    pub old_clauses: Vec<(String, String)>,
    /// Per new `ensures` clause: unsat iff, on inputs both allow, the old `ensures` already
    /// imply it (so it adds no new guarantee).
    pub new_clauses: Vec<(String, String)>,
}

/// Compare `old_f` and `new_f`, which must take the same parameter types (matched by position)
/// and return the same type.
pub fn compare(old_f: &Func, new_p: &Program, new_f: &Func) -> Result<CompareVcs, String> {
    let sig = |f: &Func| {
        (
            f.params.iter().map(|(_, t)| t.clone()).collect::<Vec<_>>(),
            f.ret.clone(),
        )
    };
    if sig(old_f) != sig(new_f) {
        return Err("the two versions take or return different types".into());
    }
    // Contracts can't call functions, so `new_p` serves to translate both versions.
    let mut g = Gen {
        prog: new_p,
        decls: vec![],
        goals: vec![],
        ran: vec![],
        why: vec![],
        holes: vec![],
        lets: vec![],
        calls: HashMap::new(),
        fresh: 0,
        nonlinear: false,
        paths: HashMap::new(),
        wd: None,
        wd_clause: (false, 0),
        guards: None,
    };
    let (mut old_env, mut new_env) = (HashMap::new(), HashMap::new());
    let mut facts = vec![];
    for ((on, _), (nn, ty)) in old_f.params.iter().zip(&new_f.params) {
        let v = g.declare(&format!("v_{nn}"), ty);
        ranges(&v, ty, &mut facts);
        old_env.insert(on.clone(), v.clone());
        new_env.insert(nn.clone(), v);
    }
    let r = g.declare("result", &new_f.ret);
    ranges(&r, &new_f.ret, &mut facts);
    old_env.insert("result".into(), r.clone());
    new_env.insert("result".into(), r);
    // Each clause reads as "has a value and is true" (see `Gen::clause`). So a dropped
    // `1 / result == 1 || true` counts as a weaker guarantee (it promised `result != 0`), and
    // an input whose `requires` divides by zero isn't accepted.
    let mut terms = |f: &Func, env: &HashMap<String, T>, es: &[Expr]| -> Vec<String> {
        es.iter().map(|e| g.clause(f, e, env)).collect()
    };
    let old_req = terms(old_f, &old_env, &old_f.requires);
    let new_req = terms(new_f, &new_env, &new_f.requires);
    let old_ens = terms(old_f, &old_env, &old_f.ensures);
    let new_ens = terms(new_f, &new_env, &new_f.ensures);
    facts.extend(g.ran.iter().cloned()); // `let`s inside contracts
    let logic = if g.nonlinear { "QF_NIA" } else { "QF_LIA" };
    let pre: String = format!("(set-logic {logic})\n{}\n", g.decls.join("\n"))
        + &facts
            .iter()
            .map(|f| format!("(assert {f})\n"))
            .collect::<String>();
    let query = |asserts: &[String]| {
        pre.clone()
            + &asserts
                .iter()
                .map(|a| format!("(assert {a})\n"))
                .collect::<String>()
            + "(check-sat)\n"
    };
    let both = [and(&old_req), and(&new_req)];
    let clause = |i: usize, f: &Func, given: &[String], t: &str| {
        let mut a = both.to_vec();
        a.extend(given.iter().cloned());
        a.push(format!("(not {t})"));
        (f.ensures_name(i), query(&a))
    };
    Ok(CompareVcs {
        newly_allowed: query(&[and(&new_req), format!("(not {})", and(&old_req))]),
        newly_rejected: query(&[and(&old_req), format!("(not {})", and(&new_req))]),
        old_clauses: old_ens
            .iter()
            .enumerate()
            .map(|(i, t)| clause(i, old_f, &new_ens, t))
            .collect(),
        new_clauses: new_ens
            .iter()
            .enumerate()
            .map(|(i, t)| clause(i, new_f, &old_ens, t))
            .collect(),
    })
}

/// Can any i64 result meet every `ensures` of `f` when its parameters are exactly `args`?
/// Unsat (with a checked proof) means the contract is inconsistent: no code can satisfy it on
/// this input.
/// With `skip`, that `ensures` clause is left out.
pub fn consistency(
    p: &Program,
    f: &Func,
    args: &[crate::interp::Val],
    skip: Option<usize>,
) -> String {
    use crate::interp::Val;
    fn pin(t: &T, v: &Val, out: &mut Vec<String>) {
        match (t, v) {
            (T::P(a, b), Val::Pair(x, y)) => {
                pin(a, x, out);
                pin(b, y, out);
            }
            (T::S(s), Val::Int(n)) => out.push(format!("(= {s} {})", lit(*n))),
            (T::S(s), Val::Bool(b)) => out.push(format!("(= {s} {b})")),
            _ => unreachable!("argument doesn't match its type"),
        }
    }
    let mut g = Gen {
        prog: p,
        decls: vec![],
        goals: vec![],
        ran: vec![],
        why: vec![],
        holes: vec![],
        lets: vec![],
        calls: HashMap::new(),
        fresh: 0,
        nonlinear: false,
        paths: HashMap::new(),
        wd: None,
        wd_clause: (false, 0),
        guards: None,
    };
    let mut env = HashMap::new();
    let mut facts = vec![];
    for ((n, ty), v) in f.params.iter().zip(args) {
        let t = g.declare(&format!("v_{n}"), ty);
        pin(&t, v, &mut facts);
        env.insert(n.clone(), t);
    }
    let r = g.declare("result", &f.ret);
    ranges(&r, &f.ret, &mut facts);
    env.insert("result".into(), r);
    let kept = f
        .ensures
        .iter()
        .enumerate()
        .filter(|(i, _)| Some(*i) != skip)
        .map(|(_, e)| e);
    for e in f.requires.iter().chain(kept) {
        let t = g.clause(f, e, &env);
        facts.push(t);
    }
    facts.extend(g.ran.iter().cloned()); // `let`s inside contracts
    let logic = if g.nonlinear { "QF_NIA" } else { "QF_LIA" };
    format!("(set-logic {logic})\n{}\n", g.decls.join("\n"))
        + &facts
            .iter()
            .map(|f| format!("(assert {f})\n"))
            .collect::<String>()
        + "(check-sat)\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Total obligation text for every function in `src`.
    fn smt_bytes(src: &str) -> usize {
        let mut p = parse(src).unwrap();
        crate::check::check(&mut p).unwrap();
        p.funcs
            .iter()
            .flat_map(|f| generate(&p, f).obligations)
            .map(|o| o.smt.len())
            .sum()
    }

    #[test]
    fn long_path_drops() {
        let e = parse("fn f(x: i64) -> i64 { x }").unwrap().funcs[0]
            .body
            .clone();
        let mut path = None;
        for _ in 0..1_000_000 {
            path = Some(Rc::new(Path {
                step: Step::Ran(&e),
                before: path,
            }));
        }
        drop(path);
    }

    /// A `let` is defined only on its path, and the path is named once: 300 lets under a
    /// 300-part guard, with 5 `ensures`, don't each copy the guard.
    #[test]
    fn guarded_lets_size() {
        let guard = (0..300)
            .map(|i| format!("x > {i}"))
            .collect::<Vec<_>>()
            .join(" && ");
        let lets: String = (0..300)
            .map(|i| format!("    let a{i}: i64 = x;\n"))
            .collect();
        let src = format!(
            "fn f(x: i64) -> i64\n{}{{\n    if {guard} {{\n{lets}    a0\n    }} else {{ 0 }}\n}}\n",
            (0..5)
                .map(|i| format!("    ensures e{i}: result >= 0 || true\n"))
                .collect::<String>()
        );
        // Parsing a long chain needs more stack than a test thread has.
        let bytes = std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(move || smt_bytes(&src))
            .unwrap()
            .join()
            .unwrap();
        eprintln!("guarded_lets_size: {bytes}");
        assert!(bytes < 2_000_000, "{bytes}");
    }

    /// `verve examples` translates each expression once and names each path's condition, so
    /// problem text grows with the program, not its square or cube: 200 `let`s each comparing
    /// `x / 2` were over 10 GiB. Here 2000 guarded ones, a chain of 300 `||` (200 was 4.6 GiB), 3000 parameters (each
    /// problem copied the others' limits) 50 chains of 300 divisions (100 were over 2 GB when each
    /// part was translated again inside every larger one) and 1000 calls are a few MB.
    #[test]
    fn edge_problems_size() {
        let src = format!(
            "fn f(x: i64) -> bool\n{{\n{}    true\n}}\n",
            (0..2000)
                .map(|i| format!("    let a{i}: bool = x > {i} && x / 2 == {i};\n"))
                .collect::<String>()
        );
        let chain = format!(
            "fn f(x: i64) -> bool\n    requires r0: {}\n{{ true }}\n",
            (0..300)
                .map(|i| format!("x / 2 == {i}"))
                .collect::<Vec<_>>()
                .join(" || ")
        );
        // Parsing a long chain needs more stack than a test thread has.
        std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(move || {
                let params = format!(
                    "fn f({}) -> bool\n{{ true }}\n",
                    (0..3000)
                        .map(|i| format!("p{i}: i64"))
                        .collect::<Vec<_>>()
                        .join(", ")
                );
                let divs = format!(
                    "fn f(x: i64) -> bool\n{{\n{}    true\n}}\n",
                    (0..50)
                        .map(|i| format!("    let a{i}: bool = x{} == {i};\n", " / 2".repeat(300)))
                        .collect::<String>()
                );
                let calls = format!(
                    "fn h(n: i64) -> i64\n    requires r0: n > 0 && n < 1000\n    ensures e0: result == n + 1\n{{ n + 1 }}\n\
                     fn f(x: i64) -> bool\n    requires r0: x > 0 && x < 1000\n{{\n{}    true\n}}\n",
                    (0..1000)
                        .map(|i| format!("    let a{i}: bool = h(x) == {i};\n"))
                        .collect::<String>()
                );
                for src in [src, chain, params, divs, calls] {
                    let mut p = parse(&src).unwrap();
                    crate::check::check(&mut p).unwrap();
                    let e = edges(&p, p.funcs.last().unwrap(), 100);
                    let bytes =
                        e.pre.len() + e.problems.iter().map(|p| p.want.len()).sum::<usize>();
                    assert!(bytes < 20_000_000, "{bytes}");
                }
            })
            .unwrap()
            .join()
            .unwrap();
    }

    /// Contract division adds a constant factor, not a power: guards are stored once and
    /// guarding conditions and paths are named, not copied. The first two were 6 and 18 GB,
    /// the third 387 MB; now about 43, 366 and 170 MB, the rest being each obligation copying
    /// all earlier facts (see BACKLOG.md, "Obligation size").
    #[test]
    fn contract_division_size() {
        let own = format!(
            "fn f(x: i64) -> i64\n    requires r0: x >= 0 && x < 10\n    requires r1: {}\n{{ x{} }}\n",
            vec!["x / 2 >= 0"; 200].join(" && "),
            " + 0".repeat(200)
        );
        assert!(smt_bytes(&own) < 60_000_000, "{}", smt_bytes(&own));
        let calls = format!(
            "fn h(x: i64) -> i64\n    requires r0: {}\n{{ x }}\nfn f(x: i64) -> i64\n{{\n{}    x\n}}\n",
            vec!["1 / 1 == 1"; 100].join(" && "),
            (0..100)
                .map(|i| format!("    let a{i}: i64 = h(x);\n"))
                .collect::<String>()
        );
        assert!(smt_bytes(&calls) < 500_000_000, "{}", smt_bytes(&calls));
        // Divisions in only one branch of nested ifs: conditions and paths are named too.
        let mut e = String::from("0");
        for i in 0..40 {
            e = format!("if x > {i} {{ 1 / 1 + {e} }} else {{ 0 }}");
        }
        let ifs = format!(
            "fn h(x: i64) -> i64\n    requires r0: {e} >= 0\n{{ x }}\nfn f(x: i64) -> i64\n{{\n{}    x\n}}\n",
            (0..100)
                .map(|i| format!("    let a{i}: i64 = h(x);\n"))
                .collect::<String>()
        );
        assert!(smt_bytes(&ifs) < 250_000_000, "{}", smt_bytes(&ifs));
    }

    /// A callee's call premise is named once, not copied into each `ensures` fact: 200 calls
    /// to a callee with a 100-conjunct `requires` and 200 `ensures` (7.8 GB of premise text
    /// when copied).
    #[test]
    fn call_premise_named_once() {
        let callee = format!(
            "fn h(x: i64) -> i64\n    requires r0: {}\n{}{{ x }}\n",
            vec!["x < 1000"; 100].join(" && "),
            (0..200)
                .map(|i| format!("    ensures e{i}: result == x\n"))
                .collect::<String>()
        );
        let src = format!(
            "{callee}fn f(x: i64) -> i64\n    requires r0: x < 1000\n{{\n{}    x\n}}\n",
            (0..200)
                .map(|i| format!("    let a{i}: i64 = h(x);\n"))
                .collect::<String>()
        );
        let mut p = parse(&src).unwrap();
        crate::check::check(&mut p).unwrap();
        let f = p.func("f").unwrap();
        // The last call's precondition sees every earlier call's facts.
        let last = generate(&p, f).obligations.into_iter().last().unwrap();
        assert!(last.smt.len() < 10_000_000, "{}", last.smt.len());
    }
}
