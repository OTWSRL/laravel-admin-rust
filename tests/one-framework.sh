#!/bin/sh
# Checks the look ./test-all.sh takes at the lock file before it builds: ./tests/one-framework.sh
#
# The repository's own lock file passes; a copy of it with a second version of the framework
# beside the first is refused with the README's step; so is one with no framework in it, and a
# path with no file.
set -eu
unset CDPATH
cd "$(dirname "$0")/.."
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
trap 'exit 130' INT TERM

if ! ./tools/one-framework.sh; then
    echo "The repository's own lock file was refused." >&2
    exit 1
fi

# A second version, written as Cargo writes a package.
cp Cargo.lock "$work/two.lock"
printf '\n[[package]]\nname = "laravel-rust"\nversion = "0.5.0"\nsource = "registry+https://github.com/rust-lang/crates.io-index"\n' >>"$work/two.lock"
if said=$(./tools/one-framework.sh "$work/two.lock" 2>&1); then
    echo "A lock file with two versions of the framework was let through." >&2
    exit 1
fi
case "$said" in
    *"holds 2 versions of laravel-rust"*"cargo update -p laravel-rust@0.5.0 --precise 0.4.0"*) ;;
    *)
        echo "Two versions of the framework were refused without the README's step: $said" >&2
        exit 1
        ;;
esac

# A crate that only has the framework's name in its own is not the framework.
cp Cargo.lock "$work/near.lock"
printf '\n[[package]]\nname = "laravel-rust-extra"\nversion = "9.9.9"\n' >>"$work/near.lock"
if ! ./tools/one-framework.sh "$work/near.lock"; then
    echo "A crate named like the framework was counted as a second version of it." >&2
    exit 1
fi

grep -v '^name = "laravel-rust"$' Cargo.lock >"$work/none.lock"
if ./tools/one-framework.sh "$work/none.lock" 2>/dev/null; then
    echo "A lock file with no framework in it was let through." >&2
    exit 1
fi
if ./tools/one-framework.sh "$work/missing.lock" 2>/dev/null; then
    echo "A lock file that isn't there was let through." >&2
    exit 1
fi
echo "The lock file's look holds."
