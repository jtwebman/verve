# RARE rules for Carcara

`cvc5-1.5.0.rare` is the rules file Carcara needs to check the `rare_rewrite` steps in cvc5's Alethe proofs. It is trusted: a wrong rule could let a bad proof through. So we don't write it by hand. `gen.py` builds it from cvc5's own sources.

Rebuild with `python3 rules/gen.py`. It needs network, `~/.local/bin/cvc5` (1.5.0) and `~/.local/bin/carcara-main` (d353dcb). It takes about 40 seconds.

## Where the rules come from

All files are at cvc5 tag `cvc5-1.5.0` (commit 2a078f0), pinned by sha256 in `gen.py` and listed at the top of the output.

- `src/theory/booleans/rewrites`, `builtin/rewrites`, `uf/rewrites`, `arith/rewrites`: cvc5's rewrite rules in its RARE language. `gen.py` translates them.
- `proofs/alethe/rewrites.eo`, only the section "used by Alethe's translation": 10 rules that cvc5's Alethe printer emits but that live in C++, not in the RARE files. `ite-eq` and `distinct-false` are the ones we use.

## What gen.py does to each rule

1. Translates the RARE form to Carcara's `declare-rare-rule` form, the way cvc5's own `rewrites.eo` does:
   - `?` (any type) becomes a type variable `@T0`, `@T1`, and so on.
   - A rule's condition becomes `:premises`. `(not X)` becomes `(= X false)`, a plain `X` becomes `(= X true)`, and `and` is split into one premise per part.
   - A `define-rule*` rule with a context becomes one step: the left side equals the context with `_` replaced.
   - `:args` lists every parameter in order. That is the order cvc5 prints them.
2. Renames cvc5's internal total operators `div_total`, `mod_total` and `/_total` to `div`, `mod` and `/`, because cvc5's Alethe printer does the same.
3. Fixes two typos in `rewrites.eo` that stop Carcara from parsing it: in `ite-eq`, `(t2 @T1)` becomes `(t2 @T0)`, and in `or-not-refl`, `(T0 Type)` becomes `(@T0 Type)`.
4. Keeps only rules for our theories: Booleans, equality and `ite`, and Int arithmetic. Rules about Int and Real together (`to_real`, `to_int`) are kept, because cvc5 proves Int facts by way of fractions like `7/2`.
5. Asks cvc5 whether each rule is valid under SMT-LIB rules. List parameters are tried at lengths 0, 1 and 2. Type variables are tried as Int. If cvc5 does not say `unsat` for the negation, the rule is dropped.
6. Checks that each rule parses on its own in Carcara. If not, it is dropped.

Result: **89 rules kept, 24 dropped.**

## Dropped rules

| dropped rule | source | why |
|---|---|---|
| uf-bv2nat-int2bv | uf | bit-vector rule (not a Verve theory yet) |
| uf-bv2nat-int2bv-extend | uf | bit-vector rule |
| uf-bv2nat-int2bv-extract | uf | bit-vector rule |
| uf-int2bv-bv2nat | uf | bit-vector rule (uses `int_to_bv`, which is not SMT-LIB) |
| uf-bv2nat-geq-elim | uf | bit-vector rule |
| uf-int2bv-bvult-equiv | uf | bit-vector rule |
| uf-int2bv-bvule-equiv | uf | bit-vector rule |
| uf-sbv-to-int-elim | uf | bit-vector rule |
| arith-div-total-zero-real | arith | Real only. Also false in SMT-LIB: it says x / 0 = 0 |
| arith-div-total-zero-int | arith | Real only. Also false in SMT-LIB, same reason |
| arith-int-div-total-zero | arith | false in SMT-LIB: says `(div x 0) = 0`, but SMT-LIB leaves it open. cvc5 finds a counterexample |
| arith-int-mod-total-zero | arith | false in SMT-LIB: says `(mod x 0) = x`. cvc5 finds a counterexample |
| arith-int-div-total-over-mod | arith | false in SMT-LIB when the divisor is 0. cvc5 finds a counterexample |
| arith-geq-norm1-real | arith | Real only |
| arith-eq-elim-real | arith | Real only |
| arith-div-int-to-real | arith | Carcara rejects it: `/` on two Ints is a sort error |
| arith-div-total-int-to-real | arith | Carcara rejects it, same reason |
| arith-mod-over-mod | arith | cvc5 could not confirm it in 20 s (nonlinear `mod`) |
| arith-mod-over-mod-mult | arith | cvc5 could not confirm it in 20 s (nonlinear `mod`) |
| arith-divisible-elim | arith | uses cvc5's `divisible`, which is not SMT-LIB |
| arith-abs-real-gt | arith | Real only |
| or-not-refl | alethe | Carcara rejects `(or xs)` with one argument. Only used for quantifiers |
| mod-elim | alethe | false in SMT-LIB when the divisor is 0. cvc5 finds a counterexample. See below |
| abs-elim-real | alethe | Real only |

## Does it work?

- All 9 M1 LIA proofs (`m1/lia/run.sh`) check as `valid` with this file. Their 91 `rare_rewrite` steps use 8 rules. The old hand file had Int-only versions of `arith-elim-gt`, `arith-elim-lt` and `arith-elim-leq`. cvc5's versions take any type, and Carcara still matches all 91 steps. The hand file is deleted.
- `m1/lia/run.sh` now has a "wrong rule must fail" test. It swaps `s` and `t` in `arith-elim-leq` in a temp copy of this file. Carcara then says `invalid` on the `f5000_extreme` proof, which is `valid` with the real file.

## Stress test (for M2)

14 small extra LIA obligations, all unsat, kept outside the repo. They use `and`, `or`, `not`, `=>`, `xor`, `distinct`, `ite` on Int and Bool, nested comparisons, clamp/abs/max shapes, multiplication by constants, i64 range checks, a parity fact (`2x = 4y + 7`), `div` and `mod` by a constant.

13 of 14 check as `valid` with zero holes. The rules they used: arith-elim-gt, arith-elim-lt, arith-elim-leq, arith-leq-norm, arith-geq-tighten, arith-geq-norm1-int, arith-eq-elim-int, arith-int-eq-conflict, arith-int-geq-tighten, arith-int-div-total, arith-int-mod-total, bool-double-not-elim, bool-impl-false1, eq-refl, ite-eq, ite-not-cond, distinct-false.

What we learned:

1. **Int proofs need Int/Real rules.** The parity case and the i64 range case with `5*x` use `arith-int-eq-conflict` and `arith-int-geq-tighten`. They take a Real argument like `7/2` and are about `to_real`. A filter for "Int only" broke these, so the filter keeps Int/Real bridge rules.
2. **`mod` does not check.** `(mod x 2)` makes cvc5 emit `mod-elim`: `(mod a b) = (- a (* b (div a b)))`, with no premise that `b` is not 0. In SMT-LIB that rule is false when `b` is 0, so we left it out, and Carcara says "rule mod-elim was not found". Adding it would make the checker trust a false fact. For M2: either avoid `mod` (and `%`), or we need an Int rule with a `b != 0` premise, which needs cvc5 to print one. `div` by a constant works (it uses `arith-int-div-total`, which has that premise).
3. Everything else in the list above (Booleans, `ite`, `=>`, `xor`, `distinct`, constants times variables) checked with no missing rules. `xor` and `=>` are handled by other Alethe rules, not `rare_rewrite`.
