#!/bin/sh
# Everything CI runs, in one command: ./test-all.sh
# It stops at the first failure and exits with that step's status.
#
# ./test-all.sh --quick runs the part that needs no database server and no browser, in a few
# minutes: the frontend's types and build, format, lint, the documentation, the Rust tests on SQLite, two copies of the
# example site with links to a new password on SQLite, the crate under another brand and the crate
# as it is packed. It is the check before a push; the whole
# script is the check before a release.
#
# ./test-all.sh --part <part> runs one of the parts the whole is in, for where a run may take only so
# long: rust, postgres, mysql, mysql80 (the oldest MySQL), mariadb, mariadb106 (the oldest MariaDB) and browsers. The five
# in the middle are the Rust tests on that server, and rust is what else isn't a browser's. Each by itself, on its own copy
# of the servers, because all of them empty the same two databases. It is the whole only when every one has passed on one
# commit, which is what the last line of each names. All but rust are in smaller parts again, each run by its own name:
# a server's tests that take longest and its others (postgres-long, postgres-rest), and the browser tests on one
# database (browsers-sqlite). `parts_of` below says which step is in which, and
# `servers_of` which servers a part asks for. On GitHub each of the smallest is a job of its own.
#
# The Rust tests, the browser tests and the concurrency check run on SQLite, PostgreSQL, MySQL
# and MariaDB, the Rust tests on MySQL 8.0.19 and MariaDB 10.6 too, the oldest the framework runs on, and what a change, a
# look and a migration ask of their server on PostgreSQL 11, which knows less of it. The servers come from
# tests/databases.yml and have to be running: this script says how to start them, and never starts, stops or removes them
# itself.
#
# The browser tests run in Chromium, and the twenty-two files named in playwright.config.ts (adding, away, box-files,
# boxes, color, dashboard, editor-blocks, extensions, history, leaving, library, lost-password, meanwhile, menu, on-site,
# own-page, places, pictures, printing, settings-fields, unsaved and zone) in Firefox and WebKit as well.
# All three have to be installed, and so has the oldest Rust that Cargo.toml promises (tests/oldest-rust.sh): the script says
# how when one is not, and never runs without one.
set -eu
# A shell that sets this would send `cd` to another folder of the same name.
unset CDPATH
# The start script is told its database by this script, each time it is run. What a shell
# exported for it earlier, the address it once read included, plays no part.
unset E2E_DATABASE E2E_DATABASE_URL
cd "$(dirname "$0")"
# Every script is read to its end before anything runs. On a Mac, sh ends with 0 when a mistake in the writing stops a
# script that has set a trap, and that would look like a run that passed.
for script in test-all.sh tests/*.sh; do sh -n "$script"; done
# Each of them is run with --part, and together they are the whole. What stands before the hyphen is a part as well:
# all of those that begin with it.
PARTS='rust postgres-long postgres-rest mysql-long mysql-rest mysql80-long mysql80-rest mariadb-long mariadb-rest mariadb106-long mariadb106-rest browsers-sqlite browsers-postgres browsers-mysql browsers-mariadb'
usage() {
    echo "usage: ./test-all.sh [--quick | --part $(printf '%s' "$PARTS" | tr ' ' '|')]" >&2
    exit 2
}
quick=
part=
case "${1:-}" in
    '') ;;
    --quick) quick=1 ;;
    --part)
        [ "$#" -eq 2 ] || usage
        for known in $PARTS; do
            case "$known" in "$2" | "$2"-*) part=$2 ;; esac
        done
        [ -n "$part" ] || usage
        ;;
    *) usage ;;
esac
# The application this script starts, once it has started one. Nothing a shell exported under
# this name is ever stopped by the script.
site=

# The parts a step is run in, by its name. A step that isn't here would be missed by every part, so
# it stops the script, whichever way it is run: tests/parts.sh.
parts_of() {
    case "$1" in
        "The start script takes a server's name and no address" | \
            "The lock file holds one version of the framework" | \
            "Frontend: install, types, build" | \
            "Databases: PostgreSQL, MySQL and MariaDB") echo "$PARTS" ;;
        "Rust tests on postgres") echo postgres-long postgres-rest ;;
        "Rust tests on mysql") echo mysql-long mysql-rest ;;
        "Rust tests on mariadb") echo mariadb-long mariadb-rest ;;
        "Rust tests on MySQL 8.0.19") echo mysql80-long mysql80-rest ;;
        "Rust tests on MariaDB 10.6") echo mariadb106-long mariadb106-rest ;;
        "Links to a new password at the same moment, on postgres") echo postgres-long ;;
        "Links to a new password at the same moment, on mysql") echo mysql-long ;;
        "Links to a new password at the same moment, on mariadb") echo mariadb-long ;;
        # On SQLite, and on a server that has no part of its own.
        "Rust: format, lint, documentation" | \
            "Rust tests on "* | \
            "Links to a new password at the same moment, on "* | \
            "The oldest Rust that Cargo.toml promises" | \
            "What a change, a look and a migration ask of their server, on PostgreSQL 11" | \
            "The crate as it is packed" | \
            "The crate under another brand" | \
            "A new application, installed as the README says") echo rust ;;
        # The parts of the servers run in Chromium alone, and without it their first test says so.
        "Browsers: Chromium, Firefox and WebKit") echo browsers-sqlite ;;
        "Browser tests on postgres"* | "Two administrators at once on postgres") echo browsers-postgres ;;
        "Browser tests on mysql"* | "Two administrators at once on mysql") echo browsers-mysql ;;
        "Browser tests on mariadb"* | "Two administrators at once on mariadb") echo browsers-mariadb ;;
        # As above.
        "Browser tests on "* | "Two administrators at once on "*) echo browsers-sqlite ;;
    esac
}
# The servers of tests/databases.yml that a part asks for. The whole asks for all of them.
servers_of() {
    case "$1" in
        rust) echo postgres11 ;;
        browsers) echo "postgres mysql mariadb" ;;
        browsers-sqlite) ;;
        browsers-*) echo "${1#browsers-}" ;;
        '') echo "postgres postgres11 mysql mysql80 mariadb mariadb106" ;;
        # A server's own, all of it or one of its two.
        *) echo "${1%-*}" ;;
    esac
}
in_a_part() {
    if [ -z "$(parts_of "$1")" ]; then
        echo "The step \"$1\" is in no part, so ./test-all.sh --part would never run it. Say in parts_of, in test-all.sh, which part runs it." >&2
        exit 1
    fi
}
# Begins a step. What it runs stands behind `here`, which says whether the step is run this time.
step() {
    in_a_part "$1"
    now=
    for its in $(parts_of "$1"); do
        case "$its" in "${part:-$its}" | "$part"-*) now=1 ;; esac
    done
    if [ -n "$now" ]; then printf '\n== %s\n' "$1"; fi
}
here() { [ -n "$now" ]; }

# Asked of every step before the first, and not of the last one after most of an hour.
sed -n 's/^ *step "\(.*\)"$/\1/p' test-all.sh | while IFS= read -r name; do in_a_part "$name"; done

# What is tested, for a part's word: the commit it began on.
commit=$(git rev-parse --short HEAD 2>/dev/null || echo unknown)
if [ -n "$(git status --porcelain 2>/dev/null)" ]; then commit="$commit and what isn't committed"; fi

# name | the tests' and the browser tests' databases | a command that runs one SQL statement
SERVERS='postgres|postgres://postgres@127.0.0.1:54339|docker exec admin-tests-postgres-1 psql -U postgres -At -d admin_e2e -c
mysql|mysql://root@127.0.0.1:33069|docker exec admin-tests-mysql-1 mysql -uroot -N -B admin_e2e -e
mariadb|mariadb://root@127.0.0.1:33079|docker exec admin-tests-mariadb-1 mariadb -uroot -N -B admin_e2e -e'
# Where the browser tests' application listens: the port e2e/serve.sh and playwright.config.ts name.
PORT=8765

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
./tests/listener.sh
./tests/parts.sh

step "The lock file holds one version of the framework"
# Before anything is built: two of them fail deep inside the framework, with errors that name neither.
./tools/one-framework.sh
./tests/one-framework.sh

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
# The built files carry other people's code, whose licences ask to travel with it.
node tools/third-party.mjs --check

step "Rust: format, lint, documentation"
if here; then
    cargo fmt --all --check
    cargo clippy --workspace --all-targets -- -D warnings
    # As docs.rs makes the pages. A link in them that leads nowhere is an error here.
    RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --features laravel/database-sqlite,testing
fi

# The crate as it would be published.
packed_crate() {
    step "The crate as it is packed"
    here || return 0
    packed=$(cargo package --list --allow-dirty)
    # Only what git keeps is published. The crate ships some folders whole, and a file a tool left in
    # one of them would go out with the rest. Cargo writes the first three itself.
    while IFS= read -r file; do
        case "$file" in .cargo_vcs_info.json | Cargo.toml.orig | Cargo.lock) continue ;; esac
        if ! git ls-files --error-unmatch -- "$file" >/dev/null 2>&1; then
            echo "The crate would publish $file, which git doesn't keep." >&2
            exit 1
        fi
    done <<LIST
$packed
LIST
    # The built script goes out with the sources it is built from and what builds them.
    git ls-files -- src brand dist resources package.json package-lock.json tsconfig.json vite.config.ts | while IFS= read -r file; do
        if ! printf '%s\n' "$packed" | grep -qxF -- "$file"; then
            echo "The crate would be published without $file." >&2
            exit 1
        fi
    done
    # And it builds from what is packed and nothing else, with one database driver picked for it.
    cargo package --allow-dirty --features laravel/database-sqlite
}

tests_on_sqlite() {
    step "Rust tests on SQLite"
    here || return 0
    before=$(./tests/program.sh)
    cargo test --workspace
    # The tests have the admin with the tools for them in it, and are built in the same folder. No site's program may have them.
    if [ "$(./tests/program.sh)" != "$before" ]; then
        echo "The example site's program is another one since the tests were built." >&2
        exit 1
    fi
}

other_brand() {
    step "The crate under another brand"
    here || return 0
    ./tools/brand-check.sh
}

# The README's install steps, run as a new application meets them today. It asks the registry
# what the newest versions are and builds that application, so it is part of the whole script and not of the quick one.
fresh_install() {
    step "A new application, installed as the README says"
    here || return 0
    ./tools/fresh-install.sh
}

if [ -n "$quick" ]; then
    tests_on_sqlite
    step "Links to a new password at the same moment, on SQLite"
    ./tests/links.sh sqlite
    other_brand
    packed_crate
    printf '\nQuick: the three database servers and the browser tests were not run.\n'
    exit 0
fi

step "The oldest Rust that Cargo.toml promises"
# Before the long part, as the browsers below: a machine that doesn't have it is told so at once.
if here; then ./tests/oldest-rust.sh; fi

step "Browsers: Chromium, Firefox and WebKit"
# Asked before the long part: what a browser does with an answer that comes while it sends a file,
# and with a page that is answered with a load of itself as a document, differs by engine, so a
# run with one of them left out has not run those tests.
if here; then node e2e/engines.mjs; fi

step "Databases: PostgreSQL, MySQL and MariaDB"
if ! docker info >/dev/null 2>&1; then
    echo "Docker isn't running, and the tests need it for PostgreSQL, MySQL and MariaDB. Start Docker and run this again." >&2
    exit 1
fi
# The servers are not this script's to start, stop or remove. Three versions of it tried to
# tell its own containers from someone else's, and each got it wrong once, with someone's
# databases gone. So it asks for those it uses, running and healthy, and touches nothing of theirs
# but its own two databases and the copies the tests make of one of them.
servers=$(servers_of "$part")
START="docker compose -p admin-tests -f tests/databases.yml up -d --wait $servers"
for server in $servers; do
    state=$(docker inspect --format '{{.State.Status}} {{if .State.Health}}{{.State.Health.Status}}{{end}}' "admin-tests-$server-1" 2>/dev/null || true)
    if [ "$state" != "running healthy" ]; then
        echo "The test database admin-tests-$server-1 isn't running and healthy (it is: ${state:-not there})." >&2
        echo "Start them with:  $START" >&2
        echo "and remove them when you are done with:  docker compose -p admin-tests -f tests/databases.yml down --volumes" >&2
        exit 1
    fi
done
# The program in a server's container that runs SQL: the server's name without its version.
client_of() { echo "${1%%[0-9]*}"; }
# The copies of the tests' database that the framework makes, one for each test running at once.
drop_copies() {
    for server in $servers; do
        case "$server" in
            postgres | postgres11)
                # 11 has no words for dropping a database that somebody is connected to. Nobody is, once the tests are through.
                force='WITH (FORCE)'
                [ "$server" = postgres ] || force=
                for copy in $(docker exec "admin-tests-$server-1" psql -U postgres -Atc "SELECT datname FROM pg_database WHERE datname LIKE 'admin\_tests\_unit\_%'" 2>/dev/null); do
                    docker exec "admin-tests-$server-1" psql -U postgres -qc "DROP DATABASE IF EXISTS \"$copy\" $force" >/dev/null 2>&1 || true
                done
                ;;
            *)
                for copy in $(docker exec "admin-tests-$server-1" "$(client_of "$server")" -uroot -N -B -e "SHOW DATABASES LIKE 'admin\_tests\_unit\_%'" 2>/dev/null); do
                    docker exec "admin-tests-$server-1" "$(client_of "$server")" -uroot -e "DROP DATABASE IF EXISTS \`$copy\`" >/dev/null 2>&1 || true
                done
                ;;
        esac
    done
}
tidy_up() {
    if [ -n "${site:-}" ]; then kill "$site" 2>/dev/null || true; fi
    drop_copies
}
trap tidy_up EXIT
# An interrupt ends the script through the same door, so nothing it started is left running.
trap 'exit 130' INT TERM
drop_copies
for server in $servers; do
    for database in admin_tests admin_e2e; do
        case "$server" in
            postgres) docker exec admin-tests-postgres-1 psql -U postgres -qc "DROP DATABASE IF EXISTS $database WITH (FORCE)" -c "CREATE DATABASE $database" ;;
            postgres11) docker exec admin-tests-postgres11-1 psql -U postgres -qc "DROP DATABASE IF EXISTS $database" -c "CREATE DATABASE $database" ;;
            *) docker exec "admin-tests-$server-1" "$(client_of "$server")" -uroot -e "DROP DATABASE IF EXISTS $database; CREATE DATABASE $database" ;;
        esac
    done
done
# The browser tests' application listens on this port. Something else there would be taken for
# it, and signed in to with the test accounts' password.
port_is_free() { ! lsof -nP -iTCP:$PORT -sTCP:LISTEN >/dev/null 2>&1; }
# The processes that listen on the application's port, on any address of this machine: one id to a line.
listeners() { lsof -nP -iTCP:$PORT -sTCP:LISTEN -t 2>/dev/null | sort -u || true; }
# Stops the script unless the one listener on the port is the application it started. `serve.sh`
# ends by becoming the application, so the application's process is the one this script started.
the_site_listens() {
    listening=$(listeners)
    if [ "$listening" != "$site" ]; then
        echo "On port $PORT listens process $(echo $listening), and not the application this script started on $1 ($site). Nothing was asked of it." >&2
        exit 1
    fi
}
if ! port_is_free; then
    echo "Something is already listening on port $PORT, which the browser tests' application uses. Stop it and run this again." >&2
    exit 1
fi

# The test files that take longest on a server. Every other file there is belongs to its other part, a new one too.
LONG='after_a_wait after_a_change lost_password signed_out'
others() {
    for file in tests/*.rs site/tests/*.rs; do
        file=${file##*/}
        file=${file%.rs}
        case " $LONG " in *" $file "*) ;; *) printf -- '--test %s ' "$file" ;; esac
    done
}
# The Rust tests on the database at <address>: all of them, or those of the part. What cargo runs beside
# the test files, the tests in the sources and those in the documentation, is with the others.
rust_tests() {
    # shellcheck disable=SC2046,SC2086 # Each name is an argument of its own.
    case "$part" in
        *-long) ADMIN_TEST_DATABASE_URL=$1 cargo test --workspace $(printf -- '--test %s ' $LONG) ;;
        *-rest)
            ADMIN_TEST_DATABASE_URL=$1 cargo test --workspace --lib --bins $(others) &&
                ADMIN_TEST_DATABASE_URL=$1 cargo test --workspace --doc
            ;;
        *) ADMIN_TEST_DATABASE_URL=$1 cargo test --workspace ;;
    esac
}

# How a server stands, and since when: the same before a step and after it, unless the server ended in between.
stands() { docker inspect --format '{{.State.Status}} since {{.State.StartedAt}}' "admin-tests-$1-1" 2>/dev/null || true; }
# Stops the script if <server> doesn't stand as it did, with that as the reason and the server's last words. What was asked
# of it from then on says only that a connection was lost, or refused. After a step that failed it is given a moment: a
# server writes its last words before it is gone.
still_stands() {
    [ "$3" -eq 0 ] || sleep 3
    [ "$(stands "$1")" != "$2" ] || return 0
    echo >&2
    docker logs --tail 60 "admin-tests-$1-1" >&2 || true
    echo "The server admin-tests-$1-1 ended while this step ran, and that is why the step failed. Above are its last words." >&2
    exit 1
}
# Runs what asks a server: <server> <command..>. It ends as the command does, unless the server ended.
asks() {
    asked=$1
    shift
    began=$(stands "$asked")
    status=0
    "$@" || status=$?
    still_stands "$asked" "$began" "$status"
    return "$status"
}
# The Rust tests on one server: <server> <its address>.
tests_on() { asks "$1" rust_tests "$2/admin_tests"; }

tests_on_sqlite
step "Links to a new password at the same moment, on SQLite"
if here; then ./tests/links.sh sqlite; fi
# The list is read on its own descriptor: the commands in the loop have the terminal to themselves.
while IFS='|' read -r name url _ <&3; do
    step "Rust tests on $name"
    if here; then tests_on "$name" "$url"; fi
    step "Links to a new password at the same moment, on $name"
    if here; then asks "$name" ./tests/links.sh "$name"; fi
done 3<<LIST
$SERVERS
LIST
step "What a change, a look and a migration ask of their server, on PostgreSQL 11"
if here; then
    asks postgres11 env ADMIN_TEST_DATABASE_URL=postgres://postgres@127.0.0.1:54340/admin_tests \
        cargo test --lib --test change_within --test kept_or_not --test lost_password --test tables
fi
step "Rust tests on MySQL 8.0.19"
if here; then tests_on mysql80 mysql://root@127.0.0.1:33089; fi
step "Rust tests on MariaDB 10.6"
if here; then tests_on mariadb106 mariadb://root@127.0.0.1:33099; fi

other_brand

packed_crate

fresh_install

step "Browser tests on SQLite, twenty-two files of them in Chromium, Firefox and WebKit"
# The engines are asked for once: what they do with an upload, a page loaded as a document or the focus
# does not depend on the database.
if here; then E2E_ENGINES=all npx playwright test; fi
# Stops the script with <what went wrong>, unless it is that the server ended.
stopped() {
    still_stands "$name" "$stood" 1
    echo "$1" >&2
    exit 1
}
password=$(sed -n "s/^export const PASSWORD = '\(.*\)';$/\1/p" playwright.config.ts)
while IFS='|' read -r name url sql <&3; do
    step "Browser tests on $name"
    if here; then asks "$name" env E2E_DATABASE="$name" npx playwright test; fi

    step "Two administrators at once on $name"
    here || continue
    if ! port_is_free; then
        echo "Something is listening on port $PORT, and it isn't this script's application." >&2
        exit 1
    fi
    # The application logs to stderr. The check reads the log for the line a change leaves. It is
    # kept out of e2e/.run, which the application's start empties.
    mkdir -p target
    log="$PWD/target/e2e-serve.log"
    stood=$(stands "$name")
    E2E_DATABASE="$name" E2E_PASSWORD="$password" ./e2e/serve.sh >/dev/null 2>"$log" &
    site=$!
    tries=0
    # Nothing is asked of the port until something listens there, and then only if that is the
    # process this script started. The port was free a moment ago, but the application builds,
    # migrates and seeds before it listens: whatever took the port in those seconds would be
    # taken for the application, asked for its pages and sent the test accounts' password.
    until [ -n "$(listeners)" ]; do
        tries=$((tries + 1))
        if [ "$tries" -gt 1200 ] || ! kill -0 "$site" 2>/dev/null; then
            stopped "The application didn't start on $name. Its log is $log."
        fi
        sleep 0.5
    done
    the_site_listens "$name"
    until curl -s -o /dev/null "http://127.0.0.1:$PORT/admin/login"; do
        tries=$((tries + 1))
        # Only the application this script started is waited for: once it is gone, whatever
        # answers on the port is something else.
        if [ "$tries" -gt 1200 ] || ! kill -0 "$site" 2>/dev/null; then
            stopped "The application didn't start on $name. Its log is $log."
        fi
        sleep 0.5
    done
    if ! kill -0 "$site" 2>/dev/null; then
        stopped "The application stopped on $name before it could be checked."
    fi
    the_site_listens "$name"
    status=0
    ADMIN_E2E_LOG="$log" python3 tests/concurrency.py "http://127.0.0.1:$PORT" "$sql" || status=$?
    # serve.sh ends by becoming the application, so this stops the application.
    kill "$site" 2>/dev/null || true
    wait "$site" 2>/dev/null || true
    site=
    still_stands "$name" "$stood" "$status"
    [ "$status" -eq 0 ] || exit "$status"
done 3<<LIST
$SERVERS
LIST

if [ -n "$part" ]; then
    printf '\nPart %s of test-all.sh passed, on commit %s.\n' "$part" "$commit"
else
    printf '\nAll checks passed.\n'
fi
