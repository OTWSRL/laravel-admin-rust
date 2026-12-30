//! Roles and capabilities: who gets through which door, and who may change users and roles.

mod common;

use common::*;
use laravel::db;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use otwdesign_admin::capability::{ADMINISTRATOR, EDITOR, SUBSCRIBER};
use otwdesign_admin::{Action, Column, ListQuery, Listing, RegistersAdmin, Resource};
use serde_json::{Value, json};
use spatie_permission::{HasRoles, PermissionConfig, PermissionRegistrar};

const CORE: [&str; 9] = [
    "access_admin",
    "list_users",
    "create_users",
    "edit_users",
    "delete_users",
    "promote_users",
    "manage_roles",
    "list_packages",
    "unfiltered_html",
];

/// Everything the Administrator role holds on this host: the admin's own and the host's two.
const EVERYTHING: [&str; 11] = [
    "access_admin",
    "list_users",
    "create_users",
    "edit_users",
    "delete_users",
    "promote_users",
    "manage_roles",
    "list_packages",
    "unfiltered_html",
    "list_accounts",
    "delete_accounts",
];

/// The capabilities for users and roles. Each is needed, and all of them together still aren't
/// enough: only someone who holds everything the Administrator role holds manages.
const USERS_AND_ROLES: [&str; 5] = [
    "create_users",
    "edit_users",
    "delete_users",
    "promote_users",
    "manage_roles",
];

/// A password as the page sends it: a JSON string, so that nothing trims it on the way.
fn typed(password: &str) -> String {
    serde_json::to_string(password).unwrap()
}

/// A user's edit form that changes no password and no address, and so needs no confirming.
fn user_form(name: &str, role: &str) -> Vec<(&'static str, String)> {
    vec![
        ("values[name]", name.to_owned()),
        ("values[email]", format!("{}@example.test", name.to_lowercase())),
        ("values[password]", String::new()),
        ("values[role]", role.to_owned()),
    ]
}

/// The form that adds a user, confirmed with the person's own password.
fn new_user_form(name: &str, role: &str) -> Vec<(&'static str, String)> {
    vec![
        ("values[name]", name.to_owned()),
        ("values[email]", format!("{}@example.test", name.to_lowercase())),
        ("values[password]", typed("a long password")),
        ("values[role]", role.to_owned()),
    ]
}

async fn save_user(app: &Application, session: &TestResponse, id: i64, name: &str, role: &str) -> TestResponse {
    app.put(format!("/admin/users/{id}/edit"))
        .with_cookies_from(session)
        .form(user_form(name, role))
        .await
}

async fn delete_users(app: &Application, session: &TestResponse, ids: &[i64]) -> Value {
    let mut form = vec![("action", "delete".to_owned())];
    form.extend(ids.iter().map(|id| ("ids[]", id.to_string())));
    let done = app
        .post("/admin/users/bulk")
        .with_cookies_from(session)
        .form(form)
        .await;
    done.assert_redirect_to("/admin/users");

    inertia(app, &done, "/admin/users").await["props"]["admin"]["notice"].clone()
}

fn menu(page: &Value) -> Vec<&str> {
    page["props"]["admin"]["menu"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["label"].as_str().unwrap())
        .collect()
}

fn keys(page: &Value) -> Vec<&str> {
    page["props"]["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|field| field["key"].as_str().unwrap())
        .collect()
}

fn options(page: &Value) -> Vec<&str> {
    let role = page["props"]["fields"]
        .as_array()
        .unwrap()
        .iter()
        .find(|field| field["key"] == "role")
        .expect("the form has a role field");

    role["options"]
        .as_array()
        .unwrap()
        .iter()
        .map(|option| option[0].as_str().unwrap())
        .collect()
}

fn errors(page: &Value) -> &Value {
    &page["props"]["errors"]
}

/// Everything a change to users or roles could touch, to compare before and after.
async fn everything() -> laravel::Result<Value> {
    let mut accounts = Vec::new();
    for account in Account::query().order_by(Account::id).get().await? {
        let mut roles = account.get_role_names().await?;
        roles.sort_unstable();
        accounts.push(json!([
            account.id,
            account.name,
            account.email,
            account.password.as_str(),
            roles
        ]));
    }
    let mut roles = Vec::new();
    for role in spatie_permission::Role::query()
        .order_by(spatie_permission::Role::id)
        .get()
        .await?
    {
        let mut held = held_by_role(&role.name).await?;
        held.sort_unstable();
        roles.push(json!([role.id, role.name, held]));
    }

    Ok(json!({
        "accounts": accounts,
        "roles": roles,
        "role rows": db::table("model_has_roles").count().await?,
        "grant rows": db::table("model_has_permissions").count().await?,
    }))
}

async fn save_role(app: &Application, session: &TestResponse, path: &str, name: &str, ticked: &[&str]) -> TestResponse {
    let mut form = vec![("values[name]".to_owned(), name.to_owned())];
    form.extend(
        ticked
            .iter()
            .map(|capability| (format!("values[can_{capability}]"), "1".to_owned())),
    );
    if path.ends_with("/edit") {
        app.put(path).with_cookies_from(session).form(form).await
    } else {
        app.post(path).with_cookies_from(session).form(form).await
    }
}

async fn role_id(name: &str) -> laravel::Result<i64> {
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;

    Ok(registrar.find_role(name, "web", None).await?.id)
}

async fn role_exists(name: &str) -> laravel::Result<bool> {
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;

    Ok(registrar.find_role(name, "web", None).await.is_ok())
}

async fn delete_roles(app: &Application, session: &TestResponse, ids: &[i64]) -> Value {
    let mut form = vec![("action", "delete".to_owned())];
    form.extend(ids.iter().map(|id| ("ids[]", id.to_string())));
    let done = app
        .post("/admin/roles/bulk")
        .with_cookies_from(session)
        .form(form)
        .await;
    done.assert_redirect_to("/admin/roles");

    inertia(app, &done, "/admin/roles").await["props"]["admin"]["notice"].clone()
}

#[laravel::test(app = create)]
async fn install_writes_the_roles_and_capabilities_to_spatie_once(app: Application) -> laravel::Result<()> {
    let first = otwdesign_admin::install().await?;
    assert_eq!(
        (first.roles, first.capabilities),
        (5, 11),
        "nine of the admin's, two of the host's"
    );

    let mut everything: Vec<&str> = CORE.to_vec();
    everything.extend(["list_accounts", "delete_accounts"]);
    everything.sort_unstable();
    let mut held = held_by_role(ADMINISTRATOR).await?;
    held.sort_unstable();
    assert_eq!(held, everything);
    for role in ["author", "contributor", SUBSCRIBER] {
        assert_eq!(held_by_role(role).await?, ["access_admin"], "{role}");
    }
    // As in WordPress, the Editor is trusted with any HTML, and nobody below is.
    let mut editors = held_by_role(EDITOR).await?;
    editors.sort_unstable();
    assert_eq!(editors, ["access_admin", "unfiltered_html"]);

    // What the Roles screen or the application changed afterwards stays changed.
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;
    let editor = registrar.find_role(EDITOR, "web", None).await?;
    for taken in ["access_admin", "unfiltered_html"] {
        registrar.role(&editor).await?.revoke_permission_to(taken).await?;
    }
    let again = otwdesign_admin::install().await?;
    assert_eq!((again.roles, again.capabilities), (0, 0));
    assert!(held_by_role(EDITOR).await?.is_empty());

    app.command("admin:install").await.assert_successful();
    assert!(held_by_role(EDITOR).await?.is_empty());

    // An application installed before a capability existed gets it at its next install, with
    // the roles it is for: until then nobody holds it, and nobody's HTML goes unfiltered.
    let unfiltered = registrar.find_permission("unfiltered_html", "web").await?;
    db::table("role_has_permissions")
        .filter(db::col("permission_id").eq(unfiltered.id))
        .delete()
        .await?;
    db::table("permissions")
        .filter(db::col("id").eq(unfiltered.id))
        .delete()
        .await?;
    laravel::resolve::<PermissionRegistrar>()
        .await?
        .forget_cached_permissions()
        .await?;
    assert!(
        !held_by_role(ADMINISTRATOR)
            .await?
            .contains(&"unfiltered_html".to_owned())
    );
    let later = otwdesign_admin::install().await?;
    assert_eq!((later.roles, later.capabilities), (0, 1));
    assert!(
        held_by_role(ADMINISTRATOR)
            .await?
            .contains(&"unfiltered_html".to_owned())
    );
    assert_eq!(held_by_role(EDITOR).await?, ["unfiltered_html"]);
    assert!(held_by_role("author").await?.contains(&"access_admin".to_owned()));
    assert!(!held_by_role("author").await?.contains(&"unfiltered_html".to_owned()));

    Ok(())
}

#[laravel::test(app = create)]
async fn a_subscriber_enters_and_sees_only_what_everyone_sees(app: Application) -> laravel::Result<()> {
    account("Ada", true).await?;
    account_as("Sam", SUBSCRIBER).await?;
    let session = enter(&app, "Sam").await;
    session.assert_redirect_to("/admin");

    let dashboard = inertia(&app, &session, "/admin").await;
    assert_eq!(menu(&dashboard), ["Dashboard", "Posts", "Reports"]);
    assert_eq!(dashboard["props"]["admin"]["user"]["name"], "Sam");

    for path in [
        "/admin/users",
        "/admin/users/new",
        "/admin/users/1/edit",
        "/admin/roles",
        "/admin/accounts",
    ] {
        let refused = app.get(path).with_cookies_from(&session).await;
        refused.assert_forbidden();
        assert!(!refused.text().contains("ada@example.test"), "{path}");
    }
    app.post("/admin/users")
        .with_cookies_from(&session)
        .form(user_form("Mal", ADMINISTRATOR))
        .await
        .assert_forbidden();
    save_user(&app, &session, 1, "Evil", SUBSCRIBER)
        .await
        .assert_forbidden();
    for list in ["users", "roles", "accounts"] {
        app.post(format!("/admin/{list}/bulk"))
            .with_cookies_from(&session)
            .form([("action", "delete"), ("ids[]", "1")])
            .await
            .assert_forbidden();
    }
    app.post("/admin/roles")
        .with_cookies_from(&session)
        .form([("values[name]", "Mine"), ("values[can_manage_roles]", "1")])
        .await
        .assert_forbidden();

    assert_eq!(Account::query().count().await?, 2);
    assert_eq!(named("Ada").await?.email, "ada@example.test");

    Ok(())
}

#[laravel::test(app = create)]
async fn each_door_of_the_users_screen_asks_for_its_own_capability(app: Application) -> laravel::Result<()> {
    account("Ada", true).await?;
    let bob = account("Bob", false).await?;
    role_with("viewer", &["access_admin", "list_users"]).await?;
    account_as("Vic", "viewer").await?;
    let session = enter(&app, "Vic").await;

    let list = inertia(&app, &session, "/admin/users").await;
    let resource = &list["props"]["resource"];
    assert_eq!(resource["creatable"], false);
    assert_eq!(resource["editable"], false);
    assert_eq!(resource["bulk_actions"], json!([]));
    assert_eq!(menu(&list), ["Dashboard", "Posts", "Reports", "Users"]);

    app.get("/admin/users/new")
        .with_cookies_from(&session)
        .await
        .assert_forbidden();
    app.post("/admin/users")
        .with_cookies_from(&session)
        .form(user_form("Mal", "_none"))
        .await
        .assert_forbidden();
    app.get(format!("/admin/users/{}/edit", bob.id))
        .with_cookies_from(&session)
        .await
        .assert_forbidden();
    save_user(&app, &session, bob.id, "Evil", "_none")
        .await
        .assert_forbidden();
    app.post("/admin/users/bulk")
        .with_cookies_from(&session)
        .form([("action", "delete".to_owned()), ("ids[]", bob.id.to_string())])
        .await
        .assert_forbidden();

    assert_eq!(Account::query().count().await?, 3);
    assert_eq!(named("Bob").await?.name, "Bob");

    Ok(())
}

#[laravel::test(app = create)]
async fn a_grant_made_through_spatie_is_the_admins_answer_too(app: Application) -> laravel::Result<()> {
    account("Ada", true).await?;
    let cy = account("Cy", false).await?;
    // With no role and no grant, the admin's sign-in doesn't let Cy in at all.
    enter(&app, "Cy").await.assert_guest();

    // Given to the user directly, with no role at all.
    cy.give_permission_to("access_admin").await?;
    let session = enter(&app, "Cy").await;
    session.assert_redirect_to("/admin");
    app.get("/admin/users")
        .with_cookies_from(&session)
        .await
        .assert_forbidden();
    cy.give_permission_to("list_users").await?;
    let list = inertia(&app, &session, "/admin/users").await;
    assert_eq!(list["props"]["shown"]["total"], 2);

    cy.revoke_permission_to("list_users").await?;
    app.get("/admin/users")
        .with_cookies_from(&session)
        .await
        .assert_forbidden();
    app.get("/admin").with_cookies_from(&session).await.assert_ok();

    // Taken away again, the session Cy still has opens nothing.
    cy.revoke_permission_to("access_admin").await?;
    app.get("/admin").with_cookies_from(&session).await.assert_forbidden();

    Ok(())
}

/// Every door that changes a user or a role, and the Roles screen's own pages.
async fn doors(app: &Application, session: &TestResponse, user: i64, role: i64) -> Vec<(String, TestResponse)> {
    let edit = format!("/admin/users/{user}/edit");
    let role_edit = format!("/admin/roles/{role}/edit");
    let mut answers = Vec::new();
    for path in [
        "/admin/users/new",
        &edit,
        "/admin/roles",
        "/admin/roles/new",
        &role_edit,
    ] {
        answers.push((format!("GET {path}"), app.get(path).with_cookies_from(session).await));
    }
    let mut owned = new_user_form("Owned", ADMINISTRATOR);
    owned[1].1 = "owned@evil.test".to_owned();
    let sent = [
        (
            "POST /admin/users",
            app.post("/admin/users").form(new_user_form("Mal", ADMINISTRATOR)),
        ),
        ("PUT a user", app.put(&edit).form(owned)),
        (
            "POST /admin/users/bulk",
            app.post("/admin/users/bulk")
                .form([("action", "delete".to_owned()), ("ids[]", user.to_string())]),
        ),
        (
            "POST /admin/roles",
            app.post("/admin/roles")
                .form([("values[name]", "mine"), ("values[can_manage_roles]", "1")]),
        ),
        (
            "PUT a role",
            app.put(&role_edit)
                .form([("values[name]", "renamed"), ("values[can_manage_roles]", "1")]),
        ),
        (
            "POST /admin/roles/bulk",
            app.post("/admin/roles/bulk")
                .form([("action", "delete".to_owned()), ("ids[]", role.to_string())]),
        ),
    ];
    for (door, request) in sent {
        answers.push((door.to_owned(), request.with_cookies_from(session).await));
    }

    answers
}

/// Signs `name` in and tries every door, expecting each to be shut and nothing to change.
async fn shut_out(app: &Application, name: &str, user: i64, role: i64) -> laravel::Result<()> {
    let before = Box::pin(everything()).await?;
    let session = enter(app, name).await;
    session.assert_redirect_to("/admin");
    for (door, answer) in Box::pin(doors(app, &session, user, role)).await {
        assert_eq!(answer.status(), 403, "{name} at {door}");
        assert!(!answer.text().contains("bob@example.test"), "{name} at {door}");
    }
    assert_eq!(Box::pin(everything()).await?, before, "{name} changed nothing");

    Ok(())
}

#[laravel::test(app = create)]
async fn the_capabilities_for_users_and_roles_are_not_enough_one_by_one(app: Application) -> laravel::Result<()> {
    account("Ada", true).await?;
    let bob = account_as("Bob", SUBSCRIBER).await?;
    role_with("temp", &["access_admin"]).await?;
    let temp = role_id("temp").await?;

    // An editor with one of the capabilities for users and roles. None of them changes a user
    // or a role, or sees the forms that would.
    for (number, capability) in USERS_AND_ROLES.into_iter().enumerate() {
        let name = format!("One{number}");
        account_as(&name, EDITOR).await?.give_permission_to(capability).await?;
        Box::pin(shut_out(&app, &name, bob.id, temp)).await?;
    }

    Ok(())
}

#[laravel::test(app = create)]
async fn nor_are_they_enough_all_together(app: Application) -> laravel::Result<()> {
    account("Ada", true).await?;
    let bob = account_as("Bob", SUBSCRIBER).await?;
    role_with("temp", &["access_admin"]).await?;
    let temp = role_id("temp").await?;

    // All five, and the list as well. That is a great deal, and it is not everything the
    // Administrator role holds.
    let all = account_as("All", EDITOR).await?;
    all.give_permission_to("list_users").await?;
    for capability in USERS_AND_ROLES {
        all.give_permission_to(capability).await?;
    }
    Box::pin(shut_out(&app, "All", bob.id, temp)).await?;

    // The list alone is still theirs to see, as it is for anyone who holds its capability.
    let session = enter(&app, "All").await;
    let list = inertia(&app, &session, "/admin/users").await;
    assert_eq!(list["props"]["shown"]["total"], 3);

    // An Administrator role that was emptied behind the admin's back holds nothing, and
    // "everything it holds" is then nothing at all. That makes nobody a manager, not everybody.
    let administrator = role_id(ADMINISTRATOR).await?;
    db::table("role_has_permissions")
        .filter(db::col("role_id").eq(administrator))
        .delete()
        .await?;
    assert!(held_by_role(ADMINISTRATOR).await?.is_empty());
    Box::pin(shut_out(&app, "All", bob.id, temp)).await?;

    Ok(())
}

#[laravel::test(app = create)]
async fn a_role_that_holds_everything_the_administrators_does_manages(app: Application) -> laravel::Result<()> {
    account("Ada", true).await?;
    let bob = account_as("Bob", SUBSCRIBER).await?;
    role_with("temp", &["access_admin"]).await?;
    let temp = role_id("temp").await?;
    role_with("site-manager", &EVERYTHING).await?;
    account_as("Sia", "site-manager").await?;

    // Under any name: what counts is what the role holds.
    let session = enter(&app, "Sia").await;
    for (door, answer) in Box::pin(doors(&app, &session, bob.id, temp)).await {
        assert!(
            matches!(answer.status().as_u16(), 200 | 302 | 303),
            "Sia at {door}: {}",
            answer.status()
        );
    }
    assert_eq!(named("Mal").await?.get_role_names().await?, [ADMINISTRATOR]);
    assert!(Account::query().filter(Account::id.eq(bob.id)).first().await?.is_none());
    assert!(role_exists("mine").await?);
    assert!(
        !role_exists("temp").await? && !role_exists("renamed").await?,
        "renamed, then deleted"
    );

    // One capability short of it, the same role manages nothing.
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;
    let role = registrar.find_role("site-manager", "web", None).await?;
    registrar
        .role(&role)
        .await?
        .revoke_permission_to("list_packages")
        .await?;
    let mal = named("Mal").await?;
    let mine = role_id("mine").await?;
    Box::pin(shut_out(&app, "Sia", mal.id, mine)).await?;

    Ok(())
}

#[laravel::test(app = create)]
async fn nobody_changes_their_own_role(app: Application) -> laravel::Result<()> {
    let ada = account("Ada", true).await?;
    account("Dan", true).await?;
    role_with("site-manager", &EVERYTHING).await?;
    let sia = account_as("Sia", "site-manager").await?;

    for (name, id, role) in [("Sia", sia.id, "site-manager"), ("Ada", ada.id, ADMINISTRATOR)] {
        let session = enter(&app, name).await;
        let own = inertia(&app, &session, &format!("/admin/users/{id}/edit")).await;
        assert_eq!(keys(&own), ["name", "email", "password"], "{name} isn't offered a role");

        // Asked for anyway, it is dropped with every other field the form doesn't have.
        save_user(&app, &session, id, name, SUBSCRIBER)
            .await
            .assert_redirect_to(format!("/admin/users/{id}/edit"));
        assert_eq!(named(name).await?.get_role_names().await?, [role]);

        // Nor do they delete themselves.
        let notice = delete_users(&app, &session, &[id]).await;
        assert_eq!(
            notice,
            json!({ "kind": "error", "message": "You can't delete your own account." })
        );
        assert_eq!(named(name).await?.id, id);
    }

    // What they hold apart from the role is shown to them as theirs, and to another as that person's.
    sia.give_permission_to("list_packages").await?;
    let edit = format!("/admin/users/{}/edit", sia.id);
    for (name, says) in [
        ("Sia", "You have them beside those of your role."),
        (
            "Ada",
            "This user has them beside those of their role. Another role leaves them in place.",
        ),
    ] {
        let session = enter(&app, name).await;
        let form = inertia(&app, &session, &edit).await;
        let fields = form["props"]["fields"].as_array().unwrap();
        let direct = fields.iter().find(|field| field["key"] == "direct_grants").unwrap();
        assert_eq!(direct["help"], says, "{name}");
        assert_eq!(form["props"]["values"]["direct_grants"], "list_packages", "{name}");
    }

    Ok(())
}

#[laravel::test(app = create)]
async fn an_administrator_changes_roles_and_the_change_holds_at_once(app: Application) -> laravel::Result<()> {
    account("Ada", true).await?;
    let dan = account("Dan", true).await?;
    let sam = account_as("Sam", SUBSCRIBER).await?;
    let ada = enter(&app, "Ada").await;
    let dans = enter(&app, "Dan").await;
    app.get("/admin/users").with_cookies_from(&dans).await.assert_ok();

    let edit = inertia(&app, &ada, &format!("/admin/users/{}/edit", dan.id)).await;
    assert_eq!(edit["props"]["values"]["role"], ADMINISTRATOR);
    assert_eq!(
        options(&edit),
        ["_none", ADMINISTRATOR, EDITOR, "author", "contributor", SUBSCRIBER],
        "every role there is"
    );

    save_user(&app, &ada, dan.id, "Dan", EDITOR)
        .await
        .assert_redirect_to(format!("/admin/users/{}/edit", dan.id));
    assert_eq!(named("Dan").await?.get_role_names().await?, [EDITOR]);
    app.get("/admin/users")
        .with_cookies_from(&dans)
        .await
        .assert_forbidden();
    app.get("/admin").with_cookies_from(&dans).await.assert_ok();

    // No role at all: the user stays, and can't enter.
    save_user(&app, &ada, dan.id, "Dan", "_none").await;
    assert!(named("Dan").await?.get_role_names().await?.is_empty());
    app.get("/admin").with_cookies_from(&dans).await.assert_forbidden();

    // A form that leaves the role out is refused. It is never read as "no role".
    let mut form = user_form("Sam", "");
    form.pop();
    let tried = app
        .put(format!("/admin/users/{}/edit", sam.id))
        .with_cookies_from(&ada)
        .form(form)
        .await;
    let refused = inertia(&app, &tried, &format!("/admin/users/{}/edit", sam.id)).await;
    assert_eq!(errors(&refused)["role"], "Role is required.");
    assert_eq!(named("Sam").await?.get_role_names().await?, [SUBSCRIBER]);

    // A new user gets the role chosen for them.
    app.post("/admin/users")
        .with_cookies_from(&ada)
        .form(new_user_form("Eve", EDITOR))
        .await
        .assert_redirect_to("/admin/users");
    assert_eq!(named("Eve").await?.get_role_names().await?, [EDITOR]);
    let new = inertia(&app, &ada, "/admin/users/new").await;
    assert_eq!(
        new["props"]["values"]["role"], SUBSCRIBER,
        "as WordPress starts a new user"
    );

    Ok(())
}

#[laravel::test(app = create)]
async fn a_role_is_given_only_while_it_is_there(app: Application) -> laravel::Result<()> {
    account("Ada", true).await?;
    let sam = account_as("Sam", SUBSCRIBER).await?;
    role_with("temp", &["access_admin"]).await?;
    let session = enter(&app, "Ada").await;
    let path = format!("/admin/users/{}/edit", sam.id);

    // The form is drawn with the role among its options.
    let drawn = inertia(&app, &session, &path).await;
    assert!(options(&drawn).contains(&"temp"));
    let new = inertia(&app, &session, "/admin/users/new").await;
    assert!(options(&new).contains(&"temp"));

    // By the time it is sent, the role is gone. The save reads the roles there are now.
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;
    let temp = registrar.find_role("temp", "web", None).await?;
    registrar.delete_role(&temp).await?;

    let tried = save_user(&app, &session, sam.id, "Sam", "temp").await;
    tried.assert_redirect_to(&path);
    let refused = inertia(&app, &tried, &path).await;
    assert_eq!(errors(&refused)["role"], "Choose one of the options for Role.");
    assert_eq!(named("Sam").await?.get_role_names().await?, [SUBSCRIBER]);

    let tried = app
        .post("/admin/users")
        .with_cookies_from(&session)
        .form(new_user_form("Eve", "temp"))
        .await;
    tried.assert_redirect_to("/admin/users/new");
    assert_eq!(Account::query().count().await?, 2, "nobody was added");

    // A role that never was, and the form's own word for none spelled as a role's name.
    for never in ["wizard", "Administrator", "editor\u{200B}", "_NONE"] {
        let tried = save_user(&app, &session, sam.id, "Sam", never).await;
        let refused = inertia(&app, &tried, &path).await;
        assert_eq!(
            errors(&refused)["role"],
            "Choose one of the options for Role.",
            "{never:?}"
        );
    }
    assert_eq!(named("Sam").await?.get_role_names().await?, [SUBSCRIBER]);

    Ok(())
}

#[laravel::test(app = create)]
async fn an_administrator_who_can_manage_always_remains(app: Application) -> laravel::Result<()> {
    let ada = account("Ada", true).await?;
    role_with("site-manager", &EVERYTHING).await?;
    account_as("Sia", "site-manager").await?;
    let sia = enter(&app, "Sia").await;
    let only =
        "That would leave no administrator who can manage users and roles. Make someone else an administrator first.";
    let none_left = "That would leave no administrator who can manage users and roles, so nothing was deleted.";
    let role_of = async |name: &str| named(name).await?.get_role_names().await;

    // Sia manages, and holds another role. Ada is the only administrator: she can't be given
    // another role, no role, or be deleted.
    for role in [EDITOR, "site-manager", "_none"] {
        let tried = save_user(&app, &sia, ada.id, "Ada", role).await;
        let refused = inertia(&app, &tried, &format!("/admin/users/{}/edit", ada.id)).await;
        assert_eq!(errors(&refused)["role"], only, "{role}");
        assert_eq!(role_of("Ada").await?, [ADMINISTRATOR]);
    }
    let notice = delete_users(&app, &sia, &[ada.id]).await;
    assert_eq!(notice, json!({ "kind": "error", "message": none_left }));
    assert_eq!(Account::query().count().await?, 2);

    // With a second administrator, either may go, but not both at once.
    let dan = account("Dan", true).await?;
    let notice = delete_users(&app, &sia, &[ada.id, dan.id]).await;
    assert_eq!(notice, json!({ "kind": "error", "message": none_left }));
    assert_eq!(Account::query().count().await?, 3, "neither was deleted");

    save_user(&app, &sia, dan.id, "Dan", EDITOR)
        .await
        .assert_redirect_to(format!("/admin/users/{}/edit", dan.id));
    assert_eq!(role_of("Dan").await?, [EDITOR]);
    // And now Ada is the only one again.
    let tried = save_user(&app, &sia, ada.id, "Ada", EDITOR).await;
    let refused = inertia(&app, &tried, &format!("/admin/users/{}/edit", ada.id)).await;
    assert_eq!(errors(&refused)["role"], only);

    // An administrator the other one deletes: the one deleting is the one who remains.
    named("Dan").await?.sync_roles([ADMINISTRATOR]).await?;
    let adas = enter(&app, "Ada").await;
    let notice = delete_users(&app, &adas, &[dan.id]).await;
    assert_eq!(notice, json!({ "kind": "success", "message": "1 user deleted." }));
    assert_eq!(role_of("Ada").await?, [ADMINISTRATOR]);

    // A role holder isn't enough: the one who remains must hold everything the role holds.
    // Here a second administrator exists whose role was emptied behind the admin's back.
    let eve = account("Eve", true).await?;
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;
    let administrator = registrar.find_role(ADMINISTRATOR, "web", None).await?;
    db::table("model_has_roles")
        .filter(db::col("model_id").eq(eve.id))
        .delete()
        .await?;
    db::table("model_has_roles")
        .insert(db::values! { role_id: administrator.id, model_type: "visitor", model_id: eve.id })
        .await?;
    let tried = save_user(&app, &sia, ada.id, "Ada", EDITOR).await;
    let refused = inertia(&app, &tried, &format!("/admin/users/{}/edit", ada.id)).await;
    assert_eq!(
        errors(&refused)["role"],
        only,
        "a role held by another kind of model with her key makes nobody an administrator"
    );

    Ok(())
}

#[laravel::test(app = create)]
async fn the_users_list_shows_roles_and_narrows_to_one(app: Application) -> laravel::Result<()> {
    account("Ada", true).await?;
    account_as("Eve", EDITOR).await?;
    account_as("Ed", EDITOR).await?;
    account("Bob", false).await?;
    let session = enter(&app, "Ada").await;

    let all = inertia(&app, &session, "/admin/users").await;
    let roles: Vec<&str> = all["props"]["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["cells"]["role"].as_str().unwrap())
        .collect();
    assert_eq!(roles, ["Administrator", "Editor", "Editor", ""]);
    let views = all["props"]["resource"]["views"].as_array().unwrap();
    assert_eq!(views.len(), 5);
    assert_eq!(views[1], json!({ "key": "editor", "label": "Editor", "count": null }));

    let editors = inertia(&app, &session, "/admin/users?view=editor&orderby=name").await;
    assert_eq!(editors["props"]["shown"]["total"], 2);
    assert_eq!(editors["props"]["shown"]["view"], "editor");
    assert_eq!(editors["props"]["rows"][0]["cells"]["name"], "Ed");

    let unknown = inertia(&app, &session, "/admin/users?view=wizard").await;
    assert_eq!(
        unknown["props"]["shown"]["total"], 4,
        "a view nobody offers shows everything"
    );
    assert_eq!(unknown["props"]["shown"]["view"], Value::Null);

    Ok(())
}

#[laravel::test(app = create)]
async fn a_deleted_user_leaves_no_grants_behind(app: Application) -> laravel::Result<()> {
    account("Ada", true).await?;
    let eve = account_as("Eve", EDITOR).await?;
    eve.give_permission_to("list_users").await?;
    let grants = async |table: &str| {
        laravel::db::table(table)
            .filter(laravel::db::col("model_id").eq(eve.id))
            .count()
            .await
    };
    assert_eq!(
        (grants("model_has_roles").await?, grants("model_has_permissions").await?),
        (1, 1)
    );

    let session = enter(&app, "Ada").await;
    let notice = delete_users(&app, &session, &[eve.id]).await;
    assert_eq!(notice["message"], "1 user deleted.");

    // A later user with the same key must not inherit them.
    assert_eq!(
        (grants("model_has_roles").await?, grants("model_has_permissions").await?),
        (0, 0)
    );

    Ok(())
}

#[laravel::test(app = create)]
async fn an_administrator_adds_edits_and_deletes_roles(app: Application) -> laravel::Result<()> {
    account("Ada", true).await?;
    let session = enter(&app, "Ada").await;

    let list = inertia(&app, &session, "/admin/roles").await;
    let names: Vec<&str> = list["props"]["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["cells"]["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        ["Administrator", "Editor", "Author", "Contributor", "Subscriber"]
    );
    assert_eq!(list["props"]["rows"][0]["cells"]["capabilities"], "11");
    // Those that come with the admin are never deleted, and are not offered to be.
    let kept = |row: &Value| row["without"] == json!(["delete"]);
    assert!(list["props"]["rows"].as_array().unwrap().iter().all(kept));
    assert!(menu(&list).contains(&"Roles"));

    let new = inertia(&app, &session, "/admin/roles/new").await;
    assert_eq!(keys(&new)[..3], ["name", "can_access_admin", "can_list_users"]);
    assert_eq!(
        keys(&new).len(),
        12,
        "the name, and a box for each registered capability"
    );

    save_role(
        &app,
        &session,
        "/admin/roles",
        " shop-manager ",
        &["access_admin", "list_users"],
    )
    .await
    .assert_redirect_to("/admin/roles");
    assert_eq!(held_by_role("shop-manager").await?, ["access_admin", "list_users"]);

    let path = format!("/admin/roles/{}/edit", role_id("shop-manager").await?);
    let edit = inertia(&app, &session, &path).await;
    assert_eq!(edit["props"]["values"]["name"], "shop-manager");
    assert_eq!(edit["props"]["values"]["can_list_users"], "1");
    assert_eq!(edit["props"]["values"]["can_edit_users"], "");

    save_role(&app, &session, &path, "shop_keeper", &["access_admin", "edit_users"])
        .await
        .assert_redirect_to(&path);
    assert_eq!(held_by_role("shop_keeper").await?, ["access_admin", "edit_users"]);
    assert!(!role_exists("shop-manager").await?);

    // A role someone has stays, and so does a built-in one.
    let kim = account_as("Kim", "shop_keeper").await?;
    let keeper = role_id("shop_keeper").await?;
    let notice = delete_roles(&app, &session, &[keeper, role_id(SUBSCRIBER).await?]).await;
    assert_eq!(notice["kind"], "error");
    assert_eq!(
        notice["message"],
        "A role that someone still has can't be deleted. Built-in roles can't be deleted."
    );
    assert!(role_exists("shop_keeper").await?);
    kim.remove_role("shop_keeper").await?;
    let notice = delete_roles(&app, &session, &[keeper]).await;
    assert_eq!(notice, json!({ "kind": "success", "message": "1 role deleted." }));
    assert!(!role_exists("shop_keeper").await?);
    assert!(role_exists(SUBSCRIBER).await?);

    // Not one of the built-in roles goes, the Administrator's least of all.
    let mut built_in = Vec::new();
    for name in [ADMINISTRATOR, EDITOR, "author", "contributor", SUBSCRIBER] {
        built_in.push(role_id(name).await?);
    }
    let notice = delete_roles(&app, &session, &built_in).await;
    assert_eq!(
        notice,
        json!({ "kind": "error", "message": "Built-in roles can't be deleted." })
    );
    assert_eq!(
        inertia(&app, &session, "/admin/roles").await["props"]["shown"]["total"],
        5
    );

    Ok(())
}

#[laravel::test(app = create)]
async fn a_roles_name_is_plain_so_that_no_two_read_alike(app: Application) -> laravel::Result<()> {
    account("Ada", true).await?;
    let session = enter(&app, "Ada").await;
    let shape = "A role's name is lowercase letters, digits, `-` and `_`, starting with a letter, and at most 64 \
                 characters: `shop-manager`.";
    let taken = "A role with this name already exists.";
    let reordered = "Name has characters that change the direction text is read in, which can't be used.";

    for fine in ["shop-manager", "a1_b", "x", &"a".repeat(64)] {
        save_role(&app, &session, "/admin/roles", fine, &[])
            .await
            .assert_redirect_to("/admin/roles");
        assert!(role_exists(fine).await?, "{fine}");
    }

    let refused = [
        // Capitals and spaces: `Administrator` would read as the role it isn't.
        ("Administrator", shape),
        ("Shop manager", shape),
        ("shop manager", shape),
        // The form's own word for "no role", and anything else that doesn't start with a letter.
        ("_none", shape),
        ("1st", shape),
        ("-x", shape),
        // One more than the longest.
        (&*"a".repeat(65), "Name can be at most 64 characters."),
        // A character that doesn't show, and letters of another script that look like these.
        ("administrator\u{200B}", shape),
        ("administrator\u{200D}", shape),
        ("editor\u{202E}", reordered),
        ("\u{0430}dministrator", shape),
        ("admin\u{0131}strator", shape),
        ("shop.manager", shape),
        ("shop/manager", shape),
        // A name that is plain and already a role's.
        ("administrator", taken),
        ("editor", taken),
        ("subscriber", taken),
        ("shop-manager", taken),
    ];
    // A role the application made with a capital, which no index would call the same name.
    role_with("Support", &["access_admin"]).await?;
    let refused = refused.into_iter().chain([("support", taken)]);
    let before = inertia(&app, &session, "/admin/roles").await["props"]["shown"]["total"].clone();
    for (name, message) in refused {
        let tried = save_role(&app, &session, "/admin/roles", name, &["access_admin"]).await;
        tried.assert_redirect_to("/admin/roles/new");
        let page = inertia(&app, &tried, "/admin/roles/new").await;
        assert_eq!(errors(&page), &json!({ "name": message }), "{name:?}");
    }
    assert_eq!(
        inertia(&app, &session, "/admin/roles").await["props"]["shown"]["total"],
        before,
        "none of them was added"
    );

    // Renaming is held to the same rule.
    let path = format!("/admin/roles/{}/edit", role_id("a1_b").await?);
    for (name, message) in [
        ("Editor", shape),
        ("editor", taken),
        ("shop-manager", taken),
        ("support", taken),
    ] {
        let tried = save_role(&app, &session, &path, name, &[]).await;
        let page = inertia(&app, &tried, &path).await;
        assert_eq!(errors(&page), &json!({ "name": message }), "{name:?}");
    }
    assert!(role_exists("a1_b").await?);

    // A role the application made under a freer name keeps it, and what it holds can still be
    // changed here. Only a new name has to be plain.
    role_with("Shop Manager", &["access_admin"]).await?;
    let path = format!("/admin/roles/{}/edit", role_id("Shop Manager").await?);
    let edit = inertia(&app, &session, &path).await;
    assert_eq!(edit["props"]["values"]["name"], "Shop Manager");
    save_role(&app, &session, &path, "Shop Manager", &["access_admin", "list_users"])
        .await
        .assert_redirect_to(&path);
    let mut held = held_by_role("Shop Manager").await?;
    held.sort_unstable();
    assert_eq!(held, ["access_admin", "list_users"]);
    let tried = save_role(&app, &session, &path, "Shop Managers", &["access_admin"]).await;
    let page = inertia(&app, &tried, &path).await;
    assert_eq!(errors(&page), &json!({ "name": shape }));
    assert!(role_exists("Shop Manager").await?);

    Ok(())
}

#[laravel::test(app = create)]
async fn the_built_in_roles_keep_their_names_and_the_administrator_keeps_everything(
    app: Application,
) -> laravel::Result<()> {
    account("Ada", true).await?;
    let session = enter(&app, "Ada").await;

    let path = format!("/admin/roles/{}/edit", role_id(ADMINISTRATOR).await?);
    let edit = inertia(&app, &session, &path).await;
    let fields = edit["props"]["fields"].as_array().unwrap();
    assert!(
        fields.iter().all(|field| field["disabled"] == true),
        "nothing can be changed"
    );
    let tried = save_role(&app, &session, &path, "owner", &[]).await;
    let refused = inertia(&app, &tried, &path).await;
    assert_eq!(
        errors(&refused)["_form"],
        "The Administrator role always holds every capability, so it can't be changed."
    );
    assert_eq!(held_by_role(ADMINISTRATOR).await?.len(), 11);
    assert!(!role_exists("owner").await?);

    let editor = role_id(EDITOR).await?;
    let path = format!("/admin/roles/{editor}/edit");
    save_role(&app, &session, &path, "chief", &["access_admin", "list_users"])
        .await
        .assert_redirect_to(&path);
    assert!(!role_exists("chief").await?, "the name is not read from the form");
    assert_eq!(held_by_role(EDITOR).await?, ["access_admin", "list_users"]);

    // A role is named by its key as the key is written. Another spelling names no role: the
    // form doesn't open for it and nothing is saved through it.
    for spelled in [
        format!("+{editor}"),
        format!("0{editor}"),
        format!("{editor}.0"),
        format!("%20{editor}"),
    ] {
        let path = format!("/admin/roles/{spelled}/edit");
        app.get(&path).with_cookies_from(&session).await.assert_not_found();
        save_role(&app, &session, &path, "editor", &[]).await.assert_not_found();
    }
    assert_eq!(held_by_role(EDITOR).await?, ["access_admin", "list_users"]);

    Ok(())
}

/// The user the application's own rule passes everywhere, and those it refuses everywhere. The
/// test names them once it has the accounts: on a database server ids keep counting from one
/// test to the next, so they can't be written down ahead. Each test's application holds its
/// own, because the tests run side by side.
#[derive(Default)]
struct SuperUser(std::sync::Mutex<(String, Vec<String>)>);

/// Tells the test's application whom its rule passes everywhere and whom it refuses everywhere.
async fn the_rule_passes(passes: &Account, refused: Vec<String>) -> laravel::Result<()> {
    *laravel::resolve::<SuperUser>().await?.0.lock().unwrap() = (passes.id.to_string(), refused);

    Ok(())
}

/// A host whose own rule, through Spatie's `before` callback, passes one account in every check,
/// as an application's super-user does, and refuses others everything.
fn with_a_super_user() -> Application {
    bare()
        .with_services(|app| {
            app.singleton(|_| async { Ok(SuperUser::default()) });
            app.singleton(|app| async move {
                let config = app.config().section::<PermissionConfig>().clone();

                Ok(PermissionRegistrar::new(config)?.before(|subject| async move {
                    let (passes, refused) = laravel::resolve::<SuperUser>().await?.0.lock().unwrap().clone();
                    Ok(if subject.id == passes {
                        Some(true)
                    } else if refused.contains(&subject.id) {
                        Some(false)
                    } else {
                        None
                    })
                }))
            });
        })
        .create()
}

#[laravel::test(app = with_a_super_user)]
async fn spaties_before_callback_decides_in_the_admin_as_it_does_elsewhere(app: Application) -> laravel::Result<()> {
    let passes = account("Root", false).await?;
    let refused = account("Banned", true).await?;
    the_rule_passes(&passes, vec![refused.id.to_string()]).await?;
    let ada = account("Ada", true).await?;

    // The super-user holds no role and no permission, and passes everywhere.
    let root = enter(&app, "Root").await;
    let users = inertia(&app, &root, "/admin/users").await;
    assert_eq!(
        menu(&users),
        [
            "Dashboard",
            "Posts",
            "Reports",
            "Packages",
            "Users",
            "Accounts",
            "Roles"
        ]
    );
    assert_eq!(users["props"]["resource"]["creatable"], true);

    // Passing everything is managing: the super-user adds a user and a role.
    app.post("/admin/users")
        .with_cookies_from(&root)
        .form(new_user_form("Eve", EDITOR))
        .await
        .assert_redirect_to("/admin/users");
    assert_eq!(named("Eve").await?.get_role_names().await?, [EDITOR]);
    save_role(&app, &root, "/admin/roles", "made-by-root", &["access_admin"])
        .await
        .assert_redirect_to("/admin/roles");
    assert_eq!(held_by_role("made-by-root").await?, ["access_admin"]);

    // With a callback set, every question goes to Spatie, and its "no" is the admin's no: an
    // editor the callback says nothing about holds what an editor holds and nothing more.
    let eve = named("Eve").await?;
    app.get("/admin").acting_as(&eve).await.assert_ok();
    for path in [
        "/admin/users",
        "/admin/roles",
        "/admin/packages",
        "/admin/accounts",
        "/admin/users/new",
    ] {
        app.get(path).acting_as(&eve).await.assert_forbidden();
    }

    // The one the callback refuses is an administrator in Spatie's tables, and stays out: the
    // admin's sign-in doesn't take them, and a session from elsewhere opens nothing.
    enter(&app, "Banned").await.assert_guest();
    let banned = named("Banned").await?;
    for path in ["/admin", "/admin/users"] {
        app.get(path).acting_as(&banned).await.assert_forbidden();
    }

    // Ada is the only administrator the admin lets in. The other holder of the role is turned
    // away by the application's own rule, so with Ada gone nobody who holds the role could
    // manage. Counting holders of the role would let her go.
    let tried = save_user(&app, &root, ada.id, "Ada", EDITOR).await;
    let refused = inertia(&app, &tried, &format!("/admin/users/{}/edit", ada.id)).await;
    assert_eq!(
        errors(&refused)["role"],
        "That would leave no administrator who can manage users and roles. Make someone else an administrator first."
    );
    assert_eq!(named("Ada").await?.get_role_names().await?, [ADMINISTRATOR]);

    let notice = delete_users(&app, &root, &[ada.id]).await;
    assert_eq!(
        notice["message"],
        "That would leave no administrator who can manage users and roles, so nothing was deleted."
    );
    assert_eq!(Account::query().count().await?, 4);

    // With a second administrator the admin does let in, both can be done.
    account("Dan", true).await?;
    save_user(&app, &root, ada.id, "Ada", EDITOR).await;
    assert_eq!(named("Ada").await?.get_role_names().await?, [EDITOR]);

    Ok(())
}

struct Reports(&'static str);

impl Resource for Reports {
    fn slug(&self) -> &str {
        "figures"
    }

    fn label(&self) -> &str {
        "Figures"
    }

    fn capability(&self, _: Action<'_>) -> &str {
        self.0
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("name", "Name")]
    }

    async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
        Ok(Listing::default())
    }
}

/// The host's example list of accounts deletes none that may enter the admin. Someone the
/// application's own rule lets in holds no role and no grant, so Spatie is asked, not its rows.
#[laravel::test(app = with_a_super_user)]
async fn a_list_of_the_applications_own_keeps_whoever_the_application_lets_in(app: Application) -> laravel::Result<()> {
    let root = account("Root", false).await?;
    the_rule_passes(&root, Vec::new()).await?;
    let plain = account("Plain", false).await?;
    role_with("clerk", &["access_admin", "list_accounts", "delete_accounts"]).await?;
    account_as("Cleo", "clerk").await?;
    let cleo = enter(&app, "Cleo").await;

    let done = app
        .post("/admin/accounts/bulk")
        .with_cookies_from(&cleo)
        .form([
            ("action", "delete".to_owned()),
            ("ids[]", root.id.to_string()),
            ("ids[]", plain.id.to_string()),
        ])
        .await;
    done.assert_redirect_to("/admin/accounts");
    assert!(Account::find(root.id).await?.is_some(), "the super-user was deleted");
    assert!(Account::find(plain.id).await?.is_none());

    // Nor one that holds a role in a guard the admin doesn't use: Spatie's answer for the admin's
    // guard says nothing of it, so the rows are read in every guard.
    let other = account("Other", false).await?;
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;
    let theirs = registrar.find_or_create_role(ADMINISTRATOR, "api", None).await?;
    let model_type = registrar.for_model(&other)?.subject().model_type.clone();
    db::table("model_has_roles")
        .insert(db::values! { role_id: theirs.id, model_type: model_type, model_id: other.id })
        .await?;
    app.post("/admin/accounts/bulk")
        .with_cookies_from(&cleo)
        .form([("action", "delete".to_owned()), ("ids[]", other.id.to_string())])
        .await
        .assert_redirect_to("/admin/accounts");
    assert!(
        Account::find(other.id).await?.is_some(),
        "another guard's administrator was deleted"
    );

    Ok(())
}

/// The administrator who remains is looked for among all of them, however many the
/// application's own rule turns away first.
#[laravel::test(app = with_a_super_user)]
async fn the_administrator_who_remains_may_be_the_last_one_asked(app: Application) -> laravel::Result<()> {
    let passes = account("Root", false).await?;
    let mut refused = Vec::new();
    for number in 0..26 {
        refused.push(account(&format!("Banned{number}"), true).await?.id.to_string());
    }
    the_rule_passes(&passes, refused).await?;
    let last = account("Last", true).await?;
    let ada = account("Ada", true).await?;
    let root = enter(&app, "Root").await;

    // Twenty-six administrators the rule turns away come first by key. Last is the twenty-
    // seventh, and is one who can manage: Ada may go.
    save_user(&app, &root, ada.id, "Ada", EDITOR)
        .await
        .assert_redirect_to(format!("/admin/users/{}/edit", ada.id));
    assert_eq!(named("Ada").await?.get_role_names().await?, [EDITOR]);
    // And then Last is the only one, whatever the count of holders says.
    let tried = save_user(&app, &root, last.id, "Last", EDITOR).await;
    let page = inertia(&app, &tried, &format!("/admin/users/{}/edit", last.id)).await;
    assert_eq!(
        errors(&page)["role"],
        "That would leave no administrator who can manage users and roles. Make someone else an administrator first."
    );

    Ok(())
}

/// Someone may manage without the Administrator role: by a role that holds everything it
/// holds. Whatever they do to others, they still manage afterwards. The one thing that could
/// leave nobody is taking a capability from the role they manage by, so that is refused, and
/// taken back whole, unless an administrator remains.
#[laravel::test(app = create)]
async fn the_last_one_who_can_manage_cannot_undo_themselves(app: Application) -> laravel::Result<()> {
    role_with("site-manager", &EVERYTHING).await?;
    account_as("Sia", "site-manager").await?;
    let tom = account_as("Tom", "site-manager").await?;
    let uma = account_as("Uma", EDITOR).await?;
    uma.give_permission_to("list_users").await?;
    let sia = enter(&app, "Sia").await;
    let nobody = "That would leave no administrator who can manage users and roles. Make someone else an administrator \
                  first.";
    let managers = role_id("site-manager").await?;
    let role_page = format!("/admin/roles/{managers}/edit");
    let all_but_one: Vec<&str> = EVERYTHING.into_iter().filter(|name| *name != "list_packages").collect();

    // Nobody here holds the Administrator role. Sia takes a role from Tom, direct grants from
    // Uma, and deletes Uma: she is still there to manage afterwards.
    save_user(&app, &sia, tom.id, "Tom", EDITOR)
        .await
        .assert_redirect_to(format!("/admin/users/{}/edit", tom.id));
    assert_eq!(named("Tom").await?.get_role_names().await?, [EDITOR]);
    let mut strip = user_form("Uma", EDITOR);
    strip.push(("values[remove_direct_grants]", "1".to_owned()));
    let path = format!("/admin/users/{}/edit", uma.id);
    app.put(&path)
        .with_cookies_from(&sia)
        .form(strip)
        .await
        .assert_redirect_to(&path);
    assert!(named("Uma").await?.get_permission_names().await?.is_empty());
    let notice = delete_users(&app, &sia, &[uma.id]).await;
    assert_eq!(notice["message"], "1 user deleted.");

    // A capability taken from her own role would leave nobody. A new name and a capability
    // given in the same save are taken back with it.
    save_role(&app, &sia, "/admin/roles", "helpers", &["access_admin"])
        .await
        .assert_redirect_to("/admin/roles");
    let tried = save_role(&app, &sia, &role_page, "site-manager", &all_but_one).await;
    let page = inertia(&app, &tried, &role_page).await;
    assert!(errors(&page).to_string().contains(nobody), "{}", errors(&page));
    assert_eq!(held_by_role("site-manager").await?.len(), EVERYTHING.len());
    let tried = save_role(&app, &sia, &role_page, "site-bosses", &all_but_one).await;
    tried.assert_redirect_to(&role_page);
    assert!(role_exists("site-manager").await? && !role_exists("site-bosses").await?);
    app.get("/admin/roles").with_cookies_from(&sia).await.assert_ok();
    // A capability taken from a role she doesn't manage by is no such thing.
    let helpers = role_id("helpers").await?;
    save_role(&app, &sia, &format!("/admin/roles/{helpers}/edit"), "helpers", &[])
        .await
        .assert_redirect_to(format!("/admin/roles/{helpers}/edit"));
    assert!(held_by_role("helpers").await?.is_empty());

    // With an administrator who remains, she may take it from her own, and with it her standing.
    save_user(&app, &sia, tom.id, "Tom", ADMINISTRATOR)
        .await
        .assert_redirect_to(format!("/admin/users/{}/edit", tom.id));
    save_role(&app, &sia, &role_page, "site-manager", &all_but_one)
        .await
        .assert_redirect_to(&role_page);
    assert_eq!(held_by_role("site-manager").await?.len(), EVERYTHING.len() - 1);
    app.get("/admin/roles").with_cookies_from(&sia).await.assert_forbidden();

    Ok(())
}

/// An application whose manager is its own super-user, with nobody in the Administrator role,
/// is managed by that super-user without hindrance: they manage whatever a role holds.
#[laravel::test(app = with_a_super_user)]
async fn a_super_user_manages_alone(app: Application) -> laravel::Result<()> {
    let root = account("Root", false).await?;
    the_rule_passes(&root, Vec::new()).await?;
    let eve = account_as("Eve", EDITOR).await?;
    let gone = account_as("Gone", EDITOR).await?;
    let session = enter(&app, "Root").await;
    let editor = role_id(EDITOR).await?;
    let role_page = format!("/admin/roles/{editor}/edit");

    save_user(&app, &session, eve.id, "Eve", SUBSCRIBER)
        .await
        .assert_redirect_to(format!("/admin/users/{}/edit", eve.id));
    assert_eq!(named("Eve").await?.get_role_names().await?, [SUBSCRIBER]);
    let notice = delete_users(&app, &session, &[gone.id]).await;
    assert_eq!(notice["message"], "1 user deleted.");
    save_role(&app, &session, &role_page, EDITOR, &[])
        .await
        .assert_redirect_to(&role_page);
    assert!(held_by_role(EDITOR).await?.is_empty());

    Ok(())
}

/// The fingerprint an edit form carries of the record it shows.
async fn seen(app: &Application, session: &TestResponse, path: &str) -> String {
    inertia(app, session, path).await["props"]["seen"]
        .as_str()
        .expect("an edit form says what it shows")
        .to_owned()
}

/// A form saves every box as it was drawn. Drawn before someone else's change, it would put
/// back what they took away: such a save is refused, and the form is shown as things are now.
#[laravel::test(app = create)]
async fn a_form_drawn_before_someone_elses_change_saves_nothing(app: Application) -> laravel::Result<()> {
    account("Ada", true).await?;
    account("Dan", true).await?;
    let bob = account_as("Bob", EDITOR).await?;
    let (ada, dan) = (enter(&app, "Ada").await, enter(&app, "Dan").await);
    let editor = role_id(EDITOR).await?;
    let role_page = format!("/admin/roles/{editor}/edit");
    let user_page = format!("/admin/users/{}/edit", bob.id);
    let changed = |noun: &str| {
        json!({
            "kind": "error",
            "message": format!(
                "Somebody else saved this {noun} after you opened it, so yours isn't saved yet."
            ),
        })
    };
    let with_seen = |mut form: Vec<(String, String)>, seen: &str| {
        form.push(("seen".to_owned(), seen.to_owned()));
        form
    };
    let role_form = |ticked: &[&str]| {
        let mut form = vec![("values[name]".to_owned(), EDITOR.to_owned())];
        form.extend(
            ticked
                .iter()
                .map(|name| (format!("values[can_{name}]"), "1".to_owned())),
        );
        form
    };
    let owned = |form: Vec<(&'static str, String)>| -> Vec<(String, String)> {
        form.into_iter().map(|(key, value)| (key.to_owned(), value)).collect()
    };

    // A role: Ada draws the form, Dan takes capabilities away, Ada saves what she was shown.
    role_with(EDITOR, &["access_admin", "list_users", "list_packages"]).await?;
    let drawn = seen(&app, &ada, &role_page).await;
    save_role(&app, &dan, &role_page, EDITOR, &["access_admin"])
        .await
        .assert_redirect_to(&role_page);
    assert_eq!(held_by_role(EDITOR).await?, ["access_admin"]);
    let stale = app
        .put(&role_page)
        .with_cookies_from(&ada)
        .form(with_seen(
            role_form(&["access_admin", "list_users", "list_packages"]),
            &drawn,
        ))
        .await;
    stale.assert_redirect_to(&role_page);
    let page = inertia(&app, &stale, &role_page).await;
    assert_eq!(page["props"]["admin"]["notice"], changed("role"));
    assert_eq!(
        held_by_role(EDITOR).await?,
        ["access_admin"],
        "what Dan took away came back"
    );
    assert_eq!(page["props"]["values"]["can_list_users"], "");
    // From the form as it is now, her change is taken.
    let fresh = page["props"]["seen"].as_str().unwrap().to_owned();
    assert_ne!(fresh, drawn);
    app.put(&role_page)
        .with_cookies_from(&ada)
        .form(with_seen(role_form(&["access_admin", "list_packages"]), &fresh))
        .await
        .assert_redirect_to(&role_page);
    assert_eq!(held_by_role(EDITOR).await?.len(), 2);

    // A user: Ada draws Bob's form as an editor, Dan makes him a subscriber, Ada saves a new
    // name from the form she was shown, which still says editor.
    let drawn = seen(&app, &ada, &user_page).await;
    save_user(&app, &dan, bob.id, "Bob", SUBSCRIBER)
        .await
        .assert_redirect_to(&user_page);
    let stale = app
        .put(&user_page)
        .with_cookies_from(&ada)
        .form(with_seen(owned(user_form("Robert", EDITOR)), &drawn))
        .await;
    stale.assert_redirect_to(&user_page);
    let page = inertia(&app, &stale, &user_page).await;
    assert_eq!(page["props"]["admin"]["notice"], changed("user"));
    let after = named("Bob").await?;
    assert_eq!(
        after.get_role_names().await?,
        [SUBSCRIBER],
        "the role Dan took away came back"
    );
    assert_eq!(page["props"]["values"]["role"], SUBSCRIBER);
    let fresh = page["props"]["seen"].as_str().unwrap().to_owned();
    let mut renamed = owned(user_form("Robert", SUBSCRIBER));
    renamed[1].1 = after.email.clone();
    app.put(&user_page)
        .with_cookies_from(&ada)
        .form(with_seen(renamed, &fresh))
        .await
        .assert_redirect_to(&user_page);
    assert_eq!(named("Robert").await?.get_role_names().await?, [SUBSCRIBER]);

    // A new password is on no form, and is not written over either: of two who set one, the second is told.
    let set = |password: &str| {
        let mut form = owned(user_form("Robert", SUBSCRIBER));
        form[1].1 = after.email.clone();
        form[2].1 = typed(password);

        form
    };
    let drawn = seen(&app, &ada, &user_page).await;
    assert_eq!(drawn, seen(&app, &dan, &user_page).await);
    app.put(&user_page)
        .with_cookies_from(&dan)
        .form(with_seen(set("the one Dan sets"), &drawn))
        .await
        .assert_redirect_to(&user_page);
    let stored = async || Ok::<_, laravel::Error>(named("Robert").await?.password);
    let dans = stored().await?;
    let stale = app
        .put(&user_page)
        .with_cookies_from(&ada)
        .form(with_seen(set("the one Ada sets"), &drawn))
        .await;
    stale.assert_redirect_to(&user_page);
    let page = inertia(&app, &stale, &user_page).await;
    assert_eq!(page["props"]["admin"]["notice"], changed("user"));
    assert_eq!(page["props"]["values"]["password"], "", "what stands for it stays here");
    assert_eq!(stored().await?, dans);

    Ok(())
}

#[laravel::test]
async fn the_application_does_not_start_with_a_capability_nobody_registered() {
    let problem = |build: fn(&mut laravel::container::Registrar)| async move {
        bare().with_services(build).create().boot().await.err().map(|error| {
            let said = error.to_string();
            said.split_once("failed: ")
                .map_or(said.clone(), |(_, problem)| problem.to_owned())
        })
    };

    let typo = problem(|app| {
        app.admin().resource(Reports("see_figurs"));
    })
    .await;
    assert_eq!(
        typo.as_deref(),
        Some("the admin resource `figures` asks for the capability `see_figurs`, which isn't registered")
    );

    let hidden = problem(|app| {
        app.admin().menu("Secret", "secret").capability("see_secrets");
    })
    .await;
    assert_eq!(
        hidden.as_deref(),
        Some("the admin menu item `Secret` asks for the capability `see_secrets`, which isn't registered")
    );

    for parent in ["figures", "nowhere"] {
        // A path no item has, and the path of an item that stands under another itself.
        let astray = match parent {
            "figures" => {
                problem(|app| {
                    app.admin().menu("Figures", "figures").under("");
                    app.admin().menu("Monthly", "figures/monthly").under("figures");
                })
                .await
            }
            _ => {
                problem(|app| {
                    app.admin().menu("Monthly", "figures/monthly").under("nowhere");
                })
                .await
            }
        };
        assert_eq!(
            astray,
            Some(format!(
                "the admin menu item `Monthly` is under `{parent}`, and no top item of the menu has that path"
            ))
        );
    }

    let named = problem(|app| {
        app.admin().capability("See Figures", "See figures");
    })
    .await;
    assert_eq!(
        named.as_deref(),
        Some("the admin capability `See Figures` needs a name of lowercase letters, digits and `_`")
    );

    let twice = problem(|app| {
        app.admin().capability("list_users", "Mine");
    })
    .await;
    assert_eq!(
        twice.as_deref(),
        Some("the admin capability `list_users` is registered twice")
    );

    let fine = problem(|app| {
        app.admin().capability("see_figures", "See figures");
        app.admin().resource(Reports("see_figures"));
    })
    .await;
    assert_eq!(fine, None);
}
