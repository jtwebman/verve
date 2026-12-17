//! `verve compare OLD NEW FUNC`: how a function's contract changed between two versions.
//! Every "no change" claim is a Carcara-checked proof; every example is replayed in the
//! interpreter against both contracts, so neither depends on the solver's word.

use crate::interp::{self, Fail, Val};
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
    let tools = prove::Tools::from_env(true);
    let Ok(mut reports) = compare_all(&tools, &old_p, &new_p, func) else {
        return 2;
    };
    if !as_json {
        reports.iter().for_each(print_text);
    }
    let ok = all_kept(&reports);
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

fn all_kept(reports: &[Value]) -> bool {
    reports
        .iter()
        .all(|r| r["verdict"] == "same" || r["verdict"] == "strengthened")
}

/// Compare reports for `func`, or for every function in OLD (see `cmd_compare`).
fn compare_all(
    tools: &prove::Tools,
    old_p: &Program,
    new_p: &Program,
    func: Option<&str>,
) -> Result<Vec<Value>, ()> {
    let names: Vec<&str> = match func {
        Some(f) => vec![f],
        None => old_p.funcs.iter().map(|f| f.name.as_str()).collect(),
    };
    let mut reports = vec![];
    for name in names {
        reports.push(match (old_p.func(name), new_p.func(name)) {
            (Some(old_f), Some(new_f)) => match vc::compare(old_f, new_p, new_f) {
                Ok(vcs) => compare_one(tools, old_p, old_f, new_p, new_f, &vcs),
                Err(e) if func.is_none() => {
                    json!({"function": name, "verdict": "weakened", "message": e})
                }
                Err(e) => {
                    eprintln!("can't compare `{name}`: {e}");
                    return Err(());
                }
            },
            (Some(_), None) if func.is_none() => {
                json!({"function": name, "verdict": "weakened", "message": "removed"})
            }
            _ => {
                eprintln!("`{name}` must exist in both files");
                return Err(());
            }
        });
    }
    Ok(reports)
}

/// `verve report OLD NEW`: the change report the AI turns into English for the human.
/// Contract changes (from compare), the new version's check (open obligations and how many
/// proofs were reused from the evidence store), callers of changed contracts, and old versus
/// new behavior on every example input compare found.
pub fn cmd_report(old_file: &str, new_file: &str, as_json: bool) -> i32 {
    let Ok((_, old_p)) = load(old_file) else {
        return 2;
    };
    let Ok((new_src, new_p)) = load(new_file) else {
        return 2;
    };
    let tools = prove::Tools::from_env(true);
    let Ok(contracts) = compare_all(&tools, &old_p, &new_p, None) else {
        return 2;
    };
    let added: Vec<&str> = new_p
        .funcs
        .iter()
        .filter(|f| old_p.func(&f.name).is_none())
        .map(|f| f.name.as_str())
        .collect();
    let checked = crate::check_program(&new_src, &new_p, &tools);
    let open: Vec<&Value> = checked
        .obligations
        .iter()
        .filter(|o| o["status"] != "proven")
        .collect();
    let proofs = checked
        .obligations
        .iter()
        .filter(|o| o["status"] == "proven")
        .count();
    let reused = checked
        .obligations
        .iter()
        .filter(|o| o["status"] == "proven" && o["cached"] == true)
        .count();
    // Callers in NEW of a function whose contract changed (or wasn't settled): their proofs
    // used the old one. Each entry carries the callee's verdict, so "unknown" is never
    // presented as a change.
    let changed: Vec<&str> = contracts
        .iter()
        .filter(|c| c["verdict"] != "same")
        .filter_map(|c| c["function"].as_str())
        .chain(added.iter().copied())
        .collect();
    let callers: Vec<Value> = new_p
        .funcs
        .iter()
        .filter_map(|f| {
            let mut calls: Vec<String> = vc::generate(&new_p, f)
                .callees
                .into_iter()
                .filter(|c| changed.contains(&c.as_str()))
                .collect();
            // Callees the old version used that no longer exist.
            if let Some(old_f) = old_p.func(&f.name) {
                calls.extend(
                    vc::generate(&old_p, old_f)
                        .callees
                        .into_iter()
                        .filter(|c| new_p.func(c).is_none()),
                );
            }
            let status = checked.func_status.iter().find(|(n, _)| *n == f.name)?;
            let verdicts: Vec<Value> = calls
                .iter()
                .map(|c| {
                    let v = if new_p.func(c).is_none() {
                        json!("removed")
                    } else {
                        contracts
                            .iter()
                            .find(|k| k["function"] == c.as_str())
                            .map_or(json!("added"), |k| k["verdict"].clone())
                    };
                    json!({"callee": c, "verdict": v})
                })
                .collect();
            (!calls.is_empty())
                .then(|| json!({"function": f.name, "calls": verdicts, "status": status.1}))
        })
        .collect();
    // Old versus new behavior on each example input: the AI can show these as a table.
    let mut behavior = vec![];
    for c in &contracts {
        let (Some(name), Some(old_f), Some(new_f)) = (
            c["function"].as_str(),
            c["function"].as_str().and_then(|n| old_p.func(n)),
            c["function"].as_str().and_then(|n| new_p.func(n)),
        ) else {
            continue;
        };
        let types = |f: &Func| {
            (
                f.params.iter().map(|(_, t)| t.clone()).collect::<Vec<_>>(),
                f.ret.clone(),
            )
        };
        if types(old_f) != types(new_f) {
            continue; // can't run one version's inputs on the other
        }
        let mut examples: Vec<&Value> = vec![];
        for key in ["newly_allowed_inputs", "newly_rejected_inputs"] {
            examples.extend(c[key].get("inputs"));
        }
        for key in ["old_guarantees", "new_guarantees"] {
            for g in c[key].as_array().into_iter().flatten() {
                examples.extend(g.get("inputs"));
            }
        }
        // Counterexamples from checking NEW, too: a body regression under an unchanged
        // contract shows up here, not in the contract comparison.
        examples.extend(
            checked
                .obligations
                .iter()
                .filter(|o| o["function"] == name)
                .filter_map(|o| o.get("inputs")),
        );
        let mut seen = vec![];
        for inputs in examples {
            if seen.contains(&inputs) {
                continue;
            }
            seen.push(inputs);
            let Some(args) = new_f
                .params
                .iter()
                .map(|(n, t)| crate::json_val(&inputs[n], t))
                .collect::<Option<Vec<_>>>()
            else {
                continue;
            };
            let outcome = |p: &Program, f: &Func| match interp::run(p, f, &args) {
                Ok(Some(v)) => v.json(),
                Ok(None) => json!("not allowed"),
                Err(interp::Fail::Hole(_)) => json!("unfinished"),
                Err(interp::Fail::SpecOverflow(_)) => json!("beyond the interpreter's range"),
                Err(_) => json!("fails"),
            };
            behavior.push(json!({
                "function": name, "inputs": inputs,
                "old": outcome(&old_p, old_f), "new": outcome(&new_p, new_f),
            }));
        }
    }
    // Unfinished code (holes) isn't an obligation, so also require every function proven.
    let ok = all_kept(&contracts)
        && open.is_empty()
        && checked.func_status.iter().all(|(_, s)| s == "proven");
    let report = json!({
        "ok": ok,
        "contracts": contracts,
        "added_functions": added,
        "affected_callers": callers,
        "behavior": behavior,
        "check": {
            "functions": checked.func_status.iter().map(|(n, s)| json!({"name": n, "status": s})).collect::<Vec<_>>(),
            "open_obligations": open,
            "holes": checked.holes,
            "proofs": proofs,
            "reused_proofs": reused,
        },
    });
    if as_json {
        println!("{}", serde_json::to_string_pretty(&report).unwrap());
    } else {
        report["contracts"]
            .as_array()
            .unwrap()
            .iter()
            .for_each(print_text);
        for f in &added {
            println!("added: {f}");
        }
        for c in &callers {
            println!(
                "caller {} uses {}: {}",
                c["function"].as_str().unwrap(),
                c["calls"],
                c["status"].as_str().unwrap()
            );
        }
        for b in &behavior {
            println!(
                "{} {}: old {} new {}",
                b["function"].as_str().unwrap(),
                b["inputs"],
                b["old"],
                b["new"]
            );
        }
        for f in &checked.func_status {
            println!("fn {}: {}", f.0, f.1);
        }
        println!(
            "open obligations: {}  proofs: {proofs} ({reused} reused)",
            open.len()
        );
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
    // As the queries read contracts: a clause with no value (it divides by zero) is false, so
    // an input whose `requires` does that isn't accepted.
    let accepts = |p: &Program, f: &Func, args: &[Val]| match interp::requires_hold(p, f, args) {
        Ok(b) => Some(b),
        Err(Fail::DivZero(..)) => Some(false),
        Err(_) => None,
    };
    let both = |args: &[Val]| {
        accepts(old_p, old_f, args) == Some(true) && accepts(new_p, new_f, args) == Some(true)
    };
    let holds = |p: &Program, f: &Func, args: &[Val], r: &Val, i: usize| match interp::spec_holds(
        p,
        f,
        args,
        r,
        &f.ensures[i],
    ) {
        Ok(b) => Some(b),
        Err(Fail::DivZero(..)) => Some(false),
        Err(_) => None,
    };
    let all = |p: &Program, f: &Func, args: &[Val], r: &Val| {
        (0..f.ensures.len()).all(|i| holds(p, f, args, r, i) == Some(true))
    };

    // Inputs only the new version allows, then only the old one.
    let newly_allowed = answer(tools, &vcs.newly_allowed, new_f, false, |a, _| {
        accepts(new_p, new_f, a) == Some(true) && accepts(old_p, old_f, a) == Some(false)
    });
    let newly_rejected = answer(tools, &vcs.newly_rejected, new_f, false, |a, _| {
        accepts(old_p, old_f, a) == Some(true) && accepts(new_p, new_f, a) == Some(false)
    });
    // Old guarantees: kept if the new `ensures` imply them on inputs both allow.
    let old_clauses: Vec<(String, Answer)> = vcs
        .old_clauses
        .iter()
        .enumerate()
        .map(|(i, (name, smt))| {
            let a = answer(tools, smt, new_f, true, |a, r| {
                let r = r.unwrap();
                both(a) && all(new_p, new_f, a, r) && holds(old_p, old_f, a, r, i) == Some(false)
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
                both(a) && all(old_p, old_f, a, r) && holds(new_p, new_f, a, r, i) == Some(false)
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
