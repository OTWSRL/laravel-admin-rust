# OTW Admin for Laravel Rust

A WordPress-style admin panel for [Laravel Rust](https://laravel.com/rust) applications, as a package. It lives
under `/admin`, brings its own pages and assets, and leaves the application's routes and frontend alone, so it works
beside any frontend or none.

It is early: a sign-in page, the admin frame with its menu, a dashboard, a Users screen (list, add, edit, delete),
a Roles screen, a Packages screen, and list, add and edit screens for any records the application or a package
registers, with the building blocks a library of files is made of: a list shown as a grid, an upload screen, a
form's attachment field and the editor's "Add Media". A package can add a step after the password, a section on
Profile and Edit User, and a settings screen. Laravel Rust
is itself in beta (0.7), so expect changes.

Roles and permissions are [Spatie's](https://github.com/spatie/laravel-permission-rust)
(`spatie-laravel-permission`): the admin keeps nothing of its own. A role is a Spatie role, a capability is a Spatie
permission, and every check in the admin asks Spatie. Whatever the application or another package grants through
Spatie, the admin honours, and the other way round.

## Installing

The admin is built on `laravel-rust` 0.7, with its `database`, `inertia` and `minijinja` features, which it
asks for itself. An application on an earlier or a later framework can't use this version of it. It uses parts of the
framework that may change in any release, so it asks for the one release it was tested with, `0.7.0`, and Cargo gives the
application that one: a later one of the framework, a security release too, can be had once a version of the admin names it.

Add the crate, and Spatie's permission crate beside it:

```toml
[dependencies]
otwdesign-laravel-admin = "0.4"
spatie-laravel-permission = "0.1.9"
```

Have a development build optimise the two crates that hash a password as well. This goes into the same `Cargo.toml`, or into
the workspace's where the application is a member of one:

```toml
[profile.dev.package.bcrypt]
opt-level = 3

[profile.dev.package.blowfish]
opt-level = 3
```

A password's hash is slow on purpose, and many times slower in a build that isn't optimised: without these lines every
sign-in and every new password takes a second or more, and several on a slow computer. A release build doesn't need them.

The lock file has to hold one `laravel-rust`. Spatie's crates take any from 0.3 up, so there can be two in it: 0.7 for
the application and the admin, and another for Spatie's crates. That does not compile, with errors that name
neither. A new application gets one, and has nothing to do, for as long as 0.7 is the newest. An application that
moves up to 0.7 keeps the earlier one of its lock file for Spatie's crates until they are moved too. One that was on
0.5 does that with:

```sh
cargo update -p laravel-rust@0.5.0 --precise 0.7.0
```

One that was on another version names that one in the place of `0.5.0`, such as `0.4.0`. Once a later framework is
out, `cargo update` gives Spatie's crates that one, and so does a lock file that Cargo writes afresh. The same step
brings them back, with the later version in the place of `0.5.0`. `cargo tree -d` lists `laravel-rust` when the lock
file holds two, and shows which. Commit `Cargo.lock`.

Tell the admin about the application's user model. For a model of the usual shape, with a `name`, an `email` and a
`PasswordHash` `password`, that is one line:

```rust
otwdesign_admin::admin_user!(User);
```

The Users screen then lists every user, searches by name and email, and sorts by either. Other fields a new user
must start with are named: `admin_user!(Account, new { staff: false })`.

A model shaped otherwise, or one whose users are not all the admin's to show, implements the trait itself. This is
what the line above writes:

```rust
use laravel::db::{Builder, Condition, Order};
use laravel::model::{create, update};
use otwdesign_admin::{AdminUser, NewUser, UserChanges, UserColumn};

impl AdminUser for User {
    fn admin_name(&self) -> String {
        self.name.clone()
    }

    fn admin_email(&self) -> String {
        self.email.clone()
    }

    // The users the Users screen may show, edit and delete: all of them, or a narrower query.
    fn admin_users() -> Builder<Self> {
        Self::query()
    }

    // `password_hash()` gives the hash below, so the admin makes it before the change begins.
    const HASHES_FIRST: bool = true;

    async fn admin_create(new: NewUser) -> laravel::Result<Self> {
        let password = new.password_hash().await?;
        create!(User { name: new.name, email: new.email, password: password }).await
    }

    async fn admin_update(mut self, changes: UserChanges) -> laravel::Result<()> {
        let password = changes.password_hash().await?;
        update!(self { name: changes.name, email: changes.email }).await?;
        if let Some(password) = password {
            update!(self { password: password }).await?;
        }
        Ok(())
    }

    async fn admin_delete(self) -> laravel::Result<()> {
        self.delete().await
    }

    // Optional: gives the Users screen its search box.
    fn admin_search(search: &str) -> Option<Condition> {
        Some(Self::name.contains(search) | Self::email.contains(search))
    }

    // Optional: makes the Users screen's columns sortable.
    fn admin_order(column: UserColumn, descending: bool) -> Option<Order> {
        Some(match (column, descending) {
            (UserColumn::Name, false) => Self::name.asc(),
            (UserColumn::Name, true) => Self::name.desc(),
            (UserColumn::Email, false) => Self::email.asc(),
            (UserColumn::Email, true) => Self::email.desc(),
        })
    }
}
```

The Users screen relies on three things in the application:

- a unique index on the users' email column, which is what stops two users sharing an address;
- a `PasswordHash` password field, so Laravel hashes what the screen sets;
- Laravel's session guard, which signs each session with the user's password hash: a new password ends that user's
  sessions.

**The users are on the application's own database connection.** The admin makes each change of a user, a role or a password in
one transaction, which is open on one connection alone, also where two of them lead to the same database. So with a user
model that names another (`#[model(connection = "people")]`) the admin answers `503` at every address of its own, and says at
every start which model it is and what to do. `admin:install` and `admin:first-admin` say the same and change nothing.
`migrate` runs, and so does the rest of the site. A model that names the application's own connection by its name is fine. How
a site comes from there: "Upgrading from 0.2".

An application that runs some requests under another connection (`db::using_connection`, for a site with a database for each
customer, say) takes its users along with a model that names none: the admin is served there, and changes what is there. A model
that names one stays behind, so a request to the admin that runs under another is answered `503`, and the log says so once.

The user model must be a Laravel model (`#[model]`) that derives `Authenticatable`, with an integer key (`i16`,
`i32`, `i64`, `u16`, `u32` or `u64`): Spatie's own tables keep a user's key as a number. A model whose key is text,
a UUID or a ULID is refused when the application is compiled ("the admin needs a user model whose key is an
integer"): a text key that reads as another user's number, `07` for `7`, would hold that user's roles.
The id a user is signed in under has to be that key. A model may name another column for it (`#[auth(id)]`), and
where that column holds another number, one user's id is another user's key: the admin lets such a user in
nowhere (the sign-in page refuses them as it refuses a wrong password, every admin page answers an error and says
why in the log), and `admin:first-admin` makes none.
At the admin's own doors a user is named by the key's own spelling and by nothing else: `/admin/users/07/edit` is
nobody's page, and `07`, `+7` or `7.0` in a bulk action name nobody. White space is no spelling of a key: the
framework takes it off the ends of every value in a form or a JSON body before the admin reads one, so ` 7` there
arrives as `7`.

Register the provider in `src/app.rs`. It brings Spatie's provider along; an application that already adds
`spatie_permission::service_provider::<User, Role>()` keeps doing so, and it runs once.

```rust
.with_providers(|providers| {
    providers.add(otwdesign_admin::service_provider::<User>());
})
```

Create Spatie's tables the way its own guide says, with a migration in the application (skip this when the
application already has them):

```rust
// database/migrations/2026_12_20_000001_create_permission_tables.rs
pub async fn migrate(tx: &mut laravel::db::Transaction<'_>) -> laravel::Result<()> {
    spatie_permission::migrate(tx).await
}
```

The admin has one table of its own, `admin_password_links` ("A lost password" says what is in it). Its migration comes
with the provider, so `migrate` makes it with the application's own.

The application needs its `APP_KEY`, as every Laravel application does: `cargo run -- key:generate` writes one into
`.env`, and where there is no `.env`, a container say, it is set in the environment. Without it the application
starts and its health address answers, and every page of the admin is a `500`. Every copy of the application
needs the same key.

Two more of the framework's own settings stop a new application that leaves them out, and neither is the admin's
to mend. `APP_URL` is the address the site is reached at: where the application runs as production, the
framework answers every request made under another host name with a bare `400`, the admin's sign-in page
included, and writes no line about it. Left unset it is `http://localhost`, so a site reached by its name or its
address answers `400` to everything until `APP_URL` says that name. And `DB_CONNECTION` names the database
driver the application was built with (`sqlite`, `postgres`, `mysql` or `mariadb`): the framework's default is
`postgres`, and with another driver compiled in nothing connects until it is set. Of MySQL the framework asks for
8.0.19, and of MariaDB for 10.6: its `upsert`, which its sessions and its cache in the database go through, fails on
an earlier one.

Then, once (where the application runs as production, which it does unless `APP_ENV` says otherwise, `migrate`
asks before it goes on: `migrate --force` answers for a deploy that nobody watches):

```sh
cargo run -- migrate
cargo run -- admin:install        # the roles and capabilities, written to Spatie's tables
cargo run -- admin:first-admin    # the first administrator: asks for a name, an address and a password
```

`admin:install` can run any number of times, and after a first install it says the third line itself. Run it again
after adding a package that brings capabilities.

`admin:first-admin` makes the one user a new site needs before anyone can sign in, and gives them the
Administrator role. On a terminal it asks for their name, their email address and a password, which is typed
twice; the terminal draws a mark for each character, typed or pasted, and never the character. The two rows of
marks stay on the screen, so the password's length can be read off it afterwards. Where there is no terminal, a
container's one-off run say, it reads `ADMIN_FIRST_NAME`, `ADMIN_FIRST_EMAIL` and `ADMIN_FIRST_PASSWORD` from the
environment, and with one of them missing it makes nobody and says which. The password is the person's own: the
command makes none up, takes none on its command line, and prints and logs none; the line it leaves in the log
names the new user by id. Take `ADMIN_FIRST_PASSWORD` out of the deploy's settings once the run is done: the
command doesn't need it again, and a setting that stays is read by everything that can read the application's
environment. The name, the address and the password are held to the rules the Users screen holds a new user to.

A password set in the environment is taken as it is set, character for character: quotes around it are part of
it, and so is a word such as `null`, which the framework reads as nothing in a setting and which here is a
password of four characters, too short. A `.env` file is not the environment. The framework reads that file by
its own rules before the command sees a value: it takes a pair of quotes off, puts another setting's value, or
nothing, in the place of `$NAME` and `${NAME}`, ends an unquoted value at ` #`, and takes a file with a space in
an unquoted value for invalid, so that nothing starts. A password with `$`, `#` or a quote in it comes out of a
`.env` file as something else, unless the whole of it stands in single quotes, and the command stores what came
out and says "created". Give the password in the environment itself, or type it.

It is a way in for a site that has none, and no second one. Once any user of the application holds the
Administrator role, whether or not the application's `admin_users()` shows them, it changes nothing and says
so, whatever it is given, and of several runs at the same moment one makes the administrator. Both of those
outcomes exit with 0, so that the command can stay in a deploy; what it prints tells them apart: "The
administrator was created" or "There is already an administrator". It changes no user who is already there:
where the address is someone's already it stops, with 1. The database's own answer decides that, to one statement
that asks two things: whether a stored address is the one asked about in whatever capitals of the plain letters
(the statement names the rule it folds by, so a Turkish locale, a Turkish or a binary column, and a MariaDB server
whose default collation for utf8mb4 is set to a Turkish one all find the same user, and it reads a `char` or a
`binary` column without its padding), and whether the column's own comparison, which is the application's
sign-in's, reads a stored address as the one asked about (an address stored with a space after it where the
column takes no notice of one, or with an accent where the column ignores accents). Either is an address taken.
Where a database reads more addresses as one than that, the command stops on those too: it changes nothing
rather than make a second person at an address the database reads as someone's. It stops the same way
where `admin:install` has not been run, or stopped on roles of the application's own. And what it makes has to
be a way in: the new user is read back through the application's `admin_users()` and asked whether they manage
users and roles, and where the answer is no (an `admin_users()` that leaves out the user `admin_create` makes,
an Administrator role that holds nothing) the user is taken back and nothing is kept. To make an administrator
of a user the application already has, Spatie's own command gives the role:
`cargo run -- permission:assign-role administrator <the user's id>`. When the only administrator's password is
lost, "Lost your password?" on the sign-in page gives a new one, where the site's mail reaches people. Where it
doesn't, `admin:new-password` sets one from the server ("Without a mail, from the server", below). Where the
application no longer lets the holder in, give another user the role with Spatie's command.

**Where people sign in.** Unless `ADMIN_LOGIN` is set, the admin has a sign-in page of its own, at
`{admin}/login`, and it is a sign-in to the whole site: it takes an email address and a password, asks for nothing
else but what is named below, and opens the session the application's own pages share. An application that already has a sign-in, and
asks more there than a password (a second factor of its own, a confirmed address) or turns some accounts away (suspended
ones), must set `ADMIN_LOGIN` to that page, such as `ADMIN_LOGIN=/login`. The admin then has no sign-in page and
sends guests to the application's. Left unset on such a site, the admin's page is a second way in that asks
none of it: anyone with the password of an account that may enter the admin, every role the installer makes
among them, is signed in to the site. The admin's own page asks for a password and nothing else, unless a package
adds a step after it ("A step after the password", under "Adding to signing in, to Profile and to settings"), or the
person turned on Laravel's own two-factor sign-in, below: then nobody
who has to pass it is signed in before they have, and a session the application opened is asked for a package's step at the admin's
door. The application says which of these is on in its log, once, when the first request to the admin arrives after a
start: as a warning while a password is all the admin's own page asks of everyone, or of some.

**Laravel's own two-factor sign-in** (a `two_factor` field on the user, and the application's page marked
`#[laravel::auth::page(two_factor_challenge)]`) is asked for here as at the application's own sign-in. Whoever set it up
types their password in the admin's form and is led to that page, on the host the admin is at. Nobody is signed in before
their code is right there, and nobody else is asked for anything. One code is enough: where a package's step after the
password asked for one and got it, the framework's isn't asked for as well, and where the step asked for nothing, it
is. A person who sets a new password on their own Profile stays signed in without a code, and one who sets it by a mailed
link is asked at the sign-in that follows. After the code the person is where the application's form sends them. The framework
gives a package no way to say where that should be, and its `Redirect::intended` doesn't know the page of the admin
somebody came for. So have that form send whoever belongs in the admin to `/admin`:

```rust
async fn challenge(two_factor: TwoFactor<User>, Valid(form): Valid<Code>) -> laravel::Result<Redirect> {
    let user = two_factor.challenge(&form.code).await?;
    let access = otwdesign_admin::Access::for_user(&user).await?;

    Ok(if access.can(otwdesign_admin::capability::ACCESS_ADMIN).await? {
        Redirect::to("/admin")
    } else {
        Redirect::intended(dashboard, ())
    })
}
```

If the application already has Spatie roles named `administrator`, `editor`, `author`, `contributor` or
`subscriber`, or permissions under a capability's name such as `access_admin` or `list_users`, `admin:install`
stops and names them. Installing would make them the admin's own: whoever holds such a role would get the admin's
capabilities, and whoever holds such a permission would be let in by it. Rename them, or run
`admin:install --adopt-existing` when their holders are meant to have them.

The installer knows what it made by a mark it leaves: a permission named `admin_package_installed`, which nobody
holds and no screen shows. Without the mark, nothing in the tables can say whose a role is: an application can
have every role and permission an install makes. So there is no flag that takes them for an earlier install's.
`--adopt-existing` is the one way to use what is there, and it gives each capability to the roles it is registered
for, as a first install does: look over the Roles screen afterwards. The mark is a row like any other: whoever
can write to the database, or run the application's console, can make it, and gets from an install with it what
`--adopt-existing` gives them and no more. `admin:first-admin` goes by the same mark: with one made by hand it
takes a role named `administrator` for the admin's own, as the installer then does.

After an install, a permission that the Administrator role holds is the admin's. Give that role nothing of the
application's own that might one day be a capability's name.

The admin signs users in through the application's own session guard (`auth.session::<model::Users<User>>()`), so
the site and its admin share one user type and one session. The application needs no Node: the admin's script and
stylesheet are built into the crate.

### Compress responses

The admin's script is 413 kB and its stylesheet 57 kB; nearly all of the script is React and Inertia. Laravel sends
them as they are, so compress responses in the application or in front of it. Gzipped they are 128 kB and 11 kB.
A browser fetches each once: the address carries the file's hash and the response may be kept for a year.

A proxy in front of the application (Caddy, nginx, Cloudflare) can do it; name that proxy in the framework's
`trust_proxies`, so that redirects and limits see the visitor's scheme and address. Without one, add
`tower-http` with its `compression-gzip` feature and Laravel's own layer middleware:

```rust
.with_middleware(|middleware, _| {
    middleware.append(laravel::http::layer(tower_http::compression::CompressionLayer::new()));
})
```

The layer compresses the admin's files and pages alike, on each request that isn't answered from the browser's
cache.

## A lost password

Under the sign-in form stands "Lost your password?". Its page asks for an email address and says one thing to
everybody: if an account with that address can sign in here, a link is on its way. The link opens a page that takes a
new password, twice, by the rule the Profile and Users screens hold one to. Then the person signs in with it, in the
browser it was set in or in any other: the page signs nobody in, and it opens no step after the password.

It needs three things of the application, and nothing is switched on for it:

- **The table**: `cargo run -- migrate`.
- **Mail that reaches people** ("The application's mail"). While it reaches nobody, or somebody switched it off, the page
  says so to everybody and no link is made, since a link in a log would let in whoever reads the log.
- **`APP_URL`**, the address people reach the site at. The link leads there, and never to the address a request came
  to, which whoever sends the request can choose. In production, while `APP_URL` leads to `localhost` or can't be
  used, the log says so once.

**Who gets one.** Whoever can sign in to the admin with the right password, and nobody else: the account is found by
the application's own user provider, holds `access_admin` where the sign-in asks for it, and has a password. Somebody
the application suspends or deletes, or who may not enter the admin, is told what everybody is told, and gets no mail.
An account that `admin_users()` leaves out can sign in, so it gets a link too, though nobody can change it on the Users
screen and it can't change itself on its Profile. An application that wants its accounts to keep out of this turns the
page off, or leaves them out where its provider finds people.

**What the link does.**

- It works for 24 hours and once. It stops working when the person's password or address is changed, by whatever way,
  and when they may no longer enter the admin. Several links to one person work beside each other until one is used.
- Opening it changes nothing, so a mail service that opens links to look at them uses none up.
- Its secret stands behind the `#` of the address. A browser sends that part to no server, so it is in no log of a
  server or a proxy and in no `Referer`. The page's script takes it out of the address at once and sends it in the body
  of a request. The page needs JavaScript for that, and says so.
- A mail service that counts clicks sends people through an address of its own. That works while the service keeps the
  whole address, the part behind the `#` included, and also when it hangs something of its own on either end. One that
  drops that part leads to a page that says to copy the address from the mail, which has it written out.
- Nothing that opens an account is stored: the link is signed with `APP_KEY` over the account as it is. A link made
  under an earlier key works while that key is in `APP_PREVIOUS_KEYS`.

**After it** every session of the person ends, and every browser that remembered the sign-in or skipped the step after
the password. They are told by a mail, without a link that opens anything. The log has a line with their id, and the
framework's `PasswordReset<User>` event is dispatched. Somebody else who is signed in in that browser stays so.

**What an honest person meets at each limit.**

| Limit | Kept in | What it is for | Who meets it |
| --- | --- | --- | --- |
| After a link to one person the next one waits 1 minute, then 5, 30, 2 hours, 12 hours, and 20 hours from then on | the admin's table | A stranger who knows an address can't fill the mailbox: six mails in the first day, then about one a day | Somebody who asks again meanwhile. The page tells them to use the link they have: no wait is as long as a link works. While the mail is broken they have none, so after a mail that failed no wait is longer than two hours, and the page names an administrator of the site as the other way. A new password or address starts the count again, and so does a week without a link |
| 20 asks at once for one visitor, then one every 3 minutes | the cache | One visitor can't ask for everybody | An office behind one address in which twenty people forgot their passwords at once. The page says to wait a few minutes. An IPv6 line is one visitor, as at sign-in. A visitor with a private address is a proxy nobody named (`trust_proxies`), and isn't counted; the log says so once |
| 5 links at once that managers have sent to one person, then one every 12 minutes | the cache | Nobody fills a mailbox by accident | The manager, who is told, and can set a password instead |
| 1,000 asks that wait to be looked at, in one copy of the application | its memory | A flood can't use up the memory | Everybody, for as long as the flood is that large: "Try again in a minute" |

There is no limit on all visitors together, which any one of them could use up. Looking an ask up has 10 seconds, with what
your own provider asks as it finds somebody, and noting that it was asked, in the admin's table or in the cache, has 5 more.
One that takes longer, because something doesn't answer, is given up with an error in the log. What your provider writes
meanwhile is kept, in no transaction of the admin's.

**How the mails go.** The one with the link goes at once, beside the answer to the request, and needs no queue worker: a
queue would keep one that failed. One that the mail service refuses is in the log with the person's id, without the
link or the address. It counts like one that went, since an error doesn't say that nothing arrived: a mail service can
deliver a mail and lose its answer. Only the wait after it stays short, two hours at most, so whoever has no link gets
one soon after the mail was mended. A mail service that fails each time it has delivered thus brings somebody twelve
mails a day at most, instead of one. Meanwhile a manager can have a link sent, whom that count doesn't hold, or set a
password. The mail that says it is done holds no secret and goes through the application's queue.

**A manager has a link sent** with "Send password reset": under a row of the Users screen, for the ticked rows, and
beside the button that saves a user. It asks for what setting the person's password asks for, `edit_users` and managing
users, again right before the mail goes. The mail and the link are the same. The manager never sees the link. Somebody
who can't sign in gets none, and one's own password is set on one's Profile.

**Without a mail, from the server.** On a site that sends no email, with one administrator, nobody is left to do either.
Whoever may run the application's commands sets a new password there:

```sh
cargo run -- admin:new-password ada@example.com
```

On a terminal it says whose password it will be, with their id, asks for it twice and draws a mark for each character.
Where there is no terminal, a container's one-off run say, it reads `ADMIN_NEW_PASSWORD` from the environment, character
for character, as `admin:first-admin` reads its own; a `.env` file has rules of its own there too. On a terminal that
setting isn't read, so one that was left behind becomes nobody's password. Take it out once the run is done. The command
makes no password up, takes none on its command line, and prints and logs none. It is held to the rule of the Users screen.

- **It does what a new password on the Users screen does.** Every session of theirs ends, every browser that remembered the
  sign-in or skipped the step after the password is asked again, and a link that was mailed to them no longer works. They
  aren't mailed. The log has a line with their id.
- **A step after the password stays,** and so does Laravel's own two-factor sign-in: they still have to type their code. The
  command says so, and names the command that takes the step away from them, where the package has one.
- **Whom it means.** What they sign in with is found as it is stored, in whatever capitals of the plain letters. An id
  from the users table does as well. Where nobody has it, or more than one user, nothing is changed; the ids are named
  then, and `--id 7` says who is meant. The same goes for an address that the database only reads as the same, with an
  accent or a space more, and for digits that are one user's id and what another signs in with, a telephone number say.
  Whom `admin_users()` leaves out of the Users screen gets one too, since they sign in as well.
- **Whoever has no role that lets them in** has the new password and still can't open the admin. The command says that, and
  how to give them one.

It ends with 0 when the password is set, and with 1 when nothing was changed. "The database didn't say whether the new
password was kept" is a 1 as well: run it again, it does no harm to set it twice.

**Another page, or none.** `ADMIN_LOST_PASSWORD=false` takes the link, the pages and the managers' action away: none of
the addresses answers. A path of the application's own (`/forgot-password`) or an `https://` address puts that page
behind the link instead. Where `ADMIN_LOGIN` names a sign-in page of the application's own, the admin's pages are off
unless the setting is `true`: they are then at `{admin}/login/lost-password`, for the application to link to. In code:

```rust
.with_config(|config, _| {
    config.section_mut::<otwdesign_admin::AdminConfig>().lost_password = Some("/forgot-password".into());
})
```

**The mails** are the views `admin::mail.password-link` and `admin::mail.password-changed`, inside the framework's mail
layout. They carry the admin's name (`ADMIN_NAME`), and an application changes them as any view of a package's, with a
file of its own at `resources/views/vendor/admin/mail/password-link.html`. The one with the link is marked
`mail::Private`.

**What is different from the framework's `Passwords` and from WordPress.** The framework's link works for an hour, has its
token in the path, where a server's log has it, and is kept in the cache, so emptying the cache or a cache of each
copy's own loses it. It mails whomever its provider finds, asked or not whether they may enter the admin. WordPress says
whether an address has an account, sends as often as it is asked, puts the key in the address and moves it to a cookie,
and takes a user name as well. Its link works for a day too.

## Upgrading from 0.3

- **Change the lines of the admin's packages in your `Cargo.toml` together with the admin's own:** each is made for one version of
  the admin. Content, with its posts and pages, is at 0.4, and Media, Two-step sign-in and Mail are at 0.3.
- **A build that stops at `packages!`** names a file there that isn't the application's `Cargo.lock`. The Packages screen was
  empty for it until now. Name the application's own: `packages!()` is the one beside its `Cargo.toml`,
  `packages!("../Cargo.lock")` a workspace's, one folder up. Whoever sees packages on that screen has nothing to do.
- **A `Column` written out field by field** (`Column { key, label, .. }` with every field named) no longer compiles, since it
  has two more: `highest_first` and `opens_sorted`. `Column::new("title", "Title").sortable()` is as it was, and the two are
  `false` in it.

## Upgrading from 0.2

- **A line that holds one of Spatie's crates to one version, with `=`, is changed together with the admin's own line:**
  `spatie-laravel-permission` is at 0.1.9 now. Cargo finds no version that fits both otherwise. A line without `=`, as under
  "Installing", can stay as it is.
- **The users are on the application's own database connection.** 0.2 also ran with a user model that names another one, and
  did only a part there of what it promises. Now every address of the admin's answers `503` on such an application, and the log
  says why at every start. The rest of the site goes on, and `migrate` runs. There is no switch that accepts it. An application
  whose user model names no connection, or the application's own by its name, has nothing to do. Another does this before the
  new version answers:
  - Where both connections lead to the same database, take `connection = ".."` off the user model. No row is moved.
  - Where the users' table is in another database, move it into the application's own, with each row's key as it is: roles,
    sessions and links name people by it.
    1. Look whether the application's own database has a table of that name already. With rows in it, stop here: those are other
       people, and each of them would hold the roles of whoever has the same number in the other table. An empty one is fine.
    2. With the site stopped, copy the table: `pg_dump --no-owner --table=users <theirs> | psql <own>` on PostgreSQL,
       `mysqldump --no-tablespaces <theirs> users | mysql <own>` on MySQL, `mariadb-dump <theirs> users | mariadb <own>` on
       MariaDB. Sign in to `<own>` as the user the application signs in as: on PostgreSQL the table is whoever's that makes
       it, and with another's every sign-in is answered `500`. Each command brings the unique index on the address along, and
       the number that the next user gets. Where the empty table was, PostgreSQL says a few times that something exists, and
       fills it.
    3. Count the rows on both sides (`select count(*) from users`). It has to be the same number: `psql` ends as if all went
       well, whatever it said on the way.
    4. Take `connection = ".."` off the model. Everybody signs in with the password they have.

  Look at Users after it: a change that failed on 0.2 can have left somebody there without a role.
- **A new password is hashed before its change begins, and not in it.** A change holds what others wait for and has five
  seconds, and a hash took a good part of them. `admin_user!` does it with nothing to write. An `AdminUser` written by hand
  goes on as it did, and does the same once it says `const HASHES_FIRST: bool = true;` and stores what
  `new.password_hash().await?` and `changes.password_hash().await?` give, as "Installing" shows. A form that is refused
  still costs no hash: where something may stand against it, the change finds that out first, lets go of what it holds, and
  begins anew once the hash is made.
- **For packages, on PostgreSQL:** a change made with `access.made_held_within`, `access.manage` or `act.change` still holds the
  account against every other change of it and against its deletion, but no longer keeps a row that only refers to the account
  from being added beside it. One that counts such rows, to allow no more than so many, holds a row of its own for that.
  A package that asks `person.is_there()` only because it writes a row about somebody asks `person.stays_there()` instead:
  no new password or role waits for that. `is_there()` itself is as it was.
- **For packages: a change that another one was in the way of can be made again by itself.** `tried_within`,
  `access.tried_within` and `access.tried_held_within` do it for whoever made that loop on their own, and `Unmade::of(&error)`
  says why a change came to nothing. See "A change that another one was in the way of can be made again by itself". `made_within` and its kin are as they were.
- **A change that ran into a limit leaves the page as it stands**, with all that was typed, ticked and chosen, and a line at the
  bottom of the window says what became of it. Until now the page of an error took its place. Nothing is to be done for it. The
  status is the same, and a program that asks for JSON is told more in the answer's body. See the table under that name. So it is
  with a bulk action that answers `403`: the list stays, and says that this person isn't allowed to do it.
- **A form with unsaved words in it asks before it is left**, as WordPress's does: at a link, at a step back, and at a reload or a
  closed tab. Nothing is to be done for it. See "Leaving a form with something typed in it".
- **For packages: an address that somebody typed can be asked by the admin's own rules.** `otwdesign_admin::outside` reads a
  webhook's or a feed's address, and gives a client that connects to nothing inside the site's network. See "Asking an address
  that somebody typed".
- **Whoever saves second at the same record keeps what they typed.** The save is refused as before, but the form isn't emptied of
  it any more. Nothing is to be done for it. A test that goes by the old sentence ("was changed after this form was opened") finds
  "Somebody else saved this user after you opened it, so yours isn't saved yet." in its place. See "Two people at one record".
- **Whoever is signed out while a form is open keeps what they typed.** The page used to be replaced by the sign-in page when they
  pressed "Update". It stays now and says what comes first, and so it is where a code is needed. Nothing is to be done for it. A
  test of an application's own that sends a change as the admin's page does, with `X-Inertia` and the script's own
  `X-Inertia-Version`, gets a `401` in the place of the way to the sign-in page. See "Signed out while a form is open".
- **A resource can say what the page says after a save, and have whoever added a record go on in its form**: `say_saved` and
  `opens_added`, "After a save". One that does neither goes on as it did.
- **A published record whose date is moved ahead says `Schedule` on its button**, and one that waits for its date `Publish` where that is moved into the past,
  where the form has a `post_status`. Both said `Update`.
- **The site has a time zone**, `ADMIN_TIMEZONE`, which is UTC unless it is set, and packages read it with `time_zone()`: "The
  site's time zone". "Draft saved at .." said the time of the person's own computer, in 24 hours. It says the site's now, as `2:41 pm`, or that
  of the form's own dates where a package names one with `Field::in_zone`. A site whose packages have a zone of their own set
  goes on by those, and can set the one in their place.
- **Fewer promises in the admin's words.** "Send password reset" says that the site is sending a link, where it said that one is on
  its way, and a user who is left without a way in to the admin is named so to whoever saved them. A user's form shows
  "Capabilities given directly" only where there are any. A test that goes by those words finds the new ones. A user's form that was
  open while the site was updated is refused once, as if somebody else had saved that user: open it again, and save it there.
- **A step after the password can say that a code it accepted counts no more**: `mark_stands`, see "When a code counts no more".
  A step without it goes on as it did, with nothing to write. Once a step has it, whoever is signed in by a code is asked for
  one once more, before the next change they make or at a page within a quarter of an hour.
- **A new password can be set from the server**: `admin:new-password ada@example.com`, for a site that sends no email. See "A
  lost password". A package's step after the password can name the command that takes it away: `reset_command`.
- **An application whose library is a list without a grid no longer starts.** `app.admin().library("files")`, where the
  resource `files` doesn't say `fn grid(&self) -> bool { true }`, was taken for no library, with no word of it: no "Add Media",
  no field for a file. The error names the list. Say yes to `grid` there, and give its rows an `Attachment`, or take the line out.
- **A `match` on `FieldKind` needs a `_ =>`.** There is a kind more, `Number`, and later versions may have others. So the enum
  is `#[non_exhaustive]` now: the compiler asks for that arm once, and a later kind stops no package that has it. Only code
  that goes through the kinds of a field with a `match` of its own has something to write.
- **A page of the site can show the library's files**, whichever library there is: `Library::for_visitors(&ids)`, "A file of the
  library, on a page for visitors". A package that is the library says which of its files are for everybody, in
  `Resource::for_visitors`. One that says nothing goes on as it did, and visitors get none of its files this way.
- **A box on another package's form can hold a picture or a file of the library**: "A picture or a file in a box". A package
  that is the library may answer for several files at once, in `Resource::attachments`. One that doesn't is asked for each, as
  before.
- **A row that is `locked` can't be ticked any more**, and neither can one that all of the list's actions are left off with
  `without`: "Select all" chose other people's records too, and then the whole selection was refused. A package whose locked rows
  can be acted on, such as those of a Trash, says `Row::without_edit()` for them in place of `locked()`: they have no "Edit",
  keep their box, and are offered the actions under a row as well.
- **There are tools for the tests of a package**, behind the feature `testing`: "Testing a package". Nothing changes for one
  that has its own.
- **"Delete" on the Users screen leads to a page** that asks once more, where the browser asked before, and there what is
  somebody's can be given to somebody else. A package that keeps such things says so: "What somebody has, when they are deleted".
  With none that does, the page names them and has the button. A script that sends the action itself deletes as before.

## Upgrading from 0.1

What changes for an application that ran 0.1.0 or 0.1.1. Everything else works as it did, and a resource of its own that
says nothing of a history or of the site is as it was. The first nine points are new to an application on 0.1.1, which has
done the rest.

- **A site on MariaDB before 10.6 moves its server first.** The framework asks for 10.6 now: its `upsert` fails on an
  earlier one, and with it the framework's sessions and cache in the database and the admin's links to a new password.
  The version the site runs works on 10.6 too, so move the server before the application.
- **The admin has a table of its own, and "Lost your password?" on its sign-in page.** Run `cargo run -- migrate` with the deploy, before the new version answers: without the table no link is sent, a manager can't set a user's password, and a step after the password that asks where the password came from lets nobody in. Set `APP_URL` to the address people reach the site at. An application that has a page for lost passwords already names it in `ADMIN_LOST_PASSWORD`, and one that wants none sets that to `false`; one with `ADMIN_LOGIN` set has none until it asks for it.
- **The admin's changes run at read committed on PostgreSQL, whatever level the database is set to.** 0.1.1 made them at the
  database's own. (It is so on the application's default connection. What is asked and written on another runs at that one's own
  level.) It matters only where that is `repeatable read` or `serializable`, and to what the application does within such a
  change, as a listener does when somebody is changed or deleted: what may be there once only takes a unique index, or a row that each
  change locks first, as at the level each server comes with.
- **A request that adds a record and asks for JSON is answered in JSON.** `POST {admin}/{resource}` with
  `Accept: application/json` was answered with a redirect, as the form is, whatever became of it. Now it is `201` with
  the new record's id, or `422` with what is wrong ("From a script", under "Add and edit screens"). It matters to an
  application whose own script adds records there and reads the redirect. A form is answered as before.
- **The application is on `laravel-rust` 0.7.** Its own `laravel-rust` line says `0.7`, and Spatie's crates are moved to it with the step under "Installing", with `0.4.0` in the place of `0.5.0`. The framework's upgrade guide says what else changes: 0.1 was built on 0.4, so read its parts for 0.5, 0.6 and 0.7, the oldest first. Three things of 0.6 reach the sign-in. Whoever turned on Laravel's own two-factor sign-in, which is new there, is asked for its code at the admin's own sign-in page too ("Where people sign in"). The application's own sign-in counts the tries at a password now, five a minute, and the admin goes on counting its own: the one count takes nothing from the other. And the framework's personal access tokens open nothing of the admin. Two things of 0.5 reach every page: a request that comes after more than a second of quiet asks its database connection whether it is still there, one round trip more, and a statement outside a transaction whose connection is lost is sent once more on a new one. The admin's own changes are made in transactions, which are not: one whose connection is lost is answered with an error, as before. What can count twice is a try at a password, whose count is such a statement: one of the five is then gone.
- **On IPv6 a client is its `/64` network.** The tries at a password, and the lines the log keeps of refused sign-ins,
  are counted for the whole of it, as with Laravel's own sign-in from 0.5 on: everybody behind such a line has five
  tries in all. On IPv4 nothing changes.
- **A page of the application's own under the admin that takes a file is made with `takes_files`.** `otwdesign_admin::takes_files(route.post("/reports/import", import), 5, "import_reports")` names the largest form in megabytes and the capability that is asked before the form is read (see "Adding to the menu"). Everywhere else under the admin's path a form with a file in it is answered `415` from its headers. A route that names only a limit (`LimitUploads`), as it did for 0.1.1, takes none now.
- **On `SESSION_DRIVER=file` the admin answers `503` too.** The rest of the site goes on as it was, and the log names the setting at every start. The framework can write a session's file again at the end of a page that was on its way, so the admin can't promise there that signing out ends a session. Before the update, set `SESSION_DRIVER` to `redis`, or to `database`. For `database`, add a migration of one line if the application has no table `sessions` yet (`laravel::session::table!();`, in a file such as `database/migrations/2027_01_01_000000_create_sessions_table.rs`), and run `cargo run -- migrate` before the start with the new setting: without the table every page of the site fails. Everybody signs in once more, and nothing else is touched. There is no switch that accepts files.
- **A change with a body over 64 kB from someone who is not signed in is refused before its body is read.** A form is
  answered `413`. An open page of the admin's and a request that asks for JSON are answered `401`, as with a short body. 0.1.1 answered `413` to both, and
  0.1.0 read the body and sent them to sign in. It matters to someone whose session ended while they wrote a long text,
  whose save is refused by its length, and to a script that goes by the status.
- **A formatted-text field takes 16,000 characters unless it says more.** `Field::rich_text` took 200,000 in 0.1.0. A field that needs more says `.max(..)`, for a column that holds that many characters at four bytes each (a `MEDIUMTEXT` on MySQL and MariaDB, not a `TEXT`): on those servers outside strict mode a formatted text cut by its column can end in someone's script on the page. A text already stored that is longer than its field now takes still opens, and is saved as it is while it is sent back unchanged; changed, it may be as long as the stored one and no longer, in characters and in bytes, so it can be shortened a part at a time, and a text that grows is told the limit.
- **The user model's key is an integer, or the application doesn't compile.** `AdminUser` now asks for it (`IntegerKey`: `i16`, `i32`, `i64`, `u16`, `u32`, `u64`). 0.1.0 compiled with a text key and then read `07` as user 7.
- **The first administrator is made with `admin:first-admin`.** It takes the place of `permission:assign-role administrator 1` in the install steps, which needed a user nothing had made. It asks for a name, an address and a password, or reads `ADMIN_FIRST_NAME`, `ADMIN_FIRST_EMAIL` and `ADMIN_FIRST_PASSWORD`. A site that has an administrator needs nothing. It makes nobody under an address the users table already reads as someone's: in other capitals, padded by a `char` or `binary` column, or told apart only by what the column's own comparison ignores (a space after it, an accent).
- **A lookup field (`Field::lookup`, new) needs `Resource::allows_choice`.** The admin asks it before `create` and `update` whether the value sent is a choice of that person's, and the answer is no until the resource gives one. Nothing written for 0.1.0 has a lookup, so nothing written for 0.1.0 changes.
- **A switch that is set to nothing is read as its closed side.** `ADMIN_UNFILTERED_HTML=` (or `null`) now filters everyone's HTML and says so at start; in 0.1.0 it left the default, unfiltered, in place.
- **On a cache store that keeps nothing the admin answers `503`, whatever the store's settings call it.** The first request to the admin after a start asks the store itself, with a value it has to give back: three cache operations, once, where it keeps. With a driver of the application's own that keeps nothing, under any name, every address of the admin answers `503` and the log says why once a minute; so it does while the store answers with an error or gives no answer in five seconds, and the admin is served from the moment the store keeps, with no new start. A question the store has not answered after thirty seconds is given up, and the next request asks again. 0.1.0 counted nothing there and said nothing.
- **A cache store whose settings name a driver of the application's own gets one warning in the log.** The admin can't tell whether every copy of the application shares such a store, and says by the store's name what it means if they don't: each copy gives a client its own five tries a minute. A store every copy shares needs nothing done. A driver registered under one of the framework's own names (`database`, `redis`) gets no such line: the settings don't show it.
- **A refused sign-in at an address no account has leaves a line only while its client is within ten refused sign-ins at once (one more every six seconds), and one line a minute says there were more.** 0.1.0 wrote a line for every wrong password it looked at, however many addresses a client typed. A refused sign-in that names an account is always written, as in 0.1.0: the count of tries bounds those. The refusals, the count of tries and the `LoginFailed` event are as they were.
- **The log says once, as a warning, that the admin's own sign-in page is on.** It signs a person in to the whole site on a password alone, unless they turned on Laravel's own two-factor sign-in. An application whose own sign-in asks more than a password sets `ADMIN_LOGIN` to that page.
- **On cookie sessions the application starts, and the admin answers `503`.** 0.1.0 refused to start, console commands included. `SESSION_DRIVER` is to be `database` or `redis` for the admin to work, and with `CACHE_STORE=discard` the admin is switched off in the same way.
- **`ADMIN_PATH` may not begin with a segment the framework serves.** `vendor`, `_workflow`, `_laravel`, `_inertia`, `broadcasting`, `storage`: the application doesn't start under one.
- **Signing out is answered in front of the middleware an application gives the admin.** In 0.1.0 `POST {admin}/logout` passed through it like every other admin route, so someone it refused could not sign out there.
- **An address of the admin with a slash after it is not served.** `/admin/users/` was `/admin/users` to 0.1.0, the sign-in form included. Now a page asked for that way is sent to the address without the slash, and a form or any other change the admin serves at the address is answered `404` when it is sent there. Two answers stay the framework's own at such an address, as they are at the address without the slash, because it makes them before anything of the admin's runs: `405` for a method the address isn't served by (`DELETE /admin/users/`), and `200` with the list of methods for `OPTIONS`.
- **A disabled field has no entry in the values a resource is handed.** In 0.1.0 it arrived empty under its own key, and a resource that wrote back what it was handed emptied what it stored. Read with `values.get(..)`: `values["key"]` of a disabled field now panics.
- **A list item or a table part typed without its list or table is stored as its text.** For someone whose HTML is filtered, `<li>one</li><li>two</li>` with no `<ul>` round it is stored as `onetwo`; 0.1.0 kept the items, which let a text add items to a page's own list.
- **A formatted text is read back where it is written, or it is not saved.** One rule, for everyone, on every database: a resource without the call takes no formatted text from anyone. After each statement that writes a formatted text, inside its transaction, the resource calls `stored_as_written(tx, table, column, key, id, text)` for each one the statement names, ends the transaction with `Invalid::not_as_written(key, label).into()` when the answer is no, and answers yes in `Resource::checks_what_it_stored`. Until it does, a formatted text goes back to the form with "… can't be saved as formatted text on this screen yet …", whoever sent it, and a line in the log names the call. The check is one statement of the resource's own on MySQL, MariaDB and PostgreSQL, on a save that writes a formatted text and on no other: an update leaves out a text the row holds already. The admin itself runs none. Where a row doesn't hold what was written, the log says which column, once a minute. A database can store less of a text than it was sent, or other characters, and a formatted text is safe to show only as it was written: an Editor's change to a text holds what a Contributor wrote in it. Nothing changes in how a text is stored, searched or counted.
- **Look once for formatted texts that were stored cut.** Under 0.1.0, on MySQL or MariaDB outside strict mode, a formatted text that didn't fit its column was stored cut, and it is still there: what a page prints after it can be read into its open end. `otwdesign_admin::ends_inside_a_tag(html)` says of a stored text that it may end unfinished (inside a tag, a comment, or the content of a style, a script or the like): go through your own tables' formatted texts with it once, look at what it names, and finish or take out what stands at the very end. The Content package has a command for its own entries. No save changes such a text by itself.
- **A formatted text that ends unfinished is refused where it is typed, whoever saves.** 0.1.0 stored it as it was from someone who writes any HTML, or as no text at all where the open piece came first; from anyone else the filter left out the open piece, and with it everything after a forgotten quote, and the form said it was saved. Now it goes back to the form with everything that was typed: "… was not saved: the HTML that begins with “…” is never finished. Find it on the Text tab, finish it or take it out, and save again." A stored text sent back unchanged is never refused, and a text with an SVG picture, a formula, a select, a template or a frameset in it is taken as it is typed.
- **A user who holds several roles keeps them when the form's role is left as it was.** The Users form shows the first role and says the others beside it ("This user also holds: …"); saved untouched, it took the others away before. Another role chosen is still the one role the user is left with.
- **A select keeps a value its record holds that is no option any more.** Sent back as stored, it is saved untouched and its box shows it as itself; 0.1.0 showed the first option in its place and refused the save. Another value is held to the options, as before. A resource that must not keep such a value answers for it in `update`.
- **A stored text longer than its field takes can be made shorter.** Changed, it may be as long as the record's own and no longer, in characters and in bytes; it could only be sent back whole before. A change that is refused says so: "… is already longer than the … characters this field takes. It can be saved shorter than it is now, in characters and in bytes, and not longer …". A new record takes the field's limit.
- **`&#133;` and the other numbered references from 128 to 159, and the ogham space mark (U+1680), are text.** A formatted text made only of those was stored as no text; a browser draws each of them, so it is stored and fills a required field.
- **A user's id is read in its own spelling.** `/admin/users/07/edit` and a bulk action's `07` or `+7` named user 7 to 0.1.0's looser reading; they name nobody now. A value with white space round it is still that value: the framework takes the white space off before the admin reads it.
- **`confirm::required` is for a route of the admin's.** On a page added with `routes` it works as it did. Called on a route outside the admin, where 0.1.0 read the session alone and let a password typed lately count, it now sends the person to the confirmation every time.
- **The id a user is signed in under is their key.** A user model whose `#[auth(id)]` is another column than its key, holding another number, worked in 0.1.0 until one user's id was another user's key, and then the admin read the wrong person's row. Such a user is now let in nowhere, and `admin:first-admin` makes none.
- **A change by a guard of the application's own is held to 64 kB.** Where the middleware an application gives the admin signs requests in by a key or a token, a change with a longer body is answered `413`, as a guest's is; 0.1.0 read it. With a session it is taken as before.

## Roles and capabilities

`admin:install` creates WordPress's five roles: `administrator`, `editor`, `author`, `contributor` and `subscriber`.
The Administrator role holds every capability registered with the admin; the other four start with `access_admin`
only, as WordPress gives every role `read`, and the Editor role with `unfiltered_html` besides, as in WordPress. A new user starts as a subscriber unless another role is chosen. A user
with no role can't enter.

| Capability | Lets a person |
| --- | --- |
| `access_admin` | enter the admin |
| `list_users` | see the Users screen |
| `create_users` | add users |
| `edit_users` | edit users' names, email addresses and passwords |
| `delete_users` | delete users |
| `promote_users` | change users' roles |
| `manage_roles` | add, edit and delete roles |
| `list_packages` | see the Packages screen |
| `unfiltered_html` | save any HTML into a formatted text, scripts included (Administrator and Editor) |

Managing users and roles takes more than one capability. Adding, editing and deleting users, changing a user's
role, and adding, editing and deleting roles are open only to a **manager**: someone who holds everything the
Administrator role holds. `create_users`, `edit_users`, `delete_users`, `promote_users` and `manage_roles` are each
needed, and none of them is enough alone. `list_users` alone still shows the list.

Whoever can set a password or give a role can become anyone, so the admin doesn't try to work out who is "below"
whom from a list of grants: an application has other ways of giving power (a `before` callback, a role's name,
another guard) that such a list doesn't show. Give the Administrator role, or a role that holds all it holds, only
to people who may do anything to any user.

- Nobody changes their own role, deletes their own account or removes their own direct grants.
- Someone who can manage always remains. Whoever changes another user is still a manager afterwards, so two
  changes are the ones that could leave nobody. The last holder of the Administrator role who can manage can't be
  deleted or given another role: that role is the one that holds every capability a later install adds. Each
  holder is asked of Spatie, so one that the application's own rules turn away doesn't count. And a capability
  can't be taken from a role when that would leave the person saving unable to manage with no administrator
  left; the whole save is taken back.
- A form saves the record as the form shows it. One opened before someone else changed the same user or role
  saves nothing: the person is told, and goes on in a form of things as they are now, with the changes of their own in it (see
  "Two people at one record"). Without this, a role or a
  capability that one manager took away would come back with the next save of another's open form. The admin's
  page says with every save what its form showed. A save that doesn't say, from a script or from a page loaded
  before this was added, is taken as it is.
- The forms of both screens, and every change they make, ask for your password again when you haven't typed it in
  the last fifteen minutes (signing in at the admin counts). An open session alone reads; it changes no user and
  no role. The typed password is kept for the account that typed it, with the password it had then: an account
  that the application signs in to the same session afterwards, by a link or another service and with no sign-out
  between, has typed nothing and is asked for its own. A password typed there is a try at the account's password like one typed at the sign-in page, and is
  counted with those: five a minute for an account from one client, each counted before it is looked at, so tries
  sent together are five looked at and not more. Nobody is signed out for wrong ones. The other side of one count:
  once a client's five tries at an account are used, by anyone at that client's address (on IPv6 in its `/64`), the
  account's owner at the same one is refused there for the rest of the minute, with the right password too, as at the sign-in
  page. And whoever holds a session of an account has these five a minute at its password. Where the admin's own
  sign-in page is in use that is what the sign-in page gives everyone. With a sign-in page of the application's own
  (`ADMIN_LOGIN`) it is a way to try passwords that the application's sign-in doesn't see or count: such an
  application switches the confirmation off (`ADMIN_CONFIRM_PASSWORD=false`) and asks in its own middleware.
  `ADMIN_CONFIRM_PASSWORD=false` switches all of this off, for an application whose users sign in without a
  password.
- A new user holds the role chosen for them and nothing else, in any guard.
- A new or changed address is plain ASCII and stored in lowercase. One the application stored otherwise stays as it
  is until someone changes it. On PostgreSQL and SQLite two addresses that differ in capitals are two addresses,
  as they are to Laravel; a unique index on the lowercase address is the application's to add.
- Capabilities given to a user directly in Spatie, apart from their role, show in the list and on the user's form,
  where a tick box removes them. Changing a role leaves them in place. The list, the form and the tick box are
  about the guard the admin uses; what a user holds in another guard is the application's.
- A role's name is lowercase letters, digits, `-` and `_`, starting with a letter.
- The Administrator role can't be changed, the built-in roles can't be renamed or deleted, and a role that someone
  still has can't be deleted.
- Each of these changes reads who is asking, and whom or what it changes, again inside its transaction, behind one
  lock that all of them take.

A change takes effect on the user's next request: the admin reads a user's grants from Spatie's tables on every
request and keeps nothing between requests.

The admin answers as Spatie's `can` does, so a `before` callback on Spatie's registrar (an application's
super-user) and wildcard permissions decide in the admin as they do elsewhere. Teams are not supported yet: the
admin uses Spatie's default guard and its `Role` model.

Outside the admin's own routes, `Access::for_user(&user)` gives the same answers, for example to show a link to the
admin only to those who may enter:

```rust
use otwdesign_admin::{Access, capability};

let enters = Access::for_user(&user).await?.can(capability::ACCESS_ADMIN).await?;
```

It says what the account may do. Whether this session has given the code a package asks for after the password (see "A
step after the password") is the admin's door's to know, so a page of the application's own that shows what the admin
holds, a file of its library included, shows it on the password alone.

### The Profile screen

`{admin}/profile`, under "Edit Profile" in the bar's menu, is where everyone who may enter the admin changes their
own name and password. Without it only a manager could, on the Users screen.

It is a second door to the same account, and asks what the Users screen asks of the same change: a password typed
in the last fifteen minutes, the same rules for a name and a password, and a form that still shows the account as
it is. It reads and changes the signed-in user's own account and nothing else: no role, no capability, no other
user. The form is drawn from the user the request already carries, so the page runs no query of its own.

A new password takes the current one, typed on the same form: this screen is everyone's, and a new password makes
whoever sets it the account's owner for good, so a session alone doesn't set one. A current password typed there
is a try at the account's password, counted with the sign-in page's and the confirmation's. It is compared with
the one stored and held to no other rule. A new password ends the sessions the old one opened, remembered
browsers included, and the person who set it stays signed in, as the account that save wrote. Someone whose
connection drops while their new password is being saved is signed out with everyone else, and signs in with the
new one.

A password reset is how a session is taken from someone who shouldn't hold it. A change that reaches an account
after its password was reset, on Profile or by a manager on Users and Roles, finds the account is no longer the
one it was let in as, and changes nothing. A manager's change first holds the manager's own row, then that of whoever
it is about, and keeps them while it is made, so a reset of the manager's own password comes before the change, which is
then refused, or after it. The rest is looked at once the change has those rows: it is refused when the role that let it
in was taken away while it waited, a person's own Profile save as well, and, with the sessions in the database, when the
session was signed out or ended by a manager. What a change waits for after that look isn't followed by another, so what
its sender lost in that time doesn't stop it: the role itself at Edit a role and at Delete roles, the role that is given
at Edit User and Add a user, what stands there already of the person's roles at Edit User and Delete users, a row of
another table by which your `admin_users` finds people (a join), a row that a settings screen of yours locks (three seconds
at the most), an address that something else is adding at that moment, whatever your own `admin_update` and `admin_delete`
write. No other change on the admin's own screens comes in between, since they go one after another. What does is a role that
the application's own code or a command takes away, and a session that ends, within the five seconds a change has. After
taking a role from somebody in that way, look at Users for what they changed in the last moment.

An application that keeps some accounts out of the users the admin changes (`admin_users`) keeps their Profile
from changing them too: the form is drawn, and a save says that nothing was saved. Such an account, when it
holds the Administrator role, is shown the Users and Roles screens and every change it sends there is refused
with a bare `403`: the admin acts only for the users it is given.

A name is for people to read. Two users may carry the same one, and a person may give themselves any: the address
beside it in the list is what says who someone is.

The email address is shown and can't be changed there. It is what the person signs in by, and what an application
may take as proof of who they are, so someone who may only enter the admin doesn't name a new one unproved. A
manager changes it on the Users screen.

### What a request costs

Every admin page runs two queries before its own: one for the signed-in user and one for everything they hold.
However many capabilities, roles, screens or packages there are, it stays two.

| Page | Queries |
| --- | --- |
| Dashboard, Packages, a person's own Profile, any screen that reads nothing | 2 |
| What stands in the Dashboard's boxes, where a package adds one: a request of its own behind the page | 2, and what the boxes ask |
| Roles, and a role's form | 4 |
| Users | 10, and on a server four more on PostgreSQL and six on MySQL and MariaDB: it is a look (`look_in_turn`) |
| A user's form | 9 |
| The page that asks before users are deleted | 5, and what the packages ask that say what is theirs; where there is something, a look for who may get it as well |

The page for a lost password and the one behind the link run none, and neither does the answer to somebody who asks for a
link: six run beside it, once the answer is on its way, for somebody who gets one. Opening a link runs three and setting
the password nine, and ten on a database server, which is asked first which connection the change has.

A step after the password that a package adds runs what it runs at a sign-in and at the code page, and nothing on
these; so do the sections a package adds, on Profile and on a user's form, and nowhere else. A step that says when a code
that was typed counts no more (`mark_stands`) has one statement asked for it at one page in a quarter of an hour, and only
for somebody who typed a code. While there is such a step, the admin looks once, beside the answer of a sign-in that is through, whether the password came by mail.

The numbers don't grow with the number of users or roles. `tests/queries.rs` holds each page to its number, so a
change that adds a query fails there.

Spatie's `get_all_permissions` takes six queries to name what a user holds. The admin asks the same of the same
tables in one, built from Spatie's own models and table names, and a test compares the two answers for users with
roles, with grants of their own, with another guard's grants and with none. With a `before` callback or wildcards,
names alone don't decide, so each capability a page asks about goes to Spatie's `can`: about six queries for each,
asked once in a request.

### How much of a thread's stack is yours

A thread of the server's has 2 MB of stack for a request, and a program that runs out of it ends with every request that is on
its way. The admin leaves your handler about half of it in a build without optimisation (`cargo run`), and five sixths in an
optimised one. Without optimisation a function keeps whatever it awaits on its stack, and so does each function that hands it
on. So a change that does a lot belongs in a box of its own, made by a function that is over before anybody waits
(`BoxFuture` is `futures_util::future::BoxFuture`):

```rust
fn moved(files: Vec<i64>, to: i64) -> BoxFuture<'static, laravel::Result<()>> {
    Box::pin(async move {
        // ..
    })
}
```

### A package's own capabilities

Register each capability, and name the roles that get it when `admin:install` first creates it (Administrator
always does). After that, the Roles screen decides.

```rust
use otwdesign_admin::RegistersAdmin;
use otwdesign_admin::capability::{AUTHOR, EDITOR};

app.admin().capability("edit_posts", "Edit posts").roles([EDITOR, AUTHOR]);
app.admin().capability("publish_posts", "Publish posts").roles([EDITOR]);
```

A resource names the capability each of its actions needs, and the admin checks it on every request before the
resource is asked for anything:

```rust
fn capability(&self, action: Action<'_>) -> &str {
    match action {
        Action::List | Action::Create | Action::Edit => "edit_posts",
        Action::Bulk("publish") => "publish_posts",
        Action::Bulk(_) => "delete_posts",
    }
}
```

The application doesn't start when a resource or a menu item names a capability that nobody registered. Anywhere
else, ask for the signed-in user's access, or ask Spatie directly: the answers are the same.

```rust
use otwdesign_admin::Access;

let may_publish = match Access::of(request) {
    Some(access) => access.can("publish_posts").await?,
    None => false,
};
```

## The Packages screen

`{admin}/packages` lists what the application is built from: the framework, the Laravel packages (the crates that
depend on `laravel-rust`) and the other crates it depends on directly, each with the version in use and where it
came from. It is a list only. A Rust application's packages are compiled in, so adding or removing one is an edit of
`Cargo.toml` and a build.

The list is read from the application's `Cargo.lock` while the application is built. Hand it over where the menu is
filled:

```rust
use otwdesign_admin::RegistersAdmin;

.with_services(|app| {
    app.admin().packages(otwdesign_admin::packages!());
})
```

In a workspace the lock file sits higher up: `packages!("../Cargo.lock")`. Another file, or a lock file that
doesn't name the application, stops the build with a sentence that says so. Without this line the screen is empty.
Laravel Rust 0.7 gives a package no way to read the application's list of service providers, so the screen shows
dependencies, not providers.

## Settings

| Variable | Default | What it sets |
| --- | --- | --- |
| `ADMIN_PATH` | `admin` | The path the admin lives under. Plain segments only, such as `site/panel`. |
| `ADMIN_NAME` | the brand's | The name shown in the admin. |
| `ADMIN_LOGO` | the brand's | A picture the site serves, such as `/images/logo.svg`, shown on the sign-in page in place of the name. |
| `ADMIN_ICON` | the brand's | The browser tab's icon: a picture the site serves, such as `/images/icon.png`. |
| `ADMIN_COLOR` | the brand's | The colour of buttons, links and the current menu item, as `#rrggbb`. In a `.env` file put it in quotes: `"#0a7d5c"`. |
| `ADMIN_FOOTER` | the brand's | The line at the foot of every screen, in place of "Thank you for creating with …". |
| `ADMIN_TIMEZONE` | `UTC` | The time zone the site's people live by, such as `Europe/Rome`: see "The site's time zone". |
| `ADMIN_LOGIN` | none | The application's own sign-in page, such as `/login`. The admin then has none of its own. |
| `ADMIN_LOST_PASSWORD` | the admin's page | Where "Lost your password?" leads: an own page, such as `/forgot-password` or `https://id.example.com/lost`; `false` for no link and no page; `true` for the admin's page beside an `ADMIN_LOGIN` (see "A lost password"). |
| `ADMIN_NETWORKS_INSIDE` | none | Networks that are the site's own though their addresses are in public space, such as `203.0.113.0/24, 2001:db8:1::/48`: no address that somebody typed is asked there (see "Asking an address that somebody typed"). An entry that can't be read stops the application from starting. |
| `ADMIN_COOKIE_SESSIONS` | `false` | Lets the admin run on cookie sessions, which signing out can't end. Without it the admin answers `503` on them. |
| `ADMIN_CONFIRM_PASSWORD` | `true` | Users and Roles ask for your password again after fifteen minutes. |
| `ADMIN_UNFILTERED_HTML` | `true` | Whoever holds `unfiltered_html` saves formatted text as they wrote it. `false` filters everyone's. |
| `ADMIN_UPLOADS_AT_ONCE` | `4` | How many uploads may be on their way at once in one copy, for everyone together: a whole number from 1 up (see "Files"). |

The last three are switches: `true`, `1`, `on` and `yes` switch one on, `false`, `0`, `off` and `no` switch it off,
and any other word stops the application from starting. A switch that is set to nothing (`ADMIN_UNFILTERED_HTML=`,
or a word the framework reads as no value, such as `null`) is not read as its default, as the framework's own
settings are: it is read as the side that asks more of people, which is `false` for `ADMIN_COOKIE_SESSIONS` and
`ADMIN_UNFILTERED_HTML` and `true` for `ADMIN_CONFIRM_PASSWORD`, and the start says so in the log. `ADMIN_LOST_PASSWORD`
set to nothing is `false` in the same way. A line that is
taken out gives the default. What an application sets in its own code, with `config.section_mut::<AdminConfig>()`
in `with_config`, comes after the environment and stands.

**The site's time zone.** `ADMIN_TIMEZONE` names it as the time zone database does, and a name that is none stops the
application at its start. The admin says "Draft saved at .." by it, and `otwdesign_admin::time_zone()` gives it to every
package, so that all screens of a site go by one clock. A package that has a setting of its own for it goes by that one where
it is set. Moments are stored as moments, so another zone changes how dates read and moves none.

The first segment of `ADMIN_PATH` can't be one the framework serves addresses of its own under: `vendor`,
`_workflow`, `_laravel`, `_inertia`, `broadcasting` or `storage`. The application doesn't start on one. The admin
can't see the application's own routes when it starts, so a path that nothing else in the application uses is the
application's to choose. Where the application serves an address of its own under the admin's path, the
framework's router decides: an address spelled out, such as `/panel/logo.svg` beside an admin at `panel`, is the
application's, and a route of a shape the admin serves by the same method stops the application from starting.

The brand is the folder `brand/` the crate was built with: see "Under another name". This crate's brand has a name,
"OTW Admin", a sign-in picture and a tab icon.

### Under another name

The admin can be shipped under any name, and nobody using it can tell whose it was. There are two layers.

**The brand the crate ships with** is the folder `brand/`:

```
brand/
  brand.json     {"name": "Gloo Desk", "color": "#0a7d5c", "footer": "Made by Gloo.", "logo": "logo.svg", "icon": "icon.png"}
  public/        the pictures brand.json names
```

Only the name is required. The frontend's build copies `brand/public/` into `dist/`, so the pictures are built into
the crate and served with the admin's own files, under `/vendor/admin/`. An application that installs the crate
sets nothing and gets that name, logo, tab icon, colour and footer line. A crate published under another name
ships another `brand/` folder; the code and the admin's script are the same. `./tools/brand-check.sh` builds the
crate with the brand in `tests/brands/gloo`, or in the folder it is given, and runs `tests/brand.rs`, which holds
for any brand: a site that sets nothing shows that brand, its pictures are served as the folder holds them, and
`dist/` holds no picture of another.

**A site's own look** goes on top. `ADMIN_NAME`, `ADMIN_LOGO`, `ADMIN_ICON`, `ADMIN_COLOR` and `ADMIN_FOOTER` each
replace the brand's value for one application:

- the logo and the icon are files the site itself serves, named by path. An address on another site stops the
  application from starting, so the content security policy stays as it is. Put them in `public/`, or serve them by a
  route without a session (`routing.routes`, not `routing.web`): a browser fetches them beside a page, and of two
  requests in one session the one that ends last writes back what it read at its start, without what the other one put
  there;
- the colour is `#` and six hexadecimal digits, and the footer is one line of text, shown as text;
- an application can also put a file of its own at `public/vendor/admin/<name>`, which takes the place of the
  brand's picture of that name: that is the framework's rule for a package's files.

None of it costs a query. The tab icon and the colour are in the document a browser loads once; the sign-in page is
told the logo and the pages inside are told the footer's line, each only when there is one.

Nothing else a person sees, a browser receives or a database keeps says whose the admin was:

- class names, element ids and browser storage keys are plain (`admin-editor`, `admin.menu`);
- so are the session keys, the settings and the console command (`admin.…`, `ADMIN_…`, `admin:install`);
- the installer's mark in Spatie's tables is the permission `admin_package_installed`.

The company is named in three places only: the crate's name, this README with the notices, and `brand/`. The
crate's macros refer to it as `$crate`, so an application may bring it in under a name of its own
(`desk = { package = "otwdesign-laravel-admin", … }`, then `desk::service_provider`). The Packages screen lists
what the application is built from by Cargo's names, with one difference: a crate whose name begins with this
publisher's mark is shown without it, `laravel-admin` for `otwdesign-laravel-admin`. Anyone can publish a crate
under that mark, so the screen says what the lock file names and vouches for nobody: two crates may stand there
under one name, each on a row of its own. `tests/white_label.rs` holds all of this.

A package that adds to the admin keeps the same rule: no company's name in a table, an index, a capability, a
class name or a storage key.

## Security

**Sessions.** Signing out has to end the session, so on `SESSION_DRIVER=cookie`, the framework's default, and on
`file` the admin is switched off: it answers `503` at every address it serves, with a line that says the admin is off, and
every start says why in the log: a request leaves no line there. A cookie
session lives in the browser alone, and a copy of the cookie keeps working until it expires or the password
changes. A session in a file comes back: the framework writes the file at the end of a request, whether or not
signing out took it away while the request was on its way. Use `database` or `redis`. `database` needs the framework's table
`sessions`, which a migration of one line makes: `laravel::session::table!();`. On `memory` signing out ends a session too, and each copy of the
application keeps its sessions for itself, gone when it starts again: the log says so, as a warning. A driver of
the application's own (any other name in `SESSION_DRIVER`) is one the admin can't judge: it takes it for a store
that forgets a session when it is told to, and the log says that it did. The application itself starts on the default, and the rest of it is
served: the framework's console commands, `key:generate` and `migrate` among them, have to run in a new
application before anyone has chosen a driver. `ADMIN_COOKIE_SESSIONS=true` runs the admin on cookie sessions all
the same. A copy of the cookie made before signing out then stays signed in, and for what is left of the fifteen
minutes it also counts as having typed the password that the Users and Roles screens ask for: until those run
out, whoever holds the copy can change users and roles without knowing the password. This browser itself can be
signed in again by what is still on its way when somebody signs out: a list that takes two seconds, a draft that is
being kept, a file. Each answer gives the browser the session it was asked with, and there the cookie is the
session. With the sessions in the database or in Redis it is only the name of one that is over, and brings nothing
back. Signing out ends the session it is done from;
a user's other sessions end when their password changes, and when their stored hash is made again
(see "Sign-in"). It also takes from every browser what it remembers of a sign-in of theirs, with a new token on the
account. A browser in which they are signed in goes on until its own session ends; a new password ends those too.

**Signing out goes the same way whatever state the application is in.** The session ends first, in the place it is kept in. Then
the account gets its new token, in a short change of its own. Then whoever signed out is answered. Where the form they sent is
still on its way, that answer alone waits for it, for a second at the most. Nobody is kept waiting by what
holds the account, such as an import of the application's in one long transaction: it is asked for during half a second. All of it
has ten seconds, and what it asked of the database by then ends there within a second or two more. It asks nothing of the cache, and
the site's listeners hear of it afterwards, so neither can be in its way. The account of somebody who never ticked "Remember Me" has
no token, and nothing is written on it. Whoever closes the page once the application has the request is signed out all the same, and
an application that is told to stop does it first. One that is killed at that moment has ended nothing for whoever it didn't answer.
(A form of the ordinary kind with its length in front, or one in parts, is read by the framework before anything else looks at it,
for up to a minute. The admin's own button sends one that is there at once.)

Eight things stay open, and it is as well to know them:

- **Another tab that is loading as somebody signs out can sign that browser back in through "Remember Me".** The cookie it sent
  along counts for every request that comes before the token is written: until two to three milliseconds after the session ended (six
  and eight at the longest of 150 sign-outs each, on PostgreSQL 17 and MySQL 8.4), and as long as something holds the account. Logging out
  once more ends that session. **A page that gives the session a new id does the same without "Remember Me"**, when it is on its way as
  somebody signs out: signing in once more, typing a code, setting a new password, and a page of the site's own that calls
  `session.regenerate()`. The framework stores the session under the new id once that page is through. **Whoever has a stolen copy
  of the session can open such a page of the site's own before the sign-out as well**: the session is then theirs under the new id,
  this browser is signed out at that moment, and signing out here doesn't end it. A new password ends it either way.
- **When the place the sessions are kept in doesn't answer at that moment, even briefly, a stolen copy of the session's cookie works
  until it expires.** This browser is told to forget the session, so that whoever sits down there next isn't signed in, unless a
  tab that was loading brings it back. A page says that it isn't sure that the session is over, and the log has a warning.
  Logging out once more, if the admin still opens, ends the session, and so does a new password.
- **While the site's own code holds the account, other browsers with "Remember Me" stay signed in, and a stolen copy of this
  browser's "Remember Me" cookie still works.** It is the same when the database doesn't say within five seconds whose session it
  was. The page says so, and the log has a warning. Signing in and out again in a few minutes takes from all of them what they
  remember. **One that opened the site meanwhile has a session of its own by then, which goes on: only a new password ends that.**
- **Somebody whose session ran out, and who is signed in by "Remember Me" alone, is signed in by the framework on the way out, and the
  site's own code hears of that first.** Where what listens to `LoggedIn` or `UserAuthenticated` takes longer than five seconds, signing
  out ends only that browser: other browsers with "Remember Me" stay signed in, and a stolen copy of its cookie still works. The page
  says so. After three seconds, everything had ended.
- **While something locks the whole table of the accounts, each sign-out of such a browser leaves a query waiting at the database until
  the lock goes**, on PostgreSQL and MySQL. Enough of them can use up the connections the database has for everybody. A sign-out with a
  session leaves none, but it has a connection of its own for up to five seconds: with thirty of them at the same moment and a pool of ten,
  everybody's pages waited for as long.
- **A form that was half sent when its sender signed out can still be finished, up to thirty seconds after the sign-out**, with other
  words than it began with. With the sessions in the database, the admin's own screens refuse it, and so does a page of your own
  that asks `Access::now` before it changes something ("Where your own code asks again", under "Files"). A change of users or
  roles that was asked about already and then waits for its row, because something else than the admin holds it, is still made
  when the row is free, up to five seconds after the sign-out.
- **An upload that is on its way when its sender signs out is still saved where the sessions are in Redis or in memory, up to five
  minutes after the sign-out.** With the sessions in the database it is refused.
- **A page of a package that doesn't ask again who is signed in can still finish a form that was half sent when somebody else removed
  its sender, gave them a new password or ended their session**, for up to thirty seconds. One that asks `Access::now` refuses it, as the
  admin's own screens for users, roles and settings do. Where the sessions are in Redis or in memory, nobody can ask whether one was
  ended: when somebody else ended it and did nothing more, a form that was half sent can still finish there for up to thirty seconds,
  on the admin's own screens too.

An application's own page that signs people out with the framework's `auth.logout()` is another matter: it waits for as long as the
account is held, with a connection in its hands, and the session is there until then. Have its button send the form to the admin's
address, `POST {admin}/logout`, which is there with `ADMIN_LOGIN` set too.

A listener hears the framework's `LoggedOut` when no browser remembers them any more, and `CurrentDeviceLoggedOut` when that isn't
sure. **It hears of it after whoever signed out was answered**, in the background: what it does neither undoes a sign-out nor keeps
anybody waiting. In each copy of the application one event is listened to at a time, so that a slow listener has one connection for
all of them. That is counted with those of the changes, so that the pages keep theirs, and it waits for one as they do. One that takes
longer than thirty seconds, or finds no connection for as long, is given up, with an error in the log. **What it asked of the
database then goes on there until it is through**, beside the connections of the pool, and the next one may leave another: up to
two a minute while something keeps the table that they write to. So have a listener make its change with `change_within(5, ..)`,
which ends at the database too. A change that is given up so isn't made, and an audit line is lost with it: the error in the log
is what is left of it. One event of a person's is on its way at a time, with up to thirty behind it, and those of a hundred
people. Whoever counts on a listener, such as one that writes an audit line, should know that it isn't told of every one: not of
an event that finds no place, nor of those that still wait when the application stops (`SERVER_SHUTDOWN_TIMEOUT`, twenty seconds
as it comes), and what it was at then isn't finished. Each of them is a warning in the log, "who listens wasn't told of a sign-in
event, or not to the end", with the event's name and the user's id. A process that is killed says nothing. The `PasswordReset` of
a link from a mail comes the same way.

The first "Remember Me" of an account isn't kept while something holds that, and whoever ticked it is signed in for the
session.

The framework starts a session for every visitor, so a
request without a cookie leaves a session row behind until it expires, on the admin's addresses as on the site's.

**The application's own rules.** The admin's routes sit outside the `web` group, so nothing the application adds
to `web` runs for them. Give the admin what every request to it must pass, such as a list of allowed addresses,
or a second factor of the application's own that is asked again inside the admin:

```rust
providers.add(otwdesign_admin::service_provider::<User>().middleware(RequireSecondFactor));
```

(A package that asks for a code does it as a step after the password, below, and needs no middleware.)

It runs on every admin route but one, the sign-in page included, once the session has started, and it guards the
admin's pages and nothing else. The one is signing out (`POST {admin}/logout`), which is answered in front of it:
whoever the rule turns away can still end the session it turns away. Signing out runs with none of what the
application gave the admin, a middleware that sets something up included: one that chooses a tenant's database,
or signs a request in by a guard of its own, has not run when the session is ended, and the framework's sign-out
works on the session's own user and the default connection. It is not a rule about who may sign in. The admin's own sign-in page opens the
session of the whole site once the password is right: a middleware that then refuses the account every admin
page does so in a session that is already open, and the application's own pages take that session. So an
application that has a sign-in of its own, a second factor other than Laravel's, or accounts that must not sign in sets
`ADMIN_LOGIN=/login`, its own page, which is outside the admin's path: the admin then has no sign-in page, and
no address of the admin opens a session. One thing in the admin still takes a password then: the page that asks
a signed-in person for theirs again (`{admin}/confirm`), which signs nobody in and counts its tries as the
sign-in page would, five a minute for an account from one client; see "Roles and capabilities" for switching it
off.

A limit given the same way, such as `LimitBody::megabytes(8)` for lists that take long texts, raises what the
admin reads of a request for the forms of its lists: adding and editing a record. The admin's own forms of a few
fields (signing in and out, the ones for a lost password, the password asked for again, a person's own profile) keep a limit of 64 kB each, and
a list's bulk action one that fits a full page of ticked rows. And a change whose body is longer than 64 kB, or
doesn't say how long it is, is taken only from someone who is signed in: from anyone else it is refused with a
`413` before any of it is read, at every address the admin serves. (Before the admin reads any of it: a plain form
the framework has read by then, unless the application limits it, as below.) Someone signed in to the application,
whatever they may do in the admin, can still have a body read up to the limit the application set before the
admin refuses it. Someone whose session ended while they wrote a long text is told so on the page they wrote it on, with a `401` in the place of the
`413` ("Signed out while a form is open"). The text is not read either way.

"Signed in" there means signed in by the session. An application that signs admin requests in by a guard of its
own, in the middleware it gives the admin (a key or a token in a header, say), has done so behind that refusal,
which stands in front of the check that a change comes from this site: such a request is nobody yet where a long
body is refused, and its changes are taken up to 64 kB and answered `413` beyond. Send long changes with a
session, or keep such a client's changes short.

The framework's personal access tokens are for the application's API. They open nothing of the admin, whoever's they
are: its pages have a session, and where there is one the framework reads no token. A new password, set in the admin or
by a mailed link, ends a person's sessions and none of their tokens: `PersonalAccessToken::revoke_all(&user)` does.

**A plain form is read before the admin is asked.** The framework looks into every `POST` of a plain form
(`application/x-www-form-urlencoded`) for a `_method` field before it has chosen a route, and reads the whole form
for that when it states a length within the limit on a body, 2 MB unless set: from anyone, at every address of the
application, the admin's and those nobody serves. Nothing of the admin's runs before it, so no refusal above stands
in front of it. Measured on the example site: 100 such forms of 2 MB, held open, took a copy from 42 to 307 MB. An
application closes it with a limit of its own in front of everything, and gives the admin back what its long
texts need:

```rust
Application::configure()
    .with_middleware(|middleware, _| {
        // The most anyone may send to an address that says nothing else.
        middleware.prepend(LimitBody::bytes(64 * 1024));
    })
    .with_providers(|providers| {
        providers.add(otwdesign_admin::service_provider::<User>().middleware(LimitBody::megabytes(2)));
    })
```

With these lines the same 100 forms took 1 MB, and a person who is signed in saves a text of 1.5 MB as before. A
page of the application's own that takes a longer body names a `LimitBody` on its route.

**Forms with files.** The framework writes the files of a form to the application's temporary folder while the
form is read, and the check that a change comes from this site reads a form to look for its token: before the
admin knows who is asking, and up to 16 MB unless a route says otherwise. No form of the admin's has a file in it,
so no address under the admin's path takes such a form unless it was made for files, whoever sends it: the answer
is `415`, from the form's headers, with nothing of it read or written. (Where the length a form states is over the
limits of its route, the framework answers first, with `413` and nothing read either.) An address made for files, a
resource's upload address or a page made with `takes_files`, reads one only for a signed-in person who holds its
capability, once a header has proved where the form comes from, and no further than its own limit: see "Files".
Behind that refusal every other route still names 64 kB as the most the framework reads of a form with files.

**Sign-in.** The admin's sign-in opens the session the whole site shares, and only for an account that may enter the
admin. Anyone else is refused before a session is opened, and answered as a wrong password is in every part of the
answer the admin makes. Whoever signs in has their password hashed again where the stored hash was made under other
hashing settings than the site has now, as Laravel's own sign-in does it, and nobody who may not enter has. And a hash made
again is a changed password to the framework's sessions: after `BCRYPT_ROUNDS` or the hasher
is changed, a person's next sign-in, anywhere on the site, ends the sessions they had open in other
browsers, once (seen: signed in at one browser at cost 4, the site started again at cost 5, signed in at a second:
the first was a guest at its next request). A sign-in that is refused, and a password asked for again that is, come back to their own page with what
was wrong, wherever the request says it came from and whatever page the session saw last; so does a form the admin can't read, at every address it
serves, on the page that form belongs to. Only a plain ASCII address is looked up, as it is stored or in lowercase; an application whose users sign in
with other addresses names its own sign-in page in `ADMIN_LOGIN`. Tries are limited as Laravel's own sign-in limits
them: five a minute for each address typed from each client, right passwords that are refused included. It is a count of the
admin's own: tries at a sign-in page of the application's aren't in it, nor are these in that page's. With the
framework's limiter that is five tries at once and then one more every twelve seconds: never six at once, five
more in each minute that the client keeps trying, and all five at once again after a minute left alone. A try
that is refused spends nothing. A client is
one address on IPv4, and on IPv6 one `/64` network, as to Laravel's own sign-in (`Request::ip_network()`): a single
line is given a whole `/64`, and could otherwise try from another address each time. So people whose addresses are
in one `/64` share their tries at an account, as people behind one IPv4 address do: a household or an office, and
the customers of a hosting company that gives each a few addresses out of one `/64`. A line that is given more than
one `/64` (a `/56` is 256 of them) has its tries in each. Where a server has IPv6 alone and its IPv4 visitors
come through a translator, as addresses in `64:ff9b::/96`, each is the IPv4 address it came from. A translator that
uses a range of its own puts them all in one `/64`, and there they are one client: have the proxy in front hand on
the IPv4 address itself. There is no limit for anything wider, none for one client across
the addresses it types, and none for one account across all clients: each would be a count shared by people who have
nothing to do with each other, a provider's customers or everyone who knows an address, and would let any of them
shut the others out. So one client can try a password on many accounts, and many clients can try many passwords on
one. That is a decision, and it stands in this version: the admin's limit is Laravel's own and no more, and it adds no count that
would cost a query on every try and shut honest people out. What slows guessing across accounts or across clients
is the operator's to put in front of the admin: a rate limit on `POST {admin}/login` at the proxy or the load
balancer, which sees every client and every copy of the application, written for that exact path (in nginx,
`location = /admin/login`): the sign-in form answers at that one spelling and at no other, and the same address
with a slash after it is answered `404` before a password is looked at, so a rule on the exact path is a rule on
every way to the form; more than a password, asked in a step after it ("A step after the password") or in the
middleware above; or the application's own sign-in page, with its own limits, named in `ADMIN_LOGIN`. Sign-ins, refusals and
every change to a user or a role are logged through `tracing`, with ids and never with what was typed. A sign-in
that is looked at and refused leaves a line with the address it came from and the account's id, or `unknown`. (On
IPv6 too that is the address and not the network. The lines that say a count is used up name what is counted, such
as `2001:db8:7:1::/64`.) A line
that names an account is always written, for a wrong password and for the right password of an account that may
not enter the admin: the count of tries bounds those, five at once and then one more every twelve seconds at one
account from one client, and nothing a client sends first keeps the account it then tries out of the log. A line
that names nobody, for an address no account has, is written while the client is within ten sign-ins refused for
their password at once, and one more every six seconds after that; what is refused beyond leaves one line a
minute, which says that more were refused from that client and that only the ones that name an account are
written down. Every such refusal is counted and looked up in the same way, whether or not its address is an
account's, so how long a refusal takes tells nobody which addresses have accounts. The right password of an
account that may not enter is one of the client's ten as well, and its refusal runs as many statements as a
wrong password's (the account's grants are read where a wrong password has the account looked for). Everyone
the application sees under one address or in one `/64` (a proxy that isn't named, a shared network) is one client and shares
those ten. Only the lines that name nobody are held to it, never the refusal, the count of tries or the
`LoginFailed` event the application's own listeners are told. What a client can still fill the log with is the
lines of its tries at accounts, five at once and one more every twelve seconds for each account it tries, its
own accounts included.
A change
that a signed-in person asks for and is refused, with a `403`, leaves a line too: their id, the method and the
path, for ten refusals a minute from one person; what is refused after the tenth leaves one line more, which
says that more of that person's changes were refused than are written down. A request that the forgery check or the
application's own middleware turned away leaves none: both come before the admin has read who is signed in. A change
on the Users, Roles and Profile screens runs to its end and leaves its line whatever becomes of the request: a
client that hangs up while its save is on its way stops neither, and an application that is told to stop
(`SIGTERM`, a deployment's way) finishes such a change first, whether its client is still there or not. It waits as
long as the framework's stop does (`SERVER_SHUTDOWN_TIMEOUT`, twenty seconds as it comes): a change that still
waits for a lock then is not made. (A second signal ends the process at once.) Changes to users and roles go one after another,
behind one lock, and such a change has fifteen seconds in all, the wait for that lock and for whatever something outside
the admin holds (an application's slow transaction, a migration) included. (A new password is hashed before that. Where the change
may still be refused, for a new address or another role in the same form, it is begun twice and has that time for each: it finds out
first, lets go of everything while the password is hashed, and looks at all of it again.) A change that has the lock
has five seconds to be made, whatever it waits for then: a row, or what the application or a package does as somebody
is changed or deleted. One that takes longer is given up with a `504`, and nothing of it is made then or later; the log says
so. (A deletion or a new address that waited for somebody's account all that time says so on the page, with what to do.) A
request is answered for good at its own limit, so a change also ends before that: one that finds no time left isn't begun.

The database server holds a limit too, since what a change is at goes on there when it is given up, or when this process can't see
to it: it was killed, a call blocks its thread, or the network is silent. The server is told as the change begins, and holds to it
until it has kept the change or undone it. A change that has the lock may do nothing for six seconds, and one statement of
it may take six. So the lock is free thirteen seconds after a change got it at the latest, and
whoever waits for it waits for longer (`whoever_waits_for_the_lock_outlasts_whoever_has_it`). Where the network falls silent for
good behind a statement that began in its last second, the server has six more to see that nothing comes: seventeen. Two such
changes one after the other are longer than anybody waits, and so is that one: whoever comes behind it is told that nothing was
changed, and so is whoever waits for one of the exceptions below, or on a network that answers seconds late, which adds as many. The server alone ends anything: this
process never ends a session from outside, since it knows one by its number, and that may be somebody else's by then. (A
person's save of their own profile, and a new password by a link, take their own row and not that lock. They have twelve seconds in
all, and a statement of theirs thirteen: that row can be held for twenty-five.) What the servers do beside that, and don't:

- PostgreSQL from 14 on, where it runs on Linux, looks once a second whether anybody is there still while a statement runs. The
  lock is free two or three seconds after a change was given up there, and one after its process was killed. Any other lets
  such a statement go on to its limit.
- **On MySQL a single statement that writes and computes for long holds the lock until it is through.** That server has a limit for
  what only reads, and none for this one. It takes such a statement in what the application or a package does as somebody is
  changed or deleted: `update … set total = slow_function(..)`, say, one that goes through millions of rows, or a stored procedure
  that is called and goes on, whatever it does. Whoever waits for the lock meanwhile is answered `504` after fifteen seconds. While three wait in this copy, or one of the same
  person's, another is told after five seconds that there is no room;
  nothing of theirs is made, and they may send it again. End it by hand (`show processlist`, `kill`) where it doesn't end.
  Put work like that in a job. MariaDB has a limit for it, as PostgreSQL has, but for a called procedure that pauses or polls
  (`do sleep(..)`, `do get_lock(..)`): the limit ends the pause it falls into, and the procedure goes on until it is through.
- Code that blocks its thread and asks the database again and again from there (an older library that isn't async, run with
  `block_on`) can't be given up between its statements, and each of them begins a new six seconds: it holds the lock until it is
  through. From 17 on PostgreSQL ends it after sixteen seconds. Put work like that in a job as well.
- **On PostgreSQL a deletion and a new email address wait for as long as rows that refer to the person are added without a
  pause.** A row with a foreign key to the users' table, such as an order or a visit, keeps the account until its transaction
  is through, and that server lets the next one pass whoever waits. It makes these two changes only while no such row is
  being added. Everything else goes on beside them: a new password, a role, a name, a link that is mailed, a button on
  somebody's card and all that people change of their own. Where such transactions of one person's overlap all the time, the
  page says after five seconds that nobody was deleted, or that nothing was changed, and what to do first: **take their role
  away and set a new password for them, in Edit User.** That signs them out at once, remembered browsers included, and ends
  what a session of theirs keeps adding. What else adds rows for them, an import for example, has to pause before they can be
  deleted. Keep such transactions short: add the row as the last thing and do nothing slow behind it. On MySQL and MariaDB the
  change is next in line, and is made.

  Two things of your own can hold up more than that there. A new value that `admin_update` writes into another column with a
  unique index, such as a user name, waits as a new address does. And transactions that ask `person.is_there()` for one
  person and overlap without a pause hold up every change of that person, a new password too. A package that only keeps rows
  about people asks `person.stays_there()`, which is in the way of no more than a row with a foreign key is.
- PostgreSQL 11 and older can't keep a change and stay in a transaction, which the framework ends after it: each change
  leaves a warning in the server's own log, `there is no transaction in progress`. (The oldest version this was run on is 11.)
- **Leave MySQL and MariaDB at the level they come with, `repeatable read`, or at `read committed`.** Set to `serializable` they end
  one of two changes that read the same rows, to break a deadlock: with a few people at work at once about a third of the changes to
  users and roles, and of a package's own by `access.manage`, are answered `500`. Nothing of such a change is made, and it may be sent again.
- **Start every copy of the application again after a migration that changes the type or the length of a column of the users' or of
  Spatie's tables on PostgreSQL.** A connection that is open goes on with the statements it prepared for the column as it was: the first
  change on each of them after that is answered `500`, and nothing of it is made. A column that is added needs nothing.
- PostgreSQL before 17 has no limit for a commit that takes long over what it was left to check, and no server has one of the
  kind for a commit that waits until another server has it too: a synchronous standby, semi-synchronous replication (which gives up
  by itself, after ten seconds as it comes), a cluster. Such a change is made, holds its rows until the other answers, as every
  other write there does, and is answered as one nobody knows of. (PostgreSQL's standby was tried; the others are read in the documentation.)
- ProxySQL lets all of this through but the limit for a transaction that does nothing, and has one of its own, of four
  hours: set its `mysql-max_transaction_idle_time` to `7000`.
- In a test of an application's (the environment `testing`) a change is a part of the test's own transaction, so the server
  is told nothing.

To tell the server is two statements more in each such change on PostgreSQL, and four on MySQL and MariaDB, and one more behind
the lock on users and roles. They need no right that the application's own user hasn't.

**Don't put a transaction round every request.** The admin's changes, its list of users and everything a package looks at in turn
go on in a task of their own, so that they end when their client leaves, and the framework refuses them there: each is a `500`
that says that a transaction is open in another task. Leave the admin's routes out of such a middleware.

**When the connection breaks just as a change is to be kept, nobody knows whether it was.** Then the answer is a
`504`, the change's line is in the log with `kept` in it, and the page says to look before sending it again.
What the application does after the change is kept, in `db::after_commit` or a listener that waits for the commit,
can't take it back: when that fails, the change is made, whoever made it is told so and the error is reported, and
when it takes more than five seconds it goes on by itself, and the log says so. Nothing can end it, and nobody can tell from
outside whether it holds a connection of its own. So behind a change on the admin's own screens it is counted with one to its
end, and no more of those are let in than the application can spare connections for.

One that hangs there counts until it is through, or this copy of the application is started again, and that is its price. The
first column of changes is what anybody saves on those screens: their profile, settings, and what a package's card does there.
The second is changes to users and roles, and a new password by a link:

| `DB_MAX_CONNECTIONS` | What anybody saves there is refused when | Users, roles and a password by a link when | Everything else |
| --- | --- | --- | --- |
| 20 | sixteen hang | seventeen hang | goes on |
| 10, as it comes | six hang | seven hang | goes on |
| 5 | one hangs | two hang | goes on |
| 3 or 4 | one hangs | one hangs | goes on |
| 2 | one hangs | one hangs | pages, sign-in and "Lost your password?" go on; the list of users and searches are a `503` |
| 1 | one hangs | one hangs | nothing goes on while it holds the only connection |

From five on it is four less than the pool, and one more. Six is the pool from which two may hang and not one. A change that isn't
let in is refused after five seconds, and nothing is changed. A listener that makes such a change itself, with
`Access::manage`, needs a second place while the change that it follows still has the first: in a pool of three or four it is
refused, and whoever saved waits those five seconds. It belongs in a job.

**What follows a change of a package's isn't counted:** after a post, after a code of the second step, and after all that is
made with `change_within`, `transaction_within`, `made_within` or `tried_within`. What a person changes with a request has a turn until it
is made (see `access.made_within` below), and nothing after that. Most listeners hold no connection, and with a count one
that hangs would keep everybody from saving. So a site's own slow code that runs in the request after a save and keeps a
database connection can, when about as many saves as the pool has connections come while it runs, bring the whole site to a
halt until it is through. The framework does the same without this package. This was measured with ten connections and a
listener that keeps one for ten seconds after each post. With nine saves at the same moment no page waited. With ten, which
one contributor can send, the lowest role that writes, every page waited for those ten seconds, and then it was over by
itself. A page that waits for longer than thirty seconds is a `500`, and so is the answer to whoever saved, though what they
saved is kept. Whoever goes on sending keeps the site waiting. A listener that asks for a second connection while it keeps
one, as one does that opens a transaction and has something else read beside it, can bring that about however quick it is:
when as many of those as the pool has connections run at the same moment they wait for each other, and nothing is answered
for thirty seconds, or longer where more of them come.

**What takes long after a change, needs two connections or can hang belongs in a job.** A queued listener is one: it
runs in the worker (`queue:work`), with the connections of that process, and the save is over once the job is written:

```rust
use laravel::event::{Event, listener};
use laravel::model::Updated;

#[listener(queued)]
async fn tells_the_directory(event: Event<Updated<User>>) -> laravel::Result<()> {
    // As slow as it likes: nobody's page waits for it.
    Ok(())
}
```

It takes a queue that is one: with `QUEUE_CONNECTION=sync` the job runs right there, after the save.

**A connection can fall silent just after a change is kept.** The framework ends an empty transaction then, with a `COMMIT` of its
own that nothing can take back or give up, and it has no setting for how long a silent connection is waited for. The change is
made and whoever made it is told so, five seconds later at most. What the application does after it isn't begun, and one
connection and one place are taken for as long as that lasts:

| What happened | How long |
| --- | --- |
| The `COMMIT` never reached the server | Until the system gives up sending it: about a quarter of an hour on Linux |
| It did, and its answer is lost | PostgreSQL: a little over two hours, when its driver asks after the connection. MySQL and MariaDB: until this copy is started again |
| Something between them, such as a proxy, keeps the connection and never answers | Until this copy is started again |

The log has a line for each, an error that begins with `Admin: a change is made, and its connection doesn't answer`. Everything
else goes on, so a health check that asks for a page sees nothing of it. Have it ask for the number of them, and start the copy again
when it is told so for a minute; a network that is back sooner makes them good by itself:

```rust
route.get("/healthy", async || {
    if otwdesign_admin::silent_connections() > 0 {
        laravel::abort!(503);
    }

    Ok::<_, laravel::Error>("Up")
});
```

(What the change is told as, the line and this check are tested on each server. How long the system and the drivers wait is read in
their source and documentation, and wasn't waited for.)

Users who are deleted together are deleted one after another, each as a change of their own, so one of whom it fails
keeps nobody else from it. Each change on its way holds one database connection, so only a few are let in: three changes
to users and roles, one of each person's, two saves of people's own profiles, two new passwords by a link and one of a settings screen at
once. All of these, the looks through whole tables below and the two that find whose address was typed at "Lost your
password?" together hold no more connections than the pool has but two (`DB_MAX_CONNECTIONS`, ten as it comes: so
eight), with the one that listeners of a sign-out or of a new password have. What packages change for a request has a count of its own (`access.made_within`, below), and all of it together leaves
one connection to the pages from a pool of three on: whatever holds an account and a post at once, a page opens. In a pool of
five or more one of those is always a look's, one a change's, and of the changes' one is only for users, roles and a password
by a link, so that somebody can be removed while people's own saves hang. With six or more that is so whatever the saves of
packages wait for, and beside as many of those as there may be, one more connection is for a look or a save of one's own
profile or of settings, whichever comes first. With fewer, packages' saves that wait can take all of them. **The admin is made for a pool of five
or more**, and the log says so where it has fewer. In one of three or four there is one connection for changes of any kind and
one for looks: a slow search keeps other searches and the list of users waiting, which are a `503` after ten seconds. In one
of two or one these share one, so that a listener that never ends keeps lists and searches out as well, and with a pool of one
every page waits for them too.
A change to users or roles takes one of its three places only for someone who manages users and roles, which is asked before
the place is taken. One person's go one after another, so whoever has one manager's session and sends change after change keeps
one place, and another manager can take the account away meanwhile. Anyone who may enter the admin saves their own profile, so those two places are shared out in the same way, and so is the one of the
settings screens. The one whose turn it is waits for a place in the order
it arrived, holding no connection. A new password by a link waits in a line of its own, not behind that person's saves. A change that has waited five seconds for its turn and a place is refused and
has changed nothing, and so is one that finds thirty of its person's waiting. A form that is refused for want of room comes
back with what was typed and a message that says that nothing was changed; anything else, such as a deletion from a list, is a
`503`. The log has a warning for it, and one or two for all that one person has waiting. Someone who sends saves without end is one
in that line, on however many connections, and so delays other people's saves by one of theirs at a time. The line is
written after the change is kept, by the process that made it: a process killed between the two leaves a change without
its line. One that is told to stop writes it. When its time to stop is over before the database has answered, a line of
another kind stands there: a change was let go of as the database kept it, with whose it was. A resource of your own is
stopped where it stands when its client leaves, as any handler is: what must follow a write goes into the same
transaction. The database server doesn't stop with it: a statement that nobody waits for any more, because the client
left or a time ran out, goes on there and holds every row its transaction locked. So a change that locks rows others
need is made in one that ends there too:

- `Access::manage` and `act.change(..)`, where the admin asks who is asking.
- `otwdesign_admin::change_within(5, async move { .. })` at a sign-in, in a command or a job: it has five seconds and goes
  to its end once it has begun. A statement that is given up in its last moment has six more at a server that doesn't look
  whether anybody is there (see above), so what the change locked is free after eleven at the latest. Who else needs those
  rows should wait for longer than that, or be told no.
- `transaction_within(5, async |tx| { .. })` in a task that a package has given its changes already: it ends in the same way
  and may borrow from that task. Where that task stops waiting for it, it is undone at once.
- `made_within(5, async |tx| { .. })` for one that leaves a line in the log: `.said(|made, kept| tracing::info!(kept, ..))`
  writes it, also when the database didn't say whether the change is kept.
- `access.made_within(5, async |tx| { .. })` for the same made for a request, as a save on a package's own screen is
  (`Access::of(&request)`).
- `access.made_held_within::<User, _>(5, async |tx, now| { .. })` for one of those that writes a row which is deleted with the
  person's account, as what somebody typed and didn't save is: it holds the account from its first statement to its end, waits
  for whatever changes or deletes it, and is given who they are after that wait (`now.can(..)`). Where such a change writes
  somebody else's account too, it waits for that one while it holds its sender's. If that person is changing the sender's at the same moment, by
  such a change or as a manager on Users, each waits for the other: the database ends one of the two, which is answered `500`
  with nothing of it made, and it may be sent again.
- `tried_within(5, async |tx| { .. })`, `access.tried_within(..)` and `access.tried_held_within::<User, _>(..)` are the last three
  for a change that is made again by itself where another one was in its way (see below).

These aren't counted with the admin's own changes (see above). A listener of another change may make one with
`change_within`, `transaction_within`, `made_within` or `tried_within`.

**All of them run at read committed on PostgreSQL**, on the application's default connection, also where your database is set to
`repeatable read` or `serializable`: only so
does a change see what was so after it waited for a row. What those levels keep apart they don't. Two changes that look at the same
moment whether something is there yet, and add it, both find nothing and both add it: a unique index keeps them apart, or a row that
each locks first, as at the level each server comes with. A `db::transaction` of your own runs at the level you set.

**A change that another one was in the way of can be made again by itself.** Two changes that each hold a row the other needs would
wait for each other for ever, so the database ends one of them, with nothing of it kept. `access.tried_within` begins that one again
from its start, instead of having a person send it again:

```rust
let saved = access.tried_within(5, async |_| {
    let held = Printer::query().filter(Printer::id.eq(id)).lock_for_update().first();
    let Some(printer) = held.await? else { return Ok(None) };
    write(printer, values).await?;

    Ok(Some(()))
});

match saved.await.and_then(|made| made.said(|_, _| ())) {
    Ok(saved) => Ok(saved.map(Ok)),
    Err(error) => match Unmade::of(&error) {
        Some(Unmade::NotKnown) => Ok(Some(Err(Invalid::form("Look how the printer stands now before you send this again.")))),
        Some(_) => Ok(Some(Err(Invalid::form("Others were at that printer. Nothing was changed: send it again.")))),
        None => Err(error),
    },
}
```

- **Only statements on the application's default connection belong in it.** They are undone before it begins again, and nothing else
  is: a mail, a file, a request to a store or a row on another connection would be there twice. Those go behind the change, or in
  `db::after_commit`, which runs once.
- Everything it goes by is read inside it, so that each try sees what is so by then. One that finds for itself that something it
  chose before is taken says so with `return Err(BeginAgain.into())`.
- **All tries have the seconds together** that you give it, and within a request no more than the request has left. One is begun
  while a second of them is left, and there are five at the most. In `access.tried_within` they have one turn, so those behind it
  wait for no longer than for any other change.
- Changes that hold several rows still take them in one order, by their keys. Then none is ended, and nobody waits until the database
  has noticed that two wait for each other, which takes PostgreSQL a second.

What is done with an error, and the word `Unmade::of` has for it:

| What was in the way | How the database says it | Made again | `Unmade` |
| --- | --- | --- | --- |
| Two changes wait for each other | `40P01`; 1213 on MySQL and MariaDB | yes | `InTheWay` |
| Another change overtook what this one had read | `40001`; 1020 on MariaDB; 517 on SQLite; your own `BeginAgain` | yes | `InTheWay` |
| A connection that shares its cache has the table, on SQLite | 6 | yes | `InTheWay` |
| Another change was writing, on SQLite, before this one began | 5 | it goes on waiting for as long as it has | `WaitedInVain` or `OutOfTime` |
| The wait for a row was longer than the server allows | `55P03` (`lock_timeout`); 1205 (`innodb_lock_wait_timeout`); 5 on SQLite inside the change | no: it would wait as long once more | `WaitedInVain` |
| Its time is over, or that of a statement | a `504`; `57014`, 3024, 1969 | no | `OutOfTime` |
| Nobody knows whether it is kept | a `504` with `NotKnown` | no: it may be there twice then | `NotKnown` |
| Anything else, and what fails after a change is kept | | no | none |

After the last try the last error is the answer. Without `tried_within` such a change is a `500`, with nothing of it made.

**A change that ran into a limit leaves the page as it stands**, and so does a bulk action that is refused, with all that was
typed, ticked and chosen, and a line at the bottom of the window says what became of it. A button of a card says it in the card,
and an upload in its row. A form, a bulk action, a settings screen and a deletion of a package's have that by themselves:

| What became of it | What the page says |
| --- | --- |
| It took too long, and nothing that the request changed is kept | This took too long and was given up. Nothing was changed: send it again. |
| The database ended it for another one, and it isn't made again | Another change was in the way of this one. Nothing was changed: send it again. |
| Something the request changed before it is kept, as in a bulk action | This took too long and was given up after a part of it was done. Look how it stands now before you send it again. |
| The connection broke as it was to be kept | The database did not say whether this was done. Look how it stands now before you send it again. |
| The request ran out of its time outside such a change, or a `504` of a package's own | This took too long to be answered. It can't be told whether it was done: look before you send it again. |
| A bulk action with a record in it that isn't this person's to change, or one they may not run: a `403` | Sorry, you are not allowed to do this with all of the posts you ticked. |
| The same, and something the request changed before it is kept | Sorry, you are not allowed to do this with all of the posts you ticked. A part of it was done before that: look how it stands now. |
| Something in front of the application answered with `502` or more, or a `503` that isn't the admin's | The site can't answer just now. It can't be told whether that was done: look before you send it again. |

- "Nothing was changed" is said of the changes that go through the functions here: `made_within`, `tried_within`, `change_within`,
  `transaction_within` and `access`'s own. A row that was written with none of them, a mail, a file and another connection
  aren't known to the page. Give a sentence of your own where such a thing comes before the change.
- For words of your own return `Err(why.said("Others were at that printer. Nothing was changed: send it again."))` with the `why` that
  `Unmade::of(&error)` gave. For a field, or a sentence at the top of a form, `Invalid` is there as ever. Whether nothing was
  changed is yours to know there: a bulk action that kept its first change says that a part was done.
- The status and the line in the log are what they were. A program that asks for JSON gets
  `{"message": "..", "nothing_changed": true}` with it, and may send its change again by itself where that is `true`. It is that
  only where none of the request's changes was kept, whoever wrote the message. Where something came before that isn't known here, a mail
  or a row of another connection, say `Unmade::NotKnown.said(..)`: that is always told as `false`.
- Every other error has its page, as before: a `500` of the code's own is nothing that sending it again helps with.

**Changes for a request go in turns with `access.made_within`**, in each copy of the application. There is a turn for each of
its connections but three: one is for the pages, one for a change to users and roles, and one for a look or for what people
save of their own. In a pool of five or less there is one for each but one. One person has three of them at the most and about
half:

| `DB_MAX_CONNECTIONS` | Changes for requests at once | Of these one person's | Of these files on their way to a store |
| --- | --- | --- | --- |
| 10, as it comes | 7 | 3 | 4 |
| 6 | 3 | 2 | 2 |
| 5 | 4 | 2 | 2 |
| 4 | 3 | 1 | 2 |
| 3 | 2 | 1 | 1 |
| 1 or 2 | 1 | 1 | 1, beside that one |

The next waits for its turn without a connection, for as long as its request may still take, and then nothing is changed.
Thirty of one person's wait, each with the form it came with in memory, and one more is refused at once: a form or a card
says that nothing was changed, anything else is answered `429`, and one line in the log says whose they are. So whoever sends
many saves at once waits for themselves, and the pages go on. Measured with ten connections on PostgreSQL and a release build: with as many saves of one person on their way at any
moment as are taken, a page of somebody else's took a hundredth of a second. With a thousand at any moment, each that
was refused sent again, it took 0.15 seconds as a rule and 0.22 at the most, as beside a thousand requests for a page.
A save alone takes as long as without turns. Of ten people's that arrive in the same few milliseconds the last is two to
three milliseconds later, and of ten of one person's seven to ten.

What is left with a small pool: with one or two connections there is one turn in all, so a change that waits for a row which
something else holds keeps every other such change waiting until it is given up. The pages go on beside it with two, and wait
with one. With more connections it takes as many changes as there are turns, of two people at least and of three with ten.
In a pool of five or less so many keep the admin's own changes, its searches and the list of users waiting too.

A turn is over when the change is kept or undone. What the application does after it has none and keeps nobody from saving.
Each change has its turn, also of a dozen that one request makes side by side. What a change has made in a task and waits for
is made with `made_within`, which waits for no turn: with `access.made_within` it would wait for the change that waits for it.

Use it for whatever a person can send as often as they like: a form of your package's, a button, an autosave. Don't use it for
work that nobody asked for with a request, such as a command, a job of the queue or a listener, nor for what has to be made
whoever else is at it, such as a wrong try that has to be counted: that is `made_within`, which waits for no turn.

Nothing in a change sends a `COMMIT` or a `ROLLBACK` of its own. That ends the transaction which the change is, as it ends the
framework's own `db::transaction`: what comes after it is in none, and the change may be told as made when it was undone, or the
other way round. On MySQL and MariaDB every statement that makes or changes a table does that too.

They are about the application's default connection. What a change does on another connection is no part of it: not ended with
it, and not undone. None of the last five is made inside another change or another transaction: it is refused with an error
that says so. Make it before that one or after it.

How long one may take is asked of the request: `access.seconds_left(8)?` is eight seconds, or what the request has left.
`access.made_within` asks it by itself, once it is its turn. A resource's `autosave` asks it too, and so does the `update`
that a restored version goes through. A change that isn't through in its time is a `504` that says that nothing was changed: that
is so on the default connection. A statement for another may still be made there later. The error `NotKnown`, a `504` too, says that
nobody knows whether a change is kept: don't make it again by yourself.

Nothing in a change may block its thread: a call that isn't `async` can't be given up, and while it runs that copy of the
application may answer nobody. A database server lets go of what the change holds all the same, once nothing was asked of it for
a second longer than the change may take, and for six seconds in a change to users and roles. On every database a change that comes back too late
isn't made. SQLite has no server: there such a call holds the only writer until it returns.

**What reads much is looked at in turn.** A search that no index answers, over a table that grows, takes the database's time and a
connection for as long as it reads, and a few of them at once keep everybody else from signing in. Put such a read in
`otwdesign_admin::look_in_turn(request, ..)`, as the list of users has it:

```rust
async fn list(&self, request: &Request, query: &ListQuery) -> laravel::Result<Listing> {
    look_in_turn(request, listed(query.clone())).await
}
```

One person's looks go one after another, and three go on at once in all, whichever screens they are of. Whoever waits holds no
connection, and is answered `503` after ten seconds. A look that has begun goes on in a task of its own, also when its
client has left: the database is at it still, on the connection it has. So it takes what it needs with it. It has thirty
seconds. Then whoever still waits gets a `504`, or the framework's own `503` where its limit for a request, thirty seconds as it
comes, is over first. The database server is told to stop too, for the next one would be made
beside it. That takes a transaction of its own, which is taken back whatever was found: a look costs four small statements more
on PostgreSQL and six on MySQL and MariaDB, half of which come after the answer, and is asked where changes are made and not at a
copy for reading. One look may be made inside another. So this is another in it than outside, on a server:

- It asks one thing after another. Two at once, each in a task of its own, are an error that says why.
- What it writes isn't kept, and what it gives `db::after_commit` isn't run. Neither is said: write before it or after it.
- `change_within` and its kin are refused in it, with an error.
- On PostgreSQL nothing can be asked any more once a statement has failed, so an error that is caught there is the look's error
  all the same.

SQLite has no server to tell, and its look is in no transaction: there two may be asked at once, a failed statement may be caught, and
**what is written is kept and `db::after_commit` runs**. Only `change_within` is refused as on the others. An application that is
developed on SQLite finds the rest of these where it is deployed, so run its tests on that server too.

A migration of your own begins with `otwdesign_admin::begin_again(tx, &["shelves", "shelf_books"]).await?`, the tables it
is about to make. Where one of them is there already the migration fails, nothing is dropped, and `migrate` says what to do. MySQL and
MariaDB keep each table as it is made, so a run that was cut short leaves some of them, and so does one that another copy of
the application is in the middle of; and on every database the table may be the application's own. Such a one needs another name, and
on PostgreSQL and SQLite so do its indexes, which are named there.

The count of tries is named by the address as the users table stores it, read with the database's own way of
comparing text. That is one account's name on every database the framework's own user provider is used with. An
application whose provider finds a user in some other way (capitals read alike on PostgreSQL, say), or whose
`admin_email` isn't the address it stores, gives one account more than one name, and so more than five tries a
minute. On PostgreSQL and SQLite, which count a try in other capitals is charged to also tells whoever keeps
count whether an address stored with capitals has an account.

**Where the counts are kept.** Every count the admin keeps lives in the application's default cache store, through
the framework's rate limiter: the tries at a password, at the sign-in page and wherever a password is asked for
again, and the lines it holds to a few a minute (a client over its tries, a sign-in with an address the admin
doesn't take, a person's refused changes). The framework's default store, `CACHE_STORE=memory`, is each process's
own memory. One copy of the application counts as said above. Where several copies run behind a load balancer,
each counts for itself, so a client has five tries a minute at each copy; and a copy that starts again has
forgotten its counts. Set `CACHE_STORE` to a store every copy shares, such as `database` or `redis`. The admin
says so in the log, as a warning, while the store is a process's own. Of a store whose settings name a driver of
the application's own it can't tell, and says that instead, by the store's name: each copy counts for itself
unless that store is one every copy shares. That line goes by the settings, and so it is not written for a driver
an application registers under one of the framework's own names (`database`, `redis`): the framework doesn't say
which driver made a store, and a store that is asked can show that it keeps, never who shares it. Whoever puts a
driver of their own under such a name has to know for themselves that every copy shares it. On a store that keeps
nothing no try
would ever be counted, so there the admin answers as it does on cookie sessions: `503` at every address it
serves, and the reason in the log.

What a store keeps is asked of the store, not read off its name. The settings name a kind of store, and the
framework lets an application, or a package it installs, put a driver of its own under any name, `database` and
`redis` included. So the first request to the admin after a start asks: the store is given a value of the admin's
own to keep for five minutes, under a key of the admin's own, and the value is read back, compared and taken away
again. A store that has it keeps, and that one answer is remembered for the life of the process: three cache
operations at the first request, and none after. Nothing else is remembered. A store that didn't have the value,
one that answered with an error and one that has given no answer after five seconds each give the request a
`503`, and the next request asks again: the admin is served from the moment the store keeps, with no new start.
The log says what was seen, as an error, each thing once a minute for as long as it lasts: that a store, by its
name, did not have the value, and how long after the asking began it was read; that a store, by its name,
answered with an error; that there is no answer yet; that a question was given up.

One asking is on its way at a time in a process, and it runs by itself: the requests that arrive meanwhile wait
for its answer, five seconds at most from when it began, and ask the store nothing themselves. A hundred first
requests at once are three cache operations. While something holds a lock on the cache's table that makes a write
wait (a dump taken with table locks, a migration), the asking waits behind it on one connection, a request that
comes in its first five seconds waits until they are over, every later one is answered `503` at once, and the
application's own pages are served beside them; when the lock is gone the asking ends and the admin is served.

An asking has an end of its own: one that has no answer after thirty seconds is given up, and the next request
begins another. So a store operation that never answers, as on a connection that was lost without being closed,
takes the admin away for thirty seconds and not until the application is started again; the same holds for a
store of a list that is asked again. What an asking can leave behind is small and counted. In the store: one
value under one key for each process, with five minutes to live, written over by every asking (an asking that was
given up while its write waited at the server, or a store that answers the taking away with an error). At a
database server, while something holds a lock on the cache's table for longer than thirty seconds and requests
to the admin keep arriving: one session that waits behind the lock for each asking that was given up, two a
minute at most, until the lock is gone and each of them has written the one value; the application's own pool of
connections is not held by them. That ends when the store has once answered that it keeps.

What the asking sees is a store that keeps nothing at the moment it is asked. Two things it can't see. One is
whether every copy shares the store: said above. The other is a store that keeps a count when it is asked and
drops it later, which a Redis at its memory limit does when its `maxmemory-policy` is one that evicts. Every count
is a key with a time to live, and each try at another address makes a new one, so on such a store whoever sends
enough tries at other addresses pushes the count of the account they are after out of it, and has five tries at
that account again. Run on Redis 7 with `volatile-lru` and room for about 150 counts: with 400 tries at other
addresses after every seven at one account, 15 of 28 tries at that account were looked at in 23 seconds, where the
limit gives 6; with 60 between, the count held and 5 were. This version does not close that: the counts are the
framework's limiter's, which keeps them in the cache store and nowhere else. So keep them where a key stays until
its time is up: the `database` store; a Redis set to `noeviction`, where a write to a full store is answered with
an error, and a sign-in try is then answered `500` and not looked at; or a Redis with far more room than the
counts of a minute take, used for nothing that fills it.

Two things the settings do say are taken from them when the application starts. `CACHE_STORE=discard` is the
framework's own store that keeps nothing: the admin is off from the start, and every start says so. And a store
that is a list of stores tried in turn (the framework's `failover` kind, lists inside lists included) is as good
as the worst store in it: while the stores before a store are down, that one counts. So a list that holds
`discard` anywhere switches the admin off, and one that holds `memory`, as the framework's own `failover` store
does, gets the line about each copy. Every other store behind a list is asked by name, in the same way, when the
list itself is asked: with one that keeps nothing the admin answers `503` though the list counts in another store
today. One that is down at that moment is asked again when it may be back, once in ten
seconds, beside the request that found it was time, and nothing is held against it until it answers (an asking of
it that gets no answer is given up after thirty seconds like any other, and the store is asked again); one that
keeps nothing when it is back takes the admin's answer back, and the next request asks every store again. What
the admin learnt is true of the stores as they were asked: a store an application swaps for another while it runs
is not asked again before the next start.

**What the log says, and when.** A setup the admin is switched off on is said at every start, as an error. A cache
store that kept nothing when it was asked, answered with an error or gave no answer is said as an error too, by
the process that asked, once a minute while the admin answers `503` for it. What an
operator should know about a setup it is served on is said once in the life of a process that serves, as a
warning, when the first request to the admin arrives: that the admin's own sign-in page is on, that sessions or
counts are each copy's own, that it can't tell whether a cache store of the application's own driver is shared,
that it runs on cookie sessions by `ADMIN_COOKIE_SESSIONS`, that it can't judge a
session driver of the application's own. The framework starts the whole application for every console command
and has no place that only a server passes, so a line written at start would be written by `migrate` and by a
scheduler's every run. A site that logs warnings and errors only (`LOG_LEVEL=warn`) gets each of these lines.

**Behind a proxy.** The limit above counts by the client's address, which the framework takes from the proxy only
when the proxy is trusted. Name your proxies exactly in the framework's `trust_proxies`; trusting every address
lets a visitor choose the address they are counted under. The proxy itself must write the visitor's address at the
end of the forwarded list, as proxies do: one that passes on a list a visitor sent, unchanged, lets that visitor
choose too. An entry of that list that isn't an address, such as `unknown` or an address with a zone
(`fe80::1%en0`), is passed over by the framework's reader, which takes the entry before it: a proxy that writes
such an entry for a visitor lets that visitor choose as well, so have the proxy write addresses only. Until a proxy is named, every visitor arrives from the
proxy's own address and is one client: five wrong passwords for an address by anyone keep its owner out for that
minute. The admin says so in the log the first time a sign-in comes from a loopback, private or carrier address.
The scheme comes from the proxy too: behind one that serves HTTPS and isn't named, the admin takes the page for
plain HTTP. An application that says which headers it believes of its proxies (`trust_forwarded_headers`) names
`X-Forwarded-For` and `X-Forwarded-Proto` among them: a header that is left out is as if no proxy were named, the first
for the address and the second for the scheme.

**Headers.** Every answer from the admin's routes, an unknown page under its path included, says
`Cache-Control: no-store`, refuses to be framed, and carries a content security policy that allows the admin's own
files and nothing else, but for pictures from a site that was named for them ("Pictures from another site", under "Files"). The framework answers four things itself, in front of the admin's middleware, with a bare
status and none of these headers: a change sent to a page that isn't there; a method an address isn't served by (a
`405`, on the admin's addresses as on a page an application added with `routes`); a body, or a form with files,
whose stated length is over the limit of the route it is sent to (a `413`: the admin's own forms of a few fields
take 64 kB, sign-in included; a guest's long body that the admin itself refuses, at an address with a larger
limit, does carry the headers); and `OPTIONS`, which it answers
`200` with the list of methods an address is served by, or `404` for an address of a shape nothing serves. The
`405` and the `OPTIONS` answer tell anyone, a guest included, which shapes of address exist under the admin's path
and by which methods. For the admin's own addresses that is what this crate's source says of every site, and any
one name under the path is answered as a list's address is, whether or not there is such a list. A page an
application added with `routes`, by a method the admin doesn't use on that shape, shows in those lists too. The
admin adds no routes of its own for `OPTIONS` or the other methods: they would take those addresses from an
application that serves pages of its own there. The framework takes an address with a slash after it for the
address, so it gives these two answers there too, where the admin itself serves nothing (see "Sign-in").
One more answer is the framework's own, and it does carry the admin's headers: a body that doesn't parse as what
its content type says, such as `{"action":` sent as JSON, is answered `400` before any handler of the admin's is
given the request. Signed in, that is every such body. For a guest it is every request the forgery check has to
read to look for its token, which is before the admin has asked who is asking; a guest's request that says it
comes from the site's own page is sent to sign in instead. So the `400` tells anyone that an address under the
admin's path reads a body before it asks for a session, and nothing else: nothing of the body is used.
A `POST` that names another method, in a form's `_method` field or in an `X-HTTP-Method-Override` header, is
served as that method, as the framework serves every route; a JSON body's `_method` names none. What it is served
as passes everything a change by that method passes, the forgery check included.
The admin's script and stylesheet under `/vendor/admin` are the framework's to serve, with its headers.

**The browser afterwards.** Signing out, a session that has ended and a person who is no longer let in each load
their answer as a new document: the pages that were open are gone from the browser's memory, and every step back
asks the server again. Pages are also encrypted in the browser's history, and the key is thrown away at the same
moments. A browser can encrypt only over HTTPS, or on `localhost`. Over plain HTTP under any other name the admin
works without it, and says so in the log: serve it over HTTPS.

**Databases.** The admin runs on whatever database the application uses, and every test here runs on SQLite,
PostgreSQL, MySQL and MariaDB. MySQL and MariaDB read `List_Users` and `list_users` as one name. The admin gives
Spatie's answer there too, and knows its own roles and capabilities by their exact names: `admin:install` stops on
a role or permission that the database reads as one of the admin's but that is spelled otherwise, and says which.

**Screens over your users.** Don't add a `Resource` of your own over the table your users live in. The Users
screen has rules a plain list doesn't: who may change whom, the last administrator, Spatie's rows. A user deleted
by a query (`User::query().filter(..).delete()`) keeps their roles in Spatie's tables, because no model was
deleted for Spatie to hear of; delete users as models.

**What is compiled in.** `packages!` has the compiler read the application's `Cargo.lock`, and the program holds what the
Packages screen shows: of each crate that the application depends on directly its name and version, and in a word what it is
and where it came from (`crates.io`, `registry`, `git` or `local`). The file itself isn't in it: no address of a registry or a
repository, no checksum, and no crate that only another crate asked for.
The compiler has a habit of its own: a Rust program carries the paths of the source files that a panic would name, with the
crates' names and versions in them, and the host of the registry or the name of the repository they came from. A credential written into a registry's or a
repository's address in `Cargo.toml` (`https://user:token@…`) is in the lock file as it was written, for whoever can read the
repository: keep credentials in Cargo's own credential store, where no lock file sees them.

## Adding to the menu

From a service provider's `register`, or the application's `with_services`:

```rust
use otwdesign_admin::RegistersAdmin;

app.admin().menu("Reports", "reports").icon("settings").order(60).capability("see_reports");
```

Without `.capability(..)`, everyone who may enter the admin sees the item. The capability hides the item only.

An item can stand under a top item, named by that item's path, as Categories stands under Posts in WordPress:

```rust
app.admin().menu("Yearly", "reports/yearly").under("reports").capability("see_reports");
```

The items under another show below it while its section is open, and beside the menu while the pointer or the
keyboard is on it. The top item's own page stands first among them without being added: as "All Posts" when the item
is a resource's list, and by the item's own label otherwise. A package that wants other words or another place for it
adds an item with the same path under it, and that one is shown instead. Someone who may not open the top item, but
may open something under it, is shown it leading to the first of those. The application doesn't start when no top item
has the path `under` names.

Two paths are always there: `settings` and `appearance`. An item put under one of them stands under "Settings" or under
"Appearance", which the admin adds to the menu itself, where WordPress has it, for whoever may open something there, and
only while there is something. So a package has a place for settings that belong to no item of its own, and one for what
decides how the site looks, and two packages have the same ones:

```rust
app.admin().settings(Reading).under("settings").order(20);
app.admin().settings(Colors).under("appearance");
```

Neither is a page: each leads to the first one under it that the person may open. What stands there can be a settings
screen, a page of your own or a route's, as under any item. An application that has a top item of its own with one of these
paths keeps its own.

The page an item points at is one the admin draws ("A page of your own", below), or a route of your own beside it:

```rust
app.admin().routes(|route| {
    route.get("/reports", reports);        // {admin}/reports
});

async fn reports(request: Request) -> laravel::Result<View> {
    otwdesign_admin::authorize(&request, "see_reports").await?;
    // …
}
```

A route added this way is behind everything the admin's own pages are behind: the session, the middleware the
application gave the admin, the sign-in, the capability to enter, the check that a change comes from this site,
and the admin's headers. What more the page asks, it asks itself: `authorize` answers `403` to anyone without
the capability. Don't put an admin page on a route of the `web` group and check by hand there: the application's
own rules for the admin, such as a second factor, would not be asked. The admin's content security policy applies
to the page, so its scripts and styles come from this site's own files.

A page that takes a file is made to take one. No address under the admin's path takes a form with a file in it
(`multipart/form-data`) unless its route was made for files: anywhere else such a form is answered `415` from its
headers, whoever sends it (see "Files"). One call on the route makes it one that takes files:

```rust
app.admin().routes(|route| {
    otwdesign_admin::takes_files(route.post("/reports/import", import), 5, "import_reports");
});

async fn import(request: Request) -> laravel::Result<Response> {
    // The form has arrived by now, and that took as long as its sender made it take.
    let Some(arrived) = otwdesign_admin::Access::of(&request) else {
        laravel::abort!(403);
    };
    if !arrived.now::<User>().await?.can("import_reports").await? {
        laravel::abort!(403);
    }
    // …
}
```

`takes_files` names the route's limit, 5 MB here, and puts in front of the handler what a resource's upload
address has in front of it. A form sent there is read for a signed-in person who may enter the admin and holds
`import_reports`, when the request proves where it comes from in a header (see "Files": a form with its token in
a field alone is refused), and up to the limit. Everyone else is refused with none of it written. A form on its
way holds one of the places a copy has for uploads on their way, from the same count as a resource's upload
address: two for one person and `ADMIN_UPLOADS_AT_ONCE` for a copy, and one that finds no place is answered `429`
with `Retry-After: 1` at once, with none of it read. The framework reads a request's body, a form's files included, before a handler is called,
so the handler asks who is sending once more, as above, before it does anything with the file. A route that
only names a limit (`LimitUploads`) was not made to take files, and takes none.

A page that decides something an open session shouldn't can ask for the person's password again, as the Users
screen does:

```rust
if let Some(confirm) = otwdesign_admin::confirm::required(&request, "/admin/reports")? {
    return Ok(confirm.into_response());   // back to /admin/reports once the password is typed
}
```

That call is for a page added with `routes`, behind the admin's door, and for no other: on a route of the
application's own outside the admin (in its `web` group, say) it asks for the password every time, because what a
typed password is held against is the account the admin's door let the request in as. It also writes down where to go
back to. To know only whether the password was typed lately, on a page that is there either way, ask
[`confirm::is_typed`](#a-card-with-buttons-and-a-record-that-is-looked-at), which writes nothing down.

A script has the password typed on the page it belongs to, so that nothing that stands there is lost. Its route says that
it is needed, with the status that Laravel has for it:

```rust
use laravel::http::StatusCode;

if !otwdesign_admin::confirm::is_typed(&request) {
    let why = json!({ "message": "Type your password to clear the floor." });
    return Ok(Json(why).into_response().with_status(StatusCode::LOCKED));   // 423
}
```

The script asks for it in a field of its own, sends it to the admin's `confirm` as JSON, and asks for JSON:

```js
const typed = await fetch('/admin/confirm', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', Accept: 'application/json', 'X-XSRF-TOKEN': token },
    body: JSON.stringify({ password: field.value }),
});
```

`204` says that it is theirs: it counts for fifteen minutes, as one typed on the admin's page does, and the script sends its
first request again. `422` says that it isn't, or that there were too many tries, and its `message` says which. The
floor plan of the example site does this (`site/resources/floor/files/plan.js`).

### A page of your own

A report, an import, a tool: what isn't a list of records and isn't a setting. Say what is on it, and the admin draws it
under its bar and beside its menu:

```rust
use otwdesign_admin::{AdminPage, Answer, Asks, Button, Card, Field, Invalid, Press};

struct Sales;

impl AdminPage for Sales {
    fn slug(&self) -> &str { "sales" }              // {admin}/sales
    fn label(&self) -> &str { "Sales" }             // in the menu
    fn title(&self) -> &str { "Sales this month" }  // over the page and on the browser's tab
    fn capability(&self) -> &str { "see_sales" }

    async fn show(&self, _: &Request) -> laravel::Result<Card> {
        let sold = this_month().await?;

        Ok(Card::new()
            .row("Orders", sold.orders.to_string(), None)
            .row("Takings", sold.takings, None)
            .field(Field::email("to", "Send it to"))
            .buttons([Button::new("send", "Send the report").primary()]))
    }

    // Unless the page says otherwise, a button takes a password typed in the last fifteen minutes.
    fn asks(&self, _: &str) -> Asks { Asks::Never }

    async fn press(&self, request: &Request, press: &Press) -> laravel::Result<Answer> {
        match press.action() {
            "send" if press.value("to").is_empty() => {
                Ok(Answer::refused(Invalid::field("to", "Say who gets it.")))
            }
            "send" => {
                send(press.value("to")).await?;
                Ok(Answer::done("Sent."))
            }
            _ => laravel::abort!(404),
        }
    }
}

app.admin().capability("see_sales", "See the sales");
app.admin().page(Sales).icon("chart").order(60);
```

`page` returns the page's item in the menu, which shows for whoever holds the capability. The application doesn't start
when the capability isn't registered, or when the address is that of another page, of a list or of the admin's own.

What a page shows is a card, the one a list and a person's page have (["A card with buttons"](#a-card-with-buttons-and-a-record-that-is-looked-at)
has all of it): rows, texts, fields and buttons, and no script and no HTML of yours. Before `show` or `press` is called
the admin has seen that the person may be on the page, and with `managers_only` that they manage users. What was sent to
`press` is the page's to judge: the action may be one no card had. Make a change inside `Access::manage` or
`Access::made_within`, and ask `Access::now` there once more for the capability: the request may have been long on its way.

- **`?` in the address** is `show`'s to read: `{admin}/sales?month=5`, from a link of your own, say. A button pressed
  there is answered with the page as it stands at that address.
- **`abort!(403)` and `abort!(404)`** in `show` are what the visit is answered with. When it fails in another way, panics
  or takes longer than five seconds, the page says that this part can't be shown, and the log says why. A press has twenty.
- **`Answer::to_list`** has no list to go to from here. It is the same as `Answer::done`.

**What a card can't draw**, a table with six columns or a map, is HTML of your own in the same frame. It is a route's
answer, and beside it stand the item in the menu and the files the page needs:

```rust
use laravel::view::{data, view};
use otwdesign_admin::{Framed, authorize, framed};

app.routing().assets("shop", laravel::embed!("dist"));
app.views().namespace("shop", laravel::embed!("resources/views"));
app.admin().menu("Sales map", "sales-map").capability("see_sales");
app.admin().routes(|route| {
    route.get("/sales-map", map);
    route.get("/sales-map/{year}", map_of);        // marks the same item in the menu
});

async fn map(request: Request) -> laravel::Result<Framed> {
    authorize(&request, "see_sales").await?;
    let shops = Shop::query().get().await?;
    let html = view("shop::map", data! { shops }).render()?;

    Ok(framed("Sales map", html).style("shop", "map.css").script("shop", "map.js"))
}
```

```html
<!-- resources/views/map.html: a name with a `<` in it is shown as it was typed. -->
<ul>{% for shop in shops %}<li>{{ shop.name }}: {{ shop.takings }}</li>{% endfor %}</ul>
```

- **The HTML goes out as it is.** So `framed` takes what a view rendered, whose template escapes what it is given, and
  no plain text: `framed("Hello", format!("<p>{name}</p>"))` doesn't compile. HTML that nobody but the package wrote is
  handed over as `Html::raw(..)`, and there no name and no other text from the database belongs in it. The title is
  always text.
- **A script is a file of the package's**, a JavaScript module whose default export is a function. The admin goes from
  page to page without loading a new document, so the function is called each time the page is shown, with the element
  that holds the HTML; when it returns a function, that one is called when the page is left. A script inside the HTML and
  an `onclick` don't run: the admin's content security policy says so.

  ```js
  export default function (page) {
      const timer = setInterval(() => refresh(page.querySelector('ul')), 60_000);

      return () => clearInterval(timer);
  }
  ```
- **What would be lost with the page is asked about** when a script says that it holds something. Its function gets a second
  argument for that:

  ```js
  export default function (page, { unsaved }) {
      const name = page.querySelector('input');
      name.addEventListener('input', () => unsaved(name.value !== name.defaultValue));
  }
  ```

  From `unsaved(true)` to `unsaved(false)` the admin asks as it does for
  [a form of its own](#leaving-a-form-with-something-typed-in-it): at a link, at Log Out and at a step back or forward, and the
  browser at a reload, a closed tab and another address. Each script of a page has its own word, and the page goes without a
  question once none of them holds anything. The word ends with the page. A form of the page that is sent asks nothing; a script
  that sends one calls `requestSubmit()`, since a browser tells nobody of `submit()`.
- **A place behind the `#` is the page's own**: `<a href="#part">`, or one that a script puts into the address. Going to it, and a
  step back or forward from one to another, leaves the page as it stands, with what was typed in it, and asks nothing. A script
  hears `hashchange` for it, as on any page, and for no step that leads to another page.
- **A stylesheet counts while the page is shown**, and for no other page. The admin's own classes are there to use:
  `button button-primary`, `form-table`, `wp-list-table widefat striped`, `notice notice-success`.
- **A form in it** posts as any form does, with `{{ csrf_field() }}` in it, to a route of yours, which redirects back.
  The route asks for the capability, and right before the change once more with `Access::now`, as a button's `press` does.
  What it did is said over the next page: `Notice::success("Saved.").on_next_page(&request)?`. One that takes a file is
  made with `takes_files`, as above.
- A file that nothing serves is left out, and the log names it.

The example site has one of each: a stationery cupboard (`site/src/cupboard.rs`) and a floor plan
(`site/src/floor_plan.rs`). The cards are drawn by `panels.js`, the HTML is put into its place by `frame.js` (2 kB), and
only these pages fetch them. An application without such a page has no route, no query and no byte of page data more; with
one, every page carries its item in the menu, some 60 bytes.

## Adding to signing in, to Profile and to settings

Four places are open to any package, beside a menu item, a page and a list of records of its own: a step after the
password, a section on Profile and Edit User, a box on the Dashboard, and a settings screen. For each the package gives
data and answers, and the admin draws the page, asks for the password, checks who is asking, and holds the locks. No
script, stylesheet or HTML of a package's is on any of the four, so the content security policy stays as it is. The file
that draws them, `panels.js` (21 kB; 8 kB gzipped), is fetched by the pages that show one and by no other, and an
application whose packages add none has no route, no query and no byte of page data more.

The example site has a user of each that is nobody's idea of what they are for: a watchword
(`site/src/watchword.rs`), a signature (`site/src/signatures.rs`), the weather (`site/src/weather.rs`) and reminders
(`site/src/reminders.rs`).

### A step after the password

```rust
use laravel::db::{self, col};
use otwdesign_admin::{Checked, Person, RegistersAdmin, SignInStep, Visit, Way, Ways};

struct Watchword;

impl SignInStep for Watchword {
    fn name(&self) -> &str {
        "watchword"
    }

    /// The ways this person can pass. None: they are let in on their password.
    async fn ways(&self, person: &Person, _: &Visit) -> laravel::Result<Ways> {
        Ok(match word_of(person.id()).await? {
            Some(_) => Ways::of([Way::new("word", "Your watchword", "Type your watchword.")]),
            None => Ways::none(),
        })
    }

    /// The query for whether somebody may be asked by now: whoever has set a word.
    fn may_ask(&self, user_id: &str, _: &Visit) -> Option<db::Builder> {
        let user: i64 = user_id.parse().ok()?;

        Some(db::table("watchwords").filter(col("user_id").eq(user)))
    }

    /// Whether what they typed is right. A code that works once is used up here.
    async fn check(&self, person: &Person, _way: &str, code: &str, _: &Visit) -> laravel::Result<Checked> {
        Ok(word_is(person.id(), code).await?.into())
    }
}

app.admin().sign_in_step(Watchword);
```

The step says by which ways a person can pass and judges what they typed. A way that sends a code is marked
`.sends()`, and the step sends it in `send`, which answers `Sending::Sent` or `Sending::Refused("Wait a minute …")`.
`Ways::remember_for(30)` puts the box "Don't ask again on this device for 30 days" on the page, and `remember` is
then told a checksum that only that browser can bring; `Visit::browser` brings it back at the next sign-in, until the
person has a new password. `Person` has the id, the name, the address and, when asked, the ids of the roles.

`check` answers `Checked::Right`, `Checked::Wrong`, or `Checked::Refused("Try again in an hour.")` for a code it didn't
look at. Somebody who needs a code and can't get one now is `Ways::closed("…")`: they stay outside, and the page shows
those words, so say who can help. `Ways::say("…")` puts words under the page's form, about a way that is out of order.

The rest is the admin's:

- **At the admin's sign-in page** a right password signs nobody in. The session holds who is signing in, for ten
  minutes, and the person is sent to `{admin}/login/code`. Until a code is right there is no user in the session, no
  cookie that remembers the sign-in, and no `LoggedIn` event. The first way is sent at once when it is one that sends.
  A new password, or the right to enter taken away, ends the wait.
- **At the admin's door** every address under the admin's path but the sign-in's own asks whether the session has
  passed: pages, forms, uploads, answers to scripts, and the routes packages add. So a session the application opened
  itself (its own page named in `ADMIN_LOGIN`, a link in a mail, its cookie that remembers a sign-in) is sent to the
  code page first, and a script gets a `401`. It is the admin's door and no other: the application's own pages take
  such a session as they did. Signing out is open to whoever waits.
- **A pass** is in the session, for the account it was given to, with the password it had, until that sign-in ends or the
  step says that [it counts no more](#when-a-code-counts-no-more). Someone the step asked nothing of is asked about again a quarter of an hour later, at
  their next request, so a person who sets a way up, or whose role needs one from now on, isn't left out for the life
  of a session.
- **Before a change** to a user, a role, a setting, or anything on the person's own Profile, the step is asked about such a
  session again, behind the change's own locks: a session from before somebody set a way up changes nothing without a
  code. An open page stays as it is and says so ("Signed out while a form is open"), any other form is sent to the code page, a
  script gets a `401`, and a step that can't answer is a `503`. That is the step's own statements, for a session it asked
  nothing of, on a change. A session that typed a code is asked there only once that code counts no more.
- **Before a package's change** (`Access::now`, so posts, pages and files too) such a session is asked about as well.
  Each step gives a query for it in `may_ask`, which finds a row wherever somebody may have to type a code. The query
  goes along in the statement that reads the person again, so it costs nobody a statement, but where the users aren't
  on the default connection. `ways` is asked only where it finds something. The change holds a place among all
  packages' changes meanwhile, so the query is one that is as quick as a look by a key, and a step whose codes are
  another service's keeps whom that service has something of in a table of the site's. Where the query itself fails,
  as with its table missing, reading the person fails with it: a `500` with the database's error in the log, and the
  change isn't made. What the query doesn't see, such as a role that needs a code from now on, waits for the quarter
  of an hour at a package's change.
- **Remember Me** at the admin's sign-in page remembers the pass with the sign-in: beside the framework's cookie
  stands one of the admin's own (`admin_passed`), made of that cookie, the account's password, its remember token and
  the step's `mark` for the person when the code was typed. It counts only beside that very cookie, and ends with it, with a new password, with signing out and
  when the step gives the person another mark ("ask every browser again"). The mark is asked for when a browser comes back
  with that cookie and no session. A cookie the application's own sign-in made has none beside it, so a session opened by
  that one is asked.
- **Wrong codes** are counted by the admin before the step is asked: five in fifteen minutes for an account, over all
  its sign-ins and all copies of the application, in the cache store, apart from the count of passwords. A right code
  forgives no wrong one. Then no code is looked at and none is sent until the first of the five is fifteen minutes old.
  A browser in which the person typed a right code before has five of its own, so nobody who only has the password can
  use those up. It is known by a cookie for that person (`admin_browser_…`, 400 days), which lets nobody in. A
  way whose codes are random and long is marked `.beyond_guessing()`: its tries are counted by where they come from.
- **That count is only as good as the store it is in.** On the memory store each copy counts alone, and a store that is
  emptied, that drops what it was told or that is replaced by another while it is away counts from the start. And it
  never grows: five in fifteen minutes are 480 a day. A step whose codes can be guessed in time, as six digits can, keeps
  a count of its own in the database as well.
- **On cookie sessions** (`ADMIN_COOKIE_SESSIONS=true`) a copy of the cookie gives no more time and no more tries: the
  moment the wait began is in it, and the count is not. What was said of such sessions under "Security" holds for a
  pass as well: a copy made after it has it too.

**When the step fails.** An error, or no answer in time (five seconds for `ways`, ten for `check`, twenty for `send`),
lets nobody in: the page says that signing in can't be finished right now, the door answers `503`, and the reason is
in the log. A code whose judging failed has used a try up. A code that couldn't be sent leaves the other ways open.
**When it is slow**, the person waits: at a sign-in, at the code page and, in a session it asked nothing of, at one page in
a quarter of an hour and at such a change as is said above. Others wait then too: `ways` is asked behind what that change
holds, a place among the packages' changes or the lock on users and roles. With a `ways` that takes three seconds and sixteen
such saves at once, somebody else's save took twelve seconds in a pool of five connections. In a pool of two it took
twenty-four with eight of them, and a page waited for one such answer; more than eight weren't made, as their time was over.
**When two packages
add one**, the application doesn't start, and says which two.

#### When a code counts no more

Without a word from the step, a session that typed a code goes on for as long as it is used, whatever its person did
since. A step whose people can take trust away, by another word, a phone that is gone or a button "Forget my browsers",
says so with a mark: a short text of a person's that is another one after each such change. It is no secret, and the
admin keeps in each session the one its code was typed under.

```rust
/// What is asked as the person stands now, with the mark in the same read.
async fn ways(&self, person: &Person, _: &Visit) -> laravel::Result<Ways> {
    Ok(match word_of(person.id()).await? {
        Some(word) => Ways::of([Way::new("word", "Your watchword", "Type your watchword.")]).marked(word.mark),
        None => Ways::none(),
    })
}

/// For the rare time it is asked for by itself: when "Remember Me" signs somebody in again.
async fn mark(&self, person: &Person) -> laravel::Result<String> {
    Ok(word_of(person.id()).await?.map(|word| word.mark).unwrap_or_default())
}

/// A row for as long as `mark` is theirs.
fn mark_stands(&self, user_id: &str, mark: &str) -> Option<db::Builder> {
    let user: i64 = user_id.parse().ok()?;

    Some(db::table("watchwords").filter(col("user_id").eq(user) & col("mark").eq(mark)))
}
```

From then on every other session of that person's which typed a code is asked again:

- **before it changes anything**: a user, a role, a setting, their own Profile, and whatever a package changes behind
  `Access::now` or `made_held_within`, so posts, pages, files and autosaves too. The query goes along in the statement that
  each change runs anyway, so a save costs nobody a statement more, but for a site with a `before` callback or wildcards,
  where a save by somebody who typed a code may run one. A save that is on its way is either kept before that change of
  theirs, or refused as a whole;
- **at a page, within a quarter of an hour**: one statement, once the last answer is that old. Until then it reads.

`ways` has the last word. It asks for a code: a page that is opened leads to the code page, and a change is told so; or it has
nothing to ask for any more, and the session goes on as one that was asked nothing. Where the query fails, a page is a
`503` and a change isn't made. Two tabs of one browser are one session, so a code typed in either is one for both.

**The session that made the change** goes on when the step's section says which mark came of it:
`Answer::done("Your watchword is set.").passed().marked(mark)` where the person proved a code by it, and
`Answer::done("Every other browser is asked again.").marked(mark)` where they didn't. A mark makes no pass of a session
that has none. Name the mark that was written, and don't read it again: it may be somebody else's by then.

**A form that is open** in another browser keeps what is typed. Its autosave is refused, the form says that it isn't being
kept and to type the code in another tab, and once it is typed there the next autosave takes all of it. Whoever presses Save
first is told the same, and presses it once more afterwards.

A step that doesn't have the method is asked as before, and `None` from it says "still so" without a statement, for a step
that knows by itself or is switched off. A session from before the step had it is asked once more, since nobody knows what
its code was typed under. The example site's watchword does all of this from memory.

#### Taking a step away from the server

Somebody who lost what they pass the step with, on a site where nobody else can help them, needs whoever has the server. A
package gives them a command for that, with the person's id as its one argument, and the step names it:

```rust
fn reset_command(&self) -> Option<&str> {
    Some("watchword:reset")
}
```

The admin never runs it. `admin:new-password` leaves the step as it is, and with this it says what ends it for this person:
"`watchword:reset 7` takes away what they set up". A step without the method has nothing to write: the command says then
only that the step stays.

#### What is the step's own

What it has to see to: how often it sends, to an address and to a person, since whoever has a password can
ask for a code again and again, with a share of its own for a browser that passed before (`Visit::passed_before`); that
a code works once, also when two requests bring it at the same moment to two copies of the application; to compare in
constant time; that the wait grows while wrong codes come; and what somebody can do when it can't send.

**On the application's own pages** the admin asks for nothing: whoever has the password alone can open them. One that can
take the step away from its owner has to ask by itself. Above all that is a page where people change the address their
codes go to:

```rust
let Some(me) = auth.user().await? else { laravel::abort!(403) };
if !otwdesign_admin::has_passed_sign_in_step(&request, &me).await? {
    // The admin's page that asks for the code, under the admin's own path.
    return Ok(Redirect::to("/admin/login/code").into_response());
}
```

It is `true` where there is no step, for somebody the step asks nothing of, and for somebody who may not enter the admin;
`false` when the step can't answer or the code they typed [counts no more](#when-a-code-counts-no-more), which is asked each
time here, and an error when what the person may do can't be read. A remembered browser whose session has
ended is told `false` too when such a page is the first it opens, since the admin's cookie is sent to the admin alone: the
code page then lets it in without a code.

**When the password came by mail**, a code sent to the same mailbox proves nothing more: whoever reads somebody's mail has
their password by "Lost your password?", and would have the code as well. The admin therefore tells the step where the
password came from, and a step with a way that goes to that mailbox leaves the way out for as long:

```rust
async fn ways(&self, person: &Person, _: &Visit) -> laravel::Result<Ways> {
    let own = Way::new("word", "Your watchword", "Type your watchword.");
    // Asked only where it matters: it is a statement.
    if person.password_came_by_mail().await? {
        return Ok(Ways::of([own]).say("No word can be mailed to you before you have signed in with your own."));
    }

    Ok(Ways::of([own, Way::new("mail", "A word by email", "Type the word we just mailed you.").sends()]))
}
```

It is true from the moment such a password is set, at the admin's page or at one of the application's own that uses the
framework's `Passwords`, until the person passes the step, or until a manager sets a new password for them on the Users
screen. Another password of the person's own doesn't end it, since a page of the application's own may take one without a
code. Where a person has no other way left, the step says who can help: `Ways::closed("Ask somebody who manages users to
set a new password for you.")`. A package's own way to help such a person ends it with
`otwdesign_admin::by_mail::forget(person.id())`, behind whatever that way asks of who uses it, and is told whether there
was anything to end. It is noted while the application has a step, so a password from before the step was added counts as
any other. The example site's watchword (`site/src/watchword.rs`) uses all of it but `forget`.

**When somebody's address changes**, the framework's own `Updated<User>` event tells a package that listens, whoever changed
it through the model. When a manager gives somebody else an address on the Users screen, the admin dispatches
`EmailChangedByManager<User>` as well, inside the same change. In a listener or a command, `Person::of(&user)` is the person
as the step sees them. A package that keeps rows about people and must leave none behind asks first in its transaction
whether they still have an account, which holds the account until that is through. There are three questions, by what the
transaction does:

| The transaction | asks | and until it is through |
|---|---|---|
| writes a row about them that has no foreign key | `person.stays_there()` | they aren't deleted. On PostgreSQL everything else about them may change but the address; MySQL and MariaDB hold all of it |
| writes what is right only while the account is as it is now, such as a code for the address they have | `person.is_there()` | nothing about them changes |
| changes the account itself, or deletes it | `person.is_there_to_change()` | nobody else holds it |

Ask the third before anything else about them: two that hold an account together and then change it end each other, and after
one of the other questions, or after a row that refers to the account, two such transactions refuse each other. None of them
waits for anybody: an application may take its time over a transaction that changes or deletes somebody, and until then they
fail with `otwdesign_admin::Held`. Let go of your transaction then, and make it again after a moment that isn't the same each time (the
documentation of `is_there` has the lines): two that refused each other and come back together do it again. Handed on from a
form's save, a settings screen or a card's button it is a message to whoever sent it: nothing was changed, try it again. A
step that couldn't look at a code for that answers `Checked::Refused` with words for the person: after an error the admin
keeps the try. A listener that removes the rows is registered twice, with `listen_at_dispatch` and with `listen`: inside its
transaction MySQL and MariaDB don't show it what was written since that began.
`Person::holding::<User>(&roles, after, many)` is the people of some roles, a page at a time, for a package whose settings
name roles.

### A section on Profile and Edit User

```rust
use otwdesign_admin::{About, Act, Answer, Button, Card, Field, Invalid, RegistersAdmin, Section};

const LONGEST: usize = 80;

struct Signatures;

impl Section for Signatures {
    fn id(&self) -> &str {
        "signature"
    }

    fn title(&self) -> &str {
        "Signature"
    }

    async fn show(&self, about: &About) -> laravel::Result<Option<Card>> {
        let now = signature_of(about.person().id()).await?;

        Ok(Some(
            Card::new()
                .field(Field::text("line", "Signature").max(LONGEST).initial(now))
                .buttons([Button::new("save", "Save signature").primary()]),
        ))
    }

    async fn act(&self, act: &Act) -> laravel::Result<Answer> {
        // Both come from a browser, and may be anything: the card that was drawn holds nobody to it.
        if act.action() != "save" {
            laravel::abort!(404);
        }
        let line = act.value("line").trim().to_owned();
        if line.chars().count() > LONGEST {
            return Ok(Answer::refused(Invalid::field("line", "That is longer than 80 characters.")));
        }
        let person = act.about().person().id().to_owned();
        act.change(async move { keep_signature(&person, &line).await }).await?;

        Ok(Answer::done("Signature saved."))
    }
}

app.admin().section(Signatures);
```

It stands on everyone's own Profile, and on Edit User for whoever manages users: `about.own()` says which. A card has
texts, notices, rows with a button each, fields (text, address, password, several lines, a tick box, a drop-down), a
box for a code, buttons, a picture of squares such as a QR code, and a list of codes to write down. Any button brings
what is in the fields, and may bring a value of its own (`Button::with`) and ask first (`Button::confirm`). A card with
a field of another kind is a section that fails: a file of the library, say, would come back as an id that nothing had
held to the library.

`act` answers with `Answer::done("…")`, after which the section is drawn as it is then; with `Answer::show(card)`, for
the next thing to fill in or for something shown once, which is in that one answer and kept nowhere; or with
`Answer::refused(Invalid::field("line", "…"))`, which leaves what was typed. An `Invalid` that is returned as an error
is a refusal too. What a button said stands until the next one is pressed, or until the page shows the record anew or
says that it is gone: "The test email wasn't sent" says nothing of the connection as it is after "Connection updated.". A
form that is refused for a field leaves it, since nothing was changed.

- **The password** is asked for before an action when it wasn't typed in the last fifteen minutes, as the Users and
  Roles screens ask. `Section::asks` says otherwise for an action: `Asks::EachTime`, however lately it was typed, or
  `Asks::Never`. On Edit User it is the manager's own. Its tries are the sign-in page's.
- **What is written is written inside `act.change(..)`**: one transaction, which goes to its end once it has begun. The
  admin holds in it what it holds for a change of its own (on Profile the person's row; on Edit User the lock on every
  change to users and roles, the manager's row and the person's), and looks again behind that: whoever has lost the
  right, or whose password was changed in the meantime, gets a `403` and nothing is written. Lock what is the package's own
  after that, always in one order. **It has three seconds**, since others wait behind it: then it is given up, a
  statement that runs at the database server included, and nothing of it is kept. So do what is slow, such as sending a
  mail, asking a service or hashing, before it or after it. A change that was kept is a line in the log: who made it,
  whose it is, the section and the action.
- **The values** are at most twenty texts of a thousand characters. They come from a browser: nothing ties them, or the
  action, to the card that was drawn, so what `act` stores is held to its own rules there, as in the example.

**When a section fails**, or takes longer than five seconds to say what it shows, a line stands in its place and the
page is there; an action has twenty seconds, and an error in one is a `500` that says nothing of why, with nothing of its
change kept. **When it is slow**, the page waits for it: the sections are asked one after the other. **When two
have one id**, the application doesn't start, and says which two titles.

### A box on the Dashboard

What somebody wants to know as they sign in, such as how many letters wait for an answer or that a backup failed, is a
box on the Dashboard. It is a title and a card, as a section is, for whoever holds its capability:

```rust
use laravel::prelude::*;
use otwdesign_admin::{Access, Answer, Asks, Button, Card, CardItem, DashboardBox, Press, RegistersAdmin};

struct Letters;

impl DashboardBox for Letters {
    fn id(&self) -> &str {
        "letters"
    }

    fn title(&self) -> &str {
        "Letters"
    }

    fn capability(&self) -> &str {
        "answer_letters"
    }

    // `request` is the browser's for the boxes, which it makes behind the page. It says whose it is.
    async fn show(&self, request: &Request) -> laravel::Result<Option<Card>> {
        let Some(access) = Access::of(request) else {
            laravel::abort!(403);
        };
        let (waiting, lost) = how_many().await?;
        let waiting = CardItem::new(format!("{waiting} waiting")).icon("email").to("letters?view=waiting");
        let mut card = Card::new().items([waiting]);
        if lost > 0 && access.can("manage_post").await? {
            card = card
                .items([CardItem::new(format!("{lost} came back")).warns().to("letters?view=lost")])
                .buttons([Button::new("again", "Send them again")]);
        }

        Ok(Some(card))
    }

    // Unless a box says otherwise, a button takes a password typed in the last fifteen minutes.
    fn asks(&self, _: &str) -> Asks {
        Asks::Never
    }

    async fn press(&self, request: &Request, press: &Press) -> laravel::Result<Answer> {
        // It comes from a browser, and may be anything.
        let ("again", Some(access)) = (press.action(), Access::of(request)) else {
            laravel::abort!(404);
        };
        // Whoever holds the box's capability gets this far. What this button takes besides is asked as the change is made.
        access.manage("manage_post", "letters that came back", send_again()).await?;

        Ok(Answer::done("They are on their way."))
    }
}

app.admin().dashboard(Letters);
```

- **`Card::items`** is a list of a few words each, beside each other where there is room. A `CardItem` leads somewhere
  with `to`: to a page of the admin by its path there (`letters?view=waiting`), to one of the site by a path that starts
  with `/`, or to a whole `https://` or `http://` address. With any other kind of address (`javascript:`, `data:`,
  `mailto:`), another host behind `//`, a backslash or a control character it is shown as text without a link, and the log
  names the box. It takes an icon of the admin's, or with `warns` a red mark. `Card::row_item` puts one in a line of a
  table, behind a date, say. Any card can have both, and a box everything else that a card can.
- **The page waits for no box.** It says which boxes there are for this person, and the browser then asks for all of them
  in one request, which hands on each as soon as it is there. A box has five seconds. When it fails, panics or takes
  longer, a line in its place says that it can't be shown, and the log says why.
- **When a box is slow, it alone is.** Each is asked in a task of its own, and one box for two people at a time in each
  copy of the application, however many open the Dashboard, and for each of them once: whoever loads the page again and
  again has one of the two places. The others who want it wait for a place, within the same five seconds. A box that was
  asked goes on when nobody waits for it any more, and keeps its place: what it asked of the database goes on there too,
  and the next one would be asked beside it. After thirty seconds it is given up. So a box has two of the application's
  connections to the database, and one whose statements take longer than thirty seconds there leaves two more every
  thirty seconds. Ask for what an index answers, and keep the answer for a while where none does.
- **What the boxes answer gives the browser no session.** The page has just given it one, and when a slow box answers, its
  person may have signed out or in again since. What a box's `show` puts in the session is lost with it on cookie sessions.
- **Who sees what** is asked twice: the admin asks for the box's capability, and what is inside it is the box's own to
  judge. Count no more than the person may open: a number tells of what it counts.
- `show` may answer `None`, and the box is left out. Its title is on the page until then, so a box that mostly has nothing
  to say does better to say that.
- **A button** is a page's: its action, the password, twenty seconds, `Answer`. A change is made inside `Access::manage`,
  which asks for the capability again as it is made. A box without a `press` of its own says that there is nothing to do.
- **Boxes stand in the order they were added**, which is that of the providers. When two have one id, or one asks for a
  capability that nobody registered, the application doesn't start, and says which.

The page of an application without a box is what it was. With one it carries each box's title and one address more, and
runs no statement more; the request behind it runs the two of every admin page and what the boxes ask.

### A settings screen

```rust
use laravel::prelude::Request;
use otwdesign_admin::{Field, Group, Invalid, Person, RegistersAdmin, SettingsScreen, Values, When, role_choices};

struct Reminders;

impl SettingsScreen for Reminders {
    fn slug(&self) -> &str {
        "reminders"
    }

    fn label(&self) -> &str {
        "Reminders"
    }

    fn capability(&self) -> &str {
        "manage_reminders"
    }

    async fn groups(&self, request: &Request) -> laravel::Result<Vec<Group>> {
        Ok(vec![
            Group::new("When")
                .field(Field::checkbox("reminds", "Remind about old drafts"))
                .field_when(
                    Field::number("days", "After how many days").between(1, 365).required().initial("3"),
                    When::is("reminds", "1"),
                ),
            Group::new("Who").field(Field::checklist("roles", "Roles", role_choices(request).await?)),
        ])
    }

    async fn load(&self) -> laravel::Result<Values> {
        read_reminders().await
    }

    async fn save(&self, values: Values, _by: &Person) -> laravel::Result<Result<(), Invalid>> {
        // The admin has judged each value by its field: `days` is a number from 1 to 365.
        write_reminders(&values).await?;

        Ok(Ok(()))
    }
}

app.admin().capability("manage_reminders", "Change when notes remind");
app.admin().settings(Reminders).under("notes");
```

It is at `{admin}/settings/reminders`, and its menu item, which `settings` returns, shows for whoever holds the
capability: here under the notes, with `.under("settings")` under "Settings", and with `.under("appearance")` under
"Appearance" ("Adding to the menu"). A field's default is its `initial` value until something is stored. `field_when`
shows a field for some choices only, of drop-downs and tick boxes that stand before it: `When::is("by", "http")`, joined
with `.and(..)` and `.or(..)`. A field that doesn't show is not judged, and keeps what is stored. `role_choices` gives
the roles by id, so one that is renamed stays chosen. A drop-down that starts on a choice always has one; one that is
neither `required` nor has an `initial` value can be left on "—", which is the empty text. A password is never sent to
the page, and has no value in `save` when it was left empty. The fields are texts, addresses, passwords, several lines,
numbers, colours, drop-downs, tick boxes, times, files of the library and choices that are searched for: a screen with
another kind, which is formatted text or a box of tags, doesn't open, and the log says which field it is.

**A picture, a file, and one of many.** A logo from the library, and the page that visitors see first, among however many
there are:

```rust
use otwdesign_admin::{Field, Group, searched};

async fn groups(&self, request: &Request) -> laravel::Result<Vec<Group>> {
    // The pages this person may see: the one that is stored first, then up to a hundred by what was typed.
    let pages = self.pages_for(request, searched(request, "home").as_deref()).await?;

    Ok(vec![
        Group::new("Your site")
            .field(Field::attachment("logo", "Logo").pictures())
            .field(Field::lookup("home", "Homepage", pages)),
    ])
}

/// Asked before anything is saved, of a page that somebody chose.
async fn allows_choice(&self, request: &Request, _key: &str, value: &str) -> laravel::Result<bool> {
    self.is_offered(request, value).await
}
```

- **A file is its id in the library**, as text, and empty for none. The admin does the rest: it finds the files that are stored
  and shows them, all in one question to the library, and holds one that somebody chose to the library before anything is
  saved. So neither `Library` nor `.shows(..)` is needed, from whichever package the library is. `required`, `disabled`,
  `buttons` and `field_when` work as on any form.
- **Whoever may not see the library has no such field**, and nothing on their page says that there is one. An id that they
  send all the same is refused. A group that has nothing else in it isn't there for them. The same goes for a site without a
  library.
- **A searched choice** is a lookup as a form has it ("One of many, by searching", below). `groups` answers with the choices for
  this request, and offers only what this person may see: a name they aren't shown elsewhere must not be a choice's name here.
  `allows_choice` says whether what came back is one of them. **Its answer is no until the screen writes it.** It isn't asked
  about a choice that stays. One that can be taken away is looked at again in `save`.
- **What nobody touched stays.** Every save is one of the whole screen, so what isn't shown to somebody must not be lost when
  they change something else. A file or a searched choice is sent only once somebody has changed it, and one that isn't sent is
  the one that is stored. `check` and `save` are handed it in `values`, whoever saves, so all of `values` can be stored; a
  message of yours doesn't name such a value.
- **What is stored and can't be shown** is a file that is gone or that the library keeps from this person, and a choice that
  isn't among theirs. The screen says that there is one ("The picture that was chosen here is gone, or it isn't shown to you",
  "A choice that isn't in your list") and never which. It stays until somebody takes another or takes it off.
- **The search** is `GET {admin}/settings/site?lookup=home&s=about` with `Accept: application/json`, and its answer is the
  choices and nothing else, each a pair of a value and a name. It is behind everything that the screen is behind, the password
  included, and loads no settings.
- **When the library can't answer**, the screen doesn't open, and a save in which somebody chose a file isn't made.

Such a screen is drawn by a file of its own, `settings.js` (9 kB; 4 kB gzipped), in the place of `panels.js`, and a file on it by
the `media.js` that every form's own field for a file loads (21 kB; 7 kB gzipped). The library is asked once when the screen is
drawn and holds a file, and once by a save that chose one. No other screen loads any of it or runs a statement for it. Where the
library's pictures come from another site, a click that leads to the screen loads the page as a document, so that its policy can
name that site ("Pictures from another site"). The example site has one of each, which have nothing to do with each other: a
letterhead (`site/src/letterhead.rs`), and who answers the phone (`site/src/phone.rs`).

**The admin keeps no settings.** It has no table of its own, and an application has its own place for them, so `load`
and `save` are the package's: a table, or [`laravel-settings`](https://crates.io/crates/laravel-settings), the port of
Spatie's settings package, whose `load` and `save` they can call. `save` runs in a transaction of the admin's, undone
when it refuses or fails, behind the lock that every change to users and roles takes: two saves come one after the
other, the second finds the settings changed since its form was drawn, and nothing of it is saved. That goes for a password
that is stored too, where `load` gives it, though the page never shows one. The person's right is asked again behind that lock. `save` is told who saves, and a save that was kept is a line in the log: who, and which
screen.

**What takes a while goes into `check`.** It is handed the values before anything is held, has twenty seconds, and says what
is wrong with them as `save` does: whether a service takes a key, say. `load` and `save` have three seconds together behind
the lock, since everybody's change to a user or a role waits there. When they take longer the save is given up, a statement
that runs at the database server included, nothing of it is kept, and the log names the screen.

`asks` says when the person types their password for the screen. `Asks::Lately`, unless the screen says otherwise, is as the
Users screen does it: before the screen opens and before a save, when it wasn't typed in the last fifteen minutes. With
`Asks::EachTime` the form has a box for it and each save takes it, also in an application that switched the confirmation off:
for settings that take a protection away from other people. `managers_only` keeps the screen, and its item in the menu, for
people who manage users: for settings that decide who may sign in.

**When a screen fails**, it is an error page and nothing is saved. **When `groups` or the first `load` is slow**, it alone is,
within the framework's own limit for a request. **When two have one slug**, the application doesn't start. A resource can't be
called `settings` where a package has such a screen.

## Adding a list of records

A resource is a list screen: WordPress's list table, with a search box, sortable columns, paging and bulk actions.
It says what its list looks like and fetches one page; the admin adds the menu item, the route and the controls.
The rows can come from anywhere: a model, an API, a file.

```rust
use laravel::prelude::Request;
use otwdesign_admin::{Action, BulkAction, Column, ListQuery, Listing, Notice, Resource, Row};

pub struct Posts;

impl Resource for Posts {
    fn slug(&self) -> &str { "posts" }              // listed at /admin/posts
    fn label(&self) -> &str { "Posts" }
    fn noun(&self) -> (&str, &str) { ("post", "posts") }
    fn capability(&self, _: Action<'_>) -> &str { "edit_posts" }
    fn columns(&self) -> Vec<Column> {
        vec![Column::new("title", "Title").sortable(), Column::new("votes", "Votes").numeric()]
    }
    fn searchable(&self) -> bool { true }
    fn bulk_actions(&self) -> Vec<BulkAction> {
        vec![BulkAction::new("delete", "Delete").confirm("Delete the selected posts?")]
    }

    async fn list(&self, _: &Request, query: &ListQuery) -> laravel::Result<Listing> {
        let mut posts = Post::query();
        if let Some(search) = &query.search {
            posts = posts.filter(Post::title.contains(search));
        }
        posts = match &query.sort {
            Some(sort) if sort.descending => posts.order_by(Post::title.desc()),
            Some(_) => posts.order_by(Post::title),
            None => posts.order_by(Post::id.desc()),
        };
        let page = posts.paginate(query.per_page).page(query.page).await?;
        let total = page.total();
        let rows = page.into_items().into_iter()
            .map(|post| Row::new(post.id).cell("title", post.title).cell("votes", post.votes))
            .collect();

        Ok(Listing { rows, total })
    }

    // Name every action. The admin has checked that the person may run `action`; a `bulk` that
    // deletes whatever was asked would delete for someone who may only publish.
    async fn bulk(&self, _: &Request, action: &str, ids: &[String]) -> laravel::Result<Notice> {
        let ids: Vec<i64> = ids.iter().filter_map(|id| id.parse().ok()).collect();
        match action {
            "delete" => {
                let deleted = Post::query().filter(Post::id.is_in(ids)).delete().await?;
                Ok(Notice::success(format!("{deleted} posts deleted.")))
            }
            _ => laravel::abort!(403),
        }
    }
}
```

The first click on the header of a sortable column puts the lowest first, and the second turns the list round. Two words
of `Column` say it otherwise, as WordPress's own lists do for a date:

```rust
Column::new("votes", "Votes").sortable().highest_first().numeric()        // the first click: the most votes first
Column::new("date", "Date").sortable().highest_first().opens_sorted()     // the list has the latest first already
```

- `highest_first` is for what people want to see the most or the latest of. A screen reader says "Sort descending." with
  the header.
- `opens_sorted` is for the column that the list stands by where nobody asked for an order: the lowest first, or the highest
  with `highest_first`. Its header shows that, and its first click turns the list round instead of leaving it as it is. It
  changes no order: `query.sort` is `None` as before, and what `list` answers then has to be in the order it says, in each view
  and for a search too. Say it of one column.

The names of columns, fields and bulk actions are lowercase letters, digits and `_`, starting with a letter. The
application doesn't start with a column or a bulk action named otherwise, and a form with such a field answers
`500`. A view's key is a value, not a name: any text does, and the pages show it as text.

A resource whose changes decide who may do what can ask for the person's password, and keep its forms and changes for
people who manage users, as Users and Roles do:

```rust
fn asks(&self) -> Asks { Asks::Lately }
fn managers_only(&self) -> bool { true }
```

- `Asks::Lately` sends whoever hasn't typed their password in the last fifteen minutes to type it first, and then back.
  `confirms_password` is the older way to say the same.
- `Asks::EachTime` takes it with every change: the form has a box for it, a bulk action asks for it, and a script that
  adds a record sends it as `password`. No password typed a moment ago counts for a change, and
  `ADMIN_CONFIRM_PASSWORD=false` doesn't switch it off. Before the form opens it is asked for as `Asks::Lately` asks, for
  what stands on the form. What is wrong with a field is said first, so a slip there costs none of the five tries. It is
  for what a session left open must not change even in the minutes after its owner signed in, such as where the
  site's mail goes. A resource that takes `uploads` can't ask each time, and the application doesn't start.
- `managers_only` answers everyone else with a `403` at every form and every change, before their password is asked for,
  whatever capabilities they hold. The list stays with its capability, and offers them none of it.
- What the list shows, its card included, asks nobody's password. What only somebody who typed it should read belongs on
  the form.

All of that is true when the request arrives. Where a change must not be made by somebody who stopped being a manager a
moment ago, `Access::manage` makes it behind the lock that every change to users and roles takes, and asks again there:
the person is still here, with the password they signed in with, manages users and holds the capability.

```rust
async fn update(&self, request: &Request, id: &str, values: &Values) -> laravel::Result<Option<Result<(), Invalid>>> {
    let Some(access) = Access::of(request) else { laravel::abort!(403) };
    // Anything slow goes here, before the lock.
    let (id, host) = (id.to_owned(), values["host"].clone());
    let what = format!("printer {id}");

    access.manage("manage_printers", what, async move { store(&id, &host).await }).await.map(Some)
}
```

It is one transaction, which goes to its end whether or not the browser is still there. A change that was kept leaves a
line in the log with who made it and `what` changed, so `what` names the thing and holds no secret. Everyone's change to
users, roles and settings waits meanwhile: it has three seconds, is undone after them, and holds nothing but statements
on the database.

An edit form carries a fingerprint of what it shows. Before `update` is called, the admin compares it with what
the form would show now, and a form opened before someone else's change saves nothing. A resource that reads its
record again inside a transaction can compare once more there, where nothing can slip in between:

```rust
use otwdesign_admin::{fingerprint, seen, shown, Invalid};

let fields = self.fields(request, Some(id)).await?;
if seen(request).is_some_and(|seen| seen != fingerprint(&shown(&fields, &values_as_find_gives_them))) {
    return Ok(Some(Err(Invalid::stale())));
}
```

The fingerprint goes to the browser, and it is a plain hash, not a secret: whoever has one can try values against
it for as long as they like. So it is made only of what that person's form shows, which `shown` gives: the fields
`fields` gave them. `find` may hand back more than that, and a change to a field a person isn't shown doesn't make their
open form an old one. For a password it holds a mark of the one that is stored, when `find` gives it (or a hash of it), so
of two people who set one the second is told. The mark is made with `APP_KEY` and has four digits: nobody can try passwords
against it, and in one case of 65,536 another password has the same.
A save that carries no fingerprint, or an empty one, is taken as it is: a script, or a page loaded before this was
added. The admin's own page always sends one.

A form that comes back with something wrong with it stays as it was typed, and so does its fingerprint, whoever saved the record
meanwhile. It is refused as an old one once it is sent as it should be. What the person sees of that is under "Two people at one
record".

A list can be narrowed by drop-downs above it, beside the bulk actions, as WordPress narrows posts by month and
category. The resource says what there is to choose, for the person asking, and reads what was chosen:

```rust
use otwdesign_admin::Filter;

async fn filters(&self, _: &Request) -> laravel::Result<Vec<Filter>> {
    Ok(vec![Filter::new("author", "All authors", [("3", "Ada"), ("7", "Bob")])])
}

// In `list`: only a filter given above, with one of its own values, is ever in here.
if let Some(author) = query.filters.get("author") { .. }
```

A record that isn't this person's to open, such as someone else's post for a person who may edit only their
own, is the resource's to refuse: `laravel::abort!(403)` from `find`, `update` or `bulk` reaches the person as a
refusal. The admin undoes nothing a resource did before it refused, so a bulk action looks at every ticked record
before it changes the first. A `403` for a record that is there and a `404` for one that isn't tell the two
apart: where a person shouldn't learn that a record exists, answer as for one that doesn't (`None` from `find`
and `update`).

When `bulk` answers `403`, the list stays as it stands, with what is ticked, and says "Sorry, you are not allowed to do this
with all of the posts you ticked.". `laravel::abort!(403, "..")` says it in words of your own. The list says no others: what an
error of another kind says of itself, and what `.context(..)` puts before your words, stands in the log, on the line that says a
change was refused.

The list says beforehand what this person may do with each row, so nobody is offered what is refused:

| The record | In `list` | The row |
| --- | --- | --- |
| Somebody else's, only to be looked at | `Row::new(id).locked()` | no "Edit", no action, no box to tick |
| Acted on and not opened, as a post in the Trash | `.without_edit()` | no "Edit"; its actions and its box stay |
| One action is never run on it, as "Delete" on the default category | `.without("delete")` | that action is gone, and the box too where it was the last one |

"Select all" ticks the rows that have a box. All of it is what the list shows and no more: the refusal is what keeps the
record as it is.

**Records that stand under others**, such as pages and categories, are listed each after the one it is under, with a dash
for every step below the top, as WordPress lists them. Read every record's key and the key of the one it is under, with
siblings as they are to stand, and `TreePage` makes the page that was asked for. The rest is read for that page alone:

```rust
use otwdesign_admin::TreePage;

let keys: Vec<(i64, Option<i64>)> = /* every record's own key and its parent's */;
let page = TreePage::of(keys, query);
let read: HashMap<i64, Chapter> = /* the records whose key is in `page.ids()` */;

Ok(page.listing(|id| read.get(&id).map(|chapter| Row::new(id).cell("title", &chapter.title))))
```

- **A page that begins inside a branch** shows those above it once more, on top. Such a row says "from an earlier page". It
  leads to its own screen, and has no box and no action: "Select all" passes it over, and what is done to a page's rows is
  done to those it holds. In WordPress it has both, on every page it is shown on.
- **Whoever has the list read to them** hears no dashes, and after a title "child of" and the parent's.
- **A record whose parent isn't among the keys is at the top**, and nothing names the parent. So leave out the keys of what
  this person may not see, and the list tells them nothing of it.
- Answer a search, and an order by a column, with a plain `Listing`: what is found stands under nothing there.

It reads as many keys as there are records. Where there can be very many, list them in a line above some number: Posts and
Pages does so above 2,000 pages. A resource that knows its own levels says `Row::level(2)`, and `Row::shown_again()` for a row of an
earlier page. The genres in `site/src/genres.rs` are such a list.

Register it where the menu is filled:

```rust
app.admin().resource(Posts).icon("posts").order(20);
```

### Files: a grid, uploads, an attachment field and "Add Media"

Four building blocks for a resource whose records are files. The media library is a package made of them; any
other package can take uploads the same way. What a browser runs for them is one file of its own, `media.js`
(21 kB; 7 kB compressed), which a page fetches only when it shows one of the four. No other page carries it.

**A row that stands for a file** says so, and the list can then be shown as a grid of tiles, as WordPress's media
library is:

```rust
use otwdesign_admin::Attachment;

fn grid(&self) -> bool { true }      // a plain visit shows the grid; `?mode=list` shows the table

// In `list`:
Row::new(id).cell("title", title).attachment(
    Attachment::new(address, "photo.jpg", "image/jpeg")
        .title("On the beach")
        .alt("Two chairs by the sea")
        .picture(1600, 1200)                                       // a browser draws it
        .size("thumbnail", "Thumbnail", small_address, 150, 150)   // smallest first
        .size("medium", "Medium", medium_address, 300, 225),
)
```

`query.grid` tells `list` that the rows are for tiles or for the chooser, which show the file and the first cell
alone, so a resource can leave out what only the table's other columns need. Nothing of an attachment is drawn as
HTML, and its addresses become a picture's `src` or a link's `href` only when they are `http`, `https` or a path on
this site.

**Sizes that are made after the upload**, as by a queue worker, are named on the row until they are there:

```rust
Row::new(id).cell("title", title).attachment(file).sizes_to_come(["thumbnail", "medium"])
```

"Add Media" then offers each of them as soon as it is made, while the dialog stands open, and chooses `medium` as for any
other picture unless the person chose a size meanwhile. Without it a picture that was just uploaded goes into the text at its
full size, which every visitor then loads. The dialog asks for the file again, `GET {admin}/{slug}/pick?id=…`, answered by the
library's `attachment` for whoever may see the list: only for the picture that is chosen, only while it is chosen, and eight
times in a minute at the most, the first time after a second and the last after twenty more. So name a size that is on its
way and no other. A row that names none is never asked about.

**Uploads.** A resource that says what it takes gets an upload screen at `{admin}/{slug}/new`, a box to drop
files on, in place of a form, and each file is handed to `upload`:

```rust
fn uploads(&self) -> Option<Uploads> {
    Some(Uploads::new(10 * 1024 * 1024).accept(["jpg", "png", "pdf"]))
}

async fn upload(&self, request: &Request, file: &UploadedFile) -> laravel::Result<Result<Row, Invalid>> {
    // Judge the file: its name and the type a browser claims are whatever was sent.
    // Answer with the row of the record it became, or with `Invalid::form("…")`.
}
```

The capability asked is the one for `Action::Create`. Files are sent one at a time to
`POST {admin}/{slug}/upload`, which answers as JSON. What the admin does before `upload` is called:

- **A body is read only for someone who may add to the resource.** The framework reads a request's body, files
  included, before a handler is called, so the admin settles who is asking in front of the handler: a guest, a person
  without the capability and an address that names no resource with uploads are refused with none of the body
  asked for. Which resource an upload is for is the router's answer, not something read out of the address.
- **No address takes a form with a file in it but one made for files.** The framework writes such a form's files
  to the copy's temporary folder as it reads them, for any handler that takes the request and before the handler's
  first line. So under the admin's path a request whose `Content-Type` says `multipart`, in any spelling and by
  whatever method, a `GET` too, is answered `415` from its headers at every address that was not made to take
  files: the sign-in, the admin's own screens and forms, a page an application added, a page that isn't there. It
  is refused in front of the session and of the middleware the application gave the admin, with nothing stored
  for whoever sent it, and whoever sends it. What proves where a request comes from is something a visitor has
  too, since a session and its token are given to anyone who opens the sign-in page, and a limit on how much of
  one form is read bounds each form and not how many are on their way. The addresses made for files are a resource's upload address and a page made with `takes_files` (see
  "Adding to the menu"). The admin's own forms are sent as JSON and are not touched by this.
- **Who this refuses.** Up to 0.1 a form sent as `multipart/form-data` to an address under the admin's path was
  read like any other. Now it is refused there with or without a file in it, whoever sends it, since the refusal is
  made before any of the form is read. A page of the application's own that posts such a form without files
  sends it urlencoded or as JSON instead, and one that takes files is made with `takes_files`. The refusal is
  given from the headers, while a form's file may still be on its way, and the connection is closed. So a
  browser that is sending a file of a megabyte or more may show a lost connection and not the `415` or its
  words (Firefox: a connection that was reset; Safari's engine: that it is offline, or nothing), and over 2 MB
  Chromium shows the framework's own `413` in its place. The same holds for an upload refused because its
  sender's role or session ended meanwhile: where only a lost connection reaches the admin's page, it says that,
  and sends nothing again.
- **At an address made for files, a form proves where it comes from, in a header**: `Sec-Fetch-Site: same-origin`,
  which a browser sends by itself over HTTPS and on `localhost`, or the session's token in `X-CSRF-TOKEN`, or the
  token's cookie in `X-XSRF-TOKEN`, which the admin's own page sends. A header that is there and isn't the
  session's token proves nothing. The admin judges this from the headers, in front of the framework's own check
  for where a request comes from, which reads a whole form to look for a token among its fields when no header
  carries one it can read, a stranger's included. A form that proves nothing is answered `403` with none of it
  written to the temporary folder. A plain HTML form with `enctype="multipart/form-data"` and its token in a
  field, on a site served over plain HTTP under a name that isn't `localhost`, where browsers send no
  `Sec-Fetch-Site`, is refused by this: send it from a script with one of the token headers, or serve the site
  over HTTPS.
- **What is still looked at.** Before it has chosen a route, and so before anything of the admin's runs, the
  framework looks at the fields in front of a form's first file for the method a form may name (`_method`), in
  memory and no further than 64 kB. At an address made for files, once a header has proved where the form comes
  from, the framework looks there again for a `_token` field, and a wrong token in that field refuses the request.
  A right one in a field opens nothing without the header.
- **No more of an upload is read than its own resource takes**, and 64 kB for the form around it, whatever another
  resource takes. An upload that declares a greater length is answered `413` before any of it is read, and one
  that declares none is read that far and no further. The file itself is then measured against `max_bytes`. The
  limit on the route itself, by which the framework answers a declared length before the admin has run, is the
  largest any resource takes, the same at every address of that shape: it tells nobody which resources take
  uploads. It does tell anyone how large the largest file is that some resource takes: a length declared just
  over it is answered `413` and one just under it is not. The upload screen says that size to whoever may add.
- **Who is sending is asked again once the body has arrived**, of the person as they are then. A body takes as
  long as its sender makes it take, so the admin reads the user, their grants and their session again
  (`Access::now`) and hands the file to `upload` only for someone who may still enter the admin and still holds
  the capability: a role or a capability taken away meanwhile, a new password, a deleted account and an ended
  session each end the upload with `403`. An ended session is noticed with `SESSION_DRIVER=database`.
  With `redis`, `memory`, `cookie` or a driver of your own the framework gives the admin no way to ask, and an
  upload that was on its way when its session was ended is still taken. What is asked is whether the session the
  request came in on is still stored, not whether it is still signed in as this person: the admin's sign-out and
  the framework's take the session away, and an application whose own sign-out keeps the session and forgets
  the user in it ends the session there as well, or is not noticed here.
- **What another tab puts in the session while an upload is on its way is written over when it ends.** The framework
  reads the session as a request begins and writes all of it back at the end. So a notice in the other tab may not be
  seen, and a password that was typed again there is asked for once more.
- **An upload that is refused leaves the browser the session it has.** While it was on its way, its sender may have set a
  new password, typed a code or signed out and in again in another tab, and then goes on there. A `401` or a `403` to a
  form with files, at a resource's upload address and at a page made with `takes_files`, gives no cookie of a session
  and takes no "Remember Me" away. Every other cookie of the answer goes on. Three things still end with the sign-in
  page, and signing in once more is all it takes: signing out and in again while an upload is half sent, where the
  sessions are in Redis or in memory, since the upload is taken there; a new password, or signing out and in again, in
  the moment in which a file that was taken is being stored; and a page made with `takes_files` whose form arrives
  whole after its session ended, as from a proxy that collects it first, and is sent to the sign-in page.
- **Where your own code asks again.** `Access::of(request)` is the person as the request arrived, and the
  admin's second look was for the moment it was made. Your own `upload`, like an `update` or a `bulk` that waits
  for a lock or does something slow, asks once more with the same call. The look holds nothing, by design: a
  lock on the person's row, kept to the end of a transaction that also writes a file to a store, made that
  person's other requests wait for the write. So whatever follows the look is done for the person as they were
  at the look, and where you ask decides how long that is. Ask after anything slow and right before the change
  is kept, not before a file's write:

  ```rust
  let stored = store.put(file).await?;                   // 1. the slow part: nothing is decided yet
  let Some(arrived) = Access::of(request) else {
      laravel::abort!(403);
  };
  if !arrived.now::<User>().await?.can("add_files").await? {   // 2. who is sending, as they are now
      store.delete(&stored).await?;
      laravel::abort!(403);
  }
  records.insert(&stored).await?;                        // 3. the change, right behind the look
  ```

  It is asked where changes are written, also where the reads go to a copy of the database (`DB_READ_HOSTS`), and
  what this request reads after it is read there too. What is left is the time between the look and the change:
  someone whose right ends in that moment still has this one change kept. Whoever got a new session id while their
  form was on its way, as from signing in once more in another tab, is refused as well, though they are still signed
  in: sent once more, the form is taken.

  Inside a transaction, what the look can see of a change made meanwhile is the database's to say. On MySQL and
  MariaDB, as they come, a transaction goes on reading what it first read, so a look that is not the
  transaction's first read sees the person as they were at that first read, however late it is asked: there, do
  the slow part before the transaction begins and make the look its first read. After any other read, what somebody lost
  while the change waited for a row isn't noticed: that is up to the seconds you give `access.made_within`, and in a
  `db::transaction` of your own as long as the server lets a statement wait, fifty seconds as it comes. A change that has to hold the
  person's account begins with the look by itself: `access.made_held_within`. PostgreSQL does the same where somebody set it
  to `repeatable read` or `serializable`, and counts from the transaction's first statement: a change made with
  `access.made_within` isn't such a transaction, whatever the site is set to, and one of your own `db::transaction` is.
- **A second limit stands behind the refusal.** Every route under the admin's path that was not made for files
  also names 64 kB as the most the framework reads of a form with files, where the framework takes 16 MB unless
  a route says otherwise. With the refusal in front, no such form gets as far as a reader there.
- **A screen that asks for the password again** (`confirms_password`) asks at both doors: its upload screen sends
  someone who typed it more than fifteen minutes ago to type it, and its upload address answers them `403` at
  once with none of the upload read, and again once the body has arrived when the time ran out meanwhile.
- **Uploads on their way are counted at the door.** An upload holds its file in the copy's temporary folder for
  as long as its body takes to arrive, so a copy lets only so many be on their way at once: two for one person,
  and `ADMIN_UPLOADS_AT_ONCE` (4 unless set) for everyone together. A place is taken once the person is known to
  be allowed there and before anything of the body is kept, and is given back when the request is over:
  taken, refused, given up by its sender or out of time. An upload that finds no place is answered `429` with
  `Retry-After: 1`, in the upload's own JSON, at once. A page sends one file at a time, so one page holds one
  of a person's two places. The count is each copy's own, as the temporary folder is.
- **A refused upload is answered at once, and nothing waits.** Whatever refuses an upload at its door is said
  from the request's headers and the session, with none of the body asked for, and the connection is closed: a
  guest, a person without the capability, a length declared over what the resource takes, a password typed too
  long ago, and no place. A copy waits for the body of an upload it takes, which has a place, and for no other.
  (For one round an upload that found no place was read to its end before it was answered. Nothing counted the
  uploads that were being read that way, and one person's filled a copy's memory.) Measured on the example
  site: one person who held her two places opened 3,000 more uploads, each declaring 3.9 MB and sending 1 MB;
  each was answered `429`, the copy's memory grew by 3 MB in all, its temporary folder held her two files and
  nothing else, and it had two connections open, hers that had places.
- **What a person sees when no place is free.** An answer given this early comes while the browser is still
  sending the file, and browsers differ in what they do with it. So the admin's page deals with it: it notes a
  refusal's status as it arrives, ends a request that has not ended three seconds later, and sends a file again
  by itself, five more times over half a minute, when it knows that nothing of the file was kept: when it was told
  that there is no place (`429`), which is the copy's own word that it took nothing, and when a proxy answered
  `502` while the file was still being sent, which is a proxy's word for a copy that hung up on it, as a copy does
  on an upload it turns away. Run with every place taken and a file of 3 MB, straight at the application:
  Chromium hands the `429` to the page, and Safari's engine hands it on and at times never ends the request. In
  both the line keeps its bar, the file is taken once a place is free, and after the sixth try the line says "Too
  many uploads are on their way. Try this file again in a moment." Firefox reports a connection that was reset
  and no answer, and the line ends at once, as told below for a lost connection; a smaller file has wholly gone
  before the answer, and there Firefox hands the `429` on too (1 kB, 60 kB and 300 kB). Behind nginx
  1.28 with the lines of "A proxy in front", each of the three gets an answer whole: the copy's `429`, and now
  and then the proxy's own `502` in its place. The page takes such a `502` as it takes the `429` only when it
  comes while the file is still being sent. nginx goes on reading a file it has already answered for, so mostly
  its `502` reaches the page once the whole file has gone, and the page, which can't tell that from a copy that
  took the file and went away, ends the line with the word to look. Run with every place taken: for files of
  1 kB, 60 kB and 300 kB every answer was the `429`; for files of 1 MB and 3 MB, 2 of 23 answers in Chromium, 3 of
  19 in Firefox and 3 of 26 in Safari's engine were the proxy's `502`. Six of those eight ended the line that way,
  and two, in Safari's engine, came while the file was still on its way and were tried again. Whether a file is
  still being sent when a `502` comes is the browser's word, and a browser says a file is sent once the machine has
  taken its last byte. Measured on one Mac, with a far side that had stopped reading: a file of 3 MB was taken in
  whole one time in ten, and one of 4 MB never.
- **The page never sends a file again that may have been taken.** That is every upload whose connection was lost,
  whenever it was lost; a proxy's `502` that comes once the whole file has gone; a `503` and a `504`. The answer to
  a file that was stored can be lost on the way, `502` is also what a proxy says for a copy that took a file and
  was gone before its answer, a proxy answers `504` for a copy that is still at work, and `503` is also the
  admin's own answer when an upload's handler runs out of its five minutes, somewhere in its work. The line then
  says "The connection was lost. Look whether this file is there before you send it again.", or for a `503` and a
  `504` "The site can't answer just now." with the same request. For a lost connection the page asks no more than that: what it last heard of how far the
  file had gone can be old by then, and in Firefox a file that was taken and whose connection was lost within
  50 ms looked like one still being sent. Run through a front that let the application take the file and then
  answered `502` in its place, or lost the connection 0, 30 and 500 ms later, with files of 1 kB, 60 kB and 3 MB:
  in Chromium, Firefox and Safari's engine the file reached the application once, and the line said to look.
- **What the page has no say in is a browser that sends a request again by itself.** Chromium and Firefox do, when
  they sent an upload on a connection they had used before and that connection is lost before any byte of an
  answer: through a front that keeps its connections open, let the application take the file and then dropped the
  connection, one file (1 kB, 3 MB) reached the application three times in both and was taken three times, and the
  line said to look; Safari's engine sent it once, and so did all three on a connection of its own. It takes a
  copy that dies between taking a file and answering, and no proxy in front that would answer `502` for it. A
  resource that must not take a file twice says so itself, as it would for a person who drops the same file twice.
- **Someone who was signed out**, or whose access changed, while a file was on its way is told so where the browser
  hands the answer on; in Firefox the page may know only of a lost connection, and says that. An ended session, a new
  password, a code that is asked for by now and a role that was taken are one answer to the page, and the person may be
  signed in again by then in another tab. So it says what is true of all of them, that nothing was kept and what to do
  next, once for the files that were dropped together. "Sorry, you are not allowed to upload files." is the admin's own
  word, for whoever is let in and doesn't hold the capability.
- **What a copy's temporary folder has to hold** is the number of places times the largest file a resource takes,
  and 64 kB each for the forms: four places and files of up to 10 MB are 40 MB. A resource that writes a file
  once more while it works on it, as a package that rewrites pictures may, adds that much again for each place,
  and says so in its own README. A resource whose work on a file outlives the request carries the upload's place
  with it (`UploadPlace::of(request)`), so the file it still holds is still counted. A page made with
  `takes_files` is counted with the uploads, and what it takes is part of the sum where it is the largest.
- **A file that has arrived goes to its store when it is its turn.** What keeps files may hold a database connection for as
  long as the store takes, as Spatie's media library does, which writes the file inside the transaction that records it. So
  a resource's `upload` is called for a few files at a time, and each counts as one of the changes that packages make for
  people (the last column of the table beside `access.made_within`): however slow a store is, the pages have connections
  from a pool of three on. The next file waits in the copy's temporary folder, without a connection, for as long as its
  upload's five minutes last, and is then answered `429` with nothing of it taken. The turn goes with the upload's place, so work that
  outlives the request has both. In it a resource makes its own change as anywhere, with `access.made_within` or
  `made_within`. The handler of a page made with `takes_files` is the application's own and isn't counted: one that writes to
  a slow store does it without a transaction open.
- **Two people can hold all of a copy's places** as it comes: each has two, and a copy has four. For as long as
  their uploads are on their way, everyone else's uploads to that copy are told to come back. They are people who
  may add files there. The log says when every place of a copy is taken, not more than once a minute, with the
  count and with who holds the places: `Admin: every place for an upload on its way is taken in this copy`, and
  `holders`, the ids of the users whose uploads hold them, each with how many. An application that runs requests
  under another connection (`db::using_connection`) finds that connection's name in front, as in `customer/7`. The
  line says nothing of any request. It is written apart from the upload that was turned away, so it does not begin, as other lines of
  the framework's log do, with that request's id, method, path and route. Whoever runs the site then knows
  whom to ask, or whose role to change. More places need a larger temporary folder;
  another copy has places of its own.
- **How long an upload may be on its way.** Two limits end one, whichever comes first. An upload has five
  minutes from its first byte to its answer, where a page has thirty seconds: that is the admin's own limit on
  the route, and the longest a place is held. And the framework ends a body that stops coming
  (`SERVER_BODY_TIMEOUT`, sixty seconds unless set). That second limit is a pace and not a time for the whole
  body: it is what the framework allows, on average, for each 16 kB. So an upload that sends nothing more is
  ended a minute later, and one that has sent most of itself and then sends a byte now and then is not ended by
  it, and keeps its place until the five minutes are over. A slow line needs no setting raised for it: what a
  file needs is to arrive within the five minutes, which for 10 MB is about 270 kbit/s. Measured on the example
  site with a file of 3.9 MB: sent evenly over 280 seconds it was taken, and over 330 seconds it was ended at
  300 with `503`; a file of 3 MB sent evenly over 75 seconds was taken.

The accept list is a help to the person choosing and no check, and neither is the size the page looks at before it
sends a file: `upload` judges each file.

**A proxy in front.** A proxy that buffers request bodies, as nginx does unless told otherwise, writes a body to
its own disk before it hands the request on, at every address and whoever sent it, before the application has
said anything: it keeps what it lets in. A size limit raised for the whole site lets anyone have the proxy store
that much with a request to any address, the sign-in included, and a small limit still lets it store that much
for every connection open to it. So have the proxy keep nothing: it hands every body on as it arrives, and the
application, which answers a form with files from its headers, decides what is read. The proxy's own limit is
then the application's: what the framework takes of a body that is no upload (2 MB unless set), and more only at
the address for uploads and at a page made with `takes_files`. For a body that declares no length (a chunked
one) the proxy has to speak HTTP/1.1 to the application: an nginx that speaks HTTP/1.0 to it, as nginx up to
1.28 does unless told otherwise, keeps such a body whole before it hands it on, whatever the buffering line
says. With the lines below, run on nginx 1.28.3 and on 1.29.8, the proxy kept nothing of strangers' unfinished
bodies, declared or chunked, at the sign-in, at the upload address and at an address nothing serves; without
the two lines for HTTP/1.1, 1.28.3 kept 64 MB of seven chunked ones, all the room it was given:

```nginx
# Everywhere: a body is handed on as it arrives, and nothing of it is written here.
proxy_request_buffering off;
# With these two the line above holds for a body that declares no length as well.
proxy_http_version 1.1;
proxy_set_header Connection "";
# What the application itself takes of a body that is no upload.
client_max_body_size 2m;

location / {
    proxy_pass http://web;
}

# The address for uploads, and no other: the admin's path, one name, and `upload`.
location ~ ^/admin/[^/]+/upload$ {
    client_max_body_size 11m;        # the largest file a resource takes and the form around it
    proxy_pass http://web;
}
```

These lines are about bodies and nothing else: what the site's own proxy hands on beside them stays yours. It has to
hand on the address the browser used (`proxy_set_header Host $http_host;`): in production the framework answers `400`
to a request for any host but `APP_URL`'s, and an application that doesn't know that address takes no visit for a page
that asks for itself ("Pictures from another site").

A page made with `takes_files` gets a `location` of its own in the same way, with its own limit. The admin
answers an upload it will not take, from a guest, from someone who may not add, or when there is no place for
it, before the upload has arrived, and closes the connection. A front that counts such a request as a failure of the copy that answered it must be
told not to: with nginx, `max_fails=0` on the copies (`server web:8000 max_fails=0;`). Otherwise anyone can take
every copy out of use by sending uploads. These lines are the media library's example
(`otwdesign-laravel-media`, `tests/stack/nginx.conf`), which that package's two-copy test runs as it is and
attacks; that package's README says what nginx still does with an answer given while a body arrives.

**An action for one record.** `BulkAction::new("delete", "Delete permanently").confirm("…").on_row()` is also
offered under each row of the table and beside the button that saves on the record's own screen. It runs through
`bulk` with that one id, behind the same checks. It is drawn in red, as WordPress draws "Delete"; one that takes nothing
away says `.plain()`, as "Send password reset" on the Users screen does.

For a record it is never run on, as WordPress never deletes its default category, the resource leaves it off that
record alone. The other actions stay, and so does the action on every other record. A row that has no action left can't be
ticked:

```rust
Row::new(id).cell("name", name).without("delete")   // in `list`: no "Delete" under this row

// And beside the button that saves on the record's own screen. It is asked after `find`, so answer from what
// `find` read.
async fn withholds(&self, _: &Request, id: &str) -> laravel::Result<Vec<String>> {
    Ok(if id == self.default { vec!["delete".to_owned()] } else { Vec::new() })
}
```

Both are what is shown and nothing more. The row can still be ticked with others, and a request can name it all the
same, so `bulk` is what refuses, with the notice that says so.

**A page behind an action.** Some actions want more than a yes: what is to be printed, who gets what is deleted. Such a one opens
a page of yours, a [card](#a-page-of-your-own) for example, in the place of its question:

```rust
fn page_of(&self, action: &str) -> Option<&str> {
    (action == "print").then_some("print-stickers")   // {admin}/print-stickers?ids=3,7
}
```

The page gets the ids of what was ticked, or the one of the row, and does the work itself. It asks what `bulk` asks: who may,
and which of the ids are there. `bulk` can still be sent the action, by a script or by a page that was open before, and does
what it does without your page or refuses it. "Delete" on the Users screen is such an action, and "Move" in the example
site's list of shelves (`site/src/shelves.rs`).

**An attachment field** is a file of the admin's library, by its record's id:

```rust
Field::attachment("cover", "Cover").pictures()             // a picture and no other file
Field::attachment("sheet", "Data sheet").shows(file)       // `file`: the Attachment the value names now
Field::attachment("file", "File").disabled().shows(file)   // a preview and nothing else
```

Its value is the id or empty. "A file of the library, in a form of your own" below says how a package keeps one.
Its buttons say "Select", "Replace" and "Remove"; `.buttons("Set cover", "Replace", "Remove cover")` gives them the
package's own words, as WordPress's box for a featured image has "Set featured image". The first is also the button
that takes a file in the library's dialog.

**The library and "Add Media".** One resource is the admin's library, named where the menu is filled:

```rust
app.admin().library("media");     // the slug of a resource with a grid
```

Whoever may see that resource's list then gets an "Add Media" button above every formatted text, and a way to
choose in every attachment field. The button opens the library in a dialog, with a tab to upload for whoever may
add to it, and puts the chosen file into the text: a picture with its text, in the size and on the side chosen, as
`<img class="alignleft size-medium wp-image-12" …>`, and any other file as a link. The dialog reads the library
from `GET {admin}/{slug}/pick`, which is the list under another address: the same capability, the same search and
filters, the same rows, as JSON. Someone who may not see the library has no button, and that address refuses them.

**A file of the library, in a form of your own.** Any package's form can keep a file of the library: a cover, a
logo, a data sheet. It stores the id of the library's record in a column of its own, nullable and with no foreign
key, and never needs to know which package the library came from or what its tables are. In `fields`, with the id
the record holds now:

```rust
use otwdesign_admin::{Access, Field, Library};

if let Some(access) = Access::of(request)
    && let Some(library) = Library::of(&access).await?          // `None`: offer nothing
{
    let mut cover = Field::attachment("cover", "Cover").pictures();
    if let Some(id) = held
        && let Some(file) = library.attachment(request, &id.to_string()).await?
    {
        cover = cover.shows(file);
    }
    fields.push(cover);
}
```

`find` hands the id on as text, empty for none, and `create` and `update` read it from `values.get("cover")`: absent
when the form had no such field, and then what is stored stays as it is.

- **`Library::of(&access)`** is the library when the application has one and this person may see its list, which is
  what lets them choose from it. It runs no query of its own.
- **`library.attachment(request, id)`** is the file behind an id, an `Attachment`, or `None` when there is none. It
  costs what the library's answer costs, so ask only on a form, and only for an id the record holds. A form with several
  files asks once, with **`library.attachments(request, &ids)`**: a map from each id to its `Attachment`, without those
  that name no file. A page of the site asks for all of its files in one go too, for nobody in particular: see below.
- **The admin holds a new value to the library.** Before `create` and `update` it asks for the file behind the
  value, as the person who saves: an id that names no file, one from someone who may not see the library, and in a
  field of `pictures()` any file that is no picture are refused beside the field ("Choose a picture for Cover from
  the library."), and nothing is stored. The value `find` gave is not asked about, so an author can save a record
  whose picture an editor chose.
- **A save that waits for a lock** decides on what was true when the request arrived. One that must not asks
  `Library::of` again behind the lock, of the person read again there (`access.now()`, above).
- **A deleted file** leaves its id in your column: the library doesn't know who holds one. The form shows the field
  empty to whoever may choose another, and their next save sends it empty. Everywhere else, read an id without a
  file as none.
- **On a settings screen and in a box on another's form** the admin does all of this by itself: give it the field, and
  store the id ("A settings screen", above, and "A picture or a file in a box", below). A section on Profile and a card don't
  take the field, since nothing there would hold its value to the library.
- **A sign-in that waits for its code** (a package's step after the password, above) gets nothing of a file: the
  library's list, the form and the save are behind the admin's door, and `Access::of` is `None` before it.
- **No library, or someone who may not see it:** `Library::of` is `None`, the form has no such field, and a value
  sent for it all the same is dropped, as any value is that names no field of the form. What is stored stays.
- **A library that answers with an error** fails the page, or the save, before anything is stored, and the log says
  why. Pass the error on with `?`. Taken for `None` it would show the field empty, and the next save would take the
  file off the record.

**A file of the library, on a page for visitors.** **Take the ids from your own published records, and never from the
request.** Nobody is signed in there, so nobody's rights are asked: a page that passed on an id from its address would hand
out every file that the library shows to visitors, one number after the other. Look the record up first:

```rust
use otwdesign_admin::Library;

// `/albums/{name}`
async fn album(Params(name): Params<String>) -> laravel::Result<View> {
    let published = Album::query().filter(Album::name.eq(&name)).filter(Album::is_public.eq(true));
    let Some(album) = published.first().await? else {
        laravel::abort!(404);
    };
    let covers = Library::for_visitors(album.cover_id.as_slice()).await?;   // `cover_id` is an `Option<i64>`
    let cover = album.cover_id.and_then(|id| covers.get(&id));

    Ok(view("album", data! { album, cover }))
}
```

- **A list asks once**, with the ids of everything it shows: up to 200, each counted once, and more are an error. The answer
  is a map from the id to its `Attachment`. The library is asked in one go, and the admin asks the database nothing.
- **An id without a file isn't in the answer.** The file was deleted, it can't be reached at the moment, or the library keeps
  it to itself. Without a library there are none. Show the record without a picture then.
- **It is the library that says which files are for everybody**, and one that says nothing shows visitors none ("Being the
  library", below).
- **Escape all of it.** The title is what the library calls the file, often the name it had on somebody's computer.
- **An error of the library's** goes to your page.

**Being the library.** A resource whose records are files can be one, with a few things more than the list it has:

```rust
fn grid(&self) -> bool { true }                      // its rows carry an `Attachment`: what is chosen from

// The file behind an id, for any form that keeps one.
async fn attachment(&self, _: &Request, id: &str) -> laravel::Result<Option<Attachment>> {
    let Ok(id) = id.parse::<i64>() else {
        return Ok(None);
    };
    Ok(File::find(id).await?.map(|file| file.attachment()))
}

// The same for several ids, each with its id: a form with more than one file asks once.
async fn attachments(&self, _: &Request, ids: &[String]) -> laravel::Result<Vec<(String, Attachment)>> {
    let ids: Vec<i64> = ids.iter().filter_map(|id| id.parse().ok()).collect();
    let files = File::query().filter(File::id.is_in(ids)).get().await?;
    Ok(files.iter().map(|file| (file.id.to_string(), file.attachment())).collect())
}

// Which of its own filters lists pictures alone, and that choice's value: for a field of `pictures()`.
fn pictures(&self) -> Option<(&str, &str)> { Some(("kind", "image")) }

// The files behind several ids that anybody may see, each with its id: for the pages of the site.
async fn for_visitors(&self, ids: &[String]) -> laravel::Result<Vec<(String, Attachment)>> {
    let ids: Vec<i64> = ids.iter().filter_map(|id| id.parse().ok()).collect();
    let files = File::query().filter(File::id.is_in(ids)).filter(File::is_public.eq(true)).get().await?;
    Ok(files.iter().map(|file| (file.id.to_string(), file.attachment())).collect())
}
```

- **`attachment`** is asked only for people who may see the list. Answer each of them the same: `None` says that the
  file is gone, and a form that hears it is saved without the file. A file that is there and has no address at the
  moment is an `Attachment` with an empty one, which a form shows by its name; a database that can't be read is an
  error.
  Mark a picture with `Attachment::picture`: that is how a field of `pictures()` knows one. A library that leaves
  the method out answers with an error that names it, the first time a form asks.
- **`attachments`** may be left out: `attachment` is then asked for one after the other. It answers what that does, for the
  same people, and takes up to 200 ids. It isn't `for_visitors`, which leaves out what isn't for everybody.
- **An id is never used again.** Forms may hold the id of a file that was deleted, and would show the new one in its
  place. A key made with the framework's `table.id()` counts on, on SQLite, PostgreSQL, MySQL 8 and MariaDB;
  a number your own code makes from what is there at the moment does not.
- **`pictures`** may be left out: the chooser then asks for every file and shows the pictures among them, so a page
  of it can be short.
- **`for_visitors`** answers without knowing who asks, as there may be nobody. Leave out a file that isn't for everybody, and
  give an address that a visitor's browser can open. Whatever stands in the `Attachment` may be printed on the page. Read all
  of them in one statement, since a page of the site waits for it. Left out, visitors get no file, and the log says so the first
  time that a page asks: a library may hold what only some people are to see, so it has to say yes itself.
- **Then name it** where the menu is filled, `app.admin().library("files")`. The application has one library, and
  the forms of every package choose from it. It doesn't start when no resource has that slug, or when the one that
  has it says no to `grid`: the error names the list and what to add.

`site/src/files.rs` is both in one small file: `Files` is a library kept in memory, and `Covers` a form that keeps
a file and a picture of whichever library there is.

**Pictures from another site.** The admin's content security policy lets pictures load from the application itself
and from nowhere else. A site that is known when the application starts, such as the bucket or the content
delivery network of the disk its environment names, is named then:

```rust
// A site, or a folder of one. The answer says what is wrong with any other address.
admin.pictures_from("https://cdn.example.com").map_err(laravel::Error::msg)?;
admin.pictures_from("https://storage.example.com/my-bucket").map_err(laravel::Error::msg)?;
```

It is named in the policy for pictures and for nothing else: the site as `https://cdn.example.com`, the folder as
`https://storage.example.com/my-bucket/`, which lets through what lies under it. It is in the policy of every
answer from the admin, the sign-in page's included.

**A site that becomes known while the application runs**, such as a bucket an administrator saves on a settings
screen, is named by the resource whose pages show its pictures, for the one answer that is asked for:

```rust
impl Resource for Files {
    // …
    async fn picture_sources(&self, _: &Request) -> laravel::Result<Vec<String>> {
        // Where the files are served from now: a library with places of its own reads them here.
        Ok(vec!["https://storage.example.com/my-bucket".to_owned()])
    }
}
```

The resource is asked for its own pages (its list as a grid or as a table, its upload screen, its add and edit
screens), once the admin has checked the page's capability. The library (`Admin::library`) is asked as well for
any other resource's add and edit screens whose form has an attachment field or formatted text, for a person who
may see the library's list. Someone who may open such a form and may not see the library is told nothing of where
the library's files are served from, as the library's own pages tell them nothing: the library is not asked for
them, and a picture of the library in a text they open is not shown. Nobody is asked for the chooser's rows, for a
page the person may not see or for any other page: the dashboard, another resource's list and the sign-in page
name what `pictures_from` named and nothing more.

A browser takes a policy with a document, so what is said goes into the policy of the page's own document, for
pictures, in a fixed order: the application's own sources, then the library's, then those of the page's own
resource. Nothing of it is kept, in the process or anywhere else: every copy of an application names what the
resource says at that moment, and what it no longer says is no longer named. Asking costs what the method does. A
library that reads its places from the database reads them once for each coming to such a page, and a page for
which nobody is asked reads nothing more than it did. The header has one author: a policy that a page of the
application's own under the admin, or the middleware the application gave the admin, writes under the same name
is replaced by the admin's.

Each address is judged as `pictures_from` judges one (below). One that can't be named is left out, and so is one
that no longer fits (below). Whoever may load the page may load it as often as they like, and the addresses are
the resource's to choose: so nothing is written for either at a level a log keeps, and nothing is counted
anywhere to hold a line back. A log at `debug` is told the resource's name, how many, and why, and nothing of an
address, which may carry a user and a password. What can't be named or does not fit is said where it is decided:
`pictures_from` refuses it while the application starts, and `pictures_fit` says it before a package saves. When
the method fails, the page is answered without its sources, and the failure is an error line of that request.

**One answer names 1,024 bytes of picture sources at the most**: the application's own and a page's together, each
counted with the space in front of it. The policy is a header, and a proxy in front of the application reads an
answer's headers into one buffer: in nginx one memory page unless it is told otherwise, which is 4,096 bytes on
most machines. What an answer of the admin's takes of that depends on where the application keeps its sessions.
Measured on the example site, as nginx 1.29.8 with its default buffers was handed it:

| sessions kept | no source named | every byte of the room used | left of 4,096 |
|---|---|---|---|
| in the database | 1,370 bytes | 2,394 | 1,702 |
| in the cookie itself (`SESSION_DRIVER=cookie`) | 1,914 | 2,938 | 1,158 |

What is left is for what an application adds to its answers. A session kept in the cookie grows with what is put
into it, so its row is the least: the framework notes the address of the last document there, and with the room
full a document whose address was 1,024 bytes long was 4,760 bytes of headers, for which nginx answered `502`.

It is room for twelve sources of 84 bytes. The application's own are held to it when they are named: a site that
does not fit beside those already named is refused by `pictures_from`, which says how much is taken and how much
the site needs, so whoever names it knows at start. What a page names beyond the room is left out: the library's
sources in the order of their spelling, each named when it still fits, and then the page's own resource's the
same way. So the same ones are named on every load. `Admin::pictures_fit` says beforehand whether addresses fit
beside the application's own, so that whatever saves one can refuse it:

```rust
let admin = laravel::resolve::<Admin>().await?;
// Every address the resource would name together, the ones saved before included.
if let Err(unfit) = admin.pictures_fit(addresses.iter().map(String::as_str)) {
    // Not saved: `unfit` says whether one of them can't be named, and which, or that they are too long together.
}
```

For the library's addresses `Ok` means that every page which names the library's sources names all of them,
another resource's form included: they come right after the application's own. For another resource's addresses it
means that the resource's own pages name all of them where the library's files are not shown too, which is its
list, and its forms for someone who may not see the library. On a form that shows the library's files they come
after the library's and are named as far as they still fit: what the library names is asked of it for each
answer, and `pictures_fit` can't know it.

**A page come to from inside the admin.** A browser keeps the policy of the document it loaded, and a click
inside the admin is a visit inside that document: someone who loads the dashboard and goes on to the library
from its menu would still be in the dashboard's document, whose policy names none of the library's sources. So
the admin answers a visit to a page that names a picture source with the framework's own answer for "load this
address as a document": `409`, with the page's own address, path and query, in `X-Inertia-Location`. The resource
is asked before anything of the page is done, the page's script follows the answer before it draws anything, and
the document that arrives names the source. The admin keeps nothing for this, in the application or in the
browser, and no script watches for a picture that was refused. No page is drawn and then loaded again, so nothing
typed, ticked or said in a page is lost to a load: a picture that no policy names, such as one somebody wrote into
a text from another site, is refused where it stands and loads nothing. The load itself is the framework's
script's, as for a page whose script is out of date: it first notes in the tab's session storage whether to keep
the scroll position, and where that storage can't be written it drops the load, so the click does nothing. (Run
by making the write fail, in Chromium, Firefox and Safari's engine; a page that names no source was drawn as ever.)

What it costs is a document where there was a visit, each time someone comes to such a page from another page of
the admin. A page that names no source is a visit as it always was, so a site whose files are all served by the
application itself, or from sites named with `pictures_from`, sees no difference. Timed on the example site, from
the click on the library in the menu to its first picture drawn, ten times each, in Chromium, Firefox and
Safari's engine, with browser and application on one machine (the median, in milliseconds): 44, 43 and 48 for a
library that names no source, drawn by a visit; 58, 67 and 74 for one that names a source, loaded as a document;
and 60, 77 and 85 with the script this replaces, which drew the list, had its pictures refused and loaded the
page afresh. Over a network the difference to a visit is one more request, and a document's own loading with the
admin's scripts in the browser's cache.

**A page that asks for itself again is no such coming.** A list's own search, paging, view links and drop-downs,
and the redirect that follows a save back to its form, are asked for by the page that is already open, in the
document that was loaded for it: they are visits inside it, as they always were (the library's own search on
the example site: 53, 42 and 41 milliseconds, no document). The admin tells such a visit by the browser's word
of where a request comes from, its `Referer`: exactly one, an address of this site's own origin, as the
application itself was asked, with exactly the path that is asked for. Everything else is a coming from
elsewhere: no such header or two, another site, scheme or port, and another path, which one that only begins
like this one, ends in a slash more or is spelled in other capitals is too. The header is the sender's own word,
and it decides nothing but how the sender's own page is loaded: made up, the worst it does is that the sender's
page is drawn inside a document without its picture sources, until they load it again. It has two limits. Where
the word does not arrive, or the application does not know the address the browser used (a proxy that takes the
header off or hands on neither the browser's `Host` nor forwarded headers the application trusts, as the lines
of "A proxy in front" do not by themselves; a `Referrer-Policy` set in front that forbids it), no visit is taken
for the page itself and every coming is a document: more loads, and nothing else. And a document that was loaded
before a source was named, and is then paged or saved in, shows no picture from that source until it is loaded
again, as any tab that was open before.

What waits for a page waits for it either way: the word of a save ("Note updated."), and the word of a save that
was refused because someone else had changed the record, are on the form when it is drawn again, and on the
document where what was done leads to another page that names a source (a file deleted on its own screen, then
the library's list). Where comings are documents, the back button leads through documents, each loaded from the
application again, and a browser puts a form in such a document back as the person left it: a list's search box
and drop-downs may then show what was typed or chosen before leaving, while the list is what its address says.

Two more visits are drawn inside the open page. One that follows a save refused for what was typed (a required
box left empty), where nothing said that the form asks for itself: the form is drawn again where it stands, with
what was typed and what was wrong, since both live in the open page alone and a document would bring back the
form as it was saved. What tells it is the refusal itself, waiting in the session for the next page. And one
whose address, path and query, is longer than 512 bytes, which is not named in a header beside the answer's
others: up to that length the document that follows fitted nginx's default buffer on the example site even with
sessions kept in the cookie and the room for sources full (3,848 bytes). Such a page's pictures from a named
source are not shown until it is loaded as a document. A change is never answered so: a save answers with its
redirect, and the visit that follows the redirect is what this is about.

A lookup's search is answered as it was asked, wherever it says it comes from: its address is the form's with
`lookup` in the query, and it asks for a part of the open page, whose script takes the choices out of the answer
and draws nothing else from it.

Not covered: a page of the application's own (`Admin::routes`) that shows the library's pictures is no resource's
page, and nobody is asked for it. It shows pictures from the sites named with `pictures_from`, and from no other.

**Name the path where there is one.** A bucket that is addressed by a path (`https://s3.eu-west-1.amazonaws.com/my-bucket`,
`https://storage.googleapis.com/my-bucket`, a MinIO server) shares its host with every other owner's bucket. Named
by its host alone, the policy would let a picture from anyone's bucket there load in an admin page, and whoever
may write a picture's address into a text would learn, from their own bucket's log, when someone opened that text
in the admin and from which address. With the path, a picture is let through from that bucket. One limit is the
browser's: after a redirect it holds a picture to the site alone and not to the path, as the policy's own rules say.
A second is the host's. A browser matches the folder against the address as it is written, and a host may read
the same address another way: `…/my-bucket/..%2fother-bucket/x.png` is under `my-bucket/` to a browser, and a
host that reads `%2f` as a slash and follows `..` answers it from the other folder. A plain nginx file server did
so when it was tried; MinIO refused such spellings with `400`. So name a folder only on a host that reads an
address as it is written, or give the library a host of its own and name the host.

The address is read as a browser reads one, and the policy names what it reads as: a host in capitals in
lowercase, a host in another script in its ASCII form (`xn--…`), a scheme's own port left out. What can't be
named is refused, and the answer says why: an address that isn't `http` or `https`; one with a user, a `?` or a
`#`; a host that a policy can't name, which is an IPv6 address or a name with an underscore; a path with
something other than letters, digits, `.`, `_`, `~` and `-` between single slashes; an address with a space, a
`\`, a `%` or a `.`/`..` step in it, which is not read as it is typed. So is a site that does not fit beside
those already named, and a site named after the first page was answered. A refused site doesn't have to stop the application: `pictures_from` only says no, and what the
caller does with that is the caller's. Pictures from a site that isn't named don't show in the admin's pages.

### Add and edit screens

A resource with fields gets WordPress-style form screens: `{admin}/posts/new` and `{admin}/posts/{id}/edit`.

```rust
use otwdesign_admin::{Field, Invalid, Values};

// `id` is None on the add screen. The fields can depend on who is asking and on the record.
async fn fields(&self, request: &Request, id: Option<&str>) -> laravel::Result<Vec<Field>> {
    Ok(vec![
        Field::text("title", "Title").required().max(120),
        Field::select("status", "Status", [("draft", "Draft"), ("published", "Published")]).required(),
        Field::textarea("body", "Body"),
        Field::checkbox("pinned", "Pinned").help("Keep it at the top of the list."),
    ])
}
fn creatable(&self) -> bool { true }
fn editable(&self) -> bool { true }

// The record's current values, or None when it isn't there or isn't this person's to edit.
async fn find(&self, _: &Request, id: &str) -> laravel::Result<Option<Values>> { .. }

// Returns the new record's id, or what is wrong: Invalid::field("title", "That title is taken.")
// What is said of a field that isn't on this form, and Invalid::form("…"), stand above it.
async fn create(&self, _: &Request, values: &Values) -> laravel::Result<Result<String, Invalid>> { .. }

async fn update(&self, _: &Request, id: &str, values: &Values) -> laravel::Result<Option<Result<(), Invalid>>> { .. }
```

**Beside the list.** Records of a few short fields that are added one after another, as WordPress's categories and
tags are, can have their form on the list's own page, at its left (above it on a phone):

```rust
fn adds_beside_list(&self) -> bool { true }
```

There is no screen for adding then, `{admin}/categories/new` leads to the list, and the list has no button to it.
Added or refused, the person stays on the page, the search and the filter they had, and an added record leaves the
form empty for the next. `fields` is asked after `list`, in the same request, so the page costs the queries of both.
Someone who may add and may not see the list still gets the screen, and so does everyone where the resource
`confirms_password` or takes `uploads`. A form with a `rich_text`, an `attachment` or a `lookup` needs a screen of
its own: beside a list it is an error, which the list's page answers with a `500` and names in the log.

**After a save.** The page says "Note added." or "Note updated.", and whoever added a record is back at the list, as with a user in
WordPress. A resource can say more, and can have them go on in the record's own form, as with a post:

```rust
fn opens_added(&self) -> bool { true }

async fn update(&self, request: &Request, id: &str, values: &Values) -> laravel::Result<Option<Result<(), Invalid>>> {
    // .. the record's row is held, and says what it was ..
    if note.status != "published" && values["status"] == "published" {
        say_saved(request, "Note published.");
    }
    // ..
}
```

`say_saved` is called in `create` and `update`, where the resource knows what the record was at that moment, whatever others
saved since the form was opened. The page says it in place of its own sentence. Of a save that is refused or fails nothing is
said. Find out what to say where the record's row is held, and say it when the change is kept: one that is made again
(`tried_within`) could find something else the second time. Called twice, the last words stand. They are plain text. Someone who
may add and not edit goes to the list also where `opens_added` says yes.

**From a script.** `POST {admin}/{resource}` with `Accept: application/json` adds a record as the form does, behind
the same sign-in, the same check that it comes from the site's own pages (send the `XSRF-TOKEN` cookie's value as
`X-XSRF-TOKEN`), the same capability and the same rules, and answers in JSON: `201` with
`{"id": "12"}`, or `422` with what is wrong, as Laravel says it: `{"message": "..", "errors": {"name": [".."]}}`,
where what is about no field is under `_form`. Someone signed out is answered `401`, someone without the capability
`403`, and so is everyone who has to type their password again first. A request without that proof is a `403` too,
with the header `X-CSRF-Error: token-mismatch`, which can also mean that the session has ended. The next page says
nothing of it, neither that a record was added nor what was wrong. "+ Add Topic" (below) is such a script.

Field kinds: `text`, `email`, `password`, `textarea`, `number`, `color`, `select`, `lookup`, `checklist`, `tags`, `checkbox`,
`date_time`, `rich_text` and `attachment` (see "Files" below). `values` holds one entry for each of the
fields the resource gave for this request and for nothing else: whatever else the browser sent is dropped. A field
marked `.disabled()` is shown and never read, and `values` has no entry for it: a resource writes what it is handed and leaves the rest of its record as it is (read with `values.get(..)`; `values["key"]` of a disabled field panics). Where all of them are disabled, and no package has a box there, the form has
no button that saves. `.initial(value)` sets what the add screen
starts with. Each value is trimmed (a password is not, and holds no control character), within the field's length, and
of the field's kind: an email is a plain ASCII address such as `name@host.example` (the one rule the sign-in has
too: it starts with a letter or digit, and its host ends in a name), text holds none of the characters that
embed, override or isolate a direction of reading (U+202A to U+202E, U+2066 to U+2069; the marks U+200E, U+200F
and U+061C, which are part of writing Hebrew and Arabic, are kept), a select is one of its options, a lookup is a line of plain text that the resource checks
(below), a tick box is `1` or empty. A textarea takes 16,000
characters unless `.max(..)` says otherwise. An address in another script goes in a text field, and the resource
judges it. What comes back from an edit form exactly as the record holds it is not judged again, a text or a
choice, so a record from before a rule, or from outside the admin, can still be saved when something else on its
form changes: a select keeps a value that is no option any more (its box shows that value, as itself) until
another is chosen, and a lookup keeps what it held. Changed, each is held to its rule. A text that is longer than
its field takes may be made shorter and may not grow: changed, it can be as long as the record's own and no
longer, in characters and in bytes (a column may count either), so a long text from before a limit is cut down
a part at a time. A new record takes the field's limit. The
admin doesn't try to tell apart two texts that look alike: a name or a title is for people to read, and a resource
that goes by one, as a key, holds it to plain ASCII itself. A password field is required when adding and
may stay empty when editing; its value is never sent to the browser, in no form, and a refused form goes back with
messages only, never with what was typed. `.initial(..)` on a password field does nothing: there is no suggested
password. What any other field starts with reaches the page as that field's value on the add screen and in no
other way, so an edit screen carries none of it.

**A field for some choices only.** `when` shows a field while other fields hold what it says, as the settings screens do:

```rust
use otwdesign_admin::When;

Field::select("by", "Connected by", [("usb", "A cable"), ("network", "The network")]).required().initial("usb"),
Field::text("host", "Address").required().when(When::is("by", "network")),
```

Conditions are joined with `.and(..)` and `.or(..)`, and a second `when` on one field is another "and". What they ask
about is a drop-down or a tick box that stands before the field, and one that doesn't show itself counts for nothing. A
field that doesn't show isn't judged, and has no entry in `values`, as a disabled one hasn't. A choice that is `disabled` counts with what the record holds, so an edit form can show the
fields of a choice that was made for good. A condition on anything else is an error: the form answers `500` and the log
names the field.

**A whole number** (`Field::number`) is what "How many may come" asks for:

```rust
Field::number("room", "How many may come").between(1, 500).required(),

// In `create` and `update`, where the admin has judged it. Empty is a field that was left empty.
let room: Option<i64> = values["room"].parse().ok();
```

Both ends are included, and `max(500)` sets the largest alone. Without either it is 0 to 2,147,483,647, which is what an
`integer` column holds on every database; a field with a larger end needs a `big_integer`. On a phone the box brings up the
number pad.

What the server takes is digits, with a minus where the smallest is below 0. It drops the spaces around them, and hands each
number on in one spelling: `007` is `7` and `-0` is `0`. Everything else is refused beside the field, and nothing is
guessed, since `1,000` and `1.000` are a thousand to one person and one to another: a comma, a decimal (`1.0` too), a space
between the digits, `1e3`, a plus, digits of another script. The words are "Enter a whole number for Room, in the digits 0
to 9." and, past an end, "Room can't be more than 500." More digits than an `i64` holds are past an end like any others. A
number the record holds already is kept while nobody changes it, also where it is outside the range by now.

A box in the browser of the type `number` would do less: it hands a script nothing for what it can't read, so a typed
`1,000` would be saved as an empty field in one browser and as `1000` in another. The admin's box sends what was typed.

A card has no such field, as it has no date: what a card's button brings is a text that nobody has judged. Take a text
there, and read the number in `act`.

**A colour** (`Field::color`) is a box to type it in, with the browser's own picker beside it:

```rust
Field::color("accent", "Accent color").required().initial("#2271b1"),
```

Its value is `#` and six digits from `0` to `9` and `a` to `f`, in small letters, or empty where the field may be left empty. So
what a form hands on can stand in a style as it is, which is how a theme takes one:

```html
<style>:root { --accent: {{ accent }}; }</style>
```

`#1D4ED8` is handed on as `#1d4ed8`. Everything else is refused beside the field ("Enter a color for Accent color, such as
#2271b1."): a name such as `red`, the short `#fff`, `#1d4ed880`, which lets through what is behind it, and `rgb(29, 78, 216)`. That
goes for what the record holds already, too. A text from before a rule is kept while nobody changes it, and a colour isn't: a
record whose column something else wrote `red` into is saved once a colour has been chosen. What you print without a form having
handed it on, you hold to this yourself.

The picker can't show that there is no colour, so it is struck through while the box holds none. It is called "Pick Accent color"
to a screen reader. In Safari the Tab key passes it by, as it does every box of that kind: the box beside it takes all that it
could give. A card has no field for a colour, for the reason it has no number.

**A date and time** (`Field::date_time`) is the browser's own date-and-time box. Its value is `2026-12-22T14:30`
or empty: a day the calendar has and a minute the clock has, in one spelling, with no time zone. The resource
reads it in the site's zone, `otwdesign_admin::time_zone()`, unless it has a reason for another, and says so with
`.in_zone(&zone)`. The page then goes by that zone as well, wherever the person is: whether the button says `Schedule`, and
what time a draft was saved at. Without `in_zone` the button goes by the clock of the person's own computer. On the days when the clocks change
the page reads a time as `DateTime::to_zoned_datetime` does: of one that comes twice it is the first, and one that is
skipped is read as if the clocks hadn't gone forward yet. Years 1000 to 9999 are taken, which a `DATETIME` column holds on every
database; a MySQL or MariaDB `TIMESTAMP` column holds 1970 to 2038 only, and a resource that stores into one
checks the year itself.

**One of many, by searching** (`Field::lookup`) is for a choice among more than a form should carry: a page's
parent among every page, an owner among every user. A select sends every choice with the form. A lookup sends one
page of them, a hundred at most (`MAX_LOOKUP_OPTIONS`), under a search box, and typing in the box asks the form's
own address again for its fields, with the field's key and the text in the query string
(`{admin}/posts/7/edit?lookup=owner&s=ada`). `searched(request, "owner")` gives the resource that text: trimmed,
a hundred characters at most, and a plain line by the rule the field's own value is held to (below). It gives
`None` on an ordinary visit, for another field's search, where `lookup` or `s` is given twice, and for a text
the rule refuses. What was typed elsewhere in the form stays as
it is, the address in the browser doesn't change, and the choice made so far stays on the list by its name, whatever is
searched for next, and also where a condition hides the field and shows it again.

```rust
use otwdesign_admin::{searched, Field};

async fn fields(&self, request: &Request, id: Option<&str>) -> laravel::Result<Vec<Field>> {
    // One bounded query: the record's own owner first, then up to a hundred people this person
    // may be shown, narrowed by what was typed. `%`, `_` and the escape character are escaped.
    let people = self.people_for(request, id, searched(request, "owner").as_deref()).await?;

    Ok(vec![Field::lookup("owner", "Owner", people).required()])
}

async fn allows_choice(&self, request: &Request, id: Option<&str>, key: &str, value: &str) -> laravel::Result<bool> {
    // The value is whatever the browser sent. One query by key: is it someone this person
    // would have been offered? The same condition `people_for` searches under.
    Ok(key == "owner" && self.is_offered(request, id, value).await?)
}
```

Two things are the resource's to do, because the admin can't do them:

- **The choices go to whoever opened the form.** `fields` is given that person's request. Offer only what they may
  be shown, the label as much as the value: a title they aren't shown elsewhere must not be a choice's name here.
  The record's current choice has to be among the choices, first, or the form can't show it by its name.
- **The value that comes back is not held to the choices that were sent.** They were one page of many, and the
  form may have searched since. The admin holds a lookup's value to a line of plain text within the field's
  length (255 characters unless `.max(..)` says otherwise). A plain line, for the value and for the search text
  alike, has no control character (a line feed and a tab are two), no line or paragraph separator (U+2028,
  U+2029), none of the characters that embed, override or isolate a direction of reading (U+202A to U+202E,
  U+2066 to U+2069), and no replacement character (U+FFFD), which is also what bytes that are no text arrive
  as. Everything else is kept, the marks that set a text's direction among them (U+200E, U+200F, U+061C: part
  of writing Hebrew and Arabic), and characters that show nothing, such as a zero-width space. Then the admin
  asks the resource whether the value is a choice,
  and one this person may make: `allows_choice`, before `create` and before `update`, for every lookup that is
  read and holds a value. **Its answer is no until the resource writes it**, and a no sends the form back with
  "Choose one of the options for …" and stores nothing. So a resource that gives a lookup and leaves the
  question unanswered can store no choice at all, which its author sees the first time the form is saved; it
  can't store what was never offered. Answer from what `fields` would offer that person, by the value as it is
  spelled: `07` is not `7`. On an edit form a value sent back exactly as `find` gave it is not asked about,
  because nothing would change: a record may hold a choice its editor wouldn't be offered today, and keeps it.
  The answer is for the moment the admin asks, which is before the resource's own change and outside it: the
  admin holds none of the resource's rows. A choice can stop being one between the question and the write (an
  owner removed, a page this person may no longer see): run with an add that took three seconds and a choice
  taken away one second in, the add stored it. A resource whose choices can be taken away looks again inside its
  change, behind the rows it holds, as it does for `writes_any_html` and `kept_as_stored` below, and answers with
  the same field's error. The same holds for a select or a lookup whose value came back as the record held it:
  what is handed on is the value the admin read when the request arrived, and run with a save that took three
  seconds and someone else's change of that value one second in, the save put the old value back. A resource
  that holds its row compares it there with what the form was drawn from (`seen`, below) and answers
  `Invalid::stale()`.

**A person who may do something**, such as the author of a post among those who may write one: `who_can::<User>("edit_posts")` is the
query of everybody on the Users screen who holds a capability, by a role or directly. It takes one small statement to make, and is
one itself. Narrow it, order it and bound it before you read it:

```rust
let mut writers = otwdesign_admin::who_can::<User>("edit_posts").await?;
if let Some(found) = User::admin_search(&typed) {
    writers = writers.filter(found);
}
let writers = writers.order_by(User::name.asc()).limit(100).get().await?;

// And inside the change, behind the hold on whoever was chosen (`person.stays_there()`):
let may = otwdesign_admin::who_can::<User>("edit_posts").await?.filter(User::id.eq(chosen)).exists().await?;
```

It goes by what is stored. Whom only a rule of the application's own lets do it, a `before` callback for example, isn't among
them. `admin_search` may look at addresses, which not everybody is shown (`list_users`): offer by the name alone where the person
who searches doesn't hold it.

**A lookup in the place of another field** changes what the form showed, and with it the fingerprint that a save is compared with.
A form that was opened before the application was updated would then be refused, with all that was typed. Where `find` still gives
the old field's value, `shown_as` has the save go by that one:

```rust
// The form showed the owner's name before it had a lookup for them. `find` gives both.
fn shown_as(&self, key: &str) -> Option<&str> {
    (key == "owner_id").then_some("owner")
}
```

Such a form sends nothing for the new field, and `update` is handed an empty value: it means the one the record has. A save sees
a change of that field only where the old one's value changes with it: two owners of one name are one to an open form.

A lookup is otherwise a select: `.required()`, `.initial(..)`, `.disabled()` (shown, with no search box, and never
read), `.help(..)`, and the form's fingerprint all treat it the same way.

**On a settings screen** the choices are from its `groups`, and its own `allows_choice` answers for them: see "A settings
screen", above.

**Any number of them** has two fields, drawn as WordPress's Categories and Tags boxes are. A form with either loads
one more file of the admin's, `fields.js` (10 kB; 4 kB gzipped), and no other page does.

```rust
Field::checklist("topics", "Topics", [("1", "News", 0), ("12", "Local", 1), ("5", "Science", 0)]).side("Topics"),
Field::tags("tags", "Tags", "clips/names", 50).max(200).side("Tags"),
```

- `checklist` is a tree of tick boxes: `(value, label, depth)`, in the order they are shown. Its value is the values
  that are ticked, separated by commas (`12,5`), so a value has no comma in it; the page with one that has is an
  error. What is handed on holds only values of the list, each once and in the list's order. Every choice goes with
  the form, so offer only what this person may be shown, and a bounded number of them.
- `checklist(..).adds("topics", "name", Some("parent"))` puts "+ Add Topic" under the tree, as WordPress has "+ Add
  Category", when the choices are records of a resource of the admin's: here the resource `topics`, whose field `name`
  names a record and whose field `parent` says what it is under (`None` for a resource without one). The link opens a
  name, a list of the tree's own choices to put it under, and a button. The new record stands in the tree, ticked, and
  nothing else of the form is sent or changed; it is filed when the form is saved. Adding costs what the resource's
  own form costs, and offering it runs no statement. Where the resource refuses a tree deeper than ten levels, say
  `.levels(10)` after it, and a topic at the tenth isn't offered as a parent.
  - The link is on the form of whoever holds the capability the resource asks for `Action::Create`, and the form of
    anyone else has no word of it. It is also left out where the field is disabled, and where the resource isn't
    `creatable`, takes `uploads` or `confirms_password`. A name no resource has is an error, which the page answers
    with a `500` and names in the log.
  - It is sent where the resource's own form is sent, `POST {admin}/topics`, and goes through the same checks and the
    same `create`. A field the request leaves out has the value the form starts with.
- `tags` is a line to type names in, with suggestions, and the names used most on request. Its value is the names,
  separated by a comma and a space (`rust, wasm`). What is handed on holds up to 50 names here, each once, of up to
  200 characters each, and each a plain line as a lookup's value is. Names that differ in capitals or accents are
  different names to the admin: the resource says which are one.

The names a box of tags suggests come from an address of the package's own, inside the admin
(`{admin}/clips/names` here), added with `Admin::routes`. It is asked with `?lookup=tags&s=ru` from the second
character on, which `searched(&request, "tags")` reads, and without a text for the names used most:

```rust
app.admin().routes(|route| {
    route.get("/clips/names", names);
});

/// `[["rust", 12], ["wasm", 3]]`: each name with how many records it is on.
async fn names(request: Request) -> laravel::Result<Json<Vec<(String, u64)>>> {
    // The routes let in whoever may enter the admin. Who may be told these names is asked here.
    authorize(&request, "edit_clips").await?;

    Ok(Json(match searched(&request, "tags") {
        Some(typed) => suggested(&typed).await?,
        None => most_used().await?,
    }))
}
```

The number sizes a name among the most used, and is read nowhere else: what answers a typed text may say 0 for each
and save the counting.

Give a bounded number of names, and of no record this person may not see, its count among them. As with a select,
a value sent back exactly as the record holds it is kept, whatever it holds. Changed, a tick box that is no choice
any more is refused, a name the record already had is not judged again, and a record that has more names than the
field takes may be saved with as many as it had, so that they can be taken off one at a time.

> **If your package stores a formatted text, read this first.** A formatted text is safe to show only as it was
> written, and a database can store something else than it was sent. A resource with a formatted-text field
> reads back what it wrote, inside the transaction that wrote it, with `stored_as_written(..)`, and says so in
> `checks_what_it_stored` (the code is a few lines below, under "Checking what was stored"). **Until it does,
> every formatted text is refused for that resource, whoever sends it, on every database.** The Content package
> checks on its own transaction.

**Formatted text** (`Field::rich_text`) is written in WordPress's classic editor: TinyMCE, with a toolbar for
headings, bold, italic, lists, quotes, alignment, links, tables, code samples, notes and pictures by address, and a
Visual and a Text tab. Its value is HTML, up to 16,000 characters unless `.max(..)` says otherwise: as many as a textarea takes, because
that many fit a MySQL `TEXT` column (65,535 bytes), the column a migration's `table.text(..)` makes, whatever the
characters. Raise it with `.max(..)` only for a column that holds that many characters at four bytes each, such as
a `MEDIUMTEXT`. The admin doesn't know the column and can't look.

This is about more than a lost ending. A filtered text is safe only whole: everything a browser makes of it is a
tag the filter wrote and closed. MySQL and MariaDB, outside strict mode, shorten a value that doesn't fit where
other servers refuse it, and a formatted text cut inside a tag leaves that tag open on the page: the same author's
next text, printed after it, can finish the tag with a handler of their own, which is a script on the page, for
whoever opens it, from someone whose HTML is filtered. A server outside strict mode shortens a text three ways,
and each was run to that script on MySQL 8.4 or MariaDB 11.4:

- a text longer than its column: a limit raised past a `TEXT` (65,863 characters, cut at 65,535 bytes);
- a column smaller than the field's limit: a formatted text at the default limit in a `table.string(..)` column,
  which holds 255 characters;
- a character the connection's or the column's character set can't hold: on MySQL, a connection the application
  set to `utf8mb3` ends a text at its first four-byte character, an emoji for one, whatever the limit and the
  column.

Strict mode (`STRICT_TRANS_TABLES` or `STRICT_ALL_TABLES` in the connection's `sql_mode`, which both servers
start with) makes a plain statement fail for each of those three. It is not an answer about a text, and two
things were run past it on MySQL 8.4 and MariaDB 11.4 in strict mode:

- a statement with `IGNORE`, which the framework's `insert_or_ignore` is on those servers, stores the text cut
  all the same;
- a column in the character set `tis620` stores a character above U+FFFF as the character its low sixteen bits
  name, without an error or a warning: U+2003C is stored as `<`. One filtered text is then a tag of its
  writer's own, with no cut and no second text.

So nothing a server says about its settings answers for one text, and the admin asks no server anything. There is
one rule, the same on every database and for everyone: **a formatted text is read back where it is written, or
it is not saved.** It asks nothing about who saves. A text that someone who holds `unfiltered_html` saves is
shown beside everyone else's, and it holds what others wrote: an Editor's change to a Contributor's stored text
was run to the same script (MariaDB 11.4 outside strict mode: the text fitted its `varchar(255)` at 250
characters, the Editor put one sentence in front of it, the server kept 255 characters, ending inside the
Contributor's link, and the Contributor's next text finished the tag). A text sent back as the record holds it is
not written and is not read back, nor is an empty one.

**Checking what was stored.**

- **A resource that stores a formatted text reads it back**, after each statement that writes one and inside the
  transaction of that statement, for each formatted text the statement names, and says that it checks in
  `checks_what_it_stored`:

  ```rust
  fn checks_what_it_stored(&self) -> bool {
      true
  }

  // In `create`, inside the transaction that wrote the row `id`:
  if !stored_as_written(tx, "notes", "body", "id", id, &values["body"]).await? {
      // An error ends the transaction, and the database undoes what it wrote.
      return Err(Invalid::not_as_written("body", "Body").into());
  }

  // In `update`, inside its transaction, with the row held (`for update`) as `held`:
  let changed = values["body"] != held.body;
  // ... the update names `body` only when it has `changed`, and then it is read back:
  if changed && !stored_as_written(tx, "notes", "body", "id", id, &values["body"]).await? {
      return Err(Invalid::not_as_written("body", "Body").into());
  }
  ```

  `stored_as_written(tx, table, column, key, id, text)` asks the server for the SHA-256 of what the row holds,
  as UTF-8, and the application holds it against the SHA-256 of the text it was handed: sixty-four plain
  characters come back whatever the text, and no comparison is left to a collation. An `Invalid` handed back as
  the error of `create` or `update` goes to the form like any other refusal: "… was not saved: the database
  could not store this text as it was written …". That is **one statement for each formatted text a
  statement writes, whoever saves, on MySQL, MariaDB and PostgreSQL**, in the resource's own transaction, and
  nothing on any page, nothing for an empty text, nothing on a save that leaves the text out because the row holds
  it already, and nothing on SQLite
  (`tests/written.rs` and `tests/queries.rs` pin each). PostgreSQL is read back too: in a database whose encoding is one of
  the Japanese ones it stores some characters as others (U+00A6 comes back as U+FFE4 in `EUC_JP`). SQLite is
  not: it has one encoding and no length to a column, and `tests/written.rs` hands it each of the cases above.
  The table, column and key are names written in the program: anything but letters, digits and `_` is an
  error.
- **For every other resource the admin refuses the text, whoever sent it**, before `create` and `update`, with
  nothing stored: "… can't be saved as formatted text on this screen yet …", and one line a minute for each such
  screen in the log, at `error`, that names the screen and the two things to add. It runs no statement for that, on any database (`tests/queries.rs` pins it), and looks
  at no connection: only the resource knows where it writes. A resource that keeps its records somewhere that is
  no database answers yes in `checks_what_it_stored` once it has made sure, in its own way, that what it keeps is
  what it was handed.

**The look goes by the statement, and the statement by the row as it is held.** A text the row holds already is left
out of the update: written again, it is read again by the connection of the moment. On MariaDB 11.4 a row that held
U+2003C whole, written again as it stood on a connection whose `collation_connection` was `tis620_thai_ci`, held a
`<` in its place. And a text the update does name is read back, whatever the request sent: somebody else may have
changed the row since the form was drawn, and then the record's own text of a moment ago is a text this save writes.
The Content package does both.

Where the row doesn't hold what was written, the log says so too, at `error`, once a minute for each table and column:
the person who wrote is told on the form, and whoever runs the site learns that a column is too short or that a
connection can't carry a character.

What reading a row back does not see, and so what a resource does not do with a formatted text:

- **a copy a trigger makes** into another table or column: the row is read, not the copy;
- **other rows of the same statement**: one call answers for one row;
- **a table whose engine undoes nothing** (MyISAM): the answer is right, but ending the transaction leaves the
  row as it was written. The resource deletes it, or writes back what it held, before it ends the transaction;
- **a row written outside the transaction that reads it**: a resource that writes first and then opens a
  transaction to check is answered rightly, tells the person the text was not saved, and has nothing to undo:
  the cut row stays. The write and the call are in one transaction.

In strict mode a plain statement with a text that doesn't fit is the server's error before anything is read
back (MySQL's and MariaDB's 1406 for a text too long, 1366 for a character the column can't hold), and the
save fails with that error unless the resource answers it.

A text that reaches a table by any other way than a form of the admin's (an import, a page of the application's
own) is checked by nobody unless whatever writes it does: filter it with `filter_html`, write it, and call
`stored_as_written` in the same transaction.

**A text that ends unfinished** leaves its last tag, comment, style or script open on the page, and whatever the page
prints next is read as part of it: someone's next text can finish it with a handler of their own. So such a text is
refused where it is typed or changed, whoever saves, at an add and at a save, with nothing stored and the text still
in the form: "… was not saved: the HTML that begins with “…” is never finished. Find it on the Text tab, finish it or
take it out, and save again." It names the first characters of what is open, which can stand far above the end: a
forgotten quote takes in everything after it. (The
Visual tab shows such a text without the open piece and everything that piece took in, as a browser does, and once
something is changed there it sends the text that way: finished, and without them. An old text with an open end is
finished on the Text tab.) Three things are taken as they are:

- **a stored text sent back as the record holds it**, however it ends: nobody is kept from changing a title by an
  old text's end, and no save changes such a text by itself;
- **a text with an `<svg>`, a `<math>`, a `<template>`, a `<select>` or a `<frameset>` element in it** (not the name in a
  comment or a value, and not a longer name such as `<svg-icon>`). A browser reads some of what stands inside those
  another way, so its end can't be judged for certain here, and a wrong judgment would keep a whole text out. From someone who writes any HTML it is stored as typed, for its writer to finish; from
  anyone else the filter leaves those elements out, and the open piece with them;
- what reaches the table by another way than a form.

`otwdesign_admin::ends_inside_a_tag(html)` says of any text whether it may end unfinished, as a browser reads it:
inside a tag, an attribute or a comment, on a `<` with nothing after it, or inside the content of an element whose
content a browser doesn't read as markup (`script`, `style`, `textarea`, `title`, `xmp`, `iframe`, `noembed`,
`noframes`, `noscript`, `plaintext`). A text with one of the five elements above in it is read both ways a browser may
read it and named when it ends unfinished in either, so a whole one can be named too: a yes is for a person to look
at, and never a reason to change a text by. (Held against Chromium, WebKit and Firefox on some 245,000 texts
made to be odd: without one of the five, the same answer for each; with one, about 1 in 400 of those a browser
reads on from is not named, and about 1 in 4 of the whole ones is.)

**Texts stored before 0.1.1** were checked by nobody: a package goes through its own tables with that function once
after the update, and a person finishes what it names. The Content package has a command for its entries.

Who may save what follows WordPress:

- **Whoever holds `unfiltered_html` saves the HTML they wrote, as they wrote it**: scripts, styles, frames,
  forms, classes, handlers, anything, as long as its end is finished (above). `admin:install` gives the capability to the Administrator and Editor
  roles, and the Roles screen can give it to another role or take it away. These are people the application
  trusts with its pages: a script one of them saves runs for every visitor of a page that prints the text, an
  administrator signed in to the same site included. Give the capability to nobody you wouldn't give the site to.
- **Everyone else's HTML is filtered when it is saved** (`otwdesign_admin::filter_html`). Kept: `p`, `br`, `hr`,
  `h1` to `h6`, `div`, `span`, `blockquote`, `aside`, `pre`, `code`, `ul`, `ol`, `li`, `dl`, `dt`, `dd`, tables (`table`,
  `caption`, `thead`, `tbody`, `tfoot`, `tr`, `th`, `td` with `colspan` and `rowspan`, and the `scope` of a `th`, which
  says which cells it names), `figure`, `figcaption`,
  the usual ways to mark words (`strong`, `b`, `em`, `i`, `u`, `s`, `strike`, `del`, `ins`, `sub`, `sup`, `small`,
  `mark`, `abbr`, `cite`, `q`, `kbd`, `var`), `a` with `href`, `title` and `target="_blank"`, and `img` with `src`,
  `alt`, `title`, `width` and `height`. A link leads to the web, to mail, to a telephone or to a place on the same
  site, and gets `rel="noopener noreferrer"`; a picture comes from the web or from the same site. The one style
  kept is which side a block's text is aligned to. Four elements keep classes, each of them its own and no other:

  | Element | Its classes |
  |---|---|
  | `img` | How it is aligned (`alignleft`, `aligncenter`, `alignright`, `alignnone`), which of its sizes it is (`size-thumbnail`, `size-medium`, `size-large`, `size-full`) and which record of the library it is (`wp-image-` and a number), as WordPress writes them, one of each at most |
  | `aside`, a note | `note`, and with it `is-tip` or `is-warning` |
  | `figure`, a code sample with the name of its file | `code` |
  | `code` right inside a `pre`, a code sample | `language-` and the name of a language: at most 32 small letters, digits, `+`, `#`, `.`, `_` and `-`, of which the first is a letter or a digit |

  Each is written by the filter when it was typed to the letter. A class is a hook for a page's styles and scripts, so no
  other name is ever written. Anybody who may write here can write these, so a script of the page's that goes by one of them,
  as one that colours code does, reads what anybody wrote. Everything else is left out, and the text inside a tag that is
  left out stays, as in WordPress: a script's source is shown as text, and never run. The form says so under the
  editor to anyone whose HTML is filtered.
- **A part of a list or of a table is kept only right inside what holds such parts**, as the filter itself wrote
  it: `li` right inside its own `ul` or `ol`, `dt` and `dd` right inside its own `dl`, `tr` right inside its own
  `table`, `thead`, `tbody` or `tfoot`, `th` and `td` right inside its own `tr`, and `caption`, `thead`, `tbody`
  and `tfoot` right inside its own `table`. Anywhere else the tag is left out and its text stays: what was sent to
  add items to a page's list, or cells and rows to its table, by writing them bare, adds none. For someone who
  typed items with no list round them it means their texts are stored run together, with nothing put between
  them: `<li>one</li><li>two</li>` is stored as `onetwo` (0.1.0 kept the two items). Put the list round them,
  `<ul><li>one</li><li>two</li></ul>`, as the editor's list button does. Right inside a
  table, a section or a row nothing but such a part is kept, a second `table` included; inside a cell or a caption
  anything is again.
- **What a browser would end by itself, the filter ends first.** A browser ends an item where the next item
  starts, a cell where the next cell or row starts, a paragraph where a block starts, and a heading where the next
  heading starts right inside it. The filter writes those ends itself, so a list or a table typed by hand with its
  end tags left out keeps every item (`<ul><li>a<li>b` is stored as `<ul><li>a</li><li>b</li></ul>`), and
  `<p>a<div>b</div></p>` is stored as `<p>a</p><div>b</div>`. A link inside a link, which a browser ends the same
  way, is left out. So every end tag in a filtered text ends the element the filter wrote it for, and none ends an
  element of the page the text is printed in. That was run in Chromium on 1,200,000 generated texts and in WebKit on 200,000, each
  printed inside a page's own `div`, list item, numbered item, table cell and term's meaning: none changed the
  page's block, list or table. Another 60,000, with notes, code samples and header cells among them, were printed inside a
  page's own `div`, numbered item and table cell in Chromium, Firefox and WebKit, and none changed those either. It is a run,
  not a proof, and it is a promise about a filtered text printed as a block:
  in a `div`, a list item or a cell. Printed inside a page's own paragraph, heading or link, a block in the text
  still ends that element, as it would in any HTML.
- **A text that says nothing is stored as no text**, and doesn't fill a required field: white space, empty
  paragraphs and comments, which is what an editor leaves in an empty text. White space is what Unicode calls
  white space (a space, a no-break space, a line end, an em space and the rest), written as itself, as a numbered
  reference with its `;` (`&#160;`, `&#x00A0;`) or as `&nbsp;`. Two things Unicode calls white space are text all
  the same, because a browser draws them: the ogham space mark (U+1680), which is a stroke (at the very ends
  of a value it is trimmed with all other white space before the admin reads it), and a numbered
  reference from 128 to 159, which HTML reads as Windows-1252 (`&#133;` is an ellipsis in every browser). That is
  all that is promised. A character that shows nothing and isn't white space, such as a zero-width space, is text
  to the admin, and so is any other named reference: a text made of those fills a required field and is stored. For someone who holds `unfiltered_html`, an empty
  element with something written on it is something, and is stored as written: `<div id="map"></div>` for a script
  to fill, `<a name="top"></a>` to link to.
- `ADMIN_UNFILTERED_HTML=false` filters everyone's, the Administrator's included, as WordPress's
  `DISALLOW_UNFILTERED_HTML` does. What is already stored stays as it is.
- **The admin asks who may save any HTML when a form arrives**, of what the request carries, and hands the
  resource a finished text. A resource that reads the person again inside its change, once it holds its rows,
  because a role may have been taken from them while the change waited, asks this again too.
  `Access::writes_any_html()` is that one question, the capability and the setting together. Where it was yes
  when the request arrived and is no now, the text came through on a right the person no longer holds, and the
  change is one to refuse, like a change by someone who has lost the screen's own capability:

  ```rust
  let Some(arrived) = Access::of(request) else {
      laravel::abort!(403);
  };
  let was = arrived.writes_any_html().await?;
  // Inside the transaction, once the rows are held. `now` refuses whoever has signed out meanwhile, has a new
  // password or needs a code now; `Access::for_user` asks for none of these.
  let now = arrived.now::<User>().await?;
  if was && !now.writes_any_html().await? {
      laravel::abort!(403);
  }
  ```
- **A text sent back as the record holds it is handed on untouched**, whoever saves, so that a save of
  something else on the form doesn't take the scripts out of a text someone else was trusted to write. For
  someone whose own HTML is filtered, such a text rests on what the record held when the request arrived, and
  `kept_as_stored(request, "body")` says so. A resource that reads the record again inside its change compares
  that text with the row it holds there and answers `Invalid::stale()` when they differ: someone may have cleaned
  the record while the change waited, and this save would put back what they took out.

  ```rust
  // Inside the transaction, with the row held:
  if kept_as_stored(request, "body") && held.body != values["body"] {
      return Ok(Some(Err(Invalid::stale())));
  }
  ```
- An application installed before this capability existed gets it at its next `admin:install`. Until then nobody
  holds it and everyone's HTML is filtered. A role made to hold everything the Administrator role holds needs it
  too, to go on managing users and roles.

What a resource stores is therefore HTML to print as it is: written by someone trusted with the site's pages,
or written by the filter. Print the title beside it escaped, like any text.

- **The filter reads a text once, front to back.** It builds no tree and calls no HTML parser, so its work grows
  with the length of the text and with nothing else, whatever the text is built like: the longest text a field
  takes is filtered in under 6 ms (under 80 ms in an unoptimised build), and 2 MB, the most the framework reads of a
  request, in about 30 ms, measured on an Apple M2 with the texts that take it longest. Nothing waits for anything else. What makes its answer safe is what it writes, not
  how it reads: text with every `<` and `>` as an entity, and tags it writes itself from the list above, never
  a tag copied from what was typed. Elements are closed in the order they were opened, at most fifty deep.
  A text's length is asked before it is read, and again of what the filter wrote, which can be longer: each link
  is written out with its `rel`.
- Control characters are dropped for everyone; a database refuses some of them.
- **A text that comes back exactly as the record holds it is passed on untouched**, whoever saves. Someone whose
  HTML is filtered can change a title without taking the scripts out of a body an editor wrote. Once they change
  the body, what they save is theirs, and filtered.
- `otwdesign_admin::filter_html(html)` is the same filter, for HTML a package takes from somewhere it doesn't
  trust, such as an import or a comment form. It is safe to call on text of any size. Its answer is safe only
  as it was written, like any formatted text: whatever stores it calls `stored_as_written` after the write, in
  the same transaction, as a resource does ("Checking what was stored" above).
- `otwdesign_admin::read_html(html)` hands out a text's tags and the words between them as a browser reads them,
  for a page that lists a text's headings, sums it up in its first words or writes its addresses anew. A search for
  `<h2` finds one in a comment, in a script and in the text of a picture too. It filters nothing: what it hands out is
  as safe as the text was.
- **The editor is a file of its own**, `editor.js` (1.56 MB; 461 KB once a proxy in front of the application
  compresses it, which the framework itself doesn't), with TinyMCE, its skin and its icons inside. Only a form
  with a formatted-text field fetches it, once, and a browser keeps it; every other page of the admin loads what
  it loaded before. Until it has come, and if it never does, the field is a plain box holding the HTML, which
  saves just the same. It is as tall as the editor, so nothing on the form moves when the editor takes its place;
  someone writing in the box at that moment goes on writing, on the Text tab, with the cursor where it was.
- **The Visual tab runs nothing of the text it is shown**, and doesn't keep everything: TinyMCE takes scripts
  and handlers out of what it shows, and shuts frames. So a text with code in it opens on the Text tab, and the
  Visual tab says, before anything is typed there, that changing the text there removes or changes that code. What a code
  sample shows is text and none of that.
  A text that is opened, looked at in both tabs and saved is saved as it was, to the character: the text changes
  only when the person changes it.

**A screen laid out like WordPress's post screen.** Mark one text field as the screen's title and the add and
edit screens are drawn as WordPress draws a post: the title large at the top, the editor under it, a box for each
other field below, and a column at the side whose first box holds the button that saves. A screen with no title
field stays a table of rows.

```rust
vec![
    Field::text("title", "Title").required().title(),
    Field::text("slug", "Slug").under_title(),          // one line under the title, as a permalink is
    Field::rich_text("body", "Body"),                   // the editor
    Field::textarea("excerpt", "Excerpt"),              // a box of its own in the main column
    Field::select("status", "Status", statuses).side("Publish"),
    Field::date_time("at", "Publish on").in_zone(&time_zone()).side("Publish"),
    Field::select("parent", "Parent", pages).side("Page Attributes"),
]
```

A select at the side can be the status of what the screen saves:
`Field::select("status", ..).side("Publish").post_status("draft", "pending", "published")`. The Publish box then
has WordPress's buttons in place of one: `Save Draft` (or `Save as Pending`) beside `Publish`; `Schedule` when a
date in the same box lies ahead; `Submit for Review` for someone whose choices don't include the published value;
and `Update` alone once the record is published. A published record says `Schedule` as well where its date is moved ahead, which
takes it off the site until then, and one that waits for its date says `Publish` where that is moved into the past. A date that
is emptied counts as the one that is stored. The buttons choose among the values the field offers that
person and nothing else.

The editor itself looks and works as WordPress's classic one, with WordPress's own icons: the Visual and Text tabs at its top right, the
toolbar in one row with a second behind its last button (which the browser remembers), the Text tab's buttons
(`b`, `i`, `link`, `b-quote`, `del`, `ins`, `img`, `ul`, `ol`, `li`, `code`), and the line at the bottom with the
place of the cursor and the number of words. Three buttons stand there that WordPress leaves to plugins: see "Tables, code
samples and notes" below.

What the admin checks before a resource is asked anything:

- The visitor holds `access_admin` and the capability the resource names for the action. Which records they may
  act on is the resource's to decide, in `find`, `update` and `bulk`.
- `query.view` is one of the resource's views (`fn views`), the links above the list that narrow it.
- `query.sort` names one of the resource's sortable columns, `query.search` is trimmed and at most 200 characters,
  and `query.per_page` is the resource's own, at most 200. A page past the end redirects to the last page.
- A bulk request names one of the resource's bulk actions, which the visitor may run, and carries between 1 and
  200 ids, each at most 191 bytes with no control character. The ids come from the browser: the resource decides
  which of them may be acted on, and does what `action` says and nothing else. Who may run the action is asked
  before anything is said about the request: an action the resource doesn't have and one the visitor may not run
  are answered alike, `403`, whatever rows are ticked. A request the framework can read that isn't the bulk
  controls' form (an action that is a list, ids that are one text) is answered on the list as a selection that
  can't be used. A body the framework itself can't read is its own `400`: see "Headers".
- An id in an address is at most 191 bytes, has no control character, and isn't `.` or `..`.
- A row is sent to the page with the cells of the list's columns and no others. A cell no column shows is left
  out, so what a resource puts in a row for its own use doesn't reach a browser; a column is shown to everyone who
  may see the list, so what only some of them may read is not put in a cell at all.

An id is what the browser sent, not what the record is called. MySQL and MariaDB find the record `home` for the ids
`HOME` and `hómé` too, and MariaDB for `home` with a space after it. A resource keyed by text that has a rule about
one record applies it to the record it loaded, by that record's own key, and never to the id it was sent.

Cells are plain text; the page shows them as text, never as HTML. The address uses WordPress's names: `s`,
`orderby`, `order`, `paged`, and `view` for a view.

#### Tables, code samples and notes

Three buttons of the editor write what a handbook needs beside its text. It is plain HTML: a theme draws it with a style
sheet and no script, and it says the same in a feed, in a search and to whoever hears the page. This is all of it, to the
letter:

```html
<table>
<thead>
<tr>
<th scope="col">Name</th>
<th scope="col">What it is</th>
</tr>
</thead>
<tbody>
<tr>
<td>One</td>
<td>The first</td>
</tr>
</tbody>
</table>

<pre><code class="language-rust">let a = "&lt;b&gt;";</code></pre>

<figure class="code">
<figcaption>src/main.rs</figcaption>
<pre><code class="language-rust">let a = 1;</code></pre>
</figure>

<aside class="note is-tip">
<p><strong>Tip:</strong> Read this.</p>
<p>More.</p>
</aside>
```

- **A table** is drawn from a grid. Its first row names the columns, in a `thead`, and "Header row" in the button's menu makes
  it a row like the others (`td` in the `tbody`) and back. Cells that were merged have a `colspan` or a `rowspan`, and an
  empty cell holds a no-break space. No width, border or colour is ever written: how a table looks is the theme's.
- **A code sample** is a `pre` with one `code` in it and nothing else. The class names the language, as Markdown writes it and as
  the scripts that colour code read it; a plain text has none. With the name of a file it stands in a `figure` with the class
  `code`, under that name. It is written in a window of its own, and in the Visual tab it is one thing, as a picture is: a double
  click or the button opens it again. A `pre` that has anything else in it, or on it, is text there as before.
- **A note** is an `aside` with the class `note`. A tip has `is-tip` beside it and a warning `is-warning`. Its first paragraph
  begins with the word for what it is, in `strong`: "Note:", "Tip:" or "Warning:". The word is part of the text, so a theme adds
  none. A note can hold more paragraphs, a list or a sample.

A theme has these to draw: `table`, `th` and `td`; `pre code` and `figure.code figcaption`; `.note`, `.note.is-tip` and
`.note.is-warning`. Whoever isn't trusted with HTML of their own writes all three as well: the filter keeps exactly these
classes (see "Everyone else's HTML is filtered", above).

One of these that stands in a text already, with its line ends as above, stays as it is to the letter, whatever else is changed
in that text. So does what Markdown makes, a `th` that says no `scope` and a sample with a line end before its `</code>`, and a
sample in a language that the window doesn't offer.

#### Leaving a form with something typed in it

As in WordPress, an add or edit form with unsaved words in it asks before it is left. A resource has nothing to do for it, and
neither has a package whose box is on the form: what is typed or chosen there counts too.

- **At a link of the admin's, at Log Out and at a step back** the question is WordPress's: "The changes you made will be lost if
  you navigate away from this page." Whoever stays has the form as it was. After a step back the next one leads where the first
  would have. After a step forward the page that lay in front of the form lies behind it.
- **At a reload, a closed tab and an address of another site or page** only the browser can ask, in words of its own. It does so for
  whoever has touched the page. A step back from a form that the browser loaded as a page of its own, as one with an editor or a
  picture is, is asked about this way too.
- **It asks for words that would be lost, and for nothing else.** Not for a form as it was opened, for something typed and taken
  back, for one's own password in "Your password", for a chosen file that was deleted since, or for HTML that the editor writes
  in its own way. And not after a save. A form that was refused, whose connection was lost or that ran into a limit has its
  words still, and so does one that is on its way to be saved: a link and a step back ask about it. A reload and a closed tab
  don't for as long as it is, since the answer may be a page that the browser loads by itself.
- **It asks also after an autosave.** That is a copy: the record is as it was.
- **The form beside a list** asks where the list is sorted, searched or paged, which would empty it. An action of the list leaves the
  form as it is and asks nothing of the kind, and neither does what is done to the record itself, such as "Move to Trash".
- **Settings screens and cards with buttons don't ask.** A page of a package's own asks when its script says that it holds
  something: `unsaved`, under [Adding to the menu](#adding-to-the-menu).

Chromium, Firefox and WebKit are tested on a desktop. Safari on an iPhone and an iPad is not checked: Apple's browser there may
close a tab without a question.

#### Signed out while a form is open

A session ends, or a code is asked for by now, while somebody still types. Nothing is saved then, and nothing is lost: the page
stays as it is and says what comes first.

| What is missing | What the page says |
|---|---|
| They are signed out | You are signed out, so nothing was saved. Sign in again in another tab, then press the button here once more. |
| [A code](#a-step-after-the-password) is needed first | A code is needed first, so nothing was saved. Type it in another tab, then press the button here once more. |

Behind it stands a link that opens the page for it in a new tab. The autosave, the box that adds a category in place and a
button of a package's section say the same in their own places.

- **It is for a change from an open page.** A link, a step back and a page that is opened lead to the sign-in page, and so does Log
  Out. A page that was opened before an update of the admin is sent there with its change as well: its script knows nothing of
  this answer. So is a form on a page of a package's own HTML.
- **What lies behind the page isn't shown to whoever comes next.** The browser throws away the key to the pages in its history with
  this answer, as it does at the sign-in page, and a step back asks the server. A card that shows more after a password is taken
  away at once; the form stays, and the card is there again after the save.
- **Of a change that was done in part,** as where a bulk action had begun when the code came to be needed, a page doesn't say that
  nothing was saved. It leads to the code page as before.
- **A long text** is answered before it is read. A browser that is still sending it may find the connection closed, where no proxy
  takes the whole request first. The line says then that the connection was lost, and what was typed is there all the same. Forty
  tries of each length, with the browser and the site on one computer: up to 700 kB each browser said what comes first, every time.
  From a megabyte on Firefox and Safari's engine said in some of the tries that the connection was lost, and Chromium in none.

The answer is a `401` with the header `x-admin-asks`: `sign-in`, or `code` where only a code is missing. A script's `401` has it for a
code alone.

#### Two people at one record

Whoever saves second loses nothing. Their save is refused, since it would put back what the other one changed, and the form goes on
as one of the record as it is now, field by field:

- **What they left alone** shows what stands there now, whoever changed it.
- **What they typed or chose** is still there. HTML that the editor writes in its own way is nobody's change.
- **What both changed** holds theirs, with a line that says so at the field. Before the next save the page asks: "Somebody else
  changed Title and Content as well. Save yours in their place?" It goes on asking, through other refusals and other people's
  saves, until the field is saved or holds what stands there now. Where the two changed different things nothing is asked, and both
  changes stand.
- **Fields that belong together stay together**, since a half of each would be something that nobody meant: the fields of one box at
  the side, such as a status and its date or a parent and its order, a field and the one whose choice it shows for (`.when(..)`),
  and all that a package keeps in one box. A package that has two fields of this kind puts them in one box at the side, or in one
  of its own. The server judges the whole form as ever.
- **What the form can't take any more** is left out and named: a field that is gone or closed by now, a choice that isn't offered
  any more.

A line on top says it, with a link to the record as it is now, in a new tab. Where the resource keeps autosaves what was typed is kept at
once, and the link leads to the comparison of the two. A password is typed again, as after every try.

Where the record is gone by then or isn't that person's to change any more, the page stays as it was typed and says that, with the
status it had (`404`, `403`).

**A settings screen** goes on as before: it is drawn anew as things are now, and says that the change is to be made again. Profile does as
a record's form does.

### A card with buttons, and a record that is looked at

What a page has beside its list or its form, such as "Send a test" under the settings of what sends, or "Delete all"
under a log, is a card: the one a section on Profile has, with text, lines, a table, a few fields and buttons.

```rust
use otwdesign_admin::{Answer, Asks, Button, Card, Field, Invalid, Press};

// Under a record's form, or with no id under the list. `None` leaves it out.
async fn card(&self, _: &Request, id: Option<&str>) -> laravel::Result<Option<Card>> {
    Ok(id.map(|_| {
        Card::new()
            .heading("Print a test page")
            .field(Field::text("page", "What it says").required())
            .buttons([Button::new("test", "Print").primary()])
    }))
}

// Unless a resource says otherwise, a button takes a password typed in the last fifteen minutes.
fn press_asks(&self, action: &str) -> Asks {
    if action == "test" { Asks::Never } else { Asks::Lately }
}

async fn press(&self, request: &Request, press: &Press) -> laravel::Result<Answer> {
    match (press.id(), press.action()) {
        (Some(id), "test") if press.value("page").is_empty() => {
            Ok(Answer::refused(Invalid::field("page", "Say what to print.")))
        }
        (Some(id), "test") => {
            print(id, press.value("page")).await?;
            Ok(Answer::done("Printed."))
        }
        _ => laravel::abort!(404),
    }
}
```

The admin draws it, and sees to the rest before `press` is called: that the person may open the page the card is on,
that they hold the capability the resource asks for `Action::Bulk` with the button's name, that they manage users where
the resource is `managers_only`, and their password. What was sent is the resource's to judge: the action may be one no
card had, and the record may be gone. After an answer the card is drawn again as it is now. `Answer::to_list("Gone.")`
sends the person to the list, which says so: for a button that takes the record away.

What the admin saw of the person was true when the request came, and a request can be long on its way. So make a change
inside `Access::manage`, and ask `Access::now` once more right before something leaves the site.

**A page can show more to whoever typed their password lately** and less to everybody else, without sending anybody away.
`confirm::is_typed` says which of the two it is, and a button whose `press_asks` is `Asks::Lately` asks for the password:

```rust
let mut card = Card::new().row("Printer", &job.printer, None);
if otwdesign_admin::confirm::is_typed(request) {
    card = card.lines("The page as it was sent", &job.page);
} else {
    card = card.buttons([Button::new("show", "Show the page")]);
}

// And in `press`: the page is loaded again, and asks once more.
(Some(_), "show") => Ok(Answer::afresh()),
```

A page that was told `true` isn't left standing. A quarter of an hour after the password it is emptied and loaded again,
also when the server takes its time over it, and in the same moment in every tab when somebody signs out of the admin in one of
them. A step back in that tab always asks the server. So whoever finds the browser open reads neither. That is said by the
page itself: a page that never asks has no byte more for it.

Where somebody has typed into the page's form and not saved it, only the form stays: the cards and the list are taken away
and drawn again as the server has them then. What the form's own fields showed stands until the server has answered, so don't
show more in a field.

`viewable` gives a record a page of its own, at `{admin}/print-jobs/7/card`, that shows its card and has no form: for
what is looked at and not changed, such as the lines of a log. It is for whoever may see the list. Where the resource is
`editable` as well, whoever may edit goes from a row to the form, and everyone else to this page.

**A text that somebody else wrote**, such as a mail that was sent, is shown with `Card::lines(label, text)`, as text. There is
no way to show HTML from elsewhere. Of all that a card says 3,000 letters are drawn at first, and 200 of each text in any
case. Behind a longer one stands "Show more", for the next 3,000 each time: some letters take a browser long to draw, and
whoever wrote the text may have chosen them.

A card has five seconds and a press twenty. When a resource fails, panics or takes longer to say what is on a card, the
rest of the page stands and one line on it says that this part can't be shown. The example site's printers
(`site/src/printing.rs`) have all of it.

### Earlier versions of a record, and its form kept while somebody types

A resource can keep what its records said before, and what somebody typed into a form and hasn't saved. The admin then
does what WordPress does with either: the number of revisions with a link beside the form, a screen that shows two
versions side by side and restores one, the form kept once a minute while there are unsaved words in it, and a line on
a form that was left without saving. Where either is kept, and for how long, is the resource's.

```rust
use otwdesign_admin::{AnyHistory, Autosaved, History, Invalid, KeptBeside, Version, Versions, Which};

impl Resource for Signs {
    fn history(&self) -> Option<&dyn AnyHistory> {
        Some(self)
    }
    // … a list with add and edit screens, as above.
}

impl History for Signs {
    // The keys of the fields whose words are kept, not every field of the form.
    fn texts(&self) -> Vec<&str> {
        vec!["room", "words"]
    }

    // Whether the form is kept while somebody types.
    fn autosaves(&self) -> bool {
        true
    }

    // For the edit screen: how many versions there are, and this person's autosave where it is newer than the record.
    async fn kept(&self, request: &Request, id: &str) -> laravel::Result<KeptBeside> {
        Ok(KeptBeside::revisions(7).with_autosave(None))
    }

    // For the slider: at most `limit` versions, the newest first, each with who wrote it and when.
    async fn versions(&self, request: &Request, id: &str, older_than: Option<&str>, limit: usize)
        -> laravel::Result<Versions> { /* … */ }

    // One of them with its words.
    async fn version(&self, request: &Request, id: &str, which: Which<'_>)
        -> laravel::Result<Option<Version>> { /* … */ }

    // Keeps the words of a form nobody has saved: beside the record `id`, or as a new draft where there is no `id`.
    async fn autosave(&self, request: &Request, id: Option<&str>, values: &Values)
        -> laravel::Result<Option<Result<Autosaved, Invalid>>> { /* … */ }

    // The person has saved: lets go of what was kept for them.
    async fn forget_autosave(&self, request: &Request, id: &str, mark: &str) -> laravel::Result<()> { /* … */ }
}
```

A version is made where the record is written: in the resource's own `update`, in the transaction that changes it. The
admin has no part in that, so a save costs what the resource makes it cost. `site/src/signs.rs` in this repository is a
whole one, kept in memory; [Content](https://crates.io/crates/otwdesign-laravel-content) keeps its own in the
database.

What the admin sees to, for every resource:

- **The rights.** Each address of a history asks for the capability of `Action::Edit`, and then for the record with the
  resource's own `find`, as the edit screen does. Whoever may not open the form now reads no version, keeps nothing and
  restores nothing.
- **The right version.** A version says which record it is of, and an autosave whose it is. The admin holds that against
  the address and the person. An answer about another record, or somebody else's autosave, is "not found" to them and a
  line in the log.
- **Restoring is a save.** The version's words go over the record's own values, and all of it goes through `update` as a
  form's save does: the same rights, the same rules for each field, the same filter for formatted text, and "was changed
  meanwhile" where the record is no longer what the screen showed. What a version doesn't hold (a status, a date) stays
  as the record has it. A person whose form lacks one of the texts, or may not change it, restores nothing.
- **An autosave saves nothing.** It is judged as a save is, except that no field has to be filled in, and only the texts
  are handed on. The record is never written. A form that adds a record becomes a draft with the first autosave, and
  the person goes on in that draft's form without noticing: this needs a person who may both add and edit, and a
  resource that has drafts. One that has none answers `Invalid::form("…")`, and the page shows those words.
- **Two of them at once.** A save says which autosave it ends, by its mark, so a second window's stays. One form
  becomes one draft, also where the answer was lost on its way: the page gives each form a name, and the admin remembers
  for a day, in the application's cache store, which draft it became.
- **What goes wrong.** `kept` has five seconds; where it fails or takes longer, the form stands without it and says so.
  When an autosave can't be made, a line beside the button says why (signed out, not allowed any more, gone, refused, or
  no answer), what was typed stays in the form, and it is tried again a minute later. A resource that says it keeps
  forms and has no `autosave` of its own answers with an error, which the page says too. Restoring a version and keeping a
  form have the admin's own thirty seconds, whatever the application gives its pages. Once a save or a draft is made,
  what follows it (`forget_autosave`, and the note of which draft a form became) has three seconds at most: where nothing
  comes of it the person is told that it is made, and the log says what wasn't done.

The words of the versions are in no page. The compare screen asks for them as they are looked at, as text, and draws
them as text: HTML in them is shown and never run. The comparing is done by the browser, in `revisions.js` (11 kB; 5 kB
gzipped), which no other page fetches. What it goes through is bounded, however two texts are made: of the dozen pairs of
500,000 characters in `e2e/diff.spec.ts` that are made to be slow, the slowest took it a third of a second on the Mac
this was written on. Where two texts differ in more places than that allows, it shows one as taken out and the other as
put in. The screen offers the newest hundred versions, and older ones a page at a time.

The application's start fails, with the reason, where a history can't work: a resource that isn't editable, one that
asks for the password with each change, no field named, or one named twice.

None of it costs the admin a query. A page and a change run the two every one runs, and what the resource reads. The
first autosave of a new form asks the cache store once and writes to it once. A form of a resource without a history
carries nothing of this.

### Where a record is seen on the site, and its preview

A resource whose records have a page on the site can say where. The admin then does what WordPress does: "View" on the
list, a permalink under the title of the edit screen, a link in the message after a save, and "Preview" for what isn't
public or isn't saved yet.

```rust
use otwdesign_admin::{AnyOnSite, OnSite, SiteAddress, Values};

impl Resource for Signs {
    fn on_site(&self) -> Option<&dyn AnyOnSite> {
        Some(self)
    }

    // In `list`: a row that a visitor finds now is linked to, one that they don't is offered as a preview.
    //     Row::new(id).cell("room", room).public_at("room-12")
    //     Row::new(id).cell("room", room).previews()
}

impl OnSite for Signs {
    // Said once, when the application starts: `SiteAddress::new("/signs/{slug}")`.
    fn address(&self) -> &SiteAddress {
        &self.address
    }

    // From what `find` answered: the slug a visitor finds the record by now, or `None`.
    fn public_slug(&self, values: &Values) -> Option<String> {
        (values["hangs"] == "1").then(|| slug(&values["room"]))
    }

    // These two for a preview.
    fn previews(&self) -> bool {
        true
    }

    async fn preview(&self, _: &Request, _: &str, values: &Values) -> laravel::Result<Response> {
        Ok(page(values).into_response())        // the site's own route answers with `page` too
    }
}
```

`site/src/signs.rs` in this repository is a whole one, and the Content package does the same for its entries.

**The address** is a path where the site is on the host the admin is on, as a browser sees it: `/signs/{slug}`. It is a
whole address, `https://www.example.com/signs/{slug}`, where the site is on another. `SiteAddress::new` takes it only as
a browser writes it, and says otherwise what to write. The slug is put in on the server as one part of the path, with
everything but letters, digits and `-._~` encoded, so whatever a row holds, the link stays on the site and under that
path. A slug that no address leads to (an empty one, `..`) gives no link. `SiteAddress::of` answers the same address for a
link of the package's own, in a box on the Dashboard, say.

**Records that stand under others** can have the others in their address, as a page at `/about/team` has. Write `{path}` in
place of `{slug}`, and answer with the path wherever the slug is said, `public_slug` and `Row::public_at`: the slugs from
the top one down to the record's own, with a `/` between them. Each is written on its own, and a path with an empty part, a
`.` or a `..` gives no link, so it stays on the site and under its address too. Where the application chooses the address,
`SiteAddress::takes_a_path` says which of the two it wrote: only then is there anything to read of what stands above. Leave
out of a path what a visitor doesn't find, since the path names it to them. The signs in `site/src/signs.rs` hang at
`/signs/{path}`: one in "Cellar / Archive" at `/signs/cellar/archive-3`. The site's route for them is `/signs/{*path}`. For
an address that is a path from its first `/`, write no such route: it would come before the files, the admin's style sheet
among them. `route.fallback(…)` has what no route and no file has.

**A preview is an address of the admin's**: `{admin}/signs/7/preview`. It answers with the site's own page, drawn by the
function the site's own route draws it with. The site's address has no word that shows one, so its pages stay as they
are, and as cheap, and no cache in front of them meets a draft.

- **Who sees it** is asked at each request, as the edit screen asks it: signed in, the step after the password and the
  application's own rules for the admin, the capability of `Action::Edit`, the password where the resource asks for it,
  and then `find`. The address opens nothing: whoever is sent it signs in and is asked the same.
- **The words of the form** are kept first, by the resource's autosave ("Earlier versions of a record", above), and the
  tab is opened with the mark of it. That shows them to the person who typed them; anybody else is shown the record as it
  is saved, and so are they once it has been saved. Where the words can't be kept, no page opens and the form says why.
  What `History::texts` doesn't name is shown as last saved, and a line beside the button says which of the changed
  fields those are. A resource without autosaves previews its records as they are saved.
- **Nobody keeps it.** It is answered `no-store`, with `X-Robots-Tag: noindex, nofollow`, in no frame, and its address
  isn't sent to other sites (a page that sets a referrer policy of its own in its markup decides that itself). Of the
  page's headers only those that say what it is are left.
- **The page runs as it does for a visitor.** The admin's content security policy is not on it; the page's own is. What the
  site puts around its pages with a middleware (Inertia, a policy, a language) is named in `OnSite::middleware`, and runs
  behind the questions above.
- **On another host there is no preview**, and no word of one. The page would run beside the admin, on the admin's host,
  with whatever scripts its text may hold, and a site on a host of its own was set apart from that. View still leads
  there.

`preview` is for looking: write nothing in it, and count a page's visitors in the route and not in the function both
share. Links and pictures in the page that are written without a leading `/` lead elsewhere in a preview, since its
address is another.

The application's start fails where a resource previews its records and has no edit screen. None of it costs the admin a
query: a preview runs the two every page runs, what `find` and the autosave read, and what the page reads.

## Adding to another package's screens

A field on the form of a post, a column in the media library: what WordPress has `add_meta_box`, `save_post` and
`manage_posts_columns` for. The package that adds them names the screen by its address, and the package whose screen
it is doesn't know of it.

```rust
use otwdesign_admin::{Cells, Column, Extension, Field, Invalid, Person, Values};

struct Seo;

impl Extension for Seo {
    fn id(&self) -> &str { "seo" }
    fn title(&self) -> Option<&str> { Some("Search engine listing") }      // over the box

    async fn fields(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
        Ok(vec![
            Field::text("title", "Title").max(60).help("Left empty, it is the post's own."),
            Field::textarea("description", "Description").max(160),
        ])
    }

    // What the package's own table has for one post. Nothing, for a post nobody wrote it for.
    async fn load(&self, id: &str) -> laravel::Result<Values> {
        listing(id).await
    }

    // Inside the transaction that saves the post.
    async fn save(&self, id: &str, values: &Values, _: &Person) -> laravel::Result<Result<(), Invalid>> {
        store(id, &values["title"], &values["description"]).await?;

        Ok(Ok(()))
    }

    fn columns(&self) -> Vec<Column> { vec![Column::new("title", "SEO title")] }

    // One statement for a whole page of the list.
    async fn cells(&self, _: &Request, ids: &[String]) -> laravel::Result<Cells> {
        titles_of(ids).await
    }

    // Inside the transaction that deletes the posts for good.
    async fn gone(&self, ids: &[String]) -> laravel::Result<()> {
        forget(ids).await
    }
}

app.admin().extend("posts", Seo);
```

One with a `title` has a box, one with `columns` has columns, and either is enough. The example site of Posts and
Pages has a whole one (`site/src/seo.rs`), and that of Media another for its library (`site/src/credits.rs`). A resource of the
application's own is extended in the same way.

- **What stands in a box** is what [a settings screen](#a-settings-screen) has, but for a password and a choice that is searched
  for: one line or several, an email address, a number, a colour, a drop-down, tick boxes, a date, [a picture or a file of the
  library](#a-picture-or-a-file-in-a-box), and `Field::when` for one that shows by another's choice. Formatted text and tags
  can't be in one. Its fields are checked as the form's own are, and what is wrong with one stands at it.
- **Saved together, or not at all.** `save` is called for a box somebody changed, and for each record that is added
  from a form. `Err(Invalid::field(..))` from it refuses the whole save, and an error undoes it. So do three seconds,
  which all boxes of a form have together. No mail is sent and no service called from there: a database that ends a
  transaction to break a deadlock has it run once more.
- **Two people in one box**: the second to save is told that it was changed after the form was opened, as for the form's
  own fields, and the form shows what the first one stored. Somebody who changed the title and not the box overwrites
  nothing in it.
- **Who sees it.** Whoever may edit the record may fill in its box, and whoever sees the list sees the columns, unless
  the extension names a `capability`. For somebody who hasn't got that, neither is in the page, and what is sent for
  the box is refused.
- **`load` answers for any record**, also for one that was there before the package, or came from an upload, a script or
  a draft an autosave made: what it leaves out is empty, or the field's `initial`.
- **In the Trash** a record keeps what is stored for it. **Deleted for good**, it takes it along, from the list or by
  a command, and when `gone` fails nothing is deleted. `Err(Invalid::form("It is still on loan.").into())` refuses it
  with words.
- **Revisions, autosaves and previews** hold the record's own words and no box's. What is typed or chosen in a box stays on
  the form while it is open, and is kept once the form is saved, never before. A preview shows the record with what was last
  saved in the box. On such a screen the box says so under its fields, and the message of a restored version
  names the boxes that were left as they are.
- **When it fails** or takes longer than five seconds to say what it shows, a line stands in its box, a "—" in its
  column, and the record can be edited as ever. The log says why.
- **Two with one name** on one screen, a capability nobody registered and a box for a screen that doesn't save any
  keep the application from starting.

It costs the form one statement for each extension with a box there, the list one for each with a column, and a save
that changed nothing in a box none. The box is drawn by `box.js` (5 kB; 2 kB gzipped), which only a form that has one
fetches. Without an extension there is no statement and no byte of page data more.

### A picture or a file in a box

The picture that is shown where a page is shared, the receipt for what a record stands for: a box takes a file of the admin's
library, from whichever package the library is.

```rust
async fn fields(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
    Ok(vec![Field::attachment("picture", "Picture for sharing").pictures()])
}
```

`load` answers with the file's id as text, `save` is handed it, and it is empty for none. That is all: the admin finds the
file behind the id and shows it, so a box needs neither `Library` nor `.shows(..)`. The example site has two
(`site/src/sharing.rs` and `site/src/receipts.rs`).

- **What is chosen is judged as on a form of the resource's own**: a file that this person may choose from the library, and a
  picture for a field of `pictures()`. An id that is sent back as it is stored isn't asked about. Whoever chose another is
  asked again inside the change whether they may still see the library.
- **Whoever may not see the library has no such field**, as WordPress has no "Set featured image" for somebody who can't upload.
  Nothing on their page says that there is a file, and an id that they send all the same is refused. When they save something
  else in the box, `save` is handed the id that is stored, and `required()` doesn't hold them up. So `save` can store all of
  `values`, whoever saves. A box that has nothing but files isn't there for them. The same goes for a site without a library.
- **A file that was deleted** leaves the field empty. Its id stays where it is until somebody saves a change in that box.
- **When the library can't answer**, the boxes that hold a file say that they can't be shown, and the rest of the form can be
  saved. A new choice can't be judged then, so nothing is saved, with words that say so.
- **On the site**, show it with `Library::for_visitors`: "A file of the library, on a page for visitors", above.

However many files the boxes of a form hold, the library is asked once when the form is drawn, and once more by a save that
chose another. Without a file it isn't asked. Such a box is drawn by `box-files.js` in the place of `box.js` (0.2 kB more,
gzipped), and its field by the `media.js` that a form's own field for a file loads (21 kB; 7 kB gzipped). Where the library's
pictures come from another site, a click that leads to such a form loads the page as a document, so that its policy can name
that site ("Pictures from another site").

### A person's page has sections

Users is a list that takes columns: `app.admin().extend("users", ..)`. It takes no box, since for that there is [a
section](#a-section-on-profile-and-edit-user), which is on Profile as well, where the person fills it in themselves,
and has buttons and a password question of its own. The application doesn't start with a box for `users`, and says so.

`gone` isn't asked for people, nor for the records of a list whose package doesn't take boxes. What is kept for one
goes with them by a foreign key with `cascade_on_delete`, or by a listener of the model's `Deleted` event. What should
outlive them has [an owner after them](#what-somebody-has-when-they-are-deleted).

### What somebody has, when they are deleted

"Delete" on the Users screen leads to a page that names whoever was chosen and says what is theirs: "12 posts, 1 page". It
asks what becomes of it, as WordPress does: whoever deletes them chooses somebody to give it to, or "Nobody: leave it as it is",
and then it is nobody's. Nobody is deleted before one of the two is chosen.
The admin knows no posts. It asks each package that says it has such things:

```rust
use laravel::model::update;
use otwdesign_admin::{Belongings, Given, Person, Piece, RegistersAdmin};

struct Notes;

impl Belongings for Notes {
    fn id(&self) -> &str {
        "notes"
    }

    /// What is theirs, all of them together, in the words the page shows.
    async fn of(&self, users: &[String]) -> laravel::Result<Vec<String>> {
        let users: Vec<i64> = users.iter().filter_map(|user| user.parse().ok()).collect();

        Ok(match Note::query().filter(Note::owner_id.is_in(users)).count().await? {
            0 => vec![],
            1 => vec!["1 note".to_owned()],
            many => vec![format!("{many} notes")],
        })
    }

    /// Gives the next of them away, a thousand at the most.
    async fn give(&self, from: &str, to: &Person, piece: &Piece) -> laravel::Result<Given> {
        let (from, to): (i64, i64) = (from.parse()?, to.id().parse()?);
        let behind: i64 = piece.behind().unwrap_or("0").parse()?;
        let ids: Vec<i64> = Note::query()
            .filter(Note::owner_id.eq(from) & Note::id.gt(behind))
            .order_by(Note::id.asc())
            .limit(piece.at_most() as u64)
            .pluck(Note::id)
            .await?;
        let theirs = Note::query().filter(Note::id.is_in(ids.clone()) & Note::owner_id.eq(from));
        let given = update!(theirs { owner_id: to }).await?;

        Ok(piece.given(given, &ids))
    }
}

app.admin().belongings(Notes);
```

- **`give` hands over every row that `of` counted.** Where a list shows some of them apart, name them: "12 posts", "2 posts in
  the Trash".
- **It runs in the admin's transaction**, mostly the very one that deletes them. More than five thousand rows, or what takes all
  packages together more than three seconds there, is given before it: each piece of a thousand in a transaction of its own, for
  ten seconds at the most. Then the page says how many were given, and the next press goes on. They are deleted once nothing
  is left.
- **Go through the rows by their keys**, and let `piece.given(..)` answer: it says how far you came, and that there may be more
  only where a whole piece was found. A package that names the same place twice is stopped.
- **A row they can't have**, such as one of which they have the like, is yours to settle: delete it, leave it out of what is
  looked for, or refuse with words. Where more than five pieces are found and none of it is given, the person isn't deleted, and
  the log names the package.
- **The one who gets them is there and stays** until that transaction is through. It is whoever was chosen of those on the Users
  screen. To refuse, fail with words for the page: `Err(Invalid::form("Eve keeps no notes.").into())`. After that, and after any
  other error, that person isn't deleted, and nobody chosen after them. What was given in a piece before it stays given.
- **What somebody adds while they are being deleted** can come after the last look, and is nobody's then, as everything of
  theirs was before there was this page.
- **It is for the Users screen.** Your own code that deletes a user, and a command, asks nobody, as before.

Such a page can stand behind an action of your own list as well: see "A page behind an action", below "An action for one
record".

### The texts a package keeps, and whoever looks through all of them

A site moves to another address, or its pictures to another server, and what people wrote still says the old one: in posts,
in earlier versions of them, in notes. Each package knows its own tables only. So a package that keeps texts says how they are
gone through and how one of them is written, and whoever has to find something in all of them asks the admin.

The package with the texts:

```rust
use laravel::db;
use laravel::model::update;
use otwdesign_admin::{Piece, RegistersAdmin, Text, Texts};

struct NoteTexts;

impl Texts for NoteTexts {
    fn id(&self) -> &str {
        "notes"
    }

    /// The next notes that the words may stand in.
    async fn holding(&self, words: &str, piece: &Piece) -> laravel::Result<Vec<Text>> {
        let behind: i64 = piece.behind().unwrap_or("0").parse()?;
        let notes = Note::query()
            .filter(Note::text.contains(words) & Note::id.gt(behind))
            .order_by(Note::id.asc())
            .limit(piece.at_most() as u64)
            .get()
            .await?;

        Ok(notes
            .into_iter()
            .map(|note| Text::new(note.id, format!("Note {}", note.id), note.text))
            .collect())
    }

    /// Writes the new text, if the old one is still what stands there.
    async fn rewrite(&self, text: &Text, new: &str) -> laravel::Result<bool> {
        let id: i64 = text.key().parse()?;

        db::transaction(async |_| {
            let held = Note::query().filter(Note::id.eq(id)).lock_for_update().first().await?;
            let Some(mut note) = held.filter(|note| note.text == text.text()) else {
                return Ok(false);
            };
            update!(note { text: new }).await?;

            Ok(true)
        })
        .await
    }
}

app.admin().texts(NoteTexts);
```

Whoever looks through them, here the command of a site that moved:

```rust
let mut texts = laravel::resolve::<Admin>().await?.texts_holding("http://old.example.com/");
while let Some(found) = texts.next().await? {
    for text in found {
        let new = text.text().replace("http://old.example.com/", "https://www.example.com/");
        if text.rewrite(&new).await? {
            console.info(format!("{}: {}", text.package(), text.title()));
        }
    }
}
```

- **Everything that may be shown again belongs to them**: what is in the Trash, an earlier version, what a form kept while
  somebody typed. What is left out comes back with its old words on the day somebody restores it.
- **`holding` may find too much, and never too little.** A database that takes `A` for `a`, or an underscore for any letter, finds
  more than it should: the admin passes over what doesn't hold the words letter for letter. The order is one that no change of a text
  turns round, such as that of the keys.
- **`rewrite` writes only over what was read.** `false` says that somebody changed or deleted the text meanwhile; whoever asked
  looks again. A text that wouldn't be kept whole is an error. Nobody edited it: its date and who changed it last stay as they
  were, and a screen that has it open is told that it was changed.
- **A few texts at a time.** Each may be as long as a book, so `next` reads ten at the most.
- **In a table that may grow long, look through a hundred rows at a time**: first the last key of the next hundred, then the
  words between the two keys. Asked for the first ten of a whole table, PostgreSQL may read and sort all of it for every ten.
- **A package that fails is named in the error**, and the next `next` goes on with the package after it. `packages()` says whose
  texts are looked through. None at all means that no package said which it keeps, and not that nothing holds the words.
- **For a command, or whoever may go through every text of the site**: no person's rights are asked here.

It costs nothing until somebody looks. `tests/texts.rs` has the notes and the command as they stand here. Content says
which texts it keeps, and the [media library](https://crates.io/crates/otwdesign-laravel-media) finds the addresses of files it
moved in them (`media:move --texts`).

### A screen that others may add to

A list and its columns ask nothing of the resource. A box does, since only the resource knows its transaction. It says
that it saves them, and does so in one line at the end of each change:

```rust
use otwdesign_admin::Boxes;

impl Resource for Printers {
    fn extendable(&self) -> bool { true }

    async fn update(&self, request: &Request, id: &str, values: &Values) -> laravel::Result<Option<Result<(), Invalid>>> {
        let Some(access) = Access::of(request) else { laravel::abort!(403) };
        let boxes = Boxes::of(request);
        let saved = access.made_within(5, async |_| {
            // First of all the record is held, also where nothing of it changes.
            let held = Printer::query().filter(Printer::id.eq(id)).lock_for_update().first();
            let Some(printer) = held.await? else { return Ok(None) };
            // Then who is asking, as they are now: the role may be gone since the request came in.
            if !access.now::<User>().await?.can("manage_printers").await? { laravel::abort!(403) }
            write(printer, values).await?;
            boxes.save(id).await?;

            Ok(Some(()))
        });

        Ok(saved.await?.said(|_, _| ())?.map(Ok))
    }
}

// Where printers are deleted for good, inside that transaction:
Boxes::gone("printers", &ids).await?;
```

- **The record is held first.** That puts two saves of one record in a row, and the second then finds what the first
  one stored in a box. Without it both find the box as it was, and the later one overwrites what the other stored,
  with nobody told.
- **Every way a record is deleted for good** has the line with `gone`, a command and a listener of a model's deletion
  included. One that doesn't know the ids of what it deletes asks `Boxes::is_extended("printers")` first whether
  anybody wants them.
- **An error of either is handed on** with `?`: it ends the transaction, and the admin has the words for it.
- **When the line is missing**, the record is saved and the page says that what stands in the box wasn't. The log
  names the resource.

## Testing a package

The admin has tools for the tests of whoever adds to it: a site with the admin in it, people who may do what a test says,
and a browser that signs in, saves forms and presses buttons as they would. They are behind the feature `testing`, which a
package asks for among its `[dev-dependencies]`, beside a database driver of the framework's:

```toml
[dev-dependencies]
laravel = { package = "laravel-rust", version = "0.7", features = ["database-sqlite"] }
otwdesign-laravel-admin = { version = "0.4", features = ["testing"] }
```

This is a whole test file, `tests/notices.rs`:

```rust
use laravel::testing::prelude::*;
use otwdesign_admin::testing::{Browser, site, user};

fn create() -> Application {
    site(env!("CARGO_MANIFEST_DIR"))
        .with_providers(|providers| {
            providers.add(site_notices::service_provider());
        })
        .refresh_database()
        .create()
}

#[laravel::test(app = create)]
async fn whoever_may_write_a_notice_adds_one(app: Application) -> laravel::Result<()> {
    // A role with these two and nothing else.
    let cal = user("Cal", &["access_admin", "edit_site_notices"]).await?;
    let mut browser = Browser::of(&app, &cal).await;

    let said = browser.saves("site-notices/new", &[("title", "Closed today")]).await;
    assert_eq!(said.notice(), "Site notice added.");
    assert_eq!(browser.list("site-notices").await.column("title"), ["Closed today"]);

    let refused = browser.saves("site-notices/new", &[("title", "")]).await;
    assert_eq!(refused.problem("title"), "Title is required.");

    // Somebody who may enter, and has nothing to do with notices.
    let bob = user("Bob", &["access_admin"]).await?;
    Browser::of(&app, &bob).await.get("site-notices").await.assert_forbidden();

    Ok(())
}
```

| To | Write |
| --- | --- |
| open a list | `browser.list("site-notices?view=waiting")`, then `column("title")`, `ids()`, `total()` |
| save a form | `browser.saves("site-notices/7/edit", &[("title", "Open")])`; a settings screen is `settings/house` |
| fill in a field of a box that a package adds to another's form | `&[("box-warranty-until", "2040")]`: `box-`, the extension's `id`, `-` and the field's key. It is the same name in `form.value(..)` and in `problem(..)`; `problem("box-warranty")` is for the whole box |
| choose a file of the library in a field | `&[("picture", "7")]`: the file's id, in a box too. `""` takes it out |
| do something while it is open | `let form = browser.form(..)`, then `browser.sends(&form, ..)`; `form.by_hand()` is without the mark of what the page showed |
| run a bulk action | `browser.bulk("site-notices", "delete", &[7, 8])` |
| press a button | `let card = browser.card("site-notices")`, then `browser.presses(&card, "send", &[("to", "ada@example.test")])` |
| find a section, or a box on the Dashboard | `browser.card_of("profile", "its id")`, `browser.card_of("", "its id")` |
| upload a file | `browser.uploads("files", Attachment::from_path("tests/files/plan.png"))`, with the framework's `http::client::Attachment` |
| ask twice at the same moment | `let mut tab = browser.clone()`: another tab, in which the same person is signed in |
| send the person's own password along | `Browser::of(&app, &cal).await.with_password(PASSWORD)` |
| read an answer | `notice()`, `problem("title")`, `problem("")` for the whole form, `asks_password()`, `card()`, and all the framework's: `assert_forbidden()` |
| count statements | `let queries = Queries::listen()`, then `queries.take().len()` |

- **A path is one inside the admin**, wherever a site puts its admin. With a slash in front it is an address of the site
  itself: `browser.get("/news")`. The framework's own requests go through it too: `browser.send(app.post("/news/7/like"))`.
- **Nothing is checked before it is sent.** A field that the form doesn't show goes along, and a card that Ada opened is
  pressed by Bob's browser. That is how a test asks what becomes of a request that somebody made by hand, and a package
  needs that test for each of its changes.
- **Everybody signs in at the sign-in page**, with a password. Nothing here makes somebody signed in without it. The
  framework's `acting_as` is for that, and goes past every check the admin makes at a sign-in.
- **On a server**: `ADMIN_TEST_DATABASE_URL=postgres://postgres@127.0.0.1:5432/my_tests cargo test` runs the same tests on
  PostgreSQL, and one that begins with `mysql://` or `mariadb://` on those, once the driver is among the
  `[dev-dependencies]`. Make a database for it: the framework gives each test a copy of its own.
- **A package with a user model of its own** builds its application by itself, as the framework's guide says, and uses
  `Browser::of(&app, &account)` all the same, for an account with `PASSWORD`.
- **No site's program has any of it**, since Cargo gives nobody what stands among a package's `[dev-dependencies]`. One
  command does, in a project whose own tests use these tools: `cargo build --release --all-targets`. Build the program by
  itself there, with `cargo build --release`.

## Asking an address that somebody typed

A webhook, a feed, the server of a service: whoever may type its address can aim the site at whatever the site can reach. That
is its own machine, the network behind it, and the address at which a cloud hands a machine its credentials. A package takes and
asks such an address through `otwdesign_admin::outside`:

```rust
use otwdesign_admin::outside::Outside;

// As the form is checked, and once more right before it is asked: what is stored may be older than the rule.
let hook = match Outside::https().read(&values["hook"]) {
    Ok(hook) => hook,
    Err(why) => return Ok(Err(Invalid::field("hook", why.said()))),
};

let answer = hook.client().post(hook.url()).json(&told).redact_url().stream().await?;
// What answers may be anybody's: read no more of it than you need.
let (mut read, mut chunks) = (Vec::new(), answer.chunks());
while let Some(chunk) = chunks.next().await {
    read.extend_from_slice(&chunk?);
    if read.len() > 64 * 1024 {
        break;
    }
}
```

| | What it takes |
| --- | --- |
| `Outside::https()` | `https://`, a name of the internet such as `www.example.com`, and no port. Such a request can reach the site itself, at its public address: it is asked there what anybody can ask it. |
| `Outside::any()` | `http://` too, and any port. The site's own machine isn't asked then, not at its public address either. |
| `.or(own)` | The same, and the servers that whoever runs the site named, wherever they are and at the port they were named with. Said twice, the second list of servers is taken and not the first. A network that either of them closes is closed. |
| `.from_strangers()` | The same for an address out of a mail, a comment or another server's answer. It reaches none of those servers, whether `.or(own)` stands before it or after it, and the networks that `own` closes stay closed. Of such names sixteen are looked up at once in one copy, so that nobody keeps a person's address waiting. |

- **A name is judged where its connection is made**, by every address it stands for at that moment, and the connection goes to one of
  those. A name that led to the internet as the form was saved and leads inside a minute later is not connected to. No proxy of the
  environment is asked, since that one would look the name up itself.
- **A client is for the address it was made for.** It asks nothing that its rule wouldn't take, whatever address it is given: read each
  address for itself, and ask it with its own client.
- **No redirect is followed.** The answer has the address it leads to: read that one with `Outside` again, and ask it.
- **Which addresses are the internet's** is said by what is known to be public. A number in place of a name, a name of one word, an IPv4
  address inside an IPv6 one, private and shared networks and the addresses a cloud keeps for itself are none of them. Of a name with
  an address of each kind neither is asked. A name with more than 32 addresses isn't either.
- **What a person is told** is the rule, by `why.said()`. A name that leads inside and one that leads nowhere are told alike, and the log
  has which of the two it was: nobody learns from a form which names lead where inside. `address.addresses().await` asks it as the
  form is saved, for a word at once.
- **Time:** a name is waited for for three seconds, a connection for four and an answer for thirty (`.timeout(..)` on the request is for a
  shorter one). A name is looked up once at a time, however many ask for it, so a name server that doesn't answer keeps one thread.
- **What isn't HTTP**, such as a mail server, is connected to by the addresses that `outside::addresses(host, port, &own)` gives. Look
  the name up no second time. A library that takes a name and looks it up itself isn't held by any of this.

**Servers of the site's own** are named by whoever runs it, in a setting of your package's, and by nobody in the admin:

```rust
let own = Own::hosts("HOOKS_INSIDE", &settings.hosts_inside)?;    // files.corp:8080, 127.0.0.1:1025
let own = Own::origins("HOOKS_INSIDE", &settings.hosts_inside)?;  // http://files.corp:8080, for what is asked over HTTP
let hook = Outside::https().or(own).read(&values["hook"])?;
```

The sentence a person is told names that setting. Read the list as the application starts as well, and stop there with the error's words. On
a development machine nothing is different: `127.0.0.1:1025` is named like any other. `ADMIN_NETWORKS_INSIDE` names networks for all packages
together, which are not to be asked though their addresses look public.

## The application's mail

The admin sends two mails of its own, both about a lost password. Whoever sends a sign-in code or a link that opens an
account has questions that no package can answer for all the others, and `otwdesign_admin::mail` is one place for them.

**Does this site's mail reach people?** A new application writes its mail into the log. A code sent there reaches nobody
it is for, and whoever reads logs.

```rust
use otwdesign_admin::mail::{self, Reach};

match mail::reaches_people().await {
    Reach::People => send_the_code().await?,
    // Say that no code can be sent now. Never let somebody in for it.
    Reach::Nobody | Reach::CantTell => return Ok(Err(..)),
}
```

`reaches_people` reads it from the application's configuration, and `mailer_reaches_people("name")` does for one mailer:

- a mailer whose driver a package registered is asked of that package, which registers a `MailCheck` beside it:
  `app.admin().mail_driver("post", Post)`. So does an application that puts a driver of its own in the place of one of
  the framework's: `mail_driver("log", Ours)`. Any other driver without one is taken to send;
- the `log` mailer reaches nobody. With a driver of somebody's own in its place and no `MailCheck` for it, it can't be
  told, and a line in the log names what to register;
- a failover reaches people when every one of its mailers does. Of any other it can't be told, nor of one that goes
  round in a circle;
- of a name that stands for no mailer, and of `resend` without a key, it can't be told either: somebody set something
  up, and it doesn't work.

Three answers, because "it can't be told" is not a no. `Nobody` is said for certain, of a site whose mail was never set
up: a package may let somebody in without a code for it, since a new site couldn't begin otherwise. A mailer that was
switched off, or whose key can't be read, stands still for the moment: its `MailCheck` fails, and that is `CantTell`. So
is one that panics or doesn't say within two seconds, with the reason in the log. No mail is sent to find out, so
`People` says nothing of a wrong key or an address that doesn't exist. **Nor of a missing feature:** where the mailer is
`ses` and the application was built without the framework's `ses` feature, the answer is `People`, and each mail fails.

**May a page promise a mail?** Not while somebody has switched the site's mail off. A page that says "an email is on its
way", and a button that sends one, ask that before they say it:

```rust
if !otwdesign_admin::mail::leaves_site().await.may_arrive() {
    return Ok(Answer::refused(Invalid::form("This site can't send email at the moment.")));
}
```

It asks what `reaches_people` asks and costs the same, so ask one of the two, and `mailer_leaves_site("name")` is there
for one mailer. Its answers are `MayArrive`, also when it can't be told; `SwitchedOff`, where no mail leaves the site now
because somebody had it so; and `NeverSetUp`, which is `Nobody`. "Lost your password?" and "Send password reset" ask it.
A `MailCheck` says the second by the error it fails with: `Err(SwitchedOff.into())`, from a mailer that takes what it is
given and sends none of it. Without a package that says so, no mailer is switched off.

**Never let somebody in for an answer of this one.** "Switched off" is said of a site whose people get their codes by
mail, and one manager's session is enough to switch it. A step after the password asks `reaches_people`, which says of
such a site that it can't be told.

**May this mail be kept?** A package that keeps what is sent must not keep a code or a link that opens an account. The
mark says so on the mail itself, and goes with it through the queue:

```rust
mail::to(address).send(Message::new().subject("Your code").text(code).with(otwdesign_admin::mail::Private)).await?;
```

Whatever keeps mails asks `Private::marks(&email)`, and then keeps neither the content nor the subject. It changes
nothing about how the mail is sent. The `log` mailer writes what such a mail says into the application's log only on a
site that has nothing else to send mail with, for whoever develops it. Where the log stands behind another mailer in a
`failover`, or is what is left when that one was taken away, a line says who the mail was for and no more: nobody finds the
link to somebody's new password there. The mail fails then, so the next mailer has its turn, and the queue tries again.
The mark is the transport option `mail.private`, so a package that doesn't use the
admin gives the same mark with a type of its own of that name.

**Which mail can't wait?** A mail server takes a few mails at a time. `mail::Awaited` marks a mail that somebody waits for
at a page and that nobody can have sent who hasn't shown who they are, such as the code after the right password:
`.with(Private).with(Awaited)`. A mailer that has to choose lets it go before all others. Never put it on a mail that a
stranger can have sent: a page that sends a link to whoever types an address could then hold up everybody's sign-in codes.
It is the transport option `mail.awaited`.

`mail::Line::of("shop.orders")` names the line a mail stands in. A mailer that has more mails than its server takes lets the
lines take turns, so a page that somebody floods holds up its own mails and nobody else's. Say the name when the application
starts, in a provider's `register` or in `with_services`, and put it on the mail:

```rust
app.admin().mail_line("shop.orders");

mail::to(customer).queue(Message::new().subject("Your order").text(text).with(mail::Line::of("shop.orders"))).await?;
```

Give one to each page that sends mail for whoever asks, and to each mail that mustn't wait behind those. **All mails without
one stand in one line, and so do those with a name that wasn't said at the start** (the log warns of the first): a flood of
any of them leaves nothing for the others. A page that anybody may ask as often as they like still holds up its own: limit
how often one visitor may, as the framework's `throttle` does. It is the transport option `mail.line`, and its value is the
name; a mailer asks `Line::known_of(&email)`. The links to a new password stand in a line of their own.

**Where does a link in a mail lead?** To the address the site is set to have (`APP_URL`), and never to the one a request came
to: whoever sends the request chooses that, and a mail with their address in it goes out in the site's name. The framework's
`url::to` answers the request's inside one, so it isn't for a mail.

```rust
use otwdesign_admin::AdminConfig;
use otwdesign_admin::mail::whole_address;

// https://example.com/admin/orders?view=open
let orders = whole_address(&laravel::config().section::<AdminConfig>().url("orders?view=open"));
// A page of the site: `address` is the SiteAddress of a resource, a path or on another host.
let page = address.of("hello").map(|page| whole_address(&page));
```

What `AdminConfig::url` and `SiteAddress::of` answer is right for a link on a page, and a mail needs it whole. A path stays on
this site whatever is in it. An address that begins with `https://` or `http://` is whole already and stays as it is, so hand
it none that a visitor sent.

**Who has to hear of it?** Whoever changes something about the whole site is the last to tell the others, when it is
somebody with one manager's session. `mail::managers::<User>()` gives everybody who manages users, for a mail to each of
them. Ask for them inside the change: they are then written to by the addresses they had before it.

## How it is put together

- The admin's routes sit outside the `web` middleware group and carry the same session, cookie and CSRF middleware
  themselves. An application that runs its own Inertia middleware on `web` would otherwise answer every admin visit
  with a reload, because it judges visits by its own asset version.
- A signed-in user's grants are read from Spatie once for each admin request, before anything asks about them.
  A guest, or a user who may not enter, receives the admin's name and nothing else.
- A form whose answer never comes, the smallest and "Log Out" included, says so at the bottom of the window: that the
  connection was lost, and that it can't be told whether that was done. What was typed and ticked stays, passwords apart,
  and the button can be pressed again. A form of a record that was saved after all is then refused, as one that was changed
  meanwhile. A button of a card, on the Dashboard or in a section, says it in the card. Whoever leaves the page meanwhile is
  told nothing. Where the link they followed gave a file and no page, it is said ten seconds later; Firefox ends a form
  there without a word to the page, and nothing is said. A link or a form that something in front of the application answers, since the
  application isn't there or was taken down for a while, says there that the site can't answer just now.
- The frontend is React and Inertia. Its building blocks (`resources/js/kit/`) and its stylesheet are its own,
  written with WordPress's class names.
  `npm run build` writes `dist/`, which the crate embeds: `app.js`, `style.css`, `editor.js` (the editor for
  formatted text), `media.js` (the building blocks for files), `fields.js` (the tree of tick boxes and the box of
  tags), `panels.js` (the code page, sections, cards and settings screens), `settings.js` (a settings screen with a choice that
is searched for or a file of the library), `password.js` (the page behind the link
of a lost password), `revisions.js` (the screen that compares two versions of a record), `frame.js` (a page with HTML
of a package's own), `box.js` (a box another package has on a form) and `box-files.js` (the same for a box with a file of
the library in it), each of the last ten built on its own so that no other page carries it, and the brand's pictures. All of it is committed, so an application builds the crate
without Node; a change to `resources/` or `brand/` is committed with the `dist/` it builds. The published crate
carries `resources/` and the files that build it beside `dist/`, so whoever has the built script has its source. The
built files hold other people's code under their own licences (TinyMCE under the GPL, with what it carries inside it;
the rest MIT), which are given in full in `THIRD-PARTY-NOTICES.txt`; `node tools/third-party.mjs` writes that file
again after a dependency changes.

## Developing

The crate asks Laravel for its backend-neutral `database` feature, which doesn't compile until some crate in the
build picks a driver. An application always does. Here the tests and `site/` pick SQLite, so build with
`--all-targets` or `--workspace`; a bare `cargo check` of the library alone fails inside `laravel-rust-database`.


`./test-all.sh` runs everything CI runs: the frontend's types and build, `cargo fmt`, `cargo clippy`, then the Rust
tests, the browser tests against the small application in `site/`, a check of what two copies of it do with links to a
new password at the same moment (`tests/links.sh`), each on SQLite, PostgreSQL, MySQL and MariaDB, and one of two
administrators acting at the same moment, on the three servers. What a change, a look and a migration ask of their
server is run on PostgreSQL 11 as well, and all of the Rust tests on MySQL 8.0.19 and MariaDB 10.6: the oldest versions
the crate was run on. If a server ends in the middle of a step, the script says so as its reason, with the server's last
words. The browser tests run in Chromium.
Twenty-two files of them are about what a browser does, `e2e/places.spec.ts` with an answer that comes while it is sending
a file, `e2e/pictures.spec.ts` with a page that is answered with a load of itself as a document, `e2e/adding.spec.ts`
with the focus of someone who clicks a button, `e2e/library.spec.ts` with a file dropped on the library a form's field
opened, `e2e/extensions.spec.ts` with a sign-in in two steps and what a package adds to a page,
`e2e/lost-password.spec.ts` with a link whose secret stands behind the `#`, `e2e/printing.spec.ts` with pages that end
and texts that hold a browser, `e2e/history.spec.ts` with a form that is kept while somebody types in it,
`e2e/on-site.spec.ts` with a preview in a tab that a click opens before its page is known, `e2e/own-page.spec.ts` with a
page of a package's own HTML, styles and script, `e2e/leaving.spec.ts` with a form that is answered before anybody read
it, or not at all, `e2e/dashboard.spec.ts` with an answer that is read a line at a time while it comes,
`e2e/boxes.spec.ts` with a box that a file of its own draws, `e2e/box-files.spec.ts` with a file of the library in
one, which another file draws there, `e2e/unsaved.spec.ts` with a form that is left with words in it,
`e2e/meanwhile.spec.ts` with two people at one record, `e2e/away.spec.ts` with a form that is answered while it is still
on its way, since nobody is signed in any more, `e2e/zone.spec.ts` with the days on which the clocks change,
`e2e/settings-fields.spec.ts` with a settings screen that takes a picture and a choice that is searched for,
`e2e/color.spec.ts` with the browser's own picker for a colour, `e2e/menu.spec.ts` with a menu that goes along with the page
until its end is seen, and `e2e/editor-blocks.spec.ts` with the HTML of a table, a code sample and a note. The whole script
runs those twenty-two in Firefox and WebKit as well
(by hand, with each file's path: `E2E_ENGINES=all npx playwright test e2e/adding.spec.ts e2e/lost-password.spec.ts`). It also
checks the crate and the application in `site/` with the oldest Rust that `Cargo.toml` promises (`tests/oldest-rust.sh`),
builds the crate under another brand, packs the crate as it would be published and builds it from the packed files alone, and
makes a new application as "Installing" says, builds it as `cargo run` does and runs the commands from there in it
(`tools/fresh-install.sh`). The tests hash a password in the fewest rounds there are; that application hashes in the
framework's twelve, as a site does.
The tools for a package's tests ("Testing a package") are compiled for the tests here, in the folder that the example site is
built in as well. So the script holds the site's program against the one from before the tests, and asks Cargo what the
admin in it was compiled with (`tests/program.sh`).

What the whole script needs: Node and the packages of `package-lock.json` (it runs `npm ci`), Docker with the
database servers running (below), ports 8765 and 8766 free, and the three browser engines Playwright drives,
installed with `npx playwright install chromium firefox webkit`. It starts each engine before the long part and
stops there, with that command, when one does not start: it never runs with an engine left out. `E2E_FIREFOX`
names a Firefox to start when the installed build isn't the one this version of Playwright looks for. The oldest Rust is
installed with rustup beside the newest, and without it the script stops in the same way, with the command that installs it.

`./test-all.sh --quick` is the part of it that needs no Docker and no browser, a few minutes long: types, build,
format, lint, the documentation, the Rust tests and the links on SQLite, the other brand and the packed crate. Run it before a
push, and the whole script before a release. The servers are containers from
`tests/databases.yml`, so Docker has to be running, with all of them started as said below: the script itself
never starts or stops them.

`./test-all.sh --part <part>` runs one of seven parts of the whole script, for a machine that ends a run after a while:
`postgres`, `mysql` and `mariadb`, the Rust tests and the links on that server; `mysql80` and `mariadb106`, the Rust tests on
the oldest MySQL and the oldest MariaDB; `browsers`, the browser tests and the two administrators; and `rust`, everything
else: format, lint, the documentation, the oldest Rust, the Rust tests and the links on SQLite, PostgreSQL 11, the other
brand, the packed crate and a new application. What all of them need is run in each. A release needs the seven of them on one
commit, which the last line of each names. All empty the same two databases, so they run at the same time only where each has
servers of its own. A step that is in no part stops the script before it runs anything
(`tests/parts.sh`).

Before it builds anything, the script, its quick part too, checks that this repository's `Cargo.lock` holds one
version of the framework (`tools/one-framework.sh`; `tests/one-framework.sh` holds that look), and stops with the
step from "Installing" when it holds two. It stops too when the line for `laravel-rust-http` in `Cargo.toml` is gone or
names another release than the lock file has.

The script and the browser tests each start the application on port 8765 themselves, `tests/links.sh` a second copy of
it on 8766, and ask nothing of that port
until its one listener is the process they started: `e2e/serve.sh` leaves its process id in `e2e/.run/site.pid`
before it becomes the application, the browser tests hold the port's listener against it before the first test
(`e2e/site-listens.ts`), and the script does the same with the process it started (`tests/listener.sh` holds that
look). The check of two administrators (`tests/concurrency.py`) gives nothing a head start by the clock: the session
that holds a lock says when it has it, and the server is asked whether the request has come to wait for it.

SQLite lets one writer in at a time, so the quick part can't show what a lock does. Of `admin:first-admin`: that of
several runs at the same moment one makes the administrator is held on PostgreSQL, MySQL and MariaDB by
`runs_at_the_same_moment_make_one_administrator` (`site/tests/first_admin.rs`, the real program eight at once), which
the whole script runs on each server; the quick part holds only that the command sends the lock's statement, in its
place (`the_command_takes_the_lock_that_changes_to_users_and_roles_take`, `tests/first_admin.rs`). That a taken
address is found whatever the database's way with capitals is held by
`a_taken_address_is_found_whatever_the_databases_way_with_capitals` on the three servers, where there is a collation
to set: a Turkish column on each, under which a look that leaned on the column's own small letters finds nothing;
a binary column on MySQL and MariaDB; and on MariaDB a Turkish default for utf8mb4, set for the test's connection
(`character_set_collations`). On SQLite the same test only runs the statement.

A plain `cargo test` runs on SQLite in memory. To run it on a server, name a database on it:

```sh
docker compose -f tests/databases.yml up -d --wait
docker exec admin-tests-mysql-1 mysql -uroot -e 'CREATE DATABASE admin_tests'
ADMIN_TEST_DATABASE_URL=mysql://root@127.0.0.1:33069/admin_tests cargo test --workspace
```

To look at the admin in a browser:

```sh
E2E_PASSWORD='<a password you choose>' ./e2e/serve.sh
```

Then open http://127.0.0.1:8765/admin and sign in as `admin@example.test` with that password. The script empties
the database it runs on. So it runs on its own SQLite file, or, with `E2E_DATABASE` set to `postgres`, `mysql` or
`mariadb`, on the database named `admin_e2e` on that server of `tests/databases.yml`, and on nothing else: it takes
no address. It starts the application in a folder of its own, `e2e/.run`, with settings it writes there and none
of the shell's: neither what the shell exports nor `site/.env` decides where the tables are dropped. An address in
`E2E_DATABASE_URL`, which it once read, is refused out loud.
`./test-all.sh` uses the six containers of the Compose project `admin-tests`, on whichever Docker engine the
`docker` command talks to, and never starts, stops or removes them: it asks for all six running and healthy,
and says how to start them when they aren't
(`docker compose -p admin-tests -f tests/databases.yml up -d --wait`). The image of MySQL 8.0.19 is for `amd64` alone; on
another processor Docker has to translate it. On them it empties only its own two
databases, `admin_tests` and `admin_e2e`, and the copies the tests make of the first.

## License

GNU General Public License, version 2 or (at your option) any later version; see [LICENSE](LICENSE) and
[NOTICE](NOTICE). Copyright 2026 OTW SRL.

The editor for formatted text is TinyMCE, which is under the same licence, and that is why the admin is. Two
things follow for an application. Built with this crate and handed to someone else, the application's program
is under the GPL too; running it on your own servers hands it to nobody. And some crates the framework itself
is built with are under the Apache License 2.0 alone, which goes with version 3 of the GPL and not with
version 2, so such a program is distributed under version 3 or later.
