#!/usr/bin/env python3
"""Runs every BV obligation, checks proofs and models, runs tamper tests.
Prints a table and a rule histogram. Exits 1 on any surprise."""
import collections, glob, os, re, subprocess, sys, time

HERE = os.path.dirname(os.path.abspath(__file__))
OBL, OUT = os.path.join(HERE, "obligations"), os.path.join(HERE, "out")
EVAL = os.path.join(HERE, "..", "eval.py")
RARE = os.path.join(HERE, "rules.rare")
BIN = os.path.expanduser("~/.local/bin/")
CVC5 = [BIN + "cvc5", "--dump-proofs", "--proof-format-mode=alethe",
        "--proof-granularity=dsl-rewrite", "--proof-alethe-res-pivots"]
CVC5_SAT = [BIN + "cvc5", "--produce-models"]
CARCARA = [BIN + "carcara-main", "check", "-s", "--check-granularity", "elaborated", "--rare-file", RARE]   # primary
CARCARA_110 = [BIN + "carcara", "check", "--strict"]                   # secondary
surprises = []


def run(cmd, timeout=600):
    t = time.perf_counter()
    p = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout)
    return p, time.perf_counter() - t


def to_alethe(stdout):
    """Trusted text transforms: drop the 'unsat' line and the outer parens, and
    rename cvc5's bitblast rules to Carcara's names (bv_bitblast_step_bvadd -> bitblast_add)."""
    lines = stdout.splitlines()
    assert lines[0] == "unsat" and lines[1] == "(" and lines[-1] == ")", lines[:2]
    def rename(m):
        n = m.group(1).removeprefix("bv")
        return ":rule bitblast_" + {"equal": "eq", "sign_extend": "sext"}.get(n, n) + ")"
    return re.sub(r":rule bv_bitblast_step_(\w+)\)", rename, "\n".join(lines[2:-1]) + "\n")


def carcara(cmd, proof, problem):
    p, t = run(cmd + [proof, problem])
    out = p.stdout.strip().splitlines()
    err = next((l.strip() for l in p.stderr.splitlines() if "rror" in l), "")
    return (out[-1] if out else "?"), t, err


def signed(bits):
    v = int(bits, 2)
    return v - (1 << len(bits)) if bits[0] == "1" else v


def main():
    os.makedirs(OUT, exist_ok=True)
    rows, hist = [], collections.Counter()
    for path in sorted(glob.glob(os.path.join(OBL, "*.smt2"))):
        name = os.path.basename(path)[:-5]
        expect = open(path).readline().split(":")[1].strip()
        floor = -int(name.rsplit("_f", 1)[1])
        if expect == "sat":
            p, ts = run(CVC5_SAT + [path])
            vals = dict(re.findall(r"\((\w+) #b([01]+)\)", p.stdout))
            ok = p.stdout.startswith("sat") and set(vals) == {"b", "a"}
            b, a = (signed(vals[k]) for k in "ba") if ok else (None, None)
            variant = name.rsplit("_f", 1)[0]
            ev = ok and subprocess.run([sys.executable, EVAL, variant, str(floor), str(b), str(a)]).returncode == 0
            rows.append((name, p.stdout.split()[0] if p.stdout else "?", f"{ts:.2f}", "-", "-", "-",
                         f"b={b} a={a}", "eval ok" if ev else "EVAL FAIL", "-"))
            if not ev:
                surprises.append(f"{name}: model did not replay ({p.stdout.strip()[:200]})")
            continue
        p, ts = run(CVC5 + [path])
        res = p.stdout.split("\n", 1)[0]
        if expect == "unsat-noproof":  # cvc5 refuses Alethe for bvsaddo; record it
            refused = res == "unsat" and "Proof unsupported by Alethe" in p.stdout
            rows.append((name, res, f"{ts:.2f}", 0, 0, 0, "no proof: bvsaddo unsupported", "-", "-"))
            if not refused:
                surprises.append(f"{name}: expected cvc5 to refuse Alethe for bvsaddo; got {p.stdout[:200]}")
            continue
        if res != "unsat":
            surprises.append(f"{name}: expected unsat, got {res!r} {p.stderr[:200]}")
            rows.append((name, res, f"{ts:.2f}", "-", "-", "-", "-", "-", "-"))
            continue
        proof = os.path.join(OUT, name + ".alethe")
        open(proof, "w").write(to_alethe(p.stdout))
        text = open(proof).read()
        rules = collections.Counter(re.findall(r":rule (\w+)", text))
        rules.update("rare:" + r for r in re.findall(r':rule rare_rewrite :args \("([\w-]+)"', text))
        hist.update(rules)
        verdict, tc, err = carcara(CARCARA, proof, path)
        v110, _, err110 = carcara(CARCARA_110, proof, path)
        rows.append((name, res, f"{ts:.2f}", len(text.encode()), text.count("(step "), rules["hole"],
                     verdict + (f" ({err})" if err else ""), f"{tc:.2f}", v110 + f" ({err110[:45]})"))
        if verdict != "valid" or rules["hole"]:
            surprises.append(f"{name}: carcara-main said {verdict!r} {err}")

    # Tamper tests: each must NOT be valid.
    base, base_smt = os.path.join(OUT, "correct_f0.alethe"), os.path.join(OBL, "correct_f0.smt2")
    text = open(base).read()
    m = re.search(r"\(step \S+ \(cl \(= #b[01]+ \(! \(@bbterm (false|true)", text)
    flipped = {"false": "true", "true": "false"}[m.group(1)]
    a = text[:m.start(1)] + flipped + text[m.end(1):]
    open(os.path.join(OUT, "tamper_edit.alethe"), "w").write(a)
    bad_rare = open(RARE).read().replace("(= (bvsle x y) (not (bvslt y x)))", "(= (bvsle x y) (not (bvslt x y)))")
    assert bad_rare != open(RARE).read()
    open(os.path.join(OUT, "tamper.rare"), "w").write(bad_rare)
    tampers = [
        ("tamper_edit: one bit flipped in a bitblast_const step", CARCARA,
         os.path.join(OUT, "tamper_edit.alethe"), base_smt),
        ("tamper_swap: correct_f0 proof vs correct_f5000 problem", CARCARA, base,
         os.path.join(OBL, "correct_f5000.smt2")),
        ("tamper_swap2: correct_f0 proof vs ovf_add_f0 problem", CARCARA, base,
         os.path.join(OBL, "ovf_add_f0.smt2")),
        ("tamper_rare: wrong bv-sle-eliminate in rules file", CARCARA[:-1] + [os.path.join(OUT, "tamper.rare")],
         os.path.join(OUT, "control_f0.alethe"), os.path.join(OBL, "control_f0.smt2")),
    ]
    for label, cmd, proof, prob in tampers:
        verdict, tc, err = carcara(cmd, proof, prob)
        rows.append((label, "-", "-", "-", "-", "-", f"{verdict} ({err[:60]})", f"{tc:.2f}", "-"))
        if verdict == "valid" or verdict == "holey":
            surprises.append(f"{label}: tampered proof was accepted ({verdict})")

    hdr = ("obligation", "result", "solve_s", "proof_bytes", "steps", "holes",
           "carcara-main", "check_s", "carcara-1.1.0")
    widths = [max(len(str(r[i])) for r in rows + [hdr]) for i in range(len(hdr))]
    for r in [hdr] + rows:
        print("  ".join(str(c).ljust(w) for c, w in zip(r, widths)))
    print("\nrule histogram (all unsat proofs):")
    for r, n in hist.most_common():
        print(f"  {n:7d}  {r}")
    if surprises:
        print("\nSURPRISES:\n  " + "\n  ".join(surprises))
        sys.exit(1)
    print("\nall checks as expected")


if __name__ == "__main__":
    main()
