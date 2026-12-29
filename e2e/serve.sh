#!/bin/sh
# Starts the host application for the browser tests, with a fresh database and its test accounts.
#
# It empties the database it runs on. So where it runs is not something it can be told: it runs
# on its own SQLite file, or, with E2E_DATABASE set to postgres, mysql or mariadb, on the
# database named admin_e2e on that server of tests/databases.yml, at the address written below.
# No address is taken from the shell. Four earlier versions took one and checked it, and each
# check was talked past.
#
# Nothing else decides where the tables are dropped either. The application reads its settings
# from the shell and from a .env file in the folder it is started in, so it is started in a
# folder of this script's own (e2e/.run), with a .env made of the lines below and nothing of the
# shell's in it, and with none of the shell's variables. site/.env, which a developer may have
# pointed anywhere, is never read.
#
# `serve.sh prepare` stops once the database is there, and `serve.sh copy <port>` serves what that
# left on 127.0.0.1:<port>: two of those are two copies of one application (tests/links.sh).
set -eu
# A shell that sets these would send `cd` and the build somewhere else.
unset CDPATH CARGO_BUILD_TARGET
cd "$(dirname "$0")"
here=$(pwd)
run="$here/.run"

# Becomes the application. Whoever started this script can ask whether what listens on the port is
# the application it started: the script ends here, so `site.pid` is the application's own id.
serve() {
    cd "$run"
    echo $$ > "$run/site.pid"
    # The application under its other name is another site to a browser: the example library serves
    # some of its pictures from there, for the tests of pictures that come from elsewhere.
    exec env -i PATH="$PATH" HOME="$HOME" FILES_ELSEWHERE=http://localhost:8765 "$(cat "$run/bin")" serve --host 127.0.0.1 --port "$1"
}

case "${1:-all}" in
    all | prepare) ;;
    copy)
        case "${2:-}" in
            '' | *[!0-9]*)
                echo "usage: serve.sh copy <port>" >&2
                exit 1
                ;;
        esac
        serve "$2"
        ;;
    *)
        echo "usage: serve.sh [prepare | copy <port>]" >&2
        exit 1
        ;;
esac

if [ -n "${E2E_DATABASE_URL:-}" ]; then
    echo "E2E_DATABASE_URL is not read any more: this script takes no address. Unset it, and set" >&2
    echo "E2E_DATABASE to postgres, mysql or mariadb to run on that server of tests/databases.yml." >&2
    exit 1
fi

case "${E2E_DATABASE:-sqlite}" in
    sqlite)
        connection=sqlite
        url="sqlite://storage/app/e2e.sqlite?mode=rwc"
        ;;
    postgres)
        connection=postgres
        url="postgres://postgres@127.0.0.1:54339/admin_e2e"
        ;;
    mysql)
        connection=mysql
        url="mysql://root@127.0.0.1:33069/admin_e2e"
        ;;
    mariadb)
        connection=mariadb
        url="mariadb://root@127.0.0.1:33079/admin_e2e"
        ;;
    *)
        echo "E2E_DATABASE is one of sqlite, postgres, mysql or mariadb: the servers of tests/databases.yml." >&2
        echo "This script empties its database, so it takes no address of anyone's choosing." >&2
        exit 1
        ;;
esac

# With E2E_PEOPLE=apart the example has its people on a connection of their own, for e2e/held.spec.ts. SQLite has one writer
# to a file, so it takes a server.
case "${E2E_PEOPLE:-}" in
    '') with= ;;
    apart) with=people-apart ;;
    *)
        echo "E2E_PEOPLE is apart, or isn't set." >&2
        exit 1
        ;;
esac
(cd ../site && cargo build -p admin-site --features "$with")
# Where cargo put it: the repository's own target folder, unless the shell names another.
target=$(cd ../site && cargo metadata --format-version 1 --no-deps |
    python3 -c 'import json, sys; print(json.load(sys.stdin)["target_directory"])')
bin="$target/debug/admin-site"

# The application's folder: made new each time, so nothing in it is left from another run.
rm -rf "$run"
mkdir -p "$run/storage/app"
printf '%s' "$bin" > "$run/bin"
cat > "$run/.env" <<ENV
APP_NAME="Admin Site"
APP_ENV=local
APP_KEY=
APP_DEBUG=true
APP_URL=http://127.0.0.1:8765
LOG_CHANNEL=stderr
LOG_LEVEL=info
DB_CONNECTION=$connection
DATABASE_URL=$url
SESSION_DRIVER=database
CACHE_STORE=database
QUEUE_CONNECTION=sync
MAIL_MAILER=outbox
BCRYPT_ROUNDS=4
ADMIN_LOGO=/brand/logo.svg
ADMIN_ICON=/brand/logo.svg
ADMIN_COLOR="#0a7d5c"
ADMIN_FOOTER="Kept by the example site."
ENV
cd "$run"

# The application gets these and nothing else of the shell's.
site() {
    env -i PATH="$PATH" HOME="$HOME" E2E_PASSWORD="${E2E_PASSWORD:-}" "$bin" "$@"
}

site key:generate
site migrate:fresh --force
site e2e:seed

if [ "${1:-all}" = all ]; then
    serve 8765
fi
