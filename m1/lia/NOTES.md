# M1 LIA encoding: notes

Rerun everything with `bash m1/lia/run.sh`. It exits 1 on any surprise.

## Result

All 23 obligations came out as expected. All 9 unsat proofs pass Carcara (git main) in strict mode with zero holes. All 14 counterexamples replay in `eval.py`. All 5 tamper tests are rejected.

Carcara 1.1.0 (the release) rejects every proof, because it does not know `rare_rewrite`, `poly_simp`, `poly_simp_rel`, `evaluate` or `aci_simp`.

## Encoding

`gen.py` writes `obl/*.smt2` in `QF_LIA`. `balance`, `amount` and `new` are `Int`. `acc` is `Bool`. Each file asserts the i64 range of both inputs, `amount > 0`, `balance >= F`, the code as `acc = ...` and `new = ...`, and the negated goal. So unsat means proven. The sat files also ask for `(get-value (balance amount))`.

## Per obligation (last run)

| obligation | result | solve s | proof bytes | steps | holes | carcara-main | check s | model |
|---|---|---|---|---|---|---|---|---|
| f0_correct | unsat | 0.022 | 28870 | 355 | 0 | valid | 0.030 | |
| f0_range_guard (`amount + F`) | unsat | 0.010 | 2744 | 28 | 0 | valid | 0.009 | |
| f0_range_debit (`balance - amount`, accept path) | unsat | 0.008 | 18768 | 220 | 0 | valid | 0.009 | |
| f0_control_accept_no_debit | unsat | 0.009 | 2343 | 24 | 0 | valid | 0.009 | |
| f5000_correct | unsat | 0.009 | 29174 | 358 | 0 | valid | 0.008 | |
| f5000_range_guard | unsat | 0.011 | 15151 | 178 | 0 | valid | 0.024 | |
| f5000_range_debit | unsat | 0.009 | 19284 | 226 | 0 | valid | 0.009 | |
| f5000_extreme (b=-5000, a=i64::MAX) | unsat | 0.009 | 7930 | 89 | 0 | valid | 0.008 | |
| f5000_control_accept_no_debit | unsat | 0.008 | 2587 | 26 | 0 | valid | 0.009 | |
| f0_bug_reject_at_floor | sat | 0.010 | | | | eval ok | | b=1 a=1 |
| f0_bug_always_accept | sat | 0.009 | | | | eval ok | | b=0 a=1 |
| f0_bug_always_reject | sat | 0.009 | | | | eval ok | | b=1 a=1 |
| f0_bug_extra_cent | sat | 0.013 | | | | eval ok | | b=1 a=1 |
| f0_bug_change_on_reject | sat | 0.009 | | | | eval ok | | b=0 a=1 |
| f0_bug_accept_no_debit | sat | 0.009 | | | | eval ok | | b=1 a=1 |
| f0_bug_debit_twice | sat | 0.009 | | | | eval ok | | b=1 a=1 |
| f5000_bug_reject_at_floor | sat | 0.010 | | | | eval ok | | b=-4999 a=1 |
| f5000_bug_always_accept | sat | 0.008 | | | | eval ok | | b=-5000 a=1 |
| f5000_bug_always_reject | sat | 0.008 | | | | eval ok | | b=0 a=1 |
| f5000_bug_extra_cent | sat | 0.009 | | | | eval ok | | b=0 a=1 |
| f5000_bug_change_on_reject | sat | 0.009 | | | | eval ok | | b=-5000 a=1 |
| f5000_bug_accept_no_debit | sat | 0.009 | | | | eval ok | | b=0 a=1 |
| f5000_bug_debit_twice | sat | 0.010 | | | | eval ok | | b=0 a=1 |

Times are wall clock, including process start. Steps count `step` and `anchor` lines. Total proof size is 127 KB for 9 proofs. The extreme case is proven by plain evaluation: `-5000 + -(2^63-1) >= -5000` evaluates to false.

## Tamper tests (all rejected)

| tamper | Carcara |
|---|---|
| a: `-5000` changed to `-4999` in one `evaluate` step | invalid |
| a2: `>=` flipped to `<=` in one `rare_rewrite` step | invalid |
| a3: final empty-clause step removed | invalid ("proof does not conclude empty clause") |
| b: f5000_extreme proof against f5000_correct problem | invalid (assume not in problem) |
| b2: f0_correct proof against f5000_correct problem | invalid (assume not in problem) |

## Rule histogram (all 9 proofs)

aci_simp 7, and 8, and_intro 1, and_neg 4, and_pos 30, cong 288, contraction 47, equiv1 18, equiv2 2, equiv_pos2 97, equiv_simplify 2, evaluate 96, false 1, implies_neg1 20, implies_neg2 20, implies_simplify 16, ite1 2, ite2 2, la_generic 14, not_and 21, not_implies2 2, or 17, or_neg 40, poly_simp 100, poly_simp_rel 42, rare_rewrite 91, refl 40, reordering 27, resolution 227, subproof 16, symm 20, trans 168, true 2.

That is 33 rules. `rare_rewrite` splits into 8 rewrite rules: arith-elim-gt 6, arith-elim-leq 11, arith-elim-lt 20, arith-eq-elim-int 4, arith-leq-norm 21, bool-double-not-elim 23, eq-refl 4, ite-eq 2.

## Exact tools and flags

- cvc5 1.5.0 (git 2a078f0). Solve: `cvc5 --produce-models X.smt2`. Proof: `cvc5 --dump-proofs --proof-format-mode=alethe --proof-granularity=dsl-rewrite --proof-alethe-res-pivots X.smt2 | sed '1,2d;$d'`.
- Carcara git main d353dcb (`~/.local/bin/carcara-main`), the primary checker: `carcara-main check --strict-parsing --check-granularity elaborated --rare-file ../../rules/cvc5-1.5.0.rare P.alethe X.smt2`. Output must be exactly `valid`. Never used: `-i`, `--ignore-hole-args`, `--check-hole-rewrites`, `--allowed-rules`, `-x`, or any external solver flag.
- Carcara 1.1.0 (`~/.local/bin/carcara`), informational only: `carcara check --strict`, on a copy passed through `fixlits.pl`.

## Surprises and trusted pieces

1. **The proofs need a RARE rule file.** With `dsl-rewrite`, cvc5 emits `rare_rewrite` steps that name cvc5 rewrite rules. Carcara main checks them only against rules you give it with `--rare-file`. No such file ships with cvc5 1.5.0 or Carcara. At first I wrote 8 short Int/Bool rules by hand; they have since been replaced by `rules/cvc5-1.5.0.rare`, generated from cvc5's source (see `rules/README.md`). This file is trusted. A wrong rule would let bad proofs through. The 6 arithmetic and ite rules were each checked once with cvc5 (negation is unsat); the 2 Boolean ones are trivial, and changing one rule makes `run.sh` fail. Without the file, Carcara says "the rule bool-double-not-elim was not found".
2. **Granularity.** Default, `rewrite` and `theory-rewrite` granularity all give holey proofs (4 to 57 `hole` steps each). Only `dsl-rewrite` gives zero holes.
3. **Pivots.** Carcara main accepts `dsl-rewrite` proofs with or without `--proof-alethe-res-pivots` in normal mode. I kept pivots, because the stricter `--check-granularity elaborated` mode requires them. All proofs pass in elaborated mode.
4. **Outer wrapper.** cvc5 prints `unsat`, then the steps wrapped in `( ... )`. We strip the first two lines and the last line. `run.sh` asserts that layout.
5. **Carcara 1.1.0 is not usable.** Its parser rejects cvc5's `-1` literals and `1/1` rationals. `fixlits.pl` respells them as `(- 1)` and `(/ 1.0 1.0)`, a syntax-only trusted transform. After that it parses, but stops at the first unknown rule (`rare_rewrite`, `poly_simp`, `evaluate` or `aci_simp`). Carcara main parses cvc5's literals as printed, so the primary check uses no transform.
6. `la_generic` (14 steps) checks fine in Carcara main without any external solver.
7. All solver models are tiny (|b| <= 5000, a = 1), so overflow never hides a bug. No eval.py problems found.
