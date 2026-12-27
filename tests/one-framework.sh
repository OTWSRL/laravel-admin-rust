#!/bin/sh
# Checks the look ./test-all.sh takes at the lock file before it builds: ./tests/one-framework.sh
#
# The repository's own lock file passes; a copy of it with a second version of the framework
# beside the first, an earlier one or a later one, is refused with the README's step for those
# two; so is one that holds two and neither of them the crate's, one with no framework in it,
# and a path with no file. A manifest that doesn't hold the framework to the lock file's release is
# refused too.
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
own=$(awk '$0 == "name = \"laravel-rust\"" { getline; print }' Cargo.lock | sed 's/^version = "\(.*\)"$/\1/')

# Writes $work/$1.lock: the repository's lock file with laravel-rust in version $2 beside the
# first, written as Cargo writes a package.
beside() {
    cp Cargo.lock "$work/$1.lock"
    printf '\n[[package]]\nname = "laravel-rust"\nversion = "%s"\nsource = "registry+https://github.com/rust-lang/crates.io-index"\n' "$2" >>"$work/$1.lock"
}

# What an application that comes from 0.4 or 0.5 has, and what a new one gets once a later one is out.
for other in 0.4.0 0.5.0 0.99.0; do
    beside two "$other"
    if said=$(./tools/one-framework.sh "$work/two.lock" 2>&1); then
        echo "A lock file with $own and $other of the framework was let through." >&2
        exit 1
    fi
    case "$said" in
        *"holds 2 versions of laravel-rust"*"cargo update -p laravel-rust@$other --precise $own"*) ;;
        *)
            echo "Two versions of the framework were refused without the README's step for them: $said" >&2
            exit 1
            ;;
    esac
    # One step for the one that is too many, and none that would move the crate's own.
    if [ "$(printf '%s\n' "$said" | grep -c 'cargo update')" -ne 1 ]; then
        echo "Two versions of the framework were refused with more than one step: $said" >&2
        exit 1
    fi
done

# Two that are both not the crate's: nothing in the lock file says what to move them to.
beside neither 0.99.0
sed "s/^version = \"$own\"\$/version = \"0.98.0\"/" "$work/neither.lock" >"$work/neither.of.them"
if said=$(./tools/one-framework.sh "$work/neither.of.them" 2>&1); then
    echo "A lock file with two versions, neither the crate's, was let through." >&2
    exit 1
fi
case "$said" in
    *"cargo update"*)
        echo "A step was named that leaves the framework on a version the crate isn't built on: $said" >&2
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

# The manifest holds the framework to that one release, where a build reads it: among the dependencies of every build, in a
# line that isn't a comment.
pin='laravel_http = { package = "laravel-rust-http", version = "='$own'", default-features = false }'
if [ "$(grep -cFx "$pin" Cargo.toml)" -ne 1 ]; then
    echo "The manifest's line isn't the one this check changes: $pin" >&2
    exit 1
fi
# Writes the manifest with another line for that one, and says what the look answers.
held_by() {
    PIN="$pin" LINE="$1" awk '$0 == ENVIRON["PIN"] { $0 = ENVIRON["LINE"] } { print }' Cargo.toml >"$work/Cargo.toml"
    ./tools/one-framework.sh Cargo.lock "$work/Cargo.toml" 2>&1
}
if ! held_by "$pin"; then
    echo "The manifest as it is was refused." >&2
    exit 1
fi
with() { printf '%s' "$pin" | sed "s/version = \"=$own\"/version = \"$1\"/"; }
for line in '' "# $pin" "$(with "${own%.*}")" "$(with "$own")" "$(with "=${own%.*}")" "$(with "^$own")" "$(with "=0.4.9")" \
    "$(with "=0.99.0")" "$(printf '[dev-dependencies]\n%s' "$pin")"; do
    if said=$(held_by "$line"); then
        echo "A manifest that doesn't hold the framework to $own was let through: $line" >&2
        exit 1
    fi
    case "$said" in
        *"laravel-rust-http"*"\"=$own\""*) ;;
        *)
            echo "A manifest that doesn't hold the framework to $own was refused in other words: $said" >&2
            exit 1
            ;;
    esac
done
echo "The lock file's look holds, and the manifest's."
