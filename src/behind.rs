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
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::Poll;
use std::time::Duration;

use laravel::config::database::Endpoint;
use laravel::db::{self, AfterCommitError, AssertSqlSafe, Connection, Driver, Transaction};
use laravel::task::{sleep, spawn, spawn_blocking, timeout};
use laravel::time::ToSpan;
use tokio::sync::{oneshot, watch};
use tokio::task::JoinHandle;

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
/// How long it may take to reach the server that ends a connection, in seconds.
const ENDS: u64 = 5;

/// A connection as the database server knows it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Session {
    /// Its number, which another server gives to somebody else.
    number: i64,
    server: String,
}

/// The connection of this transaction. SQLite has no server, and the framework itself ends what runs there. It
/// reads no table: MySQL and MariaDB answer every plain read of a transaction as of the first one, and that has to
/// come after the lock.
async fn this_session() -> laravel::Result<Option<Session>> {
    session_of(&db::default_connection()?).await
}

async fn session_of(database: &Connection) -> laravel::Result<Option<Session>> {
    let sql = match database.driver() {
        Driver::Sqlite => return Ok(None),
        Driver::Postgres => "select pg_backend_pid()::bigint, extract(epoch from pg_postmaster_start_time())::text",
        _ => "select cast(connection_id() as signed), concat(@@hostname, ':', @@port)",
    };
    let asked: Option<(i64, String)> = database.query(sql).use_write_connection().select_one_as().await?;

    Ok(asked.map(|(number, server)| Session { number, server }))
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

/// Ends the connection of a change at the server, once, when somebody says so. It is a task made before the
/// change's transaction is open: one made inside it is refused every statement for as long as that is.
struct Ending {
    /// Taken by whoever decides first: the change, which came to its end, or the thread that watches it.
    say: Arc<Mutex<Option<oneshot::Sender<Session>>>>,
    done: JoinHandle<()>,
}

impl Ending {
    fn prepared() -> Self {
        let (say, told) = oneshot::channel::<Session>();
        let done = spawn(async move {
            let Ok(session) = told.await else {
                return;
            };
            if let Err(error) = end(&session).await {
                tracing::error!(
                    %error,
                    "Admin: a change took too long, and its connection could not be ended at the database server: \
                     others wait until the statement that runs there is through"
                );
            }
        });

        Self {
            say: Arc::new(Mutex::new(Some(say))),
            done,
        }
    }

    /// Has a thread wait for the end of the change on `session`, which has `seconds`, for as long as what this
    /// returns is kept, and end that connection when it doesn't come.
    ///
    /// The change ends by itself at its limit, unless something in it blocks its thread, a call that isn't `async`:
    /// nothing else of the change runs then, and the runtime itself may tell nobody the time. So this is no
    /// task. There is one such thread for a change that has a connection, and so no more than the pool has.
    fn watch(&self, session: Session, seconds: i64) -> mpsc::Sender<()> {
        let (runs, is_over) = mpsc::channel::<()>();
        let say = Arc::clone(&self.say);
        // A second later than the change itself, which then ends as every other does.
        let limit = Duration::from_secs(seconds.unsigned_abs() + 1);
        drop(spawn_blocking(move || {
            if is_over.recv_timeout(limit) == Err(RecvTimeoutError::Timeout)
                && let Some(say) = taken(&say)
            {
                tracing::error!(
                    "Admin: something in a change blocks its thread, so that it can't be given up after {seconds} \
                     seconds: its connection is ended at the database server"
                );
                let _ = say.send(session);
            }
        }));

        runs
    }

    /// What says to end the connection, now that the change is over and nobody else says it any more. `None` when
    /// it was ended: that is waited for, so that it was the change's connection still, and not one that the
    /// pool has given to somebody else.
    async fn settled(self) -> Option<oneshot::Sender<Session>> {
        let say = taken(&self.say);
        if say.is_none() {
            let _ = self.done.await;
        }

        say
    }
}

/// Says to end the connection of a change, if nobody has.
fn end_it(end: Option<(oneshot::Sender<Session>, Session)>) {
    if let Some((say, session)) = end {
        let _ = say.send(session);
    }
}

fn taken<T>(from: &Mutex<Option<T>>) -> Option<T> {
    from.lock().unwrap_or_else(PoisonError::into_inner).take()
}

/// Ends `session` at its server. The database lets a user do that to a connection of the same user, with no right
/// of its own.
///
/// It is asked on a connection made for it: those of the pool may all be waiting for what this one holds. And it is asked
/// where the session is, since the writer may have several hosts, or stand behind something that chooses one.
async fn end(session: &Session) -> laravel::Result<()> {
    let database = db::default_connection()?;
    let mut config = database.configuration().clone();
    config.max_connections = 1;
    config.acquire_timeout = Duration::from_secs(ENDS).into();
    let hosts = match &config.write {
        Some(writer) if writer.hosts.len() > 1 => writer
            .hosts
            .iter()
            .map(|host| {
                Some(Endpoint {
                    hosts: vec![host.clone()],
                })
            })
            .collect(),
        writer => vec![writer.clone()],
    };
    let mut why = laravel::Error::msg("the server that has it was not reached");
    for host in hosts {
        config.write = host;
        let beside = db::manager().connect(config.clone())?;
        match session_of(&beside).await {
            Ok(Some(here)) if here.server == session.server => {}
            Ok(_) => continue,
            Err(error) => {
                why = error;
                continue;
            }
        }
        let sql = match beside.driver() {
            Driver::Postgres => format!("select pg_terminate_backend({}::int)", session.number),
            _ => format!("kill {}", session.number),
        };
        beside
            .query(AssertSqlSafe(sql))
            .use_write_connection()
            .unprepared()
            .await?;

        return Ok(());
    }

    Err(why)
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
    let server = !matches!(db::default_connection()?.driver(), Driver::Sqlite);
    let ending = server.then(Ending::prepared);
    let (mut made, mut end, mut was_ended) = (None, None, false);
    let kept = {
        // Whatever waits for the commit is done in the order it was asked for, so this is the first.
        let (is_kept, mut kept) = watch::channel(false);
        let mut changes = pin!(db::transaction(async |tx: &mut Transaction<'_>| {
            db::after_commit(move || async move {
                is_kept.send_replace(true);

                Ok(())
            })
            .await?;
            let ending = ending.zip(this_session().await?);
            let watched = ending
                .as_ref()
                .map(|(ending, session)| ending.watch(session.clone(), seconds));
            // A package that takes "too late" for a mistake of its own may panic over it.
            let came_to = standing(|| Box::pin(at_most(seconds, change(tx)))).await;
            drop(watched);
            if let Some((ending, session)) = ending {
                end = ending.settled().await.map(|say| (say, session));
                was_ended = end.is_none();
            }
            if was_ended {
                laravel::abort!(504);
            }
            match came_to {
                Ok(done) => made = Some(done),
                Err(error) => {
                    if end.is_some() && is_given_up().await {
                        end_it(end.take());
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
        // What rolling back on a connection that is gone says is of no use to anybody.
        (Err(_), _) if was_ended => laravel::abort!(504),
        (Err(error), made) => {
            // It went through to its end with a statement given up in it, which something in it kept to
            // itself. The framework refuses to keep such a change.
            if made.is_some() && says_given_up(&error) {
                end_it(end.take());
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

#[cfg(test)]
mod tests {
    use laravel::Application;

    use super::*;

    /// A number is a session's at its own server, and somebody else's at another.
    #[laravel::test]
    async fn a_session_is_ended_at_its_own_server_alone() -> laravel::Result<()> {
        let url = std::env::var("ADMIN_TEST_DATABASE_URL").unwrap_or_default();
        if url.is_empty() {
            return Ok(());
        }
        let app = Application::configure()
            .for_testing(env!("CARGO_MANIFEST_DIR"))
            .with_env("DB_CONNECTION", url.split("://").next().unwrap_or_default())
            .with_env("DATABASE_URL", &url)
            .create();
        app.scope(async || {
            let mut config = db::default_connection()?.configuration().clone();
            config.max_connections = 1;
            let theirs = db::manager().connect(config)?;
            let session = session_of(&theirs).await?.expect("a session at the server");
            assert_eq!(session_of(&theirs).await?.as_ref(), Some(&session), "one connection");

            let elsewhere = Session {
                server: "another".to_owned(),
                ..session.clone()
            };
            assert!(end(&elsewhere).await.is_err());
            assert_eq!(session_of(&theirs).await?.as_ref(), Some(&session), "it is there still");

            end(&session).await?;
            assert_ne!(
                session_of(&theirs).await.ok().flatten().as_ref(),
                Some(&session),
                "it is gone"
            );

            Ok(())
        })
        .await
    }
}
