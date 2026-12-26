//! The few places a change takes while it is on its way: who may take one is asked before it is
//! taken. `tests/concurrency.py` sends the floods that show what that is for, on each database
//! server; this holds the order, on every database.

mod common;

use std::sync::{Arc, Mutex, PoisonError};

use common::*;
use laravel::db;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use serde_json::json;
use spatie_permission::PermissionRegistrar;

/// Every statement run since the last `take`.
#[derive(Clone, Default)]
struct Statements(Arc<Mutex<Vec<String>>>);

impl Statements {
    fn listen() -> Self {
        let statements = Self::default();
        let seen = statements.clone();
        db::listen(move |query| {
            seen.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(query.sql.to_lowercase());
        });

        statements
    }

    fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// Whether a change was begun: its transaction opened, or a row asked for to be held, which is
/// the first thing a change does behind it. SQLite says the first and holds no rows; the
/// database servers say the second.
fn began(statements: &[String]) -> bool {
    statements
        .iter()
        .any(|sql| sql.starts_with("begin") || sql.starts_with("start transaction") || sql.contains(" for update"))
}

/// Everything the Administrator role holds but one capability: every screen's own capability
/// for users and roles is there, and the person still doesn't manage.
async fn almost_a_manager(name: &str) -> laravel::Result<Account> {
    let all = held_by_role("administrator").await?;
    let but_one: Vec<&str> = all
        .iter()
        .map(String::as_str)
        .filter(|capability| *capability != "list_packages")
        .collect();
    assert_eq!(but_one.len() + 1, all.len(), "one capability is left out");
    role_with("almost", &but_one).await?;

    account_as(name, "almost").await
}

/// The six changes to users and roles.
const CHANGES: [&str; 6] = [
    "delete users",
    "delete roles",
    "add a user",
    "save a user",
    "add a role",
    "save a role",
];

/// One of [`CHANGES`], as `session` sends it.
async fn change(app: &Application, session: &TestResponse, which: &str, user: i64, role: i64) -> TestResponse {
    let from = |request: laravel::testing::TestRequest| request.with_cookies_from(session);
    let user_form = [
        ("values[name]", "Mallory"),
        ("values[email]", "mallory@example.test"),
        ("values[password]", "\"correct-horse-battery\""),
        ("values[role]", "administrator"),
    ];
    let role_form = [("values[name]", "mallory"), ("values[can_access_admin]", "1")];

    match which {
        "delete users" => {
            from(app.post("/admin/users/bulk"))
                .json(json!({"action": "delete", "ids": [user.to_string()]}))
                .await
        }
        "delete roles" => {
            from(app.post("/admin/roles/bulk"))
                .json(json!({"action": "delete", "ids": [role.to_string()]}))
                .await
        }
        "add a user" => from(app.post("/admin/users")).form(user_form).await,
        "save a user" => from(app.put(format!("/admin/users/{user}/edit"))).form(user_form).await,
        "add a role" => from(app.post("/admin/roles")).form(role_form).await,
        "save a role" => from(app.put(format!("/admin/roles/{role}/edit"))).form(role_form).await,
        other => panic!("no such change: {other}"),
    }
}

/// A change to users or roles waits for one lock, holding one of three places while it does.
/// Someone who doesn't manage is refused before a place is taken and before anything is begun:
/// were they refused only behind the lock, as many of them as there are places would keep every
/// manager out for as long as they went on sending.
#[laravel::test(app = create)]
async fn someone_who_does_not_manage_is_refused_before_a_change_is_begun(app: Application) -> laravel::Result<()> {
    account("Ada", true).await?;
    let bystander = account_as("Bea", "subscriber").await?;
    almost_a_manager("Uma").await?;
    let spare = laravel::resolve::<PermissionRegistrar>()
        .await?
        .find_or_create_role("spare", "web", None)
        .await?
        .id;
    let (adas, umas) = (enter(&app, "Ada").await, enter(&app, "Uma").await);
    let statements = Statements::listen();

    for which in CHANGES {
        statements.take();
        change(&app, &umas, which, bystander.id, spare).await.assert_forbidden();
        let ran = statements.take();
        assert!(
            !began(&ran),
            "{which} was begun for someone who doesn't manage:\n  {}",
            ran.join("\n  ")
        );
    }
    assert_eq!(named("Bea").await?.id, bystander.id, "nobody was deleted");
    assert!(held_by_role("spare").await.is_ok(), "no role was deleted");

    // The same six from a manager are begun: the check above looks at the right statements. The
    // user and the role that are deleted come last.
    for which in CHANGES.into_iter().rev() {
        statements.take();
        let status = change(&app, &adas, which, bystander.id, spare).await.status().as_u16();
        assert!(status == 302 || status == 303, "{which} answered {status} to a manager");
        assert!(began(&statements.take()), "{which} was not begun for a manager");
    }

    Ok(())
}

/// Where the pool is too small for what the admin counts on, the log says so, once and as something needs it.
#[laravel::test]
async fn a_small_pool_is_said_once() -> laravel::Result<()> {
    keep_the_log();
    for (pool, said) in [("4", 1), ("5", 0)] {
        let app = bare().with_env("DB_MAX_CONNECTIONS", pool).create();
        app.scope(async || {
            account("Ada", true).await?;
            let ada = enter(&app, "Ada").await;
            for _ in 0..2 {
                inertia(&app, &ada, "/admin/users").await;
            }

            Ok::<_, laravel::Error>(())
        })
        .await?;
        let lines = warned("few database connections");
        assert_eq!(lines.len(), said, "a pool of {pool}: {lines:?}");
        // Of two, one is always for the pages.
        assert!(
            lines.iter().all(|line| line.contains("with a single one every page")),
            "{lines:?}"
        );
    }

    Ok(())
}
