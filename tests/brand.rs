//! A site that sets nothing is the brand the crate ships with, whichever brand that is.
//!
//! The test reads `brand/brand.json` itself, so it holds for any brand's folder. `tools/brand-check.sh`
//! runs it a second time on a copy of the crate that carries another brand, pictures included.

mod common;

use std::fs;
use std::path::Path;

use common::*;
use laravel::testing::prelude::*;
use serde::Deserialize;

#[derive(Deserialize)]
struct Brand {
    name: String,
    color: Option<String>,
    footer: Option<String>,
    logo: Option<String>,
    icon: Option<String>,
}

fn folder() -> &'static Path {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/brand"))
}

fn brand() -> Brand {
    serde_json::from_str(&fs::read_to_string(folder().join("brand.json")).expect("brand/brand.json")).expect("a brand")
}

/// What a browser has to be told a picture is, to draw it: the type its name's ending stands for.
fn kind(file: &str) -> Option<&'static str> {
    match file.rsplit_once('.')?.1.to_ascii_lowercase().as_str() {
        "svg" => Some("image/svg+xml"),
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        "ico" => Some("image/x-icon"),
        _ => None,
    }
}

/// The picture is served with the admin's own files, byte for byte as the brand's folder holds
/// it, and as the kind of picture it is.
async fn served(app: &Application, file: &str) -> String {
    let address = format!("/vendor/admin/{file}");
    let answer = app.get(&address).await;
    answer.assert_ok();
    let kept = fs::read(folder().join("public").join(file)).expect("the brand's picture");
    assert!(
        answer.bytes().as_ref() == kept.as_slice(),
        "{address} is not the brand's file"
    );
    let kind = kind(file).unwrap_or_else(|| panic!("`{file}` is not a kind of picture this test knows"));
    let told = answer.header("content-type").unwrap_or_default();
    assert!(told.starts_with(kind), "{address} is served as `{told}`, not as {kind}");

    address
}

#[test]
fn dist_holds_what_the_frontend_builds_and_the_brands_pictures_and_nothing_else() {
    // A picture left in dist/ from another brand would be served to whoever asks for it by name,
    // and would say whose the admin was before.
    let pictures = folder().join("public");
    let mut expected: Vec<String> = [
        "app.js",
        "box-files.js",
        "box.js",
        "editor.js",
        "fields.js",
        "frame.js",
        "media.js",
        "panels.js",
        "password.js",
        "revisions.js",
        "settings.js",
        "style.css",
    ]
    .map(str::to_owned)
    .to_vec();
    if pictures.is_dir() {
        for entry in fs::read_dir(&pictures).expect("brand/public") {
            expected.push(entry.expect("a picture").file_name().to_string_lossy().into_owned());
        }
    }
    let dist = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/dist"));
    let mut found: Vec<String> = fs::read_dir(dist)
        .expect("dist/")
        .map(|entry| entry.expect("a built file").file_name().to_string_lossy().into_owned())
        .collect();
    expected.sort();
    found.sort();
    assert_eq!(found, expected);
    for file in &found {
        let built = fs::read(dist.join(file)).expect("a built file");
        if pictures.join(file).is_file() {
            assert!(
                built == fs::read(pictures.join(file)).expect("a picture"),
                "dist/{file} is not the brand's picture"
            );
        }
    }
}

#[laravel::test(app = create)]
async fn a_site_that_sets_nothing_is_the_brand_the_crate_ships_with(app: Application) -> laravel::Result<()> {
    let brand = brand();
    account("Ada", true).await?;

    let page = app.get("/admin/login").await;
    page.assert_ok();
    let document = page.text();
    let name = serde_json::to_string(&brand.name).expect("a name");
    assert!(document.contains(&format!("\"name\":{name}")), "{document}");

    match &brand.icon {
        Some(icon) => {
            let address = served(&app, icon).await;
            assert!(
                document.contains(&format!("<link rel=\"icon\" href=\"{address}\">")),
                "{document}"
            );
        }
        None => assert!(!document.contains("rel=\"icon\""), "{document}"),
    }
    match &brand.color {
        Some(color) => assert!(document.contains(&format!("{{--wp-highlight:{color};")), "{document}"),
        None => assert!(!document.contains("<style"), "{document}"),
    }

    // The sign-in page is told the logo, and the picture is there to load.
    let version = admin_version(&app).await;
    let guest = app
        .get("/admin/login")
        .header("x-inertia", "true")
        .header("x-inertia-version", &version)
        .await
        .json();
    match &brand.logo {
        Some(logo) => assert_eq!(guest["props"]["admin"]["logo"], served(&app, logo).await),
        None => assert!(guest["props"]["admin"].get("logo").is_none(), "{guest}"),
    }

    // Inside, the footer's line is the brand's, when it has one.
    let session = enter(&app, "Ada").await;
    let inside = inertia(&app, &session, "/admin").await;
    assert_eq!(inside["props"]["admin"]["name"], brand.name);
    match &brand.footer {
        Some(footer) => assert_eq!(inside["props"]["admin"]["footer"], *footer),
        None => assert!(inside["props"]["admin"].get("footer").is_none(), "{inside}"),
    }

    Ok(())
}

#[laravel::test]
async fn what_a_site_sets_itself_wins_over_the_brand() {
    let app = bare()
        .with_envs([("ADMIN_NAME", "The Client"), ("ADMIN_COLOR", "#112233")])
        .create();

    let document = app.get("/admin/login").await.text();
    assert!(document.contains("\"name\":\"The Client\""), "{document}");
    assert!(document.contains("{--wp-highlight:#112233;"), "{document}");
}
