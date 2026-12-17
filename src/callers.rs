//! `verve callers FILE FUNC`: every call of FUNC, and whether each meets FUNC's `requires`.

use crate::context::calls_to;
use crate::syntax::line_col;
use crate::{check_program, load, prove, snippet};
use serde_json::{Value, json};

pub fn cmd_callers(file: &str, func: &str, as_json: bool) -> i32 {
    let Ok((src, p)) = load(file) else {
        return 2;
    };
    let Some(callee) = p.func(func) else {
        eprintln!("no function `{func}`");
        return 2;
    };
    let r = check_program(&src, &p, &prove::Tools::from_env(true));
    let mut sites = vec![];
    for g in &p.funcs {
        for (lo, hi) in calls_to(g, func) {
            let (l, c) = line_col(&src, lo);
            // This call's obligations: `{g}.call({func})[#n].requires...` at it.
            let at = format!("{}.call({func})", g.name);
            let here: Vec<&Value> = r
                .obligations
                .iter()
                .filter(|o| {
                    o["function"] == json!(g.name)
                        && o["line"] == json!(l)
                        && o["col"] == json!(c)
                        && o["obligation"].as_str().is_some_and(|n| {
                            n.strip_prefix(&at)
                                .is_some_and(|rest| rest.starts_with(['.', '#']))
                        })
                })
                .collect();
            // One entry for each of the callee's clauses, checked or not.
            let requires: Vec<Value> = (0..callee.requires.len())
                .map(|i| {
                    let clause = callee.requires_name(i);
                    let found = here.iter().find(|o| {
                        o["obligation"]
                            .as_str()
                            .is_some_and(|n| n.ends_with(&format!(".{clause}")))
                    });
                    let Some(o) = found else {
                        let why = if r.holes.iter().any(|h| h["function"] == json!(g.name)) {
                            format!("`{}` has a hole, so its calls aren't checked yet", g.name)
                        } else {
                            "no obligation was made for this call".to_string()
                        };
                        return json!({"clause": clause, "status": "unchecked", "message": why});
                    };
                    let mut v = json!({"clause": clause, "obligation": o["obligation"], "status": o["status"]});
                    for k in ["inputs", "actual", "replayed", "message"] {
                        if !o[k].is_null() {
                            v[k] = o[k].clone();
                        }
                    }
                    v
                })
                .collect();
            sites.push(json!({
                "caller": g.name, "line": l, "col": c,
                "call": snippet(&src, lo, hi), "requires": requires,
            }));
        }
    }
    if as_json {
        println!("{}", serde_json::to_string_pretty(&sites).unwrap());
        return 0;
    }
    if sites.is_empty() {
        println!("Nothing calls `{func}`.");
        return 0;
    }
    println!("Calls of `{func}` (each must meet its `requires`):");
    for s in &sites {
        println!(
            "  {} at {}:{}  {}",
            s["caller"].as_str().unwrap(),
            s["line"],
            s["col"],
            s["call"].as_str().unwrap()
        );
        let reqs = s["requires"].as_array().unwrap();
        if reqs.is_empty() {
            println!("    (`{func}` has no requires)");
        }
        for q in reqs {
            let mut line = format!(
                "    {:<11} {}",
                q["status"].as_str().unwrap_or(""),
                q["clause"].as_str().unwrap()
            );
            if !q["inputs"].is_null() {
                line += &format!("  inputs {}", q["inputs"]);
            }
            if let Some(m) = q["message"].as_str() {
                line += &format!("  {m}");
            }
            println!("{line}");
        }
    }
    0
}
