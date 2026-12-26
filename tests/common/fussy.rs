//! A cache store that keeps what it is given, and errs or says nothing where a test says so.

use std::time::Duration;

use laravel::cache::{MemoryStore, Store};
use laravel::config::cache::{Cache, StoreConfig};
use laravel::foundation::ApplicationBuilder;

/// Whether this is what the test means: the store is asked to do it (`get`, `put`, `add`, …) with this key.
type Means = fn(what: &str, key: &str) -> bool;

#[derive(Clone)]
struct Fussy {
    kept: MemoryStore,
    refuses: Means,
    is_silent: Means,
}

impl Fussy {
    async fn takes(&self, what: &str, key: &str) -> laravel::Result<()> {
        if (self.is_silent)(what, key) {
            return std::future::pending().await;
        }
        if (self.refuses)(what, key) {
            return Err(laravel::Error::msg("the store can't do that"));
        }

        Ok(())
    }
}

impl Store for Fussy {
    async fn get(&self, key: &str) -> laravel::Result<Option<String>> {
        self.takes("get", key).await?;
        self.kept.get(key).await
    }

    async fn put(&self, key: &str, value: String, ttl: Duration) -> laravel::Result<()> {
        self.takes("put", key).await?;
        self.kept.put(key, value, ttl).await
    }

    async fn add(&self, key: &str, value: String, ttl: Duration) -> laravel::Result<bool> {
        self.takes("add", key).await?;
        self.kept.add(key, value, ttl).await
    }

    async fn increment(&self, key: &str, by: i64) -> laravel::Result<Option<i64>> {
        self.takes("increment", key).await?;
        self.kept.increment(key, by).await
    }

    async fn forget(&self, key: &str) -> laravel::Result<bool> {
        self.takes("forget", key).await?;
        self.kept.forget(key).await
    }

    async fn flush(&self) -> laravel::Result<()> {
        self.kept.flush().await
    }

    async fn compare_and_swap(
        &self,
        key: &str,
        current: Option<&str>,
        new: String,
        ttl: Duration,
    ) -> laravel::Result<bool> {
        self.takes("compare_and_swap", key).await?;
        self.kept.compare_and_swap(key, current, new, ttl).await
    }

    async fn acquire_lock(&self, name: &str, owner: &str, ttl: Duration) -> laravel::Result<bool> {
        self.kept.acquire_lock(name, owner, ttl).await
    }

    async fn release_lock(&self, name: &str, owner: &str) -> laravel::Result<bool> {
        self.kept.release_lock(name, owner).await
    }
}

fn with_store(host: ApplicationBuilder, refuses: Means, is_silent: Means) -> ApplicationBuilder {
    host.with_config(|config, _| {
        let cache = config.section_mut::<Cache>();
        cache.add_store("mine", StoreConfig::from(StoreConfig::custom("fussy")));
        cache.default = "mine".to_owned();
    })
    .with_services(move |app| {
        let store = Fussy {
            kept: MemoryStore::default(),
            refuses,
            is_silent,
        };
        app.cache().extend("fussy", move |_, _| {
            let store = store.clone();
            async { Ok(store) }
        });
    })
}

/// `host` with a cache store that errs where `refuses` says so.
pub fn store_that_refuses(host: ApplicationBuilder, refuses: Means) -> ApplicationBuilder {
    with_store(host, refuses, |_, _| false)
}

/// `host` with a cache store that never answers where `is_silent` says so.
#[allow(dead_code)]
pub fn store_that_is_silent(host: ApplicationBuilder, is_silent: Means) -> ApplicationBuilder {
    with_store(host, |_, _| false, is_silent)
}
