//! Signing in and out while something else holds the account: an import of the application's, or a transaction that deletes
//! somebody. Nobody waits for it, and what couldn't be written on the account is written once it is through. Only a server
//! shows it, with connections of the test's own.

mod common;

use std::time::{Duration, Instant};

use common::*;
use futures_util::future::{join, join_all};
use laravel::db::{self, values};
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
    on_a_database_of_its_own(name).await?;
    let (connection, url) = database();
    let (server, _) = url.rsplit_once('/').expect("the address names a database");
    let app = Application::configure()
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
        .create();
    app.scope(async || {
        app.command("migrate --force").await.assert_exit_code(0);

        Ok::<_, laravel::Error>(())
    })
    .await?;

    Ok(app)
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

async fn renames(what: &'static str) -> laravel::Result<()> {
    db::default_connection()?.query(what).update().await.map(drop)
}

/// What the log says when nothing but the browser's cookies could be ended.
const FORGOTTEN: &str = "the session couldn't be ended. This browser was told to forget it";

/// What whoever signs out is told while other browsers may still be signed in.
fn assert_only_here(answer: &TestResponse) {
    answer.assert_status(503);
    let body = answer.text();
    assert!(
        body.contains("You are signed out in this browser. Other browsers that remember you may still be signed in")
    );
    // Drawn as for a guest: nothing of the admin's is shown to whoever has just left it.
    assert!(
        body.contains(r#""menu":[],"user":null"#) && body.contains(r#""clearHistory":true"#),
        "{body}"
    );
}

/// Somebody signs out in more tabs than the application has connections. Each session ends at once and they are told what is
/// left, and the other browsers that remember a sign-in of theirs are signed out as soon as whatever held the account is
/// through.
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
        let outs = join_all(
            tabs.iter()
                .map(|tab| async { app.post("/admin/logout").with_cookies_from(tab).await }),
        );
        let (answers, took, page) = beside(&app, outs).await;
        assert!(took < SOON && page < SOON, "they took {took:?}, a page {page:?}");
        for (tab, answer) in tabs.iter().zip(answers) {
            assert_only_here(&answer);
            app.get("/admin")
                .with_cookies_from(tab)
                .await
                .assert_redirect_to("/admin/login");
        }
        assert!(is_let_in(&app, &elsewhere).await, "nothing is written on it yet");

        import.commit().await?;
        let mut waits = 100;
        while is_let_in(&app, &elsewhere).await {
            waits -= 1;
            assert!(waits > 0, "the other browser is signed in still");
            sleep(100.milliseconds()).await;
        }
        sleep(200.milliseconds()).await;

        Ok(())
    })
    .await
}

/// The same for longer than it is tried for. The log says so, and what whoever signed out was told helps.
#[laravel::test]
async fn a_sign_out_that_is_never_written_is_said() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let _alone = ALONE.lock().await;
    keep_the_log();
    let app = served("signing_never").await?;
    app.scope(async || {
        let ada = account("Una", true).await?;
        let elsewhere = remembered(&app, &ada).await;
        let elsewhere = elsewhere.cookie("remember_web").expect("it is remembered");
        let import = holds(&ada).await?;
        let here = remembered(&app, &ada).await;
        logged("");
        let answer = app.post("/admin/logout").with_cookies_from(&here).await;
        assert_only_here(&answer);
        assert_eq!(warned("stay signed in until a line says that it was written").len(), 1);

        goes_by(Duration::from_secs(61 * 60)).await;
        sleep(1.second()).await;
        assert_eq!(warned("it was never written on the account").len(), 1);
        import.commit().await?;
        sleep(1.second()).await;
        assert!(is_let_in(&app, &elsewhere).await, "nobody tries it any more");

        let again = enter(&app, "Una").await;
        app.post("/admin/logout")
            .with_cookies_from(&again)
            .await
            .assert_redirect_to("/admin/login");
        assert!(!is_let_in(&app, &elsewhere).await);

        Ok(())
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

        renames("alter table accounts rename to accounts_away").await?;
        warned("");
        let answer = app.post("/admin/logout").with_cookies_from(&here).await;
        assert_only_here(&answer);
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
        renames("alter table accounts_away rename to accounts").await?;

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

        renames("alter table sessions rename to sessions_away").await?;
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
        assert_only_here(&answer);
        assert!(
            gone(&answer, "laravel_session") && gone(&answer, "remember_web"),
            "{:?}",
            answer.headers()
        );
        assert_eq!(warned(FORGOTTEN).len(), 1);
        renames("alter table sessions_away rename to sessions").await?;

        // It is read, and can't be written any more once it is over.
        let here = remembered(&app, &ada).await;
        db::table("sessions")
            .filter(db::col("user_id").is_null())
            .delete()
            .await?;
        renames("alter table sessions add constraint held check (user_id is not null)").await?;
        let answer = app
            .post("/admin/logout")
            .with_cookies_from(&here)
            .header("sec-fetch-site", "same-origin")
            .await;
        assert_only_here(&answer);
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
        assert_only_here(&answer);
        assert!(took < Duration::from_secs(12), "it took {took:?}");
        assert_eq!(warned(FORGOTTEN).len(), 1);
        for one in taken {
            one.rollback().await?;
        }

        Ok(())
    })
    .await
}
