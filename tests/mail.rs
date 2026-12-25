//! What a package may ask about the site's mail, and the mark on a mail that nobody may keep.

mod common;

use std::sync::{Arc, Mutex, PoisonError};

use common::*;
use laravel::config::mail::MailerConfig;
use laravel::foundation::ApplicationBuilder;
use laravel::mail::{self, Email, Message, SentMessage, Transport, TransportOption};
use otwdesign_admin::RegistersAdmin;
use otwdesign_admin::mail::{MailCheck, Private, Reach, check_of, mailer_reaches_people, reaches_people};
use serde::{Deserialize, Serialize};

/// A mailer that keeps what it is given, and says of itself what the test has it say.
#[derive(Clone, Default)]
struct Pigeon {
    given: Arc<Mutex<Vec<Email>>>,
}

impl Pigeon {
    fn given(&self) -> Vec<Email> {
        std::mem::take(&mut *self.given.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

impl Transport for Pigeon {
    async fn send(&self, email: &Email) -> laravel::Result<SentMessage> {
        self.given
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(email.clone());

        Ok(SentMessage::default())
    }
}

#[derive(Clone, Copy)]
enum Says {
    Yes,
    No,
    Fails,
    Hangs,
    Panics,
    /// What is true of the mailer behind it.
    AsBehind(&'static str),
}

impl MailCheck for Says {
    async fn reaches_people(&self) -> laravel::Result<bool> {
        match self {
            Self::Yes => Ok(true),
            Self::No => Ok(false),
            Self::Fails => Err(laravel::Error::msg("the loft is locked")),
            Self::Hangs => {
                std::future::pending::<()>().await;
                Ok(true)
            }
            Self::Panics => panic!("no pigeons"),
            Self::AsBehind(mailer) => check_of(mailer).await,
        }
    }
}

/// A host whose mailer is `default`, with a mailer by the name of its driver for each of `checks`.
fn host(default: &'static str, checks: &[(&'static str, Option<Says>)]) -> (ApplicationBuilder, Pigeon) {
    let pigeon = Pigeon::default();
    let names: Vec<&'static str> = checks.iter().map(|(name, _)| *name).collect();
    let checks: Vec<(&'static str, Says)> = checks
        .iter()
        .filter_map(|(name, says)| Some((*name, (*says)?)))
        .collect();
    let transport = pigeon.clone();
    let app = bare()
        .with_config({
            let names = names.clone();
            move |config, _| {
                for name in names.clone() {
                    config.mail.add_mailer(name, MailerConfig::custom(name));
                }
                config.mail.default = default.into();
            }
        })
        .with_services(move |app| {
            for name in names.clone() {
                let transport = transport.clone();
                app.mail().extend(name, move |_, _| {
                    let transport = transport.clone();
                    async move { Ok(transport) }
                });
            }
            for (name, says) in checks.clone() {
                app.admin().mail_driver(name, says);
            }
        });

    (app, pigeon)
}

/// What a host says whose own mailer is `says`, asked for by the default mailer's name.
async fn asked(says: Option<Says>) -> Reach {
    let app = host("pigeon", &[("pigeon", says)]).0.create();

    app.scope(async || reaches_people().await).await
}

#[laravel::test]
async fn a_new_applications_mail_goes_into_the_log_and_reaches_nobody() {
    let app = bare()
        .with_config(|config, _| config.mail.default = "log".into())
        .create();
    assert_eq!(app.scope(async || reaches_people().await).await, Reach::Nobody);
    assert_eq!(
        app.scope(async || mailer_reaches_people("no-such-mailer").await).await,
        Reach::Nobody
    );
}

#[laravel::test]
async fn a_packages_mailer_says_it_for_itself_and_one_that_says_nothing_sends() {
    assert_eq!(asked(None).await, Reach::People);
    assert_eq!(asked(Some(Says::Yes)).await, Reach::People);
    assert_eq!(asked(Some(Says::No)).await, Reach::Nobody);
}

/// Three ways not to know, and none of them is a no. The other tests of this file write lines like
/// these at the same moment, so each mailer here has a name of its own.
#[laravel::test]
async fn a_check_that_fails_hangs_or_panics_can_not_tell() {
    keep_the_log();
    for (name, says, line) in [
        ("locked-loft", Says::Fails, "the loft is locked"),
        ("slow-loft", Says::Hangs, "didn't answer in 2 seconds"),
        ("empty-loft", Says::Panics, "it panicked"),
    ] {
        let app = host(name, &[(name, Some(says))]).0.create();
        let began = std::time::Instant::now();
        assert_eq!(app.scope(async || reaches_people().await).await, Reach::CantTell);
        assert!(began.elapsed().as_secs() < 10, "it waited {:?}", began.elapsed());
        let lines = logged(name);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains(line), "{lines:?}");
    }
    assert!(!Reach::CantTell.is_people());
}

#[laravel::test]
async fn a_failover_reaches_people_when_each_of_its_mailers_does() {
    let (app, _) = host(
        "pigeon",
        &[
            ("pigeon", Some(Says::Yes)),
            ("horse", None),
            ("shut", Some(Says::No)),
            ("broken", Some(Says::Fails)),
        ],
    );
    let app = app
        .with_config(|config, _| {
            for (name, members) in [
                ("both", vec!["pigeon", "horse"]),
                ("ends-in-the-log", vec!["pigeon", "log"]),
                ("one-shut", vec!["shut", "pigeon"]),
                ("one-unknown", vec!["pigeon", "broken"]),
                ("inside", vec!["horse", "both"]),
            ] {
                config.mail.add_mailer(name, MailerConfig::failover(members));
            }
        })
        .create();
    app.scope(async || {
        for (mailer, reach) in [
            ("both", Reach::People),
            ("ends-in-the-log", Reach::Nobody),
            ("one-shut", Reach::Nobody),
            ("one-unknown", Reach::CantTell),
            ("inside", Reach::People),
        ] {
            assert_eq!(mailer_reaches_people(mailer).await, reach, "{mailer}");
        }
    })
    .await;
}

/// A package's mailer that took the place of another asks about that one, and two that ask about
/// each other come to an end.
#[laravel::test]
async fn a_mailer_in_front_of_another_answers_for_it() {
    let (app, _) = host(
        "front",
        &[
            ("front", Some(Says::AsBehind("shut"))),
            ("shut", Some(Says::No)),
            ("open", Some(Says::AsBehind("horse"))),
            ("horse", None),
            ("unsure", Some(Says::AsBehind("broken"))),
            ("broken", Some(Says::Fails)),
            ("round", Some(Says::AsBehind("about"))),
            ("about", Some(Says::AsBehind("round"))),
        ],
    );
    let app = app.create();
    app.scope(async || {
        assert_eq!(reaches_people().await, Reach::Nobody);
        for (mailer, reach) in [
            ("open", Reach::People),
            ("unsure", Reach::CantTell),
            ("round", Reach::Nobody),
        ] {
            assert_eq!(mailer_reaches_people(mailer).await, reach, "{mailer}");
        }
    })
    .await;
}

#[laravel::test]
async fn the_name_of_a_driver_is_read_as_the_framework_reads_it() {
    let app = bare()
        .with_config(|config, _| {
            config.mail.add_mailer("post", MailerConfig::custom("PIGEON"));
            config.mail.default = "post".into();
        })
        .with_services(|app| {
            app.mail().extend("Pigeon", async |_, _| Ok(Pigeon::default()));
            app.admin().mail_driver("Pigeon", Says::No);
        })
        .create();
    assert_eq!(app.scope(async || reaches_people().await).await, Reach::Nobody);
}

#[laravel::test]
async fn two_checks_for_one_driver_are_an_application_that_does_not_start() {
    let app = host("pigeon", &[("pigeon", Some(Says::Yes))])
        .0
        .with_services(|app| {
            app.admin().mail_driver("Pigeon", Says::No);
        })
        .create();
    let said = app.boot().await.expect_err("it doesn't start").to_string();
    assert!(
        said.contains("two packages say whether the mail driver `pigeon` reaches people"),
        "{said}"
    );
}

/// The mark as a package writes it that doesn't use the admin.
mod elsewhere {
    use super::*;

    #[derive(Serialize, Deserialize)]
    pub struct Secret {
        pub because: String,
    }

    impl TransportOption for Secret {
        const NAME: &'static str = "mail.private";
    }
}

#[laravel::test]
async fn a_private_mail_is_known_by_its_mark_sent_at_once_or_through_the_queue() -> laravel::Result<()> {
    let (app, pigeon) = host("pigeon", &[("pigeon", None)]);
    let app = app
        .with_config(|config, _| config.mail.queue_connection = Some("sync".into()))
        .create();
    app.scope(async || {
        let message = || Message::new().subject("Your code").text("123456");
        mail::to("ada@example.test").send(message()).await?;
        mail::to("ada@example.test").send(message().with(Private)).await?;
        mail::to("ada@example.test").queue(message().with(Private)).await?;
        mail::to("ada@example.test")
            .send(message().with(elsewhere::Secret {
                because: "it is a code".into(),
            }))
            .await?;
        let marked: Vec<bool> = pigeon.given().iter().map(Private::marks).collect();
        assert_eq!(marked, [false, true, true, true]);

        Ok(())
    })
    .await
}
