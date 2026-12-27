#!/bin/sh
# Checks that a lock file holds one version of the framework, and that the crate's manifest holds the framework to exactly
# that one: ./tools/one-framework.sh [Cargo.lock [Cargo.toml]]
#
# The crate is built on one minor version of the framework, and so is everything it is used
# with. A lock file can hold a second one beside it (Spatie's crates accept the minor before and
# the next one too), and such a build fails deep inside the framework with errors that name
# neither. So the lock file is looked at first, and the answer names the step the README gives,
# with the versions of this lock file.
#
# The manifest names `laravel-rust-http` in one exact release, and the framework's crates ask for each other exactly: so an
# application gets the release this crate was tested with, and none that came out later. The crate uses parts of the
# framework that may change in any release, so without that line a new release of the framework could break every new
# installation. It is moved with the framework, in each release of this crate.
#
# Cargo writes a lock file itself, in one fixed layout: a `name = "…"` line with the package's
# `version = "…"` line under it.
set -eu
here=$(dirname "$0")
lock=${1:-"$here/../Cargo.lock"}
manifest=${2:-"$here/../Cargo.toml"}
if [ ! -f "$lock" ]; then
    echo "There is no lock file at $lock." >&2
    exit 1
fi
versions=$(awk '$0 == "name = \"laravel-rust\"" { getline; print }' "$lock" | sed -n 's/^version = "\(.*\)"$/\1/p' | sort -u)
count=$(printf '%s\n' "$versions" | grep -c . || true)
if [ "$count" -eq 1 ]; then
    held=$(awk '/^\[/ { ours = ($0 == "[dependencies]") } ours' "$manifest" |
        sed -n 's/^laravel_http = { package = "laravel-rust-http", version = "\([^"]*\)".*/\1/p')
    if [ "$held" = "=$versions" ]; then
        exit 0
    fi
    echo "$manifest doesn't hold the framework to the release of $lock: laravel-rust-http has to be among its" >&2
    echo "[dependencies] as version = \"=$versions\", and it is \"$held\" there." >&2
    exit 1
fi
if [ "$count" -eq 0 ]; then
    echo "$lock holds no laravel-rust at all, where it should hold one version of it." >&2
    exit 1
fi
echo "$lock holds $count versions of laravel-rust ($(printf '%s' "$versions" | tr '\n' ' ')), and a build needs one." >&2
# The one to keep is of the minor this crate's own manifest asks for.
minor=$(sed -n 's/^laravel = { package = "laravel-rust", version = "\([0-9.]*\)".*/\1/p' "$here/../Cargo.toml" | head -n 1)
keep=
for version in $versions; do
    case "$version" in "$minor".*) keep=$version ;; esac
done
if [ -z "$minor" ] || [ -z "$keep" ]; then
    echo "None of them is the $minor the crate is built on." >&2
    exit 1
fi
echo "Put it right as the README's \"Installing\" says:" >&2
for version in $versions; do
    if [ "$version" != "$keep" ]; then
        echo "    cargo update -p laravel-rust@$version --precise $keep" >&2
    fi
done
exit 1
