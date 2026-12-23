//! `admin:first-admin`: how a new site gets its first way in, and why it is no second one.

mod common;

use common::*;
use laravel::db;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use otwdesign_admin::capability::ADMINISTRATOR;
use spatie_permission::HasRoles;

/// A password nothing else in the tests uses, so that finding it anywhere means it was said.
const MARKER: &str = "marker-7f3a-first-admin";

fn given(name: &str, email: &str, password: &str) -> Application {
    bare()
        .with_envs([
            ("ADMIN_FIRST_NAME", name),
            ("ADMIN_FIRST_EMAIL", email),
            ("ADMIN_FIRST_PASSWORD", password),
        ])
        .create()
}

fn told() -> Application {
    given("  Ada Admin ", " Ada@Example.Test ", MARKER)
}

async fn accounts() -> u64 {
    Account::query().count().await.unwrap()
}

async fn sign_in(app: &Application, email: &str, password: &str) -> TestResponse {
    app.post("/admin/login")
        .form([("email", email), ("password", password)])
        .await
}

#[laravel::test(app = told)]
async fn it_makes_an_administrator_who_can_sign_in(app: Application) -> laravel::Result<()> {
    app.command("admin:install").await.assert_successful();
    let ran = app.command("admin:first-admin").await;
    ran.assert_successful();
    // The password is the person's own, and is said back nowhere.
    ran.assert_output_missing(MARKER).assert_error_output_missing(MARKER);

    assert_eq!(accounts().await, 1);
    let ada = Account::query().first().await?.expect("the administrator");
    // Trimmed and in lowercase, as the Users screen's add form stores a name and an address.
    assert_eq!(
        (ada.name.as_str(), ada.email.as_str()),
        ("Ada Admin", "ada@example.test")
    );
    assert!(ada.has_role(ADMINISTRATOR).await?);
    assert_eq!(ada.get_role_names().await?.len(), 1, "that role and no other");
    let stored: String = db::table("accounts").value("password").await?.expect("a password");
    assert!(!stored.contains(MARKER) && stored.starts_with('$'), "stored as a hash");

    sign_in(&app, "ada@example.test", MARKER)
        .await
        .assert_redirect_to("/admin");
    let refused = sign_in(&app, "ada@example.test", "not the password").await;
    assert_ne!(refused.header("location"), Some("/admin"));

    Ok(())
}

fn told_of_someone_else() -> Application {
    given("Mallory", "mallory@example.test", "another-password-9")
}

#[laravel::test(app = told_of_someone_else)]
async fn once_there_is_an_administrator_it_changes_nothing(app: Application) -> laravel::Result<()> {
    let ada = account("Ada", true).await?;
    let before: String = db::table("accounts").value("password").await?.expect("a password");

    let ran = app.command("admin:first-admin").await;
    ran.assert_successful();
    let said = format!("{} {}", ran.output(), ran.error_output());
    assert!(said.contains("already an administrator"), "{said}");
    assert_eq!(accounts().await, 1, "nobody was added");
    let after: String = db::table("accounts").value("password").await?.expect("a password");
    assert_eq!(before, after, "and the one who is there keeps their password");
    assert!(ada.has_role(ADMINISTRATOR).await?);
    // On a terminal it asks nothing either: no password is typed for nothing.
    let asked = create().command("admin:first-admin").await;
    assert!(asked.questions().is_empty(), "{:?}", asked.questions());

    Ok(())
}

#[laravel::test(app = create)]
async fn where_nobody_can_be_asked_and_a_setting_is_missing_it_makes_nobody(_: Application) -> laravel::Result<()> {
    // Each of the three left out, or set to nothing, which the framework reads as left out.
    for (name, email, password, missing) in [
        ("", "ada@example.test", MARKER, "ADMIN_FIRST_NAME is not set"),
        ("Ada", "", MARKER, "ADMIN_FIRST_EMAIL is not set"),
        ("Ada", "ada@example.test", "", "ADMIN_FIRST_PASSWORD is not set"),
        (
            "null",
            "(null)",
            "empty",
            "ADMIN_FIRST_NAME and ADMIN_FIRST_EMAIL and ADMIN_FIRST_PASSWORD are not set",
        ),
    ] {
        let app = given(name, email, password);
        let outcome = app
            .scope(async || {
                app.command("admin:install").await.assert_successful();
                let ran = app.command("admin:first-admin --no-interaction").await;
                ran.assert_exit_code(1);
                let said = one_line(&format!("{} {}", ran.output(), ran.error_output()));
                assert!(said.contains(missing), "{said}");
                assert!(
                    said.contains("The command reads ADMIN_FIRST_NAME, ADMIN_FIRST_EMAIL and ADMIN_FIRST_PASSWORD"),
                    "{said}"
                );
                assert!(!said.contains(MARKER), "{said}");
                assert_eq!(accounts().await, 0);

                Ok::<_, laravel::Error>(())
            })
            .await;
        outcome?;
    }

    Ok(())
}

/// What a command wrote, on one line: the console wraps what it prints.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[laravel::test(app = create)]
async fn on_a_terminal_it_asks_and_takes_the_password_twice(app: Application) -> laravel::Result<()> {
    app.command("admin:install").await.assert_successful();
    // Two passwords that differ make nobody.
    let differ = app
        .command("admin:first-admin")
        .expects_question("The administrator's name", "Ada Admin")
        .expects_question("Their email address", "ada@example.test")
        .expects_password("Choose a password", MARKER)
        .expects_password("The same password again", "marker-7f3a-first-admim")
        .await;
    differ.assert_exit_code(1);
    assert_eq!(accounts().await, 0);
    differ.assert_output_missing(MARKER).assert_error_output_missing(MARKER);

    let ran = app
        .command("admin:first-admin")
        .expects_question("The administrator's name", "Ada Admin")
        .expects_question("Their email address", "ada@example.test")
        .expects_password("Choose a password", MARKER)
        .expects_password("The same password again", MARKER)
        .await;
    ran.assert_successful();
    ran.assert_output_missing(MARKER).assert_error_output_missing(MARKER);
    assert_eq!(accounts().await, 1);
    sign_in(&app, "ada@example.test", MARKER)
        .await
        .assert_redirect_to("/admin");

    Ok(())
}

#[laravel::test(app = create)]
async fn what_the_users_screen_would_refuse_is_refused(_: Application) -> laravel::Result<()> {
    let long = "p".repeat(10_000);
    for (name, email, password) in [
        ("Ada\u{7}Admin", "ada@example.test", MARKER),
        ("Ada\u{202e}Admin", "ada@example.test", MARKER),
        (&*"n".repeat(256), "ada@example.test", MARKER),
        ("Ada", "ada", MARKER),
        ("Ada", "ada@localhost", MARKER),
        ("Ada", "ädä@example.test", MARKER),
        ("Ada", "ada@exam\u{0}ple.test", MARKER),
        ("Ada", "ada@example.test", "short"),
        ("Ada", "ada@example.test", "two\nlines-of-a-password"),
        ("Ada", "ada@example.test", "nul\u{0}in-the-password"),
        ("Ada", "ada@example.test", long.as_str()),
    ] {
        let app = create();
        let outcome = app
            .scope(async || {
                app.command("admin:install").await.assert_successful();
                // Typed at the prompts, so that nothing of the framework's reading of a setting
                // stands between what is typed and the rules.
                let ran = app
                    .command("admin:first-admin")
                    .expects_question("The administrator's name", name)
                    .expects_question("Their email address", email)
                    .expects_password("Choose a password", password)
                    .expects_password("The same password again", password)
                    .await;
                ran.assert_exit_code(1);
                let said = one_line(&format!("{} {}", ran.output(), ran.error_output()));
                assert!(said.contains("Nothing was created."), "{said}");
                assert!(!said.contains(password), "{said}");
                assert_eq!(accounts().await, 0, "{name:?} {email:?}");

                Ok::<_, laravel::Error>(())
            })
            .await;
        outcome?;
    }

    // A password of spaces alone can't be typed at sign-in. The prompt takes it for no answer,
    // and from the environment it is refused by the rule or read as not set: nobody is made.
    let app = given("Ada", "ada@example.test", "         ");
    let outcome = app
        .scope(async || {
            app.command("admin:install").await.assert_successful();
            app.command("admin:first-admin --no-interaction")
                .await
                .assert_exit_code(1);
            assert_eq!(accounts().await, 0);

            Ok::<_, laravel::Error>(())
        })
        .await;
    outcome?;

    Ok(())
}

#[laravel::test(app = told)]
async fn before_the_installer_has_run_it_says_what_to_run(app: Application) {
    let ran = app.command("admin:first-admin").await;
    ran.assert_exit_code(1);
    let said = one_line(&format!("{} {}", ran.output(), ran.error_output()));
    assert!(said.contains("`admin:install`"), "{said}");
    assert_eq!(accounts().await, 0);
}

#[laravel::test(app = told)]
async fn a_user_who_is_already_there_is_never_changed(app: Application) -> laravel::Result<()> {
    // Someone of the application's own has the address, in other capitals, and no role.
    otwdesign_admin::install().await?;
    let theirs = laravel::model::create!(Account {
        name: "Someone",
        email: "ada@example.test",
        password: PASSWORD,
        staff: false,
    })
    .await?;
    let before: String = db::table("accounts").value("password").await?.expect("a password");

    let ran = app.command("admin:first-admin").await;
    ran.assert_exit_code(1);
    let said = one_line(&format!("{} {}", ran.output(), ran.error_output()));
    assert!(said.contains("already exists. Nothing was changed."), "{said}");
    assert!(!said.contains(MARKER), "{said}");
    assert_eq!(accounts().await, 1);
    assert!(theirs.get_role_names().await?.is_empty(), "they were given no role");
    let after: String = db::table("accounts").value("password").await?.expect("a password");
    assert_eq!(before, after, "and keep their password");
    sign_in(&app, "ada@example.test", MARKER)
        .await
        .assert_redirect_to("/admin/login");

    Ok(())
}

#[laravel::test(app = told)]
async fn it_takes_no_password_on_the_command_line(app: Application) {
    app.command("admin:install").await.assert_successful();
    for line in [
        "admin:first-admin --password marker-7f3a-first-admin",
        "admin:first-admin marker-7f3a-first-admin",
        "admin:first-admin --email ada@example.test",
    ] {
        app.command(line).await.assert_failed();
        assert_eq!(accounts().await, 0, "{line}");
    }
}

/// The look for the address is the command's own, and doesn't lean on the users table's unique
/// index: an application that has none still gets no second user under an address.
#[laravel::test(app = told)]
async fn a_taken_address_is_found_without_the_tables_index(_: Application) -> laravel::Result<()> {
    // MySQL and MariaDB end a transaction at a change to a table, the tests' own among them.
    if matches!(database().0.as_str(), "mysql" | "mariadb") {
        return Ok(());
    }
    let app = told();
    app.scope(async || {
        otwdesign_admin::install().await?;
        db::default_connection()?
            .schema()
            .alter("accounts", |table| {
                table.drop_unique(["email"]);
            })
            .await?;
        laravel::model::create!(Account {
            name: "Someone",
            email: "ada@example.test",
            password: PASSWORD,
            staff: false,
        })
        .await?;

        let ran = app.command("admin:first-admin").await;
        ran.assert_exit_code(1);
        let said = one_line(&format!("{} {}", ran.output(), ran.error_output()));
        assert!(said.contains("already exists. Nothing was changed."), "{said}");
        assert_eq!(accounts().await, 1);

        Ok::<_, laravel::Error>(())
    })
    .await
}
