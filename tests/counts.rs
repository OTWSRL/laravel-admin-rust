//! Where the admin's counts are kept: the tries at a password, and the lines it holds to a few a
//! minute, live in the application's cache store. One that each process keeps for itself is
//! said at the start; one that keeps nothing switches the admin off.
//!
//! One test, so that nothing else in this binary writes to the log it reads.

mod common;

use common::*;
use laravel::foundation::ApplicationBuilder;
use laravel::rate_limit::{self, Limit};
use laravel::testing::prelude::*;

fn with_cache(store: &str) -> ApplicationBuilder {
    bare().with_envs([("CACHE_STORE", store)]).with_routing(|routing, _| {
        routing.web(|route| {
            route.get("/", async || "The site's own home page.");
        });
    })
}

/// The lines that say each copy counts for itself, since the last look.
fn each_for_itself() -> Vec<String> {
    logged("counts are kept by each copy of the application for itself")
}

/// The lines that say the admin is switched off, since the last look.
fn switched_off() -> Vec<String> {
    logged("The admin is switched off")
}

#[laravel::test]
async fn the_start_says_where_the_counts_are_kept() -> laravel::Result<()> {
    keep_the_log();
    logged("");

    // The framework's default store is each process's own memory. The admin runs on it, and
    // says once what that means where several copies run.
    let app = with_cache("memory").create();
    app.boot().await?;
    let said = each_for_itself();
    assert_eq!(said.len(), 1, "the start says so, once: {said:?}");
    assert!(said[0].contains("CACHE_STORE"), "{}", said[0]);
    assert!(!said[0].contains("  "), "one line, with single spaces: {}", said[0]);
    app.get("/admin/login").await.assert_ok();

    // A store every copy shares needs no word, and nor does one the admin can't judge.
    for shared in ["database", "failover"] {
        let app = with_cache(shared).create();
        app.boot().await?;
        assert!(each_for_itself().is_empty(), "{shared}");
        assert!(switched_off().is_empty(), "{shared}");
    }

    // A store that keeps nothing would count nothing: any number of wrong passwords would be
    // looked at. On it the admin answers nothing, as on sessions that signing out can't end.
    let app = with_cache("discard").create();
    app.boot().await?;
    let said = switched_off();
    assert_eq!(said.len(), 1, "the start says so, once: {said:?}");
    assert!(said[0].contains("CACHE_STORE"), "{}", said[0]);
    assert!(!said[0].contains("  "), "one line, with single spaces: {}", said[0]);
    app.scope(async || {
        // Why: on that store the framework's limiter lets every try through, however many.
        for _ in 0..20 {
            assert!(rate_limit::attempt("counts-test", Limit::per_minute(5)).await?.is_ok());
        }
        let ada = account("Ada", true).await?;
        let sign_in = app
            .post("/admin/login")
            .form([("email", ada.email.as_str()), ("password", PASSWORD)])
            .await;
        assert_eq!(sign_in.status().as_u16(), 503);
        assert!(sign_in.headers().get("set-cookie").is_none(), "no session was started");
        for path in [
            "/admin/login",
            "/admin",
            "/admin/users",
            "/admin/confirm",
            "/admin/no-such-page",
        ] {
            for answer in [app.get(path).await, app.get(path).acting_as(&ada).await] {
                assert_eq!(answer.status().as_u16(), 503, "GET {path}");
            }
        }
        // The rest of the application is served.
        app.get("/").await.assert_ok();

        Ok::<_, laravel::Error>(())
    })
    .await?;

    Ok(())
}
