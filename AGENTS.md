# Verve: rules for AI agents

Verve is a low-level language that AI writes and humans never read. Every program is formally proven. Read `plan.md` for the why, `docs/semantics.md` for the meaning, `docs/card.md` for the language, and `BACKLOG.md` for what's next.

## Setup (once per clone)

`bash scripts/setup-hooks.sh`. It turns on the git hooks. The gate needs these tools in `~/.local/bin` (on PATH); `m1/` calls them there by path:

- `cvc5`: cvc5 1.5.0 (GitHub release `cvc5-1.5.0`).
- `carcara-main`: Carcara at commit `d353dcb` (`cargo install --git https://github.com/ufmg-smite/carcara --rev d353dcb carcara --root ~/.local`, then rename the binary). This is the checker Verve trusts.
- `carcara`: Carcara 1.1.0 (tag `carcara-1.1.0`, package `carcara-cli`). Only `m1/` uses it, to show that the release can't check our proofs.

See `m1/RESULTS.md` and `.github/workflows/ci.yml` (CI is off, but its install steps work).

## Every commit is gated locally (no CI)

- **pre-commit** runs `scripts/check.sh` on exactly what is staged (`cargo fmt --check`, `cargo clippy -D warnings`, `cargo test`, `m1/run.sh`, `tests/hooks.sh`), then a code review by a different AI agent with a fresh context (`scripts/review.sh`). A `VERDICT: BLOCK` stops the commit.
- pre-commit freezes the staged tree once; the checks and the review both use that exact tree. **commit-msg** refuses if the index moved, then adds an `AI-Review:` trailer (a label for people; nothing relies on it). **pre-merge-commit** does the same for merges. **pre-push** needs, for every new commit, a passing review of its exact change (parent tree to its tree) and a passing check run on its exact tree. It reuses what pre-commit already did for that exact tree and does the rest (after an amend, a rebase or `--no-verify`). Checks are deterministic per tree, so a tree is checked once.
- Never skip or weaken this: no `--no-verify`, no `-n`, no `core.hooksPath` changes, no force pushes, no writing review records by hand. An agent guard (`scripts/agent-guard.py`, wired into `.claude/settings.json` and `.codex/hooks.json`) blocks these.
- Threat model: the gate stops mistakes and shortcuts by agents. It is not a sandbox. Tests and build scripts run with normal access, so it can't stop deliberately malicious code. Never write such code. The committer's own machine (env vars, git config, tools) is trusted. The archived `v0` branch predates the hooks; never commit to it or push it. Each review runs with the parent commit's `review.sh`, but git runs hooks from the working tree, so changes to `.githooks/` apply to their own commit: keep gate changes small and separate so the reviewer can check them.
- If the reviewer blocks, fix the finding. If you think it's wrong, tell the human instead of working around it.
- Run `bash scripts/check.sh` yourself before committing; it's the same gate.

## Rules for the code

- Soundness first: `proven` must only ever mean a complete proof that Carcara accepted for the exact obligation. Never trust the solver's word; replay every counterexample in the interpreter.
- Changing what an obligation means requires bumping `SEMANTICS` in `src/vc.rs`.
- Never edit `rules/cvc5-1.5.0.rare` by hand; regenerate it with `rules/gen.py`.
- Don't weaken a contract or delete a test to make something pass.
- Keep one canonical way to write each thing. Prefer the smallest change that works.
- Docs: short sentences, plain words, no em-dashes.
