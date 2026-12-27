//! A mail service for the tests of what the admin mails: it keeps the letters it is given, or
//! fails, or takes its time. And what a person does with a letter: opening its link.
#![allow(dead_code)]

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use laravel::config::mail::MailerConfig;
use laravel::foundation::ApplicationBuilder;
use laravel::mail::{Email, SentMessage, Transport};
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use laravel::time::ToSpan;
use otwdesign_admin::RegistersAdmin;
use otwdesign_admin::mail::{Line, MailCheck, Private, SwitchedOff};
use serde_json::{Value, json};

pub const LOST: &str = "/admin/login/lost-password";
pub const NEW: &str = "/admin/login/new-password";
pub const LOOK: &str = "/admin/login/new-password/link";
/// The address the application is configured to have.
pub const SITE: &str = "https://site.example";

/// How the mail service answers.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum Mood {
    #[default]
    Well,
    /// It refuses, with an error that quotes the letter.
    Fails,
    /// It delivers the letter, and an error is what comes back.
    TakesAndFails,
    /// It never answers.
    Hangs,
    /// It answers nothing until it has another mood, and refuses the letter then.
    HoldsBack,
}

/// Whether the mailer says it reaches people.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum Reaches {
    #[default]
    People,
    Nobody,
    CantTell,
    /// Somebody switched it off.
    SwitchedOff,
}

#[derive(Default)]
pub struct State {
    pub mood: Mood,
    pub reaches: Reaches,
    letters: Vec<Letter>,
    /// How many letters it was asked to take, the refused ones among them.
    pub asked: usize,
}

#[derive(Clone, Debug)]
pub struct Letter {
    pub to: String,
    pub subject: String,
    pub text: String,
    pub html: String,
    pub private: bool,
    /// The line it stands in where a mailer has too many.
    pub line: Option<&'static str>,
}

impl Letter {
    /// The address the link in the text leads to, as a person copies it.
    pub fn address(&self) -> &str {
        self.text
            .split_whitespace()
            .find(|word| word.contains('#'))
            .unwrap_or_else(|| panic!("a link in {}", self.text))
    }

    /// The part of it no server is sent.
    pub fn secret(&self) -> String {
        self.address().split_once('#').expect("a fragment").1.to_owned()
    }
}

#[derive(Clone, Default)]
pub struct Post(Arc<Mutex<State>>);

impl Post {
    pub fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The `many` letters that arrive since the last look. They go out beside the answer to a
    /// request, so they are waited for, and a moment longer for one too many.
    pub async fn letters(&self, many: usize) -> Vec<Letter> {
        for _ in 0..750 {
            if self.state().letters.len() >= many {
                break;
            }
            laravel::task::sleep(20.milliseconds()).await;
        }
        laravel::task::sleep(120.milliseconds()).await;
        let letters = self.taken();
        let to: Vec<(&str, &str)> = letters.iter().map(|one| (&*one.to, &*one.subject)).collect();
        assert_eq!(letters.len(), many, "{to:?}");

        letters
    }

    /// Those that arrived by now.
    pub fn taken(&self) -> Vec<Letter> {
        std::mem::take(&mut self.state().letters)
    }

    pub async fn letter(&self) -> Letter {
        self.letters(1).await.remove(0)
    }

    pub async fn none(&self) {
        // Long enough for one that shouldn't be there.
        laravel::task::sleep(250.milliseconds()).await;
        self.letters(0).await;
    }
}

impl Transport for Post {
    async fn send(&self, email: &Email) -> laravel::Result<SentMessage> {
        let mood = {
            let mut state = self.state();
            state.asked += 1;
            state.mood
        };
        let letter = Letter {
            to: email.to()[0].email().to_owned(),
            subject: email.subject().to_owned(),
            text: email.text().unwrap_or_default().to_owned(),
            html: email.html().unwrap_or_default().to_owned(),
            private: Private::marks(email),
            line: Line::known_of(email).await,
        };
        match mood {
            Mood::Well | Mood::TakesAndFails => {}
            Mood::Fails => return Err(laravel::Error::msg(format!("refused: {} {}", letter.to, letter.text))),
            Mood::Hangs => std::future::pending().await,
            Mood::HoldsBack => {
                while self.state().mood == Mood::HoldsBack {
                    laravel::task::sleep(20.milliseconds()).await;
                }
                return Err(laravel::Error::msg("refused at last"));
            }
        }
        self.state().letters.push(letter);
        if mood == Mood::TakesAndFails {
            return Err(laravel::Error::msg("the connection was lost before the answer"));
        }

        Ok(SentMessage::default())
    }
}

impl MailCheck for Post {
    async fn reaches_people(&self) -> laravel::Result<bool> {
        match self.state().reaches {
            Reaches::People => Ok(true),
            Reaches::Nobody => Ok(false),
            Reaches::CantTell => Err(laravel::Error::msg("the mail service's own store is gone")),
            Reaches::SwitchedOff => Err(laravel::Error::from(SwitchedOff).context("the post office is shut")),
        }
    }
}

/// `app` with `post` for its mail, at the address [`SITE`].
pub fn with_post(app: ApplicationBuilder, post: &Post) -> ApplicationBuilder {
    let post = post.clone();

    app.with_env("APP_URL", SITE)
        .with_config(|config, _| {
            config.mail.add_mailer("post", MailerConfig::custom("post"));
            config.mail.default = "post".into();
        })
        .with_services(move |app| {
            let transport = post.clone();
            app.mail().extend("post", move |_, _| {
                let transport = transport.clone();
                async move { Ok(transport) }
            });
            app.admin().mail_driver("post", post.clone());
        })
}

/// Sends the form with `email`.
pub async fn ask(app: &Application, email: &str) -> TestResponse {
    app.post(LOST).form([("email", email)]).await
}

/// What the page says after `answer`.
pub fn said(answer: &TestResponse) -> String {
    answer
        .session("admin.lost_said")
        .and_then(|said| said["message"].as_str())
        .unwrap_or_default()
        .to_owned()
}

/// The link `email` is sent when it asks now.
pub async fn link_for(app: &Application, post: &Post, email: &str) -> Letter {
    ask(app, email).await.assert_redirect_to(LOST);
    let letter = post.letter().await;
    assert_eq!(letter.to, email);

    letter
}

/// Whether the page would take the link: whose it says it is.
pub async fn looked_at(app: &Application, secret: &str) -> Value {
    let answer = app.post(LOOK).json(json!({ "link": secret })).await;
    answer.assert_ok();

    answer.json()["email"].clone()
}

/// Sets `password` by the link.
pub async fn set(app: &Application, secret: &str, password: &str) -> TestResponse {
    app.post(NEW).json(sent(secret, password)).await
}

/// What the page's script sends.
pub fn sent(secret: &str, password: &str) -> Value {
    json!({ "link": secret, "password": serde_json::to_string(password).unwrap() })
}
