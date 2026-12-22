#!/bin/sh
# The crate under another brand: ./tools/brand-check.sh [a brand's folder]
#
# A brand is the folder brand/. This makes a copy of the crate as git has it, gives the copy
# another brand in place of its own, pictures included, and runs the tests that say a site which
# sets nothing is the brand the crate ships with. The other brand is tests/brands/gloo, or the
# folder named: a brand.json, and a public/ with the pictures it names. The copy is built into
# this repository's own build folder, so only the crate itself is compiled again.
set -eu
unset CDPATH
brand=${1:-}
if [ -n "$brand" ]; then
    # Read from where the command was given, before this script moves to the crate's folder.
    brand=$(cd "$brand" && pwd)
fi
cd "$(dirname "$0")/.."
here=$(pwd)
brand=${brand:-$here/tests/brands/gloo}
if [ ! -f "$brand/brand.json" ]; then
    echo "$brand holds no brand.json" >&2
    exit 1
fi
copy="$here/target/brand-check"

case "$copy" in */target/brand-check) rm -rf "$copy" ;; esac
mkdir -p "$copy"
# Every file git keeps or would keep: what is committed, and what is new and not ignored.
git ls-files -co --exclude-standard -z | tar -cf - --null -T - | tar -xf - -C "$copy"

# The other brand's folder takes the place of the crate's, and its pictures go where the
# frontend's build puts a brand's pictures: beside the script, in dist/. The crate's own
# pictures leave dist/ first, as a build under the other brand would never have put them there.
if [ -d "$copy/brand/public" ]; then
    for picture in "$copy/brand/public/"*; do
        [ -e "$picture" ] && rm -f "$copy/dist/$(basename "$picture")"
    done
fi
rm -rf "$copy/brand"
cp -R "$brand" "$copy/brand"
if [ -d "$copy/brand/public" ]; then
    for picture in "$copy/brand/public/"*; do
        [ -e "$picture" ] && cp "$picture" "$copy/dist/"
    done
fi

cd "$copy"
CARGO_TARGET_DIR="$here/target" cargo test --locked --lib --test brand --test white_label
rm -rf "$copy"
