# Verve

A low-level language that only AI reads and writes, where every program is formally proven.
Humans talk to the AI in English. No human reads code, specs or proofs.

Status: starting over. See [plan.md](plan.md). The old design is on the `v0` branch and the `v0-final` tag.

License: MIT

## Contributing

Verve is very new: we welcome issues but aren't accepting pull requests yet. See [CONTRIBUTING.md](CONTRIBUTING.md).

## Working on Verve

Run `bash scripts/setup-hooks.sh` once after cloning. Every commit then runs format, lint and tests on what's staged, plus a fresh-context AI code review. See [AGENTS.md](AGENTS.md).
