# Verve (restart) plan

Written 2026-12-16. The old design lives on branch `v0` and tag `v0-final`.

## Mission

A low-level language that AI writes and humans never read. Humans give intent in English. Every program ships with proof, checked by a tool we trust, that its code meets its spec.

Humans ask the AI what a program does, why, and which guarantees survived a change. The hardest problem: the AI proving the *wrong* spec.

Second hypothesis: an AI can safely change a million-line program while reading only the contracts, decisions and code that matter. We measure how much context each change needs as the program grows.

## First demo (end of M3)

One pure withdrawal function, money in cents, run on the interpreter. Assume a valid account, a positive withdrawal and no fees.

1. Human: "Accounts can't go negative." The AI confirms that taking $1 from $0 must fail and leave the balance alone. It also asks: "Must every withdrawal the balance covers succeed?" The human says yes, which gives a complete baseline.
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
| Proofs | cvc5 with Alethe certificates, checked by Carcara at first. M1 decides which proof rules our own small kernel must check. |
| Targets | Wasm, x86-64 and arm64 built together in one milestone (own Wasm emitter, Cranelift for native). JS and JVM maybe later. |
| Storage | SQLite on each machine. Everything works offline. A team server is "Later." |
| Version control | Git for the compiler and tools. Verve programs use immutable graph objects, revisions and drafts. |
| English interface | The AI drives a deterministic CLI. An MCP server can wrap it later. |
| Numbers | Fixed-width ints and exact decimals. No floats in the core language. |
| Memory | Ownership, limited borrowing and typed slices with proven bounds. Arenas maybe later. |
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

It shows a concrete counterexample when it can, and keeps the original request plus the decision that replaced it.

Every function declares `requires`, `ensures` and `needs` (effects). Start with pure functions. Control flow is structured only (`block`, `loop`, `if`, `break`). Loops need an `invariant` and a `decreases` measure.

### Types and numbers

- **Distinct domain types.** `CustomerId` and `AccountId` can't be swapped, even if both are `u64`. Refinements like "positive amount" come in M6. Changeable business rules, like the overdraft limit, live in named contracts.
- **Ints:** 8 to 64 bits, signed and unsigned. Overflow is a proof obligation.
- **Decimals:** `dec(precision, scale)`, like SQL `NUMERIC`. Stored as a scaled integer, so proofs stay in integer math. Any operation that can lose digits (division, lowering scale, currency conversion) must name its rounding mode. `Money` is a distinct type over a decimal with its currency.
- **No floats in the core.** Floats are inexact, hard to prove things about, and wrong for money. If a real need shows up (ML, graphics, audio, physics), add `f32`/`f64` as an opt-in with error bounds in the spec. JSON numbers parse to decimals.
- **Strings and bytes** come in M6: UTF-8 strings with proven valid encoding, and byte slices.

### Exact semantics

The IR defines evaluation order, conversions, overflow, division by zero, signed division overflow, shifts, rounding, failure and termination. The interpreter implements exactly those rules, and pure functions must give the same result on every target. Initialization and aliasing are defined before memory arrives. For effects, the allowed scheduling is defined, and external inputs and scheduling choices are recorded, so any failing run can be replayed.

## What a proof covers

| Claim | How we know |
|---|---|
| The contract matches what the human meant | The human answers examples, counterexamples and change questions in English. A misread intent can still verify. |
| The IR meets the contract | We trust the IR semantics, type checker, condition generator and proof checker. Each certificate is checked against the exact obligation for this IR and contract. |
| The binary does what the IR says | At first we trust the backends, runtime and hardware, and compare every target with the interpreter. Later, translation validation proves each compiled function matches its IR. |

Only a complete, independently checked proof earns `proven`. Neither the AI nor the solver can grant it. `runtime-checked` and `assumed` facts are reported separately, with their dependencies. A fully proven build has every reachable obligation proven.

## How an AI works on a program

### Diagnostics

Every obligation has a stable reference. `verve check --json` gives the revision, function, obligation, expression, intent and dependencies, plus a concrete failing input when the interpreter can reproduce one. Example, for a `>` that should be `>=`:

```json
{
  "status": "disproven",
  "revision": "r17",
  "function": "withdraw",
  "obligation": "accept_within_overdraft_limit",
  "expression": "remaining > -5000",
  "inputs": {"balance": 0, "amount": 5000},
  "expected": {"accepted": true, "balance": -5000},
  "actual": {"accepted": false, "balance": 0},
  "intent": "Allow overdrafts up to $50",
  "dependencies": ["overdraft_limit"]
}
```

| Status | Meaning |
|---|---|
| `proven` | An independent checker accepted the full proof. |
| `disproven` | A checked counterexample breaks the obligation. |
| `unknown` | The solver timed out or gave no answer. This is never treated as a bug. |
| `unsupported` | The verifier or checker lacks a needed feature. |
| `inconsistent` | Two requirements conflict for a valid input. |
| `vacuous` | A rule holds only because its "if" part can't happen. |

### Holes and context

- **Typed holes.** Drafts can leave holes. `verve holes`, `verve obligations withdraw` and `verve check --partial` let the AI design contracts first and fill in bodies later. Callers of unfinished code stay "conditional." Reachable holes block release.
- **Budgeted context.** `verve context withdraw --budget 4000` returns the body, types, contracts it depends on, what callers need, related decisions, examples and open obligations, all within the token budget. It lists what it left out, with references. The verifier always checks the full graph, whatever the AI read.
- **Focused queries:** `verve why`, `callers`, `impact`, `guarantees`, `history`, `examples`.
- **Proven standard library.** Start with checked math, decimals, min, max, clamp, ranges and common lemmas. Grow it with options, results, tuples, slices and collections. The AI can search it by the contract it needs.

### Teaching a model Verve

No model has seen Verve. So we keep:

- a **language card**, a short reference that fits in a few thousand tokens,
- a set of **worked examples** (verified programs plus their English intent),
- **diagnostics** good enough to teach by themselves.

Test: a fresh model with only the card and examples must write and verify new programs. Track that pass rate for every model and every language change. The text-view benchmark (below) picks the syntax that makes this easiest.

### Protecting approved rules

Approved rules, examples and the approval policy are kept apart from draft edits. The human sets the policy in English. By default, agents may change code, improve proofs and add helpers. Only an approved decision can:

- narrow accepted inputs or weaken guarantees,
- drop requirements or edit approved examples,
- add assumptions or widen effects,
- swap a proof for a runtime check.

Agents can't grant themselves exceptions. Every change report lists added, removed and kept guarantees, changed behavior, affected callers, reused proofs and open obligations. It marks which differences are proven, which come from replayed examples, and which are the AI's reading.

### Calling existing code

Real programs need TLS, crypto, syscalls and database drivers. Verve calls C-ABI code (C, Rust and system libraries) through **foreign functions**:

- Each one declares a contract and its effects, and is labeled `assumed`.
- Calls are checked at the boundary where cheap: lengths, null, valid UTF-8, error codes.
- Every `assumed` contract appears in the trust report, and adding one needs approval.
- Wasm uses imports, and native targets link normally.

Over time, replace assumed libraries with proven Verve ones, most important first.

### Proven safety limits

When no human reads code, the dangerous bugs are leaks and runaway costs. So contracts can also state:

- **Information flow:** data labels like `secret` or `pii`, with proof that labeled data never reaches logs, network or storage unless a declared path allows it.
- **Resource bounds:** upper limits on allocations, loop iterations and calls per request, proven like any other obligation.

### Answering questions about a running program

Humans will ask "why was account 42 rejected yesterday?" A build can emit structured trace events tied to function IDs, revision, obligation and intent. `verve explain <event>` walks back from what happened to the rule and the English request behind it. Trace data respects information-flow labels.

## Graph and proof reuse

The graph is the source of truth. The AI reads and writes one canonical text view with real names. There are four kinds of objects:

| Object | Holds |
|---|---|
| Function | Typed IR and dependencies, including the contracts it relies on at call sites |
| Contract | Preconditions, postconditions and effects |
| Evidence | The exact obligation, the semantics version and the proof certificate |
| Intent | The original words, author, time, approved examples, decisions and links to the revisions it touched |

Each function has a stable ID across renames and edits. A revision maps IDs to exact versions. IDs follow history, and hashes identify exact contents. Names stay out of the hash when they don't change behavior.

Proofs are looked up by obligation and semantics version, and cached certificates are rechecked before use. Editing English or swapping a certificate doesn't change function hashes. When a body changes, only that body is re-verified. Callers that rely only on its unchanged contract keep their proofs.

## Local storage and parallel agents

A project needs no account, network or server. Each project's graph, revisions, drafts and proof cache live in local SQLite. [SQLite allows one writer at a time](https://sqlite.org/lang_transaction.html), so writes stay short and verification runs in parallel.

Two small interfaces come first, in memory:

- **Object store:** put and get immutable objects by hash, and report missing ones.
- **Revision store:** read named heads, and move a head only if it still points where the caller expects.

Hashes don't depend on how the database stores objects, so a server backend can be added later.

A **draft** has a name, a base revision and a current revision. Each edit makes new versions of the changed objects and shares the rest. Many agents work in one folder, each pinned to its own draft. There's no shared checkout. Edits based on stale draft contents are rejected.

```sh
verve change begin overdraft --from main
verve change begin receipts --from main
verve --change overdraft context withdraw
verve --change receipts check --partial
verve change impact overdraft
verve change diff overdraft
verve change preview overdraft receipts
verve change commit overdraft
```

Integration:

1. Agents work, build and verify on their own. Drafts survive restarts. Checked proofs are shared by obligation.
2. To integrate, compare the draft, its base and the latest `main`. Independent edits combine by ID. Competing edits and conflicting rules are raised for a decision. Both drafts are kept.
3. The combined result is rechecked, including contracts, examples and policy. Two changes that each verify can still break each other: a receipt formatter that assumes nonnegative balances breaks once overdrafts are legal.
4. Heavy work runs outside the write transaction. `main` moves only if nothing it depends on has changed. If something has, integration runs again. A failed check never touches `main`.

`verve export` writes a deterministic bundle of revisions, objects, intent, approvals and evidence. `verve import` into an empty store validates hashes and replays proofs offline. Live database files and build outputs stay out of Git.

## Milestones

| # | Deliverable | Done when |
|---|---|---|
| M0 | Repo reset | Done. |
| M1 | Proof feasibility | A checkable proof fragment is chosen for the demo, and counterexamples for broken variants are validated. |
| M2 | Tiny typed IR, text view, interpreter, verifier | Semantics are written down. Pure functions with branches, checked int and decimal math, distinct types and pair returns verify. A broken program gets a useful diagnostic, mismatched evidence is rejected, and holes are tracked. First language card. |
| M3 | English workflow through the CLI | The overdraft demo runs end to end with change reports and checked proofs. An unapproved weakening is blocked. A fresh model passes the language-card test. |
| M4 | SQLite graph, proof cache and drafts | Context queries work by stable ID and budget. Proofs replay offline after restart. Several agents edit, preview, undo and integrate drafts in one folder. |
| M5 | Wasm, x86-64 and arm64 together | Each output bundles its IR, contracts and certificates. All targets match the interpreter on examples, edge cases and generated inputs. Export and import on a fresh machine replay every proof. |
| M6 | Memory, strings and a richer IR | Structs, loops, refinements, ownership, heap, slices, strings and bytes. Termination, bounds, borrowing and UTF-8 validity verify. |
| M7 | Effects, foreign functions and concurrency | `needs` is enforced. Foreign functions work with `assumed` contracts in the trust report. Process and mailbox guarantees are defined before porting from v0. A failure replays from recorded inputs. |
| M8 | Safety limits and runtime answers | Information-flow labels and resource bounds verify. `verve explain` traces a runtime event back to its intent. |
| Later | | Translation validation. Self-hosting. Data migrations with proofs when stored types change. Opt-in floats if needed. A team server (Rust, then Verve) for sharing drafts and publishing across machines. |

The kernel design waits for M1, because its shape depends on the proof rules the demo really needs.

### M1 experiments

- Get cvc5 proofs for signed and unsigned overflow, decimal scaling and rounding, comparisons, branches, contracts, loop invariants, termination and slice bounds. Include the withdrawal math and the conversion between machine and math integers. Write the verification conditions by hand, so this can start before the compiler exists.
- Break the withdrawal on purpose: `>` instead of `>=`, and a version that always rejects. Check that every returned counterexample really breaks the contract. Repeat with the interpreter in M2.
- Check every Alethe certificate with Carcara. Record tool versions, rules used, unsupported steps, certificate size, solve time and replay time. The [cvc5 Alethe example](https://cvc5.github.io/docs-ci/docs-main/proofs/output_alethe.html) contains `hole` steps. Reject any step the checker can't justify. Confirm that tampered proofs, and proofs for a different obligation, fail.
- If the demo needs unsupported rules, narrow the encoding or try another proof format. Write down the supported fragment and what's left out before designing the kernel.

## Measuring progress

Starting at M3, keep a fixed set of English requests and follow-up changes. Expected behaviors are written separately and hidden from the AI that writes the code. Include unclear requests, weakened requirements and deliberately broken programs.

Track:

- correctness,
- how often a wrong spec still verifies,
- how many existing rules survive each change,
- context used per change as the program grows,
- repair attempts, time and tokens.

Run the same tasks with and without verifier feedback. Record model and tool versions so results can be repeated.

**Text-view benchmark.** Compare text views of the same graph: Rust-like, S-expressions, SSA, a compact declarative form and JSON. Measure tokens, first-try correctness, verification rate, repair attempts and accuracy on follow-up edits, across models. Pick the default view from the results. Stored programs never need migrating, because the graph is the source.
