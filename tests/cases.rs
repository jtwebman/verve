//! End-to-end checks. These need cvc5 and carcara-main on PATH (see m1/RESULTS.md).

use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_verve");

/// A fresh, empty directory. A counter keeps it unique even if two tests pick the same name.
fn scratch(name: &str) -> PathBuf {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let d = std::env::temp_dir().join(format!("verve-test-{}-{n}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Run `verve check --json` with a private evidence dir. Returns (exit code, report, stderr).
fn check(file: &Path, evidence: &Path, extra: &[&str]) -> (i32, Value, String) {
    let out = Command::new(BIN)
        .args(["check", file.to_str().unwrap(), "--json"])
        .args(extra)
        .env("VERVE_EVIDENCE", evidence)
        .output()
        .expect("run verve");
    let report = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    (
        out.status.code().unwrap_or(-1),
        report,
        String::from_utf8_lossy(&out.stderr).into(),
    )
}

fn statuses(r: &Value) -> Vec<(String, String)> {
    r["functions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            (
                f["name"].as_str().unwrap().into(),
                f["status"].as_str().unwrap().into(),
            )
        })
        .collect()
}

/// Every `disproven` must come with a counterexample the interpreter reproduced,
/// unless it is only a gap between a caller and a callee's contract.
fn assert_disproofs_replayed(r: &Value, allow_contract_gaps: bool) {
    for o in r["obligations"].as_array().unwrap() {
        if o["status"] == "disproven" && o["replayed"] != true {
            assert!(
                allow_contract_gaps
                    && o["message"]
                        .as_str()
                        .unwrap_or("")
                        .contains("callee contracts"),
                "unreplayed: {o}"
            );
        }
    }
}

#[test]
fn cases() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/cases");
    let ev = scratch("cases");
    let mut n = 0;
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        let src = std::fs::read_to_string(&path).unwrap();
        let first = src.lines().next().unwrap_or("");
        let (code, report, stderr) = check(&path, &ev, &[]);
        if let Some(msg) = first.strip_prefix("// expect-error: ") {
            assert_eq!(code, 2, "{}: expected a compile error", path.display());
            assert!(
                stderr.contains(msg),
                "{}: wanted error containing {msg:?}, got {stderr}",
                path.display()
            );
        } else if let Some(want) = first.strip_prefix("// expect: ") {
            let want: Vec<(String, String)> = want
                .split_whitespace()
                .map(|kv| {
                    let (k, v) = kv.split_once('=').unwrap();
                    (k.to_string(), v.to_string())
                })
                .collect();
            assert_eq!(statuses(&report), want, "{}: {report:#}", path.display());
            assert_disproofs_replayed(&report, true);
        } else {
            panic!(
                "{}: first line must be `// expect: ...` or `// expect-error: ...`",
                path.display()
            );
        }
        n += 1;
    }
    assert!(n >= 5);
}

#[test]
fn examples_all_prove() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples");
    let ev = scratch("examples");
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        let (code, report, stderr) = check(&path, &ev, &[]);
        assert_eq!(
            code,
            0,
            "{} should fully prove: {stderr}{report:#}",
            path.display()
        );
    }
}

/// The seven broken withdrawals from the plan must each be caught with a replayed counterexample.
#[test]
fn withdraw_mutants_are_caught() {
    let good =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/withdraw.vv"))
            .unwrap();
    let mutants = [
        (
            "rejectAtFloor",
            "balance >= amount - 5000",
            "balance > amount - 5000",
        ),
        ("alwaysAccept", "if balance >= amount - 5000 {", "if true {"),
        (
            "alwaysReject",
            "if balance >= amount - 5000 {",
            "if false {",
        ),
        (
            "extraCent",
            "(true, balance - amount)",
            "(true, balance - amount - 1)",
        ),
        ("changeOnReject", "(false, balance)", "(false, balance - 1)"),
        (
            "acceptNoDebit",
            "(true, balance - amount)",
            "(true, balance)",
        ),
        (
            "debitTwice",
            "(true, balance - amount)",
            "(true, balance - amount - amount)",
        ),
    ];
    let dir = scratch("mutants");
    for (name, from, to) in mutants {
        assert!(good.contains(from), "{name}: pattern not found");
        let path = dir.join(format!("{name}.vv"));
        std::fs::write(&path, good.replacen(from, to, 1)).unwrap();
        let (code, report, _) = check(&path, &dir.join("ev"), &[]);
        assert_eq!(code, 1, "{name} must fail: {report:#}");
        assert_eq!(
            statuses(&report),
            vec![("withdraw".into(), "disproven".into())],
            "{name}: {report:#}"
        );
        assert_disproofs_replayed(&report, false);
    }
    // Control: without the exact-debit rule, "accept without debiting" verifies. So the test can fail.
    let weak = good
        .replacen(
            "    ensures exactDebit: result.0 ==> result.1 == balance - amount\n",
            "",
            1,
        )
        .replacen("(true, balance - amount)", "(true, balance)", 1);
    let path = dir.join("control.vv");
    std::fs::write(&path, weak).unwrap();
    let (code, report, _) = check(&path, &dir.join("ev"), &[]);
    assert_eq!(code, 0, "control should verify: {report:#}");
}

/// Proofs replay from stored evidence without the solver, and a swapped proof is rejected.
#[test]
fn evidence_replay_and_mismatch() {
    let ev = scratch("evidence");
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/withdraw.vv");
    let (code, _, _) = check(&file, &ev, &[]);
    assert_eq!(code, 0);

    let (code, report, _) = check(&file, &ev, &["--no-solver"]);
    assert_eq!(code, 0, "replay without solver: {report:#}");
    assert!(
        report["obligations"]
            .as_array()
            .unwrap()
            .iter()
            .all(|o| o["cached"] == true)
    );

    // Put one obligation's proof in place of another's.
    let mut proofs: Vec<PathBuf> = std::fs::read_dir(&ev)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "alethe"))
        .collect();
    proofs.sort();
    assert!(proofs.len() >= 2);
    std::fs::copy(&proofs[0], &proofs[1]).unwrap();
    let (code, report, _) = check(&file, &ev, &["--no-solver"]);
    assert_eq!(code, 1, "a swapped proof must not pass: {report:#}");
    let rejected = report["obligations"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|o| {
            o["message"]
                .as_str()
                .is_some_and(|m| m.contains("stored evidence rejected"))
        })
        .count();
    assert_eq!(rejected, 1, "{report:#}");
}

/// Every ```verve block in the language card must fully prove (the card is what a fresh model learns from).
#[test]
fn card_examples_prove() {
    let card = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/card.md"))
        .unwrap();
    let dir = scratch("card");
    let blocks: Vec<&str> = card
        .split("```verve\n")
        .skip(1)
        .map(|b| b.split("```").next().unwrap())
        .collect();
    assert!(!blocks.is_empty(), "the card has no ```verve examples");
    for (i, b) in blocks.iter().enumerate() {
        let path = dir.join(format!("card{i}.vv"));
        std::fs::write(&path, b).unwrap();
        let (code, report, stderr) = check(&path, &dir.join("ev"), &[]);
        assert_eq!(code, 0, "card example {i} must prove: {stderr}{report:#}");
    }
}

/// A counterexample must fail exactly where the obligation says; failing earlier doesn't count.
#[test]
fn replay_matches_exact_failure() {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/cases/overflow_nested.vv");
    let (_, r, _) = check(&file, &scratch("nested"), &[]);
    let get = |name: &str| {
        r["obligations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|o| o["obligation"] == name)
            .unwrap_or_else(|| panic!("missing obligation {name}"))
            .clone()
    };
    for f in ["f", "g"] {
        let inner = get(&format!("{f}.range[0]"));
        assert!(
            inner["status"] == "disproven" && inner["replayed"] == true,
            "{inner}"
        );
        let outer = get(&format!("{f}.range[1]"));
        assert!(
            outer["status"] == "proven",
            "outer add only runs if the inner one fit: {outer}"
        );
    }
}

/// A forged model for the problem in `smt2`: complete (every constant has a value, so it isn't
/// just ignored) but made up (all 0 and false).
fn forged_model(smt2: &Path) -> String {
    let mut m = String::from("sat\n(\n");
    for line in std::fs::read_to_string(smt2).unwrap().lines() {
        if let Some(rest) = line.strip_prefix("(declare-const ") {
            let mut w = rest.split_whitespace();
            let (n, sort) = (w.next().unwrap(), w.next().unwrap().trim_end_matches(')'));
            let v = if sort == "Bool" { "false" } else { "0" };
            m += &format!("(define-fun {n} () {sort} {v})\n");
        }
    }
    m + ")\n"
}

/// A forged model in the evidence store must never turn into a disproof. (A partial one is
/// ignored: `prove` refuses a model that leaves a constant out.)
#[test]
fn forged_models_are_not_disproofs() {
    let ev = scratch("forged");
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/cases/call_result_range.vv");
    let (code, _, _) = check(&file, &ev, &[]);
    assert_eq!(code, 0);
    for e in std::fs::read_dir(&ev).unwrap() {
        let p = e.unwrap().path();
        match p.extension().and_then(|x| x.to_str()) {
            Some("alethe") => std::fs::remove_file(&p).unwrap(),
            Some("smt2") => std::fs::write(p.with_extension("model"), forged_model(&p)).unwrap(),
            _ => {}
        }
    }
    let (code, report, _) = check(&file, &ev, &[]);
    assert_ne!(code, 0, "nothing is proven any more: {report:#}");
    for o in report["obligations"].as_array().unwrap() {
        assert!(
            o["status"] != "disproven",
            "forged model became a disproof: {o}"
        );
    }
}

/// A stored model that fails earlier than the obligation's own op must not count as a replay.
#[test]
fn replay_rejects_wrong_span() {
    let dir = scratch("span");
    let file = dir.join("f.vv");
    std::fs::write(&file, "fn f(x: i64) -> i64 { x + 1 + 1 }\n").unwrap();
    let ev = dir.join("ev");
    let (_, r, _) = check(&file, &ev, &[]);
    let outer = r["obligations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["obligation"] == "f.range[1]")
        .unwrap()
        .clone();
    assert!(
        outer["status"] == "disproven" && outer["replayed"] == true,
        "{outer}"
    );
    // Swap in x = i64::MAX: the inner `x + 1` overflows first, at a different span.
    let h = outer["hash"].as_str().unwrap();
    let smt = std::fs::read_to_string(ev.join(format!("{h}.smt2"))).unwrap();
    let x = smt
        .lines()
        .find_map(|l| l.strip_prefix("(declare-const v_x_"))
        .and_then(|r| r.split_whitespace().next())
        .unwrap();
    // A complete model (others made up), so it reaches the replay check.
    let zero = format!("(define-fun v_x_{x} () Int 0)");
    let model = forged_model(&ev.join(format!("{h}.smt2")));
    assert!(model.contains(&zero), "{model}");
    let model = model.replace(
        &zero,
        &format!("(define-fun v_x_{x} () Int 9223372036854775807)"),
    );
    std::fs::write(ev.join(format!("{h}.model")), model).unwrap();
    let (_, r, _) = check(&file, &ev, &["--no-solver"]);
    let outer = r["obligations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["obligation"] == "f.range[1]")
        .unwrap();
    assert!(
        outer["status"] != "disproven" && outer["replayed"] != true,
        "{outer}"
    );
    // It got as far as the replay, which refused it.
    assert!(
        outer["message"]
            .as_str()
            .is_some_and(|m| m.contains("did not replay")),
        "{outer}"
    );
}

/// `verve run` takes pairs as `(a,b)` and reproduces a reported overflow.
#[test]
fn run_accepts_pairs() {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/cases/pair_name_clash.vv");
    let run = |args: &[&str]| {
        Command::new(BIN)
            .arg("run")
            .arg(&file)
            .arg("f")
            .args(args)
            .output()
            .unwrap()
    };
    let ok = run(&["(1, 0)", "5"]);
    assert_eq!(String::from_utf8_lossy(&ok.stdout).trim(), "2");
    let over = run(&["(9223372036854775807,0)", "5"]);
    assert!(String::from_utf8_lossy(&over.stderr).contains("overflow"));
    assert_ne!(run(&["(1,)", "5"]).status.code(), Some(0));
}

/// A stored vacuity model with an input outside i64 must not count as "some input meets `requires`".
#[test]
fn vacuity_rejects_out_of_range_models() {
    let dir = scratch("vacuity-forged");
    let file = dir.join("f.vv");
    std::fs::write(
        &file,
        "fn f(p: (i64, i64)) -> i64\n    requires r0: p.0 > 5\n{ 0 }\n",
    )
    .unwrap();
    let ev = dir.join("ev");
    let (code, r, _) = check(&file, &ev, &[]);
    assert_eq!(code, 0, "{r:#}");
    // An ok vacuity check isn't listed; its model is the only one in the evidence store.
    let models: Vec<PathBuf> = std::fs::read_dir(&ev)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "model"))
        .collect();
    assert_eq!(models.len(), 1, "{models:?}");
    let h = models[0].file_stem().unwrap().to_str().unwrap();
    let smt = std::fs::read_to_string(ev.join(format!("{h}.smt2"))).unwrap();
    let names: Vec<&str> = smt
        .lines()
        .filter_map(|l| l.strip_prefix("(declare-const "))
        .filter_map(|r| r.split_whitespace().next())
        .collect();
    let model: String = names
        .iter()
        .map(|n| format!("(define-fun {n} () Int 9223372036854775808)\n"))
        .collect();
    std::fs::write(ev.join(format!("{h}.model")), format!("sat\n(\n{model})\n")).unwrap();
    let (code, r, _) = check(&file, &ev, &["--no-solver"]);
    assert_ne!(code, 0, "{r:#}");
    let vac = r["obligations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["obligation"] == "f.requires")
        .expect("vacuity check must be reported once it isn't ok");
    assert!(vac["status"] == "unknown", "{vac}");
}

/// A hole lists everything it can use: parameters and the `let`s around it, innermost winning.
#[test]
fn holes_list_lets_in_scope() {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/cases/hole_scope.vv");
    let out = Command::new(BIN)
        .args(["holes", file.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    let holes: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        holes[0]["in_scope"],
        serde_json::json!(["x: i64", "y: bool", "z: i64"])
    );
}

/// Nested pairs parse on the command line (the comma split respects parentheses).
#[test]
fn run_accepts_nested_pairs() {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/cases/nested_pair.vv");
    let out = Command::new(BIN)
        .args(["run", file.to_str().unwrap(), "f", "((41, 2), true)"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "42");
}

/// A forged premise model must not make a premise count as reachable.
#[test]
fn forged_premise_models_are_rejected() {
    let dir = scratch("premise-forged");
    let file = dir.join("g.vv");
    std::fs::write(
        &file,
        "fn g(x: i64) -> i64\n    ensures e0: result > 5 ==> x > 5\n{ x }\n",
    )
    .unwrap();
    let ev = dir.join("ev");
    let (code, _, _) = check(&file, &ev, &[]);
    assert_eq!(code, 0);
    for e in std::fs::read_dir(&ev).unwrap() {
        let p = e.unwrap().path();
        if p.extension().is_some_and(|x| x == "model") {
            std::fs::write(&p, forged_model(&p.with_extension("smt2"))).unwrap();
        }
    }
    let (code, r, _) = check(&file, &ev, &["--no-solver"]);
    assert_ne!(code, 0, "{r:#}");
    let premise = r["obligations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["obligation"] == "g.ensures.e0.premise")
        .expect("the premise check must be reported once it isn't ok");
    assert_eq!(premise["status"], "unknown", "{premise}");
}

/// Labeled clauses name their obligations, and a call stops at the first broken `requires`.
#[test]
fn labels_name_obligations() {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/cases/labels.vv");
    let (_, r, _) = check(&file, &scratch("labels"), &[]);
    let status = |name: &str| {
        r["obligations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|o| o["obligation"] == name)
            .unwrap_or_else(|| panic!("missing {name}: {r:#}"))["status"]
            .clone()
    };
    assert_eq!(status("withdraw.ensures.acceptWithinLimit"), "proven");
    assert_eq!(status("withdraw.ensures.rejectUnchanged"), "proven");
    assert_eq!(
        status("caller.call(withdraw).requires.positive"),
        "disproven"
    );
    // With amount = 0 the call already stops at `positive`, so `floor_ok` can't be broken.
    assert_eq!(status("caller.call(withdraw).requires.floorOk"), "proven");
}

/// A `requires` fact from a call on one branch must not help the other branch, and repeated
/// calls to the same function get distinct names.
#[test]
fn call_facts_stay_on_their_branch() {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/cases/call_branches.vv");
    let (_, r, _) = check(&file, &scratch("branches"), &[]);
    let status = |name: &str| {
        r["obligations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|o| o["obligation"] == name)
            .unwrap_or_else(|| panic!("missing {name}: {r:#}"))["status"]
            .clone()
    };
    assert_eq!(status("f.call(needPos).requires.r0"), "proven");
    assert_eq!(status("f.call(needPos)#2.requires.r0"), "disproven");
}

/// `verve compare`: the overdraft change from plan.md's first demo. Every claim is either a
/// checked proof or an example the interpreter confirmed against both contracts.
#[test]
fn compare_overdraft_change() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/compare");
    let out = Command::new(BIN)
        .args(["compare"])
        .arg(dir.join("withdraw_old.vv"))
        .arg(dir.join("withdraw_new.vv"))
        .args(["withdraw", "--json"])
        .env("VERVE_EVIDENCE", scratch("compare"))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "a weakened rule must fail");
    let r: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(r["verdict"], "weakened", "{r:#}");
    assert_eq!(r["newly_allowed_inputs"]["status"], "some");
    assert_eq!(r["newly_rejected_inputs"]["status"], "none");
    let clause = |list: &str, name: &str| {
        r[list]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["clause"] == name)
            .unwrap_or_else(|| panic!("missing {name}"))
            .clone()
    };
    let lost = clause("old_guarantees", "ensures.neverNegative");
    assert_eq!(lost["status"], "weakened");
    assert!(lost["result"][1].as_i64().unwrap() < 0, "{lost}");
    assert_eq!(
        clause("old_guarantees", "ensures.rejectUnchanged")["status"],
        "kept"
    );
    assert_eq!(
        clause("old_guarantees", "ensures.acceptExactlyWhenCovered")["status"],
        "weakened"
    );
    assert_eq!(
        clause("new_guarantees", "ensures.debitOnAccept")["status"],
        "already_implied"
    );
    assert_eq!(
        clause("new_guarantees", "ensures.acceptExactlyWithinLimit")["status"],
        "new"
    );

    // A version compared with itself is the same.
    let same = Command::new(BIN)
        .args(["compare"])
        .arg(dir.join("withdraw_new.vv"))
        .arg(dir.join("withdraw_new.vv"))
        .args(["withdraw", "--json"])
        .env("VERVE_EVIDENCE", scratch("compare-same"))
        .output()
        .unwrap();
    assert_eq!(same.status.code(), Some(0));
    let s: Value = serde_json::from_slice(&same.stdout).unwrap();
    assert_eq!(s["verdict"], "same", "{s:#}");
}

fn compare_json(old: &str, new: &str, func: &str, ev: &Path) -> (i32, Value) {
    let dir = scratch(&format!(
        "cmp-{}",
        ev.file_name().unwrap().to_str().unwrap()
    ));
    let (o, n) = (dir.join("old.vv"), dir.join("new.vv"));
    std::fs::write(&o, old).unwrap();
    std::fs::write(&n, new).unwrap();
    let out = Command::new(BIN)
        .arg("compare")
        .arg(&o)
        .arg(&n)
        .args([func, "--json"].into_iter().filter(|a| !a.is_empty()))
        .env("VERVE_EVIDENCE", ev)
        .output()
        .unwrap();
    (
        out.status.code().unwrap_or(-1),
        serde_json::from_slice(&out.stdout).unwrap_or(Value::Null),
    )
}

/// Narrower inputs are a weakening for callers; adding a guarantee is a strengthening.
#[test]
fn compare_narrower_and_stronger() {
    let base = "fn f(x: i64) -> i64\n    requires r0: x >= 0\n    ensures e0: result >= 0\n{ x }\n";
    let narrower = "fn f(x: i64) -> i64\n    requires r0: x >= 0 && x <= 10\n    ensures e0: result >= 0\n{ x }\n";
    let stronger = "fn f(x: i64) -> i64\n    requires r0: x >= 0\n    ensures e0: result >= 0\n    ensures e1: result == x\n{ x }\n";
    let (code, r) = compare_json(base, narrower, "f", &scratch("narrow"));
    assert_eq!(
        (code, r["verdict"].as_str()),
        (1, Some("weakened")),
        "{r:#}"
    );
    assert_eq!(r["newly_rejected_inputs"]["status"], "some");
    assert!(r["newly_rejected_inputs"]["inputs"]["x"].as_i64().unwrap() > 10);
    let (code, r) = compare_json(base, stronger, "f", &scratch("strong"));
    assert_eq!(
        (code, r["verdict"].as_str()),
        (0, Some("strengthened")),
        "{r:#}"
    );
    assert_eq!(r["new_guarantees"][1]["status"], "new");
    // A differently worded clause the old ones imply is "already_implied", and a stronger old
    // clause dropped for a weaker new one is "weakened".
    let looser =
        "fn f(x: i64) -> i64\n    requires r0: x >= 0\n    ensures e0: result >= -1\n{ x }\n";
    let (code, r) = compare_json(base, looser, "f", &scratch("looser"));
    assert_eq!(
        (code, r["verdict"].as_str()),
        (1, Some("weakened")),
        "{r:#}"
    );
    assert_eq!(r["new_guarantees"][0]["status"], "already_implied");
    assert_eq!(r["old_guarantees"][0]["status"], "weakened");
    assert_eq!(r["old_guarantees"][0]["result"], -1);
}

/// A forged stored model must never become a compare example.
#[test]
fn compare_rejects_forged_examples() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/compare");
    let old = std::fs::read_to_string(dir.join("withdraw_old.vv")).unwrap();
    let new = std::fs::read_to_string(dir.join("withdraw_new.vv")).unwrap();
    let ev = scratch("cmp-forged");
    let (code, _) = compare_json(&old, &new, "withdraw", &ev);
    assert_eq!(code, 1);
    for e in std::fs::read_dir(&ev).unwrap() {
        let p = e.unwrap().path();
        if p.extension().is_some_and(|x| x == "model") {
            std::fs::write(&p, forged_model(&p.with_extension("smt2"))).unwrap();
        }
    }
    let (code, r) = compare_json(&old, &new, "withdraw", &ev);
    assert_eq!((code, r["verdict"].as_str()), (1, Some("unknown")), "{r:#}");
    let text = r.to_string();
    for word in ["\"weakened\"", "\"some\"", "\"new\""] {
        assert!(!text.contains(word), "forged example in {r:#}");
    }
}

/// plan.md "Testing the spec": the approved withdraw contract catches seven broken bodies, each
/// with a replayed counterexample on an `ensures` clause (not just an overflow). The control,
/// with the exact-debit rule removed, lets "accept without debiting" verify.
#[test]
fn spec_catches_seven_broken_withdrawals() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/spec");
    let (_, r, _) = check(&dir.join("withdraw_mutants.vv"), &scratch("mutants"), &[]);
    let obls = r["obligations"].as_array().unwrap();
    let func = |name: &str| {
        r["functions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["name"] == name)
            .unwrap_or_else(|| panic!("missing {name}"))["status"]
            .clone()
    };
    assert_eq!(func("withdraw"), "proven", "{r:#}");
    for m in [
        "alwaysAccept",
        "alwaysReject",
        "rejectAtFloor",
        "extraCent",
        "changeOnReject",
        "acceptNoDebit",
        "debitTwice",
    ] {
        let caught = obls.iter().any(|o| {
            let name = o["obligation"].as_str().unwrap();
            name.starts_with(&format!("{m}.ensures."))
                && !name.ends_with(".premise")
                && o["status"] == "disproven"
                && o["replayed"] == true
        });
        assert!(caught, "{m} was not caught by an ensures clause: {r:#}");
    }
    let (_, c, _) = check(&dir.join("withdraw_control.vv"), &scratch("control"), &[]);
    assert_eq!(c["functions"][0]["status"], "proven", "{c:#}");
}

/// `verve compare OLD NEW` with no function name checks every function in OLD. A removed
/// function or a changed signature counts as weakened.
#[test]
fn compare_whole_file() {
    let old = "fn f(x: i64) -> i64\n    ensures e0: result == x\n{ x }\n\
               fn g(x: i64) -> i64\n    ensures e0: result >= x\n{ x }\n\
               fn h(x: i64) -> i64 { x }\n";
    let same = "fn f(x: i64) -> i64\n    ensures e0: result == x\n{ x }\n\
                fn g(y: i64) -> i64\n    ensures e0: result >= y\n    ensures e1: result == y\n{ y }\n\
                fn h(x: i64) -> i64 { x }\n\
                fn extra(x: i64) -> i64 { x }\n";
    let (code, r) = compare_json(old, same, "", &scratch("whole-ok"));
    assert_eq!((code, &r["ok"]), (0, &json!(true)), "{r:#}");
    assert_eq!(r["functions"].as_array().unwrap().len(), 3);
    assert_eq!(r["functions"][1]["verdict"], "strengthened");

    let broken = "fn f(x: i64) -> bool { true }\n\
                  fn g(x: i64) -> i64\n    ensures e0: result >= x\n{ x }\n";
    let (code, r) = compare_json(old, broken, "", &scratch("whole-bad"));
    assert_eq!((code, &r["ok"]), (1, &json!(false)), "{r:#}");
    let verdict = |i: usize| r["functions"][i]["verdict"].clone();
    assert_eq!(
        (verdict(0), verdict(1), verdict(2)),
        (json!("weakened"), json!("same"), json!("weakened"))
    );
    assert_eq!(r["functions"][2]["message"], "removed");
}

/// plan.md demo step 3: two approved rules can't both hold on a valid input. The verifier
/// proves no result works there and names every clause in the conflict.
#[test]
fn inconsistent_contract_names_the_conflict() {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/cases/inconsistent.vv");
    let (code, r, _) = check(&file, &scratch("inconsistent"), &[]);
    assert_eq!(code, 1);
    let d = r["obligations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["obligation"] == "withdraw.consistency")
        .unwrap_or_else(|| panic!("{r:#}"))
        .clone();
    assert_eq!(d["status"], "inconsistent");
    assert_eq!(d["inputs"], json!({"balance": 0, "amount": 1}));
    assert_eq!(
        d["conflict"],
        json!([
            "ensures.neverNegative",
            "ensures.oneFromZero",
            "ensures.debitOnAccept"
        ])
    );
    let entry = |name: &str| {
        r["obligations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|o| o["obligation"] == name)
            .unwrap_or_else(|| panic!("missing {name}: {r:#}"))
            .clone()
    };
    // Not only the first counterexample is tried: x = 0 has a valid result, x = 1 doesn't.
    assert_eq!(
        entry("laterConflict.consistency")["inputs"],
        json!({"x": 1})
    );
    // Dropping one of two identical clauses doesn't help, so only the lone opposite is listed.
    assert_eq!(
        entry("twice.consistency")["conflict"],
        json!(["ensures.e2"])
    );
    assert_eq!(entry("twice.consistency")["conflict_unknown"], json!([]));

    // Without the solver and with the model for dropping `ensures[2]` gone, that clause must be
    // reported as unsettled, never silently left out of `conflict`.
    let ev = scratch("inconsistent-nosolver");
    let (_, first, _) = check(&file, &ev, &[]);
    let hashes: Vec<String> = first["obligations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["hash"].as_str().unwrap().to_string())
        .collect();
    for e in std::fs::read_dir(&ev).unwrap() {
        let path = e.unwrap().path();
        let stem = path.file_stem().unwrap().to_str().unwrap().to_string();
        if path.extension().is_some_and(|x| x == "model") && !hashes.contains(&stem) {
            std::fs::remove_file(&path).unwrap(); // only the drop-one-clause models
        }
    }
    let (_, r2, _) = check(&file, &ev, &["--no-solver"]);
    let twice = r2["obligations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["obligation"] == "twice.consistency")
        .unwrap_or_else(|| panic!("{r2:#}"))
        .clone();
    assert_eq!(twice["conflict"], json!([]), "{twice:#}");
    assert_eq!(
        twice["conflict_unknown"],
        json!(["ensures.e2"]),
        "{twice:#}"
    );
    // A plain code bug under a consistent contract gets no consistency entry.
    assert!(
        !r["obligations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|o| o["obligation"] == "okButWrong.consistency")
    );
}

/// plan.md "First demo", end to end through the CLI: each step's files and the outputs the AI
/// relies on. Step files are in tests/demo; the before/after contracts are tests/compare.
#[test]
fn overdraft_demo_end_to_end() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let old = root.join("tests/compare/withdraw_old.vv");
    let new = root.join("tests/compare/withdraw_new.vv");
    let run = |file: &Path, args: &[&str]| {
        let out = Command::new(BIN)
            .arg("run")
            .arg(file)
            .arg("withdraw")
            .arg("--")
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    };
    let funcs = |r: &Value| -> Vec<(String, String)> {
        r["functions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| {
                (
                    f["name"].as_str().unwrap().into(),
                    f["status"].as_str().unwrap().into(),
                )
            })
            .collect()
    };

    // Step 1: can't go negative, and every covered withdrawal succeeds. Proven; $1 (100
    // cents) from $0 fails and leaves the balance alone.
    let (code, r, _) = check(&old, &scratch("demo1"), &[]);
    assert_eq!(code, 0, "{r:#}");
    assert_eq!(run(&old, &["0", "100"]), "(false, 0)");

    // Step 2: a $50 floor alone still lets the program reject every overdraft. Nothing in the
    // contract is broken, but the verifier flags it: the accept rule never fires (vacuous).
    let (_, r, _) = check(
        &root.join("tests/demo/step2_floor_only.vv"),
        &scratch("demo2"),
        &[],
    );
    assert!(
        funcs(&r)
            == vec![
                ("withdraw".into(), "proven".into()),
                ("rejectAllOverdrafts".into(), "vacuous".into())
            ],
        "{r:#}"
    );

    // Step 3: "$1 from $0 must succeed" conflicts with the approved rules.
    let (_, r, _) = check(
        &root.join("tests/demo/step3_conflict.vv"),
        &scratch("demo3"),
        &[],
    );
    assert_eq!(funcs(&r), vec![("withdraw".into(), "inconsistent".into())]);
    // Success would leave -$1, breaking "never negative": dropping that rule, the debit rule
    // or the new requirement each fixes it; dropping "accept when covered" doesn't.
    let consistency = r["obligations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["status"] == "inconsistent")
        .unwrap()
        .clone();
    assert_eq!(consistency["inputs"], json!({"balance": 0, "amount": 100}));
    assert_eq!(
        consistency["conflict"],
        json!([
            "ensures.debitOnAccept",
            "ensures.neverNegative",
            "ensures.oneDollarFromZero"
        ])
    );
    assert_eq!(consistency["conflict_unknown"], json!([]));

    // Step 4: the approved replacement is proven, and compare shows what changed: newly
    // allowed balances, the dropped "never negative" rule, and the new accept rule.
    let ev = scratch("demo4");
    let (code, r, _) = check(&new, &ev, &[]);
    assert_eq!(code, 0, "{r:#}");
    let (code, c) = compare_json(
        &std::fs::read_to_string(&old).unwrap(),
        &std::fs::read_to_string(&new).unwrap(),
        "withdraw",
        &scratch("demo4-compare"),
    );
    assert_eq!((code, c["verdict"].as_str()), (1, Some("weakened")));
    assert_eq!(c["newly_allowed_inputs"]["status"], "some");

    // Step 5: the edge-case table on the interpreter, then the proofs replayed without the
    // solver from the evidence step 4 stored.
    for (start, amount, want) in [
        ("0", "100", "(true, -100)"),
        ("0", "5000", "(true, -5000)"),
        ("0", "5001", "(false, 0)"),
        ("-4900", "100", "(true, -5000)"),
        ("-5000", "9223372036854775807", "(false, -5000)"),
    ] {
        assert_eq!(run(&new, &[start, amount]), want, "{start} - {amount}");
    }
    let (code, r, _) = check(&new, &ev, &["--no-solver"]);
    assert_eq!(code, 0, "{r:#}");
    assert!(
        r["obligations"]
            .as_array()
            .unwrap()
            .iter()
            .all(|o| o["status"] == "proven" && o["cached"] == true),
        "{r:#}"
    );
}

/// `verve report OLD NEW`: contract changes, callers of changed contracts, old versus new
/// behavior on the examples, and proof reuse on a second run.
#[test]
fn change_report() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/report");
    let ev = scratch("report");
    let report = || {
        let out = Command::new(BIN)
            .arg("report")
            .arg(dir.join("old.vv"))
            .arg(dir.join("new.vv"))
            .arg("--json")
            .env("VERVE_EVIDENCE", &ev)
            .output()
            .unwrap();
        let r: Value = serde_json::from_slice(&out.stdout).unwrap();
        (out.status.code(), r)
    };
    let (code, r) = report();
    assert_eq!((code, &r["ok"]), (Some(1), &json!(false)), "{r:#}");
    assert_eq!(r["contracts"][0]["verdict"], "weakened");
    assert_eq!(r["contracts"][1]["verdict"], "same");
    // take_ten's own contract didn't change, but it calls withdraw, whose contract did; after
    // the change it can never be rejected, so its rejection rule is vacuous.
    assert_eq!(
        r["affected_callers"],
        json!([{
            "function": "takeTen",
            "calls": [{"callee": "withdraw", "verdict": "weakened"}],
            "status": "vacuous"
        }])
    );
    assert!(
        r["behavior"].as_array().unwrap().contains(&json!({
            "function": "withdraw",
            "inputs": {"balance": 0, "amount": 1},
            "old": [false, 0],
            "new": [true, -1],
        })),
        "{r:#}"
    );
    assert_eq!(r["check"]["open_obligations"].as_array().unwrap().len(), 1);
    let (_, again) = report();
    assert_eq!(again["check"]["reused_proofs"], again["check"]["proofs"]);
    assert!(again["check"]["proofs"].as_u64().unwrap() > 0);

    // NEW has an unfinished body: not ok, and the hole is listed. An example the new
    // `requires` allows runs into the hole and says "unfinished".
    let tmp = scratch("report-hole");
    let old = "fn f(x: i64) -> i64\n    requires r0: x >= 0\n    ensures e0: result >= 0\n{ x }\n";
    let new =
        "fn f(x: i64) -> i64\n    requires r0: x >= 0\n    ensures e0: result >= 1\n{ todo }\n";
    std::fs::write(tmp.join("old.vv"), old).unwrap();
    std::fs::write(tmp.join("new.vv"), new).unwrap();
    let run_report = |a: &str, b: &str| {
        let out = Command::new(BIN)
            .arg("report")
            .arg(tmp.join(a))
            .arg(tmp.join(b))
            .arg("--json")
            .env("VERVE_EVIDENCE", &tmp)
            .output()
            .unwrap();
        let r: Value = serde_json::from_slice(&out.stdout).unwrap();
        (out.status.code(), r)
    };
    let (code, r) = run_report("old.vv", "new.vv");
    assert_eq!((code, &r["ok"]), (Some(1), &json!(false)), "{r:#}");
    assert_eq!(r["check"]["holes"].as_array().unwrap().len(), 1, "{r:#}");
    assert_eq!(r["behavior"][0]["new"], "unfinished", "{r:#}");

    // Same contract, broken body: the checker's counterexample shows up as behavior.
    std::fs::write(
        tmp.join("zero.vv"),
        "fn f(x: i64) -> i64\n    requires r0: x >= 0\n    ensures e0: result >= 0\n    ensures e1: result == x\n{ 0 }\n",
    )
    .unwrap();
    std::fs::write(
        tmp.join("ident.vv"),
        "fn f(x: i64) -> i64\n    requires r0: x >= 0\n    ensures e0: result >= 0\n    ensures e1: result == x\n{ x }\n",
    )
    .unwrap();
    let (code, r) = run_report("ident.vv", "zero.vv");
    assert_eq!((code, &r["ok"]), (Some(1), &json!(false)), "{r:#}");
    assert_eq!(r["contracts"][0]["verdict"], "same");
    let b = &r["behavior"][0];
    assert!(b["old"] != b["new"] && b["new"] == 0, "{r:#}");

    // A changed parameter type: no cross-version replay (it would mix types), no crash.
    std::fs::write(
        tmp.join("int.vv"),
        "fn f(x: i64) -> bool\n    ensures e0: result == (x > 0)\n{ x > 0 }\n",
    )
    .unwrap();
    std::fs::write(
        tmp.join("bool.vv"),
        "fn f(x: bool) -> bool\n    ensures e0: result == !x\n{ x }\n",
    )
    .unwrap();
    let (code, r) = run_report("int.vv", "bool.vv");
    assert_eq!(code, Some(1), "{r:#}");
    assert_eq!(r["contracts"][0]["verdict"], "weakened");
    assert_eq!(r["behavior"], json!([]));

    // A caller that now uses a newly added helper is listed as affected.
    std::fs::write(
        tmp.join("plain.vv"),
        "fn g(x: i64) -> i64\n    requires r0: x >= 0 && x <= 10\n{ x }\n",
    )
    .unwrap();
    std::fs::write(
        tmp.join("helper.vv"),
        "fn h(x: i64) -> i64\n    requires r0: x >= 0 && x <= 10\n    ensures e0: result == x\n{ x }\n\
         fn g(x: i64) -> i64\n    requires r0: x >= 0 && x <= 10\n{ h(x) }\n",
    )
    .unwrap();
    let (_, r) = run_report("plain.vv", "helper.vv");
    assert_eq!(r["added_functions"], json!(["h"]), "{r:#}");
    assert_eq!(
        r["affected_callers"],
        json!([{"function": "g", "calls": [{"callee": "h", "verdict": "added"}], "status": "proven"}]),
        "{r:#}"
    );

    // The reverse: the helper is removed and g rewritten; g is still listed.
    let (_, r) = run_report("helper.vv", "plain.vv");
    assert_eq!(
        r["affected_callers"],
        json!([{"function": "g", "calls": [{"callee": "h", "verdict": "removed"}], "status": "proven"}]),
        "{r:#}"
    );

    // Identical files: nothing changed, ok.
    let (code, r) = run_report("old.vv", "old.vv");
    assert_eq!((code, &r["ok"]), (Some(0), &json!(true)), "{r:#}");
}

/// `verve mutants`: the full withdraw contract kills every one-spot change to the code; the
/// floor-only contract (demo step 2) lets a changed comparison through, pointing at the
/// missing "accept when covered" rule.
#[test]
fn mutants_point_at_missing_rules() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let run = |file: &str, func: &str| {
        let out = Command::new(BIN)
            .arg("mutants")
            .arg(root.join(file))
            .args([func, "--json"])
            .env("VERVE_EVIDENCE", scratch("mutants-cmd"))
            .output()
            .unwrap();
        let r: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
        (out.status.code(), r)
    };
    let (code, r) = run("examples/withdraw.vv", "withdraw");
    assert_eq!((code, &r["not_killed"]), (Some(0), &json!(0)), "{r:#}");
    assert!(r["mutants"].as_u64().unwrap() >= 10, "{r:#}");

    let (code, r) = run("tests/demo/step2_floor_only.vv", "withdraw");
    assert_eq!(code, Some(1), "{r:#}");
    let survivors: Vec<&Value> = r["results"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["outcome"] == "survived")
        .collect();
    assert_eq!(survivors.len(), 1, "{r:#}");
    assert_eq!(survivors[0]["change"], "<= -> <");
    assert_eq!(survivors[0]["at"], "amount <= balance");

    // A function resting on a broken callee is only conditional: no mutants.
    let (code, _) = run("tests/mutants/edges.vv", "f");
    assert_eq!(code, Some(2));
    // A constant at the edge of i64 is only nudged inward.
    let (_, r) = run("tests/mutants/edges.vv", "big");
    assert_eq!(r["mutants"], 1, "{r:#}");
    assert_eq!(
        r["results"][0]["change"],
        "9223372036854775807 -> 9223372036854775806"
    );
}

/// `verve context`: the function, its open obligations, callee contracts (never bodies) and
/// callers, within a token budget; what doesn't fit is listed by name.
#[test]
fn context_within_budget() {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/report/new.vv");
    let run = |func: &str, budget: &str| {
        let out = Command::new(BIN)
            .arg("context")
            .arg(&file)
            .args([func, budget, "--json"])
            .env("VERVE_EVIDENCE", scratch("context"))
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    let kinds = |r: &Value, list: &str| -> Vec<(String, String)> {
        r[list]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| {
                (
                    i["kind"].as_str().unwrap().into(),
                    i["name"].as_str().unwrap().into(),
                )
            })
            .collect()
    };
    let r = run("takeTen", "--budget=4000");
    let all = kinds(&r, "items");
    assert!(all.contains(&("callee".into(), "withdraw".into())), "{r:#}");
    assert!(
        all.contains(&("open".into(), "takeTen.ensures.e0.premise".into())),
        "{r:#}"
    );
    let text = r["items"].to_string();
    assert!(
        text.contains("acceptExactlyWithinLimit"),
        "callee contract shown"
    );
    assert!(
        !text.contains("amount - 5000"),
        "callee body never shown: {r:#}"
    );
    assert_eq!(r["left_out"], json!([]));

    assert!(r["tokens"].as_u64() <= Some(4000) && r["over_budget"] == false);

    // The budget holds for the real plain-text output (about 4 characters a token).
    let plain = |budget: &str| {
        let out = Command::new(BIN)
            .arg("context")
            .arg(&file)
            .args(["takeTen", budget])
            .env("VERVE_EVIDENCE", scratch("context-plain"))
            .output()
            .unwrap();
        out.stdout.len().div_ceil(4)
    };
    for budget in [100, 150, 4000] {
        assert!(
            plain(&format!("--budget={budget}")) <= budget,
            "budget {budget}"
        );
    }

    let r = run("takeTen", "--budget=100");
    assert_eq!(kinds(&r, "items")[0], ("contract".into(), "takeTen".into()));
    assert!(
        kinds(&r, "left_out").contains(&("callee".into(), "withdraw".into())),
        "{r:#}"
    );
    assert!(
        r["tokens"].as_u64() <= Some(100) && r["over_budget"] == false,
        "{r:#}"
    );
    // Too small even for the contract: it still goes in, and the output says so.
    let r = run("takeTen", "--budget=0");
    assert_eq!(kinds(&r, "items"), [("contract".into(), "takeTen".into())]);
    assert_eq!(r["over_budget"], true);

    let r = run("withdraw", "--budget=4000");
    assert!(
        kinds(&r, "items")
            .iter()
            .any(|(k, n)| k == "caller" && n.starts_with("takeTen:"))
    );

    // A callee's contract never carries text from its body, not even a comment.
    let tmp = scratch("context-comment");
    let file2 = tmp.join("c.vv");
    std::fs::write(
        &file2,
        "fn g(x: i64) -> i64\n    ensures e0: result == x\n{ // secret plan\n    x\n}\n\
         fn k(x: i64) -> i64 // a { in a comment\n    ensures e0: if x > 0 { result == x } else { true }\n{ x }\n\
         fn h(x: i64) -> i64 {\n    // also secret\n    k(g(x))\n}\n",
    )
    .unwrap();
    let out = Command::new(BIN)
        .arg("context")
        .arg(&file2)
        .args(["h", "--json"])
        .env("VERVE_EVIDENCE", &tmp)
        .output()
        .unwrap();
    let r: Value = serde_json::from_slice(&out.stdout).unwrap();
    let callee = |name: &str| {
        r["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["kind"] == "callee" && i["name"] == name)
            .unwrap()["text"]
            .clone()
    };
    assert_eq!(
        callee("g"),
        "fn g(x: i64) -> i64\n    ensures e0: result == x"
    );
    // Braces in a comment or inside a clause don't cut the contract short.
    assert_eq!(
        callee("k"),
        "fn k(x: i64) -> i64 // a { in a comment\n    ensures e0: if x > 0 { result == x } else { true }"
    );
    assert_eq!(r["items"][0]["text"], "fn h(x: i64) -> i64");

    // A failure inside a callee is named, not shown; a short item that costs less than its
    // left-out line is kept.
    std::fs::write(
        &file2,
        "fn g() -> i64 { 42 / 0 }\nfn f() -> i64\n    ensures e0: false\n{ g() }\nfn t() -> i64 { todo }\n",
    )
    .unwrap();
    let ctx = |func: &str, budget: &str| {
        let out = Command::new(BIN)
            .arg("context")
            .arg(&file2)
            .args([func, budget])
            .env("VERVE_EVIDENCE", &tmp)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        out.stdout
    };

    let text = String::from_utf8(ctx("f", "--budget=4000")).unwrap();
    assert!(
        text.contains("fails inside `g`") && !text.contains("42 / 0"),
        "{text}"
    );
    let small = ctx("t", "--budget=22");
    assert!(
        small.len().div_ceil(4) <= 22,
        "{}",
        String::from_utf8_lossy(&small)
    );
    assert!(!String::from_utf8_lossy(&small).contains("left out"));

    // Byte-exact choices: omitting the body fits exactly where keeping it wouldn't.
    std::fs::write(
        &file2,
        "fn ff() -> i64 { if true {todo}else{0} }\nfn g() -> i64 { ff() }\n",
    )
    .unwrap();
    assert!(ctx("ff", "--budget=34").len().div_ceil(4) <= 34);
    // Many callers: the left-out lines shrink to one line of counts to fit.
    let mut many = String::from("fn h(x: i64) -> i64\n    requires r0: x >= 0 && x <= 10\n{ x }\n");
    for i in 0..40 {
        many +=
            &format!("fn c{i}(x: i64) -> i64\n    requires r0: x >= 0 && x <= 10\n{{ h(x) }}\n");
    }
    std::fs::write(&file2, many).unwrap();
    let out = String::from_utf8(ctx("h", "--budget=60")).unwrap();
    assert!(out.len().div_ceil(4) <= 60, "{out}");
    assert!(out.contains("caller (use --json for names)"), "{out}");

    // Naming one left-out item can be shorter than the count line: both are weighed.
    std::fs::write(
        &file2,
        "fn f() -> i64 { g() }\nfn g() -> i64\n    ensures e0: result == 0\n{ 0 }\n",
    )
    .unwrap();
    let out = String::from_utf8(ctx("f", "--budget=23")).unwrap();
    assert!(
        out.len().div_ceil(4) <= 23 && !out.contains("over budget"),
        "{out}"
    );
    // An inconsistent contract's entry names the conflicting clauses.
    std::fs::write(
        &file2,
        "fn f(x: i64) -> i64\n    ensures a: result == 1\n    ensures b: result == 2\n{ 1 }\n",
    )
    .unwrap();
    let out = String::from_utf8(ctx("f", "--budget=4000")).unwrap();
    assert!(
        out.contains(r#"conflict ["ensures.a","ensures.b"]"#),
        "{out}"
    );
    // A bad budget is a usage error, not the default.
    let bad = Command::new(BIN)
        .arg("context")
        .arg(&file2)
        .args(["f", "--budget=-1"])
        .output()
        .unwrap();
    assert_eq!(bad.status.code(), Some(2));
}

/// A contract clause includes "it has a value": dropping `1 / result == 1 || true` drops the
/// promise `result != 0`, and a `requires` that divides by `y` already demands `y != 0`.
/// A replayed contract divisor never blames a callee for a division that never ran.
#[test]
fn contract_division_meaning() {
    let ev = scratch("contract-div");
    let (code, r) = compare_json(
        "fn f() -> i64\n    ensures e0: 1 / result == 1 || true\n{ 1 }\n",
        "fn f() -> i64\n{ 0 }\n",
        "f",
        &ev,
    );
    assert_eq!((code, &r["verdict"]), (1, &json!("weakened")), "{r:#}");
    assert_eq!(r["old_guarantees"][0]["result"], 0, "{r:#}");
    let (code, r) = compare_json(
        "fn f(x: i64, y: i64) -> i64\n    requires r0: y != 0\n    requires r1: x / y > 0\n{ 0 }\n",
        "fn f(x: i64, y: i64) -> i64\n    requires r0: x / y > 0\n{ 0 }\n",
        "f",
        &ev,
    );
    assert_eq!((code, &r["verdict"]), (0, &json!("same")), "{r:#}");

    let file = scratch("contract-div-file").join("w.vv");
    std::fs::write(
        &file,
        "fn h(x: i64) -> i64\n    ensures e0: result == x\n{ x }\n\
         fn f() -> i64\n    ensures e0: 1 / (1 / 0) == 0\n{ h(0) }\n",
    )
    .unwrap();
    let (_, report, _) = check(&file, &ev, &[]);
    let ob = |report: &Value, name: &str| {
        report["obligations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|o| o["obligation"] == name)
            .unwrap_or_else(|| panic!("{name}: {report:#}"))
            .clone()
    };
    assert_eq!(ob(&report, "f.divisor[0]")["status"], "disproven");
    assert_eq!(ob(&report, "f.divisor[0]")["replayed"], true);
    assert_ne!(
        ob(&report, "f.divisor[1]")["status"],
        "disproven",
        "{report:#}"
    );

    // A caller may rely on a callee's clause having a value: `h` can't return 0.
    std::fs::write(
        &file,
        "fn h() -> i64\n    ensures e0: 1 / result == 1 || true\n{ 1 }\n\
         fn f() -> i64\n    ensures e0: result == 0 ==> result >= 0\n{ h() }\n",
    )
    .unwrap();
    let (_, report, _) = check(&file, &ev, &[]);
    assert_eq!(
        statuses(&report),
        [
            ("h".into(), "proven".into()),
            ("f".into(), "vacuous".into())
        ]
    );

    // A later divisor in a clause may assume the earlier ones (in evaluation order) held.
    std::fs::write(
        &file,
        "fn h() -> i64\n{ 1 }\nfn f() -> i64\n    ensures e0: 1 / (result / result) == 1\n{ h() }\n",
    )
    .unwrap();
    let (_, report, _) = check(&file, &ev, &[]);
    assert_eq!(
        ob(&report, "f.divisor[1]")["status"],
        "proven",
        "{report:#}"
    );
    // Consistency reads clauses the same way: no result is 0 and has `1 / result`.
    std::fs::write(
        &file,
        "fn f(x: i64) -> i64\n    requires r0: x >= 0\n    ensures e0: result == 0\n    ensures e1: 1 / result == 1 || true\n{ 5 }\n",
    )
    .unwrap();
    let (_, report, _) = check(&file, &ev, &[]);
    assert_eq!(
        ob(&report, "f.consistency")["conflict"],
        json!(["ensures.e0", "ensures.e1"])
    );
    // Also when the only replayed failure is the divisor (the body returns 0).
    std::fs::write(
        &file,
        "fn f(x: i64) -> i64\n    requires r0: x >= 0\n    ensures e0: result == 0\n    ensures e1: 1 / result == 1 || true\n{ 0 }\n",
    )
    .unwrap();
    let (_, report, _) = check(&file, &ev, &[]);
    assert_eq!(
        statuses(&report),
        [("f".into(), "inconsistent".into())],
        "{report:#}"
    );
    // A premise with no value on every run is not reachable.
    std::fs::write(
        &file,
        "fn f() -> i64\n    ensures e0: 1 / result == 1 ==> true\n{ 0 }\n",
    )
    .unwrap();
    let (_, report, _) = check(&file, &ev, &[]);
    assert_eq!(
        ob(&report, "f.ensures.e0.premise")["status"],
        "vacuous",
        "{report:#}"
    );
    // Per clause, `1 / result == 1 || true` promises `result != 0` by itself.
    let (code, r) = compare_json(
        "fn f() -> i64\n    ensures e0: result > 0\n    ensures e1: 1 / result == 1 || true\n{ 1 }\n",
        "fn f() -> i64\n{ 1 }\n",
        "f",
        &ev,
    );
    assert_eq!(code, 1);
    assert_eq!(r["old_guarantees"][1]["status"], "weakened", "{r:#}");

    // A later clause's divisor may assume the earlier clauses had values.
    std::fs::write(
        &file,
        "fn h() -> i64\n{ 0 }\nfn f() -> i64\n    ensures e0: 1 / result == 1 || true\n    ensures e1: 1 / result == 1 || true\n{ h() }\n",
    )
    .unwrap();
    let (_, report, _) = check(&file, &ev, &[]);
    assert_eq!(ob(&report, "f.divisor[0]")["status"], "disproven");
    assert_eq!(
        ob(&report, "f.divisor[1]")["status"],
        "proven",
        "{report:#}"
    );
    // A call whose callee `requires` divides by zero breaks that clause, and replays.
    std::fs::write(
        &file,
        "fn h(y: i64) -> i64\n    requires r0: 1 / y == 1 || true\n{ 0 }\nfn f() -> i64\n{ h(0) }\n",
    )
    .unwrap();
    let (_, report, _) = check(&file, &ev, &[]);
    let call = ob(&report, "f.call(h).requires.r0");
    assert_eq!(
        (&call["status"], &call["replayed"]),
        (&json!("disproven"), &json!(true))
    );
    // Exact contract math: MIN % -1 is 0 even at the interpreter's i128 limit.
    std::fs::write(
        &file,
        "fn f(x: i64) -> i64\n    requires r0: (x * x * -2) % -1 == 0\n{ 7 }\n",
    )
    .unwrap();
    let out = Command::new(BIN)
        .arg("run")
        .arg(&file)
        .args(["f", "-9223372036854775808"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "7", "{out:?}");

    // Each dividing clause is named, not copied into the next: many clauses stay small.
    let many = format!(
        "fn f() -> i64\n{}{{ 1 }}\n",
        (0..28)
            .map(|i| format!("    ensures e{i}: result / 2 == 0\n"))
            .collect::<String>()
    );
    let (code, r) = compare_json(&many, "fn f() -> i64\n{ 1 }\n", "f", &ev);
    assert_eq!((code, &r["verdict"]), (1, &json!("weakened")), "{r:#}");
}

/// `verve why`: the facts a proven obligation needs, each needed (checked by re-proving
/// without it), and the ones it doesn't.
#[test]
fn why_names_needed_facts() {
    let ev = scratch("why");
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let why = |file: &str, ob: &str| {
        Command::new(BIN)
            .arg("why")
            .arg(root.join(file))
            .args([ob, "--json"])
            .env("VERVE_EVIDENCE", &ev)
            .output()
            .unwrap()
    };
    let names = |r: &Value, k: &str| -> Vec<String> {
        r[k].as_array()
            .unwrap()
            .iter()
            .map(|i| i["name"].as_str().unwrap().to_string())
            .collect()
    };
    // The floor-only withdraw still has `startOk`, which no proof of its own needs.
    let out = why("tests/demo/step2_floor_only.vv", "withdraw.range[0]");
    assert!(out.status.success(), "{out:?}");
    let r: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        names(&r, "needed"),
        ["parameter types", "requires.positive"]
    );
    assert_eq!(names(&r, "not_needed"), ["requires.startOk"]);

    // A caller's proof names the exact callee guarantee it uses.
    let out = why("tests/report/new.vv", "takeTen.ensures.e0");
    let r: Value = serde_json::from_slice(&out.stdout).unwrap();
    let needed = names(&r, "needed");
    assert!(
        needed.contains(&"call(withdraw).ensures.rejectUnchanged".to_string()),
        "{r:#}"
    );
    assert!(
        !needed.contains(&"call(withdraw).ensures.debitOnAccept".to_string()),
        "{r:#}"
    );
    assert!(
        names(&r, "not_needed").contains(&"requires.r0".to_string()),
        "{r:#}"
    );

    // A contract divisor's proof names the earlier clause that guards it.
    let file = ev.join("wy.vv");
    std::fs::create_dir_all(&ev).unwrap();
    std::fs::write(
        &file,
        "fn f(x: i64, y: i64) -> i64\n    requires r0: y != 0\n    requires r1: x / y > 0\n{ 1 }\n",
    )
    .unwrap();
    let out = why(file.to_str().unwrap(), "f.divisor[0]");
    let r: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(names(&r, "needed"), ["requires.r0"], "{r:#}");

    // Not a proof, no such obligation, not proven.
    assert_eq!(
        why("tests/report/new.vv", "takeTen.ensures.e0.premise")
            .status
            .code(),
        Some(2)
    );
    assert_eq!(why("tests/report/new.vv", "nope").status.code(), Some(2));
    assert_eq!(
        why("tests/cases/div.vv", "byZero.divisor[0]").status.code(),
        Some(1)
    );
}

/// `verve impact`: which proofs need one clause, each answer checked by proving again
/// without it.
#[test]
fn impact_lists_proofs_that_need_a_clause() {
    let ev = scratch("impact");
    let impact = |file: &Path, func: &str, clause: &str| {
        let out = Command::new(BIN)
            .arg("impact")
            .arg(file)
            .args([func, clause, "--json"])
            .env("VERVE_EVIDENCE", &ev)
            .output()
            .unwrap();
        (
            out.status.code(),
            serde_json::from_slice::<Value>(&out.stdout).unwrap_or(Value::Null),
        )
    };
    let report = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/report/new.vv");
    let (code, r) = impact(&report, "withdraw", "requires.positive");
    assert_eq!(code, Some(0));
    assert_eq!(
        r["needed_by"],
        json!(["withdraw.range[0]", "withdraw.range[1]"])
    );
    // take_ten can do without either of these two (the other one covers it).
    let (_, r) = impact(&report, "withdraw", "ensures.rejectUnchanged");
    assert_eq!(r["not_needed_by"], json!(["takeTen.ensures.e0"]), "{r:#}");

    let file = ev.join("imp.vv");
    std::fs::create_dir_all(&ev).unwrap();
    std::fs::write(
        &file,
        "fn h(x: i64) -> i64\n    requires r0: x >= 0\n    ensures nonneg: result >= 0\n    ensures e1: result <= x\n{ x }\n\
         fn f(x: i64) -> i64\n    requires r0: x >= 0\n    ensures e0: result >= 0\n{ h(x) }\n\
         fn g(x: i64) -> i64\n    requires r0: x >= 0\n    ensures e0: result <= x\n{ h(x) }\n",
    )
    .unwrap();
    let (_, r) = impact(&file, "h", "ensures.nonneg");
    assert_eq!(r["needed_by"], json!(["f.ensures.e0"]), "{r:#}");
    assert_eq!(r["not_needed_by"], json!(["g.ensures.e0"]), "{r:#}");
    // A requires clause's divisors go with it, so later divisors that relied on them break.
    std::fs::write(
        &file,
        "fn f(y: i64) -> i64\n    requires r0: 1 / y == 1 / y\n    requires r1: 2 / y == 2 / y\n{ 1 }\n",
    )
    .unwrap();
    let (_, r) = impact(&file, "f", "requires.r0");
    assert_eq!(
        r["needed_by"],
        json!(["f.divisor[1]", "f.divisor[2]"]),
        "{r:#}"
    );
    // A callee's requires clause is also a fact in its callers (the call met it).
    std::fs::write(
        &file,
        "fn h(x: i64) -> i64\n    requires a: x > 5\n    requires b: x - 1 > 4\n{ x }\n\
         fn f(x: i64) -> i64\n    requires r0: x > 0\n{ h(x) }\n\
         fn g(x: i64) -> i64\n    requires r0: x > 0\n{ if x > 5 { h(x) } else { 0 } }\n",
    )
    .unwrap();
    let (_, r) = impact(&file, "h", "requires.a");
    assert_eq!(r["needed_by"], json!(["f.call(h).requires.b"]), "{r:#}");
    assert_eq!(r["not_needed_by"], json!(["g.call(h).requires.b"]), "{r:#}");
    // Repeated calls: the clause goes at every call (either call's guarantee alone would do).
    std::fs::write(
        &file,
        "fn h(x: i64) -> i64\n    requires r0: x >= 0 && x < 1000\n    ensures nonneg: result >= 0\n{ x }\n\
         fn f(x: i64) -> (i64, i64)\n    requires r0: x >= 0 && x < 1000\n    ensures e0: result.0 >= 0 || result.1 >= 0\n{ (h(x), h(x)) }\n",
    )
    .unwrap();
    let (_, r) = impact(&file, "h", "ensures.nonneg");
    assert_eq!(r["needed_by"], json!(["f.ensures.e0"]), "{r:#}");
    // An ensures clause guarding a later divisor in the same contract.
    std::fs::write(
        &file,
        "fn h(x: i64) -> i64\n{ 1 }\n\
         fn f(x: i64) -> i64\n    ensures pos: result > 0\n    ensures e1: x / result >= 0 || true\n{ h(x) }\n",
    )
    .unwrap();
    let (_, r) = impact(&file, "f", "ensures.pos");
    assert_eq!(r["needed_by"], json!(["f.divisor[0]"]), "{r:#}");
    assert_eq!(impact(&file, "h", "ensures.nope").0, Some(2));
    assert_eq!(impact(&file, "nope", "ensures.e0").0, Some(2));
}

/// `verve examples`: edge cases the solver proposes and the interpreter checks and runs.
#[test]
fn examples_show_the_edges() {
    let ev = scratch("examples");
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/report/new.vv");
    let out = Command::new(BIN)
        .arg("examples")
        .arg(&file)
        .args(["withdraw", "--json"])
        .env("VERVE_EVIDENCE", &ev)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let rows: Value = serde_json::from_slice(&out.stdout).unwrap();
    let rows = rows.as_array().unwrap();
    // The solver picks the inputs; what they mean is fixed.
    let row = |label: &str| {
        rows.iter()
            .find(|r| r["edges"].to_string().contains(label))
            .unwrap_or_else(|| panic!("no example {label}: {rows:#?}"))
    };
    // Exactly at the -$50 floor: accepted, ending at -5000.
    let r = row("\"on the edge of `balance >= amount - 5000`");
    assert_eq!(r["result"], json!([true, -5000]), "{r}");
    // One cent past it: rejected, the balance unchanged.
    let r = row("\"one below the edge of `balance >= amount - 5000`");
    assert_eq!(r["result"], json!([false, r["inputs"]["balance"]]), "{r}");
    // Every example meets `requires` (amount > 0, balance >= -5000).
    for r in rows {
        assert!(r["inputs"]["amount"].as_i64().unwrap() > 0, "{r}");
        assert!(r["inputs"]["balance"].as_i64().unwrap() >= -5000, "{r}");
        assert!(!r["edges"].as_array().unwrap().is_empty());
    }
    // Edges are confirmed in the interpreter: a comparison that never runs (behind `x == 0 ||`)
    // or can't reach its edge (no valid `1 / x` is 42) gets no example; a `let` that reuses a
    // parameter's name is not the parameter.
    let other = ev.join("e.vv");
    std::fs::create_dir_all(&ev).unwrap();
    std::fs::write(
        &other,
        "fn f(x: i64, y: i64) -> bool\n    requires r0: x == 0 || 1 / x == 42\n    requires r1: x == 0 || y > 5\n{ true }\n\
         fn g(x: (i64, i64)) -> bool\n    requires r0: { let x: i64 = 0; x == 0 }\n{ true }\n\
         fn h(x: i64) -> bool\n    requires r0: x >= 42 && x <= 50\n{ let x: i64 = 0; true }\n\
         fn m(x: i64, y: i64) -> bool\n    requires r0: 10 / x == 5 || y == 42\n{ true }\n\
         fn n(x: i64) -> bool\n{ (x == 42, x).1 > (42, x + 9223372036854775807).0 }\n\
         fn q(x: i64) -> bool\n{ let skip: bool = true; let b: bool = skip || 1 / 0 == 0; x == 42 }\n\
         fn o(x: i64, y: i64) -> bool\n{ let n: i64 = 9223372036854775807 - y + 1; x == 42 }\n\
         fn r(x: i64, y: i64) -> i64\n    ensures e0: x == 42 ==> y > 0\n{ 9223372036854775807 - y + 1 }\n\
         fn pos(n: i64) -> i64\n    requires r0: n > 0\n{ n }\n\
         fn c(x: i64) -> bool\n{ let z: i64 = pos(x); x == 0 }\n\
         fn inc(n: i64) -> i64\n    requires r0: n < 1000\n    ensures e0: result == n + 1\n{ n + 1 }\n\
         fn useinc(x: i64) -> bool\n    requires r0: x < 500\n{ inc(x) >= 10 }\n\
         fn inc2(n: i64) -> i64\n    ensures e0: result == n + 1\n{ n + 1 }\n\
         fn useinc2(x: i64) -> bool\n{ inc2(x) > 0 || true }\n\
         fn weak(n: i64) -> i64\n    ensures e0: result >= 0\n{ 0 }\n\
         fn useweak(x: i64) -> bool\n{ weak(x) == 5 }\n\
         fn only77(n: i64) -> i64\n    requires r0: n == 77\n{ n }\n\
         fn use77(x: i64, y: i64) -> bool\n{ let z: i64 = only77(x); y == 3 }\n\
         fn fee(amount: i64) -> i64\n    requires r0: amount >= 0 && amount < 1000000\n    ensures e0: result >= 5\n{ let fee: i64 = amount / 100; if fee >= 5 { fee } else { 5 } }\n\
         fn sh(x: i64) -> bool\n    requires r0: x < 100\n{ let x: i64 = x + 1; x == 10 }\n\
         fn pr(x: i64) -> bool\n    requires r0: x < 100\n{ let p: (i64, i64) = (x, x + 1); p.1 == 7 }\n\
         fn k(x: i64) -> bool\n{ let z: i64 = 100 / x; x == // \u{1b}[2J\n 0 }\n",
    )
    .unwrap();
    let ex = |func: &str| {
        let out = Command::new(BIN)
            .arg("examples")
            .arg(&other)
            .args([func, "--json"])
            .env("VERVE_EVIDENCE", &ev)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    let text = ex("f").to_string();
    assert!(text.contains("on the edge of `x == 0`"), "{text}");
    assert!(!text.contains("y > 5") && !text.contains("1 / x"), "{text}");
    // Comparisons over `let`s and over `result` get examples too.
    let fee_rows = ex("fee");
    let on = |rows: &Value, label: &str| -> Value {
        rows.as_array()
            .unwrap()
            .iter()
            .find(|r| {
                r["edges"]
                    .to_string()
                    .contains(&format!("\"on the edge of `{label}`"))
            })
            .unwrap_or_else(|| panic!("no example on `{label}`: {rows:#}"))
            .clone()
    };
    let r = on(&fee_rows, "fee >= 5");
    let amount = r["inputs"]["amount"].as_i64().unwrap();
    assert!((500..600).contains(&amount), "{r}");
    assert_eq!(r["result"], json!(5));
    assert_eq!(on(&fee_rows, "result >= 5")["result"], json!(5));
    // A call's result is known through the callee's `ensures`.
    let r = on(&ex("useinc"), "inc(x) >= 10");
    assert_eq!(
        (&r["inputs"]["x"], &r["result"]),
        (&json!(9), &json!(true)),
        "{r}"
    );
    // A callee whose `ensures` can't hold at x = i64::MAX (it overflows there) doesn't hide
    // that input: the interpreter shows what really happens.
    let inc2_rows = ex("useinc2").to_string();
    assert!(
        inc2_rows.contains("x = i64 maximum") && inc2_rows.contains("overflow"),
        "{inc2_rows}"
    );
    // `weak` promises only result >= 0, so the solver proposes weak(x) == 5; it really
    // returns 0, so the interpreter refuses every edge of that comparison.
    let text = ex("useweak").to_string();
    assert!(!text.contains("edge of `weak(x) == 5`"), "{text}");
    // To reach `y == 3` the solver must pick the one x that `only77` accepts.
    let r = on(&ex("use77"), "y == 3");
    assert_eq!(r["inputs"], json!({"x": 77, "y": 3}), "{r}");
    // A `let` that hides a parameter: the comparison is over the new `x`, which is x + 1.
    assert_eq!(on(&ex("sh"), "x == 10")["inputs"]["x"], json!(9));
    assert_eq!(on(&ex("pr"), "p.1 == 7")["inputs"]["x"], json!(6));
    // In g the `let`'s `x` (always 0) hides the pair parameter: its comparison is always on
    // the edge, never one off.
    let g = ex("g").to_string();
    assert!(g.contains("\"on the edge of `x == 0`"), "{g}");
    assert!(!g.contains("one below") && !g.contains("one above"), "{g}");
    // A guard that must be false still needs a value: `10 / x` at x = 0 doesn't reach `y == 42`.
    let m = ex("m");
    assert!(
        m.as_array()
            .unwrap()
            .iter()
            .any(|r| r["inputs"]["y"] == json!(42)
                && r["inputs"]["x"] != json!(0)
                && r["edges"].to_string().contains("on the edge of `y == 42`")),
        "{m:#}"
    );
    // Two comparisons with the same solver problem each get their own check: the outer one
    // overflows, the inner `x == 42` doesn't.
    let text = ex("n").to_string();
    assert!(text.contains("on the edge of `x == 42`"), "{text}");
    // A guard over a `let`ed name says nothing about whether its right side runs.
    let text = ex("q").to_string();
    assert!(text.contains("on the edge of `x == 42`"), "{text}");
    // The solver avoids overflow on the way in the body.
    let text = ex("o").to_string();
    assert!(text.contains("on the edge of `x == 42`"), "{text}");
    // ... and before `ensures`, which only runs when the body returns.
    let text = ex("r").to_string();
    assert!(text.contains("on the edge of `x == 42`"), "{text}");
    // The solver doesn't know `pos` needs n > 0, so it proposes x = 0; the interpreter says
    // the call fails first, so `x == 0` gets no "on the edge" example.
    let text = ex("c").to_string();
    assert!(
        !text.contains("\"on the edge of `x == 0`")
            && text.contains("\"one above the edge of `x == 0`"),
        "{text}"
    );
    // A `let` in the body doesn't hide the parameter in the contract.
    let text = ex("h").to_string();
    assert!(
        text.contains("on the edge of `x >= 42`") && text.contains("on the edge of `x <= 50`"),
        "{text}"
    );
    // `x == 0` never runs at x = 0 (the `let` divides by zero first), but runs one off it.
    let text = ex("k").to_string();
    assert!(
        !text.contains("\"on the edge of `x ==") && text.contains("\"one below the edge of `x =="),
        "{text}"
    );
    // Comments, and the control characters in them, aren't shown.
    assert!(!text.contains('\u{1b}') && !text.contains("2J"), "{text}");

    // The extreme the plan asks for: a huge withdrawal is rejected, balance unchanged.
    assert!(
        rows.iter().any(|r| r["inputs"]["amount"] == json!(i64::MAX)
            && r["result"] == json!([false, r["inputs"]["balance"]])),
        "{rows:#?}"
    );
}

/// `verve callers`: every call site, with each callee `requires` checked there.
#[test]
fn callers_lists_each_call() {
    let ev = scratch("callers");
    std::fs::create_dir_all(&ev).unwrap();
    let file = ev.join("c.vv");
    std::fs::write(
        &file,
        "fn h(x: i64) -> i64\n    requires pos: x > 0\n    requires r1: x < 100\n{ x }\n\
         fn f(x: i64) -> i64\n    requires r0: x > 0 && x < 50\n{ h(x) + h(x + 1) + h(x + 60) }\n\
         fn g(x: i64) -> i64\n{ h(x) }\n\
         fn k(x: i64) -> i64\n{ x }\n\
         fn m(x: i64) -> i64\n{ h(x) + todo }\n",
    )
    .unwrap();
    let run = |func: &str| {
        let out = Command::new(BIN)
            .arg("callers")
            .arg(&file)
            .args([func, "--json"])
            .env("VERVE_EVIDENCE", &ev)
            .output()
            .unwrap();
        (
            out.status.code(),
            serde_json::from_slice::<Value>(&out.stdout).ok(),
        )
    };
    let (code, sites) = run("h");
    assert_eq!(code, Some(0));
    let sites = sites.unwrap();
    let summary: Vec<Value> = sites
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            let reqs: Vec<Value> = s["requires"]
                .as_array()
                .unwrap()
                .iter()
                .map(|q| json!([q["clause"], q["status"]]))
                .collect();
            json!([s["caller"], s["call"], reqs])
        })
        .collect();
    let both = |s: &str| json!([["requires.pos", s], ["requires.r1", s]]);
    assert_eq!(
        summary,
        vec![
            json!(["f", "h(x)", both("proven")]),
            json!(["f", "h(x + 1)", both("proven")]),
            json!([
                "f",
                "h(x + 60)",
                [["requires.pos", "proven"], ["requires.r1", "disproven"]]
            ]),
            json!(["g", "h(x)", both("disproven")]),
            // A caller with a hole isn't checked yet: each clause says so.
            json!(["m", "h(x)", both("unchecked")]),
        ]
    );
    assert!(
        sites[4]["requires"][0]["message"]
            .as_str()
            .unwrap()
            .contains("has a hole")
    );
    // A broken call carries the input that breaks it.
    assert_eq!(sites[3]["requires"][0]["inputs"], json!({"x": 0}));
    assert_eq!(sites[3]["requires"][0]["replayed"], json!(true));
    assert_eq!(run("k"), (Some(0), Some(json!([]))));
    assert_eq!(run("nope").0, Some(2));
}

/// `verve guarantees`: each ensures clause, its status and what its proof rests on.
#[test]
fn guarantees_list_clauses_and_what_they_rest_on() {
    let ev = scratch("guarantees");
    std::fs::create_dir_all(&ev).unwrap();
    let file = ev.join("g.vv");
    std::fs::write(
        &file,
        "fn h(x: i64) -> i64\n    requires r0: x >= // \u{1b}[2J\n 0\n    ensures nonneg: result >= 0\n    ensures e1: result <= x\n{ x }\n\
         fn c(x: i64) -> i64\n    ensures e0: result > 0 // positive?\n        || true\n{ 0 }\n\
         fn d(x: i64) -> i64\n    requires r0: x != 0\n    ensures e0: 1 / result == 1 || true\n{ x }\n\
         fn q(x: i64) -> i64\n    ensures e0: 1 / result == 1 || true\n    ensures e1: x > 5 ==> result == 0\n    ensures e2: x > 9223372036854775807 ==> result == 0\n{ 0 }\n\
         fn f(x: i64) -> i64\n    ensures e0: result >= 0\n{ h(5) }\n\
         fn g(x: i64) -> i64\n    ensures e0: result > 0\n{ x }\n\
         fn k(x: i64) -> i64\n{ x }\n",
    )
    .unwrap();
    let run = |func: &str| {
        let out = Command::new(BIN)
            .arg("guarantees")
            .arg(&file)
            .args([func, "--json"])
            .env("VERVE_EVIDENCE", &ev)
            .output()
            .unwrap();
        (
            out.status.code(),
            serde_json::from_slice::<Value>(&out.stdout).ok(),
        )
    };
    let names = |g: &Value| -> Vec<String> {
        g["rests_on"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["name"].as_str().unwrap().to_string())
            .collect()
    };
    let (code, h) = run("h");
    assert_eq!(code, Some(0));
    let h = h.unwrap();
    assert_eq!(h["status"], json!("proven"));
    let gs = &h["guarantees"];
    assert_eq!(gs[0]["clause"], json!("ensures.nonneg"));
    assert_eq!(gs[0]["status"], json!("proven"));
    assert!(names(&gs[0]).contains(&"requires.r0".to_string()), "{gs:#}");
    // `result <= x` holds by the code alone.
    assert_eq!(gs[1]["clause"], json!("ensures.e1"));
    assert_eq!(names(&gs[1]), Vec::<String>::new(), "{gs:#}");
    // A caller's guarantee rests on the callee's.
    let f = run("f").1.unwrap();
    assert!(
        names(&f["guarantees"][0]).contains(&"call(h).ensures.nonneg".to_string()),
        "{f:#}"
    );
    // A broken guarantee carries its counterexample, and nothing it rests on.
    let g = run("g").1.unwrap();
    assert_eq!(g["guarantees"][0]["status"], json!("disproven"));
    assert!(g["guarantees"][0]["inputs"].is_object(), "{g:#}");
    assert!(g["guarantees"][0]["rests_on"].is_null());
    // A clause is only as good as its own divisors and, for `A ==> B`, a reachable `A`.
    let q = run("q").1.unwrap();
    let statuses: Vec<&Value> = q["guarantees"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| &g["status"])
        .collect();
    assert_eq!(
        statuses,
        [&json!("disproven"), &json!("proven"), &json!("vacuous")]
    );
    assert_eq!(
        q["guarantees"][0]["also"][0]["obligation"],
        json!("q.divisor[0]")
    );
    // ... and then its evidence is that obligation's.
    assert_eq!(q["guarantees"][0]["status_from"], json!("q.divisor[0]"));
    assert_eq!(q["guarantees"][0]["replayed"], json!(true));
    assert_eq!(q["guarantees"][0]["inputs"], json!({"x": 0}));
    assert!(q["guarantees"][0]["rests_on"].is_null());
    assert_eq!(
        q["guarantees"][2]["also"][0]["obligation"],
        json!("q.ensures.e2.premise")
    );
    // A comment isn't shown as part of the clause: it would hide the code after it.
    let c = run("c").1.unwrap();
    assert_eq!(c["guarantees"][0]["text"], json!("result > 0 || true"));
    // What a clause rests on includes what its divisors need.
    let d = run("d").1.unwrap();
    assert_eq!(d["guarantees"][0]["status"], json!("proven"));
    assert!(
        names(&d["guarantees"][0]).contains(&"requires.r0".to_string()),
        "{d:#}"
    );
    // Text output escapes control characters from the source.
    let out = Command::new(BIN)
        .arg("guarantees")
        .arg(&file)
        .arg("h")
        .env("VERVE_EVIDENCE", &ev)
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(
        text.contains("requires.r0") && !text.contains('\u{1b}'),
        "{text}"
    );
    assert_eq!(run("k").1.unwrap()["guarantees"], json!([]));
    assert_eq!(run("nope").0, Some(2));
}

/// A `let` in a branch that never runs can't force a huge value into a model: repeated
/// squaring under `if false` once made the solver answer `sat` with no model in time, which
/// `verve check` reported as a possible verifier bug.
#[test]
fn dead_branch_lets_stay_small() {
    let ev = scratch("deadlets");
    std::fs::create_dir_all(&ev).unwrap();
    let file = ev.join("sq.vv");
    let lets = "let y: i64 = y * y; ".repeat(30);
    std::fs::write(
        &file,
        format!(
            "fn f(x: i64) -> bool\n    requires r0: if false {{ let y: i64 = 2; {lets}y == 0 }} else {{ x == 1 }}\n{{ true }}\n"
        ),
    )
    .unwrap();
    let run = |args: &[&str]| {
        let out = Command::new(BIN)
            .args(args)
            .env("VERVE_EVIDENCE", &ev)
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap()
    };
    let file = file.to_str().unwrap();
    assert!(run(&["check", file]).contains("fn f: proven"));
    assert!(run(&["examples", file, "f"]).contains("f(1) = true"));
}

/// An incomplete stored model (a gap or a value cut off mid-print) is thrown away and the
/// problem solved again, so it can't block the real answer.
#[test]
fn incomplete_stored_models_are_replaced() {
    let dir = scratch("partial-model");
    let file = dir.join("f.vv");
    std::fs::write(
        &file,
        "fn f(x: i64) -> i64\n    ensures e0: result > 0\n{ x }\n",
    )
    .unwrap();
    let ev = dir.join("ev");
    let (_, r, _) = check(&file, &ev, &[]);
    let ens = |r: &Value| {
        r["obligations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|o| o["obligation"] == "f.ensures.e0")
            .unwrap()
            .clone()
    };
    assert_eq!(ens(&r)["status"], "disproven", "{r:#}");
    let model = ev.join(format!("{}.model", ens(&r)["hash"].as_str().unwrap()));
    for partial in ["sat\n", "sat\n(\n(define-fun v_x_1 () Int (- 12\n"] {
        std::fs::write(&model, partial).unwrap();
        let (_, r, _) = check(&file, &ev, &[]);
        let o = ens(&r);
        assert!(o["status"] == "disproven" && o["replayed"] == true, "{o}");
        assert_ne!(std::fs::read_to_string(&model).unwrap(), partial);
    }
}
