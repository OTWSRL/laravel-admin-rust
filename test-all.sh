#!/bin/sh
# Everything CI runs, in one command: ./test-all.sh
# It stops at the first failure and exits with that step's status.
set -eu
cd "$(dirname "$0")"

step() { printf '\n== %s\n' "$1"; }

step "Frontend: install, types, build"
npm ci --no-audit --no-fund
npx tsc --noEmit
npx vite build
# dist/ is committed, so it has to be what the sources build. On CI a difference is a failure; on a
# developer's machine it is a reminder to commit dist/ with the sources that changed it.
if git rev-parse --is-inside-work-tree >/dev/null 2>&1 && ! git diff --quiet -- dist; then
    if [ -n "${CI:-}" ]; then
        echo "dist/ is not what the sources build. Run 'npx vite build' and commit dist/." >&2
        exit 1
    fi
    echo "Note: this build changed dist/. Commit it together with the sources."
fi

step "Rust: format, lint, tests"
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

step "Browser tests"
npx playwright test

printf '\nAll checks passed.\n'
