//! A form that is half sent when its sender's session ends isn't made once the rest of it comes, with the sessions in the
//! database: whoever ended the session, and whichever screen it is of.

mod common;

use std::convert::Infallible;
use std::net::SocketAddr;

use common::*;
use futures_util::StreamExt;
use futures_util::future::{join, ready};
use futures_util::stream::once;
use laravel::auth::Authenticatable;
use laravel::config::database::{ConnectionConfig, Endpoint};
use laravel::db::{self, values};
use laravel::foundation::ApplicationBuilder;
use laravel::model::{Users, model, update};
use laravel::prelude::*;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use laravel_http::axum::body::{Body, Bytes};
use laravel_http::axum::extract::ConnectInfo;
use otwdesign_admin::{
    About, Access, Act, AdminUser, Answer, Asks, Button, Card, Field, Group, Invalid, NewUser, Person, RegistersAdmin,
    Section, SettingsScreen, UserChanges, Values, capability::ADMINISTRATOR,
};
use serde_json::{Value, json};
use spatie_permission::HasRoles;
use tower::ServiceExt;

const HERE: &str = "http://here.test";

/// A page of a package's, which reads what is sent and changes a row by the admin's calls.
async fn renames<U: AdminUser>(request: Request, how: &str) -> laravel::Result<String> {
    let Some(access) = Access::of(&request) else {
        laravel::abort!(403);
    };
    let sent: Value = request.json()?;
    let name = sent["name"].as_str().unwrap_or_default().to_owned();
    let row = db::table("accounts").filter(db::col("name").like("Cy%"));
    let rename = async move { row.update(values! { name: name }).await.map(drop) };
    match how {
        "manage" => access.manage("edit_users", "a name", rename).await?,
        "now held" => {
            let held = access.made_held_within::<U, _>(8, async |_, now| {
                if !now.can("edit_users").await? {
                    laravel::abort!(403);
                }

                rename.await
            });
            held.await?.said(|(), _| ())?;
        }
        _ => {
            if !access.now::<U>().await?.can("edit_users").await? {
                laravel::abort!(403);
            }
            rename.await?;
        }
    }

    Ok(String::new())
}

/// Renames whoever's name begins with "Cy", by the change the admin has open.
async fn rename() -> laravel::Result<()> {
    let row = db::table("accounts").filter(db::col("name").like("Cy%"));

    row.update(values! { name: "Cy, renamed" }).await.map(drop)
}

/// A settings screen, for people who manage users or for whoever may see it.
struct Names {
    of_managers: bool,
}

impl SettingsScreen for Names {
    fn slug(&self) -> &str {
        if self.of_managers { "managers-names" } else { "names" }
    }

    fn label(&self) -> &str {
        "Names"
    }

    fn capability(&self) -> &str {
        "edit_users"
    }

    fn managers_only(&self) -> bool {
        self.of_managers
    }

    fn asks(&self) -> Asks {
        Asks::Never
    }

    async fn groups(&self, _: &Request) -> laravel::Result<Vec<Group>> {
        Ok(vec![Group::new("Names").field(Field::text("name", "Name"))])
    }

    async fn load(&self) -> laravel::Result<Values> {
        Ok(Values::new())
    }

    async fn save(&self, _: Values, _: &Person) -> laravel::Result<Result<(), Invalid>> {
        rename().await?;

        Ok(Ok(()))
    }
}

/// A section of Profile and of Edit User whose button changes something.
struct Renames;

impl Section for Renames {
    fn id(&self) -> &str {
        "renames"
    }

    fn title(&self) -> &str {
        "Names"
    }

    async fn show(&self, _: &About) -> laravel::Result<Option<Card>> {
        Ok(Some(Card::new().buttons([Button::new("rename", "Rename")])))
    }

    fn asks(&self, _: &str) -> Asks {
        Asks::Never
    }

    async fn act(&self, act: &Act) -> laravel::Result<Answer> {
        act.change(rename()).await?;

        Ok(Answer::default())
    }
}

fn served() -> Application {
    builds(base())
}

fn where_spatie_is_asked() -> Application {
    builds(base().with_config(|config, _| {
        config
            .section_mut::<spatie_permission::PermissionConfig>()
            .enable_wildcard_permission = true;
    }))
}

fn builds(base: ApplicationBuilder) -> Application {
    builds_for::<Account>(base.with_auth(|auth, _| {
        auth.session::<Users<Account>>();
    }))
}

/// The same for an application whose people are of another type, which says itself who signs in.
fn builds_for<U: AdminUser>(base: ApplicationBuilder) -> Application {
    base.with_env("APP_URL", HERE)
        .with_env("SESSION_DRIVER", "database")
        .with_providers(|providers| {
            providers.add(otwdesign_admin::service_provider::<U>());
        })
        .with_services(|app| {
            app.admin().settings(Names { of_managers: false });
            app.admin().settings(Names { of_managers: true });
            app.admin().section(Renames);
            app.admin().routes(|route| {
                route.post("/by-manage", async |request: Request| {
                    renames::<U>(request, "manage").await
                });
                route.post("/by-now", async |request: Request| renames::<U>(request, "now").await);
                route.post("/by-now-held", async |request: Request| {
                    renames::<U>(request, "now held").await
                });
            });
        })
        .create()
}

/// Sends the first half of `form`, does `meanwhile` once it is asked for the rest, and sends that. The status it is answered.
async fn half_of(
    app: &Application,
    (method, path): (&str, &str),
    form: &Value,
    cookies: &str,
    meanwhile: impl Future<Output = laravel::Result<()>>,
) -> laravel::Result<u16> {
    let form = form.to_string();
    let (first, rest) = form.split_at(form.len() / 2);
    let (first, rest) = (first.to_owned(), rest.to_owned());
    let (asked, is_asked) = tokio::sync::oneshot::channel();
    let (sends, is_sent) = tokio::sync::oneshot::channel();
    let rest = async move {
        let _ = asked.send(());
        let _ = is_sent.await;

        rest
    };
    let pieces = once(ready(first)).chain(once(rest));
    let mut request = laravel_http::axum::http::Request::builder()
        .method(method)
        .uri(format!("{HERE}{path}"))
        .header("host", "here.test")
        .header("origin", HERE)
        .header("sec-fetch-site", "same-origin")
        .header("accept", "application/json")
        .header("content-type", "application/json")
        .header("cookie", cookies)
        .body(Body::from_stream(
            pieces.map(|piece| Ok::<_, Infallible>(Bytes::from(piece))),
        ))
        .expect("the request is well formed");
    request
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 0))));
    let answer = async {
        app.clone()
            .into_router()
            .oneshot(request)
            .await
            .unwrap_or_else(|never| match never {})
            .status()
            .as_u16()
    };
    let goes_on = async {
        is_asked.await.expect("the form is read");
        meanwhile.await?;
        let _ = sends.send(());

        Ok::<_, laravel::Error>(())
    };
    let (answer, went) = join(answer, goes_on).await;
    went?;

    Ok(answer)
}

fn cookies(answer: &TestResponse, names: &[&str]) -> String {
    let set = answer.headers().get_all("set-cookie").iter();
    let pairs = set.filter_map(|cookie| cookie.to_str().ok()?.split(';').next());

    pairs
        .filter(|pair| names.iter().any(|name| pair.starts_with(&format!("{name}="))))
        .collect::<Vec<_>>()
        .join("; ")
}

/// Every kind of change: who may make it still makes it, and whoever's session ended meanwhile doesn't.
#[laravel::test(app = served)]
async fn a_form_half_sent_isnt_made_once_its_senders_session_ended(app: Application) -> laravel::Result<()> {
    each_kind_ends_with_the_session(app).await
}

/// The same where the admin can't read what somebody may do by itself, and Spatie is asked each time.
#[laravel::test(app = where_spatie_is_asked)]
async fn nor_is_it_where_spatie_is_asked(app: Application) -> laravel::Result<()> {
    each_kind_ends_with_the_session(app).await
}

async fn each_kind_ends_with_the_session(app: Application) -> laravel::Result<()> {
    let ada = account("Ada", true).await?;
    let mut number = 0;
    for (what, method, path) in [
        ("a role", "POST", "/admin/roles"),
        ("a deletion", "POST", "/admin/users/bulk"),
        ("a settings screen", "PUT", "/admin/settings/names"),
        ("a settings screen of managers", "PUT", "/admin/settings/managers-names"),
        (
            "a button on one's own profile",
            "POST",
            "/admin/profile/sections/renames/rename",
        ),
        (
            "a button on somebody's",
            "POST",
            "/admin/users/{cy}/sections/renames/rename",
        ),
        ("a package's change by a manager", "POST", "/admin/by-manage"),
        ("a package's own change", "POST", "/admin/by-now"),
        ("the same, the account held", "POST", "/admin/by-now-held"),
    ] {
        for ends in [false, true] {
            number += 1;
            let cy = account(&format!("Cy{number}"), false).await?;
            let role = format!("role-{number}");
            let form = match what {
                "a role" => json!({ "values": { "name": role, "can_access_admin": "1" } }),
                "a deletion" => json!({ "action": "delete", "ids": [cy.id.to_string()] }),
                screen if screen.starts_with("a settings screen") => {
                    let here = enter(&app, "Ada").await;
                    let seen = inertia(&app, &here, path).await["props"]["options"]["seen"].clone();
                    json!({ "values": { "name": "Cy" }, "seen": seen })
                }
                _ => json!({ "name": "Cy, renamed" }),
            };
            let path = path.replace("{cy}", &cy.id.to_string());
            let here = enter(&app, "Ada").await;
            let sessions = db::table("sessions").filter(db::col("user_id").eq(ada.id));
            let answer = half_of(
                &app,
                (method, &path),
                &form,
                &cookies(&here, &["laravel_session"]),
                async {
                    if ends {
                        assert!(sessions.delete().await? > 0);
                    }

                    Ok(())
                },
            )
            .await?;
            let is_made = match what {
                "a role" => db::table("roles").filter(db::col("name").eq(role)).exists().await?,
                "a deletion" => Account::find(cy.id).await?.is_none(),
                _ => Account::find(cy.id).await?.is_some_and(|cy| cy.name == "Cy, renamed"),
            };
            assert_eq!(is_made, !ends, "{what}, ends: {ends}, {answer}");
            assert_eq!(answer == 403, ends, "{what}: {answer}");
            db::table("accounts")
                .filter(db::col("name").like("Cy%"))
                .delete()
                .await?;
        }
    }

    Ok(())
}

/// Whoever signs in once more in another tab has a session with another id. A form that was on its way then came in on one that
/// is gone, as after a sign-out, and is refused. Sent once more it is made.
#[laravel::test(app = served)]
async fn a_form_on_its_way_as_the_session_gets_another_id_is_sent_once_more(app: Application) -> laravel::Result<()> {
    account("Ada", true).await?;
    let cy = account("Cy", false).await?;
    let form = json!({ "name": "Cy, renamed" });
    let here = cookies(&enter(&app, "Ada").await, &["laravel_session"]);
    let mut renewed = String::new();
    let sent = half_of(&app, ("POST", "/admin/by-now"), &form, &here, async {
        let again = app
            .post("/admin/login")
            .header("cookie", &here)
            .form([("email", "ada@example.test"), ("password", PASSWORD)])
            .await;
        renewed = cookies(&again, &["laravel_session"]);

        Ok(())
    });
    assert_eq!(sent.await?, 403);
    assert_ne!(renewed, here);
    assert_eq!(Account::find_or_fail(cy.id).await?.name, "Cy");

    let sent = half_of(&app, ("POST", "/admin/by-now"), &form, &renewed, async { Ok(()) });
    assert_eq!(sent.await?, 200);
    assert_eq!(Account::find_or_fail(cy.id).await?.name, "Cy, renamed");

    Ok(())
}

/// The session of somebody with "Remember Me" ran out while they wrote. What they send signs them in again, and is made:
/// their new session is stored with the answer, so nobody asks for it before that.
#[laravel::test(app = served)]
async fn whoever_is_remembered_saves_what_they_wrote_after_their_session_ran_out(
    app: Application,
) -> laravel::Result<()> {
    account("Ada", true).await?;
    let cy = account("Cy", false).await?;
    for (path, form) in [
        ("/admin/by-now", json!({ "name": "Cy by now" })),
        ("/admin/by-manage", json!({ "name": "Cy by manage" })),
    ] {
        let form_of = [("email", "ada@example.test"), ("password", PASSWORD), ("remember", "1")];
        let here = app.post("/admin/login").form(form_of).await;
        here.assert_redirect_to("/admin");
        db::table("sessions").delete().await?;
        let cookies = cookies(&here, &["laravel_session", "remember_web"]);
        let answer = half_of(&app, ("POST", path), &form, &cookies, ready(Ok(()))).await?;
        assert_eq!(answer, 200, "{path}");
        assert_eq!(Account::find_or_fail(cy.id).await?.name, form["name"].as_str().unwrap());

        // Not once their cookie remembers nobody any more: they signed out in another browser meanwhile.
        db::table("sessions").delete().await?;
        let elsewhere = enter(&app, "Ada").await;
        let form = json!({ "name": "Cy, too late" });
        let answer = half_of(&app, ("POST", path), &form, &cookies, async {
            app.post("/admin/logout")
                .with_cookies_from(&elsewhere)
                .await
                .assert_status(302);

            Ok(())
        })
        .await?;
        assert_eq!(answer, 403, "{path}");
        assert_ne!(Account::find_or_fail(cy.id).await?.name, "Cy, too late");
    }

    Ok(())
}

/// The sessions are kept in a database of their own, whose copy for reading is behind: it has the session still. No
/// transaction is around this test, as around the others: in one, every read goes where changes are written.
#[laravel::test]
async fn a_form_half_sent_isnt_made_where_the_sessions_are_kept_elsewhere() -> laravel::Result<()> {
    let place = tempfile::tempdir()?;
    let at = |name: &str| format!("sqlite://{}?mode=rwc", place.path().join(name).display());
    let (kept, behind) = (at("sessions.sqlite"), at("behind.sqlite"));
    let on_a_file = Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_env("DB_CONNECTION", "sqlite")
        .with_env("DATABASE_URL", at("application.sqlite"))
        .with_env("DB_MAX_CONNECTIONS", "1")
        .with_migrations(migrations());
    let app = builds(on_a_file.with_config(move |config, _| {
        let mut sessions = ConnectionConfig::new(kept);
        sessions.read = Some(Endpoint::new(behind.clone()));
        // What the test writes itself is of no request.
        sessions.sticky = false;
        let connections = &mut config.database.connections;
        connections.insert("sessions".into(), sessions);
        connections.insert("behind".into(), ConnectionConfig::new(behind));
        config.session.connection = Some("sessions".into());
    }));
    app.scope(async || {
        app.command("migrate --force").await.assert_exit_code(0);
        for on in ["sessions", "behind"] {
            db::connection(on)?
                .query(
                    "create table sessions (id varchar(255) primary key, user_id integer, ip_address varchar(45), user_agent text, \
                     payload text not null, last_activity timestamp not null)",
                )
                .statement()
                .await?;
        }
        account("Ada", true).await?;
        let cy = account("Cy", false).await?;
        for (path, name, ends) in [
            ("/admin/by-now", "Cy by now", false),
            ("/admin/by-now", "Cy, too late", true),
            ("/admin/by-manage", "Cy by manage", false),
            ("/admin/by-manage", "Cy, too late", true),
            ("/admin/by-now-held", "Cy by now, held", false),
            ("/admin/by-now-held", "Cy, too late", true),
        ] {
            let here = enter(&app, "Ada").await;
            let sessions = || Ok::<_, laravel::Error>(db::connection("sessions")?.table("sessions").use_write_connection());
            for id in sessions()?.pluck::<String>("id").await? {
                let row = values! { id: id, payload: "", last_activity: "2026-12-28 00:00:00" };
                db::connection("behind")?
                    .table("sessions")
                    .insert_or_ignore(row)
                    .await?;
            }
            let form = json!({ "name": name });
            let answer = half_of(&app, ("POST", path), &form, &cookies(&here, &["laravel_session"]), async {
                if ends {
                    assert!(sessions()?.delete().await? > 0);
                }

                Ok(())
            })
            .await?;
            assert_eq!(answer, if ends { 403 } else { 200 }, "{path}, ends: {ends}");
            assert_eq!(Account::find_or_fail(cy.id).await?.name == name, !ends, "{path}");
        }

        Ok(())
    })
    .await
}

/// A copy of the database for reading may not know yet that somebody's role is gone. What they may do is asked where it is
/// written before a change, whether the admin answers by itself or Spatie is asked each time.
#[laravel::test]
async fn a_right_that_is_gone_makes_no_change_while_a_copy_still_has_it() -> laravel::Result<()> {
    for spatie_is_asked in [false, true] {
        let place = tempfile::tempdir()?;
        let at = |name: &str| format!("sqlite://{}?mode=rwc", place.path().join(name).display());
        let on_a_file = || {
            Application::configure()
                .for_testing(env!("CARGO_MANIFEST_DIR"))
                .with_env("DB_CONNECTION", "sqlite")
                .with_env("DATABASE_URL", at("application.sqlite"))
                .with_env("DB_MAX_CONNECTIONS", "1")
                .with_migrations(migrations())
                .with_config(move |config, _| {
                    config
                        .section_mut::<spatie_permission::PermissionConfig>()
                        .enable_wildcard_permission = spatie_is_asked;
                })
        };
        let copy = place.path().join("behind.sqlite");
        let alone = builds(on_a_file());
        let (ada, cy) = alone
            .scope(async || {
                alone.command("migrate --force").await.assert_exit_code(0);
                let people = (account("Ada", true).await?, account("Cy", false).await?);
                db::default_connection()?
                    .query("vacuum into ?")
                    .bind(copy.display().to_string())
                    .statement()
                    .await?;

                Ok::<_, laravel::Error>(people)
            })
            .await?;
        let read = at("behind.sqlite");
        let app = builds(on_a_file().with_config(move |config, _| {
            let named = config.database.default.clone();
            let connection = config.database.connections.get_mut(&named).expect("the connection");
            connection.read = Some(Endpoint::new(read));
        }));
        app.scope(async || {
            for (path, is_gone) in [
                ("/admin/by-now", false),
                ("/admin/by-manage", false),
                ("/admin/by-now-held", false),
                ("/admin/by-now", true),
                ("/admin/by-manage", true),
                ("/admin/by-now-held", true),
            ] {
                let here = enter(&app, "Ada").await;
                let name = format!("Cy {path} {is_gone}");
                let form = json!({ "name": name });
                let answer = half_of(
                    &app,
                    ("POST", path),
                    &form,
                    &cookies(&here, &["laravel_session"]),
                    async {
                        if is_gone {
                            ada.remove_role(ADMINISTRATOR).await?;
                        }

                        Ok(())
                    },
                )
                .await?;
                let why = format!("{path}, gone: {is_gone}, Spatie is asked: {spatie_is_asked}");
                assert_eq!(answer, if is_gone { 403 } else { 200 }, "{why}");
                let now = Account::query().use_write_connection().find_or_fail(cy.id).await?.name;
                assert_eq!(now == name, !is_gone, "{why}");
                if is_gone {
                    ada.assign_role(ADMINISTRATOR).await?;
                }
            }

            Ok::<_, laravel::Error>(())
        })
        .await?;
    }

    Ok(())
}

/// The people of an application that keeps them on a connection of their own, and lets its admin edit those of its staff.
#[model(table = "accounts", connection = "people")]
#[derive(Authenticatable)]
struct Apart {
    id: i64,
    name: String,
    email: String,
    #[serde(skip)]
    password: laravel::hash::PasswordHash,
    #[serde(skip)]
    remember_token: Option<laravel::auth::RememberToken>,
    staff: bool,
}

impl AdminUser for Apart {
    fn admin_name(&self) -> String {
        self.name.clone()
    }

    fn admin_email(&self) -> String {
        self.email.clone()
    }

    async fn admin_create(_: NewUser) -> laravel::Result<Self> {
        laravel::abort!(404)
    }

    async fn admin_update(mut self, changes: UserChanges) -> laravel::Result<()> {
        update!(self { name: changes.name }).await
    }

    async fn admin_delete(self) -> laravel::Result<()> {
        self.delete().await
    }

    fn admin_users() -> db::Builder<Self> {
        Self::query().filter(Self::staff.eq(true))
    }
}

/// The people are on a connection of their own, whose copy for reading doesn't know yet that somebody isn't of the staff any
/// more. No change of theirs is made, and Profile says what it says to whoever isn't among those the admin edits.
#[laravel::test]
async fn whom_the_admin_edits_is_asked_where_that_is_written() -> laravel::Result<()> {
    let place = tempfile::tempdir()?;
    let at = |name: &str| format!("sqlite://{}?mode=rwc", place.path().join(name).display());
    let (people, behind) = (at("people.sqlite"), at("behind.sqlite"));
    let on_files = Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_env("DB_CONNECTION", "sqlite")
        .with_env("DATABASE_URL", at("application.sqlite"))
        .with_env("DB_MAX_CONNECTIONS", "1")
        .with_migrations(migrations());
    let on_files = on_files.with_config(move |config, _| {
        let mut people = ConnectionConfig::new(people);
        people.read = Some(Endpoint::new(behind));
        // What the test writes itself is of no request.
        people.sticky = false;
        config.database.connections.insert("people".into(), people);
    });
    let app = builds_for::<Apart>(on_files.with_auth(|auth, _| {
        auth.session::<Users<Apart>>();
    }));
    app.scope(async || {
        app.command("migrate --force").await.assert_exit_code(0);
        let (ada, cy) = (account("Ada", true).await?, account("Cy", false).await?);
        for copy in ["people.sqlite", "behind.sqlite"] {
            db::default_connection()?
                .query("vacuum into ?")
                .bind(place.path().join(copy).display().to_string())
                .statement()
                .await?;
        }
        let there = Apart::query().use_write_connection().find_or_fail(ada.id).await?;
        there.assign_role(ADMINISTRATOR).await?;
        let staff = db::connection("people")?
            .table("accounts")
            .filter(db::col("id").eq(ada.id));
        for (method, path, left) in [
            ("POST", "/admin/by-now", 403),
            ("POST", "/admin/by-now-held", 403),
            ("PUT", "/admin/profile", 302),
        ] {
            for leaves in [false, true] {
                if !leaves && path == "/admin/profile" {
                    // Two connections write here, and there is one writer to a file of SQLite's.
                    continue;
                }
                let here = enter(&app, "Ada").await;
                let name = format!("Cy {path} {leaves}");
                let form = json!({ "name": name, "values": { "name": "Ada, renamed" } });
                let cookies = cookies(&here, &["laravel_session"]);
                let answer = half_of(&app, (method, path), &form, &cookies, async {
                    staff.clone().update(values! { staff: !leaves }).await.map(drop)
                })
                .await?;
                assert_eq!(answer, if leaves { left } else { 200 }, "{path}, leaves: {leaves}");
                assert_eq!(Account::find_or_fail(cy.id).await?.name == name, !leaves, "{path}");
                staff.clone().update(values! { staff: true }).await?;
            }
        }
        let there = Apart::query().use_write_connection().find_or_fail(ada.id).await?;
        assert_eq!(there.name, "Ada");

        Ok(())
    })
    .await
}
