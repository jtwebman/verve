#!/usr/bin/env bash
# M1 LIA encoding: regenerate obligations, solve, check every proof with Carcara,
# replay every counterexample in eval.py, run tamper tests. Exits non-zero on any surprise.
set -euo pipefail
cd "$(dirname "$0")"
python3 gen.py
exec python3 - <<'PY'
import collections, os, re, subprocess, sys, time

CVC5 = os.path.expanduser("~/.local/bin/cvc5")
CARCARA = os.path.expanduser("~/.local/bin/carcara-main")   # primary checker (git main)
CARCARA_OLD = os.path.expanduser("~/.local/bin/carcara")    # 1.1.0, informational only
PROOF_FLAGS = ["--dump-proofs", "--proof-format-mode=alethe",
               "--proof-granularity=dsl-rewrite", "--proof-alethe-res-pivots"]
CHECK = [CARCARA, "check", "--strict-parsing", "--check-granularity", "elaborated", "--rare-file", "rules.rare"]
EVAL = os.path.join("..", "eval.py")
os.makedirs("proofs", exist_ok=True)
surprises, rows, hist = [], [], collections.Counter()


def run(cmd):
    t = time.perf_counter()
    p = subprocess.run(cmd, capture_output=True, text=True)
    return p, time.perf_counter() - t


def carcara(proof, problem, cmd=CHECK):
    p, dt = run(cmd + [proof, problem])
    out = (p.stdout.strip().splitlines() or [""])[-1]
    return out, dt, p.stderr.strip()


def strip(dump):
    # cvc5 prints "unsat" then wraps the steps in "( ... )"; Carcara wants the bare steps.
    lines = dump.splitlines()
    assert lines[0] == "unsat" and lines[1] == "(" and lines[-1] == ")", "unexpected cvc5 proof layout"
    return "\n".join(lines[2:-1]) + "\n"


for line in open("obl/expect.tsv"):
    name, want, variant, floor = line.split()
    smt = f"obl/{name}.smt2"
    p, solve = run([CVC5, "--produce-models", smt])
    got = p.stdout.split()[0] if p.stdout else "error"
    row = dict(name=name, want=want, got=got, solve=solve, bytes="", steps="", holes="",
               check="", ctime="", old="", note="")
    if got != want:
        surprises.append(f"{name}: expected {want}, got {got} {p.stderr.strip()}")
    elif got == "sat":
        vals = dict((k, int(v.replace("(- ", "-").rstrip(")")))
                    for k, v in re.findall(r"\((balance|amount) (\(- \d+\)|\d+)\)", p.stdout))
        r = subprocess.run([sys.executable, EVAL, variant, floor, str(vals["balance"]), str(vals["amount"])])
        row["check"] = "eval ok" if r.returncode == 0 else "eval REJECTS"
        row["note"] = f"b={vals['balance']} a={vals['amount']}"
        if r.returncode:
            surprises.append(f"{name}: model {vals} not confirmed by eval.py")
    else:
        d, _ = run([CVC5] + PROOF_FLAGS + [smt])
        proof = f"proofs/{name}.alethe"
        open(proof, "w").write(strip(d.stdout))
        text = open(proof).read()
        rules = re.findall(r":rule (\S+?)[\s)]", text)
        hist.update(rules)
        hist.update("rare_rewrite:" + r for r in re.findall(r':rule rare_rewrite :args \("([^"]+)"', text))
        holes = rules.count("hole")
        res, ctime, err = carcara(proof, smt)
        # Secondary: Carcara 1.1.0 needs negative/rational literals respelled (fixlits.pl).
        old_proof = f"proofs/{name}.v110.alethe"
        subprocess.run(f"perl -p fixlits.pl {proof} > {old_proof}", shell=True, check=True)
        old, _, olderr = carcara(old_proof, smt, [CARCARA_OLD, "check", "--strict"])
        m = re.search(r"rule '(\w+)': (unknown rule)", olderr)
        row.update(bytes=os.path.getsize(proof), steps=len(re.findall(r"^\(step ", text, re.M)) +
                   len(re.findall(r"^\(anchor ", text, re.M)), holes=holes, check=res, ctime=ctime,
                   old=old + (f" ({m.group(1)} unknown)" if m else ""))
        if res != "valid" or holes:
            surprises.append(f"{name}: carcara said {res!r}, holes={holes} {err[:300]}")
    rows.append(row)

# Tamper tests: each must NOT come back "valid".
base = "proofs/f5000_extreme.alethe"
src = open(base).read()
tampers = []
# (a) change one constant in one step: the first evaluate/la_generic step using 5000.
m = re.search(r"^\(step [^\n]*-5000[^\n]*$", src, re.M)
tampers.append(("a: -5000 -> -4999 in one step", src[:m.start()] + m.group(0).replace("-5000", "-4999", 1) + src[m.end():], "obl/f5000_extreme.smt2"))
# (a2) a rare_rewrite step whose conclusion no longer matches its rule (flip >= to <=).
m = re.search(r'^\(step [^\n]*"arith-elim-leq"[^\n]*$', src, re.M)
tampers.append(("a2: >= flipped in a rare_rewrite step", src[:m.start()] + m.group(0).replace("(>= ", "(<= ", 1) + src[m.end():], "obl/f5000_extreme.smt2"))
# (a3) drop the final empty-clause step.
tampers.append(("a3: final (cl) step removed", src[:src.rstrip().rfind("\n(step ")] + "\n", "obl/f5000_extreme.smt2"))
# (b) a valid proof checked against a different obligation's problem.
tampers.append(("b: f5000_extreme proof vs f5000_correct problem", src, "obl/f5000_correct.smt2"))
tampers.append(("b2: f0_correct proof vs f5000_correct problem", open("proofs/f0_correct.alethe").read(), "obl/f5000_correct.smt2"))
trows = []
for label, text, problem in tampers:
    path = "proofs/tamper.alethe"
    open(path, "w").write(text)
    res, _, err = carcara(path, problem)
    trows.append((label, res, (err.splitlines() or [""])[0][:90]))
    if res == "valid":
        surprises.append(f"tamper accepted: {label}")
os.remove("proofs/tamper.alethe")

fmt = "{:<32} {:<6} {:<6} {:>7} {:>7} {:>6} {:>5} {:<13} {:>7}  {:<40} {}"
print(fmt.format("obligation", "want", "got", "solve_s", "bytes", "steps", "holes", "carcara-main", "check_s", "carcara 1.1.0", "model"))
for r in rows:
    print(fmt.format(r["name"], r["want"], r["got"], f"{r['solve']:.3f}", r["bytes"], r["steps"], r["holes"],
                     r["check"], f"{r['ctime']:.3f}" if r["ctime"] != "" else "", r["old"], r["note"]))
print("\ntamper tests (must not be valid):")
for label, res, err in trows:
    print(f"  {label:<50} {res:<8} {err}")
print("\nrule histogram (all proofs):")
for k, v in sorted(hist.items()):
    print(f"  {v:5} {k}")
print(f"\ntools: {subprocess.run([CVC5, '--version'], capture_output=True, text=True).stdout.splitlines()[0]}; "
      f"{subprocess.run([CARCARA, '--version'], capture_output=True, text=True).stdout.strip()}")
if surprises:
    print("\nSURPRISES:\n  " + "\n  ".join(surprises))
    sys.exit(1)
print("\nall checks passed")
PY
