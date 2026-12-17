#!/usr/bin/env bash
# One-time setup per clone: use the repo's git hooks.
set -euo pipefail
cd "$(dirname "$0")/.."
git config core.hooksPath .githooks
chmod +x .githooks/* scripts/*.sh scripts/*.py
echo "git hooks enabled (.githooks)"
