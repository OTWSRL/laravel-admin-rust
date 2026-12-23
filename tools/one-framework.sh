#!/bin/sh
# Checks that a lock file holds one version of the framework: ./tools/one-framework.sh [Cargo.lock]
#
# The crate is built on one minor version of the framework, and so is everything it is used
# with. A lock file that Cargo resolved afresh can hold a second one beside it (Spatie's crates
# accept the next minor too), and such a build fails deep inside the framework with errors
# that name neither. So the lock file is looked at first, and the answer names the step the
# README gives.
#
# Cargo writes a lock file itself, in one fixed layout: a `name = "…"` line with the package's
# `version = "…"` line under it.
set -eu
lock=${1:-"$(dirname "$0")/../Cargo.lock"}
if [ ! -f "$lock" ]; then
    echo "There is no lock file at $lock." >&2
    exit 1
fi
versions=$(awk '$0 == "name = \"laravel-rust\"" { getline; print }' "$lock" | sed -n 's/^version = "\(.*\)"$/\1/p' | sort -u)
count=$(printf '%s\n' "$versions" | grep -c . || true)
if [ "$count" -eq 1 ]; then
    exit 0
fi
if [ "$count" -eq 0 ]; then
    echo "$lock holds no laravel-rust at all, where it should hold one version of it." >&2
    exit 1
fi
echo "$lock holds $count versions of laravel-rust ($(printf '%s' "$versions" | tr '\n' ' ')), and a build needs one." >&2
echo "Put it right as the README's \"Installing\" says, for the version that is too new:" >&2
echo "    cargo update -p laravel-rust@0.5.0 --precise 0.4.0" >&2
exit 1
