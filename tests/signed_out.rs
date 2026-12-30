//! What is left of a sign-in once its holder signed out, in each state a sign-out can find the application in.

mod common;

use std::convert::Infallible;
use std::fmt::Write;
use std::net::SocketAddr;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use common::*;
use futures_util::StreamExt;
use futures_util::future::{join, join_all, ready};
use futures_util::stream::once;
use laravel::auth::Auth;
use laravel::auth::events::{CurrentDeviceLoggedOut, LoggedIn, LoggedOut, UserAuthenticated};
use laravel::db::{self, values};
use laravel::event::Event;
use laravel::prelude::*;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use laravel_http::axum::body::{Body, Bytes};
use laravel_http::axum::extract::ConnectInfo;
use tower::ServiceExt;

const CONNECTIONS: u32 = 5;

/// The log, and what listens, are one for all of them.
static ALONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// What stands in the way of a sign-out.
#[derive(Debug, Clone, Copy, PartialEq)]
enum InTheWay {
    Nothing,
    /// The same for somebody who never ticked "Remember Me".
    NothingToForget,
    AccountHeld,
    AccountsLocked,
    /// The same where the copy that is asked has only so many connections, all of them free.
    AccountHeldInAPoolOf(u32),
    AccountsLockedInAPoolOf(u32),
    /// The accounts can be read, and whoever writes one waits.
    AccountsReadOnly,
    /// The session can be read, and what follows it can't be written.
    SessionsFull,
    SessionsAway,
    SessionsLocked,
    AListenerThatFails,
    AListenerThatPanics,
    AListenerThatHangs,
    /// This copy of the application was started while the cache is away.
    CacheAway,
    /// What the application's listens to is told that somebody is signed in, and hangs.
    AListenerOfWhoIsSignedInThatHangs,
    /// Whoever signs out has the cookie of "Remember Me" and no session.
    OnlyRemembered,
    /// The framework signs them in on the way, and what listens to that hangs.
    OnlyRememberedAndAListenerThatHangs,
    OnlyRememberedAndTheAccountsLocked,
}

impl InTheWay {
    const fn is_only_remembered(self) -> bool {
        matches!(
            self,
            Self::OnlyRemembered | Self::OnlyRememberedAndAListenerThatHangs | Self::OnlyRememberedAndTheAccountsLocked
        )
    }
}

/// Who holds what afterwards. The tab's request came with every cookie the browser had, after the page; what a request
/// changes that was on its way meanwhile, and a tab that asks in the moment between the session's end and the token, are
/// the README's to say.
const LEFT: &str = "\
Nothing: the sign-in page at once, the session over at once, the browser out, its tab out, other browsers out, \
a copy of the session out, a copy of Remember Me out, told LoggedOut
NothingToForget: the sign-in page at once, the session over at once, the browser out, its tab out, \
a copy of the session out, told LoggedOut
AccountHeld: still remembered at once, the session over at once, the browser out, its tab in, other browsers in, \
a copy of the session out, a copy of Remember Me in, told CurrentDeviceLoggedOut
AccountsLocked: still remembered after 5 s, the session over at once, the browser out, its tab in, other browsers in, \
a copy of the session out, a copy of Remember Me in, told nothing
AccountHeldInAPoolOf(1): still remembered at once, the session over at once, the browser out, its tab in, other browsers in, \
a copy of the session out, a copy of Remember Me in, told CurrentDeviceLoggedOut
AccountHeldInAPoolOf(2): still remembered at once, the session over at once, the browser out, its tab in, other browsers in, \
a copy of the session out, a copy of Remember Me in, told CurrentDeviceLoggedOut
AccountsLockedInAPoolOf(1): still remembered after 5 s, the session over at once, the browser out, its tab in, \
other browsers in, a copy of the session out, a copy of Remember Me in, told nothing
AccountsLockedInAPoolOf(2): still remembered after 5 s, the session over at once, the browser out, its tab in, \
other browsers in, a copy of the session out, a copy of Remember Me in, told nothing
AccountsReadOnly: still remembered after 5 s, the session over at once, the browser out, its tab in, other browsers in, \
a copy of the session out, a copy of Remember Me in, told CurrentDeviceLoggedOut
SessionsFull: not sure it is over at once, the session over at once, the browser out, its tab out, other browsers out, \
a copy of the session out, a copy of Remember Me out, told LoggedOut
SessionsAway: not sure it is over at once, the browser out, its tab in, other browsers in, \
a copy of the session in, a copy of Remember Me in, told nothing
SessionsLocked: not sure it is over after 10 s, the browser out, its tab in, other browsers in, \
a copy of the session in, a copy of Remember Me in, told nothing
AListenerThatFails: the sign-in page at once, the session over at once, the browser out, its tab out, other browsers out, \
a copy of the session out, a copy of Remember Me out, told LoggedOut
AListenerThatPanics: the sign-in page at once, the session over at once, the browser out, its tab out, other browsers out, \
a copy of the session out, a copy of Remember Me out, told LoggedOut
AListenerThatHangs: the sign-in page at once, the session over at once, the browser out, its tab out, other browsers out, \
a copy of the session out, a copy of Remember Me out, told LoggedOut
CacheAway: the sign-in page at once, the session over at once, the browser out, its tab out, other browsers out, \
a copy of the session out, a copy of Remember Me out, told LoggedOut
AListenerOfWhoIsSignedInThatHangs: the sign-in page at once, the session over at once, the browser out, its tab out, \
other browsers out, a copy of the session out, a copy of Remember Me out, told LoggedOut
OnlyRemembered: the sign-in page at once, the browser out, other browsers out, \
a copy of Remember Me out, told LoggedIn, LoggedOut
OnlyRememberedAndAListenerThatHangs: still remembered after 5 s, the browser out, other browsers in, \
a copy of Remember Me in, told LoggedIn
OnlyRememberedAndTheAccountsLocked: still remembered after 5 s, the browser out, other browsers in, \
a copy of Remember Me in, told nothing
";

/// The same for somebody who closes the page as they press: no page, and the rest as above.
const LEFT_BEHIND: [InTheWay; 4] = [
    InTheWay::Nothing,
    InTheWay::AccountHeld,
    InTheWay::AccountsLocked,
    InTheWay::AListenerThatHangs,
];

/// What the listeners heard, how many are at it, and whether they fail, hang, or take their time at the database.
static HEARD: Mutex<Vec<&str>> = Mutex::new(Vec::new());
static AT_IT: AtomicUsize = AtomicUsize::new(0);
static AT_ONCE: AtomicUsize = AtomicUsize::new(0);
static LISTENS: AtomicUsize = AtomicUsize::new(0);
static GOES_ON: tokio::sync::Notify = tokio::sync::Notify::const_new();
const FAILS: usize = 1;
const HANGS: usize = 2;
const TAKES_ITS_TIME: usize = 3;
const PANICS: usize = 4;
/// It hangs at what a sign-in tells, and not at what a sign-out does.
const HANGS_AT_A_SIGN_IN: usize = 5;

async fn hears(what: &'static str) -> laravel::Result<()> {
    HEARD.lock().unwrap().push(what);
    match LISTENS.load(Ordering::SeqCst) {
        FAILS => db::table("no_such_table").count().await.map(drop),
        PANICS => panic!("a listener of the application's"),
        HANGS => {
            GOES_ON.notified().await;

            Ok(())
        }
        TAKES_ITS_TIME => {
            AT_ONCE.fetch_max(AT_IT.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
            let sleeps = if database().0 == "postgres" {
                "select pg_sleep(0.15)"
            } else {
                "select sleep(0.15)"
            };
            let slept = runs(sleeps).await;
            AT_IT.fetch_sub(1, Ordering::SeqCst);

            slept
        }
        _ => Ok(()),
    }
}

/// What a sign-in tells, or a request of somebody who is signed in.
async fn hears_of_a_sign_in(what: &'static str) -> laravel::Result<()> {
    HEARD.lock().unwrap().push(what);
    if LISTENS.load(Ordering::SeqCst) == HANGS_AT_A_SIGN_IN {
        GOES_ON.notified().await;
    }

    Ok(())
}

async fn served(name: &str, sessions: &str) -> laravel::Result<Application> {
    on_a_database_of_its_own(name).await?;
    let app = a_copy(name, sessions, "memory");
    app.scope(async || {
        app.command("migrate --force").await.assert_exit_code(0);

        Ok::<_, laravel::Error>(())
    })
    .await?;

    Ok(app)
}

/// One more copy of the application on the database `name`, that keeps its counts in the store `cache`.
fn a_copy(name: &str, sessions: &str, cache: &str) -> Application {
    a_copy_with(name, sessions, cache, if on_a_server() { CONNECTIONS } else { 1 })
}

/// The same, with so many `connections`.
fn a_copy_with(name: &str, sessions: &str, cache: &str, connections: u32) -> Application {
    let url = match database().1.rsplit_once('/') {
        Some((server, _)) if on_a_server() => format!("{server}/{name}"),
        _ => database().1,
    };

    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_env("APP_ENV", "staging")
        // The page of an error that is for developers reads the program's symbols first, which takes a good part of a second,
        // or more beside a build, and these tests look at the clock.
        .with_env("APP_DEBUG", "false")
        // The same for every copy, and as long as a key is.
        .with_env("APP_KEY", format!("base64:{}=", "A".repeat(43)))
        .with_env("APP_URL", HERE)
        .with_env("SESSION_DRIVER", sessions)
        .with_env("CACHE_STORE", cache)
        .with_env("DB_CONNECTION", database().0)
        .with_env("DATABASE_URL", url)
        .with_env("DB_MAX_CONNECTIONS", connections.to_string())
        .with_migrations(migrations())
        .with_auth(|auth, _| {
            auth.session::<laravel::model::Users<Account>>();
        })
        .with_events(|events, _| {
            events.listen_at_dispatch(async |_: Event<LoggedOut<Account>>| hears("LoggedOut").await);
            events.listen_at_dispatch(async |_: Event<CurrentDeviceLoggedOut<Account>>| {
                hears("CurrentDeviceLoggedOut").await
            });
            events.listen_at_dispatch(async |_: Event<UserAuthenticated<Account>>| {
                hears_of_a_sign_in("UserAuthenticated").await
            });
            events.listen_at_dispatch(async |_: Event<LoggedIn<Account>>| hears_of_a_sign_in("LoggedIn").await);
        })
        .with_routing(|routing, _| {
            routing.web(|route| {
                route.get("/slow", slow);
                route.get("/unmarked", async |session: Session| {
                    session.forget("_auth.web.fingerprint");
                });
            });
        })
        .with_providers(|providers| {
            providers.add(otwdesign_admin::service_provider::<Account>());
        })
        .create()
}

/// A page of the application's that has read who is signed in, and takes its time after that.
async fn slow(auth: Auth<Account>, session: Session) -> laravel::Result<String> {
    let who = auth.user().await?.map(|user| user.email).unwrap_or_default();
    session.put("seen", "slow");
    ON_ITS_WAY.notify_one();
    GOES_ON.notified().await;

    Ok(who)
}

static ON_ITS_WAY: tokio::sync::Notify = tokio::sync::Notify::const_new();

async fn enters(app: &Application, account: &Account, remember: bool) -> TestResponse {
    let form = [("email", &*account.email), ("password", PASSWORD)];
    let ticks = remember.then_some(("remember", "1"));
    let answer = app
        .post("/admin/login")
        .form(form.into_iter().chain(ticks).collect::<Vec<_>>())
        .await;
    answer.assert_redirect_to("/admin");

    answer
}

async fn runs(what: &'static str) -> laravel::Result<()> {
    db::default_connection()?.query(what).unprepared().await.map(drop)
}

/// Holds what is `in_the_way` until it is let go of, in a transaction of the application's own where that does it.
async fn stands(in_the_way: InTheWay, account: &Account) -> laravel::Result<Option<db::Transaction<'static>>> {
    let postgres = database().0 == "postgres";
    let locks = |table: &str| {
        let locks = if postgres {
            format!("lock table {table} in access exclusive mode")
        } else {
            format!("lock tables {table} write")
        };

        &*locks.leak()
    };
    let table = match in_the_way {
        InTheWay::AccountHeld | InTheWay::AccountHeldInAPoolOf(_) => None,
        InTheWay::AccountsLocked
        | InTheWay::AccountsLockedInAPoolOf(_)
        | InTheWay::OnlyRememberedAndTheAccountsLocked => Some(locks("accounts")),
        InTheWay::AccountsReadOnly if postgres => Some("lock table accounts in share mode"),
        InTheWay::AccountsReadOnly => Some("lock tables accounts read"),
        InTheWay::SessionsLocked => Some(locks("sessions")),
        InTheWay::SessionsAway => {
            runs("alter table sessions rename to sessions_away").await?;

            return Ok(None);
        }
        InTheWay::CacheAway => {
            runs("alter table cache rename to cache_away").await?;

            return Ok(None);
        }
        InTheWay::SessionsFull => {
            db::table("sessions")
                .filter(db::col("user_id").is_null())
                .delete()
                .await?;
            runs("alter table sessions add constraint full_up check (user_id is not null)").await?;

            return Ok(None);
        }
        _ => return Ok(None),
    };
    let of = db::table("accounts").filter(db::col("id").eq(account.id));
    let mut holds = db::begin().await?;
    holds
        .scope(async |_| match table {
            Some(locks) => runs(locks).await,
            None => of.update(values! { staff: true }).await.map(drop),
        })
        .await?;

    Ok(Some(holds))
}

async fn is_out_of_the_way(in_the_way: InTheWay, holds: Option<db::Transaction<'static>>) -> laravel::Result<()> {
    if let Some(mut holds) = holds {
        let locks_a_row = matches!(in_the_way, InTheWay::AccountHeld | InTheWay::AccountHeldInAPoolOf(_));
        if database().0 != "postgres" && !locks_a_row {
            holds.scope(async |_| runs("unlock tables").await).await?;
        }
        holds.rollback().await?;
    }
    match in_the_way {
        InTheWay::SessionsAway => runs("alter table sessions_away rename to sessions").await,
        InTheWay::SessionsFull => runs("alter table sessions drop constraint full_up").await,
        InTheWay::CacheAway => runs("alter table cache_away rename to cache").await,
        _ => Ok(()),
    }
}

/// How many statements still wait for a lock on the accounts after the second in which the server ends what nobody waits for
/// any more. What the framework asks of the sessions it asks on every page.
async fn left_at_the_server() -> laravel::Result<i64> {
    let asks = if database().0 == "postgres" {
        "select count(*) as many from pg_stat_activity where datname = current_database() and wait_event_type = 'Lock' \
         and query like '%accounts%'"
    } else {
        "select count(*) as many from information_schema.processlist where db = database() and state like 'Waiting for%lock' \
         and info like '%accounts%'"
    };

    let began = Instant::now();
    loop {
        let many: Option<i64> = db::default_connection()?.query(asks).scalar().await?;
        if many == Some(0) || began.elapsed() > Duration::from_millis(1_500) {
            return Ok(many.unwrap_or_default());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// How long it took, to the second.
fn after(took: Duration) -> String {
    match took.as_millis() {
        0..1_500 => "at once".to_owned(),
        millis => format!("after {} s", millis / 1_000),
    }
}

/// Signs somebody out while `in_the_way` stands there, and says who holds what once it doesn't.
async fn signs_out(
    app: &Application,
    account: &Account,
    in_the_way: InTheWay,
    leaves: bool,
) -> laravel::Result<String> {
    let remember = in_the_way != InTheWay::NothingToForget;
    let elsewhere = enters(app, account, remember).await;
    // What makes one such cookie another is the second it is made in.
    tokio::time::sleep(Duration::from_millis(1_100)).await;
    let here = enters(app, account, remember).await;
    let session = here.cookie("laravel_session").expect("a session");
    let holds = stands(in_the_way, account).await?;
    LISTENS.store(
        match in_the_way {
            InTheWay::AListenerThatFails => FAILS,
            InTheWay::AListenerThatPanics => PANICS,
            InTheWay::AListenerThatHangs => HANGS,
            InTheWay::AListenerOfWhoIsSignedInThatHangs | InTheWay::OnlyRememberedAndAListenerThatHangs => {
                HANGS_AT_A_SIGN_IN
            }
            _ => 0,
        },
        Ordering::SeqCst,
    );
    HEARD.lock().unwrap().clear();

    let began = Instant::now();
    let only_remembered = in_the_way.is_only_remembered();
    let is_seen = !only_remembered && !matches!(in_the_way, InTheWay::SessionsAway | InTheWay::SessionsLocked);
    let ends = async {
        while is_seen
            && db::table("sessions")
                .filter(db::col("id").eq(session.clone()))
                .exists()
                .await
                .expect("the sessions can be read")
        {
            assert!(
                began.elapsed() < Duration::from_secs(20),
                "{in_the_way:?}: the session is there still"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        began.elapsed()
    };
    let another = match in_the_way {
        InTheWay::CacheAway => Some(a_copy("signed_out", "database", "database")),
        InTheWay::AccountHeldInAPoolOf(connections) | InTheWay::AccountsLockedInAPoolOf(connections) => {
            Some(a_copy_with("signed_out", "database", "memory", connections))
        }
        _ => None,
    };
    let asked = another.as_ref().unwrap_or(app);
    let asks = asked.post("/admin/logout");
    let asks = if only_remembered {
        asks.cookie("remember_web", here.cookie("remember_web").expect("it is remembered"))
    } else {
        asks.with_cookies_from(&here)
    };
    let asks = asks.into_future();
    let (answer, over) = if leaves {
        let answer = tokio::time::timeout(Duration::from_millis(1), asks).await;
        assert!(answer.is_err(), "they are gone before it is answered");
        let over = ends.await;
        // As long as it goes on without them at the most.
        tokio::time::sleep(Duration::from_secs(if in_the_way == InTheWay::AccountsLocked {
            6
        } else {
            2
        }))
        .await;

        (None, over)
    } else {
        let asks = async { (asks.await, began.elapsed()) };
        let (answer, over) = join(asks, ends).await;

        (Some(answer), over)
    };
    let waits = left_at_the_server().await?;
    is_out_of_the_way(in_the_way, holds).await?;
    let told = HEARD.lock().unwrap().join(", ");
    LISTENS.store(0, Ordering::SeqCst);
    GOES_ON.notify_waiters();

    let mut left = String::new();
    if let Some((answer, took)) = &answer {
        let page = if answer.status() == 302 {
            answer.assert_redirect_to("/admin/login");

            "the sign-in page"
        } else {
            answer.assert_status(503);
            match answer.text() {
                text if text.contains("Your session in this browser is ended.") => "still remembered",
                text if text.contains("it isn't sure that your session is over") => "not sure it is over",
                text => panic!("{text}"),
            }
        };
        write!(left, "{page} {}, ", after(*took)).expect("it is written");
    }
    if is_seen {
        write!(left, "the session over {}, ", after(over)).expect("it is written");
    }
    let mut is_in = async |who: &str, cookies: Vec<(&str, Option<String>)>| {
        let mut page = app.get("/admin");
        for (name, cookie) in cookies {
            if let Some(cookie) = cookie {
                page = page.cookie(name, cookie);
            }
        }
        let is_in = if page.await.status() == 200 { "in" } else { "out" };
        write!(left, "{who} {is_in}, ").expect("it is written");
    };
    let remembered = || here.cookie("remember_web");
    if let Some((answer, _)) = &answer {
        // A cookie that the page says nothing of stays where it is.
        let has = |name: &str| {
            let has = answer.cookie(name).or_else(|| here.cookie(name));

            has.filter(|cookie| !cookie.is_empty())
        };
        let browser = ["laravel_session", "remember_web"].map(|name| (name, has(name)));
        is_in("the browser", browser.into()).await;
    }
    let tab = [
        ("laravel_session", Some(session.clone())),
        ("remember_web", remembered()),
    ];
    // One that has nothing but the cookie of "Remember Me" has no session that its tabs share.
    if !only_remembered {
        is_in("its tab", tab.into()).await;
    }
    if remember {
        is_in(
            "other browsers",
            vec![("remember_web", elsewhere.cookie("remember_web"))],
        )
        .await;
    }
    if !only_remembered {
        is_in("a copy of the session", vec![("laravel_session", Some(session))]).await;
    }
    if remember {
        is_in("a copy of Remember Me", vec![("remember_web", remembered())]).await;
    }
    write!(left, "told {}", if told.is_empty() { "nothing" } else { &told }).expect("it is written");
    if waits > 0 && !only_remembered {
        write!(left, ", {waits} left at the server").expect("it is written");
    }

    Ok(left)
}

/// Each state, by who holds what afterwards. The session ends first and in the same way wherever it can be reached; what a
/// browser remembers ends when the account can be written to at that moment.
#[laravel::test]
async fn who_holds_what_after_a_sign_out() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let _alone = ALONE.lock().await;
    let app = served("signed_out", "database").await?;
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let bea = account("Bea", true).await?;
        let mut left = String::new();
        for in_the_way in [
            InTheWay::Nothing,
            InTheWay::NothingToForget,
            InTheWay::AccountHeld,
            InTheWay::AccountsLocked,
            InTheWay::AccountHeldInAPoolOf(1),
            InTheWay::AccountHeldInAPoolOf(2),
            InTheWay::AccountsLockedInAPoolOf(1),
            InTheWay::AccountsLockedInAPoolOf(2),
            InTheWay::AccountsReadOnly,
            InTheWay::SessionsFull,
            InTheWay::SessionsAway,
            InTheWay::SessionsLocked,
            InTheWay::AListenerThatFails,
            InTheWay::AListenerThatPanics,
            InTheWay::AListenerThatHangs,
            InTheWay::CacheAway,
            InTheWay::AListenerOfWhoIsSignedInThatHangs,
            InTheWay::OnlyRemembered,
            InTheWay::OnlyRememberedAndAListenerThatHangs,
            InTheWay::OnlyRememberedAndTheAccountsLocked,
        ] {
            let who = if in_the_way == InTheWay::NothingToForget {
                &bea
            } else {
                &ada
            };
            let one = signs_out(&app, who, in_the_way, false).await?;
            writeln!(left, "{in_the_way:?}: {one}").expect("it is written");
            // Nothing of it holds a connection any more.
            let mut free = Vec::new();
            for _ in 0..CONNECTIONS {
                let one = tokio::time::timeout(Duration::from_secs(1), db::begin()).await;
                free.push(one.unwrap_or_else(|_| panic!("{in_the_way:?} keeps a connection"))?);
            }
            join_all(free.into_iter().map(db::Transaction::rollback)).await;
        }
        // MariaDB says at once that a table isn't to be had, as the others say of a row.
        let read_only = "AccountsReadOnly: still remembered after 5 s";
        let on_mariadb = LEFT.replace(read_only, "AccountsReadOnly: still remembered at once");
        assert_eq!(left, if database().0 == "mariadb" { &on_mariadb } else { LEFT });

        // Whoever closes the page as they press leaves the same.
        for in_the_way in LEFT_BEHIND {
            let one = signs_out(&app, &ada, in_the_way, true).await?;
            let line = LEFT
                .lines()
                .find_map(|line| line.strip_prefix(&format!("{in_the_way:?}: ")));
            let line = line.expect("it is a state of the table");
            let (_, rest) = line.split_once(", ").expect("the page comes first");
            assert_eq!(one, rest.replace("the browser out, ", ""), "{in_the_way:?}");
        }

        Ok(())
    })
    .await
}

/// The sessions answer late, and the accounts not at all, or whoever writes one waits. The ten seconds are for all of it:
/// whoever signed out is answered then, and nothing that it asked for holds a connection much longer.
#[laravel::test]
async fn all_of_a_sign_out_has_ten_seconds() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let _alone = ALONE.lock().await;
    let app = served("signed_out_late", "database").await?;
    app.scope(async || {
        let ada = account("Ada", true).await?;
        for in_the_way in [InTheWay::AccountsLocked, InTheWay::AccountsReadOnly] {
            let here = enters(&app, &ada, true).await;
            let accounts = stands(in_the_way, &ada).await?;
            let sessions = stands(InTheWay::SessionsLocked, &ada).await?;
            let asks = async {
                let began = Instant::now();
                let answer = app.post("/admin/logout").with_cookies_from(&here).await;

                (answer, began.elapsed())
            };
            let lets_go = async {
                tokio::time::sleep(Duration::from_secs(7)).await;

                is_out_of_the_way(InTheWay::SessionsLocked, sessions).await
            };
            let ((answer, took), let_go) = join(asks, lets_go).await;
            let_go?;
            let is_told_at_once = in_the_way == InTheWay::AccountsReadOnly && database().0 == "mariadb";
            let from = if is_told_at_once { 7_000 } else { 8_500 };
            assert!((from..10_500).contains(&took.as_millis()), "{in_the_way:?}: {took:?}");
            answer.assert_status(503);
            let said = answer.text();
            assert!(said.contains("Your session in this browser is ended."), "{said}");
            // One of them holds the accounts.
            let mut free = Vec::new();
            for _ in 1..CONNECTIONS {
                let one = tokio::time::timeout(Duration::from_millis(1_500), db::begin()).await;
                free.push(one.unwrap_or_else(|_| panic!("{in_the_way:?}: it keeps a connection"))?);
            }
            join_all(free.into_iter().map(db::Transaction::rollback)).await;
            assert_eq!(left_at_the_server().await?, 0, "{in_the_way:?}");
            is_out_of_the_way(in_the_way, accounts).await?;
        }

        Ok(())
    })
    .await
}

/// The session can't be ended for a moment. Nothing is written on the account before it is over, and nothing asks for a
/// connection that the session's end may need.
#[laravel::test]
async fn the_account_is_not_asked_for_before_the_session_is_over() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let _alone = ALONE.lock().await;
    let app = served("signed_out_first", "database").await?;
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let here = enters(&app, &ada, true).await;
        let token = async || {
            let of = db::table("accounts").filter(db::col("id").eq(ada.id));

            of.value::<String>("remember_token").await
        };
        let before = token().await?;
        let postgres = database().0 == "postgres";
        let mut holds = db::begin().await?;
        let locks = if postgres {
            "lock table sessions in share mode"
        } else {
            "lock tables sessions read"
        };
        holds.scope(async |_| runs(locks).await).await?;

        let asks = async { app.post("/admin/logout").with_cookies_from(&here).await };
        let meanwhile = async {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let meanwhile = token().await?;
            // The one that holds the sessions, the one that waits for them, and the rest is free.
            let mut free = Vec::new();
            for _ in 2..CONNECTIONS {
                let one = tokio::time::timeout(Duration::from_millis(500), db::begin()).await;
                free.push(one.expect("the sign-out has one connection")?);
            }
            join_all(free.into_iter().map(db::Transaction::rollback)).await;
            if !postgres {
                holds.scope(async |_| runs("unlock tables").await).await?;
            }
            holds.rollback().await?;

            Ok::<_, laravel::Error>(meanwhile)
        };
        let (answer, meanwhile) = join(asks, meanwhile).await;
        assert_eq!(
            meanwhile?, before,
            "the account was written to while the session was there"
        );
        answer.assert_redirect_to("/admin/login");
        assert_ne!(token().await?, before);

        Ok(())
    })
    .await
}

/// A page that is on its way as its reader signs out, and that writes in their session, brings back neither the session nor
/// what the browser remembered.
#[laravel::test]
async fn a_page_on_its_way_brings_no_session_back() -> laravel::Result<()> {
    let _alone = ALONE.lock().await;
    for sessions in ["memory", "database"] {
        let app = served("signed_out_page", sessions).await?;
        app.scope(async || {
            let ada = account("Ada", true).await?;
            for remember in [false, true] {
                let here = enters(&app, &ada, remember).await;
                let page = async { app.get("/slow").with_cookies_from(&here).await };
                let leaves = async {
                    ON_ITS_WAY.notified().await;
                    let answer = app.post("/admin/logout").with_cookies_from(&here).await;
                    GOES_ON.notify_waiters();

                    answer
                };
                let (page, answer) = join(page, leaves).await;
                assert_eq!(page.text(), "ada@example.test", "it was let in before");
                answer.assert_redirect_to("/admin/login");
                for from in [&here, &page] {
                    app.get("/admin")
                        .with_cookies_from(from)
                        .await
                        .assert_redirect_to("/admin/login");
                }
            }

            Ok::<_, laravel::Error>(())
        })
        .await?;
    }

    Ok(())
}

/// The page that says who may still be signed in, followed as it is printed, with a copy of the cookies in use all the while.
#[laravel::test]
async fn what_came_in_meanwhile_stays_until_a_new_password() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let _alone = ALONE.lock().await;
    let app = served("signed_out_meanwhile", "database").await?;
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let here = enters(&app, &ada, true).await;
        let remembered = here.cookie("remember_web").expect("it is remembered");
        let by_the_copy = || app.get("/admin").cookie("remember_web", remembered.clone());

        let held = stands(InTheWay::AccountHeld, &ada).await?;
        let answer = app.post("/admin/logout").with_cookies_from(&here).await;
        answer.assert_status(503);
        for says in [
            "Sign in and out again in a few minutes and none remembers you.",
            "only a new password ends that.",
        ] {
            assert!(answer.text().contains(says), "{}", answer.text());
        }
        let came_in = by_the_copy().await;
        came_in.assert_ok();
        is_out_of_the_way(InTheWay::AccountHeld, held).await?;

        let again = enters(&app, &ada, true).await;
        app.post("/admin/logout")
            .with_cookies_from(&again)
            .await
            .assert_redirect_to("/admin/login");
        by_the_copy().await.assert_redirect_to("/admin/login");
        let its_session = async || app.get("/admin").with_cookies_from(&came_in).await;
        its_session().await.assert_ok();

        let password = laravel::hash::make("another-password-altogether").await?;
        let of = db::table("accounts").filter(db::col("id").eq(ada.id));
        of.update(values! { password: password }).await?;
        its_session().await.assert_redirect_to("/admin/login");

        Ok(())
    })
    .await
}

/// A session from before a new password is nobody's any more. Whoever has the cookie of one left ends that, and makes no
/// browser of its owner's forget them.
#[laravel::test]
async fn a_session_from_before_a_new_password_signs_nobody_else_out() -> laravel::Result<()> {
    let _alone = ALONE.lock().await;
    let app = served("signed_out_outdated", "database").await?;
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let outdated = enters(&app, &ada, true).await;
        let password = laravel::hash::make("another-password-altogether").await?;
        let of = db::table("accounts").filter(db::col("id").eq(ada.id));
        of.update(values! { password: password }).await?;
        let form = [
            ("email", &*ada.email),
            ("password", "another-password-altogether"),
            ("remember", "1"),
        ];
        let here = app.post("/admin/login").form(form.to_vec()).await;
        here.assert_redirect_to("/admin");
        let remembered = here.cookie("remember_web").expect("it is remembered");

        HEARD.lock().unwrap().clear();
        app.post("/admin/logout")
            .with_cookies_from(&outdated)
            .await
            .assert_redirect_to("/admin/login");
        until(|| !HEARD.lock().unwrap().is_empty()).await;
        assert_eq!(*HEARD.lock().unwrap(), ["CurrentDeviceLoggedOut"]);
        app.get("/admin").with_cookies_from(&here).await.assert_ok();
        app.get("/admin").cookie("remember_web", remembered).await.assert_ok();
        let left = db::table("sessions").filter(db::col("user_id").eq(ada.id.to_string()));
        // That of the browser that is signed in, and the one that "Remember Me" began.
        assert_eq!(left.count().await?, 2);

        Ok(())
    })
    .await
}

/// A session that doesn't say with which password it began ends as any other. Whose it was isn't believed then, and whoever
/// signed out is told what is left.
#[laravel::test]
async fn a_session_that_does_not_say_its_password_ends_and_the_page_says_what_is_left() -> laravel::Result<()> {
    let _alone = ALONE.lock().await;
    let app = served("signed_out_unmarked", "database").await?;
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let here = enters(&app, &ada, true).await;
        let remembered = here.cookie("remember_web").expect("it is remembered");
        app.get("/unmarked").with_cookies_from(&here).await.assert_ok();

        let answer = app.post("/admin/logout").with_cookies_from(&here).await;
        answer.assert_status(503);
        assert!(answer.text().contains("remember"), "{}", answer.text());
        assert_eq!(
            db::table("sessions")
                .filter(db::col("user_id").eq(ada.id.to_string()))
                .count()
                .await?,
            0
        );
        app.get("/admin").cookie("remember_web", remembered).await.assert_ok();

        Ok(())
    })
    .await
}

/// Somebody sends one sign-out many times at once, and what listens to it takes its time at the database: more of them than
/// there are connections. One is listened to at a time, so that a stranger's page finds a connection. Whoever finds the
/// account held by another of the same is told nothing that isn't so.
#[laravel::test]
async fn many_sign_outs_at_once_leave_the_pages_their_connections() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let _alone = ALONE.lock().await;
    let app = served("signed_out_at_once", "database").await?;
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let many = 4 * CONNECTIONS;
        for remember in [false, true] {
            let mut tabs = Vec::new();
            for _ in 0..many {
                tabs.push(enters(&app, &ada, remember).await);
            }
            for (what, from) in [
                ("one session", vec![&tabs[0]; many as usize]),
                ("a session each", tabs.iter().skip(1).collect()),
            ] {
                HEARD.lock().unwrap().clear();
                AT_ONCE.store(0, Ordering::SeqCst);
                LISTENS.store(TAKES_ITS_TIME, Ordering::SeqCst);
                let outs = join_all(
                    from.iter()
                        .map(|tab| async { app.post("/admin/logout").with_cookies_from(tab).await }),
                );
                let page = async {
                    let mut slowest = Duration::ZERO;
                    for _ in 0..10 {
                        tokio::time::sleep(Duration::from_millis(100)).await;
                        let began = Instant::now();
                        app.get("/admin/login").await.assert_ok();
                        slowest = slowest.max(began.elapsed());
                    }

                    slowest
                };
                let (answers, page) = join(outs, page).await;
                for answer in answers {
                    answer.assert_redirect_to("/admin/login");
                }
                assert!(page < Duration::from_millis(300), "{what}: a page took {page:?}");
                while AT_IT.load(Ordering::SeqCst) > 0 {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                LISTENS.store(0, Ordering::SeqCst);
                assert_eq!(AT_ONCE.load(Ordering::SeqCst), 1, "{what}: how many listened at once");
                if what == "a session each" {
                    // The rest of them are quick now.
                    tokio::time::sleep(Duration::from_millis(500)).await;
                    assert_eq!(HEARD.lock().unwrap().len(), from.len(), "each is told of");
                }
            }
        }

        Ok(())
    })
    .await
}

/// The account is held for as long as it is asked for, and by then another sign-out wrote what this one had to: no browser
/// remembers them, and the page says nothing else.
#[laravel::test]
async fn a_sign_out_that_another_was_quicker_than_is_one() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let _alone = ALONE.lock().await;
    let app = served("signed_out_twice", "database").await?;
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let of = || db::table("accounts").filter(db::col("id").eq(ada.id));
        let here = enters(&app, &ada, true).await;
        let mut quicker = db::begin().await?;
        quicker
            .scope(async |_| of().update(values! { remember_token: "another's" }).await.map(drop))
            .await?;
        let asks = async { app.post("/admin/logout").with_cookies_from(&here).await };
        // Something else waits for the account, and has it as soon as the other is through with it.
        let mut next = db::begin().await?;
        let holds = async {
            next.scope(async |_| of().update(values! { staff: true }).await.map(drop))
                .await?;
            tokio::time::sleep(Duration::from_millis(1_500)).await;

            next.rollback().await
        };
        let is_through = async {
            tokio::time::sleep(Duration::from_millis(200)).await;

            quicker.commit().await
        };
        let ((answer, held), through) = join(join(asks, holds), is_through).await;
        through?;
        held?;
        answer.assert_redirect_to("/admin/login");

        Ok(())
    })
    .await
}

/// What listens may never end. It is given up after as long as a request may take, and the next is told then. Whoever signs
/// out many times meanwhile fills a line of their own, and somebody else is told of. It asks nothing of a database, so one kind
/// of them is enough.
#[laravel::test]
async fn a_listener_that_hangs_is_given_up_and_a_persons_line_behind_it_has_an_end() -> laravel::Result<()> {
    if database().0 != "postgres" {
        return Ok(());
    }
    let _alone = ALONE.lock().await;
    keep_the_log();
    let app = served("signed_out_hangs", "memory").await?;
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let bea = account("Bea", true).await?;
        let mut browsers = Vec::new();
        for _ in 0..120 {
            browsers.push(enters(&app, &ada, false).await);
        }
        let beas = enters(&app, &bea, false).await;
        let leaves = async |here: &TestResponse| {
            let began = Instant::now();
            let answer = app.post("/admin/logout").with_cookies_from(here).await;
            answer.assert_redirect_to("/admin/login");
            assert!(began.elapsed() < Duration::from_secs(1), "nobody waits for it");
        };
        HEARD.lock().unwrap().clear();
        warned("");
        LISTENS.store(HANGS, Ordering::SeqCst);
        leaves(&browsers[0]).await;
        let hangs_since = Instant::now();
        until(|| told_of() == 1).await;
        LISTENS.store(0, Ordering::SeqCst);

        // Thirty of hers wait behind it, and the next ones aren't told of: the log says whose they were.
        let untold = || warned("who listens wasn't told of a sign-in event, or not to the end");
        for here in &browsers[1..31] {
            leaves(here).await;
        }
        assert_eq!(untold(), Vec::<String>::new());
        for here in &browsers[31..] {
            leaves(here).await;
        }
        let of_hers = untold();
        assert_eq!(of_hers.len(), browsers.len() - 31, "{of_hers:?}");
        for one in of_hers {
            assert!(
                one.contains("LoggedOut") && one.contains(&format!("user=\"{}\"", ada.id)),
                "{one}"
            );
        }
        leaves(&beas).await;
        assert_eq!(untold(), Vec::<String>::new());

        until(|| told_of() == 32).await;
        let gave_up = hangs_since.elapsed().as_secs();
        assert!((29..35).contains(&gave_up), "{gave_up}");
        assert_eq!(warned("took over 30 seconds").len(), 1);
        let after = enters(&app, &ada, false).await;
        leaves(&after).await;
        until(|| told_of() == 33).await;

        Ok(())
    })
    .await
}

/// How many sign-outs were listened to.
fn told_of() -> usize {
    HEARD
        .lock()
        .unwrap()
        .iter()
        .filter(|what| **what == "LoggedOut")
        .count()
}

/// Waits until something is so, and no longer than it can take here.
async fn until(is_so: impl Fn() -> bool) {
    let began = Instant::now();
    while !is_so() {
        assert!(began.elapsed() < Duration::from_secs(40), "it never came to that");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// The application's address, and what a browser says of a form that one of the site's own pages sends.
const HERE: &str = "http://here.test";
const OURS: [(&str, &str); 2] = [("origin", HERE), ("sec-fetch-site", "same-origin")];

/// Signs out by a form whose rest never comes, or by one that is whole, and says what it is answered.
async fn signs_out_by(
    app: &Application,
    kind: &str,
    form: (&'static str, bool),
    from: &[(&str, &str)],
    cookies: String,
) -> u16 {
    let (begins, is_whole) = form;
    let rest = async move {
        if !is_whole {
            std::future::pending::<()>().await;
        }

        ""
    };
    let pieces = once(ready(begins)).chain(once(rest));
    let mut request = laravel_http::axum::http::Request::post(format!("{HERE}/admin/logout"))
        .header("host", "here.test")
        .header("content-type", kind)
        .header("cookie", cookies);
    for (name, says) in from {
        request = request.header(*name, *says);
    }
    let mut request = request
        .body(Body::from_stream(
            pieces.map(|piece| Ok::<_, Infallible>(Bytes::from(piece))),
        ))
        .expect("the request is well formed");
    request
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 0))));

    app.clone()
        .into_router()
        .oneshot(request)
        .await
        .unwrap_or_else(|never| match never {})
        .status()
        .as_u16()
}

/// The cookies a browser sends after `answer`: all of them, or that of "Remember Me" alone.
fn cookies(answer: &TestResponse, remembered_alone: bool) -> String {
    let set = answer.headers().get_all("set-cookie").iter();
    let pairs = set.filter_map(|cookie| cookie.to_str().ok()?.split(';').next());

    pairs
        .filter(|pair| !remembered_alone || pair.starts_with("remember_web="))
        .collect::<Vec<_>>()
        .join("; ")
}

const JSON: &str = "application/json";
const A_FORM: &str = "application/x-www-form-urlencoded";
/// More than is read of a form that nobody asks for.
const TOO_LONG: &str = match std::str::from_utf8(&[b' '; 16 * 1024 + 1]) {
    Ok(form) => form,
    Err(_) => panic!("spaces are text"),
};
/// The framework looks for this field before it reads a session, and goes on once it has it.
const PARTS: &str = "multipart/form-data; boundary=xx";
const THE_FIRST_PART: &str = "--xx\r\nContent-Disposition: form-data; name=\"_method\"\r\n\r\nPOST\r\n\
                              --xx\r\nContent-Disposition: form-data; name=\"a\"\r\n\r\n";

/// Signing out takes nothing of what is sent with it. A form that never ends keeps nobody signed in, and a stranger who
/// sends one has no line in the log for it.
#[laravel::test]
async fn signing_out_waits_for_no_form() -> laravel::Result<()> {
    let _alone = ALONE.lock().await;
    keep_the_log();
    let app = served("signed_out_form", "memory").await?;
    app.scope(async || {
        let ada = account("Ada", true).await?;
        for (kind, begins, status) in [
            (JSON, "{\"a\":", 302),
            (A_FORM, "a=", 302),
            // One with files in it is refused by its kind, as at every address that takes none.
            (PARTS, THE_FIRST_PART, 415),
        ] {
            let here = enters(&app, &ada, false).await;
            let stranger = app.get("/admin/login").await;
            warned("");
            for browser in [&here, &stranger] {
                let began = Instant::now();
                let answer = signs_out_by(&app, kind, (begins, false), &OURS, cookies(browser, false)).await;
                assert_eq!(answer, status, "{kind}");
                assert!(began.elapsed() < Duration::from_secs(5), "{kind}");
            }
            assert_eq!(warned("Admin sign-out"), Vec::<String>::new());
            let page = app.get("/admin").with_cookies_from(&here).await;
            assert_eq!(page.status() == 302, status == 302, "{kind}");
        }

        Ok(())
    })
    .await
}

/// Only the answer waits for a form that is still on its way, and nothing is held meanwhile: the session is over, and the one
/// connection there is answers others. It doesn't wait for a form that is longer than anybody reads.
#[laravel::test]
async fn the_session_is_over_while_the_answer_waits_for_the_form() -> laravel::Result<()> {
    let _alone = ALONE.lock().await;
    let name = "signed_out_waits";
    let app = served(name, "database").await?;
    let app = if on_a_server() {
        a_copy_with(name, "database", "memory", 1)
    } else {
        app
    };
    app.scope(async || {
        let ada = account("Ada", true).await?;
        // A machine that is busy with other work may take longer to sign out than the answer waits. It is asked again then.
        for _ in 0..5 {
            let here = enters(&app, &ada, true).await;
            let began = Instant::now();
            let answer = async {
                let status = signs_out_by(&app, JSON, ("{", false), &OURS, cookies(&here, false)).await;

                (status, began.elapsed())
            };
            let is_out = async {
                while app.get("/admin").with_cookies_from(&here).await.status() != 302 {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }

                began.elapsed()
            };
            let ((status, answered), out) = join(answer, is_out).await;
            assert_eq!(status, 302);
            assert!(answered >= Duration::from_secs(1), "{answered:?}");
            let began = Instant::now();
            let too_long = (TOO_LONG, false);
            assert_eq!(signs_out_by(&app, JSON, too_long, &OURS, String::new()).await, 302);
            if out < Duration::from_millis(500) && began.elapsed() < Duration::from_millis(500) {
                return Ok(());
            }
        }

        panic!("the session was over only when the answer came, or a form that is too long was waited for");
    })
    .await
}

/// A browser says where a form comes from. This site's own signs out, also where the session is over that its token is of;
/// another site's signs nobody out, nor does one of which nothing is said.
#[laravel::test]
async fn a_sign_out_goes_by_where_the_browser_says_it_comes_from() -> laravel::Result<()> {
    let _alone = ALONE.lock().await;
    let app = served("signed_out_from", "memory").await?;
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let elsewhere = [("origin", "http://elsewhere.test")];
        for (from, is_out) in [(&OURS[..1], true), (&elsewhere, false), (&[], false)] {
            let here = enters(&app, &ada, true).await;
            // The first by the cookie of "Remember Me" alone, the second with a session.
            for remembered_alone in [true, false] {
                let cookies = cookies(&here, remembered_alone);
                let answer = signs_out_by(&app, A_FORM, ("a=b", true), from, cookies).await;
                assert_eq!(answer == 302, is_out, "{from:?}, {remembered_alone}: {answer}");
            }
            let page = app.get("/admin").with_cookies_from(&here).await;
            assert_eq!(page.status() == 302, is_out, "{from:?}");
        }

        Ok(())
    })
    .await
}

/// Whoever has nothing but the cookie of "Remember Me" signs out by it: no browser remembers them after that, and the session
/// that the framework began for them on the way is over.
#[laravel::test]
async fn whoever_is_only_remembered_signs_out() -> laravel::Result<()> {
    let _alone = ALONE.lock().await;
    let app = served("signed_out_remembered", "memory").await?;
    app.scope(async || {
        let ada = account("Ada", true).await?;
        for has_a_strangers_session in [false, true] {
            let here = enters(&app, &ada, true).await;
            let remembered = here.cookie("remember_web").expect("it is remembered");
            let mut out = app.post("/admin/logout").cookie("remember_web", &remembered);
            if has_a_strangers_session {
                let strangers = app.get("/admin/login").await;
                out = out.cookie(
                    "laravel_session",
                    strangers.cookie("laravel_session").expect("a session"),
                );
            }
            let out = out.await;
            out.assert_redirect_to("/admin/login");
            let session = out.cookie("laravel_session").expect("a session");
            let page = app.get("/admin").cookie("laravel_session", session).await;
            page.assert_redirect_to("/admin/login");
            let page = app.get("/admin").cookie("remember_web", &remembered).await;
            page.assert_redirect_to("/admin/login");
        }

        Ok(())
    })
    .await
}
