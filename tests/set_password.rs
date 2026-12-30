//! `admin:new-password`: a new password for somebody who can't sign in, from the server.

mod common;
#[path = "common/post.rs"]
mod post;
#[path = "common/step.rs"]
mod step;

use std::time::Instant;

use common::*;
use laravel::auth::{Authenticatable, RememberToken};
use laravel::db::{self, AssertSqlSafe, Builder, values};
use laravel::foundation::ApplicationBuilder;
use laravel::hash::PasswordHash;
use laravel::model::{self, create, model, update};
use laravel::testing::prelude::*;
use laravel::testing::{TestCommand, TestCommandResult};
use laravel::time::ToSpan;
use otwdesign_admin::capability::{ADMINISTRATOR, SUBSCRIBER};
use otwdesign_admin::{AdminUser, NewUser, UserChanges, by_mail};
use post::{Post, link_for, looked_at, with_post};
use spatie_permission::HasRoles;
use step::{Browser, CODE, RIGHT, Step, with_step};

/// A password nothing else in the tests uses, so that finding it anywhere means it was said.
const MARKER: &str = "marker-9c1e-new-password";
const AGAIN: &str = "The same password again";

/// `app` with the password in its settings, for a run with nobody at a terminal.
fn told(app: ApplicationBuilder, password: &str) -> Application {
    app.with_env("ADMIN_NEW_PASSWORD", password).create()
}

fn with_the_marker() -> Application {
    told(bare(), MARKER)
}

/// What a terminal asks first: whoever types sees whose password it will be.
async fn first(name: &str) -> laravel::Result<String> {
    let theirs = named(name).await?;

    Ok(format!(
        "Choose a new password for {} (user {})",
        theirs.email, theirs.id
    ))
}

/// The command for `person`, whose name is `name`, on a terminal where the password is typed twice.
async fn typed(app: &Application, person: &str, name: &str) -> laravel::Result<TestCommandResult> {
    Ok(app
        .command(&format!("admin:new-password {person}"))
        .expects_password(first(name).await?, MARKER)
        .expects_password(AGAIN, MARKER)
        .await)
}

/// The same where there is no terminal.
fn unseen(app: &Application, person: &str) -> TestCommand {
    app.command(&format!("admin:new-password --no-interaction {person}"))
}

/// What a command wrote, on one line: the console wraps what it prints.
fn said(ran: &TestCommandResult) -> String {
    let said = format!("{} {}", ran.output(), ran.error_output());
    assert!(!said.contains(MARKER), "the password was printed: {said}");

    said.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A run that changed nothing: it says so, ends with 1, and every password is what it was.
async fn refuses(before: &[String], ran: &TestCommandResult, why: &str) -> laravel::Result<()> {
    let said = said(ran);
    ran.assert_exit_code(1);
    assert!(said.contains(why), "{why}: {said}");
    assert!(said.contains("othing was changed"), "{said}");
    assert_eq!(before, passwords().await?, "{said}");

    Ok(())
}

async fn passwords() -> laravel::Result<Vec<String>> {
    db::table("accounts")
        .order_by(db::col("id").asc())
        .pluck("password")
        .await
}

async fn enters(app: &Application, email: &str, password: &str) -> bool {
    let answer = app
        .post("/admin/login")
        .form([("email", email), ("password", password)])
        .await;

    answer.header("location") == Some("/admin")
}

/// Whether the browser is still signed in.
async fn is_in(browser: &mut Browser<'_>) -> bool {
    browser.get("/admin").await.status().as_u16() == 200
}

#[laravel::test]
async fn it_sets_the_password_and_ends_all_that_the_one_before_let_in() -> laravel::Result<()> {
    let (post, step) = (Post::default(), Step::default());
    step.state().remember_days = 30;
    let app = with_post(with_step(&step), &post).create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let ben = account("Ben", true).await?;
        step.clone().asks(&ada);
        let mut open = Browser::new(&app);
        let mut remembered = Browser::new(&app);
        for browser in [&mut open, &mut remembered] {
            browser.sign_in(&ada, true).await.assert_redirect_to(CODE);
            browser.type_code(RIGHT).await.assert_redirect_to("/admin");
            assert!(is_in(browser).await);
        }
        // One that typed the password and is asked for the code.
        let mut waits = Browser::new(&app);
        waits.sign_in(&ada, false).await.assert_redirect_to(CODE);
        let mut others = Browser::new(&app);
        others.sign_in(&ben, true).await.assert_redirect_to("/admin");
        let link = link_for(&app, &post, "ada@example.test").await.secret();
        assert_eq!(looked_at(&app, &link).await, "ada@example.test");

        let ran = typed(&app, "ada@example.test", "Ada").await?;
        ran.assert_successful();
        let said = said(&ran);
        assert!(
            said.contains(&format!("The user {} has the new password.", ada.id)),
            "{said}"
        );
        assert!(!said.contains("They can't open the admin"), "{said}");
        // As on the Users screen, nobody is mailed.
        post.none().await;

        assert!(!is_in(&mut open).await, "a session goes on");
        // As after its session has ended: what remembers the sign-in and the pass is all that it comes with.
        let mut comes_back = app.get("/admin");
        for cookie in ["remember_web", "admin_passed"] {
            let kept = remembered.holds(cookie).unwrap_or_else(|| panic!("no {cookie}"));
            comes_back = comes_back.cookie(cookie, &kept);
        }
        comes_back.await.assert_redirect_to("/admin/login");
        waits.type_code(RIGHT).await;
        assert!(
            !is_in(&mut waits).await,
            "a sign-in begun with the password before goes on"
        );
        assert_eq!(looked_at(&app, &link).await, serde_json::Value::Null, "the link works");
        assert!(is_in(&mut others).await, "and nobody else is signed out");

        // The new one is a password like any other, and the step after it goes on.
        assert!(!enters(&app, "ada@example.test", PASSWORD).await);
        let mut again = Browser::new(&app);
        let form = [("email", "ada@example.test"), ("password", MARKER)];
        again.post("/admin/login", &form).await.assert_redirect_to(CODE);
        assert!(!is_in(&mut again).await, "the step still asks");
        again.type_code(RIGHT).await.assert_redirect_to("/admin");
        let stored = named("Ada").await?.password;
        assert!(
            stored.as_str().starts_with('$') && !stored.as_str().contains(MARKER),
            "stored as a hash"
        );

        Ok(())
    })
    .await
}

/// Whoever set the last password by a mailed link is asked for more than a code by mail. This one came by no mail.
#[laravel::test]
async fn a_password_from_here_did_not_come_by_mail() -> laravel::Result<()> {
    let (post, step) = (Post::default(), Step::default());
    let app = with_post(with_step(&step), &post).create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let ben = account("Ben", true).await?;
        for name in ["ada", "ben"] {
            let link = link_for(&app, &post, &format!("{name}@example.test")).await.secret();
            post::set(&app, &link, "set by a mailed link").await.assert_ok();
            post.letter().await;
        }
        typed(&app, "ada@example.test", "Ada").await?.assert_successful();

        // `forget` says whether there was something to end.
        assert!(
            !by_mail::forget(&ada.id.to_string()).await?,
            "it is still taken for one that came by mail"
        );
        assert!(by_mail::forget(&ben.id.to_string()).await?, "nobody else's is touched");

        Ok(())
    })
    .await
}

/// The address is found as it is stored, in whatever plain capitals, and an id names somebody as well. White space round
/// either is nobody's.
#[laravel::test(app = with_the_marker)]
async fn one_user_is_found_by_the_address_or_the_id(app: Application) -> laravel::Result<()> {
    let ada = account("Ada", true).await?;
    account("Ben", true).await?;
    let id = ada.id.to_string();
    for person in ["ada@example.test", "ADA@Example.Test", "' ada@example.test '", &id] {
        let before = named("Ada").await?.password;
        let bens = named("Ben").await?.password;
        let ran = unseen(&app, person).await;
        ran.assert_successful();
        assert!(said(&ran).contains("has the new password"), "{person}");
        assert_ne!(before.as_str(), named("Ada").await?.password.as_str(), "{person}");
        assert_eq!(bens.as_str(), named("Ben").await?.password.as_str(), "{person}");
    }
    assert!(enters(&app, "ada@example.test", MARKER).await);

    // An address stored in capitals, as an application's own form may have it.
    db::table("accounts")
        .filter(db::col("id").eq(ada.id))
        .update(values! { email: "Ada@Example.TEST" })
        .await?;
    unseen(&app, "ada@example.test").await.assert_successful();

    Ok(())
}

#[laravel::test(app = with_the_marker)]
async fn an_address_or_an_id_that_nobody_has_changes_nothing(app: Application) -> laravel::Result<()> {
    let ada = account("Ada", true).await?;
    let before = passwords().await?;
    let (padded, plus) = (format!("0{}", ada.id), format!("+{}", ada.id));
    for person in [
        "eve@example.test",
        "ada",
        "%",
        "ada@example.tes_",
        "Ada",
        "''",
        "' '",
        "999999999",
        "99999999999999999999999999",
        &padded,
        &plus,
        "ada@example.test\u{0}",
    ] {
        // Said before anybody is asked for a password.
        let ran = app.command(&format!("admin:new-password {person}")).await;
        assert!(ran.questions().is_empty(), "{person}: {:?}", ran.questions());
        refuses(&before, &ran, "Nobody has that id or signs in with that.").await?;
    }

    Ok(())
}

/// Two accounts under one address in other capitals, on a table that has no index against it. Which one is meant nobody
/// can say but whoever asks, by the id.
#[laravel::test(app = with_the_marker)]
async fn an_address_that_two_have_changes_neither(app: Application) -> laravel::Result<()> {
    otwdesign_admin::install().await?;
    with_address_column("varchar(255)").await?;
    let mut ids = Vec::new();
    for (name, email) in [
        ("One", "ada@example.test"),
        ("Two", "Ada@Example.test"),
        ("Other", "ben@example.test"),
    ] {
        db::table("accounts")
            .insert(values! { name: name, email: email, password: "x" })
            .await?;
        ids.push(named(name).await?.id);
    }
    let before = passwords().await?;
    for person in ["ada@example.test", "Ada@Example.test", "ADA@EXAMPLE.TEST"] {
        let ran = app.command(&format!("admin:new-password {person}")).await;
        assert!(ran.questions().is_empty(), "{person}");
        refuses(
            &before,
            &ran,
            &format!("More than one user signs in with that: {}, {}.", ids[0], ids[1]),
        )
        .await?;
    }
    // What it says to do, done.
    unseen(&app, &format!("--id {}", ids[1])).await.assert_successful();
    let after = passwords().await?;
    assert_eq!((&after[0], &after[2]), (&before[0], &before[2]));
    assert_ne!(after[1], before[1]);
    drops_the_column().await
}

/// A column that ignores accents, or a space at the end, reads another address as the one that was typed. That one is
/// somebody else's until whoever asks says so.
#[laravel::test(app = with_the_marker)]
async fn an_address_the_database_only_reads_as_the_same_is_not_taken_for_theirs(
    app: Application,
) -> laravel::Result<()> {
    otwdesign_admin::install().await?;
    let (column, stored) = match database().0.as_str() {
        "postgres" => match ignores_accents_on_postgres().await? {
            Some(column) => (column, "\u{e1}da@example.test"),
            // Nor has it another one that reads two addresses as the same.
            None => return Ok(()),
        },
        "mysql" | "mariadb" => (
            "varchar(255) character set utf8mb4 collate utf8mb4_unicode_ci",
            "\u{e1}da@example.test",
        ),
        _ => ("varchar(255) collate rtrim", "ada@example.test "),
    };
    with_address_column(column).await?;
    db::table("accounts")
        .insert(values! { name: "Somebody else", email: stored, password: "x" })
        .await?;
    let id = named("Somebody else").await?.id;
    let before = passwords().await?;
    let ran = app.command("admin:new-password ada@example.test").await;
    assert!(ran.questions().is_empty());
    refuses(
        &before,
        &ran,
        &format!("reads what the user {id} signs in with as the same"),
    )
    .await?;

    // Typed as it is stored, and by the id, it is theirs.
    if !stored.ends_with(' ') {
        unseen(&app, stored).await.assert_successful();
    }
    unseen(&app, &format!("--id {id}")).await.assert_successful();
    drops_the_column().await
}

/// On a terminal it asks, twice, and what is in the settings is not used: one that was left there would become
/// somebody's password with nobody the wiser.
#[laravel::test]
async fn on_a_terminal_it_asks_twice_and_reads_no_setting() -> laravel::Result<()> {
    let app = told(bare(), "left in the settings");
    app.scope(async || {
        account("Ada", true).await?;
        let before = passwords().await?;
        let differ = app
            .command("admin:new-password ada@example.test")
            .expects_password(first("Ada").await?, MARKER)
            .expects_password(AGAIN, "marker-9c1e-new-passwort")
            .await;
        refuses(&before, &differ, "The two passwords differ.").await?;

        typed(&app, "ada@example.test", "Ada").await?.assert_successful();
        assert!(enters(&app, "ada@example.test", MARKER).await);
        assert!(!enters(&app, "ada@example.test", "left in the settings").await);

        Ok(())
    })
    .await
}

#[laravel::test]
async fn with_no_terminal_and_no_setting_it_changes_nothing() -> laravel::Result<()> {
    // Set to nothing, and to a word the framework reads as nothing.
    for password in ["", "null", "(empty)"] {
        let app = told(bare(), password);
        app.scope(async || {
            account("Ada", true).await?;
            let before = passwords().await?;
            let ran = unseen(&app, "ada@example.test").await;
            let why = "There is no terminal to ask on, and ADMIN_NEW_PASSWORD is not set.";
            refuses(&before, &ran, why).await?;
            db::table("model_has_roles").delete().await?;
            db::table("accounts").delete().await?;

            Ok::<_, laravel::Error>(())
        })
        .await?;
    }

    Ok(())
}

#[laravel::test(app = create)]
async fn what_the_users_screen_would_refuse_is_refused(app: Application) -> laravel::Result<()> {
    account("Ada", true).await?;
    let before = passwords().await?;
    let long = "p".repeat(10_000);
    for (password, why) in [
        ("short", "Password must be at least 8 characters."),
        ("two\nlines-of-a-password", "Password"),
        ("nul\u{0}in-the-password", "Password"),
        (long.as_str(), "Password"),
    ] {
        let ran = app
            .command("admin:new-password ada@example.test")
            .expects_password(first("Ada").await?, password)
            .expects_password(AGAIN, password)
            .await;
        assert!(!format!("{}{}", ran.output(), ran.error_output()).contains(password));
        refuses(&before, &ran, why).await?;
    }
    // A password of spaces alone can't be typed at sign-in. The prompt takes it for no answer, so it comes from the
    // settings.
    let app = told(bare(), "         ");
    app.scope(async || {
        account("Ada", true).await?;
        let before = passwords().await?;
        refuses(&before, &unseen(&app, "ada@example.test").await, "").await
    })
    .await
}

#[laravel::test(app = with_the_marker)]
async fn it_takes_no_password_on_the_command_line(app: Application) -> laravel::Result<()> {
    account("Ada", true).await?;
    let before = passwords().await?;
    for line in [
        "admin:new-password ada@example.test marker-9c1e-new-password",
        "admin:new-password ada@example.test --password marker-9c1e-new-password",
        "admin:new-password ada@example.test --password=marker-9c1e-new-password",
        "admin:new-password",
    ] {
        app.command(line).await.assert_failed();
        assert_eq!(before, passwords().await?, "{line}");
    }

    Ok(())
}

/// The password is set for whoever the application has, and whether it opens the admin is said. What it says to do about
/// it is done here as it is printed.
#[laravel::test(app = with_the_marker)]
async fn somebody_no_role_lets_in_is_told_apart(app: Application) -> laravel::Result<()> {
    let nora = account("Nora", false).await?;
    let ran = unseen(&app, "nora@example.test").await;
    ran.assert_successful();
    let told = said(&ran);
    assert!(
        told.contains(&format!("The user {} has the new password.", nora.id)),
        "{told}"
    );
    let gives = format!("permission:assign-role administrator {}", nora.id);
    assert!(
        told.contains("They can't open the admin with it") && told.contains(&format!("`{gives}`")),
        "{told}"
    );
    assert!(!enters(&app, "nora@example.test", MARKER).await);

    app.command(&gives).await.assert_successful();
    assert!(
        enters(&app, "nora@example.test", MARKER).await,
        "what it says to run lets them in"
    );
    assert!(!said(&unseen(&app, "nora@example.test").await).contains("They can't open the admin"));

    // A role that opens nothing but one's own profile is a way in all the same, if the site lets it be one.
    let sam = account_as("Sam", SUBSCRIBER).await?;
    let told = said(&unseen(&app, &sam.id.to_string()).await);
    let may = enters(&app, "sam@example.test", MARKER).await;
    assert_eq!(told.contains("They can't open the admin"), !may, "{told}");

    Ok(())
}

/// The step after the password stays, and so does the sentence about it. How to end it is named only where the step has a
/// command for that.
#[laravel::test]
async fn a_step_after_the_password_is_named_with_what_ends_it() -> laravel::Result<()> {
    for command in [None, Some("watchword:reset")] {
        let step = Step::default();
        step.state().reset_command = command;
        let app = told(with_step(&step), MARKER);
        app.scope(async || {
            let ada = account("Ada", true).await?;
            let told = said(&unseen(&app, "ada@example.test").await);
            assert!(
                told.contains("if they had to type a code, they still have to."),
                "{told}"
            );
            let ends = format!("`watchword:reset {}`", ada.id);
            assert_eq!(told.contains(&ends), command.is_some(), "{told}");
            assert_eq!(
                told.contains("takes away what they set up"),
                command.is_some(),
                "{told}"
            );
            db::table("model_has_roles").delete().await?;
            db::table("accounts").delete().await?;

            Ok::<_, laravel::Error>(())
        })
        .await?;
    }
    // And where nothing asks after the password, there is no word of it.
    let app = with_the_marker();
    app.scope(async || {
        account("Ada", true).await?;
        let told = said(&unseen(&app, "ada@example.test").await);
        assert!(!told.contains("code"), "{told}");

        Ok(())
    })
    .await
}

/// An application whose Users screen shows a part of its users: its staff.
#[model(table = "accounts")]
#[derive(Authenticatable)]
struct Staff {
    id: i64,
    name: String,
    email: String,
    #[serde(skip)]
    password: PasswordHash,
    #[serde(skip)]
    remember_token: Option<RememberToken>,
    staff: bool,
}

impl AdminUser for Staff {
    fn admin_name(&self) -> String {
        self.name.clone()
    }

    fn admin_email(&self) -> String {
        self.email.clone()
    }

    fn admin_users() -> Builder<Self> {
        Self::query().filter(Self::staff.eq(true))
    }

    async fn admin_create(new: NewUser) -> laravel::Result<Self> {
        create!(Self {
            name: new.name,
            email: new.email,
            password: new.password,
            staff: true
        })
        .await
    }

    async fn admin_update(mut self, changes: UserChanges) -> laravel::Result<()> {
        if let Some(password) = changes.password {
            update!(self { password: password }).await?;
        }
        update!(self {
            name: changes.name,
            email: changes.email
        })
        .await
    }

    async fn admin_delete(self) -> laravel::Result<()> {
        self.delete().await
    }
}

fn with_staff() -> Application {
    let app = base()
        .with_auth(|auth, _| {
            auth.session::<model::Users<Staff>>();
        })
        .with_providers(|providers| {
            providers.add(otwdesign_admin::service_provider::<Staff>());
        });

    told(app, MARKER)
}

/// Whom the application leaves out of the Users screen signs in all the same, and nobody can help them there.
#[laravel::test(app = with_staff)]
async fn whoever_the_users_screen_leaves_out_has_one_too(app: Application) -> laravel::Result<()> {
    otwdesign_admin::install().await?;
    let hal = create!(Staff {
        name: "Hal",
        email: "hal@example.test",
        password: PASSWORD,
        staff: false
    })
    .await?;
    hal.assign_role(ADMINISTRATOR).await?;
    unseen(&app, "hal@example.test").await.assert_successful();
    assert!(enters(&app, "hal@example.test", MARKER).await);

    Ok(())
}

/// The admin's table comes with `migrate`. A site that has the new program and not yet its tables is told so before
/// anybody types a password.
#[laravel::test]
async fn before_migrate_it_says_what_to_run() -> laravel::Result<()> {
    let app = on_a_database_of_its_own("admin_set_password_tables").await?;
    app.scope(async || {
        let ran = app.command("admin:new-password ada@example.test").await;
        ran.assert_exit_code(1);
        assert!(ran.questions().is_empty());
        assert!(said(&ran).contains("Run `migrate`"), "{}", said(&ran));

        app.command("migrate --force").await.assert_successful();
        let ran = app.command("admin:new-password ada@example.test").await;
        assert!(said(&ran).contains("Nobody has"), "and then it looks: {}", said(&ran));

        Ok(())
    })
    .await
}

/// Somebody else has the account: the command waits for them, and goes by what is so then. It takes two connections, and
/// SQLite lets one writer in at a time.
#[laravel::test]
async fn it_waits_for_whoever_has_the_account_and_goes_by_what_is_so_then() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let app = builder_on_a_database_of_its_own("admin_set_password_waits")
        .await?
        .with_env("ADMIN_NEW_PASSWORD", MARKER)
        .create();
    app.scope(async || {
        app.command("migrate --force").await.assert_successful();
        for (does, is_set) in [
            ("nothing", true),
            ("a new name", true),
            ("another address", false),
            ("deleted", false),
        ] {
            let ben = account("Ben", true).await?;
            let holds = async {
                db::transaction(async |_| {
                    let theirs = || db::table("accounts").filter(db::col("id").eq(ben.id));
                    theirs().lock_for_update().value::<String>("name").await?.expect("Ben");
                    let runs = laravel::task::spawn(unseen(&app, "ben@example.test").into_future());
                    until_somebody_waits().await?;
                    match does {
                        "a new name" => {
                            theirs().update(values! { name: "Benjamin" }).await?;
                        }
                        "another address" => {
                            theirs().update(values! { email: "benjamin@example.test" }).await?;
                        }
                        "deleted" => {
                            theirs().delete().await?;
                        }
                        _ => {}
                    }

                    Ok::<_, laravel::Error>(runs)
                })
                .await
            };
            let ran = holds.await?.await?;
            let told = said(&ran);
            ran.assert_exit_code(u8::from(!is_set));
            assert_eq!(told.contains("has the new password"), is_set, "{does}: {told}");
            assert_eq!(
                told.contains("Who that is has changed since you began"),
                !is_set,
                "{does}: {told}"
            );
            let now = Account::query().first().await?;
            if let Some(now) = now {
                assert_eq!(now.password.as_str() != ben.password.as_str(), is_set, "{does}");
                assert_eq!(
                    now.name,
                    if does == "a new name" { "Benjamin" } else { "Ben" },
                    "nothing of theirs is undone"
                );
            }
            db::table("model_has_roles").delete().await?;
            Account::query().delete().await?;
        }

        Ok(())
    })
    .await
}

/// Whoever has the account for longer than the change has: it ends by itself, says that nothing was changed, and what
/// it says to do works.
#[laravel::test]
async fn it_ends_when_the_account_is_held_for_too_long() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let app = builder_on_a_database_of_its_own("admin_set_password_held")
        .await?
        .with_env("ADMIN_NEW_PASSWORD", MARKER)
        .create();
    app.scope(async || {
        app.command("migrate --force").await.assert_successful();
        let ben = account("Ben", true).await?;
        let before = passwords().await?;
        db::transaction(async |_| {
            let theirs = Account::query().filter(Account::id.eq(ben.id));
            theirs.lock_for_update().first().await?.expect("Ben");
            let began = Instant::now();
            let ran = laravel::task::spawn(unseen(&app, "ben@example.test").into_future()).await?;
            let took = began.elapsed().as_secs();
            assert!((8..=20).contains(&took), "{took} s");
            refuses(&before, &ran, "Run this again.").await
        })
        .await?;
        unseen(&app, "ben@example.test").await.assert_successful();
        assert_ne!(before, passwords().await?);

        Ok(())
    })
    .await
}

async fn runs(sql: &str) -> laravel::Result<()> {
    db::default_connection()?
        .query(AssertSqlSafe(sql.to_owned()))
        .unprepared()
        .await
        .map(drop)
}

/// Waits until a statement at the server waits for a row.
async fn until_somebody_waits() -> laravel::Result<()> {
    let on_postgres = database().0 == "postgres";
    let waits = if on_postgres {
        "select count(*) from pg_stat_activity where datname = current_database() and wait_event_type = 'Lock'"
    } else {
        "select count(*) from information_schema.innodb_trx where trx_state = 'LOCK WAIT'"
    };
    for _ in 0..80 {
        // MySQL and MariaDB answer with what they last said where somebody asked within the tenth of a second before.
        laravel::task::sleep(150.milliseconds()).await;
        // Within a transaction, which the caller has, PostgreSQL goes on with what it saw at the first look.
        if on_postgres {
            runs("select pg_stat_clear_snapshot()").await?;
        }
        let many: Option<(i64,)> = db::default_connection()?.query(waits).select_one_as().await?;
        if many.is_some_and(|(many,)| many > 0) {
            return Ok(());
        }
    }
    panic!("nobody waits for the account");
}

/// The accounts in front of the table for this test's connection, with an address column of the test's choosing and no
/// index on it.
async fn with_address_column(email: &str) -> laravel::Result<()> {
    let table = match database().0.as_str() {
        "mysql" | "mariadb" => format!(
            "create temporary table accounts (id bigint unsigned not null auto_increment primary key, \
             name varchar(255) not null, email {email} not null, password varchar(255) not null, \
             remember_token varchar(100) null, staff tinyint(1) not null default 0, created_at timestamp null, \
             updated_at timestamp null)"
        ),
        "postgres" => format!(
            "create temporary table accounts (id bigserial primary key, name varchar(255) not null, \
             email {email} not null, password varchar(255) not null, remember_token varchar(100) null, \
             staff boolean not null default false, created_at timestamptz null, updated_at timestamptz null)"
        ),
        _ => format!(
            "create temporary table accounts (id integer primary key autoincrement, name varchar(255) not null, \
             email {email} not null, password varchar(255) not null, remember_token varchar(100) null, \
             staff boolean not null default 0, created_at datetime null, updated_at datetime null)"
        ),
    };

    db::default_connection()?
        .query(AssertSqlSafe(table))
        .statement()
        .await
        .map(drop)
}

/// MySQL and MariaDB end a transaction, the test's own among them, at any other `drop table`; PostgreSQL and SQLite name
/// the temporary table by where it is kept.
async fn drops_the_column() -> laravel::Result<()> {
    let drops = match database().0.as_str() {
        "mysql" | "mariadb" => "drop temporary table accounts",
        "postgres" => "drop table pg_temp.accounts",
        _ => "drop table temp.accounts",
    };

    db::default_connection()?.query(drops).statement().await.map(drop)
}
