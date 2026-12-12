#!/usr/bin/env bash
# Local gate: formatting, lints, tests, requirement report. Run from anywhere in the repo.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo fmt --all --check
cargo clippy --workspace --all-targets -q -- -D warnings
cargo test --workspace -q
python3 scripts/verify-requirements.py --out target/requirements-report.md
echo "requirements report: target/requirements-report.md"
