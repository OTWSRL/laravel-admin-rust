//! What every answer from the admin carries, what a sign-in is held to, and what the
//! application decides about the way in.

mod common;

use common::*;
use laravel::http::{Middleware, Next};
use laravel::model::create;
use laravel::prelude::{Request, Response};
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use otwdesign_admin::capability::SUBSCRIBER;
use serde_json::Value;
use spatie_permission::HasRoles;

fn login_form<'a>(email: &'a str, password: &'a str) -> [(&'static str, &'a str); 2] {
    [("email", email), ("password", password)]
}

/// The page object inside a full page's markup.
fn page_object(html: &str) -> Value {
    let start = html
        .find("type=\"application/json\">")
        .expect("the page carries its data")
        + 24;
    let end = html[start..].find("</script>").unwrap() + start;

    serde_json::from_str(&html[start..end]).expect("the page's data is JSON")
}

fn assert_kept_to_itself(response: &TestResponse, what: &str) {
    for (name, expected) in [
        ("cache-control", "no-store, private"),
        ("x-frame-options", "DENY"),
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "same-origin"),
    ] {
        assert_eq!(response.header(name), Some(expected), "{name} on {what}");
    }
    let policy = response
        .header("content-security-policy")
        .unwrap_or_else(|| panic!("no content security policy on {what}"));
    for part in [
        "default-src 'self'",
        "script-src 'self'",
        "object-src 'none'",
        "base-uri 'self'",
        "form-action 'self'",
        "frame-ancestors 'none'",
    ] {
        assert!(
            policy.contains(part),
            "`{part}` is missing from the policy on {what}: {policy}"
        );
    }
    assert!(
        !policy.contains("script-src 'self' '") && !policy.contains("unsafe-eval"),
        "scripts come from the admin's own files only, on {what}: {policy}"
    );
}

#[laravel::test(app = create)]
async fn every_answer_keeps_out_of_caches_frames_and_other_sites(app: Application) -> laravel::Result<()> {
    account("Ada", true).await?;
    account_as("Sam", SUBSCRIBER).await?;
    let version = admin_version(&app).await;
    let ada = enter(&app, "Ada").await;
    let sam = enter(&app, "Sam").await;

    assert_kept_to_itself(&app.get("/admin/login").await, "the sign-in page");
    assert_kept_to_itself(&app.get("/admin").await, "a guest's redirect");
    assert_kept_to_itself(&ada, "the answer to a sign-in");
    assert_kept_to_itself(&app.get("/admin/users").with_cookies_from(&ada).await, "a page");
    let visit = app
        .get("/admin/users")
        .header("x-inertia", "true")
        .header("x-inertia-version", &version)
        .with_cookies_from(&ada)
        .await;
    visit.assert_ok();
    assert_eq!(visit.json()["component"], "List");
    assert_kept_to_itself(&visit, "a page's data");
    let refused = app.get("/admin/users").with_cookies_from(&sam).await;
    refused.assert_forbidden();
    assert_kept_to_itself(&refused, "a refusal");
    let missing = app.get("/admin/users/999/edit").with_cookies_from(&ada).await;
    missing.assert_not_found();
    assert_kept_to_itself(&missing, "a page that isn't there");
    let stale = app
        .get("/admin/login")
        .header("x-inertia", "true")
        .header("x-inertia-version", "old")
        .await;
    assert_eq!(stale.status().as_u16(), 409);
    assert_kept_to_itself(&stale, "the answer to an old bundle");
    assert_kept_to_itself(
        &app.post("/admin/logout").with_cookies_from(&ada).await,
        "the answer to a sign-out",
    );

    Ok(())
}

#[laravel::test(app = create)]
async fn pages_are_encrypted_in_the_browsers_history_and_signing_out_clears_it(
    app: Application,
) -> laravel::Result<()> {
    account("Ada", true).await?;
    let version = admin_version(&app).await;
    let session = enter(&app, "Ada").await;

    let full = app.get("/admin/users").with_cookies_from(&session).await;
    assert_eq!(page_object(&full.text())["encryptHistory"], true, "a full page");
    let visit = inertia(&app, &session, "/admin/users").await;
    assert_eq!(visit["encryptHistory"], true, "a page's data");
    assert_ne!(visit["clearHistory"], true, "nothing is cleared while signed in");
    assert_eq!(
        page_object(&app.get("/admin/login").await.text())["encryptHistory"],
        true,
        "the sign-in page"
    );

    // The page after signing out tells the browser to throw the key away.
    let signed_out = app.post("/admin/logout").with_cookies_from(&session).await;
    signed_out.assert_redirect_to("/admin/login");
    let next = app
        .get("/admin/login")
        .header("x-inertia", "true")
        .header("x-inertia-version", &version)
        .with_cookies_from(&signed_out)
        .await;
    next.assert_ok();
    assert_eq!(next.json()["clearHistory"], true);
    assert_eq!(next.json()["encryptHistory"], true);
    // As a full page too, for a browser that follows the redirect itself.
    let again = enter(&app, "Ada").await;
    let signed_out = app.post("/admin/logout").with_cookies_from(&again).await;
    let full = app.get("/admin/login").with_cookies_from(&signed_out).await;
    assert_eq!(page_object(&full.text())["clearHistory"], true);

    Ok(())
}

/// The addresses in an answer never carry the host or scheme a request claims.
#[laravel::test(app = create)]
async fn the_admins_files_are_named_by_path_whatever_host_the_request_claims(app: Application) {
    let honest = app.get("/admin/login").await;
    let claimed = app
        .get("/admin/login")
        .header("host", "evil.example")
        .header("x-forwarded-host", "evil-forwarded.example")
        .header("x-forwarded-proto", "https")
        .header("x-forwarded-port", "8443")
        .await;
    claimed.assert_ok();
    let html = claimed.text();
    assert!(!html.contains("evil"), "{html}");
    assert!(
        html.contains("<script type=\"module\" src=\"/vendor/admin/app.js?id="),
        "{html}"
    );
    assert!(
        html.contains("<link rel=\"stylesheet\" href=\"/vendor/admin/style.css?id="),
        "{html}"
    );
    assert_eq!(
        html.replace("\n", ""),
        honest.text().replace("\n", ""),
        "the page is the same page"
    );

    let version = page_object(&html)["version"].as_str().unwrap().to_owned();
    assert!(version.starts_with("/vendor/admin/app.js?id="), "{version}");

    // An old bundle is told where to reload, by path.
    let stale = app
        .get("/admin/login")
        .header("host", "evil.example")
        .header("x-inertia", "true")
        .header("x-inertia-version", "old")
        .await;
    assert_eq!(stale.status().as_u16(), 409);
    assert_eq!(stale.header("x-inertia-location"), Some("/admin/login"));

    // A guest is sent to the sign-in page by path.
    let guest = app.get("/admin").header("host", "evil.example").await;
    assert_eq!(guest.header("location"), Some("/admin/login"));
}

fn refusal(response: &TestResponse) -> String {
    response.session("errors").map(Value::to_string).unwrap_or_default()
}

/// A client is held to twenty tries a minute, whatever addresses it types.
#[laravel::test(app = create)]
async fn a_client_gets_twenty_sign_in_tries_a_minute_whatever_it_types(app: Application) -> laravel::Result<()> {
    let ada = account("Ada", true).await?;

    for attempt in 0..20 {
        let wrong = app
            .post("/admin/login")
            .from("/admin/login")
            .form(login_form(
                &format!("nobody{attempt}@example.test"),
                "one password for all",
            ))
            .await;
        wrong.assert_guest();
        assert!(
            refusal(&wrong).contains("These credentials do not match"),
            "try {attempt} was looked at: {}",
            refusal(&wrong)
        );
    }
    // The twenty-first isn't looked at, right password or not.
    let over = app
        .post("/admin/login")
        .from("/admin/login")
        .form(login_form(&ada.email, PASSWORD))
        .await;
    over.assert_guest();
    assert!(refusal(&over).contains("Too many login attempts"), "{}", refusal(&over));
    app.get("/admin")
        .with_cookies_from(&over)
        .await
        .assert_redirect_to("/admin/login");

    Ok(())
}

/// Nineteen tries leave room for a twentieth: the count is twenty, not fewer.
#[laravel::test(app = create)]
async fn the_twentieth_try_is_still_looked_at(app: Application) -> laravel::Result<()> {
    let ada = account("Ada", true).await?;

    for attempt in 0..19 {
        app.post("/admin/login")
            .from("/admin/login")
            .form(login_form(&format!("nobody{attempt}@example.test"), "wrong"))
            .await
            .assert_guest();
    }
    app.post("/admin/login")
        .form(login_form(&ada.email, PASSWORD))
        .await
        .assert_redirect_to("/admin")
        .assert_authenticated_as(&ada);

    Ok(())
}

#[laravel::test(app = create)]
async fn an_address_signs_in_as_it_is_stored_or_in_lowercase(app: Application) -> laravel::Result<()> {
    // The Users screen stores addresses in lowercase.
    let ada = account("Ada", true).await?;
    app.post("/admin/login")
        .form(login_form("ADA@Example.Test", PASSWORD))
        .await
        .assert_redirect_to("/admin")
        .assert_authenticated_as(&ada);

    // An application may store them as they were typed.
    let gus = create!(Account {
        name: "Gus",
        email: "Gus@Example.test",
        password: PASSWORD,
        staff: false,
    })
    .await?;
    gus.assign_role(SUBSCRIBER).await?;
    app.post("/admin/login")
        .form(login_form("Gus@Example.test", PASSWORD))
        .await
        .assert_redirect_to("/admin")
        .assert_authenticated_as(&gus);

    // Only a plain address is looked up. Some databases read an accent, or a character that
    // doesn't show, as nothing: the right password with such a spelling signs nobody in.
    for spelled in [
        "\u{e1}da@example.test",
        "ada@example.test\u{200b}",
        "ada@ex\u{e4}mple.test",
    ] {
        app.post("/admin/login")
            .from("/admin/login")
            .form(login_form(spelled, PASSWORD))
            .await
            .assert_guest();
    }

    // Capitals in the typed address don't open a second count for the same account.
    for _ in 0..5 {
        app.post("/admin/login")
            .from("/admin/login")
            .form(login_form("ada@example.test", "wrong"))
            .await
            .assert_guest();
    }
    let limited = app
        .post("/admin/login")
        .from("/admin/login")
        .form(login_form("ADA@EXAMPLE.TEST", PASSWORD))
        .await;
    limited.assert_guest();
    assert!(
        refusal(&limited).contains("Too many login attempts"),
        "{}",
        refusal(&limited)
    );

    Ok(())
}

#[laravel::test(app = create)]
async fn only_a_plain_admin_page_is_returned_to_after_signing_in(app: Application) -> laravel::Result<()> {
    let ada = account("Ada", true).await?;
    let long = format!("/admin/{}", "a".repeat(600));

    for (asked, kept) in [
        ("/admin/users", Some("/admin/users")),
        ("/admin/users/7/edit", Some("/admin/users/7/edit")),
        ("/admin/%2e%2e/new", None),
        ("/admin/%2E%2E/new", None),
        ("/admin/x%20y", None),
        ("/admin/x%2Fy/new", None),
        (long.as_str(), None),
    ] {
        let guest = app.get(asked).await;
        guest.assert_redirect_to("/admin/login");
        assert_eq!(
            guest.session("admin.intended").and_then(Value::as_str),
            kept,
            "what is kept of {asked}"
        );
        let signed_in = app
            .post("/admin/login")
            .with_cookies_from(&guest)
            .form(login_form(&ada.email, PASSWORD))
            .await;
        signed_in.assert_redirect_to(kept.unwrap_or("/admin"));
        app.post("/admin/logout").with_cookies_from(&signed_in).await;
    }

    // The path is judged again when it is used: one that got into the session some other way,
    // from the application's own pages or an older version, is not followed either.
    for planted in [
        "/admin/%2e%2e/new",
        "/elsewhere",
        "//evil.example",
        "https://evil.example/admin",
        "/admin/../account",
        "/administrator",
        long.as_str(),
    ] {
        let signed_in = app
            .post("/admin/login")
            .with_session(serde_json::json!({ "admin.intended": planted }))
            .form(login_form(&ada.email, PASSWORD))
            .await;
        signed_in.assert_redirect_to("/admin").assert_authenticated_as(&ada);
    }
    app.post("/admin/login")
        .with_session(serde_json::json!({ "admin.intended": "/admin/roles" }))
        .form(login_form(&ada.email, PASSWORD))
        .await
        .assert_redirect_to("/admin/roles");

    Ok(())
}

fn with_the_hosts_own_sign_in() -> Application {
    bare().with_env("ADMIN_LOGIN", "/login").create()
}

/// With a sign-in page of the application's own, that page is the one way in.
#[laravel::test(app = with_the_hosts_own_sign_in)]
async fn an_application_can_keep_its_own_sign_in_as_the_one_way_in(app: Application) -> laravel::Result<()> {
    let ada = account("Ada", true).await?;

    app.get("/admin").await.assert_redirect_to("/login");
    app.get("/admin/users").await.assert_redirect_to("/login");
    // The admin has no sign-in page: its address is one more admin page a guest can't see.
    app.get("/admin/login").await.assert_redirect_to("/login");
    let posted = app.post("/admin/login").form(login_form(&ada.email, PASSWORD)).await;
    posted.assert_redirect_to("/login").assert_guest();
    app.get("/admin")
        .with_cookies_from(&posted)
        .await
        .assert_redirect_to("/login");

    // Signed in by the application, the administrator is let in, finds no page at that address,
    // and is sent to the application's page on signing out.
    app.get("/admin").acting_as(&ada).await.assert_ok();
    app.get("/admin/login").acting_as(&ada).await.assert_not_found();
    let nothing = app
        .post("/admin/login")
        .acting_as(&ada)
        .form(login_form(&ada.email, PASSWORD))
        .await;
    assert!(nothing.status().is_client_error(), "got {}", nothing.status());
    app.post("/admin/logout")
        .acting_as(&ada)
        .await
        .assert_redirect_to("/login")
        .assert_guest();

    Ok(())
}

#[laravel::test]
async fn a_sign_in_page_that_is_not_a_plain_path_stops_the_application_from_starting() {
    for login in [
        "login",
        "//evil.example",
        "https://evil.example/login",
        "/login?next=x",
        "/a//b",
        "/a/../b",
        "/",
    ] {
        let booted = bare().with_env("ADMIN_LOGIN", login).create().boot().await;
        assert!(booted.is_err(), "`{login}` was accepted");
    }
    assert!(
        bare()
            .with_env("ADMIN_LOGIN", "/account/sign-in")
            .create()
            .boot()
            .await
            .is_ok()
    );
}

/// A rule of the application's own, such as a second factor not yet passed.
struct Closed;

impl Middleware for Closed {
    async fn handle(&self, _: Request, _: Next) -> laravel::Result<Response> {
        laravel::abort!(451)
    }
}

fn with_a_rule_of_its_own() -> Application {
    base()
        .with_auth(|auth, _| {
            auth.session::<laravel::model::Users<Account>>();
        })
        .with_providers(|providers| {
            providers.add(otwdesign_admin::service_provider::<Account>().middleware(Closed));
        })
        .with_routing(|routing, _| {
            routing.web(|route| {
                route.get("/", async || "The site's own home page.");
            });
        })
        .create()
}

/// The admin's routes sit outside the `web` group, so the application hands the admin what it
/// wants asked there, and it is asked on every admin route.
#[laravel::test(app = with_a_rule_of_its_own)]
async fn the_applications_own_middleware_runs_on_every_admin_route(app: Application) -> laravel::Result<()> {
    let ada = account("Ada", true).await?;
    let form = login_form(&ada.email, PASSWORD);

    assert_eq!(app.get("/admin/login").await.status().as_u16(), 451);
    let posted = app.post("/admin/login").form(form).await;
    assert_eq!(posted.status().as_u16(), 451);
    posted.assert_guest();
    assert_eq!(app.get("/admin").await.status().as_u16(), 451);
    for path in [
        "/admin",
        "/admin/users",
        "/admin/users/new",
        "/admin/roles",
        "/admin/packages",
    ] {
        assert_eq!(app.get(path).acting_as(&ada).await.status().as_u16(), 451, "{path}");
    }
    let saved = app
        .post("/admin/users")
        .acting_as(&ada)
        .form([("values[name]", "Mallory")])
        .await;
    assert_eq!(saved.status().as_u16(), 451);
    assert_eq!(
        app.post("/admin/users/bulk").acting_as(&ada).await.status().as_u16(),
        451
    );
    assert_eq!(app.post("/admin/logout").acting_as(&ada).await.status().as_u16(), 451);
    assert_eq!(Account::query().count().await?, 1, "nothing was added");
    // The admin's answers still carry its headers, and the site's own pages are not the admin's.
    assert_eq!(
        app.get("/admin/login").await.header("cache-control"),
        Some("no-store, private")
    );
    app.get("/").await.assert_ok();

    Ok(())
}

#[laravel::test]
async fn the_admin_does_not_start_on_sessions_that_signing_out_cannot_end() {
    // The framework's default driver outside of tests keeps the session in the cookie alone.
    let refused = bare()
        .with_envs([("ADMIN_COOKIE_SESSIONS", "false"), ("SESSION_DRIVER", "cookie")])
        .create()
        .boot()
        .await;
    let said = refused.err().map(|error| error.to_string()).unwrap_or_default();
    assert!(
        said.contains("SESSION_DRIVER") && said.contains("ADMIN_COOKIE_SESSIONS"),
        "{said}"
    );

    // A store on the server is fine, and so is an application that says it accepts the cookie.
    for driver in ["database", "file"] {
        let booted = bare()
            .with_envs([("ADMIN_COOKIE_SESSIONS", "false"), ("SESSION_DRIVER", driver)])
            .create()
            .boot()
            .await;
        assert!(
            booted.is_ok(),
            "{driver}: {:?}",
            booted.err().map(|error| error.to_string())
        );
    }
    let accepted = bare()
        .with_envs([("ADMIN_COOKIE_SESSIONS", "true"), ("SESSION_DRIVER", "cookie")])
        .create()
        .boot()
        .await;
    assert!(accepted.is_ok());
}

#[laravel::test]
async fn the_admin_does_not_live_where_its_own_files_are_served() {
    for path in ["vendor", "vendor/admin", "vendor/x/y"] {
        let booted = bare().with_env("ADMIN_PATH", path).create().boot().await;
        let said = booted.err().map(|error| error.to_string()).unwrap_or_default();
        assert!(said.contains("vendor"), "`{path}` was accepted: {said}");
    }
    let app = bare().with_env("ADMIN_PATH", "my/vendor").create();
    app.get("/my/vendor/login").await.assert_ok();
}
