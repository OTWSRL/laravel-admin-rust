//! The Packages screen: what the application is built from, for those who may see it.

mod common;

use common::*;
use laravel::testing::prelude::*;
use otwdesign_admin::RegistersAdmin;
use otwdesign_admin::capability::SUBSCRIBER;
use serde_json::{Value, json};

/// A host that hands the admin its lock file. In these tests the application is this crate.
fn with_packages() -> Application {
    bare()
        .with_services(|app| {
            app.admin().packages(otwdesign_admin::packages!());
        })
        .create()
}

fn cells<'a>(page: &'a Value, key: &str) -> Vec<&'a str> {
    page["props"]["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["cells"][key].as_str().unwrap())
        .collect()
}

#[laravel::test(app = with_packages)]
async fn an_administrator_sees_what_the_application_is_built_from(app: Application) -> laravel::Result<()> {
    account("Ada", true).await?;
    let session = enter(&app, "Ada").await;

    let all = inertia(&app, &session, "/admin/packages").await;
    assert_eq!(all["props"]["resource"]["label"], "Packages");
    assert_eq!(
        cells(&all, "name"),
        [
            "laravel-rust",
            "spatie-laravel-permission",
            "form_urlencoded",
            "serde",
            "serde_json",
            "tempfile"
        ],
        "the framework, the Laravel packages, then the other crates"
    );
    assert_eq!(cells(&all, "kind")[..3], ["Framework", "Laravel package", "Rust crate"]);
    assert_eq!(cells(&all, "version")[1], "0.1.7");
    assert_eq!(cells(&all, "source")[1], "crates.io");
    assert_eq!(
        all["props"]["resource"]["views"],
        json!([{ "key": "laravel", "label": "Laravel packages", "count": 2 }])
    );

    let laravel = inertia(&app, &session, "/admin/packages?view=laravel").await;
    assert_eq!(cells(&laravel, "name"), ["laravel-rust", "spatie-laravel-permission"]);
    let found = inertia(&app, &session, "/admin/packages?s=SERDE&orderby=name&order=desc").await;
    assert_eq!(cells(&found, "name"), ["serde_json", "serde"]);

    // A list and nothing else: no way in to add, edit or run anything.
    let resource = &all["props"]["resource"];
    assert_eq!(resource["creatable"], false);
    assert_eq!(resource["editable"], false);
    assert_eq!(resource["bulk_actions"], json!([]));
    app.get("/admin/packages/new")
        .with_cookies_from(&session)
        .await
        .assert_not_found();
    app.get("/admin/packages/serde/edit")
        .with_cookies_from(&session)
        .await
        .assert_not_found();
    app.post("/admin/packages")
        .with_cookies_from(&session)
        .form([("values[name]", "evil")])
        .await
        .assert_not_found();

    Ok(())
}

#[laravel::test(app = with_packages)]
async fn the_packages_are_not_shown_to_someone_without_the_capability(app: Application) -> laravel::Result<()> {
    account("Ada", true).await?;
    account_as("Sam", SUBSCRIBER).await?;

    app.get("/admin/packages").await.assert_redirect_to("/admin/login");
    let session = enter(&app, "Sam").await;
    let refused = app.get("/admin/packages").with_cookies_from(&session).await;
    refused.assert_forbidden();
    assert!(!refused.text().contains("spatie-laravel-permission"));
    let dashboard = inertia(&app, &session, "/admin").await;
    assert!(!dashboard.to_string().contains("Packages"), "nor is the menu item");

    Ok(())
}

#[laravel::test(app = create)]
async fn an_application_that_hands_over_nothing_has_an_empty_list(app: Application) -> laravel::Result<()> {
    account("Ada", true).await?;
    let session = enter(&app, "Ada").await;

    let page = inertia(&app, &session, "/admin/packages").await;
    assert_eq!(page["props"]["shown"]["total"], 0);

    Ok(())
}
