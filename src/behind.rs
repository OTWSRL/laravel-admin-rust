//! A change that others wait for: one transaction, for a few seconds at most, whatever runs in it.
//!
//! What a package does in such a change is the package's: the values of its settings, what a button of its
//! section does, what it does when a user is deleted. If it waited for ever, with the lock on every change to
//! users and roles held, no manager could remove or reset anybody, on any copy of the application.
//!
//! **A limit on our wait is none on the lock.** The lock is held by the transaction, at the database server, and what
//! goes wrong here can be that this process is the one that stopped: it was killed, a call blocks its last thread, the
//! network is silent. So the server is told the limit as the change begins ([`Server::told`]), and lets go of
//! everything the change held without being asked. It is told what it had before only once the change is kept or
//! undone: the admin asks for that itself ([`KEEPS`]), and the framework then ends an empty transaction in its place.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use laravel::config::app::Environment;
use laravel::db::{self, AfterCommitError, AssertSqlSafe, Connection, Driver, Transaction, TransactionOutcome};
use laravel::task::{sleep, spawn};
use tokio::task::JoinHandle;
use tokio::time::{Instant, timeout, timeout_at};

use crate::access::{Allowed, lock};
use crate::section::standing;
use crate::stays::Became;
use crate::unmade::{Unmade, waited_for_the_writer};

/// How long a change to users or roles has for all of it, in seconds: the wait for the lock that they all take, and what
/// it does behind it. One that has the lock may be in its last moment as it is given up, and the server lets go of it
/// after the time that a statement has there ([`Ends`]). Whoever waits, waits for longer than both together, so none is
/// refused for what became of another.
const IN_ALL: u16 = 15;
/// How long it holds that lock, in seconds.
const HELD: i64 = 5;
/// How much later than told a server may end something, in seconds: MySQL looks at who waits for a row once in a
/// second, and each server a moment after its limit.
const LATE: i64 = 3;
const _: () = assert!(HELD + Ends::of(HELD, HELD).all + LATE < IN_ALL as i64);
/// How long a change has in all that takes another lock, such as the one of somebody's own row.
const ALONE: u16 = 12;
/// How long what a package does may take in one, in seconds.
pub(crate) const FOR_A_PACKAGE: i64 = 3;
/// How long whoever asked waits for the database to keep a change, and for what the application does once
/// it is kept, together, in seconds.
const AFTERWARDS: i64 = 5;
/// How long the database has to undo a change, in seconds.
const UNDOES: i64 = 2;

/// How the server is asked for the end of a change ([`Server::is_to`]). `AND CHAIN` is every server's way to begin the
/// next transaction with the same words, and that one is the framework's to end. It would ask in a task of its own
/// that nobody can end: asked here, an answer that never comes is waited for no longer than anything else, and the
/// connection is nobody's any more.
const KEEPS: &str = "COMMIT";
const TAKES_BACK: &str = "ROLLBACK";

/// The error of a change whose end the database didn't tell: the connection was gone, or silent, before it
/// said whether the change is kept. It may have been made and it may not, so whoever asked has to look
/// before they send it again.
///
/// It comes from [`change_within`], [`transaction_within`], [`Access::manage`](crate::Access::manage) and
/// [`Act::change`](crate::Act::change). Match it with `error.is::<NotKnown>()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotKnown;

impl std::fmt::Display for NotKnown {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(
            "the database didn't say whether the change was kept: look how it stands before it is sent again",
        )
    }
}

impl std::error::Error for NotKnown {}

/// The error of a change that took longer than its seconds, or waited as long for others: nothing of it was made on the
/// application's default connection. A statement for another may still go through there.
#[derive(Debug)]
pub(crate) struct TookTooLong(i64);

/// The same of a look.
#[derive(Debug)]
pub(crate) struct LookedTooLong(u16);

impl std::fmt::Display for LookedTooLong {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let seconds = self.0;

        write!(formatter, "the search was not through in the time it has, {seconds} s")
    }
}

impl std::error::Error for LookedTooLong {}

impl std::fmt::Display for TookTooLong {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let seconds = self.0;

        write!(
            formatter,
            "nothing was changed: the change was not through in the time it has, {seconds} s"
        )
    }
}

impl std::error::Error for TookTooLong {}

/// What a change made, and whether the database said that it is kept: what [`made_within`] gives.
#[must_use = "a change that may have been made leaves its line too: `said`"]
#[derive(Debug)]
pub struct Made<T> {
    value: T,
    known: bool,
}

impl<T> Made<T> {
    /// Writes the change's lines in the log and hands on what it made. A change that may have been made
    /// leaves its lines too, and is an error for whoever asked. The second thing `lines` is handed is `None`
    /// for a change that is kept, and otherwise what the line says of that: give it as a field called `kept`.
    ///
    /// # Errors
    ///
    /// Fails with [`NotKnown`], a `504`, when the database didn't say whether the change is kept.
    pub fn said(self, lines: impl FnOnce(&T, Option<&'static str>)) -> laravel::Result<T> {
        lines(
            &self.value,
            (!self.known).then_some("not known: the database did not say"),
        );

        self.known_to_be()
    }

    /// What it made, where the lines are somebody else's to write.
    pub(crate) fn known_to_be(self) -> laravel::Result<T> {
        if self.known {
            Ok(self.value)
        } else {
            Err(laravel::Error::new(504, NotKnown))
        }
    }
}

pub(crate) const fn whole(seconds: i64) -> Duration {
    Duration::from_secs(seconds.unsigned_abs())
}

/// Does `work`, for `seconds` at most, inside a change of [`one_change`]. At the limit it fails with
/// [`TookTooLong`], and nothing of the change is kept.
pub(crate) async fn at_most<T>(seconds: i64, work: impl Future<Output = laravel::Result<T>>) -> laravel::Result<T> {
    until(Instant::now() + whole(seconds), seconds, work).await
}

/// The same for a part of what has `seconds` until `end`.
///
/// Work that comes back too late is too late, whatever it brings: a call in it that blocked its thread
/// kept the clock from being looked at, and nobody waits for it any more.
async fn until<T>(end: Instant, seconds: i64, work: impl Future<Output = laravel::Result<T>>) -> laravel::Result<T> {
    in_time(end, work).await.unwrap_or_else(|| Err(given_up(seconds)))
}

/// What `work` comes to by `end`, or `None`: for whoever has another way to do it where this one is too slow.
pub(crate) async fn in_time<T>(
    end: Instant,
    work: impl Future<Output = laravel::Result<T>>,
) -> Option<laravel::Result<T>> {
    // On the heap: a change of the admin's is a large future, and this stands in it more than once.
    let done = timeout_at(end, Box::pin(work)).await.ok();

    done.filter(|_| Instant::now() < end)
}

/// The error of work that had `seconds` and wasn't through, with its line in the log.
pub(crate) fn given_up(seconds: i64) -> laravel::Error {
    tracing::error!(
        "Admin: a change or a search was given up at its limit, and nothing of it is kept: others wait for what it held"
    );

    laravel::Error::new(504, TookTooLong(seconds))
}

/// How long a change may take, however often it is tried.
#[derive(Clone, Copy)]
struct Time {
    /// What it has in all, in seconds, as whoever asked is told.
    seconds: i64,
    /// How much of that it may hold what others wait for.
    held: i64,
    end: Instant,
}

impl Time {
    /// `seconds` from now, or what is left of the time whoever asked is answered in.
    fn of(allowed: &Allowed, (seconds, held): (u16, i64)) -> laravel::Result<Self> {
        let seconds = i64::from(allowed.seconds_left(seconds)?);

        Ok(Self {
            seconds,
            held,
            end: Instant::now() + whole(seconds),
        })
    }

    /// What a server that knows whole seconds is told of what is left.
    fn ends(&self) -> Ends {
        let left = self.end.saturating_duration_since(Instant::now());
        let left = left.as_secs() + u64::from(left.subsec_nanos() > 0);

        Ends::of(i64::try_from(left).unwrap_or(self.seconds), self.held)
    }

    fn is_nearly_over(&self) -> bool {
        self.end.saturating_duration_since(Instant::now()) < WORTH_A_TRY
    }
}

/// How long the server itself lets a change go on, in seconds. Nothing here ends what goes on at the server: a session is
/// known by its number, which is somebody else's as soon as it is over. So this is what ends a change whose statement
/// nobody waits for any more. A setting of the server's that is stricter already stays: whoever runs it set that.
struct Ends {
    /// How long it may do nothing: a call that blocks its thread, a network that is silent.
    idle: i64,
    /// How long one statement may run, the wait for a row or a table included. PostgreSQL holds all of the change to it
    /// as well, from 17 on.
    all: i64,
}

impl Ends {
    /// A second later than the change itself, which then ends as every other does: it has `seconds`, and may do
    /// something else than ask the database for `held` of them.
    const fn of(seconds: i64, held: i64) -> Self {
        Self {
            idle: if seconds < held { seconds } else { held } + 1,
            all: seconds + 1,
        }
    }

    /// One statement, which reads no table, and holds until the transaction ends. A setting the server doesn't have is
    /// left out. It answers whether the server can keep a transaction and stay in one, as 12 and newer can, and whether
    /// each statement of this one reads what is so by then.
    ///
    /// The last setting has the server look, each second while a statement runs, whether anybody is there still: one that
    /// nobody waits for any more ends then. PostgreSQL knows it from 14 on, and refuses it where the system can't tell:
    /// so it is told so on the one that surely can. `transaction_timeout`, which also ends a commit that is busy for too
    /// long with what it was left to check, came with 17.
    fn for_postgres(&self) -> String {
        format!(
            "select current_setting('server_version_num')::int >= 120000, \
             current_setting('transaction_isolation') not in ('repeatable read', 'serializable'), \
             concat({}, {}, {}, {})",
            least("idle_in_transaction_session_timeout", self.idle, ""),
            least("statement_timeout", self.all, ""),
            least("transaction_timeout", self.all, ""),
            least(
                "client_connection_check_interval",
                1,
                " and current_setting('server_version_num')::int >= 140000 and version() ~* 'linux'"
            ),
        )
    }

    /// What a session of MySQL or MariaDB that `had` its limits has for this change.
    fn within(&self, had: &Limits) -> Limits {
        let least = |&(name, had): &(&'static str, f64)| {
            let ends = match name {
                "wait_timeout" => self.idle,
                "max_execution_time" => self.all * 1_000,
                _ => self.all,
            };
            let ends = f64::from(i32::try_from(ends).unwrap_or(i32::MAX));
            // Of what a statement may take nothing is no limit.
            let is_none = name.starts_with("max_") && had <= 0.0;

            (name, if is_none { ends } else { had.min(ends) })
        };

        had.iter().map(least).collect()
    }
}

/// Has PostgreSQL hold this transaction to `seconds` of what `name` limits, where it has that and `if_it` is so.
fn least(name: &str, seconds: i64, if_it: &str) -> String {
    format!(
        "case when current_setting('{name}', true) is not null{if_it} then set_config('{name}', \
         least(nullif(extract(epoch from current_setting('{name}', true)::interval) * 1000, 0), \
         {seconds}000)::bigint::text, true) end"
    )
}

/// What a session of MySQL or MariaDB is held to: how long it waits for a row and for a table, how long it may do
/// nothing, and how long a statement may run. MariaDB has that for each, in seconds, and MySQL for those that only
/// read, in milliseconds. These settings are the session's and not the transaction's, so what they were is written again
/// when a change is over.
type Limits = Vec<(&'static str, f64)>;

/// They are written as plain numbers: a proxy in front of several servers follows those. Behind an expression or a
/// variable of the session it can't, and ProxySQL then keeps the connection for the server that changes are made on:
/// every read on it that goes to another is an error from then on.
fn written(limits: &Limits) -> String {
    let each: Vec<String> = limits
        .iter()
        .map(|(name, limit)| format!("session {name} = {limit}"))
        .collect();

    format!("set {}", each.join(", "))
}

/// What this session of MySQL or MariaDB is held to. It reads no table: these servers answer every plain read of a
/// transaction as of the first one, and that has to come after the lock.
async fn limits(database: &Connection) -> laravel::Result<Limits> {
    let of_a_statement = match database.driver() {
        Driver::MariaDb => "max_statement_time",
        _ => "max_execution_time",
    };
    let asked: Option<(f64, f64, f64, f64)> = database
        .query(AssertSqlSafe(format!(
            "select @@session.innodb_lock_wait_timeout + 0e0, @@session.lock_wait_timeout + 0e0, \
             @@session.wait_timeout + 0e0, @@session.{of_a_statement} + 0e0"
        )))
        .use_write_connection()
        .select_one_as()
        .await?;
    let (row, table, idle, statement) = asked.ok_or_else(no_limits)?;

    Ok(vec![
        ("innodb_lock_wait_timeout", row),
        ("lock_wait_timeout", table),
        ("wait_timeout", idle),
        (of_a_statement, statement),
    ])
}

fn no_limits() -> laravel::Error {
    laravel::Error::msg("the database server didn't say what it holds this connection to")
}

fn server_error(error: &laravel::Error) -> Option<&db::ServerError> {
    error
        .downcast_ref::<db::DatabaseError>()
        .and_then(db::DatabaseError::as_server_error)
}

/// The database server, as far as it holds a change that is on its way to a limit.
enum Server {
    /// Not at all: SQLite has none, and what a change holds there is this process's. Nor does it where the change is a
    /// part of another transaction, whose limits aren't the admin's to set: that is so in a test of an application's.
    None,
    /// Until the transaction ends, and it forgets its limits with that. One of version 12 or newer `stays` in a
    /// transaction as it keeps what was done in it.
    Postgres { stays: bool },
    /// Until it is told what it had before, which is this.
    MySql(Limits),
}

impl Server {
    /// Tells it how long the transaction lasts. What it had is known by the time it is told, so that whatever becomes
    /// of that word is made good.
    async fn told(&mut self, database: &Connection, ends: &Ends) -> laravel::Result<()> {
        match database.driver() {
            Driver::Sqlite => Ok(()),
            Driver::Postgres => {
                let words = ends.for_postgres();
                let asked = async || {
                    let told = database.query(AssertSqlSafe(words.clone())).use_write_connection();
                    let answer: Option<(bool, bool, String)> = told.select_one_as().await?;

                    answer.ok_or_else(no_limits)
                };
                let (stays, reads_anew, _) = asked().await?;
                // A site can have its transactions read as of their first statement. What waited for a row would then be
                // judged by what was so before the wait. Nothing is done in this one yet, so another takes its place.
                if !reads_anew {
                    says(database, "rollback; begin isolation level read committed".to_owned()).await?;
                    asked().await?;
                }
                *self = Self::Postgres { stays };

                Ok(())
            }
            _ => {
                let had = limits(database).await?;
                let within = written(&ends.within(&had));
                *self = Self::MySql(had);

                says(database, within).await
            }
        }
    }

    /// Tells it that the change has the lock which others wait for. Until then a statement of it may wait for that as
    /// long as whoever asked does, and from now on for as long as the change may hold it.
    async fn has_the_lock(&self, database: &Connection) -> laravel::Result<()> {
        let ends = Ends::of(HELD, HELD);
        let words = match self {
            Self::None => return Ok(()),
            Self::Postgres { .. } => format!("select {}", least("statement_timeout", ends.all, "")),
            Self::MySql(had) => written(&ends.within(had)),
        };

        says(database, words).await
    }

    /// Tells it what it had before, so that the connection goes back to the pool as it was.
    async fn forgets(&self, database: &Connection) -> laravel::Result<()> {
        match self {
            Self::MySql(had) => timeout(whole(UNDOES), says(database, written(had))).await?,
            _ => Ok(()),
        }
    }

    /// Undoes a change, and gives its connection back as it was. It is asked here, since the framework doesn't ask one
    /// that is at a statement nobody waits for. Such a one, and one that doesn't answer, is no use to anybody any more:
    /// it is closed, and the server lets go of what it holds as it sees that, or at its own limit.
    async fn undoes(&self, mut tx: Transaction<'static>, database: &Connection) {
        if !matches!(self, Self::None) {
            let undone = tx.scope(async |_| {
                self.is_to(TAKES_BACK, database).await?;

                self.forgets(database).await
            });
            if !matches!(timeout(whole(UNDOES), undone).await, Ok(Ok(()))) {
                // The framework closes a connection of which a statement was let go of, and gives back any other. This one
                // can't be answered sooner than it is let go of.
                let let_go_of = tx.scope(async |_| says(database, waits_a_second(database.driver())).await);
                let _ = timeout(Duration::from_millis(100), let_go_of).await;
            }
        }
        // The change has failed already, and whoever asked is told of that.
        let _ = timeout(whole(UNDOES), tx.rollback()).await;
    }

    /// Asks for one of the two ends of a change. PostgreSQL can't stay in a transaction before version 12: the
    /// framework then ends none, which that takes for done.
    async fn is_to(&self, end: &str, database: &Connection) -> laravel::Result<()> {
        let stays = !matches!(self, Self::Postgres { stays: false, .. });

        says(database, format!("{end}{}", if stays { " AND CHAIN" } else { "" })).await
    }
}

fn waits_a_second(driver: Driver) -> String {
    let word = if driver == Driver::Postgres {
        "pg_sleep"
    } else {
        "sleep"
    };

    format!("select {word}(1)")
}

/// Sends `words` to the server as they are, in the transaction this is asked in.
async fn says(database: &Connection, words: String) -> laravel::Result<()> {
    database
        .query(AssertSqlSafe(words))
        .use_write_connection()
        .unprepared()
        .await
        .map(drop)
}

/// Whether `error` is the server's own no to a change it was asked to keep: nothing of it is kept. For anything else, a
/// connection that broke or an error of MySQL's that can come once the change is made, nobody knows. The framework
/// tells them apart in the same way, for itself.
fn is_a_no(driver: Driver, error: &laravel::Error) -> bool {
    if !error.is::<db::DatabaseError>() {
        // The framework refused to send the question, since a statement of the change had failed or was given up.
        return true;
    }

    server_error(error).is_some_and(|server| match driver {
        Driver::MySql | Driver::MariaDb => matches!(server.mysql_errno, Some(1020 | 1205 | 1206 | 1213)),
        // `25P01`: there is no transaction any more, since something in the change has ended it with words of its own.
        _ => server.kind != db::ErrorKind::LostConnection && !matches!(server.code.as_deref(), Some("40003" | "25P01")),
    })
}

/// Until it is kept or undone a change has its transaction.
const BEGUN: &str = "the change has its transaction";

/// A change that is on its way. Whoever makes it may let go of it where it stands: a package's own limit does, a
/// handler whose client leaves, an application whose time to stop is over. Then it is undone as every other is.
struct UnderWay {
    allowed: Allowed,
    tx: Option<Transaction<'static>>,
    server: Server,
    database: Connection,
    stage: Stage,
}

/// What the log says of a change that whoever makes it lets go of.
#[derive(PartialEq)]
enum Stage {
    /// Nothing of it is kept.
    Begun,
    /// The database is asked to keep it, so nobody knows.
    Asked,
    /// What became of it is known, or it changes nothing.
    Over,
}

impl UnderWay {
    /// Undoes what isn't kept of it, in a task of its own, which goes to its end whoever waits and has the change's
    /// place until then.
    fn undone(&mut self) -> Option<JoinHandle<()>> {
        let tx = self.tx.take()?;
        // An application that is taken down has no tasks any more, and its connections go with it.
        laravel::context::Context::current()?;
        tokio::runtime::Handle::try_current().ok()?;
        let (place, database) = (self.allowed.clone(), self.database.clone());
        let server = std::mem::replace(&mut self.server, Server::None);

        Some(spawn(async move {
            let _place = place;
            server.undoes(tx, &database).await;
        }))
    }
}

impl Drop for UnderWay {
    fn drop(&mut self) {
        // Nobody is there any more to write the change's own line.
        match self.stage {
            Stage::Begun => tracing::warn!(
                actor = self.allowed.whose(),
                "Admin: a change was let go of before it was through, by an application that stops or a caller that \
                 left, and nothing of it is kept"
            ),
            Stage::Asked => tracing::error!(
                actor = self.allowed.whose(),
                "Admin: a change was let go of while the database kept it, by an application that stops or a caller \
                 that left, so its own line is missing: look whether it was made"
            ),
            Stage::Over => {}
        }
        if !matches!(self.server, Server::None) {
            drop(self.undone());
        }
    }
}

/// Makes a change as one transaction, for `seconds` at most, the wait for what others hold included, and for as long
/// as whoever asked can still be answered. Of these it holds what others wait for `held` at most, which `change` sees
/// to itself where that is less.
///
/// What the application does once it is kept (`db::after_commit`, a listener that waits for the commit) can't
/// take it back. When that fails the change is made all the same: the error is reported, and whoever asked
/// is told what is so, since a change that is sent again because of it would be made twice.
async fn one_change_in<T>(
    allowed: &Allowed,
    limits: (u16, i64),
    change: impl AsyncFnOnce(&Server, &mut Transaction<'_>) -> laravel::Result<T>,
) -> laravel::Result<Made<T>> {
    one_try(allowed, Time::of(allowed, limits)?, change).await
}

/// Makes a change that has `time`. One that fails is undone by the time this answers.
async fn one_try<T>(
    allowed: &Allowed,
    time: Time,
    change: impl AsyncFnOnce(&Server, &mut Transaction<'_>) -> laravel::Result<T>,
) -> laravel::Result<Made<T>> {
    let became = Became::here().await;
    let (mut under_way, came_to) = match within_limits(allowed, time, Stage::Begun, change).await {
        Ok(begun) => begun,
        Err(error) => {
            became.is(false);

            return Err(error);
        }
    };
    let made = match came_to {
        Ok(value) => is_kept(&mut under_way).await.map(|known| Made { value, known }),
        Err(error) => Err(error),
    };
    under_way.stage = Stage::Over;
    if made.is_err()
        && let Some(undone) = under_way.undone()
    {
        let _ = undone.await;
    }
    became.is(made.is_ok());

    made
}

/// How often a change is made from its start before the database's no to it is the answer.
const TRIES: u32 = 5;
/// The shortest time in which a change is begun once more: what a server is told of it is in whole seconds.
const WORTH_A_TRY: Duration = Duration::from_secs(1);
/// How long a change that SQLite didn't let begin waits before it asks again. Its connection has waited before that for as
/// long as it is set to, which may be not at all.
const ASKS_AGAIN: Duration = Duration::from_millis(20);

/// Makes a change that has `seconds` in all, from its start again each time another one was in its way. The one before is
/// undone by then, and `allowed` holds its turn from the first to the last.
pub(crate) async fn tried_for<T>(
    allowed: &Allowed,
    seconds: u16,
    change: impl AsyncFnOnce(&mut Transaction<'_>) -> laravel::Result<T> + Clone,
) -> laravel::Result<Made<T>> {
    let time = Time::of(allowed, (seconds, seconds.into()))?;
    let mut tries = 0;
    loop {
        let mut has_begun = false;
        let change = change.clone();
        let made = one_try(allowed, time, async |_, tx| {
            has_begun = true;

            change(tx).await
        })
        .await;
        let Err(error) = &made else {
            return made;
        };
        // A change that has only waited to begin has had no try.
        let has_waited = !has_begun && waited_for_the_writer(error);
        tries += u32::from(!has_waited);
        let is_over = !has_waited && (tries == TRIES || Unmade::of(error) != Some(Unmade::InTheWay));
        if is_over || time.is_nearly_over() {
            return made;
        }
        if has_waited {
            sleep(ASKS_AGAIN).await;
        } else {
            tracing::debug!(
                actor = allowed.whose(),
                tries,
                "Admin: another change was in the way of one, which is made again from its start"
            );
        }
    }
}

/// Does `look`, a read that goes through whole tables, for `seconds` at most, and ends it at the server too: a
/// statement that nobody waits for any more goes on there, and the next look would be made beside it. It is taken back
/// whatever it comes to: there is nothing to keep of it, and so nothing that waits for the framework's own commit.
///
/// SQLite has no server for it to go on at, and lets one transaction in at a time.
pub(crate) async fn one_look<T>(
    allowed: &Allowed,
    seconds: u16,
    look: impl Future<Output = laravel::Result<T>>,
) -> laravel::Result<T> {
    let has_a_server = db::default_connection()?.driver() != Driver::Sqlite;

    looked(allowed, seconds, has_a_server, look).await
}

/// The same for a look beside the requests, which none of them waits for. In a test of an application's it is in no
/// transaction: the server would be told nothing, and the test has one connection, for this and for itself.
pub(crate) async fn one_look_beside<T>(
    seconds: u16,
    look: impl Future<Output = laravel::Result<T>>,
) -> laravel::Result<T> {
    let database = db::default_connection()?;
    let is_told = database.driver() != Driver::Sqlite && is_whole(&database);

    looked(&Allowed::default(), seconds, is_told, look).await
}

async fn looked<T>(
    allowed: &Allowed,
    seconds: u16,
    in_a_transaction: bool,
    look: impl Future<Output = laravel::Result<T>>,
) -> laravel::Result<T> {
    let seconds = allowed.seconds_left(seconds)?;
    let seen = if !in_a_transaction {
        at_most(seconds.into(), look).await
    } else {
        let time = Time::of(allowed, (seconds, seconds.into()))?;
        match within_limits(allowed, time, Stage::Over, async |_, _| look.await).await {
            Ok((mut under_way, seen)) => {
                drop(under_way.undone());

                seen
            }
            Err(error) => Err(error),
        }
    };

    seen.map_err(|error| {
        if error.is::<TookTooLong>() {
            laravel::Error::new(504, LookedTooLong(seconds))
        } else {
            error
        }
    })
}

/// Whether a transaction that begins now is one, and no part of another. The framework doesn't say that a test's is
/// around everything a test does, but for the environment it runs those tests in.
fn is_whole(database: &Connection) -> bool {
    !database.in_transaction() && laravel::config().app.env != Environment::Testing
}

/// Does `work` in a transaction of its own that has `time`, and hands over both: it is neither kept nor undone yet.
async fn within_limits<T>(
    allowed: &Allowed,
    time: Time,
    stage: Stage,
    work: impl AsyncFnOnce(&Server, &mut Transaction<'_>) -> laravel::Result<T>,
) -> laravel::Result<(UnderWay, laravel::Result<T>)> {
    let database = db::default_connection()?;
    let (ends, Time { seconds, end, .. }) = (time.ends(), time);
    let is_whole = is_whole(&database);
    let mut under_way = UnderWay {
        allowed: allowed.clone(),
        tx: Some(until(end, seconds, database.begin()).await?),
        server: Server::None,
        database: database.clone(),
        stage,
    };
    let told = &mut under_way.server;
    let came_to = under_way.tx.as_mut().expect(BEGUN).scope(async |tx| {
        let done = async {
            if is_whole {
                told.told(&database, &ends).await?;
            }

            // On the heap: it stands in what is around it more than once, and a thread's stack is 2 MB.
            Box::pin(work(told, tx)).await
        };

        // A package that takes "too late" for a mistake of its own may panic over it.
        standing(|| Box::pin(until(end, seconds, done))).await
    });
    let came_to = came_to.await;

    Ok((under_way, came_to))
}

/// Has the database keep a change, and says whether it told so. A change that it didn't keep is an error.
async fn is_kept(under_way: &mut UnderWay) -> laravel::Result<bool> {
    under_way.stage = Stage::Asked;
    let known = asks_to_keep(under_way).await;
    under_way.stage = Stage::Over;
    let Err(NotSaid(error)) = known? else {
        return Ok(true);
    };
    tracing::error!(
        %error,
        "Admin: the database did not say whether a change is kept. The change's own line says which one, with `kept`: look \
         whether it was made"
    );

    Ok(false)
}

/// Why nobody can say whether a change is kept.
struct NotSaid(laravel::Error);

async fn asks_to_keep(under_way: &mut UnderWay) -> laravel::Result<Result<(), NotSaid>> {
    let by = under_way.allowed.answer_by(whole(AFTERWARDS));
    let asks_itself = !matches!(under_way.server, Server::None);
    if asks_itself {
        let (tx, server, database) = (
            under_way.tx.as_mut().expect(BEGUN),
            &under_way.server,
            &under_way.database,
        );
        let asked = tx.scope(async |_| server.is_to(KEEPS, database).await);
        // Where no answer comes the server may be at it still: whatever it is at is ended as the change is let go of.
        match timeout_at(by, asked).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) if is_a_no(database.driver(), &error) => return Err(error),
            Ok(Err(error)) => return Ok(Err(NotSaid(error))),
            Err(_) => return Ok(Err(no_answer())),
        }
        under_way.allowed.is_made();
        if let Err(error) = tx.scope(async |_| server.forgets(database).await).await {
            laravel::report(error.context(NOT_BEGUN));

            return Ok(Ok(()));
        }
    }

    let tx = under_way.tx.take().expect(BEGUN);
    let outcome = tx.observe();
    let is_kept = || asks_itself || outcome.outcome() == Some(TransactionOutcome::Committed);
    // What the application does afterwards goes to its end whoever waits: the framework does it in a task of its own,
    // which nothing here can end. The change has its leave to hold a connection until then, so there is never more of it
    // than the application can spare connections for.
    let leave = under_way.allowed.clone();
    let silent = Arc::new(OnceLock::new());
    let while_silent = Arc::clone(&silent);
    // An error of it that comes when nobody waits any more is said there.
    let (waits, commit) = heard(tx.commit());
    let committed = spawn(async move {
        let _held = (leave, while_silent);

        commit.await
    });
    let error = match timeout_at(by, committed).await {
        Ok(Ok(())) => match waits.came_to() {
            Ok(()) => return Ok(Ok(())),
            Err(error) => error,
        },
        Err(_) if is_kept() => {
            under_way.allowed.goes_on();
            if outcome.outcome().is_none() {
                silent.get_or_init(Silent::new);
                tracing::error!(
                    "Admin: a change is made, and its connection doesn't answer to the framework's own COMMIT after it. \
                     Nothing here can end that, so its connection is taken for as long as the network \
                     says nothing, and what the application does after the change is not begun until then"
                );

                return Ok(Ok(()));
            }
            tracing::warn!(
                "Admin: a change is made, and what the application does after it goes on. It can't be ended, and may keep a \
                 connection that pages need: what takes long belongs in a job"
            );

            return Ok(Ok(()));
        }
        Err(_) => return Ok(Err(no_answer())),
        Ok(Err(stopped)) => laravel::Error::msg(format!("a change stopped as it was kept: {stopped}")),
    };
    if is_kept() || error.is::<AfterCommitError>() {
        laravel::report(if error.is::<db::DatabaseError>() {
            error.context(NOT_BEGUN)
        } else {
            error
        });

        return Ok(Ok(()));
    }
    if outcome.outcome() == Some(TransactionOutcome::RolledBack) {
        return Err(error);
    }

    Ok(Err(NotSaid(error)))
}

/// How many connections of this process don't answer to the framework's own `COMMIT`.
static SILENT: AtomicUsize = AtomicUsize::new(0);

/// One of them, until it answers or is gone.
struct Silent;

impl Silent {
    fn new() -> Self {
        SILENT.fetch_add(1, Ordering::Relaxed);

        Self
    }
}

impl Drop for Silent {
    fn drop(&mut self) {
        SILENT.fetch_sub(1, Ordering::Relaxed);
    }
}

/// How many database connections of this copy of the application fell silent just after a change was kept, and are
/// waited for still. Nothing can end that wait from inside, and each takes a connection and a place for a change from
/// this copy, so a health check that answers with an error while there is one has the copy started again:
///
/// ```ignore
/// route.get("/healthy", async || {
///     if otwdesign_admin::silent_connections() > 0 {
///         laravel::abort!(503);
///     }
///
///     Ok::<_, laravel::Error>("Up")
/// });
/// ```
#[must_use]
pub fn silent_connections() -> usize {
    SILENT.load(Ordering::Relaxed)
}

const NOT_BEGUN: &str =
    "the connection broke just after a change was kept, so what the application does after it was not begun";

fn no_answer() -> NotSaid {
    NotSaid(laravel::Error::msg("no answer came in time"))
}

/// The same for `seconds`, for nobody in particular.
pub(crate) async fn one_change_for<T>(
    seconds: u16,
    change: impl Future<Output = laravel::Result<T>>,
) -> laravel::Result<T> {
    let limits = (seconds, seconds.into());

    one_change_in(&Allowed::default(), limits, async |_, _| change.await)
        .await?
        .known_to_be()
}

/// The same, for [`ALONE`] seconds.
pub(crate) async fn one_change<T>(
    allowed: &Allowed,
    change: impl AsyncFnOnce() -> laravel::Result<T>,
) -> laravel::Result<Made<T>> {
    one_change_in(allowed, (ALONE, ALONE.into()), async |_, _| change().await).await
}

/// The same behind the lock that every change to users and roles takes, held for [`HELD`] seconds at most.
pub(crate) async fn one_after_another<T>(
    allowed: &Allowed,
    change: impl AsyncFnOnce() -> laravel::Result<T>,
) -> laravel::Result<Made<T>> {
    one_change_in(allowed, (IN_ALL, HELD), async |server, _| {
        crate::access::lock_management().await?;

        // Others wait from now on, for as long as the server takes to answer as well.
        at_most(HELD, async {
            server.has_the_lock(&db::default_connection()?).await?;

            change().await
        })
        .await
    })
    .await
}

/// Does `work` in a task of its own, which goes to its end whoever waits for it.
pub(crate) async fn to_its_end<T: Send + 'static>(
    work: impl Future<Output = laravel::Result<T>> + Send + 'static,
) -> laravel::Result<T> {
    let (waits, work) = heard(work);
    spawn(work).await?;

    waits.came_to()
}

/// What a piece of work comes to, for whoever waits for it.
pub(crate) struct Heard<T>(Arc<Mutex<Told<T>>>);

struct Told<T> {
    waits: bool,
    came_to: Option<laravel::Result<T>>,
}

/// `work`, and what it comes to, for whoever waits. An error that they didn't take, since it came once they had stopped
/// waiting or as they did, is one that nobody is told of. So it is reported here, as the framework reports one that is
/// answered.
pub(crate) fn heard<T>(work: impl Future<Output = laravel::Result<T>>) -> (Heard<T>, impl Future<Output = ()>) {
    let told = Arc::new(Mutex::new(Told {
        waits: true,
        came_to: None,
    }));
    let waits = Heard(Arc::clone(&told));
    let work = async move {
        let came_to = work.await;
        let mut told = lock(&told);
        if told.waits {
            told.came_to = Some(came_to);
        } else {
            drop(told);
            let _ = came_to.map_err(laravel::report);
        }
    };

    (waits, work)
}

impl<T> Heard<T> {
    /// What the work came to, once it is through.
    pub(crate) fn came_to(&self) -> laravel::Result<T> {
        let came_to = lock(&self.0).came_to.take();

        came_to.unwrap_or_else(|| Err(laravel::Error::msg("what this came to was asked before its end")))
    }
}

impl<T> Drop for Heard<T> {
    fn drop(&mut self) {
        let mut told = lock(&self.0);
        told.waits = false;
        let came_to = told.came_to.take();
        drop(told);
        let _ = came_to.transpose().map_err(laravel::report);
    }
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
/// holds. This one tells the server, which ends it by itself. Where the admin asks who is asking, use
/// [`Access::manage`](crate::Access::manage) or [`Act::change`](crate::Act::change), and for what else a signed-in person
/// sends [`Access::made_within`](crate::Access::made_within): they end in the same way, and are counted.
///
/// It is about the application's default connection. What `change` does on another connection is not part of
/// it: not ended with it, and not undone.
///
/// On PostgreSQL `change` runs at read committed, also where the application's database is set to `repeatable read` or
/// `serializable`: only so does it see what was so after it waited for a row. What those levels keep apart it doesn't. Two that
/// look at the same moment whether something is there yet, and add it, both find nothing and both add it. A unique index keeps
/// them apart, or a row that each of them locks first, as at the level each server comes with.
///
/// What waits for the commit (`db::after_commit`, a listener) can't take the change back: when that fails, the error is
/// reported, and this answers with what was made. Such a listener may make a change of its own with this one.
///
/// Nobody counts these changes, or what the application does after them. While that keeps a database connection it has
/// one that pages need too: what takes long there belongs in a job (see the README's table beside `DB_MAX_CONNECTIONS`).
///
/// # Errors
///
/// Fails with a `504` that says that nothing was changed when it takes longer; inside another transaction, another
/// change or a look; and with what `change` failed with. Nothing is kept then. It fails with [`NotKnown`], a `504` too,
/// when the database didn't say whether the change is kept: it may have been made.
pub async fn change_within<T: Send + 'static>(
    seconds: u16,
    change: impl Future<Output = laravel::Result<T>> + Send + 'static,
) -> laravel::Result<T> {
    // Asked here: the task it goes on in is in no transaction.
    in_no_other()?;

    to_its_end(Box::pin(one_change_for(seconds, Box::pin(change)))).await
}

/// Makes a change of a package's as one transaction that has `seconds`, as [`change_within`] does, in the task it is
/// called in.
///
/// It is for a package that has given its changes a task of their own already, to log what was done or to try again
/// what the database ended, and `change` may borrow from that task. In a handler use
/// [`Access::made_within`](crate::Access::made_within), which counts the changes that are on their way: nobody counts this
/// one, nor [`change_within`]'s, and people who send many could keep every connection. A handler also ends with its client,
/// in the middle of a statement if need be. This change is undone then, and where the database was keeping it already nobody
/// says what became of it. A change that leaves a line in the log is made with [`made_within`].
///
/// It runs at read committed on PostgreSQL, whatever the application sets there: see [`change_within`].
///
/// # Errors
///
/// As [`change_within`].
pub async fn transaction_within<T>(
    seconds: u16,
    change: impl AsyncFnOnce(&mut Transaction<'_>) -> laravel::Result<T>,
) -> laravel::Result<T> {
    made_within(seconds, change).await?.known_to_be()
}

/// Makes a change of a package's that leaves a line in the log, as one transaction that has `seconds`, in the task it is
/// called in as [`transaction_within`] does. The database may not say whether the change is kept, when the connection
/// breaks as it is asked, and then the line is there too, and says that:
///
/// ```ignore
/// laravel::task::spawn(async move {
///     otwdesign_admin::made_within(5, async |_| add(&printer).await)
///         .await?
///         .said(|id, kept| tracing::info!(printer = id, kept, "Printers: one was added"))
/// })
/// ```
///
/// A change made for a request asks [`Access::seconds_left`](crate::Access::seconds_left) how long it may take.
///
/// It runs at read committed on PostgreSQL, whatever the application sets there: see [`change_within`].
///
/// # Errors
///
/// As [`change_within`], but for [`NotKnown`], which [`Made`] says.
pub async fn made_within<T>(
    seconds: u16,
    change: impl AsyncFnOnce(&mut Transaction<'_>) -> laravel::Result<T>,
) -> laravel::Result<Made<T>> {
    in_no_other()?;

    made_for(&Allowed::default(), seconds, change).await
}

/// Makes a change of a package's as [`made_within`] does, and from its start again where another change was in its way: the
/// database ended it to break a deadlock or since another one overtook what it had read, or it found itself that what it went
/// by no longer stands ([`BeginAgain`](crate::BeginAgain)).
///
/// ```ignore
/// let (from, to) = (3, 7);
/// tried_within(8, async move |_| {
///     take_from(from, 10).await?;
///     add_to(to, 10).await
/// })
/// .await?
/// .said(|(), kept| tracing::info!(from, to, kept, "Accounts: ten were moved"))
/// ```
///
/// **Nothing belongs in `change` but statements on the application's default connection.** All of them are undone before it is
/// made again, and nothing else is: a mail, a file, a request to another service, a row on another connection and a count in
/// memory are there twice then. Do that with what this answers, or in `db::after_commit`, which is run once, for the try that is
/// kept. Look at everything the change goes by inside it, so that each try sees what is so by then, and hand on the error of a
/// statement that failed: one that goes on after it is told that by the framework, in an error that doesn't say why. Each try
/// gets a clone of `change` as it was handed over.
///
/// All tries have `seconds` together. One is begun while at least a second of that is left, and there are five at the most;
/// after them the error of the last one is the answer, for which [`Unmade`](crate::Unmade) has a word. What waited for a
/// row until a limit of the database's was over isn't made again, since it would wait as long once more. Nor is a change that may
/// have been made already. On SQLite a change waits for the one writer there is before it begins, and goes on waiting for as
/// long as it has.
///
/// Changes that hold several rows still take them in one order, each of them the same: then no deadlock comes about, and
/// nobody waits until the database has noticed one.
///
/// For a change that somebody asked for with a request use [`Access::tried_within`](crate::Access::tried_within), which counts
/// them.
///
/// # Errors
///
/// As [`made_within`].
pub async fn tried_within<T>(
    seconds: u16,
    change: impl AsyncFnOnce(&mut Transaction<'_>) -> laravel::Result<T> + Clone,
) -> laravel::Result<Made<T>> {
    in_no_other()?;

    tried_for(&Allowed::default(), seconds, change).await
}

/// [`made_within`] for whom it is `allowed`.
pub(crate) async fn made_for<T>(
    allowed: &Allowed,
    seconds: u16,
    change: impl AsyncFnOnce(&mut Transaction<'_>) -> laravel::Result<T>,
) -> laravel::Result<Made<T>> {
    one_change_in(allowed, (seconds, seconds.into()), async |_, tx| change(tx).await).await
}

/// A limit inside another transaction would end that one's connection, and what waits for the commit would wait for
/// its. A look is taken back whatever is done in it, and on SQLite, where it isn't, it says the same.
pub(crate) fn in_no_other() -> laravel::Result<()> {
    if crate::access::is_looking() || db::in_transaction()? {
        return Err(laravel::Error::msg(
            "a change with a time of its own can't be made inside another transaction, another change or a look: make it \
             before that one or after it",
        ));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use laravel::Application;

    use super::*;

    /// Runs `test` on one connection of its own to the server the tests are told of, and nothing without one.
    async fn on_a_server(test: impl AsyncFn(&Connection) -> laravel::Result<()>) -> laravel::Result<()> {
        let url = std::env::var("ADMIN_TEST_DATABASE_URL").unwrap_or_default();
        if url.is_empty() {
            return Ok(());
        }
        Application::configure()
            .for_testing(env!("CARGO_MANIFEST_DIR"))
            .with_env("APP_ENV", "staging")
            .with_env("DB_CONNECTION", url.split("://").next().unwrap_or_default())
            .with_env("DATABASE_URL", &url)
            .with_env("DB_MAX_CONNECTIONS", "1")
            .create()
            .scope(async || test(&db::default_connection()?).await)
            .await
    }

    fn is_mysql(database: &Connection) -> bool {
        matches!(database.driver(), Driver::MySql | Driver::MariaDb)
    }

    /// The number of the connection that the pool has. There is one, and another takes its place when it is closed.
    async fn number(database: &Connection) -> laravel::Result<i64> {
        let asked = if is_mysql(database) {
            "select cast(connection_id() as signed)"
        } else {
            "select pg_backend_pid()::bigint"
        };
        let number: Option<(i64,)> = database.query(asked).select_one_as().await?;

        Ok(number.expect("a number").0)
    }

    /// One that is undone goes back to the pool as it was. Where it can't be made as it was, or doesn't say so, nobody
    /// is given it again.
    #[laravel::test]
    async fn a_connection_that_is_not_as_it_was_is_closed() -> laravel::Result<()> {
        on_a_server(async |database| {
            if !is_mysql(database) {
                return Ok(());
            }
            let first = number(database).await?;
            let had = limits(database).await?;
            for (had, stays) in [(had, true), (vec![("no_such_limit", 1.0)], false)] {
                let tx = database.begin().await?;
                Server::MySql(had).undoes(tx, database).await;
                assert_eq!(number(database).await? == first, stays);
            }

            Ok(())
        })
        .await
    }

    /// Where whoever runs the server set less than a change has, that stays; and everything is as it was afterwards.
    #[laravel::test]
    async fn a_session_has_its_own_limits_again_after_a_change() -> laravel::Result<()> {
        on_a_server(async |database| {
            if !is_mysql(database) {
                return Ok(());
            }
            let was = limits(database).await?;
            assert_eq!(was.len(), 4);
            let stricter = was
                .iter()
                .map(|&(name, _)| {
                    let limit = match name {
                        "wait_timeout" => 3.0,
                        "max_execution_time" => 900.0,
                        _ => 1.0,
                    };
                    (name, limit)
                })
                .collect();
            for had in [was, stricter] {
                says(database, written(&had)).await?;
                let allowed = Allowed::default();
                let during = one_change_in(&allowed, (20, HELD), async |server, _| {
                    let waits = limits(database).await?;
                    server.has_the_lock(database).await?;

                    Ok([waits, limits(database).await?])
                });
                let ends = [Ends::of(20, HELD), Ends::of(HELD, HELD)];
                assert_eq!(during.await?.known_to_be()?, ends.map(|ends| ends.within(&had)));
                assert_eq!(limits(database).await?, had);
            }

            Ok(())
        })
        .await
    }

    /// One that computes for minutes is let go of at its limit, and doesn't go on at the server, where the next one of
    /// the same person would be made beside it, and the next. Its connection isn't given back with what it was told
    /// either.
    #[laravel::test]
    async fn a_look_is_ended_at_the_server_too() -> laravel::Result<()> {
        on_a_server(async |database| {
            let (computes, at_it) = if database.driver() == Driver::Postgres {
                (
                    "select 1::bigint from pg_sleep(20)",
                    "select count(*) from pg_stat_activity where state = 'active' and query like '%pg_sleep(20)%' \
                     and pid <> pg_backend_pid()",
                )
            } else {
                (
                    "select cast(sleep(20) as signed)",
                    "select count(*) from information_schema.processlist where info like 'select cast(sleep(20)%'",
                )
            };
            let count = async || {
                let asked: Option<(i64,)> = database.query(at_it).select_one_as().await?;
                Ok::<_, laravel::Error>(asked.expect("a count").0)
            };
            let begun = Instant::now();
            for _ in 0..3 {
                let look = async { database.query(computes).select_one_as::<(i64,)>().await };
                let given_up = one_look(&Allowed::default(), 1, look).await;
                let error = given_up.unwrap_err();
                assert_eq!(error.status().as_u16(), 504);
                assert_eq!(error.to_string(), "the search was not through in the time it has, 1 s");
            }
            assert!(begun.elapsed() < whole(9), "{:?}", begun.elapsed());
            let by = Instant::now() + whole(5);
            while count().await? > 0 {
                assert!(Instant::now() < by, "{} go on at the server", count().await?);
                laravel::task::sleep(Duration::from_millis(100)).await;
            }
            if is_mysql(database) {
                let had = limits(database).await?;
                let look = limits(database);
                assert_eq!(
                    one_look(&Allowed::default(), 5, look).await?,
                    Ends::of(5, 5).within(&had)
                );
                assert_eq!(limits(database).await?, had);
            }

            Ok(())
        })
        .await
    }

    /// The next change is let in once the connection of one that was let go of is given back or closed, and not before:
    /// otherwise changes have more connections than there are places.
    #[laravel::test]
    async fn a_change_has_its_place_until_it_is_undone() -> laravel::Result<()> {
        on_a_server(async |database| {
            if !is_mysql(database) {
                return Ok(());
            }
            // The server takes a second to make its connection what it was.
            let slowly = vec![("lock_wait_timeout = 5, @slowly = sleep(1) #", 0.0)];
            let (allowed, there_are) = Allowed::in_the_only_place();
            drop(UnderWay {
                allowed,
                tx: Some(database.begin().await?),
                server: Server::MySql(slowly),
                database: database.clone(),
                stage: Stage::Over,
            });
            laravel::task::sleep(Duration::from_millis(400)).await;
            assert_eq!(
                there_are.each_ref().map(|of| of.available_permits()),
                [0, 0],
                "it is being undone"
            );
            laravel::task::sleep(Duration::from_millis(1_200)).await;
            assert_eq!(
                there_are.each_ref().map(|of| of.available_permits()),
                [1, 1],
                "it is undone"
            );

            Ok(())
        })
        .await
    }

    /// Whoever waits may stop once the error is there and before they took it: a limit and what it is for end in the same
    /// moment. Whatever comes first, somebody hears of it, and once.
    #[laravel::test]
    async fn an_error_is_told_or_reported_whoever_is_first() -> laravel::Result<()> {
        let reported = Arc::new(AtomicUsize::new(0));
        let hears = Arc::clone(&reported);
        let app = Application::configure()
            .for_testing(env!("CARGO_MANIFEST_DIR"))
            .with_errors(move |errors, _| {
                errors.report(move |_: &NotKnown| {
                    hears.fetch_add(1, Ordering::SeqCst);
                });
            })
            .create();
        app.scope(async || {
            let goes_wrong = || heard(async { Err::<(), _>(laravel::Error::new(504, NotKnown)) });

            let (waits, work) = goes_wrong();
            drop(waits);
            work.await;
            assert_eq!(reported.swap(0, Ordering::SeqCst), 1, "nobody waited any more");

            let (waits, work) = goes_wrong();
            work.await;
            drop(waits);
            assert_eq!(
                reported.swap(0, Ordering::SeqCst),
                1,
                "it was there, and nobody took it"
            );

            let (waits, work) = goes_wrong();
            work.await;
            assert!(waits.came_to().is_err());
            drop(waits);
            assert_eq!(reported.load(Ordering::SeqCst), 0, "whoever took it was told");
        })
        .await;

        Ok(())
    }

    /// SQLite computes in this process, and stops when nobody waits any more.
    #[laravel::test]
    async fn a_look_that_computes_in_this_process_ends_at_its_limit() -> laravel::Result<()> {
        // It goes with this test, once the application is gone: SQLite keeps two more files beside one that is open.
        let folder = tempfile::tempdir()?;
        let file = folder.path().join("a-look.sqlite");
        let app = Application::configure()
            .for_testing(env!("CARGO_MANIFEST_DIR"))
            .with_env("DB_CONNECTION", "sqlite")
            .with_env("DATABASE_URL", format!("sqlite://{}?mode=rwc", file.display()))
            .with_env("DB_MAX_CONNECTIONS", "1")
            .create();
        app.scope(async || {
            let database = db::default_connection()?;
            let computes = "with recursive n(i) as (select 1 union all select i + 1 from n where i < 2000000000) \
                            select count(*) from n";
            let look = async { database.query(computes).select_one_as::<(i64,)>().await };
            let begun = Instant::now();
            assert_eq!(
                one_look(&Allowed::default(), 1, look)
                    .await
                    .unwrap_err()
                    .status()
                    .as_u16(),
                504
            );
            let next = timeout(whole(3), database.query("select 1").select_one_as::<(i64,)>()).await;
            assert!(
                next.is_ok_and(|next| next.is_ok()),
                "the only connection is at it still"
            );
            assert!(begun.elapsed() < whole(4), "{:?}", begun.elapsed());

            Ok::<_, laravel::Error>(())
        })
        .await?;

        Ok(())
    }

    /// What the application does after a change can't be ended from here, however long it takes: so its leave to hold a
    /// connection isn't given back either, for it may hold one of its own. There are never more of them than that. Its
    /// place is for changes, and free for the next.
    #[laravel::test]
    async fn what_goes_on_after_a_change_keeps_its_connection_to_its_end() -> laravel::Result<()> {
        let there = Application::configure()
            .for_testing(env!("CARGO_MANIFEST_DIR"))
            .with_env("DB_CONNECTION", "sqlite")
            .with_env("DATABASE_URL", "sqlite::memory:")
            .create();
        there
            .scope(async || {
                let (allowed, [places, connections]) = Allowed::in_the_only_place();
                let (lets_go, waits) = tokio::sync::oneshot::channel::<()>();
                let made = one_change_in(&allowed, (20, HELD), async |_, _| {
                    db::after_commit(move || async move {
                        let _ = waits.await;

                        Ok(())
                    })
                    .await?;

                    Ok(())
                });
                made.await?.known_to_be()?;
                assert!(allowed.has_gone_on());
                assert_eq!(places.available_permits(), 1, "the next change waits for it");
                drop(allowed);
                laravel::task::sleep(std::time::Duration::from_secs(3)).await;
                assert_eq!(
                    connections.available_permits(),
                    0,
                    "it may hold one, and nobody counts it"
                );

                let _ = lets_go.send(());
                let free = timeout(whole(2), connections.acquire()).await;
                assert!(free.is_ok(), "it is through, and its connection is held");

                Ok(())
            })
            .await
    }

    /// The stack that a change needs doesn't grow several times with what is done in it: a build that isn't for
    /// release, whose futures are copied where they are awaited, came close to the end of a thread's.
    #[test]
    fn a_large_change_is_not_a_large_future_around_it() {
        let allowed = Allowed::default();
        let change = one_change_in(&allowed, (20, HELD), async |_, _| {
            let large = [0_u8; 100_000];
            tokio::task::yield_now().await;

            Ok(large.len())
        });
        let size = size_of_val(&change);
        assert!(size < 20_000, "{size}");
    }

    /// The server's version and its limits: for one that does nothing, a statement, the whole, and how often it looks.
    type Told = (i32, String, String, Option<String>, Option<String>);

    /// PostgreSQL holds a change to each limit that its version has, and to none of them afterwards.
    #[laravel::test]
    async fn postgres_has_each_limit_for_as_long_as_a_change_goes_on() -> laravel::Result<()> {
        on_a_server(async |database| {
            if database.driver() != Driver::Postgres {
                return Ok(());
            }
            let asked = async || {
                let limits: Option<Told> = database
                    .query(
                        "select current_setting('server_version_num')::int, \
                         current_setting('idle_in_transaction_session_timeout'), current_setting('statement_timeout'), \
                         current_setting('transaction_timeout', true), \
                         current_setting('client_connection_check_interval', true)",
                    )
                    .select_one_as()
                    .await?;

                Ok::<_, laravel::Error>(limits.expect("a row"))
            };
            let usual = asked().await?;
            let allowed = Allowed::default();
            let change = one_change_in(&allowed, (12, HELD), async |server, _| {
                let waits = asked().await?;
                server.has_the_lock(database).await?;

                Ok((waits, asked().await?))
            });
            let (waits, has_it) = change.await?.known_to_be()?;
            let itself: Option<(String,)> = database.query("select version()").select_one_as().await?;
            let is_on_linux = itself.expect("a version").0.contains("linux");
            for ((version, idle, statement, all, looks), least) in [(waits, "13s"), (has_it, "6s")] {
                assert_eq!((idle.as_str(), statement.as_str()), ("6s", least));
                assert_eq!(all.as_deref(), (version >= 170_000).then_some("13s"));
                let usual = (version >= 140_000).then_some("0");
                assert_eq!(
                    looks.as_deref(),
                    usual.map(|usual| if is_on_linux { "1s" } else { usual })
                );
            }
            assert_eq!(asked().await?, usual);

            Ok(())
        })
        .await
    }

    /// Where the system can't tell whether anybody is there, PostgreSQL refuses to be told to look, and the change would
    /// fail with that: so it isn't told. The server says here that it runs on such a one.
    #[laravel::test]
    async fn a_server_that_cannot_look_for_its_client_is_not_told_to() -> laravel::Result<()> {
        on_a_server(async |database| {
            if database.driver() != Driver::Postgres {
                return Ok(());
            }
            let mut tx = database.begin().await?;
            let looks = tx.scope(async |_| {
                for words in [
                    "create schema elsewhere",
                    "create function elsewhere.version() returns text language sql as \
                     $$ select 'PostgreSQL 14.1 on aarch64-apple-darwin23.6.0'::text $$",
                    "set local search_path = elsewhere, pg_catalog",
                    &Ends::of(12, HELD).for_postgres(),
                ] {
                    says(database, words.to_owned()).await?;
                }
                let looks: Option<(Option<String>,)> = database
                    .query("select current_setting('client_connection_check_interval', true)")
                    .select_one_as()
                    .await?;

                Ok::<_, laravel::Error>(looks.expect("a row").0)
            });
            let looks = looks.await?;
            tx.rollback().await?;
            assert!(matches!(looks.as_deref(), None | Some("0")), "{looks:?}");

            Ok(())
        })
        .await
    }

    /// Whoever waited for a row reads what is so once they have it. PostgreSQL can be set to have every transaction read as
    /// of its first statement: a change isn't one of those, kept or undone, and what the site is set to stays.
    #[laravel::test]
    async fn a_change_reads_what_is_so_whatever_the_site_s_transactions_do() -> laravel::Result<()> {
        on_a_server(async |database| {
            if database.driver() != Driver::Postgres {
                return Ok(());
            }
            let set = async |name: &str| {
                let set: Option<(String,)> = database
                    .query(AssertSqlSafe(format!("select current_setting('{name}')")))
                    .select_one_as()
                    .await?;

                Ok::<_, laravel::Error>(set.expect("a row").0)
            };
            for level in ["read committed", "repeatable read", "serializable"] {
                let words = format!("set session characteristics as transaction isolation level {level}");
                says(database, words).await?;
                for is_kept in [true, false] {
                    let made = one_change_for(5, async {
                        says(database, "create table reads_anew (id int)".to_owned()).await?;
                        assert_eq!(set("transaction_isolation").await?, "read committed", "{level}");
                        assert_eq!(set("statement_timeout").await?, "6s", "{level}");
                        if !is_kept {
                            laravel::abort!(403);
                        }

                        Ok(())
                    });
                    assert_eq!(made.await.is_ok(), is_kept, "{level}");
                    let there = says(database, "drop table reads_anew".to_owned()).await;
                    assert_eq!(there.is_ok(), is_kept, "{level}");
                    assert_eq!(set("default_transaction_isolation").await?, level);
                    assert_eq!(set("statement_timeout").await?, "0", "{level}");
                }
            }

            Ok(())
        })
        .await
    }

    /// What the framework never sent isn't kept, and nobody is told that it may be.
    #[test]
    fn a_question_that_was_not_sent_is_a_no() {
        for driver in [Driver::Postgres, Driver::MySql, Driver::MariaDb] {
            assert!(is_a_no(
                driver,
                &laravel::Error::msg("a statement of this transaction had failed")
            ));
        }
    }

    /// A change that may wait for a mail service for ten seconds isn't ended by the server after nine.
    #[test]
    fn a_server_is_never_sooner_than_the_change_itself() {
        let ends = |seconds, held| {
            let Ends { idle, all } = Ends::of(seconds, held);
            [idle, all]
        };
        assert_eq!(ends(12, 12), [13, 13]);
        assert_eq!(ends(12, HELD), [6, 13]);
        assert_eq!(ends(2, HELD), [3, 3]);
    }

    #[test]
    fn a_session_is_told_plain_numbers() {
        let ends = Ends { idle: 10, all: 13 };
        let had = vec![
            ("innodb_lock_wait_timeout", 50.0),
            ("lock_wait_timeout", 31_536_000.0),
            ("wait_timeout", 5.0),
        ];
        assert_eq!(
            written(&had),
            "set session innodb_lock_wait_timeout = 50, session lock_wait_timeout = 31536000, session wait_timeout = 5"
        );
        assert_eq!(
            written(&ends.within(&had)),
            "set session innodb_lock_wait_timeout = 13, session lock_wait_timeout = 13, session wait_timeout = 5"
        );
        let statement = |had| written(&ends.within(&vec![("max_statement_time", had)]));
        assert_eq!(
            [statement(0.0), statement(1.5), statement(60.0)],
            ["13", "1.5", "13"].map(|seconds| format!("set session max_statement_time = {seconds}"))
        );
    }
}
