# Verve (restart) plan

Written 2026-12-16. The old design lives on branch `v0` and tag `v0-final`.

## Mission

A low-level language that AI writes and humans never read. Humans give intent in English. Every program ships with proof, checked by a tool we trust, that its code meets its spec.

Humans ask the AI what a program does, why, and which guarantees survived a change. The hardest problem: the AI proving the *wrong* spec.

## First demo (end of M3)

One pure withdrawal function, integer cents, run on the interpreter. Assume a valid account, a positive withdrawal and no fees.

1. Human: "Accounts can't go negative." The AI saves the rule and confirms that taking $1 from $0 must fail and leave the balance alone.
2. Human: "Let people overdraft $50." The AI points out that a $50 floor alone still lets the program reject every overdraft. A balance of zero or more passes both rules.
3. The AI asks: "With $0 in the account, must a $1 withdrawal succeed?" If yes, the verifier shows the conflict: success leaves −$1, which breaks the first rule.
4. The human approves replacing the old rule. New contract: succeed exactly when the new balance would be −$50 or more. Success takes the full amount. Rejection changes nothing.
5. The AI shows the edge cases below, explains which rule changed and why, and replays the proofs without the solver.

| Start | Withdraw | Result | End |
|---|---|---|---|
| $0 | $1 | Accept | −$1 |
| $0 | $50 | Accept | −$50 |
| $0 | $50.01 | Reject | $0 |
| −$49 | $1 | Accept | −$50 |

Passes when the interpreter matches the table, the checker proves the contract for all valid inputs, and a program that rejects every withdrawal fails to verify.

## Decisions

| Topic | Decision |
|---|---|
| Compiler | Rust first. Later, rewrite it in Verve and prove it. |
| Proofs | cvc5 with Alethe certificates, checked by Carcara at first. M1 results decide which proof rules our own small kernel must check. |
| Targets | Wasm, x86-64 and arm64 from the start, built together in one milestone (own Wasm emitter, Cranelift for native). JS and JVM maybe later. |
| Storage | SQLite for transactions, indexes and history. Graph objects are immutable and stored by hash. |
| English interface | The AI drives a deterministic CLI. An MCP server can wrap the same commands later. |
| Memory | Ownership, limited borrowing and typed slices with proven bounds. Arenas maybe later, as an allocation strategy. |
| Recursion | None at first. Revisit structural recursion when self-hosting needs it. |

## From English to binary

```text
English -> AI -> proposed contract + examples -> human answers in English
                         |
               approved contract + typed IR
                         |
          +--------------+---------------+
          |                              |
  verification conditions        reference interpreter
          |                              |
  solver -> certificate            example results
          |
  independent checker
          |
  verified IR -> Wasm emitter + Cranelift (x86-64, arm64)
```

Before it changes an approved rule, the AI raises unclear cases, conflicts and weaker guarantees in English. It checks that:

- preconditions allow at least some inputs,
- no rule is true only because its "if" part can never happen,
- old and new contracts are compared on the same inputs.

It shows a concrete counterexample when it can, and it keeps the original request plus the decision that replaced it.

Every function declares `requires`, `ensures` and `needs` (effects). Start with pure functions. Control flow is structured only (`block`, `loop`, `if`, `break`). Loops need an `invariant` and a `decreases` measure. Fixed-width ints (8 to 64 bits, signed and unsigned) need overflow proofs. The withdrawal spec uses math integers, so even a rejected request can be evaluated without wrapping.

## What a proof covers

| Claim | How we know |
|---|---|
| The contract matches what the human meant | The human answers examples, counterexamples and change questions in English. A misread intent can still verify. |
| The IR meets the contract | We trust the IR semantics, type checker, condition generator and proof checker. Each certificate is checked against the exact obligation for this IR and contract. |
| The binary does what the IR says | At first we trust the backends, runtime and hardware, and compare every target with the interpreter. Later, translation validation proves each compiled function matches its IR. |

Only a complete, independently checked proof earns `proven`. Neither the AI nor the solver can grant it. `runtime-checked` and `assumed` facts are reported separately, with their dependencies. A timeout, unsupported step or partial certificate leaves an obligation unresolved. `verve check` reports the counts, and the AI explains assumptions and open obligations in English. A fully proven build has every reachable obligation proven.

## Graph and proof reuse

The graph is the source of truth. The AI reads and writes one canonical text view with real names. There are four separate kinds of objects:

| Object | Holds |
|---|---|
| Function | Typed IR and dependencies, including the contracts it relies on at call sites |
| Contract | Preconditions, postconditions and effects |
| Evidence | The exact obligation, the semantics version and the proof certificate |
| Intent | The original words, author, time, approved examples, decisions and links to the revisions it touched |

Proofs are looked up by obligation and semantics version, and cached certificates are rechecked before use. Editing the English or swapping a certificate doesn't change function hashes. When a function's body changes, only that body is re-verified against its contract. Callers that rely only on the unchanged contract keep their proofs.

## Milestones

| # | Deliverable | Done when |
|---|---|---|
| M0 | Repo reset | `v0` and `v0-final` are saved, and `main` is clean with this plan. |
| M1 | Proof feasibility | The experiments below are done, and a checkable proof fragment is chosen for the demo. |
| M2 | Tiny typed IR, text view, interpreter, verifier | Pure functions with branches, contracts and checked math verify. Returning a pair (accepted, new balance) works. A broken program and a mismatched certificate are both rejected. |
| M3 | English workflow through the CLI | The overdraft demo runs end to end, with in-memory history and independently checked proofs. |
| M4 | SQLite graph and proof cache | Proofs replay without the solver after a restart. Intent edits reuse proofs. Changed obligations or semantics invalidate them. |
| M5 | Wasm, x86-64 and arm64 backends together | Each output bundles its IR, contracts and certificates. All three targets match the interpreter on examples, edge cases and generated inputs. |
| M6 | Memory and a richer IR | Structs, loops, refinements, ownership, heap and slices. Termination, bounds and borrowing rules verify. |
| M7 | Effects and concurrency | `needs` is enforced. Guarantees for processes and mailboxes are defined before they're ported from v0. |
| Later | Translation validation and self-hosting | Compiled functions are validated, then the compiler is rebuilt and verified in Verve. |

The kernel design waits for M1, because its shape depends on the proof rules the demo really needs.

### M1 experiments

Get cvc5 proofs for signed and unsigned overflow, comparisons, branches, function contracts, loop invariants, termination and slice bounds. Include the withdrawal math and the conversion between machine and math integers. Write the verification conditions by hand, so this can start before the compiler exists.

Check every Alethe certificate with Carcara. Record tool versions, rules used, unsupported steps, certificate size, solve time and replay time. The [cvc5 Alethe example](https://cvc5.github.io/docs-ci/docs-main/proofs/output_alethe.html) contains `hole` steps. Reject any step the checker can't justify on its own. Confirm that tampered proofs, and proofs for a different obligation, fail.

If the demo needs unsupported rules, narrow the encoding or try a different proof format. Write down the supported fragment, the checker and what's left outside it before designing the kernel.

## Measuring progress

Starting at M3, keep a fixed set of English requests and follow-up changes. Expected behaviors are written separately and hidden from the AI that writes the code. Include unclear requests, weakened requirements and deliberately broken programs.

Track:

- correctness,
- how often a wrong spec still verifies,
- how many existing rules survive each change,
- repair attempts, time and tokens.

Run the same tasks with and without verifier feedback. Record model and tool versions, so the comparison can be repeated as Verve grows.
