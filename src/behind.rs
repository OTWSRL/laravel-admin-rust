//! A change that others wait for: one transaction, for a few seconds at most, whatever runs in it.
//!
//! What a package does in such a change is the package's: the values of its settings, what a button of its
//! section does, what it does when a user is deleted. If it waited for ever, with the lock on every change to
//! users and roles held, no manager could remove or reset anybody, on any copy of the application.
//!
//! **A limit on our wait is none on the lock.** The lock is held by the transaction, and a server that is
//! given up on in the middle of a statement goes on with it, and holds what the transaction holds until
//! it is through. So such a change asks the server first which connection it has, and at its limit ends
//! that connection from another one.

use std::future::poll_fn;
use std::pin::pin;
use std::task::Poll;

use laravel::db::{self, AfterCommitError, AssertSqlSafe, Driver};
use laravel::task::{sleep, spawn, timeout};
use laravel::time::ToSpan;
use tokio::sync::watch;

/// How long a change waits for the locks and holds them, together, in seconds. It is less than a request
/// has, so a change that was answered with an error wasn't made and won't be.
const IN_ALL: i64 = 12;
/// How long a change holds the lock on every change to users and roles, in seconds: shorter than the
/// others wait for it.
const HELD: i64 = 8;
/// How long what a package does may take in one, in seconds.
pub(crate) const FOR_A_PACKAGE: i64 = 3;
/// How long whoever asked waits for what the application does once a change is kept, in seconds.
const AFTERWARDS: i64 = 5;
/// How long the database has to say that nothing runs on a connection.
const LOOKS: i64 = 1;

/// The connection a change is made on, as its server knows it. SQLite has no server, and the framework
/// itself ends what runs there.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Held(Option<i64>);

impl Held {
    /// The one this transaction is on. It reads no table: MySQL and MariaDB answer every plain read of a
    /// transaction as of the first one, and that has to come after the lock.
    async fn this() -> laravel::Result<Self> {
        let asked = match db::default_connection()?.driver() {
            Driver::Sqlite => return Ok(Self(None)),
            Driver::Postgres => db::query!("select pg_backend_pid()::bigint"),
            _ => db::query!("select cast(connection_id() as signed)"),
        };

        Ok(Self(asked.use_write_connection().scalar().await?))
    }

    /// Does `work`, for `seconds` at most. At the limit it fails with a `504`, nothing of the transaction is
    /// kept, and what the transaction held is free.
    pub(crate) async fn at_most<T>(
        self,
        seconds: i64,
        work: impl Future<Output = laravel::Result<T>>,
    ) -> laravel::Result<T> {
        // On the heap: a change of the admin's is a large future, and this stands in it more than once.
        match timeout(seconds.seconds(), Box::pin(work)).await {
            Ok(done) => done,
            Err(late) => {
                tracing::error!(
                    "Admin: a change was given up after {seconds} seconds, and nothing of it is kept: others wait for \
                     what it held"
                );
                self.let_go().await;

                Err(late)
            }
        }
    }

    /// Ends the connection when a statement still runs on it. With none, the end of the transaction gives
    /// everything back, and the connection may be somebody else's a moment later: it is left alone.
    ///
    /// The framework refuses a statement behind one that was given up, without asking the server, and
    /// never uses that connection again. So the one that is ended is this change's, however late.
    async fn let_go(self) {
        let looked = timeout(
            LOOKS.seconds(),
            db::query!("select 1").use_write_connection().scalar::<i64>(),
        );
        if matches!(looked.await, Ok(Ok(_))) {
            return;
        }
        let Self(Some(connection)) = self else {
            return;
        };
        // A task of its own is not in this transaction, and has a connection of its own.
        drop(spawn(async move {
            if let Err(error) = end(connection).await {
                tracing::error!(
                    %error,
                    "Admin: a change took too long, and its connection could not be ended at the database server: others \
                     wait until the statement that runs there is through"
                );
            }
        }));
    }
}

/// Ends the connection the server knows as `connection`. The database lets a user do that to a connection
/// of the same user, with no right of its own.
async fn end(connection: i64) -> laravel::Result<()> {
    let database = db::default_connection()?;
    let sql = match database.driver() {
        Driver::Sqlite => return Ok(()),
        Driver::Postgres => format!("select pg_terminate_backend({connection}::int)"),
        _ => format!("kill {connection}"),
    };
    database
        .query(AssertSqlSafe(sql))
        .use_write_connection()
        .unprepared()
        .await?;

    Ok(())
}

/// Makes a change as one transaction, for [`IN_ALL`] seconds at most, the wait for what others hold
/// included.
///
/// What the application does once it is kept (`db::after_commit`, a listener that waits for the commit) can't
/// take it back. When that fails the change is made all the same: the error is reported, and whoever asked
/// is told what is so, since a change that is sent again because of it would be made twice. When it takes
/// long it goes on by itself, as the framework has it, and the change has given its place back.
pub(crate) async fn one_change<T>(change: impl AsyncFnOnce(Held) -> laravel::Result<T>) -> laravel::Result<T> {
    let mut made = None;
    let kept = {
        // Whatever waits for the commit is done in the order it was asked for, so this is the first.
        let (is_kept, mut kept) = watch::channel(false);
        let mut changes = pin!(db::transaction(async |_| {
            db::after_commit(move || async move {
                is_kept.send_replace(true);

                Ok(())
            })
            .await?;
            let held = Held::this().await?;
            made = Some(held.at_most(IN_ALL, change(held)).await?);

            Ok(())
        }));
        let mut long_after = pin!(async move {
            if kept.wait_for(|kept| *kept).await.is_err() {
                // It ends without having been kept, and says why itself.
                std::future::pending::<()>().await;
            }
            sleep(AFTERWARDS.seconds()).await;
        });
        let ended = poll_fn(|context| match changes.as_mut().poll(context) {
            Poll::Ready(kept) => Poll::Ready(Some(kept)),
            Poll::Pending => long_after.as_mut().poll(context).map(|()| None),
        });
        match ended.await {
            Some(kept) => kept,
            None => {
                tracing::warn!(
                    "Admin: a change is made, and what the application does after it goes on: the change's place was \
                     given back"
                );

                Ok(())
            }
        }
    };

    match (kept, made) {
        (Ok(()), Some(made)) => Ok(made),
        (Err(error), Some(made)) if error.is::<AfterCommitError>() => {
            laravel::report(error);

            Ok(made)
        }
        (Err(error), _) => Err(error),
        (Ok(()), None) => Err(laravel::Error::msg(
            "a change in the admin was kept without having been made",
        )),
    }
}

/// The same behind the lock that every change to users and roles takes, held for [`HELD`] seconds at most.
pub(crate) async fn one_after_another<T>(change: impl AsyncFnOnce(Held) -> laravel::Result<T>) -> laravel::Result<T> {
    one_change(async |held| {
        crate::access::lock_management().await?;

        held.at_most(HELD, change(held)).await
    })
    .await
}
