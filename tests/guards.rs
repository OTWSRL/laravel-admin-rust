//! An application that signs admin requests in by a guard of its own, in the middleware it gives
//! the admin: a key in a header, beside the session. And one that gives its users the framework's
//! personal access tokens, which are for its API.

mod common;

use common::*;
use laravel::auth::{Auth, Authenticate, PersonalAccessToken, RequestGuard};
use laravel::model;
use laravel::prelude::Request;
use laravel::testing::prelude::*;

/// A guard that takes an account's id in a header, as an application's own key or token guard
/// takes whatever it issued.
struct Keys;

impl RequestGuard for Keys {
    type User = Account;

    async fn user(&self, request: &mut Request) -> laravel::Result<Option<Account>> {
        let Some(id) = request.header("x-key").and_then(|id| id.parse::<i64>().ok()) else {
            return Ok(None);
        };

        Account::query().filter(Account::id.eq(id)).first().await
    }
}

fn with_keys() -> Application {
    base()
        .with_auth(|auth, _| {
            auth.session::<model::Users<Account>>();
        })
        .with_providers(|providers| {
            providers.add(
                otwdesign_admin::service_provider::<Account>()
                    .middleware(Authenticate::via::<Keys>().or_session().optional()),
            );
        })
        .with_services(|app| {
            app.singleton(|_| async move { Ok(Keys) });
        })
        .create()
}

fn user_form(name: &str) -> Vec<(&'static str, String)> {
    vec![
        ("values[name]", name.to_owned()),
        ("values[email]", "mallory@example.test".to_owned()),
    ]
}

/// The README's sentence, held: someone the application's own guard signs in is nobody yet
/// where the admin refuses a long body from someone who isn't signed in, because that stands in
/// front of the check that a change comes from this site and the application's middleware
/// stands behind it. Their change is taken up to 64 kB and refused by its length beyond; the
/// same person with a session sends the long one.
#[laravel::test(app = with_keys)]
async fn a_change_by_the_applications_own_guard_is_held_to_what_a_guests_is(app: Application) -> laravel::Result<()> {
    let ada = account("Ada", true).await?;
    let key = ada.id.to_string();

    // The control: the key signs her in to the admin.
    app.get("/admin/users").header("x-key", &key).await.assert_ok();
    let short = app
        .post("/admin/users")
        .header("x-key", &key)
        .form(user_form(&"a".repeat(10_000)))
        .await;
    assert_ne!(short.status().as_u16(), 413, "a change of 10 kB by key");
    let long = app
        .post("/admin/users")
        .header("x-key", &key)
        .form(user_form(&"a".repeat(70_000)))
        .await;
    assert_eq!(long.status().as_u16(), 413, "a change of 70 kB by key");

    let session = enter(&app, "Ada").await;
    let by_session = app
        .post("/admin/users")
        .with_cookies_from(&session)
        .form(user_form(&"a".repeat(70_000)))
        .await;
    assert_ne!(by_session.status().as_u16(), 413, "the same change with a session");

    Ok(())
}

async fn whoami(auth: Auth<Account>) -> laravel::Result<String> {
    Ok(auth.user().await?.map_or("nobody".to_owned(), |account| account.name))
}

fn with_tokens() -> Application {
    base()
        .with_auth(|auth, _| {
            auth.session::<model::Users<Account>>();
            auth.tokens();
        })
        .with_providers(|providers| {
            providers.add(otwdesign_admin::service_provider::<Account>());
        })
        .with_routing(|routing, _| {
            routing.api(|route| {
                route.get("/whoami", whoami);
            });
        })
        .create()
}

/// A personal access token is asked for no password, no code and no limit of tries, and outlives a
/// new password. An administrator's opens the application's API and nothing of the admin: not a
/// page, not a change, and not as somebody else beside a session.
#[laravel::test(app = with_tokens)]
async fn a_personal_access_token_opens_nothing_in_the_admin(app: Application) -> laravel::Result<()> {
    let ada = account("Ada", true).await?;
    account("Bea", true).await?;
    let token = PersonalAccessToken::create(&ada, "A script").await?;
    let bearer = format!("Bearer {}", token.plain_text());
    let with_it = |request: laravel::testing::TestRequest| request.header("authorization", &bearer);

    // The control: the token is good, where the application takes it.
    let answer = with_it(app.get("/api/whoami")).await;
    answer.assert_ok();
    assert_eq!(answer.text(), "Ada");

    for page in ["/admin", "/admin/users", "/admin/profile", "/admin/settings/general"] {
        with_it(app.get(page)).await.assert_redirect_to("/admin/login");
    }
    with_it(app.post("/admin/users"))
        .form(user_form("Mallory"))
        .await
        .assert_redirect_to("/admin/login");
    assert_eq!(Account::query().count().await?, 2);

    let session = enter(&app, "Bea").await;
    let page = with_it(app.get("/admin/profile")).with_cookies_from(&session).await;
    page.assert_ok();
    assert!(page.text().contains("bea@example.test"));
    assert!(!page.text().contains("ada@example.test"));

    Ok(())
}
