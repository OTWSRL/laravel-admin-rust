# OTW Admin for Laravel Rust

A WordPress-style admin panel for [Laravel Rust](https://laravel.com/rust) applications, as a package. It lives
under `/admin`, brings its own pages and assets, and leaves the application's routes and frontend alone, so it works
beside any frontend or none.

It is early: a sign-in page, the admin frame with its menu, a dashboard, a Users screen (list, add, edit, delete),
a Roles screen, a Packages screen, and list, add and edit screens for any records the application or a package
registers, with the building blocks a library of files is made of: a list shown as a grid, an upload screen, a
form's attachment field and the editor's "Add Media". Laravel Rust
is itself in beta (0.4), so expect changes.

Roles and permissions are [Spatie's](https://github.com/spatie/laravel-permission-rust)
(`spatie-laravel-permission`): the admin keeps nothing of its own. A role is a Spatie role, a capability is a Spatie
permission, and every check in the admin asks Spatie. Whatever the application or another package grants through
Spatie, the admin honours, and the other way round.

## Installing

Add the crate, and Spatie's permission crate beside it:

```toml
[dependencies]
otwdesign-laravel-admin = "0.2"
spatie-laravel-permission = "0.1.7"
```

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

    async fn admin_create(new: NewUser) -> laravel::Result<Self> {
        create!(User { name: new.name, email: new.email, password: new.password }).await
    }

    async fn admin_update(mut self, changes: UserChanges) -> laravel::Result<()> {
        update!(self { name: changes.name, email: changes.email }).await?;
        if let Some(password) = changes.password {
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

The user model must be a Laravel model (`#[model]`) that derives `Authenticatable`, with an integer key: Spatie's
own tables keep a user's key as a number.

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

Then, once:

```sh
cargo run -- migrate
cargo run -- admin:install                               # the roles and capabilities, written to Spatie's tables
cargo run -- permission:assign-role administrator 1      # Spatie's own command: role, then the user's id
```

`admin:install` can run any number of times, and after a first install it says the third line itself. Run it again
after adding a package that brings capabilities.

If the application already has Spatie roles named `administrator`, `editor`, `author`, `contributor` or
`subscriber`, or permissions under a capability's name such as `access_admin` or `list_users`, `admin:install`
stops and names them. Installing would make them the admin's own: whoever holds such a role would get the admin's
capabilities, and whoever holds such a permission would be let in by it. Rename them, or run
`admin:install --adopt-existing` when their holders are meant to have them.

The installer knows what it made by a mark it leaves: a permission named `admin_package_installed`, which nobody
holds and no screen shows. Without the mark, nothing in the tables can say whose a role is: an application can
have every role and permission an install makes. So there is no flag that takes them for an earlier install's.
`--adopt-existing` is the one way to use what is there, and it gives each capability to the roles it is registered
for, as a first install does: look over the Roles screen afterwards.

After an install, a permission that the Administrator role holds is the admin's. Give that role nothing of the
application's own that might one day be a capability's name.

The admin signs users in through the application's own session guard (`auth.session::<model::Users<User>>()`), so
the site and its admin share one user type and one session. The application needs no Node: the admin's script and
stylesheet are built into the crate.

### Compress responses

The admin's script is 391 kB and its stylesheet 57 kB; nearly all of the script is React and Inertia. Laravel sends
them as they are, so compress responses in the application or in front of it. Gzipped they are 120 kB and 11 kB.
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
  saves nothing: the person is told, and gets the form again as things are now. Without this, a role or a
  capability that one manager took away would come back with the next save of another's open form. The admin's
  page says with every save what its form showed. A save that doesn't say, from a script or from a page loaded
  before this was added, is taken as it is.
- The forms of both screens, and every change they make, ask for your password again when you haven't typed it in
  the last fifteen minutes (signing in at the admin counts). An open session alone reads; it changes no user and
  no role. A password typed there is a try at the account's password like one typed at the sign-in page, and is
  counted with those: five a minute for an account from one client, each counted before it is looked at, so tries
  sent together are five looked at and not more. Nobody is signed out for wrong ones. The other side of one count:
  once a client's five tries at an account are used, by anyone at that client's address, the account's owner at
  the same address is refused there for the rest of the minute, with the right password too, as at the sign-in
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
one it was let in as, and changes nothing. A manager's change holds the manager's own row while it is made, so a
reset of their own password comes before the change, which is then refused, or after it. A reset is the one thing
that is looked for: a change that was let in and then waits is still made after its session signed out, and a
person's own Profile save after their role was taken away.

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
| Roles, and a role's form | 4 |
| Users | 10 |
| A user's form | 9 |

The numbers don't grow with the number of users or roles. `tests/queries.rs` holds each page to its number, so a
change that adds a query fails there.

Spatie's `get_all_permissions` takes six queries to name what a user holds. The admin asks the same of the same
tables in one, built from Spatie's own models and table names, and a test compares the two answers for users with
roles, with grants of their own, with another guard's grants and with none. With a `before` callback or wildcards,
names alone don't decide, so each capability a page asks about goes to Spatie's `can`: about six queries for each,
asked once in a request.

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

In a workspace the lock file sits higher up: `packages!("../Cargo.lock")`. Without this line the screen is empty.
Laravel Rust 0.4 gives a package no way to read the application's list of service providers, so the screen shows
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
| `ADMIN_LOGIN` | none | The application's own sign-in page, such as `/login`. The admin then has none of its own. |
| `ADMIN_COOKIE_SESSIONS` | `false` | Lets the admin start on cookie sessions, which signing out can't end. |
| `ADMIN_CONFIRM_PASSWORD` | `true` | Users and Roles ask for your password again after fifteen minutes. |
| `ADMIN_UNFILTERED_HTML` | `true` | Whoever holds `unfiltered_html` saves formatted text as they wrote it. `false` filters everyone's. |
| `ADMIN_UPLOADS_AT_ONCE` | `4` | How many uploads may be on their way at once in one copy, for everyone together: a whole number from 1 up (see "Files"). |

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
  application from starting, so the content security policy stays as it is;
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
what the application is built from by Cargo's names, with one difference: this publisher's crates are shown without
the publisher's mark, `laravel-admin` for `otwdesign-laravel-admin`. `tests/white_label.rs` holds all of this.

A package that adds to the admin keeps the same rule: no company's name in a table, an index, a capability, a
class name or a storage key.

## Security

**Sessions.** Signing out has to end the session, so the admin refuses to start on `SESSION_DRIVER=cookie`, the
framework's default: a cookie session lives in the browser alone, and a copy of the cookie keeps working until it
expires or the password changes. Use `database`, `redis` or `file`. Signing out ends the session it is done from;
a user's other sessions end when their password changes. The framework starts a session for every visitor, so a
request without a cookie leaves a session row behind until it expires, on the admin's addresses as on the site's.

**The application's own rules.** The admin's routes sit outside the `web` group, so nothing the application adds
to `web` runs for them. Give the admin what it should ask of everyone, such as a second factor, a list of allowed
addresses or a check for suspended accounts:

```rust
providers.add(otwdesign_admin::service_provider::<User>().middleware(RequireSecondFactor));
```

It runs on every admin route, the sign-in page included, once the session has started. Or set `ADMIN_LOGIN=/login`
to send guests to the application's own sign-in page; the admin then has none. The page is outside the admin's
path.

**Sign-in.** The admin's sign-in opens the session the whole site shares, and only for an account that may enter the
admin. Anyone else is refused before a session is opened, and answered as a wrong password is in every part of the
answer. Only a plain ASCII address is looked up, as it is stored or in lowercase; an application whose users sign in
with other addresses names its own sign-in page in `ADMIN_LOGIN`. Tries are limited as Laravel's own sign-in limits
them: five a minute for each address typed from each client, right passwords that are refused included. A client is
one address, on IPv6 as on IPv4. There is no limit for a range of addresses, none for one client across the
addresses it types, and none for one account across all clients: each would be a count shared by people who have
nothing to do with each other, neighbours on a network or everyone who knows an address, and would let any of them
shut the others out. So one client can try a password on many accounts, many clients can try many passwords on
one, and a client that picks a new address for each try, as most can on IPv6, is not held at all. Where that
matters, put a rate limit in front of the site, or more than a password in the middleware above. Sign-ins, refusals and
every change to a user or a role are logged through `tracing`, with ids and never with what was typed. A change
on the Users, Roles and Profile screens runs to its end and leaves its line whatever becomes of the request: a
client that hangs up while its save is on its way stops neither. Changes to users and roles go one after another,
and a change waits for a lock someone else holds as long as the database makes it wait: while something outside
the admin holds a user's row for long (an application's slow transaction, a migration), such changes wait behind
it. Each waiting change holds one database connection, so only a few are let wait: three changes to users and
roles and two saves of people's own profiles at once. One that finds no room is answered `503` at once and has
changed nothing, and the rest of the application keeps its connections. A change that outwaits the time the
framework gives a request is answered `503` too, and what becomes of it is the database's to say: PostgreSQL
goes on waiting and the change is made once the lock is free; MySQL and MariaDB give up after their own limit
(`innodb_lock_wait_timeout`, fifty seconds unless set) and the change is not made. After a `503` that came late,
look before sending the change again. The line is written
after the change is kept, by the process that made it: a process killed between the two leaves a change without
its line, which a graceful stop does not. A resource of your own is stopped where it stands when its client
leaves, as any handler is: what must follow a write goes into the same transaction.

The count of tries is named by the address as the users table stores it, read with the database's own way of
comparing text. That is one account's name on every database the framework's own user provider is used with. An
application whose provider finds a user in some other way (capitals read alike on PostgreSQL, say), or whose
`admin_email` isn't the address it stores, gives one account more than one name, and so more than five tries a
minute. On PostgreSQL and SQLite, which count a try in other capitals is charged to also tells whoever keeps
count whether an address stored with capitals has an account.

**Behind a proxy.** The limit above counts by the client's address, which the framework takes from the proxy only
when the proxy is trusted. Name your proxies exactly in the framework's `trust_proxies`; trusting every address
lets a visitor choose the address they are counted under. The proxy itself must write the visitor's address at the
end of the forwarded list, as proxies do: one that passes on a list a visitor sent, unchanged, lets that visitor
choose too. Until a proxy is named, every visitor arrives from the
proxy's own address and is one client: five wrong passwords for an address by anyone keep its owner out for that
minute. The admin says so in the log the first time a sign-in comes from a loopback, private or carrier address.
The scheme comes from the proxy too: behind one that serves HTTPS and isn't named, the admin takes the page for
plain HTTP.

**Headers.** Every answer from the admin's routes, an unknown page under its path included, says
`Cache-Control: no-store`, refuses to be framed, and carries a content security policy that allows the admin's own
files and nothing else, but for pictures from a site that was named for them ("Pictures from another site", under "Files"). The framework answers three things itself, with a bare status and none of these headers: a
change sent to a page that isn't there, a method an address isn't served by (a `405`, on the admin's addresses as on
a page an application added with `routes`), and so tells a guest that an address exists under some other method.
A fourth is a body that declares a length over its limit, whatever its kind: a form with files over its route's
limit and over the framework's limit for a body (2 MB unless set), and a JSON or urlencoded body over that 2 MB.
The framework answers `413` before the admin's middleware has run, with its own headers and not these, without
starting a session, and with nothing of the body read.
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

**What is compiled in.** `packages!` reads the whole `Cargo.lock` into the application's binary, where the
Packages screen's list is made from it. Whoever can read the binary can read the lock file: the names, versions
and sources of everything the application is built from, private registries and repositories included.

## Adding to the menu

From a service provider's `register`, or the application's `with_services`:

```rust
use otwdesign_admin::RegistersAdmin;

app.admin().menu("Reports", "reports").icon("settings").order(60).capability("see_reports");
```

Without `.capability(..)`, everyone who may enter the admin sees the item. The capability hides the item only. The
page it points at is added beside it:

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

The names of columns, fields and bulk actions are lowercase letters, digits and `_`, starting with a letter. The
application doesn't start with a column or a bulk action named otherwise, and a form with such a field answers
`500`. A view's key is a value, not a name: any text does, and the pages show it as text.

A resource whose changes decide who may do what can ask for the person's password, as Users and Roles do:

```rust
fn confirms_password(&self) -> bool { true }
```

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
`fields` gave them, and nothing for a password. `find` may hand back more than that. The other side of it: a change
to a value a person isn't shown, a password included, doesn't make their open form an old one.
A save that carries no fingerprint, or an empty one, is taken as it is: a script, or a page loaded before this was
added. The admin's own page always sends one.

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
and `update`). `Row::new(id).locked()` shows a row without a link to its edit screen. That is what the list shows
and no more: the row keeps its tick box, and the refusal is what keeps the record shut.

Register it where the menu is filled:

```rust
app.admin().resource(Posts).icon("posts").order(20);
```

### Files: a grid, uploads, an attachment field and "Add Media"

Four building blocks for a resource whose records are files. The media library is a package made of them; any
other package can take uploads the same way. What a browser runs for them is one file of its own, `media.js`
(18 kB; 6 kB compressed), which a page fetches only when it shows one of the four. No other page carries it.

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
  session each end the upload with `403`. An ended session is noticed with `SESSION_DRIVER=database` and `file`.
  With `redis`, `memory`, `cookie` or a driver of your own the framework gives the admin no way to ask, and an
  upload that was on its way when its session was ended is still taken. What is asked is whether the session the
  request came in on is still stored, not whether it is still signed in as this person: the admin's sign-out and
  the framework's take the session away, and an application whose own sign-out keeps the session and forgets
  the user in it ends the session there as well, or is not noticed here.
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

  What is left is the time between the look and the change: someone whose right ends in that moment still has
  this one change kept. Inside a transaction, what the look can see of a change made meanwhile is the
  database's to say. On MySQL and MariaDB, as they come, a transaction goes on reading what it first read, so a
  look that is not the transaction's first read sees the person as they were at that first read, however late
  it is asked: there, do the slow part before the transaction begins and make the look its first read.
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
  says "The connection was lost. Look whether this file is there before you send it again.", or that the file
  could not be uploaded. For a lost connection the page asks no more than that: what it last heard of how far the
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
- **Someone who was signed out**, or whose role was taken away, while a file was on its way is told so where the
  browser hands the answer on ("You are signed out", "Sorry, you are not allowed"); in Firefox the page may know
  only of a lost connection, and says that.
- **What a copy's temporary folder has to hold** is the number of places times the largest file a resource takes,
  and 64 kB each for the forms: four places and files of up to 10 MB are 40 MB. A resource that writes a file
  once more while it works on it, as a package that rewrites pictures may, adds that much again for each place,
  and says so in its own README. A resource whose work on a file outlives the request carries the upload's place
  with it (`UploadPlace::of(request)`), so the file it still holds is still counted. A page made with
  `takes_files` is counted with the uploads, and what it takes is part of the sum where it is the largest.
- **Two people can hold all of a copy's places** as it comes: each has two, and a copy has four. For as long as
  their uploads are on their way, everyone else's uploads to that copy are told to come back. They are people who
  may add files there. The log says when every place of a copy is taken, not more than once a minute, with the
  count and with who holds the places: `Admin: every place for an upload on its way is taken in this copy`, and
  `holders`, the ids of the users whose uploads hold them, each with how many. The line says nothing of any
  request. It is written apart from the upload that was turned away, so it does not begin, as other lines of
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
`bulk` with that one id, behind the same checks.

**An attachment field** is a file of the admin's library, by its record's id:

```rust
Field::attachment("cover", "Cover").shows(file)     // `file`: the Attachment the value names now
Field::attachment("file", "File").disabled().shows(file)   // a preview and nothing else
```

Its value is the id or empty. The admin checks that it could be an id; whether it names a record, and one this
person may use, is the resource's to judge.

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
async fn create(&self, _: &Request, values: &Values) -> laravel::Result<Result<String, Invalid>> { .. }

async fn update(&self, _: &Request, id: &str, values: &Values) -> laravel::Result<Option<Result<(), Invalid>>> { .. }
```

Field kinds: `text`, `email`, `password`, `textarea`, `select`, `checkbox`, `date_time`, `rich_text` and
`attachment` (see "Files" below). `values` holds one entry for each of the
fields the resource gave for this request and for nothing else: whatever else the browser sent is dropped. A field
marked `.disabled()` is shown and never read: its value arrives empty. `.initial(value)` sets what the add screen
starts with. Each value is trimmed (a password is not, and holds no control character), within the field's length, and
of the field's kind: an email is a plain ASCII address such as `name@host.example` (the one rule the sign-in has
too: it starts with a letter or digit, and its host ends in a name), text holds no character that changes the
direction it is read in, a select is one of its options, a tick box is `1` or empty. A textarea takes 16,000
characters unless `.max(..)` says otherwise. An address in another script goes in a text field, and the resource
judges it. Text that comes back from an edit form exactly as the record holds it is not judged again, so a record
from before a rule, or from outside the admin, can still be saved when something else on its form changes. The
admin doesn't try to tell apart two texts that look alike: a name or a title is for people to read, and a resource
that goes by one, as a key, holds it to plain ASCII itself. A password field is required when adding and
may stay empty when editing; its value is never sent to the browser, in no form, and a refused form goes back with
messages only, never with what was typed.

**A date and time** (`Field::date_time`) is the browser's own date-and-time box. Its value is `2026-12-22T14:30`
or empty: a day the calendar has and a minute the clock has, in one spelling, with no time zone. The resource
reads it in the zone it keeps its times in. Years 1000 to 9999 are taken, which a `DATETIME` column holds on every
database; a MySQL or MariaDB `TIMESTAMP` column holds 1970 to 2038 only, and a resource that stores into one
checks the year itself.

**Formatted text** (`Field::rich_text`) is written in WordPress's classic editor: TinyMCE, with a toolbar for
headings, bold, italic, lists, quotes, alignment, links and pictures by address, and a Visual and a Text tab. Its
value is HTML, up to 200,000 characters unless `.max(..)` says otherwise (on MySQL that needs a `MEDIUMTEXT`
column).

Who may save what follows WordPress:

- **Whoever holds `unfiltered_html` saves the HTML they wrote, as they wrote it**: scripts, styles, frames,
  forms, classes, handlers, anything. `admin:install` gives the capability to the Administrator and Editor
  roles, and the Roles screen can give it to another role or take it away. These are people the application
  trusts with its pages: a script one of them saves runs for every visitor of a page that prints the text, an
  administrator signed in to the same site included. Give the capability to nobody you wouldn't give the site to.
- **Everyone else's HTML is filtered when it is saved** (`otwdesign_admin::filter_html`). Kept: `p`, `br`, `hr`,
  `h1` to `h6`, `div`, `span`, `blockquote`, `pre`, `code`, `ul`, `ol`, `li`, `dl`, `dt`, `dd`, tables (`table`,
  `caption`, `thead`, `tbody`, `tfoot`, `tr`, `th`, `td` with `colspan` and `rowspan`), `figure`, `figcaption`,
  the usual ways to mark words (`strong`, `b`, `em`, `i`, `u`, `s`, `strike`, `del`, `ins`, `sub`, `sup`, `small`,
  `mark`, `abbr`, `cite`, `q`, `kbd`, `var`), `a` with `href`, `title` and `target="_blank"`, and `img` with `src`,
  `alt`, `title`, `width` and `height`. A link leads to the web, to mail, to a telephone or to a place on the same
  site, and gets `rel="noopener noreferrer"`; a picture comes from the web or from the same site. The one style
  kept is which side a block's text is aligned to. A picture, and nothing else, keeps three of its classes, as
  WordPress writes them: how it is aligned (`alignleft`, `aligncenter`, `alignright`, `alignnone`), which of its
  sizes it is (`size-thumbnail`, `size-medium`, `size-large`, `size-full`) and which record of the library it is
  (`wp-image-` and a number). Each is written by the filter when it was typed to the letter, one of each at most;
  a class is a hook for a page's styles and scripts, so no other name is ever written. Everything else is left out, and the text inside a tag that is
  left out stays, as in WordPress: a script's source is shown as text, and never run. The form says so under the
  editor to anyone whose HTML is filtered.
- `ADMIN_UNFILTERED_HTML=false` filters everyone's, the Administrator's included, as WordPress's
  `DISALLOW_UNFILTERED_HTML` does. What is already stored stays as it is.
- An application installed before this capability existed gets it at its next `admin:install`. Until then nobody
  holds it and everyone's HTML is filtered. A role made to hold everything the Administrator role holds needs it
  too, to go on managing users and roles.

What a resource stores is therefore HTML to print as it is: written by someone trusted with the site's pages,
or written by the filter. Print the title beside it escaped, like any text.

- **The filter reads a text once, front to back.** It builds no tree and calls no HTML parser, so its work grows
  with the length of the text and with nothing else, whatever the text is built like: the longest text a field
  takes is filtered in under 6 ms (38 ms in an unoptimised build), and 2 MB, the most the framework reads of a
  request, in about 30 ms, measured on an Apple M2. Nothing waits for anything else. What makes its answer safe is what it writes, not
  how it reads: text with every `<` and `>` as an entity, and tags it writes itself from the list above, never
  a tag copied from what was typed. Elements are closed in the order they were opened, at most fifty deep.
  A text's length is asked before it is read, and again of what the filter wrote, which can be longer: each link
  is written out with its `rel`.
- Control characters are dropped for everyone; a database refuses some of them.
- **A text that comes back exactly as the record holds it is passed on untouched**, whoever saves. Someone whose
  HTML is filtered can change a title without taking the scripts out of a body an editor wrote. Once they change
  the body, what they save is theirs, and filtered.
- `otwdesign_admin::filter_html(html)` is the same filter, for HTML a package takes from somewhere it doesn't
  trust, such as an import or a comment form. It is safe to call on text of any size.
- **The editor is a file of its own**, `editor.js` (1.55 MB; 457 KB once a proxy in front of the application
  compresses it, which the framework itself doesn't), with TinyMCE, its skin and its icons inside. Only a form
  with a formatted-text field fetches it, once, and a browser keeps it; every other page of the admin loads what
  it loaded before. Until it has come, and if it never does, the field is a plain box holding the HTML, which
  saves just the same; someone writing in that box when the editor arrives goes on writing, on the Text tab, with
  the cursor where it was.
- **The Visual tab runs nothing of the text it is shown**, and doesn't keep everything: TinyMCE takes scripts
  and handlers out of what it shows, and shuts frames. So a text with code in it opens on the Text tab, and the
  Visual tab says, before anything is typed there, that changing the text there removes or changes that code.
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
    Field::date_time("at", "Publish on").side("Publish"),
    Field::select("parent", "Parent", pages).side("Page Attributes"),
]
```

A select at the side can be the status of what the screen saves:
`Field::select("status", ..).side("Publish").post_status("draft", "pending", "published")`. The Publish box then
has WordPress's buttons in place of one: `Save Draft` (or `Save as Pending`) beside `Publish`; `Schedule` when a
date in the same box lies ahead; `Submit for Review` for someone whose choices don't include the published value;
and `Update` alone once the record is published. The buttons choose among the values the field offers that
person and nothing else.

The editor itself looks and works as WordPress's classic one, with WordPress's own icons: the Visual and Text tabs at its top right, the
toolbar in one row with a second behind its last button (which the browser remembers), the Text tab's buttons
(`b`, `i`, `link`, `b-quote`, `del`, `ins`, `img`, `ul`, `ol`, `li`, `code`), and the line at the bottom with the
place of the cursor and the number of words.

What the admin checks before a resource is asked anything:

- The visitor holds `access_admin` and the capability the resource names for the action. Which records they may
  act on is the resource's to decide, in `find`, `update` and `bulk`.
- `query.view` is one of the resource's views (`fn views`), the links above the list that narrow it.
- `query.sort` names one of the resource's sortable columns, `query.search` is trimmed and at most 200 characters,
  and `query.per_page` is the resource's own, at most 200. A page past the end redirects to the last page.
- A bulk request names one of the resource's bulk actions, which the visitor may run, and carries between 1 and
  200 ids, each at most 191 bytes with no control character. The ids come from the browser: the resource decides
  which of them may be acted on, and does what `action` says and nothing else.
- An id in an address is at most 191 bytes, has no control character, and isn't `.` or `..`.

An id is what the browser sent, not what the record is called. MySQL and MariaDB find the record `home` for the ids
`HOME` and `hómé` too, and MariaDB for `home` with a space after it. A resource keyed by text that has a rule about
one record applies it to the record it loaded, by that record's own key, and never to the id it was sent.

Cells are plain text; the page shows them as text, never as HTML. The address uses WordPress's names: `s`,
`orderby`, `order`, `paged`, and `view` for a view.

## How it is put together

- The admin's routes sit outside the `web` middleware group and carry the same session, cookie and CSRF middleware
  themselves. An application that runs its own Inertia middleware on `web` would otherwise answer every admin visit
  with a reload, because it judges visits by its own asset version.
- A signed-in user's grants are read from Spatie once for each admin request, before anything asks about them.
  A guest, or a user who may not enter, receives the admin's name and nothing else.
- The frontend is React and Inertia. Its building blocks (`resources/js/kit/`) and its stylesheet are its own,
  written with WordPress's class names.
  `npm run build` writes `dist/`, which the crate embeds: `app.js`, `style.css`, `editor.js` (the editor for
  formatted text) and `media.js` (the building blocks for files), each of the two built on its own so that no
  other page carries it, and the brand's pictures. All of it is
  committed, so an application builds the crate without Node; a change to `resources/` or `brand/` is committed
  with the `dist/` it builds. The published crate carries `resources/` and the files that build it beside `dist/`,
  so whoever has the built script has its source.
  The built files hold other people's code under their own licences (TinyMCE under the GPL, with what it
  carries inside it; the rest MIT), which are given in full in `THIRD-PARTY-NOTICES.txt`; `node tools/third-party.mjs` writes that file again after a dependency changes.

## Developing

The crate asks Laravel for its backend-neutral `database` feature, which doesn't compile until some crate in the
build picks a driver. An application always does. Here the tests and `site/` pick SQLite, so build with
`--all-targets` or `--workspace`; a bare `cargo check` of the library alone fails inside `laravel-rust-database`.


`./test-all.sh` runs everything CI runs: the frontend's types and build, `cargo fmt`, `cargo clippy`, then the Rust
tests, the browser tests against the small application in `site/`, and a check of two administrators acting at the
same moment, each on SQLite, PostgreSQL, MySQL and MariaDB. The browser tests run in Chromium. Two files of them
are about what a browser does, `e2e/places.spec.ts` with an answer that comes while it is sending a file and
`e2e/pictures.spec.ts` with a page that is answered with a load of itself as a document, and the whole script runs
those two in Firefox and WebKit as well (by hand: `E2E_ENGINES=all npx playwright test e2e/places.spec.ts e2e/pictures.spec.ts`). It
also builds the crate under another brand, and packs the crate as it would be published and builds it from the
packed files alone.

What the whole script needs: Node and the packages of `package-lock.json` (it runs `npm ci`), Docker with the
three database servers running (below), port 8765 free, and the three browser engines Playwright drives,
installed with `npx playwright install chromium firefox webkit`. It starts each engine before the long part and
stops there, with that command, when one does not start: it never runs with an engine left out. `E2E_FIREFOX`
names a Firefox to start when the installed build isn't the one this version of Playwright looks for.

`./test-all.sh --quick` is the part of it that needs no Docker and no browser, a few minutes long: types, build,
format, lint, the Rust tests on SQLite, the other brand and the packed crate. Run it before a push, and the whole
script before a release. The three servers are containers from
`tests/databases.yml`, so Docker has to be running, with the three started as said below: the script itself
never starts or stops them.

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
`./test-all.sh` uses the three containers of the Compose project `admin-tests`, on whichever Docker engine the
`docker` command talks to, and never starts, stops or removes them: it asks for all three running and healthy,
and says how to start them when they aren't
(`docker compose -p admin-tests -f tests/databases.yml up -d --wait`). On them it empties only its own two
databases, `admin_tests` and `admin_e2e`, and the copies the tests make of the first.

## License

GNU General Public License, version 2 or (at your option) any later version; see [LICENSE](LICENSE) and
[NOTICE](NOTICE). Copyright 2026 OTW SRL.

The editor for formatted text is TinyMCE, which is under the same licence, and that is why the admin is. Two
things follow for an application. Built with this crate and handed to someone else, the application's program
is under the GPL too; running it on your own servers hands it to nobody. And some crates the framework itself
is built with are under the Apache License 2.0 alone, which goes with version 3 of the GPL and not with
version 2, so such a program is distributed under version 3 or later.
