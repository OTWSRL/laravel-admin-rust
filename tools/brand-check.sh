#!/bin/sh
# The crate under another brand: ./tools/brand-check.sh
#
# A brand is the folder brand/. This makes a copy of the crate as git has it, gives the copy the
# brand of tests/brands/gloo in place of its own, pictures included, and runs the tests that say a
# site which sets nothing is the brand the crate ships with. The copy is built into this
# repository's own build folder, so only the crate itself is compiled again.
set -eu
unset CDPATH
cd "$(dirname "$0")/.."
here=$(pwd)
copy="$here/target/brand-check"

case "$copy" in */target/brand-check) rm -rf "$copy" ;; esac
mkdir -p "$copy"
# Every file git keeps or would keep: what is committed, and what is new and not ignored.
git ls-files -co --exclude-standard -z | tar -cf - --null -T - | tar -xf - -C "$copy"

# The other brand's folder takes the place of the crate's, and its pictures go where the
# frontend's build puts a brand's pictures: beside the script, in dist/.
rm -rf "$copy/brand"
cp -R "$here/tests/brands/gloo" "$copy/brand"
cp "$copy/brand/public/"* "$copy/dist/"

cd "$copy"
CARGO_TARGET_DIR="$here/target" cargo test --locked --lib --test brand --test white_label
rm -rf "$copy"
