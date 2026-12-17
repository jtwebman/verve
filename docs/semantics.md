# Verve semantics (verve-ir-4)

This is the meaning `verve check`, the interpreter and every backend must agree on. When the meaning changes, `SEMANTICS` in `src/vc.rs` changes too, and every stored proof is rechecked.

## Values and types

- `bool`: `true` or `false`.
- `i64`: whole numbers from -2^63 to 2^63 - 1.
- A distinct type (`type Cents = i64;`) has the same values as `i64` but is a different type. Two different types never mix, and there are no implicit conversions.
- `(A, B)`: a pair. `.0` and `.1` read its parts.
- An integer literal has the type the context expects. With no expectation it is `i64`. A literal outside the `i64` range is a type error.

## Two kinds of math

- **Code** (function bodies) uses checked `i64`. The result of every `+`, `-`, `*` and unary `-` that runs must fit in `i64`. That's a proof obligation, checked on exactly the path where the operation runs. Operations run in order (operands first) and running stops at the first one that would overflow, so each obligation may assume every earlier operation on its path fit. An operation that can only run after an overflow is unreachable and proven. Code never wraps and never traps at run time, because a program only passes `verve check` after every such obligation is proven.
- **Division** in code: `a / b` rounds toward zero and `a % b` has the sign of `a` (or is 0), exactly like Rust's `i64` `/` and `%`. Each one that runs needs a proven nonzero divisor. `/` also needs a range proof: `i64::MIN / -1` is its only overflow. `%` always fits, and `i64::MIN % -1` is 0.
- **Contracts** (`requires`, `ensures`) use exact math on unbounded integers. `balance - amount >= -5000` in a contract means the true mathematical difference, even where code would overflow.
- **Division in contracts** rounds the same way as in code, on exact integers (no range limit). A contract has no value where it divides by zero, so each `/` and `%` in a function's own contract needs a proven nonzero divisor (`f.divisor[k]`, numbered with the body's: `requires` first, then the body, then `ensures`). The proof may assume the parameters are i64s, the clauses before it had values and held (in order: earlier `requires` for a `requires` clause; all `requires`, the body's run and earlier `ensures` for an `ensures` clause), the left side of `&&`, `||` or `==>` that guards it, and the divisors its clause evaluated before it. An input whose `requires` divides by zero is not accepted, and a call whose callee `requires` does that breaks that clause. `i64::MIN % -1` and every other `x % -1` are 0 in contracts too. Everywhere else (a callee's contract seen from a caller, `verve compare`, the consistency check, an `ensures` premise's reachability) each clause reads as "has a value and is true": every divisor it evaluates on its own is nonzero, as when the interpreter evaluates that clause alone. For a whole contract that is the same as the function's own check, so callers may rely on it. Dropping `1 / result == 1 || true` drops the promise `result != 0`.

## Evaluation

- Left to right. Function arguments are evaluated left to right, then the call happens.
- `a && b` evaluates `b` only if `a` is true. `a || b` evaluates `b` only if `a` is false. `a ==> b` evaluates `b` only if `a` is true. An obligation inside `b` is only required on that path.
- `if c { x } else { y }` evaluates `c`, then exactly one branch.
- `let x: T = e;` evaluates `e` once and binds it.
- Comparisons can't be chained (`a < b < c` is a syntax error).
- `==` and `!=` compare `bool`s or integers of the same type.

## Functions and calls

- No recursion: the call graph must have no cycles. So every program terminates.
- A call must be proven to meet every `requires` clause of the callee, on the path where the call runs. The clauses are checked in order and a call stops at the first broken one, so each may assume the earlier ones held.
- Names of functions, parameters, `let`s and labels are camelCase and type names PascalCase, with no `_`; `verve check` rejects others and suggests the fix.
- Every clause has a label (`ensures name: expr`), unique among that function's `requires` or `ensures`. Obligations are named by label (`f.ensures.name`). A second call to the same function in one body is `call(g)#2`, and so on. Labels keep names stable when clauses are added or reordered.
- After a call, the caller knows only the callee's `ensures` (with its `requires` true). It never sees the callee's code. Changing a callee's body without changing its contract can't break a caller's proof.
- Calls aren't allowed in contracts yet.

## Holes

- `todo` is an expression of whatever type is expected there. Reaching it at run time is a failure.
- A function containing `todo` is `hole`. A function that is proven but calls a `hole` or otherwise unproven function (directly or indirectly) is `conditional`. A release needs every function `proven`.

## Results of `verve check`

| Status | Meaning |
|---|---|
| `proven` | An independent checker (Carcara) accepted a complete proof for this exact obligation. |
| `disproven` | A concrete input breaks the obligation. `replayed: true` means the interpreter reproduced it. `replayed: false` means it only follows from the callees' contracts (one is too weak for this use, or a callee breaks its own): the real code passes on that input, and the solver's full model satisfies the exact obligation. |
| `unknown` | No answer (timeout, no stored evidence with the solver off, or a counterexample that didn't replay). Never treated as a bug or as a proof. |
| `unsupported` | The solver or checker can't handle this proof (for example, a rewrite rule missing from the trusted rules file). |
| `inconsistent` | On a valid input (replayed from an `ensures` disproof) no i64 result meets every `ensures`, with a checked proof. The function's status becomes `inconsistent`: the contract must change, not the code. Replayed `ensures` and divisor counterexamples are tried in order until one is proven inconsistent; the report covers that one input, and other inputs may hide other conflicts. `conflict` lists each clause that, dropped alone, lets some result through (the interpreter confirms that result breaks it and meets every other clause); every clause left out has a checked proof that dropping it alone doesn't help, except those in `conflict_unknown`, which weren't settled (timeout, unsupported, missing evidence, or a model that didn't replay). |
| `vacuous` | No input satisfies `requires`, so every other claim holds trivially; or no run makes the premise `A` of an `ensures A ==> B` true, so that clause checks nothing. Treated as a failure. A premise counts as reachable if the interpreter shows a run where it holds, or our own evaluator confirms the solver's full model of the exact problem (when it rests on callee contracts). |
| `hole` / `conditional` | See above. |

## Evidence

Each obligation is one SMT-LIB problem. Its hash covers the semantics version and the exact problem text. A stored proof is only ever checked against the obligation generated right now, so a proof for anything else fails. Stored counterexample models are always replayed in the interpreter (and only the constants the obligation declares are read), so they need no trust.
