//! The admin under another company's name: nothing a browser receives, a database keeps or a
//! screen shows says whose it was. The company is named in the crate's own name, in the README
//! and the notices, and once in the code: the default of `ADMIN_NAME`.

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use common::*;
use laravel::testing::prelude::*;
use serde_json::Value;

/// A company's name at the start of a word, in any case: `otw-editor`, `OTW Admin`, `otwdesign`.
/// A word that only contains the letters, as `notwithstanding` does, is not one.
fn names_the_company(text: &str) -> Option<String> {
    let lower = text.to_lowercase();
    for name in ["otw", "bytebunch"] {
        let mut from = 0;
        while let Some(at) = lower[from..].find(name) {
            let at = from + at;
            let before = lower[..at].chars().next_back();
            if !before.is_some_and(|letter| letter.is_ascii_alphabetic()) {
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
        "key='otw_x'",
        "ByteBunch",
    ] {
        assert!(names_the_company(named).is_some(), "`{named}` passed");
    }
    for plain in ["notwithstanding the above", "a hotword", "admin-editor", "two"] {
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
fn the_code_names_the_company_once_as_the_default_of_the_name() {
    // What the code writes into a database, a session or a page is written in its own lines, not
    // in its comments. So every line of code is read, and one is let through.
    let mut naming = Vec::new();
    for file in shipped("src") {
        let text = fs::read_to_string(&file).expect("a source file");
        for line in text.lines().map(str::trim).filter(|line| !line.starts_with("//")) {
            if names_the_company(line).is_some() {
                naming.push(line.to_owned());
            }
        }
    }
    assert_eq!(naming, [r#"#[env("ADMIN_NAME", default = "OTW Admin")]"#]);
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

#[laravel::test]
async fn a_site_under_another_name_shows_that_name_and_no_other() -> laravel::Result<()> {
    let app = bare().with_env("ADMIN_NAME", "Gloo Desk").create();
    app.scope(async || {
        account("Ada", true).await?;
        Ok::<(), laravel::Error>(())
    })
    .await?;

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
    assert!(pages.len() > 4, "the menu led to few pages: {pages:?}");

    // The Packages screen lists the crates the application is built from by the names Cargo knows
    // them by, this crate's among them: that screen says what is installed, to whoever may see it.
    for path in pages.iter().filter(|path| !path.ends_with("/packages")) {
        // The usual host's menu also names pages it doesn't have: the answer to those is a page of
        // the admin's too, and is read like the rest.
        let page = app.get(path).with_cookies_from(&session).await;
        assert!(page.text().contains("Gloo Desk"), "{path} doesn't say the name");
        assert_eq!(names_the_company(&page.text()), None, "{path}");
    }

    Ok(())
}
