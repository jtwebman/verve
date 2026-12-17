//! `verve why FILE OBLIGATION`: which facts a proof needs.
//!
//! The obligation must be proven. Its facts are grouped by where they come from (`vc::Why`):
//! the parameter types, each `requires` clause, each callee `requires` and `ensures` clause at
//! each call, earlier arithmetic and earlier divisors. Definitions of fresh constants are
//! always kept: they can't contradict anything, so they are never a reason. In order, each
//! group is dropped if the problem without it still has a Carcara-checked proof. What is left
//! is enough (that last checked proof), and each group left is needed: without it the solver
//! finds a model of the reduced problem. Dropping facts only adds models, so that still holds
//! for the final set. A group whose drop got no answer is listed as unsettled, not needed.

use crate::syntax::{Func, Program};
use crate::vc::{self, Kind, Why};
use crate::{clean, load, prove};
use serde_json::{Value, json};

pub fn cmd_why(file: &str, name: &str, as_json: bool) -> i32 {
    let Ok((src, p)) = load(file) else {
        return 2;
    };
    let Some((f, o)) = p.funcs.iter().find_map(|f| {
        vc::generate(&p, f)
            .obligations
            .into_iter()
            .find(|o| o.name == name)
            .map(|o| (f, o))
    }) else {
        eprintln!("no obligation `{name}` (`verve check FILE` lists them)");
        return 2;
    };
    if matches!(o.kind, Kind::Vacuity | Kind::Premise(_)) {
        eprintln!(
            "`{name}` asks whether some input exists, not for a proof; `verve why` explains proofs"
        );
        return 2;
    }
    if !rebuildable(&o) {
        eprintln!("internal error: can't rebuild `{name}` from its facts");
        return 2;
    }

    let tools = prove::Tools::from_env(true);
    match prove::prove(&tools, &o.smt) {
        prove::Outcome::Proven { .. } => {}
        other => {
            eprintln!(
                "`{name}` isn't proven ({}), so there is no proof to explain; run `verve check`",
                word(&other)
            );
            return 1;
        }
    }
    let (needed, unsettled, dropped) = explain(&o.smt, &o.why, |smt| prove::prove(&tools, smt));

    let show = |ws: &[Why]| -> Vec<Value> {
        ws.iter()
            .map(|w| {
                let (kind, name, text) = describe(&src, &p, f, w);
                json!({"kind": kind, "name": name, "text": text})
            })
            .collect()
    };
    let out = json!({
        "obligation": name,
        "claim": &src[o.lo..o.hi],
        "needed": show(&needed),
        "unsettled": show(&unsettled),
        "not_needed": show(&dropped),
    });
    if as_json {
        println!("{}", serde_json::to_string_pretty(&out).unwrap());
        return 0;
    }
    let list = |v: &Value| {
        for i in v.as_array().unwrap() {
            println!(
                "  {}: {}",
                clean(i["name"].as_str().unwrap()),
                clean(i["text"].as_str().unwrap())
            );
        }
    };
    let claim = &crate::snippet(&src, o.lo, o.hi);
    if needed.is_empty() && unsettled.is_empty() {
        println!(
            "{name} `{claim}` is proven by the code alone, without any of these (checked proof):"
        );
        list(&out["not_needed"]);
        return 0;
    }
    if unsettled.is_empty() {
        println!("{name} `{claim}` is proven (checked proof) from these facts alone:");
    } else {
        println!(
            "{name} `{claim}` is proven (checked proof) from these facts and the \"maybe\" ones below:"
        );
    }
    list(&out["needed"]);
    if !needed.is_empty() {
        println!("Each one above is needed: without it there is a counterexample (confirmed).");
    }
    if !unsettled.is_empty() {
        println!("And maybe these (without one, the solver gave no confirmed answer):");
        list(&out["unsettled"]);
    }
    if !dropped.is_empty() {
        println!("Not needed by this proof:");
        list(&out["not_needed"]);
    }
    0
}

/// Every fact of `o` has its tag, and dropping none gives `o` back.
fn rebuildable(o: &vc::Obligation) -> bool {
    let asserts = o.smt.lines().filter(|l| l.starts_with("(assert ")).count();
    asserts == o.why.len() + 1 && without(&o.smt, &o.why, &[]) == o.smt
}

/// `verve guarantees FILE FUNC`: each `ensures` clause of FUNC with its status from the normal
/// check, and for a proven one the facts its proof rests on (found as `verve why` does).
pub fn cmd_guarantees(file: &str, func: &str, as_json: bool) -> i32 {
    let Ok((src, p)) = load(file) else {
        return 2;
    };
    let Some(f) = p.func(func) else {
        eprintln!("no function `{func}`");
        return 2;
    };
    let tools = prove::Tools::from_env(true);
    let r = crate::check_program(&src, &p, &tools);
    let status = r
        .func_status
        .iter()
        .find(|(n, _)| n == func)
        .map_or("unchecked".to_string(), |(_, s)| s.clone());
    let obligations = vc::generate(&p, f).obligations;
    let show = |ws: &[Why]| -> Vec<Value> {
        ws.iter()
            .map(|w| {
                let (kind, name, text) = describe(&src, &p, f, w);
                json!({"kind": kind, "name": name, "text": text})
            })
            .collect()
    };
    let mut out = vec![];
    for (i, e) in f.ensures.iter().enumerate() {
        let o = obligations.iter().find(|o| o.kind == Kind::Ensures(i));
        let checked = o.and_then(|o| {
            r.obligations
                .iter()
                .find(|d| d["obligation"] == json!(o.name))
        });
        let mut g = json!({
            "clause": f.ensures_name(i),
            "text": crate::snippet(&src, e.lo, e.hi),
            "status": checked.map_or(json!("unchecked"), |d| d["status"].clone()),
        });
        if let Some(d) = checked {
            for k in ["obligation", "inputs", "actual", "replayed", "message"] {
                if !d[k].is_null() {
                    g[k] = d[k].clone();
                }
            }
        }
        // The clause's own divisors and, for `A ==> B`, whether `A` can hold at all.
        let related: Vec<(&vc::Obligation, &Value)> = obligations
            .iter()
            .filter(|x| {
                x.kind == Kind::Premise(i)
                    || (x.kind == Kind::Divisor && x.lo >= e.lo && x.hi <= e.hi)
            })
            .filter_map(|x| {
                r.obligations
                    .iter()
                    .find(|d| d["obligation"] == json!(x.name))
                    .map(|d| (x, d))
            })
            .collect();
        let also: Vec<Value> = related
            .iter()
            .filter(|(_, d)| d["status"] != "proven")
            .map(|(_, d)| {
                let mut v = json!({"obligation": d["obligation"], "status": d["status"]});
                for k in ["inputs", "actual", "replayed", "message"] {
                    if !d[k].is_null() {
                        v[k] = d[k].clone();
                    }
                }
                v
            })
            .collect();
        // The clause is only as good as the worst of these; its status and evidence then
        // come from that one (`status_from` names it).
        for a in &also {
            let (now, other) = (
                g["status"].as_str().unwrap_or(""),
                a["status"].as_str().unwrap_or(""),
            );
            if crate::rank(other) > crate::rank(now) {
                let m = g.as_object_mut().unwrap();
                for k in ["inputs", "actual", "replayed", "message"] {
                    m.remove(k);
                }
                for k in ["status", "inputs", "actual", "replayed", "message"] {
                    if !a[k].is_null() {
                        m.insert(k.into(), a[k].clone());
                    }
                }
                m.insert("status_from".into(), a["obligation"].clone());
            }
        }
        if !also.is_empty() {
            g["also"] = json!(also);
        }
        // What it rests on: the facts each proof (the clause's and its divisors') needs.
        if let Some(o) = o
            && g["status"] == "proven"
        {
            let proofs = std::iter::once(o)
                .chain(related.iter().map(|(x, _)| *x))
                .filter(|x| x.kind != Kind::Premise(i));
            let (mut needed, mut maybe): (Vec<Value>, Vec<Value>) = (vec![], vec![]);
            let mut complete = true;
            for x in proofs {
                if !rebuildable(x) {
                    complete = false;
                    continue;
                }
                let (n, u, _) = explain(&x.smt, &x.why, |s| prove::prove(&tools, s));
                needed.extend(show(&n));
                maybe.extend(show(&u));
            }
            let mut seen = std::collections::HashSet::new();
            needed.retain(|v| seen.insert(v["name"].to_string()));
            maybe.retain(|v| seen.insert(v["name"].to_string()));
            if complete {
                g["rests_on"] = json!(needed);
                g["maybe"] = json!(maybe);
            }
        }
        out.push(g);
    }
    if as_json {
        let all = json!({"function": func, "status": status, "guarantees": out});
        println!("{}", serde_json::to_string_pretty(&all).unwrap());
        return 0;
    }
    if out.is_empty() {
        println!("`{func}` has no `ensures` clauses: it promises nothing beyond its type.");
        return 0;
    }
    println!("Guarantees of `{func}` (function: {status}):");
    for g in &out {
        let mut line = format!(
            "  {} `{}`: {}",
            g["clause"].as_str().unwrap(),
            g["text"].as_str().unwrap(),
            g["status"].as_str().unwrap_or("")
        );
        if !g["inputs"].is_null() {
            line += &format!("  inputs {}", g["inputs"]);
        }
        if let Some(m) = g["message"].as_str() {
            line += &format!("  {m}");
        }
        println!("{}", clean(&line));
        for a in g["also"].as_array().into_iter().flatten() {
            let mut line = format!(
                "    {}: {}",
                a["obligation"].as_str().unwrap_or(""),
                a["status"].as_str().unwrap_or("")
            );
            if !a["inputs"].is_null() {
                line += &format!("  inputs {}", a["inputs"]);
            }
            if let Some(m) = a["message"].as_str() {
                line += &format!("  {m}");
            }
            println!("{}", clean(&line));
        }
        let facts = |k: &str| g[k].as_array().cloned().unwrap_or_default();
        let (needed, maybe) = (facts("rests_on"), facts("maybe"));
        if g["rests_on"].is_array() && needed.is_empty() && maybe.is_empty() {
            println!("    rests on the code alone");
        }
        for (head, list) in [("rests on", &needed), ("and maybe", &maybe)] {
            if !list.is_empty() {
                println!("    {head}:");
            }
            for i in list {
                println!(
                    "      {}: {}",
                    clean(i["name"].as_str().unwrap()),
                    clean(i["text"].as_str().unwrap())
                );
            }
        }
    }
    0
}

/// `verve impact FILE FUNC CLAUSE`: which proofs, anywhere in the program, need one clause.
/// An `ensures` clause is a fact in callers' proofs (and in FUNC's own later contract
/// divisors); a `requires` clause in FUNC's own proofs and in callers' later proofs (a call
/// met it). The divisors inside the clause go with it. Each proven obligation that has the
/// clause as a fact is proven again without it: a checked proof means it doesn't need it, a
/// model our evaluator confirms means it does, anything else is unsettled.
pub fn cmd_impact(file: &str, func: &str, clause: &str, as_json: bool) -> i32 {
    let Ok((src, p)) = load(file) else {
        return 2;
    };
    let Some(id) = p.funcs.iter().position(|f| f.name == func) else {
        eprintln!("no function `{func}`");
        return 2;
    };
    let g = &p.funcs[id];
    let req = (0..g.requires.len()).find(|&i| g.requires_name(i) == clause);
    let ens = (0..g.ensures.len()).find(|&i| g.ensures_name(i) == clause);
    let (e, is_req, i) = match (req, ens) {
        (Some(i), _) => (&g.requires[i], true, i),
        (_, Some(i)) => (&g.ensures[i], false, i),
        _ => {
            eprintln!(
                "`{func}` has no clause `{clause}` (names look like `requires[0]` or `ensures.label`)"
            );
            return 2;
        }
    };
    let hit = |owner: &str, w: &Why| {
        // The clause itself, the divisors in it, and (for `requires`) callers' facts that a
        // call met it.
        if is_req {
            matches!(w, Why::CallPre(c, j, _) if *c == id && *j == i)
                || (owner == func
                    && (*w == Why::Requires(i) || *w == Why::ContractDivisor(false, i)))
        } else {
            matches!(w, Why::CallEnsures(c, j, _) if *c == id && *j == i)
                || (owner == func && (*w == Why::Ensures(i) || *w == Why::ContractDivisor(true, i)))
        }
    };
    let tools = prove::Tools::from_env(true);
    let (mut needed, mut not_needed, mut unsettled, mut not_proven) =
        (vec![], vec![], vec![], vec![]);
    for f in &p.funcs {
        for o in vc::generate(&p, f).obligations {
            if matches!(o.kind, Kind::Vacuity | Kind::Premise(_)) {
                continue;
            }
            let mut drop: Vec<Why> = vec![];
            for w in &o.why {
                if hit(&f.name, w) && !drop.contains(w) {
                    drop.push(*w);
                }
            }
            if drop.is_empty() {
                continue;
            }
            if !matches!(prove::prove(&tools, &o.smt), prove::Outcome::Proven { .. }) {
                not_proven.push(o.name);
                continue;
            }
            let reduced = without(&o.smt, &o.why, &drop);
            match settle(&reduced, prove::prove(&tools, &reduced)) {
                Some(false) => not_needed.push(o.name),
                Some(true) => needed.push(o.name),
                None => unsettled.push(o.name),
            }
        }
    }
    let text = &src[e.lo..e.hi];
    if as_json {
        let out = json!({
            "function": func, "clause": clause, "text": text,
            "needed_by": needed, "not_needed_by": not_needed,
            "unsettled": unsettled, "not_proven_now": not_proven,
        });
        println!("{}", serde_json::to_string_pretty(&out).unwrap());
        return 0;
    }
    if needed.is_empty() && not_needed.is_empty() && unsettled.is_empty() && not_proven.is_empty() {
        println!("No proof uses {func} {clause} `{text}`.");
        return 0;
    }
    println!("Proofs that use {func} {clause} `{text}`:");
    for (label, names) in [
        ("needs it (without it: confirmed counterexample)", &needed),
        ("doesn't need it (checked proof without it)", &not_needed),
        ("unsettled (no confirmed answer without it)", &unsettled),
        ("not proven now", &not_proven),
    ] {
        if !names.is_empty() {
            println!("  {label}:");
            for n in names {
                println!("    {n}");
            }
        }
    }
    0
}

/// `smt` without the facts whose tag is in `drop`. Every `assert` but the last (the claim) has
/// a tag in `tags`, in order.
fn without(smt: &str, tags: &[Why], drop: &[Why]) -> String {
    let mut k = 0;
    let mut out = String::new();
    for l in smt.lines() {
        if l.starts_with("(assert ") {
            k += 1;
            if k <= tags.len() && drop.contains(&tags[k - 1]) {
                continue;
            }
        }
        out += l;
        out.push('\n');
    }
    out
}

/// For a proven `smt`: (needed, unsettled, not needed) groups of facts. Each group is dropped
/// in turn if the problem without it still has a checked proof. A group is needed only if
/// the problem without it has a model that our own evaluator confirms; anything else (no
/// answer, an unsupported proof, a model that doesn't check out) leaves it unsettled.
fn explain(
    smt: &str,
    tags: &[Why],
    mut prove: impl FnMut(&str) -> prove::Outcome,
) -> (Vec<Why>, Vec<Why>, Vec<Why>) {
    let mut groups: Vec<Why> = vec![];
    for w in tags {
        if *w != Why::Def && !groups.contains(w) {
            groups.push(*w);
        }
    }
    let (mut dropped, mut needed, mut unsettled) = (vec![], vec![], vec![]);
    for g in groups {
        let mut d = dropped.clone();
        d.push(g);
        let reduced = without(smt, tags, &d);
        match settle(&reduced, prove(&reduced)) {
            Some(false) => dropped = d,
            Some(true) => needed.push(g),
            None => unsettled.push(g),
        }
    }
    (needed, unsettled, dropped)
}

/// Were the dropped facts needed, given the answer for the `reduced` problem? `Some(false)`:
/// it still has a checked proof. `Some(true)`: it has a model our own evaluator confirms.
/// `None`: anything else (no answer, an unsupported proof, a model that doesn't check out).
fn settle(reduced: &str, outcome: prove::Outcome) -> Option<bool> {
    match outcome {
        prove::Outcome::Proven { .. } => Some(false),
        prove::Outcome::Sat(m)
            if prove::model_satisfies(reduced, &prove::restrict(&m, reduced)) =>
        {
            Some(true)
        }
        _ => None,
    }
}

fn word(o: &prove::Outcome) -> String {
    match o {
        prove::Outcome::Proven { .. } => "proven".into(),
        prove::Outcome::Sat(_) => "the solver found a model; `verve check` replays it".into(),
        prove::Outcome::Unknown(m) | prove::Outcome::Unsupported(m) => m.clone(),
    }
}

/// (kind, name, text) for a group of facts.
fn describe(src: &str, p: &Program, f: &Func, w: &Why) -> (&'static str, String, String) {
    let call = |c: usize, nth: usize| {
        let c = &p.funcs[c].name;
        if nth > 1 {
            format!("call({c})#{nth}")
        } else {
            format!("call({c})")
        }
    };
    let callee = |c: usize| &p.funcs[c];
    match w {
        Why::Def => ("def", "definitions".into(), String::new()),
        Why::Params => (
            "params",
            "parameter types".into(),
            "every integer in the parameters is in the i64 range (from their types)".into(),
        ),
        Why::Requires(i) => (
            "requires",
            f.requires_name(*i),
            src[f.requires[*i].lo..f.requires[*i].hi].into(),
        ),
        Why::Arith => (
            "arith",
            "earlier arithmetic".into(),
            "earlier operations in the body stayed in i64 (each is its own obligation)".into(),
        ),
        Why::Divisor => (
            "divisor",
            "earlier divisors".into(),
            "earlier divisors in the body were nonzero (each is its own obligation)".into(),
        ),
        Why::ContractDivisor(ens, i) => (
            "contract_divisor",
            format!(
                "earlier divisors in {}",
                if *ens {
                    f.ensures_name(*i)
                } else {
                    f.requires_name(*i)
                }
            ),
            "were nonzero (each is its own obligation)".into(),
        ),
        Why::CallPre(c, i, nth) => (
            "call_requires",
            format!("{}.{}", call(*c, *nth), callee(*c).requires_name(*i)),
            format!(
                "{} held at this call (its own obligation; the callee's `ensures` count only when it does)",
                &src[callee(*c).requires[*i].lo..callee(*c).requires[*i].hi]
            ),
        ),
        Why::CallResult(c, nth) => (
            "call_result",
            format!("{} result", call(*c, *nth)),
            format!(
                "every integer in `{}`'s result is in the i64 range (from its type)",
                callee(*c).name
            ),
        ),
        Why::Ensures(i) => (
            "ensures",
            f.ensures_name(*i),
            format!(
                "{} had a value and held (an earlier clause)",
                &src[f.ensures[*i].lo..f.ensures[*i].hi]
            ),
        ),
        Why::CallEnsures(c, i, nth) => (
            "call_ensures",
            format!("{}.{}", call(*c, *nth), callee(*c).ensures_name(*i)),
            src[callee(*c).ensures[*i].lo..callee(*c).ensures[*i].hi].into(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prove::Outcome;
    use std::collections::HashMap;

    const SMT: &str = "(set-logic QF_LIA)\n(declare-const x Int)\n(assert (>= x 0))\n(assert (>= x 1))\n(assert (not (> x 0)))\n(check-sat)\n";
    const TAGS: [Why; 2] = [Why::Requires(0), Why::Requires(1)];

    /// A forged model (empty, or one that doesn't meet the reduced problem) and a solver with
    /// no answer leave a fact unsettled: never needed, never not needed.
    #[test]
    fn unconfirmed_answers_stay_unsettled() {
        assert_eq!(without(SMT, &TAGS, &[]), SMT);
        let forged = |smt: &str| {
            if smt == SMT {
                Outcome::Proven {
                    cached: true,
                    proof_bytes: 0,
                }
            } else {
                Outcome::Sat(HashMap::new())
            }
        };
        assert_eq!(explain(SMT, &TAGS, forged), (vec![], TAGS.to_vec(), vec![]));
        let wrong = |_: &str| Outcome::Sat(HashMap::from([("x".into(), "5".into())]));
        assert_eq!(explain(SMT, &TAGS, wrong), (vec![], TAGS.to_vec(), vec![]));
        let silent = |_: &str| Outcome::Unknown("timeout".into());
        assert_eq!(explain(SMT, &TAGS, silent), (vec![], TAGS.to_vec(), vec![]));
        // A real model of the reduced problem: x = 0 meets `x >= 0` and `not (x > 0)`.
        let real = |smt: &str| {
            if smt.contains("(assert (>= x 1))") {
                Outcome::Proven {
                    cached: true,
                    proof_bytes: 0,
                }
            } else {
                Outcome::Sat(HashMap::from([("x".into(), "0".into())]))
            }
        };
        assert_eq!(
            explain(SMT, &TAGS, real),
            (vec![Why::Requires(1)], vec![], vec![Why::Requires(0)])
        );
    }
}
