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
use crate::{load, prove};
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
    // The problem with some groups of facts left out. Line by line: every `assert` but the
    // last (the claim) has a tag in `o.why`.
    let lines: Vec<&str> = o.smt.lines().collect();
    let asserts: Vec<usize> = (0..lines.len())
        .filter(|&i| lines[i].starts_with("(assert "))
        .collect();
    if asserts.len() != o.why.len() + 1 {
        eprintln!("internal error: facts and their origins are out of step in `{name}`");
        return 2;
    }
    let problem = |drop: &[Why]| -> String {
        let mut k = 0;
        let mut out = String::new();
        for (i, l) in lines.iter().enumerate() {
            if asserts.contains(&i) {
                k += 1;
                if k <= o.why.len() && drop.contains(&o.why[k - 1]) {
                    continue;
                }
            }
            out += l;
            out.push('\n');
        }
        out
    };
    if problem(&[]) != o.smt {
        eprintln!("internal error: can't rebuild `{name}` from its lines");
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
    let mut groups: Vec<Why> = vec![];
    for w in &o.why {
        if *w != Why::Def && !groups.contains(w) {
            groups.push(*w);
        }
    }
    let (mut dropped, mut needed, mut unsettled) = (vec![], vec![], vec![]);
    for g in groups {
        let mut d = dropped.clone();
        d.push(g);
        let reduced = problem(&d);
        match prove::prove(&tools, &reduced) {
            prove::Outcome::Proven { .. } => dropped = d,
            // Needed only if our own evaluator confirms the model of the reduced problem.
            prove::Outcome::Sat(m)
                if prove::model_satisfies(&reduced, &prove::restrict(&m, &reduced)) =>
            {
                needed.push(g)
            }
            _ => unsettled.push(g),
        }
    }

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
                i["name"].as_str().unwrap(),
                i["text"].as_str().unwrap()
            );
        }
    };
    let claim = &src[o.lo..o.hi];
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
        Why::ContractDivisor => (
            "contract_divisor",
            "earlier contract divisors".into(),
            "earlier divisors in the contract were nonzero (each is its own obligation)".into(),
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
