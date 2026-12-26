//! What becomes of a change when the answer to its commit is lost, or never comes: nobody can say whether it
//! was made, so whoever asked is told that, and the log names it. The database is reached through something
//! that lets everything by but that one answer. It is told on the servers, since SQLite has no way to lose one.

mod common;

use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};

use common::*;
use laravel::db::{self, AssertSqlSafe, col, values};
use laravel::prelude::*;
use laravel::testing::prelude::*;
use otwdesign_admin::{NotKnown, change_within};

const PASSES: u8 = 0;
/// The next commit reaches the server, and its answer nobody.
const LOSES: u8 = 1;
/// The next commit doesn't get there, and nothing on its connection does after that.
const SWALLOWS: u8 = 2;

/// Stands in front of the database server, and gives its own address.
fn in_front_of(server: String) -> (u16, Arc<AtomicU8>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    let port = listener.local_addr().expect("its address").port();
    let does = Arc::new(AtomicU8::new(PASSES));
    let asked = Arc::clone(&does);
    std::thread::spawn(move || {
        for client in listener.incoming().flatten() {
            let Ok(server) = TcpStream::connect(&server) else {
                continue;
            };
            let (from_client, to_client) = (client.try_clone().expect("a copy"), client);
            let (from_server, to_server) = (server.try_clone().expect("a copy"), server);
            let asked = Arc::clone(&asked);
            std::thread::spawn(move || carries(from_client, to_server, Some(&asked)));
            std::thread::spawn(move || carries(from_server, to_client, None));
        }
    });

    (port, does)
}

fn carries(mut from: TcpStream, mut to: TcpStream, asked: Option<&AtomicU8>) {
    let mut held = vec![0; 1 << 16];
    while let Ok(read) = from.read(&mut held) {
        if read == 0 {
            break;
        }
        let does = match asked {
            Some(asked) if held[..read].windows(6).any(|words| words == b"COMMIT") => {
                asked.swap(PASSES, Ordering::SeqCst)
            }
            _ => PASSES,
        };
        if does == SWALLOWS {
            std::thread::sleep(Duration::from_mins(1));
            break;
        }
        if does == LOSES {
            // Nobody hears what the server says to it.
            let _ = from.shutdown(Shutdown::Both);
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

const OWN: &str = "admin_kept_or_not";

async fn run(sql: String) -> laravel::Result<()> {
    db::default_connection()?
        .query(AssertSqlSafe(sql))
        .unprepared()
        .await
        .map(drop)
}

#[laravel::test]
async fn a_change_whose_answer_is_lost_is_told_as_one_that_may_have_been_made() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    keep_the_log();
    let (connection, url) = database();
    let there = Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_env("DB_CONNECTION", &connection)
        .with_env("DATABASE_URL", &url)
        .create();
    let made = there.scope(async || {
        run(format!("drop database if exists {OWN}")).await?;

        run(format!("create database {OWN}")).await
    });
    made.await?;

    let host = url
        .split('@')
        .nth(1)
        .and_then(|rest| rest.split('/').next())
        .expect("a host");
    let (port, does) = in_front_of(host.to_owned());
    let plain = if connection == "postgres" {
        "sslmode=disable"
    } else {
        "ssl-mode=DISABLED"
    };
    let user = url
        .split("://")
        .nth(1)
        .and_then(|rest| rest.split('@').next())
        .expect("a user");
    let app = Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_env("DB_CONNECTION", &connection)
        .with_env(
            "DATABASE_URL",
            format!("{connection}://{user}@127.0.0.1:{port}/{OWN}?{plain}"),
        )
        .with_migrations(migrations())
        .with_auth(|auth, _| {
            auth.session::<laravel::model::Users<Account>>();
        })
        .with_providers(|providers| {
            providers.add(otwdesign_admin::service_provider::<Account>());
        })
        .create();
    let told = app.scope(async || {
        app.command("migrate --force").await.assert_exit_code(0);
        account("Ada", true).await?;
        let ben = account_as("Ben", "editor").await?;
        let session = enter(&app, "Ada").await;
        let theirs = |id: i64| db::table("accounts").filter(col("id").eq(id));
        let named =
            async |id: i64| Ok::<_, laravel::Error>(theirs(id).value::<String>("name").await?.expect("the row"));

        for (does_it, name, is_made) in [(LOSES, "Ben Two", true), (SWALLOWS, "Ben Three", false)] {
            logged("");
            does.store(does_it, Ordering::SeqCst);
            let begun = Instant::now();
            let id = ben.id;
            let answer = change_within(1, async move {
                theirs(id).update(values! { name: name }).await?;

                Ok(())
            })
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
            does.store(does_it, Ordering::SeqCst);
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

        Ok::<_, laravel::Error>(())
    });
    let told = told.await;
    app.scope(async || {
        db::manager().shutdown().await;
        Ok::<_, laravel::Error>(())
    })
    .await?;
    there
        .scope(async || run(format!("drop database if exists {OWN}")).await)
        .await?;

    told
}
