# Backlog

## M1: Proof feasibility

Goal: choose a proof encoding and a checkable proof fragment for the overdraft demo, before any compiler exists. Everything lives in `m1/`.

### The obligations (shared by both encodings)

- Inputs: `balance`, `amount` (both `i64`), floor `F` (`0` for the old rule, `-5000` for the new one).
- Preconditions: `amount > 0`, `balance >= F`.
- Contract (unbounded integers): accept exactly when `balance - amount >= F`. Accept means new balance is `balance - amount`. Reject means balance unchanged.
- Code: `if balance >= amount + F { (true, balance - amount) } else { (false, balance) }`.
- Range: every intermediate the code evaluates stays in `i64` on its path.

### Tasks

- [x] Install cvc5 1.5.0 and Carcara 1.1.0. Record versions.
- [x] `m1/eval.py`: an independent evaluator for the contract, the correct code and every broken version, used to replay counterexamples.
- [x] **LIA encoding** (`m1/lia/`): unbounded ints with `i64` range limits. Correctness for both floors, plus range checks on every intermediate. Includes the `balance = -5000, amount = i64::MAX` case.
- [x] **Bit-vector encoding** (`m1/bv/`): same obligations in 64-bit bit-vectors with explicit overflow checks.
- [x] **Broken versions**, in both encodings: `>` instead of `>=`, always accept, always reject, reject exactly at the floor, take one extra cent, change the balance on rejection, accept without debiting, debit twice. Each must be `sat`, and its model must replay as a real contract violation in `eval.py`.
- [x] **Control**: drop the exact-debit rule and confirm "accept without debiting" now verifies.
- [x] **Proof checking**: every `unsat` result gets an Alethe proof checked by Carcara. Record rules used, `hole` and other unchecked steps, proof size, solve time and check time.
- [x] **Tamper tests**: an edited proof fails, and a valid proof checked against a different obligation fails.
- [x] `m1/run.sh`: reruns everything and exits non-zero on any surprise.
- [x] `m1/RESULTS.md`: the comparison table, the chosen encoding, the supported rule list for the kernel, and what's left out.

### Done when (met 2026-12-16, see `m1/RESULTS.md`: LIA chosen)

One encoding replays every demo proof in Carcara with no `hole` or unchecked steps, every broken version gets a replayed counterexample, and the tamper tests fail as they should.

### M1 follow-ups

- [ ] Pin Carcara to `main` at `d353dcb` until a release includes `poly_simp`, `evaluate` and `rare_rewrite`.
- [ ] Generate `rules.rare` from the RARE files in cvc5's source at 1.5.0, instead of writing it by hand.
- [ ] Add an automatic "wrong rule must fail" test to `m1/lia/run.sh` (the bit-vector side has one).
