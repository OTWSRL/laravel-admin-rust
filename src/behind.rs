//! A change that others wait for: one transaction, for a few seconds at most, whatever runs in it.
//!
//! What a package does in such a change is the package's: the values of its settings, what a button of its
//! section does, what it does when a user is deleted. If it waited for ever, with the lock on every change to
//! users and roles held, no manager could remove or reset anybody, on any copy of the application.
//!
//! **A limit on our wait is none on the lock.** The lock is held by the transaction, and a server that is
//! given up on in the middle of a statement goes on with it, and holds what the transaction holds until
//! it is through. It is the same whoever gave up: the admin at its limit, a step that was asked behind the
//! lock and has two seconds, a package with a limit of its own. So the end of every change is looked at in one
//! place, [`one_change`]: it asks the server first which connection it has, and when a statement on it
//! was given up it ends that connection from another one.

use std::future::poll_fn;
use std::pin::pin;
use std::task::Poll;

use laravel::db::{self, AfterCommitError, AssertSqlSafe, Driver, Transaction};
use laravel::task::{sleep, spawn, timeout};
use laravel::time::ToSpan;
use tokio::sync::watch;

use crate::section::standing;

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
/// How long the database has to say that nothing runs on a connection, in seconds.
const LOOKS: i64 = 1;

/// What the server calls the connection of this transaction. SQLite has no server, and the framework itself
/// ends what runs there. It reads no table: MySQL and MariaDB answer every plain read of a transaction as of
/// the first one, and that has to come after the lock.
async fn this_connection() -> laravel::Result<Option<i64>> {
    let asked = match db::default_connection()?.driver() {
        Driver::Sqlite => return Ok(None),
        Driver::Postgres => db::query!("select pg_backend_pid()::bigint"),
        _ => db::query!("select cast(connection_id() as signed)"),
    };

    asked.use_write_connection().scalar().await
}

/// Does `work`, for `seconds` at most, inside a change of [`one_change`]. At the limit it fails with a `504`, and
/// nothing of the change is kept.
pub(crate) async fn at_most<T>(seconds: i64, work: impl Future<Output = laravel::Result<T>>) -> laravel::Result<T> {
    // On the heap: a change of the admin's is a large future, and this stands in it more than once.
    timeout(seconds.seconds(), Box::pin(work)).await.inspect_err(|_| {
        tracing::error!(
            "Admin: a change was given up after {seconds} seconds, and nothing of it is kept: others wait for what it \
             held"
        );
    })?
}

/// Whether a statement of this transaction was given up before the server answered it: at a limit of the
/// admin's, or at one of whatever ran in the change.
async fn is_given_up() -> bool {
    let looked = timeout(
        LOOKS.seconds(),
        db::query!("select 1").use_write_connection().scalar::<i64>(),
    );

    match looked.await {
        Ok(Ok(_)) => false,
        Ok(Err(error)) => says_given_up(&error),
        // This one was, then.
        Err(_) => true,
    }
}

/// Whether `error` is how the framework refuses to go on with such a transaction. It says so without asking the
/// server, and never uses that connection again: so the connection that is ended is this change's, however
/// late. For any other error the transaction ends as it should, gives everything back, and its connection
/// may be somebody else's a moment later.
fn says_given_up(error: &laravel::Error) -> bool {
    let error = format!("{error:#}");

    [
        "canceled before the database answered",
        "was interrupted, such as by a timeout",
        "ended while the connection was still in use",
    ]
    .iter()
    .any(|words| error.contains(words))
}

/// Ends `connection`, in a task of its own: that is not in the transaction, and has a connection of its own.
fn end_soon(connection: i64) {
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

/// Makes a change as one transaction, for `seconds` at most, the wait for what others hold included.
///
/// What the application does once it is kept (`db::after_commit`, a listener that waits for the commit) can't
/// take it back. When that fails the change is made all the same: the error is reported, and whoever asked
/// is told what is so, since a change that is sent again because of it would be made twice. When it takes
/// long it goes on by itself, as the framework has it, and the change has given its place back.
async fn one_change_in<T>(
    seconds: i64,
    change: impl AsyncFnOnce(&mut Transaction<'_>) -> laravel::Result<T>,
) -> laravel::Result<T> {
    let (mut made, mut connection) = (None, None);
    let kept = {
        // Whatever waits for the commit is done in the order it was asked for, so this is the first.
        let (is_kept, mut kept) = watch::channel(false);
        let mut changes = pin!(db::transaction(async |tx: &mut Transaction<'_>| {
            db::after_commit(move || async move {
                is_kept.send_replace(true);

                Ok(())
            })
            .await?;
            connection = this_connection().await?;
            // A package that takes "too late" for a mistake of its own may panic over it.
            match standing(|| Box::pin(at_most(seconds, change(tx)))).await {
                Ok(done) => made = Some(done),
                Err(error) => {
                    if let Some(connection) = connection
                        && is_given_up().await
                    {
                        end_soon(connection);
                    }
                    return Err(error);
                }
            }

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
        (Err(error), made) => {
            // It went through to its end with a statement given up in it, which something in it kept to
            // itself. The framework refuses to keep such a change.
            if let (Some(_), Some(connection)) = (made, connection)
                && says_given_up(&error)
            {
                end_soon(connection);
            }

            Err(error)
        }
        (Ok(()), None) => Err(laravel::Error::msg(
            "a change in the admin was kept without having been made",
        )),
    }
}

/// The same, for [`IN_ALL`] seconds.
pub(crate) async fn one_change<T>(change: impl AsyncFnOnce() -> laravel::Result<T>) -> laravel::Result<T> {
    one_change_in(IN_ALL, async |_| change().await).await
}

/// The same behind the lock that every change to users and roles takes, held for [`HELD`] seconds at most.
pub(crate) async fn one_after_another<T>(change: impl AsyncFnOnce() -> laravel::Result<T>) -> laravel::Result<T> {
    one_change(async || {
        crate::access::lock_management().await?;

        at_most(HELD, change()).await
    })
    .await
}

/// Makes a change of a package's as one transaction that has `seconds` and goes to its end once it has begun,
/// whether or not anybody still waits for it.
///
/// ```ignore
/// otwdesign_admin::change_within(5, async move {
///     let row: Option<i64> = db::table("printers").filter(col("id").eq(id)).lock_for_update().value("id").await?;
///     // …
/// })
/// .await?;
/// ```
///
/// It is for a change that locks rows others need and that isn't made through the admin: at a sign-in, in a
/// command, in a job. What locks rows has to end, and a limit on the wait alone doesn't end it: a statement
/// that nobody waits for any more still runs at the database server, and holds what its transaction
/// holds. This ends it there. Where the admin asks who is asking, use [`Access::manage`](crate::Access::manage) or
/// [`Act::change`](crate::Act::change), which end in the same way.
///
/// What waits for the commit (`db::after_commit`) can't take the change back: when that fails, the error is
/// reported, and this answers with what was made.
///
/// # Errors
///
/// Fails with a `504` when it takes longer, inside another transaction, and with what `change` failed
/// with. Nothing is kept then.
pub async fn change_within<T: Send + 'static>(
    seconds: u16,
    change: impl Future<Output = laravel::Result<T>> + Send + 'static,
) -> laravel::Result<T> {
    in_no_other()?;

    spawn(async move { one_change_in(i64::from(seconds), async |_| change.await).await }).await?
}

/// Makes a change of a package's as one transaction that has `seconds`, as [`change_within`] does, in the task it is
/// called in.
///
/// It is for a package that has given its changes a task of their own already, to log what was done or to try again
/// what the database ended, and `change` may borrow from that task. In a handler use [`change_within`]: a
/// handler ends with its client, in the middle of a statement if need be, and then nobody ends that one.
///
/// ```ignore
/// laravel::task::spawn(async move {
///     let id = otwdesign_admin::transaction_within(5, async |_| add(&printer).await).await?;
///     tracing::info!(printer = id, "Printers: one was added");
/// })
/// ```
///
/// # Errors
///
/// As [`change_within`]. The error of the limit is the framework's [`TimedOut`](laravel::task::TimedOut).
pub async fn transaction_within<T>(
    seconds: u16,
    change: impl AsyncFnOnce(&mut Transaction<'_>) -> laravel::Result<T>,
) -> laravel::Result<T> {
    in_no_other()?;

    one_change_in(i64::from(seconds), change).await
}

/// A limit inside another transaction would end that one's connection, and what waits for the commit would wait for its.
fn in_no_other() -> laravel::Result<()> {
    if db::in_transaction()? {
        return Err(laravel::Error::msg(
            "a change with a time of its own can't be made inside another transaction",
        ));
    }

    Ok(())
}
