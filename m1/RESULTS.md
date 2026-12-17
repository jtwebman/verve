# M1 results: proof feasibility

Run 2026-12-16. Rerun everything with `bash m1/run.sh` (about 10 s; exits non-zero on any surprise).
Details per encoding: [lia/NOTES.md](lia/NOTES.md), [bv/NOTES.md](bv/NOTES.md).

## Verdict

**Use the LIA encoding** (unbounded integers with explicit `i64` range checks). Both encodings pass every check, but LIA proofs are hundreds of times smaller and faster, and need fewer trusted rules.

The M1 "done when" holds: every demo proof replays in an independent checker with zero `hole` steps, every broken version gets a replayed counterexample, and every tamper test is rejected.

## Both encodings, same 23 obligations

| | LIA | Bit-vectors |
|---|---|---|
| Proofs (unsat) | 9 of 9 `valid` | 9 of 9 `valid` |
| `hole` steps | 0 | 0 |
| Broken versions caught and replayed in `eval.py` | 14 of 14 | 14 of 14 |
| Control (exact-debit rule removed) verifies | yes | yes |
| Tamper tests rejected | 5 of 5 | 4 of 4 |
| Total proof size | 127 KB | about 36 MB |
| Main proof (`correct`, F = -5000) | 29 KB, 358 steps | 13.4 MB, 31,234 steps |
| Solve time per obligation | 8 to 25 ms | 10 ms to 1.9 s |
| Check time per proof | 8 to 30 ms | 10 to 240 ms |
| Trusted rewrite rules (`rules.rare`) | 8 | 14, plus a rule rename |
| cvc5 extras | none | `bvsaddo` has no Alethe proof, so overflow uses sign extension |

Bit-vector proofs are large because every 64-bit add and compare is bit-blasted into a circuit. That cost grows with every operation, so it would only get worse on real programs.

## The recipe that works

```sh
cvc5 --dump-proofs --proof-format-mode=alethe \
     --proof-granularity=dsl-rewrite --proof-alethe-res-pivots X.smt2 \
  | sed '1,2d;$d' > X.alethe
carcara-main check -s --check-granularity elaborated --rare-file rules.rare X.alethe X.smt2
```

The output must be exactly `valid`. `holey` or `invalid` is a failure. Checking never uses flags that skip rules or call a solver.

- **cvc5 1.5.0.** Any granularity other than `dsl-rewrite` leaves `hole` steps (4 to 57 per LIA proof, 985 in one BV proof).
- **Carcara, unreleased `main` (git `d353dcb`).** The 1.1.0 release checks none of our proofs. It doesn't know `poly_simp`, `evaluate` or `rare_rewrite`, can't read cvc5's negative literals, and has no bit-vector support.
- **`rules.rare`.** cvc5's `dsl-rewrite` steps cite named rewrite rules (RARE), and Carcara checks each step against a rule file. Neither tool's release ships that file, so we wrote the 8 rules our proofs use by hand. Each one is a simple fact about integers or booleans, checked by hand.

## What we now trust

- The obligation generator (`lia/gen.py`) and our encoding of the contract and code.
- Carcara `main` at `d353dcb`.
- `lia/rules.rare` (8 rules). A wrong rule could let a bad proof through. `bv/run.sh` checks automatically that a wrong rule makes a proof fail. For LIA that was only tested by hand once.
- The `sed` that strips cvc5's wrapper lines.

cvc5 itself is **not** trusted. Every answer it gives is either re-checked by Carcara (unsat) or replayed in `eval.py` (sat).

## The rule fragment for our kernel

The LIA proofs use 33 Alethe rules and 8 RARE rewrites. That's the starting list our own kernel must check.

- **Logic:** resolution, reordering, contraction, cong, trans, symm, refl, equiv1, equiv2, equiv_pos2, or, or_neg, and, and_pos, and_neg, and_intro, not_and, implies_neg1, implies_neg2, not_implies2, implies_simplify, equiv_simplify, ite1, ite2, true, false, subproof.
- **Arithmetic:** la_generic, poly_simp, poly_simp_rel, evaluate, aci_simp.
- **RARE:** bool-double-not-elim, eq-refl, ite-eq, arith-elim-gt, arith-elim-lt, arith-elim-leq, arith-eq-elim-int, arith-leq-norm.

## Left out or still open

- Loops, termination, unsigned ints and slice bounds weren't tested. They wait for the milestones that need them, as planned.
- We depend on an unreleased Carcara commit. Keep it pinned until a release includes these rules.
- `rules.rare` is hand-written. Better: generate it from the RARE files in cvc5's source at the same version, so the rules match cvc5 exactly.
- **Kernel choice.** Carcara is Rust and can be used as a library. The simplest path is to use it as our checker now, and only write our own smaller kernel once the rule list stops growing.
