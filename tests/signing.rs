//! Signing in and out while something else holds the account: an import of the application's, or a transaction that deletes
//! somebody. Nobody waits for it, and whoever signs out is told what couldn't be ended. Only a server shows it, with
//! connections of the test's own.

mod common;

use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};

use common::*;
use futures_util::future::{join, join_all};
use laravel::auth::events::LoggedOut;
use laravel::db::{self, values};
use laravel::event::Event;
use laravel::foundation::ApplicationBuilder;
use laravel::hash;
use laravel::prelude::*;
use laravel::task::sleep;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use laravel::time::ToSpan;

/// How many connections the application has, and how many tabs one person has.
const CONNECTIONS: u32 = 5;
const TABS: usize = 6;

/// Whoever reads the log is the only one who writes to it: the tests share one.
static ALONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// The tests' password, hashed with other rounds than the tests hash with.
const OF_OLD: &str = "$2y$05$i8iziXx/2spPvk/Jh8SsDew11gMadrITIhJkXJqChJFBqI6Nb5ON6";

async fn served(name: &str) -> laravel::Result<Application> {
    served_with(name, "memory").await
}

/// The same with its sessions kept by `sessions`.
async fn served_with(name: &str, sessions: &str) -> laravel::Result<Application> {
    served_as(name, sessions, |app| app).await
}

async fn served_as(
    name: &str,
    sessions: &str,
    has: impl FnOnce(ApplicationBuilder) -> ApplicationBuilder,
) -> laravel::Result<Application> {
    on_a_database_of_its_own(name).await?;
    let app = a_copy(name, sessions, has);
    app.scope(async || {
        app.command("migrate --force").await.assert_exit_code(0);

        Ok::<_, laravel::Error>(())
    })
    .await?;

    Ok(app)
}

/// One copy of the application that is on the database `name`.
fn a_copy(name: &str, sessions: &str, has: impl FnOnce(ApplicationBuilder) -> ApplicationBuilder) -> Application {
    let (connection, url) = database();
    let (server, _) = url.rsplit_once('/').expect("the address names a database");

    has(Application::configure())
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_env("APP_ENV", "staging")
        .with_env("SESSION_DRIVER", sessions)
        .with_env("DB_CONNECTION", &connection)
        .with_env("DATABASE_URL", format!("{server}/{name}"))
        .with_env("DB_MAX_CONNECTIONS", CONNECTIONS.to_string())
        .with_migrations(migrations())
        .with_auth(|auth, _| {
            auth.session::<laravel::model::Users<Account>>();
        })
        .with_providers(|providers| {
            providers.add(otwdesign_admin::service_provider::<Account>());
        })
        .create()
}

/// Signs in with "Remember Me".
async fn remembered(app: &Application, account: &Account) -> TestResponse {
    app.post("/admin/login")
        .form([("email", &*account.email), ("password", PASSWORD), ("remember", "1")])
        .await
}

/// Whether a browser that has only the cookie of "Remember Me" is let in.
async fn is_let_in(app: &Application, cookie: &str) -> bool {
    app.get("/admin").cookie("remember_web", cookie).await.status() == 200
}

/// Holds `account` as a transaction of the application's does that writes to it.
async fn holds(account: &Account) -> laravel::Result<db::Transaction<'static>> {
    let mut holds = db::begin().await?;
    let id = account.id;
    holds
        .scope(async |_| {
            db::table("accounts")
                .filter(db::col("id").eq(id))
                .update(values! { staff: true })
                .await
        })
        .await?;

    Ok(holds)
}

/// A stranger's page while `these` are on their way: what came of them, how long they took, and how long the page did.
async fn beside<T>(app: &Application, these: impl Future<Output = T>) -> (T, Duration, Duration) {
    let page = async {
        sleep(200.milliseconds()).await;
        let began = Instant::now();
        app.get("/admin/login").await.assert_ok();

        began.elapsed()
    };
    let these = async {
        let began = Instant::now();

        (these.await, began.elapsed())
    };
    let ((answers, took), page) = join(these, page).await;

    (answers, took, page)
}

const SOON: Duration = Duration::from_millis(1_500);

/// How long a sign-out asks for an account that something holds.
const ASKED_FOR: Duration = Duration::from_millis(500);

async fn runs(what: &'static str) -> laravel::Result<()> {
    db::default_connection()?.query(what).unprepared().await.map(drop)
}

/// What the log says when nothing but the browser's cookies could be ended.
const FORGOTTEN: &str = "the session couldn't be ended, or not within 10 seconds";

/// What whoever signs out is told when their account couldn't be written to, and when their session couldn't be ended.
const STILL_REMEMBERED: &str = "Your session in this browser is ended. Your account couldn't be written to just now";
const STILL_VALID: &str = "This browser was told to forget you, but your session couldn't be ended";

fn assert_told(answer: &TestResponse, what: &str) {
    answer.assert_status(503);
    let body = answer.text();
    assert!(body.contains(what), "{body}");
    // Drawn as for a guest: nothing of the admin's is shown to whoever has just left it.
    assert!(
        body.contains(r#""menu":[],"user":null"#) && body.contains(r#""clearHistory":true"#),
        "{body}"
    );
}

/// Whether the browser of `answer` is signed in, by its session alone.
async fn is_in(app: &Application, answer: &TestResponse) -> bool {
    let session = answer.cookie("laravel_session").expect("a session");

    app.get("/admin").cookie("laravel_session", session).await.status() == 200
}

/// Somebody signs out in more tabs than the application has connections. Each session ends at once and they are told what is
/// left, which nobody goes on with. What they are told to do helps.
#[laravel::test]
async fn signing_out_waits_for_nothing_that_holds_the_account() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let _alone = ALONE.lock().await;
    keep_the_log();
    let app = served("signing_out").await?;
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let elsewhere = remembered(&app, &ada).await;
        let elsewhere = elsewhere.cookie("remember_web").expect("it is remembered");
        let mut tabs = Vec::new();
        for _ in 0..TABS {
            tabs.push(enter(&app, "Ada").await);
        }

        let import = holds(&ada).await?;
        warned("");
        let outs = join_all(
            tabs.iter()
                .map(|tab| async { app.post("/admin/logout").with_cookies_from(tab).await }),
        );
        let (answers, took, page) = beside(&app, outs).await;
        assert!(took < SOON && page < SOON, "they took {took:?}, a page {page:?}");
        for (tab, answer) in tabs.iter().zip(answers) {
            assert_told(&answer, STILL_REMEMBERED);
            assert!(!is_in(&app, tab).await);
        }
        assert_eq!(warned("the account couldn't be written to").len(), TABS);

        import.commit().await?;
        sleep(1.second()).await;
        assert!(is_let_in(&app, &elsewhere).await, "nobody goes on with it");
        let again = enter(&app, "Ada").await;
        app.post("/admin/logout")
            .with_cookies_from(&again)
            .await
            .assert_redirect_to("/admin/login");
        assert!(!is_let_in(&app, &elsewhere).await);

        Ok(())
    })
    .await
}

/// Nobody remembers somebody who never ticked "Remember Me", so there is nothing to write on their account: they sign out as ever
/// while something holds it.
#[laravel::test]
async fn whoever_no_browser_remembers_signs_out_of_a_held_account() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let app = served("signing_out_unremembered").await?;
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let here = enter(&app, "Ada").await;
        let import = holds(&ada).await?;
        let began = Instant::now();
        let answer = app.post("/admin/logout").with_cookies_from(&here).await;
        let took = began.elapsed();
        answer.assert_redirect_to("/admin/login");
        assert!(took < ASKED_FOR, "it took {took:?}");
        assert!(!is_in(&app, &here).await);

        import.commit().await
    })
    .await
}

/// Another tab of a browser that signs out has a request on its way, with the cookies the browser had before. It is a guest's by
/// then, though the account couldn't be written to and the cookie of "Remember Me" is good still.
#[laravel::test]
async fn another_tab_doesnt_sign_a_browser_in_that_signed_out() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let _alone = ALONE.lock().await;
    let app = served("signing_tabs").await?;
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let elsewhere = remembered(&app, &ada).await;
        // What makes one such cookie another is the second it is made in.
        sleep(1_100.milliseconds()).await;
        let here = remembered(&app, &ada).await;
        let import = holds(&ada).await?;
        let told = app.post("/admin/logout").with_cookies_from(&here).await;
        assert_told(&told, STILL_REMEMBERED);

        let tabs = [
            app.get("/admin"),
            app.get("/admin/login"),
            app.put("/admin/profile")
                .form([("values[name]", "Late"), ("values[password]", "")]),
        ];
        for tab in tabs {
            let answer = tab.with_cookies_from(&here).await;
            assert!(answer.cookie("remember_web").is_none_or(|cookie| cookie.is_empty()));
            assert!(!is_in(&app, &answer).await, "a tab's answer signs them in");
        }
        assert_eq!(Account::find_or_fail(ada.id).await?.name, "Ada");

        // The others do what the page says of them, and so does whoever signs in here again.
        let elsewhere = elsewhere.cookie("remember_web").expect("it is remembered");
        assert!(is_let_in(&app, &elsewhere).await);
        sleep(1_100.milliseconds()).await;
        let again = remembered(&app, &ada).await;
        assert!(is_let_in(&app, &again.cookie("remember_web").expect("it is remembered")).await);

        import.commit().await
    })
    .await
}

/// The tab's request goes to another copy of the application. It knows of the sign-out where the copies share a cache. Where each
/// has its own, and where the cache is away, nobody is kept out who would be let in without it.
#[laravel::test]
async fn every_copy_knows_who_signed_out_where_they_share_a_cache() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let _alone = ALONE.lock().await;
    for (cache, is_shared) in [("database", true), ("memory", false)] {
        let name = format!("signing_copies_{cache}");
        // They read each other's cookies: 32 bytes, all of them `A`.
        let key = format!("base64:{}=", "QUFB".repeat(10) + "QUE");
        let with = |app: ApplicationBuilder| app.with_envs([("CACHE_STORE", cache), ("APP_KEY", key.as_str())]);
        let app = served_as(&name, "database", with).await?;
        let other = a_copy(&name, "database", with);
        let (here, elsewhere, ada) = app
            .scope(async || {
                let ada = account("Ada", true).await?;
                let elsewhere = remembered(&app, &ada).await;
                sleep(1_100.milliseconds()).await;
                let here = remembered(&app, &ada).await;
                let import = holds(&ada).await?;
                let told = app.post("/admin/logout").with_cookies_from(&here).await;
                assert_told(&told, STILL_REMEMBERED);
                import.commit().await?;

                Ok::<_, laravel::Error>((here, elsewhere, ada))
            })
            .await?;
        other
            .scope(async || {
                let tab = other.get("/admin").with_cookies_from(&here).await;
                assert_eq!(tab.status() == 200, !is_shared, "{cache}: {}", tab.status());

                // The cache goes away: whoever is remembered comes in as without the note, and signs out.
                let elsewhere = elsewhere.cookie("remember_web").expect("it is remembered");
                if is_shared {
                    runs("alter table cache rename to cache_away").await?;
                }
                let page = other.get("/admin").cookie("remember_web", &elsewhere).await;
                assert_eq!(page.status(), 200, "{cache}: {:?}", page.header("location"));
                let import = holds(&ada).await?;
                let in_again = other.get("/admin").cookie("remember_web", &elsewhere).await;
                let told = other.post("/admin/logout").with_cookies_from(&in_again).await;
                assert_told(&told, STILL_REMEMBERED);
                import.commit().await?;

                Ok::<_, laravel::Error>(())
            })
            .await?;
    }

    Ok(())
}

/// How many statements wait for a table at the server.
async fn wait_for_a_table() -> laravel::Result<i64> {
    let waits = if database().0 == "postgres" {
        "select count(*) from pg_stat_activity where datname = current_database() and wait_event_type = 'Lock'"
    } else {
        "select count(*) from information_schema.processlist where db = database() and state like 'Waiting for%lock'"
    };

    Ok(db::default_connection()?.query(waits).scalar().await?.unwrap_or(0))
}

/// Something holds the cache's table while browsers that are remembered come, more of them than there are connections. What
/// is given up here waits on at the server, so there is to be one of it at the most, and nobody's page finds no connection.
#[laravel::test]
async fn a_cache_that_is_held_costs_one_connection() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let _alone = ALONE.lock().await;
    let app = served_as("signing_cache_held", "database", |app| {
        app.with_env("CACHE_STORE", "database")
    })
    .await?;
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let here = remembered(&app, &ada).await;
        let cookie = here.cookie("remember_web").expect("it is remembered");
        let on_postgres = database().0 == "postgres";
        let mut import = db::begin().await?;
        let table = if on_postgres {
            "lock table cache in access exclusive mode"
        } else {
            "lock tables cache write"
        };
        import.scope(async |_| runs(table).await).await?;
        let lines = warned("the cache couldn't be asked who signed out").len();
        for _ in 0..3 {
            let come = join_all((0..2 * CONNECTIONS).map(|_| is_let_in(&app, &cookie)));
            let (came, took, page) = beside(&app, come).await;
            assert!(
                came.iter().all(|is_in| *is_in),
                "nobody is kept out for a cache that says nothing"
            );
            assert!(
                took < 2 * SOON && page < SOON,
                "they took {took:?}, and somebody else's page {page:?}"
            );
        }
        assert_eq!(wait_for_a_table().await?, 1, "one of thirty is asked for still");
        assert_eq!(warned("the cache couldn't be asked who signed out").len(), lines + 1);
        if !on_postgres {
            import.scope(async |_| runs("unlock tables").await).await?;
        }
        import.rollback().await?;

        // It answers again, and is asked again.
        sleep(200.milliseconds()).await;
        let import = holds(&ada).await?;
        let told = app.post("/admin/logout").with_cookies_from(&here).await;
        assert_told(&told, STILL_REMEMBERED);
        assert!(
            !is_let_in(&app, &cookie).await,
            "whoever signed out is out in their other tab too"
        );

        import.commit().await
    })
    .await
}

/// What listens to a sign-out does then: nothing, fail at the database, or never end.
static LISTENERS: AtomicU8 = AtomicU8::new(0);
const FAILS: u8 = 1;
const NEVER_ENDS: u8 = 2;

async fn listens(_: Event<LoggedOut<Account>>) -> laravel::Result<()> {
    match LISTENERS.load(Ordering::SeqCst) {
        FAILS => db::table("no_such_table").count().await.map(drop),
        NEVER_ENDS => std::future::pending().await,
        _ => Ok(()),
    }
}

/// Listeners of the application's hear of a sign-out that is made. One that fails doesn't undo it, and nobody waits for one
/// that never ends.
#[laravel::test]
async fn what_listens_to_a_sign_out_neither_undoes_nor_holds_it() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let _alone = ALONE.lock().await;
    keep_the_log();
    let hears = |app: ApplicationBuilder| {
        app.with_events(|events, _| {
            events.listen_at_dispatch(listens);
        })
    };
    let app = served_as("signing_heard", "memory", hears).await?;
    app.scope(async || {
        let ada = account("Ada", true).await?;
        for (does, lines) in [(FAILS, 1), (NEVER_ENDS, 0)] {
            let elsewhere = remembered(&app, &ada).await;
            let elsewhere = elsewhere.cookie("remember_web").expect("it is remembered");
            let here = enter(&app, "Ada").await;
            warned("");
            LISTENERS.store(does, Ordering::SeqCst);
            let began = Instant::now();
            let answer = app.post("/admin/logout").with_cookies_from(&here).await;
            let took = began.elapsed();
            sleep(200.milliseconds()).await;
            LISTENERS.store(0, Ordering::SeqCst);
            answer.assert_redirect_to("/admin/login");
            assert!(took < SOON, "it took {took:?}");
            assert!(!is_in(&app, &here).await && !is_let_in(&app, &elsewhere).await);
            assert_eq!(warned("A listener for an admin sign-in event failed").len(), lines);
        }

        Ok(())
    })
    .await
}

/// Whoever closes the page as they press is signed out all the same, also while something holds their account.
#[laravel::test]
async fn a_sign_out_goes_on_without_whoever_asked_for_it() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let _alone = ALONE.lock().await;
    let app = served("signing_left").await?;
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let here = remembered(&app, &ada).await;
        let import = holds(&ada).await?;
        let asks = app.post("/admin/logout").with_cookies_from(&here);
        let answer = tokio::time::timeout(Duration::from_millis(100), asks.into_future()).await;
        assert!(answer.is_err(), "they are gone before it is answered");
        sleep(1.second()).await;
        assert!(!is_in(&app, &here).await);

        import.rollback().await
    })
    .await
}

/// The database can't say whose session it is. It ends all the same, with this browser's cookie, and nobody is told that
/// all is well.
#[laravel::test]
async fn a_session_ends_when_the_database_says_nothing() -> laravel::Result<()> {
    let _alone = ALONE.lock().await;
    keep_the_log();
    let app = on_a_database_of_its_own("signing_gone").await?;
    app.scope(async || {
        app.command("migrate --force").await.assert_exit_code(0);
        let ada = account("Ada", true).await?;
        let here = remembered(&app, &ada).await;
        app.get("/admin").with_cookies_from(&here).await.assert_ok();

        runs("alter table accounts rename to accounts_away").await?;
        warned("");
        let answer = app.post("/admin/logout").with_cookies_from(&here).await;
        assert_told(&answer, STILL_REMEMBERED);
        assert!(
            answer
                .headers()
                .get_all("set-cookie")
                .iter()
                .filter_map(|cookie| cookie.to_str().ok())
                .any(|cookie| cookie.starts_with("remember_web=") && cookie.contains("Max-Age=0")),
            "the browser keeps its cookie: {:?}",
            answer.headers()
        );
        assert_eq!(warned("the database didn't say whose session it was").len(), 1);
        runs("alter table accounts_away rename to accounts").await?;

        let session = here.cookie("laravel_session").expect("a session");
        app.get("/admin")
            .cookie("laravel_session", session)
            .await
            .assert_redirect_to("/admin/login");

        Ok(())
    })
    .await
}

/// The same with nothing in the way: by the time it is answered no other browser remembers them.
#[laravel::test(app = common::create)]
async fn signing_out_ends_what_other_browsers_remember(app: Application) -> laravel::Result<()> {
    let ada = account("Ada", true).await?;
    let elsewhere = remembered(&app, &ada).await;
    let elsewhere = elsewhere.cookie("remember_web").expect("it is remembered");
    assert!(is_let_in(&app, &elsewhere).await);
    let here = enter(&app, "Ada").await;
    app.post("/admin/logout")
        .with_cookies_from(&here)
        .await
        .assert_redirect_to("/admin/login");
    assert!(!is_let_in(&app, &elsewhere).await);

    Ok(())
}

/// The first "Remember Me" of an account writes on it. While something holds the account whoever ticks it signs in, and isn't
/// remembered.
#[laravel::test]
async fn signing_in_waits_for_nothing_that_holds_the_account() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let app = served("signing_in").await?;
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let import = holds(&ada).await?;
        // Five at a time is what one client may try.
        let ins = join_all((0..CONNECTIONS).map(|_| remembered(&app, &ada)));
        let (answers, took, page) = beside(&app, ins).await;
        assert!(took < SOON && page < SOON, "they took {took:?}, a page {page:?}");
        for answer in answers {
            answer.assert_redirect_to("/admin");
            assert!(answer.cookie("remember_web").is_none());
            app.get("/admin").with_cookies_from(&answer).await.assert_ok();
        }
        assert!(Account::find_or_fail(ada.id).await?.remember_token.is_none());

        import.commit().await?;
        let remembered = remembered(&app, &ada).await;
        let cookie = remembered.cookie("remember_web").expect("it is remembered");
        assert!(is_let_in(&app, &cookie).await);

        Ok(())
    })
    .await
}

/// A password that was hashed with other rounds is hashed anew as somebody signs in. While something holds the account the
/// old one stays, and the next sign-in does it.
#[laravel::test]
async fn a_password_is_hashed_anew_and_nobody_waits_to_have_it_done() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let app = served("signing_hash").await?;
    app.scope(async || {
        assert!(hash::needs_rehash(OF_OLD));
        let ada = account("Ada", true).await?;
        db::table("accounts")
            .filter(db::col("id").eq(ada.id))
            .update(values! { password: OF_OLD })
            .await?;
        let stored = async || {
            Account::find_or_fail(ada.id)
                .await
                .map(|ada| ada.password.as_str().to_owned())
        };

        let import = holds(&ada).await?;
        let ins = join_all((0..CONNECTIONS).map(|_| enter(&app, "Ada")));
        let (answers, took, page) = beside(&app, ins).await;
        assert!(took < SOON && page < SOON, "they took {took:?}, a page {page:?}");
        for answer in &answers {
            answer.assert_redirect_to("/admin");
            app.get("/admin").with_cookies_from(answer).await.assert_ok();
        }
        assert_eq!(stored().await?, OF_OLD);

        import.commit().await?;
        // At the same moment, too: each finds the hash the first of them made, and every session goes on.
        let answers = join_all((0..CONNECTIONS).map(|_| enter(&app, "Ada"))).await;
        for answer in &answers {
            answer.assert_redirect_to("/admin");
            app.get("/admin").with_cookies_from(answer).await.assert_ok();
        }
        assert!(!hash::needs_rehash(stored().await?));

        Ok(())
    })
    .await
}

/// A new password is set while somebody signs in with the one before it, whose hash is made anew. The new one stays, and the
/// old one lets nobody in.
#[laravel::test]
async fn a_new_password_is_not_undone_by_a_sign_in_with_the_one_before() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let app = served("signing_reset").await?;
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let theirs = || db::table("accounts").filter(db::col("id").eq(ada.id));
        theirs().update(values! { password: OF_OLD }).await?;
        let new = hash::make("another-horse-battery").await?.as_str().to_owned();

        let mut reset = db::begin().await?;
        reset
            .scope(async |_| theirs().update(values! { password: &new }).await)
            .await?;
        let is_set = async {
            sleep(250.milliseconds()).await;
            reset.commit().await
        };
        let (answer, is_set) = join(enter(&app, "Ada"), is_set).await;
        is_set?;
        app.get("/admin")
            .with_cookies_from(&answer)
            .await
            .assert_redirect_to("/admin/login");
        assert_eq!(theirs().value::<String>("password").await?, Some(new));

        Ok(())
    })
    .await
}

/// The same where the sessions are in that database too: neither who it is can be read then, nor their session ended. This
/// browser has forgotten both, and nobody is told that all is well.
#[laravel::test]
async fn a_browser_forgets_a_session_that_cant_be_ended() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let _alone = ALONE.lock().await;
    keep_the_log();
    let app = served_with("signing_dark", "database").await?;
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let here = remembered(&app, &ada).await;
        app.get("/admin").with_cookies_from(&here).await.assert_ok();
        let gone = |answer: &TestResponse, name: &str| {
            let mut cookies = answer.headers().get_all("set-cookie").iter();

            cookies.any(|cookie| {
                let cookie = cookie.to_str().unwrap_or_default();
                cookie.starts_with(&format!("{name}=;")) && cookie.contains("Max-Age=0")
            })
        };

        runs("alter table sessions rename to sessions_away").await?;
        warned("");
        // Another site's page signs nobody out.
        for from in ["cross-site", "same-site", "none"] {
            let answer = app
                .post("/admin/logout")
                .with_cookies_from(&here)
                .header("sec-fetch-site", from)
                .await;
            assert_eq!(answer.status(), 500, "{from}");
            assert!(!gone(&answer, "laravel_session") && !gone(&answer, "remember_web"));
        }
        assert!(warned(FORGOTTEN).is_empty());

        let answer = app
            .post("/admin/logout")
            .with_cookies_from(&here)
            .header("sec-fetch-site", "same-origin")
            .await;
        assert_told(&answer, STILL_VALID);
        assert!(
            gone(&answer, "laravel_session") && gone(&answer, "remember_web"),
            "{:?}",
            answer.headers()
        );
        assert_eq!(warned(FORGOTTEN).len(), 1);
        runs("alter table sessions_away rename to sessions").await?;

        // It is read, and can't be written any more once it is over.
        let here = remembered(&app, &ada).await;
        db::table("sessions")
            .filter(db::col("user_id").is_null())
            .delete()
            .await?;
        runs("alter table sessions add constraint held check (user_id is not null)").await?;
        let answer = app
            .post("/admin/logout")
            .with_cookies_from(&here)
            .header("sec-fetch-site", "same-origin")
            .await;
        assert_told(&answer, STILL_VALID);
        assert!(
            gone(&answer, "laravel_session") && gone(&answer, "remember_web"),
            "{:?}",
            answer.headers()
        );
        assert_eq!(warned(FORGOTTEN).len(), 1);

        Ok(())
    })
    .await
}

/// Every connection is taken, so nobody can say whose session it is. Whoever signs out isn't kept for as long as that lasts.
#[laravel::test]
async fn nobody_waits_long_to_be_signed_out() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let _alone = ALONE.lock().await;
    keep_the_log();
    let app = served_with("signing_full", "database").await?;
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let here = remembered(&app, &ada).await;
        let mut taken = Vec::new();
        for _ in 0..CONNECTIONS {
            taken.push(db::begin().await?);
        }
        warned("");
        let began = Instant::now();
        let answer = app
            .post("/admin/logout")
            .with_cookies_from(&here)
            .header("sec-fetch-site", "same-origin")
            .await;
        let took = began.elapsed();
        assert_told(&answer, STILL_VALID);
        assert!(took < Duration::from_secs(12), "it took {took:?}");
        assert_eq!(warned(FORGOTTEN).len(), 1);
        for one in taken {
            one.rollback().await?;
        }
        // It went on without them, and ends the session as soon as there is a connection again.
        let mut waits = 20;
        while is_in(&app, &here).await {
            waits -= 1;
            assert!(waits > 0, "the session is valid still");
            sleep(100.milliseconds()).await;
        }

        Ok(())
    })
    .await
}

/// The accounts can't be read for a while, and the sessions can. Whoever signs out has their session ended after five
/// seconds, and is told what is left.
#[laravel::test]
async fn a_session_ends_though_nobody_says_whose_it_is() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let _alone = ALONE.lock().await;
    keep_the_log();
    let app = served("signing_silent").await?;
    app.scope(async || {
        account("Ada", true).await?;
        let here = enter(&app, "Ada").await;
        // Whoever changes a table keeps everybody from reading it.
        let mut holds = db::begin().await?;
        let postgres = database().0 == "postgres";
        let locks = if postgres {
            "lock table accounts in access exclusive mode"
        } else {
            "lock tables accounts write"
        };
        holds.scope(async |_| runs(locks).await).await?;
        warned("");
        let began = Instant::now();
        let answer = app.post("/admin/logout").with_cookies_from(&here).await;
        let took = began.elapsed();
        if !postgres {
            holds.scope(async |_| runs("unlock tables").await).await?;
        }
        holds.rollback().await?;
        assert_told(&answer, STILL_REMEMBERED);
        assert!(took < Duration::from_secs(8), "it took {took:?}");
        assert_eq!(warned("the database didn't say whose session it was").len(), 1);
        assert!(!is_in(&app, &here).await);

        Ok(())
    })
    .await
}

/// Who has no session isn't told anything of one, and leaves no line about it.
#[laravel::test]
async fn whoever_has_no_session_leaves_no_line() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let _alone = ALONE.lock().await;
    keep_the_log();
    let app = served_with("signing_stranger", "database").await?;
    app.scope(async || {
        runs("alter table sessions rename to sessions_away").await?;
        warned("");
        for cookie in [None, Some("laravel_session=made-up")] {
            let mut asks = app.post("/admin/logout").header("sec-fetch-site", "same-origin");
            if let Some(cookie) = cookie {
                asks = asks.header("cookie", cookie);
            }
            let answer = asks.await;
            answer.assert_status(500);
            assert!(!answer.text().contains(STILL_VALID));
        }
        assert!(warned(FORGOTTEN).is_empty());

        Ok(())
    })
    .await
}
