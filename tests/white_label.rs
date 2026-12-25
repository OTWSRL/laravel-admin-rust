//! The admin under another company's name: nothing a browser receives, a database keeps or a
//! screen shows says whose it was. The company is named in the crate's own name, in the README
//! and the notices, and once in the code: the default of `ADMIN_NAME`.

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use common::*;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use otwdesign_admin::{Packages, RegistersAdmin};
use serde_json::Value;

/// The name the crate is imported by. An example in a doc comment can't show its use without it.
const IMPORTED_AS: &str = "otwdesign_admin";

/// A company's name at the start of a word, in any case: `otw-editor`, `OTW Admin`, `otwdesign`.
/// A word that only contains the letters, as `notwithstanding` does, is not one, and neither is
/// the surname of Laravel's author, Taylor Otwell, which the notices carry.
fn names_the_company(text: &str) -> Option<String> {
    let lower = text.to_lowercase();
    for name in ["otw", "bytebunch"] {
        let mut from = 0;
        while let Some(at) = lower[from..].find(name) {
            let at = from + at;
            let before = lower[..at].chars().next_back();
            let surname = lower[at..]
                .strip_prefix("otwell")
                .is_some_and(|rest| !rest.starts_with(|letter: char| letter.is_ascii_alphabetic()));
            if !before.is_some_and(|letter| letter.is_ascii_alphabetic()) && !surname {
                let start = lower[..at].char_indices().rev().nth(30).map_or(0, |(index, _)| index);
                let end = lower[at..]
                    .char_indices()
                    .nth(40)
                    .map_or(lower.len(), |(index, _)| at + index);
                return Some(lower[start..end].to_owned());
            }
            from = at + name.len();
        }
    }
    None
}

fn files_under(folder: &Path, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(folder).unwrap_or_else(|error| panic!("{}: {error}", folder.display())) {
        let path = entry.expect("an entry of the folder").path();
        if path.is_dir() {
            files_under(&path, found);
        } else {
            found.push(path);
        }
    }
}

fn shipped(folder: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    files_under(&Path::new(env!("CARGO_MANIFEST_DIR")).join(folder), &mut found);
    assert!(!found.is_empty(), "`{folder}` holds no file");
    found
}

#[test]
fn the_rule_for_a_companys_name_reads_words_not_letters() {
    for named in [
        "a .otw-editor{",
        "OTW Admin",
        "use otwdesign_admin::x",
        "from '@otwdesign/admin-ui'",
        "Copyright 2026 OTW SRL",
        "github.com/OTWSRL/x",
        "key='otw_x'",
        "ends with otw",
        "otwadmin",
        "otwellness",
        "ByteBunch",
    ] {
        assert!(names_the_company(named).is_some(), "`{named}` passed");
    }
    for plain in [
        "notwithstanding the above",
        "a hotword",
        "admin-editor",
        "two",
        "Copyright (c) Taylor Otwell",
    ] {
        assert_eq!(names_the_company(plain), None, "`{plain}` was taken for a name");
    }
}

#[test]
fn nothing_a_browser_receives_names_the_company() {
    // Class names, element ids and storage keys are in these files, and a visitor can read them all.
    for file in shipped("dist").into_iter().chain(shipped("resources/views")) {
        let text = String::from_utf8_lossy(&fs::read(&file).expect("a file that ships")).into_owned();
        assert_eq!(names_the_company(&text), None, "{} names the company", file.display());
    }
}

#[test]
fn the_frontends_sources_and_the_notices_that_ship_never_name_the_company() {
    // Whoever reads the frontend's sources reads their imports and their comments, and the crate
    // carries the notices of what its script is built from. A kit under the company's name, or a
    // comment about another of its products, would say whose the admin was.
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let files = shipped("resources")
        .into_iter()
        .chain(["THIRD-PARTY-NOTICES.txt", "package.json"].map(|name| root.join(name)));
    let mut named = Vec::new();
    for file in files {
        let text = String::from_utf8_lossy(&fs::read(&file).expect("a file of the frontend")).into_owned();
        for (number, line) in text.lines().enumerate() {
            if names_the_company(line).is_some() {
                named.push(format!("{}:{}: {}", file.display(), number + 1, line.trim()));
            }
        }
    }
    assert!(named.is_empty(), "these lines name the company:\n{}", named.join("\n"));
}

#[test]
fn the_code_never_names_the_company() {
    // What the code writes into a database, a session or a page is written in its own lines, so
    // every line of code is read. Its comments are what the crate's documentation shows: they
    // are read too, and may say the name the crate is imported by, which an example has to.
    // The name a site is shown comes from the brand's folder, which a crate under another name
    // replaces whole.
    for file in shipped("src") {
        let text = fs::read_to_string(&file).expect("a source file");
        for line in text.lines().map(str::trim) {
            let read = if line.starts_with("//") {
                line.replace(IMPORTED_AS, "")
            } else {
                line.to_owned()
            };
            assert_eq!(names_the_company(&read), None, "{}: {line}", file.display());
        }
    }
}

/// Every address the menu leads to: an item says its path under the admin's own.
fn addresses(menu: &Value, found: &mut Vec<String>) {
    match menu {
        Value::Array(items) => items.iter().for_each(|item| addresses(item, found)),
        Value::Object(fields) => {
            if let Some(path) = fields.get("path").and_then(Value::as_str) {
                found.push(format!("/admin/{path}").trim_end_matches('/').to_owned());
            }
            fields.values().for_each(|value| addresses(value, found));
        }
        _ => {}
    }
}

/// A lock file of an application built from two of this publisher's crates and the framework.
fn lock() -> String {
    let own = env!("CARGO_PKG_NAME");
    let publisher = &own[..=own.find('-').expect("a publisher before the crate's name")];
    format!(
        r#"version = 4

[[package]]
name = "site"
version = "0.1.0"
dependencies = [
 "{own}",
 "{publisher}laravel-content",
 "laravel-rust",
]

[[package]]
name = "{own}"
version = "0.1.0"
dependencies = [
 "laravel-rust",
]

[[package]]
name = "{publisher}laravel-content"
version = "0.2.0"
dependencies = [
 "laravel-rust",
]

[[package]]
name = "laravel-rust"
version = "0.4.0"
source = "registry+https://github.com/rust-lang/crates.io-index"
"#
    )
}

/// A site under another name, built from this publisher's crates and saying so to its admin.
fn renamed() -> Application {
    bare()
        .with_env("ADMIN_NAME", "Gloo Desk")
        .with_services(|app| {
            app.admin().packages(Packages::from_lock("site", &lock()));
        })
        .create()
}

#[laravel::test(app = renamed)]
async fn a_site_under_another_name_shows_that_name_and_no_other(app: Application) -> laravel::Result<()> {
    account("Ada", true).await?;

    let guest = app.get("/admin/login").await;
    guest.assert_ok();
    assert!(guest.text().contains("Gloo Desk"));
    assert_eq!(names_the_company(&guest.text()), None, "the sign-in page");

    let session = enter(&app, "Ada").await;
    let mut pages = vec!["/admin".to_owned()];
    addresses(
        &inertia(&app, &session, "/admin").await["props"]["admin"]["menu"],
        &mut pages,
    );
    pages.sort();
    pages.dedup();
    assert!(pages.iter().any(|path| path == "/admin/packages"), "{pages:?}");
    assert!(pages.len() > 4, "the menu led to few pages: {pages:?}");

    for path in &pages {
        // The usual host's menu also names pages it doesn't have: the answer to those is a page of
        // the admin's too, and is read like the rest.
        let page = app.get(path).with_cookies_from(&session).await;
        assert!(page.text().contains("Gloo Desk"), "{path} doesn't say the name");
        assert_eq!(names_the_company(&page.text()), None, "{path}");
    }

    Ok(())
}

#[laravel::test(app = renamed)]
async fn the_packages_screen_lists_this_publishers_crates_without_its_mark(app: Application) -> laravel::Result<()> {
    account("Ada", true).await?;
    let session = enter(&app, "Ada").await;

    let page = inertia(&app, &session, "/admin/packages").await;
    let names: Vec<&str> = page["props"]["rows"]
        .as_array()
        .expect("the rows")
        .iter()
        .map(|row| row["cells"]["name"].as_str().expect("a name"))
        .collect();
    assert_eq!(names, ["laravel-rust", "laravel-admin", "laravel-content"]);

    // The shown name is the one the list is searched by.
    let found = inertia(&app, &session, "/admin/packages?s=laravel-content").await;
    assert_eq!(found["props"]["rows"].as_array().map(Vec::len), Some(1));

    Ok(())
}

/// What a page is told of the admin, as the browser of whoever holds `session` receives it.
async fn told(app: &Application, session: Option<&TestResponse>, path: &str) -> Value {
    let version = admin_version(app).await;
    let mut visit = app
        .get(path)
        .header("x-inertia", "true")
        .header("x-inertia-version", &version);
    if let Some(session) = session {
        visit = visit.with_cookies_from(session);
    }
    let page = visit.await;
    page.assert_ok();

    page.json()["props"]["admin"].clone()
}

#[laravel::test]
async fn a_site_gives_the_admin_its_own_logo_icon_colour_and_footer() -> laravel::Result<()> {
    // What a site that sets nothing is shown is the brand's, and `tests/brand.rs` holds it.
    let app = bare()
        .with_envs([
            ("ADMIN_LOGO", "/brand/logo.svg"),
            ("ADMIN_ICON", "/brand/icon-32.png"),
            ("ADMIN_COLOR", "#0a7d5c"),
            ("ADMIN_FOOTER", "Kept by <Gloo> & friends."),
        ])
        .create();
    app.scope(async || {
        account("Ada", true).await?;
        Ok::<(), laravel::Error>(())
    })
    .await?;

    // The icon and the colour are in the document a browser loads once, after the stylesheet,
    // with the shades the stylesheet names mixed from the one colour.
    let document = app.get("/admin/login").await.text();
    let stylesheet = document.find("rel=\"stylesheet\"").expect("the stylesheet");
    let icon = document
        .find("<link rel=\"icon\" href=\"/brand/icon-32.png\">")
        .expect("the icon");
    let colour = document
        .find("<style>.cms-admin,.cms-login{--wp-highlight:#0a7d5c;--wp-highlight-rgb:10 125 92;")
        .expect("the colour");
    assert!(stylesheet < icon && stylesheet < colour, "{document}");
    assert!(document.contains("--wp-highlight-20:color-mix(in srgb,#0a7d5c 80%,#000)"));
    // The pages beside the sign-in page are documents of their own, with the same two.
    for alone in ["/admin/login/lost-password", "/admin/login/new-password"] {
        let page = app.get(alone).await;
        page.assert_ok();
        let page = page.text();
        for part in [
            &document[icon..colour],
            &document[colour..document.find("</style>").expect("its end")],
        ] {
            assert!(page.contains(part), "{alone} is without {part}: {page}");
        }
    }
    // In the page itself the footer's line is data, never markup.
    assert!(!document.contains("<Gloo>"), "{document}");

    // A guest is told the logo, for the sign-in page, and nothing else of the four.
    let guest = told(&app, None, "/admin/login").await;
    assert_eq!(guest["logo"], "/brand/logo.svg");
    for elsewhere in ["icon", "color", "footer"] {
        assert!(guest.get(elsewhere).is_none(), "a guest is told `{elsewhere}`: {guest}");
    }
    // Whoever is inside is told the footer's line, and nothing else of the four.
    let session = enter(&app, "Ada").await;
    let inside = told(&app, Some(&session), "/admin").await;
    assert_eq!(inside["footer"], "Kept by <Gloo> & friends.");
    for elsewhere in ["logo", "icon", "color"] {
        assert!(
            inside.get(elsewhere).is_none(),
            "a page inside is told `{elsewhere}`: {inside}"
        );
    }

    Ok(())
}

#[laravel::test]
async fn a_logo_icon_colour_or_footer_that_is_not_plain_stops_the_application_from_starting() {
    for (setting, value) in [
        ("ADMIN_LOGO", "https://cdn.example/logo.svg"),
        ("ADMIN_LOGO", "//cdn.example/logo.svg"),
        ("ADMIN_LOGO", "/images/../logo.svg"),
        ("ADMIN_LOGO", "/logo.svg?size=2"),
        ("ADMIN_LOGO", "data:image/svg+xml,x"),
        ("ADMIN_ICON", "javascript:alert(1)"),
        ("ADMIN_ICON", "/icon.png\" onload=\"x"),
        ("ADMIN_ICON", "icon.png"),
        ("ADMIN_COLOR", "red"),
        ("ADMIN_COLOR", "#0a7d5c;background:url(//cdn.example/x)"),
        ("ADMIN_COLOR", "#0a7"),
        ("ADMIN_FOOTER", "two\nlines"),
    ] {
        let booted = bare().with_env(setting, value).create().boot().await;
        assert!(booted.is_err(), "{setting}=`{value}` was accepted");
    }
    let long = "a".repeat(201);
    assert!(bare().with_env("ADMIN_FOOTER", &long).create().boot().await.is_err());
}
