#!/bin/sh
# Everything CI runs, in one command: ./test-all.sh
# It stops at the first failure and exits with that step's status.
#
# The Rust tests, the browser tests and the concurrency check run on SQLite, PostgreSQL, MySQL
# and MariaDB. The three servers come from tests/databases.yml, so Docker has to be running:
# this starts them, and stops them again unless they were already up.
set -eu
# A shell that sets this would send `cd` to another folder of the same name.
unset CDPATH
cd "$(dirname "$0")"
# The application this script starts, once it has started one. Nothing a shell exported under
# this name is ever stopped by the script.
site=

step() { printf '\n== %s\n' "$1"; }

# The project and the file are named here, and what a shell may have set for either is put
# aside: this script starts, empties and removes containers, and they are these and no others.
unset COMPOSE_PROJECT_NAME COMPOSE_FILE COMPOSE_PROFILES
DATABASES="docker compose -p admin-tests -f tests/databases.yml"
# name | the tests' and the browser tests' databases | a command that runs one SQL statement
SERVERS='postgres|postgres://postgres@127.0.0.1:54339|docker exec admin-tests-postgres-1 psql -U postgres -At -d admin_e2e -c
mysql|mysql://root@127.0.0.1:33069|docker exec admin-tests-mysql-1 mysql -uroot -N -B admin_e2e -e
mariadb|mariadb://root@127.0.0.1:33079|docker exec admin-tests-mariadb-1 mariadb -uroot -N -B admin_e2e -e'

step "The start script takes a server's name and no address"
# It empties the database it runs on. Each of these must be refused before anything is built or run.
for asked in 'postgres://postgres@127.0.0.1:54339/admin_e2e' 'mysql${E2E_PASSWORD}' 'sqlite ' 'POSTGRES' '/admin_e2e' "$(printf 'mysql\nDB_DATABASE=x')"; do
    if said=$(E2E_DATABASE="$asked" E2E_PASSWORD='/precious?x=' ./e2e/serve.sh 2>&1); then
        echo "e2e/serve.sh ran with E2E_DATABASE=$asked" >&2
        exit 1
    fi
    case "$said" in
        "E2E_DATABASE is one of sqlite, postgres, mysql or mariadb"*) ;;
        *)
            echo "e2e/serve.sh was not stopped by its own rule for E2E_DATABASE=$asked: $said" >&2
            exit 1
            ;;
    esac
done

# An address in the variable the script once read is refused out loud, not passed over.
if said=$(E2E_DATABASE_URL='postgres://postgres@127.0.0.1:54339/admin_e2e' E2E_PASSWORD=x ./e2e/serve.sh 2>&1); then
    echo "e2e/serve.sh ran with E2E_DATABASE_URL set" >&2
    exit 1
fi
case "$said" in
    "E2E_DATABASE_URL is not read"*) ;;
    *)
        echo "e2e/serve.sh did not refuse E2E_DATABASE_URL: $said" >&2
        exit 1
        ;;
esac

step "Frontend: install, types, build"
npm ci --no-audit --no-fund
npx tsc --noEmit
npx vite build
# dist/ is committed, so it has to be what the sources build. On CI a difference is a failure; on a
# developer's machine it is a reminder to commit dist/ with the sources that changed it.
if git rev-parse --is-inside-work-tree >/dev/null 2>&1 && ! git diff --quiet -- dist; then
    if [ -n "${CI:-}" ]; then
        echo "dist/ is not what the sources build. Run 'npx vite build' and commit dist/." >&2
        exit 1
    fi
    echo "Note: this build changed dist/. Commit it together with the sources."
fi

step "Rust: format, lint"
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings

step "Databases: PostgreSQL, MySQL and MariaDB"
if ! docker info >/dev/null 2>&1; then
    echo "Docker isn't running, and the tests need it for PostgreSQL, MySQL and MariaDB. Start Docker and run this again." >&2
    exit 1
fi
# The three servers are this script's to start when none of them is running, and then to remove.
# Running already, they are someone's who is using them: they are used as they are, never
# started again, since Compose replaces a running container, data and all, when the file it is
# started from differs by a line from the one it was made from.
running=$($DATABASES ps -q --status running | wc -l | tr -d ' ')
case "$running" in
    0) already_up= ;;
    3) already_up=yes ;;
    *)
        echo "$running of the three database containers are running. Start all three or stop them, and run this again." >&2
        exit 1
        ;;
esac
# The copies of the tests' database that the framework makes, one for each test running at once.
drop_copies() {
    for copy in $(docker exec admin-tests-postgres-1 psql -U postgres -Atc "SELECT datname FROM pg_database WHERE datname LIKE 'admin\_tests\_unit\_%'" 2>/dev/null); do
        docker exec admin-tests-postgres-1 psql -U postgres -qc "DROP DATABASE IF EXISTS \"$copy\" WITH (FORCE)" >/dev/null 2>&1 || true
    done
    for server in mysql mariadb; do
        for copy in $(docker exec "admin-tests-$server-1" "$server" -uroot -N -B -e "SHOW DATABASES LIKE 'admin\_tests\_unit\_%'" 2>/dev/null); do
            docker exec "admin-tests-$server-1" "$server" -uroot -e "DROP DATABASE IF EXISTS \`$copy\`" >/dev/null 2>&1 || true
        done
    done
}
stop_databases() {
    if [ -n "${site:-}" ]; then kill "$site" 2>/dev/null || true; fi
    if [ -z "$already_up" ]; then
        $DATABASES down --volumes >/dev/null 2>&1 || true
    else
        drop_copies
    fi
}
trap stop_databases EXIT
# An interrupt ends the script through the same door, so nothing it started is left running.
trap 'exit 130' INT TERM
if [ -z "$already_up" ]; then
    $DATABASES up -d --wait
fi
drop_copies
for database in admin_tests admin_e2e; do
    docker exec admin-tests-postgres-1 psql -U postgres -qc "DROP DATABASE IF EXISTS $database WITH (FORCE)" -c "CREATE DATABASE $database"
    docker exec admin-tests-mysql-1 mysql -uroot -e "DROP DATABASE IF EXISTS $database; CREATE DATABASE $database"
    docker exec admin-tests-mariadb-1 mariadb -uroot -e "DROP DATABASE IF EXISTS $database; CREATE DATABASE $database"
done
# The browser tests' application listens on 8765. Something else there would be taken for it, and
# signed in to with the test accounts' password.
port_is_free() { ! lsof -nP -iTCP:8765 -sTCP:LISTEN >/dev/null 2>&1; }
if ! port_is_free; then
    echo "Something is already listening on port 8765, which the browser tests' application uses. Stop it and run this again." >&2
    exit 1
fi

step "Rust tests on SQLite"
cargo test --workspace
# The list is read on its own descriptor: the commands in the loop have the terminal to themselves.
while IFS='|' read -r name url _ <&3; do
    step "Rust tests on $name"
    ADMIN_TEST_DATABASE_URL="$url/admin_tests" cargo test --workspace
done 3<<LIST
$SERVERS
LIST

step "Browser tests on SQLite"
npx playwright test
password=$(sed -n "s/^export const PASSWORD = '\(.*\)';$/\1/p" playwright.config.ts)
while IFS='|' read -r name url sql <&3; do
    step "Browser tests on $name"
    E2E_DATABASE="$name" npx playwright test

    step "Two administrators at once on $name"
    if ! port_is_free; then
        echo "Something is listening on port 8765, and it isn't this script's application." >&2
        exit 1
    fi
    # The application logs to stderr. The check reads the log for the line a change leaves. It is
    # kept out of e2e/.run, which the application's start empties.
    mkdir -p target
    log="$PWD/target/e2e-serve.log"
    E2E_DATABASE="$name" E2E_PASSWORD="$password" ./e2e/serve.sh >/dev/null 2>"$log" &
    site=$!
    tries=0
    until curl -s -o /dev/null http://127.0.0.1:8765/admin/login; do
        tries=$((tries + 1))
        # Only the application this script started is waited for: once it is gone, whatever
        # answers on the port is something else.
        if [ "$tries" -gt 600 ] || ! kill -0 "$site" 2>/dev/null; then
            echo "The application didn't start on $name." >&2
            exit 1
        fi
        sleep 0.5
    done
    if ! kill -0 "$site" 2>/dev/null; then
        echo "The application stopped on $name before it could be checked." >&2
        exit 1
    fi
    status=0
    ADMIN_E2E_LOG="$log" python3 tests/concurrency.py http://127.0.0.1:8765 "$sql" || status=$?
    # serve.sh ends by becoming the application, so this stops the application.
    kill "$site" 2>/dev/null || true
    wait "$site" 2>/dev/null || true
    site=
    [ "$status" -eq 0 ] || exit "$status"
done 3<<LIST
$SERVERS
LIST

printf '\nAll checks passed.\n'
