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
- [x] Generate the rules from cvc5's source at 1.5.0 (`rules/gen.py`, 89 rules).
- [x] Add an automatic "wrong rule must fail" test to `m1/lia/run.sh`.

## M2: Tiny typed IR, text view, interpreter, verifier

- [x] Rust/Verus-like text view: parser and type checker (distinct types, checked `i64`, pairs, `if`, `let`, calls, `todo`, no recursion).
- [x] Reference interpreter (`verve run`).
- [x] Obligations per function (`ensures`, range of every executed op, call `requires`, vacuity) as QF_LIA problems.
- [x] cvc5 to Carcara pipeline; counterexamples replayed in the interpreter; JSON diagnostics.
- [x] Evidence cache by obligation hash; replay without the solver; swapped proof rejected.
- [x] Holes (`verve holes`) and `conditional` callers.
- [x] `docs/semantics.md` and the first language card (`verve learn`), with its examples proven in tests.
- [x] Tests: 7 withdraw mutants + control, type and recursion errors, overflow, call preconditions, weak callee contracts, vacuity, holes.
- [x] Local gate instead of CI (CI is costly): git hooks run fmt, clippy, tests and `m1/run.sh` plus a fresh-context AI review on every commit and push. The GitHub workflow exists but is disabled.
- [x] Vacuous `ensures` check: flag implications whose premise can't happen (the plan's `vacuous` for rules, not just `requires`). Top-level `A ==> B` only; nested implications are a later step.
- [x] `%` and `/`: truncating, like Rust. A divisor obligation per op; quotient and remainder are fresh constants defined by linear facts (plus SMT `div` for constant divisors), so `mod` never reaches the checker. Code only, not contracts.
- [x] Carcara rejects some cvc5 proofs with a sort error: cvc5's Alethe printer leaves fractional coefficients on Int terms (`(* 1/2 x)`) in `la_generic` steps from `MACRO_ARITH_SCALE_SUM_UB` (cvc5 issue #13214, open). Retries with cvc5 `--simplification=none`, then `--arith-prop=none`, fix most cases (`amount * pct / 100` proves). Still `unsupported`: some facts mixing several divisions (`x / 10 + x % 10`). Carcara's `--allow-int-real-subtyping` fixes all known cases but relaxes the trusted checker's sort rules. Decided (2026-12-17): keep Carcara strict, no flag. Done as `src/sortfix.rs`: the fractions sit inside terms (`(* 10/9 x)` with `x: Int`), not just in coefficients, so instead of scaling, after a sort error each Int operand of mixed Int/Real arithmetic is rewritten as Real with `to_real` pushed down to its atoms (so linear arithmetic sees the same sum), names are defined once at first use, and strict Carcara checks the result. A wrong repair can only cost a proof. `x / 10 + x % 10` now proves (`tests/cases/div_mixed.vv`).
- [x] `/` and `%` in contracts: same rounding as code on exact integers; each divisor in a function's own contract needs a proof that it is nonzero where evaluated (Dafny-style well-definedness), and elsewhere a zero divisor leaves the quotient unknown.
- [ ] Obligation size: each obligation copies every earlier fact, so a function with n calls to a callee whose contract has size k makes about n * n * k text (100 calls to a 100-conjunct `requires`: 42 MB without division, 0.43 GB with a division in each conjunct). Decided (2026-12-17): in M4, store each fact once as an immutable object by hash and build each problem's text only when sending it (fixes memory and disk). Trimming facts per goal waits until solver time hurts, since it changes what `proven` checks.
- [ ] Codegen note: x86 `idiv` traps on `i64::MIN % -1`, but Verve defines it as 0; the backend must special-case it.
- [x] Let-bound names in `verve holes` scope lists (innermost `let` hides an outer name).
- [x] Assume each executed op's range in later goals (execution stops at the first overflow). Today an op after one that must overflow (`x + 1 + 1` with `x == i64::MAX`) is `unknown`, not proven unreachable.

## M3: English workflow through the CLI

Exit (from `plan.md`): the overdraft demo runs end to end with change reports and checked proofs; an unapproved weakening is blocked; all seven broken withdrawals give replayed counterexamples and the weakened-contract control verifies; a fresh model passes the language-card test.

- [x] Clause labels (optional at first): `ensures name: expr` (and `requires`), so every obligation has a stable name (`withdraw.ensures.accept_within_limit`) that survives edits and reordering.
- [x] Labels required on every `requires` and `ensures` clause (decided 2026-12-17): in M4 the label is how text maps back to the rule's stable ID.
- [x] Naming (decided 2026-12-17): camelCase for functions, parameters, `let` names and labels; PascalCase for types. `verve check` rejects `_` in names and suggests the camelCase form. Rename examples, tests, demo and card.
- [x] Example: drop `startOk` from the overdraft `withdraw` in `examples/withdraw.vv` (none of its proofs needs it; it only burdens callers). The demo's earlier versions keep it (the floor-only ones need it for their minimum-balance guarantees). A function may still have such a rule.
- [x] `verve compare OLD NEW FUNC`: compare two versions of a function's contract on the inputs both allow. Per clause: kept, stronger or weaker, each with a checked proof or a replayed example. List inputs the new `requires` newly allows or rejects, with an example each.
- [x] The seven broken withdrawals and the control from `plan.md` (`tests/spec/`, test `spec_catches_seven_broken_withdrawals`).
- [x] Spec mutation testing (general, `verve mutants`): `verve mutants FILE FUNC` makes small broken variants of the body (flip a comparison, off-by-one constants, swap branches, drop an update) and reports any the contract fails to catch, as a hint that a rule is missing.
- [x] Change report: `verve report OLD NEW` lists added, removed and kept guarantees, changed behavior on examples, affected callers, reused proofs (evidence cache hits) and open obligations. It marks which differences are proven, which come from replayed examples, and which are the AI's reading.
- [ ] Approved rules (mechanism done: `verve compare APPROVED CURRENT` checks every function and fails on any weakening; decided 2026-12-17): a protected record of the approved contracts. `verve check` fails a change that weakens an approved rule (narrower inputs, weaker guarantee, dropped clause) unless a human approved it. The human approves with `verve approve`, which shows the change in plain English and signs it with their SSH key (the AI has no key); the hook refuses unsigned changes to the approved copy. One signature covers a whole batch. A signed policy decides what needs approval; default: ask only on weakening (strengthening is free). Other policies: hands-off, protect only marked rules. Changing the policy always needs a signature. The approved copy moves into the M4 store; signing stays.
- [x] `inconsistent` status: after a replayed ensures disproof, a checked proof that no result meets every ensures on that input; `conflict` names the clauses involved (demo step 3).
- [x] Overdraft demo script (test `overdraft_demo_end_to_end`, files in `tests/demo`): the five steps from `plan.md` as a scripted CLI session with the expected outputs, run by the tests.
- [x] Budgeted context: `verve context FILE FUNC [--budget=N]` (plan.md "Holes and context"). Still open from that section: `history` (needs the graph store, M4).
- [x] `verve guarantees FILE FUNC`: each `ensures` clause, its status, and the facts its proof rests on.
- [x] `verve callers FILE FUNC`: every call site and the status of each callee `requires` there.
- [x] `verve examples FILE FUNC`: the solver proposes inputs on and next to each comparison's edge and at each parameter's extremes (small values first); the interpreter checks `requires` and the edge, and gives every result.
- [x] `verve examples`: also cover comparisons over `let`ed names and `result`.
- [x] `verve examples`: also cover comparisons over a call's result (a fresh value with the callee's `ensures`), and model callee `requires` on the way.
- [x] `verve impact FILE FUNC CLAUSE`: every proven obligation in the program that has the clause as a fact, proven again without it: needs it (confirmed counterexample), doesn't (checked proof) or unsettled.
- [x] `verve why FILE OBLIGATION`: the facts a proven obligation needs, found by re-proving without each group (parameter types, each `requires`, each callee `requires`/`ensures` clause per call, earlier arithmetic and divisors). Every reduced proof is Carcara-checked; each needed fact has a counterexample without it.
- [ ] Language-card test harness: a fresh model gets only `verve learn`, the examples and an English task in an empty directory; hidden behavior checks score the result. Record tokens, first-try result and repairs. Built and stashed (`stash@{0}`); decided 2026-12-17: run each test in a Docker container (hard memory cap, no view of hidden files) instead of patching isolation holes, and write harder tasks.

## M4: SQLite graph, proof cache and drafts

Decided 2026-12-17:

- [ ] The database is the source of truth, not `.vv` files; the database has no files. Functions, contracts, evidence and intent, grouped by namespaces (`bank.withdraw`).
- [ ] `verve show NAME` streams Verve text out of the database; `verve put FILE` reads text in and saves new versions in a draft, refusing if the text's base version is stale.
- [ ] Git keeps a deterministic export bundle for sharing and backup; hooks and the review gate check the bundle.
- [ ] Facts stored once by hash; problems built on demand (see Obligation size).
- [ ] `history` (from M3).
- [ ] Assets (files, images): objects in the store named by the hash of their bytes, added with a name in a namespace (`verve asset add logo.png --as ui.logo`), versioned like code; code refers to them by name, the checker knows the exact bytes, and builds pack them (M5). Small ones (up to about 1 MB) in SQLite, big ones in a folder next to it named by hash. Backup for now: copy the database and that folder somewhere (ask the human where). Syncing databases between machines, and replacing parts of GitHub, comes later (team server).
- Later (M6, with structs and enums): Elixir-style clauses with guards, with a proof that every input matches a clause.

## M6 notes (decided direction, 2026-12-17)

- Out of memory: no proof can promise the machine has memory, so allocation is visible. A function that allocates declares it (`needs alloc`); each allocation returns ok or out-of-memory and the checker makes the caller handle both. Nothing is thrown. M8 resource bounds prove how much a request can allocate, so a program can reserve it up front and a bounded path can't fail partway.
- Stack: recursion stays banned and loops don't grow the stack, so the maximum stack size stays computable before the program runs.

## M7 notes (decided direction, 2026-12-17)

- Shutdown and kill: assume a program can die at any instruction. A shutdown request (SIGTERM) arrives as a message to a process; its handler has a time limit, and M8 bounds prove it finishes within it with data rules intact. A hard kill (SIGKILL, crash, power loss) can't be caught, so every durable change is all-or-nothing (a transaction), rules about stored data are proven at every commit point, and recovery replays from recorded inputs under a supervisor.
