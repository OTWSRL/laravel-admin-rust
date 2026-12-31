//! The Packages screen: what the application is built from, for those who may see it.

mod common;

use common::*;
use laravel::testing::prelude::*;
use otwdesign_admin::capability::SUBSCRIBER;
use otwdesign_admin::{Packages, RegistersAdmin};
use serde_json::{Value, json};

/// A host that hands the admin its lock file. In these tests the application is this crate, and this crate is among what it
/// is built from as well: its tests ask for it with the tools for tests.
fn with_packages() -> Application {
    bare()
        .with_services(|app| {
            app.admin().packages(otwdesign_admin::packages!());
        })
        .create()
}

/// This crate's lock file, read while the test runs: what a test takes into its program would be in there for another reason.
fn lock_file() -> String {
    std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.lock")).unwrap()
}

/// The first version that a lock file has of a crate.
fn version_of<'a>(name: &str, lock: &'a str) -> &'a str {
    lock.split_once(&format!("\nname = \"{name}\"\nversion = \""))
        .and_then(|(_, rest)| rest.split_once('"'))
        .map(|(version, _)| version)
        .unwrap()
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
            "laravel-admin",
            "spatie-laravel-permission",
            "form_urlencoded",
            "futures-util",
            "hmac",
            "http-body-util",
            "ipnet",
            "laravel-rust-core",
            "laravel-rust-http",
            "percent-encoding",
            "rustix",
            "serde",
            "serde_json",
            "sha2",
            "subtle",
            "tempfile",
            "tokio",
            "tower",
            "tracing"
        ],
        "the framework, the Laravel packages, then the other crates"
    );
    let rest = inertia(&app, &session, "/admin/packages?paged=2").await;
    assert_eq!(cells(&rest, "name"), ["url"], "a page holds 20");
    assert_eq!(
        cells(&all, "kind")[..4],
        ["Framework", "Laravel package", "Laravel package", "Rust crate"]
    );
    assert_eq!(
        cells(&all, "version")[2],
        version_of("spatie-laravel-permission", &lock_file())
    );
    assert_eq!(cells(&all, "source")[1..3], ["local", "crates.io"]);
    assert_eq!(
        all["props"]["resource"]["views"],
        json!([{ "key": "laravel", "label": "Laravel packages", "count": 3 }])
    );

    let laravel = inertia(&app, &session, "/admin/packages?view=laravel").await;
    assert_eq!(
        cells(&laravel, "name"),
        ["laravel-rust", "laravel-admin", "spatie-laravel-permission"]
    );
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

/// The program of these tests is built with `packages!`, as an application's is, so it would be in this one too.
#[test]
fn the_lock_file_is_not_in_the_program() {
    let lock = lock_file();
    // As a text, for the standard library's own search: these are some hundred megabytes, and a test isn't optimised.
    let program = std::fs::read(std::env::current_exe().unwrap()).unwrap();
    let program = String::from_utf8_lossy(&program);

    assert!(
        program.contains(DECOY_LOCK),
        "a lock file that is in the program is found there"
    );

    // Each crate of a registry has its checksum in the file. The first, the last and some between them stand for all of it.
    let checksums: Vec<&str> = lock
        .lines()
        .filter_map(|line| line.strip_prefix("checksum = \"")?.strip_suffix('"'))
        .collect();
    assert!(checksums.len() > 300, "{} checksums", checksums.len());
    for checksum in checksums.iter().step_by(40).chain(checksums.last()) {
        assert!(
            !program.contains(checksum),
            "the lock file is in the program: {checksum}"
        );
    }
}

/// A lock file in which a package from a registry carries the application's name and comes
/// first, with a dependency of its own, and whose sources hold what a screen must not show.
const DECOY_LOCK: &str = r#"
version = 4

[[package]]
name = "shop"
version = "9.9.9"
source = "registry+https://user:registry-password@registry.example/index"
dependencies = [
 "decoy-dependency",
]

[[package]]
name = "decoy-dependency"
version = "6.6.6"
source = "git+https://token-in-the-address@git.example/decoy#abc"

[[package]]
name = "serde"
version = "1.0.0"
source = "registry+https://github.com/rust-lang/crates.io-index"

[[package]]
name = "shop"
version = "0.1.0"
dependencies = [
 "serde",
 "shop-theme",
]

[[package]]
name = "shop-theme"
version = "0.2.0"
"#;

fn with_a_decoy_in_the_lock() -> Application {
    bare()
        .with_services(|app| {
            app.admin().packages(Packages::from_lock("shop", DECOY_LOCK));
        })
        .create()
}

/// The application is the package built from its own folder, whatever else shares its name.
#[laravel::test(app = with_a_decoy_in_the_lock)]
async fn the_applications_own_entry_is_the_one_without_a_source(app: Application) -> laravel::Result<()> {
    account("Ada", true).await?;
    let session = enter(&app, "Ada").await;

    let page = inertia(&app, &session, "/admin/packages?orderby=name").await;
    assert_eq!(cells(&page, "name"), ["serde", "shop-theme"]);
    assert_eq!(cells(&page, "version"), ["1.0.0", "0.2.0"]);
    assert_eq!(cells(&page, "source"), ["crates.io", "local"]);
    let shown = page.to_string();
    for hidden in [
        "decoy",
        "9.9.9",
        "registry-password",
        "token-in-the-address",
        "registry.example",
    ] {
        assert!(!shown.contains(hidden), "`{hidden}` is on the screen");
    }

    Ok(())
}

fn with_only_a_namesake_in_the_lock() -> Application {
    let lock = DECOY_LOCK
        .split("[[package]]\nname = \"shop\"\nversion = \"0.1.0\"")
        .next()
        .unwrap();
    bare()
        .with_services(move |app| {
            app.admin().packages(Packages::from_lock("shop", lock));
        })
        .create()
}

/// With no entry of the application's own, a namesake from a registry doesn't stand in for it.
#[laravel::test(app = with_only_a_namesake_in_the_lock)]
async fn a_package_from_elsewhere_is_never_taken_for_the_application(app: Application) -> laravel::Result<()> {
    account("Ada", true).await?;
    let session = enter(&app, "Ada").await;

    let page = inertia(&app, &session, "/admin/packages").await;
    assert_eq!(page["props"]["shown"]["total"], 0);
    assert!(!page.to_string().contains("decoy"));

    Ok(())
}

/// A lock file in which a crate carries the mark this crate's publisher puts before its
/// crates' names, beside the crate that has the name without it.
fn with_a_namesake_under_the_publishers_mark() -> Application {
    let name = env!("CARGO_PKG_NAME");
    let mark = &name[..=name.find('-').expect("the crate's name has a publisher's mark")];
    let registry = "registry+https://github.com/rust-lang/crates.io-index";
    let lock = format!(
        "[[package]]\nname = \"{mark}serde\"\nversion = \"9.9.9\"\nsource = \"{registry}\"\n\n[[package]]\nname = \
         \"serde\"\nversion = \"1.0.0\"\nsource = \"{registry}\"\n\n[[package]]\nname = \"shop\"\nversion = \
         \"0.1.0\"\ndependencies = [\n \"{mark}serde\",\n \"serde\",\n]\n"
    );
    bare()
        .with_services(move |app| {
            app.admin().packages(Packages::from_lock("shop", &lock));
        })
        .create()
}

/// The screen shows Cargo's names without the publisher's mark, for any crate that carries it,
/// so two crates can stand there under one name. Each still has a row of its own, with an id
/// of its own that says nothing of the mark.
#[laravel::test(app = with_a_namesake_under_the_publishers_mark)]
async fn two_crates_shown_by_one_name_are_two_rows(app: Application) -> laravel::Result<()> {
    account("Ada", true).await?;
    let session = enter(&app, "Ada").await;

    for address in [
        "/admin/packages",
        "/admin/packages?orderby=name&order=desc",
        "/admin/packages?s=serde",
    ] {
        let page = inertia(&app, &session, address).await;
        assert_eq!(cells(&page, "name"), ["serde", "serde"], "{address}");
        let mut versions = cells(&page, "version");
        versions.sort_unstable();
        assert_eq!(versions, ["1.0.0", "9.9.9"], "{address}");
        let rows = page["props"]["rows"].as_array().unwrap();
        assert_ne!(rows[0]["id"], rows[1]["id"], "{address}");
        assert_eq!([&rows[0]["id"], &rows[1]["id"]], ["1", "2"], "{address}");
    }

    Ok(())
}
