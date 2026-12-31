//! What every answer from the admin carries, what a sign-in is held to, and what the
//! application decides about the way in.

mod common;

use std::net::IpAddr;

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
    for alone in ["/admin/login/lost-password", "/admin/login/new-password"] {
        assert_kept_to_itself(&app.get(alone).await, alone);
    }
    for (asked, field) in [
        ("/admin/login/lost-password", "email"),
        ("/admin/login/new-password/link", "link"),
        ("/admin/login/new-password", "link"),
    ] {
        let answer = app.post(asked).form([(field, "ada@example.test")]).await;
        assert!(answer.status().as_u16() < 400, "{asked}");
        assert_kept_to_itself(&answer, asked);
    }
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
    let missing = app.get("/admin/users/987654/edit").with_cookies_from(&ada).await;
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
    // Both are asked for under a name that isn't this machine's, so they differ in nothing else.
    let honest = app.get("/admin/login").header("host", "admin.example.test").await;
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

/// A host behind a proxy it has named, so that a request can say which client it comes from.
fn behind_a_proxy() -> Application {
    bare()
        .with_middleware(|middleware, _| {
            middleware.trust_proxies(["127.0.0.1", "0.0.0.0"]);
        })
        .create()
}

/// One sign-in try from the client at `address`.
async fn try_from(app: &Application, address: &str, email: &str, password: &str) -> TestResponse {
    app.post("/admin/login")
        .from("/admin/login")
        .header("x-forwarded-for", address)
        .form(login_form(email, password))
        .await
}

const LOOKED_AT: &str = "These credentials do not match";
const TOO_MANY: &str = "Too many login attempts";

/// The limit is Laravel's own: five tries a minute on one address from one client. A client that
/// types many addresses is held to that on each, and to nothing across them: a count shared by
/// everyone at one address would let any one of them shut the others out.
#[laravel::test(app = behind_a_proxy)]
async fn a_client_gets_five_tries_a_minute_on_each_address_it_types(app: Application) -> laravel::Result<()> {
    let ada = account("Ada", true).await?;
    let eve = account("Eve", true).await?;

    for attempt in 0..5 {
        let wrong = try_from(&app, "203.0.113.50", &ada.email, "a guess").await;
        wrong.assert_guest();
        assert!(
            refusal(&wrong).contains(LOOKED_AT),
            "try {attempt}: {}",
            refusal(&wrong)
        );
    }
    // The sixth isn't looked at, right password or not, in whatever capitals.
    for typed in [ada.email.clone(), ada.email.to_uppercase()] {
        let sixth = try_from(&app, "203.0.113.50", &typed, PASSWORD).await;
        sixth.assert_guest();
        assert!(refusal(&sixth).contains(TOO_MANY), "{}", refusal(&sixth));
    }
    // The count is of that address from that client, and of nothing else.
    try_from(&app, "203.0.113.50", &eve.email, PASSWORD)
        .await
        .assert_redirect_to("/admin")
        .assert_authenticated_as(&eve);
    try_from(&app, "203.0.113.51", &ada.email, PASSWORD)
        .await
        .assert_redirect_to("/admin")
        .assert_authenticated_as(&ada);
    // Thirty other addresses from the first client are each looked at.
    for attempt in 0..30 {
        let email = format!("nobody{attempt}@example.test");
        let wrong = try_from(&app, "203.0.113.50", &email, "a guess").await;
        assert!(
            refusal(&wrong).contains(LOOKED_AT),
            "try {attempt}: {}",
            refusal(&wrong)
        );
    }

    Ok(())
}

/// What "five a minute" is with the framework's limiter, as the README says it: five tries at
/// once, and then one more every twelve seconds, which is five in a minute and never six at
/// once. A try that is refused spends nothing.
#[laravel::test(app = create)]
async fn five_a_minute_is_five_at_once_and_then_one_every_twelve_seconds(app: Application) -> laravel::Result<()> {
    let ada = account("Ada", true).await?;
    let looked_at = async |app: &Application| {
        let wrong = try_from(app, "203.0.113.60", &ada.email, "a guess").await;
        refusal(&wrong).contains(LOOKED_AT)
    };

    for attempt in 0..5 {
        assert!(looked_at(&app).await, "try {attempt}");
    }
    assert!(!looked_at(&app).await, "a sixth at once");
    // Eleven seconds on there is none yet, and asking spent nothing.
    app.travel(11.seconds());
    assert!(!looked_at(&app).await, "after eleven seconds");
    app.travel(2.seconds());
    assert!(looked_at(&app).await, "after thirteen seconds: one more");
    assert!(!looked_at(&app).await, "and one only");
    // So in the minute after its first five a client has five more, one at a time.
    let mut more = 0;
    for _ in 0..5 {
        app.travel(12.seconds());
        if looked_at(&app).await {
            more += 1;
        }
        assert!(!looked_at(&app).await, "one at a time");
    }
    assert_eq!(more, 5);
    // Left alone for a minute, it has its five at once again.
    app.travel(61.seconds());
    for attempt in 0..5 {
        assert!(looked_at(&app).await, "try {attempt} after a minute's rest");
    }
    assert!(!looked_at(&app).await);

    Ok(())
}

/// A right password clears the count, so a person who mistypes now and then is never held up.
#[laravel::test(app = behind_a_proxy)]
async fn a_right_password_starts_the_count_again(app: Application) -> laravel::Result<()> {
    let ada = account("Ada", true).await?;

    for _ in 0..3 {
        for _ in 0..4 {
            try_from(&app, "203.0.113.50", &ada.email, "a guess")
                .await
                .assert_guest();
        }
        try_from(&app, "203.0.113.50", &ada.email, PASSWORD)
            .await
            .assert_authenticated_as(&ada);
    }

    Ok(())
}

/// How a sign-in try says which client it comes from: on a connection of its own, or in the
/// header that a proxy the application has named writes.
#[derive(Clone, Copy, Debug)]
enum Way {
    Straight,
    ThroughTheProxy,
}

impl Way {
    async fn try_from(self, app: &Application, address: &str, email: &str, password: &str) -> TestResponse {
        match self {
            Self::Straight => {
                let peer: IpAddr = address.parse().expect("an address");
                app.post("/admin/login")
                    .from("/admin/login")
                    .with_ip(peer)
                    .form(login_form(email, password))
                    .await
            }
            Self::ThroughTheProxy => try_from(app, address, email, password).await,
        }
    }
}

/// On IPv6 a client is its /64, as Laravel's own sign-in counts it. One line holds a whole /64,
/// so whoever counts single addresses gives it five tries at each of them: it is held here
/// though every try comes from another address. On IPv4 a client is its address.
#[laravel::test(app = behind_a_proxy)]
async fn an_ipv6_network_has_one_count_of_tries_and_an_ipv4_address_has_its_own(
    app: Application,
) -> laravel::Result<()> {
    for (way, name) in [(Way::Straight, "Ada"), (Way::ThroughTheProxy, "Eve")] {
        let theirs = account(name, true).await?;
        // Five tries, each from its own spelling of one client; one more by the same client; and
        // clients beside it, whose tries are untouched.
        for (tries, sixth, others) in [
            (
                [
                    "2001:db8:7:1::1",
                    "2001:db8:7:1::2",
                    "2001:db8:7:1:a:b:c:d",
                    "2001:db8:7:1:8000::",
                    "2001:db8:7:1::cb00:7132",
                ],
                "2001:db8:7:1:ffff:ffff:ffff:ffff",
                ["2001:db8:7:2::1", "2001:db8:7::1"],
            ),
            (
                // An IPv4 address is one client however it is written.
                [
                    "203.0.113.60",
                    "::ffff:203.0.113.60",
                    "203.0.113.60",
                    "::ffff:cb00:713c",
                    "203.0.113.60",
                ],
                "::ffff:203.0.113.60",
                ["203.0.113.61", "::ffff:203.0.113.59"],
            ),
        ] {
            for from in tries {
                let wrong = way.try_from(&app, from, &theirs.email, "a guess").await;
                wrong.assert_guest();
                assert!(
                    refusal(&wrong).contains(LOOKED_AT),
                    "{way:?}, {from}: {}",
                    refusal(&wrong)
                );
            }
            let over = way.try_from(&app, sixth, &theirs.email, PASSWORD).await;
            over.assert_guest();
            assert!(
                refusal(&over).contains(TOO_MANY),
                "{way:?}, {sixth}: {}",
                refusal(&over)
            );
            for other in others {
                way.try_from(&app, other, &theirs.email, PASSWORD)
                    .await
                    .assert_redirect_to("/admin")
                    .assert_authenticated_as(&theirs);
            }
        }
    }

    Ok(())
}

/// A server that has IPv6 only gets its IPv4 visitors through a translator, all of them in one
/// /64 (`64:ff9b::/96`). Each is still the IPv4 address it came from, or five wrong tries by any
/// one of them would keep an account from all the others.
#[laravel::test(app = behind_a_proxy)]
async fn visitors_behind_one_translator_have_a_count_each(app: Application) -> laravel::Result<()> {
    for (way, name) in [(Way::Straight, "Ada"), (Way::ThroughTheProxy, "Eve")] {
        let theirs = account(name, true).await?;

        // One visitor, by both spellings of the translated address and by the address itself.
        for from in [
            "64:ff9b::203.0.113.70",
            "64:ff9b::cb00:7146",
            "203.0.113.70",
            "64:ff9b::203.0.113.70",
            "203.0.113.70",
        ] {
            let wrong = way.try_from(&app, from, &theirs.email, "a guess").await;
            assert!(
                refusal(&wrong).contains(LOOKED_AT),
                "{way:?}, {from}: {}",
                refusal(&wrong)
            );
        }
        let over = way
            .try_from(&app, "64:ff9b::203.0.113.70", &theirs.email, PASSWORD)
            .await;
        over.assert_guest();
        assert!(refusal(&over).contains(TOO_MANY), "{way:?}: {}", refusal(&over));

        // Another visitor through the same translator.
        way.try_from(&app, "64:ff9b::203.0.113.71", &theirs.email, PASSWORD)
            .await
            .assert_redirect_to("/admin")
            .assert_authenticated_as(&theirs);

        // Beside the translator's own range, /64 by /64 as everywhere: one count.
        for last in 1..=5 {
            let wrong = way
                .try_from(&app, &format!("64:ff9b:0:1::{last}"), &theirs.email, "a guess")
                .await;
            assert!(refusal(&wrong).contains(LOOKED_AT), "{way:?}: {}", refusal(&wrong));
        }
        let over = way.try_from(&app, "64:ff9b:0:1::6", &theirs.email, PASSWORD).await;
        assert!(refusal(&over).contains(TOO_MANY), "{way:?}: {}", refusal(&over));
    }

    Ok(())
}

/// An application may serve pages of its own on the admin's address shapes by other methods.
/// The admin leaves those methods alone: the application starts, and its pages answer. A method
/// nobody serves, and `OPTIONS`, are the framework's to answer, and store nothing for a guest.
#[laravel::test]
async fn the_admin_takes_no_address_by_a_method_it_does_not_serve() -> laravel::Result<()> {
    use otwdesign_admin::RegistersAdmin;

    let app = bare()
        .with_services(|app| {
            app.admin().routes(|route| {
                route.delete("/{thing}", async || "the host's delete");
                route.patch("/{model}/{id}/edit", async || "the host's patch");
                route.post("/{model}/new", async || "the host's post");
            });
        })
        .create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;

        for (method, path, body) in [
            ("DELETE", "/admin/users", "the host's delete"),
            ("PATCH", "/admin/users/1/edit", "the host's patch"),
            ("POST", "/admin/users/new", "the host's post"),
        ] {
            let asked = laravel::http::Method::from_bytes(method.as_bytes()).expect("a method");
            let answer = app.request(asked, path).with_cookies_from(&session).await;
            answer.assert_ok();
            assert_eq!(answer.text(), body, "{method} {path}");
        }
        // The admin's own pages on the same addresses are as they were.
        app.get("/admin/users").with_cookies_from(&session).await.assert_ok();
        // A method nobody serves: refused, with no session started and no cookie set for a guest.
        for (method, path) in [
            ("DELETE", "/admin"),
            ("PATCH", "/admin/login"),
            ("PUT", "/admin/logout"),
        ] {
            let asked = laravel::http::Method::from_bytes(method.as_bytes()).expect("a method");
            let answer = app.request(asked, path).await;
            assert_eq!(answer.status().as_u16(), 405, "{method} {path}");
            assert!(answer.headers().get("set-cookie").is_none(), "{method} {path}");
        }
        // `OPTIONS` is the framework's to answer too, in front of the admin's middleware: it
        // says which methods an address is served by, the host's among them, to anyone.
        for (path, allowed) in [
            ("/admin/users/1/edit", "GET, HEAD, PATCH, PUT"),
            ("/admin/login", "DELETE, GET, HEAD, POST"),
            ("/admin/logout", "DELETE, GET, HEAD, POST"),
            // Any name at all is answered as a list's address is.
            ("/admin/nothing-by-this-name", "DELETE, GET, HEAD, POST"),
        ] {
            let answer = app.request(laravel::http::Method::OPTIONS, path).await;
            assert_eq!(answer.status().as_u16(), 200, "OPTIONS {path}");
            assert_eq!(answer.header("allow"), Some(allowed), "OPTIONS {path}");
            assert!(answer.headers().get("set-cookie").is_none(), "OPTIONS {path}");
        }
        // An address of a shape nothing serves is a bare `404`.
        let nowhere = app
            .request(laravel::http::Method::OPTIONS, "/admin/no/such/page/at/all")
            .await;
        nowhere.assert_not_found();
        assert!(nowhere.headers().get("set-cookie").is_none());
        // None of these is the admin's answer, so none carries the admin's headers.
        assert!(nowhere.headers().get("content-security-policy").is_none());

        Ok(())
    })
    .await
}

/// Everything a response says of the session and the browser's cookies: what a sign-in that is
/// refused must not differ in, whatever it was refused for.
fn told(response: &TestResponse) -> (u16, Option<String>, Vec<String>, String) {
    let mut cookies: Vec<String> = response
        .headers()
        .get_all("set-cookie")
        .iter()
        .filter_map(|cookie| cookie.to_str().ok())
        .filter_map(|cookie| cookie.split('=').next())
        .map(str::to_owned)
        .collect();
    cookies.sort();

    (
        response.status().as_u16(),
        response.header("location").map(str::to_owned),
        cookies,
        refusal(response),
    )
}

/// An account that may not enter is refused before a session is opened for it. Its right
/// password is answered as a wrong one is, in every part of the answer, and counted as one.
#[laravel::test(app = create)]
async fn a_right_password_that_may_not_enter_is_answered_as_a_wrong_one(app: Application) -> laravel::Result<()> {
    let eve = account("Eve", false).await?;
    let token = || async { named("Eve").await.map(|account| account.remember_token) };
    let before = token().await?;

    for remember in [false, true] {
        let form = |password: &'static str| {
            let mut form = vec![("email", eve.email.clone()), ("password", password.to_owned())];
            if remember {
                form.push(("remember", "true".to_owned()));
            }
            form
        };
        let wrong = app.post("/admin/login").form(form("not the password")).await;
        let right = app.post("/admin/login").form(form(PASSWORD)).await;
        right.assert_guest();
        assert_eq!(told(&right), told(&wrong), "remember {remember:?}");
        assert!(told(&right).3.contains(LOOKED_AT));
        app.get("/admin")
            .with_cookies_from(&right)
            .await
            .assert_redirect_to("/admin/login");
    }
    assert_eq!(token().await?, before, "her remember token was left alone");
    // Four tries so far. The fifth is looked at and the sixth is not: right ones count too.
    let fifth = app.post("/admin/login").form(login_form(&eve.email, PASSWORD)).await;
    assert!(refusal(&fifth).contains(LOOKED_AT), "{}", refusal(&fifth));
    let sixth = app.post("/admin/login").form(login_form(&eve.email, PASSWORD)).await;
    assert!(refusal(&sixth).contains(TOO_MANY), "{}", refusal(&sixth));

    Ok(())
}

fn with_wildcards() -> Application {
    bare()
        .with_config(|config, _| {
            config
                .section_mut::<spatie_permission::PermissionConfig>()
                .enable_wildcard_permission = true;
        })
        .create()
}

/// Whether an account may enter is Spatie's to answer, and Spatie's answer can be an error: a
/// stored permission its wildcard reader can't read. Such an account is refused like any other
/// that may not enter, with no session opened, and never let in for want of an answer.
#[laravel::test(app = with_wildcards)]
async fn an_account_whose_capabilities_cannot_be_read_is_refused(app: Application) -> laravel::Result<()> {
    // She holds no role: nothing answers for her before the unreadable permission is reached.
    let ada = account("Eve", false).await?;
    let registrar = laravel::resolve::<spatie_permission::PermissionRegistrar>().await?;
    let model_type = registrar.for_model(&ada)?.subject().model_type.clone();
    laravel::db::table("permissions")
        .insert(laravel::db::values! { name: "a..b", guard_name: "web" })
        .await?;
    let unreadable: i64 = laravel::db::table("permissions")
        .filter(laravel::db::col("name").eq("a..b"))
        .value("id")
        .await?
        .expect("the permission was stored");
    laravel::db::table("model_has_permissions")
        .insert(laravel::db::values! { permission_id: unreadable, model_type: model_type, model_id: ada.id })
        .await?;
    registrar.forget_cached_permissions().await?;

    let wrong = app
        .post("/admin/login")
        .form(login_form(&ada.email, "not the password"))
        .await;
    let right = app.post("/admin/login").form(login_form(&ada.email, PASSWORD)).await;
    right.assert_guest();
    assert_eq!(told(&right), told(&wrong));
    app.get("/admin")
        .with_cookies_from(&right)
        .await
        .assert_redirect_to("/admin/login");

    Ok(())
}

/// The remember cookie is set for someone who asks for it, and for nobody else.
#[laravel::test(app = create)]
async fn a_person_is_remembered_only_when_they_ask(app: Application) -> laravel::Result<()> {
    let ada = account("Ada", true).await?;
    let sign_in = |remember: bool| {
        let mut form = vec![("email", ada.email.as_str()), ("password", PASSWORD)];
        if remember {
            form.push(("remember", "true"));
        }
        app.post("/admin/login").form(form)
    };
    let remembers = |response: &TestResponse| told(response).2.iter().any(|cookie| cookie.starts_with("remember_"));

    let plain = sign_in(false).await;
    plain.assert_authenticated_as(&ada);
    assert!(!remembers(&plain), "{:?}", told(&plain).2);
    let asked = sign_in(true).await;
    asked.assert_authenticated_as(&ada);
    assert!(remembers(&asked), "{:?}", told(&asked).2);

    Ok(())
}

/// A browser can encrypt only on a page it calls secure. Anywhere else the admin doesn't ask it
/// to, since its page stops working when it is asked and can't.
#[laravel::test(app = behind_a_proxy)]
async fn pages_are_encrypted_only_where_the_browser_can(app: Application) -> laravel::Result<()> {
    let shown = |host: &'static str, scheme: Option<&'static str>| {
        let mut request = app.get("/admin/login").header("host", host);
        if let Some(scheme) = scheme {
            request = request.header("x-forwarded-proto", scheme);
        }
        async move { page_object(&request.await.text())["encryptHistory"].clone() }
    };

    assert_eq!(shown("localhost", None).await, true);
    assert_eq!(shown("127.0.0.1:8000", None).await, true);
    assert_eq!(shown("admin.example.test", Some("https")).await, true);
    assert_ne!(shown("admin.example.test", None).await, true, "plain HTTP under a name");
    assert_ne!(shown("192.168.1.9:8000", None).await, true, "plain HTTP on the network");

    Ok(())
}

/// An application can say which headers it believes of its proxies. The README names the two that
/// the admin needs among them: without the first every visitor is the proxy and has the tries of
/// all, and without the second every page came over plain HTTP.
#[laravel::test]
async fn a_named_proxy_is_believed_about_the_visitor_and_the_scheme() -> laravel::Result<()> {
    const ADDRESS: &str = "X-Forwarded-For";
    const SCHEME: &str = "X-Forwarded-Proto";

    for believed in [&[ADDRESS, SCHEME][..], &[SCHEME], &[ADDRESS]] {
        let app = bare()
            .with_middleware(move |middleware, _| {
                middleware.trust_proxies(["127.0.0.1", "0.0.0.0"]);
                middleware.trust_forwarded_headers(believed);
            })
            .create();
        app.scope(async || {
            let ada = account("Ada", true).await?;
            for _ in 0..5 {
                let wrong = try_from(&app, "203.0.113.50", &ada.email, "a guess").await;
                assert!(refusal(&wrong).contains(LOOKED_AT), "{believed:?}: {}", refusal(&wrong));
            }
            let other = try_from(&app, "203.0.113.51", &ada.email, PASSWORD).await;
            if believed.contains(&ADDRESS) {
                other.assert_redirect_to("/admin").assert_authenticated_as(&ada);
            } else {
                assert!(refusal(&other).contains(TOO_MANY), "{believed:?}: {}", refusal(&other));
            }
            let page = app
                .get("/admin/login")
                .header("host", "admin.example.test")
                .header("x-forwarded-proto", "https")
                .await;
            let is_secure = page_object(&page.text())["encryptHistory"] == true;
            assert_eq!(is_secure, believed.contains(&SCHEME), "{believed:?}");

            Ok::<_, laravel::Error>(())
        })
        .await?;
    }

    Ok(())
}

/// A session that ended on the server, and a person whose capability to enter was taken: the
/// browser is told to throw its history key away, and to load the next page afresh.
#[laravel::test(app = create)]
async fn a_session_that_ended_leaves_nothing_in_the_browser(app: Application) -> laravel::Result<()> {
    let eve = account("Eve", false).await?;
    let version = admin_version(&app).await;
    let visit = |path: &'static str| {
        app.get(path)
            .header("x-inertia", "true")
            .header("x-inertia-version", &version)
    };

    // No session: the open page is told to load the sign-in page as a new document.
    let ended = visit("/admin/users").await;
    assert_eq!(ended.status().as_u16(), 409);
    assert_eq!(ended.header("x-inertia-location"), Some("/admin/login"));
    let next = visit("/admin/login").with_cookies_from(&ended).await;
    assert_eq!(next.json()["clearHistory"], true);
    // Signed in, and no longer let in: the open page is told to load the refusal as a new
    // document, which clears the history too. Drawn into the open page, it would leave that
    // page's document, and what it showed, one step back.
    let refused = visit("/admin/users").acting_as(&eve).await;
    assert_eq!(refused.status().as_u16(), 409);
    assert_eq!(refused.header("x-inertia-location"), Some("/admin/users"));
    let document = app
        .get("/admin/users")
        .acting_as(&eve)
        .with_cookies_from(&refused)
        .await;
    document.assert_forbidden();
    assert_eq!(page_object(&document.text())["clearHistory"], true);
    // A change that is refused is refused where it stands: there is nothing to load.
    app.post("/admin/users/bulk")
        .header("x-inertia", "true")
        .header("x-inertia-version", &version)
        .acting_as(&eve)
        .await
        .assert_forbidden();
    // Signing out is a new document as well.
    account("Ada", true).await?;
    let session = enter(&app, "Ada").await;
    let signed_out = app
        .post("/admin/logout")
        .header("x-inertia", "true")
        .header("x-inertia-version", &version)
        .with_cookies_from(&session)
        .await;
    assert_eq!(signed_out.status().as_u16(), 409);
    assert_eq!(signed_out.header("x-inertia-location"), Some("/admin/login"));

    Ok(())
}

/// A redirect to this site is named by path, whatever host the request claimed: the framework's
/// own, back to a form that was refused, included.
#[laravel::test(app = create)]
async fn a_redirect_never_carries_the_host_a_request_claims(app: Application) -> laravel::Result<()> {
    let ada = account("Ada", true).await?;
    let session = enter(&app, "Ada").await;

    let failed = app
        .post("/admin/login")
        .header("host", "evil.example")
        .form(login_form(&ada.email, "a guess"))
        .await;
    assert_eq!(failed.header("location"), Some("/admin/login"));
    let misshapen = app
        .post("/admin/accounts/bulk")
        .header("host", "evil.example")
        .header("origin", "http://evil.example")
        .with_cookies_from(&session)
        .form([("action[]", "delete"), ("ids", "7")])
        .await;
    let location = misshapen.header("location").unwrap_or_default();
    assert!(location.starts_with('/') && !location.contains("evil"), "{location}");

    // Taking this site's name off the front of an address must not leave another site's: the
    // framework sends a refused form back to wherever the request says it came from.
    for came_from in [
        "http://localhost//evil.example/x",
        "http://localhost/\\evil.example/x",
        "http://localhost///evil.example",
        // A browser drops tabs from an address before it reads it: these are the ones above.
        "http://localhost/\t/evil.example/x",
        "http://localhost/\t\\evil.example/x",
        "http://localhost/\t\t//evil.example",
    ] {
        let back = app
            .post("/admin/login")
            .header("referer", came_from)
            .form(login_form(&ada.email, "a guess"))
            .await;
        // The answer as a browser reads it, with what it drops dropped.
        let location: String = back
            .header("location")
            .unwrap_or_default()
            .chars()
            .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
            .collect();
        assert!(
            location.starts_with("http://localhost/")
                || (location.starts_with('/') && !location[1..].starts_with(['/', '\\'])),
            "{came_from:?} led to {location:?}"
        );
        assert!(
            !location.contains("//evil") && !location.contains("\\evil") || location.starts_with("http://localhost/"),
            "{location:?}"
        );
    }

    Ok(())
}

/// A page under the admin that isn't there is answered by the admin, like any that is: a guest
/// is sent to sign in, and the answer carries the admin's headers.
#[laravel::test(app = create)]
async fn a_page_that_is_not_there_is_still_the_admins_to_answer(app: Application) -> laravel::Result<()> {
    account("Ada", true).await?;
    let session = enter(&app, "Ada").await;

    for path in ["/admin/users/7/edit/more", "/admin/a/b/c/d", "/admin/users/new/x"] {
        let guest = app.get(path).await;
        guest.assert_redirect_to("/admin/login");
        assert_kept_to_itself(&guest, path);
        let signed_in = app.get(path).with_cookies_from(&session).await;
        signed_in.assert_not_found();
        assert_kept_to_itself(&signed_in, path);
    }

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

/// On PostgreSQL and SQLite two addresses that differ only in capitals are two accounts. Each
/// has its own count of tries: the holder of one can't use their own right password to give
/// whoever guesses at the other new tries. (MySQL and MariaDB read them as one address, and
/// hold one account by it.)
#[laravel::test(app = create)]
async fn two_accounts_whose_addresses_differ_in_capitals_do_not_share_tries(app: Application) -> laravel::Result<()> {
    if matches!(database().0.as_str(), "mysql" | "mariadb") {
        return Ok(());
    }
    account("Dev", true).await?;
    let twin = create!(Account {
        name: "Twin",
        email: "Dev@example.test",
        password: PASSWORD,
        staff: false,
    })
    .await?;
    twin.assign_role(SUBSCRIBER).await?;
    let try_at = async |address: &str, password: &str| {
        app.post("/admin/login")
            .from("/admin/login")
            .form(login_form(address, password))
            .await
    };

    // Four guesses at one, then the other's own sign-in, and again: the count is not started
    // again by it, and the sixth guess is not looked at.
    for _ in 0..4 {
        try_at("dev@example.test", "a guess").await.assert_guest();
    }
    let twins = try_at("Dev@example.test", PASSWORD).await;
    twins.assert_authenticated_as(&twin);
    // Nor by the twin typing their own password where a signed-in person is asked for it.
    app.post("/admin/confirm")
        .from("/admin/confirm")
        .with_cookies_from(&twins)
        .form([("password", PASSWORD)])
        .await
        .assert_redirect_to("/admin");
    try_at("dev@example.test", "a guess").await.assert_guest();
    let sixth = try_at("dev@example.test", PASSWORD).await;
    sixth.assert_guest();
    assert!(
        refusal(&sixth).contains("Too many login attempts"),
        "{}",
        refusal(&sixth)
    );
    // The twin's own tries are their own: used up by none of that.
    try_at("Dev@example.test", PASSWORD)
        .await
        .assert_authenticated_as(&twin);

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

    // No address of the admin opens a session on a password: the right one, sent as each form
    // that takes one would send it, leaves a guest a guest.
    for (method, path) in [
        ("POST", "/admin/login"),
        ("POST", "/admin/login/"),
        ("PUT", "/admin/login"),
        ("POST", "/admin/login?_method=POST"),
        ("POST", "/admin/confirm"),
        ("PUT", "/admin/profile"),
        ("POST", "/admin/users"),
        ("POST", "/admin"),
        ("POST", "/admin/logout"),
    ] {
        let form = [
            ("email", ada.email.clone()),
            ("password", PASSWORD.to_owned()),
            ("values[current_password]", format!("\"{PASSWORD}\"")),
            ("values[password]", format!("\"{PASSWORD}\"")),
        ];
        let sent = match method {
            "PUT" => app.put(path).form(form).await,
            _ => app.post(path).form(form).await,
        };
        assert!(!sent.status().is_success(), "{method} {path}: {}", sent.status());
        // An address the admin doesn't serve by that method is the framework's to answer, and
        // one with a slash after it is refused before a session is asked for: no session at all.
        if sent.status().as_u16() == 405 || path.ends_with('/') {
            assert!(sent.headers().get("set-cookie").is_none(), "{method} {path}");
        } else {
            sent.assert_guest();
        }
    }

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

/// With a sign-in page of the application's own, the admin has none. One named inside the admin
/// would send a guest round in a circle.
#[laravel::test]
async fn a_sign_in_page_inside_the_admin_stops_the_application_from_starting() {
    for login in ["/admin", "/admin/login", "/admin/logout", "/admin/users"] {
        let booted = bare().with_env("ADMIN_LOGIN", login).create().boot().await;
        let said = booted.expect_err(&format!("`{login}` was accepted")).to_string();
        assert!(said.contains("inside the admin"), "{said}");
    }
    assert!(
        bare()
            .with_env("ADMIN_LOGIN", "/administrator")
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
/// wants asked there, and it is asked on every admin route but the one that signs out.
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
    assert_eq!(Account::query().count().await?, 1, "nothing was added");
    // Signing out is the one thing the rule is not asked about: whoever it turns away can still
    // end the session it turns away.
    let out = app.post("/admin/logout").acting_as(&ada).await;
    assert_ne!(out.status().as_u16(), 451);
    out.assert_guest();
    assert_kept_to_itself(&out, "signing out");
    // The admin's answers still carry its headers, and the site's own pages are not the admin's.
    assert_eq!(
        app.get("/admin/login").await.header("cache-control"),
        Some("no-store, private")
    );
    app.get("/").await.assert_ok();

    Ok(())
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

/// The framework serves addresses of its own under these first segments. An admin under one of
/// them would hide what the framework serves there, or be hidden by it.
#[laravel::test]
async fn the_admin_does_not_live_under_a_first_segment_the_framework_serves() {
    for path in [
        "vendor",
        "_workflow",
        "_laravel",
        "_inertia",
        "broadcasting",
        "storage",
        "_workflow/admin",
        "storage/admin",
    ] {
        let booted = bare().with_env("ADMIN_PATH", path).create().boot().await;
        let said = booted.err().map(|error| error.to_string()).unwrap_or_default();
        assert!(
            said.contains("ADMIN_PATH") && said.contains("the framework serves"),
            "`{path}` was accepted: {said}"
        );
    }
    // Only the first segment is the framework's, and only those names.
    for path in [
        "site/storage",
        "my/_workflow",
        "storages",
        "workflow",
        "_admin",
        "broadcast",
    ] {
        let app = bare().with_env("ADMIN_PATH", path).create();
        app.get(format!("/{path}/login")).await.assert_ok();
    }
}

/// The admin can't see the application's own routes when it starts. Where the application
/// serves an address of its own under the admin's path, the framework's router decides: an
/// address spelled out is the application's, and one of a shape the admin serves by the same
/// method stops the application from starting.
#[laravel::test]
async fn an_address_of_the_applications_own_under_the_admins_path_is_the_routers_to_decide() -> laravel::Result<()> {
    let with_a_page = |shape: &'static str| {
        bare().with_env("ADMIN_PATH", "panel").with_routing(move |routing, _| {
            routing.web(move |route| {
                route.get(shape, async || "the application's own");
            });
        })
    };
    let app = with_a_page("/panel/logo.svg").create();
    assert_eq!(app.get("/panel/logo.svg").await.text(), "the application's own");
    app.get("/panel/login").await.assert_ok();

    let refused = with_a_page("/panel/{thing}").try_create();
    assert!(refused.is_err(), "two routes of one shape and method were taken");

    Ok(())
}

fn with_a_raised_limit() -> Application {
    base()
        .with_auth(|auth, _| {
            auth.session::<laravel::model::Users<Account>>();
        })
        .with_providers(|providers| {
            providers.add(
                otwdesign_admin::service_provider::<Account>()
                    .middleware(laravel::http::middleware::LimitBody::megabytes(8)),
            );
        })
        .create()
}

/// An application whose lists take long texts raises the limit on a request's body for the
/// admin, and that limit is for the forms of those lists. The admin's own small forms keep a
/// small one, each on its own route, where the framework looks first: a sign-in form with
/// megabytes in it is refused by its length, before anything of it is read, by anyone.
#[laravel::test(app = with_a_raised_limit)]
async fn the_admins_own_forms_keep_a_small_limit_whatever_the_application_raises(
    app: Application,
) -> laravel::Result<()> {
    let ada = account("Ada", true).await?;
    let megabytes = "x".repeat(7 * 1024 * 1024);
    let long = megabytes.as_str();

    // A stranger's sign-in: refused for its size, and not looked at. All five of this client's
    // tries are still there afterwards, four wrong passwords and the right one, so none of the
    // long ones was counted as a try.
    for _ in 0..8 {
        let posted = app
            .post("/admin/login")
            .form([("email", ada.email.as_str()), ("password", long)])
            .await;
        assert_eq!(posted.status().as_u16(), 413);
        assert!(
            posted.headers().get("set-cookie").is_none(),
            "no session was started for it"
        );
        // This refusal is the framework's, made by the length the body states, in front of
        // the admin's middleware: it carries none of the admin's headers, as the README says.
        assert!(posted.header("content-security-policy").is_none());
        assert_ne!(posted.header("cache-control"), Some("no-store, private"));
    }
    // Nor is a stranger's long body read at any other address under the admin's path, where the
    // limit is the one the application raised: it is refused before the forgery check looks
    // into it. A short one is answered as it was: a guest is sent to sign in.
    for (method, path) in [
        ("POST", "/admin/users"),
        ("POST", "/admin/accounts"),
        ("POST", "/admin/no-such-list"),
        ("PUT", "/admin/users/1/edit"),
        ("PUT", "/admin/accounts/1/edit"),
    ] {
        let asked = laravel::http::Method::from_bytes(method.as_bytes()).expect("a method");
        let refused = app.request(asked, path).form([("values[name]", long)]).await;
        assert_eq!(refused.status().as_u16(), 413, "{method} {path}");
        // This one is the admin's own, and carries its headers.
        assert_kept_to_itself(&refused, path);
    }
    app.post("/admin/users")
        .form([("values[name]", "short")])
        .await
        .assert_redirect_to("/admin/login");
    // A body that doesn't say how long it is may be any length: a guest's is refused as a long
    // one is, whatever is in it.
    let unsized_body = app
        .post("/admin/users")
        .header("transfer-encoding", "chunked")
        .form([("values[name]", "short")])
        .await;
    assert_eq!(unsized_body.status().as_u16(), 413);
    for _ in 0..4 {
        let wrong = app.post("/admin/login").form(login_form(&ada.email, "wrong")).await;
        assert!(refusal(&wrong).contains("do not match"), "{}", refusal(&wrong));
    }
    let session = enter(&app, "Ada").await;
    session.assert_redirect_to("/admin").assert_authenticated_as(&ada);
    // The same for the admin's other forms of a few fields, from someone signed in: a megabyte
    // in each of three fields, well inside what the application raised the limit to.
    let megabyte = &long[..1024 * 1024];
    for (method, path) in [
        ("POST", "/admin/confirm"),
        ("PUT", "/admin/profile"),
        ("POST", "/admin/logout"),
        ("POST", "/admin/users/bulk"),
        ("POST", "/admin/roles/bulk"),
    ] {
        let asked = laravel::http::Method::from_bytes(method.as_bytes()).expect("a method");
        let answer = app
            .request(asked, path)
            .with_cookies_from(&session)
            .form([("password", megabyte), ("values[name]", megabyte), ("action", megabyte)])
            .await;
        assert_eq!(answer.status().as_u16(), 413, "{method} {path}");
    }
    app.get("/admin").with_cookies_from(&session).await.assert_ok();
    // A list's own form is what the application raised the limit for: seven megabytes are
    // read there, and answered by the field's own rule.
    let added = app
        .post("/admin/users")
        .with_cookies_from(&session)
        .form([("values[name]", long), ("values[email]", "long@example.test")])
        .await;
    assert!(matches!(added.status().as_u16(), 302 | 303), "{}", added.status());
    // Someone signed in who may do nothing on that list is refused by the list, after the long
    // body was taken: only a guest's is refused unread.
    let sue = account_as("Sue", SUBSCRIBER).await?;
    let refused = app
        .post("/admin/users")
        .acting_as(&sue)
        .form([("values[name]", long)])
        .await;
    refused.assert_forbidden();
    // And it costs that person's request no query more than a short one does: who is signed in
    // is looked up once, wherever it is first asked.
    let queries = std::sync::Arc::new(std::sync::Mutex::new(0_usize));
    let counted = queries.clone();
    laravel::db::listen(move |_| *counted.lock().unwrap() += 1);
    let mut ran = Vec::new();
    for name in ["y".repeat(300), "y".repeat(100 * 1024)] {
        *queries.lock().unwrap() = 0;
        let refused = app
            .post("/admin/users")
            .with_cookies_from(&session)
            .form([("values[name]", name.as_str()), ("values[email]", "long@example.test")])
            .await;
        assert!(matches!(refused.status().as_u16(), 302 | 303), "{}", refused.status());
        ran.push(*queries.lock().unwrap());
    }
    assert!(
        ran[0] > 0 && ran[0] == ran[1],
        "a short body ran {} queries and a long one {}",
        ran[0],
        ran[1]
    );
    // Each of those forms still takes what it is for. A bulk action's is the longest: every
    // row of a full page ticked, each with the longest id there is, in letters that a form
    // spells with three characters to the byte.
    let ids: Vec<String> = (0..200)
        .map(|number| format!("{number:03}{}", "é".repeat(94)))
        .collect();
    assert_eq!(ids[0].len(), 191);
    let as_form: Vec<(&str, &str)> = std::iter::once(("action", "delete"))
        .chain(ids.iter().map(|id| ("ids[]", id.as_str())))
        .collect();
    for sent in [
        app.post("/admin/users/bulk").with_cookies_from(&session).form(as_form),
        app.post("/admin/users/bulk")
            .with_cookies_from(&session)
            .json(serde_json::json!({"action": "delete", "ids": ids})),
    ] {
        let answer = sent.await;
        assert!(matches!(answer.status().as_u16(), 302 | 303), "{}", answer.status());
    }
    app.put("/admin/profile")
        .with_cookies_from(&session)
        .form([("values[name]", "Ada L"), ("values[password]", "")])
        .await
        .assert_redirect_to("/admin/profile");
    assert_eq!(named("Ada L").await?.id, ada.id);

    Ok(())
}

/// A door of the admin's and a form sent to it: the method, the path, whether the sender is
/// signed in, and the form's fields.
type Door<'a> = (&'a str, &'a str, bool, Vec<(&'a str, &'a str)>);

/// A form the admin can't read is answered inside the admin, whatever door it was sent to and
/// wherever the request says it came from: back at the form it belongs to, or refused. Left to
/// the framework, such a form is sent back to the address its request names as where it came
/// from, which is the site's home page when it names none and anywhere at all when it names one.
#[laravel::test(app = create)]
async fn a_form_that_cannot_be_read_never_leads_out_of_the_admin(app: Application) -> laravel::Result<()> {
    let ada = account("Ada", true).await?;
    let session = enter(&app, "Ada").await;
    let id = ada.id.to_string();
    let edit = format!("/admin/users/{id}/edit");
    let doors: [Door<'_>; 16] = [
        (
            "POST",
            "/admin/login",
            false,
            vec![("email[]", "ada@example.test"), ("password", PASSWORD)],
        ),
        (
            "POST",
            "/admin/login",
            false,
            vec![("email", "ada@example.test"), ("password[now]", PASSWORD)],
        ),
        (
            "POST",
            "/admin/login",
            false,
            vec![
                ("email", "ada@example.test"),
                ("password", PASSWORD),
                ("remember", "perhaps"),
            ],
        ),
        (
            "POST",
            "/admin/login",
            false,
            vec![
                ("email", "ada@example.test"),
                ("password", PASSWORD),
                ("remember[]", "1"),
            ],
        ),
        ("POST", "/admin/confirm", true, vec![("password[]", PASSWORD)]),
        ("POST", "/admin/confirm", true, vec![("password[a][b]", PASSWORD)]),
        (
            "PUT",
            "/admin/profile",
            true,
            vec![("name[]", "Ada"), ("email", "ada@example.test")],
        ),
        (
            "PUT",
            "/admin/profile",
            true,
            vec![("name", "Ada"), ("email[x]", "ada@example.test")],
        ),
        ("POST", "/admin/users", true, vec![("values", "text")]),
        ("POST", "/admin/users", true, vec![("values[name][]", "Bo")]),
        ("PUT", edit.as_str(), true, vec![("values[name][first]", "Ada")]),
        (
            "PUT",
            edit.as_str(),
            true,
            vec![("seen[]", "x"), ("values[name]", "Ada")],
        ),
        ("POST", "/admin/roles", true, vec![("values[]", "text")]),
        (
            "POST",
            "/admin/users/bulk",
            true,
            vec![("action", "delete"), ("ids", "9")],
        ),
        (
            "POST",
            "/admin/roles/bulk",
            true,
            vec![("action[]", "delete"), ("ids[]", "9")],
        ),
        ("POST", "/admin/logout", true, vec![("anything[]", "at all")]),
    ];

    for (method, path, signed_in, form) in doors {
        for from in [None, Some("https://elsewhere.example/a/page"), Some("/")] {
            let asked = laravel::http::Method::from_bytes(method.as_bytes()).expect("a method");
            let mut request = app.request(asked, path).form(form.clone());
            if signed_in {
                request = request.with_cookies_from(&session);
            }
            if let Some(from) = from {
                request = request.header("referer", from);
            }
            let answer = request.await;
            let location = answer
                .headers()
                .get("location")
                .map(|location| location.to_str().unwrap_or_default().to_owned());
            match location {
                Some(location) => assert!(
                    location == "/admin" || location.starts_with("/admin/"),
                    "{method} {path} {form:?} from {from:?} leads to {location}"
                ),
                None => assert!(
                    answer.status().is_client_error(),
                    "{method} {path} {form:?} from {from:?}: {}",
                    answer.status()
                ),
            }
            assert_kept_to_itself(&answer, path);
        }
    }
    // Ada is still signed in, and still herself.
    let session = enter(&app, "Ada").await;
    app.get("/admin/users").with_cookies_from(&session).await.assert_ok();

    Ok(())
}

/// A rule of the application's about accounts: nobody who is signed in and not staff passes. It
/// stands for a second factor not yet passed, or a suspended account.
#[derive(Clone)]
struct StaffOnly;

impl Middleware for StaffOnly {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        let user: Option<Account> = request.user().await?;
        if user.is_some_and(|user| !user.staff) {
            laravel::abort!(451);
        }

        Ok(next.run(request).await)
    }
}

/// `GET /account`: a page of the site's own, for whoever is signed in to the site.
async fn own_page(request: Request) -> laravel::Result<String> {
    let user: Option<Account> = request.user().await?;

    Ok(user.map_or_else(|| "nobody".to_owned(), |user| user.name))
}

fn with_a_rule_about_accounts(login: Option<&str>) -> Application {
    let mut host = base()
        .with_auth(|auth, _| {
            auth.session::<laravel::model::Users<Account>>();
        })
        .with_providers(|providers| {
            providers.add(otwdesign_admin::service_provider::<Account>().middleware(StaffOnly));
        })
        .with_routing(|routing, _| {
            routing.web(|route| {
                route.get("/account", own_page);
            });
        });
    if let Some(login) = login {
        host = host.with_env("ADMIN_LOGIN", login);
    }

    host.create()
}

fn with_the_rule_and_the_admins_sign_in() -> Application {
    with_a_rule_about_accounts(None)
}

fn with_the_rule_and_its_own_sign_in() -> Application {
    with_a_rule_about_accounts(Some("/login"))
}

/// What the README says of a rule given as middleware: it guards the admin's pages, and is no
/// rule about who signs in. The admin's own sign-in opens the site's session on the password
/// alone, and the application's pages take that session.
#[laravel::test(app = with_the_rule_and_the_admins_sign_in)]
async fn a_rule_given_as_middleware_guards_the_admins_pages_and_not_its_sign_in(
    app: Application,
) -> laravel::Result<()> {
    // Not staff: the application's rule turns the account away.
    let sub = account_as("Sub", SUBSCRIBER).await?;

    let signed_in = app.post("/admin/login").form(login_form(&sub.email, PASSWORD)).await;
    signed_in.assert_redirect_to("/admin").assert_authenticated_as(&sub);
    // Every page of the admin is refused by the rule.
    for path in ["/admin", "/admin/profile"] {
        assert_eq!(
            app.get(path).with_cookies_from(&signed_in).await.status().as_u16(),
            451,
            "{path}"
        );
    }
    // The site's own page is not: the session is open.
    let own = app.get("/account").with_cookies_from(&signed_in).await;
    assert_eq!(own.text(), "Sub");
    // The account the rule turns away can end that session through the admin: signing out is
    // answered in front of the rule.
    let out = app.post("/admin/logout").with_cookies_from(&signed_in).await;
    assert_ne!(out.status().as_u16(), 451);
    let own = app.get("/account").with_cookies_from(&out).await;
    assert_eq!(own.text(), "nobody");
    // Without a session's own token it ends nothing: the forgery check still stands in front.
    let again = app.post("/admin/login").form(login_form(&sub.email, PASSWORD)).await;
    let forged = app
        .post("/admin/logout")
        .with_cookies_from(&again)
        .header("origin", "https://elsewhere.example")
        .header("sec-fetch-site", "cross-site")
        .await;
    assert_eq!(forged.status().as_u16(), 403);
    let own = app.get("/account").with_cookies_from(&again).await;
    assert_eq!(own.text(), "Sub");

    Ok(())
}

/// And what it says to do about it: with the application's own sign-in page named, the admin has
/// none, and the right password sent to the admin signs nobody in to anything.
#[laravel::test(app = with_the_rule_and_its_own_sign_in)]
async fn with_the_applications_own_sign_in_named_a_password_sent_to_the_admin_opens_nothing(
    app: Application,
) -> laravel::Result<()> {
    let sub = account_as("Sub", SUBSCRIBER).await?;

    let sent = app.post("/admin/login").form(login_form(&sub.email, PASSWORD)).await;
    sent.assert_redirect_to("/login").assert_guest();
    let own = app.get("/account").with_cookies_from(&sent).await;
    assert_eq!(own.text(), "nobody");

    Ok(())
}

/// A body that doesn't parse as what its content type says is the framework's to answer, with
/// its own `400`, before any handler of the admin's is given the request. For someone signed in
/// that is every such body, the admin's own page's included. For a guest it is every request the
/// forgery check has to read to look for its token, which is before the admin has asked who is
/// asking: a guest whose request says it comes from the site's own page is sent to sign in
/// instead. The answer carries the admin's headers. Nothing of the body is used, and nothing is
/// changed.
#[laravel::test(app = create)]
async fn a_body_that_is_not_what_its_content_type_says_is_the_frameworks_to_answer(
    app: Application,
) -> laravel::Result<()> {
    let ada = account("Ada", true).await?;
    let session = enter(&app, "Ada").await;
    let edit = format!("/admin/users/{}/edit", ada.id);
    let users = Account::query().count().await?;
    for (method, path) in [
        ("POST", "/admin/users/bulk"),
        ("POST", "/admin/users"),
        ("PUT", edit.as_str()),
        ("POST", "/admin/nothing/bulk"),
        ("POST", "/admin/login"),
        ("POST", "/admin/confirm"),
        ("PUT", "/admin/profile"),
    ] {
        let send = |signed_in: bool, site: Option<&'static str>| {
            let asked = laravel::http::Method::from_bytes(method.as_bytes()).expect("a method");
            let mut request = app
                .request(asked, path)
                .header("content-type", "application/json")
                .body("{\"action\":");
            if signed_in {
                request = request.with_cookies_from(&session);
            }
            if let Some(site) = site {
                request = request.header("sec-fetch-site", site);
            }

            request
        };
        for site in [None, Some("cross-site"), Some("same-origin")] {
            let answer = send(true, site).await;
            assert_eq!(answer.status().as_u16(), 400, "{method} {path}, signed in, {site:?}");
            assert_kept_to_itself(&answer, path);
        }
        let stranger = send(false, Some("cross-site")).await;
        assert_eq!(
            stranger.status().as_u16(),
            400,
            "{method} {path}, a guest from elsewhere"
        );
        assert_kept_to_itself(&stranger, path);
        // The sign-in form is a guest's own: its body is read whoever sends it.
        let own_page = send(false, Some("same-origin")).await;
        if path == "/admin/login" {
            assert_eq!(own_page.status().as_u16(), 400);
        } else {
            own_page.assert_redirect_to("/admin/login");
        }
    }
    assert_eq!(Account::query().count().await?, users);

    Ok(())
}

/// A `POST` that names another method is served as that method, as the framework does for every
/// route: in a form's `_method` field or in an `X-HTTP-Method-Override` header. A JSON body's
/// `_method` names none. Whatever it is served as passes everything a change passes.
#[laravel::test(app = create)]
async fn a_post_that_names_another_method_is_served_as_it(app: Application) -> laravel::Result<()> {
    let ada = account("Ada", true).await?;
    account("Bo", false).await?;
    let adas = enter(&app, "Ada").await;
    let bos = enter(&app, "Bo").await;
    let edit = format!("/admin/users/{}/edit", ada.id);
    let named = |name: &'static str| {
        [
            ("values[name]", name),
            ("values[email]", "ada@example.test"),
            ("values[role]", "administrator"),
        ]
    };
    let name = async || Ok::<_, laravel::Error>(Account::query().find(ada.id).await?.expect("Ada").name);

    // Without a method named, the address takes no POST.
    let plain = app.post(&edit).with_cookies_from(&adas).form(named("Plain")).await;
    assert_eq!(plain.status().as_u16(), 405);
    assert_eq!(name().await?, "Ada");

    let by_header = app
        .post(&edit)
        .with_cookies_from(&adas)
        .header("x-http-method-override", "PUT")
        .form(named("By header"))
        .await;
    by_header.assert_redirect_to(&edit);
    assert_eq!(name().await?, "By header");

    let mut with_field = named("By field").to_vec();
    with_field.push(("_method", "PUT"));
    app.post(&edit)
        .with_cookies_from(&adas)
        .form(with_field)
        .await
        .assert_redirect_to(&edit);
    assert_eq!(name().await?, "By field");

    let in_json = app
        .post(&edit)
        .with_cookies_from(&adas)
        .json(serde_json::json!({ "_method": "PUT", "values": { "name": "In JSON" } }))
        .await;
    assert_eq!(in_json.status().as_u16(), 405);
    assert_eq!(name().await?, "By field");

    // Someone who may not enter the admin is turned away under either spelling, as for a PUT.
    for refused in [
        app.post(&edit)
            .with_cookies_from(&bos)
            .header("x-http-method-override", "PUT")
            .form(named("Bo's"))
            .await,
        app.post(&edit)
            .with_cookies_from(&bos)
            .form([("_method", "PUT"), ("values[name]", "Bo's")])
            .await,
    ] {
        assert!(matches!(refused.status().as_u16(), 302 | 403), "{}", refused.status());
        assert_ne!(refused.header("location"), Some(edit.as_str()));
    }
    assert_eq!(name().await?, "By field");

    Ok(())
}
