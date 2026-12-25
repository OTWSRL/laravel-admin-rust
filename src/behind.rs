//! A change that others wait for: one transaction, for a few seconds at most, whatever runs in it.
//!
//! What a package does in such a change is the package's: the values of its settings, what a button of its
//! section does, what it does when a user is deleted. If it waited for ever, with the lock on every change to
//! users and roles held, no manager could remove or reset anybody, on any copy of the application.
//!
//! **A limit on our wait is none on the lock.** The lock is held by the transaction, at the database server, and
//! what goes wrong here can be that this process is the one that stopped: it was killed, it was told to stop, a
//! call blocks its last thread, the network is silent. So the server holds the limit itself. It is told
//! as the change begins ([`Server::told`]), and lets go of everything the change held without being asked.
//! On MySQL and MariaDB a statement that nobody waits for any more is ended from another connection
//! as well, sooner than their own limits would.
//!
//! What a change does on another connection than its own is no part of it: [`made_within_on`] is for that.

use std::pin::pin;
use std::time::Duration;

use laravel::config::database::Endpoint;
use laravel::db::{self, AfterCommitError, AssertSqlSafe, Connection, Driver, Transaction, TransactionOutcome};
use laravel::task::{spawn, timeout};
use laravel::time::ToSpan;
use tokio::time::{Instant, timeout_at};

use crate::access::Allowed;
use crate::section::standing;

/// How long a change waits for the locks and holds them, together, in seconds.
const IN_ALL: u16 = 12;
/// How long a change holds the lock on every change to users and roles, in seconds: shorter than the
/// others wait for it, so that whoever waits is served after it and not refused.
const HELD: i64 = 8;
/// How long what a package does may take in one, in seconds.
pub(crate) const FOR_A_PACKAGE: i64 = 3;
/// How long whoever asked waits for the database to keep a change, and for what the application does once
/// it is kept, together, in seconds.
const AFTERWARDS: i64 = 5;
/// How long what the application does afterwards may go on by itself, in seconds. It keeps the place the change
/// had, and may hold a connection.
const GOES_ON: i64 = 60;
/// How long the database has to undo a change, or to say that nothing runs on its connection, in seconds.
const UNDOES: i64 = 2;
/// How long it may take to end a connection from another one, in seconds.
const ENDS: u64 = 3;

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

/// What a change made, and whether the database said that it is kept: what [`made_within`] gives.
#[must_use = "a change that may have been made leaves its line too: `said` or `known_to_be`"]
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
    ///
    /// # Errors
    ///
    /// Fails with [`NotKnown`], a `504`, when the database didn't say whether the change is kept.
    pub fn known_to_be(self) -> laravel::Result<T> {
        if self.known {
            Ok(self.value)
        } else {
            Err(laravel::Error::new(504, NotKnown))
        }
    }
}

/// Does `work`, for `seconds` at most, inside a change of [`one_change`]. At the limit it fails with a `504`, and
/// nothing of the change is kept.
///
/// Work that comes back too late is too late, whatever it brings: a call in it that blocked its thread
/// kept the clock from being looked at, and nobody waits for it any more.
pub(crate) async fn at_most<T>(seconds: i64, work: impl Future<Output = laravel::Result<T>>) -> laravel::Result<T> {
    until(Instant::now() + whole(seconds), work).await
}

/// The same, up to a moment that several parts of a change have in common.
async fn until<T>(end: Instant, work: impl Future<Output = laravel::Result<T>>) -> laravel::Result<T> {
    // On the heap: a change of the admin's is a large future, and this stands in it more than once.
    let done = timeout_at(end, Box::pin(work)).await;
    match done {
        Ok(done) if Instant::now() < end => done,
        _ => {
            tracing::error!(
                "Admin: a change was given up at its limit, and nothing of it is kept: others wait for what it held"
            );

            Err(too_late().await)
        }
    }
}

const fn whole(seconds: i64) -> Duration {
    Duration::from_secs(seconds.unsigned_abs())
}

/// The framework's own error of a limit.
async fn too_late() -> laravel::Error {
    match timeout(0.seconds(), std::future::pending::<()>()).await {
        Err(error) => error,
        Ok(()) => laravel::abort(504),
    }
}

/// A connection as the database server knows it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Session {
    /// Its number, which another server gives to somebody else.
    number: i64,
    server: String,
}

/// The database server of a change that is on its way, as far as it has been told about it.
enum Server {
    /// SQLite has none: what a change holds there is this process's.
    None,
    /// It holds the limit until the transaction ends, and forgets it with that.
    Postgres,
    /// It holds the limit until it is told to forget it, and a statement given up is ended as well.
    MySql(Session),
}

/// The settings of a PostgreSQL transaction that end it.
struct Ends {
    /// How long it may do nothing: a call that blocks its thread, a network that is silent.
    idle: i64,
    /// How long one statement may run, and all of it.
    all: i64,
}

impl Ends {
    /// A second later than the change itself, which then ends as every other does.
    fn of(seconds: i64) -> Self {
        Self {
            idle: seconds.min(HELD) + 1,
            all: seconds + 1,
        }
    }

    /// One statement, which reads no table. A setting that the server doesn't have is left out, and one
    /// that is stricter already stays: whoever runs the server set it.
    ///
    /// The last of them has the server look, each second while a statement runs, whether anybody is there
    /// still: a statement that was given up, by a limit in here or with the process, ends then.
    /// PostgreSQL knows it from 15 on and refuses it on Windows; `transaction_timeout`, which also ends a commit
    /// that takes too long, came with 17.
    fn for_postgres(&self) -> String {
        let least = |name: &str, seconds: i64, if_it: &str| {
            format!(
                "case when current_setting('{name}', true) is not null{if_it} then set_config('{name}', \
                 least(nullif(extract(epoch from current_setting('{name}', true)::interval) * 1000, 0), \
                 {seconds}000)::bigint::text, true) end"
            )
        };

        format!(
            "select {}, {}, {}, {}",
            least("idle_in_transaction_session_timeout", self.idle, ""),
            least("statement_timeout", self.all, ""),
            least("transaction_timeout", self.all, ""),
            least(
                "client_connection_check_interval",
                1,
                " and current_setting('server_version_num')::int >= 150000 and version() !~* 'windows|mingw|visual'"
            ),
        )
    }

    /// The same for MySQL and MariaDB, whose settings are the session's and not the transaction's. What they
    /// were is kept beside them, for [`FORGET`].
    fn for_mysql(&self, driver: Driver) -> String {
        let Self { idle, all } = self;
        let least = |name: &str, seconds: &i64| {
            format!("session {name} = cast(least(@@session.{name}, {seconds}) as unsigned)")
        };
        let mut sql = format!(
            "set @admin_had_row = @@session.innodb_lock_wait_timeout, @admin_had_table = @@session.lock_wait_timeout, \
             @admin_had_idle = @@session.wait_timeout, {}, {}, {}",
            least("innodb_lock_wait_timeout", all),
            least("lock_wait_timeout", all),
            least("wait_timeout", idle),
        );
        // MySQL has no such limit for a statement that changes rows.
        if matches!(driver, Driver::MariaDb) {
            sql.push_str(&format!(
                ", @admin_had_statement = @@session.max_statement_time, session max_statement_time = \
                 if(@@session.max_statement_time > 0, least(@@session.max_statement_time, {all}), {all})"
            ));
        }

        sql
    }
}

/// Puts back what [`Ends::for_mysql`] set.
const FORGET: &str = "set session innodb_lock_wait_timeout = @admin_had_row, session lock_wait_timeout = \
                      @admin_had_table, session wait_timeout = @admin_had_idle";

impl Server {
    /// Tells the server of the transaction this is asked in how long it lasts. It reads no table: MySQL and
    /// MariaDB answer every plain read of a transaction as of the first one, and that has to come
    /// after the lock.
    async fn told(database: &Connection, ends: &Ends) -> laravel::Result<Self> {
        let driver = database.driver();
        match driver {
            Driver::Sqlite => Ok(Self::None),
            Driver::Postgres => {
                database
                    .query(AssertSqlSafe(ends.for_postgres()))
                    .use_write_connection()
                    .unprepared()
                    .await?;

                Ok(Self::Postgres)
            }
            _ => {
                let session = session_of(database).await?;
                database
                    .query(AssertSqlSafe(ends.for_mysql(driver)))
                    .use_write_connection()
                    .unprepared()
                    .await?;

                Ok(Self::MySql(session))
            }
        }
    }

    /// Has the server forget it, before the connection is given back to the pool. It fails when the framework
    /// doesn't use this connection any more, and then the pool doesn't get it back either.
    ///
    /// On PostgreSQL the end of the transaction does it. `goes_on` says that there is one around the change that goes
    /// on after it, as there is in a test that refreshes the database.
    async fn forgets(&self, database: &Connection, goes_on: bool) -> laravel::Result<()> {
        let sql = match (self, database.driver()) {
            (Self::MySql(_), Driver::MariaDb) => {
                format!("{FORGET}, session max_statement_time = @admin_had_statement")
            }
            (Self::MySql(_), _) => FORGET.to_owned(),
            (Self::Postgres, _) if goes_on => {
                "select set_config(name, reset_val, true) from pg_settings where name in ('transaction_timeout', \
                 'statement_timeout', 'idle_in_transaction_session_timeout', 'client_connection_check_interval')"
                    .to_owned()
            }
            _ => return Ok(()),
        };
        let forgets = database.query(AssertSqlSafe(sql)).use_write_connection().unprepared();

        timeout(UNDOES.seconds(), forgets).await?.map(drop)
    }

    /// Ends the change's connection at the server, where a statement on it may still run. `is_ours` is asked last:
    /// a connection that was given back may be somebody else's.
    async fn ended(&self, database: &Connection, is_ours: impl Fn() -> bool) {
        let Self::MySql(session) = self else {
            return;
        };
        let ended = tokio::time::timeout(Duration::from_secs(ENDS), end(database, session, is_ours)).await;
        let error = match ended {
            Ok(Ok(())) => return,
            Ok(Err(error)) => error,
            Err(_) => laravel::Error::msg("the server didn't answer in time"),
        };
        tracing::error!(
            %error,
            "Admin: a change was given up, and its connection could not be ended at the database server: what it holds \
             is free when its statement is through, or at the server's own limit for it"
        );
    }
}

async fn session_of(database: &Connection) -> laravel::Result<Session> {
    // A server's name can be another's too: MySQL has a number of its own for each, and MariaDB
    // one that whoever runs them gives.
    let its_own = match database.driver() {
        Driver::MariaDb => "@@server_id",
        _ => "@@server_uuid",
    };
    let asked: Option<(i64, String)> = database
        .query(AssertSqlSafe(format!(
            "select cast(connection_id() as signed), concat(@@hostname, ':', @@port, ':', {its_own})"
        )))
        .use_write_connection()
        .select_one_as()
        .await?;

    asked
        .map(|(number, server)| Session { number, server })
        .ok_or_else(|| laravel::Error::msg("the database server didn't say which connection this is"))
}

/// Ends `session` at its server. The database lets a user do that to a connection of the same user, with no right
/// of its own.
///
/// It is asked on a connection made for it: those of the pool may all be waiting for what this one holds. And it is asked
/// where the session is, since the writer may have several hosts, or stand behind something that chooses one.
async fn end(database: &Connection, session: &Session, is_ours: impl Fn() -> bool) -> laravel::Result<()> {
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
        let here = match session_of(&beside).await {
            Ok(here) => here,
            Err(error) => {
                why = error;
                continue;
            }
        };
        if here.server != session.server {
            continue;
        }
        // A proxy that counts connections itself answers this with its own number, and takes the number in a
        // `kill` for one of those: it would end somebody else's.
        let told: Option<i64> = beside
            .query("select connection_id()")
            .use_write_connection()
            .scalar()
            .await?;
        if told != Some(here.number) {
            why = laravel::Error::msg("a proxy in front of it counts the connections in its own way");
            continue;
        }
        if is_ours() {
            beside
                .query(AssertSqlSafe(format!("kill {}", session.number)))
                .use_write_connection()
                .unprepared()
                .await?;
        }

        return Ok(());
    }

    Err(why)
}

/// Whether `error` is how the framework refuses to go on with a transaction in which a statement was given up
/// before the server answered it. It says so without asking the server, and never uses that connection again: so
/// the connection that is ended is this change's, however late. For any other error the transaction ends as it
/// should, gives everything back, and its connection may be somebody else's a moment later.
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

/// Makes a change as one transaction, for `seconds` at most, the wait for what others hold included, and for as long
/// as whoever asked can still be answered.
///
/// What the application does once it is kept (`db::after_commit`, a listener that waits for the commit) can't
/// take it back. When that fails the change is made all the same: the error is reported, and whoever asked
/// is told what is so, since a change that is sent again because of it would be made twice. When it takes
/// long it goes on by itself, as the framework has it.
async fn one_change_in<T>(
    database: &Connection,
    allowed: &Allowed,
    seconds: u16,
    change: impl AsyncFnOnce(&mut Transaction<'_>) -> laravel::Result<T>,
) -> laravel::Result<Made<T>> {
    let seconds = i64::from(allowed.seconds_left(seconds)?);
    let end = Instant::now() + whole(seconds);
    let mut tx = until(end, database.begin()).await?;
    let (mut server, mut is_given_up, is_inside) = (Server::None, false, tx.level() > 1);
    let came_to = tx
        .scope(async |tx| {
            server = until(end, Server::told(database, &Ends::of(seconds))).await?;
            // A package that takes "too late" for a mistake of its own may panic over it.
            let made = standing(|| Box::pin(until(end, change(tx)))).await;
            let forgot = server.forgets(database, is_inside).await;
            is_given_up = forgot
                .as_ref()
                .is_err_and(|error| says_given_up(error) || error.is::<laravel::task::TimedOut>());

            made.and_then(|made| forgot.map(|()| made))
        })
        .await;

    match came_to {
        Ok(made) => Ok(Made {
            known: kept(allowed, tx, &server, database).await?,
            value: made,
        }),
        Err(error) => {
            // Unanswered, it is let go of, and the server undoes what it has nobody for any more.
            let undone = timeout(UNDOES.seconds(), tx.rollback()).await;
            if is_given_up || undone.is_err() {
                server.ended(database, || true).await;
            }

            Err(error)
        }
    }
}

/// Has the database keep a change, and says whether it told so. A change that it didn't keep is an error.
async fn kept(
    allowed: &Allowed,
    tx: Transaction<'static>,
    server: &Server,
    database: &Connection,
) -> laravel::Result<bool> {
    let outcome = tx.observe();
    let place = allowed.clone();
    // It goes to its end whoever waits, and what the change was let in with is held until then: so what the
    // application does afterwards, however slowly, never holds more connections than there are places. What never
    // ends would keep its place from everybody after it, so it is ended.
    let mut committing = pin!(spawn(async move {
        let kept = timeout((AFTERWARDS + GOES_ON).seconds(), tx.commit()).await;
        drop(place);
        if kept.is_err() {
            tracing::error!(
                "Admin: what the application does after a change was not through a minute later, and was ended: \
                 what takes long belongs in a job"
            );
        }

        kept?
    }));
    let ended = timeout_at(allowed.answer_by(whole(AFTERWARDS)), committing.as_mut()).await;
    let error = match ended {
        Ok(Ok(Ok(()))) => return Ok(true),
        Ok(Ok(Err(error))) => error,
        Ok(Err(stopped)) => laravel::Error::msg(format!("a change stopped as it was kept: {stopped}")),
        Err(_) if outcome.outcome() == Some(TransactionOutcome::Committed) => {
            allowed.goes_on();
            tracing::warn!("Admin: a change is made, and what the application does after it goes on");

            return Ok(true);
        }
        Err(_) => {
            server.ended(database, || !committing.is_finished()).await;

            too_late().await
        }
    };
    match outcome.outcome() {
        Some(TransactionOutcome::Committed) => {
            laravel::report(error);

            Ok(true)
        }
        _ if error.is::<AfterCommitError>() => {
            laravel::report(error);

            Ok(true)
        }
        Some(TransactionOutcome::RolledBack) => Err(error),
        _ => {
            tracing::error!(
                %error,
                "Admin: the database did not say whether a change is kept. The change's own line says which one, with \
                 `kept`: look whether it was made"
            );

            Ok(false)
        }
    }
}

/// The same, for [`IN_ALL`] seconds.
pub(crate) async fn one_change<T>(
    allowed: &Allowed,
    change: impl AsyncFnOnce() -> laravel::Result<T>,
) -> laravel::Result<Made<T>> {
    one_change_in(&db::default_connection()?, allowed, IN_ALL, async |_| change().await).await
}

/// The same behind the lock that every change to users and roles takes, held for [`HELD`] seconds at most.
pub(crate) async fn one_after_another<T>(
    allowed: &Allowed,
    change: impl AsyncFnOnce() -> laravel::Result<T>,
) -> laravel::Result<Made<T>> {
    one_change(allowed, async || {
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
/// holds. This one tells the server, which ends it by itself. Where the admin asks who is asking, use
/// [`Access::manage`](crate::Access::manage) or [`Act::change`](crate::Act::change), which end in the same way.
///
/// It is about the application's default connection. What `change` does on another connection is not part of
/// it: not ended with it, and not undone. A change there is made with [`made_within_on`].
///
/// What waits for the commit (`db::after_commit`) can't take the change back: when that fails, the error is
/// reported, and this answers with what was made.
///
/// # Errors
///
/// Fails with the framework's [`TimedOut`](laravel::task::TimedOut), a `504`, when it takes longer; inside another
/// transaction; and with what `change` failed with. Nothing is kept then. It fails with [`NotKnown`] when the database
/// didn't say whether the change is kept: it may have been made.
pub async fn change_within<T: Send + 'static>(
    seconds: u16,
    change: impl Future<Output = laravel::Result<T>> + Send + 'static,
) -> laravel::Result<T> {
    // Asked here: the task it goes on in is in no transaction.
    let database = in_no_other(db::default_connection()?)?;

    spawn(async move {
        one_change_in(&database, &Allowed::default(), seconds, async |_| change.await)
            .await?
            .known_to_be()
    })
    .await?
}

/// Makes a change of a package's as one transaction that has `seconds`, as [`change_within`] does, in the task it is
/// called in.
///
/// It is for a package that has given its changes a task of their own already, to log what was done or to try again
/// what the database ended, and `change` may borrow from that task. In a handler use [`change_within`]: a
/// handler ends with its client, in the middle of a statement if need be, and then nobody says what became of it.
/// A change that leaves a line in the log is made with [`made_within`].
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

/// The same for a change that leaves a line in the log. The database may not say whether it is kept, when
/// the connection breaks as it is asked, and then the line is there too, and says that:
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
/// # Errors
///
/// As [`change_within`], but for [`NotKnown`], which [`Made`] says.
pub async fn made_within<T>(
    seconds: u16,
    change: impl AsyncFnOnce(&mut Transaction<'_>) -> laravel::Result<T>,
) -> laravel::Result<Made<T>> {
    made_within_on(&db::default_connection()?, seconds, change).await
}

/// The same on a connection of the package's choice, for what it keeps in another database than the
/// application's:
///
/// ```ignore
/// let archive = db::connection("archive")?;
/// made_within_on(&archive, 5, async |_| archive.table("printed").insert(values! { page: 7 }).await).await?
/// ```
///
/// A change that is made elsewhere, in `Access::manage` say, may make one of these in it. Each is ended at its own
/// server and by its own limit. They are two transactions still: this one is kept when it returns, whatever becomes of
/// the other.
///
/// # Errors
///
/// As [`made_within`].
pub async fn made_within_on<T>(
    connection: &Connection,
    seconds: u16,
    change: impl AsyncFnOnce(&mut Transaction<'_>) -> laravel::Result<T>,
) -> laravel::Result<Made<T>> {
    let database = in_no_other(connection.clone())?;

    one_change_in(&database, &Allowed::default(), seconds, change).await
}

/// `database`, when it is in no transaction. A limit inside another one would end that one's connection, and what waits
/// for the commit would wait for its.
fn in_no_other(database: Connection) -> laravel::Result<Connection> {
    if database.in_transaction() {
        return Err(laravel::Error::msg(
            "a change with a time of its own can't be made inside another transaction",
        ));
    }

    Ok(database)
}
