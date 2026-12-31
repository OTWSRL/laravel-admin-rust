//! What the admin counts in the application's cache store: the tries at a password and at a code, and the lines it holds to a
//! few a minute.
//!
//! The framework does the counting. Where the store is a table, MySQL and MariaDB may end one of several statements that
//! change the same count at the same moment, to break a deadlock, and the framework hands that on as an error: somebody whose
//! two tabs ask for their password at once would have an error page in one of them. Nothing of an ended count was kept, so
//! here it is counted again, and that once. A count that wasn't ended costs what it did.

use laravel::cache;
use laravel::rate_limit::{self, Limit, Quota, TooManyAttempts};
use laravel::time::Span;

use crate::unmade::Unmade;

/// How often something is counted before its error is said.
const TURNS: u32 = 5;

/// [`rate_limit::attempt`].
pub(crate) async fn attempt(key: &str, limit: Limit) -> laravel::Result<Result<Quota, TooManyAttempts>> {
    in_turns(|| rate_limit::attempt(key, limit)).await
}

/// [`rate_limit::clear`].
pub(crate) async fn clear(key: &str) -> laravel::Result<()> {
    in_turns(|| rate_limit::clear(key)).await
}

/// Takes the place `key` for `lives`, and whether it was free.
pub(crate) async fn take(key: &str, lives: Span) -> laravel::Result<bool> {
    in_turns(|| cache::add(key, 1, lives)).await
}

/// Gives the place `key` back.
pub(crate) async fn give_back(key: &str) -> laravel::Result<()> {
    in_turns(|| cache::forget(key)).await.map(drop)
}

/// Does `turn`, and again while the store's database ended it for another's sake. In a transaction of somebody's all of that
/// ended with it: the framework takes no further statement there, so the next turn fails and is the last.
async fn in_turns<T, F: Future<Output = laravel::Result<T>>>(turn: impl Fn() -> F) -> laravel::Result<T> {
    for _ in 1..TURNS {
        match turn().await {
            Err(error) if Unmade::of(&error) == Some(Unmade::InTheWay) => {}
            done => return done,
        }
    }

    turn().await
}
