//! Sessions that signing out can't end: on sessions in a cookie the admin answers nothing, unless the
//! application says it accepts them, and on sessions in files it answers nothing at all.
//!
//! One test, so that nothing else in this binary writes to the log it reads.

mod common;

use std::path::Path;

use common::*;
use laravel::foundation::ApplicationBuilder;
use laravel::testing::prelude::*;

/// A host whose own home page is there too. Sessions in files are kept in `folder`, and not in this repository.
fn with_sessions(driver: &str, accepted: &str, folder: &Path) -> ApplicationBuilder {
    let folder = folder.to_owned();

    bare()
        .with_envs([("ADMIN_COOKIE_SESSIONS", accepted), ("SESSION_DRIVER", driver)])
        .with_config(move |config, _| config.session.files = folder.clone())
        .with_routing(|routing, _| {
            routing.web(|route| {
                route.get("/", async || "The site's own home page.");
            });
        })
}

/// The lines that say the admin is switched off, since the last look.
fn switched_off() -> Vec<String> {
    logged("The admin is switched off")
}

#[laravel::test]
async fn the_admin_answers_nothing_on_sessions_that_signing_out_cannot_end() -> laravel::Result<()> {
    keep_the_log();
    switched_off();
    let folder = tempfile::tempdir()?;

    // The framework's default driver outside of tests keeps the session in the cookie alone. The
    // application starts on it all the same: its console commands have to run before anyone has
    // chosen a driver, the one that makes its key among them.
    for (driver, accepted, way_out) in [
        ("cookie", "false", "ADMIN_COOKIE_SESSIONS=true"),
        // A page that is on its way as its reader signs out writes the file again. Nothing accepts that.
        ("file", "false", "laravel::session::table!();"),
        ("file", "true", "laravel::session::table!();"),
    ] {
        let app = with_sessions(driver, accepted, folder.path()).create();
        app.boot().await?;
        let said = switched_off();
        assert_eq!(said.len(), 1, "the start says so, once: {said:?}");
        assert!(
            said[0].contains(&format!("SESSION_DRIVER is `{driver}`")) && said[0].contains(way_out),
            "{}",
            said[0]
        );
        app.scope(async || {
            let ada = account("Ada", true).await?;
            // Nothing under the admin's path is served: not the sign-in page, not a sign-in with the
            // right password, not a page or a change for someone the application signed in itself,
            // not an address nothing is at.
            let sign_in = app
                .post("/admin/login")
                .form([("email", ada.email.as_str()), ("password", PASSWORD)])
                .await;
            assert_eq!(sign_in.status().as_u16(), 503);
            assert!(sign_in.headers().get("set-cookie").is_none(), "no session was started");
            for path in [
                "/admin/login",
                "/admin/login/lost-password",
                "/admin/login/new-password",
                "/admin",
                "/admin/users",
                "/admin/profile",
                "/admin/confirm",
                "/admin/accounts",
                "/admin/no-such-page",
                "/admin/no/such/page",
            ] {
                for answer in [app.get(path).await, app.get(path).acting_as(&ada).await] {
                    assert_eq!(answer.status().as_u16(), 503, "GET {path}");
                    assert!(answer.headers().get("set-cookie").is_none(), "GET {path}");
                    assert_eq!(answer.header("cache-control"), Some("no-store, private"), "GET {path}");
                }
            }
            let added = app
                .post("/admin/users")
                .acting_as(&ada)
                .form([("values[name]", "Mallory")])
                .await;
            assert_eq!(added.status().as_u16(), 503);
            assert_eq!(app.post("/admin/logout").acting_as(&ada).await.status().as_u16(), 503);
            assert_eq!(app.put("/admin/profile").acting_as(&ada).await.status().as_u16(), 503);
            assert_eq!(Account::query().count().await?, 1, "nothing was added");
            ada.delete().await?;
            // The start said why, once. A request says nothing: fifty of them, from anyone, leave
            // no line of the admin's and no report of an error by the framework.
            logged("");
            logged_elsewhere();
            for _ in 0..50 {
                assert_eq!(app.get("/admin/login").await.status().as_u16(), 503);
            }
            assert_eq!(logged("").len(), 0, "the admin said nothing more");
            assert_eq!(logged_elsewhere(), 0, "and nothing reported an error for it");
            // The rest of the application is served.
            app.get("/").await.assert_ok();

            Ok::<_, laravel::Error>(())
        })
        .await?;
    }

    // A store on the server is fine, and so is an application that says it accepts the cookie.
    for (driver, accepted) in [("database", "false"), ("cookie", "true")] {
        let app = with_sessions(driver, accepted, folder.path()).create();
        app.boot().await?;
        assert!(switched_off().is_empty(), "{driver}");
        // Only the cookie's page is asked for: this host's database has no table of sessions.
        if driver == "cookie" {
            app.get("/admin/login").await.assert_ok();
        }
    }

    Ok(())
}
