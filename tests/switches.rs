//! The admin's three switches, and what each is read as when it is set to nothing.
//!
//! One test reads the log, and no other test in this binary writes a line it looks for.

mod common;

use std::sync::{Arc, Mutex};

use common::*;
use laravel::foundation::ApplicationBuilder;
use laravel::prelude::Request;
use laravel::testing::prelude::*;
use otwdesign_admin::{
    Access, Action, AdminConfig, Column, Field, Invalid, ListQuery, Listing, RegistersAdmin, Resource, Values,
};

/// Notes with a formatted text, kept as they were handed over.
#[derive(Default, Clone)]
struct Notes(Arc<Mutex<Vec<Values>>>);

impl Resource for Notes {
    fn slug(&self) -> &str {
        "notes"
    }

    fn label(&self) -> &str {
        "Notes"
    }

    fn capability(&self, _: Action<'_>) -> &str {
        "access_admin"
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("title", "Title")]
    }

    async fn fields(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
        Ok(vec![
            Field::text("title", "Title").required(),
            Field::rich_text("body", "Body"),
        ])
    }

    /// Kept in memory, which holds what it is handed: there is no database to read back.
    fn checks_what_it_stored(&self) -> bool {
        true
    }

    fn creatable(&self) -> bool {
        true
    }

    async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
        Ok(Listing {
            rows: Vec::new(),
            total: 0,
        })
    }

    async fn create(&self, request: &Request, values: &Values) -> laravel::Result<Result<String, Invalid>> {
        if Access::of(request).is_none() {
            laravel::abort!(403);
        }
        let mut notes = self.0.lock().unwrap();
        notes.push(values.clone());

        Ok(Ok((notes.len() - 1).to_string()))
    }
}

const WRITTEN: &str = "<p>a</p><script>steal()</script>";

/// A host whose `ADMIN_UNFILTERED_HTML` is `set`, or isn't set at all.
fn host(variable: &str, set: Option<&str>, notes: &Notes) -> ApplicationBuilder {
    let registered = notes.clone();
    let host = bare().with_services(move |app| {
        app.admin().resource(registered.clone());
    });

    match set {
        Some(value) => host.with_env(variable, value),
        None => host,
    }
}

/// What is stored when the Editor, who holds `unfiltered_html`, adds a note with a script in it
/// on a host whose `ADMIN_UNFILTERED_HTML` is `set`, and what the form tells the page.
async fn editor_saves(set: Option<&str>) -> laravel::Result<(String, bool)> {
    let notes = Notes::default();
    let app = host("ADMIN_UNFILTERED_HTML", set, &notes).create();
    app.scope(async || {
        account_as("Bob", "editor").await?;
        let bobs = enter(&app, "Bob").await;
        app.post("/admin/notes")
            .with_cookies_from(&bobs)
            .form([("values[title]", "A note"), ("values[body]", WRITTEN)])
            .await
            .assert_redirect_to("/admin/notes");
        let page = inertia(&app, &bobs, "/admin/notes/new").await;
        let stored = notes.0.lock().unwrap()[0]["body"].clone();

        Ok((stored, page["props"]["unfiltered"] == true))
    })
    .await
}

/// The lines that say a switch was set to nothing, since the last look.
fn said() -> Vec<String> {
    logged("is set to nothing")
}

/// The framework reads a variable that is set to an empty value, or to a word such as `null`,
/// as one that isn't set, and so gives a switch its default. A switch whose default is the open
/// side would then stay open for the very person who wrote `ADMIN_UNFILTERED_HTML=` or `=null`
/// to close it. Set to nothing, a switch is read as its closed side, and the start says so.
#[laravel::test]
async fn a_switch_that_is_set_to_nothing_is_read_as_its_closed_side() -> laravel::Result<()> {
    keep_the_log();
    said();

    // Left unset, or set to a word for yes: whoever holds the capability keeps what they wrote.
    for open in [
        None,
        Some("true"),
        Some("TRUE"),
        Some("1"),
        Some("on"),
        Some("yes"),
        Some("(true)"),
        Some("\"true\""),
    ] {
        assert_eq!(editor_saves(open).await?, (WRITTEN.to_owned(), true), "{open:?}");
    }
    assert!(
        said().is_empty(),
        "nothing is said of a switch that is set or left alone"
    );
    // A word for no.
    for closed in ["false", "FALSE", "0", "off", "no", "(false)", "'false'"] {
        let (stored, unfiltered) = editor_saves(Some(closed)).await?;
        assert!(!stored.contains("<script"), "{closed:?}: {stored}");
        assert!(!unfiltered, "{closed:?}");
    }
    assert!(said().is_empty());
    // Set to nothing, in every spelling the framework reads as no value: filtered too.
    for nothing in [
        "",
        "null",
        "NULL",
        "(null)",
        "empty",
        "(empty)",
        "Empty",
        "\"\"",
        "\"null\"",
        "'(empty)'",
    ] {
        let (stored, unfiltered) = editor_saves(Some(nothing)).await?;
        assert!(!stored.contains("<script"), "{nothing:?}: {stored}");
        assert!(!unfiltered, "{nothing:?}");
        let lines = said();
        assert_eq!(lines.len(), 1, "{nothing:?}: {lines:?}");
        assert!(
            lines[0].contains("ADMIN_UNFILTERED_HTML") && lines[0].contains("false"),
            "{}",
            lines[0]
        );
    }
    // A word that is neither stops the application from starting, as it did.
    for unknown in ["none", "disabled", "n", "f", " ", "nul", "maybe"] {
        let started = host("ADMIN_UNFILTERED_HTML", Some(unknown), &Notes::default()).try_create();
        let refusal = started.err().map(|error| error.to_string()).unwrap_or_default();
        assert!(
            refusal.contains("ADMIN_UNFILTERED_HTML"),
            "{unknown:?} was taken: {refusal}"
        );
    }

    // The other two switches fall to their closed side as well, which is their default: the
    // password is asked for again, and cookie sessions are not accepted.
    for nothing in ["", "null", "(empty)"] {
        let app = host("ADMIN_CONFIRM_PASSWORD", Some(nothing), &Notes::default()).create();
        app.boot().await?;
        assert!(app.config().section::<AdminConfig>().confirm_password, "{nothing:?}");
        let lines = said();
        assert_eq!(lines.len(), 1, "{nothing:?}: {lines:?}");
        assert!(
            lines[0].contains("ADMIN_CONFIRM_PASSWORD") && lines[0].contains("true"),
            "{}",
            lines[0]
        );

        let app = host("ADMIN_COOKIE_SESSIONS", Some(nothing), &Notes::default())
            .with_env("SESSION_DRIVER", "cookie")
            .create();
        assert!(!app.config().section::<AdminConfig>().cookie_sessions, "{nothing:?}");
        assert_eq!(app.get("/admin/login").await.status().as_u16(), 503, "{nothing:?}");
        let lines = said();
        assert_eq!(lines.len(), 1, "{nothing:?}: {lines:?}");
        assert!(
            lines[0].contains("ADMIN_COOKIE_SESSIONS") && lines[0].contains("false"),
            "{}",
            lines[0]
        );
    }
    for (variable, off) in [("ADMIN_CONFIRM_PASSWORD", "false"), ("ADMIN_COOKIE_SESSIONS", "true")] {
        let app = host(variable, Some(off), &Notes::default()).create();
        app.boot().await?;
        let settings = app.config().section::<AdminConfig>().clone();
        assert!(
            !settings.confirm_password || settings.cookie_sessions,
            "{variable}={off} is still read"
        );
        assert!(said().is_empty());
    }

    // What the application sets in its own code comes after the environment, as it did: it is
    // the application's word, and nothing is said of a switch it set.
    let notes = Notes::default();
    let app = host("ADMIN_UNFILTERED_HTML", Some(""), &notes)
        .with_config(|config, _| config.section_mut::<AdminConfig>().unfiltered_html = true)
        .create();
    app.boot().await?;
    assert!(app.config().section::<AdminConfig>().unfiltered_html);
    assert!(said().is_empty());

    Ok(())
}
