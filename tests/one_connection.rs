//! The admin changes an account, what the person may do and their links in one transaction, and that is open on one
//! connection. So it is served where the users are on the application's own, and nowhere else.
//!
//! One test, so that nothing else in this binary writes to the log it reads.

mod common;

use common::{PASSWORD, keep_the_log, logged, logged_elsewhere, migrations};
use laravel::auth::{Authenticatable, RememberToken};
use laravel::config::database::ConnectionConfig;
use laravel::db;
use laravel::foundation::ApplicationBuilder;
use laravel::hash::PasswordHash;
use laravel::model::{Users, create, model, update};
use laravel::testing::prelude::*;
use otwdesign_admin::capability::ADMINISTRATOR;
use serde_json::json;
use spatie_permission::HasRoles;

#[model(table = "accounts", connection = "people")]
#[derive(Authenticatable)]
struct Member {
    id: i64,
    name: String,
    email: String,
    #[serde(skip)]
    password: PasswordHash,
    #[serde(skip)]
    remember_token: Option<RememberToken>,
    staff: bool,
}

otwdesign_admin::admin_user!(Member, new { staff: false });

/// A file of SQLite's in `place`.
fn file(place: &tempfile::TempDir, name: &str) -> String {
    format!("sqlite://{}?mode=rwc", place.path().join(name).display())
}

/// An application on the connection `sqlite`, whose users are on the one called `people`.
fn whose_users_are_on_people(place: &tempfile::TempDir) -> ApplicationBuilder {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_env("DB_CONNECTION", "sqlite")
        .with_env("DATABASE_URL", file(place, "application.sqlite"))
        .with_env("DB_MAX_CONNECTIONS", "1")
        .with_envs([
            ("ADMIN_FIRST_NAME", "Ada"),
            ("ADMIN_FIRST_EMAIL", "ada@example.test"),
            ("ADMIN_FIRST_PASSWORD", PASSWORD),
        ])
        .with_migrations(migrations())
        .with_auth(|auth, _| {
            auth.session::<Users<Member>>();
        })
        .with_providers(|providers| {
            providers.add(otwdesign_admin::service_provider::<Member>());
        })
        .with_routing(|routing, _| {
            routing.web(|route| {
                route.get("/", async || "The site's own home page.");
            });
        })
}

#[laravel::test]
async fn the_admin_is_served_where_the_users_are_on_the_application_s_own_connection() -> laravel::Result<()> {
    it_answers_nothing_where_they_are_on_another().await?;

    it_is_served_where_their_model_names_the_application_s_own().await
}

/// Two connections are two transactions, also where both lead to one database. And whether the one the model names is there
/// at all isn't looked at.
async fn it_answers_nothing_where_they_are_on_another() -> laravel::Result<()> {
    keep_the_log();
    logged("");
    for people in [Some("people.sqlite"), Some("application.sqlite"), None] {
        let place = tempfile::tempdir()?;
        let there = people.map(|name| file(&place, name));
        let app = whose_users_are_on_people(&place)
            .with_config(move |config, _| {
                if let Some(there) = there {
                    let connections = &mut config.database.connections;
                    connections.insert("people".into(), ConnectionConfig::new(there));
                }
            })
            .create();
        app.boot().await?;
        let said = logged("The admin is switched off");
        assert_eq!(said.len(), 1, "the start says so, once: {said:?}");
        for part in [
            "Member",
            "`people`",
            "`sqlite`",
            "connection = \"people\"",
            "the same database",
            "`503`",
        ] {
            assert!(said[0].replace("\\\"", "\"").contains(part), "{part}: {}", said[0]);
        }
        assert!(!said[0].contains("  "), "one line, with single spaces: {}", said[0]);

        app.scope(async || {
            // Its tables have to be there for the version that is served: this one runs, and what would make somebody
            // who may enter, or let them, says why it doesn't.
            app.command("migrate --force").await.assert_successful();
            assert!(!db::table("admin_password_links").exists().await?);
            for command in ["admin:install", "admin:first-admin"] {
                let ran = app.command(command).await;
                ran.assert_exit_code(1);
                for part in ["Member", "`people`", "Nothing was changed"] {
                    ran.assert_error_output_contains(part);
                }
            }
            assert_eq!(db::table("roles").count().await?, 0);
            assert_eq!(db::table("accounts").count().await?, 0);

            logged("");
            logged_elsewhere();
            for path in [
                "/admin",
                "/admin/login",
                "/admin/users",
                "/admin/login/lost-password",
                "/admin/no-such-page",
            ] {
                let answer = app.get(path).await;
                assert_eq!(answer.status().as_u16(), 503, "GET {path}");
                assert!(answer.headers().get("set-cookie").is_none(), "GET {path}");
            }
            for path in [
                "/admin/login",
                "/admin/users",
                "/admin/login/new-password",
                "/admin/logout",
            ] {
                assert_eq!(app.post(path).await.status().as_u16(), 503, "POST {path}");
            }
            assert_eq!(
                (logged(""), logged_elsewhere()),
                (Vec::<String>::new(), 0),
                "a request says nothing"
            );
            app.get("/").await.assert_ok();

            Ok::<_, laravel::Error>(())
        })
        .await?;
    }

    Ok(())
}

/// It is one transaction then, and the account goes with what else a change writes.
async fn it_is_served_where_their_model_names_the_application_s_own() -> laravel::Result<()> {
    let place = tempfile::tempdir()?;
    let people = file(&place, "people.sqlite");
    let app = whose_users_are_on_people(&place)
        .with_config(move |config, _| {
            let mut people = ConnectionConfig::new(people);
            people.max_connections = 1;
            config.database.connections.insert("people".into(), people);
            config.database.default = "people".into();
        })
        .create();
    app.boot().await?;
    assert!(logged("switched off").is_empty());
    app.scope(async || {
        for command in ["migrate --force", "admin:install", "admin:first-admin"] {
            app.command(command).await.assert_successful();
        }
        let ada = Member::query().first().await?.expect("the first administrator");
        assert!(ada.has_role(ADMINISTRATOR).await?);
        let ben = create!(Member {
            name: "Ben",
            email: "ben@example.test",
            password: PASSWORD,
            staff: false
        })
        .await?;
        let entered = app
            .post("/admin/login")
            .form([("email", "ada@example.test"), ("password", PASSWORD)])
            .await;
        entered.assert_redirect_to("/admin");
        app.put(format!("/admin/users/{}/edit", ben.id))
            .with_cookies_from(&entered)
            .json(json!({ "values": { "name": "Benny", "email": ben.email, "role": ADMINISTRATOR } }))
            .await
            .assert_redirect();
        let now = Member::find_or_fail(ben.id).await?;
        assert_eq!(now.name, "Benny");
        assert!(now.has_role(ADMINISTRATOR).await?);

        let undone = otwdesign_admin::change_within(5, async move {
            let mut now = now;
            update!(now { name: "Half done" }).await?;

            Err::<(), _>(laravel::Error::msg("it goes no further"))
        });
        assert!(undone.await.is_err());
        assert_eq!(Member::find_or_fail(ben.id).await?.name, "Benny");

        Ok(())
    })
    .await
}
