//! What a change holds is free once the change is given up, whoever gave it up: the admin at its limit, or
//! something in it with a limit of its own. A statement that nobody waits for any more goes on at a database
//! server and holds what its transaction holds, so this is told on the servers, with connections of the
//! test's own and no transaction round it. On SQLite, which has no server, there is nothing to end.

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::*;
use laravel::db::{self, AssertSqlSafe, col, values};
use laravel::prelude::*;
use laravel::task::{TimedOut, sleep, spawn, timeout};
use laravel::testing::MakesHttpRequests;
use otwdesign_admin::{RegistersAdmin, change_within, look_in_turn, transaction_within};
use tokio::sync::oneshot;

const TABLE: &str = "rows_of_change_within";
/// How often a statement is given up, in the test of that.
const ROUNDS: i64 = 6;
/// How long a row that nobody holds takes to be written, however busy the machine is.
const AT_ONCE: Duration = Duration::from_secs(2);
/// What a change below has, in seconds, and by when its row is free where it is given up at a statement: that has a
/// second more at the server, which nothing here ends, and MySQL looks at who waits once in a second.
const HAS: u16 = 2;
const IN_TIME: Duration = Duration::from_millis(5_500);

/// The tests write to one table.
static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn row(id: i64) -> db::Builder {
    db::table(TABLE).filter(col("id").eq(id))
}

async fn adds_one(id: i64) -> laravel::Result<()> {
    row(id).update(values! { n: db::raw!("n + 1") }).await?;

    Ok(())
}

async fn n(id: i64) -> laravel::Result<i64> {
    Ok(row(id).value("n").await?.expect("the row"))
}

async fn rows() -> laravel::Result<()> {
    db::default_connection()?
        .query(AssertSqlSafe(format!("drop table if exists {TABLE}")))
        .unprepared()
        .await?;
    db::default_connection()?
        .query(AssertSqlSafe(format!(
            "create table {TABLE} (id bigint primary key, n bigint not null)"
        )))
        .unprepared()
        .await?;
    db::table(TABLE)
        .insert([values! { id: 1, n: 0 }, values! { id: 2, n: 0 }])
        .await?;

    Ok(())
}

#[laravel::test]
async fn what_a_change_held_is_free_whoever_gave_it_up() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let _alone = ONE_AT_A_TIME.lock().await;
    copy()
        .scope(async || {
            rows().await?;
            // Something else has the first row, and keeps it.
            let (has_it, had) = oneshot::channel();
            let (let_go, waits) = oneshot::channel::<()>();
            let holder = spawn(async move {
                db::transaction(async |_| {
                    row(1).lock_for_update().value::<i64>("n").await?;
                    let _ = has_it.send(());
                    let _ = waits.await;

                    Ok::<_, laravel::Error>(())
                })
                .await
            });
            had.await.expect("the first row is held");

            let (mut given_up, limit) = (Vec::new(), Duration::from_millis(300));
            given_up.push((
                "at the limit of the change",
                change_within(1, async {
                    adds_one(2).await?;
                    adds_one(1).await
                })
                .await,
            ));
            let of_the_task = 2;
            given_up.push((
                "at the limit of the change, in the task that makes it",
                transaction_within(1, async |tx| {
                    tx.query(AssertSqlSafe(format!(
                        "update {TABLE} set n = n + 1 where id = {of_the_task}"
                    )))
                    .unprepared()
                    .await?;
                    adds_one(1).await
                })
                .await,
            ));
            let free = async |what: &str| {
                let soon = if what == "a refusal" { AT_ONCE } else { IN_TIME };
                assert!(
                    timeout(soon, adds_one(2)).await.is_ok(),
                    "the row is held still: {what}"
                );
                assert_eq!(n(2).await?, 1, "nothing of the change was kept: {what}");
                row(2).update(values! { n: 0 }).await?;

                Ok::<_, laravel::Error>(())
            };
            free("the limit").await?;
            given_up.push((
                "at a limit of its own, which it hands on",
                change_within(HAS, async move {
                    adds_one(2).await?;
                    timeout(limit, adds_one(1)).await?
                })
                .await,
            ));
            free("a limit in it").await?;
            given_up.push((
                "at a limit of its own, which it keeps to itself",
                change_within(HAS, async move {
                    adds_one(2).await?;
                    let _ = timeout(limit, adds_one(1)).await;

                    Ok(())
                })
                .await,
            ));
            free("a limit in it that nobody hears of").await?;
            given_up.push((
                "at a limit of its own, over which it panics",
                change_within(HAS, async move {
                    adds_one(2).await?;
                    timeout(limit, adds_one(1)).await.expect("the row in time")
                })
                .await,
            ));
            free("a limit in it that ends in a panic").await?;
            for (what, answer) in given_up {
                let error = answer.expect_err(what);
                assert_eq!(error.is::<TimedOut>(), what.contains("hands on"), "{what}: {error}");
                assert_eq!(took_too_long(&error), what.contains("of the change"), "{what}: {error}");
            }

            // One that fails in words of its own is undone and nothing more: its connection is the pool's again.
            let refused = change_within(HAS, async {
                adds_one(2).await?;

                Err::<(), _>(laravel::Error::msg("no"))
            });
            assert_eq!(refused.await.unwrap_err().to_string(), "no");
            free("a refusal").await?;
            assert_eq!(
                change_within(5, async {
                    adds_one(2).await?;

                    n(2).await
                })
                .await?,
                1
            );
            assert_eq!(transaction_within(5, async |_| Ok(7)).await?, 7);

            let _ = let_go.send(());
            holder.await??;
            sleep(1.seconds()).await;
            assert_eq!(n(1).await?, 0, "a change that was given up isn't made later");
            db::default_connection()?
                .query(AssertSqlSafe(format!("drop table {TABLE}")))
                .unprepared()
                .await?;

            Ok(())
        })
        .await
}

/// What a change costs a server for the time it has, beside what it does itself and BEGIN and COMMIT: on PostgreSQL
/// the time and the end of it, and on MySQL and MariaDB which session it is and what that had as well, before it and
/// after it. In a test of the admin's, or of an application's, it costs nothing, since a change is a part of the
/// test's own transaction there.
#[laravel::test]
async fn telling_the_server_costs_a_fixed_number_of_statements() -> laravel::Result<()> {
    let expected = match database().0.as_str() {
        "sqlite" => 0,
        "postgres" => 2,
        _ => 4,
    };
    let _alone = ONE_AT_A_TIME.lock().await;
    copy()
        .scope(async || {
            rows().await?;
            let ran: Arc<Mutex<Vec<String>>> = Arc::default();
            let seen = Arc::clone(&ran);
            db::listen(move |query| seen.lock().unwrap().push(query.sql.clone()));
            for round in 0..2 {
                ran.lock().unwrap().clear();
                transaction_within(5, async |_| adds_one(1).await).await?;
                let ran = ran.lock().unwrap();
                assert_eq!(ran.len(), 3 + expected, "round {round}: {ran:#?}");
            }

            Ok(())
        })
        .await
}

/// Whether whoever asked is told that the change took too long and that nothing was changed.
fn took_too_long(error: &laravel::Error) -> bool {
    error.status().as_u16() == 504 && error.to_string().starts_with("nothing was changed: ")
}

/// Inside another transaction, or another change, it would wait for what that one holds, and its limit would end that
/// one's connection.
#[laravel::test]
async fn a_change_with_a_time_of_its_own_is_made_in_no_other() -> laravel::Result<()> {
    bare()
        .create()
        .scope(async || {
            let refused = |which: &str, answer: laravel::Result<()>| {
                let said = answer.unwrap_err().to_string();
                assert!(
                    said.contains("inside another transaction, another change or a look"),
                    "{which}: {said}"
                );
            };
            refused(
                "of a task of its own",
                db::transaction(async |_| change_within(5, async { Ok(()) }).await).await,
            );
            refused(
                "in this task",
                db::transaction(async |_| transaction_within(5, async |_| Ok(())).await).await,
            );
            refused(
                "in another change",
                change_within(5, change_within(5, async { Ok(()) })).await,
            );
            // After it there is nothing in the way.
            change_within(5, async { Ok(()) }).await?;

            Ok(())
        })
        .await
}

/// A look on a server is taken back whatever is done in it, and on SQLite it isn't. So that nobody writes a change into one
/// where they develop, and finds out where they deploy, none is made in it on either.
#[laravel::test]
async fn a_change_with_a_time_of_its_own_is_made_in_no_look() -> laravel::Result<()> {
    let app = bare()
        .with_services(|app| {
            app.admin().routes(|route| {
                route.get("/looks/up", async |request: Request| {
                    look_in_turn(&request, async {
                        let said = [
                            change_within(5, async { Ok(()) }).await,
                            transaction_within(5, async |_| Ok(())).await,
                        ];

                        Ok(said.map(|said| said.unwrap_err().to_string()).join("\n"))
                    })
                    .await
                });
            });
        })
        .create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let answer = app.get("/admin/looks/up").with_cookies_from(&session).await;
        answer.assert_ok();
        assert_eq!(
            answer.text().matches("another change or a look").count(),
            2,
            "{}",
            answer.text()
        );

        Ok(())
    })
    .await
}

/// A test of an application's is one transaction, and each change in it is a part of that. One that ends, made or not,
/// leaves no limit of its own on what goes on around it.
#[laravel::test(app = create)]
async fn a_change_inside_a_test_leaves_that_no_limit(_app: Application) -> laravel::Result<()> {
    let _alone = ONE_AT_A_TIME.lock().await;
    account("Ada", true).await?;
    let refused = change_within(1, async { Err::<(), _>(laravel::Error::msg("refused")) }).await;
    assert_eq!(refused.unwrap_err().to_string(), "refused");
    change_within(1, async { Ok(()) }).await?;
    // The server's own limit is a second later than the change's.
    sleep(3.seconds()).await;
    assert_eq!(db::table("accounts").count().await?, 1);

    Ok(())
}

/// What blocks its thread can't be given up: no limit is looked at while it does, and on a small server that
/// thread is the only one. What it holds at the database is free all the same, for another copy of the
/// application, and the change isn't made when the thread is back.
#[test]
fn what_blocks_its_thread_holds_no_row_for_long() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let _alone = ONE_AT_A_TIME.blocking_lock();
    runs(1)?.block_on(async {
        copy()
            .scope(async || {
                rows().await?;
                // Held by one that has a second, and blocks for eight.
                let (has_it, had) = std::sync::mpsc::channel();
                let other = std::thread::spawn(move || {
                    had.recv().expect("the row is held");
                    let from = std::time::Instant::now();
                    runs(1)?.block_on(async {
                        copy()
                            .scope(async || row(2).update(values! { n: 10 }).await.map(|_| from.elapsed()))
                            .await
                    })
                });
                let answer = change_within(1, async move {
                    adds_one(2).await?;
                    has_it.send(()).expect("the other copy waits");
                    std::thread::sleep(Duration::from_secs(8));

                    Ok(())
                })
                .await
                .expect_err("the change is not made");
                let waited = other.join().expect("the other copy")?;
                assert!(waited < Duration::from_secs(5), "the row was held for {waited:?}");
                assert!(took_too_long(&answer), "it says why: {answer}");
                assert_eq!(n(2).await?, 10);

                drops().await
            })
            .await
    })
}

/// On SQLite the only writer there is waits meanwhile, and the change isn't made when the thread is back, however
/// well its work went.
#[laravel::test]
async fn what_comes_back_too_late_is_not_made() -> laravel::Result<()> {
    let _alone = ONE_AT_A_TIME.lock().await;
    copy()
        .scope(async || {
            rows().await?;
            for blocks in [Duration::from_millis(1_500), Duration::ZERO] {
                let made = change_within(1, async move {
                    adds_one(2).await?;
                    std::thread::sleep(blocks);

                    Ok(())
                })
                .await;
                assert_eq!(made.is_ok(), blocks.is_zero());
                assert_eq!(made.is_err_and(|error| took_too_long(&error)), !blocks.is_zero());
                assert_eq!(n(2).await?, i64::from(blocks.is_zero()));
            }

            drops().await
        })
        .await
}

/// A runtime of its own, as another copy of the application has one.
fn runs(threads: usize) -> laravel::Result<tokio::runtime::Runtime> {
    Ok(tokio::runtime::Builder::new_multi_thread()
        .worker_threads(threads)
        .enable_all()
        .build()?)
}

/// It has as few connections as can be: one for the change and one that waits for what it holds. It is as one that is
/// served: in the environment `testing` a change is a part of a test's transaction, and the server is told nothing.
fn copy() -> Application {
    let (connection, url) = database();

    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_env("APP_ENV", "staging")
        .with_env("DB_CONNECTION", &connection)
        .with_env("DATABASE_URL", &url)
        .with_env("DB_MAX_CONNECTIONS", "2")
        .create()
}

async fn drops() -> laravel::Result<()> {
    db::default_connection()?
        .query(AssertSqlSafe(format!("drop table {TABLE}")))
        .unprepared()
        .await
        .map(drop)
}

/// PostgreSQL ends a statement by itself where nobody is at the other end any more, but not before version 14 and not
/// on every system. With this it is one of those, whichever it is.
async fn looks_at_nobody() -> laravel::Result<()> {
    if database().0 == "postgres" {
        let _: Option<String> = db::default_connection()?
            .query(
                "select set_config('client_connection_check_interval', '0', true) \
                 where current_setting('server_version_num')::int >= 140000",
            )
            .scalar()
            .await?;
    }

    Ok(())
}

/// Given up in the middle of a statement, over and over: what it held is free each time, and every connection the
/// pool has afterwards is one that works.
#[test]
fn a_statement_given_up_is_ended_each_time() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let _alone = ONE_AT_A_TIME.blocking_lock();
    runs(3)?.block_on(async {
        copy()
            .scope(async || {
                rows().await?;
                let (has_it, had) = oneshot::channel();
                let (let_go, waits) = oneshot::channel::<()>();
                let holder = spawn(async move {
                    db::transaction(async |_| {
                        row(1).lock_for_update().value::<i64>("n").await?;
                        let _ = has_it.send(());
                        let _ = waits.await;

                        Ok::<_, laravel::Error>(())
                    })
                    .await
                });
                had.await.expect("the first row is held");
                for round in 0..ROUNDS {
                    let given_up = change_within(HAS, async {
                        looks_at_nobody().await?;
                        adds_one(2).await?;
                        timeout(Duration::from_millis(20), adds_one(1)).await?
                    });
                    assert!(given_up.await.is_err());
                    assert!(
                        timeout(IN_TIME, adds_one(2)).await.is_ok(),
                        "held still in round {round}"
                    );
                }
                let _ = let_go.send(());
                holder.await??;
                assert_eq!(n(2).await?, ROUNDS);
                for _ in 0..20 {
                    adds_one(2).await?;
                }

                drops().await
            })
            .await
    })
}

/// Something MySQL is at for about `seconds`, without an end before it. A `sleep` of its own looks every few seconds whether
/// anybody is there still, which nothing else it computes does.
async fn computes_for(seconds: u32) -> laravel::Result<String> {
    let rounds = |many: u64| format!("benchmark({many}, sha2(uuid(), 512))");
    let some: u64 = 500_000;
    let begun = std::time::Instant::now();
    db::default_connection()?
        .query(AssertSqlSafe(format!("select {}", rounds(some))))
        .unprepared()
        .await?;
    let many = u128::from(some) * Duration::from_secs(seconds.into()).as_micros() / begun.elapsed().as_micros();

    Ok(rounds(u64::try_from(many)?))
}

/// A statement that computes for long is ended at the server's limit, whether it reads or writes. MySQL has none for one
/// that writes: that goes on until it is through, and what its change holds is free then and not before.
#[laravel::test]
async fn a_statement_that_computes_is_ended_where_the_server_can() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let _alone = ONE_AT_A_TIME.lock().await;
    copy()
        .scope(async || {
            rows().await?;
            let server = database().0;
            let takes_long = match server.as_str() {
                "postgres" => "length(pg_sleep(9)::text)".to_owned(),
                "mysql" => computes_for(12).await?,
                _ => "sleep(9)".to_owned(),
            };
            for (writes, words) in [
                (false, format!("select {takes_long} from {TABLE} where id = 1")),
                (true, format!("update {TABLE} set n = {takes_long} where id = 1")),
            ] {
                let begun = std::time::Instant::now();
                let given_up = change_within(HAS, async move {
                    looks_at_nobody().await?;
                    adds_one(2).await?;

                    db::default_connection()?
                        .query(AssertSqlSafe(words))
                        .use_write_connection()
                        .unprepared()
                        .await
                        .map(drop)
                });
                assert!(given_up.await.is_err());
                let is_free = timeout(IN_TIME, row(2).lock_for_update().value::<i64>("n"))
                    .await
                    .is_ok();
                assert_eq!(is_free, server != "mysql" || !writes, "one that writes: {writes}");
                timeout(Duration::from_secs(25), row(2).lock_for_update().value::<i64>("n")).await??;
                eprintln!("{server}: one that writes: {writes}, free after {:?}", begun.elapsed());
                assert_eq!((n(1).await?, n(2).await?), (0, 0));
            }

            drops().await
        })
        .await
}

/// What the server holds this connection to, in words.
async fn held_to() -> laravel::Result<String> {
    let asked = if database().0 == "postgres" {
        "select concat_ws(' ', current_setting('idle_in_transaction_session_timeout'), current_setting('statement_timeout'))"
    } else {
        "select concat_ws(' ', @@innodb_lock_wait_timeout, @@lock_wait_timeout, @@wait_timeout)"
    };

    Ok(db::default_connection()?
        .query(asked)
        .use_write_connection()
        .select_one_as::<(String,)>()
        .await?
        .expect("a row")
        .0)
}

/// A caller that waits no longer, as a handler does whose client has left, lets go of the change where it is: in a
/// statement that waits, or between two. It is undone, and its connection goes back as it was, or not at all.
#[test]
fn a_change_its_caller_lets_go_of_is_undone_like_any_other() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let _alone = ONE_AT_A_TIME.blocking_lock();
    runs(3)?.block_on(async {
        copy()
            .scope(async || {
                rows().await?;
                let before = held_to().await?;
                let (has_it, had) = oneshot::channel();
                let (let_go, waits) = oneshot::channel::<()>();
                let holder = spawn(async move {
                    db::transaction(async |_| {
                        row(1).lock_for_update().value::<i64>("n").await?;
                        let _ = has_it.send(());
                        let _ = waits.await;

                        Ok::<_, laravel::Error>(())
                    })
                    .await
                });
                had.await.expect("the first row is held");
                for in_a_statement in [true, false, true, false] {
                    let change = transaction_within(HAS, async |_| {
                        adds_one(2).await?;
                        if in_a_statement {
                            adds_one(1).await
                        } else {
                            sleep(10.seconds()).await;

                            Ok(())
                        }
                    });
                    assert!(timeout(Duration::from_millis(100), change).await.is_err());
                    let soon = if in_a_statement { IN_TIME } else { AT_ONCE };
                    assert!(
                        timeout(soon, adds_one(2)).await.is_ok(),
                        "held still, let go of in a statement: {in_a_statement}"
                    );
                    assert_eq!(held_to().await?, before, "let go of in a statement: {in_a_statement}");
                }
                // A handler whose client has left is dropped whole, with all of the application that is around it.
                let theirs = copy();
                let request = theirs.scope(async || {
                    transaction_within(HAS, async |_| {
                        adds_one(2).await?;
                        adds_one(1).await
                    })
                    .await
                });
                let answered = tokio::time::timeout(Duration::from_millis(500), request).await;
                assert!(answered.is_err());
                assert!(
                    timeout(IN_TIME, adds_one(2)).await.is_ok(),
                    "held still by one that was dropped whole"
                );
                assert_eq!(theirs.scope(held_to).await?, before);

                let _ = let_go.send(());
                holder.await??;
                assert_eq!((n(1).await?, n(2).await?), (0, 5));

                drops().await
            })
            .await
    })
}
