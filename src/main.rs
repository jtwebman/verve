mod callers;
mod check;
mod compare;
mod context;
mod examples;
mod interp;
mod mutants;
mod prove;
mod sortfix;
mod syntax;
mod vc;
mod why;

use interp::{Fail, Val};
use serde_json::{Value, json};
use syntax::{ExprKind, Func, Program, Ty, line_col};
use vc::Kind;

const USAGE: &str = "usage:
  verve check FILE [--json] [--partial] [--no-solver]   prove every function
  verve run FILE FUNC ARGS...                           run a function on the interpreter
  verve holes FILE [--json]                             list unfinished `todo`s
  verve obligations FILE FUNC                           list a function's proof obligations
  verve compare OLD NEW [FUNC] [--json]                 how contracts changed; without FUNC, all of OLD's
  verve report OLD NEW [--json]                         change report: contracts, callers, behavior, proofs
  verve context FILE FUNC [--budget=N] [--json]         what to read to work on FUNC, within N tokens
  verve why FILE OBLIGATION [--json]                    which facts a proven obligation needs
  verve impact FILE FUNC CLAUSE [--json]                which proofs need one of FUNC's clauses
  verve examples FILE FUNC [--json]                     edge-case examples to show the human
  verve callers FILE FUNC [--json]                      every call of FUNC and whether it meets requires
  verve guarantees FILE FUNC [--json]                   FUNC's ensures clauses and what each rests on
  verve mutants FILE FUNC [--json]                      break FUNC's code; list changes its contract misses
  verve learn [TOPIC]                                   print the language card";

const CARD: &str = include_str!("../docs/card.md");

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flag = |f: &str| args.iter().any(|a| a == f);
    // `--name=value` options.
    let value = |k: &str| {
        args.iter()
            .find_map(|a| a.strip_prefix(k).and_then(|v| v.strip_prefix('=')))
    };
    let pos: Vec<&str> = args
        .iter()
        .filter(|a| !a.starts_with("--"))
        .map(String::as_str)
        .collect();
    let code = match pos.as_slice() {
        ["check", file] => cmd_check(
            file,
            flag("--json"),
            flag("--partial"),
            !flag("--no-solver"),
        ),
        ["run", file, func, rest @ ..] => cmd_run(file, func, rest),
        ["holes", file] => cmd_holes(file, flag("--json")),
        ["obligations", file, func] => cmd_obligations(file, func),
        ["context", file, func] => match value("--budget").map(str::parse::<usize>) {
            None => context::cmd_context(file, func, 4000, flag("--json")),
            Some(Ok(budget)) => context::cmd_context(file, func, budget, flag("--json")),
            Some(Err(_)) => {
                eprintln!("--budget=N needs a whole number of tokens");
                2
            }
        },
        ["mutants", file, func] => mutants::cmd_mutants(file, func, flag("--json")),
        ["why", file, obligation] => why::cmd_why(file, obligation, flag("--json")),
        ["examples", file, func] => examples::cmd_examples(file, func, flag("--json")),
        ["callers", file, func] => callers::cmd_callers(file, func, flag("--json")),
        ["guarantees", file, func] => why::cmd_guarantees(file, func, flag("--json")),
        ["impact", file, func, clause] => why::cmd_impact(file, func, clause, flag("--json")),
        ["report", old, new] => compare::cmd_report(old, new, flag("--json")),
        ["compare", old, new] => compare::cmd_compare(old, new, None, flag("--json")),
        ["compare", old, new, func] => compare::cmd_compare(old, new, Some(func), flag("--json")),
        ["learn"] => {
            print!("{CARD}");
            0
        }
        ["learn", topic] => cmd_learn(topic),
        _ => {
            eprintln!("{USAGE}");
            2
        }
    };
    std::process::exit(code);
}

fn load(file: &str) -> Result<(String, Program), i32> {
    let src = std::fs::read_to_string(file).map_err(|e| {
        eprintln!("{file}: {e}");
        2
    })?;
    let result = syntax::parse(&src).and_then(|mut p| check::check(&mut p).map(|_| p));
    result.map(|p| (src.clone(), p)).map_err(|e| {
        let (l, c) = line_col(&src, e.at);
        eprintln!("{file}:{l}:{c}: error: {}", e.msg);
        2
    })
}

fn cmd_learn(topic: &str) -> i32 {
    // Topics are the card's `## ` sections, matched by a word in the heading.
    let sections: Vec<&str> = CARD.split("\n## ").skip(1).collect();
    match sections.iter().find(|s| {
        s.lines()
            .next()
            .unwrap_or("")
            .to_lowercase()
            .contains(&topic.to_lowercase())
    }) {
        Some(s) => {
            println!("## {s}");
            0
        }
        None => {
            let names: Vec<&str> = sections.iter().filter_map(|s| s.lines().next()).collect();
            eprintln!("no topic `{topic}`; topics: {}", names.join(", "));
            2
        }
    }
}

/// A command-line value: `5`, `true`, or a pair `(a,b)` (pairs nest).
fn parse_val(s: &str, ty: &Ty) -> Option<Val> {
    let s = s.trim();
    match ty {
        Ty::Bool => s.parse().ok().map(Val::Bool),
        Ty::Pair(ta, tb) => {
            let inner = s.strip_prefix('(')?.strip_suffix(')')?;
            // Split at the comma that isn't inside a nested pair.
            let mut depth = 0;
            let at = inner.char_indices().find_map(|(i, c)| {
                match c {
                    '(' => depth += 1,
                    ')' => depth -= 1,
                    ',' if depth == 0 => return Some(i),
                    _ => {}
                }
                None
            })?;
            Some(Val::Pair(
                Box::new(parse_val(&inner[..at], ta)?),
                Box::new(parse_val(&inner[at + 1..], tb)?),
            ))
        }
        _ => s.parse::<i64>().ok().map(|n| Val::Int(n as i128)),
    }
}

fn cmd_run(file: &str, func: &str, raw: &[&str]) -> i32 {
    let Ok((src, p)) = load(file) else { return 2 };
    let Some(f) = p.func(func) else {
        eprintln!("no function `{func}`");
        return 2;
    };
    if raw.len() != f.params.len() {
        eprintln!("`{func}` takes {} argument(s)", f.params.len());
        return 2;
    }
    let mut args = Vec::new();
    for (s, (n, t)) in raw.iter().zip(&f.params) {
        match parse_val(s, t) {
            Some(v) => args.push(v),
            None => {
                eprintln!("bad value `{s}` for `{n}: {t}`");
                return 2;
            }
        }
    }
    match interp::run(&p, f, &args) {
        Ok(Some(v)) => {
            println!("{v}");
            0
        }
        Ok(None) => {
            eprintln!("inputs break `{func}`'s requires");
            1
        }
        Err(e) => {
            eprintln!("{}", describe_fail(&src, &p, &e));
            1
        }
    }
}

pub(crate) fn describe_fail(src: &str, p: &Program, e: &Fail) -> String {
    let at = |lo: usize| {
        let (l, c) = line_col(src, lo);
        format!("{l}:{c}")
    };
    match e {
        Fail::Overflow(lo, hi) => format!("overflow at {}: `{}`", at(*lo), &src[*lo..*hi]),
        Fail::Pre {
            at: lo,
            callee,
            index,
        } => format!(
            "call at {} breaks `{callee}` {}",
            at(*lo),
            p.func(callee)
                .map_or(format!("requires[{index}]"), |f| f.requires_name(*index))
        ),
        Fail::Hole(lo) => format!("reached `todo` at {}", at(*lo)),
        Fail::DivZero(lo, hi) => format!("division by zero at {}: `{}`", at(*lo), &src[*lo..*hi]),
        Fail::SpecOverflow(lo) => format!("contract math too large at {}", at(*lo)),
    }
}

fn cmd_obligations(file: &str, func: &str) -> i32 {
    let Ok((src, p)) = load(file) else { return 2 };
    let Some(f) = p.func(func) else {
        eprintln!("no function `{func}`");
        return 2;
    };
    for o in vc::generate(&p, f).obligations {
        let (l, c) = line_col(&src, o.lo);
        println!("{}  {l}:{c}  {}", o.name, snippet(&src, o.lo, o.hi));
    }
    0
}

/// Source text for display: one line, with control characters (a comment could hold
/// terminal escapes) written out as escapes.
pub(crate) fn snippet(src: &str, lo: usize, hi: usize) -> String {
    if lo == hi {
        return String::new();
    }
    // Comments go (Verve has no strings, so `//` always starts one): on one line, a comment
    // would swallow the code after it.
    let code: Vec<&str> = src[lo..hi]
        .lines()
        .map(|l| l.split("//").next().unwrap_or(""))
        .collect();
    clean(
        &code
            .join(" ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" "),
    )
}

/// Text for a terminal, with control characters (a comment could hold terminal escapes)
/// written out as escapes.
pub(crate) fn clean(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_control() && c != '\n' {
                c.escape_default().to_string()
            } else {
                c.to_string()
            }
        })
        .collect()
}

fn hole_json(src: &str, h: &vc::Hole, f: &Func) -> Value {
    let (l, c) = line_col(src, h.lo);
    let ensures: Vec<String> = if h.whole_body {
        f.ensures.iter().map(|e| snippet(src, e.lo, e.hi)).collect()
    } else {
        vec![]
    };
    json!({
        "status": "hole", "function": h.func, "line": l, "col": c, "type": h.ty.to_string(),
        "in_scope": h.in_scope.iter().map(|(n, t)| format!("{n}: {t}")).collect::<Vec<_>>(),
        "must_satisfy": ensures,
    })
}

fn cmd_holes(file: &str, as_json: bool) -> i32 {
    let Ok((src, p)) = load(file) else { return 2 };
    let holes: Vec<Value> = p
        .funcs
        .iter()
        .flat_map(|f| {
            vc::generate(&p, f)
                .holes
                .iter()
                .map(|h| hole_json(&src, h, f))
                .collect::<Vec<_>>()
        })
        .collect();
    if as_json {
        println!("{}", serde_json::to_string_pretty(&holes).unwrap());
    } else {
        for h in &holes {
            println!(
                "{}:{}:{}  {}  todo: {}",
                file,
                h["line"],
                h["col"],
                h["function"].as_str().unwrap(),
                h["type"].as_str().unwrap()
            );
            for e in h["must_satisfy"].as_array().unwrap() {
                println!("    must satisfy: {}", e.as_str().unwrap());
            }
        }
        if holes.is_empty() {
            println!("no holes");
        }
    }
    0
}

/// Rebuild typed values from a model, in declaration order of the params.
/// Solver models are untrusted: every integer input must be a real i64.
pub(crate) fn all_i64(args: &[Val]) -> bool {
    args.iter().all(|v| match v {
        Val::Int(n) => (check::I64_MIN..=check::I64_MAX).contains(n),
        Val::Bool(_) => true,
        Val::Pair(a, b) => all_i64(&[(**a).clone(), (**b).clone()]),
    })
}

pub(crate) fn model_args(f: &Func, model: &std::collections::HashMap<String, String>) -> Vec<Val> {
    // Param consts are named v_<name>[.0|.1...]_<n>; read them back by prefix and type shape.
    f.params
        .iter()
        .map(|(n, t)| model_value(t, &format!("v_{n}"), model))
        .collect()
}

/// The value of the constant(s) named `base` (`base_<n>`, pairs as `base.0_<n>`...) in a model.
fn model_value(ty: &Ty, base: &str, model: &std::collections::HashMap<String, String>) -> Val {
    {
        match ty {
            Ty::Pair(a, b) => Val::Pair(
                Box::new(model_value(a, &format!("{base}.0"), model)),
                Box::new(model_value(b, &format!("{base}.1"), model)),
            ),
            _ => {
                let raw = model
                    .iter()
                    .find(|(k, _)| {
                        k.strip_prefix(base).is_some_and(|r| {
                            r.strip_prefix('_')
                                .is_some_and(|d| d.chars().all(|c| c.is_ascii_digit()))
                        })
                    })
                    .map(|(_, v)| v.as_str());
                match (ty, raw) {
                    (Ty::Bool, Some(v)) => Val::Bool(v == "true"),
                    (Ty::Bool, None) => Val::Bool(false),
                    (_, v) => Val::Int(v.and_then(prove::smt_int).unwrap_or(0)),
                }
            }
        }
    }
}

pub(crate) struct Report {
    obligations: Vec<Value>,
    holes: Vec<Value>,
    func_status: Vec<(String, String)>,
}

pub(crate) fn check_program(src: &str, p: &Program, tools: &prove::Tools) -> Report {
    let mut r = Report {
        obligations: vec![],
        holes: vec![],
        func_status: vec![],
    };
    let mut callees = Vec::new();
    for f in &p.funcs {
        let vcs = vc::generate(p, f);
        callees.push((f.name.clone(), vcs.callees.clone()));
        if !vcs.holes.is_empty() {
            r.holes
                .extend(vcs.holes.iter().map(|h| hole_json(src, h, f)));
            r.func_status.push((f.name.clone(), "hole".into()));
            continue;
        }
        let worst = check_func(src, p, f, &vcs, tools, &mut r.obligations);
        r.func_status.push((f.name.clone(), worst.into()));
    }
    // A fully proven function that calls unfinished or unproven code is only conditional.
    loop {
        let mut changed = false;
        for (name, cs) in &callees {
            let mine = r.func_status.iter().position(|(n, _)| n == name).unwrap();
            if r.func_status[mine].1 != "proven" {
                continue;
            }
            if cs
                .iter()
                .any(|c| r.func_status.iter().any(|(n, s)| n == c && s != "proven"))
            {
                r.func_status[mine].1 = "conditional".into();
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    r
}

/// Check one function's obligations (it has no holes), appending their reports to `out`.
/// Returns the function's status.
pub(crate) fn check_func(
    src: &str,
    p: &Program,
    f: &Func,
    vcs: &vc::FuncVcs,
    tools: &prove::Tools,
    out: &mut Vec<Value>,
) -> &'static str {
    let mut worst = "proven";
    for o in &vcs.obligations {
        let d = obligation(src, p, f, o, vcs, tools);
        let s = d["status"].as_str().unwrap();
        if rank(s) > rank(worst) {
            worst = match s {
                "disproven" => "disproven",
                "vacuous" => "vacuous",
                "unsupported" => "unsupported",
                _ => "unknown",
            };
        }
        if !(matches!(o.kind, Kind::Vacuity | Kind::Premise(_)) && s == "ok") {
            out.push(d);
        }
    }
    if worst == "disproven"
        && let Some(d) = inconsistency(p, f, out, tools)
    {
        out.push(d);
        worst = "inconsistent";
    }
    worst
}

/// After an `ensures` disproof with replayed inputs, check whether *any* result could meet
/// every `ensures` there. A checked proof that none can makes the contract inconsistent.
fn inconsistency(p: &Program, f: &Func, done: &[Value], tools: &prove::Tools) -> Option<Value> {
    // Try every replayed ensures or divisor counterexample, not just the first: one input may
    // admit a valid result while another exposes the conflict. (A divisor one may come from
    // `ensures` having no value there. Any input meeting `requires` is a fair candidate: the
    // claim rests on its own checked proof.)
    done.iter()
        .filter(|d| {
            d["function"] == f.name.as_str()
                && d["status"] == "disproven"
                && d["replayed"] == true
                && ((0..f.ensures.len())
                    .any(|i| d["obligation"] == format!("{}.{}", f.name, f.ensures_name(i)))
                    || d["obligation"]
                        .as_str()
                        .is_some_and(|o| o.starts_with(&format!("{}.divisor[", f.name))))
        })
        .find_map(|d| inconsistent_at(p, f, d, tools))
}

fn inconsistent_at(p: &Program, f: &Func, d: &Value, tools: &prove::Tools) -> Option<Value> {
    let args: Vec<Val> = f
        .params
        .iter()
        .map(|(n, t)| json_val(&d["inputs"][n], t))
        .collect::<Option<_>>()?;
    if !all_i64(&args) || interp::requires_hold(p, f, &args) != Ok(true) {
        return None;
    }
    let smt = vc::consistency(p, f, &args, None);
    let prove::Outcome::Proven {
        cached,
        proof_bytes,
    } = prove::prove(tools, &smt)
    else {
        return None;
    };
    // `conflict`: each clause that, dropped alone, lets some result through. The result is
    // checked by the interpreter: it breaks that clause (false, or no value because it divides
    // by zero) and meets every other one exactly (an error never counts as meeting one), so no
    // name rests on the solver's word alone.
    // A clause is left out of `conflict` only with a checked proof that dropping it doesn't
    // help; anything else unsettled goes in `conflict_unknown`.
    let (mut conflict, mut unsettled) = (vec![], vec![]);
    for i in 0..f.ensures.len() {
        let q = vc::consistency(p, f, &args, Some(i));
        match prove::prove(tools, &q) {
            prove::Outcome::Proven { .. } => {}
            prove::Outcome::Sat(model) => {
                let r = model_value(&f.ret, "result", &prove::restrict(&model, &q));
                // The dropped clause breaks: false, or no value (it divides by zero).
                let breaks = |j: usize| {
                    matches!(
                        interp::spec_holds(p, f, &args, &r, &f.ensures[j]),
                        Ok(false) | Err(Fail::DivZero(..))
                    )
                };
                if all_i64(std::slice::from_ref(&r))
                    && (0..f.ensures.len()).all(|j| {
                        if j == i {
                            breaks(j)
                        } else {
                            interp::spec_holds(p, f, &args, &r, &f.ensures[j]) == Ok(true)
                        }
                    })
                {
                    conflict.push(f.ensures_name(i));
                } else {
                    unsettled.push(f.ensures_name(i));
                }
            }
            _ => unsettled.push(f.ensures_name(i)),
        }
    }
    Some(json!({
        "conflict": conflict,
        "conflict_unknown": unsettled,
        "function": f.name, "obligation": format!("{}.consistency", f.name),
        "line": d["line"], "col": d["col"], "expression": "ensures",
        "hash": prove::hash(&smt), "status": "inconsistent",
        "inputs": d["inputs"], "cached": cached, "proof_bytes": proof_bytes,
        "message": "no result can meet every `ensures` on these inputs, which meet `requires`, so fix the contract (with the human), not the code. Dropping any one clause in `conflict` alone lets a result through; dropping any other single clause doesn't (checked), except those in `conflict_unknown`, which weren't settled.",
    }))
}

/// A JSON value (as `Val::json` writes it) back into a `Val` of type `ty`.
pub(crate) fn json_val(v: &Value, ty: &Ty) -> Option<Val> {
    match ty {
        Ty::Pair(a, b) => {
            let xs = v.as_array()?;
            (xs.len() == 2).then_some(())?;
            Some(Val::Pair(
                Box::new(json_val(&xs[0], a)?),
                Box::new(json_val(&xs[1], b)?),
            ))
        }
        Ty::Bool => v.as_bool().map(Val::Bool),
        _ => v.as_i64().map(|n| Val::Int(n as i128)),
    }
}

pub(crate) fn rank(s: &str) -> u8 {
    match s {
        "proven" | "ok" => 0,
        "unknown" => 1,
        "unsupported" => 2,
        "vacuous" => 3,
        _ => 4,
    }
}

fn obligation(
    src: &str,
    p: &Program,
    f: &Func,
    o: &vc::Obligation,
    vcs: &vc::FuncVcs,
    tools: &prove::Tools,
) -> Value {
    let (l, c) = line_col(src, o.lo);
    let mut d = json!({
        "function": o.func, "obligation": o.name, "line": l, "col": c,
        "expression": snippet(src, o.lo, o.hi), "hash": prove::hash(&o.smt),
    });
    let set = |d: &mut Value, k: &str, v: Value| {
        d[k] = v;
    };
    match (prove::prove(tools, &o.smt), &o.kind) {
        (prove::Outcome::Proven { .. }, Kind::Vacuity) => {
            set(&mut d, "status", json!("vacuous"));
            set(
                &mut d,
                "message",
                json!("no input satisfies `requires`, so every other claim is trivially true"),
            );
        }
        (prove::Outcome::Proven { .. }, Kind::Premise(_)) => {
            set(&mut d, "status", json!("vacuous"));
            set(
                &mut d,
                "message",
                json!("no run makes this premise true, so its `ensures` checks nothing"),
            );
        }
        (prove::Outcome::Sat(model), Kind::Premise(i)) => {
            // Some run makes the premise true: confirmed by the interpreter, or (when it rests on
            // callee contracts) by our own evaluation of the exact obligation. Never the solver's word.
            let model = prove::restrict(&model, &o.smt);
            let args = model_args(f, &model);
            let ExprKind::Binary(_, premise, _) = &f.ensures[*i].kind else {
                unreachable!("premise obligations come from `A ==> B`")
            };
            // The cheap ground check first; the interpreter only when that can't confirm it.
            let ok = all_i64(&args)
                && (prove::model_satisfies(&o.smt, &model)
                    || matches!(interp::run(p, f, &args), Ok(Some(res))
                        if interp::spec_holds(p, f, &args, &res, premise) == Ok(true)));
            set(&mut d, "status", json!(if ok { "ok" } else { "unknown" }));
            if !ok {
                set(
                    &mut d,
                    "message",
                    json!(
                        "solver's example run doesn't make the premise true (possible verifier bug)"
                    ),
                );
            }
        }
        (prove::Outcome::Sat(model), Kind::Vacuity) => {
            let model = prove::restrict(&model, &o.smt);
            // Confirm the model really meets `requires`, without trusting the solver.
            let args = model_args(f, &model);
            let ok = all_i64(&args) && interp::requires_hold(p, f, &args) == Ok(true);
            set(&mut d, "status", json!(if ok { "ok" } else { "unknown" }));
            if !ok {
                set(
                    &mut d,
                    "message",
                    json!(
                        "solver's example input doesn't meet `requires` in the interpreter (possible verifier bug)"
                    ),
                );
            }
        }
        (
            prove::Outcome::Proven {
                cached,
                proof_bytes,
            },
            _,
        ) => {
            set(&mut d, "status", json!("proven"));
            set(&mut d, "cached", json!(cached));
            set(&mut d, "proof_bytes", json!(proof_bytes));
        }
        (prove::Outcome::Sat(model), _)
            if !all_i64(&model_args(f, &prove::restrict(&model, &o.smt))) =>
        {
            // Never show or run an input that isn't a real i64.
            set(&mut d, "status", json!("unknown"));
            set(
                &mut d,
                "message",
                json!("solver's model gives an input outside i64 (possible verifier bug)"),
            );
        }
        (prove::Outcome::Sat(model), kind) => {
            let model = prove::restrict(&model, &o.smt);
            let args = model_args(f, &model);
            let inputs: serde_json::Map<String, Value> = f
                .params
                .iter()
                .zip(&args)
                .map(|((n, _), v)| (n.clone(), v.json()))
                .collect();
            set(&mut d, "inputs", Value::Object(inputs));
            let ran = interp::run(p, f, &args);
            if let Ok(Some(res)) = &ran {
                set(&mut d, "actual", res.json());
            }
            let replayed = all_i64(&args)
                && match (&ran, kind) {
                    (Ok(Some(res)), Kind::Ensures(i)) => {
                        set(&mut d, "actual", res.json());
                        interp::ensures_holds(p, f, &args, res, *i) == Ok(false)
                    }
                    (Err(Fail::Overflow(lo, hi)), Kind::Range) => (*lo, *hi) == (o.lo, o.hi),
                    (Err(Fail::DivZero(lo, hi)), Kind::Divisor) => (*lo, *hi) == (o.lo, o.hi),
                    // A divisor in `ensures`: the clauses before it hold, and it divides by zero.
                    (Ok(Some(res)), Kind::Divisor) => (0..f.ensures.len())
                        .map(|i| interp::ensures_holds(p, f, &args, res, i))
                        .find(|r| *r != Ok(true))
                        .is_some_and(|r| r == Err(Fail::DivZero(o.lo, o.hi))),
                    (Err(Fail::Pre { at, callee, index }), Kind::CallPre(c, i, _)) => {
                        *at == o.lo && callee == c && index == i
                    }
                    _ => false,
                };
            if let Err(e) = &ran {
                set(&mut d, "actual", json!(describe_fail(src, p, e)));
            }
            set(&mut d, "replayed", json!(replayed));
            if replayed {
                set(&mut d, "status", json!("disproven"));
            } else if !vcs.callees.is_empty()
                && all_i64(&args)
                && match (&ran, kind) {
                    (Ok(Some(res)), Kind::Ensures(i)) => {
                        interp::ensures_holds(p, f, &args, res, *i) == Ok(true)
                    }
                    // A divisor in a contract: only if the real contract has a value throughout,
                    // so this divisor wasn't zero on the real run.
                    (Ok(Some(res)), Kind::Divisor) if !(f.body.lo..f.body.hi).contains(&o.lo) => (0
                        ..f.ensures.len())
                        .all(|i| interp::ensures_holds(p, f, &args, res, i).is_ok()),
                    (Ok(Some(_)), _) => true,
                    _ => false,
                }
                && prove::model_satisfies(&o.smt, &model)
            {
                // The input meets `requires` and the real code runs fine, so only a callee's
                // contract (weaker than its code) let the solver find this.
                set(&mut d, "status", json!("disproven"));
                set(
                    &mut d,
                    "message",
                    json!(
                        "counterexample holds only through callee contracts: the real code passes on this input, so a callee's `ensures` is too weak for this use, or a callee breaks its own `ensures` (see its status)"
                    ),
                );
            } else if let (Ok(Some(res)), Kind::Ensures(i)) = (&ran, kind)
                && let Err(e @ Fail::DivZero(..)) = interp::ensures_holds(p, f, &args, res, *i)
            {
                // Not a verifier bug: the clause itself is undefined here, and its divisor
                // obligation reports that.
                set(&mut d, "status", json!("unknown"));
                set(
                    &mut d,
                    "message",
                    json!(format!(
                        "the clause has no value on this input: {} (see its divisor obligation)",
                        describe_fail(src, p, &e)
                    )),
                );
            } else {
                set(&mut d, "status", json!("unknown"));
                set(
                    &mut d,
                    "message",
                    json!(
                        "solver counterexample did not replay in the interpreter (possible verifier bug)"
                    ),
                );
            }
        }
        (prove::Outcome::Unknown(why), _) => {
            set(&mut d, "status", json!("unknown"));
            set(&mut d, "message", json!(why));
        }
        (prove::Outcome::Unsupported(why), _) => {
            set(&mut d, "status", json!("unsupported"));
            set(&mut d, "message", json!(why));
        }
    }
    d
}

fn cmd_check(file: &str, as_json: bool, partial: bool, solver: bool) -> i32 {
    let Ok((src, p)) = load(file) else { return 2 };
    let tools = prove::Tools::from_env(solver);
    let r = check_program(&src, &p, &tools);
    if as_json {
        let funcs: Vec<Value> = r
            .func_status
            .iter()
            .map(|(n, s)| json!({"name": n, "status": s}))
            .collect();
        let out = json!({"file": file, "semantics": vc::SEMANTICS, "functions": funcs, "obligations": r.obligations, "holes": r.holes});
        println!("{}", serde_json::to_string_pretty(&out).unwrap());
    } else {
        for d in &r.obligations {
            let mut line = format!(
                "{:<11} {}:{}  {}  {}",
                d["status"].as_str().unwrap(),
                d["line"],
                d["col"],
                d["obligation"].as_str().unwrap(),
                d["expression"].as_str().unwrap()
            );
            if let Some(i) = d.get("inputs") {
                line += &format!("\n            inputs {i}");
            }
            if let Some(a) = d.get("actual") {
                line += &format!("  actual {a}");
            }
            if let Some(m) = d.get("message") {
                line += &format!("\n            {}", m.as_str().unwrap());
            }
            if let Some(c) = d.get("conflict") {
                line += &format!("\n            conflict {c}");
            }
            if let Some(c) = d.get("conflict_unknown").filter(|c| c != &&json!([])) {
                line += &format!("  not settled {c}");
            }
            println!("{line}");
        }
        for h in &r.holes {
            println!(
                "hole        {}:{}  {}  todo: {}",
                h["line"],
                h["col"],
                h["function"].as_str().unwrap(),
                h["type"].as_str().unwrap()
            );
        }
        for (n, s) in &r.func_status {
            println!("fn {n}: {s}");
        }
    }
    let ok = r
        .func_status
        .iter()
        .all(|(_, s)| s == "proven" || (partial && (s == "hole" || s == "conditional")));
    if ok { 0 } else { 1 }
}
