//! `admin:first-admin`: how a new site gets its first way in, and why it is no second one.

mod common;

use common::*;
use laravel::auth::{Authenticatable, RememberToken};
use laravel::db::{self, AssertSqlSafe, Builder};
use laravel::hash::PasswordHash;
use laravel::model::{self, create, model, update};
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use otwdesign_admin::capability::{ADMINISTRATOR, EDITOR};
use otwdesign_admin::{AdminUser, NewUser, UserChanges};
use spatie_permission::{HasRoles, PermissionRegistrar};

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
    // On a terminal it asks nothing either: no password is typed for nothing. The control is a
    // site with nobody yet, where the same command does ask.
    let on_a_terminal = create();
    let asked = on_a_terminal
        .scope(async || {
            account("Ada", true).await?;
            let asked = on_a_terminal.command("admin:first-admin").await;
            let said = format!("{} {}", asked.output(), asked.error_output());
            assert!(said.contains("already an administrator"), "{said}");
            let nothing = asked.questions().is_empty();
            Account::query().delete().await?;
            db::table("model_has_roles").delete().await?;
            let control = on_a_terminal.command("admin:first-admin").await;

            Ok::<_, laravel::Error>((nothing, control.questions().len()))
        })
        .await?;
    assert!(asked.0, "it asked for something with an administrator there");
    assert!(asked.1 > 0, "and with nobody there it does ask");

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

/// An application's own user type whose list for the admin is narrower than its users: staff
/// only. Its new users start as not staff, as the example site's do.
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
        // The address `taken@example.test` stands for an application that stores an address its
        // own way: what it writes is not what the command looked for.
        let email = if new.name == "Clash" {
            "taken@example.test".to_owned()
        } else {
            new.email
        };
        create!(Staff {
            name: new.name,
            email: email,
            password: new.password,
            staff: false,
        })
        .await
    }

    async fn admin_update(mut self, changes: UserChanges) -> laravel::Result<()> {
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

fn with_staff(name: &str, email: &str) -> Application {
    base()
        .with_auth(|auth, _| {
            auth.session::<model::Users<Staff>>();
        })
        .with_providers(|providers| {
            providers.add(otwdesign_admin::service_provider::<Staff>());
        })
        .with_envs([
            ("ADMIN_FIRST_NAME", name),
            ("ADMIN_FIRST_EMAIL", email),
            ("ADMIN_FIRST_PASSWORD", MARKER),
        ])
        .create()
}

fn with_staff_told() -> Application {
    with_staff("Ada Admin", "ada@example.test")
}

async fn rows(table: &str) -> u64 {
    db::table(table).count().await.unwrap()
}

/// What the command makes has to be a way in. Where the application's list for the admin leaves
/// out the user its `admin_create` makes, the user is taken back with their role, every time: no
/// administrator who can change nothing, and not one more on each run.
#[laravel::test(app = with_staff_told)]
async fn a_user_the_admin_would_not_show_is_not_made(app: Application) -> laravel::Result<()> {
    app.command("admin:install").await.assert_successful();
    for _ in 0..3 {
        let ran = app.command("admin:first-admin").await;
        ran.assert_exit_code(1);
        let said = one_line(&format!("{} {}", ran.output(), ran.error_output()));
        assert!(
            said.contains("Nothing was created") && said.contains("`admin_users()` doesn't show"),
            "{said}"
        );
        assert!(!said.contains(MARKER), "{said}");
        assert_eq!(accounts().await, 0, "the user was taken back");
        assert_eq!(rows("model_has_roles").await, 0, "and so was the role");
    }

    Ok(())
}

/// Someone who holds the Administrator role is an administrator whether or not the admin shows
/// them: the command counts them, and is no second way in beside them.
#[laravel::test(app = with_staff_told)]
async fn an_administrator_the_admin_does_not_show_is_one_all_the_same(app: Application) -> laravel::Result<()> {
    app.command("admin:install").await.assert_successful();
    let hidden = create!(Staff {
        name: "Hal",
        email: "hal@example.test",
        password: PASSWORD,
        staff: false,
    })
    .await?;
    hidden.assign_role(ADMINISTRATOR).await?;

    let ran = app.command("admin:first-admin").await;
    ran.assert_successful();
    let said = one_line(&format!("{} {}", ran.output(), ran.error_output()));
    assert!(said.contains("already an administrator"), "{said}");
    assert_eq!(accounts().await, 1, "nobody was added");

    // A role's row left by a user who is gone is nobody: deleted by a query, which tells Spatie
    // nothing. The site then has no administrator, and the command says what stands in its way
    // here, which is the application's list and not that row.
    Staff::query().filter(Staff::id.eq(hidden.id)).delete().await?;
    assert_eq!(rows("model_has_roles").await, 1, "the row was left");
    let ran = app.command("admin:first-admin").await;
    let said = one_line(&format!("{} {}", ran.output(), ran.error_output()));
    assert!(!said.contains("already an administrator"), "{said}");
    assert!(said.contains("`admin_users()` doesn't show"), "{said}");

    Ok(())
}

fn with_staff_who_clash() -> Application {
    with_staff("Clash", "clash@example.test")
}

/// The users table's own unique index has the last word on an address: where the application
/// stores another address than the one the command looked for, and that one is taken, the
/// database's refusal is said as a taken address and nothing is kept.
#[laravel::test(app = with_staff_who_clash)]
async fn the_tables_own_index_refuses_an_address_the_look_did_not_find(app: Application) -> laravel::Result<()> {
    app.command("admin:install").await.assert_successful();
    create!(Staff {
        name: "Someone",
        email: "taken@example.test",
        password: PASSWORD,
        staff: true,
    })
    .await?;

    let ran = app.command("admin:first-admin").await;
    ran.assert_exit_code(1);
    let said = one_line(&format!("{} {}", ran.output(), ran.error_output()));
    assert!(said.contains("already exists. Nothing was changed."), "{said}");
    assert_eq!(accounts().await, 1);
    assert_eq!(rows("model_has_roles").await, 0);

    Ok(())
}

fn told_in_capitals() -> Application {
    given("Ada Admin", "Owner@Example.Test", MARKER)
}

/// An address is one user's in whatever capitals the table has it. The command stores an
/// address in lowercase; an application may have stored the same one as it was typed.
#[laravel::test(app = told_in_capitals)]
async fn an_address_stored_in_other_capitals_is_taken(app: Application) -> laravel::Result<()> {
    otwdesign_admin::install().await?;
    for (stored, others) in [("Owner@Example.Test", 0), ("OWNER@EXAMPLE.TEST", 1)] {
        Account::query().delete().await?;
        laravel::model::create!(Account {
            name: "Someone",
            email: stored,
            password: PASSWORD,
            staff: false,
        })
        .await?;
        // Addresses that are like it and are not it stand in nobody's way. The third begins and
        // ends as the address does, so the database hands it back with the one looked for.
        for other in [
            "owner@example.test.uk",
            "co-owner@example.test",
            "owner@example.test.owner@example.test",
            "o_ner@example.test",
        ]
        .iter()
        .take(others * 4)
        {
            laravel::model::create!(Account {
                name: "Other",
                email: *other,
                password: PASSWORD,
                staff: false,
            })
            .await?;
        }
        let before = accounts().await;

        let ran = app.command("admin:first-admin").await;
        ran.assert_exit_code(1);
        let said = one_line(&format!("{} {}", ran.output(), ran.error_output()));
        assert!(
            said.contains("already exists. Nothing was changed."),
            "{stored}: {said}"
        );
        assert_eq!(accounts().await, before, "{stored}");
        assert_eq!(rows("model_has_roles").await, 0, "{stored}");
    }

    // The control: with only the ones that are like it there, the administrator is made.
    let doubled = Account::email.eq("owner@example.test.owner@example.test");
    assert_eq!(Account::query().filter(doubled).count().await?, 1);
    Account::query().filter(Account::name.eq("Someone")).delete().await?;
    app.command("admin:first-admin").await.assert_successful();
    assert_eq!(
        Account::query()
            .filter(Account::email.eq("owner@example.test"))
            .count()
            .await?,
        1
    );

    Ok(())
}

fn told_in_small_letters() -> Application {
    given("Ada Admin", "info@example.test", MARKER)
}

/// One way a database is set up in which its own rule for capitals hides an address from a look
/// that leans on that rule.
struct Way {
    said: &'static str,
    /// The collation the address column is given, on MySQL and MariaDB.
    column: Option<&'static str>,
    /// The collation the server is told to take for utf8mb4 text that names none, on MariaDB
    /// (`character_set_collations`, which an operator sets for a whole server): a column made
    /// afterwards has it, and so has text the look turns into utf8mb4.
    servers: Option<&'static str>,
}

/// The ways for the database the tests run on. A Turkish rule makes the small letter of `I`
/// the dotless one, so `INFO` is not `info` to anything that goes by it; a binary one tells
/// every capital apart.
async fn ways_with_capitals() -> laravel::Result<Vec<Way>> {
    let column = |said, collation| Way {
        said,
        column: Some(collation),
        servers: None,
    };
    let servers = |said, collation| Way {
        said,
        column: None,
        servers: Some(collation),
    };
    let mut ways = match database().0.as_str() {
        "mysql" => vec![
            column("a binary column", "utf8mb4_bin"),
            column("a Turkish column", "utf8mb4_turkish_ci"),
        ],
        "mariadb" => vec![
            column("a binary column", "utf8mb4_bin"),
            column("a Turkish column", "utf8mb4_turkish_ci"),
            servers("a server whose utf8mb4 is Turkish", "utf8mb4_turkish_ci"),
            servers(
                "a server whose utf8mb4 is Turkish by Unicode 14",
                "utf8mb4_uca1400_turkish_ai_ci",
            ),
        ],
        // On PostgreSQL the column is given a Turkish collation by [`set_up`]; SQLite has none
        // to give.
        _ => vec![Way {
            said: "a Turkish column, where the database has one",
            column: None,
            servers: None,
        }],
    };
    // MariaDB 10 has no such setting: no server of it is set up like that.
    if db::default_connection()?.server_version().await?.starts_with("10.") {
        ways.retain(|way| way.servers.is_none());
    }

    Ok(ways)
}

/// Sets the database up in that way, and makes sure the way is what it is said to be: a test
/// on a column that folds as the plain letters do would pass whatever the look did.
///
/// On PostgreSQL the column is given a Turkish collation. MySQL and MariaDB end a transaction
/// at a change to a table, the tests' own among them, but not at a temporary table, which
/// stands in front of the table of its name for the one connection a test runs on, and goes
/// with it.
async fn set_up(way: &Way) -> laravel::Result<()> {
    let connection = db::default_connection()?;
    match database().0.as_str() {
        "postgres" => {
            connection
                .query("alter table accounts alter column email type varchar(255) collate \"tr-TR-x-icu\"")
                .statement()
                .await?;
            let small: Option<String> = connection
                .query("select lower('INFO' collate \"tr-TR-x-icu\")")
                .scalar()
                .await?;
            assert_eq!(small.as_deref(), Some("\u{131}nfo"), "the Turkish small letter of I");
        }
        "mysql" | "mariadb" => {
            if let Some(collation) = way.servers {
                connection
                    .query(AssertSqlSafe(format!(
                        "set session character_set_collations = 'utf8mb4={collation}'"
                    )))
                    .statement()
                    .await?;
                let small: Option<String> = connection
                    .query("select lower(convert('INFO' using utf8mb4))")
                    .scalar()
                    .await?;
                assert_eq!(
                    small.as_deref(),
                    Some("\u{131}nfo"),
                    "{collation}: text turned into utf8mb4 folds the Turkish way on this server now"
                );
            }
            let collate = way
                .column
                .map(|collation| format!("collate {collation}"))
                .unwrap_or_default();
            connection
                .query(AssertSqlSafe(format!(
                    "create temporary table accounts (id bigint unsigned not null auto_increment primary key, \
                     name varchar(255) not null, email varchar(255) character set utf8mb4 {collate} not null, \
                     password varchar(255) not null, remember_token varchar(100) null, \
                     staff tinyint(1) not null default 0, created_at timestamp null, updated_at timestamp null)"
                )))
                .statement()
                .await?;
            if way.column.is_some_and(|collation| collation.ends_with("_bin")) {
                let alike: Option<i64> = connection
                    .query("select 'A' collate utf8mb4_bin = 'a'")
                    .scalar()
                    .await?;
                assert_eq!(alike, Some(0), "a binary collation tells capitals apart");
            }
        }
        _ => {}
    }

    Ok(())
}

/// What the address column makes of capitals, once a row is in it: read off the column, so
/// that a way that didn't take is seen.
async fn the_column_is_set_up(way: &Way) -> laravel::Result<()> {
    if !matches!(database().0.as_str(), "mysql" | "mariadb") {
        return Ok(());
    }
    let connection = db::default_connection()?;
    let collation: Option<String> = connection
        .query("select collation(email) from accounts limit 1")
        .scalar()
        .await?;
    let meant = way.column.or(way.servers);
    assert_eq!(collation.as_deref(), meant, "{}: the column's collation", way.said);
    let stored: Option<String> = connection.query("select email from accounts limit 1").scalar().await?;
    if meant.is_some_and(|meant| meant.contains("turkish")) && stored.is_some_and(|stored| stored.starts_with('I')) {
        let found: Option<i64> = connection
            .query("select count(*) from accounts where lower(email) = 'info@example.test'")
            .scalar()
            .await?;
        assert_eq!(
            found,
            Some(0),
            "{}: a look that leans on the column's rule doesn't find an address stored with a capital I",
            way.said
        );
    }

    Ok(())
}

/// Puts back what [`set_up`] changed for the connection, which other tests go on using.
async fn put_back(way: &Way) -> laravel::Result<()> {
    if !matches!(database().0.as_str(), "mysql" | "mariadb") {
        return Ok(());
    }
    let connection = db::default_connection()?;
    connection.query("drop temporary table accounts").statement().await?;
    if way.servers.is_some() {
        connection
            .query("set session character_set_collations = default")
            .statement()
            .await?;
    }

    Ok(())
}

/// The look for a taken address is the command's own, letter for letter but for the capitals of
/// plain letters: it leans on no rule of the database's for capitals, the column's or the
/// server's. Where the database's rule would hide `INFO@…` from `info@…` (a Turkish one), or
/// tells every capital apart (a binary one), the address is still someone's. Each stored
/// spelling below is refused; the control at the end is a stored address that is another one,
/// and the administrator is made.
#[laravel::test(app = told_in_small_letters)]
async fn a_taken_address_is_found_whatever_the_databases_way_with_capitals(app: Application) -> laravel::Result<()> {
    otwdesign_admin::install().await?;
    for way in ways_with_capitals().await? {
        let said_of = way.said;
        set_up(&way).await?;
        for stored in ["INFO@EXAMPLE.TEST", "Info@Example.Test", "info@example.test"] {
            Account::query().delete().await?;
            laravel::model::create!(Account {
                name: "Someone",
                email: stored,
                password: PASSWORD,
                staff: false,
            })
            .await?;
            the_column_is_set_up(&way).await?;

            let ran = app.command("admin:first-admin").await;
            let said = one_line(&format!("{} {}", ran.output(), ran.error_output()));
            assert!(
                said.contains("already exists. Nothing was changed."),
                "{said_of}, {stored}: {said}"
            );
            ran.assert_exit_code(1);
            assert_eq!(accounts().await, 1, "{said_of}, {stored}");
            assert_eq!(rows("model_has_roles").await, 0, "{said_of}, {stored}");
        }

        // The control: other addresses, one of them with a letter a database may fold to a plain
        // one (the Kelvin sign for a k), and the administrator is made. (An address that a
        // database folds to the very one asked about is taken there: see
        // `an_address_the_database_reads_as_someones_is_taken`.)
        Account::query().delete().await?;
        for other in ["other@example.test", "info@example.test.u\u{212a}"] {
            laravel::model::create!(Account {
                name: "Other",
                email: other,
                password: PASSWORD,
                staff: false,
            })
            .await?;
        }
        app.command("admin:first-admin").await.assert_successful();
        let stored: Vec<String> = db::table("accounts").pluck("email").await?;
        assert_eq!(
            stored.iter().filter(|stored| *stored == "info@example.test").count(),
            1,
            "{said_of}: {stored:?}"
        );
        assert_eq!(stored.len(), 3, "{said_of}: {stored:?}");
        // The next way begins with no administrator, as this one did.
        db::table("model_has_roles").delete().await?;
        put_back(&way).await?;
    }

    Ok(())
}

/// An address column of the application's own choosing, in front of the users table for this
/// test's connection: a temporary table of the same name, which has no unique index, so that
/// the look alone says whether an address is taken.
async fn with_address_column(email: &str) -> laravel::Result<()> {
    let connection = db::default_connection()?;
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
    connection.query(AssertSqlSafe(table)).statement().await?;

    Ok(())
}

/// The statement that takes the temporary table away again. MySQL and MariaDB end a
/// transaction, the test's own among them, at any other `drop table`; PostgreSQL and SQLite
/// name the temporary table by where it is kept.
fn drop_it() -> &'static str {
    match database().0.as_str() {
        "mysql" | "mariadb" => "drop temporary table accounts",
        "postgres" => "drop table pg_temp.accounts",
        _ => "drop table temp.accounts",
    }
}

/// The address columns of each database under which an address is someone's though it is not
/// stored as the plain letters of the one asked about: each with what is stored there, for
/// `info@example.test`.
fn columns_that_hold_it_another_way() -> Vec<(&'static str, &'static str, &'static str)> {
    match database().0.as_str() {
        "postgres" => vec![
            ("a column that pads with spaces", "char(255)", "INFO@Example.test"),
            (
                "a column that ignores accents",
                "varchar(255) collate \"und-u-ks-level1-x-icu-nd\"",
                "\u{ed}nfo@example.test",
            ),
            ("a column of plain text", "text", "Info@Example.Test"),
        ],
        "mysql" | "mariadb" => vec![
            ("a column that pads with NUL bytes", "binary(64)", "INFO@Example.test"),
            (
                "a space after it, where the column takes no notice of one",
                "varchar(255) character set utf8mb4 collate utf8mb4_unicode_ci",
                "info@example.test ",
            ),
            (
                "a space after it, under the older rule",
                "varchar(255) character set utf8mb4 collate utf8mb4_general_ci",
                "info@example.test ",
            ),
            (
                "an accent, where the column ignores accents",
                "varchar(255) character set utf8mb4 collate utf8mb4_unicode_ci",
                "\u{ed}nfo@example.test",
            ),
            ("a column that pads with spaces", "char(255)", "INFO@Example.test"),
            // A row too many, and the safe side: these servers make the dotted capital I a
            // small plain `i`, so the address is taken for the one asked about.
            (
                "a dotted capital I, which the server makes a plain small i",
                "varchar(255) character set utf8mb4 collate utf8mb4_bin",
                "\u{130}NFO@EXAMPLE.TEST",
            ),
        ],
        _ => vec![
            (
                "a space after it, where the column takes no notice of one",
                "varchar(255) collate rtrim",
                "info@example.test ",
            ),
            (
                "a column that ignores capitals",
                "varchar(255) collate nocase",
                "INFO@Example.test",
            ),
            ("a column of plain text", "text", "Info@Example.Test"),
        ],
    }
}

/// The database's own answer decides whether an address is taken, and the program compares
/// nothing again. The statement asks two things at once: whether a stored address is the one
/// asked about once its plain capitals are made small, and whether the column's own comparison,
/// which is the application's sign-in's, reads a stored address as the one asked about. A
/// value the column hands back padded (`char`, `binary`), an address stored with a space
/// after it where the column takes no notice of one, and an accent where the column ignores
/// accents are each someone's address. No unique index stands behind the look here.
#[laravel::test(app = told_in_small_letters)]
async fn an_address_the_database_reads_as_someones_is_taken(app: Application) -> laravel::Result<()> {
    otwdesign_admin::install().await?;
    let connection = db::default_connection()?;
    if database().0 == "postgres" {
        connection
            .query(
                "create collation if not exists \"und-u-ks-level1-x-icu-nd\" \
                 (provider = icu, locale = 'und-u-ks-level1', deterministic = false)",
            )
            .statement()
            .await?;
    }
    for (said_of, column, stored) in columns_that_hold_it_another_way() {
        with_address_column(column).await?;
        db::table("accounts")
            .insert(db::values! { name: "Someone", email: stored, password: "x" })
            .await?;

        let ran = app.command("admin:first-admin").await;
        let said = one_line(&format!("{} {}", ran.output(), ran.error_output()));
        assert!(
            said.contains("already exists. Nothing was changed."),
            "{said_of}: {said}"
        );
        ran.assert_exit_code(1);
        assert_eq!(rows("accounts").await, 1, "{said_of}");
        assert_eq!(rows("model_has_roles").await, 0, "{said_of}");
        connection.query(drop_it()).statement().await?;
    }

    // The control: another address in such a table, and the administrator is made.
    with_address_column("varchar(255)").await?;
    connection
        .query("insert into accounts (name, email, password) values ('Someone', 'other@example.test', 'x')")
        .statement()
        .await?;
    app.command("admin:first-admin").await.assert_successful();
    assert_eq!(rows("accounts").await, 2);
    assert_eq!(rows("model_has_roles").await, 1);
    connection.query(drop_it()).statement().await?;

    Ok(())
}

/// The command stands behind the lock every change to users and roles takes: a read of the
/// Administrator role's row, held until the command's own change is kept.
///
/// What the lock does shows only where two runs can meet, on a database server
/// (`runs_at_the_same_moment_make_one_administrator`, in the site's tests, runs the real
/// program eight at once there). SQLite lets one writer in at a time, and its tests are the
/// check before a push; so this test holds the one thing that can be seen everywhere: that the
/// statement is sent, after the transaction is begun and before the new user is written. The
/// command reads the role's row five times: to count the holders before anyone is asked
/// anything, and then for the lock and to count again behind it, both once more after the
/// password was hashed with nothing held. On a server the lock's read says so.
#[laravel::test(app = told)]
async fn the_command_takes_the_lock_that_changes_to_users_and_roles_take(app: Application) -> laravel::Result<()> {
    otwdesign_admin::install().await?;
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let kept = std::sync::Arc::clone(&seen);
    db::listen(move |query| kept.lock().unwrap().push(query.sql.to_lowercase()));

    app.command("admin:first-admin").await.assert_successful();

    let statements = std::mem::take(&mut *seen.lock().unwrap());
    let the_role =
        |sql: &&String| sql.starts_with("select") && (sql.contains("from \"roles\"") || sql.contains("from `roles`"));
    let written = statements
        .iter()
        .position(|sql| sql.starts_with("insert into") && sql.contains("accounts"))
        .expect("the user was written");
    let reads_before: Vec<&String> = statements[..written].iter().filter(the_role).collect();
    assert_eq!(
        reads_before.len(),
        5,
        "the count, and twice the lock and the count behind it: {reads_before:#?}"
    );
    if on_a_server() {
        for read in [1, 3] {
            assert!(
                reads_before[read].contains("for update"),
                "this read holds the row: {}",
                reads_before[read]
            );
        }
    }

    Ok(())
}

/// A role named `administrator` that the installer didn't make or adopt is the application's
/// own: where `admin:install` stopped on it, this stops too.
#[laravel::test(app = told)]
async fn a_role_of_the_applications_own_is_not_handed_to_anyone(app: Application) -> laravel::Result<()> {
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;
    registrar.create_role(ADMINISTRATOR, "web", None).await?;
    app.command("admin:install").await.assert_failed();

    let ran = app.command("admin:first-admin").await;
    ran.assert_exit_code(1);
    let said = one_line(&format!("{} {}", ran.output(), ran.error_output()));
    assert!(
        said.contains("isn't installed here yet") && said.contains("`admin:install`"),
        "{said}"
    );
    assert_eq!(accounts().await, 0);
    assert_eq!(rows("model_has_roles").await, 0);

    Ok(())
}

/// The mark is a row like any other, and the command goes by it as the installer does: with a
/// mark made by hand, a role named `administrator` of the application's own is the admin's to
/// both. The command then measures it like the admin's own (it holds nothing: nobody is made),
/// and after the install the mark lets through, the new user holds it.
#[laravel::test(app = told)]
async fn a_mark_made_by_hand_is_the_installers_mark_to_the_command_too(app: Application) -> laravel::Result<()> {
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;
    registrar.create_role(ADMINISTRATOR, "web", None).await?;
    registrar
        .find_or_create_permission("admin_package_installed", "web")
        .await?;

    let ran = app.command("admin:first-admin").await;
    ran.assert_exit_code(1);
    let said = one_line(&format!("{} {}", ran.output(), ran.error_output()));
    assert!(
        !said.contains("isn't installed here yet") && said.contains("would still not manage"),
        "{said}"
    );
    assert_eq!(accounts().await, 0);

    app.command("admin:install").await.assert_successful();
    let ran = app.command("admin:first-admin").await;
    ran.assert_successful();
    let said = one_line(&format!("{} {}", ran.output(), ran.error_output()));
    assert!(said.contains("The administrator was created"), "{said}");
    assert_eq!(accounts().await, 1);
    assert_eq!(rows("model_has_roles").await, 1);

    Ok(())
}

/// The Administrator role is what a manager is measured by. Emptied of what it holds, it makes
/// nobody a manager: the new user would be let into nothing, so they are taken back, and said.
#[laravel::test(app = told)]
async fn a_role_that_holds_nothing_makes_nobody_an_administrator(app: Application) -> laravel::Result<()> {
    app.command("admin:install").await.assert_successful();
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;
    let administrator = registrar.find_role(ADMINISTRATOR, "web", None).await?;
    for name in held_by_role(ADMINISTRATOR).await? {
        administrator.revoke_permission_to(name.as_str()).await?;
    }
    assert!(held_by_role(ADMINISTRATOR).await?.is_empty());

    let ran = app.command("admin:first-admin").await;
    ran.assert_exit_code(1);
    let said = one_line(&format!("{} {}", ran.output(), ran.error_output()));
    assert!(
        said.contains("Nothing was created") && said.contains("would still not manage"),
        "{said}"
    );
    assert!(!said.contains(MARKER), "{said}");
    assert_eq!(accounts().await, 0);
    assert_eq!(rows("model_has_roles").await, 0);

    Ok(())
}

/// The new user starts with the role given here and nothing else: rows that a user who is gone
/// left under the key the new one gets are not inherited.
#[laravel::test(app = told)]
async fn nothing_left_under_the_new_users_key_is_inherited(app: Application) -> laravel::Result<()> {
    app.command("admin:install").await.assert_successful();
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;
    let someone = laravel::model::create!(Account {
        name: "Someone",
        email: "someone@example.test",
        password: PASSWORD,
        staff: false,
    })
    .await?;
    let model_type = registrar.for_model(&someone)?.subject().model_type.clone();
    let next = someone.id + 1;
    let editor = registrar.find_role(EDITOR, "web", None).await?;
    let api = registrar.find_or_create_permission("rule_all", "api").await?;
    db::table("model_has_roles")
        .insert(db::values! { role_id: editor.id, model_type: model_type.clone(), model_id: next })
        .await?;
    db::table("model_has_permissions")
        .insert(db::values! { permission_id: api.id, model_type: model_type.clone(), model_id: next })
        .await?;

    app.command("admin:first-admin").await.assert_successful();
    let ada = named("Ada Admin").await?;
    assert_eq!(ada.id, next, "the new user got the key the rows were left under");
    assert_eq!(ada.get_role_names().await?, [ADMINISTRATOR]);
    assert_eq!(
        db::table("model_has_permissions")
            .filter(db::col("model_id").eq(next))
            .count()
            .await?,
        0,
        "no grant of someone else's, in any guard"
    );

    Ok(())
}
