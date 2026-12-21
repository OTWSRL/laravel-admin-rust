#!/bin/sh
# Starts the host application for the browser tests, with a fresh database and its test accounts.
#
# It empties the database it runs on. So it runs on one of two and no other, whatever the shell
# exports and whatever site/.env says: its own SQLite file, or a database named admin_e2e on the
# server that E2E_DATABASE_URL names, such as mysql://root@127.0.0.1:33069/admin_e2e.
set -eu
cd "$(dirname "$0")/../site"

[ -f .env ] || cp .env.example .env
# The folder for the database isn't in git: a fresh clone doesn't have it.
mkdir -p storage/app

if [ -n "${E2E_DATABASE_URL:-}" ]; then
    name="${E2E_DATABASE_URL##*/}"
    name="${name%%\?*}"
    if [ "$name" != admin_e2e ]; then
        echo "E2E_DATABASE_URL names the database \`$name\`. This script empties its database, so it only runs on" >&2
        echo "one named admin_e2e. Create that database for it, and nothing else is touched." >&2
        exit 1
    fi
    url="$E2E_DATABASE_URL"
    # The URL's scheme is the connection's name.
    connection="${E2E_DATABASE_URL%%://*}"
else
    rm -f storage/app/e2e.sqlite storage/app/e2e.sqlite-shm storage/app/e2e.sqlite-wal
    url="sqlite://storage/app/e2e.sqlite?mode=rwc"
    connection=sqlite
fi

cargo build -p admin-site
bin=../target/debug/admin-site

grep -q '^APP_KEY=.' .env || "$bin" key:generate

# The application gets these settings and nothing else of the shell's: a DATABASE_URL or a
# DB_WRITE_URL exported for another project would otherwise decide where the tables are dropped.
site() {
    env -i PATH="$PATH" HOME="$HOME" E2E_PASSWORD="${E2E_PASSWORD:-}" \
        DB_CONNECTION="$connection" DATABASE_URL="$url" "$@"
}

site "$bin" migrate:fresh --force
site "$bin" e2e:seed

exec env -i PATH="$PATH" HOME="$HOME" DB_CONNECTION="$connection" DATABASE_URL="$url" \
    "$bin" serve --host 127.0.0.1 --port 8765
