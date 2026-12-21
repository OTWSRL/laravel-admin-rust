//! The Users screen: the application's users, as the admin lists them.

mod common;

use common::*;
use laravel::auth::{Authenticatable, RememberToken};
use laravel::db::Builder;
use laravel::hash::PasswordHash;
use laravel::model::{self, create, model, update};
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use otwdesign_admin::capability::ADMINISTRATOR;
use otwdesign_admin::{AdminUser, NewUser, UserChanges};
use serde_json::Value;
use spatie_permission::HasRoles;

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
    let reader = app
        .post("/admin/login")
        .form([("email", "eve@example.test"), ("password", PASSWORD)])
        .await;
    let refused = app.get("/admin/users").with_cookies_from(&reader).await;
    refused.assert_forbidden();
    assert!(!refused.text().contains("ada@example.test"));

    // A bulk action the screen doesn't offer changes nothing.
    let session = sign_in(&app, "ada@example.test").await;
    let tried = app
        .post("/admin/users/bulk")
        .with_cookies_from(&session)
        .form([("action", "promote"), ("ids[]", "2")])
        .await;
    tried.assert_redirect_to("/admin/users");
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

fn user_form<'a>(name: &'a str, email: &'a str, password: &'a str) -> [(&'static str, &'a str); 4] {
    [
        ("values[name]", name),
        ("values[email]", email),
        ("values[role]", "_none"),
        ("values[password]", password),
    ]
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
    let mut form = user_form("  Zoe Zed ", "Zoe@Example.TEST", "a long password").to_vec();
    form.push(("values[staff]", "1"));
    form.push(("staff", "1"));
    let added = app.post("/admin/users").with_cookies_from(&session).form(form).await;
    added.assert_redirect_to("/admin/users");
    let after = visit(&app, &added, "/admin/users?s=zoe").await;
    assert_eq!(
        after["props"]["admin"]["notice"],
        serde_json::json!({ "kind": "success", "message": "User added." })
    );
    assert_eq!(column(&after, "name"), ["Zoe Zed"]);

    let zoe = by_name("Zoe Zed").await?;
    assert_eq!(
        zoe.email, "zoe@example.test",
        "the address is stored as sign-in compares it"
    );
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
    app.get("/admin").with_cookies_from(&theirs).await.assert_forbidden();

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
        (user_form("Zoe", "zoe@example.test", ""), "password"),
        (user_form("Zoe", "zoe@example.test", "short"), "password"),
        (user_form("Zoe", "BOB@example.test", "a long password"), "email"),
        (user_form("Zoe\nZed", "zoe@example.test", "a long password"), "name"),
    ];

    for (form, field) in attempts {
        let refused = app.post("/admin/users").with_cookies_from(&session).form(form).await;
        refused.assert_redirect_to("/admin/users/new");
        refused.assert_session_missing("_old_input");
        let page = visit(&app, &refused, "/admin/users/new").await;
        let errors = page["props"]["errors"].as_object().expect("the page has errors");
        assert_eq!(errors.keys().collect::<Vec<_>>(), [field], "{form:?}");
        assert!(
            !page.to_string().contains("a long password"),
            "the password never comes back"
        );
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

    // A body that isn't a form's goes back the same way.
    let misshapen = app
        .post("/admin/users")
        .with_cookies_from(&session)
        .json(serde_json::json!({ "values": "name=Zoe" }))
        .await;
    misshapen.assert_redirect_to("/admin/users/new");
    misshapen.assert_session_missing("_old_input");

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
        serde_json::json!({ "name": "Bob", "email": "bob@example.test", "password": "", "role": "_none" })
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
    let dans = sign_in(&app, "dan@example.test").await;
    app.get("/admin").with_cookies_from(&dans).await.assert_ok();

    let path = format!("/admin/users/{}/edit", dan.id);
    app.put(&path)
        .with_cookies_from(&session)
        .form(user_form("Dan", "dan@example.test", "a brand new password"))
        .await
        .assert_redirect_to(&path);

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

    for id in ["999", "abc", "1.5", "1e0", "-1", "1%20or%201=1", too_long.as_str()] {
        let path = format!("/admin/users/{id}/edit");
        app.get(&path).with_cookies_from(&session).await.assert_not_found();
        app.put(&path)
            .with_cookies_from(&session)
            .form(user_form("Mallory", "mallory@example.test", ""))
            .await
            .assert_not_found();
    }
    assert_eq!(Account::query().filter(Account::name.eq("Mallory")).count().await?, 0);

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
    let reader = app
        .post("/admin/login")
        .form([("email", "eve@example.test"), ("password", PASSWORD)])
        .await;

    app.get("/admin/users/new").await.assert_redirect_to("/admin/login");
    app.get(&edit).await.assert_redirect_to("/admin/login");
    app.post("/admin/users")
        .form(form)
        .await
        .assert_redirect_to("/admin/login");
    app.put(&edit).form(form).await.assert_redirect_to("/admin/login");

    app.get("/admin/users/new")
        .with_cookies_from(&reader)
        .await
        .assert_forbidden();
    let refused = app.get(&edit).with_cookies_from(&reader).await;
    refused.assert_forbidden();
    assert!(!refused.text().contains("bob@example.test"));
    app.post("/admin/users")
        .with_cookies_from(&reader)
        .form(form)
        .await
        .assert_forbidden();
    app.put(&edit)
        .with_cookies_from(&reader)
        .form(form)
        .await
        .assert_forbidden();

    let session = sign_in(&app, "ada@example.test").await;
    app.post("/admin/users")
        .with_cookies_from(&session)
        .header("sec-fetch-site", "cross-site")
        .form(form)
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

    Ok(())
}
