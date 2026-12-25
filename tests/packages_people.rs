//! What a package learns about people outside a call of the admin's: who somebody is, whether they
//! are there still, and that a manager gave them another address.

mod common;

use std::sync::{Arc, Mutex};

use common::{Account, account, bare, enter, inertia, named};
use laravel::db;
use laravel::event::Event;
use laravel::model::update;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use otwdesign_admin::{EmailChangedByManager, Person};
use serde_json::Value;

/// What the listener heard: whose address, what it was, what it is, by whom, and whether it was told
/// inside the change.
type Heard = Arc<Mutex<Vec<(String, String, String, String, bool)>>>;

fn listening(heard: &Heard, refuses: bool) -> Application {
    let heard = heard.clone();

    bare()
        .with_services(move |app| {
            let heard = heard.clone();
            app.events()
                .listen_at_dispatch(move |event: Event<EmailChangedByManager<Account>>| {
                    let heard = heard.clone();
                    async move {
                        heard.lock().unwrap().push((
                            event.user.name.clone(),
                            event.user.email.clone(),
                            event.email.clone(),
                            event.by.clone(),
                            db::in_transaction()?,
                        ));
                        if refuses {
                            return Err(laravel::Error::msg("the listener failed"));
                        }

                        Ok(())
                    }
                });
        })
        .create()
}

/// Saves the form of `name` as `by` was shown it, with `email` typed in it.
async fn save(app: &Application, by: &TestResponse, name: &str, email: &str) -> laravel::Result<TestResponse> {
    let path = format!("/admin/users/{}/edit", named(name).await?.id);
    let shown: Value = inertia(app, by, &path).await["props"]["values"].clone();
    let mut form = vec![
        ("values[name]", name.to_owned()),
        ("values[email]", email.to_owned()),
        ("values[password]", String::new()),
    ];
    if let Some(role) = shown["role"].as_str() {
        form.push(("values[role]", role.to_owned()));
    }

    Ok(app.put(&path).with_cookies_from(by).form(form).await)
}

#[laravel::test]
async fn a_manager_s_change_of_an_address_is_told_inside_the_change() -> laravel::Result<()> {
    let heard = Heard::default();
    let app = listening(&heard, false);
    app.scope(async || {
        let ada = account("Ada", true).await?;
        account("Eve", false).await?;
        let session = enter(&app, "Ada").await;

        // The same address, however it is written, is no change.
        save(&app, &session, "Eve", "eve@example.test")
            .await?
            .assert_status(302);
        assert!(heard.lock().unwrap().is_empty());

        save(&app, &session, "Eve", "Eve@Elsewhere.test")
            .await?
            .assert_status(302);
        let told = std::mem::take(&mut *heard.lock().unwrap());
        assert_eq!(
            told,
            [(
                "Eve".to_owned(),
                "eve@example.test".to_owned(),
                "eve@elsewhere.test".to_owned(),
                ada.id.to_string(),
                true
            )]
        );

        // One's own is no manager's doing, and the application's own change isn't either.
        save(&app, &session, "Ada", "ada@elsewhere.test")
            .await?
            .assert_status(302);
        assert_eq!(named("Ada").await?.email, "ada@elsewhere.test");
        let mut eve = named("Eve").await?;
        update!(eve {
            email: "eve@example.test"
        })
        .await?;
        assert!(heard.lock().unwrap().is_empty());

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_listener_that_fails_undoes_the_change() -> laravel::Result<()> {
    let heard = Heard::default();
    let app = listening(&heard, true);
    app.scope(async || {
        account("Ada", true).await?;
        account("Eve", false).await?;
        let session = enter(&app, "Ada").await;

        save(&app, &session, "Eve", "eve@elsewhere.test")
            .await?
            .assert_status(500);
        assert_eq!(heard.lock().unwrap().len(), 1);
        assert_eq!(named("Eve").await?.email, "eve@example.test");

        Ok(())
    })
    .await
}

#[laravel::test(app = common::create)]
async fn a_person_is_there_until_they_are_deleted() -> laravel::Result<()> {
    let eve = account("Eve", false).await?;
    let person = Person::of(&eve).await?;
    assert_eq!(
        (person.id(), person.name(), person.email()),
        (&*eve.id.to_string(), "Eve", "eve@example.test")
    );
    assert!(person.is_there().await?);

    eve.delete().await?;
    assert!(!person.is_there().await?);

    Ok(())
}
