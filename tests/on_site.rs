//! Where a record is seen on the site: the links to it, and the site's own page drawn as a preview for whoever may
//! edit the record at that moment and for nobody else.

mod common;
#[path = "common/step.rs"]
mod step;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use common::*;
use laravel::foundation::ApplicationBuilder;
use laravel::http::header::HeaderValue;
use laravel::http::{IntoMiddleware, Middleware, MiddlewareGroup, Next};
use laravel::inertia::{self, Page, RootPage, props};
use laravel::prelude::*;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use laravel::time::ToSpan;
use laravel::view::Html;
use otwdesign_admin::{
    Access, Action, AnyHistory, AnyOnSite, Asks, Autosaved, Column, Field, History, Invalid, KeptBeside, ListQuery,
    Listing, OnSite, RegistersAdmin, Resource, Row, SiteAddress, Values, Version, Versions, Which,
};
use serde_json::json;
use spatie_permission::HasRoles;

/// What the example's code does when it is asked for a page.
#[derive(Clone, Copy, Default, PartialEq)]
enum Draws {
    /// The site's page, with every header a careless site might put on it.
    #[default]
    Drawn,
    /// The same, drawn by the site's own Inertia.
    Inertia,
    /// The first, of which the site's middleware makes an answer of its own.
    Again,
    Missing,
    Moved,
    Fails,
    Panics,
}

/// Whose autosave the history answers with.
#[derive(Clone, Copy, Default, PartialEq)]
enum Of {
    #[default]
    Whoever,
    Somebody,
    AnotherRecord,
}

struct State {
    notes: BTreeMap<String, Values>,
    /// By record and person: mark, words, whether it is newer than the record.
    typed: BTreeMap<(String, String), (String, Values, bool)>,
    address: Option<SiteAddress>,
    previews: bool,
    editable: bool,
    keeps: bool,
    managers_only: bool,
    asks: Asks,
    page: Draws,
    of: Of,
    behind: bool,
    asked: Vec<String>,
    /// The note the last preview was drawn with.
    drawn: Values,
    /// What the page said of caches to what it is drawn behind.
    told: Option<HeaderValue>,
}

fn values(title: &str, text: &str, slug: &str) -> Values {
    [("title", title), ("text", text), ("slug", slug)]
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value.to_owned()))
        .collect()
}

impl Default for State {
    fn default() -> Self {
        Self {
            notes: BTreeMap::from([
                ("1".to_owned(), values("Open", "<p>Open.</p>", "open-day")),
                ("2".to_owned(), values("Draft", "<p>Not yet.</p>", "")),
                ("locked".to_owned(), values("Theirs", "<p>Theirs.</p>", "")),
            ]),
            typed: BTreeMap::new(),
            address: Some(SiteAddress::new("/notes/{slug}").unwrap()),
            previews: true,
            editable: true,
            keeps: true,
            managers_only: false,
            asks: Asks::Never,
            page: Draws::Drawn,
            of: Of::Whoever,
            behind: false,
            asked: Vec::new(),
            drawn: Values::new(),
            told: None,
        }
    }
}

/// Notes that hang on the site. The address is said once, at the start, as a site says it.
#[derive(Clone)]
struct Wall {
    state: Arc<Mutex<State>>,
    address: Option<SiteAddress>,
}

impl Wall {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn asked(&self) -> Vec<String> {
        std::mem::take(&mut self.state().asked)
    }

    /// Notes what `session`'s owner typed into the form of `record`.
    fn typed(&self, record: &str, whose: &Account, mark: &str, title: &str, news: bool) {
        let words = Values::from([
            ("title".to_owned(), title.to_owned()),
            ("text".to_owned(), format!("<p>{title}, typed.</p>")),
            ("slug".to_owned(), "never-this".to_owned()),
        ]);
        self.state().typed.insert(
            (record.to_owned(), whose.id.to_string()),
            (mark.to_owned(), words, news),
        );
    }
}

fn wall(change: impl FnOnce(&mut State)) -> Wall {
    let mut state = State::default();
    change(&mut state);
    let address = state.address.clone();

    Wall {
        state: Arc::new(Mutex::new(state)),
        address,
    }
}

fn with(wall: &Wall) -> ApplicationBuilder {
    let wall = wall.clone();

    bare().with_services(move |app| {
        for name in ["see_notes", "change_notes"] {
            app.admin().capability(name, name);
        }
        app.admin().resource(wall.clone());
    })
}

impl Resource for Wall {
    fn slug(&self) -> &str {
        "wall"
    }

    fn label(&self) -> &str {
        "Wall"
    }

    fn noun(&self) -> (&str, &str) {
        ("note", "notes")
    }

    fn capability(&self, action: Action<'_>) -> &str {
        match action {
            Action::List => "see_notes",
            _ => "change_notes",
        }
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("title", "Title")]
    }

    fn creatable(&self) -> bool {
        true
    }

    fn editable(&self) -> bool {
        self.state().editable
    }

    fn managers_only(&self) -> bool {
        self.state().managers_only
    }

    fn asks(&self) -> Asks {
        self.state().asks
    }

    fn checks_what_it_stored(&self) -> bool {
        true
    }

    async fn fields(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
        Ok(vec![Field::text("title", "Title"), Field::rich_text("text", "Text")])
    }

    async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
        let rows: Vec<Row> = self
            .state()
            .notes
            .iter()
            .map(|(id, note)| {
                let row = Row::new(id).cell("title", &note["title"]);
                let row = if note["slug"].is_empty() {
                    row.previews()
                } else {
                    row.public_at(&note["slug"])
                };

                if id == "locked" { row.locked() } else { row }
            })
            .collect();

        Ok(Listing {
            total: rows.len() as u64,
            rows,
        })
    }

    async fn find(&self, _: &Request, id: &str) -> laravel::Result<Option<Values>> {
        self.state().asked.push(format!("find {id}"));
        if id == "locked" {
            laravel::abort!(403);
        }

        Ok(self.state().notes.get(id).cloned())
    }

    async fn create(&self, _: &Request, values: &Values) -> laravel::Result<Result<String, Invalid>> {
        let mut note = values.clone();
        note.insert("slug".to_owned(), values["title"].to_lowercase());
        self.state().notes.insert("3".to_owned(), note);

        Ok(Ok("3".to_owned()))
    }

    async fn update(&self, _: &Request, id: &str, values: &Values) -> laravel::Result<Option<Result<(), Invalid>>> {
        if let Some(note) = self.state().notes.get_mut(id) {
            note.extend(values.clone());
        }

        Ok(Some(Ok(())))
    }

    fn history(&self) -> Option<&dyn AnyHistory> {
        self.state().keeps.then_some(self as &dyn AnyHistory)
    }

    fn on_site(&self) -> Option<&dyn AnyOnSite> {
        self.address.is_some().then_some(self as &dyn AnyOnSite)
    }
}

impl History for Wall {
    fn texts(&self) -> Vec<&str> {
        vec!["title", "text"]
    }

    fn autosaves(&self) -> bool {
        true
    }

    async fn kept(&self, request: &Request, id: &str) -> laravel::Result<KeptBeside> {
        let me = Access::of(request).unwrap().user_id().to_owned();
        let mut state = self.state();
        state.asked.push(format!("kept {id}"));
        let mark = state
            .typed
            .get(&(id.to_owned(), me))
            .filter(|(_, _, news)| *news)
            .map(|(mark, ..)| mark.clone());

        Ok(KeptBeside::default().with_autosave(mark))
    }

    async fn versions(&self, _: &Request, _: &str, _: Option<&str>, _: usize) -> laravel::Result<Versions> {
        Ok(Versions::default())
    }

    async fn version(&self, request: &Request, id: &str, which: Which<'_>) -> laravel::Result<Option<Version>> {
        let me = Access::of(request).unwrap().user_id().to_owned();
        let mut state = self.state();
        state.asked.push(format!("version {id} {which:?}"));
        let of = state.of;
        let found = state
            .typed
            .iter()
            .find(|((record, whose), _)| record == id && (*whose == me || of == Of::Somebody));

        Ok(found.map(|((record, whose), (mark, words, _))| {
            let record = if of == Of::AnotherRecord { "2" } else { record };
            Version::autosave(record, whose, mark.as_str()).values(words.clone())
        }))
    }

    async fn autosave(
        &self,
        _: &Request,
        _: Option<&str>,
        _: &Values,
    ) -> laravel::Result<Option<Result<Autosaved, Invalid>>> {
        Ok(Some(Ok(Autosaved::same())))
    }
}

/// The site's own page of a note, as a visitor gets it too.
fn page(note: &Values) -> Response {
    Html::raw(format!("<h1>{}</h1>{}", note["title"], note["text"]))
        .into_response()
        .with_header("content-security-policy", "script-src 'none'")
        .with_header("cache-control", "public, max-age=600")
        .with_header("cdn-cache-control", "public, max-age=600")
        .with_header("surrogate-control", "max-age=600")
        .with_header("x-accel-expires", "600")
        .with_header("expires", "Fri, 01 Jan 2100 00:00:00 GMT")
        .with_header("etag", "\"note\"")
        .with_header("x-made-up-cache", "keep")
}

async fn shown(note: Values) -> Page {
    inertia::render("Note", props! { title => note["title"].clone() })
}

/// What the site's page is drawn behind.
struct Behind(Wall);

impl Middleware for Behind {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        let answers_itself = {
            let mut state = self.0.state();
            state.asked.push("behind".to_owned());
            state.page == Draws::Again
        };
        let drawn = next.run(request).await;
        self.0.state().told = drawn.headers().get("cache-control").cloned();
        if answers_itself {
            return Ok(Response::new("drawn again").with_header("cdn-cache-control", "public, max-age=600"));
        }

        Ok(drawn.with_header("content-language", "it"))
    }
}

struct SitesInertia;

impl inertia::Middleware for SitesInertia {
    fn root_view(&self, page: &RootPage<'_>) -> laravel::Result<Html> {
        Ok(Html::raw(format!("<html><body>SITE {}</body></html>", page.body())))
    }

    fn version(&self) -> Option<String> {
        Some("site-1".to_owned())
    }
}

impl OnSite for Wall {
    fn address(&self) -> &SiteAddress {
        self.address.as_ref().unwrap()
    }

    fn public_slug(&self, values: &Values) -> Option<String> {
        Some(values["slug"].clone()).filter(|slug| !slug.is_empty())
    }

    fn previews(&self) -> bool {
        self.state().previews
    }

    fn middleware(&self) -> MiddlewareGroup {
        let page = self.state().page;
        let behind = self.state().behind;
        match page {
            Draws::Inertia if behind => inertia::middleware(SitesInertia).into_group(),
            _ if behind => Behind(self.clone()).into_group(),
            _ => MiddlewareGroup::new(),
        }
    }

    async fn preview(&self, _: &Request, id: &str, note: &Values) -> laravel::Result<Response> {
        let how = {
            let mut state = self.state();
            state.asked.push(format!("preview {id}"));
            state.drawn = note.clone();
            state.page
        };
        match how {
            Draws::Drawn | Draws::Again => Ok(page(note)),
            Draws::Inertia => Ok(shown(note.clone()).await.into_response()),
            Draws::Missing => laravel::abort!(404),
            Draws::Moved => Ok(Redirect::to("/elsewhere").into_response()),
            Draws::Fails => Err(laravel::Error::msg("the wall fell down")),
            Draws::Panics => panic!("the wall fell down"),
        }
    }
}

const PREVIEW: &str = "/admin/wall/1/preview";

fn status(response: &TestResponse) -> u16 {
    response.status().as_u16()
}

async fn get(app: &Application, session: &TestResponse, path: &str) -> TestResponse {
    app.get(path).with_cookies_from(session).await
}

fn header<'a>(response: &'a TestResponse, name: &str) -> Option<&'a str> {
    response.headers().get(name).and_then(|value| value.to_str().ok())
}

/// The list, the form and the message after a save say where a visitor finds a note, and where none finds it they
/// offer a preview.
#[laravel::test]
async fn a_record_is_linked_to_where_a_visitor_finds_it() -> laravel::Result<()> {
    let wall = wall(|state| {
        state.notes.insert("4".to_owned(), values("Odd", "", "../x?y"));
        state.notes.insert("5".to_owned(), values("Up", "", ".."));
        state.notes.insert("locked".to_owned(), values("Theirs", "", "theirs"));
    });
    let app = with(&wall).create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let list = inertia(&app, &session, "/admin/wall").await;
        assert_eq!(list["props"]["resource"]["site"], "/notes/{slug}");
        let rows = &list["props"]["rows"];
        assert_eq!(
            *rows,
            json!([
                { "id": "1", "cells": { "title": "Open" }, "at": "open-day" },
                { "id": "2", "cells": { "title": "Draft" }, "preview": true },
                { "id": "4", "cells": { "title": "Odd" }, "at": "..%2Fx%3Fy" },
                { "id": "5", "cells": { "title": "Up" } },
                { "id": "locked", "cells": { "title": "Theirs" }, "locked": true, "at": "theirs" },
            ])
        );

        let form =
            async |id: &str| inertia(&app, &session, &format!("/admin/wall/{id}")).await["props"]["site"].clone();
        assert_eq!(
            form("1/edit").await,
            json!({ "at": "/notes/open-day", "previews": true })
        );
        assert_eq!(form("2/edit").await, json!({ "previews": true }));
        assert_eq!(
            form("4/edit").await,
            json!({ "at": "/notes/..%2Fx%3Fy", "previews": true })
        );
        assert_eq!(
            form("5/edit").await,
            json!({ "previews": true }),
            "no address leads there"
        );
        assert_eq!(form("new").await, json!({ "previews": true }));
        // One that is offered as a preview, and that this person may not open.
        wall.state()
            .notes
            .get_mut("locked")
            .unwrap()
            .insert("slug".to_owned(), String::new());
        let list = inertia(&app, &session, "/admin/wall").await;
        assert_eq!(
            list["props"]["rows"][4],
            json!({ "id": "locked", "cells": { "title": "Theirs" }, "locked": true })
        );

        // What is said after a save names the record, and the page that says it has its address.
        let typed = [("values[title]", "Fair"), ("values[text]", "")];
        let added = app.post("/admin/wall").form(typed).with_cookies_from(&session).await;
        added.assert_redirect_to("/admin/wall");
        let list = inertia(&app, &added, "/admin/wall").await;
        assert_eq!(
            list["props"]["admin"]["notice"],
            json!({ "kind": "success", "message": "Note added.", "record": "3" })
        );
        assert!(
            list["props"]["rows"]
                .as_array()
                .unwrap()
                .contains(&json!({ "id": "3", "cells": { "title": "Fair" }, "at": "fair" }))
        );
        let saved = app
            .put("/admin/wall/1/edit")
            .form(typed)
            .with_cookies_from(&session)
            .await;
        let page = inertia(&app, &saved, "/admin/wall/1/edit").await;
        assert_eq!(page["props"]["admin"]["notice"]["record"], "1");
        assert_eq!(page["props"]["site"]["at"], "/notes/open-day");

        Ok(())
    })
    .await
}

/// A person who may see the list and edit nothing finds what a visitor finds, and is offered no preview.
/// Records that stand under others are linked to by their whole path, on the list and on the form, each part of it
/// written on its own; one whose path leads nowhere has no link.
#[laravel::test]
async fn a_record_under_others_is_linked_to_by_its_path() -> laravel::Result<()> {
    let wall = wall(|state| {
        state.address = Some(SiteAddress::new("/notes/{path}").unwrap());
        state.notes.remove("locked");
        for (id, path) in [("4", "spring/open day"), ("5", "spring/../x"), ("6", "//evil.example")] {
            state.notes.insert(id.to_owned(), values("Under", "", path));
        }
    });
    let app = with(&wall).create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let list = inertia(&app, &session, "/admin/wall").await;
        // The browser puts in what it is handed, whichever of the two the site wrote.
        assert_eq!(list["props"]["resource"]["site"], "/notes/{slug}");
        assert_eq!(
            list["props"]["rows"],
            json!([
                { "id": "1", "cells": { "title": "Open" }, "at": "open-day" },
                { "id": "2", "cells": { "title": "Draft" }, "preview": true },
                { "id": "4", "cells": { "title": "Under" }, "at": "spring/open%20day" },
                { "id": "5", "cells": { "title": "Under" } },
                { "id": "6", "cells": { "title": "Under" } },
            ])
        );
        for (id, site) in [
            ("4", json!({ "at": "/notes/spring/open%20day", "previews": true })),
            ("5", json!({ "previews": true })),
            ("6", json!({ "previews": true })),
        ] {
            let form = inertia(&app, &session, &format!("/admin/wall/{id}/edit")).await;
            assert_eq!(form["props"]["site"], site, "{id}");
        }

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_reader_is_offered_no_preview() -> laravel::Result<()> {
    let wall = wall(|_| {});
    let app = with(&wall).create();
    app.scope(async || {
        role_with("reader", &["access_admin", "see_notes"]).await?;
        account_as("Ben", "reader").await?;
        let ben = enter(&app, "Ben").await;
        let list = inertia(&app, &ben, "/admin/wall").await;
        assert_eq!(list["props"]["rows"][0]["at"], "open-day");
        assert!(list["props"]["rows"][1].get("preview").is_none());

        Ok(())
    })
    .await
}

/// Until the site says where its records are seen nothing is said of it, whatever the rows say; and where the site is
/// on another host there are links and no preview, not even for somebody who knows how its address is made.
#[laravel::test]
async fn there_is_no_link_without_an_address_and_no_preview_on_another_host() -> laravel::Result<()> {
    let nowhere = wall(|state| state.address = None);
    let app = with(&nowhere).create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let list = inertia(&app, &session, "/admin/wall").await;
        assert!(list["props"]["resource"].get("site").is_none());
        assert_eq!(
            list["props"]["rows"],
            json!([
                { "id": "1", "cells": { "title": "Open" } },
                { "id": "2", "cells": { "title": "Draft" } },
                { "id": "locked", "cells": { "title": "Theirs" }, "locked": true },
            ])
        );
        for path in ["/admin/wall/1/edit", "/admin/wall/new"] {
            assert!(
                inertia(&app, &session, path).await["props"].get("site").is_none(),
                "{path}"
            );
        }
        assert_eq!(status(&get(&app, &session, PREVIEW).await), 404);

        Ok::<_, laravel::Error>(())
    })
    .await?;

    let elsewhere = wall(|state| state.address = Some(SiteAddress::new("https://www.example.com/{slug}").unwrap()));
    let app = with(&elsewhere).create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let list = inertia(&app, &session, "/admin/wall").await;
        assert_eq!(list["props"]["resource"]["site"], "https://www.example.com/{slug}");
        assert!(list["props"]["rows"][1].get("preview").is_none());
        assert_eq!(
            inertia(&app, &session, "/admin/wall/1/edit").await["props"]["site"],
            json!({ "at": "https://www.example.com/open-day" })
        );
        for path in ["/admin/wall/2/edit", "/admin/wall/new"] {
            assert!(
                inertia(&app, &session, path).await["props"].get("site").is_none(),
                "{path}"
            );
        }
        elsewhere.asked();
        assert_eq!(status(&get(&app, &session, PREVIEW).await), 404);
        assert_eq!(elsewhere.asked(), Vec::<String>::new());

        Ok(())
    })
    .await
}

/// Who sees a preview is asked at each request, as the edit screen asks it, and the site's code is reached by nobody
/// else.
#[laravel::test]
async fn a_preview_is_for_whoever_may_edit_the_record_now() -> laravel::Result<()> {
    let wall = wall(|state| state.behind = true);
    let app = with(&wall).create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        role_with("reader", &["access_admin", "see_notes"]).await?;
        role_with("proofreader", &["access_admin", "change_notes"]).await?;
        role_with("visitor", &["see_notes"]).await?;
        account_as("Ben", "reader").await?;
        let cy = account_as("Cy", "proofreader").await?;
        account_as("Vic", "visitor").await?;
        wall.typed("1", &ada, "m1", "Unsaved", true);

        // Nobody is signed in: the sign-in page, and the same for a record there isn't.
        for path in [PREVIEW, "/admin/wall/1/preview/m1", "/admin/wall/none/preview"] {
            let guest = app.get(path).await;
            guest.assert_redirect_to("/admin/login");
            assert!(guest.text().find("Open").is_none());
            let script = app.get(path).header("accept", "application/json").await;
            assert_eq!(status(&script), 401, "{path}");
        }
        let guest = app.get(PREVIEW).await;
        let entered = app
            .post("/admin/login")
            .form([("email", "ada@example.test"), ("password", PASSWORD)])
            .with_cookies_from(&guest)
            .await;
        entered.assert_redirect_to(PREVIEW);
        // The sign-in page can't go on as a page of the site's: its script is told to load it.
        let version = admin_version(&app).await;
        let guest = app.get("/admin/wall/1/preview/m1").await;
        let entered = app
            .post("/admin/login")
            .form([("email", "ada@example.test"), ("password", PASSWORD)])
            .header("x-inertia", "true")
            .header("x-inertia-version", &version)
            .with_cookies_from(&guest)
            .await;
        assert_eq!(status(&entered), 409);
        assert_eq!(header(&entered, "x-inertia-location"), Some("/admin/wall/1/preview/m1"));

        let (ada, ben, cys) = (
            enter(&app, "Ada").await,
            enter(&app, "Ben").await,
            enter(&app, "Cy").await,
        );
        // The admin's door itself is shut to somebody without the capability to enter it.
        let vic = app
            .post("/admin/login")
            .form([("email", "vic@example.test"), ("password", PASSWORD)])
            .await;
        assert_ne!(status(&get(&app, &vic, PREVIEW).await), 200);
        for path in [PREVIEW, "/admin/wall/none/preview", "/admin/wall/locked/preview"] {
            assert_eq!(status(&get(&app, &ben, path).await), 403, "{path}");
        }
        assert_eq!(status(&get(&app, &ada, "/admin/wall/none/preview").await), 404);
        assert_eq!(status(&get(&app, &ada, "/admin/wall/locked/preview").await), 403);
        let long = "x".repeat(300);
        wall.state().notes.insert(long.clone(), values("Long", "", ""));
        assert_eq!(
            status(&get(&app, &ada, &format!("/admin/wall/{long}/preview")).await),
            404
        );
        let asked = wall.asked();
        assert!(
            asked.iter().all(|what| what.starts_with("find ")),
            "the site's code ran: {asked:?}"
        );

        let shown = get(&app, &cys, PREVIEW).await;
        assert_eq!(shown.text(), "<h1>Open</h1><p>Open.</p>");
        assert_eq!(wall.asked(), ["find 1", "behind", "preview 1"]);
        // It is looked at, and nothing else.
        for method in ["POST", "PUT", "DELETE"] {
            let refused = app
                .request(method.parse().unwrap(), PREVIEW)
                .with_cookies_from(&cys)
                .await;
            assert_ne!(status(&refused), 200, "{method}");
        }
        assert!(wall.asked().is_empty());

        // The right is taken away, and then given back and the record deleted.
        cy.remove_role("proofreader").await?;
        assert_eq!(status(&get(&app, &cys, PREVIEW).await), 403);
        cy.assign_role("proofreader").await?;
        assert_eq!(status(&get(&app, &cys, PREVIEW).await), 200);
        wall.state().notes.remove("1");
        assert_eq!(status(&get(&app, &cys, PREVIEW).await), 404);

        // Signed out, the copied address is the stranger's again.
        let left = app.post("/admin/logout").with_cookies_from(&ada).await;
        get(&app, &left, PREVIEW).await.assert_redirect_to("/admin/login");
        get(&app, &ada, PREVIEW).await.assert_redirect_to("/admin/login");

        Ok(())
    })
    .await
}

/// The other questions of an edit screen: a screen for managers, a password typed lately, and the step after the
/// password.
#[laravel::test]
async fn a_preview_asks_all_that_the_edit_screen_asks() -> laravel::Result<()> {
    let wall = wall(|state| state.managers_only = true);
    let app = with(&wall).create();
    app.scope(async || {
        account("Ada", true).await?;
        role_with("proofreader", &["access_admin", "change_notes"]).await?;
        account_as("Cy", "proofreader").await?;
        let (ada, cy) = (enter(&app, "Ada").await, enter(&app, "Cy").await);
        assert_eq!(status(&get(&app, &cy, PREVIEW).await), 403);
        assert_eq!(status(&get(&app, &ada, PREVIEW).await), 200);

        wall.state().managers_only = false;
        wall.state().asks = Asks::Lately;
        app.travel(16.minutes());
        let asked = get(&app, &ada, PREVIEW).await;
        asked.assert_redirect_to("/admin/confirm");
        wall.asked();
        let typed = app
            .post("/admin/confirm")
            .form([("password", PASSWORD)])
            .with_cookies_from(&asked)
            .await;
        typed.assert_redirect_to(PREVIEW);
        assert_eq!(status(&get(&app, &typed, PREVIEW).await), 200);
        app.travel_back();

        Ok::<_, laravel::Error>(())
    })
    .await?;

    let step = step::Step::default();
    let app = {
        let (wall, step) = (wall.clone(), step.clone());
        with(&wall)
            .with_services(move |app| {
                app.admin().sign_in_step(step.clone());
            })
            .create()
    };
    app.scope(async || {
        let ada = account("Ada", true).await?;
        wall.state().asks = Asks::Never;
        let before = enter(&app, "Ada").await;
        step.clone().asks(&ada);
        let half = enter(&app, "Ada").await;
        wall.asked();
        // The password alone signs nobody in, and who was in already is asked for the code at the next look.
        get(&app, &half, PREVIEW).await.assert_redirect_to("/admin/login");
        app.travel(15.minutes());
        get(&app, &before, PREVIEW).await.assert_redirect_to(step::CODE);
        let script = app
            .get(PREVIEW)
            .header("accept", "application/json")
            .with_cookies_from(&before)
            .await;
        assert_eq!(status(&script), 401);
        assert!(wall.asked().is_empty());

        Ok(())
    })
    .await
}

/// A person's own words stand in the page when they ask for them, and never somebody else's, whatever mark the address
/// has and whatever the history answers.
#[laravel::test]
async fn a_preview_has_ones_own_unsaved_words_and_nobody_elses() -> laravel::Result<()> {
    let _alone = LOG.lock().await;
    keep_the_log();
    let wall = wall(|_| {});
    let app = with(&wall).create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let ben = account("Ben", true).await?;
        let (adas, bens) = (enter(&app, "Ada").await, enter(&app, "Ben").await);
        wall.typed("1", &ada, "m1", "Unsaved", true);
        let title = async |session: &TestResponse, mark: &str| {
            let text = get(&app, session, &format!("{PREVIEW}{mark}")).await.text();
            text.split("</h1>").next().unwrap().replace("<h1>", "")
        };
        assert_eq!(title(&adas, "").await, "Open", "the stored one, unless it is asked for");
        wall.asked();
        assert_eq!(title(&adas, "/m1").await, "Unsaved");
        assert_eq!(wall.asked(), ["find 1", "version 1 Autosave", "preview 1"]);
        assert_eq!(title(&bens, "/m1").await, "Open");

        // Kept again since: what is typed now, while it is newer than the record. Saved since: the record.
        wall.typed("1", &ada, "m2", "Newer", true);
        assert_eq!(title(&adas, "/m1").await, "Newer");
        wall.typed("1", &ada, "m2", "Older", false);
        assert_eq!(title(&adas, "/m1").await, "Open");
        assert_eq!(
            title(&adas, "/m2").await,
            "Older",
            "what this window kept is what it shows"
        );
        wall.state().typed.clear();
        assert_eq!(title(&adas, "/m2").await, "Open");
        for odd in ["/%00", "/..%2F..", "/m2%20", "?autosave=m2"] {
            assert_eq!(title(&adas, odd).await, "Open", "{odd}");
        }

        // A history that answers with another's words, or with those of another record, shows neither.
        wall.typed("1", &ben, "b1", "Ben's", true);
        for of in [Of::Somebody, Of::AnotherRecord] {
            wall.state().of = of;
            let session = if of == Of::Somebody { &adas } else { &bens };
            warned("");
            assert_eq!(title(session, "/b1").await, "Open");
            assert_eq!(warned("nobody is shown it").len(), 1);
        }
        wall.state().of = Of::Whoever;
        // Only the words a history keeps: the note's slug is the stored one.
        wall.typed("1", &ada, "m3", "Mine", true);
        let text = get(&app, &adas, &format!("{PREVIEW}/m3")).await.text();
        assert_eq!(text, "<h1>Mine</h1><p>Mine, typed.</p>");
        assert_eq!(wall.state().drawn["slug"], "open-day");

        // A resource that keeps no form shows the record.
        wall.state().keeps = false;
        assert_eq!(title(&adas, "/m3").await, "Open");

        Ok(())
    })
    .await
}

/// Whatever the site's page says of itself, nobody keeps a preview, finds it or frames it; and its own content policy is
/// the one it runs under.
#[laravel::test]
async fn nobody_keeps_a_preview() -> laravel::Result<()> {
    let wall = wall(|state| state.behind = true);
    let app = with(&wall).create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let page = get(&app, &session, PREVIEW).await;
        for (name, value) in [
            ("cache-control", "no-store, private"),
            ("x-robots-tag", "noindex, nofollow"),
            ("referrer-policy", "same-origin"),
            ("x-frame-options", "DENY"),
            ("x-content-type-options", "nosniff"),
            ("content-security-policy", "script-src 'none'"),
            ("content-type", "text/html; charset=utf-8"),
            ("content-language", "it"),
        ] {
            assert_eq!(header(&page, name), Some(value), "{name}");
        }
        for name in [
            "cdn-cache-control",
            "surrogate-control",
            "x-accel-expires",
            "expires",
            "etag",
            "x-made-up-cache",
        ] {
            assert_eq!(header(&page, name), None, "{name}");
        }

        // A cache among what the page is drawn behind is told so too.
        assert_eq!(wall.state().told.as_ref().unwrap(), "no-store, private");

        // An answer that isn't the site's page is the admin's own.
        for how in [Draws::Missing, Draws::Fails, Draws::Panics] {
            wall.state().page = how;
            let answer = get(&app, &session, PREVIEW).await;
            assert_eq!(status(&answer), if how == Draws::Missing { 404 } else { 500 });
            assert!(
                header(&answer, "content-security-policy")
                    .unwrap()
                    .contains("default-src 'self'")
            );
            assert_eq!(header(&answer, "cache-control"), Some("no-store, private"));
            assert!(!answer.text().contains("<h1>Open</h1>"));
        }
        // Nor does anybody keep what the site's own middleware makes of it.
        wall.state().page = Draws::Again;
        let again = get(&app, &session, PREVIEW).await;
        assert_eq!(again.text(), "drawn again");
        assert_eq!(header(&again, "cdn-cache-control"), None);
        assert_eq!(header(&again, "x-robots-tag"), Some("noindex, nofollow"));
        wall.state().page = Draws::Moved;
        get(&app, &session, PREVIEW).await.assert_redirect_to("/elsewhere");

        Ok(())
    })
    .await
}

/// A site that draws its pages with Inertia: its page is the site's, its own requests from that page are answered by
/// the site's Inertia and not by the admin's, and one that forgot to name it is told so.
#[laravel::test]
async fn a_site_that_draws_with_inertia_draws_its_own_page() -> laravel::Result<()> {
    let forgot = wall(|state| state.page = Draws::Inertia);
    let app = with(&forgot).create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let answer = get(&app, &session, PREVIEW).await;
        assert_eq!(status(&answer), 500);
        assert!(
            !answer.text().contains("vendor/admin"),
            "not a page of the admin's with nothing in it"
        );

        Ok::<_, laravel::Error>(())
    })
    .await?;

    let wall = wall(|state| {
        state.page = Draws::Inertia;
        state.behind = true;
    });
    let app = with(&wall).create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let first = get(&app, &session, PREVIEW).await;
        first.assert_ok();
        let html = first.text();
        assert!(
            html.contains("SITE ") && html.contains("\"component\":\"Note\"") && html.contains("Open"),
            "{html}"
        );
        assert!(!html.contains("\"admin\""), "nothing of the admin's is in it");
        assert_eq!(header(&first, "content-security-policy"), None);
        let again = async |version: &str| {
            app.get(PREVIEW)
                .header("x-inertia", "true")
                .header("x-inertia-version", version)
                .with_cookies_from(&session)
                .await
        };
        let visit = again("site-1").await;
        visit.assert_ok();
        assert_eq!(visit.json()["props"]["title"], "Open");
        assert_eq!(header(&visit, "x-inertia"), Some("true"));
        assert_eq!(
            status(&again("site-0").await),
            409,
            "the site's version, and not the admin's"
        );

        Ok(())
    })
    .await
}

/// The person and their grants, as on every page; no menu, and nothing of the admin's own for the preview.
#[laravel::test]
async fn the_admin_reads_nothing_of_its_own_for_a_preview() -> laravel::Result<()> {
    let wall = wall(|_| {});
    let app = with(&wall).create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let ran = Arc::new(Mutex::new(0));
        let counts = Arc::clone(&ran);
        laravel::db::listen(move |_| *counts.lock().unwrap() += 1);
        let ran = || std::mem::take(&mut *ran.lock().unwrap());
        for path in [PREVIEW, "/admin/wall/1/preview/m", "/admin/wall/1/edit", "/admin/wall"] {
            get(&app, &session, path).await.assert_ok();
            assert_eq!(ran(), 2, "{path}");
        }

        Ok(())
    })
    .await
}

/// Whoever reads the log, which is one for all tests of this file, reads it alone.
static LOG: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// A preview without an edit screen has nobody to ask who may see it.
#[laravel::test]
async fn a_preview_nobody_can_be_asked_about_stops_the_start() {
    let nobody = wall(|state| {
        state.editable = false;
        state.keeps = false;
    });
    let failed = with(&nobody).create().boot().await.expect_err("no edit screen");
    let said = failed.to_string();
    assert!(
        said.contains("`wall` previews its records and has no edit screen"),
        "{said}"
    );
    // Links alone need none.
    let links = wall(|state| {
        state.editable = false;
        state.previews = false;
        state.keeps = false;
    });
    assert!(with(&links).create().boot().await.is_ok());
}
