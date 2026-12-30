//! What a package changes for a request goes a few at a time for each person: whoever sends many saves at once waits for
//! themselves, and leaves everybody else the connections. A turn is over once the change is kept or undone. It is shown
//! with connections of the test's own. SQLite lets one writer in at a time, whoever's turn it is.

mod common;

use std::collections::BTreeMap;
use std::str::FromStr;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::*;
use futures_util::future::{join, join_all};
use laravel::auth::events::LoggedOut;
use laravel::db;
use laravel::event::Event;
use laravel::http::UploadedFile;
use laravel::http::client::Attachment;
use laravel::prelude::*;
use laravel::task::sleep;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use laravel::time::ToSpan;
use otwdesign_admin::{
    Access, Action, BeginAgain, Column, Invalid, ListQuery, Listing, RegistersAdmin, Resource, Row, UploadPlace,
    Uploads, change_within, made_within,
};
use tokio::sync::{oneshot, watch};
use tokio::time::timeout;

/// Whoever reads the log is the only one who writes to it: the tests share one.
static ALONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// How long a change below takes, and what the application does after one of them, in milliseconds.
const TAKES: i64 = 300;
const FOLLOWS: i64 = 2_000;
/// How long the application listens to a sign-out, with a connection.
const LISTENS: i64 = 1_000;
/// How long it may take, in seconds, and does where it takes long.
const LONG: u16 = 13;

/// How long a store below waits for the test, in seconds: longer than anybody waits for a connection.
const STORES: u64 = 20;

/// How many changes of each person are under way, and how many were at the most. Those of nobody are all of them. And
/// whether a store may be through with what it was sent.
#[derive(Clone, Default)]
struct Under(Arc<Mutex<BTreeMap<String, (usize, usize)>>>, Arc<watch::Sender<bool>>);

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

    /// Waits until `many` are under way.
    async fn are(&self, many: usize) {
        while self.0.lock().unwrap().get(ALL).is_none_or(|(now, _)| *now < many) {
            sleep(10.milliseconds()).await;
        }
    }
}

async fn takes_a_while(under: &Under, person: &str) -> laravel::Result<()> {
    under.begins(person);
    sleep(TAKES.milliseconds()).await;
    under.ends(person);

    Ok(())
}

/// A store that has a file until the test says so. It gives up where that never comes.
async fn stores(under: &Under, person: &str) -> laravel::Result<()> {
    under.begins(person);
    let mut may_end = under.1.subscribe();
    let ended = timeout(Duration::from_secs(STORES), may_end.wait_for(|may_end| *may_end)).await;
    let ended = ended
        .map(drop)
        .map_err(|_| laravel::Error::msg("nothing was answered while the store was at work"));
    under.ends(person);

    ended
}

/// `POST /admin/saves/{what}`: a change that fails, that something follows, that is made twelve times side by side, or
/// that is only made.
async fn saves(request: Request, what: String, under: Under) -> laravel::Result<String> {
    let access = Access::of(&request).expect("an address of the admin's");
    if what == "inside" {
        let inside = db::transaction(async |_| access.made_within(5, async |_| Ok(())).await.map(drop)).await;

        return Ok(inside.unwrap_err().to_string());
    }
    if what == "none" {
        access.made_within(5, async |_| Ok(())).await?.said(|(), _| ())?;

        return Ok(what);
    }
    let person = access.user_id();
    if what == "tried" {
        // From the first try to the last it is under way.
        let tries = AtomicU32::new(0);
        let made = access.tried_within(LONG, async |_| {
            let one = tries.fetch_add(1, Ordering::SeqCst) + 1;
            if one == 1 {
                under.begins(person);
            }
            sleep((TAKES / 3).milliseconds()).await;
            if one < 3 {
                return Err(BeginAgain.into());
            }
            under.ends(person);

            Ok(())
        });
        made.await?.said(|(), _| ())?;

        return Ok(what);
    }
    if what == "held" {
        let made = access.tried_held_within::<Account, _>(LONG, async |_, _| {
            under.begins(person);
            let whose = i64::from_str(person)?;
            // Another change of the same person, which is next to hold them.
            laravel::task::background(change_within(5, async move {
                let theirs = db::table("accounts").filter(db::col("id").eq(whose));
                theirs.lock_for_update().value::<i64>("id").await?;
                let roles = db::table("model_has_roles").filter(db::col("model_id").eq(whose));

                roles.delete().await.map(drop)
            }))?;
            sleep(TAKES.milliseconds()).await;

            Err::<(), _>(BeginAgain.into())
        });
        made.await?.said(|(), _| ())?;

        return Ok(what);
    }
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
        if what == "slow" {
            sleep(FOLLOWS.milliseconds()).await;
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

/// Files that go to a store which takes its time, inside the transaction that records them, as Spatie's media library writes
/// them. What is called `then-…` is recorded afterwards, in a change of its sender's, and what is called `on-…` goes there
/// after its answer, in work that has the upload's place.
struct Reels(Under);

impl Resource for Reels {
    fn slug(&self) -> &str {
        "reels"
    }

    fn label(&self) -> &str {
        "Reels"
    }

    fn capability(&self, _: Action<'_>) -> &str {
        "access_admin"
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("name", "Name")]
    }

    fn uploads(&self) -> Option<Uploads> {
        Some(Uploads::new(1_000))
    }

    async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
        Ok(Listing::default())
    }

    async fn upload(&self, request: &Request, file: &UploadedFile) -> laravel::Result<Result<Row, Invalid>> {
        let access = Access::of(request).expect("an address of the admin's");
        if file.client_name().starts_with("on-") {
            let (place, under) = (UploadPlace::of(request), self.0.clone());
            let person = access.user_id().to_owned();
            laravel::task::background(async move {
                let _place = place;

                db::transaction(async |_| stores(&under, &person).await).await
            })?;

            return Ok(Ok(Row::new(1)));
        }
        db::transaction(async |_| stores(&self.0, access.user_id()).await).await?;
        if file.client_name().starts_with("then-") {
            access.made_within(5, async |_| Ok(())).await?.said(|(), _| ())?;
        }

        Ok(Ok(Row::new(1).cell("name", file.client_name())))
    }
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
    let (under, of_the_listener) = (under.clone(), under.clone());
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
        .with_events(move |events, _| {
            events.listen_at_dispatch(move |_: Event<LoggedOut<Account>>| {
                let under = of_the_listener.clone();

                async move {
                    db::transaction(async |_| {
                        under.begins("who listens");
                        sleep(LISTENS.milliseconds()).await;
                        under.ends("who listens");

                        Ok(())
                    })
                    .await
                }
            });
        })
        .with_providers(|providers| {
            providers.add(otwdesign_admin::service_provider::<Account>());
        })
        .with_services(move |app| {
            app.admin().resource(Reels(under.clone()));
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

/// One that is made again from its start keeps its turn from the first try to the last: nobody behind it is let in between two.
#[laravel::test]
async fn a_change_that_is_tried_again_has_one_turn() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let under = Under::default();
    let app = served("turns_tried", 3, &under).await?;
    app.scope(async || {
        account("Ada", true).await?;
        let adas = enter(&app, "Ada").await;
        for answer in at_once(&app, &adas, "tried", 4).await.0 {
            answer.assert_ok();
        }
        assert_eq!(under.most(), [1]);

        Ok(())
    })
    .await
}

/// It holds the account of whoever is asking anew each time, and asks who they are by then: somebody whose role was taken
/// between two tries has no second one.
#[laravel::test]
async fn a_change_that_is_tried_again_asks_again_who_is_asking() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let under = Under::default();
    let app = served("turns_held", 10, &under).await?;
    app.scope(async || {
        account("Ada", true).await?;
        let adas = enter(&app, "Ada").await;
        at_once(&app, &adas, "held", 1).await.0[0].assert_forbidden();
        assert_eq!(under.most(), [1], "it was begun once");

        Ok(())
    })
    .await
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

/// A file on its way to a store keeps the connection it is recorded on, for as long as the store takes. Two people's two
/// each, at the same moment, are taken in turns: the pages have a connection meanwhile, and so has a save. Whoever records
/// a file in a change of their own afterwards has a turn for that too, in the smallest pool as well.
#[laravel::test]
async fn files_on_their_way_to_a_store_leave_the_pages_a_connection() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    for (connections, at_a_time) in [(1, 1), (2, 1), (3, 1), (4, 2), (5, 2), (6, 2), (10, 4)] {
        let under = Under::default();
        let app = served("turns_files", connections, &under).await?;
        app.scope(async || {
            let mut sessions = Vec::new();
            for name in ["Ada", "Ben", "Cleo"] {
                account(name, true).await?;
                sessions.push(enter(&app, name).await);
            }
            let upload = async |session: &TestResponse, name: &str| {
                app.post("/admin/reels/upload")
                    .with_cookies_from(session)
                    .header("accept", "application/json")
                    .header("sec-fetch-site", "same-origin")
                    .attach("file", Attachment::from_data(vec![b'a'; 100], name))
                    .await
            };
            let meanwhile = async {
                // Whoever would be one too many has the time to come as well.
                join(under.are(at_a_time), sleep((TAKES / 3).milliseconds())).await;
                if connections > 1 {
                    app.get("/admin/profile")
                        .with_cookies_from(&sessions[2])
                        .await
                        .assert_ok();
                    at_once(&app, &sessions[2], "none", 1).await.0[0].assert_ok();
                }
                under.1.send_replace(true);
            };
            let files = [(0, "one"), (0, "then-two"), (1, "on-three"), (1, "then-four")];
            let uploads = join_all(files.iter().map(|(whose, name)| upload(&sessions[*whose], name)));
            let (sent, ()) = join(uploads, meanwhile).await;
            for answer in &sent {
                assert_eq!(answer.status().as_u16(), 201, "of {connections}: {}", answer.text());
            }
            assert_eq!(under.most_together(), at_a_time, "of {connections}");

            Ok::<_, laravel::Error>(())
        })
        .await?;
    }

    Ok(())
}

/// What listens to a sign-out has its connection when one of the changes is through with its own, so that both together
/// leave the pages one.
#[laravel::test]
async fn who_listens_to_a_sign_out_waits_for_a_connection_as_changes_do() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let under = Under::default();
    let app = served("turns_listener", 3, &under).await?;
    app.scope(async || {
        for name in ["Ada", "Ben", "Cleo"] {
            account(name, true).await?;
        }
        let (adas, bens, cleos) = (
            enter(&app, "Ada").await,
            enter(&app, "Ben").await,
            enter(&app, "Cleo").await,
        );
        let changes = join(at_once(&app, &adas, "slow", 1), at_once(&app, &bens, "slow", 1));
        let beside = async {
            // The two changes have two of the three connections.
            sleep(TAKES.milliseconds()).await;
            app.post("/admin/logout")
                .with_cookies_from(&cleos)
                .await
                .assert_redirect_to("/admin/login");
            sleep(200.milliseconds()).await;
            let began = Instant::now();
            app.get("/admin/profile").with_cookies_from(&adas).await.assert_ok();

            began.elapsed()
        };
        let (_, took) = join(changes, beside).await;
        assert!(took < Duration::from_millis(400), "a page waited: {took:?}");

        let began = Instant::now();
        while !under.0.lock().unwrap().contains_key("who listens") {
            assert!(began.elapsed() < Duration::from_secs(10), "nobody was told");
            sleep(20.milliseconds()).await;
        }

        Ok(())
    })
    .await
}
