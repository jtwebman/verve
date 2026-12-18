//! Runs cvc5 and Carcara (recipe from M1) and keeps an evidence cache.
//! cvc5 is never trusted: unsat answers need a Carcara-checked proof, sat answers get replayed.

use crate::vc::SEMANTICS;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;

pub struct Tools {
    pub cvc5: String,
    pub carcara: String,
    pub rare: PathBuf,
    pub evidence: PathBuf,
    pub solver: bool,
    pub timeout_ms: u32,
}

impl Tools {
    pub fn from_env(solver: bool) -> Tools {
        let var = |k: &str, d: &str| std::env::var(k).unwrap_or_else(|_| d.to_string());
        let root = env!("CARGO_MANIFEST_DIR");
        Tools {
            cvc5: var("VERVE_CVC5", "cvc5"),
            carcara: var("VERVE_CARCARA", "carcara-main"),
            rare: var("VERVE_RARE", &format!("{root}/rules/cvc5-1.5.0.rare")).into(),
            evidence: var("VERVE_EVIDENCE", ".verve/evidence").into(),
            solver,
            timeout_ms: 10_000,
        }
    }
}

pub enum Outcome {
    /// Carcara accepted a complete proof. `cached`: replayed from evidence, no solver run.
    Proven {
        cached: bool,
        proof_bytes: usize,
    },
    /// The solver found a model (variable name -> SMT value).
    Sat(HashMap<String, String>),
    Unknown(String),
    Unsupported(String),
}

pub fn hash(smt: &str) -> String {
    let mut h = Sha256::new();
    h.update(SEMANTICS.as_bytes());
    h.update(b"\n");
    h.update(smt.as_bytes());
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// Check a proof against this exact obligation. `Ok(())` only for a plain `valid`.
fn carcara(t: &Tools, proof: &Path, problem: &Path) -> Result<(), String> {
    let out = Command::new(&t.carcara)
        .args([
            "check",
            "-s",
            "--check-granularity",
            "elaborated",
            "--rare-file",
        ])
        .arg(&t.rare)
        .arg(proof)
        .arg(problem)
        .output()
        .map_err(|e| format!("can't run {}: {e}", t.carcara))?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    if stdout.trim() == "valid" {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&out.stderr);
    let why = stderr
        .lines()
        .find(|l| l.contains("error"))
        .unwrap_or(stdout.trim());
    Err(format!(
        "proof checker said `{}`: {}",
        stdout.trim(),
        why.trim()
    ))
}

pub fn prove(t: &Tools, smt: &str) -> Outcome {
    let h = hash(smt);
    let _ = std::fs::create_dir_all(&t.evidence);
    let problem = t.evidence.join(format!("{h}.smt2"));
    let proof = t.evidence.join(format!("{h}.alethe"));
    let model = t.evidence.join(format!("{h}.model"));
    if let Err(e) = std::fs::write(&problem, smt) {
        return Outcome::Unknown(format!("can't write {}: {e}", problem.display()));
    }
    // Replay stored evidence first. A proof is only ever checked against the obligation we just generated.
    let mut note = String::new();
    if proof.exists() {
        match carcara(t, &proof, &problem) {
            Ok(()) => {
                return Outcome::Proven {
                    cached: true,
                    proof_bytes: std::fs::metadata(&proof)
                        .map(|m| m.len() as usize)
                        .unwrap_or(0),
                };
            }
            Err(e) => {
                note = format!("stored evidence rejected ({e}); ");
                let _ = std::fs::remove_file(&proof);
            }
        }
    }
    // A stored model needs no trust: callers always replay it in the interpreter. One that
    // leaves a constant out (stored by an older version) is ignored.
    if let Ok(text) = std::fs::read_to_string(&model) {
        let m = parse_model(&text);
        if complete(smt, &m) {
            return Outcome::Sat(m);
        }
        let _ = std::fs::remove_file(&model);
    }
    if !t.solver {
        return Outcome::Unknown(format!("{note}no valid evidence and the solver is off"));
    }
    let first = solve(t, smt, &h, &problem, &proof, &model, &note, &[]);
    // cvc5's simplifier sometimes leaves Int terms with fractional coefficients (`(* 1/2 x)`) in
    // a proof, which Carcara rejects as a sort error. Without it, cvc5 often finds a proof that
    // checks. Carcara still judges every proof, so this only ever turns `unsupported` into a
    // checked `proven`.
    // `--arith-prop=none` helps the same way for some nonlinear goals (cvc5 issue #13214).
    if let Outcome::Unsupported(_) = first {
        for extra in ["--simplification=none", "--arith-prop=none"] {
            let again = solve(t, smt, &h, &problem, &proof, &model, &note, &[extra]);
            if let Outcome::Proven { .. } = again {
                return again;
            }
        }
    }
    first
}

/// A model of `smt` from the solver, with no proof: for proposing inputs, which callers must
/// check in the interpreter. Nothing is stored. `None` when it's unsat, there's no answer, or
/// the solver is off.
pub fn model(t: &Tools, smt: &str) -> Option<HashMap<String, String>> {
    use std::io::Write;
    if !t.solver {
        return None;
    }
    let mut child = Command::new(&t.cvc5)
        .args(["--lang=smt2", "--dump-models"])
        .arg(format!("--tlimit={}", t.timeout_ms))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    // Written from another thread so a solver that answers early can't block us both.
    let mut stdin = child.stdin.take()?;
    let input = smt.to_string();
    let writer = std::thread::spawn(move || stdin.write_all(input.as_bytes()));
    let out = child.wait_with_output().ok()?;
    let _ = writer.join();
    let text = String::from_utf8_lossy(&out.stdout);
    let m = (text.lines().next().map(str::trim) == Some("sat")).then(|| parse_model(&text))?;
    complete(smt, &m).then_some(m)
}

/// Does `model` give every constant `smt` declares a whole value of its sort? (An integer of
/// any size, `n` or `(- n)`, or `true` or `false`: a value cut off mid-print isn't one.)
fn complete(smt: &str, model: &HashMap<String, String>) -> bool {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    declared(smt).iter().all(|(n, sort)| {
        model.get(*n).is_some_and(|v| match *sort {
            "Bool" => v == "true" || v == "false",
            _ => {
                let v = v.trim();
                digits(v)
                    || v.strip_prefix("(- ")
                        .and_then(|r| r.strip_suffix(')'))
                        .is_some_and(digits)
            }
        })
    })
}

/// One cvc5 run on `problem` (with `extra` options), its proof checked by Carcara.
#[allow(clippy::too_many_arguments)]
fn solve(
    t: &Tools,
    smt: &str,
    h: &str,
    problem: &Path,
    proof: &Path,
    model: &Path,
    note: &str,
    extra: &[&str],
) -> Outcome {
    let out = Command::new(&t.cvc5)
        .args([
            "--lang=smt2",
            "--dump-proofs",
            "--dump-models",
            "--proof-format-mode=alethe",
            "--proof-granularity=dsl-rewrite",
            "--proof-alethe-res-pivots",
        ])
        .args(extra)
        .arg(format!("--tlimit={}", t.timeout_ms))
        .arg(problem)
        .output();
    let out = match out {
        Ok(o) => o,
        Err(e) => return Outcome::Unknown(format!("{note}can't run {}: {e}", t.cvc5)),
    };
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let mut lines = text.lines();
    match lines.next().map(str::trim) {
        Some("unsat") => {
            // cvc5 wraps the steps in one outer `( ... )`; Carcara wants just the steps.
            let body: Vec<&str> = lines.collect();
            if body.len() < 2 {
                return Outcome::Unsupported(format!("{note}solver gave no proof"));
            }
            let steps = body[1..body.len() - 1].join("\n") + "\n";
            if steps.contains(":rule hole") {
                return Outcome::Unsupported(format!("{note}proof has unchecked `hole` steps"));
            }
            let tmp = t.evidence.join(format!("{h}.alethe.new"));
            let check = |steps: &str| {
                let _ = std::fs::write(&tmp, steps);
                let r = carcara(t, &tmp, problem);
                match r {
                    Ok(()) => {
                        let _ = std::fs::rename(&tmp, proof);
                    }
                    Err(_) => {
                        let _ = std::fs::remove_file(&tmp);
                    }
                }
                r.map(|()| Outcome::Proven {
                    cached: false,
                    proof_bytes: steps.len(),
                })
            };
            // A sort error is usually cvc5 mixing Int terms into Real arithmetic: repair that
            // and let strict Carcara judge the result like any proof.
            match check(&steps) {
                Ok(o) => o,
                Err(e) if e.contains("sort error") => {
                    match crate::sortfix::repair(smt, &steps).map(|f| check(&f)) {
                        Some(Ok(o)) => o,
                        Some(Err(e2)) => Outcome::Unsupported(format!(
                            "{note}{e} (and after repairing Int/Real sorts: {e2})"
                        )),
                        None => Outcome::Unsupported(format!("{note}{e}")),
                    }
                }
                Err(e) => Outcome::Unsupported(format!("{note}{e}")),
            }
        }
        Some("sat") => {
            let m = parse_model(&text);
            if !complete(smt, &m) {
                // A model missing a value can't be replayed: reading the gap as 0 would make
                // a sound result look like a verifier bug.
                return Outcome::Unknown(format!(
                    "{note}the solver said `sat` but gave no complete model (often a value too big to print in time)"
                ));
            }
            let _ = std::fs::write(model, &text);
            Outcome::Sat(m)
        }
        Some(other) => {
            let err = String::from_utf8_lossy(&out.stderr);
            Outcome::Unknown(format!(
                "{note}solver said `{other}` {}",
                err.lines().next().unwrap_or("")
            ))
        }
        None => Outcome::Unknown(format!(
            "{note}solver gave no answer: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )),
    }
}

/// The constants an SMT problem declares, with their sorts.
fn declared(smt: &str) -> Vec<(&str, &str)> {
    smt.lines()
        .filter_map(|l| l.trim().strip_prefix("(declare-const "))
        .filter_map(|r| {
            let mut w = r.split_whitespace();
            Some((w.next()?, w.next()?.trim_end_matches(')')))
        })
        .collect()
}

/// Keep only the model entries for constants `smt` declares whose value is a plain literal of
/// the declared sort. A stored model is untrusted; replay and confirmation must read the same values.
pub fn restrict(model: &HashMap<String, String>, smt: &str) -> HashMap<String, String> {
    declared(smt)
        .into_iter()
        .filter_map(|(n, sort)| {
            let v = model.get(n)?;
            let ok = match sort {
                "Int" => smt_int(v).is_some(),
                "Bool" => v == "true" || v == "false",
                _ => false,
            };
            ok.then(|| (n.to_string(), v.clone()))
        })
        .collect()
}

/// Does `model` give every constant of `smt` a value, and do those values make every assertion
/// true? Used only to confirm a disproof the interpreter can't replay (one that rests on a
/// callee's contract). It evaluates our own small ground SMT fragment itself; no solver is trusted.
pub fn model_satisfies(smt: &str, model: &HashMap<String, String>) -> bool {
    let Some(sexps) = parse_sexps(smt) else {
        return false;
    };
    let model = restrict(model, smt);
    let mut env = HashMap::new();
    for (name, _) in declared(smt) {
        let val = match model.get(name).map(String::as_str) {
            Some("true") => SmtVal::Bool(true),
            Some("false") => SmtVal::Bool(false),
            Some(v) => match smt_int(v) {
                Some(n) => SmtVal::Int(n),
                None => return false,
            },
            None => return false,
        };
        env.insert(name.to_string(), val);
    }
    sexps.iter().all(|e| match e {
        Sx::List(xs) if matches!(xs.first(), Some(Sx::Atom(a)) if a == "assert") => {
            xs.len() == 2 && eval_smt(&xs[1], &env) == Some(SmtVal::Bool(true))
        }
        Sx::List(xs) => matches!(xs.first(), Some(Sx::Atom(a))
            if a == "set-logic" || a == "declare-const" || a == "check-sat"),
        Sx::Atom(_) => false,
    })
}

#[derive(Debug)]
enum Sx {
    Atom(String),
    List(Vec<Sx>),
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum SmtVal {
    Int(i128),
    Bool(bool),
}

fn parse_sexps(text: &str) -> Option<Vec<Sx>> {
    let spaced = text.replace('(', " ( ").replace(')', " ) ");
    let mut stack: Vec<Vec<Sx>> = vec![vec![]];
    for tok in spaced.split_whitespace() {
        match tok {
            "(" => stack.push(vec![]),
            ")" => {
                let done = stack.pop()?;
                stack.last_mut()?.push(Sx::List(done));
            }
            a => stack.last_mut()?.push(Sx::Atom(a.to_string())),
        }
    }
    if stack.len() == 1 { stack.pop() } else { None }
}

/// Evaluate a ground term. `None` for anything outside our fragment or out of `i128`.
fn eval_smt(e: &Sx, env: &HashMap<String, SmtVal>) -> Option<SmtVal> {
    use SmtVal::{Bool, Int};
    let (op, args) = match e {
        Sx::Atom(a) => {
            return match a.as_str() {
                "true" => Some(Bool(true)),
                "false" => Some(Bool(false)),
                _ => a.parse().ok().map(Int).or_else(|| env.get(a).copied()),
            };
        }
        Sx::List(xs) => match xs.split_first()? {
            (Sx::Atom(op), args) => (op.as_str(), args),
            _ => return None,
        },
    };
    // Lazy forms first: an untaken branch or a short-circuited operand is never evaluated
    // (it may be out of i128 range, like the real code path it guards).
    let b = |a: &Sx| match eval_smt(a, env)? {
        Bool(b) => Some(b),
        Int(_) => None,
    };
    match op {
        "ite" if args.len() == 3 => return eval_smt(&args[if b(&args[0])? { 1 } else { 2 }], env),
        "and" => {
            for a in args {
                if !b(a)? {
                    return Some(Bool(false));
                }
            }
            return Some(Bool(true));
        }
        "or" => {
            for a in args {
                if b(a)? {
                    return Some(Bool(true));
                }
            }
            return Some(Bool(false));
        }
        "=>" if args.len() == 2 => return Some(Bool(!b(&args[0])? || b(&args[1])?)),
        _ => {}
    }
    let vals: Vec<SmtVal> = args
        .iter()
        .map(|a| eval_smt(a, env))
        .collect::<Option<_>>()?;
    let int = |i: usize| match vals.get(i) {
        Some(Int(n)) => Some(*n),
        _ => None,
    };
    let bools = || {
        vals.iter()
            .map(|v| match v {
                Bool(b) => Some(*b),
                _ => None,
            })
            .collect::<Option<Vec<bool>>>()
    };
    Some(match (op, vals.len()) {
        ("-", 1) => Int(int(0)?.checked_neg()?),
        ("+", 2) => Int(int(0)?.checked_add(int(1)?)?),
        ("-", 2) => Int(int(0)?.checked_sub(int(1)?)?),
        ("*", 2) => Int(int(0)?.checked_mul(int(1)?)?),
        // SMT-LIB `div` is Euclidean (remainder in 0..|n|), which is Rust's `div_euclid`.
        // `None` for a zero divisor: SMT-LIB leaves it open, so we can't confirm anything.
        ("div", 2) if int(1)? != 0 => Int(int(0)?.checked_div_euclid(int(1)?)?),
        ("<", 2) => Bool(int(0)? < int(1)?),
        ("<=", 2) => Bool(int(0)? <= int(1)?),
        (">", 2) => Bool(int(0)? > int(1)?),
        (">=", 2) => Bool(int(0)? >= int(1)?),
        ("=", 2) => Bool(vals[0] == vals[1]),
        ("not", 1) => Bool(!bools()?[0]),
        _ => return None,
    })
}

/// Parse `(define-fun NAME () SORT VALUE)` lines from a cvc5 model.
fn parse_model(text: &str) -> HashMap<String, String> {
    let mut m = HashMap::new();
    for line in text.lines() {
        let Some(rest) = line.trim().strip_prefix("(define-fun ") else {
            continue;
        };
        let mut parts = rest.splitn(2, " () ");
        let (Some(name), Some(tail)) = (parts.next(), parts.next()) else {
            continue;
        };
        let Some((_sort, value)) = tail.split_once(' ') else {
            continue;
        };
        // An entry cut off before its closing `)` isn't one.
        let Some(value) = value.strip_suffix(')') else {
            continue;
        };
        m.insert(name.to_string(), value.trim().to_string());
    }
    m
}

/// SMT value text to an integer: `5`, `(- 5)`.
pub fn smt_int(v: &str) -> Option<i128> {
    let nat = |s: &str| {
        let s = s.trim();
        (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
            .then(|| s.parse::<i128>().ok())
            .flatten()
    };
    let v = v.trim();
    match v.strip_prefix("(- ").and_then(|s| s.strip_suffix(')')) {
        Some(n) => nat(n).map(|n| -n),
        None => nat(v),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A model must give every declared constant a value: a gap read as 0 would look like a
    /// counterexample that doesn't replay.
    #[test]
    fn incomplete_models_are_refused() {
        let smt = "(declare-const a Int)\n(declare-const b Int)\n(assert (= a b))\n";
        let full = parse_model("sat\n(\n(define-fun a () Int 1)\n(define-fun b () Int 1)\n)\n");
        let part = parse_model("sat\n(\n(define-fun a () Int 1)\n)\n");
        let cut = parse_model("sat\n(\n(define-fun a () Int 1)\n(define-fun b () Int (-\n");
        let cut_num = parse_model("sat\n(\n(define-fun a () Int 1)\n(define-fun b () Int 12\n");
        let cut_neg = parse_model("sat\n(\n(define-fun a () Int 1)\n(define-fun b () Int (- 12)\n");
        let huge = parse_model(&format!(
            "sat\n(\n(define-fun a () Int (- {0}))\n(define-fun b () Int {0})\n)\n",
            "9".repeat(60)
        ));
        assert!(complete(smt, &full));
        assert!(!complete(smt, &part));
        assert!(!complete(smt, &cut));
        assert!(!complete(smt, &cut_num));
        assert!(!complete(smt, &cut_neg));
        assert!(complete(smt, &huge));
    }

    #[test]
    fn model_parsing() {
        let m = parse_model(
            "sat\n(\n(define-fun v_balance_1 () Int (- 5000))\n(define-fun v_ok_2 () Bool true)\n)\n",
        );
        assert_eq!(smt_int(&m["v_balance_1"]), Some(-5000));
        assert_eq!(m["v_ok_2"], "true");
        assert_eq!(
            smt_int("(- -170141183460469231731687303715884105728)"),
            None
        );
        assert_eq!(smt_int("-5"), None);
        assert_eq!(smt_int("+5"), None);
    }

    #[test]
    fn ground_evaluation() {
        let smt = "(set-logic QF_LIA)\n(declare-const x Int)\n(declare-const b Bool)\n\
                   (assert (and (> x 3) (=> b (= (- x) (- 5)))))\n(assert (not (ite b false true)))\n(check-sat)\n";
        let m = |x: &str, b: &str| HashMap::from([("x".into(), x.into()), ("b".into(), b.into())]);
        assert!(model_satisfies(smt, &m("5", "true")));
        assert!(!model_satisfies(smt, &m("6", "true")));
        assert!(!model_satisfies(smt, &m("(- 5)", "true")));
        assert!(!model_satisfies(smt, &m("5", "false")));
        assert!(!model_satisfies(
            smt,
            &HashMap::from([("x".into(), "5".into())])
        ));
        assert!(!model_satisfies("(assert (foo 1))", &HashMap::new()));
        // Values must be plain literals of the declared sort.
        assert!(!model_satisfies(smt, &m("(+ 4 1)", "true")));
        assert!(!model_satisfies(smt, &m("5", "0")));
        // SMT `div` is Euclidean; a zero divisor can't be confirmed.
        let d = "(declare-const x Int)\n(assert (= (div x 2) (- 4)))\n(assert (= (div x (- 2)) 4))\n(check-sat)\n";
        assert!(model_satisfies(
            d,
            &HashMap::from([("x".into(), "(- 7)".into())])
        ));
        assert!(!model_satisfies(
            d,
            &HashMap::from([("x".into(), "(- 6)".into())])
        ));
        assert!(!model_satisfies(
            "(declare-const x Int)\n(assert (= (div x 0) 0))\n(check-sat)\n",
            &HashMap::from([("x".into(), "1".into())])
        ));
        // Untaken branches aren't evaluated, even when they'd overflow i128.
        let big = "(declare-const x Int)\n(assert (ite (> x 0) true (> (* 170141183460469231731687303715884105727 2) 0)))\n\
                   (assert (or (> x 0) (> (* 170141183460469231731687303715884105727 2) 0)))\n(check-sat)\n";
        assert!(model_satisfies(
            big,
            &HashMap::from([("x".into(), "1".into())])
        ));
    }
}
