//! What a package changes for a request goes a few at a time for each person: whoever sends many saves at once waits for
//! themselves, and leaves everybody else the connections. A turn is over once the change is kept or undone. It is shown
//! with connections of the test's own. SQLite lets one writer in at a time, whoever's turn it is.

mod common;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::*;
use futures_util::future::{join, join_all};
use laravel::db;
use laravel::prelude::*;
use laravel::task::sleep;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use laravel::time::ToSpan;
use otwdesign_admin::{Access, RegistersAdmin};
use tokio::sync::oneshot;

/// How long a change below takes, and what the application does after one of them, in milliseconds.
const TAKES: i64 = 300;
const FOLLOWS: i64 = 2_000;

/// How many changes of each person are under way, and how many were at the most. Those of nobody are all of them.
#[derive(Clone, Default)]
struct Under(Arc<Mutex<BTreeMap<String, (usize, usize)>>>);

const ALL: &str = "";

impl Under {
    fn begins(&self, person: &str) {
        let mut under = self.0.lock().unwrap();
        for whose in [person, ALL] {
            let (now, most) = under.entry(whose.to_owned()).or_default();
            *now += 1;
            *most = (*most).max(*now);
        }
    }

    fn ends(&self, person: &str) {
        let mut under = self.0.lock().unwrap();
        for whose in [person, ALL] {
            under.get_mut(whose).expect("one that began").0 -= 1;
        }
    }

    fn most(&self) -> Vec<usize> {
        let under = self.0.lock().unwrap();

        under
            .iter()
            .filter(|(whose, _)| *whose != ALL)
            .map(|(_, (_, most))| *most)
            .collect()
    }

    fn most_together(&self) -> usize {
        self.0.lock().unwrap()[ALL].1
    }
}

/// `POST /admin/saves/{what}`: a change that fails, that something follows, or that is only made.
async fn saves(request: Request, what: String, under: Under) -> laravel::Result<String> {
    let access = Access::of(&request).expect("an address of the admin's");
    if what == "inside" {
        let inside = db::transaction(async |_| access.made_within(5, async |_| Ok(())).await.map(drop)).await;

        return Ok(inside.unwrap_err().to_string());
    }
    let person = access.user_id();
    let made = access.made_within(5, async |_| {
        under.begins(person);
        sleep(TAKES.milliseconds()).await;
        under.ends(person);
        if what == "nested" {
            // As a listener does that has something of its own made meanwhile, and waits for it with this one's connection.
            // The framework refuses that in a task of the change's own, and not in one in the background.
            let access = access.clone();
            let (says, hears) = oneshot::channel();
            laravel::task::background(async move {
                let _ = says.send(access.made_within(5, async |_| Ok(())).await.map(drop));

                Ok(())
            })?;
            hears.await.expect("it goes to its end")?;
        }
        if what == "fails" {
            laravel::abort!(422);
        }
        if what == "followed" {
            db::after_commit(async || {
                sleep(FOLLOWS.milliseconds()).await;

                Ok(())
            })
            .await?;
        }

        Ok(what.clone())
    });

    made.await?
        .said(|what, kept| tracing::info!(what, kept, "Saves: one was made"))
}

async fn served(name: &str, connections: u32, under: &Under) -> laravel::Result<Application> {
    on_a_database_of_its_own(name).await?;
    let (connection, url) = database();
    let url = if on_a_server() {
        let (server, _) = url.rsplit_once('/').expect("the address names a database");

        format!("{server}/{name}")
    } else {
        let folder = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"));

        format!("sqlite://{}?mode=rwc", folder.join(format!("{name}.sqlite")).display())
    };
    let under = under.clone();
    let app = Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_env("APP_ENV", "staging")
        .with_env("DB_CONNECTION", &connection)
        .with_env("DATABASE_URL", &url)
        .with_env("DB_MAX_CONNECTIONS", connections.to_string())
        .with_migrations(migrations())
        .with_auth(|auth, _| {
            auth.session::<laravel::model::Users<Account>>();
        })
        .with_providers(|providers| {
            providers.add(otwdesign_admin::service_provider::<Account>());
        })
        .with_services(move |app| {
            app.admin().routes(move |route| {
                route.post(
                    "/saves/{what}",
                    move |Params(what): Params<String>, request: Request| saves(request, what, under.clone()),
                );
            });
        })
        .create();
    app.scope(async || {
        app.command("migrate --force").await.assert_exit_code(0);

        Ok::<_, laravel::Error>(())
    })
    .await?;

    Ok(app)
}

/// `many` of these at the same moment, and how long they took in all.
async fn at_once(app: &Application, session: &TestResponse, what: &str, many: usize) -> (Vec<TestResponse>, Duration) {
    let began = Instant::now();
    let one = async || {
        app.post(format!("/admin/saves/{what}"))
            .with_cookies_from(session)
            .await
    };
    let sent = join_all((0..many).map(|_| one())).await;

    (sent, began.elapsed())
}

#[laravel::test]
async fn one_persons_changes_go_a_few_at_a_time_and_nobody_elses_wait() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    for (connections, at_a_time) in [(10, 3), (5, 2), (3, 1)] {
        let under = Under::default();
        let app = served("turns_few", connections, &under).await?;
        app.scope(async || {
            for name in ["Ada", "Ben"] {
                account(name, true).await?;
            }
            let (adas, bens) = (enter(&app, "Ada").await, enter(&app, "Ben").await);
            let beside = async {
                sleep(100.milliseconds()).await;

                at_once(&app, &bens, "made", 1).await
            };
            let ((sent, _), (other, took)) = join(at_once(&app, &adas, "made", 7), beside).await;
            for answer in sent.iter().chain(&other) {
                answer.assert_ok();
            }
            assert!(took < Duration::from_millis(1_000), "somebody else waited: {took:?}");
            assert_eq!(under.most(), [at_a_time, 1], "of {connections}");

            // One that isn't made gives its turn back like any other.
            for answer in at_once(&app, &adas, "fails", 7).await.0 {
                answer.assert_unprocessable();
            }
            at_once(&app, &adas, "made", 1).await.0[0].assert_ok();
            assert_eq!(under.most(), [at_a_time, 1], "of {connections}");

            Ok::<_, laravel::Error>(())
        })
        .await?;
    }

    Ok(())
}

/// Three people who send as many as they may at the same moment leave the pages two connections of six.
#[laravel::test]
async fn everybodys_changes_together_leave_the_pages_their_connections() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let under = Under::default();
    let app = served("turns_together", 6, &under).await?;
    app.scope(async || {
        let mut sessions = Vec::new();
        for name in ["Ada", "Ben", "Cleo"] {
            account(name, true).await?;
            sessions.push(enter(&app, name).await);
        }
        let page = async {
            sleep(100.milliseconds()).await;
            let began = Instant::now();
            app.get("/admin/profile")
                .with_cookies_from(&sessions[0])
                .await
                .assert_ok();

            began.elapsed()
        };
        let everybodys = join_all(sessions.iter().map(|session| at_once(&app, session, "made", 4)));
        let (sent, took) = join(everybodys, page).await;
        for answer in sent.iter().flat_map(|(answers, _)| answers) {
            answer.assert_ok();
        }
        assert!(took < Duration::from_millis(250), "a page waited: {took:?}");
        assert_eq!(under.most_together(), 4);

        Ok(())
    })
    .await
}

/// A change that waits for another one of its request's, made in a task of its own, has a connection meanwhile. As many of
/// them as go at a time would wait for each other's turn.
#[laravel::test]
async fn a_change_inside_another_of_its_request_needs_no_turn() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let under = Under::default();
    let app = served("turns_nested", 10, &under).await?;
    app.scope(async || {
        account("Ada", true).await?;
        let adas = enter(&app, "Ada").await;
        let (sent, took) = at_once(&app, &adas, "nested", 6).await;
        for answer in sent {
            answer.assert_ok();
        }
        assert!(
            took < Duration::from_millis(2_000),
            "they waited for each other: {took:?}"
        );
        assert_eq!(under.most(), [3]);

        Ok(())
    })
    .await
}

/// Six with a report behind each that takes two seconds: the last three are begun as soon as the first are kept, and
/// not once their reports are through.
#[laravel::test]
async fn what_follows_a_change_keeps_no_turn() -> laravel::Result<()> {
    // Together they take 0.6 seconds, or 1.8 one after another, and then the last report. Twice two seconds is more.
    let (most, in_all) = if on_a_server() { (3, 3_500) } else { (1, 4_800) };
    let under = Under::default();
    let app = served("turns_followed", 10, &under).await?;
    app.scope(async || {
        account("Ada", true).await?;
        let adas = enter(&app, "Ada").await;
        let (sent, took) = at_once(&app, &adas, "followed", 6).await;
        for answer in sent {
            answer.assert_ok();
        }
        assert!(
            took < Duration::from_millis(in_all),
            "they waited for the reports: {took:?}"
        );
        assert_eq!(under.most(), [most]);

        let inside = at_once(&app, &adas, "inside", 1).await.0.remove(0);
        assert!(
            inside.text().contains("inside another transaction"),
            "{}",
            inside.text()
        );

        Ok(())
    })
    .await
}
