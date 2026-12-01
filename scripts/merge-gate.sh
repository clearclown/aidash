#!/usr/bin/env bash
# The gate to run on the exact tree before `gh pr merge --admin` (#1200).
#
# An admin merge skips CI, so these are the checks that caught merge breakage
# in past sweeps: static checks, a workspace build, the migration graph and
# seeds, the generated API and web types, the Bruno contracts and formatting.
# It never starts a database; develop's CI runs the DB-backed tests after the
# merge.
#
# Usage: scripts/merge-gate.sh   (from the worktree that holds the merge result)
set -uo pipefail

cd "$(git rev-parse --show-toplevel)"
failed=()

step() {
	local name=$1
	shift
	echo "== $name"
	if "$@"; then
		echo "ok   $name"
	else
		echo "FAIL $name"
		failed+=("$name")
	fi
}

target_dir() {
	cargo metadata --format-version 1 --no-deps --locked | python3 -c 'import json, sys; print(json.load(sys.stdin)["target_directory"])'
}

step "static checks" python3 scripts/static_checks.py all
step "cargo check" cargo check --workspace --all-targets --locked --message-format short
step "enterprise lockfile" cargo metadata --format-version 1 --locked --manifest-path enterprise/Cargo.toml --no-deps -q >/dev/null
step "build manage" cargo build --bin manage --locked --message-format short
manage="$(target_dir)/debug/manage"
step "migration graph" bash -c "cd server && '$manage' makemigrations --state-source files --dry-run --check"
step "migration seeds" bash -c "cd server && '$manage' migrationseeds --check"
step "generated API" env AIDASH_MANAGE_BINARY="$manage" bash scripts/generate-api.sh
step "web types" bash -c "cd web && npx tsc -b"
step "Bruno contracts" python3 scripts/bruno_contracts.py
step "Bruno contract tests" python3 scripts/test_bruno_contracts.py
step "formatting" cargo fmt --all --check
# Regenerated files must already be committed.
step "clean tree" bash -c 'test -z "$(git status --porcelain)" || { git status --short; false; }'

if ((${#failed[@]})); then
	echo "merge gate failed: ${failed[*]}"
	exit 1
fi
echo "merge gate passed at $(git rev-parse --short HEAD)"
