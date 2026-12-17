//! Reference interpreter. Executable code uses checked i64; contracts use exact math.

use crate::check::{I64_MAX, I64_MIN};
use crate::syntax::*;
use std::collections::HashMap;
use std::fmt;

#[derive(Clone, Debug, PartialEq)]
pub enum Val {
    Int(i128),
    Bool(bool),
    Pair(Box<Val>, Box<Val>),
}

impl fmt::Display for Val {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Val::Int(n) => write!(f, "{n}"),
            Val::Bool(b) => write!(f, "{b}"),
            Val::Pair(a, b) => write!(f, "({a}, {b})"),
        }
    }
}

impl Val {
    pub fn json(&self) -> serde_json::Value {
        match self {
            Val::Int(n) => serde_json::json!(*n as i64),
            Val::Bool(b) => serde_json::json!(b),
            Val::Pair(a, b) => serde_json::json!([a.json(), b.json()]),
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum Fail {
    /// An executed operation left the i64 range (expression byte span).
    Overflow(usize, usize),
    /// A call broke the callee's `requires` clause `index`.
    Pre {
        at: usize,
        callee: String,
        index: usize,
    },
    /// Division or remainder by zero (expression byte span).
    DivZero(usize, usize),
    /// Execution reached a `todo`.
    Hole(usize),
    /// A contract's math got too big for this interpreter.
    SpecOverflow(usize),
}

pub type Env = HashMap<String, Val>;

#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    Code,
    Spec,
}

pub fn eval(p: &Program, e: &Expr, env: &Env, mode: Mode) -> Result<Val, Fail> {
    let int = |v: Val| match v {
        Val::Int(n) => n,
        _ => unreachable!("type checker guarantees an int"),
    };
    let boolean = |v: Val| match v {
        Val::Bool(b) => b,
        _ => unreachable!("type checker guarantees a bool"),
    };
    // ponytail: contracts use checked i128, not bignums; deep math in a contract fails loudly instead.
    let arith = |r: Option<i128>| -> Result<Val, Fail> {
        let n = r.ok_or(Fail::SpecOverflow(e.lo))?;
        if mode == Mode::Code && !(I64_MIN..=I64_MAX).contains(&n) {
            return Err(Fail::Overflow(e.lo, e.hi));
        }
        Ok(Val::Int(n))
    };
    Ok(match &e.kind {
        ExprKind::Int(n) => Val::Int(*n),
        ExprKind::Bool(b) => Val::Bool(*b),
        ExprKind::Var(n) => env[n].clone(),
        ExprKind::Result => env["result"].clone(),
        ExprKind::Hole => return Err(Fail::Hole(e.lo)),
        ExprKind::Call(name, args) => {
            let f = p.func(name).expect("checked");
            let mut callee = Env::new();
            for ((pn, _), a) in f.params.iter().zip(args) {
                callee.insert(pn.clone(), eval(p, a, env, mode)?);
            }
            for (i, r) in f.requires.iter().enumerate() {
                // A clause with no value (it divides by zero) isn't met either.
                let met = match eval(p, r, &callee, Mode::Spec) {
                    Err(Fail::DivZero(..)) => false,
                    v => boolean(v?),
                };
                if !met {
                    return Err(Fail::Pre {
                        at: e.lo,
                        callee: name.clone(),
                        index: i,
                    });
                }
            }
            eval(p, &f.body, &callee, Mode::Code)?
        }
        ExprKind::Unary(UnOp::Not, a) => Val::Bool(!boolean(eval(p, a, env, mode)?)),
        ExprKind::Unary(UnOp::Neg, a) => arith(int(eval(p, a, env, mode)?).checked_neg())?,
        ExprKind::Binary(op, a, b) => {
            let l = eval(p, a, env, mode)?;
            match op {
                BinOp::And => Val::Bool(boolean(l) && boolean(eval(p, b, env, mode)?)),
                BinOp::Or => Val::Bool(boolean(l) || boolean(eval(p, b, env, mode)?)),
                BinOp::Implies => Val::Bool(!boolean(l) || boolean(eval(p, b, env, mode)?)),
                BinOp::Eq => Val::Bool(l == eval(p, b, env, mode)?),
                BinOp::Ne => Val::Bool(l != eval(p, b, env, mode)?),
                _ => {
                    let (x, y) = (int(l), int(eval(p, b, env, mode)?));
                    match op {
                        BinOp::Add => arith(x.checked_add(y))?,
                        BinOp::Sub => arith(x.checked_sub(y))?,
                        BinOp::Mul => arith(x.checked_mul(y))?,
                        // i128 `/` and `%` truncate like Rust's i64 ones; `arith` range-checks the
                        // quotient (only i64::MIN / -1 leaves i64). `%` always fits.
                        BinOp::Div | BinOp::Rem if y == 0 => return Err(Fail::DivZero(e.lo, e.hi)),
                        BinOp::Div => arith(x.checked_div(y))?,
                        // Only MIN % -1 makes `checked_rem` fail; its exact remainder is 0.
                        BinOp::Rem => arith(Some(x.wrapping_rem(y)))?,
                        BinOp::Lt => Val::Bool(x < y),
                        BinOp::Le => Val::Bool(x <= y),
                        BinOp::Gt => Val::Bool(x > y),
                        BinOp::Ge => Val::Bool(x >= y),
                        _ => unreachable!(),
                    }
                }
            }
        }
        ExprKind::Pair(a, b) => Val::Pair(
            Box::new(eval(p, a, env, mode)?),
            Box::new(eval(p, b, env, mode)?),
        ),
        ExprKind::Field(a, i) => match eval(p, a, env, mode)? {
            Val::Pair(x, y) => {
                if *i == 0 {
                    *x
                } else {
                    *y
                }
            }
            _ => unreachable!(),
        },
        ExprKind::If(c, t, f) => {
            if boolean(eval(p, c, env, mode)?) {
                eval(p, t, env, mode)?
            } else {
                eval(p, f, env, mode)?
            }
        }
        ExprKind::Block(lets, body) => {
            let mut env = env.clone();
            for l in lets {
                let v = eval(p, &l.value, &env, mode)?;
                env.insert(l.name.clone(), v);
            }
            eval(p, body, &env, mode)?
        }
    })
}

/// Run a function on concrete inputs: check `requires`, then execute the body.
/// Returns `Ok(None)` when the inputs break the function's own `requires`.
pub fn run(p: &Program, f: &Func, args: &[Val]) -> Result<Option<Val>, Fail> {
    if !requires_hold(p, f, args)? {
        return Ok(None);
    }
    eval(p, &f.body, &params(f, args), Mode::Code).map(Some)
}

/// Do all of `f`'s `requires` hold for these inputs?
pub fn requires_hold(p: &Program, f: &Func, args: &[Val]) -> Result<bool, Fail> {
    let env = params(f, args);
    for r in &f.requires {
        if eval(p, r, &env, Mode::Spec)? != Val::Bool(true) {
            return Ok(false);
        }
    }
    Ok(true)
}

fn params(f: &Func, args: &[Val]) -> Env {
    f.params
        .iter()
        .map(|(n, _)| n.clone())
        .zip(args.iter().cloned())
        .collect()
}

/// Evaluate `ensures` clause `i` of `f` for the given inputs and result.
pub fn ensures_holds(
    p: &Program,
    f: &Func,
    args: &[Val],
    result: &Val,
    i: usize,
) -> Result<bool, Fail> {
    spec_holds(p, f, args, result, &f.ensures[i])
}

/// Evaluate a contract expression `e` of `f` for the given inputs and result.
pub fn spec_holds(
    p: &Program,
    f: &Func,
    args: &[Val],
    result: &Val,
    e: &Expr,
) -> Result<bool, Fail> {
    let mut env = params(f, args);
    env.insert("result".into(), result.clone());
    Ok(eval(p, e, &env, Mode::Spec)? == Val::Bool(true))
}
