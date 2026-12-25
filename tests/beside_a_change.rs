//! What the application does of its own when the admin changes something: it can't hide a change, and it
//! can't hold everybody up. One test, in a file of its own: the log is the whole program's.

mod common;

use common::*;
use laravel::db;
use laravel::event::Event;
use laravel::model::{Deleted, Updated};
use laravel::testing::prelude::*;

/// What the application does once somebody is gone, which fails.
async fn forget_the_mailbox(_: Event<Deleted<Account>>) -> laravel::Result<()> {
    db::after_commit(|| async { Err(laravel::Error::msg("the mail service has no such mailbox")) }).await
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

#[laravel::test]
async fn what_the_application_does_beside_a_change_neither_hides_nor_holds_it() -> laravel::Result<()> {
    keep_the_log();
    let app = bare()
        .with_events(|events, _| {
            events.listen(forget_the_mailbox);
            events.listen_at_dispatch(asks_a_service);
            events.listen(tells_a_service);
        })
        .create();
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
        let from = std::time::Instant::now();
        assert_eq!(save("Never").await, 504);
        assert!(from.elapsed().as_secs() < 12, "{:?}", from.elapsed());
        assert_eq!(
            Account::find(cara.id).await?.map(|cara| cara.name).as_deref(),
            Some("Cara")
        );
        assert_eq!(save("Cara Two").await, 302, "whoever comes next finds nothing held");

        // One that never ends after it: the change is made, and answered, and has given its place back. More
        // of them than there are places on a copy.
        for nth in 0..4 {
            let from = std::time::Instant::now();
            assert_eq!(save(&format!("Told {nth}")).await, 302);
            assert!(from.elapsed().as_secs() < 8, "{:?}", from.elapsed());
        }

        Ok(())
    })
    .await
}
