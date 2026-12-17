#!/usr/bin/env bash
# M1: rerun every proof experiment. Exits non-zero on any surprise.
set -euo pipefail
cd "$(dirname "$0")"
python3 eval.py
bash lia/run.sh
bash bv/run.sh
echo "M1: all experiments passed"
