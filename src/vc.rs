//! Verification-condition generator: one SMT-LIB (LIA) problem per obligation.
//!
//! Encoding (chosen in M1): machine ints are unbounded SMT Ints plus an explicit
//! i64 range obligation on every operation the code executes, under its path condition.
//! Calls are modular: the caller proves the callee's `requires` and assumes its `ensures`.

use crate::check::{I64_MAX, I64_MIN, walk};
use crate::syntax::*;
use std::collections::HashMap;

/// Bumped whenever the meaning of an obligation changes; part of every evidence hash.
pub const SEMANTICS: &str = "verve-ir-3";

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
    // kind, span, path condition, goal, how many `ran` facts held before it
    goals: Vec<(Kind, usize, usize, Vec<String>, String, usize)>,
    /// Facts about what already ran, in evaluation order: `let` and op-result definitions, "this
    /// op's result was an i64" (under its path condition; running stops at the first overflow),
    /// and each call's result range and contract. A goal may assume only the facts from before it.
    ran: Vec<String>,
    holes: Vec<Hole>,
    /// `let`s in scope at the current point, innermost last.
    lets: Vec<(String, Ty)>,
    /// How many calls to each callee so far, to name repeated calls apart.
    calls: HashMap<String, usize>,
    fresh: usize,
    nonlinear: bool,
}

impl Gen<'_> {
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
            _ => self.ran.push(format!("(= {} {})", a.s(), b.s())),
        }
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
                    let t = self.tr(callee, r, &cenv, pc, false).s().to_string();
                    self.goals.push((
                        Kind::CallPre(name.clone(), i, nth),
                        e.lo,
                        e.hi,
                        pc.to_vec(),
                        t.clone(),
                        self.ran.len(),
                    ));
                    // A call stops at its first broken `requires`, so later ones may assume this held.
                    self.ran.push(format!("(=> {} {t})", and(pc)));
                    reqs.push(t);
                }
                let r = self.declare(&format!("call_{name}"), &callee.ret);
                // Whatever the callee returns is an i64. Like the contract below, this is an
                // ordered fact: only goals after the call may use it, so a broken callee
                // contract can't make an earlier goal look proven.
                ranges(&r, &callee.ret, &mut self.ran);
                cenv.insert("result".into(), r.clone());
                let ens: Vec<String> = callee
                    .ensures
                    .iter()
                    .map(|q| self.tr(callee, q, &cenv, pc, false).s().to_string())
                    .collect();
                // Assume the callee's contract only where the call runs and its `requires` hold.
                let mut prem = pc.to_vec();
                prem.extend(reqs);
                self.ran.push(format!("(=> {} {})", and(&prem), and(&ens)));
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
                let x = self.tr(f, a, env, pc, code).s().to_string();
                let mut pc2 = pc.to_vec();
                match op {
                    BinOp::And | BinOp::Implies => pc2.push(x.clone()),
                    BinOp::Or => pc2.push(format!("(not {x})")),
                    _ => {}
                }
                let y = self.tr(f, b, env, &pc2, code).s().to_string();
                if matches!(op, BinOp::Div | BinOp::Rem) {
                    return T::S(self.div(e, pc, *op, &x, &y));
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
                let outer = self.lets.len();
                for l in lets {
                    let v = self.tr(f, &l.value, &env, pc, code);
                    let v = self.define(&format!("let_{}", l.name), &l.ty, &v);
                    env.insert(l.name.clone(), v);
                    self.lets.push((l.name.clone(), l.ty.clone()));
                }
                let r = self.tr(f, body, &env, pc, code);
                self.lets.truncate(outer);
                r
            }
        }
    }

    /// An arithmetic result. In code it gets its own constant (so facts and later terms stay
    /// small, not cubic in chained arithmetic) and a range goal under `pc`.
    fn op(&mut self, code: bool, e: &Expr, pc: &[String], t: String) -> String {
        if !code {
            return t;
        }
        let v = self.declare("op", &Ty::I64).s().to_string();
        // Defined only where it runs, so a dead branch can't force a huge value into models.
        self.ran.push(if pc.is_empty() {
            format!("(= {v} {t})")
        } else {
            format!("(=> {} (= {v} {t}))", and(pc))
        });
        self.range(e, pc, &v);
        v
    }

    /// `x / y` or `x % y` in code (the checker keeps them out of contracts). SMT `div`/`mod`
    /// can't be proof-checked (see rules/README.md), so the quotient `q` and remainder `r` are
    /// fresh constants defined by linear facts: x = y*q + r, |r| < |y|, and r is 0 or has x's
    /// sign. That is truncating division, exactly Rust's i64 `/` and `%`.
    fn div(&mut self, e: &Expr, pc: &[String], op: BinOp, x: &str, y: &str) -> String {
        let nonzero = format!("(not (= {y} 0))");
        self.goals.push((
            Kind::Divisor,
            e.lo,
            e.hi,
            pc.to_vec(),
            nonzero.clone(),
            self.ran.len(),
        ));
        // Running stops at a zero divisor, so later goals may assume it wasn't.
        let mut here = pc.to_vec();
        here.push(nonzero);
        self.ran
            .push(format!("(=> {} {})", and(pc), here.last().unwrap()));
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
            self.ran.push(format!("(=> {} {fact})", and(&here)));
        }
        if op == BinOp::Div {
            // Only i64::MIN / -1 leaves i64; a remainder always fits.
            self.range(e, pc, &q);
            q
        } else {
            r
        }
    }

    fn range(&mut self, e: &Expr, pc: &[String], t: &str) {
        let r = in_range(t);
        let n = self.ran.len();
        self.goals
            .push((Kind::Range, e.lo, e.hi, pc.to_vec(), r.clone(), n));
        self.ran.push(if pc.is_empty() {
            r
        } else {
            format!("(=> {} {r})", and(pc))
        });
    }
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
        holes: vec![],
        lets: vec![],
        calls: HashMap::new(),
        fresh: 0,
        nonlinear: false,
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
    let reqs: Vec<String> = f
        .requires
        .iter()
        .map(|r| g.tr(f, r, &env, &[], false).s().to_string())
        .collect();
    header.extend(reqs.iter().map(|r| format!("(assert {r})")));
    let req_facts = g.ran.len(); // `let`s inside `requires`; the vacuity query needs them

    let body = g.tr(f, &f.body, &env, &[], true);
    env.insert("result".into(), body);
    let mut premises = vec![];
    for (i, q) in f.ensures.iter().enumerate() {
        let t = g.tr(f, q, &env, &[], false).s().to_string();
        // `ensures` is about normal returns, so every op the body ran stayed in range.
        g.goals
            .push((Kind::Ensures(i), q.lo, q.hi, vec![], t, usize::MAX));
        // `A ==> B` checks nothing if no run makes `A` true.
        if let ExprKind::Binary(BinOp::Implies, a, _) = &q.kind {
            let t = g.tr(f, a, &env, &[], false).s().to_string();
            premises.push((i, a.lo, a.hi, t));
        }
    }

    let logic = if g.nonlinear { "QF_NIA" } else { "QF_LIA" };
    let pre = format!(
        "(set-logic {logic})\n{}\n{}\n",
        g.decls.join("\n"),
        header.join("\n")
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
    }];
    let mut ranges = 0;
    let mut divisors = 0;
    for (kind, lo, hi, pc, goal, ran) in g.goals {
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
        let earlier: String = g.ran[..ran.min(g.ran.len())]
            .iter()
            .map(|r| format!("(assert {r})\n"))
            .collect();
        let smt = format!("{pre}{earlier}(assert (not {claim}))\n(check-sat)\n");
        obligations.push(Obligation {
            func: f.name.clone(),
            name,
            kind,
            lo,
            hi,
            smt,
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
        holes: vec![],
        lets: vec![],
        calls: HashMap::new(),
        fresh: 0,
        nonlinear: false,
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
    let mut terms = |f: &Func, env: &HashMap<String, T>, es: &[Expr]| -> Vec<String> {
        es.iter()
            .map(|e| g.tr(f, e, env, &[], false).s().to_string())
            .collect()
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
        holes: vec![],
        lets: vec![],
        calls: HashMap::new(),
        fresh: 0,
        nonlinear: false,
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
        let t = g.tr(f, e, &env, &[], false).s().to_string();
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
