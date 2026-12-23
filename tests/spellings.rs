//! One spelling for each address the admin serves.
//!
//! The framework's router takes an address with slashes after it for the address itself. A rule
//! put in front of the site for one address, such as a proxy's limit on the sign-in form, is
//! written for the address as it is named, so the admin serves no other spelling of it.

mod common;

use common::*;
use laravel::testing::prelude::*;

/// Spellings of the sign-in address that are not it: each was run against the router, and the
/// test below holds what it found. The first three were the sign-in form itself before the
/// admin served one spelling only.
const NOT_THE_SIGN_IN: [&str; 17] = [
    "/admin/login/",
    "/admin/login//",
    "/admin/login/?x=1",
    "/admin//login",
    "//admin/login",
    "/admin/./login",
    "/admin/x/../login",
    "/admin/%6cogin",
    "/admin/%6Cogin",
    "/Admin/login",
    "/admin/LOGIN",
    "/admin/login;x",
    "/admin/login%2F",
    "/admin/login%20",
    "/admin/login.",
    "/admin%2Flogin",
    "/admin/login/.",
];

#[laravel::test]
async fn the_sign_in_form_has_one_address() -> laravel::Result<()> {
    let app = create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let typed = |password: &'static str| [("email", ada.email.clone()), ("password", password.to_owned())];

        for path in NOT_THE_SIGN_IN {
            // The right password, sent there, signs nobody in.
            let answer = app.post(path).form(typed(PASSWORD)).await;
            assert_ne!(
                answer.headers().get("location").and_then(|to| to.to_str().ok()),
                Some("/admin"),
                "{path}"
            );
            let after = app.get("/admin/users").with_cookies_from(&answer).await;
            assert_eq!(
                after.headers().get("location").and_then(|to| to.to_str().ok()),
                Some("/admin/login"),
                "{path}: still a guest, sent to sign in"
            );
        }
        // A spelling with slashes after it is answered before anything reads the request: no
        // session, no cookie, and the admin's headers on the refusal.
        for path in ["/admin/login/", "/admin/login//", "/admin/login/?x=1"] {
            let answer = app.post(path).form(typed(PASSWORD)).await;
            assert_eq!(answer.status().as_u16(), 404, "{path}");
            assert!(answer.headers().get("set-cookie").is_none(), "{path}");
            assert!(answer.headers().get("content-security-policy").is_some(), "{path}");
            assert_eq!(
                answer.headers().get("cache-control").unwrap(),
                "no-store, private",
                "{path}"
            );
        }

        // Wrong passwords sent there are not tries: nothing was looked at, so nothing was
        // counted. After twelve of them the address itself still has its five tries.
        for _ in 0..12 {
            let wrong = app.post("/admin/login/").form(typed("not the password")).await;
            assert_eq!(wrong.status().as_u16(), 404);
        }
        for _ in 0..4 {
            app.post("/admin/login").form(typed("not the password")).await;
        }
        app.post("/admin/login")
            .form(typed(PASSWORD))
            .await
            .assert_redirect_to("/admin");

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_page_asked_for_with_slashes_after_it_is_sent_to_its_one_spelling() -> laravel::Result<()> {
    let app = create();
    app.scope(async || {
        account("Ada", true).await?;
        let adas = enter(&app, "Ada").await;

        for (asked, one) in [
            ("/admin/", "/admin"),
            ("/admin//", "/admin"),
            ("/admin/login/", "/admin/login"),
            ("/admin/users/", "/admin/users"),
            ("/admin/users/?s=a%20b&paged=2", "/admin/users?s=a%20b&paged=2"),
            ("/admin/users/1/edit/", "/admin/users/1/edit"),
            ("/admin/no-such-page/", "/admin/no-such-page"),
        ] {
            // Signed in or not, and whatever host the request names: the answer is a path.
            for answer in [
                app.get(asked).await,
                app.get(asked).with_cookies_from(&adas).await,
                app.get(asked).header("host", "evil.example").await,
                app.request(laravel::http::Method::HEAD, asked).await,
            ] {
                assert_eq!(answer.status().as_u16(), 302, "{asked}");
                assert_eq!(answer.headers().get("location").unwrap(), one, "{asked}");
                assert!(answer.headers().get("set-cookie").is_none(), "{asked}");
            }
        }
        // The one spelling is served as it always was.
        app.get("/admin/users").with_cookies_from(&adas).await.assert_ok();

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_change_sent_to_another_spelling_is_not_made() -> laravel::Result<()> {
    let app = create();
    app.scope(async || {
        account("Ada", true).await?;
        let adas = enter(&app, "Ada").await;
        let before = Account::query().count().await?;

        let user = [
            ("values[name]", "Mallory"),
            ("values[email]", "mallory@example.test"),
            ("values[password]", "\"correct-horse-battery\""),
            ("values[role]", "administrator"),
        ];
        for answer in [
            app.post("/admin/users/").with_cookies_from(&adas).form(user).await,
            app.post("/admin/users//").with_cookies_from(&adas).form(user).await,
            app.put("/admin/profile/")
                .with_cookies_from(&adas)
                .form([("values[name]", "Renamed")])
                .await,
            app.post("/admin/confirm/")
                .with_cookies_from(&adas)
                .form([("password", PASSWORD)])
                .await,
            app.post("/admin/users/bulk/")
                .with_cookies_from(&adas)
                .form([("action", "delete"), ("ids[]", "1")])
                .await,
            app.post("/admin/logout/").with_cookies_from(&adas).await,
        ] {
            assert_eq!(answer.status().as_u16(), 404);
        }
        // Two answers are the framework's own, made before anything of the admin's runs, and it
        // takes the address with a slash for the address: a method the address isn't served
        // by, and `OPTIONS`. They are what they are without the slash, and change nothing.
        for path in ["/admin/users", "/admin/users/"] {
            let refused = app.delete(path).with_cookies_from(&adas).await;
            assert_eq!(refused.status().as_u16(), 405, "DELETE {path}");
            let asked = app.request(laravel::http::Method::OPTIONS, path).await;
            assert_eq!(asked.status().as_u16(), 200, "OPTIONS {path}");
            assert!(asked.headers().get("allow").is_some(), "OPTIONS {path}");
        }
        assert_eq!(Account::query().count().await?, before, "nobody was added or deleted");
        assert_eq!(named("Ada").await?.name, "Ada");
        // Still signed in: the sign-out sent to another spelling ended nothing.
        app.get("/admin/users").with_cookies_from(&adas).await.assert_ok();
        // The same form at the address itself is taken.
        app.post("/admin/users")
            .with_cookies_from(&adas)
            .form(user)
            .await
            .assert_redirect_to("/admin/users");

        Ok(())
    })
    .await
}
