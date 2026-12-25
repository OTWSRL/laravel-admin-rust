//! Pages of the application's own inside the admin.

mod common;

use std::sync::atomic::{AtomicBool, Ordering};

use common::*;
use laravel::http::client::Attachment;
use laravel::http::middleware::LimitUploads;
use laravel::http::{Middleware, Next};
use laravel::prelude::*;
use laravel::testing::prelude::*;
use otwdesign_admin::RegistersAdmin;
use spatie_permission::HasRoles;

/// Whether the application's own rule for the admin lets requests through. One for each test
/// that changes it would be tidier; one test changes it.
static SECOND_FACTOR_PASSED: AtomicBool = AtomicBool::new(true);

/// A rule of the application's own for the admin, such as a second factor.
struct SecondFactor;

impl Middleware for SecondFactor {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        if !SECOND_FACTOR_PASSED.load(Ordering::SeqCst) {
            laravel::abort!(451);
        }

        Ok(next.run(request).await)
    }
}

async fn reports(request: Request) -> laravel::Result<&'static str> {
    otwdesign_admin::authorize(&request, "see_reports").await?;

    Ok("This month's takings.")
}

async fn save_report(request: Request) -> laravel::Result<&'static str> {
    otwdesign_admin::authorize(&request, "see_reports").await?;

    Ok("Saved.")
}

/// A change that an open session alone shouldn't make.
async fn close_the_books(request: Request) -> laravel::Result<Response> {
    otwdesign_admin::authorize(&request, "see_reports").await?;
    if let Some(confirm) = otwdesign_admin::confirm::required(&request, "/admin/reports")? {
        return Ok(confirm.into_response());
    }

    Ok("Closed.".into_response())
}

fn with_a_page_of_its_own() -> Application {
    base()
        .with_auth(|auth, _| {
            auth.session::<laravel::model::Users<Account>>();
        })
        .with_providers(|providers| {
            providers.add(otwdesign_admin::service_provider::<Account>().middleware(SecondFactor));
        })
        .with_services(|app| {
            app.admin().capability("see_reports", "See reports");
            app.admin().capability("plan_reports", "Plan reports");
            app.admin()
                .menu("Reports", "reports")
                .icon("chart")
                .capability("see_reports");
            app.admin()
                .menu("Schedule", "reports/schedule")
                .under("reports")
                .icon("book")
                .capability("plan_reports");
            app.admin().routes(|route| {
                route.get("/reports", reports);
                route.post("/reports", save_report);
                route.post("/reports/close", close_the_books);
                // A megabyte, from whoever may see the reports.
                otwdesign_admin::takes_files(route.post("/reports/import", save_report), 1, "see_reports");
                // A route that only names a limit was not made to take files.
                route
                    .post("/reports/bare", save_report)
                    .middleware(LimitUploads::bytes(200_000));
            });
        })
        .create()
}

/// A page added with `routes` stands behind everything the admin's own pages do: the sign-in,
/// the capability to enter, the application's own middleware, and the admin's headers.
#[laravel::test(app = with_a_page_of_its_own)]
async fn a_page_of_the_applications_own_is_behind_all_that_the_admins_are(app: Application) -> laravel::Result<()> {
    let ada = account("Ada", true).await?;
    let eve = account("Eve", false).await?;
    let sub = account_as("Sub", "subscriber").await?;
    // Holds the page's own capability and may not enter the admin.
    let out = account("Out", false).await?;
    out.give_permission_to("see_reports").await?;

    // A guest is sent to sign in, and returns to the page afterwards.
    let guest = app.get("/admin/reports").await;
    guest.assert_redirect_to("/admin/login");
    app.post("/admin/login")
        .with_cookies_from(&guest)
        .form([("email", ada.email.as_str()), ("password", PASSWORD)])
        .await
        .assert_redirect_to("/admin/reports");
    // Signed in is not enough, and neither is either capability alone.
    app.get("/admin/reports").acting_as(&eve).await.assert_forbidden();
    app.get("/admin/reports").acting_as(&sub).await.assert_forbidden();
    app.get("/admin/reports").acting_as(&out).await.assert_forbidden();
    // Both, and the page answers, with the admin's headers on it.
    let shown = app.get("/admin/reports").acting_as(&ada).await;
    shown.assert_ok();
    assert_eq!(shown.text(), "This month's takings.");
    for (name, expected) in [
        ("cache-control", "no-store, private"),
        ("x-frame-options", "DENY"),
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "same-origin"),
    ] {
        assert_eq!(shown.header(name), Some(expected), "{name}");
    }
    assert!(shown.header("content-security-policy").is_some());
    // A change from another site is refused, as on the admin's own routes.
    app.post("/admin/reports")
        .acting_as(&ada)
        .header("origin", "https://evil.example")
        .header("sec-fetch-site", "cross-site")
        .await
        .assert_forbidden();
    app.post("/admin/reports").acting_as(&ada).await.assert_ok();

    // A page can ask for the password again, as the Users screen does. A session that never
    // typed it is sent to type it and back; one that signed in at the admin just did.
    let asked = app.post("/admin/reports/close").acting_as(&ada).await;
    asked.assert_redirect_to("/admin/confirm");
    app.post("/admin/confirm")
        .acting_as(&ada)
        .with_cookies_from(&asked)
        .form([("password", PASSWORD)])
        .await
        .assert_redirect_to("/admin/reports");
    let session = enter(&app, "Ada").await;
    let closed = app.post("/admin/reports/close").with_cookies_from(&session).await;
    closed.assert_ok();
    assert_eq!(closed.text(), "Closed.");

    // The application's own rule for the admin is asked here as on every admin page.
    SECOND_FACTOR_PASSED.store(false, Ordering::SeqCst);
    let dashboard = app.get("/admin").acting_as(&ada).await.status().as_u16();
    let page = app.get("/admin/reports").acting_as(&ada).await.status().as_u16();
    let change = app.post("/admin/reports").acting_as(&ada).await.status().as_u16();
    // A form with a file in it, sent where none is taken, is refused in front of the session and
    // so in front of that rule: the answer says that this address takes no such form, and
    // nothing of the form is read for it.
    let with_a_file = app
        .post("/admin/reports")
        .acting_as(&ada)
        .attach("file", Attachment::from_data(vec![b'a'; 1_000], "takings.csv"))
        .await
        .status()
        .as_u16();
    SECOND_FACTOR_PASSED.store(true, Ordering::SeqCst);
    assert_eq!((dashboard, page, change, with_a_file), (451, 451, 451, 415));

    Ok(())
}

/// An item under another says which, shows no icon of its own, and is told only to those who may
/// see it.
#[laravel::test(app = with_a_page_of_its_own)]
async fn an_item_under_another_is_told_with_the_item_it_is_under(app: Application) -> laravel::Result<()> {
    account("Ada", true).await?;
    let planner = account_as("Pat", "subscriber").await?;
    planner.give_permission_to("plan_reports").await?;
    let reader = account_as("Rae", "subscriber").await?;
    reader.give_permission_to("see_reports").await?;

    let mut menus = Vec::new();
    for person in ["Ada", "Pat", "Rae"] {
        let page = inertia(&app, &enter(&app, person).await, "/admin").await;
        menus.push(
            page["props"]["admin"]["menu"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|item| ["Reports", "Schedule"].contains(&item["label"].as_str().unwrap()))
                .cloned()
                .collect::<Vec<_>>(),
        );
    }
    let schedule = |under: &str| {
        serde_json::json!({
            "label": "Schedule", "path": "reports/schedule", "under": under, "order": 50,
        })
    };
    let reports = |path: &str| serde_json::json!({ "label": "Reports", "path": path, "icon": "chart", "order": 50 });
    // And the item itself is the first of them, though nobody added it there.
    let own = serde_json::json!({ "label": "Reports", "path": "reports", "under": "reports", "order": 50 });
    assert_eq!(menus[0], [own, reports("reports"), schedule("reports")]);
    assert_eq!(menus[2], [reports("reports")]);
    // The one item someone may open under an item they may not: the menu leads there, once.
    assert_eq!(menus[1], [reports("reports/schedule")]);

    Ok(())
}

/// Nothing under the admin's path takes a form with a file in it, unless its route was made
/// to: a page of the application's own that takes one is made with `takes_files`, and is then
/// behind everything else the admin's pages are behind, as before.
#[laravel::test(app = with_a_page_of_its_own)]
async fn a_page_of_the_applications_own_takes_a_file_when_it_was_made_to(app: Application) -> laravel::Result<()> {
    let ada = account("Ada", true).await?;
    let file = || Attachment::from_data(vec![b'a'; 70_000], "takings.csv");

    // The page that said nothing takes no such form, and neither does one that only names a limit.
    for path in ["/admin/reports", "/admin/reports/bare"] {
        app.post(path)
            .acting_as(&ada)
            .attach("file", file())
            .await
            .assert_status(415);
    }
    // The one made to take files takes a file within its megabyte, and no larger one.
    let taken = app
        .post("/admin/reports/import")
        .acting_as(&ada)
        .attach("file", file())
        .await;
    taken.assert_ok();
    assert_eq!(taken.text(), "Saved.");
    app.post("/admin/reports/import")
        .acting_as(&ada)
        .attach("file", Attachment::from_data(vec![b'a'; 1_048_577], "takings.csv"))
        .await
        .assert_status(413);
    // Someone signed in without the page's capability has nothing read.
    let sub = account_as("Sub", "subscriber").await?;
    app.post("/admin/reports/import")
        .acting_as(&sub)
        .attach("file", file())
        .await
        .assert_forbidden();
    // A stranger's is still refused, as every form from a stranger is.
    let stranger = app
        .post("/admin/reports/import")
        .header("sec-fetch-site", "cross-site")
        .attach("file", file())
        .await;
    assert!(
        stranger.status() == 403 || stranger.status() == 419,
        "{}",
        stranger.status()
    );

    Ok(())
}
