# Verve language card (semantics verve-ir-4)

Verve programs are written by AI and proven by machine. Every function has a contract. `verve check` proves the code meets it, or shows a concrete input where it fails.

## Types

- `bool`, `i64`, and pairs `(A, B)`. Read pair parts with `.0` and `.1`.
- `type Cents = i64;` makes a distinct type. `Cents` and `i64` don't mix, and neither do two distinct types. Integer literals take the type they're used as.
- No floats, no strings, no references yet.

## Functions and contracts

```
fn name(a: A, b: B) -> R
    requires label: <bool> // zero or more; callers must make these true
    ensures label: <bool>  // zero or more; `result` is the return value
{
    let x: T = <expr>;   // zero or more typed lets
    <expr>               // the result
}
```

- Every clause has a label, unique among the function's `requires` or `ensures`: its stable name (`withdraw.ensures.exactDebit`). Name it for the rule it states.
- Names are camelCase (`takeTen`, `startOk`) and types PascalCase (`Cents`), with no `_`.
- Contracts use exact math: `a + b` in `requires`/`ensures` never overflows. A `/` or `%` in a contract needs a proven nonzero divisor, like in code: guard it with an earlier clause or `y != 0 && ...` / `y != 0 ==> ...`.
- Code uses checked `i64`: every `+`, `-`, `*`, `/` and negation must be proven to stay in range, on the path where it runs. Every `/` and `%` needs a proven nonzero divisor. `/` rounds toward zero; `%` takes the sign of the left side (like Rust).
- Calls are modular: a caller must prove the callee's `requires`, and only knows the callee's `ensures`.
- No recursion, no loops yet, no calls inside contracts.

## Expressions

- Arithmetic `+ - * / %` (`/` rounds toward zero, `%` has the sign of the left side), comparisons `== != < <= > >=` (not chained), logic `&& || !` and `==>` (implies).
- `if c { .. } else { .. }` is an expression; both branches have the same type. `else if` works.
- `&&`, `||` and `==>` short-circuit: the right side runs only when needed.
- `todo` is a typed hole. The program still type-checks, `verve holes` lists it, and `verve check` won't pass until it's filled.

## Example

```verve
type Cents = i64;

fn withdraw(balance: Cents, amount: Cents) -> (bool, Cents)
    requires positive: amount > 0
    ensures acceptExactlyWithinLimit: result.0 == (balance - amount >= -5000)
    ensures exactDebit: result.0 ==> result.1 == balance - amount
    ensures rejectUnchanged: !result.0 ==> result.1 == balance
{
    if balance >= amount - 5000 {
        (true, balance - amount)
    } else {
        (false, balance)
    }
}
```

## Checking

- `verve check FILE --json` reports each obligation: `proven` (checked proof), `disproven` (with `inputs` and `actual`; `replayed: true` means the interpreter reproduced it, `replayed: false` means it holds only through a callee's contract), `unknown`, `unsupported`, `vacuous` (no input meets `requires`, or no run makes an `ensures A ==> B` premise `A` true), `inconsistent` (on some valid input no result can meet every `ensures`; `conflict` lists clauses any one of which, dropped, would fix it, so ask the human which rule gives way), plus `hole`.
- A function is `conditional` when it is proven but calls code that isn't.
- Before working on a function, run `verve context FILE FUNC [--budget=N]`: its contract and body, open obligations, the contracts of what it calls and its call sites, within N tokens (default 4000), with what didn't fit listed by name.
- To see what a proof rests on, run `verve why FILE OBLIGATION`: the facts it needs (each checked: without it there is a counterexample) and the ones it doesn't. A `requires` clause that no proof needs may be unneeded, and a caller's proof names the callee guarantees it uses: ask the human before changing either.
- Before changing a clause, run `verve impact FILE FUNC CLAUSE` (CLAUSE as in obligation names: `requires.label`, `ensures.label`): the proofs, here and in callers, that need it, each checked by proving again without it. Tell the human what would break.
- To tell the human what a function promises, run `verve guarantees FILE FUNC`: each `ensures` clause, its status, and what its proof rests on.
- Before changing a function's `requires`, run `verve callers FILE FUNC` to see every call and whether it meets them.
- Show the human `verve examples FILE FUNC`: inputs on and next to the edge of each integer comparison in the contract and the code (over parameters, `let`s, calls and `result`) and at each integer parameter's extremes, with the interpreter's results. Ask whether each result is what they meant. It knows a call's result only through the callee's `ensures`, so it can miss an edge that depends on more: a missing edge doesn't mean it can't be reached. Add your own examples for those.
- Test a new contract with `verve mutants FILE FUNC`: it breaks the code one spot at a time. A change that still proves (`survived`) means the contract allows that behavior too: ask the human whether it should, and add the missing rule if not. Some survivors are harmless (the change didn't matter).
- After any change, run `verve report OLD NEW --json` and explain it to the human: contract changes, callers of changed contracts, old versus new results on the examples, open obligations and reused proofs.
- Before changing an approved rule, run `verve compare OLD NEW [FUNC]` (no FUNC: every function in OLD; a removed one counts as weakened): it lists inputs newly allowed or rejected, old guarantees kept or weakened, and new guarantees, each with a checked proof or a replayed example. Tell the human about every weakening in plain English.
- To fix a replayed `disproven` result: run the `inputs` through `verve run FILE FUNC ARGS...` (a pair is written `(a,b)`), then fix the code. For `replayed: false`, strengthen the callee's `ensures` (or fix a callee that breaks it). Change a contract only if the human approved that rule change.
