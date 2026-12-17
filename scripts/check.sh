#!/usr/bin/env bash
# The local gate: format, lint, tests. The git hooks run it on every commit and push.
# Usage: scripts/check.sh [DIR]   (DIR defaults to the repo root)
set -euo pipefail
cd "${1:-$(dirname "$0")/..}"
# Use the committed rules, a fresh evidence store and the standard tools, never local overrides.
unset VERVE_RARE VERVE_EVIDENCE VERVE_CARCARA VERVE_CVC5

step() { printf '  %-34s' "$1"; }
step "cargo fmt --check";  cargo fmt --check >/dev/null 2>&1 || { echo FAIL; cargo fmt --check; exit 1; }; echo ok
step "cargo clippy --locked -D warnings"; out=$(cargo clippy --locked --all-targets --quiet -- -D warnings 2>&1) || { echo FAIL; echo "$out"; exit 1; }; echo ok
step "cargo test --locked"; out=$(cargo test --locked --quiet 2>&1) || { echo FAIL; echo "$out"; exit 1; }; echo ok
step "m1/run.sh (proof experiments)"; out=$(bash m1/run.sh 2>&1) || { echo FAIL; echo "$out"; exit 1; }; echo ok
step "tests/hooks.sh (git gate)"; out=$(bash tests/hooks.sh 2>&1) || { echo FAIL; echo "$out"; exit 1; }; echo ok
