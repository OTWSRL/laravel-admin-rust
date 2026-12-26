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
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use laravel::config::app::Environment;
use laravel::config::database::{Endpoint, Host};
use laravel::db::{self, AfterCommitError, AssertSqlSafe, Connection, Driver, Transaction, TransactionOutcome};
use laravel::task::spawn;
use tokio::task::JoinHandle;
use tokio::time::{Instant, timeout, timeout_at};

use crate::access::Allowed;
use crate::section::standing;

/// How long a change waits for the locks and holds them, together, in seconds.
const IN_ALL: u16 = 12;
/// How long a change holds the lock on every change to users and roles, in seconds. The server lets go of it when
/// nothing was asked of it for a second longer ([`Ends`]), so of a change whose thread is blocked in its last moment,
/// or whose process is gone, it is free after twice that and one: sooner than the others give up waiting for it.
const HELD: i64 = 5;
const _: () = assert!(HELD + Ends::of(IN_ALL as i64, HELD).idle < IN_ALL as i64);
/// How long what a package does may take in one, in seconds.
pub(crate) const FOR_A_PACKAGE: i64 = 3;
/// How long whoever asked waits for the database to keep a change, and for what the application does once
/// it is kept, together, in seconds.
const AFTERWARDS: i64 = 5;
/// How long the database has to undo a change, and how long it may take to end its connection from another, in seconds.
const UNDOES: i64 = 2;
const ENDS: i64 = 3;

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

/// The error of a change that took longer than its seconds, or waited as long for others: nothing of it was made.
#[derive(Debug)]
pub(crate) struct TookTooLong(i64);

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

const fn whole(seconds: i64) -> Duration {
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
    // On the heap: a change of the admin's is a large future, and this stands in it more than once.
    match timeout_at(end, Box::pin(work)).await {
        Ok(done) if Instant::now() < end => done,
        _ => {
            tracing::error!(
                "Admin: a change or a search was given up at its limit, and nothing of it is kept: others wait for what it held"
            );

            Err(laravel::Error::new(504, TookTooLong(seconds)))
        }
    }
}

/// How long the server itself lets a change go on, in seconds. PostgreSQL holds the whole transaction to it, MySQL
/// and MariaDB each statement. A setting of the server's that is stricter already stays: whoever runs it set that.
struct Ends {
    /// How long it may do nothing: a call that blocks its thread, a network that is silent.
    idle: i64,
    /// How long one statement may run, and all of it.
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
    /// left out. It answers with what [`Session::told`] reads.
    ///
    /// The last setting has the server look, each second while a statement runs, whether anybody is there still: a
    /// statement that nobody waits for any more, since the process is gone, ends then. PostgreSQL knows it from 14 on
    /// and refuses it where the system can't tell: so it is told so on the one that surely can. `transaction_timeout`, which also ends a commit that is busy for too long with what
    /// it was left to check, came with 17.
    fn for_postgres(&self) -> String {
        let least = |name: &str, seconds: i64, if_it: &str| {
            format!(
                "case when current_setting('{name}', true) is not null{if_it} then set_config('{name}', \
                 least(nullif(extract(epoch from current_setting('{name}', true)::interval) * 1000, 0), \
                 {seconds}000)::bigint::text, true) end"
            )
        };

        format!(
            "select pg_backend_pid(), {ITSELF}, extract(epoch from transaction_timestamp())::text, \
             current_setting('server_version_num')::int >= 120000, concat({}, {}, {}, {})",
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
            let ends = if name == "wait_timeout" { self.idle } else { self.all };
            let ends = f64::from(i32::try_from(ends).unwrap_or(i32::MAX));
            // Of this one nothing is no limit.
            let is_none = name == "max_statement_time" && had <= 0.0;

            (name, if is_none { ends } else { had.min(ends) })
        };

        had.iter().map(least).collect()
    }
}

/// What a session of MySQL or MariaDB is held to: how long it waits for a row and for a table, how long it may do
/// nothing, and on MariaDB, which knows such a limit for what changes rows, how long a statement may run. These
/// settings are the session's and not the transaction's, so what they were is written again when a change is over.
type Limits = Vec<(&'static str, f64)>;

/// They are written as plain numbers: a proxy in front of several servers follows those. Behind an expression or a
/// variable of the session it can't, and ProxySQL then keeps the connection for the server that changes are made on:
/// every read on it that goes to another is an error from then on.
fn written(limits: &Limits) -> String {
    let each: Vec<String> = limits
        .iter()
        .map(|(name, seconds)| format!("session {name} = {seconds}"))
        .collect();

    format!("set {}", each.join(", "))
}

/// What a server of PostgreSQL's calls itself: the moment it was started. A copy of it has another.
const ITSELF: &str = "extract(epoch from pg_postmaster_start_time())::text";

/// A connection as its server knows it.
#[derive(Debug, Clone, PartialEq)]
struct Session {
    /// Its number, which another server gives to somebody else.
    number: i64,
    server: String,
    /// What it was told before the change. PostgreSQL forgets a change's limits by itself.
    had: Limits,
    /// When the change began, as PostgreSQL has it: somebody else who has the session after it has another.
    begun: String,
}

impl Session {
    /// The one of this transaction on PostgreSQL, which is told its limits as it is asked, and whether the server can
    /// keep a transaction and stay in one.
    async fn told(database: &Connection, ends: &Ends) -> laravel::Result<(Self, bool)> {
        let asked: Option<(i32, String, String, bool, String)> = database
            .query(AssertSqlSafe(ends.for_postgres()))
            .use_write_connection()
            .select_one_as()
            .await?;
        let (number, server, begun, stays, _) = asked.ok_or_else(no_session)?;
        let session = Self {
            number: number.into(),
            server,
            had: Vec::new(),
            begun,
        };

        Ok((session, stays))
    }

    /// The one of this transaction, on MySQL and MariaDB. It reads no table: these servers answer every plain read of
    /// a transaction as of the first one, and that has to come after the lock.
    async fn of(database: &Connection) -> laravel::Result<Self> {
        // A server's name can be another's too: MySQL has a number of its own for each, and MariaDB one that whoever
        // runs them gives.
        let (its_own, statement) = match database.driver() {
            Driver::MariaDb => ("@@server_id", "@@session.max_statement_time + 0e0"),
            _ => ("@@server_uuid", "null"),
        };
        let asked: Option<(i64, String, f64, f64, f64, Option<f64>)> = database
            .query(AssertSqlSafe(format!(
                "select cast(connection_id() as signed), concat(@@hostname, ':', @@port, ':', {its_own}), \
                 @@session.innodb_lock_wait_timeout + 0e0, @@session.lock_wait_timeout + 0e0, \
                 @@session.wait_timeout + 0e0, {statement}"
            )))
            .use_write_connection()
            .select_one_as()
            .await?;
        let (number, server, row, table, idle, statement) = asked.ok_or_else(no_session)?;
        let mut had = vec![
            ("innodb_lock_wait_timeout", row),
            ("lock_wait_timeout", table),
            ("wait_timeout", idle),
        ];
        had.extend(statement.map(|seconds| ("max_statement_time", seconds)));

        Ok(Self {
            number,
            server,
            had,
            begun: String::new(),
        })
    }

    /// Ends it at its server, where a statement of it that nobody waits for any more may still run and hold what the
    /// change holds. The database lets a user do that to a connection of the same user, with no right of its own.
    ///
    /// It is asked on a connection made for it: those of the pool may all be waiting for what this one holds. And it
    /// is asked where the session is, since the writer may have several hosts, or stand behind something that chooses
    /// one. All of them are asked at once: one that is silent is a reason to have several.
    async fn end(&self, database: &Connection) -> laravel::Result<()> {
        let mut config = database.configuration().clone();
        config.max_connections = 1;
        config.acquire_timeout = whole(ENDS).into();
        let hosts = match &config.write {
            Some(writer) if writer.hosts.len() > 1 => {
                let alone = |host: &Host| {
                    Some(Endpoint {
                        hosts: vec![host.clone()],
                    })
                };

                writer.hosts.iter().map(alone).collect()
            }
            writer => vec![writer.clone()],
        };
        let (says, mut answers) = tokio::sync::mpsc::channel(hosts.len());
        for host in hosts {
            config.write = host;
            let (there, session, says) = (db::manager().connect(config.clone())?, self.clone(), says.clone());
            drop(spawn(async move {
                let answer = timeout(whole(ENDS), session.end_at(&there)).await;
                let _ = says.send(answer.map_err(laravel::Error::from).flatten()).await;
            }));
        }
        drop(says);
        let mut why = laravel::Error::msg("the server that has it was not reached");
        while let Some(answer) = answers.recv().await {
            match answer {
                Ok(true) => return Ok(()),
                Ok(false) => {}
                Err(error) => why = error,
            }
        }

        Err(why)
    }

    /// The same at one server, and says whether it is the session's.
    async fn end_at(&self, beside: &Connection) -> laravel::Result<bool> {
        if beside.driver() != Driver::Postgres {
            return self.end_at_mysql(beside).await;
        }
        // One whose server doesn't say what its sessions do is ended by its number alone.
        let asked: Option<(bool, Option<bool>)> = beside
            .query(AssertSqlSafe(format!(
                "select here, (select bool_or(pg_terminate_backend(pid)) from pg_stat_activity where here and pid = $1 \
                 and (state = 'disabled' or extract(epoch from xact_start)::text = $2)) \
                 from (select {ITSELF} = $3 as here) server"
            )))
            .bind(self.number)
            .bind(self.begun.clone())
            .bind(self.server.clone())
            .use_write_connection()
            .select_one_as()
            .await?;

        Ok(asked.is_some_and(|(here, _)| here))
    }

    /// In one transaction, which a proxy that chooses among several servers has at one of them. All of it is prepared,
    /// for ProxySQL takes a `kill` that is sent as it is for a word to itself, and a number for one of its own.
    async fn end_at_mysql(&self, beside: &Connection) -> laravel::Result<bool> {
        let mut tx = beside.begin().await?;
        let ended = tx.scope(async |_| {
            if Self::of(beside).await?.server != self.server {
                return Ok(false);
            }
            let kill = AssertSqlSafe(format!("kill {}", self.number));
            let killed = beside.query(kill).use_write_connection().statement().await;

            // `ER_NO_SUCH_THREAD`: it is gone already, and what it held with it.
            match killed {
                Err(error) if server_error(&error).is_none_or(|server| server.mysql_errno != Some(1094)) => Err(error),
                _ => Ok(true),
            }
        });
        let ended = ended.await;
        let _ = tx.rollback().await;

        ended
    }
}

fn no_session() -> laravel::Error {
    laravel::Error::msg("the database server didn't say which connection this is")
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
    Postgres { session: Session, stays: bool },
    /// Until it is told what it had before.
    MySql(Session),
}

impl Server {
    /// Tells it how long the transaction lasts. What it had is known by the time it is told, so that whatever becomes
    /// of that word is made good.
    async fn told(&mut self, database: &Connection, ends: &Ends) -> laravel::Result<()> {
        let within = match database.driver() {
            Driver::Sqlite => return Ok(()),
            Driver::Postgres => {
                let (session, stays) = Session::told(database, ends).await?;
                *self = Self::Postgres { session, stays };

                return Ok(());
            }
            _ => {
                let session = Session::of(database).await?;
                let within = written(&ends.within(&session.had));
                *self = Self::MySql(session);

                within
            }
        };

        says(database, within).await
    }

    /// Tells it what it had before, so that the connection goes back to the pool as it was.
    async fn forgets(&self, database: &Connection) -> laravel::Result<()> {
        match self {
            Self::MySql(session) => timeout(whole(UNDOES), says(database, written(&session.had))).await?,
            _ => Ok(()),
        }
    }

    /// Ends the change's connection at the server. It is asked while the change has it still: a moment after, it may be
    /// somebody else's.
    async fn ends(&self, database: &Connection) {
        let (Self::MySql(session) | Self::Postgres { session, .. }) = self else {
            return;
        };
        if let Err(error) = session.end(database).await {
            tracing::error!(
                %error,
                "Admin: a change was given up, and its connection could not be ended at the database server: what it \
                 holds is free when its statement is through, or at the server's own limit for it"
            );
        }
    }

    /// Undoes a change, and gives its connection back as it was. One that doesn't answer to that is ended, and no use
    /// is made of it again. It is asked here, since the framework doesn't ask one that is at a statement nobody waits
    /// for.
    async fn undoes(&self, mut tx: Transaction<'static>, database: &Connection) {
        if !matches!(self, Self::None) {
            let undone = tx.scope(async |_| {
                self.is_to(TAKES_BACK, database).await?;

                self.forgets(database).await
            });
            if !matches!(timeout(whole(UNDOES), undone).await, Ok(Ok(()))) {
                self.ends(database).await;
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
    change: impl AsyncFnOnce(&mut Transaction<'_>) -> laravel::Result<T>,
) -> laravel::Result<Made<T>> {
    let (mut under_way, came_to) = within_limits(allowed, limits, Stage::Begun, change).await?;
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

    made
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
    let seconds = allowed.seconds_left(seconds)?;
    if db::default_connection()?.driver() == Driver::Sqlite {
        return at_most(seconds.into(), look).await;
    }
    let limits = (seconds, seconds.into());
    let (mut under_way, seen) = within_limits(allowed, limits, Stage::Over, async |_| look.await).await?;
    drop(under_way.undone());

    seen
}

/// Does `work` in a transaction of its own that has `seconds`, and hands over both: it is neither kept nor undone yet.
async fn within_limits<T>(
    allowed: &Allowed,
    (seconds, held): (u16, i64),
    stage: Stage,
    work: impl AsyncFnOnce(&mut Transaction<'_>) -> laravel::Result<T>,
) -> laravel::Result<(UnderWay, laravel::Result<T>)> {
    let database = db::default_connection()?;
    let seconds = i64::from(allowed.seconds_left(seconds)?);
    let end = Instant::now() + whole(seconds);
    // The framework doesn't say that a test's transaction is around everything a test does, but for the environment it
    // runs those tests in.
    let is_whole = !database.in_transaction() && laravel::config().app.env != Environment::Testing;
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
                told.told(&database, &Ends::of(seconds, held)).await?;
            }

            // On the heap: it stands in what is around it more than once, and a thread's stack is 2 MB.
            Box::pin(work(tx)).await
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
        if let Err(error) = tx.scope(async |_| server.forgets(database).await).await {
            laravel::report(error.context(NOT_BEGUN));

            return Ok(Ok(()));
        }
    }

    let tx = under_way.tx.take().expect(BEGUN);
    let outcome = tx.observe();
    let is_kept = || asks_itself || outcome.outcome() == Some(TransactionOutcome::Committed);
    // What the application does afterwards goes to its end whoever waits: the framework does it in a task of its own,
    // which nothing here can end. The change's place is held until then, so however slow it is, it never holds
    // more connections than there are places.
    let place = under_way.allowed.clone();
    let silent = Arc::new(OnceLock::new());
    let while_silent = Arc::clone(&silent);
    let is_over = tx.observe();
    let committed = spawn(async move {
        let _while_silent = while_silent;
        let mut commit = std::pin::pin!(tx.commit());
        tokio::select! {
            biased;
            done = &mut commit => return done,
            // The framework gives the connection back before the application is told of the commit.
            _ = is_over.wait() => place.has_no_connection(),
        }

        commit.await
    });
    let error = match timeout_at(by, committed).await {
        Ok(Ok(Ok(()))) => return Ok(Ok(())),
        Err(_) if is_kept() => {
            under_way.allowed.goes_on();
            if outcome.outcome().is_none() {
                silent.get_or_init(Silent::new);
                tracing::error!(
                    "Admin: a change is made, and its connection doesn't answer to the framework's own COMMIT after it. \
                     Nothing here can end that, so its connection and its place are taken for as long as the network \
                     says nothing, and what the application does after the change is not begun until then"
                );

                return Ok(Ok(()));
            }
            tracing::warn!(
                "Admin: a change is made, and what the application does after it goes on. It can't be ended, and until its \
                 end one change fewer is let in: what takes long belongs in a job"
            );

            return Ok(Ok(()));
        }
        Err(_) => return Ok(Err(no_answer())),
        Ok(Err(stopped)) => laravel::Error::msg(format!("a change stopped as it was kept: {stopped}")),
        Ok(Ok(Err(error))) => error,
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

/// The same, for [`IN_ALL`] seconds.
pub(crate) async fn one_change<T>(
    allowed: &Allowed,
    change: impl AsyncFnOnce() -> laravel::Result<T>,
) -> laravel::Result<Made<T>> {
    one_change_in(allowed, (IN_ALL, IN_ALL.into()), async |_| change().await).await
}

/// The same behind the lock that every change to users and roles takes, held for [`HELD`] seconds at most.
pub(crate) async fn one_after_another<T>(
    allowed: &Allowed,
    change: impl AsyncFnOnce() -> laravel::Result<T>,
) -> laravel::Result<Made<T>> {
    one_change_in(allowed, (IN_ALL, HELD), async |_| {
        crate::access::lock_management().await?;

        at_most(HELD, change()).await
    })
    .await
}

/// Does `work` in a task of its own, which goes to its end whoever waits for it.
pub(crate) async fn to_its_end<T: Send + 'static>(
    work: impl Future<Output = laravel::Result<T>> + Send + 'static,
) -> laravel::Result<T> {
    let (_waits, work) = heard(work);

    spawn(work).await?
}

/// `work`, and what whoever waits for it holds as long as they do. Nobody is told of an error that comes later, so it
/// is reported here, as the framework reports one that is answered.
pub(crate) fn heard<T>(
    work: impl Future<Output = laravel::Result<T>>,
) -> (Arc<()>, impl Future<Output = laravel::Result<T>>) {
    let waits = Arc::new(());
    let is_there = Arc::downgrade(&waits);
    let work = async move {
        let came_to = work.await;
        if is_there.strong_count() > 0 {
            return came_to;
        }

        came_to.map_err(|error| {
            laravel::report(error);

            laravel::Error::msg("nobody waited for this any more")
        })
    };

    (waits, work)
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
/// it: not ended with it, and not undone.
///
/// What waits for the commit (`db::after_commit`) can't take the change back: when that fails, the error is
/// reported, and this answers with what was made.
///
/// # Errors
///
/// Fails with a `504` that says that nothing was changed when it takes longer; inside another transaction or another
/// change; and with what `change` failed with. Nothing is kept then. It fails with [`NotKnown`], a `504` too, when the
/// database didn't say whether the change is kept: it may have been made.
pub async fn change_within<T: Send + 'static>(
    seconds: u16,
    change: impl Future<Output = laravel::Result<T>> + Send + 'static,
) -> laravel::Result<T> {
    // Asked here: the task it goes on in is in no transaction.
    in_no_other()?;
    let change = Box::pin(change);

    to_its_end(Box::pin(transaction_within(seconds, async |_| change.await))).await
}

/// Makes a change of a package's as one transaction that has `seconds`, as [`change_within`] does, in the task it is
/// called in.
///
/// It is for a package that has given its changes a task of their own already, to log what was done or to try again
/// what the database ended, and `change` may borrow from that task. In a handler use [`change_within`]: a handler ends
/// with its client, in the middle of a statement if need be. This change is undone then, and where the database was
/// keeping it already nobody says what became of it. A change that leaves a line in the log is made with
/// [`made_within`].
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
    in_no_other()?;

    one_change_in(&Allowed::default(), (seconds, seconds.into()), change).await
}

/// A limit inside another transaction would end that one's connection, and what waits for the commit would wait for
/// its.
fn in_no_other() -> laravel::Result<()> {
    if db::in_transaction()? {
        return Err(laravel::Error::msg(
            "a change with a time of its own can't be made inside another transaction or another change: make it before that \
             one or after it",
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

    fn has_sessions(database: &Connection) -> bool {
        matches!(database.driver(), Driver::MySql | Driver::MariaDb)
    }

    /// The session of `tx`, as its server knows it.
    async fn session_of(tx: &mut Transaction<'_>, database: &Connection) -> laravel::Result<Session> {
        tx.scope(async |_| {
            if has_sessions(database) {
                return Session::of(database).await;
            }

            Ok(Session::told(database, &Ends::of(20, 20)).await?.0)
        })
        .await
    }

    /// A number is a session's at its own server, and somebody else's at another. A pool in front of PostgreSQL gives a
    /// session to the next who asks, and its number with it.
    #[laravel::test]
    async fn a_session_is_ended_at_its_own_server_alone() -> laravel::Result<()> {
        on_a_server(async |theirs| {
            let mut tx = theirs.begin().await?;
            let session = session_of(&mut tx, theirs).await?;
            let elsewhere = Session {
                server: "another".to_owned(),
                ..session.clone()
            };
            assert!(elsewhere.end(theirs).await.is_err());
            if !has_sessions(theirs) {
                let before = Session {
                    begun: "another".to_owned(),
                    ..session.clone()
                };
                before.end(theirs).await?;
            }
            assert_eq!(session_of(&mut tx, theirs).await?, session, "it is there still");

            session.end(theirs).await?;
            assert!(session_of(&mut tx, theirs).await.is_err(), "it is gone");
            session.end(theirs).await?;

            Ok(())
        })
        .await
    }

    /// One host of several that says nothing keeps nobody from asking the others.
    #[laravel::test]
    async fn a_session_is_ended_beside_a_host_that_is_silent() -> laravel::Result<()> {
        on_a_server(async |theirs| {
            // It takes connections and never says a word.
            let silent = std::net::TcpListener::bind("127.0.0.1:0")?;
            let mut config = theirs.configuration().clone();
            let url = std::env::var("ADMIN_TEST_DATABASE_URL")?;
            config.write = Some(Endpoint {
                hosts: vec![Host::Address(silent.local_addr()?.to_string()), Host::Url(url)],
            });
            let writers = db::manager().connect(config)?;
            let mut tx = theirs.begin().await?;
            let session = session_of(&mut tx, theirs).await?;
            let begun = Instant::now();
            session.end(&writers).await?;
            assert!(begun.elapsed() < whole(2), "{:?}", begun.elapsed());
            assert!(session_of(&mut tx, theirs).await.is_err(), "it is gone");

            Ok(())
        })
        .await
    }

    /// Where whoever runs the server set less than a change has, that stays; and everything is as it was afterwards.
    #[laravel::test]
    async fn a_session_has_its_own_limits_again_after_a_change() -> laravel::Result<()> {
        on_a_server(async |database| {
            if !has_sessions(database) {
                return Ok(());
            }
            let was = Session::of(database).await?.had;
            assert_eq!(was.len(), 3 + usize::from(database.driver() == Driver::MariaDb));
            let stricter = was
                .iter()
                .map(|&(name, _)| (name, if name == "wait_timeout" { 3.0 } else { 1.0 }))
                .collect();
            for had in [was, stricter] {
                says(database, written(&had)).await?;
                let allowed = Allowed::default();
                let during = one_change_in(&allowed, (20, HELD), async |_| Ok(Session::of(database).await?.had));
                assert_eq!(during.await?.known_to_be()?, Ends::of(20, HELD).within(&had));
                assert_eq!(Session::of(database).await?.had, had);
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
                assert_eq!(given_up.unwrap_err().status().as_u16(), 504);
            }
            assert!(begun.elapsed() < whole(9), "{:?}", begun.elapsed());
            let by = Instant::now() + whole(5);
            while count().await? > 0 {
                assert!(Instant::now() < by, "{} go on at the server", count().await?);
                laravel::task::sleep(Duration::from_millis(100)).await;
            }
            if has_sessions(database) {
                let had = Session::of(database).await?.had;
                let look = async { Ok(Session::of(database).await?.had) };
                assert_eq!(
                    one_look(&Allowed::default(), 5, look).await?,
                    Ends::of(5, 5).within(&had)
                );
                assert_eq!(Session::of(database).await?.had, had);
            }

            Ok(())
        })
        .await
    }

    /// The next change is let in once the connection of one that was let go of is given back or ended, and not before:
    /// otherwise changes have more connections than there are places.
    #[laravel::test]
    async fn a_change_has_its_place_until_it_is_undone() -> laravel::Result<()> {
        on_a_server(async |database| {
            let computes = if database.driver() == Driver::Postgres {
                "select 1::bigint from pg_sleep(20)"
            } else {
                "select cast(sleep(20) as signed)"
            };
            let (allowed, [places, _]) = Allowed::in_the_only_place();
            let change = one_change_in(&allowed, (5, 5), async |_| {
                database.query(computes).select_one_as::<(i64,)>().await
            });
            assert!(timeout(whole(1), change).await.is_err());
            drop(allowed);
            laravel::task::sleep(Duration::from_millis(500)).await;
            assert_eq!(places.available_permits(), 0, "it is being undone still");
            let by = Instant::now() + whole(8);
            while places.available_permits() == 0 {
                assert!(Instant::now() < by, "it has its place still");
                laravel::task::sleep(Duration::from_millis(50)).await;
            }

            Ok(())
        })
        .await
    }

    /// SQLite computes in this process, and stops when nobody waits any more.
    #[laravel::test]
    async fn a_look_that_computes_in_this_process_ends_at_its_limit() -> laravel::Result<()> {
        let file = std::env::temp_dir().join(format!("a-look-{}.sqlite", std::process::id()));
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
        std::fs::remove_file(file)?;

        Ok(())
    }

    /// What the application does after a change can't be ended from here, however long it takes: so its place isn't
    /// given back either, and there are never more of them than places.
    #[laravel::test]
    async fn what_goes_on_after_a_change_keeps_its_place_to_its_end() -> laravel::Result<()> {
        let there = Application::configure()
            .for_testing(env!("CARGO_MANIFEST_DIR"))
            .with_env("DB_CONNECTION", "sqlite")
            .with_env("DATABASE_URL", "sqlite::memory:")
            .create();
        there
            .scope(async || {
                let (allowed, [places, connections]) = Allowed::in_the_only_place();
                let (lets_go, waits) = tokio::sync::oneshot::channel::<()>();
                let made = one_change_in(&allowed, (20, HELD), async |_| {
                    let is_kept = Arc::clone(&connections);
                    assert_eq!(is_kept.available_permits(), 0, "the change has one");
                    db::after_commit(move || async move {
                        laravel::task::sleep(Duration::from_millis(100)).await;
                        assert_eq!(is_kept.available_permits(), 1, "nothing of it has one any more");
                        let _ = waits.await;

                        Ok(())
                    })
                    .await?;

                    Ok(())
                });
                made.await?.known_to_be()?;
                assert!(allowed.has_gone_on());
                drop(allowed);
                laravel::task::sleep(std::time::Duration::from_secs(3)).await;
                assert_eq!(places.available_permits(), 0, "it goes on, and its place is free");

                let _ = lets_go.send(());
                let free = timeout(whole(2), places.acquire()).await;
                assert!(free.is_ok(), "it is through, and its place is held");

                Ok(())
            })
            .await
    }

    /// The stack that a change needs doesn't grow several times with what is done in it: a build that isn't for
    /// release, whose futures are copied where they are awaited, came close to the end of a thread's.
    #[test]
    fn a_large_change_is_not_a_large_future_around_it() {
        let allowed = Allowed::default();
        let change = one_change_in(&allowed, (20, HELD), async |_| {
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
            let change = one_change_in(&Allowed::default(), (12, HELD), async |_| asked().await).await?;
            let (version, idle, statement, all, looks) = change.known_to_be()?;
            assert_eq!((idle.as_str(), statement.as_str()), ("6s", "13s"));
            assert_eq!(all.as_deref(), (version >= 170_000).then_some("13s"));
            assert_eq!(looks.as_deref(), (version >= 140_000).then_some("1s"));
            assert_eq!(asked().await?, usual);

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
