//! What an application does once a change is kept, in a listener that waits for the commit, goes on for as long as it
//! likes, on a connection of its own. The changes that a package makes with a time of their own are let in by the same
//! count as the admin's: however many of them have such a listener behind them, a page has a connection.

mod common;
#[path = "common/post.rs"]
mod post;

use std::time::{Duration, Instant};

use common::*;
use futures_util::future::{join, join_all};
use laravel::db::{self, AssertSqlSafe};
use laravel::event::{Event, listener};
use laravel::model::{Updated, update};
use laravel::queue::{Queueable, job};
use laravel::task::sleep;
use laravel::testing::prelude::*;
use laravel::time::ToSpan;
use otwdesign_admin::{change_within, transaction_within};
use post::{Post, ask, with_post};

/// How long the listener keeps its connection, in seconds: longer than a change waits for its turn.
const SLOW: u8 = 7;
/// The same for one that a test doesn't see the end of.
const HANGS: u8 = 90;
/// What a change has, in seconds.
const HAS: u16 = 3;

async fn has_a_connection(seconds: u8) -> laravel::Result<()> {
    let waits = if database().0 == "postgres" {
        "pg_sleep"
    } else {
        "sleep"
    };
    let asked = db::default_connection()?.query(AssertSqlSafe(format!("select {waits}({seconds})")));

    asked.unprepared().await.map(drop)
}

async fn is_marked(id: i64) -> laravel::Result<()> {
    let theirs = db::table("accounts").filter(db::col("id").eq(id));

    theirs.update(db::values! { staff: true }).await.map(drop)
}

/// A job that makes a change.
#[derive(Queueable)]
struct Marks {
    id: i64,
}

#[job]
impl Marks {
    async fn handle(self) -> laravel::Result<()> {
        change_within(HAS, is_marked(self.id)).await
    }
}

/// By the address that somebody was given: a report that takes its time, or a change that a package makes once it hears of
/// this one, as many ways as there are to make it.
async fn follows(event: Event<Updated<Account>>) -> laravel::Result<()> {
    let id = event.model.id;
    let marks = move || is_marked(id);
    match event.model.email.split('@').next().unwrap_or_default() {
        "slow" => has_a_connection(SLOW).await,
        "hangs" => has_a_connection(HANGS).await,
        "followed" => change_within(HAS, marks()).await,
        "followed-in-its-task" => transaction_within(HAS, async |_| marks().await).await,
        // As with every job where `QUEUE_CONNECTION` is `sync`.
        "followed-by-a-job" => Marks { id }.dispatch_sync().await,
        // A listener that hears of the second change makes a third.
        "followed-twice" => {
            change_within(HAS, async move {
                let mut account = Account::query()
                    .filter(Account::id.eq(id))
                    .first()
                    .await?
                    .expect("the account");

                update!(account {
                    email: format!("followed@{id}.test")
                })
                .await
            })
            .await
        }
        _ => Ok(()),
    }
}

/// The way out that the README names, as it has it: a worker does this, in a process with connections of its own.
#[listener(queued)]
async fn tells_the_directory(event: Event<Updated<Account>>) -> laravel::Result<()> {
    if event.model.email.starts_with("queued@") {
        has_a_connection(HANGS).await?;
    }

    Ok(())
}

/// The application as it is served, with `connections` in its pool.
async fn served(name: &str, connections: u32, post: &Post) -> laravel::Result<Application> {
    on_a_database_of_its_own(name).await?;
    let (connection, url) = database();
    let (server, _) = url.rsplit_once('/').expect("the address names a database");
    let app = with_post(Application::configure(), post)
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_env("APP_ENV", "staging")
        .with_env("DB_CONNECTION", &connection)
        .with_env("DATABASE_URL", format!("{server}/{name}"))
        .with_env("DB_MAX_CONNECTIONS", connections.to_string())
        .with_env("QUEUE_CONNECTION", "database")
        .with_migrations(migrations())
        .with_auth(|auth, _| {
            auth.session::<laravel::model::Users<Account>>();
        })
        .with_providers(|providers| {
            providers.add(otwdesign_admin::service_provider::<Account>());
        })
        .with_events(|events, _| {
            events.listen(follows);
            events.listen(tells_the_directory);
        })
        .create();
    app.scope(async || {
        app.command("migrate --force").await.assert_exit_code(0);

        Ok::<_, laravel::Error>(())
    })
    .await?;

    Ok(app)
}

/// Gives the account `name` the address `mailbox@name.test`, in a change of a package's.
async fn moves(name: String, mailbox: &'static str) -> laravel::Result<()> {
    change_within(HAS, async move {
        let mut account = named(&name).await?;
        let email = format!("{mailbox}@{name}.test");

        update!(account { email: email }).await
    })
    .await
}

/// A dozen changes at once, each followed by a report that has its connection for longer than all of them may take. A
/// page is answered beside them. Whoever's change isn't let in is told so, and it is so.
#[laravel::test]
async fn what_follows_the_changes_of_packages_leaves_a_page_its_connection() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    for (connections, let_in) in [(10, 6), (4, 1)] {
        let app = served("admin_after_a_change", connections, &Post::default()).await?;
        app.scope(async || {
            for nth in 0..12 {
                account_as(&format!("P{nth}"), "editor").await?;
            }
            let changes = join_all((0..12).map(|nth| async move {
                let began = Instant::now();

                (nth, moves(format!("P{nth}"), "slow").await, began.elapsed())
            }));
            let pages = async {
                let mut slowest = Duration::ZERO;
                for _ in 0..12 {
                    sleep(500.milliseconds()).await;
                    let began = Instant::now();
                    db::table("accounts").count().await?;
                    slowest = slowest.max(began.elapsed());
                }

                Ok::<_, laravel::Error>(slowest)
            };
            let (changes, slowest) = join(changes, pages).await;
            let slowest = slowest?;
            assert!(
                slowest < Duration::from_secs(1),
                "a page waited {slowest:?} for a connection of {connections}"
            );
            let mut made = 0;
            for (nth, told, took) in changes {
                let is_made = named(&format!("P{nth}")).await?.email.starts_with("slow@");
                assert_eq!(told.is_ok(), is_made, "P{nth} was told {told:?}");
                made += usize::from(is_made);
                if let Err(refused) = told {
                    assert_eq!(refused.status(), 504, "{refused:?}");
                    assert!(refused.to_string().contains("nothing was changed"), "{refused:?}");
                    assert!(took < Duration::from_secs(u64::from(HAS) + 1), "told after {took:?}");
                }
            }
            assert_eq!(made, let_in, "with {connections} connections");

            Ok::<_, laravel::Error>(())
        })
        .await?;
    }

    Ok(())
}

/// A package that hears of a change makes one of its own. The first is through once the second is, and the second would
/// wait for the first: so it is let in with that one, and so is a third that follows the second.
#[laravel::test]
async fn a_change_that_follows_another_is_let_in_with_it() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    // One change is let in at a time, with the only connection, or with one of three.
    for connections in [1, 3] {
        let app = served("admin_after_another", connections, &Post::default()).await?;
        app.scope(async || {
            for mailbox in [
                "followed",
                "followed-in-its-task",
                "followed-by-a-job",
                "followed-twice",
            ] {
                let name = format!("{mailbox}-{connections}");
                account_as(&name, "editor").await?;
                let began = Instant::now();
                moves(name.clone(), mailbox).await?;
                let took = began.elapsed();
                assert!(named(&name).await?.staff, "{mailbox}: what follows it wasn't made");
                assert!(took < Duration::from_secs(1), "{mailbox}: it took {took:?}");
            }
            // Through, each of them: the next is let in.
            let began = Instant::now();
            moves(format!("followed-{connections}"), "nobody").await?;
            assert!(began.elapsed() < Duration::from_secs(1));

            Ok::<_, laravel::Error>(())
        })
        .await?;
    }

    Ok(())
}

/// What takes long after a save is a job: every save is made at once, however many there are, in a small pool as well.
#[laravel::test]
async fn what_a_worker_does_keeps_no_change_waiting() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let app = served("admin_after_a_job", 3, &Post::default()).await?;
    app.scope(async || {
        for nth in 0..12 {
            account_as(&format!("P{nth}"), "editor").await?;
        }
        let before = db::table("jobs").count().await?;
        let began = Instant::now();
        for made in join_all((0..12).map(|nth| moves(format!("P{nth}"), "queued"))).await {
            made?;
        }
        assert!(began.elapsed() < Duration::from_secs(2), "{:?}", began.elapsed());
        assert_eq!(db::table("jobs").count().await?, before + 12, "a job for each");

        Ok(())
    })
    .await
}

/// Whether `answer` was there in two seconds.
async fn is_there<T>(answer: impl IntoFuture<Output = T>) -> Option<T> {
    laravel::task::timeout(2.seconds(), answer.into_future()).await.ok()
}

/// What the README's table says of an application with `connections`, once something hangs for good behind each change:
/// how many `changes` of packages are made, how many `more` to users then, and what goes on after that.
async fn has_a_price(connections: u32, changes: usize, more: usize) -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let post = Post::default();
    let app = served(&format!("admin_price_{connections}"), connections, &post).await?;
    app.scope(async || {
        account("Ada", true).await?;
        for nth in 0..changes + 2 {
            account_as(&format!("P{nth}"), "editor").await?;
        }
        let session = enter(&app, "Ada").await;
        let made = join_all((0..changes + 2).map(|nth| moves(format!("P{nth}"), "hangs"))).await;
        assert_eq!(made.iter().filter(|made| made.is_ok()).count(), changes, "{made:?}");

        let goes_on = connections > 1;
        let page = is_there(app.get("/admin").with_cookies_from(&session)).await;
        assert_eq!(page.is_some_and(|page| page.status() == 200), goes_on, "a page");
        if !goes_on {
            return Ok(());
        }
        for nth in 0..=more {
            let user = account_as(&format!("Q{nth}"), "editor").await?;
            let answer = app
                .put(format!("/admin/users/{}/edit", user.id))
                .with_cookies_from(&session)
                .form([
                    ("values[name]", user.name.as_str()),
                    ("values[email]", &format!("hangs@q{nth}.test")),
                    ("values[password]", ""),
                    ("values[role]", "editor"),
                ])
                .await;
            assert_eq!(answer.status() == 503, nth == more, "{nth}: {}", answer.status());
            assert_eq!(named(&user.name).await?.email == user.email, nth == more, "{nth}");
        }
        let own = app
            .put("/admin/profile")
            .with_cookies_from(&session)
            .form([("values[name]", "Ada Two"), ("values[password]", "")]);
        assert_eq!(own.await.status(), 503);

        // What nobody is kept from.
        for path in ["/admin", "/admin/profile", "/admin/login/lost-password"] {
            let page = is_there(app.get(path).with_cookies_from(&session)).await;
            assert!(page.is_some_and(|page| page.status() == 200), "{path}");
        }
        let signs_in = is_there(enter(&app, "Ada")).await.expect("an answer");
        signs_in.assert_redirect_to("/admin");
        ask(&app, "ada@example.test").await;
        assert_eq!(post.letter().await.to, "ada@example.test");
        for path in ["/admin/users", "/admin/users?s=read"] {
            let list = app.get(path).with_cookies_from(&session).await;
            assert_eq!(list.status(), if connections > 2 { 200 } else { 503 }, "{path}");
        }

        Ok(())
    })
    .await
}

#[laravel::test]
async fn what_hangs_has_its_price_with_twenty_connections() -> laravel::Result<()> {
    has_a_price(20, 16, 1).await
}

#[laravel::test]
async fn what_hangs_has_its_price_with_ten() -> laravel::Result<()> {
    has_a_price(10, 6, 1).await
}

#[laravel::test]
async fn what_hangs_has_its_price_with_five() -> laravel::Result<()> {
    has_a_price(5, 1, 1).await
}

#[laravel::test]
async fn what_hangs_has_its_price_with_four() -> laravel::Result<()> {
    has_a_price(4, 1, 0).await
}

#[laravel::test]
async fn what_hangs_has_its_price_with_three() -> laravel::Result<()> {
    has_a_price(3, 1, 0).await
}

#[laravel::test]
async fn what_hangs_has_its_price_with_two() -> laravel::Result<()> {
    has_a_price(2, 1, 0).await
}

#[laravel::test]
async fn what_hangs_has_its_price_with_one() -> laravel::Result<()> {
    has_a_price(1, 1, 0).await
}
