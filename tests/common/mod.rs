//! A host application for the tests, with its own users table.
#![allow(dead_code)]

use laravel::auth::{Authenticatable, RememberToken};
use laravel::foundation::ApplicationBuilder;
use laravel::hash::PasswordHash;
use laravel::inertia::{self, Page, RootPage, props};
use laravel::model::{self, create, model};
use laravel::prelude::Request;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use laravel::view::Html;
use otwdesign_admin::capability::ADMINISTRATOR;
use otwdesign_admin::{Action, BulkAction, Column, ListQuery, Listing, Notice, RegistersAdmin, Resource, Row, Sort};
use serde_json::{Value, json};
use spatie_permission::{HasRoles, PermissionRegistrar};

laravel::db::migrations!(pub fn migrations = "tests/migrations");

pub const PASSWORD: &str = "correct-horse-battery";

#[model(table = "accounts")]
#[derive(Authenticatable)]
pub struct Account {
    pub id: i64,
    pub name: String,
    pub email: String,
    #[serde(skip)]
    pub password: PasswordHash,
    #[serde(skip)]
    pub remember_token: Option<RememberToken>,
    /// The application's own mark, which the admin never reads.
    pub staff: bool,
}

// The one line an application writes. Every test's users go through what it makes.
otwdesign_admin::admin_user!(Account, new { staff: false });

/// An account. An administrator gets that role; anyone else gets none, and so can't enter.
pub async fn account(name: &str, administrator: bool) -> laravel::Result<Account> {
    otwdesign_admin::install().await?;
    let account = create!(Account {
        name: name,
        email: format!("{}@example.test", name.to_lowercase()),
        password: PASSWORD,
        staff: administrator,
    })
    .await?;
    if administrator {
        account.assign_role(ADMINISTRATOR).await?;
    }

    Ok(account)
}

/// What a session holds once `account` has typed their password a moment ago, for a test that
/// starts there: when, who, and which password of theirs. The admin keeps the password as a
/// number made from its stored hash, the same way as here; `tests/confirm.rs` reads what a real
/// sign-in keeps and holds the two together.
pub fn typed_by(account: &Account) -> Value {
    use std::hash::{Hash, Hasher};

    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    Some(account.password.as_str()).hash(&mut hasher);

    json!({ "admin.confirmed_at": {
        "at": laravel::now().timestamp().as_second(),
        "user": account.id.to_string(),
        "password": hasher.finish(),
    } })
}

/// An account with the role `role`.
pub async fn account_as(name: &str, role: &str) -> laravel::Result<Account> {
    let account = account(name, false).await?;
    account.assign_role(role).await?;

    Ok(account)
}

/// The host's accounts as an admin list: three to a page, searched by name and email.
pub struct Accounts;

impl Resource for Accounts {
    fn slug(&self) -> &str {
        "accounts"
    }

    fn label(&self) -> &str {
        "Accounts"
    }

    fn noun(&self) -> (&str, &str) {
        ("account", "accounts")
    }

    fn capability(&self, action: Action<'_>) -> &str {
        match action {
            Action::Bulk(_) => "delete_accounts",
            _ => "list_accounts",
        }
    }

    fn columns(&self) -> Vec<Column> {
        vec![
            Column::new("name", "Name").sortable(),
            Column::new("email", "Email").sortable(),
            Column::new("role", "Role"),
        ]
    }

    fn searchable(&self) -> bool {
        true
    }

    fn per_page(&self) -> u64 {
        3
    }

    fn bulk_actions(&self) -> Vec<BulkAction> {
        vec![BulkAction::new("delete", "Delete").confirm("Delete the selected accounts?")]
    }

    async fn list(&self, _: &Request, query: &ListQuery) -> laravel::Result<Listing> {
        let mut accounts = Account::query();
        if let Some(search) = &query.search {
            accounts = accounts.filter(Account::name.contains(search) | Account::email.contains(search));
        }
        accounts = match &query.sort {
            Some(Sort {
                column,
                descending: true,
            }) if column == "email" => accounts.order_by(Account::email.desc()),
            Some(Sort { column, .. }) if column == "email" => accounts.order_by(Account::email),
            Some(Sort { descending: true, .. }) => accounts.order_by(Account::name.desc()),
            Some(_) => accounts.order_by(Account::name),
            None => accounts.order_by(Account::id),
        };
        let page = accounts.paginate(query.per_page).page(query.page).await?;
        let total = page.total();
        let rows = page
            .into_items()
            .into_iter()
            .map(|account| {
                Row::new(account.id)
                    .cell("name", account.name)
                    .cell("email", account.email)
                    .cell("role", if account.staff { "Administrator" } else { "Reader" })
            })
            .collect();

        Ok(Listing { rows, total })
    }

    /// Deletes the ticked accounts: never the one doing the deleting, and never one that holds
    /// a role or a capability. Those are users of the admin, and the Users screen has rules for
    /// them that a plain list like this one doesn't.
    async fn bulk(&self, request: &Request, action: &str, ids: &[String]) -> laravel::Result<Notice> {
        // Each action is named. A resource that runs its one action whatever was asked for runs
        // it for someone who may only run another.
        if action != "delete" {
            laravel::abort!(403);
        }
        let me: Option<Account> = request.user().await?;
        let me = me.map(|account| account.id);
        let ids: Vec<i64> = ids
            .iter()
            .filter_map(|id| id.parse().ok())
            .filter(|id| Some(*id) != me)
            .collect();
        if ids.is_empty() {
            return Ok(Notice::error("You can't delete your own account."));
        }
        let (mut deleted, mut kept) = (0_usize, 0_usize);
        for account in Account::query().filter(Account::id.is_in(ids)).get().await? {
            // Spatie is asked, and not only its rows read: an application's own rule may let
            // someone into the admin who holds no role and no grant.
            let enters = otwdesign_admin::Access::for_user(&account)
                .await?
                .can(otwdesign_admin::capability::ACCESS_ADMIN)
                .await?;
            // And its rows are read in every guard: an account may hold a role in a guard the
            // admin doesn't use, which Spatie's answer for the admin's guard says nothing of.
            let holds = async |table: &'static str| {
                laravel::db::table(table)
                    .filter(
                        laravel::db::col("model_type").eq(<Account as laravel::model::Model>::META.morph)
                            & laravel::db::col("model_id").eq(account.id),
                    )
                    .exists()
                    .await
            };
            if enters || holds("model_has_roles").await? || holds("model_has_permissions").await? {
                kept += 1;
                continue;
            }
            // Deleted as a model, so that what listens for a deleted user hears of it.
            account.delete().await?;
            deleted += 1;
        }
        let kept = if kept == 0 {
            String::new()
        } else {
            format!(
                " {kept} kept: an account that may enter the admin, or holds a role, is deleted on the Users screen."
            )
        };
        if deleted == 0 {
            return Ok(Notice::error(format!("No accounts were deleted.{kept}")));
        }

        Ok(Notice::success(format!("{deleted} accounts deleted.{kept}")))
    }
}

/// The database the tests run on: SQLite in memory, or the server that `ADMIN_TEST_DATABASE_URL`
/// names, such as `mysql://root@127.0.0.1:33069/admin_tests`. On a server, the framework gives
/// each running test a copy of that database of its own.
pub fn database() -> (String, String) {
    match std::env::var("ADMIN_TEST_DATABASE_URL") {
        Ok(url) if !url.is_empty() => {
            let connection = match url.split("://").next().unwrap_or_default() {
                "postgresql" => "postgres",
                scheme => scheme,
            };
            (connection.to_owned(), url)
        }
        _ => ("sqlite".to_owned(), "sqlite::memory:".to_owned()),
    }
}

/// An application with the admin on a database of its own, `name`, which nothing puts back afterwards: for a test
/// that makes and drops tables, which on MySQL and MariaDB ends the transaction every other test runs in.
pub async fn on_a_database_of_its_own(name: &str) -> laravel::Result<Application> {
    Ok(builder_on_a_database_of_its_own(name).await?.create())
}

/// The same, for a test that adds something of its own to the admin.
pub async fn builder_on_a_database_of_its_own(name: &str) -> laravel::Result<ApplicationBuilder> {
    let (connection, url) = database();
    let on = |url: &str| {
        Application::configure()
            .for_testing(env!("CARGO_MANIFEST_DIR"))
            .with_env("DB_CONNECTION", &connection)
            .with_env("DATABASE_URL", url)
    };
    let url = if on_a_server() {
        let there = on(&url).create();
        let made = there.scope(async || {
            // What a test before left running there ends first: PostgreSQL drops no database that somebody is in.
            let ends = format!("select pg_terminate_backend(pid) from pg_stat_activity where datname = '{name}'");
            for sql in [
                if connection == "postgres" {
                    ends
                } else {
                    String::from("do 0")
                },
                format!("drop database if exists {name}"),
                format!("create database {name}"),
            ] {
                laravel::db::default_connection()?
                    .query(laravel::db::AssertSqlSafe(sql))
                    .unprepared()
                    .await?;
            }

            Ok::<_, laravel::Error>(())
        });
        made.await?;
        let (server, _) = url.rsplit_once('/').expect("the address names a database");

        format!("{server}/{name}")
    } else {
        let file = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}.sqlite"));
        let _ = std::fs::remove_file(&file);

        format!("sqlite://{}?mode=rwc", file.display())
    };

    Ok(on(&url)
        .with_migrations(migrations())
        .with_auth(|auth, _| {
            auth.session::<model::Users<Account>>();
        })
        .with_providers(|providers| {
            providers.add(otwdesign_admin::service_provider::<Account>());
        }))
}

/// The address of the database `name` on the server the tests are told of.
pub fn on_the_server(name: &str) -> String {
    let (_, url) = database();
    let (server, _) = url.rsplit_once('/').expect("a server's address");

    format!("{server}/{name}")
}

/// Whether the tests run on a database server, where ids keep counting from test to test.
pub fn on_a_server() -> bool {
    database().0 != "sqlite"
}

/// The type of a text column on PostgreSQL that reads two texts as the same when only an accent tells them apart. `None`
/// before version 12, which has no such column.
pub async fn ignores_accents_on_postgres() -> laravel::Result<Option<&'static str>> {
    let connection = laravel::db::default_connection()?;
    let can: Option<(bool,)> = connection
        .query("select current_setting('server_version_num')::int >= 120000")
        .select_one_as()
        .await?;
    if !can.is_some_and(|(can,)| can) {
        return Ok(None);
    }
    connection
        .query(
            "create collation if not exists \"und-u-ks-level1-x-icu-nd\" \
             (provider = icu, locale = 'und-u-ks-level1', deterministic = false)",
        )
        .statement()
        .await?;

    Ok(Some("varchar(255) collate \"und-u-ks-level1-x-icu-nd\""))
}

/// A host with a database and nothing else. The caller names its users and adds the admin.
pub fn base() -> ApplicationBuilder {
    let (connection, url) = database();

    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_env("DB_CONNECTION", &connection)
        .with_env("DATABASE_URL", &url)
        .with_migrations(migrations())
        .refresh_database()
}

/// A role named `name` that holds `capabilities`, made through Spatie as an application would.
pub async fn role_with(name: &str, capabilities: &[&str]) -> laravel::Result<()> {
    otwdesign_admin::install().await?;
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;
    let role = registrar.find_or_create_role(name, "web", None).await?;
    registrar
        .role(&role)
        .await?
        .give_permissions_to(capabilities.iter().copied())
        .await
}

/// The names of the permissions the role `name` holds.
pub async fn held_by_role(name: &str) -> laravel::Result<Vec<String>> {
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;
    let role = registrar.find_role(name, "web", None).await?;
    let held = registrar.role(&role).await?.permissions().await?;

    Ok(held.iter().map(|permission| permission.name.clone()).collect())
}

/// The account named `name`.
pub async fn named(name: &str) -> laravel::Result<Account> {
    Ok(Account::query()
        .filter(Account::name.eq(name))
        .first()
        .await?
        .unwrap_or_else(|| panic!("no account named {name}")))
}

/// Signs in at the admin and returns the response whose cookies carry the session.
pub async fn enter(app: &Application, name: &str) -> TestResponse {
    app.post("/admin/login")
        .form([
            ("email", format!("{}@example.test", name.to_lowercase())),
            ("password", PASSWORD.to_owned()),
        ])
        .await
}

/// An admin page as the Inertia client receives it.
pub async fn inertia(app: &Application, session: &TestResponse, path: &str) -> Value {
    let version = admin_version(app).await;
    let response = app
        .get(path)
        .header("x-inertia", "true")
        .header("x-inertia-version", &version)
        .with_cookies_from(session)
        .await;
    response.assert_ok();

    response.json()
}

/// The usual host: its users are accounts, and it adds two menu items and a list to the admin.
pub fn bare() -> ApplicationBuilder {
    base()
        .with_auth(|auth, _| {
            auth.session::<model::Users<Account>>();
        })
        .with_providers(|providers| {
            providers.add(otwdesign_admin::service_provider::<Account>());
        })
        .with_services(|app| {
            app.admin().capability("list_accounts", "See accounts");
            app.admin().capability("delete_accounts", "Delete accounts");
            app.admin().menu("Reports", "reports").order(60);
            app.admin().menu("Posts", "/posts/").order(10);
            app.admin().resource(Accounts).icon("users").order(70);
        })
}

pub fn create() -> Application {
    bare().create()
}

/// Lets `time` go by for all that waits for the clock, and for nobody who looks at one on the wall.
pub async fn goes_by(time: std::time::Duration) {
    tokio::time::pause();
    tokio::time::advance(time).await;
    tokio::time::resume();
}

struct HostInertia;

impl inertia::Middleware for HostInertia {
    fn root_view(&self, page: &RootPage<'_>) -> laravel::Result<Html> {
        Ok(Html::raw(format!(
            "<html><body>HOST ROOT {}</body></html>",
            page.body()
        )))
    }

    fn version(&self) -> Option<String> {
        Some("host-9".to_owned())
    }
}

async fn home() -> Page {
    inertia::render("Home", props! { title => "Home" })
}

/// A host that runs its own Inertia middleware on the whole `web` group, as the starter does.
pub fn with_host_inertia() -> Application {
    bare()
        .with_routing(|routing, _| {
            routing.web(|route| {
                route.get("/home", home);
            });
        })
        .with_middleware(|middleware, _| {
            middleware.web(|web| {
                web.append(inertia::middleware(HostInertia));
            });
        })
        .create()
}

/// The asset version an Inertia client of the admin sends, read from a first visit.
pub async fn admin_version(app: &Application) -> String {
    let first = app.get("/admin/login").await;
    first.assert_ok();
    let html = first.text();
    let start = html.find("\"version\":\"").expect("the page object carries a version") + 11;
    let end = html[start..].find('"').unwrap() + start;

    html[start..end].replace("\\/", "/")
}

/// Every line the admin logged, as `field=value` pairs.
static LINES: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
/// The ones among them written as a warning or as an error.
static WARNED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// Keeps the admin's log lines, for the whole test binary: a change is recorded by a task of its
/// own, on whichever thread runs it.
struct Kept;

struct Line<'a>(&'a mut String);

impl tracing::field::Visit for Line<'_> {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        use std::fmt::Write;

        let _ = write!(self.0, "{}={value:?} ", field.name());
    }
}

/// How many lines anything but the admin logged: the framework's own report of an error, say.
static ELSEWHERE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

impl tracing::Subscriber for Kept {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        metadata.is_event()
    }

    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        if !event.metadata().target().starts_with("otwdesign_admin") {
            // The framework's own lines are counted when they say something went wrong, and
            // never kept: the tests read the admin's.
            if *event.metadata().level() <= tracing::Level::WARN {
                ELSEWHERE.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
            return;
        }
        let mut line = String::new();
        event.record(&mut Line(&mut line));
        if *event.metadata().level() <= tracing::Level::WARN {
            WARNED.lock().unwrap().push(line.clone());
        }
        LINES.lock().unwrap().push(line);
    }

    fn enter(&self, _: &tracing::span::Id) {}

    fn exit(&self, _: &tracing::span::Id) {}
}

pub fn keep_the_log() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| tracing::subscriber::set_global_default(Kept).expect("no other log is installed"));
}

/// How many warnings and errors anything but the admin has logged since the last call.
pub fn logged_elsewhere() -> usize {
    ELSEWHERE.swap(0, std::sync::atomic::Ordering::SeqCst)
}

/// The lines logged since the last call that say `what`.
pub fn logged(what: &str) -> Vec<String> {
    WARNED.lock().unwrap().clear();
    let mut lines = LINES.lock().unwrap();
    let said = lines.iter().filter(|line| line.contains(what)).cloned().collect();
    lines.clear();

    said
}

/// The same, of the lines written as a warning or as an error: what a site that logs warnings
/// and up gets to read.
pub fn warned(what: &str) -> Vec<String> {
    LINES.lock().unwrap().clear();
    let mut lines = WARNED.lock().unwrap();
    let said = lines.iter().filter(|line| line.contains(what)).cloned().collect();
    lines.clear();

    said
}

/// Whether the change that got `answer`, sent from the form at `form`, was refused because those before it left it no room.
/// Whoever sent it is back at the form then, and it says so.
pub async fn finds_no_room(app: &Application, answer: &TestResponse, form: &str) -> bool {
    if answer.status() != 302 {
        return false;
    }
    let page = app.get(form).with_cookies_from(answer).await;

    page.text().contains("so nothing was changed by this one")
}
