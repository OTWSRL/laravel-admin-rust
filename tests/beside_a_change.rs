//! What the application does of its own when the admin changes something: it can't hide a change, and it
//! can't hold everybody up. The tests take turns: the log is the whole program's, and so is the clock.

mod common;

use std::sync::Mutex;
use std::time::{Duration, Instant};

use common::*;
use laravel::db;
use laravel::event::Event;
use laravel::model::{Deleted, Updated};
use laravel::testing::prelude::*;

static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Whose mailboxes the application was asked to forget.
static FORGOTTEN: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// What the application does once somebody is gone, which fails, or never ends.
async fn forget_the_mailbox(event: Event<Deleted<Account>>) -> laravel::Result<()> {
    let name = event.model.name.clone();
    db::after_commit(|| async move {
        let hangs = name == "Hangs";
        FORGOTTEN.lock().unwrap().push(name);
        if hangs {
            std::future::pending::<()>().await;
        }

        Err(laravel::Error::msg("the mail service has no such mailbox"))
    })
    .await
}

/// What it does as somebody is changed, inside the change, which never ends.
async fn asks_a_service(event: Event<Updated<Account>>) -> laravel::Result<()> {
    if event.model.name == "Never" {
        std::future::pending::<()>().await;
    }

    Ok(())
}

/// What it does once the change is kept, which never ends either.
async fn tells_a_service(event: Event<Updated<Account>>) -> laravel::Result<()> {
    if event.model.name.starts_with("Told") {
        std::future::pending::<()>().await;
    }

    Ok(())
}

fn create() -> Application {
    bare()
        .with_events(|events, _| {
            events.listen(forget_the_mailbox);
            events.listen_at_dispatch(asks_a_service);
            events.listen(tells_a_service);
        })
        .create()
}

/// Of several who are deleted at once, each has what the application does for them: that it fails for one
/// keeps nobody else from it. Where it doesn't end for one, no more are deleted, and whoever did it is told.
#[laravel::test]
async fn each_of_several_who_are_deleted_has_what_the_application_does_for_them() -> laravel::Result<()> {
    let _alone = ONE_AT_A_TIME.lock().await;
    keep_the_log();
    let app = create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let delete = async |names: &[&str]| {
            FORGOTTEN.lock().unwrap().clear();
            logged("");
            let mut form = vec![("action", "delete".to_owned())];
            for name in names {
                form.push(("ids[]", account_as(name, "editor").await?.id.to_string()));
            }
            let answer = app
                .post("/admin/users/bulk")
                .with_cookies_from(&session)
                .form(form)
                .await;
            let lines = logged("a user was deleted").len();
            let page = inertia(&app, &answer, "/admin/users").await;
            let told = page["props"]["admin"]["notice"]["message"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            let left = Account::query()
                .filter(Account::name.is_in(names.to_vec()))
                .count()
                .await?;

            Ok::<_, laravel::Error>((told, lines, left, FORGOTTEN.lock().unwrap().clone()))
        };
        assert_eq!(
            delete(&["Ben", "Cara", "Dan"]).await?,
            (
                "3 users deleted.".to_owned(),
                3,
                0,
                ["Ben", "Cara", "Dan"].map(str::to_owned).into()
            )
        );
        let (told, lines, left, forgotten) = delete(&["Eli", "Hangs", "Fay"]).await?;
        assert!(told.starts_with("2 of 3 users deleted. It stopped there"), "{told}");
        assert_eq!((lines, left, forgotten.len()), (2, 1, 2));

        Ok(())
    })
    .await
}

#[laravel::test]
async fn what_the_application_does_beside_a_change_neither_hides_nor_holds_it() -> laravel::Result<()> {
    let _alone = ONE_AT_A_TIME.lock().await;
    keep_the_log();
    let app = create();
    app.scope(async || {
        account("Ada", true).await?;
        let ben = account_as("Ben", "editor").await?;
        let session = enter(&app, "Ada").await;
        // It failed when the deletion was kept already: the user is gone, whoever did it is told so and
        // named in the log, and the error is reported.
        logged("");
        app.post("/admin/users/bulk")
            .with_cookies_from(&session)
            .form([("action", "delete".to_owned()), ("ids[]", ben.id.to_string())])
            .await
            .assert_redirect_to("/admin/users");
        assert!(Account::find(ben.id).await?.is_none());
        assert_eq!(logged("a user was deleted").len(), 1);

        // Another one never ends, behind the lock every such change takes: the change is given up.
        let cara = account_as("Cara", "editor").await?;
        let save = async |name: &str| {
            app.put(format!("/admin/users/{}/edit", cara.id))
                .with_cookies_from(&session)
                .form([
                    ("values[name]", name),
                    ("values[email]", &cara.email),
                    ("values[password]", ""),
                    ("values[role]", "editor"),
                ])
                .await
                .status()
                .as_u16()
        };
        let from = Instant::now();
        assert_eq!(save("Never").await, 504);
        assert!(from.elapsed().as_secs() < 12, "{:?}", from.elapsed());
        assert_eq!(
            Account::find(cara.id).await?.map(|cara| cara.name).as_deref(),
            Some("Cara")
        );
        assert_eq!(save("Cara Two").await, 302, "whoever comes next finds nothing held");

        // One that never ends after it: the change is made, and answered. What goes on may hold a connection, so
        // it keeps a place: five of them, and the application has the rest of its connections.
        for nth in 0..5 {
            let from = Instant::now();
            assert_eq!(save(&format!("Told {nth}")).await, 302);
            assert!(from.elapsed().as_secs() < 8, "{:?}", from.elapsed());
        }
        assert_eq!(save("One more").await, 503);
        // A minute later they are ended, so nobody is kept from changing anything for good.
        assert!(logged("what takes long belongs in a job").is_empty());
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(66)).await;
        for _ in 0..50 {
            tokio::task::yield_now().await;
        }
        tokio::time::resume();
        assert_eq!(logged("what takes long belongs in a job").len(), 5);
        assert_eq!(save("One more").await, 302);

        Ok(())
    })
    .await
}
