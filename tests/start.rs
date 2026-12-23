//! What the start says about where people sign in: at the admin's own page, with a password and
//! nothing else, or at the application's.
//!
//! One test, so that nothing else in this binary writes to the log it reads.

mod common;

use common::*;

/// The lines that say where people sign in, since the last look.
fn where_people_sign_in() -> Vec<String> {
    logged("Admin: people sign in at")
}

#[laravel::test]
async fn the_start_says_where_people_sign_in() -> laravel::Result<()> {
    keep_the_log();
    logged("");

    // Nothing set: the admin's own page is the sign-in, and it is one to the whole site.
    let app = bare().create();
    app.boot().await?;
    let said = where_people_sign_in();
    assert_eq!(said.len(), 1, "the start says so, once: {said:?}");
    for part in [
        "the admin's own page, `/admin/login`",
        "a password and nothing else",
        "the whole site",
        "ADMIN_LOGIN",
    ] {
        assert!(said[0].contains(part), "{part}: {}", said[0]);
    }
    assert!(!said[0].contains("  "), "one line, with single spaces: {}", said[0]);

    // Under another path, the address it names is that path's.
    let app = bare().with_env("ADMIN_PATH", "site/panel").create();
    app.boot().await?;
    let said = where_people_sign_in();
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains("`/site/panel/login`"), "{}", said[0]);

    // With a page of the application's own, the admin has none, and says which page it is.
    let app = bare().with_env("ADMIN_LOGIN", "/account/sign-in").create();
    app.boot().await?;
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
    // every copy shares need no word.
    for (driver, lines) in [("memory", 1), ("database", 0), ("file", 0)] {
        let app = bare().with_env("SESSION_DRIVER", driver).create();
        app.boot().await?;
        let said = logged("sessions are kept by each copy of the application for itself");
        assert_eq!(said.len(), lines, "{driver}: {said:?}");
        for line in said {
            assert!(line.contains("SESSION_DRIVER"), "{line}");
            assert!(!line.contains("  "), "one line, with single spaces: {line}");
        }
    }

    Ok(())
}
