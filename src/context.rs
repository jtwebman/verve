//! `verve context FILE FUNC [--budget TOKENS]`: what an AI needs to work on one function,
//! within a token budget. Calls are modular, so a callee is shown by its contract only. Items
//! go in by priority until the budget is used; everything left out is listed by name, so the
//! AI can ask for it. The verifier always checks the whole program, whatever the AI read.

use crate::interp::{self, Fail};
use crate::syntax::{ExprKind, Func, Program};
use crate::{check_func, line_col, load, prove, vc};
use serde_json::{Value, json};

/// Rough token count: about four characters per token.
fn tokens(s: &str) -> usize {
    s.len().div_ceil(4)
}

/// The signature and contract only, exactly as the parser saw them: from `fn` to the last
/// token before the body. Nothing from the body, not even a comment.
fn contract(src: &str, f: &Func) -> String {
    src[f.lo..f.head_hi].to_string()
}

/// Call sites of `callee` in `f`, as source spans.
pub(crate) fn calls_to(f: &Func, callee: &str) -> Vec<(usize, usize)> {
    let mut out = vec![];
    crate::check::walk(&f.body, &mut |e| {
        if matches!(&e.kind, ExprKind::Call(n, _) if n == callee) {
            out.push((e.lo, e.hi));
        }
    });
    out
}

pub fn cmd_context(file: &str, func: &str, budget: usize, as_json: bool) -> i32 {
    let Ok((src, p)) = load(file) else {
        return 2;
    };
    let Some(f) = p.func(func) else {
        eprintln!("no function `{func}`");
        return 2;
    };
    let items = gather(&src, &p, f);
    // Measured on the plain-text output itself, footer and left-out lines included. Items go
    // in, in order, while the whole output stays within the budget; each check renders the
    // output as it would be if nothing later fit, so the last accepted rendering is the final
    // one. The function's own contract always goes in (without it there is nothing to work
    // on); then `over_budget` says so.
    // An item stays if the output with it fits, or is no longer than without it (a short
    // item can cost less than its left-out line).
    // The output's size for a choice of items: the shorter of its two renderings (left-out
    // items one per line, or one line of counts).
    let size = |keep: &[bool]| {
        let (long, short) = (
            render(&items, keep, budget, false),
            render(&items, keep, budget, true),
        );
        long.len().min(short.len())
    };
    let fits = |keep: &[bool]| size(keep).div_ceil(4) <= budget;
    let mut keep = vec![true; items.len()];
    if !fits(&keep) {
        // Greedy in priority order: an item stays if the output with it fits, or is no longer
        // than without it.
        keep = vec![false; items.len()];
        keep[0] = true;
        for i in 1..items.len() {
            let without = size(&keep);
            keep[i] = true;
            keep[i] = fits(&keep) || size(&keep) <= without;
        }
        // Then add back anything that now fits or shortens the output, until nothing changes
        // (keeping a last item can remove the left-out line altogether).
        let mut changed = true;
        while changed {
            changed = false;
            for i in 1..items.len() {
                if !keep[i] {
                    let before = size(&keep);
                    keep[i] = true;
                    if fits(&keep) || size(&keep) < before {
                        changed = true;
                    } else {
                        keep[i] = false;
                    }
                }
            }
        }
    }
    // Left-out items one per line if that fits, else one line of counts if that's shorter.
    let mut text = render(&items, &keep, budget, false);
    let short = render(&items, &keep, budget, true);
    if tokens(&text) > budget && short.len() < text.len() {
        text = short;
    }
    if tokens(&text) > budget {
        text += "// over budget: the contract and this list alone don't fit\n";
    }
    let used = tokens(&text);
    if as_json {
        let pick = |want: bool| -> Vec<Value> {
            items
                .iter()
                .zip(&keep)
                .filter(|(_, k)| **k == want)
                .map(|((kind, name, text), _)| {
                    if want {
                        json!({"kind": kind, "name": name, "text": text})
                    } else {
                        json!({"kind": kind, "name": name, "tokens": tokens(text)})
                    }
                })
                .collect()
        };
        let out = json!({"function": func, "budget": budget, "tokens": used,
                         "over_budget": used > budget, "items": pick(true), "left_out": pick(false)});
        println!("{}", serde_json::to_string_pretty(&out).unwrap());
    } else {
        print!("{text}");
    }
    0
}

type Item = (&'static str, String, String);

/// An obligation's `actual`, but never text from another function's body: a run that fails
/// inside a callee is shown as just that.
fn own_actual(p: &Program, f: &Func, actual: &Value, inputs: &Value) -> Value {
    if !actual.is_string() {
        return actual.clone(); // a result value
    }
    let args: Option<Vec<_>> = f
        .params
        .iter()
        .map(|(n, t)| crate::json_val(&inputs[n], t))
        .collect();
    let at = match args.map(|a| interp::run(p, f, &a)) {
        Some(Err(fail)) => match fail {
            Fail::Overflow(lo, _) | Fail::DivZero(lo, _) => lo,
            Fail::Pre { at, .. } => at,
            Fail::Hole(lo) | Fail::SpecOverflow(lo) => lo,
        },
        _ => return json!("fails (no details)"),
    };
    if (f.lo..f.body.hi).contains(&at) {
        return actual.clone();
    }
    let owner = p.funcs.iter().find(|g| (g.lo..g.body.hi).contains(&at));
    json!(format!(
        "fails inside `{}`",
        owner.map_or("?", |g| g.name.as_str())
    ))
}

/// The plain-text output: kept items in full, the rest as one line each, then a footer
/// (written with the budget's width, so measuring it never undercounts).
fn render(items: &[Item], keep: &[bool], budget: usize, short: bool) -> String {
    let mut out = String::new();
    for ((kind, name, text), _) in items.iter().zip(keep).filter(|(_, k)| **k) {
        out += &format!("// {kind} {name}\n{text}\n\n");
    }
    let left: Vec<&Item> = items
        .iter()
        .zip(keep)
        .filter(|(_, k)| !**k)
        .map(|(i, _)| i)
        .collect();
    if short && !left.is_empty() {
        let mut counts: Vec<(&str, usize)> = vec![];
        for (kind, _, _) in &left {
            match counts.iter_mut().find(|(k, _)| k == kind) {
                Some(c) => c.1 += 1,
                None => counts.push((kind, 1)),
            }
        }
        let list: Vec<String> = counts.iter().map(|(k, n)| format!("{n} {k}")).collect();
        out += &format!("// left out: {} (use --json for names)\n", list.join(", "));
    } else {
        for (kind, name, text) in left {
            out += &format!("// left out: {kind} {name} (~{} tokens)\n", tokens(text));
        }
    }
    out + &format!("// budget {budget}\n")
}

/// Everything relevant to `f`, most important first: (kind, name, text).
fn gather(src: &str, p: &Program, f: &Func) -> Vec<Item> {
    let mut items = vec![("contract", f.name.clone(), contract(src, f))];
    items.push((
        "body",
        f.name.clone(),
        src[f.body.lo..f.body.hi].trim().to_string(),
    ));
    let vcs = vc::generate(p, f);
    // Open obligations (from the evidence store when it has them; the solver otherwise).
    if vcs.holes.is_empty() {
        let mut obls: Vec<Value> = vec![];
        let tools = prove::Tools::from_env(true);
        check_func(src, p, f, &vcs, &tools, &mut obls);
        for o in obls.iter().filter(|o| o["status"] != "proven") {
            let mut line = format!(
                "{} {}: {}",
                o["status"].as_str().unwrap_or("?"),
                o["obligation"].as_str().unwrap_or("?"),
                o["expression"].as_str().unwrap_or("")
            );
            if let Some(i) = o.get("inputs") {
                line += &format!(" inputs {i}");
            }
            if let Some(a) = o.get("actual") {
                line += &format!(" actual {}", own_actual(p, f, a, &o["inputs"]));
            }
            if o["replayed"] == false {
                line += " replayed: false";
            }
            if let Some(m) = o.get("message").and_then(|m| m.as_str()) {
                line += &format!(" ({m})");
            }
            for k in ["conflict", "conflict_unknown"] {
                if let Some(c) = o.get(k) {
                    line += &format!(" {k} {c}");
                }
            }
            items.push(("open", o["obligation"].as_str().unwrap_or("?").into(), line));
        }
    } else {
        for h in &vcs.holes {
            let (l, c) = line_col(src, h.lo);
            items.push((
                "hole",
                format!("{}:{l}:{c}", f.name),
                format!("todo at {l}:{c}"),
            ));
        }
    }
    // What it calls: contracts only (calls are modular).
    for c in &vcs.callees {
        if let Some(g) = p.func(c) {
            items.push(("callee", c.clone(), contract(src, g)));
        }
    }
    // Who calls it: their call sites, which must meet this function's `requires`.
    for g in &p.funcs {
        for (lo, hi) in calls_to(g, &f.name) {
            let (l, c) = line_col(src, lo);
            items.push((
                "caller",
                format!("{}:{l}:{c}", g.name),
                format!("in {}: {}", g.name, &src[lo..hi]),
            ));
        }
    }
    items
}
