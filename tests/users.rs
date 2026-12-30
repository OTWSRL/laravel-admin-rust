//! The Users screen: the application's users, as the admin lists them.

mod common;

use std::sync::atomic::{AtomicBool, Ordering};

use common::*;
use laravel::auth::{Authenticatable, RememberToken};
use laravel::db::{self, Builder};
use laravel::hash::PasswordHash;
use laravel::model::{self, create, model, update};
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use otwdesign_admin::capability::{ADMINISTRATOR, EDITOR, SUBSCRIBER};
use otwdesign_admin::{AdminUser, NewUser, RegistersAdmin, UserChanges};
use serde_json::{Value, json};
use spatie_permission::{HasRoles, PermissionConfig, PermissionRegistrar};

async fn sign_in(app: &Application, email: &str) -> TestResponse {
    let response = app
        .post("/admin/login")
        .form([("email", email), ("password", PASSWORD)])
        .await;
    response.assert_redirect_to("/admin");

    response
}

async fn visit(app: &Application, session: &TestResponse, path: &str) -> Value {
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

fn column<'a>(page: &'a Value, key: &str) -> Vec<&'a str> {
    page["props"]["rows"]
        .as_array()
        .expect("the page has rows")
        .iter()
        .map(|row| row["cells"][key].as_str().unwrap())
        .collect()
}

async fn people() -> laravel::Result<()> {
    for (name, is_admin) in [("Ada", true), ("Eve", false), ("Bob", false), ("Dan", true)] {
        account(name, is_admin).await?;
    }

    Ok(())
}

#[laravel::test(app = create)]
async fn the_users_screen_lists_the_applications_users(app: Application) -> laravel::Result<()> {
    people().await?;
    let session = sign_in(&app, "ada@example.test").await;

    let page = visit(&app, &session, "/admin/users").await;
    assert_eq!(page["component"], "List");
    let resource = &page["props"]["resource"];
    assert_eq!(resource["label"], "Users");
    assert_eq!(resource["noun"], serde_json::json!(["user", "users"]));
    assert_eq!(resource["bulk_actions"][0]["key"], "delete");
    assert_eq!(
        column(&page, "name"),
        ["Ada", "Eve", "Bob", "Dan"],
        "in the order of their keys"
    );
    assert_eq!(column(&page, "email")[1], "eve@example.test");
    assert_eq!(page["props"]["shown"]["total"], 4);
    let row = &page["props"]["rows"][0];
    assert_eq!(
        row["cells"].as_object().unwrap().len(),
        3,
        "a row carries its three cells and nothing else: {row}"
    );

    let menu = page["props"]["admin"]["menu"].as_array().unwrap();
    let item = menu
        .iter()
        .find(|item| item["path"] == "users")
        .expect("Users is in the menu");
    assert_eq!((&item["label"], &item["icon"]), (&"Users".into(), &"users".into()));

    Ok(())
}

/// WordPress's Users menu has "All Users" above whatever a plugin puts there. So has this one,
/// with not a line for it in the package that adds something, and only once one does.
#[laravel::test]
async fn all_users_stands_above_what_a_package_puts_under_users() -> laravel::Result<()> {
    let app = bare()
        .with_services(|app| {
            app.admin().menu("Codes", "codes").under("users");
        })
        .create();
    app.scope(async || {
        people().await?;
        let session = sign_in(&app, "ada@example.test").await;
        let page = visit(&app, &session, "/admin/users").await;
        let menu = page["props"]["admin"]["menu"].as_array().unwrap();
        let under = menu
            .iter()
            .filter(|item| item["under"] == "users")
            .map(|item| (item["label"].as_str().unwrap(), item["path"].as_str().unwrap()))
            .collect::<Vec<_>>();
        assert_eq!(under, [("All Users", "users"), ("Codes", "codes")]);
        // Nothing is under Roles, and it has no entry of its own.
        assert!(menu.iter().all(|item| item["under"] != "roles"), "{menu:?}");

        Ok(())
    })
    .await
}

#[laravel::test(app = create)]
async fn the_users_screen_searches_and_sorts_as_the_application_says(app: Application) -> laravel::Result<()> {
    people().await?;
    let session = sign_in(&app, "ada@example.test").await;

    let page = visit(&app, &session, "/admin/users").await;
    assert_eq!(page["props"]["resource"]["searchable"], true);
    assert_eq!(page["props"]["resource"]["columns"][0]["sortable"], true);
    assert_eq!(page["props"]["resource"]["columns"][1]["sortable"], true);

    let by_name = visit(&app, &session, "/admin/users?orderby=name&order=desc").await;
    assert_eq!(column(&by_name, "name"), ["Eve", "Dan", "Bob", "Ada"]);
    let by_email = visit(&app, &session, "/admin/users?orderby=email").await;
    assert_eq!(column(&by_email, "name"), ["Ada", "Bob", "Dan", "Eve"]);
    let found = visit(&app, &session, "/admin/users?s=da&orderby=name").await;
    assert_eq!(column(&found, "name"), ["Ada", "Dan"]);
    let by_address = visit(&app, &session, "/admin/users?s=bob@example").await;
    assert_eq!(column(&by_address, "name"), ["Bob"]);

    Ok(())
}

#[laravel::test(app = create)]
async fn the_users_screen_is_only_for_those_who_may_enter(app: Application) -> laravel::Result<()> {
    people().await?;

    app.get("/admin/users").await.assert_redirect_to("/admin/login");
    // Someone who may enter the admin and nothing more.
    by_name("Eve").await?.assign_role(SUBSCRIBER).await?;
    let reader = sign_in(&app, "eve@example.test").await;
    let refused = app.get("/admin/users").with_cookies_from(&reader).await;
    refused.assert_forbidden();
    assert!(!refused.text().contains("ada@example.test"));

    // A bulk action the screen doesn't have is refused, and changes nothing.
    let session = sign_in(&app, "ada@example.test").await;
    app.post("/admin/users/bulk")
        .with_cookies_from(&session)
        .form([("action", "promote"), ("ids[]", "2")])
        .await
        .assert_forbidden();
    assert_eq!(Account::query().count().await?, 4);

    Ok(())
}

async fn by_name(name: &str) -> laravel::Result<Account> {
    Ok(Account::query()
        .filter(Account::name.eq(name))
        .first()
        .await?
        .unwrap_or_else(|| panic!("no account named {name}")))
}

/// A password as the page sends it: a JSON string, quotes and all, so that nothing trims it.
/// An empty field is sent empty.
fn typed(password: &str) -> String {
    if password.is_empty() {
        String::new()
    } else {
        serde_json::to_string(password).unwrap()
    }
}

/// The user form as the page sends it.
fn user_form(name: &str, email: &str, password: &str) -> Vec<(&'static str, String)> {
    vec![
        ("values[name]", name.to_owned()),
        ("values[email]", email.to_owned()),
        ("values[role]", "_none".to_owned()),
        ("values[password]", typed(password)),
    ]
}

fn with(mut form: Vec<(&'static str, String)>, key: &'static str, value: &str) -> Vec<(&'static str, String)> {
    form.retain(|(existing, _)| *existing != key);
    form.push((key, value.to_owned()));

    form
}

fn errors(page: &Value) -> Vec<&str> {
    page["props"]["errors"]
        .as_object()
        .map(|errors| errors.keys().map(String::as_str).collect())
        .unwrap_or_default()
}

#[laravel::test(app = create)]
async fn the_add_screen_adds_a_user_who_can_sign_in_and_nothing_more(app: Application) -> laravel::Result<()> {
    people().await?;
    let session = sign_in(&app, "ada@example.test").await;

    let page = visit(&app, &session, "/admin/users/new").await;
    assert_eq!(page["component"], "Edit");
    assert_eq!(page["props"]["id"], Value::Null);
    let keys: Vec<&str> = page["props"]["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|field| field["key"].as_str().unwrap())
        .collect();
    assert_eq!(keys, ["name", "email", "password", "role"]);
    assert_eq!(page["props"]["fields"][2]["type"], "password");
    let list = visit(&app, &session, "/admin/users").await;
    assert_eq!(list["props"]["resource"]["creatable"], true);
    assert_eq!(list["props"]["resource"]["editable"], true);

    // A field the screen doesn't have is dropped, whatever it claims.
    let mut form = with(
        user_form("  Zoe Zed ", "Zoe@Example.TEST", "a long password"),
        "values[role]",
        SUBSCRIBER,
    );
    form.push(("values[staff]", "1".to_owned()));
    form.push(("staff", "1".to_owned()));
    let added = app.post("/admin/users").with_cookies_from(&session).form(form).await;
    added.assert_redirect_to("/admin/users");
    let after = visit(&app, &added, "/admin/users?s=zoe").await;
    assert_eq!(
        after["props"]["admin"]["notice"],
        serde_json::json!({ "kind": "success", "message": "User added." })
    );
    assert_eq!(column(&after, "name"), ["Zoe Zed"]);

    let zoe = by_name("Zoe Zed").await?;
    assert_eq!(zoe.email, "zoe@example.test", "the address is stored in lowercase");
    assert_eq!(zoe.get_role_names().await?, [SUBSCRIBER]);
    assert!(!zoe.staff, "a new user has no more than the application gives");
    assert!(
        !zoe.password.as_str().contains("a long password"),
        "the password is stored hashed"
    );
    let theirs = app
        .post("/admin/login")
        .form([("email", "zoe@example.test"), ("password", "a long password")])
        .await;
    theirs.assert_redirect_to("/admin").assert_authenticated_as(&zoe);
    app.get("/admin").with_cookies_from(&theirs).await.assert_ok();
    app.get("/admin/users")
        .with_cookies_from(&theirs)
        .await
        .assert_forbidden();

    // Added with no role, a user has a password that is theirs and no way into the admin.
    app.post("/admin/users")
        .with_cookies_from(&session)
        .form(user_form("Yan", "yan@example.test", "another long one"))
        .await
        .assert_redirect_to("/admin/users");
    let yan = by_name("Yan").await?;
    assert!(yan.get_role_names().await?.is_empty());
    assert!(laravel::hash::check("another long one", yan.password.as_str()).await);
    app.post("/admin/login")
        .from("/admin/login")
        .form([("email", "yan@example.test"), ("password", "another long one")])
        .await
        .assert_guest();

    Ok(())
}

#[laravel::test(app = create)]
async fn a_user_that_cannot_be_added_goes_back_with_messages_and_without_the_password(
    app: Application,
) -> laravel::Result<()> {
    people().await?;
    let session = sign_in(&app, "ada@example.test").await;
    let attempts = [
        (user_form("", "zoe@example.test", "a long password"), "name"),
        (user_form("Zoe", "not-an-address", "a long password"), "email"),
        (user_form("Zoe", "zoe@example", "a long password"), "email"),
        (user_form("Zoe", "zoe@example.test\u{200B}", "a long password"), "email"),
        (user_form("Zoe", "zoe@example.test", ""), "password"),
        (user_form("Zoe", "zoe@example.test", "short"), "password"),
        (user_form("Zoe", "BOB@example.test", "a long password"), "email"),
        (user_form("Zoe\nZed", "zoe@example.test", "a long password"), "name"),
        (
            user_form("Zoe\u{202E}deZ", "zoe@example.test", "a long password"),
            "name",
        ),
        // Sent as plain text, a password could have been trimmed on the way: it isn't read.
        (
            with(
                user_form("Zoe", "zoe@example.test", "x"),
                "values[password]",
                "a long password",
            ),
            "password",
        ),
    ];

    for (form, field) in attempts {
        let refused = app
            .post("/admin/users")
            .with_cookies_from(&session)
            .form(form.clone())
            .await;
        refused.assert_redirect_to("/admin/users/new");
        refused.assert_session_missing("_old_input");
        let page = visit(&app, &refused, "/admin/users/new").await;
        assert_eq!(errors(&page), [field], "{form:?}");
        let page = page.to_string();
        assert!(!page.contains("a long password"), "the password never comes back");
        assert!(!page.contains(PASSWORD), "nor does the person's own");
    }
    assert_eq!(Account::query().count().await?, 4, "nobody was added");

    let taken = app
        .post("/admin/users")
        .with_cookies_from(&session)
        .form(user_form("Zoe", "bob@example.test", "a long password"))
        .await;
    let page = visit(&app, &taken, "/admin/users/new").await;
    assert_eq!(
        page["props"]["errors"]["email"],
        "A user with this email address already exists."
    );
    assert_eq!(Account::query().count().await?, 4, "nobody was added");

    // A body that isn't a form's goes back the same way, sent as the admin's own page sends one.
    let misshapen = app
        .post("/admin/users")
        .with_cookies_from(&session)
        .json(json!({ "values": "name=Zoe" }))
        .header("accept", "text/html, application/xhtml+xml")
        .header("x-requested-with", "XMLHttpRequest")
        .header("x-inertia", "true")
        .await;
    misshapen.assert_redirect_to("/admin/users/new");
    misshapen.assert_session_missing("_old_input");
    // A script that asks for JSON is told in JSON, and neither answer has the password in it.
    for (values, field) in [
        (json!("name=Zoe"), "_form"),
        (
            json!({ "name": "Zoe", "email": "bob@example.test", "role": "_none", "password": typed("a long password") }),
            "email",
        ),
    ] {
        let told = app
            .post("/admin/users")
            .with_cookies_from(&session)
            .json(json!({ "values": values }))
            .await;
        told.assert_status(422);
        assert!(told.json()["errors"][field].is_array(), "{}", told.text());
        assert!(!told.text().contains("a long password"), "{}", told.text());
        told.assert_session_missing("_old_input");
    }
    assert_eq!(Account::query().count().await?, 4, "nobody was added");

    Ok(())
}

#[laravel::test(app = create)]
async fn the_edit_screen_shows_a_user_without_the_password_and_saves_changes(app: Application) -> laravel::Result<()> {
    people().await?;
    let session = sign_in(&app, "ada@example.test").await;
    let bob = by_name("Bob").await?;
    let path = format!("/admin/users/{}/edit", bob.id);

    let shown = app
        .get(&path)
        .header("x-inertia", "true")
        .header("x-inertia-version", admin_version(&app).await)
        .with_cookies_from(&session)
        .await;
    shown.assert_ok();
    let page = shown.json();
    assert_eq!(page["component"], "Edit");
    assert_eq!(page["props"]["id"], bob.id.to_string());
    assert_eq!(
        page["props"]["values"],
        json!({
            "name": "Bob",
            "email": "bob@example.test",
            "password": "",
            "role": "_none",
        })
    );
    // The stored password stays where none is typed, and the form says so.
    let password = &page["props"]["fields"][2];
    assert_eq!(password["required"], false);
    assert_eq!(
        password["help"],
        "At least 8 characters. Leave it empty to keep the current password."
    );
    assert!(
        !shown.text().contains(bob.password.as_str()),
        "the stored hash stays on the server"
    );

    // An empty password keeps the one the user has.
    let saved = app
        .put(&path)
        .with_cookies_from(&session)
        .form(user_form("Robert", "Robert@example.test", ""))
        .await;
    saved.assert_redirect_to(&path);
    let after = visit(&app, &saved, &path).await;
    assert_eq!(
        after["props"]["admin"]["notice"],
        serde_json::json!({ "kind": "success", "message": "User updated." })
    );
    assert_eq!(after["props"]["values"]["name"], "Robert");
    let robert = by_name("Robert").await?;
    assert_eq!(robert.email, "robert@example.test");
    assert_eq!(
        robert.password.as_str(),
        bob.password.as_str(),
        "the password was left alone"
    );

    // Another user's address is refused, and nothing is saved.
    let taken = app
        .put(&path)
        .with_cookies_from(&session)
        .form(user_form("Robert", "eve@example.test", ""))
        .await;
    taken.assert_redirect_to(&path);
    taken.assert_session_missing("_old_input");
    let page = visit(&app, &taken, &path).await;
    assert_eq!(
        page["props"]["errors"]["email"],
        "A user with this email address already exists."
    );
    assert_eq!(by_name("Robert").await?.email, "robert@example.test");

    Ok(())
}

#[laravel::test(app = create)]
async fn a_new_password_replaces_the_old_one_and_ends_the_users_sessions(app: Application) -> laravel::Result<()> {
    people().await?;
    let session = sign_in(&app, "ada@example.test").await;
    let dan = by_name("Dan").await?;
    let before = dan.password.as_str().to_owned();
    let dans = sign_in(&app, "dan@example.test").await;
    app.get("/admin").with_cookies_from(&dans).await.assert_ok();

    let path = format!("/admin/users/{}/edit", dan.id);
    app.put(&path)
        .with_cookies_from(&session)
        .form(with(
            user_form("Dan", "dan@example.test", "a brand new password"),
            "values[role]",
            ADMINISTRATOR,
        ))
        .await
        .assert_redirect_to(&path);
    assert_ne!(by_name("Dan").await?.password.as_str(), before);

    app.get("/admin")
        .with_cookies_from(&dans)
        .await
        .assert_redirect_to("/admin/login");
    app.post("/admin/login")
        .from("/admin/login")
        .form([("email", "dan@example.test"), ("password", PASSWORD)])
        .await
        .assert_guest();
    app.post("/admin/login")
        .form([("email", "dan@example.test"), ("password", "a brand new password")])
        .await
        .assert_authenticated_as(&dan);

    Ok(())
}

#[laravel::test(app = create)]
async fn a_user_that_does_not_exist_cannot_be_edited(app: Application) -> laravel::Result<()> {
    people().await?;
    let session = sign_in(&app, "ada@example.test").await;
    let too_long = "9".repeat(192);
    // A user who is there, whose key the spellings below are other spellings of.
    let real = Account::query()
        .filter(Account::email.ne("ada@example.test"))
        .order_by(Account::id)
        .first()
        .await?
        .expect("people() makes more than one account")
        .id;
    let respelled = [
        format!("%20{real}"),
        format!("{real}%20"),
        format!("+{real}"),
        format!("0{real}"),
        format!("{real}.0"),
        format!("0x{real}"),
        format!("{real}%0a"),
    ];

    // An id is the key's own spelling. Another spelling of a user who exists names nobody.
    for id in [
        "999999999",
        "abc",
        "1.5",
        "1e0",
        "-1",
        "1%20or%201=1",
        too_long.as_str(),
    ]
    .into_iter()
    .chain(respelled.iter().map(String::as_str))
    {
        let path = format!("/admin/users/{id}/edit");
        app.get(&path).with_cookies_from(&session).await.assert_not_found();
        app.put(&path)
            .with_cookies_from(&session)
            .form(user_form("Mallory", "mallory@example.test", ""))
            .await
            .assert_not_found();
    }
    assert_eq!(Account::query().filter(Account::name.eq("Mallory")).count().await?, 0);
    app.get(format!("/admin/users/{real}/edit"))
        .with_cookies_from(&session)
        .await
        .assert_ok();

    Ok(())
}

/// A bulk action names its users by their keys' own spellings too. The users below are other
/// people's, so nothing but the reading of the key stands between each spelling and the delete:
/// the rule about one's own account plays no part.
///
/// White space is another matter, and is no spelling of a key at all: the framework takes it
/// off the ends of every value of a request before the admin reads one, so ` 7` arrives as `7`.
/// The last lines hold that as it is.
#[laravel::test(app = create)]
async fn only_a_keys_own_spelling_names_a_user_in_a_bulk_action(app: Application) -> laravel::Result<()> {
    people().await?;
    let session = sign_in(&app, "ada@example.test").await;
    let (eve, bob) = (by_name("Eve").await?.id, by_name("Bob").await?.id);
    let before = Account::query().count().await?;

    for spelled in [
        format!("0{eve}"),
        format!("+{eve}"),
        format!("{eve}.0"),
        format!("0x{eve}"),
        format!("{eve}e0"),
        format!("\u{ff10}{eve}"),
    ] {
        let form = app
            .post("/admin/users/bulk")
            .with_cookies_from(&session)
            .form([("action", "delete"), ("ids[]", spelled.as_str())])
            .await;
        form.assert_redirect_to("/admin/users");
        let json = app
            .post("/admin/users/bulk")
            .with_cookies_from(&session)
            .json(json!({"action": "delete", "ids": [spelled]}))
            .await;
        json.assert_redirect_to("/admin/users");
        assert_eq!(Account::query().count().await?, before, "{spelled}");
    }

    // The control, and what is true of white space: the key's own spelling deletes, with or
    // without spaces round it.
    for (spelled, gone) in [(format!(" {eve}\t"), eve), (bob.to_string(), bob)] {
        app.post("/admin/users/bulk")
            .with_cookies_from(&session)
            .json(json!({"action": "delete", "ids": [spelled]}))
            .await
            .assert_redirect_to("/admin/users");
        assert_eq!(
            Account::query().filter(Account::id.eq(gone)).count().await?,
            0,
            "{spelled:?}"
        );
    }
    assert_eq!(Account::query().count().await?, before - 2);

    Ok(())
}

#[laravel::test(app = create)]
async fn deleting_users_keeps_the_one_doing_it(app: Application) -> laravel::Result<()> {
    people().await?;
    let session = sign_in(&app, "ada@example.test").await;
    let (ada, eve, bob) = (by_name("Ada").await?, by_name("Eve").await?, by_name("Bob").await?);
    let delete = |ids: Vec<i64>| {
        let mut form = vec![("action", "delete".to_owned())];
        form.extend(ids.into_iter().map(|id| ("ids[]", id.to_string())));
        app.post("/admin/users/bulk").with_cookies_from(&session).form(form)
    };

    let own = delete(vec![ada.id]).await;
    let page = visit(&app, &own, "/admin/users").await;
    assert_eq!(
        page["props"]["admin"]["notice"],
        serde_json::json!({ "kind": "error", "message": "You can't delete your own account." })
    );
    assert_eq!(page["props"]["shown"]["total"], 4);

    let done = delete(vec![eve.id, ada.id, bob.id, 999]).await;
    let page = visit(&app, &done, "/admin/users").await;
    assert_eq!(
        page["props"]["admin"]["notice"]["message"],
        "2 users deleted. Your own account was kept."
    );
    assert_eq!(column(&page, "name"), ["Ada", "Dan"]);

    Ok(())
}

#[laravel::test(app = create)]
async fn adding_and_editing_users_is_only_for_those_who_may_enter_and_only_from_the_admin(
    app: Application,
) -> laravel::Result<()> {
    people().await?;
    let bob = by_name("Bob").await?;
    let edit = format!("/admin/users/{}/edit", bob.id);
    let form = user_form("Mallory", "mallory@example.test", "a long password");
    by_name("Eve").await?.assign_role(SUBSCRIBER).await?;
    let reader = sign_in(&app, "eve@example.test").await;

    app.get("/admin/users/new").await.assert_redirect_to("/admin/login");
    app.get(&edit).await.assert_redirect_to("/admin/login");
    app.post("/admin/users")
        .form(form.clone())
        .await
        .assert_redirect_to("/admin/login");
    app.put(&edit)
        .form(form.clone())
        .await
        .assert_redirect_to("/admin/login");

    app.get("/admin/users/new")
        .with_cookies_from(&reader)
        .await
        .assert_forbidden();
    let refused = app.get(&edit).with_cookies_from(&reader).await;
    refused.assert_forbidden();
    assert!(!refused.text().contains("bob@example.test"));
    app.post("/admin/users")
        .with_cookies_from(&reader)
        .form(form.clone())
        .await
        .assert_forbidden();
    app.put(&edit)
        .with_cookies_from(&reader)
        .form(form.clone())
        .await
        .assert_forbidden();

    let session = sign_in(&app, "ada@example.test").await;
    app.post("/admin/users")
        .with_cookies_from(&session)
        .header("sec-fetch-site", "cross-site")
        .form(form.clone())
        .await
        .assert_forbidden();
    app.put(&edit)
        .with_cookies_from(&session)
        .header("sec-fetch-site", "cross-site")
        .form(form)
        .await
        .assert_forbidden();

    assert_eq!(Account::query().count().await?, 4);
    assert_eq!(by_name("Bob").await?.email, "bob@example.test");

    Ok(())
}

/// Sends `form` to a user's edit screen and returns the messages it came back with, by field.
async fn tried(app: &Application, session: &TestResponse, path: &str, form: Vec<(&'static str, String)>) -> Value {
    let sent = app.put(path).with_cookies_from(session).form(form).await;
    sent.assert_redirect_to(path);

    visit(app, &sent, path).await["props"]["errors"].clone()
}

#[laravel::test(app = create)]
async fn a_password_is_eight_characters_to_seventy_two_bytes_and_kept_as_typed(
    app: Application,
) -> laravel::Result<()> {
    people().await?;
    let session = sign_in(&app, "ada@example.test").await;
    let add = async |name: &str, password: &str| {
        let form = with(
            user_form(name, &format!("{}@example.test", name.to_lowercase()), password),
            "values[role]",
            SUBSCRIBER,
        );
        app.post("/admin/users").with_cookies_from(&session).form(form).await
    };
    let signs_in = async |name: &str, password: &str| {
        let tried = app
            .post("/admin/login")
            .from("/admin/login")
            .form([
                ("email", format!("{}@example.test", name.to_lowercase())),
                ("password", password.to_owned()),
            ])
            .await;
        tried
            .headers()
            .get("location")
            .map(|to| to.to_str().unwrap().to_owned())
            == Some("/admin".to_owned())
    };

    // Too short, and too long for the hash to read whole. Each goes back to the form with a
    // message beside the field, and nobody is added.
    let letters = "é".repeat(40);
    let refused = [
        ("1234567", "Password must be at least 8 characters."),
        (
            &"a".repeat(73),
            "Password can be at most 72 bytes, which is fewer characters when they aren't plain letters.",
        ),
        (
            &"a".repeat(255),
            "Password can be at most 72 bytes, which is fewer characters when they aren't plain letters.",
        ),
        // Forty letters, eighty bytes.
        (
            letters.as_str(),
            "Password can be at most 72 bytes, which is fewer characters when they aren't plain letters.",
        ),
    ];
    for (password, message) in refused {
        let tried = add("Zoe", password).await;
        tried.assert_redirect_to("/admin/users/new");
        let page = visit(&app, &tried, "/admin/users/new").await;
        assert_eq!(page["props"]["errors"], json!({ "password": message }), "{password}");
    }
    assert_eq!(Account::query().count().await?, 4);

    // The same on the edit screen.
    let bob = by_name("Bob").await?;
    let path = format!("/admin/users/{}/edit", bob.id);
    let long = tried(
        &app,
        &session,
        &path,
        user_form("Bob", "bob@example.test", &"a".repeat(73)),
    )
    .await;
    assert_eq!(errors_of(&long), ["password"]);
    assert_eq!(by_name("Bob").await?.password.as_str(), bob.password.as_str());

    // Eight characters, and exactly seventy-two bytes in plain letters or in others.
    let longest = "a".repeat(72);
    let accented = "é".repeat(36);
    for (name, password) in [
        ("Min", "12345678"),
        ("Max", longest.as_str()),
        ("Acc", accented.as_str()),
    ] {
        add(name, password).await.assert_redirect_to("/admin/users");
        assert!(signs_in(name, password).await, "{name}");
    }

    // Spaces at either end are part of the password: it is stored and asked for as typed.
    add("Spa", "  spaced-pass-1  ").await.assert_redirect_to("/admin/users");
    assert!(signs_in("Spa", "  spaced-pass-1  ").await);
    assert!(!signs_in("Spa", "spaced-pass-1").await);

    // Spaces alone are no password: sign-in would read the field as left empty.
    let blank = add("Blank", "        ").await;
    blank.assert_redirect_to("/admin/users/new");
    let page = visit(&app, &blank, "/admin/users/new").await;
    assert_eq!(
        page["props"]["errors"],
        json!({ "password": "A password can't be spaces alone." })
    );

    Ok(())
}

fn errors_of(errors: &Value) -> Vec<&str> {
    errors
        .as_object()
        .map(|errors| errors.keys().map(String::as_str).collect())
        .unwrap_or_default()
}

async fn direct_grants(account: &Account) -> laravel::Result<Vec<String>> {
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;
    let held = registrar.for_model(account)?.get_direct_permissions().await?;
    let mut names: Vec<String> = held.iter().map(|permission| permission.name.clone()).collect();
    names.sort_unstable();

    Ok(names)
}

#[laravel::test(app = create)]
async fn a_new_user_holds_the_role_chosen_and_nothing_left_under_their_key(app: Application) -> laravel::Result<()> {
    people().await?;
    let session = sign_in(&app, "ada@example.test").await;
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;
    let ada = by_name("Ada").await?;
    let model_type = registrar.for_model(&ada)?.subject().model_type.clone();
    let administrator = registrar.find_role(ADMINISTRATOR, "web", None).await?;
    let manage_roles = registrar.find_permission("manage_roles", "web").await?;
    // The same in another guard, which the admin doesn't use and the application may.
    let api_administrator = registrar.find_or_create_role(ADMINISTRATOR, "api", None).await?;
    let api_rule_all = registrar.find_or_create_permission("rule_all", "api").await?;
    let left_under = async |key: i64| {
        let roles = db::table("model_has_roles")
            .filter(db::col("model_id").eq(key))
            .count()
            .await?;
        let grants = db::table("model_has_permissions")
            .filter(db::col("model_id").eq(key))
            .count()
            .await?;
        laravel::Result::<_>::Ok((roles, grants))
    };

    // Rows a user left behind: deleted by a query, which tells Spatie nothing. Whoever gets
    // the key next must not get the role and the grant with it, in any guard.
    for (name, role, holds) in [("Zoe", EDITOR, vec![EDITOR]), ("Yan", "_none", vec![])] {
        let next = Account::query().order_by(Account::id.desc()).first().await?.unwrap().id + 1;
        for role in [administrator.id, api_administrator.id] {
            db::table("model_has_roles")
                .insert(db::values! { role_id: role, model_type: model_type.clone(), model_id: next })
                .await?;
        }
        for permission in [manage_roles.id, api_rule_all.id] {
            db::table("model_has_permissions")
                .insert(db::values! { permission_id: permission, model_type: model_type.clone(), model_id: next })
                .await?;
        }
        assert_eq!(left_under(next).await?, (2, 2));

        let form = with(
            user_form(
                name,
                &format!("{}@example.test", name.to_lowercase()),
                "a long password",
            ),
            "values[role]",
            role,
        );
        app.post("/admin/users")
            .with_cookies_from(&session)
            .form(form)
            .await
            .assert_redirect_to("/admin/users");

        let added = by_name(name).await?;
        assert_eq!(added.id, next, "{name} got the key the rows were left under");
        assert_eq!(added.get_role_names().await?, holds, "{name}");
        assert!(direct_grants(&added).await?.is_empty(), "{name}");
        assert_eq!(
            left_under(next).await?,
            (holds.len() as u64, 0),
            "{name} holds the role chosen and nothing else, in any guard"
        );
    }

    Ok(())
}

/// Roles are Spatie's, and an application may give a user more than one: the form shows the
/// first. A save that leaves the role as the form showed it changes no role; a save that chooses
/// another leaves the user with that one.
#[laravel::test(app = create)]
async fn a_save_that_leaves_the_role_alone_takes_no_role_away(app: Application) -> laravel::Result<()> {
    people().await?;
    let session = sign_in(&app, "ada@example.test").await;
    let eve = by_name("Eve").await?;
    eve.assign_role(EDITOR).await?;
    eve.assign_role(SUBSCRIBER).await?;
    let mut held = eve.get_role_names().await?;
    held.sort();
    assert_eq!(held, [EDITOR, SUBSCRIBER]);

    let path = format!("/admin/users/{}/edit", eve.id);
    let page = visit(&app, &session, &path).await;
    let shown = page["props"]["values"]["role"].as_str().expect("a role").to_owned();
    assert!([EDITOR, SUBSCRIBER].contains(&shown.as_str()), "{shown}");
    // The box shows one role: the form says the other, and what a save does with it.
    let other_label = if shown == EDITOR { "Subscriber" } else { "Editor" };
    let role = |page: &serde_json::Value| {
        page["props"]["fields"]
            .as_array()
            .and_then(|fields| fields.iter().find(|field| field["key"] == "role"))
            .cloned()
            .expect("the role field")
    };
    assert_eq!(
        role(&page)["help"],
        format!(
            "This user also holds: {other_label}. Left as it is, a save changes none of their roles. Another role \
             chosen here is the one role the user is left with."
        )
    );
    // A user with one role is told nothing more than before.
    let bob = by_name("Bob").await?;
    let bobs = visit(&app, &session, &format!("/admin/users/{}/edit", bob.id)).await;
    assert!(role(&bobs)["help"].is_null(), "{}", role(&bobs));
    app.put(&path)
        .with_cookies_from(&session)
        .form(with(
            user_form("Eve Again", "eve@example.test", ""),
            "values[role]",
            &shown,
        ))
        .await
        .assert_redirect_to(&path);
    let eve = by_name("Eve Again").await?;
    let mut held = eve.get_role_names().await?;
    held.sort();
    assert_eq!(held, [EDITOR, SUBSCRIBER], "nothing was asked of the role");

    // Another role chosen is the one role the user is left with.
    let other = if shown == EDITOR { SUBSCRIBER } else { EDITOR };
    app.put(&path)
        .with_cookies_from(&session)
        .form(with(
            user_form("Eve Again", "eve@example.test", ""),
            "values[role]",
            other,
        ))
        .await
        .assert_redirect_to(&path);
    assert_eq!(eve.get_role_names().await?, [other]);

    Ok(())
}

#[laravel::test(app = create)]
async fn what_a_user_holds_directly_is_shown_and_can_be_taken_away(app: Application) -> laravel::Result<()> {
    people().await?;
    let session = sign_in(&app, "ada@example.test").await;
    let (ada, eve, bob) = (by_name("Ada").await?, by_name("Eve").await?, by_name("Bob").await?);
    eve.assign_role(EDITOR).await?;
    eve.give_permission_to("list_users").await?;
    eve.give_permission_to("edit_users").await?;
    bob.give_permission_to("list_packages").await?;

    // The list says it, where it would otherwise show on no screen.
    let list = visit(&app, &session, "/admin/users").await;
    assert_eq!(
        column(&list, "role"),
        [
            "Administrator",
            "Editor, +2 capabilities given directly",
            "+1 capability given directly",
            "Administrator"
        ]
    );

    // The edit screen names them, in a field that is shown and never read.
    let path = format!("/admin/users/{}/edit", eve.id);
    let edit = visit(&app, &session, &path).await;
    assert_eq!(edit["props"]["values"]["direct_grants"], "edit_users, list_users");
    let fields = edit["props"]["fields"].as_array().unwrap();
    let field = |key: &str| fields.iter().find(|field| field["key"] == key);
    assert_eq!(field("direct_grants").unwrap()["disabled"], true);
    assert_eq!(field("remove_direct_grants").unwrap()["type"], "checkbox");

    // A role change alone leaves them in place.
    let mut form = with(user_form("Eve", "eve@example.test", ""), "values[role]", SUBSCRIBER);
    form.push(("values[direct_grants]", "manage_roles".to_owned()));
    assert_eq!(tried(&app, &session, &path, form).await, json!({}));
    let eve = by_name("Eve").await?;
    assert_eq!(eve.get_role_names().await?, [SUBSCRIBER]);
    assert_eq!(direct_grants(&eve).await?, ["edit_users", "list_users"]);
    let list = visit(&app, &session, "/admin/users").await;
    assert_eq!(column(&list, "role")[1], "Subscriber, +2 capabilities given directly");

    // The tick box takes them away, through Spatie, and leaves the role.
    let form = with(
        with(user_form("Eve", "eve@example.test", ""), "values[role]", SUBSCRIBER),
        "values[remove_direct_grants]",
        "1",
    );
    assert_eq!(tried(&app, &session, &path, form).await, json!({}));
    let eve = by_name("Eve").await?;
    assert!(direct_grants(&eve).await?.is_empty());
    assert_eq!(eve.get_role_names().await?, [SUBSCRIBER]);
    // There is nothing left to say, and nothing to take away.
    let edit = visit(&app, &session, &path).await;
    for key in ["direct_grants", "remove_direct_grants"] {
        assert_eq!(edit["props"]["values"][key], Value::Null, "{key}");
        assert!(
            edit["props"]["fields"]
                .as_array()
                .unwrap()
                .iter()
                .all(|field| field["key"] != key),
            "{key}"
        );
    }
    assert_eq!(
        direct_grants(&by_name("Bob").await?).await?,
        ["list_packages"],
        "only hers"
    );

    // Nobody takes their own away: their own screen has no such box, and one sent anyway is
    // dropped with every other field the form doesn't have.
    ada.give_permission_to("list_packages").await?;
    let own = format!("/admin/users/{}/edit", ada.id);
    let edit = visit(&app, &session, &own).await;
    let keys: Vec<&str> = edit["props"]["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|field| field["key"].as_str().unwrap())
        .collect();
    assert_eq!(keys, ["name", "email", "password", "direct_grants"]);
    let form = with(
        user_form("Ada", "ada@example.test", ""),
        "values[remove_direct_grants]",
        "1",
    );
    assert_eq!(tried(&app, &session, &own, form).await, json!({}));
    assert_eq!(direct_grants(&by_name("Ada").await?).await?, ["list_packages"]);

    Ok(())
}

/// The sign-in form says to nobody why it doesn't let them in. So whoever leaves somebody without a way in is told.
#[laravel::test(app = create)]
async fn who_cannot_sign_in_after_a_save_is_said_to_whoever_saved(app: Application) -> laravel::Result<()> {
    people().await?;
    role_with("reader", &["list_users"]).await?;
    let session = sign_in(&app, "ada@example.test").await;
    let said = async |answered: &TestResponse, path: &str| {
        visit(&app, answered, path).await["props"]["admin"]["notice"]["message"].clone()
    };
    for (name, role, words) in [
        (
            "Nora",
            "_none",
            "User added. Without a role they can't sign in to the admin.",
        ),
        (
            "Rita",
            "reader",
            "User added. Their role doesn't let them in to the admin.",
        ),
        ("Sam", SUBSCRIBER, "User added."),
        ("Al", ADMINISTRATOR, "User added."),
    ] {
        let form = with(
            user_form(name, &format!("{name}@example.test"), "a long password"),
            "values[role]",
            role,
        );
        let added = app.post("/admin/users").with_cookies_from(&session).form(form).await;
        added.assert_redirect_to("/admin/users");
        assert_eq!(said(&added, "/admin/users").await, words, "{name}");
        // It is what the sign-in form does.
        let entered = app
            .post("/admin/login")
            .form([
                ("email", format!("{}@example.test", name.to_lowercase())),
                ("password", "a long password".to_owned()),
            ])
            .await;
        let next = if words == "User added." {
            "/admin"
        } else {
            "/admin/login"
        };
        entered.assert_redirect_to(next);
    }

    // Of a save it is said where that save did it.
    let sam = by_name("Sam").await?;
    let path = format!("/admin/users/{}/edit", sam.id);
    let mut told = Vec::new();
    for role in ["reader", "reader", "_none", SUBSCRIBER] {
        let form = with(user_form("Sam", "sam@example.test", ""), "values[role]", role);
        let saved = app.put(&path).with_cookies_from(&session).form(form).await;
        saved.assert_redirect_to(&path);
        told.push(said(&saved, &path).await);
    }
    assert_eq!(
        told,
        [
            "User updated. Their role doesn't let them in to the admin.",
            "User updated.",
            "User updated. Without a role they can't sign in to the admin.",
            "User updated.",
        ]
    );
    // Somebody whom the application lets in by themselves is let in without a role.
    sam.give_permission_to("access_admin").await?;
    let form = with(user_form("Sam", "sam@example.test", ""), "values[role]", "_none");
    let saved = app.put(&path).with_cookies_from(&session).form(form).await;
    saved.assert_redirect_to(&path);
    assert_eq!(said(&saved, &path).await, "User updated.");

    Ok(())
}

/// The application may store an address the Users screen wouldn't: with capitals, or in another
/// script. Left as it is, it stays as it is. Changed, it is held to what the screen stores.
#[laravel::test(app = create)]
async fn an_address_the_application_stored_is_kept_until_it_is_changed(app: Application) -> laravel::Result<()> {
    people().await?;
    let session = sign_in(&app, "ada@example.test").await;
    let plain = "Enter an email address in plain letters and digits, such as name@example.com.";

    for stored in ["Zoë@Example.test", "CAPS@Example.test"] {
        let mut bob = by_name("Bob").await?;
        update!(bob { email: stored }).await?;
        let path = format!("/admin/users/{}/edit", bob.id);
        let shown = visit(&app, &session, &path).await;
        assert_eq!(shown["props"]["values"]["email"], stored);

        // The form as it was shown, with another name and role.
        let form = with(user_form("Robert", stored, ""), "values[role]", EDITOR);
        assert_eq!(tried(&app, &session, &path, form).await, json!({}), "{stored}");
        let saved = by_name("Robert").await?;
        assert_eq!(saved.email, stored);
        assert_eq!(saved.get_role_names().await?, [EDITOR]);

        // Another address that isn't plain is not taken in its place.
        let form = user_form("Robert", "Zoé@Example.test", "");
        assert_eq!(
            tried(&app, &session, &path, form).await,
            json!({ "email": plain }),
            "{stored}"
        );
        assert_eq!(by_name("Robert").await?.email, stored);
        // A plain one is, in lowercase.
        let form = user_form("Bob", "Bob@Example.test", "");
        assert_eq!(tried(&app, &session, &path, form).await, json!({}), "{stored}");
        assert_eq!(by_name("Bob").await?.email, "bob@example.test");
    }

    // A new user's address is held to the same.
    let added = app
        .post("/admin/users")
        .with_cookies_from(&session)
        .form(user_form("Zoë", "zoë@example.test", "a long password"))
        .await;
    added.assert_redirect_to("/admin/users/new");
    let page = visit(&app, &added, "/admin/users/new").await;
    assert_eq!(page["props"]["errors"], json!({ "email": plain }));

    Ok(())
}

#[laravel::test(app = create)]
async fn a_page_far_past_the_end_is_the_last_page_and_never_an_error(app: Application) -> laravel::Result<()> {
    people().await?;
    let session = sign_in(&app, "ada@example.test").await;

    for far in [
        "922337203685477581",
        "9223372036854775807",
        "9223372036854775808",
        "18446744073709551615",
        "4294967296",
    ] {
        app.get(format!("/admin/users?paged={far}"))
            .with_cookies_from(&session)
            .await
            .assert_redirect_to("/admin/users");
    }
    // A number no page could have is no number at all: the first page.
    let page = visit(&app, &session, "/admin/users?paged=99999999999999999999999").await;
    assert_eq!(page["props"]["shown"]["page"], 1);

    Ok(())
}

#[laravel::test(app = create)]
async fn another_spelling_of_ones_own_key_is_not_a_way_around_ones_own_account(
    app: Application,
) -> laravel::Result<()> {
    people().await?;
    let session = sign_in(&app, "ada@example.test").await;
    // A database server counts on from one test to the next: hers is any number.
    let ada = by_name("Ada").await?;
    let id = ada.id;

    // The role field is kept from a person's own screen. A spelling that the screen wouldn't
    // know for their own names nobody at all.
    for spelled in [
        format!("%20{id}"),
        format!("+{id}"),
        format!("0{id}"),
        format!("{id}%20"),
        format!("{id}%0a"),
        format!("{id}.0"),
    ] {
        let path = format!("/admin/users/{spelled}/edit");
        app.get(&path).with_cookies_from(&session).await.assert_not_found();
        app.put(&path)
            .with_cookies_from(&session)
            .form(with(
                user_form("Ada", "ada@example.test", ""),
                "values[role]",
                SUBSCRIBER,
            ))
            .await
            .assert_not_found();
    }
    assert_eq!(by_name("Ada").await?.get_role_names().await?, [ADMINISTRATOR]);

    // Nor does it delete them.
    let deleted = app
        .post("/admin/users/bulk")
        .with_cookies_from(&session)
        .form([
            ("action", "delete".to_owned()),
            ("ids[]", format!(" {id}")),
            ("ids[]", format!("+{id}")),
            ("ids[]", format!("0{id}")),
            ("ids[]", format!("{id}.0")),
        ])
        .await;
    deleted.assert_redirect_to("/admin/users");
    let page = visit(&app, &deleted, "/admin/users").await;
    assert_eq!(page["props"]["admin"]["notice"]["kind"], "error");
    assert_eq!(Account::query().count().await?, 4);

    Ok(())
}

#[laravel::test(app = create)]
async fn someone_who_stopped_being_a_manager_changes_nothing_with_the_session_they_have(
    app: Application,
) -> laravel::Result<()> {
    people().await?;
    let dans = sign_in(&app, "dan@example.test").await;
    let (bob, dan) = (by_name("Bob").await?, by_name("Dan").await?);
    app.get("/admin/users/new").with_cookies_from(&dans).await.assert_ok();

    // Taken away in Spatie, as another administrator or the application would.
    dan.sync_roles([EDITOR]).await?;
    dan.give_permission_to("list_users").await?;
    dan.give_permission_to("create_users").await?;
    dan.give_permission_to("edit_users").await?;
    dan.give_permission_to("delete_users").await?;
    dan.give_permission_to("promote_users").await?;
    dan.give_permission_to("manage_roles").await?;

    let edit = format!("/admin/users/{}/edit", bob.id);
    app.get("/admin/users").with_cookies_from(&dans).await.assert_ok();
    app.get("/admin/users/new")
        .with_cookies_from(&dans)
        .await
        .assert_forbidden();
    app.get(&edit).with_cookies_from(&dans).await.assert_forbidden();
    app.post("/admin/users")
        .with_cookies_from(&dans)
        .form(user_form("Mal", "mal@example.test", "a long password"))
        .await
        .assert_forbidden();
    app.put(&edit)
        .with_cookies_from(&dans)
        .form(with(
            user_form("Owned", "owned@evil.test", "a password of mine"),
            "values[role]",
            ADMINISTRATOR,
        ))
        .await
        .assert_forbidden();
    app.post("/admin/users/bulk")
        .with_cookies_from(&dans)
        .form([("action", "delete".to_owned()), ("ids[]", bob.id.to_string())])
        .await
        .assert_forbidden();

    assert_eq!(Account::query().count().await?, 4);
    let after = by_name("Bob").await?;
    assert_eq!(
        (after.email.as_str(), after.password.as_str()),
        ("bob@example.test", bob.password.as_str())
    );
    assert!(after.get_role_names().await?.is_empty());

    Ok(())
}

/// Set while a request is under way that should lose its standing before it writes.
static ARMED: AtomicBool = AtomicBool::new(false);
/// Whether the first account has lost what the callback gave it.
static REVOKED: AtomicBool = AtomicBool::new(false);

/// The id of the account the callback passes, filled in by the test once the account is there.
static ROOT: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

/// A user type whose list of users, once armed, takes the first account's standing away the
/// moment it is asked for. A change asks for it only when it reads the person again, behind its
/// lock, so this is "demoted by someone else while the request was on its way".
#[model(table = "accounts")]
#[derive(Authenticatable)]
struct Shifty {
    id: i64,
    name: String,
    email: String,
    #[serde(skip)]
    password: PasswordHash,
    #[serde(skip)]
    remember_token: Option<RememberToken>,
    staff: bool,
}

impl AdminUser for Shifty {
    fn admin_name(&self) -> String {
        self.name.clone()
    }

    fn admin_email(&self) -> String {
        self.email.clone()
    }

    async fn admin_create(new: NewUser) -> laravel::Result<Self> {
        create!(Shifty {
            name: new.name,
            email: new.email,
            password: new.password,
            staff: false,
        })
        .await
    }

    async fn admin_update(mut self, changes: UserChanges) -> laravel::Result<()> {
        update!(self {
            name: changes.name,
            email: changes.email
        })
        .await?;
        if let Some(password) = changes.password {
            update!(self { password: password }).await?;
        }

        Ok(())
    }

    async fn admin_delete(self) -> laravel::Result<()> {
        self.delete().await
    }

    fn admin_users() -> Builder<Self> {
        if ARMED.load(Ordering::SeqCst) {
            REVOKED.store(true, Ordering::SeqCst);
        }

        Self::query()
    }
}

/// A host whose first account passes every check through Spatie's `before` callback, until
/// [`REVOKED`] says it no longer does.
fn with_standing_that_goes() -> Application {
    base()
        .with_auth(|auth, _| {
            auth.session::<model::Users<Shifty>>();
        })
        .with_providers(|providers| {
            providers.add(otwdesign_admin::service_provider::<Shifty>());
        })
        .with_services(|app| {
            app.singleton(|app| async move {
                let config = app.config().section::<PermissionConfig>().clone();

                Ok(PermissionRegistrar::new(config)?.before(|subject| async move {
                    let root = ROOT.lock().unwrap().clone();
                    let passes = subject.id == root && !REVOKED.load(Ordering::SeqCst);

                    Ok(passes.then_some(true))
                }))
            });
        })
        .create()
}

#[laravel::test(app = with_standing_that_goes)]
async fn a_change_asks_again_who_is_making_it_once_it_holds_the_lock(app: Application) -> laravel::Result<()> {
    *ROOT.lock().unwrap() = account("Root", false).await?.id.to_string();
    let bob = account("Bob", false).await?;
    role_with("temp", &["access_admin"]).await?;
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;
    let temp = registrar.find_role("temp", "web", None).await?.id;
    let session = sign_in(&app, "root@example.test").await;
    let edit = format!("/admin/users/{}/edit", bob.id);
    let role = format!("/admin/roles/{temp}/edit");

    // With nothing changing under it, each of these goes through: the first account manages.
    app.put(&edit)
        .with_cookies_from(&session)
        .form(user_form("Bobby", "bob@example.test", ""))
        .await
        .assert_redirect_to(&edit);
    app.put(&role)
        .with_cookies_from(&session)
        .form([
            ("values[name]", "temp"),
            ("values[can_access_admin]", "1"),
            ("values[can_list_users]", "1"),
        ])
        .await
        .assert_redirect_to(&role);
    assert_eq!(by_name("Bobby").await?.id, bob.id);
    assert_eq!(held_by_role("temp").await?, ["access_admin", "list_users"]);

    // Now the account loses its standing after the request has read it and before the change
    // is made. What the request read says yes; the change reads again, and is refused.
    let late = async |sent: laravel::testing::TestRequest| {
        REVOKED.store(false, Ordering::SeqCst);
        ARMED.store(true, Ordering::SeqCst);
        let answered = sent.with_cookies_from(&session).await;
        ARMED.store(false, Ordering::SeqCst);
        let fired = REVOKED.swap(false, Ordering::SeqCst);
        assert!(fired, "the standing went while the request was under way");
        answered.assert_forbidden();
    };
    late(
        app.post("/admin/users")
            .form(user_form("Mal", "mal@example.test", "a long password")),
    )
    .await;
    late(app.put(&edit).form(with(
        user_form("Owned", "owned@evil.test", "a password of mine"),
        "values[role]",
        ADMINISTRATOR,
    )))
    .await;
    late(
        app.post("/admin/users/bulk")
            .form([("action", "delete".to_owned()), ("ids[]", bob.id.to_string())]),
    )
    .await;
    late(
        app.post("/admin/roles")
            .form([("values[name]", "made-late"), ("values[can_access_admin]", "1")]),
    )
    .await;
    late(app.put(&role).form([("values[name]", "renamed-late")])).await;
    late(
        app.post("/admin/roles/bulk")
            .form([("action", "delete".to_owned()), ("ids[]", temp.to_string())]),
    )
    .await;

    // Nothing was written by any of them.
    assert_eq!(Account::query().count().await?, 2);
    let after = by_name("Bobby").await?;
    assert_eq!(
        (after.email.as_str(), after.password.as_str()),
        ("bob@example.test", bob.password.as_str())
    );
    let after = Shifty::query().filter(Shifty::id.eq(bob.id)).first().await?.unwrap();
    assert!(after.get_role_names().await?.is_empty());
    assert_eq!(held_by_role("temp").await?, ["access_admin", "list_users"]);
    assert!(registrar.find_role("made-late", "web", None).await.is_err());
    assert!(registrar.find_role("renamed-late", "web", None).await.is_err());

    Ok(())
}

/// A user type that says only what it must: no search, no sorting, and a narrower list.
#[model(table = "accounts")]
#[derive(Authenticatable)]
struct Member {
    id: i64,
    name: String,
    email: String,
    #[serde(skip)]
    password: PasswordHash,
    #[serde(skip)]
    remember_token: Option<RememberToken>,
    staff: bool,
}

impl AdminUser for Member {
    fn admin_name(&self) -> String {
        self.name.clone()
    }

    fn admin_email(&self) -> String {
        self.email.clone()
    }

    async fn admin_create(new: NewUser) -> laravel::Result<Self> {
        create!(Member {
            name: new.name,
            email: new.email,
            password: new.password,
            staff: false,
        })
        .await
    }

    async fn admin_update(mut self, changes: UserChanges) -> laravel::Result<()> {
        update!(self {
            name: changes.name,
            email: changes.email
        })
        .await?;
        if let Some(password) = changes.password {
            update!(self { password: password }).await?;
        }

        Ok(())
    }

    async fn admin_delete(self) -> laravel::Result<()> {
        self.delete().await
    }

    /// Administrators only: the rest are not this admin's to show.
    fn admin_users() -> Builder<Self> {
        Self::query().filter(Self::staff.eq(true))
    }
}

fn with_members() -> Application {
    base()
        .with_auth(|auth, _| {
            auth.session::<model::Users<Member>>();
        })
        .with_providers(|providers| {
            providers.add(otwdesign_admin::service_provider::<Member>());
        })
        .create()
}

#[laravel::test(app = with_members)]
async fn a_user_type_that_says_the_least_gets_a_plain_list_of_the_users_it_names(
    app: Application,
) -> laravel::Result<()> {
    people().await?;
    // Spatie keeps grants by the model's name, so these users get the role as members.
    for member in Member::query().filter(Member::staff.eq(true)).get().await? {
        member.assign_role(ADMINISTRATOR).await?;
    }
    let session = sign_in(&app, "ada@example.test").await;

    let page = visit(&app, &session, "/admin/users").await;
    let resource = &page["props"]["resource"];
    assert_eq!(resource["searchable"], false);
    assert_eq!(resource["columns"][0]["sortable"], false);
    assert_eq!(resource["columns"][1]["sortable"], false);
    assert_eq!(
        column(&page, "name"),
        ["Ada", "Dan"],
        "only the users the application names"
    );

    // A user outside that list can't be opened, changed or deleted through the admin.
    let eve = Member::query().filter(Member::name.eq("Eve")).first().await?.unwrap();
    let path = format!("/admin/users/{}/edit", eve.id);
    app.get(&path).with_cookies_from(&session).await.assert_not_found();
    app.put(&path)
        .with_cookies_from(&session)
        .form([
            ("values[name]", "Evil"),
            ("values[email]", "eve@example.test"),
            ("values[password]", ""),
        ])
        .await
        .assert_not_found();
    let tried = app
        .post("/admin/users/bulk")
        .with_cookies_from(&session)
        .form([("action", "delete".to_owned()), ("ids[]", eve.id.to_string())])
        .await;
    tried.assert_redirect_to("/admin/users");
    let eve = Member::query().filter(Member::name.eq("Eve")).first().await?;
    assert_eq!(
        eve.map(|eve| eve.name),
        Some("Eve".to_owned()),
        "she is neither changed nor deleted"
    );

    // What the address asks for beyond that is ignored: the narrowing can't be searched around.
    let asked = visit(&app, &session, "/admin/users?s=eve&orderby=name&order=desc").await;
    assert_eq!(column(&asked, "name"), ["Ada", "Dan"]);
    assert_eq!(asked["props"]["shown"]["s"], "");
    assert_eq!(asked["props"]["shown"]["orderby"], Value::Null);

    // Nor does her own Profile change her: she may enter, the form is drawn, and a save is told
    // that nothing was saved, in words and not by a bare refusal.
    let eve = Member::query().filter(Member::name.eq("Eve")).first().await?;
    eve.expect("she is there").assign_role(ADMINISTRATOR).await?;
    let hers = sign_in(&app, "eve@example.test").await;
    visit(&app, &hers, "/admin/profile").await;
    let saved = app
        .put("/admin/profile")
        .with_cookies_from(&hers)
        .form([("values[name]", "Evil"), ("values[password]", "")])
        .await;
    saved.assert_redirect_to("/admin/profile");
    let page = visit(&app, &saved, "/admin/profile").await;
    assert_eq!(
        page["props"]["admin"]["notice"],
        serde_json::json!({
            "kind": "error",
            "message": "Your account isn't one this admin changes, so nothing was saved.",
        })
    );
    let eve = Member::query().filter(Member::name.eq("Eve")).first().await?;
    assert!(eve.is_some(), "her name is as it was");

    Ok(())
}
