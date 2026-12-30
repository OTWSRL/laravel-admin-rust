//! The example's printers: fields for a choice, the password with each change, a card under a form
//! and under a list, a record that is looked at, and a mail that nobody may keep.

use laravel::foundation::ApplicationBuilder;
use laravel::prelude::Application;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use otwdesign_admin::Belongings;
use otwdesign_admin::capability::ADMINISTRATOR;
use serde_json::{Value, json};
use spatie_permission::HasRoles;

use app::models::Account;
use app::printing::{DRAWER, Jobs};

const PASSWORD: &str = "example-only-password-1";

fn configure(mailer: &str) -> ApplicationBuilder {
    app::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_envs([
            ("DB_CONNECTION", "sqlite"),
            ("DATABASE_URL", "sqlite::memory:"),
            ("MAIL_MAILER", mailer),
        ])
        .refresh_database()
}

/// An administrator, signed in, and their id.
async fn enter(app: &Application, name: &str, email: &str) -> laravel::Result<(TestResponse, String)> {
    otwdesign_admin::install().await?;
    let account = laravel::model::create!(Account {
        name: name,
        email: email,
        password: PASSWORD,
        staff: true,
    })
    .await?;
    account.assign_role(ADMINISTRATOR).await?;
    let session = app
        .post("/admin/login")
        .form([("email", email), ("password", PASSWORD)])
        .await;

    Ok((session, account.id.to_string()))
}

async fn press(app: &Application, session: &TestResponse, path: &str, body: Value) -> TestResponse {
    app.post(path).json(body).with_cookies_from(session).await
}

/// The printers are the process's own, so this is one test, for a site whose mail goes into the
/// log and then for one whose mail reaches people.
#[laravel::test]
async fn a_printer_is_set_up_tried_and_taken_away() -> laravel::Result<()> {
    let typed = serde_json::to_string(PASSWORD)?;
    for (mailer, reaches) in [("log", false), ("drawer", true)] {
        let app = configure(mailer).create();
        app.scope(async || {
            let (session, ada) = enter(&app, "Ada", "ada@example.test").await?;
            let printer = |pin: &str| {
                vec![
                    ("values[name]", format!("Hall, {mailer}")),
                    ("values[by]", "network".to_owned()),
                    ("values[host]", "10.0.0.9".to_owned()),
                    ("values[pin]", serde_json::to_string(pin).unwrap()),
                    ("password", typed.clone()),
                ]
            };
            app.post("/admin/printers")
                .form(printer("4711"))
                .with_cookies_from(&session)
                .await
                .assert_redirect_to("/admin/printers");
            let list = app.get("/admin/printers").with_cookies_from(&session).await.text();
            let id = list
                .split("\"rows\":[{\"id\":\"")
                .nth(1)
                .and_then(|rest| rest.split('"').next())
                .unwrap_or_else(|| panic!("no row in {list}"))
                .to_owned();
            let form = async || {
                let page = app.get(format!("/admin/printers/{id}/edit"));

                page.with_cookies_from(&session).await.text()
            };
            app.travel(16.minutes());
            assert!(!form().await.contains("4711"), "the password was typed long ago");
            app.travel(-(16.minutes()));
            let form = form().await;
            assert_eq!(
                form.matches("4711").count(),
                1,
                "the PIN is in the card and in no field"
            );
            assert_eq!(form.contains("Mail me the PIN"), reaches, "{mailer}");
            assert_eq!(form.contains("mail reaches nobody"), !reaches, "{mailer}");

            let card = format!("/admin/printers/{id}/card");
            let test = press(
                &app,
                &session,
                &card,
                json!({ "action": "test", "values": { "page": "<b>Hello</b>" } }),
            )
            .await;
            test.assert_ok();
            let pin = press(&app, &session, &card, json!({ "action": "pin" })).await;
            assert_eq!(pin.status().as_u16(), if reaches { 200 } else { 404 });
            let letters: Vec<_> = std::mem::take(&mut *DRAWER.lock().unwrap())
                .into_iter()
                .map(|letter| (letter.to, letter.about))
                .collect();
            let expected = [("ada@example.test".to_owned(), None)];
            assert_eq!(letters, if reaches { &expected[..] } else { &[] }, "{mailer}");

            // Somebody else prints as well. When they are deleted it is said, and given to whoever is chosen.
            let (bens, ben) = enter(&app, "Ben", "ben@example.test").await?;
            for page in ["One", "Two"] {
                let test = json!({ "action": "test", "values": { "page": page } });
                press(&app, &bens, &card, test).await.assert_ok();
            }
            let asks = format!("/admin/users/delete?ids={ben}");
            let page = app.get(&asks).with_cookies_from(&session).await.text();
            assert!(page.contains("2 print jobs"), "{page}");
            let gives = json!({ "action": "delete", "values": { "to": ada } });
            press(&app, &session, &asks, gives).await.assert_ok();
            let list = app.get("/admin/users").with_cookies_from(&session).await.text();
            assert!(list.contains("1 user deleted. 2 items were given to Ada."), "{list}");
            let hers = Belongings::of(&Jobs, &[ada]).await?;
            assert_eq!(hers, ["3 print jobs"]);

            let gone = app
                .post("/admin/printers/bulk")
                .form([
                    ("action", "delete"),
                    ("ids[]", id.as_str()),
                    ("password", typed.as_str()),
                ])
                .with_cookies_from(&session)
                .await;
            gone.assert_redirect_to("/admin/printers");
            let forget = press(&app, &session, "/admin/print-jobs/card", json!({ "action": "forget" })).await;
            assert_eq!(forget.json(), json!({ "leave": "/admin/print-jobs" }));

            Ok::<_, laravel::Error>(())
        })
        .await?;
    }

    Ok(())
}
