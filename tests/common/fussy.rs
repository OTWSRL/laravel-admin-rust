//! A cache store that keeps what it is given and errs where a test says so.

use std::time::Duration;

use laravel::cache::{MemoryStore, Store};
use laravel::config::cache::{Cache, StoreConfig};
use laravel::foundation::ApplicationBuilder;

/// Whether the store errs when it is asked to do this (`get`, `put`, `add`, …) with this key.
type Refuses = fn(what: &str, key: &str) -> bool;

#[derive(Clone)]
struct Fussy {
    kept: MemoryStore,
    refuses: Refuses,
}

impl Fussy {
    fn takes(&self, what: &str, key: &str) -> laravel::Result<()> {
        if (self.refuses)(what, key) {
            return Err(laravel::Error::msg("the store can't do that"));
        }

        Ok(())
    }
}

impl Store for Fussy {
    async fn get(&self, key: &str) -> laravel::Result<Option<String>> {
        self.takes("get", key)?;
        self.kept.get(key).await
    }

    async fn put(&self, key: &str, value: String, ttl: Duration) -> laravel::Result<()> {
        self.takes("put", key)?;
        self.kept.put(key, value, ttl).await
    }

    async fn add(&self, key: &str, value: String, ttl: Duration) -> laravel::Result<bool> {
        self.takes("add", key)?;
        self.kept.add(key, value, ttl).await
    }

    async fn increment(&self, key: &str, by: i64) -> laravel::Result<Option<i64>> {
        self.takes("increment", key)?;
        self.kept.increment(key, by).await
    }

    async fn forget(&self, key: &str) -> laravel::Result<bool> {
        self.takes("forget", key)?;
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
        self.takes("compare_and_swap", key)?;
        self.kept.compare_and_swap(key, current, new, ttl).await
    }

    async fn acquire_lock(&self, name: &str, owner: &str, ttl: Duration) -> laravel::Result<bool> {
        self.kept.acquire_lock(name, owner, ttl).await
    }

    async fn release_lock(&self, name: &str, owner: &str) -> laravel::Result<bool> {
        self.kept.release_lock(name, owner).await
    }
}

/// `host` with this store as its cache.
pub fn store_that_refuses(host: ApplicationBuilder, refuses: Refuses) -> ApplicationBuilder {
    host.with_config(|config, _| {
        let cache = config.section_mut::<Cache>();
        cache.add_store("mine", StoreConfig::from(StoreConfig::custom("fussy")));
        cache.default = "mine".to_owned();
    })
    .with_services(move |app| {
        let store = Fussy {
            kept: MemoryStore::default(),
            refuses,
        };
        app.cache().extend("fussy", move |_, _| {
            let store = store.clone();
            async { Ok(store) }
        });
    })
}
