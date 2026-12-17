#!/usr/bin/env python3
"""Writes the M1 bit-vector obligations to m1/bv/obligations/<name>.smt2.

Machine values are 64-bit bit-vectors with signed ops. The contract is evaluated
exactly in 65 bits (sign_extend 1): the difference of two i64 values always fits,
so nothing wraps there. Overflow is checked by the sign-extension test
sx(x) op sx(y) = sx(x op y), not by bvsaddo/bvssubo: cvc5 1.5.0 refuses to print
Alethe for those ("Proof unsupported by Alethe: contains operator bvsaddo").
The bvsaddo form is still written once (ovf_add_bvsaddo_*) to record that.

Each file's first line is "; expect: unsat|sat|unsat-noproof".
"""
import os

OUT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "obligations")
I64_MAX = 2**63 - 1
SMALL = 10**6  # bound for counterexample search, so overflow can't hide a bug


def bv(n, w=64):
    return "#b" + format(n % 2**w, f"0{w}b")


def sx(t):
    return f"((_ sign_extend 1) {t})"


def obligations(F):
    f64, f65 = bv(F), bv(F, 65)
    pre = f"(and (bvsgt a {bv(0)}) (bvsge b {f64}))"
    lim = f"(bvadd a {f64})"
    guard = f"(bvsge b {lim})"
    sub = "(bvsub b a)"
    exact = f"(bvsub {sx('b')} {sx('a')})"  # balance - amount, no wraparound

    def contract(acc, new, debit=True):
        spec = f"(= {acc} (bvsge {exact} {f65}))"
        rej = f"(=> (not {acc}) (= {new} b))"
        if not debit:  # control: exact-debit clause removed
            return f"(and {spec} {rej})"
        return f"(and {spec} (=> {acc} (= {sx(new)} {exact})) {rej})"

    def code(g, on_acc, on_rej="b"):
        return g, f"(ite {g} {on_acc} {on_rej})"

    one = bv(1)
    variants = {
        "correct":          code(guard, sub),
        "reject_at_floor":  code(f"(bvsgt b {lim})", sub),
        "always_accept":    ("true", sub),
        "always_reject":    ("false", "b"),
        "extra_cent":       code(guard, f"(bvsub {sub} {one})"),
        "change_on_reject": code(guard, sub, f"(bvsub b {one})"),
        "accept_no_debit":  code(guard, "b"),
        "debit_twice":      code(guard, f"(bvsub {sub} a)"),
    }
    no_ovf_add = f"(= (bvadd {sx('a')} {sx(f64)}) {sx(lim)})"
    no_ovf_sub = f"(= {exact} {sx(sub)})"
    small = f"(and (bvsle b {bv(SMALL)}) (bvsge b {bv(-SMALL)}) (bvsle a {bv(SMALL)}))"

    tag = f"f{-F}"
    obs = {
        f"correct_{tag}": ("unsat", [pre, f"(not {contract(*variants['correct'])})"]),
        f"ovf_add_{tag}": ("unsat", [pre, f"(not {no_ovf_add})"]),
        f"ovf_sub_{tag}": ("unsat", [pre, guard, f"(not {no_ovf_sub})"]),
        f"control_{tag}": ("unsat", [pre, f"(not {contract(*variants['accept_no_debit'], debit=False)})"]),
        f"ovf_add_bvsaddo_{tag}": ("unsat-noproof", [pre, f"(bvsaddo a {f64})"]),
    }
    if F == -5000:
        acc, new = variants["correct"]
        obs[f"extreme_{tag}"] = ("unsat", [pre, f"(= b {bv(-5000)})", f"(= a {bv(I64_MAX)})",
                                          f"(not (and (not {acc}) (= {new} b) {no_ovf_add}))"])
    for v, (acc, new) in variants.items():
        if v != "correct":
            obs[f"{v}_{tag}"] = ("sat", [pre, small, f"(not {contract(acc, new)})"])
    return obs


def main():
    os.makedirs(OUT, exist_ok=True)
    for F in (0, -5000):
        for name, (expect, asserts) in obligations(F).items():
            lines = [f"; expect: {expect}", "(set-logic QF_BV)",
                     "(declare-fun b () (_ BitVec 64))", "(declare-fun a () (_ BitVec 64))"]
            lines += [f"(assert {t})" for t in asserts]
            lines.append("(check-sat)")
            if expect == "sat":
                lines.append("(get-value (b a))")
            with open(os.path.join(OUT, name + ".smt2"), "w") as fh:
                fh.write("\n".join(lines) + "\n")


if __name__ == "__main__":
    main()
