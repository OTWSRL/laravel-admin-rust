# OTW Admin for Laravel Rust

A WordPress-style admin panel for [Laravel Rust](https://laravel.com/rust) applications, as a package. It lives
under `/admin`, brings its own pages and assets, and leaves the application's routes and frontend alone, so it works
beside any frontend or none.

It is early: a sign-in page, the admin frame with its menu, a dashboard, a Users screen (list, add, edit, delete),
a Roles screen, a Packages screen, and list, add and edit screens for any records the application or a package
registers. Laravel Rust
is itself in beta (0.4), so expect changes.

Roles and permissions are [Spatie's](https://github.com/spatie/laravel-permission-rust)
(`spatie-laravel-permission`): the admin keeps nothing of its own. A role is a Spatie role, a capability is a Spatie
permission, and every check in the admin asks Spatie. Whatever the application or another package grants through
Spatie, the admin honours, and the other way round.

## Installing

Add the crate (a path dependency while it is unpublished):

```toml
[dependencies]
otwdesign-laravel-admin = { path = "../laravel-admin-rust" }
spatie-laravel-permission = "0.1.7"
```

Tell the admin about the application's user model:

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

`admin:install` can run any number of times. Run it again after adding a package that brings capabilities.

The admin signs users in through the application's own session guard (`auth.session::<model::Users<User>>()`), so
the site and its admin share one user type and one session. The application needs no Node: the admin's script and
stylesheet are built into the crate.

### Compress responses

The admin's script is 380 kB and its stylesheet 52 kB; nearly all of the script is React and Inertia. Laravel sends
them as they are, so compress responses in the application or in front of it. Gzipped they are 117 kB and 10 kB.
A browser fetches each once: the address carries the file's hash and the response may be kept for a year.

A proxy in front of the application (Caddy, nginx, Cloudflare) does it with no change here. Without one, add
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
only, as WordPress gives every role `read`. A new user starts as a subscriber unless another role is chosen. A user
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

A capability says what a person may do. Who they may do it to is limited too, so that a capability can't be turned
into more than its holder has:

- Nobody edits, deletes or changes the role of a user who holds a capability they don't. An editor given
  `edit_users` can't set an administrator's password.
- Nobody gives a role that holds a capability they don't, and nobody changes their own role.
- On the Roles screen, a person ticks and unticks only the capabilities they hold themselves.
- The Administrator role can't be changed, the built-in roles can't be renamed or deleted, and a role that someone
  still has can't be deleted.
- The last administrator can't be deleted or given another role.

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

### What a request costs

Every admin page runs two queries before its own: one for the signed-in user and one for everything they hold.
However many capabilities, roles, screens or packages there are, it stays two.

| Page | Queries |
| --- | --- |
| Dashboard, Packages, any screen that reads nothing | 2 |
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
| `ADMIN_NAME` | `OTW Admin` | The name shown in the admin. |

## Adding to the menu

From a service provider's `register`, or the application's `with_services`:

```rust
use otwdesign_admin::RegistersAdmin;

app.admin().menu("Reports", "reports").icon("settings").order(60).capability("see_reports");
```

Without `.capability(..)`, everyone who may enter the admin sees the item. The capability hides the item only: the
page behind it does its own check.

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

    async fn bulk(&self, _: &Request, _action: &str, ids: &[String]) -> laravel::Result<Notice> {
        let ids: Vec<i64> = ids.iter().filter_map(|id| id.parse().ok()).collect();
        let deleted = Post::query().filter(Post::id.is_in(ids)).delete().await?;

        Ok(Notice::success(format!("{deleted} posts deleted.")))
    }
}
```

Register it where the menu is filled:

```rust
app.admin().resource(Posts).icon("posts").order(20);
```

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

Field kinds: `text`, `email`, `password`, `textarea`, `select`, `checkbox`. `values` holds one entry for each of
the fields the resource gave for this request and for nothing else: whatever else the browser sent is dropped. A
field marked `.disabled()` is shown and never read: its value arrives empty. `.initial(value)` sets what the add
screen starts with. Each value is trimmed (a
password is not), within the field's length, and of the field's kind: an email has the shape of one, a select is one
of its options, a tick box is `1` or empty. A password field is required when adding and may stay empty when
editing; its value is never sent to the browser, and a refused form goes back with messages only, never with what
was typed.

What the admin checks before a resource is asked anything:

- The visitor holds `access_admin` and the capability the resource names for the action. Which records they may
  act on is the resource's to decide, in `find`, `update` and `bulk`.
- `query.view` is one of the resource's views (`fn views`), the links above the list that narrow it.
- `query.sort` names one of the resource's sortable columns, `query.search` is trimmed and at most 200 characters,
  and `query.per_page` is the resource's own, at most 200. A page past the end redirects to the last page.
- A bulk request names one of the resource's bulk actions and carries between 1 and 200 ids, each at most 191
  bytes. The ids come from the browser: the resource decides which of them may be acted on.

Cells are plain text; the page shows them as text, never as HTML. The address uses WordPress's names: `s`,
`orderby`, `order`, `paged`, and `view` for a view.

## How it is put together

- The admin's routes sit outside the `web` middleware group and carry the same session, cookie and CSRF middleware
  themselves. An application that runs its own Inertia middleware on `web` would otherwise answer every admin visit
  with a reload, because it judges visits by its own asset version.
- A signed-in user's grants are read from Spatie once for each admin request, before anything asks about them.
  A guest, or a user who may not enter, receives the admin's name and nothing else.
- The frontend is React and Inertia, with the UI kit and stylesheet of OTW CMS (`@otwdesign/admin-ui`).
  `npm run build` writes `dist/`, which the crate embeds. Its two files, `app.js` and `style.css`, are committed,
  so an application builds the crate without Node; a change to `resources/` is committed with the `dist/` it builds.

## Developing

The crate asks Laravel for its backend-neutral `database` feature, which doesn't compile until some crate in the
build picks a driver. An application always does. Here the tests and `site/` pick SQLite, so build with
`--all-targets` or `--workspace`; a bare `cargo check` of the library alone fails inside `laravel-rust-database`.


`./test-all.sh` runs everything CI runs: the frontend's types and build, `cargo fmt`, `cargo clippy`, the Rust tests,
and the browser tests against the small application in `site/`.

To look at the admin in a browser:

```sh
E2E_PASSWORD='<a password you choose>' ./e2e/serve.sh
```

Then open http://127.0.0.1:8765/admin and sign in as `admin@example.test` with that password.

## License

Apache License 2.0; see [LICENSE](LICENSE) and [NOTICE](NOTICE). Copyright 2026 OTW SRL.
