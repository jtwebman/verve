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
    Proven { cached: bool, proof_bytes: usize },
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
        .args(["check", "-s", "--check-granularity", "elaborated", "--rare-file"])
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
    let why = stderr.lines().find(|l| l.contains("error")).unwrap_or(stdout.trim());
    Err(format!("proof checker said `{}`: {}", stdout.trim(), why.trim()))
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
            Ok(()) => return Outcome::Proven { cached: true, proof_bytes: std::fs::metadata(&proof).map(|m| m.len() as usize).unwrap_or(0) },
            Err(e) => {
                note = format!("stored evidence rejected ({e}); ");
                let _ = std::fs::remove_file(&proof);
            }
        }
    }
    // A stored model needs no trust: callers always replay it in the interpreter.
    if let Ok(text) = std::fs::read_to_string(&model) {
        return Outcome::Sat(parse_model(&text));
    }
    if !t.solver {
        return Outcome::Unknown(format!("{note}no valid evidence and the solver is off"));
    }
    let out = Command::new(&t.cvc5)
        .args([
            "--lang=smt2",
            "--dump-proofs",
            "--dump-models",
            "--proof-format-mode=alethe",
            "--proof-granularity=dsl-rewrite",
            "--proof-alethe-res-pivots",
        ])
        .arg(format!("--tlimit={}", t.timeout_ms))
        .arg(&problem)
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
            let _ = std::fs::write(&tmp, &steps);
            match carcara(t, &tmp, &problem) {
                Ok(()) => {
                    let _ = std::fs::rename(&tmp, &proof);
                    Outcome::Proven { cached: false, proof_bytes: steps.len() }
                }
                Err(e) => {
                    let _ = std::fs::remove_file(&tmp);
                    Outcome::Unsupported(format!("{note}{e}"))
                }
            }
        }
        Some("sat") => {
            let _ = std::fs::write(&model, &text);
            Outcome::Sat(parse_model(&text))
        }
        Some(other) => {
            let err = String::from_utf8_lossy(&out.stderr);
            Outcome::Unknown(format!("{note}solver said `{other}` {}", err.lines().next().unwrap_or("")))
        }
        None => Outcome::Unknown(format!("{note}solver gave no answer: {}", String::from_utf8_lossy(&out.stderr).trim())),
    }
}

/// Parse `(define-fun NAME () SORT VALUE)` lines from a cvc5 model.
fn parse_model(text: &str) -> HashMap<String, String> {
    let mut m = HashMap::new();
    for line in text.lines() {
        let Some(rest) = line.trim().strip_prefix("(define-fun ") else { continue };
        let mut parts = rest.splitn(2, " () ");
        let (Some(name), Some(tail)) = (parts.next(), parts.next()) else { continue };
        let Some((_sort, value)) = tail.split_once(' ') else { continue };
        let value = value.strip_suffix(')').unwrap_or(value).trim();
        m.insert(name.to_string(), value.to_string());
    }
    m
}

/// SMT value text to an integer: `5`, `(- 5)`.
pub fn smt_int(v: &str) -> Option<i128> {
    let v = v.trim();
    match v.strip_prefix("(- ").and_then(|s| s.strip_suffix(')')) {
        Some(n) => n.trim().parse::<i128>().ok().map(|n| -n),
        None => v.parse().ok(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_parsing() {
        let m = parse_model("sat\n(\n(define-fun v_balance_1 () Int (- 5000))\n(define-fun v_ok_2 () Bool true)\n)\n");
        assert_eq!(smt_int(&m["v_balance_1"]), Some(-5000));
        assert_eq!(m["v_ok_2"], "true");
    }
}
