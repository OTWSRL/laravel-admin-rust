//! What an application does once a change is kept, in a listener that waits for the commit, goes on for as long as it
//! likes, on a connection of its own. The changes on the admin's own screens are let in by a count of connections, so a page
//! has one whatever hangs behind them. Those that a package makes by itself are not counted, nor is what follows them.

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
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use laravel::time::ToSpan;
use otwdesign_admin::{change_within, transaction_within};
use post::{Post, ask, link_for, set, with_post};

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

/// By the address that somebody was given, or by the name they gave themselves: a report that takes its time, or a change
/// that a package makes once it hears of this one, as many ways as there are to make it.
async fn follows(event: Event<Updated<Account>>) -> laravel::Result<()> {
    let id = event.model.id;
    let marks = move || is_marked(id);
    let given = event.model.email.split('@').next().unwrap_or_default();
    match if event.model.name.starts_with("Hangs") {
        "hangs"
    } else {
        given
    } {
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
    change_within(HAS, gets(name, mailbox)).await
}

async fn gets(name: String, mailbox: &'static str) -> laravel::Result<()> {
    let mut account = named(&name).await?;
    let email = format!("{mailbox}@{name}.test");

    update!(account { email: email }).await
}

/// The same in a transaction inside the change, as Spatie's functions make one. The framework does what waits for that one
/// before anything that waits for the change.
async fn moves_inside(name: String, mailbox: &'static str) -> laravel::Result<()> {
    db::transaction(async |_| gets(name.clone(), mailbox).await).await
}

/// As many slow reports as there are connections, each behind a change of a package's, keep every page waiting until they
/// are through, and no longer. With one fewer a page has its connection.
#[laravel::test]
async fn a_report_for_each_connection_keeps_the_pages_waiting_until_they_are_through() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let app = served("admin_after_a_change", 4, &Post::default()).await?;
    app.scope(async || {
        for nth in 0..4 {
            account_as(&format!("P{nth}"), "editor").await?;
        }
        for (reports, waits) in [(3, false), (4, true)] {
            let changes = join_all((0..reports).map(|nth| moves(format!("P{nth}"), "slow")));
            let page = async {
                sleep(1.seconds()).await;
                let began = Instant::now();
                db::table("accounts").count().await?;

                Ok::<_, laravel::Error>(began.elapsed())
            };
            let (changes, took) = join(changes, page).await;
            let took = took?;
            for made in changes {
                made?;
            }
            assert_eq!(took > Duration::from_secs(2), waits, "with {reports} reports: {took:?}");
            assert!(took < Duration::from_secs(SLOW.into()), "{took:?}");
            // Through, all of them.
            sleep(i64::from(SLOW).seconds()).await;
            let began = Instant::now();
            for nth in 0..4 {
                moves(format!("P{nth}"), "nobody").await?;
            }
            assert!(began.elapsed() < Duration::from_secs(1), "{:?}", began.elapsed());
        }

        Ok(())
    })
    .await
}

/// A package that hears of a change makes one of its own, however small the pool, and so does one that hears of that. It is
/// so behind changes of packages and behind the admin's own, and whichever transaction the first was made in.
#[laravel::test]
async fn a_change_that_follows_another_waits_for_nobody() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    // One change of the admin's own is let in at a time, with the only connection, or with one of three.
    for connections in [1, 3] {
        let app = served("admin_after_another", connections, &Post::default()).await?;
        app.scope(async || {
            account("Ada", true).await?;
            let session = enter(&app, "Ada").await;
            for mailbox in [
                "followed",
                "followed-in-its-task",
                "followed-by-a-job",
                "followed-twice",
            ] {
                for how in ["alone", "nested", "users"] {
                    let name = format!("{mailbox}-{how}-{connections}");
                    let user = account_as(&name, "editor").await?;
                    let began = Instant::now();
                    match how {
                        "alone" => moves(name.clone(), mailbox).await?,
                        "nested" => {
                            let moved = moves_inside(name.clone(), mailbox);
                            change_within(HAS, moved).await?;
                        }
                        _ => {
                            let email = format!("{mailbox}@{name}.test");
                            let sent = gives(&app, &session, &user, &email);
                            sent.await.assert_redirect_to(format!("/admin/users/{}/edit", user.id));
                        }
                    }
                    let took = began.elapsed();
                    assert!(named(&name).await?.staff, "{name}: what follows it wasn't made");
                    assert!(took < Duration::from_secs(2), "{name}: it took {took:?}");
                }
            }

            Ok::<_, laravel::Error>(())
        })
        .await?;
    }

    Ok(())
}

/// Ada, who manages the users, gives `user` the address `email` on the Users screen.
async fn gives(app: &Application, session: &TestResponse, user: &Account, email: &str) -> TestResponse {
    app.put(format!("/admin/users/{}/edit", user.id))
        .with_cookies_from(session)
        .form([
            ("values[name]", user.name.as_str()),
            ("values[email]", email),
            ("values[password]", ""),
            ("values[role]", "editor"),
        ])
        .await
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

/// What the README's table says of an application with `connections`, once something hangs for good behind each change
/// that is made on the admin's own screens: how many people save their `own` profile, how many `more` users are changed
/// then, and what goes on after that.
async fn has_a_price(connections: u32, own: usize, more: usize) -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let post = Post::default();
    let app = served(&format!("admin_price_{connections}"), connections, &post).await?;
    app.scope(async || {
        account("Ada", true).await?;
        for name in ["Lou", "Max"] {
            account_as(name, "editor").await?;
        }
        let mut people = Vec::new();
        for nth in 0..=own {
            let name = format!("P{nth}");
            account_as(&name, "editor").await?;
            people.push(enter(&app, &name).await);
        }
        let session = enter(&app, "Ada").await;
        let letter = link_for(&app, &post, "lou@example.test").await;
        let saves = async |session: &TestResponse| {
            let sent = app.put("/admin/profile").with_cookies_from(session);

            sent.form([("values[name]", "Hangs"), ("values[password]", "")]).await
        };
        // There is room for two at a time, and each has it for the five seconds that whoever sent it waits.
        for two in people[..own].chunks(2) {
            for answer in join_all(two.iter().map(&saves)).await {
                assert_eq!(answer.status(), 302);
            }
        }

        let goes_on = connections > 1;
        let page = is_there(app.get("/admin").with_cookies_from(&session)).await;
        assert_eq!(page.is_some_and(|page| page.status() == 200), goes_on, "a page");
        if !goes_on {
            return Ok(());
        }
        let one_more = saves(&people[own]).await;
        assert!(
            finds_no_room(&app, &one_more, "/admin/profile").await,
            "one more of their own"
        );
        // What a package changes isn't kept waiting by any of it.
        let changes = is_there(moves("Max".to_owned(), "nobody")).await;
        changes.expect("it waits")?;

        let by_link = set(&app, &letter.secret(), "another password 1").await.status();
        assert_eq!(by_link, if more > 0 { 200 } else { 503 }, "a password by a link");
        for nth in 0..=more {
            let user = account_as(&format!("Q{nth}"), "editor").await?;
            let answer = gives(&app, &session, &user, &format!("hangs@q{nth}.test")).await;
            let form = format!("/admin/users/{}/edit", user.id);
            assert_eq!(
                finds_no_room(&app, &answer, &form).await,
                nth == more,
                "{nth}: {}",
                answer.status()
            );
            assert_eq!(named(&user.name).await?.email == user.email, nth == more, "{nth}");
        }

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
