//! Roles and capabilities: who gets through which door, and who may change whom.

mod common;

use common::*;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use otwdesign_admin::capability::{ADMINISTRATOR, EDITOR, SUBSCRIBER};
use otwdesign_admin::{Action, Column, ListQuery, Listing, RegistersAdmin, Resource};
use serde_json::{Value, json};
use spatie_permission::{HasRoles, PermissionConfig, PermissionRegistrar};

const CORE: [&str; 8] = [
    "access_admin",
    "list_users",
    "create_users",
    "edit_users",
    "delete_users",
    "promote_users",
    "manage_roles",
    "list_packages",
];

fn user_form<'a>(name: &'a str, role: &'a str) -> Vec<(&'static str, String)> {
    vec![
        ("values[name]", name.to_owned()),
        ("values[email]", format!("{}@example.test", name.to_lowercase())),
        ("values[password]", String::new()),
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

#[laravel::test(app = create)]
async fn install_writes_the_roles_and_capabilities_to_spatie_once(app: Application) -> laravel::Result<()> {
    let first = otwdesign_admin::install().await?;
    assert_eq!(
        (first.roles, first.capabilities),
        (5, 10),
        "eight of the admin's, two of the host's"
    );

    let mut everything: Vec<&str> = CORE.to_vec();
    everything.extend(["list_accounts", "delete_accounts"]);
    everything.sort_unstable();
    let mut held = held_by_role(ADMINISTRATOR).await?;
    held.sort_unstable();
    assert_eq!(held, everything);
    for role in [EDITOR, "author", "contributor", SUBSCRIBER] {
        assert_eq!(held_by_role(role).await?, ["access_admin"], "{role}");
    }

    // What the Roles screen or the application changed afterwards stays changed.
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;
    let editor = registrar.find_role(EDITOR, "web", None).await?;
    registrar
        .role(&editor)
        .await?
        .revoke_permission_to("access_admin")
        .await?;
    let again = otwdesign_admin::install().await?;
    assert_eq!((again.roles, again.capabilities), (0, 0));
    assert!(held_by_role(EDITOR).await?.is_empty());

    app.command("admin:install").await.assert_successful();
    assert!(held_by_role(EDITOR).await?.is_empty());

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
    enter(&app, "Cy").await;
    let session = enter(&app, "Cy").await;
    app.get("/admin").with_cookies_from(&session).await.assert_forbidden();

    // Given to the user directly, with no role at all.
    cy.give_permission_to("access_admin").await?;
    cy.give_permission_to("list_users").await?;
    let list = inertia(&app, &session, "/admin/users").await;
    assert_eq!(list["props"]["shown"]["total"], 2);

    cy.revoke_permission_to("list_users").await?;
    app.get("/admin/users")
        .with_cookies_from(&session)
        .await
        .assert_forbidden();
    app.get("/admin").with_cookies_from(&session).await.assert_ok();

    Ok(())
}

/// Everything about users, and nothing about roles.
const MANAGER: [&str; 6] = [
    "access_admin",
    "list_users",
    "create_users",
    "edit_users",
    "delete_users",
    "promote_users",
];

#[laravel::test(app = create)]
async fn nobody_acts_on_a_user_who_can_do_more_than_they_can(app: Application) -> laravel::Result<()> {
    let ada = account("Ada", true).await?;
    role_with("manager", &MANAGER).await?;
    account_as("Max", "manager").await?;
    let sam = account_as("Sam", SUBSCRIBER).await?;
    let session = enter(&app, "Max").await;

    // The administrator is listed, and can't be opened, changed or deleted.
    let list = inertia(&app, &session, "/admin/users").await;
    assert_eq!(list["props"]["rows"][0]["cells"]["role"], "Administrator");
    let path = format!("/admin/users/{}/edit", ada.id);
    app.get(&path).with_cookies_from(&session).await.assert_not_found();
    let before = named("Ada").await?;
    app.put(&path)
        .with_cookies_from(&session)
        .form([
            ("values[name]", "Owned"),
            ("values[email]", "max@evil.test"),
            ("values[password]", "a password of mine"),
            ("values[role]", SUBSCRIBER),
        ])
        .await
        .assert_not_found();
    let after = named("Ada").await?;
    assert_eq!(after.email, "ada@example.test");
    assert_eq!(
        after.password.as_str(),
        before.password.as_str(),
        "her password is hers"
    );
    assert_eq!(after.get_role_names().await?, [ADMINISTRATOR]);

    let notice = delete_users(&app, &session, &[ada.id]).await;
    assert_eq!(notice["kind"], "error");
    assert_eq!(
        notice["message"],
        "1 user can do more than you can, and so can't be deleted by you."
    );
    assert_eq!(Account::query().count().await?, 3);

    // Someone within reach can be edited, and given any role that holds nothing more.
    let edit = inertia(&app, &session, &format!("/admin/users/{}/edit", sam.id)).await;
    assert_eq!(
        options(&edit),
        ["_none", EDITOR, "author", "contributor", SUBSCRIBER, "manager"],
        "every role but the administrator's"
    );
    save_user(&app, &session, sam.id, "Sam", "manager")
        .await
        .assert_redirect_to(format!("/admin/users/{}/edit", sam.id));
    assert_eq!(named("Sam").await?.get_role_names().await?, ["manager"]);

    // The administrator's role isn't theirs to give: not to someone else, not to a new user.
    let tried = save_user(&app, &session, sam.id, "Sam", ADMINISTRATOR).await;
    tried.assert_redirect_to(format!("/admin/users/{}/edit", sam.id));
    let refused = inertia(&app, &tried, &format!("/admin/users/{}/edit", sam.id)).await;
    assert_eq!(errors(&refused)["role"], "Choose one of the options for Role.");
    assert_eq!(named("Sam").await?.get_role_names().await?, ["manager"]);

    let mut form = user_form("Mal", ADMINISTRATOR);
    form[2].1 = "a long password".to_owned();
    app.post("/admin/users").with_cookies_from(&session).form(form).await;
    assert_eq!(Account::query().count().await?, 3, "nobody was added");

    Ok(())
}

#[laravel::test(app = create)]
async fn nobody_changes_their_own_role(app: Application) -> laravel::Result<()> {
    let ada = account("Ada", true).await?;
    role_with("manager", &MANAGER).await?;
    let max = account_as("Max", "manager").await?;

    for (name, id, role) in [("Max", max.id, "manager"), ("Ada", ada.id, ADMINISTRATOR)] {
        let session = enter(&app, name).await;
        let own = inertia(&app, &session, &format!("/admin/users/{id}/edit")).await;
        assert_eq!(keys(&own), ["name", "email", "password"], "{name} isn't offered a role");

        // Asked for anyway, it is dropped with every other field the form doesn't have.
        save_user(&app, &session, id, name, SUBSCRIBER)
            .await
            .assert_redirect_to(format!("/admin/users/{id}/edit"));
        assert_eq!(named(name).await?.get_role_names().await?, [role]);
    }

    Ok(())
}

#[laravel::test(app = create)]
async fn editing_users_is_not_changing_their_roles(app: Application) -> laravel::Result<()> {
    account("Ada", true).await?;
    role_with("clerk", &["access_admin", "list_users", "edit_users"]).await?;
    account_as("Cal", "clerk").await?;
    let sam = account_as("Sam", SUBSCRIBER).await?;
    let session = enter(&app, "Cal").await;
    let path = format!("/admin/users/{}/edit", sam.id);

    let edit = inertia(&app, &session, &path).await;
    assert_eq!(keys(&edit), ["name", "email", "password"]);
    save_user(&app, &session, sam.id, "Samuel", "clerk")
        .await
        .assert_redirect_to(&path);

    let samuel = named("Samuel").await?;
    assert_eq!(
        samuel.get_role_names().await?,
        [SUBSCRIBER],
        "renamed, and still a subscriber"
    );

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
    assert_eq!(options(&edit)[..2], ["_none", ADMINISTRATOR]);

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
    let mut form = user_form("Eve", EDITOR);
    form[2].1 = "a long password".to_owned();
    app.post("/admin/users")
        .with_cookies_from(&ada)
        .form(form)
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
    assert_eq!(list["props"]["rows"][0]["cells"]["capabilities"], "10");
    assert!(menu(&list).contains(&"Roles"));

    let new = inertia(&app, &session, "/admin/roles/new").await;
    assert_eq!(keys(&new)[..3], ["name", "can_access_admin", "can_list_users"]);
    assert_eq!(
        keys(&new).len(),
        11,
        "the name, and a box for each registered capability"
    );

    save_role(
        &app,
        &session,
        "/admin/roles",
        " Shop manager ",
        &["access_admin", "list_users"],
    )
    .await
    .assert_redirect_to("/admin/roles");
    assert_eq!(held_by_role("Shop manager").await?, ["access_admin", "list_users"]);

    let path = format!("/admin/roles/{}/edit", role_id("Shop manager").await?);
    let edit = inertia(&app, &session, &path).await;
    assert_eq!(edit["props"]["values"]["name"], "Shop manager");
    assert_eq!(edit["props"]["values"]["can_list_users"], "1");
    assert_eq!(edit["props"]["values"]["can_edit_users"], "");

    save_role(&app, &session, &path, "Shop keeper", &["access_admin", "edit_users"])
        .await
        .assert_redirect_to(&path);
    assert_eq!(held_by_role("Shop keeper").await?, ["access_admin", "edit_users"]);
    assert!(!role_exists("Shop manager").await?);

    // A name that reads like another role's is refused, so no role passes for another.
    for taken in ["administrator", "Administrator", "EDITOR", "shop KEEPER"] {
        let tried = save_role(&app, &session, "/admin/roles", taken, &[]).await;
        let refused = inertia(&app, &tried, "/admin/roles/new").await;
        assert_eq!(
            errors(&refused)["name"],
            "A role with this name already exists.",
            "{taken}"
        );
    }
    assert_eq!(
        inertia(&app, &session, "/admin/roles").await["props"]["shown"]["total"],
        6
    );

    // A role someone has stays, and so does a built-in one.
    let kim = account_as("Kim", "Shop keeper").await?;
    let keeper = role_id("Shop keeper").await?;
    let notice = delete_roles(&app, &session, &[keeper, role_id(SUBSCRIBER).await?]).await;
    assert_eq!(notice["kind"], "error");
    assert_eq!(
        notice["message"],
        "A role that someone still has can't be deleted. Built-in roles can't be deleted."
    );
    kim.remove_role("Shop keeper").await?;
    let notice = delete_roles(&app, &session, &[keeper]).await;
    assert_eq!(notice, json!({ "kind": "success", "message": "1 role deleted." }));
    assert!(!role_exists("Shop keeper").await?);
    assert!(role_exists(SUBSCRIBER).await?);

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
    let tried = save_role(&app, &session, &path, "Owner", &[]).await;
    let refused = inertia(&app, &tried, &path).await;
    assert_eq!(
        errors(&refused)["_form"],
        "The Administrator role always holds every capability, so it can't be changed."
    );
    assert_eq!(held_by_role(ADMINISTRATOR).await?.len(), 10);

    let path = format!("/admin/roles/{}/edit", role_id(EDITOR).await?);
    save_role(&app, &session, &path, "Chief", &["access_admin", "list_users"])
        .await
        .assert_redirect_to(&path);
    assert!(!role_exists("Chief").await?, "the name is not read from the form");
    assert_eq!(held_by_role(EDITOR).await?, ["access_admin", "list_users"]);

    Ok(())
}

#[laravel::test(app = create)]
async fn managing_roles_reaches_only_the_capabilities_one_holds(app: Application) -> laravel::Result<()> {
    account("Ada", true).await?;
    role_with("hr", &["access_admin", "manage_roles", "list_users"]).await?;
    role_with("deleter", &["access_admin", "delete_users"]).await?;
    account_as("Hal", "hr").await?;
    let session = enter(&app, "Hal").await;

    let path = format!("/admin/roles/{}/edit", role_id("hr").await?);
    let edit = inertia(&app, &session, &path).await;
    let disabled: Vec<&str> = edit["props"]["fields"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|field| field["disabled"] == true)
        .map(|field| field["key"].as_str().unwrap())
        .collect();
    assert_eq!(
        disabled,
        [
            "can_create_users",
            "can_edit_users",
            "can_delete_users",
            "can_promote_users",
            "can_list_packages",
            "can_list_accounts",
            "can_delete_accounts"
        ]
    );

    // Ticking what they don't hold gives nothing: not to their own role, not to a new one.
    save_role(&app, &session, &path, "hr", &CORE)
        .await
        .assert_redirect_to(&path);
    assert_eq!(
        held_by_role("hr").await?,
        ["access_admin", "list_users", "manage_roles"]
    );
    save_role(&app, &session, "/admin/roles", "mine", &CORE)
        .await
        .assert_redirect_to("/admin/roles");
    assert_eq!(
        held_by_role("mine").await?,
        ["access_admin", "list_users", "manage_roles"]
    );

    // And leaving out what they don't hold takes nothing away.
    let path = format!("/admin/roles/{}/edit", role_id("deleter").await?);
    save_role(&app, &session, &path, "deleter", &["list_users"])
        .await
        .assert_redirect_to(&path);
    assert_eq!(held_by_role("deleter").await?, ["delete_users", "list_users"]);

    // A role that holds more than they do isn't theirs to delete.
    let notice = delete_roles(&app, &session, &[role_id("deleter").await?]).await;
    assert_eq!(
        notice["message"],
        "You can delete a role only when you hold all of its capabilities."
    );
    assert!(role_exists("deleter").await?);
    let notice = delete_roles(&app, &session, &[role_id("mine").await?]).await;
    assert_eq!(notice["kind"], "success");

    Ok(())
}

/// A host whose first account passes every check through Spatie's `before` callback, as an
/// application's super-user does, and whose second account is refused everything.
fn with_a_super_user() -> Application {
    bare()
        .with_services(|app| {
            app.singleton(|app| async move {
                let config = app.config().section::<PermissionConfig>().clone();

                Ok(PermissionRegistrar::new(config)?.before(|subject| async move {
                    Ok(match subject.id.as_str() {
                        "1" => Some(true),
                        "2" => Some(false),
                        _ => None,
                    })
                }))
            });
        })
        .create()
}

#[laravel::test(app = with_a_super_user)]
async fn spaties_before_callback_decides_in_the_admin_as_it_does_elsewhere(app: Application) -> laravel::Result<()> {
    account("Root", false).await?;
    account("Banned", true).await?;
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

    // The one the callback refuses is an administrator in Spatie's tables, and stays out.
    let banned = enter(&app, "Banned").await;
    app.get("/admin").with_cookies_from(&banned).await.assert_forbidden();
    app.get("/admin/users")
        .with_cookies_from(&banned)
        .await
        .assert_forbidden();

    // Ada is the only administrator who can use the admin: the super-user holds no role. Taking
    // her role away, or deleting her, would leave no administrator.
    let banned = named("Banned").await?;
    banned.remove_role(ADMINISTRATOR).await?;
    let tried = save_user(&app, &root, ada.id, "Ada", EDITOR).await;
    let refused = inertia(&app, &tried, &format!("/admin/users/{}/edit", ada.id)).await;
    assert_eq!(
        errors(&refused)["role"],
        "This is the only administrator. Make someone else an administrator first."
    );
    assert_eq!(named("Ada").await?.get_role_names().await?, [ADMINISTRATOR]);

    let notice = delete_users(&app, &root, &[ada.id, banned.id]).await;
    assert_eq!(
        notice["message"],
        "That would leave no administrator, so nothing was deleted."
    );
    assert_eq!(Account::query().count().await?, 3);

    // With a second administrator, both can be done.
    banned.assign_role(ADMINISTRATOR).await?;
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
