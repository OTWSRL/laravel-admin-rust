#!/bin/sh
# Checks the look ./test-all.sh takes at its application's port before it asks anything of it:
# ./tests/listener.sh
#
# The script starts the browser tests' application and waits for the port to answer. What
# answers has to be the process it started: a review put a stand-in on the port in the seconds
# the application takes to build, migrate and seed, and the script took it for the application.
# This runs the script's own two functions, taken from its text, against listeners of its own
# on a port the system picks: the application alone is accepted, a stand-in is refused, and so
# is a stand-in beside the application on this machine's other address.
set -eu
unset CDPATH
cd "$(dirname "$0")/.."
eval "$(sed -n '/^listeners() {/p; /^the_site_listens() {/,/^}/p' test-all.sh)"
work=$(mktemp -d)
ours=
theirs=
tidy_up() {
    if [ -n "$ours" ]; then kill "$ours" 2>/dev/null || true; fi
    if [ -n "$theirs" ]; then kill "$theirs" 2>/dev/null || true; fi
    rm -rf "$work"
}
trap tidy_up EXIT
trap 'exit 130' INT TERM

# Listens on <address> <port> (0: any free one), writes the port it has to <file>, and waits.
# Started with `&`, it becomes the listener: the process id the shell then has is the
# listener's own, and not a shell's around it.
listen() {
    exec python3 -c '
import socket, sys, time
family = socket.AF_INET6 if ":" in sys.argv[1] else socket.AF_INET
listener = socket.socket(family)
listener.bind((sys.argv[1], int(sys.argv[2])))
listener.listen()
open(sys.argv[3], "w").write(str(listener.getsockname()[1]))
time.sleep(120)
' "$1" "$2" "$3"
}
# Waits until <file> holds a port, or a moment has passed.
written() {
    tries=0
    until [ -s "$1" ]; do
        tries=$((tries + 1))
        if [ "$tries" -gt 100 ]; then return 1; fi
        sleep 0.1
    done
}

listen 127.0.0.1 0 "$work/ours" &
ours=$!
written "$work/ours"
PORT=$(cat "$work/ours")

# The one listener is the process the script started: it goes on.
site=$ours
if ! said=$( (the_site_listens here) 2>&1); then
    echo "the application's own listener was refused: $said" >&2
    exit 1
fi

# The listener is some other process: the script stops, and says which.
site=$$
if said=$( (the_site_listens here) 2>&1); then
    echo "a stand-in on the port was taken for the application" >&2
    exit 1
fi
case "$said" in
    *"listens process $ours, and not the application this script started on here ($$)"*) ;;
    *)
        echo "a stand-in was refused in other words: $said" >&2
        exit 1
        ;;
esac

# The application listens, and so does something else on the same port of this machine's other
# address: the script stops. Where that address can't be had, there is nothing to try.
listen ::1 "$PORT" "$work/theirs" 2>/dev/null &
theirs=$!
if written "$work/theirs"; then
    site=$ours
    if said=$( (the_site_listens here) 2>&1); then
        echo "a second listener beside the application was passed over" >&2
        exit 1
    fi
fi

echo "The port's listener is held to the application the script started."
