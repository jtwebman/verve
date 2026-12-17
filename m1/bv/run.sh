#!/usr/bin/env bash
# Regenerates the BV obligations, runs every check, prints a table. Exits non-zero on any surprise.
set -euo pipefail
cd "$(dirname "$0")"
python3 gen.py
python3 check.py
