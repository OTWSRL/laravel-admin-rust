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
use laravel::foundation::ApplicationBuilder;
use laravel::prelude::*;
use laravel::task::spawn;
use laravel::testing::prelude::*;
use otwdesign_admin::{NotKnown, change_within, made_within};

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

/// Stands in front of the database server.
struct Line {
    port: u16,
    does: AtomicU8,
    at: Mutex<&'static str>,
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
        if message.windows(words.len()).any(|said| said == words) {
            self.does.swap(PASSES, Ordering::SeqCst)
        } else {
            PASSES
        }
    }

    fn carries(&self, mut from: TcpStream, mut to: TcpStream, is_the_client: bool) {
        let mut held = vec![0; 1 << 16];
        while let Ok(read) = from.read(&mut held) {
            if read == 0 {
                break;
            }
            let does = if is_the_client {
                self.is_told(&held[..read])
            } else {
                PASSES
            };
            match does {
                SWALLOWS => {
                    std::thread::sleep(Duration::from_mins(1));
                    break;
                }
                // Nobody hears what the server says to it.
                LOSES => drop(from.shutdown(Shutdown::Both)),
                DARK => self.is_dark.store(true, Ordering::SeqCst),
                LATE => self.is_late.store(true, Ordering::SeqCst),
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
                .with_cookies_from(&session)
                .form([
                    ("values[name]", name),
                    ("values[email]", ben.email.as_str()),
                    ("values[password]", ""),
                    ("values[role]", "editor"),
                ])
                .await;
            assert_eq!(saved.status().as_u16(), 504, "{name}");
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

        Ok(())
    })
    .await
}

/// The network goes silent as a change is to be kept, or undone: nobody can end it from here, and the server lets go of what
/// it holds by itself, as it does at any other moment.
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
                laravel::task::sleep(20.milliseconds()).await;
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
            let answer = change.await?.expect_err("it was not made");
            assert_eq!(answer.is::<NotKnown>(), words == "COMMIT", "{words}: {answer:#}");
            line.at("nothing", PASSES);
        }

        Ok(())
    })
    .await
}

/// The clock runs out just as the server has been told a change's limits: the connection has its own again all the same.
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
            laravel::task::sleep(200.milliseconds()).await;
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

/// A statement of the change failed, and the change went on as if it hadn't. PostgreSQL answers the wish to keep that with
/// a yes, and undoes it.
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
            laravel::task::sleep(20.milliseconds()).await;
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
