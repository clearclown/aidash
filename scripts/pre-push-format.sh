#!/usr/bin/env bash
# Trunk runs this before every push (#1200). Merge commits skip the
# pre-commit formatter, so files resolved by hand reached CI unformatted.
# It checks only the files this branch changed against the newest develop
# branch, so it takes seconds rather than the full Trunk run.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
base=$(git for-each-ref --sort=-v:refname --format='%(refname:short)' 'refs/remotes/origin/develop/*' | head -n 1)
exec trunk check --no-fix --no-progress --filter=rustfmt,prettier,taplo,ruff --upstream "${base:-origin/main}"
