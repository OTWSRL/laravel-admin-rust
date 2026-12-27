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
use otwdesign_admin::{Access, RegistersAdmin, made_within};
use tokio::sync::oneshot;

/// Whoever reads the log is the only one who writes to it: the tests share one.
static ALONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// How long a change below takes, and what the application does after one of them, in milliseconds.
const TAKES: i64 = 300;
const FOLLOWS: i64 = 2_000;
/// How long it may take, in seconds, and does where it takes long.
const LONG: u16 = 13;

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

async fn takes_a_while(under: &Under, person: &str) -> laravel::Result<()> {
    under.begins(person);
    sleep(TAKES.milliseconds()).await;
    under.ends(person);

    Ok(())
}

/// `POST /admin/saves/{what}`: a change that fails, that something follows, that is made twelve times side by side, or
/// that is only made.
async fn saves(request: Request, what: String, under: Under) -> laravel::Result<String> {
    let access = Access::of(&request).expect("an address of the admin's");
    if what == "inside" {
        let inside = db::transaction(async |_| access.made_within(5, async |_| Ok(())).await.map(drop)).await;

        return Ok(inside.unwrap_err().to_string());
    }
    let person = access.user_id();
    if what == "together" {
        let one = async || {
            access
                .made_within(5, async |_| takes_a_while(&under, person).await)
                .await
        };
        for made in join_all((0..12).map(|_| one())).await {
            made?.said(|(), _| ())?;
        }

        return Ok(what);
    }
    let made = access.made_within(LONG, async |_| {
        takes_a_while(&under, person).await?;
        if what == "long" {
            sleep((i64::from(LONG) - 1).seconds()).await;
        }
        if what == "nested" {
            // As a listener does that has something of its own made meanwhile, and waits for it with this one's connection.
            // The framework refuses that in a task of the change's own, and not in one in the background.
            let (says, hears) = oneshot::channel();
            laravel::task::background(async move {
                let _ = says.send(made_within(5, async |_| Ok(())).await.map(drop));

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

/// Three people who send as many as they may at the same moment leave three connections of six to everything else.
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
        assert_eq!(under.most_together(), 3);

        Ok(())
    })
    .await
}

/// A dozen that one request makes side by side are a dozen of its person's.
#[laravel::test]
async fn changes_side_by_side_of_one_request_each_have_a_turn() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let under = Under::default();
    let app = served("turns_beside", 10, &under).await?;
    app.scope(async || {
        for name in ["Ada", "Ben"] {
            account(name, true).await?;
        }
        let (adas, bens) = (enter(&app, "Ada").await, enter(&app, "Ben").await);
        let beside = async {
            sleep(100.milliseconds()).await;

            at_once(&app, &bens, "made", 1).await
        };
        let ((sent, _), (other, took)) = join(at_once(&app, &adas, "together", 1), beside).await;
        for answer in sent.iter().chain(&other) {
            answer.assert_ok();
        }
        assert!(took < Duration::from_millis(1_000), "somebody else waited: {took:?}");
        assert_eq!(under.most(), [3, 1]);

        Ok(())
    })
    .await
}

/// Each that waits for its turn is there with the whole form it came with. Beyond a number that nobody has who uses the
/// admin, whoever sends more is told at once that nothing of it was changed.
#[laravel::test]
async fn whoever_has_very_many_waiting_is_told_at_once() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let _alone = ALONE.lock().await;
    keep_the_log();
    let under = Under::default();
    let app = served("turns_many", 10, &under).await?;
    app.scope(async || {
        let ada = account("Ada", true).await?;
        account("Ben", true).await?;
        let (adas, bens) = (enter(&app, "Ada").await, enter(&app, "Ben").await);
        let one = async || {
            let began = Instant::now();
            let sent = app.post("/admin/saves/made").with_cookies_from(&adas);
            let answer = sent.header("accept", "application/json").await;

            (answer.status().as_u16(), answer.text().to_owned(), began.elapsed())
        };
        let beside = async {
            sleep(200.milliseconds()).await;

            at_once(&app, &bens, "made", 1).await
        };
        warned("");
        let (sent, (other, took)) = join(join_all((0..45).map(|_| one())), beside).await;
        let refused: Vec<_> = sent.iter().filter(|(status, ..)| *status != 200).collect();
        assert_eq!(refused.len(), 45 - 3 - 30, "{refused:?}");
        for (status, says, after) in refused {
            assert_eq!(*status, 429);
            assert!(says.contains("nothing was changed"), "{says}");
            assert!(*after < Duration::from_millis(1_500), "it waited: {after:?}");
        }
        // Twelve were refused, and the log says once whose they are.
        let lines: Vec<_> = warned("")
            .into_iter()
            .filter(|line| line.contains("person=\"1\""))
            .collect();
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains("came at once than wait"), "{lines:?}");
        assert!(lines[0].contains(&format!("person=\"{}\"", ada.id)), "{lines:?}");
        // Nobody else's are counted with them, and theirs are had again once those are through.
        other[0].assert_ok();
        assert!(took < Duration::from_millis(1_000), "{took:?}");
        at_once(&app, &adas, "made", 1).await.0[0].assert_ok();
        assert_eq!(under.most(), [3, 1]);

        Ok(())
    })
    .await
}

/// The same with saves of one's own profile, which go one at a time: whoever sends one too many is back at the form, which
/// says so above what was typed.
#[laravel::test]
async fn whoever_has_very_many_saves_of_their_own_waiting_goes_back_to_the_form() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let app = served("turns_own", 10, &Under::default()).await?;
    app.scope(async || {
        // The log of the test above counts the lines about the first account.
        account("Ben", true).await?;
        let ada = account("Ada", true).await?;
        let (adas, elsewhere) = (enter(&app, "Ada").await, enter(&app, "Ada").await);
        let save = async |session: &TestResponse| {
            let form = [("values[name]", "Ada Again"), ("values[password]", "")];

            app.put("/admin/profile").with_cookies_from(session).form(form).await
        };
        let mut holds = db::begin().await?;
        let row = db::table("accounts").filter(db::col("id").eq(ada.id));
        holds
            .scope(async |_| row.update(db::values! { staff: true }).await)
            .await?;
        // One is made and thirty wait.
        let many = join_all((0..31).map(|_| save(&adas)));
        let one_more = async {
            sleep(1.second()).await;
            let began = Instant::now();
            let answer = save(&elsewhere).await;
            let took = began.elapsed();
            holds.commit().await?;

            Ok::<_, laravel::Error>((answer, took))
        };
        let (many, one_more) = join(many, one_more).await;
        let (answer, took) = one_more?;
        assert!(took < Duration::from_secs(1), "it waited: {took:?}");
        for answer in many.iter().chain([&answer]) {
            answer.assert_redirect_to("/admin/profile");
        }
        let page = app.get("/admin/profile").with_cookies_from(&answer).await;
        let says = page.text();
        assert!(says.contains("nothing was changed by this one"), "{says}");

        Ok(())
    })
    .await
}

/// Those that waited for five seconds and got no turn go back to the form too, and the log doesn't have a line for each.
#[laravel::test]
async fn whoever_waited_in_vain_with_their_own_goes_back_to_the_form() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let _alone = ALONE.lock().await;
    keep_the_log();
    let app = served("turns_own_vain", 10, &Under::default()).await?;
    app.scope(async || {
        // The log of the tests above counts the lines about the first two accounts.
        for name in ["Ben", "Cy"] {
            account(name, true).await?;
        }
        let ada = account("Ada", true).await?;
        let mut browsers = Vec::new();
        for _ in 0..6 {
            browsers.push(enter(&app, "Ada").await);
        }
        let mut holds = db::begin().await?;
        let row = db::table("accounts").filter(db::col("id").eq(ada.id));
        holds
            .scope(async |_| row.update(db::values! { staff: true }).await)
            .await?;
        warned("");
        let save = async |browser: &TestResponse| {
            let form = [("values[name]", "Ada Again"), ("values[password]", "")];

            app.put("/admin/profile").with_cookies_from(browser).form(form).await
        };
        let saves = join_all(browsers.iter().map(save));
        let lets_go = async {
            sleep(6.seconds()).await;

            holds.rollback().await
        };
        let (saves, let_go) = join(saves, lets_go).await;
        let_go?;
        let mut told = 0;
        for answer in &saves {
            let page = app.get("/admin/profile").with_cookies_from(answer).await;
            told += usize::from(page.text().contains("so nothing was changed by this one"));
        }
        assert_eq!(
            told,
            5,
            "{:?}",
            saves.iter().map(TestResponse::status).collect::<Vec<_>>()
        );
        let person = format!("person=\"{}\"", ada.id);
        let lines: Vec<_> = warned("").into_iter().filter(|line| line.contains(&person)).collect();
        assert!((1..=2).contains(&lines.len()), "{lines:?}");

        Ok(())
    })
    .await
}

/// A change that waits for another one, made in a task of its own, has a connection and a turn meanwhile. As many of them
/// as go at a time would wait for each other's turn, so that other one is made without.
#[laravel::test]
async fn what_a_change_waits_for_is_made_without_a_turn() -> laravel::Result<()> {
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

/// Whoever waited in vain is told, and so is the log: the ones before it took all the time there is.
#[laravel::test]
async fn a_change_whose_turn_never_comes_leaves_a_line() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let _alone = ALONE.lock().await;
    keep_the_log();
    let under = Under::default();
    let app = served("turns_in_vain", 3, &under).await?;
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let adas = enter(&app, "Ada").await;
        logged("");
        // Of one that isn't on a screen of the admin's nothing tells how long its request has: it waits for ten seconds.
        let waits = async {
            sleep(100.milliseconds()).await;

            at_once(&app, &adas, "made", 1).await
        };
        let ((first, _), (second, took)) = join(at_once(&app, &adas, "long", 1), waits).await;
        first[0].assert_ok();
        assert_eq!(second[0].status().as_u16(), 504, "after {took:?}");
        let lines = logged("a change was not begun");
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains(&format!("actor=\"{}\"", ada.id)), "{lines:?}");
        assert_eq!(under.most(), [1]);

        Ok(())
    })
    .await
}
