//! Where the admin's counts are kept: the tries at a password, and the lines it holds to a few a
//! minute, live in the application's cache store. One that each process keeps for itself is
//! said at the start; one that keeps nothing switches the admin off.
//!
//! One test, so that nothing else in this binary writes to the log it reads.

mod common;

use common::*;
use laravel::config::cache::{Cache, StoreConfig};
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

/// An application whose default cache store is `default`, with `stores` added to the framework's
/// own five.
fn with_stores<const N: usize>(default: &'static str, stores: [(&'static str, StoreConfig); N]) -> ApplicationBuilder {
    bare()
        .with_config(move |config, _| {
            let cache = config.section_mut::<Cache>();
            for (name, store) in stores.clone() {
                cache.add_store(name, store);
            }
            cache.default = default.to_owned();
        })
        .with_services(|app| {
            // A driver of the application's own, for the stores below that name it.
            app.cache()
                .extend("vault", |_, _| async { Ok(laravel::cache::MemoryStore::default()) });
        })
        .with_routing(|routing, _| {
            routing.web(|route| {
                route.get("/", async || "The site's own home page.");
            });
        })
}

/// The lines that say the admin can't judge a store, since the last look.
fn not_judged() -> Vec<String> {
    logged("The admin can't tell whether the cache store")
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

    // A store every copy shares needs no word.
    let app = with_cache("database").create();
    app.boot().await?;
    assert!(each_for_itself().is_empty());
    assert!(switched_off().is_empty());
    assert!(not_judged().is_empty());

    // A list of stores tried in turn is judged by its members, each of them: while the first
    // is down the next one counts. The framework's own `failover` store ends in the process's
    // memory, and so does a list that begins with Redis.
    for (name, list) in [
        ("failover", None),
        ("mine", Some(StoreConfig::failover(["redis", "memory"]))),
        ("mine", Some(StoreConfig::failover(["database", "inner"]))),
    ] {
        let inner = ("inner", StoreConfig::failover(["redis", "memory"]));
        let app = match list {
            None => with_cache(name).create(),
            Some(list) => with_stores(name, [(name, list), inner]).create(),
        };
        app.boot().await?;
        let said = each_for_itself();
        assert_eq!(said.len(), 1, "{name}: the start says so, once: {said:?}");
        assert!(said[0].contains("tried in turn"), "{}", said[0]);
        assert!(!said[0].contains("  "), "one line, with single spaces: {}", said[0]);
        assert!(switched_off().is_empty(), "{name}");
        app.get("/admin/login").await.assert_ok();
    }

    // A list with a store that keeps nothing anywhere in it, however deep, counts nothing once
    // the stores before it are down, and those are down whenever someone wants them to be for
    // long enough. The admin is switched off, as on that store named alone.
    for list in [
        StoreConfig::failover(["discard"]),
        StoreConfig::failover(["redis", "discard"]),
        StoreConfig::failover(["database", "discard"]),
        StoreConfig::failover(["database", "inner"]),
    ] {
        let said_of = format!("{list:?}");
        let inner = ("inner", StoreConfig::failover(["redis", "deeper"]));
        let deeper = ("deeper", StoreConfig::failover(["memory", "discard"]));
        let app = with_stores("mine", [("mine", list), inner, deeper]).create();
        app.boot().await?;
        let said = switched_off();
        assert_eq!(said.len(), 1, "{said_of}: the start says so, once: {said:?}");
        assert!(said[0].contains("CACHE_STORE"), "{}", said[0]);
        assert!(each_for_itself().is_empty(), "{said_of}: one line, the worse one");
        assert_eq!(app.get("/admin/login").await.status().as_u16(), 503, "{said_of}");
        app.get("/").await.assert_ok();
    }

    // A store kept by a driver of the application's own is one the admin can't judge from the
    // settings. The framework says such a store keeps values, so the admin runs, and says once
    // that it took the store at its word.
    for (name, list) in [
        ("mine", StoreConfig::from(StoreConfig::custom("vault"))),
        ("listed", StoreConfig::failover(["database", "mine"])),
    ] {
        let own = ("mine", StoreConfig::from(StoreConfig::custom("vault")));
        let app = with_stores(name, [(name, list), own]).create();
        app.boot().await?;
        let said = not_judged();
        assert_eq!(said.len(), 1, "{name}: the start says so, once: {said:?}");
        assert!(said[0].contains("`mine`") && said[0].contains("`vault`"), "{}", said[0]);
        assert!(!said[0].contains("  "), "one line, with single spaces: {}", said[0]);
        assert!(switched_off().is_empty() && each_for_itself().is_empty(), "{name}");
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
