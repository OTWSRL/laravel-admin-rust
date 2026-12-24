//! Where the admin's counts are kept, as the settings say it: the tries at a password, and the
//! lines it holds to a few a minute, live in the application's cache store. One that each
//! process keeps for itself is said by the first request to the admin; one the settings call a
//! store that keeps nothing switches the admin off, and that is said at every start; one kept by
//! a driver of the application's own is said by name, since nobody can ask it whether every copy
//! shares it. What a store does that the settings call a keeping one is asked of the store:
//! tests/store.rs.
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
    assert!(
        each_for_itself().is_empty(),
        "a start says nothing of it: every console command starts"
    );
    app.get("/admin/login").await.assert_ok();
    let said = each_for_itself();
    assert_eq!(said.len(), 1, "the first request says so, once: {said:?}");
    assert!(said[0].contains("CACHE_STORE"), "{}", said[0]);
    assert!(!said[0].contains("  "), "one line, with single spaces: {}", said[0]);
    app.get("/admin/login").await.assert_ok();
    app.get("/admin").await;
    assert!(each_for_itself().is_empty(), "and no request after it");

    // A store every copy shares needs no word.
    let app = with_cache("database").create();
    app.boot().await?;
    assert!(each_for_itself().is_empty());
    assert!(switched_off().is_empty());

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
        app.get("/admin/login").await.assert_ok();
        let all = logged("");
        let said: Vec<_> = all
            .iter()
            .filter(|line| line.contains("counts are kept by each copy of the application for itself"))
            .collect();
        assert_eq!(said.len(), 1, "{name}: the first request says so, once: {all:?}");
        assert!(said[0].contains("tried in turn"), "{}", said[0]);
        assert!(!said[0].contains("  "), "one line, with single spaces: {}", said[0]);
        assert!(
            !all.iter().any(|line| line.contains("The admin is switched off")),
            "{name}: {all:?}"
        );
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

    // A store kept by a driver of the application's own is one the settings say nothing of. It
    // is asked itself, as every store is, and this one keeps: the admin is served. Whether every
    // copy of the application shares it nobody can ask it, so the first request says, once and
    // by the store's name, what it means if they don't.
    for (name, list, named) in [
        (
            "mine",
            StoreConfig::from(StoreConfig::custom("vault")),
            "it is `mine`, which a driver of the application's own keeps",
        ),
        (
            "listed",
            StoreConfig::failover(["mine", "second"]),
            "tried in turn, and of them `mine`, `second` a driver of the application's own keeps",
        ),
        // With a store in the process's own memory beside it, that line is the one said: it
        // needs no "unless".
        (
            "listed",
            StoreConfig::failover(["memory", "mine"]),
            "one of them is a store in the process's own memory",
        ),
    ] {
        let own = ("mine", StoreConfig::from(StoreConfig::custom("vault")));
        let second = ("second", StoreConfig::from(StoreConfig::custom("vault")));
        let app = with_stores(name, [(name, list), own, second]).create();
        app.boot().await?;
        assert!(logged("").is_empty(), "{named}: a start says nothing of it");
        app.get("/admin/login").await.assert_ok();
        app.get("/admin/login").await.assert_ok();
        let all = warned("");
        let said: Vec<_> = all
            .iter()
            .filter(|line| line.contains("counts") && line.contains("for itself"))
            .collect();
        assert_eq!(said.len(), 1, "{named}: said once, as a warning: {all:?}");
        assert!(said[0].contains(named), "{}", said[0]);
        assert!(said[0].contains("CACHE_STORE"), "{}", said[0]);
        assert!(!said[0].contains("  "), "one line, with single spaces: {}", said[0]);
        assert!(!all.iter().any(|line| line.contains("503")), "{named}: {all:?}");
    }

    // What the line is for. Two copies of an application, each with a store of that driver,
    // which keeps in the process's own memory: someone over their five tries at one copy has
    // five more at the other.
    let own = ("mine", StoreConfig::from(StoreConfig::custom("vault")));
    let copies = [
        with_stores("mine", [own.clone()]).create(),
        with_stores("mine", [own]).create(),
    ];
    let mut looked_at = 0;
    for copy in &copies {
        copy.scope(async || {
            let ada = account("Ada", true).await?;
            for _ in 0..8 {
                let answer = copy
                    .post("/admin/login")
                    .form([("email", ada.email.as_str()), ("password", "not-the-password")])
                    .await;
                let said = answer.session("errors").map(ToString::to_string).unwrap_or_default();
                if !said.contains("Too many") {
                    looked_at += 1;
                }
            }

            Ok::<_, laravel::Error>(())
        })
        .await?;
        let said = warned("unless this store is one every copy shares");
        assert_eq!(said.len(), 1, "each copy says so itself, once: {said:?}");
        assert!(said[0].contains("`mine`"), "{}", said[0]);
    }
    assert_eq!(looked_at, 10, "five at each copy");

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
