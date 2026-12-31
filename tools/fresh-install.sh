#!/bin/sh
# The README's "Installing", as someone meets it today: ./tools/fresh-install.sh
#
# It makes an application beside this crate, as the README says to write it, and asks
# Cargo what the application would be built from. Two applications are
# looked at. A new one, whose lock file Cargo writes afresh: it holds one framework, and where a
# later framework is out by now, the README's step brings Spatie's crates back from it. And one
# that comes from the framework before, whose lock file keeps Spatie's crates there until the
# README's step moves them. It fails when a step no longer leaves one framework, when the second
# application no longer needs it, when the crate would not get from the framework a feature
# it needs without the application asking for it, and when the README's lines for a development
# build are gone or name a crate that a new application hasn't got.
#
# The new one is then built, as `cargo run` builds it, and the README's commands are run in it on a new SQLite file:
# the application's key, the tables, the roles, the first administrator. The tests hash a password in the fewest rounds
# there are, to be quick. This application is told nothing of rounds, so it hashes in the framework's twelve, as a
# site does, in the build a developer has. That takes some minutes the first time, and is nothing for the quick check.
#
# Then it is given the README's line for the Packages screen. Its lock file must not be in the program, a change of that file
# has to be noticed by the next build, and a file that isn't the application's lock file has to stop the build, with a
# sentence that says why.
#
# The registry is asked without the network first, from what Cargo has already downloaded, and
# over the network when that isn't enough. What was built is kept in target/fresh-install-build.
set -eu
unset CDPATH
cd "$(dirname "$0")/.."
here=$(pwd)
app="$here/target/fresh-install"
admin=$(sed -n 's/^name = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)

case "$app" in */target/fresh-install) rm -rf "$app" ;; esac
mkdir -p "$app/src" "$app/database/migrations" "$app/storage/app"

# The README's block of code that has the line $1 in it, in its own words.
printed() {
    block=$(awk -v line="$1" '
        /^```/ { if (inside && found) { printf "%s", block; exit } inside = !inside; block = ""; found = 0; next }
        inside { block = block $0 "\n"; if (index($0, line)) found = 1 }' "$here/README.md")
    if [ -z "$block" ]; then
        echo "The README no longer prints: $1" >&2
        exit 1
    fi
    printf '%s\n' "$block"
}

# The application as the framework makes one, with what the README adds to it.
cat >"$app/src/main.rs" <<'SOURCE'
fn main() -> std::process::ExitCode {
    app::configure().run()
}
SOURCE
model=$(printed 'admin_user!(User);')
cat >"$app/src/models.rs" <<SOURCE
use laravel::auth::{Authenticatable, RememberToken};
use laravel::hash::PasswordHash;
use laravel::model::model;
use laravel::time::Timestamp;

#[model]
#[derive(Authenticatable)]
pub struct User {
    pub id: i64,
    pub name: String,
    pub email: String,
    #[serde(skip)]
    pub password: PasswordHash,
    #[serde(skip)]
    pub remember_token: Option<RememberToken>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

$model
SOURCE
provider=$(printed 'providers.add(otwdesign_admin::service_provider::<User>());')
cat >"$app/src/lib.rs" <<SOURCE
mod models;

use laravel::foundation::ApplicationBuilder;
use laravel::{Application, model};
use models::User;

laravel::db::migrations!(fn migrations = "database/migrations");

pub fn configure() -> ApplicationBuilder {
    Application::configure()
        .with_migrations(migrations())
        .with_auth(|auth, _| {
            auth.session::<model::Users<User>>();
        })
$provider
}
SOURCE
cat >"$app/database/migrations/0001_01_01_000000_create_users_table.rs" <<'SOURCE'
pub async fn migrate(tx: &mut laravel::db::Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("users", |table| {
            table.id();
            table.string("name");
            table.string("email").unique();
            table.string("password");
            table.remember_token();
            table.timestamps();
        })
        .await
}
SOURCE
echo 'laravel::session::table!();' >"$app/database/migrations/0001_01_01_000001_create_sessions_table.rs"
printed 'spatie_permission::migrate(tx).await' >"$app/database/migrations/2026_12_20_000001_create_permission_tables.rs"
# No word of rounds here: that is what a new application has.
cat >"$app/.env" <<'SETTINGS'
APP_ENV=local
APP_KEY=
DB_CONNECTION=sqlite
DATABASE_URL=sqlite://storage/app/database.sqlite?mode=rwc
SESSION_DRIVER=database
SETTINGS

# What the README has the application's manifest say of a development build, in its own words.
profile=$(sed -n '/^\[profile\.dev\.package\./,/^```$/p' README.md | grep -v '^```$' || true)
if [ -z "$profile" ]; then
    echo "The README no longer has a development build optimise what hashes a password." >&2
    exit 1
fi

# Writes the application's manifest, on the framework $1. It asks the framework for a database
# driver and nothing else: what the admin needs of the framework, the admin's own manifest has
# to ask for. The admin is one more dependency where $2 names it.
manifest() {
    cat >"$app/Cargo.toml" <<MANIFEST
[package]
name = "fresh-install"
version = "0.0.0"
edition = "2024"
publish = false

[lib]
name = "app"

[dependencies]
laravel = { package = "laravel-rust", version = "$1", default-features = false, features = ["database-sqlite"] }
spatie-laravel-permission = "0.1.7"
${2:-}

$profile

# An application of its own, not a member of the crate's workspace.
[workspace]
MANIFEST
}

# The step, in the README's own words: what is run here is what a reader is told to run.
step=$(sed -n 's/^\(cargo update -p laravel-rust@[0-9.]* --precise [0-9.]*\)$/\1/p' README.md | head -n 1)
if [ -z "$step" ]; then
    echo "The README no longer gives the step that leaves a lock file with one framework." >&2
    exit 1
fi
earlier=$(printf '%s\n' "$step" | sed 's/.*laravel-rust@\([0-9.]*\) .*/\1/')
ours=$(printf '%s\n' "$step" | sed 's/.*--precise //')

cd "$app"
offline=--offline
# Cargo can write a lock file from the registry's index alone, and then lack a package the list of
# them needs, such as one for another system: both have to work without the network.
resolve() {
    rm -f Cargo.lock
    if [ -n "$offline" ] && cargo generate-lockfile $offline >/dev/null 2>&1 &&
        cargo metadata --quiet $offline --format-version 1 >/dev/null 2>&1; then
        return
    fi
    offline=
    rm -f Cargo.lock
    cargo generate-lockfile
}
frameworks() {
    cargo metadata --quiet $offline --format-version 1 | python3 -I -c '
import json, sys
meta = json.load(sys.stdin)
print(" ".join(sorted(p["version"] for p in meta["packages"] if p["name"] == "laravel-rust")))'
}
# Stops unless the lock file holds the framework once, in the version the README's step names.
one_of_ours() {
    held=$(frameworks)
    if [ "$held" != "$ours" ]; then
        echo "$1 holds the framework in: $held. The README says $ours, alone." >&2
        exit 1
    fi
    # The README's own check says the same.
    if ! twice=$(cargo tree $offline -d); then
        echo "$1: cargo tree -d gave no list." >&2
        exit 1
    fi
    if printf '%s\n' "$twice" | grep -q '^laravel-rust '; then
        echo "$1: cargo tree -d lists the framework twice." >&2
        exit 1
    fi
}

ours_too="$admin = { path = \"$here\" }"
manifest "${ours%.*}" "$ours_too"
resolve
new=$(frameworks)
for version in $new; do
    # A later framework is out: the README's step, with it in the place of the earlier one.
    if [ "$version" != "$ours" ]; then
        cargo update -p "laravel-rust@$version" --precise "$ours" $offline --quiet
    fi
done
one_of_ours "A new application's lock file"
# The framework's view engine, which the admin's pages are drawn by, is on though the
# application asked for no feature but its database driver.
cargo metadata --quiet $offline --format-version 1 | python3 -I -c '
import json, sys
meta = json.load(sys.stdin)
ids = {p["id"] for p in meta["packages"] if p["name"] == "laravel-rust"}
on = set()
for node in meta["resolve"]["nodes"]:
    if node["id"] in ids:
        on.update(node["features"])
missing = [f for f in ("database", "inertia", "minijinja") if f not in on]
if missing:
    sys.exit("The crate needs these features of the framework and does not ask for them: " + ", ".join(missing))'
# Cargo only warns, and only when it builds, of a crate that the lines of a profile name and the application hasn't got.
cargo metadata --quiet $offline --format-version 1 | python3 -I -c '
import json, sys, tomllib
has = {p["name"] for p in json.load(sys.stdin)["packages"]}
named = set(tomllib.load(open("Cargo.toml", "rb"))["profile"]["dev"]["package"])
if named - has:
    sys.exit("The README optimises crates that a new application has not got: " + ", ".join(sorted(named - has)))'

# The new application is built, and the README's commands are run in it.
commands=$(printed 'cargo run -- admin:first-admin' | sed 's/ *#.*//')
for command in 'cargo run -- migrate' 'cargo run -- admin:install' 'cargo run -- admin:first-admin'; do
    if ! printf '%s\n' "$commands" | grep -qxF -- "$command"; then
        echo "The README no longer has a new application run: $command" >&2
        exit 1
    fi
done
built="$here/target/fresh-install-build"
# shellcheck disable=SC2086
cargo build $offline --target-dir "$built"
# What `cargo run` runs. A shell's own settings, the address of a database say, are not the new application's.
printf 'cargo run -- key:generate\n%s\n' "$commands" | while IFS= read -r command; do
    printf '$ %s\n' "$command"
    env -i ADMIN_FIRST_NAME='Fresh Install' ADMIN_FIRST_EMAIL=fresh@example.com ADMIN_FIRST_PASSWORD='only for this run' \
        "$built/debug/fresh-install" "${command#cargo run -- }" </dev/null
done
python3 -I - <<'LOOK'
import sqlite3, sys
people = sqlite3.connect("storage/app/database.sqlite").execute(
    "select users.email, users.password, roles.name from users "
    "join model_has_roles on model_id = users.id join roles on roles.id = role_id").fetchall()
if [(email, role) for email, _, role in people] != [("fresh@example.com", "administrator")]:
    sys.exit("The new application has other administrators than the one that was made: "
             + str([(email, role) for email, _, role in people]))
if not people[0][1].startswith("$2y$12$"):
    sys.exit("The new application hashes a password in other rounds than the framework's twelve: " + people[0][1][:7])
LOOK

# The Packages screen: the README's own lines, in the application's builder, with another file in the place of its lock
# file where $1 names one. The first line of the block is what the application has to bring in.
block=$(printed 'app.admin().packages(otwdesign_admin::packages!());')
cp src/lib.rs src/lib.rs.plain
with_packages() {
    {
        printf '%s\n' "$block" | sed -n '/^use /p'
        sed '$d' src/lib.rs.plain
        printf '%s\n' "$block" | sed "/^use /d; s|packages!()|packages!($1)|"
        echo '}'
    } >src/lib.rs
}
# The build that is to be stopped, by what it says.
is_stopped() {
    with_packages "\"$1\""
    # shellcheck disable=SC2086
    if said=$(cargo build $offline --target-dir "$built" 2>&1); then
        echo "An application is built with packages!(\"$1\")." >&2
        exit 1
    fi
    if ! printf '%s\n' "$said" | grep -qF -- "$2"; then
        printf '%s\n' "$said" "packages!(\"$1\") stops the build, and doesn't say: $2" >&2
        exit 1
    fi
}
with_packages ''
# shellcheck disable=SC2086
cargo build $offline --target-dir "$built"
python3 -I - "$built/debug/fresh-install" <<'LOOK'
import re, sys
program = open(sys.argv[1], "rb").read()
lock = open("Cargo.lock").read()
def named(crate):
    return re.search(r'^name = "%s"\nversion = "(.*)"$' % crate, lock, re.M).group(1)
shown = "laravel-rust" + named("laravel-rust")
if shown.encode() not in program:
    sys.exit("The program doesn't hold what the Packages screen shows: " + shown)
of_the_file = re.findall(r'^checksum = "(.*)"$', lock, re.M) + re.findall(r'^source = "(.*)"$', lock, re.M)
if len(of_the_file) < 600:
    sys.exit("The lock file has fewer checksums and sources than it had: " + str(len(of_the_file)))
held = [text for text in set(of_the_file) if text.encode() in program]
if held:
    sys.exit("The lock file is in the program: " + str(sorted(held)[:3]))
LOOK
echo >>Cargo.lock
# shellcheck disable=SC2086
cargo build $offline --target-dir "$built" --message-format=json-render-diagnostics | python3 -I -c '
import json, sys
made = [json.loads(line) for line in sys.stdin if line.startswith("{")]
if [m["fresh"] for m in made if m["reason"] == "compiler-artifact" and m["target"]["name"] == "app"] != [False]:
    sys.exit("The lock file changed, and the application was not built again.")'
is_stopped Cargo.toml '`Cargo.toml` is no lock file: it names no package.'
sed 's/^name = "fresh-install"$/name = "another"/' Cargo.lock >another.lock
is_stopped another.lock '`another.lock` is the lock file of something else: it doesn'"'"'t name `fresh-install`.'
is_stopped no.lock "couldn't read"
rm another.lock
mv src/lib.rs.plain src/lib.rs

# An application on the framework before, all of it, as the admin of that framework left it.
manifest "${earlier%.*}"
resolve
for version in $(frameworks); do
    if [ "$version" != "$earlier" ]; then
        cargo update -p "laravel-rust@$version" --precise "$earlier" $offline --quiet
    fi
done
before=$(frameworks)
if [ "$before" != "$earlier" ]; then
    echo "The application that was to start on $earlier alone holds: $before" >&2
    exit 1
fi
# It takes this admin and its framework, and keeps its lock file.
manifest "${ours%.*}" "$ours_too"
moved=$(frameworks)
case "$moved" in
    *' '*) ;;
    *)
        echo "An application that comes from $earlier holds one framework ($moved) without the README's step, which should stop giving it." >&2
        exit 1
        ;;
esac
# shellcheck disable=SC2086
$step $offline --quiet
one_of_ours "After the README's step the lock file of an application that comes from $earlier"
echo "A new application's lock file: $new. One that comes from $earlier: $moved, and $ours alone after the README's step."
