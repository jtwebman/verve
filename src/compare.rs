//! `verve compare OLD NEW FUNC`: how a function's contract changed between two versions.
//! Every "no change" claim is a Carcara-checked proof; every example is replayed in the
//! interpreter against both contracts, so neither depends on the solver's word.

use crate::interp::{self, Val};
use crate::syntax::{Func, Program};
use crate::{load, model_args, model_value, prove, vc};
use serde_json::{Value, json};
use std::collections::HashMap;

/// One comparison question's answer.
enum Answer {
    /// The property holds, with a checked proof.
    Proven,
    /// A replayed example breaks it: the inputs, and the result if the question is about one.
    Example(Vec<Val>, Option<Val>),
    /// No checked answer (timeout, unsupported proof, or an example that didn't replay).
    Unknown(String),
}

/// Compare one function (`func`), or, with no `func`, every function in OLD: then a function
/// that is missing from NEW or changed its types counts as weakened. Exit 0 only if nothing
/// was weakened and every answer is checked.
pub fn cmd_compare(old_file: &str, new_file: &str, func: Option<&str>, as_json: bool) -> i32 {
    let Ok((_, old_p)) = load(old_file) else {
        return 2;
    };
    let Ok((_, new_p)) = load(new_file) else {
        return 2;
    };
    let names: Vec<&str> = match func {
        Some(f) => vec![f],
        None => old_p.funcs.iter().map(|f| f.name.as_str()).collect(),
    };
    let tools = prove::Tools::from_env(true);
    let mut reports = vec![];
    for name in names {
        let report = match (old_p.func(name), new_p.func(name)) {
            (Some(old_f), Some(new_f)) => match vc::compare(old_f, &new_p, new_f) {
                Ok(vcs) => compare_one(&tools, &old_p, old_f, &new_p, new_f, &vcs),
                Err(e) if func.is_none() => {
                    json!({"function": name, "verdict": "weakened", "message": e})
                }
                Err(e) => {
                    eprintln!("can't compare `{name}`: {e}");
                    return 2;
                }
            },
            (Some(_), None) if func.is_none() => {
                json!({"function": name, "verdict": "weakened", "message": "removed"})
            }
            _ => {
                eprintln!("`{name}` must exist in both files");
                return 2;
            }
        };
        if !as_json {
            print_text(&report);
        }
        reports.push(report);
    }
    let ok = reports
        .iter()
        .all(|r| r["verdict"] == "same" || r["verdict"] == "strengthened");
    if as_json {
        let out = if func.is_some() {
            reports.pop().unwrap()
        } else {
            json!({"ok": ok, "functions": reports})
        };
        println!("{}", serde_json::to_string_pretty(&out).unwrap());
    }
    if ok { 0 } else { 1 }
}

fn compare_one(
    tools: &prove::Tools,
    old_p: &Program,
    old_f: &Func,
    new_p: &Program,
    new_f: &Func,
    vcs: &vc::CompareVcs,
) -> Value {
    let func = &new_f.name;
    let both = |args: &[Val]| {
        interp::requires_hold(old_p, old_f, args) == Ok(true)
            && interp::requires_hold(new_p, new_f, args) == Ok(true)
    };
    let holds = |p: &Program, f: &Func, args: &[Val], r: &Val, i: usize| {
        interp::spec_holds(p, f, args, r, &f.ensures[i])
    };
    let all = |p: &Program, f: &Func, args: &[Val], r: &Val| {
        (0..f.ensures.len()).all(|i| holds(p, f, args, r, i) == Ok(true))
    };

    // Inputs only the new version allows, then only the old one.
    let newly_allowed = answer(tools, &vcs.newly_allowed, new_f, false, |a, _| {
        interp::requires_hold(new_p, new_f, a) == Ok(true)
            && interp::requires_hold(old_p, old_f, a) == Ok(false)
    });
    let newly_rejected = answer(tools, &vcs.newly_rejected, new_f, false, |a, _| {
        interp::requires_hold(old_p, old_f, a) == Ok(true)
            && interp::requires_hold(new_p, new_f, a) == Ok(false)
    });
    // Old guarantees: kept if the new `ensures` imply them on inputs both allow.
    let old_clauses: Vec<(String, Answer)> = vcs
        .old_clauses
        .iter()
        .enumerate()
        .map(|(i, (name, smt))| {
            let a = answer(tools, smt, new_f, true, |a, r| {
                let r = r.unwrap();
                both(a) && all(new_p, new_f, a, r) && holds(old_p, old_f, a, r, i) == Ok(false)
            });
            (name.clone(), a)
        })
        .collect();
    // New clauses: a new guarantee unless the old `ensures` already imply it.
    let new_clauses: Vec<(String, Answer)> = vcs
        .new_clauses
        .iter()
        .enumerate()
        .map(|(i, (name, smt))| {
            let a = answer(tools, smt, new_f, true, |a, r| {
                let r = r.unwrap();
                both(a) && all(old_p, old_f, a, r) && holds(new_p, new_f, a, r, i) == Ok(false)
            });
            (name.clone(), a)
        })
        .collect();

    let unknown = [&newly_allowed, &newly_rejected]
        .into_iter()
        .chain(old_clauses.iter().chain(&new_clauses).map(|(_, a)| a))
        .any(|a| matches!(a, Answer::Unknown(_)));
    let narrower = matches!(newly_rejected, Answer::Example(..));
    let weaker = old_clauses
        .iter()
        .any(|(_, a)| matches!(a, Answer::Example(..)));
    let wider = matches!(newly_allowed, Answer::Example(..));
    let stronger = new_clauses
        .iter()
        .any(|(_, a)| matches!(a, Answer::Example(..)));
    let verdict = if unknown {
        "unknown"
    } else if narrower || weaker {
        "weakened" // a caller could lose something it relied on
    } else if wider || stronger {
        "strengthened"
    } else {
        "same"
    };

    let names: Vec<String> = new_f.params.iter().map(|(n, _)| n.clone()).collect();
    let show = |a: &Answer, holds_word: &str, broken_word: &str| -> Value {
        match a {
            Answer::Proven => json!({"status": holds_word, "proof": "checked"}),
            Answer::Example(args, r) => {
                let mut d = json!({
                    "status": broken_word,
                    "inputs": names.iter().cloned().zip(args.iter().map(Val::json)).collect::<serde_json::Map<_, _>>(),
                });
                if let Some(r) = r {
                    d["result"] = r.json();
                }
                d
            }
            Answer::Unknown(m) => json!({"status": "unknown", "message": m}),
        }
    };
    json!({
        "function": func,
        "verdict": verdict,
        "newly_allowed_inputs": show(&newly_allowed, "none", "some"),
        "newly_rejected_inputs": show(&newly_rejected, "none", "some"),
        "old_guarantees": old_clauses.iter().map(|(n, a)| { let mut d = show(a, "kept", "weakened"); d["clause"] = json!(n); d }).collect::<Vec<_>>(),
        "new_guarantees": new_clauses.iter().map(|(n, a)| { let mut d = show(a, "already_implied", "new"); d["clause"] = json!(n); d }).collect::<Vec<_>>(),
    })
}

/// Ask one question. Sat answers are kept only if `confirm` (the interpreter) agrees.
fn answer(
    tools: &prove::Tools,
    smt: &str,
    f: &Func,
    with_result: bool,
    confirm: impl Fn(&[Val], Option<&Val>) -> bool,
) -> Answer {
    match prove::prove(tools, smt) {
        prove::Outcome::Proven { .. } => Answer::Proven,
        prove::Outcome::Sat(model) => {
            let model: HashMap<String, String> = prove::restrict(&model, smt);
            let args = model_args(f, &model);
            let r = with_result.then(|| model_value(&f.ret, "result", &model));
            if crate::all_i64(&args)
                && r.as_ref()
                    .is_none_or(|r| crate::all_i64(std::slice::from_ref(r)))
                && confirm(&args, r.as_ref())
            {
                Answer::Example(args, r)
            } else {
                Answer::Unknown(
                    "solver's example didn't replay in the interpreter (possible verifier bug)"
                        .into(),
                )
            }
        }
        prove::Outcome::Unknown(m) | prove::Outcome::Unsupported(m) => Answer::Unknown(m),
    }
}

fn print_text(r: &Value) {
    let line = |label: &str, d: &Value| {
        let mut s = format!("{label}: {}", d["status"].as_str().unwrap_or("?"));
        if let Some(i) = d.get("inputs") {
            s += &format!("  e.g. inputs {i}");
        }
        if let Some(x) = d.get("result") {
            s += &format!(" result {x}");
        }
        if let Some(m) = d.get("message") {
            s += &format!("  ({})", m.as_str().unwrap_or(""));
        }
        println!("  {s}");
    };
    println!(
        "{}: {}",
        r["function"].as_str().unwrap(),
        r["verdict"].as_str().unwrap()
    );
    if let Some(m) = r.get("message") {
        println!("  {}", m.as_str().unwrap_or(""));
        return;
    }
    line("newly allowed inputs", &r["newly_allowed_inputs"]);
    line("newly rejected inputs", &r["newly_rejected_inputs"]);
    for d in r["old_guarantees"].as_array().unwrap() {
        line(&format!("old {}", d["clause"].as_str().unwrap()), d);
    }
    for d in r["new_guarantees"].as_array().unwrap() {
        line(&format!("new {}", d["clause"].as_str().unwrap()), d);
    }
}
