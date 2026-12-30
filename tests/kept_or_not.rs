//! What becomes of a change when the answer to its commit is lost, or never comes: nobody can say whether it
//! was made, so whoever asked is told that, and the log names it. The database is reached through something
//! that lets everything by but that one answer. It is told on the servers, since SQLite has no way to lose one.

mod common;

use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::*;
use laravel::db::{self, AssertSqlSafe, col, values};
use laravel::event::Event;
use laravel::foundation::ApplicationBuilder;
use laravel::model::Updated;
use laravel::prelude::*;
use laravel::task::{sleep, spawn};
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use otwdesign_admin::{Access, NotKnown, RegistersAdmin, change_within, made_within, transaction_within, tried_within};

/// What becomes of the next message that says the words it is told of.
const PASSES: u8 = 0;
/// It reaches the server, and its answer nobody.
const LOSES: u8 = 1;
/// It doesn't get there, and nothing on its connection does after that.
const SWALLOWS: u8 = 2;
/// It doesn't get there, and from then on nothing does on any connection, new ones included.
const DARK: u8 = 3;
/// It gets there, and what the server says on any connection is a little late.
const LATE: u8 = 4;
/// It gets there with a letter changed, which the server has no sense for.
const SPOILS: u8 = 5;

/// Stands in front of the database server.
struct Line {
    port: u16,
    does: AtomicU8,
    at: Mutex<&'static str>,
    /// How many of those messages it lets by first.
    after: AtomicU8,
    is_dark: AtomicBool,
    is_late: AtomicBool,
}

impl Line {
    fn to(server: String) -> Arc<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
        let line = Arc::new(Self {
            port: listener.local_addr().expect("its address").port(),
            does: AtomicU8::new(PASSES),
            at: Mutex::new("COMMIT"),
            after: AtomicU8::new(0),
            is_dark: AtomicBool::new(false),
            is_late: AtomicBool::new(false),
        });
        let ours = Arc::clone(&line);
        std::thread::spawn(move || {
            for client in listener.incoming().flatten() {
                let Ok(server) = TcpStream::connect(&server) else {
                    continue;
                };
                let (from_client, to_client) = (client.try_clone().expect("a copy"), client);
                let (from_server, to_server) = (server.try_clone().expect("a copy"), server);
                let (there, back) = (Arc::clone(&ours), Arc::clone(&ours));
                std::thread::spawn(move || there.carries(from_client, to_server, true));
                std::thread::spawn(move || back.carries(from_server, to_client, false));
            }
        });

        line
    }

    /// `does` it at the next message that says `words`, and lets everything by from now until then.
    fn at(&self, words: &'static str, does: u8) {
        self.is_dark.store(false, Ordering::SeqCst);
        self.is_late.store(false, Ordering::SeqCst);
        *self.at.lock().unwrap() = words;
        self.does.store(does, Ordering::SeqCst);
    }

    fn is_told(&self, message: &[u8]) -> u8 {
        let words = self.at.lock().unwrap().as_bytes();
        let is_it = message.windows(words.len()).any(|said| said == words);
        let one_less = |after: u8| after.checked_sub(1);
        if is_it
            && self
                .after
                .try_update(Ordering::SeqCst, Ordering::SeqCst, one_less)
                .is_err()
        {
            self.does.swap(PASSES, Ordering::SeqCst)
        } else {
            PASSES
        }
    }

    fn carries(&self, mut from: TcpStream, mut to: TcpStream, is_the_client: bool) {
        let mut held = vec![0; 1 << 16];
        while let Ok(read) = from.read(&mut held) {
            if read == 0 {
                // A network that is silent doesn't tell that the other end is gone, either.
                while self.is_dark.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(20));
                }
                break;
            }
            let does = if is_the_client {
                self.is_told(&held[..read])
            } else {
                PASSES
            };
            match does {
                SWALLOWS => {
                    let words = *self.at.lock().unwrap();
                    // Until the line is told of something else.
                    while *self.at.lock().unwrap() == words {
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    break;
                }
                // Nobody hears what the server says to it.
                LOSES => drop(from.shutdown(Shutdown::Both)),
                DARK => self.is_dark.store(true, Ordering::SeqCst),
                LATE => self.is_late.store(true, Ordering::SeqCst),
                SPOILS => {
                    let words = self.at.lock().unwrap().as_bytes();
                    let at = held[..read].windows(words.len()).position(|said| said == words);
                    held[at.expect("it says them")] = b'X';
                }
                _ => {}
            }
            if !is_the_client && self.is_late.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(300));
            }
            while self.is_dark.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(20));
            }
            if to.write_all(&held[..read]).is_err() {
                break;
            }
            if does == LOSES {
                std::thread::sleep(Duration::from_millis(500));
                break;
            }
        }
        let _ = to.shutdown(Shutdown::Both);
    }
}

/// The log is the whole program's.
static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Two copies of an application on a database of their own, `name`: one reaches it through a line, with as many
/// connections as it is told, and the other as it is. No test of the framework's is round what they do, as in an
/// application that is served.
async fn on_a_line(
    name: &'static str,
    connections: u8,
    test: impl AsyncFnOnce(&Line, &Application, &Application) -> laravel::Result<()>,
) -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let _alone = ONE_AT_A_TIME.lock().await;
    let (connection, url) = database();
    let there = served(&connection, &url).create();
    there
        .scope(async || {
            run(format!("drop database if exists {name}")).await?;

            run(format!("create database {name}")).await
        })
        .await?;
    let (user, rest) = url
        .split_once("://")
        .and_then(|(_, rest)| rest.split_once('@'))
        .expect("a user");
    let host = rest.split('/').next().expect("a host");
    let line = Line::to(host.to_owned());
    let plain = if connection == "postgres" {
        "sslmode=disable"
    } else {
        "ssl-mode=DISABLED"
    };
    let copy = |host: &str| {
        served(&connection, &format!("{connection}://{user}@{host}/{name}?{plain}"))
            .with_env("DB_MAX_CONNECTIONS", connections.to_string())
            .with_migrations(migrations())
            .with_auth(|auth, _| {
                auth.session::<laravel::model::Users<Account>>();
            })
            .with_providers(|providers| {
                providers.add(otwdesign_admin::service_provider::<Account>());
            })
            .with_events(|events, _| {
                events.listen_at_dispatch(waits_for_another);
            })
            .with_services(|app| {
                app.admin().routes(|route| {
                    route.post("/renames/{id}/{name}", renames);
                });
            })
            .with_routing(|routing, _| {
                routing.web(|route| {
                    route.get("/healthy", async || {
                        if otwdesign_admin::silent_connections() > 0 {
                            laravel::abort!(503);
                        }

                        Ok::<_, laravel::Error>("Up")
                    });
                });
            })
            .create()
    };
    let (through, beside) = (copy(&format!("127.0.0.1:{}", line.port)), copy(host));
    let told = through.scope(async || test(&line, &through, &beside).await).await;
    line.at("nothing", PASSES);
    for app in [&through, &beside] {
        app.scope(async || {
            db::manager().shutdown().await;
            Ok::<_, laravel::Error>(())
        })
        .await?;
    }
    there
        .scope(async || run(format!("drop database if exists {name}")).await)
        .await?;

    told
}

/// A change of a package's, made for whoever asked.
async fn renames(Params((id, name)): Params<(i64, String)>, request: Request) -> laravel::Result<&'static str> {
    let access = Access::of(&request).expect("an address of the admin's");
    let renamed = access.made_within(5, async |_| {
        let account = db::table("accounts").filter(col("id").eq(id));

        account.update(db::values! { name: &name }).await
    });

    let renamed = renamed
        .await?
        .said(|_, kept| tracing::info!(id, kept, "Renames: one was made"));
    if name == "Again" {
        // Whatever became of that one: the next never comes to its end.
        access
            .made_within(1, async |_| std::future::pending::<laravel::Result<()>>().await)
            .await
            .map(drop)?;
    }
    renamed?;

    Ok("Renamed")
}

fn served(connection: &str, url: &str) -> ApplicationBuilder {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_env("APP_ENV", "staging")
        .with_env("DB_CONNECTION", connection)
        .with_env("DATABASE_URL", url)
}

async fn run(sql: String) -> laravel::Result<()> {
    db::default_connection()?
        .query(AssertSqlSafe(sql))
        .unprepared()
        .await
        .map(drop)
}

fn theirs(id: i64) -> db::Builder {
    db::table("accounts").filter(col("id").eq(id))
}

async fn named(id: i64) -> laravel::Result<String> {
    Ok(theirs(id).value("name").await?.expect("the row"))
}

async fn is_called(id: i64, name: &'static str) -> laravel::Result<()> {
    theirs(id).update(values! { name: name }).await?;

    Ok(())
}

/// A new password set from the console: whoever ran it hears that nobody knows, and what to do. The log has a line that
/// names them.
#[laravel::test]
async fn a_password_from_the_console_whose_answer_is_lost_is_set_once_more() -> laravel::Result<()> {
    keep_the_log();
    on_a_line("admin_kept_password", 10, async |line, app, _| {
        app.command("migrate --force").await.assert_exit_code(0);
        let ada = account("Ada", true).await?;
        let first = format!("Choose a new password for ada@example.test (user {})", ada.id);
        let sets = async || {
            let again = "The same password again";
            let ran = app
                .command("admin:new-password ada@example.test")
                .expects_password(&first, "set from the console")
                .expects_password(again, "set from the console")
                .await;
            let said = format!("{} {}", ran.output(), ran.error_output());

            (ran.exit_code(), said.split_whitespace().collect::<Vec<_>>().join(" "))
        };
        logged("");
        line.at("COMMIT", LOSES);
        let (ended, said) = sets().await;
        assert_eq!(ended, 1, "{said}");
        assert!(
            said.contains("didn't say whether the new password was kept. Run this again"),
            "{said}"
        );
        let lines = logged("password");
        assert!(
            lines
                .iter()
                .any(|line| line.contains(&ada.id.to_string()) && line.contains("isn't known")),
            "{lines:?}"
        );
        line.at("nothing", PASSES);
        assert!(is_set(app).await, "it was kept, and only the answer was lost");

        let (ended, said) = sets().await;
        assert_eq!(ended, 0, "what it says to do works: {said}");
        assert!(is_set(app).await);

        Ok(())
    })
    .await
}

/// Whether Ada signs in with the password that came from the console.
async fn is_set(app: &Application) -> bool {
    let form = [("email", "ada@example.test"), ("password", "set from the console")];

    app.post("/admin/login").form(form).await.header("location") == Some("/admin")
}

#[laravel::test]
async fn a_change_whose_answer_is_lost_is_told_as_one_that_may_have_been_made() -> laravel::Result<()> {
    keep_the_log();
    on_a_line("admin_kept_or_not", 10, async |line, app, _| {
        let connection = database().0;
        app.command("migrate --force").await.assert_exit_code(0);
        account("Ada", true).await?;
        let ben = account_as("Ben", "editor").await?;
        let session = enter(app, "Ada").await;
        for (does_it, name, is_made) in [(LOSES, "Ben Two", true), (SWALLOWS, "Ben Three", false)] {
            logged("");
            line.at("COMMIT", does_it);
            let begun = Instant::now();
            let id = ben.id;
            let answer = change_within(1, is_called(id, name))
                .await
                .expect_err("nobody can say that it was made");
            // PostgreSQL ends the connection with a word of its own at its limit, and from 17 on that word says that
            // the change is undone.
            let is_known = !answer.is::<NotKnown>();
            assert!(
                !is_known || (connection == "postgres" && !is_made),
                "{name}: {answer:#}"
            );
            assert_eq!(answer.status().as_u16(), if is_known { 500 } else { 504 });
            assert!(begun.elapsed() < Duration::from_secs(9), "{:?}", begun.elapsed());
            // Whatever became of it, it holds nothing any more.
            let free = laravel::task::timeout(4.seconds(), theirs(id).update(values! { name: db::raw!("name") }));
            free.await
                .map_err(|_| laravel::Error::msg(format!("{name}: the row is held still")))??;
            assert_eq!(named(id).await? == name, is_made, "{name}");
        }

        // On the admin's own screens: an error for whoever saved, and a line that says which one it is about.
        for (does_it, name) in [(LOSES, "Ben Four"), (SWALLOWS, "Ben Five")] {
            logged("");
            line.at("COMMIT", does_it);
            let saved = app
                .put(format!("/admin/users/{}/edit", ben.id))
                .header("x-inertia", "true")
                .header("x-inertia-version", admin_version(app).await)
                .with_cookies_from(&session)
                .form([
                    ("values[name]", name),
                    ("values[email]", ben.email.as_str()),
                    ("values[password]", ""),
                    ("values[role]", "editor"),
                ])
                .await;
            assert_eq!(saved.status().as_u16(), 504, "{name}");
            // The page says so, and keeps what was typed.
            assert_eq!(
                saved.json(),
                serde_json::json!({
                    "message": "The database did not say whether this was done. Look how it stands now before you send it \
                                again.",
                    "nothing_changed": false,
                }),
                "{name}"
            );
            let lines = logged("a user was changed");
            assert_eq!(lines.len(), 1, "{name}: {lines:?}");
            assert!(
                lines[0].contains("not known") && lines[0].contains(&ben.id.to_string()),
                "{lines:?}"
            );
        }
        assert_eq!(
            named(ben.id).await?,
            "Ben Four",
            "the first was made, and the second was not"
        );

        // One that may have been made counts as made for what comes after it.
        line.at("COMMIT", LOSES);
        let both = app
            .post(format!("/admin/renames/{}/Again", ben.id))
            .header("accept", "application/json")
            .with_cookies_from(&session)
            .await;
        assert_eq!(
            both.json(),
            serde_json::json!({
                "message": "This took too long and was given up after a part of it was done. Look how it stands now before you \
                            send it again.",
                "nothing_changed": false,
            })
        );

        Ok(())
    })
    .await
}

/// What the application does as somebody is changed, inside the change: it asks a service that takes its time, and then
/// for a row that something else has. It is on its way for nearly as long as a change may be, and begins the longest
/// wait there is in its last moment.
async fn waits_for_another(event: Event<Updated<Account>>) -> laravel::Result<()> {
    if event.model.name == "Slow" {
        sleep(4_500.milliseconds()).await;
        looks_at_nobody().await?;
        db::table("accounts")
            .filter(col("name").eq("Cara"))
            .update(values! { name: "Never" })
            .await?;
    }

    Ok(())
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

/// Changes to users and roles go one after another behind a lock. One that has it and is given up in the middle of a
/// statement holds it until the server ends that, since nothing here ends anything at the server: and whoever waits,
/// waits for longer than that.
#[laravel::test]
async fn whoever_waits_for_the_lock_outlasts_whoever_has_it() -> laravel::Result<()> {
    on_a_line("admin_who_waits", 10, async |_, app, beside| {
        app.command("migrate --force").await.assert_exit_code(0);
        account("Ada", true).await?;
        account("Eve", true).await?;
        let (ben, dan) = (account_as("Ben", "editor").await?, account_as("Dan", "editor").await?);
        let cara = account_as("Cara", "editor").await?.id;
        let adas = enter(app, "Ada").await;
        let eves = beside.scope(async || enter(beside, "Eve").await).await;
        let saves = async |app: &Application, session: &TestResponse, who: &Account, name: &str| {
            app.put(format!("/admin/users/{}/edit", who.id))
                .with_cookies_from(session)
                .form([
                    ("values[name]", name),
                    ("values[email]", who.email.as_str()),
                    ("values[password]", ""),
                    ("values[role]", "editor"),
                ])
                .await
        };
        let (lets_go, waits) = tokio::sync::oneshot::channel::<()>();
        let (has_it, had) = tokio::sync::oneshot::channel::<()>();
        let outside = spawn(db::transaction(async move |_| {
            theirs(cara).lock_for_update().value::<i64>("id").await?;
            let _ = has_it.send(());
            let _ = waits.await;

            Ok(())
        }));
        had.await.expect("the row is held");

        let begun = Instant::now();
        let given_up = async { (saves(app, &adas, &ben, "Slow").await, begun.elapsed()) };
        let waits_for_it = async {
            sleep(500.milliseconds()).await;
            let saved = beside.scope(async || saves(beside, &eves, &dan, "Dan Two").await).await;

            (saved, begun.elapsed())
        };
        let ((slow, told), (saved, waited)) = tokio::join!(given_up, waits_for_it);
        eprintln!(
            "{}: given up after {told:?}, the next one made after {waited:?}",
            database().0
        );
        assert_eq!(slow.status().as_u16(), 504);
        assert!(told < Duration::from_secs(9), "{told:?}");
        saved.assert_redirect();
        assert!(waited < Duration::from_secs(13), "{waited:?}");
        assert_eq!(
            (named(ben.id).await?, named(dan.id).await?),
            ("Ben".to_owned(), "Dan Two".to_owned())
        );

        let _ = lets_go.send(());
        outside.await??;
        sleep(1.seconds()).await;
        assert_eq!(named(cara).await?, "Cara", "what was given up isn't made later");

        Ok(())
    })
    .await
}

/// Ada gives Ben, an editor, another name on the Users screen.
async fn is_renamed(app: &Application, session: &TestResponse, ben: &Account) -> TestResponse {
    app.put(format!("/admin/users/{}/edit", ben.id))
        .with_cookies_from(session)
        .form([
            ("values[name]", "Ben Two"),
            ("values[email]", ben.email.as_str()),
            ("values[password]", ""),
            ("values[role]", "editor"),
        ])
        .await
}

/// Whoever has the lock tells the server so, and the five seconds that they have run from the lock and not from the
/// server's answer to that.
#[laravel::test]
async fn the_time_behind_the_lock_runs_while_the_server_is_told_of_it() -> laravel::Result<()> {
    on_a_line("admin_told_of_the_lock", 10, async |line, app, _| {
        app.command("migrate --force").await.assert_exit_code(0);
        account("Ada", true).await?;
        let ben = account_as("Ben", "editor").await?;
        let session = enter(app, "Ada").await;
        // It is told of its limits as the change begins, and again behind the lock.
        line.after.store(1, Ordering::SeqCst);
        let words = if database().0 == "postgres" {
            "statement_timeout"
        } else {
            "set session"
        };
        line.at(words, SWALLOWS);
        let begun = Instant::now();
        let saved = is_renamed(app, &session, &ben).await;
        let told = begun.elapsed();
        assert_eq!(line.does.load(Ordering::SeqCst), PASSES, "the server was told of it");
        assert_eq!(saved.status().as_u16(), 504);
        assert!(told < Duration::from_secs(9), "{told:?}");
        line.at("nothing", PASSES);
        assert_eq!(named(ben.id).await?, "Ben");

        Ok(())
    })
    .await
}

/// A server that refuses to be told how long the change behind the lock lasts holds nothing to it: the change is not
/// made.
#[laravel::test]
async fn no_change_is_made_behind_the_lock_that_the_server_was_not_told_of() -> laravel::Result<()> {
    on_a_line("admin_not_told_of_the_lock", 10, async |line, app, _| {
        app.command("migrate --force").await.assert_exit_code(0);
        account("Ada", true).await?;
        let ben = account_as("Ben", "editor").await?;
        let session = enter(app, "Ada").await;
        let is_postgres = database().0 == "postgres";
        // The others begin the word for the change itself in the same way.
        line.after.store((!is_postgres).into(), Ordering::SeqCst);
        line.at(if is_postgres { "select case when" } else { "set session" }, SPOILS);
        is_renamed(app, &session, &ben).await.assert_status(500);
        assert_eq!(line.does.load(Ordering::SeqCst), PASSES, "the server was told of it");
        assert_eq!(named(ben.id).await?, "Ben");

        Ok(())
    })
    .await
}

/// A session of MySQL's or MariaDB's is told what it had before, once a change is kept. When the network falls silent
/// at that, whoever made the change is told that it is made, in the time that a change has.
#[laravel::test]
async fn whoever_made_a_change_does_not_wait_for_what_comes_after_it() -> laravel::Result<()> {
    on_a_line("admin_silent_after_it", 10, async |line, app, _| {
        if database().0 == "postgres" {
            return Ok(());
        }
        app.command("migrate --force").await.assert_exit_code(0);
        let id = account("Ada", true).await?.id;
        logged_elsewhere();
        line.after.store(1, Ordering::SeqCst);
        // Of one connection that is silent the server's own limit tells here, which ends it.
        line.at("set session", DARK);
        let begun = Instant::now();
        let change = change_within(1, async move { is_called(id, "Ada Two").await });
        let answer = laravel::task::timeout(20.seconds(), change).await;
        let waited = begun.elapsed();
        assert_eq!(line.does.load(Ordering::SeqCst), PASSES, "it was told");
        assert!(matches!(answer, Ok(Ok(()))), "{answer:?}");
        assert!(waited < Duration::from_secs(4), "{waited:?}");
        assert_eq!(logged_elsewhere(), 1, "the log says that nothing was begun after it");
        line.at("nothing", PASSES);
        assert_eq!(named(id).await?, "Ada Two");

        Ok(())
    })
    .await
}

/// The network goes silent as a change is to be kept, or undone: nobody can end it from here, and the server lets go
/// of what it holds by itself, as it does at any other moment.
#[laravel::test]
async fn what_a_change_held_is_free_when_the_network_is_silent_at_its_end() -> laravel::Result<()> {
    on_a_line("admin_silent_at_the_end", 10, async |line, app, beside| {
        app.command("migrate --force").await.assert_exit_code(0);
        let id = account("Ada", true).await?.id;
        for words in ["COMMIT", "ROLLBACK"] {
            line.at(words, DARK);
            let change = spawn(change_within(1, async move {
                is_called(id, "Ada Two").await?;
                if words == "ROLLBACK" {
                    return Err(laravel::Error::msg("refused"));
                }

                Ok(())
            }));
            let begun = Instant::now();
            while !line.is_dark.load(Ordering::SeqCst) {
                assert!(begun.elapsed() < Duration::from_secs(5), "{words} was never sent");
                sleep(20.milliseconds()).await;
            }
            let free = beside
                .scope(async || {
                    laravel::task::timeout(5.seconds(), theirs(id).update(values! { name: db::raw!("name") })).await
                })
                .await;
            assert!(free.is_ok(), "at {words} the row is held still, five seconds later");
            free??;
            beside
                .scope(async || {
                    assert_eq!(named(id).await?, "Ada", "at {words}");
                    Ok::<_, laravel::Error>(())
                })
                .await?;
            let answer = laravel::task::timeout(10.seconds(), change).await;
            let answer = answer.map_err(|_| laravel::Error::msg(format!("{words}: whoever asked waits still")))?;
            let answer = answer?.expect_err("it was not made");
            assert_eq!(answer.is::<NotKnown>(), words == "COMMIT", "{words}: {answer:#}");
            line.at("nothing", PASSES);
        }

        Ok(())
    })
    .await
}

/// One that is made again from its start where another change was in its way isn't made again where it may be there already.
#[laravel::test]
async fn a_change_that_may_have_been_made_is_not_tried_again() -> laravel::Result<()> {
    on_a_line("admin_tried_once", 10, async |line, app, _| {
        app.command("migrate --force").await.assert_exit_code(0);
        let id = account("Ada", true).await?.id;
        line.at("COMMIT", LOSES);
        let marked = tried_within(8, async |_| {
            theirs(id)
                .update(values! { name: db::raw!("concat(name, ' and')") })
                .await
        });
        let answer = marked
            .await?
            .said(|_, kept| assert_eq!(kept, Some("not known: the database did not say")));
        assert!(answer.expect_err("nobody can say it").is::<NotKnown>());
        assert_eq!(named(id).await?, "Ada and");

        Ok(())
    })
    .await
}

/// SQLite waits to keep a change until nobody reads the file any more, where that has a journal of the old kind.
/// Whoever asked is told that nobody knows, and it is made once the reader is through.
#[test]
fn a_change_that_sqlite_is_not_through_with_is_told_as_one_that_may_have_been_made() -> laravel::Result<()> {
    sqlite_is_not_through_with(async || {
        change_within(2, async { db::table("notes").update(values! { n: 1 }).await.map(drop) }).await
    })
}

/// And it is made that once.
#[test]
fn a_change_that_sqlite_is_not_through_with_is_not_tried_again() -> laravel::Result<()> {
    sqlite_is_not_through_with(async || {
        let made = tried_within(2, async |_| {
            db::table("notes").update(values! { n: db::raw!("n + 1") }).await
        });

        made.await?.said(|_, _| ()).map(drop)
    })
}

fn sqlite_is_not_through_with(change: impl AsyncFn() -> laravel::Result<()>) -> laravel::Result<()> {
    static ONE_FILE: Mutex<()> = Mutex::new(());
    if on_a_server() {
        return Ok(());
    }
    let _alone = ONE_FILE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let file = std::env::temp_dir().join(format!("admin-kept-{}.sqlite", std::process::id()));
    let _ = std::fs::remove_file(&file);
    let copy = || {
        let url = format!(
            "sqlite://{}?mode=rwc&journal_mode=delete&busy_timeout=30000",
            file.display()
        );

        served("sqlite", &url).with_env("DB_MAX_CONNECTIONS", "1").create()
    };
    let told = tokio::runtime::Runtime::new()?.block_on(async {
        let (writes, reads) = (copy(), copy());
        writes
            .scope(async || {
                run("create table notes (id integer primary key, n integer not null)".to_owned()).await?;

                run("insert into notes values (1, 0)".to_owned()).await
            })
            .await?;
        let n = async || db::table("notes").value::<i64>("n").await;
        let (is_read, waits) = tokio::sync::oneshot::channel();
        let (let_go, until) = tokio::sync::oneshot::channel::<()>();
        let reader = async {
            reads
                .scope(async || {
                    // The framework's own transaction would keep the other from beginning.
                    run("begin deferred".to_owned()).await?;
                    n().await?;
                    let _ = is_read.send(());
                    let _ = until.await;

                    run("commit".to_owned()).await
                })
                .await
        };
        let writer = writes.scope(async || {
            let _ = waits.await;
            let begun = Instant::now();
            let answer = change().await.expect_err("nobody can say that it was made");
            assert!(answer.is::<NotKnown>(), "{answer:#}");
            assert!(begun.elapsed() < Duration::from_secs(9), "{:?}", begun.elapsed());
            let _ = let_go.send(());
            while n().await? != Some(1) {
                assert!(begun.elapsed() < Duration::from_secs(15), "it is made in the end");
                sleep(50.milliseconds()).await;
            }

            Ok::<_, laravel::Error>(())
        });
        let (read, wrote) = tokio::join!(reader, writer);
        read?;

        wrote
    });
    let _ = std::fs::remove_file(&file);

    told
}

/// The clock runs out just as the server has been told a change's limits: the connection has its own again all the
/// same.
#[laravel::test]
async fn a_connection_keeps_no_limit_of_a_change_that_was_never_begun() -> laravel::Result<()> {
    on_a_line("admin_told_too_late", 1, async |line, _, _| {
        if database().0 == "postgres" {
            return Ok(());
        }
        let limits = async || {
            db::default_connection()?
                .query("select concat_ws(' ', @@innodb_lock_wait_timeout, @@lock_wait_timeout, @@wait_timeout)")
                .select_one_as::<(String,)>()
                .await
        };
        let had = limits().await?;
        line.at("set session", LATE);
        // The answer is there, and the only thread is somebody else's until the second is over.
        let blocks = spawn(async {
            sleep(200.milliseconds()).await;
            std::thread::sleep(Duration::from_millis(1_500));
        });
        let answer = change_within(1, async { Ok(()) }).await;
        assert!(answer.is_err(), "it came too late");
        blocks.await?;
        line.at("nothing", PASSES);
        assert_eq!(limits().await?, had);

        Ok(())
    })
    .await
}

/// A statement of the change failed, and the change went on as if it hadn't. PostgreSQL answers the wish to keep that
/// with a yes, and undoes it.
#[laravel::test]
async fn a_change_that_hides_an_error_is_told_as_the_database_has_it() -> laravel::Result<()> {
    on_a_line("admin_hides_an_error", 10, async |_, app, _| {
        app.command("migrate --force").await.assert_exit_code(0);
        let id = account("Ada", true).await?.id;
        let answer = change_within(5, async move {
            is_called(id, "Ada Two").await?;
            let twice = db::table("accounts").insert(values! { id: id, name: "Twice", email: "twice@example.test" });
            assert!(twice.await.is_err());

            Ok(())
        })
        .await;
        let is_made = named(id).await? == "Ada Two";
        assert_eq!(answer.is_ok(), is_made, "{answer:?}");
        assert_eq!(is_made, database().0 != "postgres");

        Ok(())
    })
    .await
}

/// Whoever waits for a change is stopped as the database is asked to keep it, as an application that is told to stop
/// does at the end of its time. Nobody is left to write the change's own line, so there is one that says so.
#[laravel::test]
async fn a_change_nobody_waits_for_as_it_is_kept_leaves_a_line() -> laravel::Result<()> {
    keep_the_log();
    on_a_line("admin_nobody_waits", 10, async |line, app, _| {
        app.command("migrate --force").await.assert_exit_code(0);
        let id = account("Ada", true).await?.id;
        logged("");
        line.at("COMMIT", SWALLOWS);
        let change = spawn(async move { made_within(5, async |_| is_called(id, "Ada Two").await).await.map(drop) });
        let begun = Instant::now();
        while line.does.load(Ordering::SeqCst) != PASSES {
            assert!(begun.elapsed() < Duration::from_secs(5), "it was never asked");
            sleep(20.milliseconds()).await;
        }
        change.abort();
        assert!(change.await.is_err());
        let lines = logged("its own line is missing");
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains("look whether it was made"), "{lines:?}");

        Ok(())
    })
    .await
}

/// What the framework ends a transaction with that has nothing in it any more, as it is sent, so that no other words
/// are taken for it.
fn the_frameworks_own_commit() -> &'static str {
    if database().0 == "postgres" {
        "COMMIT\0"
    } else {
        "\u{7}\0\0\0\u{3}COMMIT"
    }
}

/// Once a change is kept the framework ends an empty transaction in its place. Whatever becomes of that, the change is
/// made and told as made, and where what the application does after it isn't begun, the log says so.
#[laravel::test]
async fn what_the_framework_cannot_end_is_said() -> laravel::Result<()> {
    keep_the_log();
    on_a_line("admin_ends_nothing", 10, async |line, app, _| {
        app.command("migrate --force").await.assert_exit_code(0);
        // Before PostgreSQL 12 the admin asks in the same words, just before.
        let asks_alike = database().0 == "postgres" && the_admin_asks_in_the_same_words().await?;
        let id = account("Ada", true).await?.id;
        let is_healthy = async || app.get("/healthy").await.status().as_u16();
        for (does, name, said) in [(LOSES, "Lost", ""), (SWALLOWS, "Silent", "own COMMIT after it")] {
            assert_eq!(is_healthy().await, 200, "{name}");
            logged("");
            logged_elsewhere();
            let heard = Arc::new(AtomicBool::new(false));
            let hears = Arc::clone(&heard);
            line.after.store(asks_alike.into(), Ordering::SeqCst);
            line.at(the_frameworks_own_commit(), does);
            let answer = change_within(5, async move {
                db::after_commit(move || async move {
                    hears.store(true, Ordering::SeqCst);

                    Ok(())
                })
                .await?;

                is_called(id, name).await
            });
            answer.await?;
            assert_eq!(line.does.load(Ordering::SeqCst), PASSES, "{name}: it was asked");
            assert_eq!(named(id).await?, name);
            assert!(!heard.load(Ordering::SeqCst), "{name}");
            let lines = logged("");
            if said.is_empty() {
                assert_eq!(
                    (lines, logged_elsewhere()),
                    (vec![], 1),
                    "{name}: the error is reported"
                );
            } else {
                assert!(lines.len() == 1 && lines[0].contains(said), "{name}: {lines:?}");
                assert_eq!(is_healthy().await, 503, "{name}");
            }
        }
        // The network ends the connection at last.
        line.at("nothing", PASSES);
        let from = Instant::now();
        while is_healthy().await != 200 {
            assert!(from.elapsed() < Duration::from_secs(5), "it is gone");
            sleep(50.milliseconds()).await;
        }

        Ok(())
    })
    .await
}

/// As many of one person's changes as go at a time are kept, and their connections fall silent at that end. They are made,
/// and the next one of theirs isn't kept waiting for a network.
#[laravel::test]
async fn a_connection_that_falls_silent_after_a_change_keeps_no_turn() -> laravel::Result<()> {
    on_a_line("admin_silent_turns", 10, async |line, app, _| {
        app.command("migrate --force").await.assert_exit_code(0);
        if database().0 == "postgres" && the_admin_asks_in_the_same_words().await? {
            return Ok(());
        }
        let id = account("Ada", true).await?.id;
        let session = enter(app, "Ada").await;
        let renames = async |name: &str| {
            app.post(format!("/admin/renames/{id}/{name}"))
                .with_cookies_from(&session)
                .await
        };
        // One begins once the one before it is silent.
        let after = async |many: usize| {
            for _ in 0..many {
                sleep(20.milliseconds()).await;
                while line.does.load(Ordering::SeqCst) != PASSES {
                    sleep(5.milliseconds()).await;
                }
                line.at(the_frameworks_own_commit(), SWALLOWS);
            }
        };
        line.at(the_frameworks_own_commit(), SWALLOWS);
        let one = async |nth: usize| {
            sleep((i64::try_from(nth).unwrap() * 700).milliseconds()).await;

            renames(&format!("Silent-{nth}")).await
        };
        let next = async {
            sleep(2_500.milliseconds()).await;
            assert_eq!(line.does.load(Ordering::SeqCst), PASSES, "all three are silent");
            let began = Instant::now();
            renames("Next").await.assert_ok();

            began.elapsed()
        };
        let (first, second, third, (), took) = tokio::join!(one(0), one(1), one(2), after(2), next);
        assert!(took < Duration::from_secs(2), "it waited for them: {took:?}");
        for made in [first, second, third] {
            made.assert_ok();
        }
        assert_eq!(otwdesign_admin::silent_connections(), 3);
        assert_eq!(named(id).await?, "Next");

        Ok(())
    })
    .await
}

/// Before PostgreSQL 12 the admin has a change kept in the words the framework has.
async fn the_admin_asks_in_the_same_words() -> laravel::Result<bool> {
    let version = "select current_setting('server_version_num')::int < 120000";
    let asked: Option<(bool,)> = db::default_connection()?.query(version).select_one_as().await?;

    Ok(asked.is_some_and(|(is_old,)| is_old))
}

/// A package that ends the transaction itself has its change kept there and then. Whoever asked isn't told that
/// nothing was made.
#[laravel::test]
async fn a_change_that_commits_itself_is_not_told_as_undone() -> laravel::Result<()> {
    on_a_line("admin_commits_itself", 10, async |_, app, _| {
        app.command("migrate --force").await.assert_exit_code(0);
        let id = account("Ada", true).await?.id;
        let answer = change_within(5, async move {
            is_called(id, "Ada Two").await?;

            run("commit".to_owned()).await
        })
        .await;
        assert_eq!(named(id).await?, "Ada Two");
        assert!(
            answer.as_ref().err().is_none_or(|error| error.is::<NotKnown>()),
            "{answer:?}"
        );

        Ok(())
    })
    .await
}

/// Whoever asked has left when it goes wrong: what went wrong is in the log, as it is where somebody is told.
#[laravel::test]
async fn an_error_that_nobody_waits_for_is_reported() -> laravel::Result<()> {
    keep_the_log();
    on_a_line("admin_nobody_is_told", 10, async |_, _, _| {
        for waits in [true, false] {
            logged_elsewhere();
            let change = change_within(5, async {
                sleep(300.milliseconds()).await;

                Err::<(), _>(laravel::Error::msg("the printer is on fire"))
            });
            let answer = laravel::task::timeout(if waits { 5_000 } else { 50 }.milliseconds(), change).await;
            sleep(600.milliseconds()).await;
            // The one who is told has the framework report it, or does it themselves.
            assert_eq!((answer.is_ok(), logged_elsewhere()), (waits, usize::from(!waits)));
        }

        Ok(())
    })
    .await
}

/// One that is let go of before it is through is undone, and the log says that there was one.
#[laravel::test]
async fn a_change_that_is_let_go_of_leaves_a_line() -> laravel::Result<()> {
    keep_the_log();
    on_a_line("admin_lets_go", 10, async |_, app, _| {
        app.command("migrate --force").await.assert_exit_code(0);
        let id = account("Ada", true).await?.id;
        logged("");
        let change = transaction_within(5, async |_| {
            is_called(id, "Ada Two").await?;

            std::future::pending::<laravel::Result<()>>().await
        });
        assert!(laravel::task::timeout(200.milliseconds(), change).await.is_err());
        assert_eq!(logged("let go of before it was through").len(), 1);
        assert_eq!(named(id).await?, "Ada");

        // One that is through, whatever it came to, is no such one.
        change_within(5, is_called(id, "Ada Three")).await?;
        assert!(
            change_within(1, std::future::pending::<laravel::Result<()>>())
                .await
                .is_err()
        );
        assert!(logged("let go of before it was through").is_empty());

        Ok(())
    })
    .await
}
