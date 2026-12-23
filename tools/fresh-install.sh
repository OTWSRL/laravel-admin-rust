#!/bin/sh
# The README's "Installing", as someone starting today meets it: ./tools/fresh-install.sh
#
# It makes a new application's manifest beside this crate, as the README says to write it, lets
# Cargo choose every version afresh, runs the step the README gives for a lock file that holds
# two frameworks, and then asks Cargo what the application would be built from. Nothing is
# compiled. It fails when the README's step no longer leaves one framework, when the step is
# no longer needed, and when the crate would not get from the framework a feature it needs
# without the application asking for it.
#
# The registry is asked without the network first, from what Cargo has already downloaded, and
# over the network when that isn't enough.
set -eu
unset CDPATH
cd "$(dirname "$0")/.."
here=$(pwd)
app="$here/target/fresh-install"

case "$app" in */target/fresh-install) rm -rf "$app" ;; esac
mkdir -p "$app/src"
echo 'fn main() {}' >"$app/src/main.rs"
admin=$(sed -n 's/^name = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)
# The application asks the framework for a database driver and nothing else: what the admin
# needs of the framework, the admin's own manifest has to ask for.
cat >"$app/Cargo.toml" <<MANIFEST
[package]
name = "fresh-install"
version = "0.0.0"
edition = "2024"
publish = false

[dependencies]
laravel = { package = "laravel-rust", version = "0.4", default-features = false, features = ["database-sqlite"] }
$admin = { path = "$here" }
spatie-laravel-permission = "0.1.7"

# An application of its own, not a member of the crate's workspace.
[workspace]
MANIFEST

# The step, in the README's own words: what is run here is what a reader is told to run.
cure=$(sed -n 's/^\(cargo update -p laravel-rust@[0-9.]* --precise [0-9.]*\)$/\1/p' README.md | head -n 1)
if [ -z "$cure" ]; then
    echo "The README no longer gives the step that leaves a lock file with one framework." >&2
    exit 1
fi

cd "$app"
offline=--offline
if ! cargo generate-lockfile $offline >/dev/null 2>&1; then
    offline=
    cargo generate-lockfile
fi
frameworks() {
    cargo metadata $offline --format-version 1 | python3 -I -c '
import json, sys
meta = json.load(sys.stdin)
print(" ".join(sorted(p["version"] for p in meta["packages"] if p["name"] == "laravel-rust")))'
}
before=$(frameworks)
case "$before" in
    *' '*) ;;
    *)
        echo "A new lock file holds one framework ($before) without the README's step: the step is no longer needed, and the README should stop giving it." >&2
        exit 1
        ;;
esac
# shellcheck disable=SC2086
$cure $offline --quiet
after=$(frameworks)
case "$after" in
    0.4.*' '*)
        echo "After the README's step the lock file still holds more than one framework: $after" >&2
        exit 1
        ;;
    0.4.*) ;;
    *)
        echo "After the README's step the framework is $after, and the crate needs 0.4." >&2
        exit 1
        ;;
esac
# The README's own check says the same.
if cargo tree $offline -d 2>/dev/null | grep -q '^laravel-rust '; then
    echo "cargo tree -d still lists the framework twice." >&2
    exit 1
fi
# The framework's view engine, which the admin's pages are drawn by, is on though the
# application asked for no feature but its database driver.
cargo metadata $offline --format-version 1 | python3 -I -c '
import json, sys
meta = json.load(sys.stdin)
ids = {p["id"] for p in meta["packages"] if p["name"] == "laravel-rust"}
on = set()
for node in meta["resolve"]["nodes"]:
    if node["id"] in ids:
        on.update(node["features"])
missing = [f for f in ("database", "inertia", "minijinja") if f not in on]
if missing:
    sys.exit("The crate needs these features of the framework and does not ask for them: " + ", ".join(missing))'
echo "A new application: one framework ($after) after the README's step (it held: $before)."
