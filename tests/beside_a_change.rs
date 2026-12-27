//! What the application does of its own when the admin changes something: it can't hide a change, and it
//! can't hold everybody up. The tests take turns: the log is the whole program's.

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

/// How many of those who are waited for below have been given their answer.
static ANSWERED: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(0);

/// What it does once the change is kept, which ends when it is answered.
async fn tells_a_service(event: Event<Updated<Account>>) -> laravel::Result<()> {
    if event.model.name.starts_with("Told") {
        ANSWERED.acquire().await?.forget();
    }
    if event.model.name == "Told late" {
        return Err(laravel::Error::msg("the service took nothing"));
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
        };
        let from = Instant::now();
        assert_eq!(save("Never").await.status(), 504);
        assert!(from.elapsed().as_secs() < 12, "{:?}", from.elapsed());
        assert_eq!(
            Account::find(cara.id).await?.map(|cara| cara.name).as_deref(),
            Some("Cara")
        );
        assert_eq!(
            save("Cara Two").await.status(),
            302,
            "whoever comes next finds nothing held"
        );

        // One that never ends after it: the change is made, and answered. What goes on may hold a connection, so
        // it is counted as one: seven of the pool's ten, and the application has the rest. Nothing can end it, and the
        // log says so there and then.
        assert!(logged("what takes long belongs in a job").is_empty());
        for nth in 0..7 {
            let from = Instant::now();
            assert_eq!(save(&format!("Told {nth}")).await.status(), 302);
            assert!(from.elapsed().as_secs() < 8, "{:?}", from.elapsed());
        }
        assert_eq!(logged("what takes long belongs in a job").len(), 7);
        let form = format!("/admin/users/{}/edit", cara.id);
        assert!(finds_no_room(&app, &save("One more").await, &form).await);
        // One that comes to its end is counted no more.
        ANSWERED.add_permits(1);
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!finds_no_room(&app, &save("One more").await, &form).await);

        // That one fails when nobody waits for it any more is in the log as well.
        ANSWERED.add_permits(6);
        assert_eq!(save("Told late").await.status(), 302);
        logged_elsewhere();
        ANSWERED.add_permits(1);
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(logged_elsewhere(), 1);

        Ok(())
    })
    .await
}
