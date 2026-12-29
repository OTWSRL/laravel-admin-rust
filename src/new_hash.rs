//! The hash of a new password, made while nothing is held for it.
//!
//! A hash is slow on purpose: a good part of a second, and several in a build that isn't optimised. A change has five seconds
//! once it holds what others wait for, and holds a database connection as well. So it isn't made in there.
//!
//! Nor is it made for every form that arrives. Whether a change is made is found out behind what it holds, and one that is
//! refused costs nobody a hash. Where all that the request has read says that it will be made, the hash comes first. Where
//! something may stand against it, the change finds out first: it ends before the first thing it writes, the hash is made,
//! and the change is made from its beginning.

use std::fmt;
use std::sync::Arc;

use laravel::hash::{self, Password, PasswordHash};
use tokio::sync::Semaphore;

use crate::user::AdminUser;

tokio::task_local! {
    /// What was hashed for the change under way, and what it came to.
    static HASHED: (Password, PasswordHash);
}

/// What a change ends with that has found nothing against it and has a password to store that isn't hashed yet.
#[derive(Debug)]
struct NotHashed;

impl fmt::Display for NotHashed {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("the new password isn't hashed yet")
    }
}

impl std::error::Error for NotHashed {}

/// The hash of a password that a change is to store.
pub(crate) struct NewHash {
    password: Option<Password>,
    comes_first: bool,
    /// For changes that go one after another behind one lock, and would be hashed for beside each other.
    one_at_a_time: Option<Arc<Semaphore>>,
    made: Option<PasswordHash>,
}

impl NewHash {
    /// `comes_first` where nothing the request knows stands against the change. Something may that has become so since, and
    /// then the change is refused as ever and the hash was made for nothing.
    pub(crate) fn of(password: Option<&Password>, comes_first: bool) -> Self {
        Self {
            password: password.cloned(),
            comes_first,
            one_at_a_time: None,
            made: None,
        }
    }

    pub(crate) fn in_line(self, one_at_a_time: Arc<Semaphore>) -> Self {
        Self {
            one_at_a_time: Some(one_at_a_time),
            ..self
        }
    }

    /// Makes `change`, which asks [`is_there`] before the first thing it writes. `None` where it ended there: nothing is held
    /// any more, the hash is made by now, and the change is to be made again from its beginning. All it looks at it looks at
    /// again then, so nothing depends on what was so before.
    pub(crate) async fn at_hand<T>(
        &mut self,
        change: impl Future<Output = laravel::Result<T>>,
    ) -> laravel::Result<Option<T>> {
        let Some(password) = self.password.clone() else {
            return change.await.map(Some);
        };
        // On the heap: a change is a large future, and this one stands around it.
        let change = Box::pin(change);
        if self.comes_first && self.made.is_none() {
            self.made = Some(self.make(&password).await?);
        }
        if let Some(hash) = &self.made {
            return HASHED.scope((password, hash.clone()), change).await.map(Some);
        }
        match change.await {
            Err(error) if error.is::<NotHashed>() => {}
            came_to => return came_to.map(Some),
        }
        self.made = Some(self.make(&password).await?);

        Ok(None)
    }

    async fn make(&self, password: &Password) -> laravel::Result<PasswordHash> {
        let _turn = match &self.one_at_a_time {
            Some(line) => Some(Arc::clone(line).acquire_owned().await?),
            None => None,
        };

        hash::make(password).await
    }
}

/// Ends the change this is asked in where `password` has to be hashed first. An application that doesn't say that it takes the
/// hash has it made as it stores the password.
pub(crate) fn is_there<U: AdminUser>(password: Option<&Password>) -> laravel::Result<()> {
    if U::HASHES_FIRST && password.is_some() && HASHED.try_with(|_| ()).is_err() {
        return Err(NotHashed.into());
    }

    Ok(())
}

/// The hash of `password` that was made for this change, or else one that is made now.
pub(crate) async fn of(password: &Password) -> laravel::Result<PasswordHash> {
    let made = HASHED.try_with(|(hashed, hash)| (hashed.as_str() == password.as_str()).then(|| hash.clone()));

    match made {
        Ok(Some(hash)) => Ok(hash),
        _ => hash::make(password).await,
    }
}
