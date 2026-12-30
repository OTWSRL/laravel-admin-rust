#!/bin/sh
# Builds the example site's program the way a site's is built, and says its checksum: ./tests/program.sh
#
# It fails where Cargo compiled the admin in it with the tools for tests, the feature `testing`. Cargo says that itself of
# each crate, also of one that was built before.
set -eu
unset CDPATH
cd "$(dirname "$0")/.."
mkdir -p target
cargo build -p admin-site --message-format=json-render-diagnostics >target/program.json
python3 -I - target/program.json <<'PYTHON'
import hashlib, json, sys

program, compiled = None, []
with open(sys.argv[1]) as lines:
    for line in lines:
        made = json.loads(line) if line.startswith("{") else {}
        if made.get("reason") != "compiler-artifact":
            continue
        if made["target"]["name"] == "otwdesign_admin":
            compiled.append(made["features"])
        if made.get("executable"):
            program = made["executable"]
if program is None or not compiled:
    sys.exit("Cargo doesn't say what the example site's program was built from.")
if any("testing" in features for features in compiled):
    sys.exit("The example site's program has the tools for tests in it: the admin was compiled with the feature `testing`.")
with open(program, "rb") as file:
    print(hashlib.file_digest(file, "sha256").hexdigest())
PYTHON
