//! The admin asks the cache store itself whether it keeps what it is given, before anything of
//! the admin's is answered. The settings name a kind of store, and the framework lets an
//! application put a driver of its own under any name, the built-in ones included: so the name
//! says nothing of what the store does with a count.
//!
//! One test, so that nothing else in this binary writes to the log it reads.

mod common;

use std::collections::BTreeMap;
use std::future::{Future, IntoFuture};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::Poll;
use std::time::{Duration, Instant};

use common::*;
use laravel::cache::{DiscardStore, MemoryStore, Store};
use laravel::config::cache::{Cache, StoreConfig};
use laravel::foundation::ApplicationBuilder;
use laravel::testing::prelude::*;
use laravel::time::ToSpan;

/// A store that keeps what it is given and counts what is asked of it. It can be made to fail,
/// to take its time, to give no answer for as long as it is told to, to take a value and keep
/// nothing, and to make a write wait as a lock on its table would.
#[derive(Clone, Default)]
struct Watched {
    kept: Arc<MemoryStore>,
    asked: Arc<AtomicUsize>,
    down: Arc<AtomicBool>,
    /// How long each operation takes, in milliseconds.
    slow: Arc<AtomicU64>,
    hangs: Arc<AtomicBool>,
    /// The next operation never answers, as one does whose connection was lost without being
    /// closed. Every operation after it answers.
    hangs_once: Arc<AtomicBool>,
    /// Taking a value away answers with an error.
    cannot_forget: Arc<AtomicBool>,
    /// What was written and not taken away again, each with the life it was given, in seconds.
    left: Arc<Mutex<BTreeMap<String, u64>>>,
    /// It answers every write as done and keeps none.
    loses: Arc<AtomicBool>,
    /// It answers every read with one value of its own, whatever the key.
    echoes: Arc<AtomicBool>,
    /// How long a write waits before it lands, in seconds, as one does behind a lock on the
    /// cache table. The store is not made to wait that long here: a value whose life was up
    /// by the time it landed is gone when it is read, and that is all the wait does to it.
    held: Arc<AtomicU64>,
}

impl Watched {
    async fn up(&self) -> laravel::Result<()> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        if self.hangs_once.swap(false, Ordering::SeqCst) {
            std::future::pending::<()>().await;
        }
        while self.hangs.load(Ordering::SeqCst) {
            laravel::task::sleep(5.milliseconds()).await;
        }
        let slow = self.slow.load(Ordering::SeqCst);
        if slow > 0 {
            laravel::task::sleep(Duration::from_millis(slow)).await;
        }
        if self.down.load(Ordering::SeqCst) {
            return Err(laravel::Error::msg("the store is down"));
        }

        Ok(())
    }

    fn left(&self) -> BTreeMap<String, u64> {
        self.left.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Whether a value written with the life `ttl` is there to be read afterwards.
    fn lands(&self, ttl: Duration) -> bool {
        !self.loses.load(Ordering::SeqCst) && ttl.as_secs() > self.held.load(Ordering::SeqCst)
    }
}

impl Store for Watched {
    async fn get(&self, key: &str) -> laravel::Result<Option<String>> {
        self.up().await?;
        if self.echoes.load(Ordering::SeqCst) {
            return Ok(Some("\"what every key holds\"".to_owned()));
        }
        self.kept.get(key).await
    }

    async fn put(&self, key: &str, value: String, ttl: Duration) -> laravel::Result<()> {
        self.up().await?;
        if !self.lands(ttl) {
            return Ok(());
        }
        self.left
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key.to_owned(), ttl.as_secs());
        self.kept.put(key, value, ttl).await
    }

    async fn add(&self, key: &str, value: String, ttl: Duration) -> laravel::Result<bool> {
        self.up().await?;
        if !self.lands(ttl) {
            return Ok(true);
        }
        self.kept.add(key, value, ttl).await
    }

    async fn increment(&self, key: &str, by: i64) -> laravel::Result<Option<i64>> {
        self.up().await?;
        self.kept.increment(key, by).await
    }

    async fn forget(&self, key: &str) -> laravel::Result<bool> {
        self.up().await?;
        if self.cannot_forget.load(Ordering::SeqCst) {
            return Err(laravel::Error::msg("the store can't take that away"));
        }
        self.left.lock().unwrap_or_else(PoisonError::into_inner).remove(key);
        self.kept.forget(key).await
    }

    async fn flush(&self) -> laravel::Result<()> {
        self.up().await?;
        self.kept.flush().await
    }

    async fn compare_and_swap(
        &self,
        key: &str,
        current: Option<&str>,
        new: String,
        ttl: Duration,
    ) -> laravel::Result<bool> {
        self.up().await?;
        if !self.lands(ttl) {
            return Ok(true);
        }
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

/// Runs `futures` at the same time, on this task, and hands back what each answered.
async fn together<F: Future>(futures: Vec<F>) -> Vec<F::Output> {
    let mut running: Vec<_> = futures
        .into_iter()
        .map(|future| (Box::pin(future), None::<F::Output>))
        .collect();
    std::future::poll_fn(|context| {
        let mut waiting = false;
        for (future, done) in &mut running {
            if done.is_none() {
                match future.as_mut().poll(context) {
                    Poll::Ready(answer) => *done = Some(answer),
                    Poll::Pending => waiting = true,
                }
            }
        }
        if waiting { Poll::Pending } else { Poll::Ready(()) }
    })
    .await;

    running
        .into_iter()
        .map(|(_, done)| done.expect("every one answered"))
        .collect()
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
    listing(watched, None)
}

/// An application with the store `watched` under the name `mine`. Its default cache store is
/// that store, or a list of stores tried in turn when one is given.
fn listing(watched: &Watched, list: Option<[&'static str; 2]>) -> Application {
    let watched = watched.clone();
    site(
        bare()
            .with_config(move |config, _| {
                let cache = config.section_mut::<Cache>();
                cache.add_store("mine", StoreConfig::from(StoreConfig::custom("watched")));
                cache.add_store("nowhere", StoreConfig::from(StoreConfig::custom("void")));
                cache.default = "mine".to_owned();
                if let Some(list) = list {
                    cache.add_store("listed", StoreConfig::failover(list));
                    cache.default = "listed".to_owned();
                }
            })
            .with_services(move |app| {
                let watched = watched.clone();
                app.cache().extend("watched", move |_, _| {
                    let watched = watched.clone();
                    async move { Ok(watched) }
                });
                app.cache().extend("void", |_, _| async { Ok(DiscardStore) });
            }),
    )
    .create()
}

/// The lines that say a store was given a value and kept none, since the last look.
fn kept_nothing() -> Vec<String> {
    logged("it was not there")
}

/// The answers of `requests` to the admin's sign-in page that arrive together.
async fn at_once(app: &Application, requests: usize) -> Vec<u16> {
    together((0..requests).map(|_| app.get("/admin/login").into_future()).collect())
        .await
        .iter()
        .map(|answer| answer.status().as_u16())
        .collect()
}

/// Waits until the admin's sign-in page answers `status`, and says whether it came to.
async fn comes_to_answer(app: &Application, status: u16) -> bool {
    for _ in 0..400 {
        if app.get("/admin/login").await.status().as_u16() == status {
            return true;
        }
        laravel::task::sleep(10.milliseconds()).await;
    }

    false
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
        let said = answer.session("errors").map(ToString::to_string).unwrap_or_default();
        if said.contains("Too many") {
            too_many += 1;
        } else {
            looked_at += 1;
        }
    }

    (looked_at, too_many, off)
}

#[laravel::test]
async fn a_store_that_keeps_no_count_is_one_the_admin_is_not_served_on_whatever_its_settings_call_it()
-> laravel::Result<()> {
    keep_the_log();
    logged("");

    // The control: a store that keeps what it is given. Five tries are looked at and the rest
    // refused, and nothing is said.
    let app = site(bare().with_env("CACHE_STORE", "memory")).create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        assert_eq!(twelve_wrong(&app, &ada.email).await, (5, 7, 0));
        assert!(logged("503").is_empty());

        Ok::<_, laravel::Error>(())
    })
    .await?;

    // A driver of the application's own that keeps nothing, under a built-in name; a custom
    // store that keeps nothing; a list whose first store is so replaced. The settings read as a
    // store that keeps: the store itself says it doesn't.
    for (said_of, named, app) in [
        ("`database`, replaced", "`database`", replaced("database", "database")),
        ("`redis`, replaced", "`redis`", replaced("redis", "redis")),
        (
            "a custom store",
            "`mine`",
            with_stores("mine", [("mine", StoreConfig::from(StoreConfig::custom("void")))]),
        ),
        (
            "a list that begins with one",
            "`listed`",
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
        assert!(logged("503").is_empty(), "{said_of}: the settings alone don't say it");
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
                assert_eq!(
                    app.get(path).acting_as(&ada).await.status().as_u16(),
                    503,
                    "{said_of}: {path}"
                );
            }
            app.get("/").await.assert_ok();

            Ok::<_, laravel::Error>(())
        })
        .await?;
        let said = kept_nothing();
        assert_eq!(
            said.len(),
            1,
            "{said_of}: said once a minute, however many ask: {said:?}"
        );
        assert!(said[0].contains("CACHE_STORE"), "{}", said[0]);
        assert!(said[0].contains(named), "the store is named: {}", said[0]);
        assert!(!said[0].contains("  "), "one line, with single spaces: {}", said[0]);
        // A minute on it is said again, once: the admin is still answering `503`.
        app.travel(61.seconds());
        for _ in 0..3 {
            assert_eq!(app.get("/admin/login").await.status().as_u16(), 503, "{said_of}");
        }
        assert_eq!(kept_nothing().len(), 1, "{said_of}: one line a minute");
    }

    // A list whose later store keeps nothing by a driver of the application's own: the list
    // counts in its first store today, and in that one on the day the first is down. Each
    // store behind a list is asked, so the later one is found before it is ever counted in.
    for (said_of, named, app) in [
        (
            "a list that ends with one",
            "`mine`",
            with_stores(
                "listed",
                [
                    ("mine", StoreConfig::from(StoreConfig::custom("void"))),
                    ("listed", StoreConfig::failover(["memory", "mine"])),
                ],
            ),
        ),
        (
            "a list in a list that ends with one replaced under a name of the framework's",
            "`redis`",
            site(
                bare()
                    .with_config(|config, _| {
                        let cache = config.section_mut::<Cache>();
                        cache.add_store("inner", StoreConfig::failover(["memory", "redis"]));
                        cache.add_store("listed", StoreConfig::failover(["memory", "inner"]));
                        cache.default = "listed".to_owned();
                    })
                    .with_services(|app| {
                        app.cache().extend("redis", |_, _| async { Ok(DiscardStore) });
                    }),
            )
            .create(),
        ),
    ] {
        app.boot().await?;
        assert!(logged("503").is_empty(), "{said_of}: the settings alone don't say it");
        assert_eq!(app.get("/admin/login").await.status().as_u16(), 503, "{said_of}");
        let answer = app.get("/admin/login").await;
        assert_eq!(answer.status().as_u16(), 503, "{said_of}");
        assert_eq!(
            answer.text(),
            "The admin can't be served right now. The application's log says why.",
            "{said_of}: nothing of the store, and nothing of the request"
        );
        app.get("/").await.assert_ok();
        let said = kept_nothing();
        assert_eq!(said.len(), 1, "{said_of}: said once: {said:?}");
        assert!(said[0].contains(named), "the store is named: {}", said[0]);
    }

    // What the asking costs: three operations of the store, once (a value is written, read
    // back and taken away again).
    let watched = Watched::default();
    let app = watching(&watched);
    app.get("/admin/login").await.assert_ok();
    assert_eq!(watched.asked.load(Ordering::SeqCst), 3);
    app.get("/admin/login").await.assert_ok();
    assert_eq!(watched.asked.load(Ordering::SeqCst), 3);
    assert_eq!(watched.kept.get("anything").await?, None);

    // A start asks the store nothing: a console command runs on a store that isn't there yet.
    let watched = Watched::default();
    watched.slow.store(50, Ordering::SeqCst);
    let app = watching(&watched);
    app.boot().await?;
    assert_eq!(watched.asked.load(Ordering::SeqCst), 0, "the start asked the store");

    // The first request asks it. A hundred that arrive together, before there is an answer,
    // are one asking: the first begins it and the others wait for what it is told. No request
    // after them asks again.
    let first = at_once(&app, 100).await;
    assert!(first.iter().all(|status| *status == 200), "{first:?}");
    assert_eq!(
        watched.asked.load(Ordering::SeqCst),
        3,
        "one asking for all of them: three operations"
    );
    app.get("/admin/login").await.assert_ok();
    app.get("/admin").await;
    assert_eq!(
        watched.asked.load(Ordering::SeqCst),
        3,
        "asked once in the application's life"
    );
    assert!(logged("503").is_empty());

    // A write that waits behind a lock on the cache table for as long as an asking lives, as the
    // first request arrives: the value the store is given lives far longer than that, so it is
    // there when it is read, and the admin is served. A value of a few seconds' life would be
    // gone by then, and a store that keeps would be taken for one that doesn't.
    let watched = Watched::default();
    watched.held.store(30, Ordering::SeqCst);
    let app = watching(&watched);
    app.get("/admin/login").await.assert_ok();
    assert!(logged("503").is_empty());

    // "It kept nothing" is remembered for nobody. A store that keeps nothing is asked again by
    // the next request, and from the moment it keeps the admin is served, with no new start.
    let watched = Watched::default();
    watched.loses.store(true, Ordering::SeqCst);
    let app = watching(&watched);
    for asked in [3, 6, 9] {
        assert_eq!(app.get("/admin/login").await.status().as_u16(), 503);
        assert_eq!(watched.asked.load(Ordering::SeqCst), asked, "each request asks again");
    }
    // Two hundred at once, while it keeps nothing, are one asking, not two hundred.
    watched.slow.store(50, Ordering::SeqCst);
    let off = at_once(&app, 200).await;
    assert!(off.iter().all(|status| *status == 503), "{off:?}");
    assert_eq!(watched.asked.load(Ordering::SeqCst), 12, "one asking for all of them");
    watched.slow.store(0, Ordering::SeqCst);
    assert_eq!(kept_nothing().len(), 1, "one line for all of that");
    watched.loses.store(false, Ordering::SeqCst);
    app.get("/admin/login").await.assert_ok();
    assert_eq!(watched.asked.load(Ordering::SeqCst), 15);
    app.get("/admin/login").await.assert_ok();
    assert_eq!(
        watched.asked.load(Ordering::SeqCst),
        15,
        "it kept: nothing is asked again"
    );
    assert!(logged("503").is_empty());

    // A store that answers a read with something, and not with what it was given, keeps
    // nothing either: the value is compared.
    let watched = Watched::default();
    watched.loses.store(true, Ordering::SeqCst);
    watched.echoes.store(true, Ordering::SeqCst);
    let app = watching(&watched);
    assert_eq!(app.get("/admin/login").await.status().as_u16(), 503);
    assert_eq!(kept_nothing().len(), 1);

    // A store that can't be asked answers nothing for that request, and the next one asks
    // again.
    let watched = Watched::default();
    watched.down.store(true, Ordering::SeqCst);
    let app = watching(&watched);
    for _ in 0..3 {
        assert_eq!(app.get("/admin/login").await.status().as_u16(), 503);
    }
    let all = logged("");
    assert!(
        !all.iter().any(|line| line.contains("it was not there")),
        "a store that is down is not a store that keeps nothing: {all:?}"
    );
    let said: Vec<_> = all
        .iter()
        .filter(|line| line.contains("answered with an error"))
        .collect();
    assert_eq!(said.len(), 1, "said once a minute while it lasts: {all:?}");
    assert!(
        said[0].contains("CACHE_STORE") && said[0].contains("`mine`"),
        "{}",
        said[0]
    );
    assert!(
        !said[0].contains("the store is down"),
        "the store's own error is not copied: {}",
        said[0]
    );
    assert!(!said[0].contains("  "), "one line, with single spaces: {}", said[0]);
    watched.down.store(false, Ordering::SeqCst);
    app.get("/admin/login").await.assert_ok();
    app.get("/").await.assert_ok();
    // Down again, once it has answered: the admin goes on, and the store's own failure is the
    // sign-in's to meet.
    watched.down.store(true, Ordering::SeqCst);
    app.get("/admin/login").await.assert_ok();
    assert!(logged("503").is_empty());

    // A store that gives no answer. The request that began the asking waits five seconds for
    // it and is answered `503`; the asking goes on by itself. Whoever comes while it does is
    // answered `503` at once and asks the store nothing: one operation is on its way, however
    // many ask. The site's own page is served beside them.
    let watched = Watched::default();
    watched.hangs.store(true, Ordering::SeqCst);
    let app = watching(&watched);
    let began = Instant::now();
    assert_eq!(app.get("/admin/login").await.status().as_u16(), 503);
    let waited = began.elapsed();
    assert!(
        (Duration::from_secs(4)..Duration::from_secs(20)).contains(&waited),
        "the first waits its five seconds, and not for the store: {waited:?}"
    );
    let began = Instant::now();
    let beside = at_once(&app, 50).await;
    assert!(beside.iter().all(|status| *status == 503), "{beside:?}");
    assert!(
        began.elapsed() < Duration::from_secs(3),
        "answered at once: {:?}",
        began.elapsed()
    );
    app.get("/").await.assert_ok();
    assert_eq!(
        watched.asked.load(Ordering::SeqCst),
        1,
        "one asking, of one operation so far"
    );
    let said = logged("has no answer yet");
    assert_eq!(said.len(), 1, "said once a minute: {said:?}");
    assert!(said[0].contains("CACHE_STORE"), "{}", said[0]);
    assert!(!said[0].contains("  "), "one line, with single spaces: {}", said[0]);
    // It answers: the same asking ends, and the admin is served, with no new start.
    watched.hangs.store(false, Ordering::SeqCst);
    assert!(comes_to_answer(&app, 200).await, "served once the store answers");
    assert_eq!(watched.asked.load(Ordering::SeqCst), 3, "the one asking, and no second");

    // A list whose first store is down when the first request arrives: the list counts in its
    // second, which keeps, so the admin is served. The first is asked again when it may be
    // back, and is held to the same question then.
    let watched = Watched::default();
    watched.down.store(true, Ordering::SeqCst);
    let app = listing(&watched, Some(["mine", "memory"]));
    app.get("/admin/login").await.assert_ok();
    let before = watched.asked.load(Ordering::SeqCst);
    app.get("/admin/login").await.assert_ok();
    assert_eq!(
        watched.asked.load(Ordering::SeqCst),
        before,
        "not asked again at once: the list itself leaves a store that failed alone for a while"
    );
    watched.down.store(false, Ordering::SeqCst);
    app.travel(11.seconds());
    // The request that finds it is time passes, and waits for nothing: the store is asked
    // beside it.
    app.get("/admin/login").await.assert_ok();
    laravel::task::sleep(100.milliseconds()).await;
    let asked = watched.asked.load(Ordering::SeqCst);
    assert_eq!(asked, before + 3, "asked again once it may be back");
    app.travel(11.seconds());
    app.get("/admin/login").await.assert_ok();
    laravel::task::sleep(100.milliseconds()).await;
    assert_eq!(
        watched.asked.load(Ordering::SeqCst),
        asked,
        "and not again once it has answered"
    );
    assert!(logged("503").is_empty());

    // The same, with a first store that keeps nothing once it is back: from then the admin is
    // not served, though the list counts in a store that keeps.
    let watched = Watched::default();
    watched.down.store(true, Ordering::SeqCst);
    let app = listing(&watched, Some(["memory", "mine"]));
    app.get("/admin/login").await.assert_ok();
    watched.down.store(false, Ordering::SeqCst);
    watched.loses.store(true, Ordering::SeqCst);
    app.travel(11.seconds());
    app.get("/admin/login").await.assert_ok();
    assert!(comes_to_answer(&app, 503).await, "found once it is back");
    let said = kept_nothing();
    assert!(
        said.iter().all(|line| line.contains("`mine`")) && !said.is_empty(),
        "{said:?}"
    );
    // And served again from the moment it keeps.
    watched.loses.store(false, Ordering::SeqCst);
    app.get("/admin/login").await.assert_ok();

    // A list with a second store that keeps nothing under a driver of the application's own:
    // found at the first request, whatever the first store is doing.
    let watched = Watched::default();
    watched.down.store(true, Ordering::SeqCst);
    let app = listing(&watched, Some(["mine", "nowhere"]));
    assert_eq!(app.get("/admin/login").await.status().as_u16(), 503);
    assert_eq!(kept_nothing().len(), 1);

    // What an asking can leave in the store is one value for a process, with a life of
    // minutes. A store that keeps what it is given and answers the taking away with an error
    // is asked by every request: each asking writes over the last one's key.
    let watched = Watched::default();
    watched.cannot_forget.store(true, Ordering::SeqCst);
    let app = watching(&watched);
    for _ in 0..5 {
        assert_eq!(app.get("/admin/login").await.status().as_u16(), 503);
    }
    let left = watched.left();
    assert_eq!(left.len(), 1, "one key for a process, written over: {left:?}");
    assert!(
        left.values().all(|life| (31..=600).contains(life)),
        "longer than an asking lives, and minutes: {left:?}"
    );
    logged("");

    // One clock for each thing the log is told. A store that takes longer over the asking than
    // a request waits, and keeps nothing: the request's own line ("no answer yet") is written
    // first, and the line that names the store and says it kept nothing is written all the
    // same when the asking ends.
    let watched = Watched::default();
    watched.loses.store(true, Ordering::SeqCst);
    watched.slow.store(2_000, Ordering::SeqCst);
    let app = watching(&watched);
    assert_eq!(app.get("/admin/login").await.status().as_u16(), 503);
    assert_eq!(logged("has no answer yet").len(), 1);
    laravel::task::sleep(3.seconds()).await;
    let said = kept_nothing();
    assert_eq!(said.len(), 1, "the asking's own line, beside the request's: {said:?}");
    assert!(said[0].contains("`mine`"), "the store is named: {}", said[0]);
    watched.slow.store(0, Ordering::SeqCst);
    logged("");

    // An asking has an end of its own. A store whose first write never answers, as on a
    // connection that was lost without being closed, and that answers everything after it:
    // the asking that met the lost write is given up after thirty seconds, the next request
    // begins another, and the admin is served, with no new start.
    let lost_once = Watched::default();
    lost_once.hangs_once.store(true, Ordering::SeqCst);
    let alone = watching(&lost_once);
    // The same behind a list, for a store that was down at the first request: asked again
    // when it may be back, its first operation never answers. It keeps nothing after that,
    // and has to be found.
    let behind = Watched::default();
    behind.down.store(true, Ordering::SeqCst);
    let listed = listing(&behind, Some(["memory", "mine"]));
    listed.get("/admin/login").await.assert_ok();
    behind.down.store(false, Ordering::SeqCst);
    behind.loses.store(true, Ordering::SeqCst);
    behind.hangs_once.store(true, Ordering::SeqCst);
    listed.travel(11.seconds());
    listed.get("/admin/login").await.assert_ok();

    let began = Instant::now();
    assert_eq!(alone.get("/admin/login").await.status().as_u16(), 503);
    for _ in 0..3 {
        assert_eq!(alone.get("/admin/login").await.status().as_u16(), 503);
    }
    assert_eq!(
        lost_once.asked.load(Ordering::SeqCst),
        1,
        "one asking, still on its way"
    );
    // Until the asking's time is over, counted from when it began.
    laravel::task::sleep(Duration::from_secs(31).saturating_sub(began.elapsed())).await;
    assert!(
        comes_to_answer(&alone, 200).await,
        "served once the lost asking was given up and another was begun"
    );
    assert_eq!(
        lost_once.asked.load(Ordering::SeqCst),
        4,
        "the write that never answered, and one asking after it"
    );
    let said = logged("gave no answer in 30 seconds");
    assert!(!said.is_empty(), "the log says the asking was given up");
    assert!(said[0].contains("CACHE_STORE"), "{}", said[0]);
    assert!(!said[0].contains("  "), "one line, with single spaces: {}", said[0]);
    // The store behind the list: its lost asking was given up too, and it is asked again.
    listed.travel(11.seconds());
    listed.get("/admin/login").await;
    assert!(
        comes_to_answer(&listed, 503).await,
        "a store of a list that keeps nothing is found after an asking of it was lost"
    );

    Ok(())
}
