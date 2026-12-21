//! The password asked again before the screens that decide who may do what.

mod common;

use common::*;
use laravel::prelude::Request;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use laravel::time::ToSpan;
use otwdesign_admin::capability::{ADMINISTRATOR, EDITOR, SUBSCRIBER};
use otwdesign_admin::{Action, Column, Field, Invalid, ListQuery, Listing, RegistersAdmin, Resource, Values};
use serde_json::{Value, json};
use spatie_permission::{HasRoles, PermissionRegistrar};

const CONFIRM: &str = "/admin/confirm";

/// A password as the page sends it in a form's values: a JSON string.
fn typed(password: &str) -> String {
    serde_json::to_string(password).unwrap()
}

fn user_form(name: &str, role: &str) -> Vec<(&'static str, String)> {
    vec![
        ("values[name]", name.to_owned()),
        ("values[email]", format!("{}@example.test", name.to_lowercase())),
        ("values[role]", role.to_owned()),
        ("values[password]", String::new()),
    ]
}

async fn confirm(app: &Application, session: &TestResponse, password: &str) -> TestResponse {
    app.post(CONFIRM)
        .from(CONFIRM)
        .with_cookies_from(session)
        .form([("password", password)])
        .await
}

/// What the confirmation page says is wrong, after `response` sent the person back to it.
async fn said(app: &Application, response: &TestResponse) -> Value {
    inertia(app, response, CONFIRM).await["props"]["errors"].clone()
}

async fn role_id(name: &str) -> laravel::Result<i64> {
    Ok(laravel::resolve::<PermissionRegistrar>()
        .await?
        .find_role(name, "web", None)
        .await?
        .id)
}

/// Asks the Users and Roles screens for everything they can show a form for or change, one
/// request after another from `session`. Each comes back with what was asked, the address to
/// return to once the password is typed, and the answer.
async fn doors(
    app: &Application,
    session: &TestResponse,
    user: i64,
    role: i64,
) -> Vec<(&'static str, String, TestResponse)> {
    let edit_user = format!("/admin/users/{user}/edit");
    let edit_role = format!("/admin/roles/{role}/edit");
    let mut mallory = user_form("Mallory", EDITOR);
    mallory.retain(|(key, _)| *key != "values[password]");
    mallory.push(("values[password]", typed("a long password")));
    let mut promoted = user_form("Bob", ADMINISTRATOR);
    promoted.push(("values[remove_direct_grants]", "1".to_owned()));
    let role_form = |name: &str| {
        vec![
            ("values[name]", name.to_owned()),
            ("values[can_access_admin]", "1".to_owned()),
            ("values[can_manage_roles]", "1".to_owned()),
        ]
    };
    let bulk = |id: i64| [("action", "delete".to_owned()), ("ids[]", id.to_string())];
    let from = |request: laravel::testing::TestRequest| request.with_cookies_from(session);

    vec![
        (
            "the add-user form",
            "/admin/users/new".to_owned(),
            from(app.get("/admin/users/new")).await,
        ),
        (
            "adding a user",
            "/admin/users/new".to_owned(),
            from(app.post("/admin/users")).form(mallory).await,
        ),
        ("a user's form", edit_user.clone(), from(app.get(&edit_user)).await),
        (
            "a role given and grants removed",
            edit_user.clone(),
            from(app.put(&edit_user)).form(promoted).await,
        ),
        (
            "deleting a user",
            "/admin/users".to_owned(),
            from(app.post("/admin/users/bulk")).form(bulk(user)).await,
        ),
        (
            "the add-role form",
            "/admin/roles/new".to_owned(),
            from(app.get("/admin/roles/new")).await,
        ),
        (
            "adding a role",
            "/admin/roles/new".to_owned(),
            from(app.post("/admin/roles")).form(role_form("helpers")).await,
        ),
        ("a role's form", edit_role.clone(), from(app.get(&edit_role)).await),
        (
            "a role given capabilities",
            edit_role.clone(),
            from(app.put(&edit_role)).form(role_form("")).await,
        ),
        (
            "deleting a role",
            "/admin/roles".to_owned(),
            from(app.post("/admin/roles/bulk")).form(bulk(role)).await,
        ),
    ]
}

/// What the doors could change: every user's name, address, password and roles, and every role
/// with what it holds.
async fn standing() -> laravel::Result<Value> {
    let mut users = Vec::new();
    for account in Account::query().order_by(Account::id.asc()).get().await? {
        users.push(json!([
            account.id,
            account.name,
            account.email,
            account.password.as_str(),
            account.get_role_names().await?,
            account.get_permission_names().await?,
        ]));
    }
    let mut roles = Vec::new();
    for (name, _) in otwdesign_admin::capability::BUILT_IN_ROLES {
        roles.push(json!([name, held_by_role(name).await?]));
    }
    let count = laravel::db::table("roles").count().await?;

    Ok(json!({ "users": users, "roles": roles, "role count": count }))
}

#[laravel::test(app = create)]
async fn an_open_session_alone_changes_no_user_and_no_role(app: Application) -> laravel::Result<()> {
    account("Ada", true).await?;
    let bob = account("Bob", false).await?;
    bob.give_permission_to("list_users").await?;
    let subscriber = role_id(SUBSCRIBER).await?;
    let session = enter(&app, "Ada").await;
    // Signing in was typing it. A quarter of an hour on, it wasn't typed lately.
    app.travel(16.minutes());
    let before = standing().await?;

    let asked = doors(&app, &session, bob.id, subscriber).await;
    assert_eq!(standing().await?, before, "something went through");
    for (what, _, answer) in &asked {
        assert_eq!(answer.header("location"), Some(CONFIRM), "{what}");
    }
    // Typed, the password leads back to where the person last was.
    let (_, back, _) = asked.last().expect("there are doors");
    confirm(&app, &session, PASSWORD).await.assert_redirect_to(back);
    // And then the same requests are taken.
    doors(&app, &session, bob.id, subscriber).await;
    assert_ne!(standing().await?, before);
    assert!(named("Mallory").await.is_ok(), "the user was added");
    // A change that was stopped leads back to its own form.
    app.travel(16.minutes());
    let ada = named("Ada").await?;
    let own = format!("/admin/users/{}/edit", ada.id);
    app.put(&own)
        .with_cookies_from(&session)
        .form(user_form("Ada", ""))
        .await
        .assert_redirect_to(CONFIRM);
    confirm(&app, &session, PASSWORD).await.assert_redirect_to(&own);
    app.travel(16.minutes());
    // Reading stays open: the lists, and every other screen.
    for path in ["/admin", "/admin/users", "/admin/roles", "/admin/accounts"] {
        app.get(path).with_cookies_from(&session).await.assert_ok();
    }
    // A screen that doesn't ask takes its changes as before.
    app.post("/admin/accounts/bulk")
        .with_cookies_from(&session)
        .form([("action", "delete"), ("ids[]", "999")])
        .await
        .assert_redirect_to("/admin/accounts");

    Ok(())
}

#[laravel::test(app = create)]
async fn a_typed_password_counts_for_a_quarter_of_an_hour(app: Application) -> laravel::Result<()> {
    account("Ada", true).await?;
    let bob = account("Bob", false).await?;
    let path = format!("/admin/users/{}/edit", bob.id);
    let session = enter(&app, "Ada").await;
    let save = |name: &'static str| app.put(&path).with_cookies_from(&session).form(user_form(name, EDITOR));

    // Signing in at the admin is typing it.
    save("Bob").await.assert_redirect_to(&path);
    assert_eq!(named("Bob").await?.get_role_names().await?, [EDITOR]);
    app.travel(14.minutes());
    app.get(&path).with_cookies_from(&session).await.assert_ok();
    app.travel(2.minutes());
    app.get(&path)
        .with_cookies_from(&session)
        .await
        .assert_redirect_to(CONFIRM);

    // The page that asks, and a wrong answer to it.
    let page = inertia(&app, &session, CONFIRM).await;
    assert_eq!(page["component"], "Confirm");
    let wrong = confirm(&app, &session, "not her password").await;
    wrong.assert_redirect_to(CONFIRM);
    assert_eq!(
        said(&app, &wrong).await,
        json!({ "password": "That isn't your password." })
    );
    app.get(&path)
        .with_cookies_from(&session)
        .await
        .assert_redirect_to(CONFIRM);
    let empty = confirm(&app, &session, "").await;
    assert_eq!(
        said(&app, &empty).await,
        json!({ "password": "The password field is required." })
    );

    // The right one leads back to the form that asked, and counts from then.
    confirm(&app, &session, PASSWORD).await.assert_redirect_to(&path);
    app.travel(14.minutes());
    app.get(&path).with_cookies_from(&session).await.assert_ok();
    app.travel(2.minutes());
    app.get(&path)
        .with_cookies_from(&session)
        .await
        .assert_redirect_to(CONFIRM);
    // Asked for with nothing waiting, it leads to the dashboard.
    confirm(&app, &session, PASSWORD).await;
    confirm(&app, &session, PASSWORD).await.assert_redirect_to("/admin");

    Ok(())
}

#[laravel::test(app = create)]
async fn the_fifth_wrong_password_in_a_row_ends_the_session(app: Application) -> laravel::Result<()> {
    account("Ada", true).await?;
    let session = enter(&app, "Ada").await;
    app.travel(16.minutes());

    // Two wrong, then right: the count starts again.
    for _ in 0..2 {
        confirm(&app, &session, "a guess").await.assert_redirect_to(CONFIRM);
    }
    confirm(&app, &session, PASSWORD).await.assert_redirect_to("/admin");
    app.travel(16.minutes());
    for attempt in 0..4 {
        let wrong = confirm(&app, &session, "a guess").await;
        wrong.assert_redirect_to(CONFIRM);
        assert_eq!(
            said(&app, &wrong).await,
            json!({ "password": "That isn't your password." }),
            "try {attempt}"
        );
    }
    let fifth = confirm(&app, &session, "a guess").await;
    fifth.assert_redirect_to("/admin/login");
    fifth.assert_guest();
    // The session is over: the right password typed into it now is nobody's.
    confirm(&app, &session, PASSWORD)
        .await
        .assert_redirect_to("/admin/login");
    app.get("/admin/users")
        .with_cookies_from(&session)
        .await
        .assert_redirect_to("/admin/login");

    // Signing in again is typing it, and nothing is held against her.
    app.travel(2.minutes());
    let again = enter(&app, "Ada").await;
    app.get("/admin/users/new").with_cookies_from(&again).await.assert_ok();

    Ok(())
}

#[laravel::test(app = create)]
async fn a_person_gets_five_tries_a_minute_from_whatever_session(app: Application) -> laravel::Result<()> {
    account("Ada", true).await?;
    let (one, other) = (enter(&app, "Ada").await, enter(&app, "Ada").await);
    app.travel(16.minutes());

    for session in [&one, &other, &one, &other, &one] {
        confirm(&app, session, "a guess").await.assert_redirect_to(CONFIRM);
    }
    let sixth = confirm(&app, &other, PASSWORD).await;
    sixth.assert_redirect_to(CONFIRM);
    assert_eq!(
        said(&app, &sixth).await,
        json!({ "password": "Too many tries. Wait a minute, then type your password again." })
    );
    app.travel(61.seconds());
    confirm(&app, &other, PASSWORD).await.assert_redirect_to("/admin");

    Ok(())
}

#[laravel::test(app = create)]
async fn a_session_opened_somewhere_else_has_typed_nothing_here(app: Application) -> laravel::Result<()> {
    let ada = account("Ada", true).await?;
    let eve = account("Eve", false).await?;

    // Signed in by the application's own page, or by a remember cookie.
    app.get("/admin/users").acting_as(&ada).await.assert_ok();
    app.get("/admin/users/new")
        .acting_as(&ada)
        .await
        .assert_redirect_to(CONFIRM);
    app.get("/admin/roles/new")
        .acting_as(&ada)
        .await
        .assert_redirect_to(CONFIRM);
    // The page that asks is the admin's, behind what its other pages are behind.
    app.get(CONFIRM).await.assert_redirect_to("/admin/login");
    app.get(CONFIRM).acting_as(&eve).await.assert_forbidden();
    app.post(CONFIRM)
        .acting_as(&eve)
        .form([("password", PASSWORD)])
        .await
        .assert_forbidden();
    // Someone who may not use a screen is told so, and not asked for a password first.
    let editor = account_as("Ed", EDITOR).await?;
    app.get("/admin/users/new").acting_as(&editor).await.assert_forbidden();

    Ok(())
}

fn without_the_confirmation() -> Application {
    bare().with_env("ADMIN_CONFIRM_PASSWORD", "false").create()
}

/// For an application whose users sign in without a password, which asks for what they do sign
/// in with in its own middleware.
#[laravel::test(app = without_the_confirmation)]
async fn the_confirmation_can_be_switched_off(app: Application) -> laravel::Result<()> {
    let ada = account("Ada", true).await?;

    app.get("/admin/users/new").acting_as(&ada).await.assert_ok();
    app.get("/admin/roles/new").acting_as(&ada).await.assert_ok();
    app.get(CONFIRM).acting_as(&ada).await.assert_not_found();
    app.post(CONFIRM)
        .acting_as(&ada)
        .form([("password", PASSWORD)])
        .await
        .assert_not_found();

    Ok(())
}

/// A screen of the application's own that decides something an open session shouldn't.
struct Vault;

impl Resource for Vault {
    fn slug(&self) -> &str {
        "vault"
    }

    fn label(&self) -> &str {
        "Vault"
    }

    fn capability(&self, _: Action<'_>) -> &str {
        "access_admin"
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("name", "Name")]
    }

    fn creatable(&self) -> bool {
        true
    }

    fn confirms_password(&self) -> bool {
        true
    }

    async fn fields(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
        Ok(vec![Field::text("name", "Name")])
    }

    async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
        Ok(Listing::default())
    }

    async fn create(&self, _: &Request, _: &Values) -> laravel::Result<Result<String, Invalid>> {
        Ok(Ok("1".to_owned()))
    }
}

fn with_a_vault() -> Application {
    bare()
        .with_services(|app| {
            app.admin().resource(Vault);
        })
        .create()
}

#[laravel::test(app = with_a_vault)]
async fn a_screen_of_the_applications_own_can_ask_for_the_password_too(app: Application) -> laravel::Result<()> {
    let ada = account("Ada", true).await?;

    app.get("/admin/vault").acting_as(&ada).await.assert_ok();
    app.get("/admin/vault/new")
        .acting_as(&ada)
        .await
        .assert_redirect_to(CONFIRM);
    app.post("/admin/vault")
        .acting_as(&ada)
        .form([("values[name]", "x")])
        .await
        .assert_redirect_to(CONFIRM);
    let session = enter(&app, "Ada").await;
    app.get("/admin/vault/new")
        .with_cookies_from(&session)
        .await
        .assert_ok();
    app.post("/admin/vault")
        .with_cookies_from(&session)
        .form([("values[name]", "x")])
        .await
        .assert_redirect_to("/admin/vault");

    Ok(())
}
