# Verve (restart) plan

Written 2026-12-16. The old design lives on branch `v0` and tag `v0-final`.

## Mission

A low-level language that AI writes and humans never read. Humans give intent in English. Every program ships with proof, checked by a tool we trust, that its code meets its spec.

Humans ask the AI what a program does, why, and which guarantees survived a change. The hardest problem: the AI proving the *wrong* spec.

A second hypothesis is that an AI can safely change a program equivalent to a million lines of code while reading only the relevant contracts, decisions and implementations. Measure how much context each change needs as the program grows.

## First demo (end of M3)

One pure withdrawal function, integer cents, run on the interpreter. Assume a valid account, a positive withdrawal and no fees.

1. Human: "Accounts can't go negative." The AI confirms that taking $1 from $0 must fail and leave the balance alone. It also asks whether every withdrawal covered by the balance must succeed. For this demo the human says yes, giving us a complete baseline for comparison.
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
| Local storage | SQLite on each machine. Editing, history, builds and verification work offline. |
| Collaboration | Optional Verve server backed by PostgreSQL. Start in Rust and aim to run the server in Verve later. |
| Version control | Git for developing the compiler and tools. Verve programs use immutable graph objects, native revisions and isolated drafts. |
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

### Types and execution

Give domain values distinct types even when their machine representation is identical. Passing a `CustomerId` where an `AccountId` is required must fail at type checking. Start with distinct types such as `Cents` in M2. Add refinements such as positive withdrawal amounts in M6. Keep changeable business rules like the overdraft limit in named contracts.

The IR semantics define evaluation order, conversions, overflow, division by zero, signed division overflow, shifts, failure and termination. The reference interpreter implements those rules. Define initialization and aliasing before introducing memory. Pure functions must agree on all targets. For effects, define the allowed scheduling behavior and record external inputs and scheduling choices so a failing run can be replayed.

## What a proof covers

| Claim | How we know |
|---|---|
| The contract matches what the human meant | The human answers examples, counterexamples and change questions in English. A misread intent can still verify. |
| The IR meets the contract | We trust the IR semantics, type checker, condition generator and proof checker. Each certificate is checked against the exact obligation for this IR and contract. |
| The binary does what the IR says | At first we trust the backends, runtime and hardware, and compare every target with the interpreter. Later, translation validation proves each compiled function matches its IR. |

Only a complete, independently checked proof earns `proven`. Neither the AI nor the solver can grant it. `runtime-checked` and `assumed` facts are reported separately, with their dependencies. A timeout, unsupported step or partial certificate leaves an obligation unresolved. `verve check` reports the counts, and the AI explains assumptions and open obligations in English. A fully proven build has every reachable obligation proven.

## How an AI works on a program

### Diagnostics and incomplete programs

Give each obligation a stable reference. `verve check --json` reports the revision, function, obligation, relevant expression, related intent and dependencies. Include a concrete input, expected behavior and observed result whenever the interpreter can reproduce a failure. For example, using a strict comparison at the overdraft boundary should produce a diagnostic like this.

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

Distinguish proof outcomes from specification problems. A failed proof search alone never establishes a bug.

| Diagnostic | Meaning |
|---|---|
| `proven` | An independent checker accepted the complete proof. |
| `disproven` | A validated counterexample violates the obligation. |
| `unknown` | Search timed out or returned no conclusive answer. |
| `unsupported` | The verifier or checker lacks a required feature. |
| `inconsistent` | The requirements conflict for an admissible case. |
| `vacuous` | A rule holds only because its premise cannot occur. |

Allow typed holes in drafts. Use `verve holes`, `verve obligations withdraw` and `verve check --partial` to design contracts first and implement functions independently. Track every caller that depends on an unfinished contract. Its verification remains conditional until the implementation verifies. Reachable holes and conditional proofs block release.

### Finding context and reusing code

`verve context withdraw --budget 4000` returns the body, types, dependency contracts, caller requirements, relevant decisions, approved examples and open obligations within a token budget. Identify the revision and list omitted items with references for follow-up. The verifier always checks the full dependency graph regardless of the AI's reading budget.

Support focused queries such as `verve why withdraw`, `verve callers withdraw`, `verve impact withdraw`, `verve guarantees Account`, `verve history overdraft_limit` and `verve examples withdraw`.

Grow a proven standard library alongside the language. Begin with checked arithmetic, min, max, clamp, ranges and common proof lemmas. Add options, results, tuples, slices, collections and units as the IR grows. Search by desired contract and verify that a candidate's preconditions and guarantees fit the call site.

### Protecting approved requirements

Keep the approved rules, examples and approval policy separate from draft edits. The human can set the policy in English. By default, agents may change implementations, improve proofs and add helpers. Only an authorized decision can narrow accepted inputs, weaken guarantees, drop requirements, edit approved examples, add assumptions, widen effects or replace proof with a runtime check. Agents cannot grant themselves exceptions.

Compare the candidate against the approved baseline, including reachable behavior and dependencies. Flag newly unreachable cases and unknown comparisons for review. Bind decisions to the actual rule changes and retain their history. Recheck the policy when integrating changes.

Each change report lists added, removed and preserved guarantees, changed behavior, affected callers, proof reuse and open obligations. Distinguish proved differences, replayed examples and AI interpretations. For the demo, show the exact withdrawal range that changes, the preserved rejection behavior and the approval replacing the nonnegative balance rule.

## Graph and proof reuse

The graph is the source of truth. The AI reads and writes one canonical text view with real names. There are four separate kinds of objects:

| Object | Holds |
|---|---|
| Function | Typed IR and dependencies, including the contracts it relies on at call sites |
| Contract | Preconditions, postconditions and effects |
| Evidence | The exact obligation, the semantics version and the proof certificate |
| Intent | The original words, author, time, approved examples, decisions and links to the revisions it touched |

Give a function a stable logical ID across renames and edits. A revision maps each ID to a particular immutable version. Use IDs to follow history and hashes to identify exact contents. Keep names out of semantic hashes when they have no effect on behavior.

Proofs are looked up by obligation and semantics version, and cached certificates are rechecked before use. Editing the English or swapping a certificate doesn't change function hashes. When a function's body changes, only that body is re-verified against its contract. Callers that rely only on the unchanged contract keep their proofs.

## Local storage and parallel changes

A local project needs no account, network or server. Keep the compiler, tests, docs and format definitions in Git. Store each Verve project's graph, revisions, drafts and proof cache in local SQLite. [SQLite allows one writer at a time](https://sqlite.org/lang_transaction.html), so keep writes short and do verification in parallel.

Define two small interfaces early. The object store puts and retrieves immutable objects by hash and identifies missing objects. The revision store reads named heads and advances a head only if its current revision matches the expected one. Start in memory. Run the same behavioral tests against SQLite and PostgreSQL. Hash canonical Verve objects independently of either database's encoding.

A draft has a name, a base revision and a current revision. Each edit creates a new immutable version of the changed objects and shares everything else. Multiple agents can use one project directory. Each agent can pin a draft ID to its session or pass it explicitly. There is no shared checkout to switch. Require a draft for edits. Pin reads and builds to a revision and reject edits based on stale draft contents.

```sh
verve change begin overdraft --from main
verve change begin receipts --from main
verve --change overdraft context withdraw
verve --change receipts check --partial
verve change impact overdraft
verve change diff overdraft
verve change check overdraft
verve change preview overdraft receipts
verve change commit overdraft
```

Each edit saves a draft revision automatically. A draft can start from another draft's pinned revision. Updating that dependency is explicit and rechecks affected callers. Undo creates a new revision, preserving history. `change commit` integrates a draft into local `main`.

1. Let agents work, build and verify independently. Save draft progress across restarts. Scope temporary outputs by revision, target and build settings. Share checked evidence by obligation.
2. To integrate, compare the draft, its base and the latest accepted revision. Combine independent edits by logical ID. Surface competing edits to the same definition and conflicting rules for resolution. Preserve both drafts.
3. Recheck the combined candidate, including dependent contracts, approved examples and policy. Two individually verified changes can still conflict. A receipt formatter that accepts only nonnegative balances may break after overdrafts become legal.
4. Run expensive work outside the database write transaction. Advance `main` atomically only if the checked inputs, approvals and destination are still current. If they moved, repeat integration against the new revisions. A failed check leaves the accepted program intact.

Exercise this with two concurrent agents, a same-function conflict, a cross-function contract break, a stale write and a restart. Allow previewing two drafts together without publishing either.

For backup and exchange, `verve export` writes a deterministic bundle with a versioned manifest, revision parents and all objects referenced by the selected history, including intent, approvals and evidence. Test `verve import` into an empty store, validate hashes and approval authority, then replay proofs offline. Keep live database files, indexes and build outputs out of Git.

## Optional team server

```text
Machine A                                  Machine B
Agents + CLI + local SQLite                Agents + CLI + local SQLite
           |                                          |
           +--------------- HTTPS --------------------+
                              |
                     Verve collaboration server
                     Rust first, Verve later
                              |
                         PostgreSQL
```

The server owns the team's accepted revision, published history, shared drafts, permissions and approval policies. Only the server connects to PostgreSQL. Local work continues during an outage. Keep private draft history local by default. Publish the integrated result with its required intent and evidence. Preview which revisions and intent records will be uploaded before sharing.

### Working together

```sh
# Publish an existing local project and share a draft.
verve remote add origin https://verve.example.com/banking
verve push
verve change share currencies

# On another machine, build on a shared draft.
verve clone https://verve.example.com/banking
verve change list --shared
verve change begin exchange_rates --from currencies
```

Sharing a draft makes its progress and open obligations visible to authorized teammates. Anyone with access can build on the pinned revision while its author keeps working. Proofs that depend on unfinished work remain conditional. Sharing never advances team `main`.

### Synchronization and publication

1. On clone, pull or push, exchange revision IDs and transfer missing immutable objects over a versioned HTTPS protocol. Check hashes and references. Interrupted transfers can resume without duplicating revisions.
2. Treat a push as a proposal to integrate with team `main`. Authenticate the caller, check project permissions and apply the same integration rules used locally. The server regenerates the required obligations and independently checks evidence against the combined program. Client status labels carry no authority.
3. Enforce the team's current approval policy. Reject reachable holes, unverified obligations, missing approvals and invalid evidence. Publish the accepted revision and audit record in one short transaction that checks the expected head, permissions, approvals and policy version. If any have changed, repeat integration and verification against the latest state.
4. On conflict, retain both histories and return a semantic change report. Pull the latest accepted revision and retry from a new candidate. Test concurrent pushes, disconnected edits, duplicate requests, revoked approvals and backup restoration.

### Running the server in Verve

Start with a self-hostable Rust service backed by PostgreSQL. The long-term goal is to write the collaboration backend itself in Verve. Keep the client protocol, object hashes and PostgreSQL data compatible across the transition.

Start with a pure operation such as computing missing objects. Then port a complete request once Verve supports network I/O, concurrency, database transactions and explicit failure handling. Specify the guarantees expected of PostgreSQL and external libraries at the effect boundary. Verify the server logic against those assumptions and track them in the trust report.

Run both implementations against the same protocol fixtures and isolated copies of the same database. Compare accepted revisions, conflict reports and authorization decisions under concurrent requests and interrupted transactions. Switch only after the Verve implementation passes the same checks and a rollback to Rust has been tested.

Later, let the server coordinate remote AI workers through shared drafts. Track dependencies, pending human decisions, verification results and resource budgets. Apply the same publication checks to every worker.

## Milestones

| # | Deliverable | Done when |
|---|---|---|
| M0 | Repo reset | `v0` and `v0-final` are saved, and `main` is clean with this plan. |
| M1 | Proof feasibility | Choose a checkable proof fragment for the demo and validate counterexamples for broken variants. |
| M2 | Tiny typed IR, text view, interpreter, verifier | Define operation semantics. Verify pure functions with branches, checked math, distinct types and pair returns. Diagnose a broken program, reject mismatched evidence and track typed holes. |
| M3 | English workflow through the CLI | Run the overdraft demo with in-memory history, semantic change reports and independently checked proofs. Block an unapproved weakening. |
| M4 | SQLite graph and proof cache | Query context by stable ID and token budget. Replay proofs offline after restart. Reuse proofs on intent edits and invalidate changed obligations or semantics. Test draft isolation and atomic integration. |
| M5 | Wasm, x86-64 and arm64 backends together | Each output bundles its IR, contracts and certificates. All targets match the interpreter on examples, operation edge cases and generated inputs across repeated runs. |
| M6 | Memory and a richer IR | Structs, loops, refinements, ownership, heap and slices. Termination, bounds and borrowing rules verify. |
| M7 | Effects and concurrency | `needs` is enforced. Define process and mailbox guarantees before porting them from v0. Replay a failure from recorded inputs and scheduling decisions. |
| Later | Translation validation and self-hosting | Compiled functions are validated, then the compiler is rebuilt and verified in Verve. |

The kernel design waits for M1, because its shape depends on the proof rules the demo really needs.

### Storage and collaboration alongside the language milestones

| When | Done when |
|---|---|
| M1–M3 | Define object and revision operations as the demo needs them. Test stale updates in memory. |
| M4 | Multiple local agents can edit, preview, undo and integrate isolated SQLite drafts in one directory. |
| M5 | Export and restore a project on a fresh machine. Verify identical object hashes and offline proof replay. |
| M6 | Two authenticated clients can sync via a Rust server backed by PostgreSQL, share unfinished drafts and recover from interrupted transfers. |
| M7 | Enforce team roles and approval policies. Race two publications and confirm that a stale candidate cannot overwrite the winner. Test backup and restore. |
| Later | Port the collaboration server to Verve incrementally. Add remote workers and distributed verification. |

### M1 experiments

Get cvc5 proofs for signed and unsigned overflow, comparisons, branches, function contracts, loop invariants, termination and slice bounds. Include the withdrawal math and the conversion between machine and math integers. Write the verification conditions by hand, so this can start before the compiler exists.

Deliberately change the withdrawal comparison from `>=` to `>` and try a version that always rejects. Ask for counterexamples and independently evaluate the returned inputs against the contract and broken calculation. Repeat with the interpreter in M2.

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

Benchmark alternative text views of the same graph, including Rust-like syntax, S-expressions, SSA, compact declarative syntax and JSON. Keep one canonical view per experiment. Measure tokens, first-attempt correctness, verification rate, repair attempts, comprehension time and accuracy on follow-up edits across models. Compare full and budgeted context as unrelated code grows. Use the results to select the default view without migrating stored programs.
