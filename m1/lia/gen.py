#!/usr/bin/env python3
"""Generate the M1 LIA obligations: unbounded Int with explicit i64 range limits.

Writes obl/<name>.smt2 and obl/expect.tsv (name, expected result, variant, floor).
Each file asserts the preconditions plus the negated goal, so unsat = proven.
"""
import os

MIN, MAX = -(2**63), 2**63 - 1
HERE = os.path.dirname(os.path.abspath(__file__))
OUT = os.path.join(HERE, "obl")


def lit(n):
    return f"(- {-n})" if n < 0 else str(n)


def in64(t):
    return f"(and (<= {lit(MIN)} {t}) (<= {t} {lit(MAX)}))"


# Each variant's (accepted, new balance) over unbounded ints, from eval.py.
def variant(v, F):
    g = f"(>= balance (+ amount {lit(F)}))"
    return {
        "correct":          (g, f"(ite {g} (- balance amount) balance)"),
        "reject_at_floor":  (f"(> balance (+ amount {lit(F)}))",
                             f"(ite (> balance (+ amount {lit(F)})) (- balance amount) balance)"),
        "always_accept":    ("true", "(- balance amount)"),
        "always_reject":    ("false", "balance"),
        "extra_cent":       (g, f"(ite {g} (- (- balance amount) 1) balance)"),
        "change_on_reject": (g, f"(ite {g} (- balance amount) (- balance 1))"),
        "accept_no_debit":  (g, "balance"),
        "debit_twice":      (g, f"(ite {g} (- (- balance amount) amount) balance)"),
    }[v]


def contract(F, exact_debit=True):
    parts = [f"(= acc (>= (- balance amount) {lit(F)}))",
             "(=> acc (= new (- balance amount)))",
             "(=> (not acc) (= new balance))"]
    if not exact_debit:
        parts.pop(1)  # control: drop the exact-debit clause
    return "(and " + " ".join(parts) + ")"


def problem(F, v, negated_goal, extra=(), models=False):
    acc, new = variant(v, F)
    lines = ["(set-logic QF_LIA)",
             "(declare-const balance Int)", "(declare-const amount Int)",
             "(declare-const acc Bool)", "(declare-const new Int)",
             f"(assert {in64('balance')})", f"(assert {in64('amount')})",
             "(assert (> amount 0))", f"(assert (>= balance {lit(F)}))",
             f"(assert (= acc {acc}))", f"(assert (= new {new}))",
             *[f"(assert {e})" for e in extra],
             f"(assert (not {negated_goal}))", "(check-sat)"]
    if models:
        lines.append("(get-value (balance amount))")
    return "\n".join(lines) + "\n"


def obligations():
    for F in (0, -5000):
        tag = "f0" if F == 0 else "f5000"
        g = f"(>= balance (+ amount {lit(F)}))"
        yield f"{tag}_correct", "unsat", "correct", F, problem(F, "correct", contract(F))
        yield f"{tag}_range_guard", "unsat", "correct", F, problem(F, "correct", in64(f"(+ amount {lit(F)})"))
        yield f"{tag}_range_debit", "unsat", "correct", F, problem(F, "correct", in64("(- balance amount)"), extra=[g])
        if F == -5000:
            yield (f"{tag}_extreme", "unsat", "correct", F,
                   problem(F, "correct",
                           f"(and (not acc) (= new balance) {in64(f'(+ amount {lit(F)})')})",
                           extra=[f"(= balance {lit(-5000)})", f"(= amount {lit(MAX)})"]))
        for v in ("reject_at_floor", "always_accept", "always_reject", "extra_cent",
                  "change_on_reject", "accept_no_debit", "debit_twice"):
            yield f"{tag}_bug_{v}", "sat", v, F, problem(F, v, contract(F), models=True)
        yield (f"{tag}_control_accept_no_debit", "unsat", "accept_no_debit", F,
               problem(F, "accept_no_debit", contract(F, exact_debit=False)))


if __name__ == "__main__":
    os.makedirs(OUT, exist_ok=True)
    with open(os.path.join(OUT, "expect.tsv"), "w") as idx:
        for name, want, v, F, text in obligations():
            with open(os.path.join(OUT, name + ".smt2"), "w") as f:
                f.write(text)
            idx.write(f"{name}\t{want}\t{v}\t{F}\n")
