#!/usr/bin/env python3
"""Independent evaluator for the M1 withdrawal obligations.

Replays a solver counterexample without trusting the solver:
    python3 m1/eval.py <variant> <floor> <balance> <amount>
exits 0 if the input is valid and the variant breaks the contract there
(a real counterexample), 1 otherwise. With no arguments it runs a self-check.
"""
import sys

I64_MIN, I64_MAX = -(2**63), 2**63 - 1


def chk(x):
    """Checked i64: any out-of-range intermediate is a failure, never a wrap."""
    if not I64_MIN <= x <= I64_MAX:
        raise OverflowError(x)
    return x


def valid(floor, balance, amount):
    return (I64_MIN <= balance <= I64_MAX and I64_MIN <= amount <= I64_MAX
            and amount > 0 and balance >= floor)


def contract(floor, balance, amount, result):
    """The approved rule, over unbounded integers."""
    accepted, new = result
    if accepted != (balance - amount >= floor):
        return False
    return new == (balance - amount if accepted else balance)


def guard(b, a, f, strict=False):
    lim = chk(a + f)
    return b > lim if strict else b >= lim


VARIANTS = {
    "correct":          lambda b, a, f: (True, chk(b - a)) if guard(b, a, f) else (False, b),
    "reject_at_floor":  lambda b, a, f: (True, chk(b - a)) if guard(b, a, f, True) else (False, b),  # the `>` bug
    "always_accept":    lambda b, a, f: (True, chk(b - a)),
    "always_reject":    lambda b, a, f: (False, b),
    "extra_cent":       lambda b, a, f: (True, chk(chk(b - a) - 1)) if guard(b, a, f) else (False, b),
    "change_on_reject": lambda b, a, f: (True, chk(b - a)) if guard(b, a, f) else (False, chk(b - 1)),
    "accept_no_debit":  lambda b, a, f: (True, b) if guard(b, a, f) else (False, b),
    "debit_twice":      lambda b, a, f: (True, chk(chk(b - a) - a)) if guard(b, a, f) else (False, b),
}


def breaks(variant, floor, balance, amount):
    """True if (floor, balance, amount) is a valid input where the variant fails."""
    if not valid(floor, balance, amount):
        return False
    try:
        result = VARIANTS[variant](balance, amount, floor)
    except OverflowError:
        return True  # an overflow on a valid input is a failure too
    return not contract(floor, balance, amount, result)


def self_check():
    # The plan's demo table, new rule (floor -5000 cents).
    table = [(0, 100, (True, -100)), (0, 5000, (True, -5000)),
             (0, 5001, (False, 0)), (-4900, 100, (True, -5000))]
    for b, a, want in table:
        assert VARIANTS["correct"](b, a, -5000) == want, (b, a)
    # The extreme case from the plan must reject without overflow.
    assert VARIANTS["correct"](-5000, I64_MAX, -5000) == (False, -5000)
    # The correct code never breaks the contract on edge inputs; every bug does somewhere.
    edges = [I64_MIN, I64_MIN + 1, -5001, -5000, -4999, -1, 0, 1, 4999, 5000, 5001, I64_MAX - 1, I64_MAX]
    for f in (0, -5000):
        for b in edges:
            for a in edges:
                assert not breaks("correct", f, b, a), (f, b, a)
        for v in VARIANTS:
            if v != "correct":
                assert any(breaks(v, f, b, a) for b in edges for a in edges), (v, f)
    print("eval.py self-check ok")


if __name__ == "__main__":
    if len(sys.argv) == 1:
        self_check()
    else:
        v, f, b, a = sys.argv[1], *map(int, sys.argv[2:5])
        sys.exit(0 if breaks(v, f, b, a) else 1)
