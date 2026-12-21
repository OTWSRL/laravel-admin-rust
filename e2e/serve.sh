#!/bin/sh
# Starts the host application for the browser tests, with a fresh database and its test accounts.
set -eu
cd "$(dirname "$0")/../site"

[ -f .env ] || cp .env.example .env
# The folder for the database isn't in git: a fresh clone doesn't have it.
mkdir -p storage/app
rm -f storage/app/database.sqlite storage/app/database.sqlite-shm storage/app/database.sqlite-wal

# SQLite in a file, unless E2E_DATABASE_URL names a database on a server, such as
# mysql://root@127.0.0.1:33069/admin_e2e. The URL's scheme is the connection's name.
if [ -n "${E2E_DATABASE_URL:-}" ]; then
    DATABASE_URL="$E2E_DATABASE_URL"
    DB_CONNECTION="${E2E_DATABASE_URL%%://*}"
    export DATABASE_URL DB_CONNECTION
fi

cargo build -p admin-site
bin=../target/debug/admin-site

grep -q '^APP_KEY=.' .env || "$bin" key:generate
"$bin" migrate:fresh --force
"$bin" e2e:seed

exec "$bin" serve --host 127.0.0.1 --port 8765
