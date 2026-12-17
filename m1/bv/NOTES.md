# M1 bit-vector encoding: results

Rerun: `bash m1/bv/run.sh` (about 8 s). It exits non-zero on any surprise.

## Verdict

Every unsat obligation has an Alethe proof that Carcara main (git d353dcb) checks as `valid`, with 0 holes, under `-s --check-granularity elaborated`. Every broken variant gets a model that replays in `eval.py`. All four tamper tests are rejected. Carcara 1.1.0 cannot check any BV proof: it can't even parse `(_ BitVec 64)`.

This needs three things the LIA side may not: Carcara main (not 1.1.0), a hand-written RARE rules file (`rules.rare`, 14 rules, trusted), and a rename of cvc5's bitblast rule names. Details below.

## Files

- `gen.py` writes `obligations/*.smt2`. Line 1 of each file says the expected result.
- `check.py` runs cvc5, Carcara and `eval.py`, then the tamper tests, and prints the table and rule histogram.
- `rules.rare` holds the RARE rewrite rules the proofs use. Carcara checks every `rare_rewrite` step against it but trusts the rules, so it is part of the trust base.
- `out/` holds the proofs as checked, plus the tampered files.

## Encoding

- Machine values are `(_ BitVec 64)` with `bvsge`, `bvsgt`, `bvadd`, `bvsub`.
- The contract is exact: `balance - amount` is computed in 65 bits (`sign_extend 1`), where it can't wrap. The new balance must equal it after sign extension.
- Overflow check is by sign extension: `sx(x) op sx(y) = sx(x op y)` in 65 bits. `bvsaddo` gives the same unsat, but cvc5 refuses to print an Alethe proof for it ("Proof unsupported by Alethe: contains operator bvsaddo"). `ovf_add_bvsaddo_*` records that and is expected.
- Broken variants also assume |balance|, amount <= 10^6, so a model shows a contract bug, not an overflow.
- Pure bit-vectors only. There is no bv2int variant.

## Results

| obligation | result | solve s | proof bytes | steps | holes | carcara-main | check s |
|---|---|---|---|---|---|---|---|
| correct_f0 | unsat | 0.54 | 3,442,924 | 17,810 | 0 | valid | 0.08 |
| correct_f5000 | unsat | 1.91 | 13,437,419 | 31,234 | 0 | valid | 0.22 |
| ovf_add_f0 (`amount + F`) | unsat | 0.01 | 1,658 | 16 | 0 | valid | 0.02 |
| ovf_add_f5000 | unsat | 0.05 | 112,005 | 1,048 | 0 | valid | 0.02 |
| ovf_sub_f0 (`balance - amount`, accept path) | unsat | 0.08 | 301,082 | 2,806 | 0 | valid | 0.03 |
| ovf_sub_f5000 | unsat | 0.10 | 392,916 | 3,542 | 0 | valid | 0.03 |
| extreme_f5000 (b=-5000, a=i64::MAX) | unsat | 0.01 | 9,363 | 79 | 0 | valid | 0.01 |
| control_f0 (no exact-debit, accept_no_debit) | unsat | 0.63 | 4,805,540 | 18,157 | 0 | valid | 0.08 |
| control_f5000 | unsat | 1.87 | 13,534,601 | 29,622 | 0 | valid | 0.20 |
| ovf_add_bvsaddo_f0 / f5000 | unsat | 0.02 | none | | | cvc5 refuses Alethe | |

Carcara 1.1.0 (`check --strict`) says `invalid` on all 9, with a parser error at `(_ BitVec 64)`.

Broken variants: all 14 are sat and replay (`eval.py` exits 0). Solve time is 0.01 to 0.05 s.

| variant | F=0 (b, a) | F=-5000 (b, a) |
|---|---|---|
| reject_at_floor | 1, 1 | 240764, 245764 |
| always_accept | 524287, 524288 | -911, 4097 |
| always_reject | 1, 1 | 999543, 524288 |
| extra_cent | 999937, 524288 | 656895, 658819 |
| change_on_reject | 245901, 393216 | 511487, 778240 |
| accept_no_debit | 916116, 524288 | 293491, 4096 |
| debit_twice | 1000000, 524288 | 585, 3746 |

Models can change between cvc5 runs. The table above is one run.

Tamper tests (all rejected, as they should be):

| test | carcara-main says |
|---|---|
| one bit flipped in a `bitblast_const` step of correct_f0 | invalid: "const is 0 but bitblasting computes to 1" |
| correct_f0 proof against correct_f5000 problem | invalid: assume does not match the problem |
| correct_f0 proof against ovf_add_f0 problem | invalid: assume does not match the problem |
| control_f0 proof with a wrong `bv-sle-eliminate` in the rules file | invalid at that rare_rewrite step |

The last test shows RARE steps are really checked against the file. It also shows the flip side: if the file held a wrong rule that still matched, Carcara would accept it. So the file must be reviewed like kernel code.

## Rule histogram (all 9 proofs)

Alethe rules: resolution 26842, reordering 18334, or_neg 14493, and_pos 11690, cong 9466, rare_rewrite 3440, trans 3158, equiv_pos2 1948, aci_simp 1842, or 1797, refl 1775, and_neg 1661, contraction 1660, or_pos 1161, and_simplify 923, xor_neg2 765, xor_neg1 754, xor_pos1 751, xor_pos2 653, equiv_neg1 343, equiv_pos1 298, equiv_neg2 286, evaluate 35, poly_simp 28, equiv1 22, equiv2 22, bitblast_slt 22, bitblast_sext 18, bitblast_const 16, bitblast_var 15, bitblast_add 15, and 13, poly_simp_rel 13, ac_simp 10, bitblast_neg 10, bitblast_eq 9, implies_neg1 4, implies_neg2 4, not_equiv1 2, not_equiv2 2, equiv_simplify 2, true 2, false 2, ite1 2, ite2 2, not_and 2, implies_pos 1, symm 1.

RARE rules inside rare_rewrite: bool-eq-false 778, bool-double-not-elim 772, eq-symm 708, bool-xor-false 416, bool-eq-true 287, bool-xor-true 234, eq-refl 197, bv-sge-eliminate 16, bv-sle-eliminate 16, bv-sgt-eliminate 7, ite-not-cond 3, ite-eq-branch 2, bool-impl-true1 2, ite-eq 2.

So a kernel for this fragment needs: resolution and the clause rules, cong/trans/refl/symm, aci_simp and and_simplify, evaluate, poly_simp and poly_simp_rel over bit-vectors, 7 bitblast rules (const, var, add, neg, slt, sext, eq), and 14 RARE rewrites.

## Exact tool flags

- cvc5 1.5.0 (git 2a078f0): `cvc5 --dump-proofs --proof-format-mode=alethe --proof-granularity=dsl-rewrite --proof-alethe-res-pivots X.smt2`
- Models: `cvc5 --produce-models X.smt2` with `(get-value (b a))`.
- Primary checker, Carcara git d353dcb: `carcara-main check -s --check-granularity elaborated --rare-file rules.rare X.alethe X.smt2`. Output must be exactly `valid`.
- Secondary, Carcara 1.1.0 (5d817d8): `carcara check --strict X.alethe X.smt2`.
- Never used: `-i`, `--ignore-hole-args`, `--check-hole-rewrites`, `--allowed-rules`, `--smt-solver`, `--sat-solver`, `-x`, `--lia-solver`.

Trusted text transforms (in `check.py`, `to_alethe`):
1. Drop cvc5's `unsat` line and the outer `( ... )` around the proof.
2. Rename rules: `bv_bitblast_step_X` to `bitblast_X`, dropping a `bv` prefix, with `equal` to `eq` and `sign_extend` to `sext`. The bitblast terms (`@bbterm`, `@bit_of`) already match. Only the names differ.

## What fails and why

- **Carcara 1.1.0**: it has no BV support. It can't parse `(_ BitVec n)`, and it has no bitblast rules.
- **Carcara main without `--rare-file`**: invalid, "the rule bool-double-not-elim was not found". cvc5 does not ship its RARE rules as a file, so I wrote the 14 used here by hand from the step instances. Each is a one-line, obviously sound rewrite. The three `bv-s*-eliminate` rules use a width parameter (`(n Int)`), so one rule works at any width.
- **Carcara main with cvc5's rule names**: invalid, "unknown rule" at `bv_bitblast_step_const`. Fixed by the rename above.
- **`bvsaddo` / `bvssubo`**: cvc5 solves them but prints no Alethe proof. Use the sign-extension form instead.
- **Granularity**: on correct_f0, default, `rewrite` and `theory-rewrite` each give 985 `hole` steps. `dsl-rewrite` gives 0.
- **`--proof-alethe-testing`**: cvc5 refuses Alethe ("contains operator bvsgt"). That flag turns off BV support, which cvc5 calls experimental.

## Size

The proofs are bit-blasted, so they're big for such small programs. Overflow checks are 2 KB to 390 KB. The full correctness and control obligations are 3.4 MB to 13.5 MB (18k to 31k steps). F=-5000 is about 4x the size of F=0, because a nonzero constant in the adder doesn't simplify away. Checking is still fast (under 0.25 s each), and solving takes under 2 s. The hard parts are a 64-bit adder and comparator per operation, so size should grow about linearly with the number of arithmetic ops. It would get much worse with multiply or divide.
