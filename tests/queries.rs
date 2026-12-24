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
use otwdesign_admin::{Access, Action, Column, Field, ListQuery, Listing, RegistersAdmin, Resource};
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

/// The queries one visit to `path` runs.
async fn visit(app: &Application, session: &TestResponse, queries: &Queries, path: &str) -> Vec<String> {
    queries.take();
    inertia(app, session, path).await;

    queries.take()
}

/// The queries `path` runs when a browser loads it as a document, not from inside the open page.
async fn document(app: &Application, session: &TestResponse, queries: &Queries, path: &str) -> Vec<String> {
    queries.take();
    app.get(path).with_cookies_from(session).await.assert_ok();

    queries.take()
}

/// What each page may run. The signed-in user is one query and their grants are one more, on
/// every page; the rest is the page's own. Raising a number here is a decision, not a fix.
const BUDGET: [(&str, usize); 9] = [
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
    // The person's own row, held, and the write. No lock on users and roles.
    ("/admin/profile", 6),
    ("/admin/users/{user}/edit", 22),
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
