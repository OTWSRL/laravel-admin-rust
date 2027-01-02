//! The password asked again before the screens that decide who may do what.

mod common;

use std::net::IpAddr;

use common::*;
use laravel::auth::Auth;
use laravel::prelude::{Json, Params, Redirect, Request, Session};
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use laravel::time::ToSpan;
use otwdesign_admin::capability::{ADMINISTRATOR, EDITOR, SUBSCRIBER};
use otwdesign_admin::{
    Action, Answer, Button, Card, Column, Field, Invalid, ListQuery, Listing, Press, RegistersAdmin, Resource, Values,
};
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

const WRONG: &str = "That isn't your password.";

/// What the sign-in page says when a client has had its tries at an account's password.
const TOO_MANY: &str = "Too many login attempts. Please try again in a minute.";

/// A password typed here is a try at the account's password like one typed at the sign-in page.
/// There is one count for both, a client's five a minute, and a try is counted before it is
/// looked at: past the fifth, not even the right one is. So tries sent together can't each be
/// judged, and a session gives its holder no guesses the sign-in page doesn't give everyone.
#[laravel::test(app = create)]
async fn a_typed_password_is_a_sign_in_try_counted_before_it_is_looked_at(app: Application) -> laravel::Result<()> {
    let ada = account("Ada", true).await?;
    account("Bob", true).await?;
    let (one, other, bobs) = (
        enter(&app, "Ada").await,
        enter(&app, "Ada").await,
        enter(&app, "Bob").await,
    );
    app.travel(16.minutes());

    // Five wrong, spread over two sessions: a new session is no new count.
    for (attempt, session) in [&one, &other, &one, &other, &one].into_iter().enumerate() {
        let wrong = confirm(&app, session, "a guess").await;
        wrong.assert_redirect_to(CONFIRM);
        assert_eq!(said(&app, &wrong).await, json!({ "password": WRONG }), "try {attempt}");
    }
    // The sixth is the right one, and is not looked at.
    let sixth = confirm(&app, &other, PASSWORD).await;
    sixth.assert_redirect_to(CONFIRM);
    assert_eq!(said(&app, &sixth).await, json!({ "password": TOO_MANY }));
    app.get("/admin/users/new")
        .with_cookies_from(&other)
        .await
        .assert_redirect_to(CONFIRM);
    // It is the sign-in page's count too: the same client gets no try there either.
    let at_the_door = app
        .post("/admin/login")
        .from("/admin/login")
        .form([("email", ada.email.as_str()), ("password", PASSWORD)])
        .await;
    at_the_door.assert_guest();
    // Nobody was signed out for it, and nobody else's tries were used: Bob types his.
    for session in [&one, &other] {
        app.get("/admin/users").with_cookies_from(session).await.assert_ok();
    }
    confirm(&app, &bobs, PASSWORD).await.assert_redirect_to("/admin");

    // A minute on there are tries again, and the right password is taken.
    app.travel(61.seconds());
    confirm(&app, &other, PASSWORD)
        .await
        .assert_redirect_to("/admin/users/new");
    app.get("/admin/users/new").with_cookies_from(&other).await.assert_ok();

    Ok(())
}

/// The tries at a password are a client's wherever it is asked for: at the confirmation, on the
/// Profile and at the sign-in page. On IPv6 that client is a whole /64, so a session that is
/// carried from one of its addresses to the next is given no tries by it.
#[laravel::test(app = create)]
async fn an_ipv6_network_has_one_count_wherever_a_password_is_asked_for(app: Application) -> laravel::Result<()> {
    // Someone the Profile asks for no password first, so that it is the form itself that judges one.
    let eve = account_as("Eve", EDITOR).await?;
    let hers = enter(&app, "Eve").await;
    let from = |request: laravel::testing::TestRequest, address: &str| {
        let peer: IpAddr = address.parse().expect("an address");
        request.with_cookies_from(&hers).with_ip(peer)
    };
    let at_the_confirmation = async |address: &str, password: &str| {
        let request = from(app.post(CONFIRM).from(CONFIRM), address);
        request.form([("password", password)]).await
    };
    let on_the_profile = async |address: &str, current: &str| {
        let form = [
            ("values[name]", "Eve".to_owned()),
            ("values[email]", eve.email.clone()),
            ("values[current_password]", typed(current)),
            ("values[password]", typed("a password of her own")),
        ];
        from(app.put("/admin/profile"), address).form(form).await
    };
    let errors =
        async |response: &TestResponse, path: &str| inertia(&app, response, path).await["props"]["errors"].clone();

    for address in ["2001:db8:5:6::1", "2001:db8:5:6::2", "2001:db8:5:6::3"] {
        let wrong = at_the_confirmation(address, "a guess").await;
        assert_eq!(said(&app, &wrong).await, json!({ "password": WRONG }), "{address}");
    }
    for address in ["2001:db8:5:6::4", "2001:db8:5:6::5"] {
        let wrong = on_the_profile(address, "a guess").await;
        assert_eq!(
            errors(&wrong, "/admin/profile").await,
            json!({ "current_password": WRONG }),
            "{address}"
        );
    }
    // The next is the right password each time, from addresses none of the five came from.
    let over = at_the_confirmation("2001:db8:5:6::6", PASSWORD).await;
    assert_eq!(said(&app, &over).await, json!({ "password": TOO_MANY }));
    let over = on_the_profile("2001:db8:5:6::7", PASSWORD).await;
    assert_eq!(
        errors(&over, "/admin/profile").await,
        json!({ "current_password": TOO_MANY })
    );
    let at_the_door = app
        .post("/admin/login")
        .from("/admin/login")
        .with_ip("2001:db8:5:6::8".parse::<IpAddr>().expect("an address"))
        .form([("email", eve.email.as_str()), ("password", PASSWORD)])
        .await;
    at_the_door.assert_guest();
    assert_eq!(named("Eve").await?.password.as_str(), eve.password.as_str());
    // The network beside it has its own tries.
    at_the_confirmation("2001:db8:5:7::1", PASSWORD)
        .await
        .assert_redirect_to("/admin");

    // Behind a translator a client is the IPv4 address it came from: what one visitor uses up at
    // either place is not another's.
    for _ in 1..=5 {
        let wrong = at_the_confirmation("64:ff9b::203.0.113.90", "a guess").await;
        assert_eq!(said(&app, &wrong).await, json!({ "password": WRONG }));
        let wrong = on_the_profile("64:ff9b::203.0.113.92", "a guess").await;
        assert_eq!(
            errors(&wrong, "/admin/profile").await,
            json!({ "current_password": WRONG })
        );
    }
    let over = at_the_confirmation("203.0.113.90", PASSWORD).await;
    assert_eq!(said(&app, &over).await, json!({ "password": TOO_MANY }));
    let over = on_the_profile("203.0.113.92", PASSWORD).await;
    assert_eq!(
        errors(&over, "/admin/profile").await,
        json!({ "current_password": TOO_MANY })
    );
    at_the_confirmation("64:ff9b::203.0.113.91", PASSWORD)
        .await
        .assert_redirect_to("/admin");
    let wrong = on_the_profile("64:ff9b::203.0.113.93", "a guess").await;
    assert_eq!(
        errors(&wrong, "/admin/profile").await,
        json!({ "current_password": WRONG })
    );

    Ok(())
}

/// A right password starts the count again, as a sign-in does: four wrong and then the right
/// one, as often as that happens, never uses the tries up.
#[laravel::test(app = create)]
async fn a_right_password_is_taken_and_starts_the_count_again(app: Application) -> laravel::Result<()> {
    account("Ada", true).await?;
    let (hers, copied) = (enter(&app, "Ada").await, enter(&app, "Ada").await);
    app.travel(16.minutes());

    for _ in 0..3 {
        for _ in 0..4 {
            let wrong = confirm(&app, &copied, "a guess").await;
            assert_eq!(said(&app, &wrong).await, json!({ "password": WRONG }));
        }
        confirm(&app, &hers, PASSWORD).await.assert_redirect_to("/admin");
        app.get("/admin/users/new").with_cookies_from(&hers).await.assert_ok();
    }
    // Twelve wrong passwords by now, and no session was ended for them.
    app.get("/admin/users").with_cookies_from(&copied).await.assert_ok();

    Ok(())
}

/// A script of a page that stands open has the password typed on that page: it sends it and asks for
/// JSON, and is answered with what became of it and not with a page to go to.
#[laravel::test(app = create)]
async fn a_script_has_the_password_typed_on_its_own_page(app: Application) -> laravel::Result<()> {
    account("Ada", true).await?;
    let bob = account("Bob", false).await?;
    let path = format!("/admin/users/{}/edit", bob.id);
    let session = enter(&app, "Ada").await;
    app.travel(16.minutes());
    // Another tab is sent to type it, and its way back is kept.
    let form = || app.get(&path).with_cookies_from(&session);
    form().await.assert_redirect_to(CONFIRM);
    let sent = |body: Value| {
        app.post(CONFIRM)
            .from("/admin/accounts")
            .with_cookies_from(&session)
            .header("accept", "application/json")
            .json(body)
    };

    for (password, why) in [
        (json!("not her password"), "That isn't your password."),
        (json!(""), "The password field is required."),
        (Value::Null, "The password field is required."),
    ] {
        let wrong = sent(json!({ "password": password })).await;
        wrong.assert_status(422);
        assert_eq!(
            wrong.json(),
            json!({ "message": why, "errors": { "password": [why] } }),
            "{password}"
        );
        assert_eq!(wrong.header("location"), None);
    }
    form().await.assert_redirect_to(CONFIRM);

    let right = sent(json!({ "password": PASSWORD })).await;
    right.assert_status(204);
    assert_eq!(right.header("location"), None);
    form().await.assert_ok();
    // It counts as long as one typed on the admin's own page, and that page still leads the other tab back.
    app.travel(14.minutes());
    form().await.assert_ok();
    confirm(&app, &session, PASSWORD).await.assert_redirect_to(&path);

    Ok(())
}

/// It is no door of another kind: the tries are the same five, and whoever isn't let in types nothing there.
#[laravel::test(app = create)]
async fn a_script_has_the_tries_that_everyone_has(app: Application) -> laravel::Result<()> {
    account("Ada", true).await?;
    account("Eve", false).await?;
    let session = enter(&app, "Ada").await;
    app.travel(16.minutes());
    let sent = |password: &str| {
        app.post(CONFIRM)
            .header("accept", "application/json")
            .json(json!({ "password": password }))
    };
    for _ in 0..3 {
        sent("a guess").with_cookies_from(&session).await.assert_status(422);
    }
    for _ in 0..2 {
        let wrong = confirm(&app, &session, "a guess").await;
        assert_eq!(said(&app, &wrong).await, json!({ "password": WRONG }));
    }
    let over = sent(PASSWORD).with_cookies_from(&session).await;
    over.assert_status(422);
    assert_eq!(over.json()["errors"], json!({ "password": [TOO_MANY] }));
    app.get("/admin/users/new")
        .with_cookies_from(&session)
        .await
        .assert_redirect_to(CONFIRM);

    sent(PASSWORD).await.assert_status(401);
    let eve = named("Eve").await?;
    sent(PASSWORD).acting_as(&eve).await.assert_status(403);

    Ok(())
}

#[laravel::test(app = without_the_confirmation)]
async fn a_script_finds_nothing_to_type_it_at_where_nothing_asks(app: Application) -> laravel::Result<()> {
    account("Ada", true).await?;
    let session = enter(&app, "Ada").await;
    app.post(CONFIRM)
        .with_cookies_from(&session)
        .header("accept", "application/json")
        .json(json!({ "password": PASSWORD }))
        .await
        .assert_status(404);

    Ok(())
}

/// What a session says of when the password was typed is believed only when it can be true:
/// a time in the last quarter of an hour, and not one still to come.
/// `GET /kept`: what the session keeps of a typed password, for the tests to read.
async fn kept(session: Session) -> Json<Value> {
    Json(session.get::<Value>("admin.confirmed_at").unwrap_or(Value::Null))
}

fn with_a_look_at_the_session() -> Application {
    bare()
        .with_routing(|routing, _| {
            routing.web(|route| {
                route.get("/kept", kept);
            });
        })
        .create()
}

#[laravel::test(app = with_a_look_at_the_session)]
async fn a_typed_password_that_cannot_be_this_accounts_is_no_typed_password(app: Application) -> laravel::Result<()> {
    let ada = account("Ada", true).await?;
    let dan = account("Dan", true).await?;
    let now = laravel::now().timestamp().as_second();
    // What a real sign-in keeps: when, who, and which password of theirs.
    let session = enter(&app, "Ada").await;
    let real = app.get("/kept").with_cookies_from(&session).await.json();
    assert_eq!(real["user"], ada.id.to_string());
    assert!(real["password"].is_u64() && real["at"].is_i64(), "{real}");
    // The other tests start from what `typed_by` makes: it is what a sign-in keeps.
    let made = typed_by(&ada)["admin.confirmed_at"].clone();
    assert_eq!((&made["user"], &made["password"]), (&real["user"], &real["password"]));
    let asked = |account: &Account, typed: Value| {
        app.get("/admin/users/new")
            .acting_as(account)
            .with_session(json!({ "admin.confirmed_at": typed }))
    };
    let at = |seconds: i64| {
        let mut typed = real.clone();
        typed["at"] = json!(seconds);
        typed
    };
    let with = |key: &str, value: Value| {
        let mut typed = at(now - 60);
        typed[key] = value;
        typed
    };

    asked(&ada, at(now - 60)).await.assert_ok();
    for (what, typed) in [
        ("sixteen minutes ago", at(now - 16 * 60)),
        ("ten minutes from now", at(now + 10 * 60)),
        ("a time and nobody, as an older version kept it", json!(now - 60)),
        ("not a number", json!("soon")),
        ("nothing", Value::Null),
        ("another account's", with("user", json!(dan.id.to_string()))),
        (
            "another spelling of her key",
            with("user", json!(format!("0{}", ada.id))),
        ),
        ("her key as a number", with("user", json!(ada.id))),
        (
            "another password's",
            with("password", json!(real["password"].as_u64().unwrap() ^ 1)),
        ),
        ("no password's", with("password", Value::Null)),
    ] {
        assert_eq!(asked(&ada, typed).await.header("location"), Some(CONFIRM), "{what}");
    }
    // Nor does hers count in a session that is Dan's.
    assert_eq!(
        asked(&dan, at(now - 60)).await.header("location"),
        Some(CONFIRM),
        "Ada's typed password, in a session that is Dan's"
    );

    Ok(())
}

/// The page returned to after the password is typed is one of the admin's, whatever the session
/// says it was.
#[laravel::test(app = create)]
async fn only_an_admin_page_is_returned_to_after_the_password(app: Application) -> laravel::Result<()> {
    let ada = account("Ada", true).await?;

    for (kept, leads_to) in [
        ("/admin/roles/new", "/admin/roles/new"),
        ("https://evil.example/admin", "/admin"),
        ("//evil.example", "/admin"),
        ("/admin/../login", "/admin"),
        ("/somewhere/else", "/admin"),
    ] {
        app.post(CONFIRM)
            .acting_as(&ada)
            .with_session(json!({ "admin.confirm.back": kept }))
            .form([("password", PASSWORD)])
            .await
            .assert_redirect_to(leads_to);
    }

    Ok(())
}

/// A password the confirmation refuses comes back to the confirmation's own page with its words,
/// wherever the request says it came from and whatever page the session saw last. Sent "back",
/// as the framework sends a refused form, it could land on the sign-in page, which sends a
/// signed-in person on to the dashboard: the try counted and nothing said.
#[laravel::test(app = create)]
async fn a_refused_password_is_answered_on_the_forms_own_page(app: Application) -> laravel::Result<()> {
    account("Ada", true).await?;
    // The last page this session saw is the sign-in page.
    let page = app.get("/admin/login").await;
    let session = app
        .post("/admin/login")
        .with_cookies_from(&page)
        .form([("email", "ada@example.test"), ("password", PASSWORD)])
        .await;
    session.assert_redirect_to("/admin");

    let froms = [
        None,
        Some("https://elsewhere.example/a/page"),
        Some("/"),
        Some("/admin/login"),
        Some("/admin/users"),
    ];
    for from in froms {
        let mut request = app
            .post(CONFIRM)
            .with_cookies_from(&session)
            .form([("password", "wrong")]);
        if let Some(from) = from {
            request = request.header("referer", from);
        }
        let answer = request.await;
        answer.assert_redirect_to(CONFIRM);
        assert_eq!(said(&app, &answer).await["password"], WRONG, "from {from:?}");
        // The next try starts from a count of its own: the right password clears it.
        confirm(&app, &session, PASSWORD).await.assert_redirect_to("/admin");
    }
    // Over the tries, the refusal's words come back to the same page.
    for _ in 0..5 {
        app.post(CONFIRM)
            .with_cookies_from(&session)
            .form([("password", "wrong")])
            .await
            .assert_redirect_to(CONFIRM);
    }
    let answer = app
        .post(CONFIRM)
        .with_cookies_from(&session)
        .form([("password", PASSWORD)])
        .await;
    answer.assert_redirect_to(CONFIRM);
    assert_eq!(said(&app, &answer).await["password"], TOO_MANY);

    // The sign-in form's refusals come back to the sign-in page the same way.
    account("Bo", true).await?;
    for from in froms {
        let mut request = app
            .post("/admin/login")
            .with_cookies_from(&page)
            .form([("email", "bo@example.test"), ("password", "wrong")]);
        if let Some(from) = from {
            request = request.header("referer", from);
        }
        request.await.assert_redirect_to("/admin/login");
    }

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

/// Someone a screen would refuse anyway is refused before they are asked for a password, at
/// every door that asks for one: holding a screen's capabilities is not managing users and
/// roles, and the Users and Roles screens take their forms and changes from managers only. A
/// password typed for a `403` is a password typed for nothing.
#[laravel::test(app = create)]
async fn someone_a_screen_would_refuse_is_not_asked_for_a_password_first(app: Application) -> laravel::Result<()> {
    let ada = account("Ada", true).await?;
    let bob = account("Bob", false).await?;
    role_with(
        "clerk",
        &[
            "access_admin",
            "list_users",
            "create_users",
            "edit_users",
            "delete_users",
            "promote_users",
            "manage_roles",
        ],
    )
    .await?;
    let clerk = account_as("Cleo", "clerk").await?;
    let role = role_id("clerk").await?;
    let user_form = || user_form("Mallory", EDITOR);
    let role_form = || vec![("values[name]", "extra".to_owned())];
    let ticked = |id: i64| vec![("action", "delete".to_owned()), ("ids[]", id.to_string())];

    // Signed in by the application's own page: neither has typed a password in the admin.
    for (who, refused) in [(&clerk, true), (&ada, false)] {
        let edit_user = format!("/admin/users/{}/edit", bob.id);
        let edit_role = format!("/admin/roles/{role}/edit");
        let answers = [
            ("the add form", app.get("/admin/users/new").acting_as(who).await),
            (
                "an add",
                app.post("/admin/users").acting_as(who).form(user_form()).await,
            ),
            ("the edit form", app.get(&edit_user).acting_as(who).await),
            ("a save", app.put(&edit_user).acting_as(who).form(user_form()).await),
            (
                "a bulk action",
                app.post("/admin/users/bulk").acting_as(who).form(ticked(bob.id)).await,
            ),
            ("the role form", app.get("/admin/roles/new").acting_as(who).await),
            (
                "a role added",
                app.post("/admin/roles").acting_as(who).form(role_form()).await,
            ),
            ("a role's form", app.get(&edit_role).acting_as(who).await),
            (
                "a role saved",
                app.put(&edit_role).acting_as(who).form(role_form()).await,
            ),
            (
                "roles ticked",
                app.post("/admin/roles/bulk").acting_as(who).form(ticked(role)).await,
            ),
        ];
        for (door, answer) in answers {
            if refused {
                assert_eq!(answer.status(), 403, "{door}: refused, and not asked first");
            } else {
                // The control: a manager is asked.
                assert_eq!(
                    answer.header("location"),
                    Some(CONFIRM),
                    "{door}: a manager is asked for the password"
                );
            }
        }
    }
    assert_eq!(Account::query().filter(Account::name.eq("Mallory")).count().await?, 0);

    Ok(())
}

/// A page that asks for the password as the README shows it: once inside the admin, once in
/// the application's own `web` group.
async fn guarded(request: Request) -> laravel::Result<laravel::prelude::Response> {
    use laravel::prelude::IntoResponse;

    if let Some(confirm) = otwdesign_admin::confirm::required(&request, "/admin/guarded")? {
        return Ok(confirm.into_response());
    }

    Ok("done".into_response())
}

fn with_guarded_pages() -> Application {
    bare()
        .with_services(|app| {
            app.admin().routes(|route| {
                route.get("/guarded", guarded);
            });
        })
        .with_routing(|routing, _| {
            routing.web(|route| {
                route.get("/account/guarded", guarded);
            });
        })
        .create()
}

/// `confirm::required` is for a route of the admin's, one that passed the admin's door: there
/// a password typed lately counts. On any other route it asks every time, the closed side:
/// what it holds a typed password against is the account the admin's door let in, and a route
/// outside the admin has none.
#[laravel::test(app = with_guarded_pages)]
async fn the_password_asked_again_is_for_the_admins_own_routes(app: Application) -> laravel::Result<()> {
    account("Ada", true).await?;
    let session = enter(&app, "Ada").await;

    // Signing in was typing it: the admin's page is served.
    app.get("/admin/guarded")
        .with_cookies_from(&session)
        .await
        .assert_ok()
        .assert_see("done");
    // The same session a moment later, on a page of the application's own outside the admin.
    for _ in 0..2 {
        app.get("/account/guarded")
            .with_cookies_from(&session)
            .await
            .assert_redirect_to(CONFIRM);
        confirm(&app, &session, PASSWORD).await.assert_redirect();
    }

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

/// `GET /by-link/{id}`: the application's own sign-in without a password, as a link in a mail or
/// another service's sign-in gives. Like the framework's own sign-in, it keeps what the session
/// held.
async fn by_link(auth: Auth<Account>, Params(id): Params<i64>) -> laravel::Result<Redirect> {
    let Some(user) = Account::query().filter(Account::id.eq(id)).first().await? else {
        laravel::abort!(404);
    };
    auth.login(&user).await?;

    Ok(Redirect::to("/admin"))
}

fn with_a_sign_in_link() -> Application {
    bare()
        .with_routing(|routing, _| {
            routing.web(|route| {
                route.get("/by-link/{id}", by_link);
            });
        })
        .create()
}

/// The password that was typed is one account's. Whoever the session belongs to next, by a
/// sign-in of the application's own that asks for no password, has typed nothing.
#[laravel::test(app = with_a_sign_in_link)]
async fn a_typed_password_counts_for_the_account_that_typed_it_and_for_no_other(
    app: Application,
) -> laravel::Result<()> {
    account("Ada", true).await?;
    let dan = account("Dan", true).await?;
    let sue = account_as("Sue", SUBSCRIBER).await?;
    let added = || async { Account::query().filter(Account::name.eq("Carried")).count().await };

    // Ada signs in at the admin, which is typing her password: the form is hers to open.
    let session = enter(&app, "Ada").await;
    app.get("/admin/users/new")
        .with_cookies_from(&session)
        .await
        .assert_ok();
    // The same browser is then signed in as Dan, another administrator, with no password.
    let link = app
        .get(format!("/by-link/{}", dan.id))
        .with_cookies_from(&session)
        .await;
    link.assert_redirect_to("/admin");
    let page = inertia(&app, &link, "/admin").await;
    assert_eq!(
        page["props"]["admin"]["user"]["name"], "Dan",
        "the session is Dan's now"
    );
    // Dan typed nothing: he is asked, and what he sends is not done.
    app.get("/admin/users/new")
        .with_cookies_from(&link)
        .await
        .assert_redirect_to(CONFIRM);
    app.post("/admin/users")
        .with_cookies_from(&link)
        .form(with_password(user_form("Carried", ADMINISTRATOR)))
        .await
        .assert_redirect_to(CONFIRM);
    assert_eq!(added().await?, 0);
    // His own password, typed, is his.
    confirm(&app, &link, PASSWORD).await;
    app.get("/admin/users/new").with_cookies_from(&link).await.assert_ok();

    // The other way round: a subscriber types her own password, and an administrator arrives
    // in her browser by a link.
    let hers = enter(&app, "Sue").await;
    confirm(&app, &hers, PASSWORD).await.assert_redirect_to("/admin");
    let link = app.get(format!("/by-link/{}", dan.id)).with_cookies_from(&hers).await;
    app.post("/admin/users")
        .with_cookies_from(&link)
        .form(with_password(user_form("Carried", ADMINISTRATOR)))
        .await
        .assert_redirect_to(CONFIRM);
    assert_eq!(added().await?, 0);
    let _ = sue;

    Ok(())
}

fn with_password(mut form: Vec<(&'static str, String)>) -> Vec<(&'static str, String)> {
    for (key, value) in &mut form {
        if *key == "values[password]" {
            *value = typed("a long new password");
        }
    }

    form
}

/// Setting a new password on one's own Profile takes the current one, and the person who typed
/// it stays who typed it: what is kept goes on counting under the password they just set.
#[laravel::test(app = create)]
async fn a_typed_password_goes_on_counting_for_who_set_themselves_a_new_one(app: Application) -> laravel::Result<()> {
    account("Ada", true).await?;
    let session = enter(&app, "Ada").await;
    let saved = app
        .put("/admin/profile")
        .with_cookies_from(&session)
        .form([
            ("values[name]", "Ada".to_owned()),
            ("values[email]", "ada@example.test".to_owned()),
            ("values[current_password]", typed(PASSWORD)),
            ("values[password]", typed("a password of her own")),
        ])
        .await;
    saved.assert_redirect_to("/admin/profile");
    assert!(
        !named("Ada").await?.password.as_str().is_empty(),
        "the account has a password"
    );
    app.get("/admin/users/new").with_cookies_from(&saved).await.assert_ok();
    // It still runs out when it would have.
    app.travel(16.minutes());
    app.get("/admin/users/new")
        .with_cookies_from(&saved)
        .await
        .assert_redirect_to(CONFIRM);

    Ok(())
}

/// A page that is there for everybody and shows more to whoever typed their password.
struct Drawer;

impl Resource for Drawer {
    fn slug(&self) -> &str {
        "drawer"
    }

    fn label(&self) -> &str {
        "Drawer"
    }

    fn noun(&self) -> (&str, &str) {
        ("letter", "letters")
    }

    fn capability(&self, _: Action<'_>) -> &str {
        otwdesign_admin::capability::ACCESS_ADMIN
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("text", "Text")]
    }

    async fn list(&self, request: &Request, _: &ListQuery) -> laravel::Result<Listing> {
        let text = if otwdesign_admin::confirm::is_typed(request) {
            "Dear Ada"
        } else {
            "…"
        };

        Ok(Listing {
            rows: vec![otwdesign_admin::Row::new(1).cell("text", text)],
            total: 1,
        })
    }

    async fn card(&self, request: &Request, _: Option<&str>) -> laravel::Result<Option<Card>> {
        let card = Card::new().buttons([Button::new("look", "Look")]);

        Ok(Some(if otwdesign_admin::confirm::is_typed(request) {
            card.text("Dear Ada")
        } else {
            card
        }))
    }

    async fn press(&self, _: &Request, press: &Press) -> laravel::Result<Answer> {
        Ok(match press.action() {
            "nothing" => Answer::show(Card::new().text("Nothing")),
            _ => Answer::done("Looked."),
        })
    }
}

fn with_a_drawer() -> Application {
    bare()
        .with_services(|app| {
            app.admin().resource(Drawer);
        })
        .create()
}

/// It is asked without a word: nobody is sent to type it, and a page that waits for it elsewhere keeps its place. The
/// page says how long what it shows may stand.
#[laravel::test(app = with_a_drawer)]
async fn a_page_can_show_more_to_whoever_typed_their_password(app: Application) -> laravel::Result<()> {
    account("Ada", true).await?;
    let session = enter(&app, "Ada").await;
    let look = async || {
        let page = inertia(&app, &session, "/admin/drawer").await;

        (page["props"]["rows"].to_string(), page["props"]["typed"].as_i64())
    };
    let (rows, left) = look().await;
    assert!(
        rows.contains("Dear Ada") && (890..=900).contains(&left.unwrap()),
        "{rows} {left:?}"
    );
    let other = inertia(&app, &session, "/admin").await;
    assert!(other["props"].get("typed").is_none(), "{other}");
    app.travel(10.minutes());
    assert!((290..=300).contains(&look().await.1.unwrap()));

    // Edit User waits for the password in one tab, and the drawer is looked at in another.
    app.travel(10.minutes());
    app.get("/admin/users/new")
        .with_cookies_from(&session)
        .await
        .assert_redirect_to(CONFIRM);
    let (rows, left) = look().await;
    assert!(!rows.contains("Dear Ada") && left.is_none(), "{rows} {left:?}");
    // A card that is drawn again by a press is on a page that heard nothing yet.
    let press = async |action: &str| -> Value {
        let answer = app
            .post("/admin/drawer/card")
            .json(json!({ "action": action }))
            .with_cookies_from(&session)
            .await;

        answer.json()
    };
    let held_back = press("look").await;
    assert!(
        held_back.get("typed").is_none() && !held_back.to_string().contains("Dear Ada"),
        "{held_back}"
    );
    confirm(&app, &session, PASSWORD)
        .await
        .assert_redirect_to("/admin/users/new");
    let shown = press("look").await;
    assert!(shown.to_string().contains("Dear Ada"), "{shown}");
    assert!((890..=900).contains(&shown["typed"].as_i64().unwrap()), "{shown}");
    // One that shows no more than before says nothing.
    let nothing = press("nothing").await;
    assert!(nothing.get("typed").is_none(), "{nothing}");

    Ok(())
}
