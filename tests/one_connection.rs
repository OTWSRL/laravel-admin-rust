//! The admin changes an account, what the person may do and their links in one transaction, and that is open on one
//! connection. So it is served where the users are on the application's own, and nowhere else.
//!
//! One test, so that nothing else in this binary writes to the log it reads.

mod common;

use common::{Account, PASSWORD, keep_the_log, logged, logged_elsewhere, migrations};
use laravel::auth::{Authenticatable, RememberToken, UserProvider};
use laravel::config::database::ConnectionConfig;
use laravel::db;
use laravel::foundation::ApplicationBuilder;
use laravel::hash::PasswordHash;
use laravel::http::{Middleware, Next};
use laravel::model::{Users, create, model, update};
use laravel::testing::prelude::*;
use otwdesign_admin::AdminUser;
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

/// Runs a request that names a connection in this header under that one, as a site does that keeps each customer's rows in
/// a database of their own.
#[derive(Clone)]
struct Under(&'static str);

impl Middleware for Under {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        let named = request.header(self.0).map(str::to_owned);

        Ok(match named {
            Some(name) => db::using_connection(name, next.run(request)).await,
            None => next.run(request).await,
        })
    }
}

/// What names it for the whole site, and what does behind the middleware that the application gave the admin.
const SWITCHES: [&str; 2] = ["x-for-the-site", "x-for-the-admin"];

/// An application on the connection `sqlite`, whose users are `U`.
fn whose_users_are<U: AdminUser>(place: &tempfile::TempDir) -> ApplicationBuilder
where
    Users<U>: UserProvider,
{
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
            auth.session::<Users<U>>();
        })
        .with_middleware(|middleware, _| {
            middleware.append(Under(SWITCHES[0]));
        })
        .with_providers(|providers| {
            providers.add(otwdesign_admin::service_provider::<U>().middleware(Under(SWITCHES[1])));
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

    it_is_served_where_their_model_names_the_application_s_own().await?;
    it_answers_nothing_to_a_request_that_runs_under_another().await?;

    it_goes_along_where_their_model_names_none().await
}

/// Two connections are two transactions, also where both lead to one database. And whether the one the model names is there
/// at all isn't looked at.
async fn it_answers_nothing_where_they_are_on_another() -> laravel::Result<()> {
    keep_the_log();
    logged("");
    for people in [Some("people.sqlite"), Some("application.sqlite"), None] {
        let place = tempfile::tempdir()?;
        let there = people.map(|name| file(&place, name));
        let app = whose_users_are::<Member>(&place)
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
            for command in [
                "admin:install",
                "admin:first-admin",
                "admin:new-password ada@example.test",
            ] {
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
    let app = whose_users_are::<Member>(&place)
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

/// Another connection of the application's, called `customer`.
fn with_a_customer(app: ApplicationBuilder, place: &tempfile::TempDir) -> ApplicationBuilder {
    let there = file(place, "customer.sqlite");

    app.with_config(move |config, _| {
        let mut customer = ConnectionConfig::new(there);
        customer.max_connections = 1;
        config.database.connections.insert("customer".into(), customer);
    })
}

/// The model names the application's own connection, and a request runs under another: the account would be on the one, and
/// its roles and links on the other.
async fn it_answers_nothing_to_a_request_that_runs_under_another() -> laravel::Result<()> {
    let place = tempfile::tempdir()?;
    let people = file(&place, "people.sqlite");
    let app = with_a_customer(whose_users_are::<Member>(&place), &place)
        .with_config(move |config, _| {
            let mut people = ConnectionConfig::new(people);
            people.max_connections = 1;
            config.database.connections.insert("people".into(), people);
            config.database.default = "people".into();
        })
        .create();
    app.boot().await?;
    app.scope(async || {
        for command in ["migrate --force", "admin:install", "admin:first-admin"] {
            app.command(command).await.assert_successful();
        }
        db::using_connection("customer", db::migrate()).await?;
        let entered = app
            .post("/admin/login")
            .form([("email", "ada@example.test"), ("password", PASSWORD)])
            .await;
        entered.assert_redirect_to("/admin");
        let ada = Member::query().first().await?.expect("the first administrator");
        let edit = format!("/admin/users/{}/edit", ada.id);
        let renamed = json!({ "values": { "name": "Adele", "email": ada.email, "role": ADMINISTRATOR } });

        logged("");
        for switch in SWITCHES {
            for path in ["/admin/login", "/admin/users", "/admin/login/lost-password"] {
                let answer = app
                    .get(path)
                    .with_cookies_from(&entered)
                    .header(switch, "customer")
                    .await;
                assert_eq!(answer.status().as_u16(), 503, "GET {path}, {switch}");
            }
            let changes = app.put(&edit).with_cookies_from(&entered).header(switch, "customer");
            assert_eq!(
                changes.json(&renamed).await.status().as_u16(),
                503,
                "a change, {switch}"
            );
        }
        assert_eq!(Member::find_or_fail(ada.id).await?.name, "Ada");
        // An address has its one spelling there too, and this is asked before anything is read of what was sent.
        let other = app.get("/admin/users/").header(SWITCHES[0], "customer").await;
        other.assert_redirect_to("/admin/users");
        let sent = app.post("/admin/users/").with_cookies_from(&entered);
        assert_eq!(sent.header(SWITCHES[0], "customer").await.status().as_u16(), 404);
        let file = app
            .post("/admin/users")
            .with_cookies_from(&entered)
            .header(SWITCHES[0], "customer")
            .header("content-type", "multipart/form-data; boundary=never")
            .body(b"never read".to_vec());
        assert_eq!(file.await.status().as_u16(), 503);
        let guest = app.get("/admin/login").header(SWITCHES[0], "customer").await;
        assert_eq!(guest.status().as_u16(), 503);
        assert!(
            guest.headers().get("set-cookie").is_none(),
            "no session is begun for it"
        );
        let said = logged("The admin answers `503`");
        assert_eq!(said.len(), 1, "the log says so once: {said:?}");
        for part in ["Member", "`people`", "`customer`", "connection = \"people\""] {
            assert!(said[0].replace("\\\"", "\"").contains(part), "{part}: {}", said[0]);
        }

        // Its own by its name is no other.
        for switch in SWITCHES {
            let page = app
                .get(&edit)
                .with_cookies_from(&entered)
                .header(switch, "people")
                .await;
            page.assert_ok();
        }
        app.put(&edit)
            .with_cookies_from(&entered)
            .json(&renamed)
            .await
            .assert_redirect();
        assert_eq!(Member::find_or_fail(ada.id).await?.name, "Adele");

        // Signing out changes no account, and ends the session wherever it runs.
        let left = app.post("/admin/logout").with_cookies_from(&entered);
        left.header(SWITCHES[0], "customer").await.assert_redirect();
        app.get("/admin/users")
            .with_cookies_from(&entered)
            .await
            .assert_redirect_to("/admin/login");

        Ok(())
    })
    .await
}

/// A model that names no connection is wherever the request runs, with everything else that a change writes: that is one
/// connection, and served.
async fn it_goes_along_where_their_model_names_none() -> laravel::Result<()> {
    let place = tempfile::tempdir()?;
    // A command runs under the application's own connection, so the customer's rows are made where theirs is that.
    let theirs = with_a_customer(whose_users_are::<Account>(&place), &place)
        .with_config(|config, _| config.database.default = "customer".into())
        .create();
    theirs.boot().await?;
    theirs
        .scope(async || {
            for command in ["migrate --force", "admin:install", "admin:first-admin"] {
                theirs.command(command).await.assert_successful();
            }
        })
        .await;

    let app = with_a_customer(whose_users_are::<Account>(&place), &place).create();
    app.boot().await?;
    app.scope(async || {
        db::migrate().await?;
        let there = async || db::using_connection("customer", async { Account::query().first().await }).await;
        logged("");
        for (switch, name) in SWITCHES.into_iter().zip(["Adele", "Adah"]) {
            let entered = app
                .post("/admin/login")
                .header(switch, "customer")
                .form([("email", "ada@example.test"), ("password", PASSWORD)])
                .await;
            entered.assert_redirect_to("/admin");
            let ada = there().await?.expect("the first administrator");
            app.put(format!("/admin/users/{}/edit", ada.id))
                .with_cookies_from(&entered)
                .header(switch, "customer")
                .json(json!({ "values": { "name": name, "email": ada.email, "role": ADMINISTRATOR } }))
                .await
                .assert_redirect();
            assert_eq!(there().await?.map(|ada| ada.name).as_deref(), Some(name), "{switch}");
        }
        assert!(logged("`503`").is_empty());
        for table in ["accounts", "roles", "model_has_roles"] {
            assert_eq!(
                db::table(table).count().await?,
                0,
                "nothing of it is on the other: {table}"
            );
        }

        Ok(())
    })
    .await
}
