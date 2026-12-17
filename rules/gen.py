#!/usr/bin/env python3
"""Build rules/cvc5-1.5.0.rare, the RARE rules file Carcara uses to check cvc5's rare_rewrite steps.

Usage: python3 rules/gen.py
Needs network (fetches the pinned cvc5 sources), ~/.local/bin/cvc5 and ~/.local/bin/carcara-main.

Sources, all at tag cvc5-1.5.0, pinned by sha256:
  - src/theory/{booleans,builtin,uf,arith}/rewrites: cvc5's RARE rules (define-rule DSL), translated here.
  - proofs/alethe/rewrites.eo, only the ";;; used by Alethe's translation" section: rules that cvc5's
    Alethe printer emits as rare_rewrite but that live in C++, not in the RARE files.
Every kept rule must (1) be valid per cvc5 under SMT-LIB semantics, list parameters tried at lengths
0, 1 and 2, polymorphic types tried as Int, and (2) parse alone in Carcara. Anything else is dropped
and printed, with the reason, as a markdown table for rules/README.md.
"""
import hashlib, itertools, os, re, subprocess, sys, tempfile, urllib.request

TAG, COMMIT = "cvc5-1.5.0", "2a078f06930b52bdfaa46e31d8443504b2a98c63"
SOURCES = {
    "src/theory/booleans/rewrites": "88ea5addfc9d5d61656c4d998f4d021568fa1817c9f94811e80101f137728544",
    "src/theory/builtin/rewrites": "e159f0eabcd70b3a8ed0c16d1742f414e06d40dbf9299a093e976ea90c3403ba",
    "src/theory/uf/rewrites": "b8b5232e8d33f87fa9b8ac3b4ef591588590721b0b21e01a98e2b8956c97abce",
    "src/theory/arith/rewrites": "9ed84a984a02e411a9540714796b25e9ded1d93efb4d64b02f46a8a0df5f189f",
    "proofs/alethe/rewrites.eo": "24c5083754312842b951b1af2a59c2c29f571562b94d7fc8c04c5469e87b82ea",
}
EO = "proofs/alethe/rewrites.eo"
# Typos in rewrites.eo that stop Carcara from parsing; fixed by exact text replacement.
EO_FIXES = {"ite-eq": ("(t2 @T1)", "(t2 @T0)"), "or-not-refl": ("(T0 Type)", "(@T0 Type)")}
# cvc5's internal total operators. Its Alethe printer prints them as the SMT-LIB ones.
TOTAL = {"div_total": "div", "mod_total": "mod", "/_total": "/"}
TYPES = {"Bool", "Int", "Real"}  # plus any polymorphic @T (cvc5's "?")
# cvc5 proves Int facts via rationals (to_real, 7/2), so Int/Real bridge rules are needed for LIA.
# Rules that are about Real alone are left out.
BRIDGE = {"to_real", "to_int", "is_int"}
NARY = {"and": "true", "or": "false", "+": "0", "*": "1"}  # unit of each n-ary op, for list lengths 0/1
HERE = os.path.dirname(os.path.abspath(__file__))
OUT = os.path.join(HERE, "cvc5-1.5.0.rare")
CVC5 = os.path.expanduser("~/.local/bin/cvc5")
CARCARA = os.path.expanduser("~/.local/bin/carcara-main")


def fetch(path):
    data = urllib.request.urlopen(f"https://raw.githubusercontent.com/cvc5/cvc5/{TAG}/{path}").read()
    if hashlib.sha256(data).hexdigest() != SOURCES[path]:
        sys.exit(f"{path}: sha256 does not match the pinned one")
    return data.decode()


def parse(text):
    """S-expressions as nested lists of strings; ';' comments dropped."""
    toks = re.findall(r"\(|\)|[^\s()]+", re.sub(r";[^\n]*", "", text))
    stack = [[]]
    for t in toks:
        if t == "(":
            stack.append([])
        elif t == ")":
            done = stack.pop()
            stack[-1].append(done)
        else:
            stack[-1].append(t)
    assert len(stack) == 1, "unbalanced parentheses"
    return stack[0]


def show(e):
    return e if isinstance(e, str) else "(" + " ".join(map(show, e)) + ")"


def subst(e, m):
    return m.get(e, e) if isinstance(e, str) else [subst(x, m) for x in e]


def atoms(e):
    return {e} if isinstance(e, str) else set().union(*map(atoms, e)) if e else set()


def premises(c):
    # cvc5's Alethe convention (as in rewrites.eo): conditions become equalities.
    if c[0] == "and":
        return [p for x in c[1:] for p in premises(x)]
    if c[0] == "=":
        return [c]
    return [["=", c[1], "false"]] if c[0] == "not" else [["=", c, "true"]]


def from_dsl(form):
    kind, name, params, *body = form
    if isinstance(body[0], list) and body[0][:1] == ["def"]:
        sys.exit(f"{name}: def blocks are not supported")
    if kind == "define-rule":
        prem, (lhs, rhs) = [], body
    elif kind == "define-cond-rule":
        cond, lhs, rhs = body
        prem = premises(cond)
    elif kind == "define-rule*":
        lhs, rec, *ctx = body
        assert len(ctx) <= 1, name
        rhs = subst(ctx[0], {"_": rec}) if ctx else rec
        prem = []
    else:
        sys.exit(f"unknown form {kind}")
    ps = [(p[0], f"@T{i}" if p[1] == "?" else p[1], ":list" in p) for i, p in enumerate(params)]
    return dict(name=name, params=ps,
                args=[p[0] for p in params], premises=prem, conclusion=["=", lhs, rhs])


def from_eo(form):
    name, params, *kv = form[1:]
    d = dict(zip(kv[::2], kv[1::2]))
    ps = [(p[0], p[1], ":list" in p) for p in params if p[1] != "Type"]
    return dict(name=name, params=ps, args=d[":args"], premises=d.get(":premises", []),
                conclusion=d[":conclusion"])


def emit(r):
    tv = sorted({t for _, t, _ in r["params"] if t.startswith("@")})
    tv = [f"({t} Type)" for t in tv]
    ps = [f"({n} {t}{' :list' if lst else ''})" for n, t, lst in r["params"]]
    s = f"(declare-rare-rule {r['name']} ({' '.join(tv + ps)})\n"
    if r["premises"]:
        s += f"  :premises ({' '.join(map(show, r['premises']))})\n"
    return s + f"  :args ({' '.join(r['args'])})\n  :conclusion {show(r['conclusion'])})\n"


def splice(e, lists):
    """Replace each list variable by its elements, then drop 0/1-ary n-ary ops as Carcara does."""
    if isinstance(e, str):
        return e
    out = []
    for x in e:
        out += lists[x] if isinstance(x, str) and x in lists else [splice(x, lists)]
    if out and out[0] in NARY and len(out) <= 2:
        return out[1] if len(out) == 2 else NARY[out[0]]
    return out


def cvc5_valid(r):
    """Ask cvc5 whether the rule holds for every list length 0..2. Returns None if valid, else why not."""
    decls, lists = [], [n for n, _, lst in r["params"] if lst]
    ty = {n: "Int" if t.startswith("@") else t for n, t, _ in r["params"]}
    for n, t, lst in r["params"]:
        decls += [f"(declare-const {n}_{i} {ty[n]})" for i in range(2)] if lst else [f"(declare-const {n} {ty[n]})"]
    insts = []
    for lens in itertools.product(range(3), repeat=len(lists)):
        m = {v: [f"{v}_{i}" for i in range(k)] for v, k in zip(lists, lens)}
        prem = " ".join(show(splice(p, m)) for p in r["premises"]) or "true"
        insts.append(f"(=> (and {prem} true) {show(splice(r['conclusion'], m))})")
    smt = "(set-logic ALL)\n" + "\n".join(decls) + f"\n(assert (not (and {' '.join(insts)})))\n(check-sat)\n"
    p = subprocess.run([CVC5, "--tlimit=20000"], input=smt, capture_output=True, text=True)
    out = (p.stdout + p.stderr).strip()
    if out == "unsat":
        return None
    if out.startswith("sat"):
        return "not valid: cvc5 finds a counterexample"
    if "timeout" in out:
        return "cvc5 could not confirm it in 20 s"
    m = re.search(r"Symbol '(\S+)' not declared", out)
    return f"uses {m.group(1)}, which is not SMT-LIB" if m else f"cvc5 error: {out[:80]}"


def carcara_parses(text, tmp):
    rare = os.path.join(tmp, "one.rare")
    open(rare, "w").write(text)
    p = subprocess.run([CARCARA, "check", "--strict-parsing", "--check-granularity", "elaborated",
                        "--rare-file", rare, os.path.join(tmp, "t.alethe"), os.path.join(tmp, "t.smt2")],
                       capture_output=True, text=True)
    return None if p.stdout.strip() == "valid" else "Carcara: " + (p.stderr.strip().splitlines() or ["?"])[0]


def main():
    texts = {path: fetch(path) for path in SOURCES}
    rules = []
    for path, text in texts.items():
        if path == EO:
            section = text.split(";;; used by Alethe's translation")[1].split(";;; BV")[0]
            for name, (old, new) in EO_FIXES.items():
                assert section.count(old) == 1, f"fix for {name} no longer applies"
                section = section.replace(old, new)
            rules += [dict(from_eo(f), src=path) for f in parse(section)]
        else:
            rules += [dict(from_dsl(f), src=path) for f in parse(text)]
    kept, dropped = [], []
    with tempfile.TemporaryDirectory() as tmp:
        open(os.path.join(tmp, "t.smt2"), "w").write(
            "(set-logic QF_UF)\n(declare-const p Bool)\n(assert p)\n(assert (not p))\n(check-sat)\n")
        open(os.path.join(tmp, "t.alethe"), "w").write(
            "(assume a0 p)\n(assume a1 (not p))\n(step t0 (cl) :rule resolution :premises (a0 a1) :args (p true))\n")
        for r in rules:
            body = atoms([r["premises"], r["conclusion"]])
            types = {t for _, t, _ in r["params"] if not t.startswith("@")}
            real = "Real" in types or body & {"/", "/_total"} or any(re.fullmatch(r"\d+/\d+", a) for a in body)
            if types - TYPES:
                why = f"parameter type {', '.join(sorted(types - TYPES))} (not a Verve theory)"
            elif real and not body & BRIDGE:
                why = "Real-only arithmetic (Verve uses Int)"
            else:
                r["premises"], r["conclusion"] = subst(r["premises"], TOTAL), subst(r["conclusion"], TOTAL)
                why = cvc5_valid(r) or carcara_parses(emit(r), tmp)
            (dropped if why else kept).append((r, why))
    names = [r["name"] for r, _ in kept]
    assert len(names) == len(set(names)), "duplicate rule names"
    with open(OUT, "w") as f:
        f.write(f"; Generated by rules/gen.py. Do not edit by hand; rerun the script.\n"
                f"; Source: cvc5 tag {TAG} (commit {COMMIT}), files and sha256:\n")
        f.writelines(f";   {p} {h}\n" for p, h in SOURCES.items())
        f.write(f"; {len(kept)} rules kept, {len(dropped)} dropped (see rules/README.md).\n"
                f"; Each kept rule is valid per cvc5 (lists at lengths 0-2, '?' types as Int) and parses in Carcara.\n")
        for r, _ in kept:
            f.write(f"\n; {r['src']}\n{emit(r)}")
    print(f"wrote {OUT}: {len(kept)} rules kept, {len(dropped)} dropped\n")
    print("| dropped rule | source | why |\n|---|---|---|")
    for r, why in dropped:
        print(f"| {r['name']} | {r['src'].split('/')[-2] if r['src'] != EO else 'alethe'} | {why} |")


if __name__ == "__main__":
    main()
