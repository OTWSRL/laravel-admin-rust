//! The admin asks the cache store itself whether it keeps a count, once in the life of an
//! application that serves, before anything of the admin's is answered. The settings name a kind
//! of store, and the framework lets an application put a driver of its own under any name, the
//! built-in ones included: so the name says nothing of what the store does with a count.
//!
//! One test, so that nothing else in this binary writes to the log it reads.

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use common::*;
use laravel::cache::{DiscardStore, MemoryStore, Store};
use laravel::config::cache::{Cache, StoreConfig};
use laravel::foundation::ApplicationBuilder;
use laravel::testing::prelude::*;

/// A store that keeps what it is given, counts what is asked of it, and can be made to fail.
#[derive(Clone, Default)]
struct Watched {
    kept: Arc<MemoryStore>,
    asked: Arc<AtomicUsize>,
    down: Arc<AtomicBool>,
}

impl Watched {
    fn up(&self) -> laravel::Result<()> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        if self.down.load(Ordering::SeqCst) {
            return Err(laravel::Error::msg("the store is down"));
        }

        Ok(())
    }
}

impl Store for Watched {
    async fn get(&self, key: &str) -> laravel::Result<Option<String>> {
        self.up()?;
        self.kept.get(key).await
    }

    async fn put(&self, key: &str, value: String, ttl: Duration) -> laravel::Result<()> {
        self.up()?;
        self.kept.put(key, value, ttl).await
    }

    async fn add(&self, key: &str, value: String, ttl: Duration) -> laravel::Result<bool> {
        self.up()?;
        self.kept.add(key, value, ttl).await
    }

    async fn increment(&self, key: &str, by: i64) -> laravel::Result<Option<i64>> {
        self.up()?;
        self.kept.increment(key, by).await
    }

    async fn forget(&self, key: &str) -> laravel::Result<bool> {
        self.up()?;
        self.kept.forget(key).await
    }

    async fn flush(&self) -> laravel::Result<()> {
        self.up()?;
        self.kept.flush().await
    }

    async fn compare_and_swap(
        &self,
        key: &str,
        current: Option<&str>,
        new: String,
        ttl: Duration,
    ) -> laravel::Result<bool> {
        self.up()?;
        self.kept.compare_and_swap(key, current, new, ttl).await
    }

    async fn acquire_lock(&self, name: &str, owner: &str, ttl: Duration) -> laravel::Result<bool> {
        self.kept.acquire_lock(name, owner, ttl).await
    }

    async fn release_lock(&self, name: &str, owner: &str) -> laravel::Result<bool> {
        self.kept.release_lock(name, owner).await
    }

    async fn force_release_lock(&self, name: &str) -> laravel::Result<()> {
        self.kept.force_release_lock(name).await
    }
}

fn site(builder: ApplicationBuilder) -> ApplicationBuilder {
    builder.with_routing(|routing, _| {
        routing.web(|route| {
            route.get("/", async || "The site's own home page.");
        });
    })
}

/// An application whose cache store `default` is of the framework's own kind by its settings,
/// and kept by a driver of the application's own that keeps nothing, registered under `driver`.
fn replaced(default: &'static str, driver: &'static str) -> Application {
    site(bare().with_env("CACHE_STORE", default).with_services(move |app| {
        app.cache().extend(driver, |_, _| async { Ok(DiscardStore) });
    }))
    .create()
}

/// An application whose default cache store is `default`, with `stores` added to the
/// framework's own, and a driver `void` that keeps nothing.
fn with_stores<const N: usize>(default: &'static str, stores: [(&'static str, StoreConfig); N]) -> Application {
    site(
        bare()
            .with_config(move |config, _| {
                let cache = config.section_mut::<Cache>();
                for (name, store) in stores.clone() {
                    cache.add_store(name, store);
                }
                cache.default = default.to_owned();
            })
            .with_services(|app| {
                app.cache().extend("void", |_, _| async { Ok(DiscardStore) });
            }),
    )
    .create()
}

/// An application whose default cache store is `watched`.
fn watching(watched: &Watched) -> Application {
    let watched = watched.clone();
    site(
        bare()
            .with_config(|config, _| {
                let cache = config.section_mut::<Cache>();
                cache.add_store("mine", StoreConfig::from(StoreConfig::custom("watched")));
                cache.default = "mine".to_owned();
            })
            .with_services(move |app| {
                let watched = watched.clone();
                app.cache().extend("watched", move |_, _| {
                    let watched = watched.clone();
                    async move { Ok(watched) }
                });
            }),
    )
    .create()
}

/// The lines that say the admin is switched off, since the last look.
fn switched_off() -> Vec<String> {
    logged("The admin is switched off")
}

/// Twelve wrong passwords for one address from one client: how many were looked at, how many
/// were refused as one too many, and how many the switched-off admin answered.
async fn twelve_wrong(app: &Application, email: &str) -> (usize, usize, usize) {
    let (mut looked_at, mut too_many, mut off) = (0, 0, 0);
    for _ in 0..12 {
        let answer = app
            .post("/admin/login")
            .form([("email", email), ("password", "not-the-password")])
            .await;
        if answer.status().as_u16() == 503 {
            off += 1;
            continue;
        }
        let errors = answer.session_errors();
        let said = errors.first("email").unwrap_or_default();
        if said.contains("Too many") {
            too_many += 1;
        } else {
            looked_at += 1;
        }
    }

    (looked_at, too_many, off)
}

#[laravel::test]
async fn a_store_that_keeps_no_count_switches_the_admin_off_whatever_its_settings_call_it() -> laravel::Result<()> {
    keep_the_log();
    logged("");

    // The control: a store that keeps what it is given. Five tries are looked at and the rest
    // refused, and nothing is said.
    let app = site(bare().with_env("CACHE_STORE", "memory")).create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        assert_eq!(twelve_wrong(&app, &ada.email).await, (5, 7, 0));
        assert!(switched_off().is_empty());

        Ok::<_, laravel::Error>(())
    })
    .await?;

    // A driver of the application's own that keeps nothing, under a built-in name; a custom
    // store that keeps nothing; a list whose first store is so replaced. The settings read as a
    // store that keeps: the store itself says it doesn't.
    for (said_of, app) in [
        ("`database`, replaced", replaced("database", "database")),
        ("`redis`, replaced", replaced("redis", "redis")),
        (
            "a custom store",
            with_stores("mine", [("mine", StoreConfig::from(StoreConfig::custom("void")))]),
        ),
        (
            "a list that begins with one",
            with_stores(
                "listed",
                [
                    ("mine", StoreConfig::from(StoreConfig::custom("void"))),
                    ("listed", StoreConfig::failover(["mine", "memory"])),
                ],
            ),
        ),
    ] {
        app.boot().await?;
        assert!(switched_off().is_empty(), "{said_of}: the settings alone don't say it");
        app.scope(async || {
            let ada = account("Ada", true).await?;
            assert_eq!(
                twelve_wrong(&app, &ada.email).await,
                (0, 0, 12),
                "{said_of}: no password is looked at"
            );
            let sign_in = app
                .post("/admin/login")
                .form([("email", ada.email.as_str()), ("password", PASSWORD)])
                .await;
            assert_eq!(sign_in.status().as_u16(), 503, "{said_of}: nobody is signed in");
            assert!(sign_in.headers().get("set-cookie").is_none(), "{said_of}: no session");
            for path in ["/admin", "/admin/users", "/admin/confirm", "/admin/no-such-page"] {
                assert_eq!(app.get(path).acting_as(&ada).await.status().as_u16(), 503, "{said_of}: {path}");
            }
            app.get("/").await.assert_ok();

            Ok::<_, laravel::Error>(())
        })
        .await?;
        let said = switched_off();
        assert_eq!(said.len(), 1, "{said_of}: said once, however many ask: {said:?}");
        assert!(said[0].contains("CACHE_STORE"), "{}", said[0]);
        assert!(!said[0].contains("  "), "one line, with single spaces: {}", said[0]);
    }

    // A start asks the store nothing: a console command runs on a store that isn't there yet.
    let watched = Watched::default();
    let app = watching(&watched);
    app.boot().await?;
    assert_eq!(watched.asked.load(Ordering::SeqCst), 0, "the start asked the store");

    // The first request asks it, once: a hundred that arrive together are one asking, and no
    // request after it asks again.
    let first = futures_util::future::join_all((0..100).map(|_| app.get("/admin/login"))).await;
    assert!(first.iter().all(|answer| answer.status().as_u16() == 200));
    let asking = watched.asked.load(Ordering::SeqCst);
    assert!((1..=12).contains(&asking), "one asking of a few operations, not {asking}");
    app.get("/admin/login").await.assert_ok();
    app.get("/admin").await;
    assert_eq!(watched.asked.load(Ordering::SeqCst), asking, "asked once in the application's life");
    // What it asked with is gone again: the store holds nothing of the asking.
    assert!(switched_off().is_empty());

    // A store that can't be asked answers nothing for that request, and the next one asks
    // again: "don't know" is kept for nobody.
    let watched = Watched::default();
    watched.down.store(true, Ordering::SeqCst);
    let app = watching(&watched);
    for _ in 0..3 {
        assert_eq!(app.get("/admin/login").await.status().as_u16(), 503);
    }
    assert!(switched_off().is_empty(), "a store that is down is not a store that keeps nothing");
    let said = logged("can't be asked");
    assert_eq!(said.len(), 1, "said once while it lasts: {said:?}");
    watched.down.store(false, Ordering::SeqCst);
    app.get("/admin/login").await.assert_ok();
    app.get("/").await.assert_ok();

    Ok(())
}
