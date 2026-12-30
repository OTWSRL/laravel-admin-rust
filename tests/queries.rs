//! How many queries an admin page runs, that the number doesn't grow with the data, and that
//! the one query for a user's grants says what Spatie says.

mod common;

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, PoisonError};

use common::*;
use laravel::db;
use laravel::prelude::Request;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use otwdesign_admin::{Access, Action, Column, Field, Invalid, ListQuery, Listing, RegistersAdmin, Resource, Values};
use spatie_permission::{GrantModel, HasRoles, Permission, PermissionRegistrar, Subject};

/// Every query run since the last `take`.
#[derive(Clone, Default)]
struct Queries(Arc<Mutex<Vec<String>>>);

impl Queries {
    fn listen() -> Self {
        let queries = Self::default();
        let seen = queries.clone();
        db::listen(move |query| {
            seen.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(query.sql.clone());
        });

        queries
    }

    fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// What a page asked, without the point a look on a server is taken back to (`look_in_turn`): it is outside a test a
/// transaction, and ends once the answer is on its way.
fn asked(ran: Vec<String>) -> Vec<String> {
    ran.into_iter().filter(|query| !query.contains("SAVEPOINT")).collect()
}

/// The queries one visit to `path` runs.
async fn visit(app: &Application, session: &TestResponse, queries: &Queries, path: &str) -> Vec<String> {
    queries.take();
    inertia(app, session, path).await;

    asked(queries.take())
}

/// The queries `path` runs when a browser loads it as a document, not from inside the open page.
async fn document(app: &Application, session: &TestResponse, queries: &Queries, path: &str) -> Vec<String> {
    queries.take();
    app.get(path).with_cookies_from(session).await.assert_ok();

    asked(queries.take())
}

/// What each page may run. The signed-in user is one query and their grants are one more, on
/// every page; the rest is the page's own. Raising a number here is a decision, not a fix.
const BUDGET: [(&str, usize); 10] = [
    ("/admin", 2),
    ("/admin/packages", 2),
    // A person's own profile is drawn from the user the request already carries.
    ("/admin/profile", 2),
    // Roles and what they hold: two. Whether the person manages is answered from those and
    // from their grants, which are already read.
    ("/admin/roles", 4),
    ("/admin/roles/new", 4),
    ("/admin/roles/{role}/edit", 4),
    // Roles: two. The count: one. The page of users with their roles, through Spatie: five.
    ("/admin/users", 10),
    ("/admin/users/new", 4),
    // Roles: two. Those who are to go: one. What is theirs is the packages' to ask, and who gets it one more, where there is
    // something.
    ("/admin/users/delete?ids={user}", 5),
    // Roles: two. The user with their roles and direct grants, through Spatie: five.
    ("/admin/users/{user}/edit", 9),
];

/// `role` and `user` are the ids of a role and of a user to open: on a database server ids keep
/// counting from one test to the next, so the paths can't name them ahead.
async fn assert_within_budget(app: &Application, session: &TestResponse, queries: &Queries, role: i64, user: i64) {
    for (path, budget) in BUDGET {
        let path = &path
            .replace("{role}", &role.to_string())
            .replace("{user}", &user.to_string());
        let ran = visit(app, session, queries, path).await;
        assert_eq!(ran.len(), budget, "{path} ran:\n  {}", ran.join("\n  "));
        // Loaded as a document, the page runs the same: none of these names a picture source,
        // so nothing is read for the policy of its answer.
        let ran = document(app, session, queries, path).await;
        assert_eq!(ran.len(), budget, "{path}, as a document, ran:\n  {}", ran.join("\n  "));
    }
}

#[laravel::test(app = create)]
async fn a_page_runs_a_fixed_number_of_queries_however_much_there_is(app: Application) -> laravel::Result<()> {
    account("Ada", true).await?;
    let ben = account_as("Ben", "editor").await?;
    let editor = laravel::resolve::<PermissionRegistrar>()
        .await?
        .find_role("editor", "web", None)
        .await?
        .id;
    let session = enter(&app, "Ada").await;
    let queries = Queries::listen();

    assert_within_budget(&app, &session, &queries, editor, ben.id).await;

    // Thirty more users, six more roles and a direct grant: the same numbers.
    for number in 0..6 {
        role_with(
            &format!("team_{number}"),
            &["access_admin", "list_users", "list_accounts"],
        )
        .await?;
    }
    for number in 0..30 {
        account_as(&format!("User{number}"), &format!("team_{}", number % 6)).await?;
    }
    named("Ben").await?.give_permission_to("delete_accounts").await?;

    assert_within_budget(&app, &session, &queries, editor, ben.id).await;

    Ok(())
}

/// What each save may run, the queries that let the request in included. A save reads again,
/// behind its lock, everything that decides it, so these are larger than a page's: what is
/// pinned is that they stay what they are. Raising a number here is a decision, not a fix.
const SAVES: [(&str, usize); 3] = [
    // The person's own row, held, what they may do and whether their session is there still, and the write. No lock on
    // users and roles.
    ("/admin/profile", 7),
    // Their row is held by a statement of its own, between the manager's and the look at who asks.
    ("/admin/users/{user}/edit", 23),
    ("/admin/roles/{role}/edit", 21),
];

#[laravel::test(app = create)]
async fn a_save_runs_a_fixed_number_of_queries(app: Application) -> laravel::Result<()> {
    account("Ada", true).await?;
    let ben = account_as("Ben", "editor").await?;
    let editor = laravel::resolve::<PermissionRegistrar>()
        .await?
        .find_role("editor", "web", None)
        .await?
        .id;
    let (adas, bens) = (enter(&app, "Ada").await, enter(&app, "Ben").await);
    let queries = Queries::listen();
    let forms: [(&TestResponse, Vec<(&str, &str)>); 3] = [
        (&bens, vec![("values[name]", "Ben B"), ("values[password]", "")]),
        (
            &adas,
            vec![
                ("values[name]", "Benny"),
                ("values[email]", "ben@example.test"),
                ("values[password]", ""),
                ("values[role]", "editor"),
            ],
        ),
        (
            &adas,
            vec![
                ("values[name]", "editor"),
                ("values[can_access_admin]", "1"),
                ("values[can_list_packages]", "1"),
                // The Editor role holds this one as installed, and keeps it here: the save gives
                // one capability and takes none.
                ("values[can_unfiltered_html]", "1"),
            ],
        ),
    ];

    for ((path, budget), (session, form)) in SAVES.into_iter().zip(forms) {
        let path = &path
            .replace("{role}", &editor.to_string())
            .replace("{user}", &ben.id.to_string());
        queries.take();
        app.put(path)
            .with_cookies_from(session)
            .form(form)
            .await
            .assert_redirect_to(path);
        let ran = queries.take();
        assert_eq!(ran.len(), budget, "a save at {path} ran:\n  {}", ran.join("\n  "));
    }
    assert_eq!(named("Benny").await?.id, ben.id, "the saves were made");

    Ok(())
}

/// What Spatie itself says `user` holds in its default guard.
/// Jottings, kept nowhere: a resource with a formatted text that asks its database nothing, so
/// that every statement of its save is the admin's own. `checks` is what it answers when asked
/// whether it checks what it stored.
struct Jottings {
    checks: bool,
}

impl otwdesign_admin::Resource for Jottings {
    fn slug(&self) -> &str {
        "jottings"
    }

    fn label(&self) -> &str {
        "Jottings"
    }

    fn capability(&self, _: Action<'_>) -> &str {
        "access_admin"
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("title", "Title")]
    }

    async fn fields(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
        Ok(vec![Field::text("title", "Title"), Field::rich_text("body", "Body")])
    }

    fn creatable(&self) -> bool {
        true
    }

    fn checks_what_it_stored(&self) -> bool {
        self.checks
    }

    async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
        Ok(Listing {
            total: 0,
            rows: Vec::new(),
        })
    }

    async fn create(&self, _: &Request, _: &Values) -> laravel::Result<Result<String, Invalid>> {
        Ok(Ok("1".to_owned()))
    }
}

fn with_jottings(checks: bool) -> Application {
    bare()
        .with_services(move |app| {
            app.admin().resource(Jottings { checks });
        })
        .create()
}

/// What an add through a resource's form runs for the admin itself: the signed-in user and
/// their grants.
const ADD: usize = 2;

/// A formatted text is safe to show only as it was written, whoever wrote it, and a database
/// can store something else. Whether one did is for whoever wrote the text to read back, where
/// it was written (`stored_as_written`: one statement of the RESOURCE's own on MySQL, MariaDB
/// and PostgreSQL for each formatted text a save WRITES, pinned by `tests/written.rs`).
///
/// What is pinned, and why: the admin itself asks no server anything about it, on any save, for
/// any role, on any database. For a resource that checks it runs what it runs for any add, and
/// for one that doesn't it refuses the text with the same two statements. And the resource's one
/// statement is only on a write that changes the text: `tests/written.rs`
/// (`a_resource_that_checks_reads_back_each_formatted_text_it_wrote`,
/// `a_whole_text_saved_as_it_is_stored_is_left_byte_for_byte`) pins NO statement more on a save
/// that leaves a formatted text as the record holds it, for someone whose HTML is filtered and
/// for someone who writes any HTML, and NONE on SQLite for any save. No page view runs it.
#[laravel::test]
async fn a_save_of_formatted_text_costs_the_admin_no_statement() -> laravel::Result<()> {
    for checks in [true, false] {
        let app = with_jottings(checks);
        app.scope(async || {
            account("Ada", true).await?;
            account_as("Dev", "subscriber").await?;
            let (adas, devs) = (enter(&app, "Ada").await, enter(&app, "Dev").await);
            let queries = Queries::listen();
            // Where the resource doesn't check, a formatted text goes back to the form,
            // whoever sent it.
            let written = if checks {
                "/admin/jottings"
            } else {
                "/admin/jottings/new"
            };
            let saves: [(&str, &TestResponse, &str, &str); 4] = [
                ("a filtered text", &devs, "<p>Filtered</p>", written),
                ("no formatted text", &devs, "", "/admin/jottings"),
                ("a text that says nothing", &devs, "<p> </p>", "/admin/jottings"),
                (
                    "a text from someone who writes any HTML",
                    &adas,
                    "<p>As written</p>",
                    written,
                ),
            ];
            for (what, session, body, onward) in saves {
                queries.take();
                app.post("/admin/jottings")
                    .with_cookies_from(session)
                    .form([("values[title]", "A jotting"), ("values[body]", body)])
                    .await
                    .assert_redirect_to(onward);
                let ran = queries.take();
                assert_eq!(
                    ran.len(),
                    ADD,
                    "an add with {what} (checks: {checks}) ran:\n  {}",
                    ran.join("\n  ")
                );
            }

            Ok::<(), laravel::Error>(())
        })
        .await?;
    }

    Ok(())
}

async fn spatie_says(user: &Account) -> laravel::Result<BTreeSet<String>> {
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;
    let held = registrar.for_model(user)?.get_all_permissions().await?;

    Ok(held.iter().map(|grant| grant.grant_name().to_owned()).collect())
}

#[laravel::test(app = create)]
async fn the_one_query_for_grants_says_what_spatie_says(_app: Application) -> laravel::Result<()> {
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;
    let ada = account("Ada", true).await?;
    let ben = account_as("Ben", "editor").await?;
    let cara = account("Cara", false).await?;
    let dev = account("Dev", false).await?;

    // Ben: a role, a second role, and a grant of his own.
    role_with("support", &["list_users", "list_accounts"]).await?;
    ben.assign_role("support").await?;
    ben.give_permission_to("delete_accounts").await?;
    // Cara: no role, only grants of her own.
    cara.give_permission_to("access_admin").await?;
    cara.give_permission_to("list_packages").await?;

    // Another guard's grants, under names the default guard has too, count for nothing here.
    let elsewhere = registrar.find_or_create_role("administrator", "api", None).await?;
    registrar
        .role(&elsewhere)
        .await?
        .give_permission_to(registrar.find_or_create_permission("manage_roles", "api").await?.id)
        .await?;
    for user in [&ben, &dev] {
        let there = registrar.user(Subject::for_model(user, "api"))?;
        there.assign_role(elsewhere.id).await?;
        there
            .give_permission_to(registrar.find_or_create_permission("edit_users", "api").await?.id)
            .await?;
    }
    // Nor does a permission of this guard that a row puts in the other guard's role: Spatie
    // refuses to make such a row, and doesn't read one that is there.
    let delete_users = registrar.find_permission("delete_users", "web").await?;
    db::table("role_has_permissions")
        .insert(db::values! { role_id: elsewhere.id, permission_id: delete_users.id })
        .await?;
    // Nor does a role held by another kind of model that has the same key.
    let administrator = registrar.find_role("administrator", "web", None).await?;
    db::table("model_has_roles")
        .insert(db::values! { role_id: administrator.id, model_type: "visitor", model_id: dev.id })
        .await?;

    let every_name: BTreeSet<String> = Permission::query()
        .get()
        .await?
        .into_iter()
        .map(|permission| permission.name)
        .chain(["nobody_holds_this".to_owned()])
        .collect();
    let mut holders = 0;
    for user in [&ada, &ben, &cara, &dev] {
        let expected = spatie_says(user).await?;
        let access = Access::for_user(user).await?;
        let mut answered = BTreeSet::new();
        for name in &every_name {
            if access.can(name).await? {
                answered.insert(name.clone());
            }
        }
        assert_eq!(answered, expected, "{} holds", user.name);
        holders += usize::from(!expected.is_empty());
    }
    // The comparison had something to compare: three of the four hold something, and Dev,
    // whose only grants are another guard's and another model's, holds nothing.
    assert_eq!(holders, 3);
    assert!(spatie_says(&dev).await?.is_empty());
    assert_eq!(
        spatie_says(&ben).await?,
        BTreeSet::from(
            [
                "access_admin",
                "list_users",
                "list_accounts",
                "delete_accounts",
                "unfiltered_html"
            ]
            .map(str::to_owned)
        )
    );

    Ok(())
}

/// Databases differ on whether `See_Things` and `see_things` are one name: MySQL and MariaDB say
/// yes by default, PostgreSQL and SQLite say no. Whatever Spatie makes of that, the admin makes
/// the same: a user holds a capability in the admin exactly when Spatie's `can` says so.
#[laravel::test(app = create)]
async fn a_name_in_other_capitals_is_answered_as_spatie_answers_it(_app: Application) -> laravel::Result<()> {
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;
    let ada = account("Ada", true).await?;
    // A permission of the application's own, spelled with capitals, given to Cara directly and
    // to Dev through a role. Eve holds nothing.
    registrar.find_or_create_permission("See_Things", "web").await?;
    let cara = account("Cara", false).await?;
    cara.give_permission_to("See_Things").await?;
    cara.give_permission_to("access_admin").await?;
    let role = registrar.find_or_create_role("clerks", "web", None).await?;
    registrar.role(&role).await?.give_permission_to("See_Things").await?;
    let dev = account("Dev", false).await?;
    dev.assign_role("clerks").await?;
    let eve = account("Eve", false).await?;
    let asked = [
        "See_Things",
        "see_things",
        "SEE_THINGS",
        "see_things ",
        "sëe_things",
        "access_admin",
        "Access_Admin",
        "list_accounts",
        "List_Accounts",
        "LIST_ACCOUNTS",
        "manage_roles",
    ];
    let compare = async |when: &str| -> laravel::Result<()> {
        for user in [&ada, &cara, &dev, &eve] {
            let access = Access::for_user(user).await?;
            for name in asked {
                let spatie = registrar.for_model(user)?.can(name).await.unwrap_or(false);
                assert_eq!(
                    access.can(name).await?,
                    spatie,
                    "{when}, {} and `{name}`: the admin and Spatie disagree",
                    user.name
                );
            }
        }
        Ok(())
    };
    compare("with a permission of the application's own in capitals").await?;

    // A capability of the admin's own, respelled in the table after it was installed.
    db::table("permissions")
        .filter(db::col("name").eq("list_accounts"))
        .update(db::values! { name: "List_Accounts" })
        .await?;
    registrar.forget_cached_permissions().await?;
    compare("with one of the admin's capabilities respelled").await?;

    Ok(())
}

/// Whether the library names a place when it is asked.
static NAMES_A_PLACE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// A library that reads the database to say where its pictures come from, as a package does
/// that keeps its places in a table: one query each time it is asked. Its list reads the
/// database once too, with a query of its own.
struct Shelves;

impl Resource for Shelves {
    fn slug(&self) -> &str {
        "shelves"
    }

    fn label(&self) -> &str {
        "Shelves"
    }

    fn capability(&self, _: Action<'_>) -> &str {
        "see_shelves"
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("name", "Name")]
    }

    fn grid(&self) -> bool {
        true
    }

    async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
        // A count no page of the admin makes: the page's own work, which the test can tell.
        db::table("roles").count().await?;

        Ok(Listing::default())
    }

    async fn picture_sources(&self, _: &Request) -> laravel::Result<Vec<String>> {
        // Another such count, so the test can tell this read from the page's own.
        let places = db::table("permissions").count().await?;
        if !NAMES_A_PLACE.load(std::sync::atomic::Ordering::SeqCst) {
            return Ok(Vec::new());
        }

        Ok(vec![format!("https://storage.example.com/shelf-{places}")])
    }
}

/// A form with formatted text, which shows the library's pictures, and a list that shows none.
struct Leaflets;

impl Resource for Leaflets {
    fn slug(&self) -> &str {
        "leaflets"
    }

    fn label(&self) -> &str {
        "Leaflets"
    }

    fn capability(&self, _: Action<'_>) -> &str {
        "list_accounts"
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("title", "Title")]
    }

    fn creatable(&self) -> bool {
        true
    }

    async fn fields(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
        Ok(vec![Field::rich_text("body", "Body")])
    }

    async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
        Ok(Listing::default())
    }
}

fn with_a_library_that_reads() -> Application {
    bare()
        .with_services(|app| {
            app.admin().capability("see_shelves", "See shelves");
            app.admin().resource(Shelves);
            app.admin().resource(Leaflets);
            app.admin().library("shelves");
        })
        .create()
}

/// What naming a page's picture sources costs, and where: the resource's own read, once, on a
/// document of a page that shows its pictures and on a visit to one, and nothing anywhere else.
/// A visit that is answered with a load as a document runs nothing of the page.
#[laravel::test(app = with_a_library_that_reads)]
async fn naming_a_pages_pictures_costs_the_resources_own_read_and_only_where_they_are_shown(
    app: Application,
) -> laravel::Result<()> {
    account("Ada", true).await?;
    role_with("leafleteer", &["access_admin", "list_accounts"]).await?;
    account_as("Lee", "leafleteer").await?;
    let (session, lees) = (enter(&app, "Ada").await, enter(&app, "Lee").await);
    let version = admin_version(&app).await;
    let queries = Queries::listen();
    // The library's read of its places, and the read its list makes for its page.
    let reads = |ran: &[String]| {
        let of = |table: &str| {
            ran.iter()
                .filter(|sql| sql.contains("count(") && sql.contains(table))
                .count()
        };

        (
            ran.len(),
            of("\"permissions\"") + of("`permissions`"),
            of("\"roles\"") + of("`roles`"),
        )
    };
    // The queries a visit to `path` runs, and the status it is answered with.
    let inside = async |session: &TestResponse, path: &str| {
        queries.take();
        let answer = app
            .get(path)
            .header("x-inertia", "true")
            .header("x-inertia-version", &version)
            .with_cookies_from(session)
            .await;

        (answer.status().as_u16(), reads(&queries.take()))
    };

    // The library's own list, in either shape, and a form that shows its pictures, loaded as a
    // document: the signed-in user, their grants, the library's one read, and what the page
    // itself reads.
    NAMES_A_PLACE.store(true, std::sync::atomic::Ordering::SeqCst);
    for (path, pages_own) in [
        ("/admin/shelves", 1),
        ("/admin/shelves?mode=list", 1),
        ("/admin/leaflets/new", 0),
    ] {
        let ran = document(&app, &session, &queries, path).await;
        assert_eq!(
            reads(&ran),
            (3 + pages_own, 1, pages_own),
            "{path} ran:\n  {}",
            ran.join("\n  ")
        );
        // A visit to such a page is answered with a load of it as a document: the admin's own
        // two and the library's read, and nothing of the page.
        assert_eq!(inside(&session, path).await, (409, (3, 1, 0)), "a visit of {path}");
    }
    // The page asking for itself again (its paging, its search, the redirect after a save) is
    // drawn inside its own document: what it ran before, and nobody asked.
    for (path, pages_own) in [("/admin/shelves?mode=list", 1), ("/admin/leaflets/new", 0)] {
        queries.take();
        let from = format!("http://localhost{}", path.split('?').next().unwrap_or(path));
        let answer = app
            .get(path)
            .header("x-inertia", "true")
            .header("x-inertia-version", &version)
            .header("referer", &from)
            .with_cookies_from(&session)
            .await;
        answer.assert_ok();
        assert_eq!(
            reads(&queries.take()),
            (2 + pages_own, 0, pages_own),
            "{path}, asked for from itself"
        );
    }
    // While the library names nothing, a visit is drawn inside the open page: what it ran
    // before, and the library's one read, since nobody can say "nothing" without being asked.
    NAMES_A_PLACE.store(false, std::sync::atomic::Ordering::SeqCst);
    for (path, pages_own) in [
        ("/admin/shelves", 1),
        ("/admin/shelves?mode=list", 1),
        ("/admin/leaflets/new", 0),
    ] {
        assert_eq!(
            inside(&session, path).await,
            (200, (3 + pages_own, 1, pages_own)),
            "a visit of {path}"
        );
        let ran = document(&app, &session, &queries, path).await;
        assert_eq!(
            reads(&ran),
            (3 + pages_own, 1, pages_own),
            "{path} ran:\n  {}",
            ran.join("\n  ")
        );
    }
    NAMES_A_PLACE.store(true, std::sync::atomic::Ordering::SeqCst);
    // Someone who may open the form and may not see the library: the library is not asked, as a
    // document or from inside the page, and whether they may see it is no query.
    let ran = document(&app, &lees, &queries, "/admin/leaflets/new").await;
    assert_eq!(reads(&ran), (2, 0, 0), "the form ran:\n  {}", ran.join("\n  "));
    assert_eq!(inside(&lees, "/admin/leaflets/new").await, (200, (2, 0, 0)));
    // The chooser's rows are no document and no visit.
    queries.take();
    app.get("/admin/shelves/pick")
        .with_cookies_from(&session)
        .await
        .assert_ok();
    let ran = queries.take();
    assert_eq!(reads(&ran), (3, 0, 1), "the chooser ran:\n  {}", ran.join("\n  "));
    // A list that shows nothing of the library, the dashboard and the sign-in page: nothing more
    // than without a library, as a document or from inside the page.
    for (path, budget) in [("/admin/leaflets", 2), ("/admin", 2), ("/admin/users", 10)] {
        let ran = document(&app, &session, &queries, path).await;
        assert_eq!(
            (ran.len(), reads(&ran).1),
            (budget, 0),
            "{path} ran:\n  {}",
            ran.join("\n  ")
        );
        let ran = visit(&app, &session, &queries, path).await;
        assert_eq!(
            (ran.len(), reads(&ran).1),
            (budget, 0),
            "a visit of {path} ran:\n  {}",
            ran.join("\n  ")
        );
    }
    queries.take();
    app.get("/admin/login").await.assert_ok();
    assert_eq!(
        queries.take(),
        Vec::<String>::new(),
        "the sign-in page read the database"
    );

    Ok(())
}

/// One refused sign-in from the client at `address`, and the statements it ran: the
/// application's own and the cache's, which is kept in the database here. The framework's cache
/// store clears rows whose time is up in a task of its own, once in a while; what that task
/// runs is nobody's sign-in and is left out.
async fn refused_from(app: &Application, queries: &Queries, address: &str, email: &str) -> Vec<String> {
    refused_with(app, queries, address, email, "a guess").await
}

/// The same, with the password `password`.
async fn refused_with(app: &Application, queries: &Queries, address: &str, email: &str, password: &str) -> Vec<String> {
    queries.take();
    app.post("/admin/login")
        .from("/admin/login")
        .header("x-forwarded-for", address)
        .form([("email", email), ("password", password)])
        .await
        .assert_guest();

    queries
        .take()
        .into_iter()
        .filter(|sql| {
            let on_the_cache = sql.contains("`cache`") || sql.contains("\"cache\"");
            let clears = on_the_cache && (sql.contains("limit 1000") || sql.contains(" in ("));
            !(clears || sql.contains("cache_locks"))
        })
        .collect()
}

/// What a refused sign-in costs with the counts where a site of several copies keeps them, in
/// the database: seven statements, for an address that is an account's and for one nobody has,
/// while the client is within the ten lines it may leave about addresses nobody has and beyond
/// them.
///
/// The seven: the address in its stored spelling; the count of tries at it (read, written);
/// the account the framework looks the password up for; the account the line would name; the
/// client's count of such lines (read, written while it is within its ten; read, and the "there
/// were more" line's own count read, beyond). The fifth is run beyond the ten as well, where
/// a line that names nobody is no longer written: a try at an account's password is always
/// written down, so the account is looked for, and it is looked for when the address is
/// nobody's too, so that an address with an account costs exactly what one without does. A
/// refusal that took a statement less for one kind would tell whoever times it which
/// addresses have accounts.
///
/// The right password of an account that may not enter the admin is refused as a wrong one is,
/// and costs the seven as well: in place of the account the line would name, the account's
/// grants are read, and the refusal is counted for the client like any other. A refusal that
/// was cheaper there would tell whoever times it that the password is the account's.
#[laravel::test]
async fn a_refused_sign_in_runs_a_fixed_number_of_statements_with_the_counts_in_the_database() -> laravel::Result<()> {
    let app = bare()
        .with_env("CACHE_STORE", "database")
        .with_middleware(|middleware, _| {
            middleware.trust_proxies(["127.0.0.1", "0.0.0.0"]);
        })
        .create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        app.get("/admin/login").await.assert_ok();
        let queries = Queries::listen();
        let client = "203.0.113.70";
        // Sam holds no role that enters the admin.
        let sam = account("Sam", false).await?;
        let (hers, nobodys) = (ada.email.as_str(), "nobody@example.test");
        // Each address typed once, so that its count of tries is a row that is there: a first
        // try writes that row with a statement more, whoever's address it is.
        refused_from(&app, &queries, client, hers).await;
        refused_from(&app, &queries, client, nobodys).await;
        refused_from(&app, &queries, client, &sam.email).await;

        for beyond in [false, true] {
            if beyond {
                // Twelve more at addresses nobody has: the client is beyond its ten lines.
                for typed in 0..12 {
                    refused_from(&app, &queries, client, &format!("nobody-{typed}@example.test")).await;
                }
            }
            let for_an_account = refused_from(&app, &queries, client, hers).await;
            let for_nobody = refused_from(&app, &queries, client, nobodys).await;
            assert_eq!(
                for_an_account.len(),
                7,
                "beyond the ten lines: {beyond}; an account's address ran:\n  {}",
                for_an_account.join("\n  ")
            );
            assert_eq!(
                for_nobody.len(),
                7,
                "beyond the ten lines: {beyond}; an address nobody has ran:\n  {}",
                for_nobody.join("\n  ")
            );
            assert_eq!(for_an_account, for_nobody, "beyond the ten lines: {beyond}");

            let a_wrong_password = refused_from(&app, &queries, client, &sam.email).await;
            let the_right_one = refused_with(&app, &queries, client, &sam.email, PASSWORD).await;
            assert_eq!(a_wrong_password, for_nobody, "beyond the ten lines: {beyond}");
            assert_eq!(
                the_right_one.len(),
                7,
                "beyond the ten lines: {beyond}; the right password of an account that may not enter ran:\n  {}",
                the_right_one.join("\n  ")
            );
        }

        Ok(())
    })
    .await
}

/// Whoever ticked "Remember Me" brings that cookie with every request. A page asks no more for it, and neither does the one that
/// opens a session by it.
#[laravel::test]
async fn a_page_costs_no_more_with_remember_me() -> laravel::Result<()> {
    let app = bare().create();
    app.scope(async || {
        account("Ada", true).await?;
        let form = [("email", "ada@example.test"), ("password", PASSWORD), ("remember", "1")];
        let signed_in = app.post("/admin/login").form(form).await;
        app.get("/admin/profile")
            .with_cookies_from(&signed_in)
            .await
            .assert_ok();
        let session = signed_in.cookie("laravel_session").expect("a session");
        let remembered = signed_in.cookie("remember_web").expect("it is remembered");

        let queries = Queries::listen();
        let mut ran = Vec::new();
        for (session, remembered) in [
            (Some(&session), None),
            (Some(&session), Some(&remembered)),
            (None, Some(&remembered)),
        ] {
            let mut page = app.get("/admin");
            if let Some(session) = session {
                page = page.cookie("laravel_session", session);
            }
            if let Some(remembered) = remembered {
                page = page.cookie("remember_web", remembered);
            }
            page.await.assert_ok();
            ran.push(queries.take());
        }
        assert_eq!(ran[0], ran[1]);
        assert_eq!(ran[0], ran[2]);

        Ok(())
    })
    .await
}
