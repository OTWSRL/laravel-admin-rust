#!/bin/sh
# What two copies of the application do with links to a new password at the same moment, on one
# database:
#
#   ./tests/links.sh sqlite|postgres|mysql|mariadb
#
# It prepares the example site (e2e/serve.sh prepare), starts two copies of it on 127.0.0.1:8765
# and 8766, runs tests/links.py and tests/leaves.py against both, and stops the two it started. Everything it makes is
# in e2e/.run and in the database admin_e2e, which it empties.
set -eu
unset CDPATH
cd "$(dirname "$0")/.."
database="${1:?usage: ./tests/links.sh sqlite|postgres|mysql|mariadb}"
for port in 8765 8766; do
    if [ -n "$(lsof -nP -iTCP:$port -sTCP:LISTEN -t 2>/dev/null || true)" ]; then
        echo "Something listens on 127.0.0.1:$port already. This test starts its own copies there: stop that first." >&2
        exit 1
    fi
done
mkdir -p target
# The test accounts' password: it exists only in the throwaway database.
E2E_PASSWORD=$(sed -n "s/^export const PASSWORD = '\(.*\)';$/\1/p" playwright.config.ts)
export E2E_PASSWORD
E2E_DATABASE="$database" ./e2e/serve.sh prepare > target/links-prepare.log 2>&1 || {
    cat target/links-prepare.log >&2
    exit 1
}
pids=
stop() {
    for pid in $pids; do
        kill "$pid" 2>/dev/null || true
        wait "$pid" 2>/dev/null || true
    done
    pids=
}
trap stop EXIT
trap 'exit 130' INT TERM
for port in 8765 8766; do
    ./e2e/serve.sh copy "$port" > "target/links-$port.log" 2>&1 &
    pids="$pids $!"
done
# Nothing is asked of a port before the process this script started listens there: whatever else did
# would be sent the test accounts' password.
port=8765
for pid in $pids; do
    tries=0
    until [ "$(lsof -nP -iTCP:$port -sTCP:LISTEN -t 2>/dev/null | sort -u)" = "$pid" ]; do
        tries=$((tries + 1))
        if [ "$tries" -gt 120 ] || ! kill -0 "$pid" 2>/dev/null; then
            echo "The copy on $port didn't start on $database. Its log is target/links-$port.log." >&2
            exit 1
        fi
        sleep 0.5
    done
    port=$((port + 1))
done
status=0
python3 -I tests/links.py "$database" || status=$?
# An answer that was an error is one the log explains.
if grep -hE ' ERROR ' target/links-8765.log target/links-8766.log; then
    echo "The copies logged the errors above on $database." >&2
    status=1
fi
# This one ends the copies, and what they log then is what it looks for. SQLite has one writer at a time: while
# something writes, nobody's session is written either.
if [ "$database" != sqlite ]; then
    # shellcheck disable=SC2086
    python3 -I tests/leaves.py "$database" $pids || status=1
fi
exit "$status"
