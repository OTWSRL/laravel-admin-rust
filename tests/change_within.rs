//! What a change holds is free once the change is given up, whoever gave it up: the admin at its limit, or
//! something in it with a limit of its own. A statement that nobody waits for any more goes on at a database
//! server and holds what its transaction holds, so this is told on the servers, with connections of the
//! test's own and no transaction round it. On SQLite, which has no server, there is nothing to end.

mod common;

use std::time::Duration;

use common::*;
use laravel::db::{self, AssertSqlSafe, col, values};
use laravel::prelude::*;
use laravel::task::{TimedOut, sleep, spawn, timeout};
use otwdesign_admin::{change_within, transaction_within};
use tokio::sync::oneshot;

const TABLE: &str = "rows_of_change_within";
/// How long a row that nobody holds takes to be written, however busy the machine is.
const AT_ONCE: Duration = Duration::from_secs(4);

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
    let (connection, url) = database();
    let app = Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_env("DB_CONNECTION", &connection)
        .with_env("DATABASE_URL", &url) // As few as can be: one for the change and one that waits for what it holds.
        .with_env("DATABASE_URL", &url)
        .with_env("DB_MAX_CONNECTIONS", "2")
        .create();
    app.scope(async || {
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
            assert!(
                timeout(AT_ONCE, adds_one(2)).await.is_ok(),
                "the row is held still: {what}"
            );
            assert_eq!(n(2).await?, 1, "nothing of the change was kept: {what}");
            row(2).update(values! { n: 0 }).await?;

            Ok::<_, laravel::Error>(())
        };
        free("the limit").await?;
        given_up.push((
            "at a limit of its own, which it hands on",
            change_within(20, async move {
                adds_one(2).await?;
                timeout(limit, adds_one(1)).await?
            })
            .await,
        ));
        free("a limit in it").await?;
        given_up.push((
            "at a limit of its own, which it keeps to itself",
            change_within(20, async move {
                adds_one(2).await?;
                let _ = timeout(limit, adds_one(1)).await;

                Ok(())
            })
            .await,
        ));
        free("a limit in it that nobody hears of").await?;
        given_up.push((
            "at a limit of its own, over which it panics",
            change_within(20, async move {
                adds_one(2).await?;
                timeout(limit, adds_one(1)).await.expect("the row in time")
            })
            .await,
        ));
        free("a limit in it that ends in a panic").await?;
        for (what, answer) in given_up {
            let error = answer.expect_err(what);
            assert_eq!(
                error.is::<TimedOut>(),
                what.contains("of the change") || what.contains("hands on"),
                "{what}: {error}"
            );
        }

        // One that fails in words of its own is undone and nothing more: its connection is the pool's again.
        let refused = change_within(20, async {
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
        // And inside another transaction it would wait for what that one holds.
        let inside = db::transaction(async |_| change_within(5, async { Ok(()) }).await).await;
        assert!(inside.unwrap_err().to_string().contains("inside another transaction"));
        let inside = db::transaction(async |_| transaction_within(5, async |_| Ok(())).await).await;
        assert!(inside.unwrap_err().to_string().contains("inside another transaction"));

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

/// What blocks its thread can't be given up: no limit is looked at while it does. What it holds at the server is
/// free all the same, and the change isn't made when the thread is back.
#[test]
fn what_blocks_its_thread_holds_no_row_for_long() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    // As a server runs, on more threads than one.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(3)
        .enable_all()
        .build()?;
    let (connection, url) = database();
    runtime.block_on(async {
        let _alone = ONE_AT_A_TIME.lock().await;
        let app = Application::configure()
            .for_testing(env!("CARGO_MANIFEST_DIR"))
            .with_env("DB_CONNECTION", &connection)
            .with_env("DATABASE_URL", &url)
            .with_env("DB_MAX_CONNECTIONS", "2")
            .create();
        app.scope(async || {
            rows().await?;
            let (has_it, had) = oneshot::channel();
            let blocks = spawn(async move {
                change_within(1, async move {
                    adds_one(2).await?;
                    let _ = has_it.send(());
                    std::thread::sleep(Duration::from_secs(8));

                    Ok(())
                })
                .await
            });
            had.await.expect("the row is held");
            let waited = std::time::Instant::now();
            row(2).update(values! { n: 10 }).await?;
            let waited = waited.elapsed();
            assert!(waited < Duration::from_secs(5), "the row was held for {waited:?}");
            let answer = blocks.await?.expect_err("the change is not made");
            assert_eq!(answer.status().as_u16(), 504, "and says why: {answer}");
            assert_eq!(n(2).await?, 10);
            // Given up in the middle of a statement, over and over: ended each time, whichever thread is first.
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
            for round in 0..40 {
                let given_up = change_within(20, async {
                    adds_one(2).await?;
                    timeout(Duration::from_millis(20), adds_one(1)).await?
                });
                assert!(given_up.await.is_err());
                assert!(
                    timeout(AT_ONCE, adds_one(2)).await.is_ok(),
                    "held still in round {round}"
                );
            }
            let _ = let_go.send(());
            holder.await??;
            assert_eq!(n(2).await?, 50);
            // Every connection the pool has now is one that works.
            for _ in 0..20 {
                adds_one(2).await?;
            }
            db::default_connection()?
                .query(AssertSqlSafe(format!("drop table {TABLE}")))
                .unprepared()
                .await?;

            Ok(())
        })
        .await
    })
}
