//! The example's step after the password: a word that was forgotten comes by mail, but not to
//! somebody who got in at the password with a mail.

use std::fs;

use app::models::Account;
use laravel::prelude::Application;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use laravel::time::ToSpan;
use otwdesign_admin::capability::ADMINISTRATOR;
use serde_json::{Value, json};
use spatie_permission::HasRoles;

const PASSWORD: &str = "example-only-password-1";
const ANOTHER: &str = "example-only-password-2";
const CODE: &str = "/admin/login/code";

/// The mails that are in the file, whole lines only: what stands behind the last newline is still being written, and may
/// end inside a letter.
fn written(outbox: &std::path::Path) -> Vec<Value> {
    let sent = fs::read(outbox).unwrap();
    let mut lines: Vec<&[u8]> = sent.split(|byte| *byte == b'\n').collect();
    lines.pop();

    lines
        .into_iter()
        .map(|line| serde_json::from_slice(line).unwrap())
        .collect()
}

/// The mails the site sent, once there are `many`.
async fn mails(outbox: &std::path::Path, many: usize) -> Vec<Value> {
    for _ in 0..500 {
        if written(outbox).len() >= many {
            break;
        }
        laravel::task::sleep(20.milliseconds()).await;
    }
    let mails = written(outbox);
    assert_eq!(mails.len(), many, "{mails:?}");

    mails
}

async fn sign_in(app: &Application, password: &str) -> TestResponse {
    app.post("/admin/login")
        .form([("email", "ada@example.test"), ("password", password)])
        .await
}

/// The word of the page's `way`, typed.
async fn typed(app: &Application, session: &TestResponse, way: &str, word: &str) -> bool {
    let answer = app
        .post(CODE)
        .with_cookies_from(session)
        .form([("way", way), ("code", word)])
        .await;

    answer.header("location") == Some("/admin")
}

#[laravel::test]
async fn a_word_comes_by_mail_but_not_after_the_password_did() -> laravel::Result<()> {
    let folder = tempfile::tempdir()?;
    let outbox = folder.path().join("storage/app/outbox.jsonl");
    fs::create_dir_all(outbox.parent().unwrap())?;
    fs::write(&outbox, "")?;
    let app = app::configure()
        .for_testing(folder.path())
        .with_envs([
            ("DB_CONNECTION", "sqlite"),
            ("DATABASE_URL", "sqlite::memory:"),
            ("MAIL_MAILER", "outbox"),
            ("APP_URL", "https://site.example"),
        ])
        .refresh_database()
        .create();
    app.scope(async || {
        otwdesign_admin::install().await?;
        let ada = laravel::model::create!(Account {
            name: "Ada",
            email: "ada@example.test",
            password: PASSWORD,
            staff: true,
        })
        .await?;
        ada.assign_role(ADMINISTRATOR).await?;
        let session = sign_in(&app, PASSWORD).await;
        let set = app
            .post("/admin/profile/sections/watchword/set")
            .with_cookies_from(&session)
            .json(json!({ "values": { "word": "marmalade" } }))
            .await;
        set.assert_ok();

        // Forgotten: another word comes by mail, once in a minute, and works once.
        let send = async |session: &TestResponse| {
            app.post(format!("{CODE}/send"))
                .with_cookies_from(session)
                .form([("way", "mail")])
                .await
        };
        let session = sign_in(&app, PASSWORD).await;
        session.assert_redirect_to(CODE);
        send(&session).await;
        send(&session).await;
        let mail = mails(&outbox, 1).await.remove(0);
        let word = mail["text"].as_str().unwrap();
        let word = word
            .split("sign in: ")
            .nth(1)
            .and_then(|rest| rest.split('\n').next())
            .unwrap();
        assert!(!typed(&app, &session, "mail", "marmalade").await);
        assert!(typed(&app, &session, "mail", word).await);
        let session = sign_in(&app, PASSWORD).await;
        assert!(!typed(&app, &session, "mail", word).await);

        // Ada's password is set by a link.
        app.post("/admin/login/lost-password")
            .form([("email", "ada@example.test")])
            .await;
        let mail = mails(&outbox, 2).await.remove(1);
        let secret = mail["text"].as_str().unwrap().split('#').nth(1).unwrap();
        let secret = secret.split_whitespace().next().unwrap();
        let done = app
            .post("/admin/login/new-password")
            .json(json!({ "link": secret, "password": serde_json::to_string(ANOTHER)? }))
            .await;
        done.assert_json(json!({ "to": "/admin/login" }));
        mails(&outbox, 3).await;

        // Now the mail is no second thing: the way isn't there, not even for whoever sends its form.
        app.travel(11.minutes());
        let session = sign_in(&app, ANOTHER).await;
        session.assert_redirect_to(CODE);
        let page = app.get(CODE).with_cookies_from(&session).await;
        page.assert_dont_see("A word by email")
            .assert_see("so no word can be mailed to you");
        send(&session).await;
        assert!(!typed(&app, &session, "mail", word).await);
        mails(&outbox, 3).await;

        // Her own word lets her in, and from then on another can be mailed again.
        assert!(typed(&app, &session, "word", "marmalade").await);
        laravel::task::sleep(200.milliseconds()).await;
        let session = sign_in(&app, ANOTHER).await;
        let page = app.get(CODE).with_cookies_from(&session).await;
        page.assert_see("A word by email");
        send(&session).await;
        mails(&outbox, 4).await;

        Ok::<_, laravel::Error>(())
    })
    .await
}
