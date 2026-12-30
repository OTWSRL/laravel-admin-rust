//! A change that another one was in the way of is made again from its start: what for, what not for, how often, and in
//! what time. The databases' own errors stand here, each provoked where it can come about.

mod common;

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::*;
use laravel::db::{self, AfterCommitError, AssertSqlSafe, Transaction, col, values};
use laravel::prelude::*;
use laravel::task::{sleep, spawn};
use otwdesign_admin::{BeginAgain, Made, NotKnown, Unmade, made_within, tried_within};
use tokio::sync::{Barrier, oneshot};
use tokio::time::Instant;

/// How often a change is made from its start.
const TRIES: u32 = 5;
const TABLE: &str = "rows_of_tried";

/// The tests write to one table.
static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// As one that is served: in the environment `testing` a change is a part of a test's own transaction. `more` goes behind
/// the address of a database that is a file.
fn copy(more: &str) -> Application {
    let (connection, mut url) = database();
    if !on_a_server() {
        let file = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("tried.sqlite");
        url = format!("sqlite://{}?mode=rwc{more}", file.display());
    }

    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_env("APP_ENV", "staging")
        .with_env("DB_CONNECTION", &connection)
        .with_env("DATABASE_URL", &url)
        .with_env("DB_MAX_CONNECTIONS", "4")
        .create()
}

async fn run(sql: impl Into<String>) -> laravel::Result<()> {
    db::default_connection()?
        .query(AssertSqlSafe(sql.into()))
        .unprepared()
        .await
        .map(drop)
}

async fn rows() -> laravel::Result<()> {
    run(format!("drop table if exists {TABLE}")).await?;
    run(format!(
        "create table {TABLE} (id bigint primary key, n bigint not null)"
    ))
    .await?;

    db::table(TABLE)
        .insert([values! { id: 1, n: 0 }, values! { id: 2, n: 0 }])
        .await
        .map(drop)
}

async fn adds_one(id: i64) -> laravel::Result<()> {
    let row = db::table(TABLE).filter(col("id").eq(id));

    row.update(values! { n: db::raw!("n + 1") }).await.map(drop)
}

async fn n(id: i64) -> laravel::Result<i64> {
    Ok(db::table(TABLE)
        .filter(col("id").eq(id))
        .use_write_connection()
        .value("n")
        .await?
        .expect("the row"))
}

/// Does `work` on another connection while this one is in a change: only what goes on in the background may.
async fn beside(work: impl Future<Output = laravel::Result<()>> + Send + 'static) -> laravel::Result<()> {
    let (says, hears) = oneshot::channel();
    laravel::task::background(async move {
        let _ = says.send(work.await);

        Ok(())
    })?;

    hears.await.expect("it goes to its end")
}

/// The server's own error with this number, or none where the driver has none of the kind.
async fn says(number: &str) -> laravel::Error {
    let words = match database().0.as_str() {
        "postgres" => format!("do $$ begin raise exception using errcode = '{number}'; end $$"),
        _ => format!("signal sqlstate 'HY000' set mysql_errno = {number}"),
    };

    run(words).await.expect_err("the server says no")
}

/// What the servers say where another change was in the way, and nothing was waited for.
fn in_the_way() -> &'static [&'static str] {
    match database().0.as_str() {
        "postgres" => &["40P01", "40001"],
        "mysql" | "mariadb" => &["1213", "1020"],
        _ => &[],
    }
}

/// And of what isn't to be tried again, with the word there is for it.
fn over() -> &'static [(&'static str, Option<Unmade>)] {
    match database().0.as_str() {
        "postgres" => &[
            ("55P03", Some(Unmade::WaitedInVain)),
            ("57014", Some(Unmade::OutOfTime)),
            ("23505", None),
            ("22012", None),
        ],
        "mysql" | "mariadb" => &[
            ("1205", Some(Unmade::WaitedInVain)),
            ("3024", Some(Unmade::OutOfTime)),
            ("1969", Some(Unmade::OutOfTime)),
            ("1062", None),
            ("1365", None),
        ],
        _ => &[],
    }
}

/// How often `change` was begun, and what came of it.
async fn tried(
    seconds: u16,
    change: impl AsyncFnOnce(u32, &mut Transaction<'_>) -> laravel::Result<()> + Clone,
) -> (u32, laravel::Result<Made<()>>) {
    let begun = AtomicU32::new(0);
    let made = tried_within(seconds, async |tx: &mut Transaction<'_>| {
        let one = begun.fetch_add(1, Ordering::SeqCst) + 1;

        change(one, tx).await
    })
    .await;

    (begun.load(Ordering::SeqCst), made)
}

fn is_made(made: laravel::Result<Made<()>>) {
    made.and_then(|made| made.said(|(), kept| assert_eq!(kept, None)))
        .expect("it is made");
}

/// An error of a library's that has the database's inside.
#[derive(Debug)]
struct OfALibrary(Box<dyn std::error::Error + Send + Sync>);

impl std::fmt::Display for OfALibrary {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("the library's own words")
    }
}

impl std::error::Error for OfALibrary {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&*self.0)
    }
}

/// Two that take the same rows in opposite order: the database ends one of them, and both are made.
#[laravel::test]
async fn two_changes_that_wait_for_each_other_are_both_made() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let _alone = ONE_AT_A_TIME.lock().await;
    copy("")
        .scope(async || {
            rows().await?;
            let (both, begun) = (Arc::new(Barrier::new(2)), Arc::new(AtomicU32::new(0)));
            let takes = |first: i64, then: i64| {
                let (both, begun) = (Arc::clone(&both), Arc::clone(&begun));

                spawn(async move {
                    tried_within(20, async move |_: &mut Transaction<'_>| {
                        let one = begun.fetch_add(1, Ordering::SeqCst);
                        adds_one(first).await?;
                        // Each has its first row by now, and asks for the other's.
                        if one < 2 {
                            both.wait().await;
                        }

                        adds_one(then).await
                    })
                    .await
                })
            };
            let (one, other) = (takes(1, 2), takes(2, 1));
            is_made(one.await?);
            is_made(other.await?);

            assert_eq!([n(1).await?, n(2).await?], [2, 2], "each is made once");
            assert_eq!(begun.load(Ordering::SeqCst), 3, "the database ended one of them, once");

            Ok(())
        })
        .await
}

/// MariaDB can have a change fail that another one overtook, and says so with a number that the framework has no name for.
#[laravel::test]
async fn a_change_that_another_one_overtook_is_made_again() -> laravel::Result<()> {
    if database().0 != "mariadb" {
        return Ok(());
    }
    let _alone = ONE_AT_A_TIME.lock().await;
    copy("")
        .scope(async || {
            rows().await?;
            let knows: Option<String> = db::default_connection()?
                .query("select variable_name from information_schema.system_variables where variable_name = 'INNODB_SNAPSHOT_ISOLATION'")
                .scalar()
                .await?;
            if knows.is_none() {
                return Ok(());
            }
            let (begun, made) = tried(10, async |one, tx: &mut Transaction<'_>| {
                tx.query("set session innodb_snapshot_isolation = on").unprepared().await?;
                n(1).await?;
                if one == 1 {
                    beside(async { adds_one(1).await }).await?;
                }

                adds_one(1).await
            })
            .await;
            is_made(made);
            assert_eq!((begun, n(1).await?), (2, 2));

            Ok(())
        })
        .await
}

#[laravel::test]
async fn a_change_is_made_again_for_what_left_nothing_and_for_nothing_else() -> laravel::Result<()> {
    let _alone = ONE_AT_A_TIME.lock().await;
    copy("")
        .scope(async || {
            rows().await?;
            for number in in_the_way() {
                let (begun, made) = tried(20, async |one, _: &mut Transaction<'_>| {
                    adds_one(1).await?;
                    if one < 3 { Err(says(number).await) } else { Ok(()) }
                })
                .await;
                is_made(made);
                assert_eq!(
                    (begun, n(1).await?),
                    (3, 1),
                    "{number}: the third is made, and it alone"
                );
                db::table(TABLE).update(values! { n: 0 }).await?;

                let (begun, made) = tried(20, async |_, _: &mut Transaction<'_>| {
                    adds_one(1).await?;

                    Err(says(number).await)
                })
                .await;
                let error = made.unwrap_err();
                assert_eq!(Unmade::of(&error), Some(Unmade::InTheWay), "{number}: {error}");
                assert_eq!((begun, n(1).await?), (TRIES, 0), "{number}: each time");

                // As a library hands it on that sent the statement.
                let (begun, made) = tried(20, async |one, _: &mut Transaction<'_>| {
                    if one == 1 {
                        return Err(OfALibrary(says(number).await.into()).into());
                    }

                    Ok(())
                })
                .await;
                is_made(made);
                assert_eq!(begun, 2, "{number}: inside another error");
            }
            for (number, word) in over() {
                let (begun, made) = tried(20, async |_, _: &mut Transaction<'_>| {
                    adds_one(1).await?;

                    Err(says(number).await)
                })
                .await;
                let error = made.unwrap_err();
                assert_eq!(Unmade::of(&error), *word, "{number}: {error}");
                assert_eq!((begun, n(1).await?), (1, 0), "{number}: once");
            }
            let (begun, made) = tried(20, async |_, _: &mut Transaction<'_>| laravel::abort!(422)).await;
            assert_eq!((begun, made.unwrap_err().status().as_u16()), (1, 422));
            // Of a change that may have been made, whoever hands that on.
            let (begun, made) = tried(20, async |_, _: &mut Transaction<'_>| {
                Err(OfALibrary(laravel::Error::new(504, NotKnown).into()).into())
            })
            .await;
            assert_eq!((begun, Unmade::of(&made.unwrap_err())), (1, Some(Unmade::NotKnown)));

            // Whoever goes on after a statement that failed is told so by the framework, in words that are no error of the
            // database's.
            if let [number, ..] = in_the_way() {
                let (begun, made) = tried(20, async |_, _: &mut Transaction<'_>| {
                    let _ = says(number).await;

                    adds_one(1).await
                })
                .await;
                let error = made.unwrap_err();
                assert_eq!((begun, Unmade::of(&error)), (1, None), "{error}");
            }

            Ok(())
        })
        .await
}

/// What it went by no longer stands, says the change itself.
#[laravel::test]
async fn a_change_that_asks_to_begin_again_is_made_again() -> laravel::Result<()> {
    let _alone = ONE_AT_A_TIME.lock().await;
    copy("")
        .scope(async || {
            rows().await?;
            let after = Arc::new(AtomicU32::new(0));
            let counts = Arc::clone(&after);
            // Each try has its own, as it was handed over.
            let noted = Vec::new();
            let (begun, made) = tried(20, async move |one, _: &mut Transaction<'_>| {
                let mut noted = noted;
                noted.push(one);
                adds_one(1).await?;
                db::after_commit(move || async move {
                    counts.fetch_add(1, Ordering::SeqCst);

                    Ok(())
                })
                .await?;
                if one < 4 {
                    return Err(BeginAgain.into());
                }
                assert_eq!(noted, [4], "what the tries before had noted is gone");

                Ok(())
            })
            .await;
            is_made(made);
            assert_eq!((begun, n(1).await?), (4, 1));
            assert_eq!(after.load(Ordering::SeqCst), 1, "what follows it follows once");

            let (begun, made) = tried(20, async |_, _: &mut Transaction<'_>| Err(BeginAgain.into())).await;
            let error = made.unwrap_err();
            assert!(error.is::<BeginAgain>(), "{error}");
            assert_eq!((begun, Unmade::of(&error)), (TRIES, Some(Unmade::InTheWay)));

            // Made in another way, a change has one try.
            let once = made_within(5, async |_| Err::<(), _>(BeginAgain.into())).await;
            assert!(once.unwrap_err().is::<BeginAgain>());

            Ok(())
        })
        .await
}

/// Something that a change kept elsewhere would be there twice.
#[laravel::test]
async fn what_followed_a_commit_begins_nothing_again() -> laravel::Result<()> {
    let _alone = ONE_AT_A_TIME.lock().await;
    copy("")
        .scope(async || {
            rows().await?;
            let fails = db::transaction(async |_| {
                db::after_commit(|| async { Err(OfALibrary(BeginAgain.into()).into()) }).await
            });
            let after_a_commit = Arc::new(Mutex::new(Some(fails.await.unwrap_err())));
            assert!(
                after_a_commit
                    .lock()
                    .unwrap()
                    .as_ref()
                    .unwrap()
                    .is::<AfterCommitError>()
            );

            let once = Arc::clone(&after_a_commit);
            let (begun, made) = tried(20, async move |_, _: &mut Transaction<'_>| {
                Err(once.lock().unwrap().take().expect("it is begun once"))
            })
            .await;
            let error = made.unwrap_err();
            assert!(error.is::<AfterCommitError>());
            assert_eq!((begun, Unmade::of(&error)), (1, None));

            // A library that hands it on has it in the framework's box, which has its words and not its type.
            *after_a_commit.lock().unwrap() = Some(OfALibrary(error.context("the stamps").into()).into());
            let (begun, made) = tried(20, async move |_, _: &mut Transaction<'_>| {
                Err(after_a_commit.lock().unwrap().take().expect("it is begun once"))
            })
            .await;
            assert_eq!((begun, Unmade::of(&made.unwrap_err())), (1, None));

            // One of the change's own is made, and what goes wrong after it is reported.
            let (begun, made) = tried(20, async |_, _: &mut Transaction<'_>| {
                db::after_commit(|| async { Err(BeginAgain.into()) }).await?;

                adds_one(1).await
            })
            .await;
            is_made(made);
            assert_eq!((begun, n(1).await?), (1, 1));

            Ok(())
        })
        .await
}

/// All of them together have the time of one.
#[laravel::test]
async fn the_tries_have_one_time_together() -> laravel::Result<()> {
    let _alone = ONE_AT_A_TIME.lock().await;
    copy("")
        .scope(async || {
            rows().await?;
            let began = Instant::now();
            let (begun, made) = tried(2, async |_, _: &mut Transaction<'_>| {
                sleep(700.milliseconds()).await;

                Err(BeginAgain.into())
            })
            .await;
            let took = began.elapsed();
            assert!(made.unwrap_err().is::<BeginAgain>());
            assert_eq!(begun, 2, "there is less than a second left for a third");
            assert!(took < Duration::from_millis(1_950), "{took:?}");

            let began = Instant::now();
            let (begun, made) = tried(3, async |one, _: &mut Transaction<'_>| {
                adds_one(1).await?;
                sleep(if one == 1 { 1_500 } else { 6_000 }.milliseconds()).await;

                Err(BeginAgain.into())
            })
            .await;
            let (took, error) = (began.elapsed(), made.unwrap_err());
            assert_eq!((begun, error.status().as_u16()), (2, 504), "{error}");
            assert_eq!(Unmade::of(&error), Some(Unmade::OutOfTime));
            assert!(error.to_string().contains("3 s"), "what it had in all: {error}");
            assert!((3_000..4_400).contains(&took.as_millis()), "{took:?}");
            assert_eq!(n(1).await?, 0);

            Ok(())
        })
        .await
}

/// The server ends what this side doesn't: so it is told anew what is left, each time.
#[laravel::test]
async fn each_try_tells_the_server_what_is_left() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let _alone = ONE_AT_A_TIME.lock().await;
    copy("")
        .scope(async || {
            let told = Mutex::new(Vec::new());
            let (begun, made) = tried(8, async |one, tx: &mut Transaction<'_>| {
                let limit: Option<i64> = tx
                    .query(match database().0.as_str() {
                        "postgres" => {
                            "select extract(epoch from current_setting('statement_timeout')::interval)::bigint"
                        }
                        _ => "select cast(@@session.innodb_lock_wait_timeout as signed)",
                    })
                    .scalar()
                    .await?;
                told.lock().unwrap().push(limit.expect("a number"));
                if one == 1 {
                    sleep(2_200.milliseconds()).await;

                    return Err(BeginAgain.into());
                }

                Ok(())
            })
            .await;
            is_made(made);
            assert_eq!(begun, 2);
            assert_eq!(*told.lock().unwrap(), [9, 7], "a second more than it has");

            Ok(())
        })
        .await
}

/// One that is let go of between two tries has nothing left and begins none.
#[laravel::test]
async fn whoever_lets_go_of_a_change_ends_its_tries() -> laravel::Result<()> {
    let _alone = ONE_AT_A_TIME.lock().await;
    copy("")
        .scope(async || {
            rows().await?;
            let begun = Arc::new(AtomicU32::new(0));
            let (counts, (says, hears)) = (Arc::clone(&begun), oneshot::channel::<()>());
            let says = Arc::new(Mutex::new(Some(says)));
            let change = spawn(tried_within(20, async move |_: &mut Transaction<'_>| {
                adds_one(1).await?;
                if counts.fetch_add(1, Ordering::SeqCst) == 1 {
                    says.lock().unwrap().take().map(|says| says.send(()));
                    sleep(20.seconds()).await;
                }

                Err::<(), _>(BeginAgain.into())
            }));
            hears.await.expect("the second is begun");
            change.abort();
            // Nothing holds the row, and nothing was kept.
            tokio::time::timeout(Duration::from_secs(5), adds_one(1))
                .await
                .expect("the row is free")?;
            assert_eq!((n(1).await?, begun.load(Ordering::SeqCst)), (1, 2));

            Ok(())
        })
        .await
}

/// SQLite lets one change write at a time. Whoever waits for that has begun nothing, so it goes on waiting for as long as it
/// has, however short its connection waits.
#[laravel::test]
async fn a_change_waits_for_sqlites_writer_until_its_time_is_over() -> laravel::Result<()> {
    if on_a_server() {
        return Ok(());
    }
    let _alone = ONE_AT_A_TIME.lock().await;
    copy("&busy_timeout=300")
        .scope(async || {
            rows().await?;
            for (seconds, is_waited_for) in [(8, true), (2, false)] {
                let writer = db::begin().await?;
                let ends = spawn(async move {
                    sleep(3.seconds()).await;

                    writer.commit().await
                });
                let once = made_within(8, async |_| Ok(())).await.unwrap_err();
                assert_eq!(Unmade::of(&once), Some(Unmade::WaitedInVain), "{once}");

                let began = Instant::now();
                let (begun, made) = tried(seconds, async |_, _: &mut Transaction<'_>| adds_one(1).await).await;
                let took = began.elapsed();
                if is_waited_for {
                    is_made(made);
                    assert_eq!((begun, n(1).await?), (1, 1), "it is begun once the other is through");
                    assert!(took > Duration::from_millis(1_500), "{took:?}");
                } else {
                    let error = made.unwrap_err();
                    let word = Unmade::of(&error);
                    assert!(
                        matches!(word, Some(Unmade::WaitedInVain | Unmade::OutOfTime)),
                        "{error}"
                    );
                    assert_eq!((begun, n(1).await?), (0, 1), "it isn't begun");
                    assert!(took < Duration::from_millis(2_500), "{took:?}");
                }
                ends.await??;
            }

            Ok(())
        })
        .await
}

/// What SQLite says at once and not after a wait: that another change overtook what this one had read, and that a
/// connection which shares its cache has the table.
#[laravel::test]
async fn what_sqlite_refuses_at_once_is_tried_again() -> laravel::Result<()> {
    if on_a_server() {
        return Ok(());
    }
    let _alone = ONE_AT_A_TIME.lock().await;
    let of_a_change = async |refused: Arc<Mutex<Option<laravel::Error>>>, code: &str| {
        let said = refused.lock().unwrap().as_ref().and_then(|error| {
            let server = error.downcast_ref::<db::DatabaseError>()?.as_server_error()?;

            server.code.clone()
        });
        assert_eq!(said.as_deref(), Some(code));
        let (begun, made) = tried(20, async move |_, _: &mut Transaction<'_>| {
            refused.lock().unwrap().take().map_or(Ok(()), Err)
        })
        .await;
        is_made(made);
        assert_eq!(begun, 2, "{code}");
    };
    copy("")
        .scope(async || {
            rows().await?;
            let refused = Arc::new(Mutex::new(None));
            let _ = db::transaction(async |tx| {
                tx.query("rollback").unprepared().await?;
                tx.query("begin deferred").unprepared().await?;
                n(1).await?;
                beside(adds_one(1)).await?;
                *refused.lock().unwrap() = adds_one(1).await.err();

                Ok::<_, laravel::Error>(())
            })
            .await;
            of_a_change(refused, "517").await;

            Ok::<_, laravel::Error>(())
        })
        .await?;
    copy("&cache=shared")
        .scope(async || {
            rows().await?;
            let refused = Arc::new(Mutex::new(None));
            let reads = Arc::clone(&refused);
            db::transaction(async |_| {
                adds_one(1).await?;

                beside(async move {
                    *reads.lock().unwrap() = n(1).await.err();

                    Ok(())
                })
                .await
            })
            .await?;
            of_a_change(refused, "262").await;

            Ok(())
        })
        .await
}

/// Without a journal of its own for reading, SQLite can't keep a change while somebody reads, and says so as it is asked
/// to: nothing is kept then, and the database has said it.
#[laravel::test]
async fn a_change_that_sqlite_did_not_keep_is_told_as_one_that_was_not_made() -> laravel::Result<()> {
    if on_a_server() {
        return Ok(());
    }
    let _alone = ONE_AT_A_TIME.lock().await;
    copy("&journal_mode=delete&busy_timeout=300")
        .scope(async || {
            rows().await?;
            let mut reader = db::begin().await?;
            reader.query("rollback").unprepared().await?;
            reader.query("begin deferred").unprepared().await?;
            reader
                .query(AssertSqlSafe(format!("select n from {TABLE}")))
                .select()
                .await?;

            let (begun, made) = tried(8, async |_, _: &mut Transaction<'_>| adds_one(1).await).await;
            let error = made.unwrap_err();
            assert_eq!(Unmade::of(&error), Some(Unmade::WaitedInVain), "{error}");
            assert_eq!(begun, 1, "it had begun");
            reader.rollback().await?;
            assert_eq!(n(1).await?, 0);

            Ok(())
        })
        .await
}

#[laravel::test]
async fn it_is_made_in_no_other_transaction() -> laravel::Result<()> {
    let _alone = ONE_AT_A_TIME.lock().await;
    copy("")
        .scope(async || {
            let inside =
                db::transaction(async |_| tried_within(5, async |_: &mut Transaction<'_>| Ok(())).await.map(drop));
            let error = inside.await.unwrap_err();
            assert!(error.to_string().contains("inside another transaction"), "{error}");

            Ok(())
        })
        .await
}
