//! A request that is still on its way when whoever sent it signs out changes nothing: it may have been left half sent, and
//! its words chosen after that.

mod common;

use std::time::Duration;

use common::*;
use futures_util::future::join;
use laravel::db::{self, values};

use laravel::http::{Middleware, Next, Request, Response};
use laravel::prelude::*;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use otwdesign_admin::{Access, RegistersAdmin};

/// Longer than a request is on its way without a question, and how long after its beginning somebody signs out.
const ITS_REST_TAKES: Duration = Duration::from_millis(700);
const SIGNS_OUT_AFTER: Duration = Duration::from_millis(300);

/// Where the rest of a request is waited for: in front of what the admin asks of whoever is signed in, or behind it.
const LATE: &str = "x-late";
const IN_FRONT: &str = "in front";
const BEHIND: &str = "behind";
/// The same for longer than a sign-out asks for an account that something holds.
const BEHIND_FOR_LONG: &str = "behind for long";
const FOR_LONG: Duration = Duration::from_millis(1_800);

#[derive(Clone)]
struct ItsRest;

impl Middleware for ItsRest {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        if request.header(LATE) == Some(IN_FRONT) {
            tokio::time::sleep(ITS_REST_TAKES).await;
        }

        Ok(next.run(request).await)
    }
}

/// A change of a package's to whoever sent it.
async fn renames(request: Request) -> laravel::Result<&'static str> {
    let access = Access::of(&request).expect("they are signed in");
    match request.header(LATE) {
        Some(BEHIND) => tokio::time::sleep(ITS_REST_TAKES).await,
        Some(BEHIND_FOR_LONG) => tokio::time::sleep(FOR_LONG).await,
        _ => (),
    }
    let of = db::table("accounts").filter(db::col("id").eq(access.user_id().parse::<i64>()?));
    access
        .made_within(5, async |_| of.update(values! { name: "Late" }).await)
        .await?
        .said(|_, _| ())?;

    Ok("done")
}

async fn served(name: &str, sessions: &str) -> laravel::Result<Application> {
    on_a_database_of_its_own(name).await?;
    let url = match database().1.rsplit_once('/') {
        Some((server, _)) if on_a_server() => format!("{server}/{name}"),
        _ => database().1,
    };
    let app = Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_env("APP_ENV", "staging")
        .with_env("SESSION_DRIVER", sessions)
        .with_env("DB_CONNECTION", database().0)
        .with_env("DATABASE_URL", url)
        .with_migrations(migrations())
        .with_auth(|auth, _| {
            auth.session::<laravel::model::Users<Account>>();
        })
        .with_providers(|providers| {
            providers.add(otwdesign_admin::service_provider::<Account>().middleware(ItsRest));
        })
        .with_services(|app| {
            app.admin().routes(|route| {
                route.post("/renames", renames);
            });
        })
        .create();
    app.scope(async || {
        app.command("migrate --force").await.assert_exit_code(0);

        Ok::<_, laravel::Error>(())
    })
    .await?;

    Ok(app)
}

/// The cookies a browser has of `answer`: all of them, or that of "Remember Me" alone.
async fn sends(app: &Application, path: &str, late: &str, answer: &TestResponse, is_new: bool) -> TestResponse {
    let request = if path.ends_with("renames") {
        app.post(path)
    } else {
        app.put(path).form([("values[name]", "Late"), ("values[password]", "")])
    };
    let request = request.header(LATE, late);
    if is_new {
        let cookie = answer.cookie("remember_web").expect("it is remembered");

        return request.cookie("remember_web", cookie).await;
    }

    request.with_cookies_from(answer).await
}

/// Each way a request can come late, by each kind of place the sessions are in, and by the cookie of "Remember Me" alone.
#[laravel::test]
async fn whoever_signed_out_meanwhile_changes_nothing() -> laravel::Result<()> {
    for sessions in ["database", "memory"] {
        let app = served(&format!("signed_out_{sessions}"), sessions).await?;
        app.scope(async || {
            let ada = account("Ada", true).await?;
            let is_called = async || Account::find_or_fail(ada.id).await.map(|ada| ada.name);
            for (path, late) in [
                ("/admin/profile", IN_FRONT),
                ("/admin/renames", IN_FRONT),
                ("/admin/renames", BEHIND),
            ] {
                for is_new in [false, true] {
                    if is_new && path == "/admin/profile" {
                        // Whoever is in by that cookie types their password again first.
                        continue;
                    }
                    let what = format!("{sessions}, {path} {late}, by Remember Me alone: {is_new}");
                    let remembered = async || {
                        app.post("/admin/login")
                            .form([("email", &*ada.email), ("password", PASSWORD), ("remember", "1")])
                            .await
                    };
                    let here = remembered().await;
                    let signs_out = async {
                        tokio::time::sleep(SIGNS_OUT_AFTER).await;

                        app.post("/admin/logout").with_cookies_from(&here).await
                    };
                    let (sent, out) = join(sends(&app, path, late, &here, is_new), signs_out).await;
                    out.assert_redirect_to("/admin/login");
                    assert_ne!(sent.status(), 200, "{what}");
                    assert_eq!(is_called().await?, "Ada", "{what}: {}", sent.status());

                    // Nobody signs out: it is as late, and is made.
                    let here = remembered().await;
                    let sent = sends(&app, path, late, &here, is_new).await;
                    assert_eq!(
                        is_called().await?,
                        "Late",
                        "{what}: {} {:?}",
                        sent.status(),
                        sent.header("location")
                    );
                    let of = db::table("accounts").filter(db::col("id").eq(ada.id));
                    of.update(values! { name: "Ada" }).await?;
                }
            }

            Ok::<_, laravel::Error>(())
        })
        .await?;
    }

    Ok(())
}

/// The same while something holds the account, so that its token stays as it is.
#[laravel::test]
async fn so_does_whoever_signed_out_while_the_account_was_held() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    for sessions in ["database", "memory"] {
        let app = served(&format!("signed_out_held_{sessions}"), sessions).await?;
        app.scope(async || {
            let ada = account("Ada", true).await?;
            for is_new in [false, true] {
                let here = app
                    .post("/admin/login")
                    .form([("email", &*ada.email), ("password", PASSWORD), ("remember", "1")])
                    .await;
                let mut import = db::begin().await?;
                let of = db::table("accounts").filter(db::col("id").eq(ada.id));
                import.scope(async |_| of.update(values! { staff: true }).await).await?;
                let signs_out = async {
                    tokio::time::sleep(SIGNS_OUT_AFTER).await;
                    let out = app.post("/admin/logout").with_cookies_from(&here).await;

                    (import.commit().await, out)
                };
                let late = sends(&app, "/admin/renames", BEHIND_FOR_LONG, &here, is_new);
                let (late, (committed, out)) = join(late, signs_out).await;
                committed?;
                out.assert_status(503);
                assert_eq!(late.status(), 403, "{sessions}, by Remember Me alone: {is_new}");
                assert_eq!(Account::find_or_fail(ada.id).await?.name, "Ada");
            }

            Ok::<_, laravel::Error>(())
        })
        .await?;
    }

    Ok(())
}
