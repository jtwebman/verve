//! `verve examples FILE FUNC`: edge-case examples for a human to check.
//!
//! The solver proposes inputs on and next to every edge (see `vc::edges`): each comparison
//! over the parameters exactly on its edge or one off, and each integer parameter at an
//! extreme. Nothing it says is trusted: an input is shown only if the interpreter says it meets
//! `requires`, and its result is the interpreter's.

use crate::check::{I64_MAX, I64_MIN};
use crate::interp::{self, Mode, Val};
use crate::syntax::{Func, Program};
use crate::vc::{self, Edge, EdgeProblem, Root, Step};
use crate::{all_i64, describe_fail, load, model_args, prove, snippet};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

/// Readable examples first: every integer parameter within this distance of zero.
const SMALL: i128 = 100_000;

pub fn cmd_examples(file: &str, func: &str, as_json: bool) -> i32 {
    let Ok((src, p)) = load(file) else {
        return 2;
    };
    let Some(f) = p.func(func) else {
        eprintln!("no function `{func}`");
        return 2;
    };
    let tools = prove::Tools::from_env(true);
    // (inputs, why each is an edge), in the order first found.
    let mut found: Vec<(Vec<Val>, Vec<String>)> = vec![];
    let mut done: HashSet<Edge> = HashSet::new();
    // The same problem can come from different comparisons: solve it once, keeping only the
    // inputs read from its model.
    let mut solved: HashMap<(String, bool), Option<Vec<Val>>> = HashMap::new();
    let edges = vc::edges(&p, f, SMALL);
    for ep in &edges.problems {
        // The unlimited try is only for edges the small one missed.
        if !ep.small && done.contains(&ep.edge) {
            continue;
        }
        let args = solved
            .entry((ep.want.clone(), ep.small))
            .or_insert_with(|| {
                let smt = edges.smt(ep);
                prove::model(&tools, &smt).map(|m| model_args(f, &prove::restrict(&m, &smt)))
            });
        let Some(args) = args.clone() else {
            continue;
        };
        if !all_i64(&args)
            || interp::requires_hold(&p, f, &args) != Ok(true)
            || !confirmed(&p, f, &args, ep)
        {
            continue;
        }
        let edge = ep.edge.clone();
        done.insert(edge.clone());
        let label = match &edge {
            Edge::Cmp { lo, hi, diff } => format!(
                "{} `{}`",
                match diff {
                    0 => "on the edge of",
                    -1 => "one below the edge of",
                    _ => "one above the edge of",
                },
                snippet(&src, *lo, *hi)
            ),
            Edge::Param(n, v) => format!(
                "{n} = {}",
                match *v {
                    I64_MIN => "i64 minimum".into(),
                    I64_MAX => "i64 maximum".into(),
                    v => v.to_string(),
                }
            ),
        };
        match found.iter_mut().find(|(a, _)| *a == args) {
            Some((_, labels)) => labels.push(label),
            None => found.push((args, vec![label])),
        }
    }

    let rows: Vec<Value> = found
        .iter()
        .map(|(args, labels)| {
            let inputs: serde_json::Map<String, Value> = f
                .params
                .iter()
                .zip(args)
                .map(|((n, _), v)| (n.clone(), v.json()))
                .collect();
            let result = match interp::run(&p, f, args) {
                Ok(Some(v)) => v.json(),
                Ok(None) => json!("not allowed"),
                Err(e) => json!(describe_fail(&src, &p, &e)),
            };
            json!({"inputs": inputs, "result": result, "edges": labels})
        })
        .collect();
    if as_json {
        println!("{}", serde_json::to_string_pretty(&rows).unwrap());
        return 0;
    }
    if rows.is_empty() {
        println!(
            "No examples found for `{func}` (is the solver on, and can any input meet `requires`?)."
        );
        return 0;
    }
    println!("Examples for `{func}` (inputs meet `requires`; results from the interpreter):");
    for (r, (args, _)) in rows.iter().zip(&found) {
        let call = args
            .iter()
            .map(|v| v.json().to_string())
            .collect::<Vec<_>>()
            .join(", ");
        let edges: Vec<&str> = r["edges"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e.as_str().unwrap())
            .collect();
        println!("  {func}({call}) = {}    {}", r["result"], edges.join("; "));
    }
    0
}

/// Does the interpreter agree that `args` sit on this edge? A parameter has the value. A
/// comparison runs (in order: each guard on its way has the value it must, each earlier operand
/// and `let` has a value; for `ensures`, the body returned) and its left side minus its right
/// side is the claimed difference.
fn confirmed(p: &Program, f: &Func, args: &[Val], ep: &EdgeProblem) -> bool {
    let mut env: interp::Env = f
        .params
        .iter()
        .map(|(n, _)| n.clone())
        .zip(args.iter().cloned())
        .collect();
    match (&ep.edge, &ep.cmp) {
        (Edge::Param(n, v), _) => f
            .params
            .iter()
            .position(|(m, _)| m == n)
            .is_some_and(|i| args[i] == Val::Int(*v)),
        (Edge::Cmp { diff, .. }, Some(cmp)) => {
            let (a, b, root) = (cmp.a, cmp.b, &cmp.root);
            if *root == Root::Ensures {
                match interp::run(p, f, args) {
                    Ok(Some(r)) => {
                        env.insert("result".into(), r);
                    }
                    _ => return false,
                }
            }
            let mode = if *root == Root::Body {
                Mode::Code
            } else {
                Mode::Spec
            };
            for step in vc::steps(cmp.path.as_ref()) {
                match step {
                    Step::Guard(c, v) => {
                        if interp::eval(p, c, &env, mode) != Ok(Val::Bool(*v)) {
                            return false;
                        }
                    }
                    Step::Ran(x) => {
                        if interp::eval(p, x, &env, mode).is_err() {
                            return false;
                        }
                    }
                    Step::Let(n, x) => match interp::eval(p, x, &env, mode) {
                        Ok(v) => {
                            env.insert(n.to_string(), v);
                        }
                        Err(_) => return false,
                    },
                }
            }
            matches!(
                (interp::eval(p, a, &env, mode), interp::eval(p, b, &env, mode)),
                (Ok(Val::Int(x)), Ok(Val::Int(y))) if x.checked_sub(y) == Some(*diff)
            )
        }
        _ => false,
    }
}
