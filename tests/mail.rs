//! What a package may ask about the site's mail, and the mark on a mail that nobody may keep.

mod common;

use std::sync::{Arc, Mutex, PoisonError};

use common::*;
use laravel::config::mail::MailerConfig;
use laravel::db;
use laravel::foundation::ApplicationBuilder;
use laravel::mail::{self, Email, Message, SentMessage, Transport, TransportOption};
use laravel::testing::prelude::*;
use laravel::time::ToSpan;
use otwdesign_admin::mail::{
    Awaited, Leaving, Line, MailCheck, Private, Reach, SwitchedOff, check_of, leaves_site, mailer_leaves_site,
    mailer_reaches_people, reaches_people, whole_address,
};
use otwdesign_admin::{AdminConfig, Checked, Person, RegistersAdmin, SignInStep, SiteAddress, Visit, Way, Ways};
use serde::{Deserialize, Serialize};
use spatie_permission::HasRoles;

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
    /// Somebody switched it off.
    IsOff,
    /// What is true of the mailer behind it.
    AsBehind(&'static str),
}

impl MailCheck for Says {
    async fn reaches_people(&self) -> laravel::Result<bool> {
        match self {
            Self::Yes => Ok(true),
            Self::No => Ok(false),
            Self::Fails => Err(laravel::Error::msg("the loft is locked")),
            Self::IsOff => Err(laravel::Error::from(SwitchedOff).context("the pigeons are kept in")),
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
        Reach::CantTell,
        "somebody set something up, and it doesn't work"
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
        let asked = app.scope(async || laravel::task::timeout(10.seconds(), reaches_people()).await);
        assert_eq!(asked.await.expect("an answer in good time"), Reach::CantTell);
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
                ("shut-and-unknown", vec!["shut", "broken"]),
                ("shut-and-the-log", vec!["shut", "log"]),
                ("only-the-log", vec!["log"]),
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
            ("ends-in-the-log", Reach::CantTell),
            ("one-shut", Reach::CantTell),
            ("shut-and-unknown", Reach::CantTell),
            ("shut-and-the-log", Reach::CantTell),
            ("only-the-log", Reach::CantTell),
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
            ("round", Reach::CantTell),
        ] {
            assert_eq!(mailer_reaches_people(mailer).await, reach, "{mailer}");
        }
    })
    .await;
}

// ── A page that promises a mail ─────────────────────────────────────────────────────────────

/// Each answer to the one question beside the answer to the other. "Switched off" is never "nobody", for which
/// somebody may be let in without a code.
#[laravel::test]
async fn a_page_is_told_that_the_mail_was_switched_off_and_a_sign_in_only_that_it_cannot_be_told() {
    let (app, _) = host(
        "off",
        &[
            ("off", Some(Says::IsOff)),
            ("sends", Some(Says::Yes)),
            ("horse", None),
            ("shut", Some(Says::No)),
            ("broken", Some(Says::Fails)),
            ("mute", Some(Says::Panics)),
            ("in-front-of-it", Some(Says::AsBehind("off"))),
            ("in-front-of-the-front", Some(Says::AsBehind("in-front-of-it"))),
        ],
    );
    let app = app
        .with_config(|config, _| {
            for (name, members) in [
                ("off-first", vec!["off", "sends"]),
                ("off-first-inside", vec!["off-first", "log"]),
                ("off-behind", vec!["sends", "off"]),
                ("off-behind-a-broken-one", vec!["broken", "off"]),
            ] {
                config.mail.add_mailer(name, MailerConfig::failover(members));
            }
        })
        .create();
    app.scope(async || {
        assert_eq!(leaves_site().await, Leaving::SwitchedOff);
        assert_eq!(reaches_people().await, Reach::CantTell);
        for (mailer, leaves, reaches) in [
            ("sends", Leaving::MayArrive, Reach::People),
            ("horse", Leaving::MayArrive, Reach::People),
            ("log", Leaving::NeverSetUp, Reach::Nobody),
            ("shut", Leaving::NeverSetUp, Reach::Nobody),
            ("broken", Leaving::MayArrive, Reach::CantTell),
            ("mute", Leaving::MayArrive, Reach::CantTell),
            ("no-such-mailer", Leaving::MayArrive, Reach::CantTell),
            ("in-front-of-it", Leaving::SwitchedOff, Reach::CantTell),
            ("in-front-of-the-front", Leaving::SwitchedOff, Reach::CantTell),
            // It takes every mail, so none comes to the next one. Behind another, it may never be asked.
            ("off-first", Leaving::SwitchedOff, Reach::CantTell),
            ("off-first-inside", Leaving::SwitchedOff, Reach::CantTell),
            ("off-behind", Leaving::MayArrive, Reach::CantTell),
            ("off-behind-a-broken-one", Leaving::MayArrive, Reach::CantTell),
        ] {
            assert_eq!(mailer_leaves_site(mailer).await, leaves, "{mailer}");
            assert_eq!(mailer_reaches_people(mailer).await, reaches, "{mailer}");
        }
    })
    .await;
    assert!(Leaving::MayArrive.may_arrive());
    assert!(!Leaving::SwitchedOff.may_arrive() && !Leaving::NeverSetUp.may_arrive());
}

/// A step whose codes go by mail, and which lets in whom none can be sent, as on a new site.
struct ByMail;

impl SignInStep for ByMail {
    fn name(&self) -> &str {
        "by mail"
    }

    async fn ways(&self, _: &Person, _: &Visit) -> laravel::Result<Ways> {
        Ok(match reaches_people().await {
            Reach::People => Ways::of([Way::new("mail", "Email", "Type the code from the mail.").sends()]),
            Reach::Nobody => Ways::none(),
            Reach::CantTell => Ways::closed("No code can be sent now."),
        })
    }

    fn may_ask(&self, user_id: &str, _: &Visit) -> Option<db::Builder> {
        Some(db::table("accounts").filter(db::col("id").eq(user_id.parse::<i64>().ok()?)))
    }

    async fn check(&self, _: &Person, _: &str, _: &str, _: &Visit) -> laravel::Result<Checked> {
        Ok(false.into())
    }
}

/// Whoever has one manager's session can switch the site's mail off. Nobody's code falls away for it.
#[laravel::test]
async fn nobody_is_let_in_without_a_code_because_the_mail_was_switched_off() -> laravel::Result<()> {
    for (says, is_in) in [(Says::No, true), (Says::IsOff, false), (Says::Fails, false)] {
        let app = host("pigeon", &[("pigeon", Some(says))])
            .0
            .with_services(|app| {
                app.admin().sign_in_step(ByMail);
            })
            .create();
        app.scope(async || {
            account("Ada", true).await?;
            let answer = app
                .post("/admin/login")
                .form([("email", "ada@example.test"), ("password", PASSWORD)])
                .await;
            answer.assert_redirect_to(if is_in { "/admin" } else { "/admin/login/code" });
            app.get("/admin/profile")
                .with_cookies_from(&answer)
                .await
                .assert_status(if is_in { 200 } else { 302 });

            Ok::<_, laravel::Error>(())
        })
        .await?;
    }

    Ok(())
}

/// The question is for what promises a mail. Another file that asks it, one of the sign-in above all, is
/// looked at first: there it would be a way past the code.
#[test]
fn only_what_promises_a_mail_asks_whether_one_leaves_the_site() {
    fn files(folder: &std::path::Path, found: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                files(&path, found);
            } else {
                found.push(path);
            }
        }
    }
    let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut all = Vec::new();
    files(&source, &mut all);
    let mut asking: Vec<String> = all
        .iter()
        .filter(|path| {
            let text = std::fs::read_to_string(path).unwrap();
            ["leaves_site", "Leaving", "SwitchedOff"]
                .iter()
                .any(|word| text.contains(word))
        })
        .map(|path| path.strip_prefix(&source).unwrap().display().to_string())
        .collect();
    asking.sort();

    assert_eq!(asking, ["lost_password.rs", "mail.rs", "users.rs"]);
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

/// An application may put a driver of its own in the place of the framework's.
#[laravel::test]
async fn a_driver_in_the_place_of_the_frameworks_says_it_for_itself() {
    for (driver, says, reach) in [
        ("log", Says::Yes, Reach::People),
        ("log", Says::Fails, Reach::CantTell),
        ("resend", Says::No, Reach::Nobody),
        ("failover", Says::Yes, Reach::People),
    ] {
        let app = bare()
            .with_config(move |config, _| config.mail.default = driver.into())
            .with_services(move |app| {
                app.mail().extend(driver, async |_, _| Ok(Pigeon::default()));
                app.admin().mail_driver(driver, says);
            })
            .create();
        assert_eq!(app.scope(async || reaches_people().await).await, reach, "{driver}");
    }
}

/// A provider that puts a driver of its own in the place of `log`, and says nothing of it.
struct OwnLog;

impl laravel::foundation::ServiceProvider for OwnLog {
    fn register(&self, app: &mut laravel::container::Registrar) {
        app.mail().extend("LOG", async |_, _| Ok(Pigeon::default()));
    }
}

/// "Nobody" may let somebody in without a code. A driver that was put in the place of `log` may well
/// send, and nothing in the site's configuration shows that it is there.
#[laravel::test]
async fn log_is_nobody_only_while_nothing_was_put_in_its_place() -> laravel::Result<()> {
    let logs = || {
        laravel::Application::configure().with_config(|config, _| {
            config.mail.add_mailer("notes", MailerConfig::custom("Log"));
            config.mail.default = "log".into();
        })
    };
    let admin = || otwdesign_admin::service_provider::<Account>();
    let before = logs().with_providers(move |providers| {
        providers.add(OwnLog);
        providers.add(admin());
    });
    let after = logs().with_providers(move |providers| {
        providers.add(admin());
        providers.add(OwnLog);
    });
    let own = logs().with_providers(move |providers| {
        providers.add(admin());
    });
    for (app, reach, what) in [
        (own, Reach::Nobody, "the framework's"),
        (before, Reach::CantTell, "a package's that came before the admin"),
        (after, Reach::CantTell, "a package's that came after it"),
    ] {
        let app = app.create();
        for mailer in ["log", "notes"] {
            assert_eq!(
                app.scope(async || mailer_reaches_people(mailer).await).await,
                reach,
                "{mailer}: {what}"
            );
        }
    }
    let app = bare()
        .with_config(|config, _| config.mail.default = "log".into())
        .with_services(|app| {
            app.mail().extend("log", async |_, _| Ok(Pigeon::default()));
        })
        .create();
    assert_eq!(app.scope(async || reaches_people().await).await, Reach::CantTell);

    Ok(())
}

/// Keeps what this thread logs under the framework's name for mail.
#[derive(Clone, Default)]
struct MailLines(Arc<Mutex<Vec<String>>>);

impl tracing::Subscriber for MailLines {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        metadata.is_event() && metadata.target() == "laravel::mail"
    }

    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        struct Line(String);

        impl tracing::field::Visit for Line {
            fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
                // Every mail has an id of its own.
                if field.name() != "id" {
                    self.0.push_str(&format!("{}={value:?} ", field.name()));
                }
            }
        }

        let mut line = Line(format!("{} ", event.metadata().level()));
        event.record(&mut line);
        self.0.lock().unwrap_or_else(PoisonError::into_inner).push(line.0);
    }

    fn enter(&self, _: &tracing::span::Id) {}

    fn exit(&self, _: &tracing::span::Id) {}
}

/// The admin knows whether a mail goes into the log, and it is there as the framework writes it.
#[laravel::test]
async fn a_mail_for_the_log_is_logged_as_the_framework_does() -> laravel::Result<()> {
    let mut said = Vec::new();
    for with_the_admin in [false, true] {
        let app = laravel::Application::configure()
            .with_config(|config, _| config.mail.default = "log".into())
            .with_providers(move |providers| {
                if with_the_admin {
                    providers.add(otwdesign_admin::service_provider::<Account>());
                }
            })
            .create();
        let lines = MailLines::default();
        let kept = tracing::subscriber::set_default(lines.clone());
        app.scope(async || {
            let mail = Message::new()
                .subject("Notes")
                .text("Nothing much.")
                .html("<p>Nothing</p>");
            mail::to(("ada@example.test", "Ada"))
                .cc("bo@example.test")
                .bcc("cy@example.test")
                .send(mail.attach(mail::Attachment::from_bytes("x", "x.txt")))
                .await?;
            mail::to("ada@example.test").send(Message::new().text("Short.")).await
        })
        .await?;
        drop(kept);
        said.push(std::mem::take(
            &mut *lines.0.lock().unwrap_or_else(PoisonError::into_inner),
        ));
    }
    assert_eq!(said[0], said[1]);
    assert!(said[0][0].contains("Mail logged"), "{said:?}");

    Ok(())
}

/// A link to a new password is for one person. On a new site its developer reads it in the log, and where something else
/// was to send it nobody does. There the log hasn't brought it to anybody, and says so: another mailer has its turn, or
/// the queue tries again.
#[laravel::test]
async fn what_a_private_mail_says_is_in_the_log_of_a_site_that_has_nothing_else_alone() -> laravel::Result<()> {
    struct Shut;

    impl mail::Transport for Shut {
        async fn send(&self, _: &mail::Email) -> laravel::Result<mail::SentMessage> {
            Err(laravel::Error::msg("the post office is shut"))
        }
    }

    for (default, is_written, is_sent) in [
        ("log", true, true),
        ("notes", true, true),
        ("shut-and-the-log", false, false),
        ("shut", false, false),
        ("the-log-and-pigeon", false, true),
    ] {
        let pigeon = Pigeon::default();
        let theirs = pigeon.clone();
        let app = bare()
            .with_config(move |config, _| {
                use laravel::config::mail::MailerConfig;

                let mail = &mut config.mail;
                mail.add_mailer("notes", MailerConfig::custom("log"));
                mail.add_mailer("shut", MailerConfig::custom("shut"));
                mail.add_mailer("shut-and-the-log", MailerConfig::failover(["shut", "log"]));
                mail.add_mailer("pigeon", MailerConfig::custom("pigeon"));
                mail.add_mailer("the-log-and-pigeon", MailerConfig::failover(["log", "pigeon"]));
                mail.default = default.into();
            })
            .with_services(move |app| {
                app.mail().extend("shut", async |_, _| Ok(Shut));
                app.mail().extend("pigeon", move |_, _| {
                    let pigeon = theirs.clone();
                    async { Ok(pigeon) }
                });
            })
            .create();
        let lines = MailLines::default();
        let kept = tracing::subscriber::set_default(lines.clone());
        app.scope(async || {
            // By its name too, on a site that sends by another.
            let through = async |message: Message| match default {
                "shut" => mail::mailer("log").to("ada@example.test").send(message).await,
                _ => mail::to("ada@example.test").send(message).await,
            };
            let link = || {
                Message::new()
                    .subject("Your code: k3j9")
                    .text("Open k3j9")
                    .html("<a href=\"k3j9\">Open</a>")
            };
            for mark in [link().with(Private), link().with(Awaited)] {
                assert_eq!(through(mark).await.is_ok(), is_sent, "{default}");
            }
            assert_eq!(
                pigeon.given().len(),
                if default == "the-log-and-pigeon" { 2 } else { 0 }
            );
            let said = std::mem::take(&mut *lines.0.lock().unwrap_or_else(PoisonError::into_inner));
            assert_eq!(said.join(" ").contains("k3j9"), is_written, "{default}: {said:?}");
            assert_eq!(
                said.join(" ").matches("ada@example.test").count(),
                2,
                "{default}: {said:?}"
            );
            through(link()).await?;
            let said = lines.0.lock().unwrap_or_else(PoisonError::into_inner).join(" ");
            assert!(
                said.contains("Open k3j9"),
                "{default}: one that isn't marked is written: {said}"
            );

            Ok::<_, laravel::Error>(())
        })
        .await?;
        drop(kept);
    }

    Ok(())
}

#[laravel::test]
async fn resend_without_a_key_can_not_tell() {
    for (key, reach) in [("", Reach::CantTell), (" ", Reach::CantTell), ("re_1", Reach::People)] {
        let app = bare()
            .with_config(move |config, _| {
                config
                    .mail
                    .add_mailer("resend", laravel::config::mail::Resend::new(key));
                config.mail.default = "resend".into();
            })
            .create();
        assert_eq!(app.scope(async || reaches_people().await).await, reach, "{key:?}");
    }
}

/// Whoever changed something about the whole site isn't the only one who hears of it.
#[laravel::test]
async fn the_managers_are_who_holds_everything_the_administrators_do_in_any_way() -> laravel::Result<()> {
    let app = create();
    app.scope(async || {
        account("Ada", true).await?;
        account_as("Bo", "editor").await?;
        let everything = held_by_role("administrator").await?;
        let (some, rest): (Vec<&str>, Vec<&str>) = everything
            .iter()
            .map(String::as_str)
            .partition(|one| one.starts_with('e') || one.starts_with('a'));
        let all: Vec<&str> = everything.iter().map(String::as_str).collect();
        role_with("keepers", &all).await?;
        role_with("half", &some).await?;
        role_with("other-half", &rest).await?;
        account_as("Cy", "keepers").await?;
        let dee = account_as("Dee", "half").await?;
        dee.assign_role("other-half").await?;
        let eve = account_as("Eve", "half").await?;
        for one in &rest {
            eve.give_permission_to(*one).await?;
        }
        account_as("Flo", "half").await?;

        let managers = otwdesign_admin::mail::managers::<Account>().await?;
        let names: Vec<&str> = managers.iter().map(|one| one.name()).collect();
        assert_eq!(names, ["Ada", "Cy", "Dee", "Eve"]);
        assert_eq!(managers[0].email(), "ada@example.test");

        Ok(())
    })
    .await
}

/// A site may let many people edit users who manage nothing. They stand before the managers when they were
/// there first, and the managers are found all the same.
#[laravel::test]
async fn the_managers_are_found_behind_everybody_who_only_edits_users() -> laravel::Result<()> {
    let app = create();
    app.scope(async || {
        role_with("support", &["access_admin", "edit_users"]).await?;
        for nth in 0..520 {
            account_as(&format!("Support{nth}"), "support").await?;
        }
        account("Ada", true).await?;
        account_as("Zoe", "support").await?;

        let managers = otwdesign_admin::mail::managers::<Account>().await?;
        let names: Vec<&str> = managers.iter().map(|one| one.name()).collect();
        assert_eq!(names, ["Ada"]);

        Ok(())
    })
    .await
}

/// More than a thousand managers is a site that gives the right to anybody. The first thousand are written to,
/// and that there are more is no secret of the code's.
#[laravel::test]
async fn more_managers_than_are_written_to_are_said_in_the_log() -> laravel::Result<()> {
    keep_the_log();
    let app = create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        for round in 0..10 {
            db::query!(
                "INSERT INTO accounts (name, email, password, staff)
                 SELECT name, CONCAT({round}, email), password, staff FROM accounts"
            )
            .insert()
            .await?;
        }
        db::query!(
            "INSERT INTO model_has_roles (role_id, model_type, model_id)
             SELECT held.role_id, held.model_type, accounts.id FROM accounts
             CROSS JOIN (SELECT role_id, model_type FROM model_has_roles) held
             WHERE accounts.id <> {ada.id}"
        )
        .insert()
        .await?;

        let managers = otwdesign_admin::mail::managers::<Account>().await?;
        assert_eq!(managers.len(), 1_000);
        assert_eq!(managers[0].email(), "ada@example.test");
        assert_eq!(logged("more than 1000 people manage users").len(), 1);

        Ok(())
    })
    .await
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

    #[derive(Serialize, Deserialize)]
    pub struct Waiting {
        pub since: u32,
    }

    impl TransportOption for Waiting {
        const NAME: &'static str = "mail.awaited";
    }

    #[derive(Serialize, Deserialize)]
    pub struct Row<T>(pub T);

    impl<T: Serialize + serde::de::DeserializeOwned + Send + Sync + 'static> TransportOption for Row<T> {
        const NAME: &'static str = "mail.line";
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

#[laravel::test]
async fn a_mail_that_somebody_waits_for_is_known_by_its_own_mark() -> laravel::Result<()> {
    let (app, pigeon) = host("pigeon", &[("pigeon", None)]);
    let app = app
        .with_config(|config, _| config.mail.queue_connection = Some("sync".into()))
        .create();
    app.scope(async || {
        let message = || Message::new().subject("Your code").text("123456");
        mail::to("ada@example.test").send(message().with(Private)).await?;
        mail::to("ada@example.test").send(message().with(Awaited)).await?;
        mail::to("ada@example.test")
            .queue(message().with(Private).with(Awaited))
            .await?;
        mail::to("ada@example.test")
            .send(message().with(elsewhere::Waiting { since: 5 }))
            .await?;
        let given = pigeon.given();
        let marked: Vec<_> = given
            .iter()
            .map(|one| (Private::marks(one), Awaited::marks(one)))
            .collect();
        assert_eq!(marked, [(true, false), (false, true), (true, true), (false, true)]);

        Ok(())
    })
    .await
}

/// A name counts when it stands in the program. Whatever else a mail has there, a visitor may have written.
#[laravel::test]
async fn a_mail_stands_in_a_line_that_was_named_at_the_start() -> laravel::Result<()> {
    let (app, pigeon) = host("pigeon", &[("pigeon", None)]);
    let app = app
        .with_config(|config, _| config.mail.queue_connection = Some("sync".into()))
        .with_services(|app| {
            // Two packages may name the same.
            app.admin().mail_line("shop.orders").mail_line("shop.links");
            app.admin().mail_line("shop.orders").mail_line("shop.news");
        })
        .create();
    app.scope(async || {
        let message = || Message::new().subject("Your order").text("Three pigeons");
        let to = || mail::to("ada@example.test");
        to().send(message()).await?;
        to().send(message().with(Line::of("shop.orders"))).await?;
        to().queue(message().with(Private).with(Line::of("shop.links"))).await?;
        // Another package's own type of the name, and one that says something else by it.
        to().send(message().with(elsewhere::Row("shop.news".to_owned())))
            .await?;
        to().send(message().with(elsewhere::Row(5))).await?;
        to().send(message().with(elsewhere::Row("shop.news.made-up".to_owned())))
            .await?;
        to().send(message().with(Line::of("shop.returns"))).await?;
        // This package's own.
        to().send(message().with(Line::of("admin.new-password"))).await?;
        let mut lines = Vec::new();
        for one in pigeon.given() {
            lines.push(Line::known_of(&one).await);
        }
        assert_eq!(
            lines,
            [
                None,
                Some("shop.orders"),
                Some("shop.links"),
                Some("shop.news"),
                None,
                None,
                None,
                Some("admin.new-password")
            ]
        );

        Ok(())
    })
    .await
}

/// Where a mail's links lead on a site at `url`, asked in a request that says it is for another host.
async fn linked(url: &str) -> Vec<String> {
    let app = bare()
        .with_env("APP_URL", url)
        // Even where a proxy is believed about the host.
        .with_env("TRUSTED_PROXIES", "*")
        .with_routing(|routing, _| {
            routing.web(|route| {
                route.get("/links", async || -> laravel::Result<String> {
                    let config = laravel::config();
                    let admin = config.section::<AdminConfig>();
                    let here = SiteAddress::new("/blog/{slug}").map_err(laravel::Error::msg)?;
                    let elsewhere =
                        SiteAddress::new("https://www.example.com/blog/{slug}").map_err(laravel::Error::msg)?;
                    let page = |address: &SiteAddress| address.of("a b/../c").expect("a slug");

                    Ok([
                        whole_address(&admin.url("reports?view=waiting#last")),
                        whole_address(&admin.root()),
                        whole_address(&page(&here)),
                        whole_address(&page(&elsewhere)),
                        // What the framework answers here is the host the request came to.
                        laravel::url::to("/links"),
                    ]
                    .join("\n"))
                });
            });
        })
        .create();
    let answer = app
        .get("/links")
        .header("host", "evil.example")
        .header("x-forwarded-host", "evil.example")
        .header("forwarded", "host=evil.example")
        .await;
    answer.assert_ok();

    answer.text().lines().map(str::to_owned).collect()
}

#[laravel::test]
async fn a_link_in_a_mail_leads_to_the_address_the_site_is_set_to_have() {
    for (url, site) in [
        ("https://example.com", "https://example.com"),
        ("https://example.com/", "https://example.com"),
        ("https://example.com:8443/shop/", "https://example.com:8443/shop"),
    ] {
        let links = linked(url).await;
        assert_eq!(
            links[..4],
            [
                format!("{site}/admin/reports?view=waiting#last"),
                format!("{site}/admin"),
                format!("{site}/blog/a%20b%2F..%2Fc"),
                // The site is on another host than the admin: that is where its page is.
                "https://www.example.com/blog/a%20b%2F..%2Fc".to_owned(),
            ],
            "{url}"
        );
        assert!(
            links[4].contains("evil.example"),
            "the request was for that host: {}",
            links[4]
        );
    }
}
