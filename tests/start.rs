//! What a process that serves says about where people sign in: at the admin's own page, with a
//! password and nothing else, or at the application's. It is said by the first request to the
//! admin, once, and by no start: every console command starts the application.
//!
//! One test, so that nothing else in this binary writes to the log it reads.

mod common;

use common::*;
use laravel::testing::prelude::*;

/// The lines that say where people sign in, since the last look.
fn where_people_sign_in() -> Vec<String> {
    logged("Admin: people sign in at")
}

#[laravel::test]
async fn the_first_request_says_where_people_sign_in() -> laravel::Result<()> {
    keep_the_log();
    logged("");

    // Nothing set: the admin's own page is the sign-in, and it is one to the whole site. A
    // start says nothing of it, the first request does, as a warning, and no request after it.
    let app = bare().create();
    app.boot().await?;
    assert!(
        logged("").is_empty(),
        "a start writes no line on a setup the admin is served on"
    );
    app.get("/admin/login").await.assert_ok();
    let said = warned("Admin: people sign in at");
    assert_eq!(said.len(), 1, "the first request says so, once, as a warning: {said:?}");
    for part in [
        "the admin's own page, `/admin/login`",
        "a password and nothing else",
        "the whole site",
        "ADMIN_LOGIN",
    ] {
        assert!(said[0].contains(part), "{part}: {}", said[0]);
    }
    assert!(!said[0].contains("  "), "one line, with single spaces: {}", said[0]);
    for path in ["/admin/login", "/admin", "/admin/users", "/admin/no-such-page"] {
        app.get(path).await;
    }
    assert!(where_people_sign_in().is_empty(), "and no request after it");

    // A request to the site's own pages is not one to the admin.
    let app = bare()
        .with_routing(|routing, _| {
            routing.web(|route| {
                route.get("/", async || "The site's own home page.");
            });
        })
        .create();
    app.get("/").await.assert_ok();
    assert!(where_people_sign_in().is_empty());

    // Under another path, the address it names is that path's.
    let app = bare().with_env("ADMIN_PATH", "site/panel").create();
    app.get("/site/panel/login").await.assert_ok();
    let said = where_people_sign_in();
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains("`/site/panel/login`"), "{}", said[0]);

    // With a page of the application's own, the admin has none, and says which page it is:
    // nothing to act on, so no warning.
    let app = bare().with_env("ADMIN_LOGIN", "/account/sign-in").create();
    app.get("/admin").await;
    assert!(warned("Admin: people sign in at").is_empty());
    app.get("/admin").await;
    let app = bare().with_env("ADMIN_LOGIN", "/account/sign-in").create();
    app.get("/admin").await;
    let said = where_people_sign_in();
    assert_eq!(said.len(), 1, "{said:?}");
    for part in [
        "the application's own page, `/account/sign-in`",
        "ADMIN_LOGIN",
        "no sign-in page of its own",
    ] {
        assert!(said[0].contains(part), "{part}: {}", said[0]);
    }
    assert!(!said[0].contains("a password and nothing else"), "{}", said[0]);

    // Sessions each process keeps in its own memory: said once, as the counts are. Sessions
    // every copy shares need no word. A driver of the application's own is one the admin can't
    // judge, and says so.
    for (driver, what, lines) in [
        (
            "memory",
            "sessions are kept by each copy of the application for itself",
            1,
        ),
        (
            "database",
            "sessions are kept by each copy of the application for itself",
            0,
        ),
        ("vault", "can't tell whether signing out ends a session", 1),
        ("database", "can't tell whether signing out ends a session", 0),
    ] {
        let app = bare()
            .with_env("SESSION_DRIVER", driver)
            .with_services(|app| {
                app.sessions()
                    .extend("vault", |_| async { Ok(laravel::session::MemoryStore::default()) });
            })
            .create();
        app.boot().await?;
        assert!(logged(what).is_empty(), "{driver}: a start says nothing of it");
        // An address with a slash after it is answered before a session is asked for, so the
        // tests' database needs no table of sessions and no driver has to be there.
        app.post("/admin/login/").await.assert_status(404);
        let said = warned(what);
        assert_eq!(said.len(), lines, "{driver}: {said:?}");
        for line in said {
            assert!(line.contains("SESSION_DRIVER"), "{line}");
            assert!(!line.contains("  "), "one line, with single spaces: {line}");
        }
    }

    Ok(())
}
