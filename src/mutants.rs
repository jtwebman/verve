//! `verve mutants FILE FUNC`: test the contract by breaking the code. Each mutant changes one
//! spot in the body (a comparison, a constant, an operator, a branch). A mutant the contract
//! still proves is a hint that a rule is missing (or that the change didn't matter).

use crate::check::{I64_MAX, I64_MIN};
use crate::syntax::{BinOp, Expr, ExprKind, Func, UnOp};
use crate::{check_func, check_program, line_col, load, prove, snippet, vc};
use serde_json::json;

/// Calls `emit` with each one-spot change of `e` (new expression, what changed, span of the
/// changed spot), one at a time, so only one mutated copy exists at once.
type Emit<'a> = dyn FnMut(Expr, String, usize, usize) + 'a;

fn mutate(e: &Expr, emit: &mut Emit) {
    let with = |kind: ExprKind| Expr { kind, ..e.clone() };
    let (lo, hi) = (e.lo, e.hi);
    // Changes at this node.
    match &e.kind {
        ExprKind::Int(n) => {
            // Only values a literal can have: every int type is i64 underneath.
            for m in [n + 1, n - 1]
                .into_iter()
                .filter(|m| (I64_MIN..=I64_MAX).contains(m))
            {
                emit(with(ExprKind::Int(m)), format!("{n} -> {m}"), lo, hi);
            }
        }
        ExprKind::Bool(b) => emit(with(ExprKind::Bool(!b)), format!("{b} -> {}", !b), lo, hi),
        ExprKind::Binary(op, l, r) => {
            let swaps: &[BinOp] = match op {
                BinOp::Lt => &[BinOp::Le, BinOp::Gt],
                BinOp::Le => &[BinOp::Lt, BinOp::Ge],
                BinOp::Gt => &[BinOp::Ge, BinOp::Lt],
                BinOp::Ge => &[BinOp::Gt, BinOp::Le],
                BinOp::Eq => &[BinOp::Ne],
                BinOp::Ne => &[BinOp::Eq],
                BinOp::Add => &[BinOp::Sub],
                BinOp::Sub => &[BinOp::Add],
                BinOp::Mul => &[BinOp::Add],
                BinOp::And => &[BinOp::Or],
                BinOp::Or => &[BinOp::And],
                BinOp::Div | BinOp::Rem | BinOp::Implies => &[],
            };
            for s in swaps {
                let what = format!("{} -> {}", op_text(*op), op_text(*s));
                emit(
                    with(ExprKind::Binary(*s, l.clone(), r.clone())),
                    what,
                    lo,
                    hi,
                );
            }
            // Drop one side of `+`/`-` (`a - b` -> `a`): a missed update.
            if matches!(op, BinOp::Add | BinOp::Sub) {
                emit(
                    (**l).clone(),
                    format!("drop `{} ...`", op_text(*op)),
                    lo,
                    hi,
                );
            }
        }
        ExprKind::Unary(UnOp::Not, x) => emit((**x).clone(), "drop `!`".into(), lo, hi),
        ExprKind::If(c, t, f) => {
            let swapped = with(ExprKind::If(c.clone(), f.clone(), t.clone()));
            emit(swapped, "swap the branches".into(), lo, hi);
        }
        _ => {}
    }
    // Changes inside a child, with this node rebuilt around each one.
    let mut inside = |child: &Expr, put: &dyn Fn(Expr) -> ExprKind| {
        mutate(child, &mut |m, what, lo, hi| {
            emit(with(put(m)), what, lo, hi)
        });
    };
    match &e.kind {
        ExprKind::Call(name, args) => {
            for (i, a) in args.iter().enumerate() {
                inside(a, &|m| {
                    let mut args = args.clone();
                    args[i] = m;
                    ExprKind::Call(name.clone(), args)
                });
            }
        }
        ExprKind::Unary(op, x) => inside(x, &|m| ExprKind::Unary(*op, Box::new(m))),
        ExprKind::Binary(op, l, r) => {
            inside(l, &|m| ExprKind::Binary(*op, Box::new(m), r.clone()));
            inside(r, &|m| ExprKind::Binary(*op, l.clone(), Box::new(m)));
        }
        ExprKind::Pair(a, b) => {
            inside(a, &|m| ExprKind::Pair(Box::new(m), b.clone()));
            inside(b, &|m| ExprKind::Pair(a.clone(), Box::new(m)));
        }
        ExprKind::Field(x, i) => inside(x, &|m| ExprKind::Field(Box::new(m), *i)),
        ExprKind::If(c, t, f) => {
            inside(c, &|m| ExprKind::If(Box::new(m), t.clone(), f.clone()));
            inside(t, &|m| ExprKind::If(c.clone(), Box::new(m), f.clone()));
            inside(f, &|m| ExprKind::If(c.clone(), t.clone(), Box::new(m)));
        }
        ExprKind::Block(lets, body) => {
            for (i, l) in lets.iter().enumerate() {
                inside(&l.value, &|m| {
                    let mut lets = lets.clone();
                    lets[i].value = m;
                    ExprKind::Block(lets, body.clone())
                });
            }
            inside(body, &|m| ExprKind::Block(lets.clone(), Box::new(m)));
        }
        _ => {}
    }
}

/// The obligations that killed a mutant: only statuses the verifier stands behind, never an
/// `unknown` or `unsupported` one that happened to sit beside them.
fn killers(obligations: &[serde_json::Value]) -> Vec<String> {
    obligations
        .iter()
        .filter(|o| {
            matches!(
                o["status"].as_str(),
                Some("disproven" | "inconsistent" | "vacuous")
            )
        })
        .filter_map(|o| o["obligation"].as_str().map(String::from))
        .collect()
}

fn op_text(op: BinOp) -> &'static str {
    match op {
        BinOp::Add => "+",
        BinOp::Sub => "-",
        BinOp::Mul => "*",
        BinOp::Div => "/",
        BinOp::Rem => "%",
        BinOp::Eq => "==",
        BinOp::Ne => "!=",
        BinOp::Lt => "<",
        BinOp::Le => "<=",
        BinOp::Gt => ">",
        BinOp::Ge => ">=",
        BinOp::And => "&&",
        BinOp::Or => "||",
        BinOp::Implies => "==>",
    }
}

pub fn cmd_mutants(file: &str, func: &str, as_json: bool) -> i32 {
    let Ok((src, p)) = load(file) else {
        return 2;
    };
    let Some(f) = p.func(func) else {
        eprintln!("no function `{func}`");
        return 2;
    };
    let tools = prove::Tools::from_env(true);
    // The whole program, so a function resting on an unproven callee (`conditional`) doesn't
    // count: its mutants could survive only through that callee's broken promise.
    let whole = check_program(&src, &p, &tools);
    if !whole
        .func_status
        .iter()
        .any(|(n, s)| n == func && s == "proven")
    {
        eprintln!("`{func}` must be proven before its mutants mean anything");
        return 2;
    }
    let mut results = vec![];
    mutate(&f.body, &mut |body, what, lo, hi| {
        let m = Func { body, ..f.clone() };
        let mut obls = vec![];
        let status = check_func(&src, &p, &m, &vc::generate(&p, &m), &tools, &mut obls);
        // Killed only by a checked result: a replayed counterexample (or another failure the
        // verifier stands behind). Proven means the contract let the change through.
        let outcome = match status {
            "proven" => "survived",
            "disproven" | "inconsistent" | "vacuous" => "killed",
            _ => "unknown",
        };
        let by = killers(&obls);
        let (l, c) = line_col(&src, lo);
        results.push(json!({
            "line": l, "col": c, "at": snippet(&src, lo, hi), "change": what,
            "outcome": outcome, "by": by,
        }));
    });
    let survivors = results.iter().filter(|r| r["outcome"] != "killed").count();
    if as_json {
        let out = json!({"function": func, "mutants": results.len(), "not_killed": survivors, "results": results});
        println!("{}", serde_json::to_string_pretty(&out).unwrap());
    } else {
        for r in results.iter().filter(|r| r["outcome"] != "killed") {
            println!(
                "{:<9} {}:{}  {}  ({})",
                r["outcome"].as_str().unwrap(),
                r["line"],
                r["col"],
                r["change"].as_str().unwrap(),
                r["at"].as_str().unwrap()
            );
        }
        println!("{func}: {} mutants, {survivors} not killed", results.len());
    }
    if survivors == 0 { 0 } else { 1 }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn only_checked_failures_kill() {
        let obls = [
            json!({"obligation": "f.ensures.e0", "status": "disproven"}),
            json!({"obligation": "f.ensures.e1", "status": "unknown"}),
            json!({"obligation": "f.range[0]", "status": "unsupported"}),
            json!({"obligation": "f.ensures.e2", "status": "proven"}),
            json!({"obligation": "f.consistency", "status": "inconsistent"}),
        ];
        assert_eq!(super::killers(&obls), ["f.ensures.e0", "f.consistency"]);
    }
}
