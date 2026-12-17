#!/usr/bin/env bash
# Write the exact files of a tree or commit into DIR (ignores export-ignore, unlike git archive).
set -euo pipefail
export GIT_NO_REPLACE_OBJECTS=1
treeish=$1 dir=$2
# Exact committed bytes: no attributes (so no filters or eol changes) and no symlinks.
modes=$(git ls-tree -r "$treeish^{tree}" | cut -c1-6)
if grep -q '^120000' <<<"$modes"; then echo "snapshot: symlinks aren't allowed in the repo" >&2; exit 1; fi
# GIT_ATTR_SOURCE (git 2.41+) is what turns repo attributes off; older git would ignore it.
v=$(git version | sed -E 's/^git version ([0-9]+)\.([0-9]+).*/\1 \2/')
read -r major minor <<<"$v"
if [ "$major" -lt 2 ] || { [ "$major" -eq 2 ] && [ "$minor" -lt 41 ]; }; then
  echo "snapshot: git 2.41 or newer is required" >&2; exit 1
fi
export GIT_ATTR_SOURCE=$(git hash-object -t tree /dev/null)
idx=$(mktemp)
trap 'rm -f "$idx"' EXIT
GIT_INDEX_FILE=$idx git read-tree "$treeish^{tree}"
GIT_INDEX_FILE=$idx git -c core.attributesFile=/dev/null -c core.autocrlf=false checkout-index -a --prefix="$dir/"
