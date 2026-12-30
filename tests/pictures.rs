//! The picture sources a page names for its own answer: who is asked and when, what is named
//! and what is left out, how long the header may get, that a visit made inside the open page to
//! such a page is answered with a load of it as a document, and that nothing of any of it is
//! kept for the next answer.

mod common;

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use common::*;
use laravel::http::{Middleware, Next};
use laravel::model;
use laravel::prelude::{Request, Response};
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use otwdesign_admin::{
    Action, Admin, Attachment, Column, Field, Invalid, ListQuery, Listing, RegistersAdmin, Resource, Row, Unfit,
    Uploads, Values,
};
use tracing::field::{Field as Named, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Metadata, Subscriber};

/// What an application's policy is with no picture source named.
const PLAIN: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; \
                     font-src 'self' data:; connect-src 'self'; object-src 'none'; base-uri 'self'; form-action \
                     'self'; frame-ancestors 'none'";

/// The room the picture sources of one answer have, in bytes: the number the admin's README
/// gives. The tests hold the header to it, and to what it is for: an answer whose headers fit
/// the smallest buffer a proxy in front has by default.
const ROOM: usize = 1024;
const SMALLEST_BUFFER: usize = 4096;
/// What an answer with every byte of that room used leaves of the buffer, at the least, for
/// what an application adds to its answers.
const SPARE: usize = 1700;

/// The tests of this file run one at a time: each reads the one log and its own counters.
async fn alone() -> tokio::sync::MutexGuard<'static, ()> {
    static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let guard = ONE.lock().await;
    keep_the_log();
    logged("");
    for counter in [&ASKED, &MAPS_ASKED, &LISTED, &FOUND] {
        counter.store(0, Ordering::SeqCst);
    }
    FAILS.store(false, Ordering::SeqCst);
    *told() = Vec::new();
    *essay() = "On maps".to_owned();

    guard
}

/// Every line the admin logged in this test binary: its level and its `field=value` pairs.
static LINES: Mutex<Vec<String>> = Mutex::new(Vec::new());

struct Log;

struct Line<'a>(&'a mut String);

impl Visit for Line<'_> {
    fn record_debug(&mut self, field: &Named, value: &dyn std::fmt::Debug) {
        use std::fmt::Write as _;
        let _ = write!(self.0, "{}={value:?} ", field.name());
    }
}

impl Subscriber for Log {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.is_event() && metadata.target().starts_with("otwdesign_admin")
    }

    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }

    fn record(&self, _: &Id, _: &Record<'_>) {}

    fn record_follows_from(&self, _: &Id, _: &Id) {}

    fn event(&self, event: &Event<'_>) {
        let mut line = format!("{} ", event.metadata().level());
        event.record(&mut Line(&mut line));
        LINES.lock().unwrap_or_else(PoisonError::into_inner).push(line);
    }

    fn enter(&self, _: &Id) {}

    fn exit(&self, _: &Id) {}
}

fn keep_the_log() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| tracing::subscriber::set_global_default(Log).expect("no other log is installed"));
}

/// The lines logged since the last call that say `what`.
fn logged(what: &str) -> Vec<String> {
    let mut lines = LINES.lock().unwrap_or_else(PoisonError::into_inner);
    let said = lines.iter().filter(|line| line.contains(what)).cloned().collect();
    lines.clear();

    said
}

/// What the library names, for the test that is running: set by the test, read by `Prints`.
fn told() -> std::sync::MutexGuard<'static, Vec<String>> {
    static TOLD: Mutex<Vec<String>> = Mutex::new(Vec::new());

    TOLD.lock().unwrap_or_else(PoisonError::into_inner)
}

fn tell(addresses: &[&str]) {
    *told() = addresses.iter().map(|address| (*address).to_owned()).collect();
}

/// How often each resource was asked where its pictures come from.
static ASKED: AtomicUsize = AtomicUsize::new(0);
static MAPS_ASKED: AtomicUsize = AtomicUsize::new(0);
/// How often a page's own handler got as far as its resource's rows, and as its record.
static LISTED: AtomicUsize = AtomicUsize::new(0);
static FOUND: AtomicUsize = AtomicUsize::new(0);
/// Whether the library fails when it is asked.
static FAILS: AtomicBool = AtomicBool::new(false);

fn asked() -> usize {
    ASKED.load(Ordering::SeqCst)
}

/// How often the pages' own handlers ran: rows read and records looked for, of any resource.
fn ran() -> usize {
    LISTED.load(Ordering::SeqCst) + FOUND.load(Ordering::SeqCst)
}

/// A library whose pictures are served from other sites: a grid, an upload screen, a record's
/// screen, and the sources it names for them.
struct Prints;

impl Resource for Prints {
    fn slug(&self) -> &str {
        "prints"
    }

    fn label(&self) -> &str {
        "Prints"
    }

    fn capability(&self, action: Action<'_>) -> &str {
        match action {
            Action::Create => "add_prints",
            _ => "see_prints",
        }
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("name", "Name")]
    }

    fn per_page(&self) -> u64 {
        2
    }

    fn grid(&self) -> bool {
        true
    }

    fn editable(&self) -> bool {
        true
    }

    fn uploads(&self) -> Option<Uploads> {
        Some(Uploads::new(1_000))
    }

    async fn fields(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
        Ok(vec![
            Field::text("name", "Name"),
            Field::attachment("file", "File").disabled(),
        ])
    }

    async fn find(&self, _: &Request, id: &str) -> laravel::Result<Option<Values>> {
        FOUND.fetch_add(1, Ordering::SeqCst);

        Ok((id == "0").then(|| Values::from([("name".to_owned(), "a.png".to_owned())])))
    }

    async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
        LISTED.fetch_add(1, Ordering::SeqCst);
        let file = Attachment::new("https://storage.example.com/prints/a.png", "a.png", "image/png").picture(4, 3);

        Ok(Listing {
            rows: vec![Row::new(0).cell("name", "a.png").attachment(file)],
            total: 1,
        })
    }

    async fn picture_sources(&self, _: &Request) -> laravel::Result<Vec<String>> {
        // Every time in another order: what is named must not depend on it.
        let turn = ASKED.fetch_add(1, Ordering::SeqCst);
        if FAILS.load(Ordering::SeqCst) {
            return Err(laravel::Error::msg("the places can't be read"));
        }
        let mut addresses = told().clone();
        if !addresses.is_empty() {
            let by = turn % addresses.len();
            addresses.rotate_left(by);
        }
        if turn % 2 == 1 {
            addresses.reverse();
        }

        Ok(addresses)
    }
}

/// The one essay there is, as it is kept: its title.
fn essay() -> std::sync::MutexGuard<'static, String> {
    static ESSAY: Mutex<String> = Mutex::new(String::new());

    ESSAY.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A screen whose form shows the library's files: an attachment field and formatted text. It
/// has one record, `7`, which can be saved.
struct Essays;

impl Resource for Essays {
    fn slug(&self) -> &str {
        "essays"
    }

    fn label(&self) -> &str {
        "Essays"
    }

    fn capability(&self, _: Action<'_>) -> &str {
        "write_essays"
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("title", "Title")]
    }

    fn creatable(&self) -> bool {
        true
    }

    fn editable(&self) -> bool {
        true
    }

    async fn fields(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
        Ok(vec![
            Field::text("title", "Title").required(),
            Field::attachment("cover", "Cover"),
            Field::rich_text("body", "Body"),
        ])
    }

    async fn find(&self, _: &Request, id: &str) -> laravel::Result<Option<Values>> {
        FOUND.fetch_add(1, Ordering::SeqCst);

        Ok((id == "7").then(|| Values::from([("title".to_owned(), essay().clone())])))
    }

    async fn update(&self, _: &Request, id: &str, values: &Values) -> laravel::Result<Option<Result<(), Invalid>>> {
        if id != "7" {
            return Ok(None);
        }
        *essay() = values.get("title").cloned().unwrap_or_default();

        Ok(Some(Ok(())))
    }

    async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
        LISTED.fetch_add(1, Ordering::SeqCst);

        Ok(Listing::default())
    }
}

/// A screen with formatted text and nothing else of the library's.
struct Letters;

impl Resource for Letters {
    fn slug(&self) -> &str {
        "letters"
    }

    fn label(&self) -> &str {
        "Letters"
    }

    fn capability(&self, _: Action<'_>) -> &str {
        "write_essays"
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("title", "Title")]
    }

    fn creatable(&self) -> bool {
        true
    }

    async fn fields(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
        Ok(vec![Field::rich_text("body", "Body")])
    }

    async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
        Ok(Listing::default())
    }
}

/// A resource that is not the library and has pictures of its own elsewhere, and a form that
/// shows the library's files too.
struct Maps;

impl Resource for Maps {
    fn slug(&self) -> &str {
        "maps"
    }

    fn label(&self) -> &str {
        "Maps"
    }

    fn capability(&self, _: Action<'_>) -> &str {
        "write_essays"
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("title", "Title")]
    }

    fn creatable(&self) -> bool {
        true
    }

    async fn fields(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
        Ok(vec![Field::attachment("sheet", "Sheet")])
    }

    async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
        LISTED.fetch_add(1, Ordering::SeqCst);

        Ok(Listing::default())
    }

    async fn picture_sources(&self, _: &Request) -> laravel::Result<Vec<String>> {
        MAPS_ASKED.fetch_add(1, Ordering::SeqCst);

        Ok(vec!["https://maps.example.com/tiles".to_owned()])
    }
}

/// A layer of the application's own, inside the admin's, that writes a policy of its own onto
/// every answer, under the header's name in two spellings.
struct OwnPolicy;

impl Middleware for OwnPolicy {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        let mut response = next.run(request).await;
        let headers = response.headers_mut();
        headers.append(
            "content-security-policy",
            laravel::http::header::HeaderValue::from_static("img-src *"),
        );
        headers.append(
            laravel::http::header::HeaderName::from_bytes(b"Content-Security-Policy").unwrap(),
            laravel::http::header::HeaderValue::from_static("default-src * 'unsafe-inline'"),
        );

        Ok(response)
    }
}

/// A page of the application's own inside the admin that writes a policy onto its answer.
async fn own_page() -> Response {
    Response::new("a page of the application's own").with_header("Content-Security-Policy", "img-src *; script-src *")
}

/// The host: the library is `prints` when `library` says so, and the application has a layer
/// that writes a policy of its own when `own_policy` does.
fn host(library: bool, own_policy: bool) -> laravel::foundation::ApplicationBuilder {
    base()
        .with_auth(|auth, _| {
            auth.session::<model::Users<Account>>();
        })
        .with_providers(move |providers| {
            let admin = otwdesign_admin::service_provider::<Account>();
            if own_policy {
                providers.add(admin.middleware(OwnPolicy));
            } else {
                providers.add(admin);
            }
        })
        .with_services(move |app| {
            let admin = app.admin();
            for (name, label) in [
                ("see_prints", "See prints"),
                ("add_prints", "Add prints"),
                ("write_essays", "Write essays"),
                ("list_accounts", "See accounts"),
                ("delete_accounts", "Delete accounts"),
            ] {
                admin.capability(name, label);
            }
            admin.resource(Prints);
            admin.resource(Essays);
            admin.resource(Letters);
            admin.resource(Maps);
            admin.resource(Accounts);
            if library {
                admin.library("prints");
            }
            admin.routes(|route| {
                route.get("/own-page", own_page);
            });
        })
}

fn create() -> Application {
    host(true, false).create()
}

async fn people() -> laravel::Result<()> {
    role_with("keeper", &["access_admin", "see_prints", "add_prints", "list_accounts"]).await?;
    role_with("writer", &["access_admin", "write_essays"]).await?;
    role_with("picker", &["access_admin", "write_essays", "see_prints"]).await?;
    account_as("Kay", "keeper").await?;
    account_as("Wes", "writer").await?;
    account_as("Pia", "picker").await?;
    account_as("Sue", "subscriber").await?;

    Ok(())
}

fn policy(answer: &TestResponse) -> String {
    answer.header("content-security-policy").unwrap_or_default().to_owned()
}

/// A page asked for as a browser asks for a document: not from inside the open page.
async fn document(app: &Application, session: &TestResponse, path: &str) -> TestResponse {
    app.get(path).with_cookies_from(session).await
}

/// The same page asked for from inside the open page.
async fn visit(app: &Application, session: &TestResponse, path: &str) -> TestResponse {
    let version = admin_version(app).await;

    app.get(path)
        .header("x-inertia", "true")
        .header("x-inertia-version", &version)
        .with_cookies_from(session)
        .await
}

/// The same, as a browser sends it from the page whose address is `from`: with that address as
/// the one `Referer`.
async fn visit_from(app: &Application, session: &TestResponse, path: &str, from: &str) -> TestResponse {
    let version = admin_version(app).await;

    app.get(path)
        .header("x-inertia", "true")
        .header("x-inertia-version", &version)
        .header("referer", from)
        .with_cookies_from(session)
        .await
}

/// That `answer` tells the open page to load `address` as a document: the framework's own answer
/// for that, with the address as it was asked for and nothing of a page in it.
#[track_caller]
fn assert_loads_as_a_document(answer: &TestResponse, address: &str) {
    answer.assert_status(409);
    assert_eq!(answer.header("x-inertia-location"), Some(address), "{address}");
    assert!(
        !answer.text().contains("\"component\""),
        "{address}: a page came with it: {}",
        answer.text()
    );
}

/// That `answer` is the page itself, drawn inside the open page.
#[track_caller]
fn assert_drawn_inside(answer: &TestResponse, component: &str, path: &str) {
    answer.assert_ok();
    assert!(answer.header("x-inertia-location").is_none(), "{path}");
    assert_eq!(answer.json()["component"], component, "{path}");
}

/// How many bytes an answer's status line and headers are on the wire.
fn head_bytes(answer: &TestResponse) -> usize {
    let lines: usize = answer
        .headers()
        .iter()
        .map(|(name, value)| name.as_str().len() + 2 + value.len() + 2)
        .sum();

    "HTTP/1.1 200 OK\r\n".len() + lines + 2
}

/// The policy with `sources` named for pictures.
fn naming(sources: &str) -> String {
    PLAIN.replace("img-src 'self' data:;", &format!("img-src 'self' data: {sources};"))
}

fn with_a_site_of_its_own() -> Application {
    host(true, false)
        .with_services(|app| {
            app.admin().pictures_from("https://cdn.example.com").unwrap();
        })
        .create()
}

#[laravel::test(app = with_a_site_of_its_own)]
async fn a_page_names_the_picture_sources_of_its_own_answer_and_of_no_other(app: Application) -> laravel::Result<()> {
    let _alone = alone().await;
    people().await?;
    tell(&["https://storage.example.com/prints", "https://b.example"]);
    let kays = enter(&app, "Kay").await;
    let every = naming("https://cdn.example.com");
    let its_own = naming("https://cdn.example.com https://b.example https://storage.example.com/prints/");
    assert_eq!(policy(&app.get("/admin/login").await), every);

    // Each page of the resource's own, loaded as a document, names them: after the
    // application's own, for pictures, with everything else in the policy as it was. The
    // resource was asked once for each.
    for (number, path) in [
        "/admin/prints",
        "/admin/prints?mode=list",
        "/admin/prints/new",
        "/admin/prints/0/edit",
    ]
    .into_iter()
    .enumerate()
    {
        let page = document(&app, &kays, path).await;
        page.assert_ok();
        assert_eq!(policy(&page), its_own, "{path}");
        assert_eq!(page.headers().get_all("content-security-policy").iter().count(), 1);
        assert_eq!(asked(), number + 1, "{path}");
    }
    let so_far = asked();

    // Nobody is asked for the chooser's rows, which are no document and no visit.
    let rows = app.get("/admin/prints/pick").with_cookies_from(&kays).await;
    rows.assert_ok();
    assert_eq!(policy(&rows), every);
    // Nor for a page past the end, which is answered with a redirect.
    document(&app, &kays, "/admin/prints?paged=9").await.assert_redirect();
    // Nor on any other page, as a document or from inside the open page: the dashboard, another
    // resource's list, the profile, the sign-in page. What the answers before named is in none
    // of them: nothing was kept.
    for path in ["/admin", "/admin/accounts", "/admin/profile"] {
        let page = document(&app, &kays, path).await;
        page.assert_ok();
        assert_eq!(policy(&page), every, "{path}");
        let inside = visit(&app, &kays, path).await;
        inside.assert_ok();
        assert_eq!(policy(&inside), every, "a visit of {path}");
    }
    assert_eq!(policy(&app.get("/admin/login").await), every);
    assert_eq!(
        asked(),
        so_far,
        "the chooser, a redirect or another page asked the resource"
    );

    // Nobody is asked for someone who may not see the page, as a document or from inside the
    // open page: a guest, and someone signed in without the resource's capability.
    let guests = app.get("/admin/prints").await;
    guests.assert_redirect();
    assert_eq!(policy(&guests), every);
    assert_eq!(policy(&visit(&app, &guests, "/admin/prints").await), every);
    let sues = enter(&app, "Sue").await;
    for path in ["/admin/prints", "/admin/prints/new", "/admin/prints/0/edit"] {
        let refused = document(&app, &sues, path).await;
        refused.assert_status(403);
        assert_eq!(policy(&refused), every, "{path}");
        assert_eq!(policy(&visit(&app, &sues, path).await), every, "a visit of {path}");
    }
    assert_eq!(
        asked(),
        so_far,
        "the resource was asked for someone who may not see its page"
    );

    // What the resource says next time is what is named next time: a source it no longer
    // says is in no answer from then on.
    tell(&["https://later.example"]);
    assert_eq!(
        policy(&document(&app, &kays, "/admin/prints").await),
        naming("https://cdn.example.com https://later.example")
    );
    tell(&[]);
    assert_eq!(policy(&document(&app, &kays, "/admin/prints").await), every);

    // A site the application named itself is in every document already. A page that names
    // that one and no other is drawn inside the open page, as a page that names nothing is.
    tell(&["https://cdn.example.com"]);
    assert_eq!(policy(&document(&app, &kays, "/admin/prints").await), every);
    assert_drawn_inside(&visit(&app, &kays, "/admin/prints").await, "List", "/admin/prints");

    Ok(())
}

/// A partial reload of the open page, as Inertia's script asks for one.
async fn partly(app: &Application, session: &TestResponse, path: &str, component: &str) -> TestResponse {
    let version = admin_version(app).await;

    app.get(path)
        .header("x-inertia", "true")
        .header("x-inertia-version", &version)
        .header("x-inertia-partial-component", component)
        .header("x-inertia-partial-data", "rows")
        .with_cookies_from(session)
        .await
}

/// A browser takes a content security policy with a document, and a visit made inside the open
/// page brings none. So a visit to a page that would name a picture source is answered with a
/// load of that page as a document, before anything of the page is done.
#[laravel::test(app = create)]
async fn a_visit_to_a_page_that_names_a_source_is_answered_with_a_load_of_it_as_a_document(
    app: Application,
) -> laravel::Result<()> {
    let _alone = alone().await;
    people().await?;
    tell(&["https://storage.example.com/prints"]);
    let (kays, pias, wes) = (
        enter(&app, "Kay").await,
        enter(&app, "Pia").await,
        enter(&app, "Wes").await,
    );

    // Each kind of page, for every role that may open it. The address is the one that was asked
    // for, to the character. The resource is asked once for each, and the page's own handler
    // does not run: no rows are read and no record is looked for.
    let own_pages = [
        (&kays, "/admin/prints"),
        (&kays, "/admin/prints?mode=list"),
        (&kays, "/admin/prints?s=a%20b&paged=2&filter%5Bkind%5D=x"),
        (&kays, "/admin/prints?"),
        // An address inside the address: the open page is sent to the one that was asked for,
        // and nowhere that its query spells.
        (&kays, "/admin/prints?s=https://other.example//other.example/x"),
        (&kays, "/admin/prints?s=//other.example/x&next=http://other.example/"),
        (&kays, "/admin/prints/new"),
        (&kays, "/admin/prints/0/edit"),
        // A record that is not there: the document that follows says so.
        (&kays, "/admin/prints/5/edit"),
        (&pias, "/admin/prints"),
        (&pias, "/admin/prints/0/edit"),
    ];
    for (number, (session, path)) in own_pages.into_iter().enumerate() {
        let answer = visit(&app, session, path).await;
        assert_loads_as_a_document(&answer, path);
        // The answer itself names nothing: it is no document.
        assert_eq!(policy(&answer), PLAIN, "{path}");
        assert_eq!((asked(), ran()), (number + 1, 0), "{path}");
    }
    // A partial reload is a visit like any other.
    assert_loads_as_a_document(&partly(&app, &kays, "/admin/prints", "List").await, "/admin/prints");
    let so_far = asked();
    assert_eq!(so_far, own_pages.len() + 1);

    // A form of another resource that shows the library's files, for someone who may see the
    // library: the library is asked once the form's fields say so.
    for (number, path) in ["/admin/essays/new", "/admin/essays/7/edit", "/admin/letters/new"]
        .into_iter()
        .enumerate()
    {
        assert_loads_as_a_document(&visit(&app, &pias, path).await, path);
        assert_eq!(asked(), so_far + number + 1, "{path}");
    }
    let so_far = asked();
    // A resource that names a source of its own: its list and its form, for someone who may not
    // see the library too. The library is not asked for them.
    for path in ["/admin/maps", "/admin/maps/new"] {
        assert_loads_as_a_document(&visit(&app, &wes, path).await, path);
        assert_loads_as_a_document(&visit(&app, &pias, path).await, path);
    }
    assert_eq!((asked(), MAPS_ASKED.load(Ordering::SeqCst)), (so_far, 4));
    assert_eq!(
        ran(),
        1,
        "one essay was looked for, and nothing else of any page was done"
    );

    // What is no visit is never answered so: a change answers with its redirect, and the visit
    // that follows the redirect is the one this is about.
    let version = admin_version(&app).await;
    let changes = [
        app.post("/admin/prints/bulk")
            .with_cookies_from(&kays)
            .header("x-inertia", "true")
            .header("x-inertia-version", &version)
            .form([("action", "none"), ("ids[]", "0")])
            .await,
        app.put("/admin/essays/7/edit")
            .with_cookies_from(&pias)
            .header("x-inertia", "true")
            .header("x-inertia-version", &version)
            .form([("values[title]", "On maps")])
            .await,
        // (By someone else: a save refused for what was typed leaves its words for that
        // person's next page, which is another test's.)
        app.post("/admin/essays")
            .with_cookies_from(&wes)
            .header("x-inertia", "true")
            .header("x-inertia-version", &version)
            .form([("values[title]", "")])
            .await,
    ];
    for change in &changes {
        assert_ne!(change.status().as_u16(), 409);
        assert!(change.header("x-inertia-location").is_none());
    }
    assert_eq!(asked(), so_far, "a change asked the resource");

    // Nobody is asked, and nothing is answered so, for someone who may not open the page.
    for path in ["/admin/prints", "/admin/prints/new", "/admin/prints/0/edit"] {
        let refused = visit(&app, &wes, path).await;
        refused.assert_status(403);
        assert!(refused.header("x-inertia-location").is_none(), "{path}");
    }
    // Someone who may open a form and may not see the library is drawn the form inside the
    // open page: the library is not asked for them, so there is nothing to name.
    for path in ["/admin/essays/new", "/admin/essays/7/edit", "/admin/letters/new"] {
        assert_drawn_inside(&visit(&app, &wes, path).await, "Edit", path);
    }
    assert_eq!(asked(), so_far, "the library was asked for someone who may not see it");

    // The same header has always answered a visit by someone who is signed in to the site and
    // may not enter the admin: they are sent to the address they asked for, and nowhere that
    // its path spells.
    let nan = account("Nan", false).await?;
    let outside = "/admin/a://other.example//other.example/x";
    let refused = app
        .get(outside)
        .header("x-inertia", "true")
        .header("x-inertia-version", &version)
        .acting_as(&nan)
        .await;
    assert_loads_as_a_document(&refused, outside);

    // An address too long to be named in a header beside the answer's others is drawn inside
    // the open page, as before: nothing is lost by that, and nothing in front refuses it.
    let long = format!("/admin/prints?s={}", "a".repeat(512 - "/admin/prints?s=".len()));
    assert_eq!(long.len(), 512);
    assert_loads_as_a_document(&visit(&app, &kays, &long).await, &long);
    let longer = format!("{long}a");
    assert_drawn_inside(&visit(&app, &kays, &longer).await, "List", "an address of 513 bytes");

    // A page that names no source is a visit as it was, and nobody is asked twice for it.
    tell(&[]);
    let so_far = asked();
    for (number, (session, path, component)) in [
        (&kays, "/admin/prints", "List"),
        (&kays, "/admin/prints?mode=list", "List"),
        (&kays, "/admin/prints/new", "Upload"),
        (&kays, "/admin/prints/0/edit", "Edit"),
        (&pias, "/admin/essays/new", "Edit"),
        (&pias, "/admin/essays/7/edit", "Edit"),
    ]
    .into_iter()
    .enumerate()
    {
        assert_drawn_inside(&visit(&app, session, path).await, component, path);
        assert_eq!(asked(), so_far + number + 1, "{path}");
    }
    // And a page for which nobody would be asked asks nobody.
    let so_far = asked();
    for (path, component) in [
        ("/admin", "Dashboard"),
        ("/admin/essays", "List"),
        ("/admin/profile", "Edit"),
    ] {
        assert_drawn_inside(&visit(&app, &pias, path).await, component, path);
    }
    assert_eq!(asked(), so_far);

    Ok(())
}

/// A lookup's search box asks the form it stands in for one field's choices, by a request of the
/// page's script that no page is drawn from: it is answered with them, also where the browser's
/// word of where it comes from does not arrive (a proxy that takes it off, or one that doesn't
/// hand on the address the browser used). Told to load a document, it would find nothing.
#[laravel::test(app = create)]
async fn a_lookups_search_is_answered_whoever_can_say_where_it_comes_from(app: Application) -> laravel::Result<()> {
    let _alone = alone().await;
    people().await?;
    tell(&["https://storage.example.com/prints"]);
    let pias = enter(&app, "Pia").await;
    let so_far = asked();

    for path in [
        "/admin/essays/new?lookup=owner&s=al",
        "/admin/essays/7/edit?lookup=owner&s=al",
    ] {
        let answer = partly(&app, &pias, path, "Edit").await;
        assert_drawn_inside(&answer, "Edit", path);
        assert_eq!(asked(), so_far, "{path}: the library was asked");
        // The same address as a coming to the page is a document, as every other.
        assert_loads_as_a_document(&visit(&app, &pias, path).await, path);
        assert_eq!(asked(), so_far + 1);
        ASKED.store(so_far, Ordering::SeqCst);
    }

    Ok(())
}

/// A page that asks for itself again (its own search, paging, view links and drop-downs, and
/// the redirect that follows a save) is the open page, in a document that was loaded for it:
/// such a visit is drawn inside it. What says so is the request's `Referer`, which is the
/// sender's own word: it decides nothing but how the sender's own page is loaded, and only an
/// address of this site's own origin with exactly the path asked for is taken for the page
/// itself.
#[laravel::test(app = create)]
async fn a_page_that_asks_for_itself_is_drawn_inside_and_every_other_coming_is_a_document(
    app: Application,
) -> laravel::Result<()> {
    let _alone = alone().await;
    people().await?;
    tell(&["https://storage.example.com/prints"]);
    let (kays, pias) = (enter(&app, "Kay").await, enter(&app, "Pia").await);
    // What this site's own origin is to the application, as these tests ask it.
    let here = "http://localhost";
    let so_far = asked();

    // The page asking for itself, with another query or none: drawn inside, and nobody is
    // asked, since the open document is the page's own.
    for (path, from, component) in [
        ("/admin/prints?orderby=name&order=desc", "/admin/prints", "List"),
        ("/admin/prints?mode=list&s=a", "/admin/prints?orderby=name", "List"),
        ("/admin/prints", "/admin/prints?mode=list#top", "List"),
        ("/admin/prints/0/edit", "/admin/prints/0/edit", "Edit"),
        ("/admin/prints/new", "/admin/prints/new", "Upload"),
    ] {
        let answer = visit_from(&app, &kays, path, &format!("{here}{from}")).await;
        assert_drawn_inside(&answer, component, path);
        assert_eq!(policy(&answer), PLAIN, "{path}");
    }
    assert_drawn_inside(
        &visit_from(
            &app,
            &pias,
            "/admin/essays/7/edit",
            &format!("{here}/admin/essays/7/edit"),
        )
        .await,
        "Edit",
        "/admin/essays/7/edit",
    );
    assert_eq!(asked(), so_far, "a page that asked for itself had its resource asked");

    // Everything else is a coming from elsewhere, and is answered with a document: another
    // page of the same resource, a path that only begins like this one or ends in a slash more,
    // another spelling, another site, another scheme or port, an address that is none, and no
    // word at all.
    let elsewhere = [
        format!("{here}/admin"),
        format!("{here}/admin/prints/0/edit"),
        format!("{here}/admin/prints/"),
        format!("{here}/admin/print"),
        format!("{here}/admin/prints-2"),
        format!("{here}/admin/Prints"),
        format!("{here}/admin/%70rints"),
        format!("{here}/x/../admin/prints/.."),
        format!("{here}/other?next=/admin/prints"),
        "http://other.example/admin/prints".to_owned(),
        "http://localhost.other.example/admin/prints".to_owned(),
        "https://localhost/admin/prints".to_owned(),
        "http://localhost:8765/admin/prints".to_owned(),
        "//localhost/admin/prints".to_owned(),
        "/admin/prints".to_owned(),
        "admin/prints".to_owned(),
        "about:blank".to_owned(),
        String::new(),
    ];
    for (number, from) in elsewhere.iter().enumerate() {
        let answer = visit_from(&app, &kays, "/admin/prints", from).await;
        assert_loads_as_a_document(&answer, "/admin/prints");
        assert_eq!(asked(), so_far + number + 1, "{from:?}");
    }
    let so_far = asked();
    // The word decides the sender's own load and nothing else: a document is what it was with
    // any such word, for whoever sends it, and so is a page the sender may not open.
    let page = app
        .get("/admin/prints")
        .header("referer", format!("{here}/admin/prints"))
        .with_cookies_from(&kays)
        .await;
    page.assert_ok();
    assert_eq!(policy(&page), naming("https://storage.example.com/prints/"));
    let wes = enter(&app, "Wes").await;
    visit_from(&app, &wes, "/admin/prints", &format!("{here}/admin/prints"))
        .await
        .assert_status(403);
    assert_eq!(asked(), so_far + 1);

    // The redirect that follows a save leads back to the form, which asks for itself: the
    // save's word is on the visit, in the form's own document.
    let form = "/admin/essays/7/edit";
    let saved = app
        .put(form)
        .with_cookies_from(&pias)
        .form(essay_form("On rivers", None))
        .await;
    saved.assert_redirect_to(form);
    let drawn = visit_from(&app, &saved, form, &format!("{here}{form}")).await;
    assert_drawn_inside(&drawn, "Edit", form);
    assert_eq!(drawn.json()["props"]["admin"]["notice"]["message"], "Item updated.");

    // The limit this has: a document that was loaded before a source was named, and then
    // asks for itself, is drawn inside as it is, and shows no picture from that source until
    // it is loaded again. Coming from anywhere else, it is a document.
    tell(&[]);
    assert_eq!(policy(&document(&app, &kays, "/admin/prints").await), PLAIN);
    tell(&["https://storage.example.com/prints"]);
    assert_drawn_inside(
        &visit_from(&app, &kays, "/admin/prints?mode=list", &format!("{here}/admin/prints")).await,
        "List",
        "/admin/prints?mode=list",
    );
    assert_loads_as_a_document(
        &visit_from(&app, &kays, "/admin/prints", &format!("{here}/admin")).await,
        "/admin/prints",
    );

    Ok(())
}

/// The essay's form as a browser sends it.
fn essay_form(title: &str, seen: Option<&str>) -> Vec<(&'static str, String)> {
    let mut form = vec![("values[title]", title.to_owned())];
    if let Some(seen) = seen {
        form.push(("seen", seen.to_owned()));
    }

    form
}

/// What waits for a page (the word of a save, or of a refusal) waits for the document that the
/// visit is answered with. And a save that was refused for what was typed is drawn again where
/// it stands, inside the open page: loaded as a document, the form would come back as it was
/// saved, without what the person typed and without what was wrong with it.
#[laravel::test(app = create)]
async fn what_waits_for_a_page_waits_for_its_document_and_a_refused_form_is_drawn_where_it_stands(
    app: Application,
) -> laravel::Result<()> {
    let _alone = alone().await;
    people().await?;
    tell(&["https://storage.example.com/prints"]);
    let pias = enter(&app, "Pia").await;
    let form = "/admin/essays/7/edit";
    let opened = document(&app, &pias, form).await;
    opened.assert_ok();
    assert_eq!(policy(&opened), naming("https://storage.example.com/prints/"));
    let seen = {
        let html = opened.text();
        let start = html.find("\"seen\":\"").expect("the form says what it shows") + 8;

        html[start..start + html[start..].find('"').unwrap()].to_owned()
    };

    // A save. Its word is on the document the visit is answered with, once.
    let saved = app
        .put(form)
        .with_cookies_from(&pias)
        .form(essay_form("On charts", None))
        .await;
    saved.assert_redirect_to(form);
    let answer = visit(&app, &saved, form).await;
    assert_loads_as_a_document(&answer, form);
    let after = document(&app, &answer, form).await;
    after.assert_ok();
    assert!(after.text().contains("Item updated."), "the save's word was lost");
    assert!(after.text().contains("On charts"));
    assert!(!document(&app, &after, form).await.text().contains("Item updated."));

    // A save refused because the record was changed since the form was drawn: what was typed is in the open page alone, so the
    // form goes on there, with what stands in the record now.
    let stale = app
        .put(form)
        .with_cookies_from(&pias)
        .form(essay_form("On globes", Some(&seen)))
        .await;
    stale.assert_redirect_to(form);
    let answer = visit(&app, &stale, form).await;
    assert_drawn_inside(&answer, "Edit", form);
    let page = answer.json();
    assert_eq!(
        page["props"]["admin"]["notice"]["message"],
        "Somebody else saved this item after you opened it, so yours isn't saved yet."
    );
    assert_eq!(page["props"]["values"]["title"], "On charts");
    assert_ne!(page["props"]["seen"], json!(seen));
    assert_eq!(*essay(), "On charts");

    // A save refused for what was typed: the visit that follows it is the form again, inside
    // the open page, with what was wrong. Nobody is asked for it.
    let so_far = asked();
    let refused = app.put(form).with_cookies_from(&pias).form(essay_form("", None)).await;
    refused.assert_redirect_to(form);
    let again = visit(&app, &refused, form).await;
    assert_drawn_inside(&again, "Edit", form);
    assert_eq!(
        again.json()["props"]["errors"]["title"],
        "Title is required.",
        "{}",
        again.json()["props"]["errors"]
    );
    assert_eq!(asked(), so_far);
    // The same for a new record's form.
    let refused = app
        .post("/admin/essays")
        .with_cookies_from(&pias)
        .form(essay_form("", None))
        .await;
    refused.assert_redirect_to("/admin/essays/new");
    assert_drawn_inside(
        &visit(&app, &refused, "/admin/essays/new").await,
        "Edit",
        "/admin/essays/new",
    );
    // Only that one visit: the next is answered as any other.
    assert_loads_as_a_document(&visit(&app, &again, form).await, form);

    // Where the page names nothing, the word is on the visit, as it always was.
    tell(&[]);
    let saved = app
        .put(form)
        .with_cookies_from(&pias)
        .form(essay_form("On atlases", None))
        .await;
    let drawn = visit(&app, &saved, form).await;
    assert_drawn_inside(&drawn, "Edit", form);
    assert_eq!(drawn.json()["props"]["admin"]["notice"]["message"], "Item updated.");

    Ok(())
}

#[laravel::test(app = create)]
async fn a_form_names_the_librarys_sources_for_someone_who_may_see_the_library_and_for_nobody_else(
    app: Application,
) -> laravel::Result<()> {
    let _alone = alone().await;
    people().await?;
    tell(&["https://storage.example.com/prints"]);
    let librarys = naming("https://storage.example.com/prints/");
    let (wes, pia, kay) = (
        enter(&app, "Wes").await,
        enter(&app, "Pia").await,
        enter(&app, "Kay").await,
    );

    // A form with an attachment field or formatted text shows files of the library. For someone
    // who may see the library's list, its add screen and its edit screen name the library's
    // sources, and the library is asked once for each.
    for (number, path) in ["/admin/essays/new", "/admin/essays/7/edit", "/admin/letters/new"]
        .into_iter()
        .enumerate()
    {
        let form = document(&app, &pia, path).await;
        form.assert_ok();
        assert_eq!(policy(&form), librarys, "{path}");
        assert_eq!(asked(), number + 1, "{path}");
    }
    // Someone who may open the form and may not see the library is told nothing of where the
    // library's files are served from: the library's own pages refuse them, and so does this.
    // The library is not asked.
    document(&app, &wes, "/admin/prints").await.assert_status(403);
    for path in ["/admin/essays/new", "/admin/essays/7/edit", "/admin/letters/new"] {
        let form = document(&app, &wes, path).await;
        form.assert_ok();
        assert_eq!(policy(&form), PLAIN, "{path}");
    }
    assert_eq!(asked(), 3, "the library was asked for someone who may not see it");
    // (That the two differ in what they are offered too: the chooser's address is Pia's alone.)
    tell(&[]);
    let offered =
        async |session| inertia(&app, session, "/admin/letters/new").await["props"]["library"]["pick"].clone();
    assert_eq!(offered(&wes).await, serde_json::Value::Null);
    assert_eq!(offered(&pia).await, "/admin/prints");
    tell(&["https://storage.example.com/prints"]);
    let so_far = asked();
    // A list is no form: the list of a resource that names nothing names nothing.
    assert_eq!(policy(&document(&app, &pia, "/admin/essays").await), PLAIN);
    assert_eq!(asked(), so_far);
    // Nor is a form without such a field one that shows the library's files.
    account("Ada", true).await?;
    let plain = document(&app, &enter(&app, "Ada").await, "/admin/users/new").await;
    plain.assert_ok();
    assert_eq!(policy(&plain), PLAIN);
    assert_eq!(asked(), so_far);

    // The library's own record has an attachment field too: the library is asked once, not
    // once as the page's resource and once more as the library.
    assert_eq!(policy(&document(&app, &kay, "/admin/prints/0/edit").await), librarys);
    assert_eq!(asked(), so_far + 1);

    // A resource with sources of its own, whose form shows the library's files as well: both
    // are asked, each once, and both are named, the library's first.
    let maps = document(&app, &pia, "/admin/maps/new").await;
    maps.assert_ok();
    assert_eq!(
        policy(&maps),
        naming("https://storage.example.com/prints/ https://maps.example.com/tiles/")
    );
    assert_eq!((asked(), MAPS_ASKED.load(Ordering::SeqCst)), (so_far + 2, 1));
    // For someone who may not see the library: the resource's own, and the library not asked.
    assert_eq!(
        policy(&document(&app, &wes, "/admin/maps/new").await),
        naming("https://maps.example.com/tiles/")
    );
    assert_eq!((asked(), MAPS_ASKED.load(Ordering::SeqCst)), (so_far + 2, 2));
    // Its list shows nothing of the library: the resource alone is asked.
    assert_eq!(
        policy(&document(&app, &pia, "/admin/maps").await),
        naming("https://maps.example.com/tiles/")
    );
    assert_eq!((asked(), MAPS_ASKED.load(Ordering::SeqCst)), (so_far + 2, 3));

    Ok(())
}

fn without_a_library() -> Application {
    host(false, false).create()
}

#[laravel::test(app = without_a_library)]
async fn without_a_library_named_no_form_asks_a_resource_it_is_not(app: Application) -> laravel::Result<()> {
    let _alone = alone().await;
    people().await?;
    tell(&["https://storage.example.com/prints"]);
    let pia = enter(&app, "Pia").await;

    let form = document(&app, &pia, "/admin/essays/new").await;
    form.assert_ok();
    assert_eq!(policy(&form), PLAIN);
    assert_drawn_inside(
        &visit(&app, &pia, "/admin/essays/new").await,
        "Edit",
        "/admin/essays/new",
    );
    assert_eq!(asked(), 0);

    Ok(())
}

/// The lines of the log that anyone reading it at its usual level would see: everything above
/// the level of a developer's own notes.
fn said_aloud() -> Vec<String> {
    logged("")
        .into_iter()
        .filter(|line| !line.starts_with("DEBUG ") && !line.starts_with("TRACE "))
        .collect()
}

#[laravel::test(app = create)]
async fn an_address_a_policy_cant_name_is_left_out_and_nothing_of_it_is_written_anywhere(
    app: Application,
) -> laravel::Result<()> {
    let _alone = alone().await;
    people().await?;
    let long = format!("https://cdn.example.com/{}", "a".repeat(1024));
    tell(&[
        "https://fine.example.com/kept",
        "https://marked-user:marked-secret@storage.example.com/prints",
        "https://storage.example.com/prints?X-Amz-Signature=marked-signature",
        "javascript:alert(1)",
        "https://[::1]/x",
        "https://my_bucket.example.com",
        "https://x.example/;script-src *",
        "https://x.example 'unsafe-inline'",
        "https://x.example\r\nX-Injected: marked",
        "https://x.example/a/../b",
        "https://x.example/a%2Fb",
        "https://*.example.com",
        "*",
        "'self'",
        "data:",
        "",
        long.as_str(),
    ]);
    let kays = enter(&app, "Kay").await;
    logged("");

    // The one that can be named is, and nothing of the others is anywhere in the answer's
    // headers: as a document, and in the answer to a visit.
    for _ in 0..5 {
        let page = document(&app, &kays, "/admin/prints").await;
        page.assert_ok();
        assert_eq!(policy(&page), naming("https://fine.example.com/kept/"));
        let inside = visit(&app, &kays, "/admin/prints").await;
        assert_loads_as_a_document(&inside, "/admin/prints");
        for answer in [&page, &inside] {
            assert!(answer.header("x-injected").is_none());
            for (name, value) in answer.headers() {
                let value = value.to_str().unwrap_or_default();
                assert!(
                    !value.contains("marked") && !value.contains("x.example"),
                    "{name}: {value}"
                );
            }
        }
    }
    // Whoever may load the page may load it as often as they like, and the addresses are the
    // resource's to choose: so no line is written for them at a level a log keeps, and what a
    // developer's log is told has the resource's name and a number in it, and nothing of an address.
    let every = logged("");
    let aloud: Vec<&String> = every
        .iter()
        .filter(|line| !line.starts_with("DEBUG ") && !line.starts_with("TRACE "))
        .collect();
    assert_eq!(aloud, Vec::<&String>::new());
    let notes: Vec<&String> = every.iter().filter(|line| line.contains("can't name")).collect();
    assert_eq!(notes.len(), 10, "{every:?}");
    for note in notes {
        assert!(
            note.starts_with("DEBUG ") && note.contains("resource=\"prints\"") && note.contains("left_out=16"),
            "{note}"
        );
        for part in [
            "marked",
            "example",
            "Amz",
            "javascript",
            "::1",
            "my_bucket",
            "unsafe",
            "Injected",
        ] {
            assert!(!note.contains(part), "{part} in: {note}");
        }
    }

    Ok(())
}

/// Where the framework's limiter would keep a minute for each of the three lines the admin once
/// limited through it, about `prints`: the first sixteen bytes of the SHA-256 of
/// `admin-pictures:refused:prints:said`, of `…:long:…` and of `…:failed:…`.
const MINUTES_OF_THE_LINES: [&str; 3] = [
    "rate_limit:a681e87fd87ed36c04eefc26b494f7bf",
    "rate_limit:a35b06980bf5f119aaacbeb50ed7716b",
    "rate_limit:13092ecd9c6fe021af6eafe51914c710",
];

/// A count kept in the application's cache for a line of the log put that store on the path of
/// the page: with the store away, the page waited for it. Nothing is counted now, so answering
/// a page that has something to leave out reads and writes nothing in the cache.
#[laravel::test(app = create)]
async fn nothing_is_kept_in_the_cache_for_a_page_that_leaves_a_source_out(app: Application) -> laravel::Result<()> {
    let _alone = alone().await;
    people().await?;
    let kays = enter(&app, "Kay").await;
    // (That the keys are the limiter's own: one it has counted is there.)
    let counted = laravel::rate_limit::attempt(
        "admin-pictures:refused:prints:said",
        laravel::rate_limit::Limit::per_minute(1),
    )
    .await?;
    assert!(counted.is_ok());
    assert!(laravel::cache::has(MINUTES_OF_THE_LINES[0]).await?);
    laravel::cache::flush().await?;

    // An address that can't be named, more than fit, and a resource that fails.
    tell(&["https://user:secret@storage.example.com/x"]);
    document(&app, &kays, "/admin/prints").await.assert_ok();
    let long = eleven_long();
    tell(&long.iter().map(String::as_str).collect::<Vec<_>>());
    document(&app, &kays, "/admin/prints").await.assert_ok();
    assert_loads_as_a_document(&visit(&app, &kays, "/admin/prints").await, "/admin/prints");
    FAILS.store(true, Ordering::SeqCst);
    document(&app, &kays, "/admin/prints").await.assert_ok();
    FAILS.store(false, Ordering::SeqCst);
    for minute in MINUTES_OF_THE_LINES {
        assert!(!laravel::cache::has(minute).await?, "{minute} was counted in the cache");
    }

    Ok(())
}

#[laravel::test(app = create)]
async fn a_page_that_names_only_what_can_be_named_writes_no_line(app: Application) -> laravel::Result<()> {
    let _alone = alone().await;
    people().await?;
    tell(&["https://fine.example.com/kept"]);
    let kays = enter(&app, "Kay").await;
    logged("");

    document(&app, &kays, "/admin/prints").await.assert_ok();
    assert_loads_as_a_document(&visit(&app, &kays, "/admin/prints").await, "/admin/prints");
    assert_eq!(logged(""), Vec::<String>::new());

    Ok(())
}

/// Eleven places, each a public address of 292 characters with a folder of 196 behind it, which
/// together would be a policy of 4,275 bytes on every answer.
fn eleven_long() -> Vec<String> {
    (0..11)
        .map(|number| {
            let path = vec![format!("p{number:02}{}", "x".repeat(56)); 8].join("/");
            let folder = format!("rs/f{number:02}{}", "y".repeat(190));

            format!("http://127.0.0.1:9894/{}/{folder}", &path[..270])
        })
        .collect()
}

#[laravel::test(app = create)]
async fn the_picture_sources_of_one_answer_are_held_to_a_length(app: Application) -> laravel::Result<()> {
    let _alone = alone().await;
    people().await?;
    let long = eleven_long();
    assert!(long.iter().all(|address| address.len() > 480), "{}", long[0].len());
    let kays = enter(&app, "Kay").await;
    let sign_in = app.get("/admin/login").await;
    let before = (policy(&sign_in), head_bytes(&sign_in));
    tell(&long.iter().map(String::as_str).collect::<Vec<_>>());
    logged("");

    // The page names the two that fit, and its headers fit the smallest buffer a proxy has,
    // with room to spare.
    let page = document(&app, &kays, "/admin/prints").await;
    page.assert_ok();
    let named = policy(&page);
    assert_eq!(named, naming(&format!("{}/ {}/", long[0], long[1])));
    assert!(named.len() <= PLAIN.len() + ROOM, "{} bytes", named.len());
    assert!(
        head_bytes(&page) < SMALLEST_BUFFER - SPARE,
        "{} bytes",
        head_bytes(&page)
    );
    // Nothing is written for it at a level a log keeps. What a developer's log is told says how
    // many were left out, and for which resource, and nothing of an address.
    let every = logged("");
    let notes: Vec<&String> = every.iter().filter(|line| line.contains("longer")).collect();
    assert_eq!(notes.len(), 1, "{every:?}");
    assert!(
        notes[0].starts_with("DEBUG ") && notes[0].contains("prints") && notes[0].contains("left_out=9"),
        "{}",
        notes[0]
    );
    assert!(!notes[0].contains("9894") && !notes[0].contains("xxxx"), "{}", notes[0]);
    assert_eq!(
        every.iter().filter(|line| !line.starts_with("DEBUG ")).count(),
        0,
        "{every:?}"
    );

    // The same two every time, in whatever order the resource gives its addresses: which
    // pictures show doesn't change from one load to the next.
    for _ in 0..12 {
        assert_eq!(policy(&document(&app, &kays, "/admin/prints").await), named);
    }
    assert_eq!(said_aloud(), Vec::<String>::new());
    // A short one among them is named too: what is left out is what doesn't fit.
    let mut with_a_short_one = long.clone();
    with_a_short_one.push("https://z.example".to_owned());
    tell(&with_a_short_one.iter().map(String::as_str).collect::<Vec<_>>());
    assert_eq!(
        policy(&document(&app, &kays, "/admin/prints").await),
        naming(&format!("{}/ {}/ https://z.example", long[0], long[1]))
    );

    // The sign-in page is what it was, to the byte, whatever a resource names.
    let sign_in = app.get("/admin/login").await;
    assert_eq!((policy(&sign_in), head_bytes(&sign_in)), before);
    assert_eq!(before.0, PLAIN);

    // And the admin says beforehand what fits, judging as an answer does.
    let admin = laravel::resolve::<Admin>().await?;
    let fit = |addresses: &[&str]| admin.pictures_fit(addresses.iter().copied());
    assert_eq!(fit(&[]), Ok(()));
    assert_eq!(fit(&[&long[0], &long[1]]), Ok(()));
    assert_eq!(fit(&[&long[0], &long[1], "https://z.example"]), Ok(()));
    assert_eq!(fit(&[&long[0], &long[1], &long[2]]), Err(Unfit::TooLong));
    // (Asked as the README writes it.)
    assert_eq!(admin.pictures_fit(long.iter().map(String::as_str)), Err(Unfit::TooLong));
    // The same site twice, in any spelling that reads the same, is one source.
    assert_eq!(fit(&[&long[0], &long[1], &long[0], &format!("{}/", long[1])]), Ok(()));
    // To the byte: 1,024 with the space in front of each.
    let exactly = format!(
        "https://a.example/{}",
        "b".repeat(ROOM - "https://a.example/".len() - 2)
    );
    assert_eq!(fit(&[&exactly]), Ok(()));
    assert_eq!(fit(&[&format!("{exactly}b")]), Err(Unfit::TooLong));
    tell(&[&exactly]);
    let full = document(&app, &kays, "/admin/prints").await;
    assert_eq!(policy(&full).len(), PLAIN.len() + ROOM);
    assert!(
        head_bytes(&full) < SMALLEST_BUFFER - SPARE,
        "{} bytes",
        head_bytes(&full)
    );
    tell(&[&format!("{exactly}b")]);
    assert_eq!(policy(&document(&app, &kays, "/admin/prints").await), PLAIN);
    // Such a page names nothing, so a visit to it is drawn inside the open page.
    assert_drawn_inside(&visit(&app, &kays, "/admin/prints").await, "List", "/admin/prints");
    // Room for twelve sources of 84 bytes each, a bucket's address with a folder, and for no
    // thirteenth.
    let buckets = buckets();
    assert!(
        buckets
            .iter()
            .all(|address| address.len() == 83 && admin.pictures_fit([address.as_str()]).is_ok())
    );
    assert_eq!(
        fit(&buckets[..12].iter().map(String::as_str).collect::<Vec<_>>()),
        Ok(())
    );
    assert_eq!(
        fit(&buckets.iter().map(String::as_str).collect::<Vec<_>>()),
        Err(Unfit::TooLong)
    );
    // One that can't be named is said first, with which one and why.
    assert_eq!(
        fit(&[
            &long[0],
            "https://user:secret@storage.example.com/x",
            &long[1],
            &long[2]
        ]),
        Err(Unfit::Unnamed {
            at: 1,
            why: "it names a user"
        })
    );
    assert!(matches!(
        fit(&["https://[::1]/x"]),
        Err(Unfit::Unnamed { at: 0, why }) if why.contains("IPv6")
    ));

    Ok(())
}

/// Thirteen places as a library keeps them: a bucket's address with a folder, 83 bytes each as
/// typed and 84 as a policy names them.
fn buckets() -> Vec<String> {
    (10..23)
        .map(|number| {
            format!(
                "https://bucket-{number}.s3.eu-central-1.amazonaws.com/{}",
                "f".repeat(35)
            )
        })
        .collect()
}

/// One answer names its sources in a fixed order: the application's own, then the library's,
/// then those of the page's own resource. So what `pictures_fit` says of the library's
/// addresses holds on every page that names them, another resource's form included.
#[laravel::test(app = create)]
async fn the_librarys_sources_are_named_before_a_pages_own_on_every_page_that_names_them(
    app: Application,
) -> laravel::Result<()> {
    let _alone = alone().await;
    people().await?;
    let admin = laravel::resolve::<Admin>().await?;
    let (kay, pia, wes) = (
        enter(&app, "Kay").await,
        enter(&app, "Pia").await,
        enter(&app, "Wes").await,
    );
    let buckets = buckets();
    let twelve: Vec<&str> = buckets[..12].iter().map(String::as_str).collect();
    let all_twelve = naming(
        &twelve
            .iter()
            .map(|bucket| format!("{bucket}/"))
            .collect::<Vec<_>>()
            .join(" "),
    );

    // The library's twelve places fit, the admin says.
    assert_eq!(admin.pictures_fit(twelve.iter().copied()), Ok(()));
    tell(&twelve);
    // So the library's own list names twelve of twelve, and so does the form of a resource
    // that names a source of its own beside them: its own is the one that is left out.
    assert_eq!(policy(&document(&app, &kay, "/admin/prints").await), all_twelve);
    assert_eq!(policy(&document(&app, &kay, "/admin/prints/0/edit").await), all_twelve);
    assert_eq!(policy(&document(&app, &pia, "/admin/essays/new").await), all_twelve);
    assert_eq!(policy(&document(&app, &pia, "/admin/maps/new").await), all_twelve);
    // What the admin says of another resource's addresses is that they fit beside the
    // application's own. That holds where the library's files are not shown: on the resource's
    // list, and on its form for someone who may not see the library.
    let maps_own = naming("https://maps.example.com/tiles/");
    assert_eq!(admin.pictures_fit(["https://maps.example.com/tiles"]), Ok(()));
    assert_eq!(policy(&document(&app, &pia, "/admin/maps").await), maps_own);
    assert_eq!(policy(&document(&app, &wes, "/admin/maps/new").await), maps_own);
    // With one place fewer in the library there is room for both.
    tell(&twelve[..11]);
    assert_eq!(
        policy(&document(&app, &pia, "/admin/maps/new").await),
        naming(&format!(
            "{} https://maps.example.com/tiles/",
            twelve[..11]
                .iter()
                .map(|bucket| format!("{bucket}/"))
                .collect::<Vec<_>>()
                .join(" ")
        ))
    );
    // A source that both name is named once, where the library's stands.
    tell(&["https://maps.example.com/tiles", "https://storage.example.com/prints"]);
    assert_eq!(
        policy(&document(&app, &pia, "/admin/maps/new").await),
        naming("https://maps.example.com/tiles/ https://storage.example.com/prints/")
    );

    Ok(())
}

/// A site of 300 bytes, of which an application names five at start: more than one answer names.
fn own(number: usize) -> String {
    format!("https://own-{number}.example.com/{}", "o".repeat(300 - 26))
}

/// What the application was answered when it named its sites at start.
fn answered_at_start() -> std::sync::MutexGuard<'static, Vec<Result<(), String>>> {
    static ANSWERED: Mutex<Vec<Result<(), String>>> = Mutex::new(Vec::new());

    ANSWERED.lock().unwrap_or_else(PoisonError::into_inner)
}

fn with_too_many_of_its_own() -> Application {
    host(true, false)
        .with_services(|app| {
            let mut answered = answered_at_start();
            answered.clear();
            for number in 0..5 {
                answered.push(app.admin().pictures_from(&own(number)));
            }
            // A shorter one after them, and one of those that were taken, named again.
            answered.push(app.admin().pictures_from("https://short.example"));
            answered.push(app.admin().pictures_from(&own(1)));
        })
        .create()
}

/// A source named at start that does not fit beside those already named is refused there and
/// then, with the room and what is taken: whoever names it knows at start, and no answer ever
/// has a source of the application's own to leave out.
#[laravel::test(app = with_too_many_of_its_own)]
async fn a_source_named_at_start_that_does_not_fit_is_refused_at_start(app: Application) -> laravel::Result<()> {
    let _alone = alone().await;
    people().await?;
    assert_eq!(own(0).len(), 300);
    let answered = answered_at_start().clone();
    // Three of 300 bytes fit (each is 301 as a policy names it, and 302 with its space); the
    // fourth and the fifth do not, and are told so; a short one after them fits still, and one
    // that is already named is taken again.
    assert_eq!(answered[..3], [Ok(()), Ok(()), Ok(())], "{answered:?}");
    for (number, refused) in answered[3..5].iter().enumerate() {
        let said = refused.as_ref().expect_err("a site that does not fit was taken");
        assert!(
            said.contains("1024 bytes") && said.contains("take 906") && said.contains("needs 302"),
            "{said}"
        );
        assert!(said.contains(&format!("own-{}", number + 3)), "{said}");
    }
    assert_eq!(answered[5..], [Ok(()), Ok(())], "{answered:?}");
    let kays = enter(&app, "Kay").await;
    logged("");

    // What was taken is in every answer, the sign-in page's included, and nothing else is.
    let four = naming(&format!("{}/ {}/ {}/ https://short.example", own(0), own(1), own(2)));
    let sign_in = app.get("/admin/login").await;
    assert_eq!(policy(&sign_in), four);
    assert!(policy(&sign_in).len() <= PLAIN.len() + ROOM);
    assert!(
        head_bytes(&sign_in) < SMALLEST_BUFFER - SPARE,
        "{}",
        head_bytes(&sign_in)
    );
    // A page's own then get what room is left: a short one is named, a long one is not.
    tell(&["https://storage.example.com/prints", &own(7)]);
    let page = document(&app, &kays, "/admin/prints").await;
    assert_eq!(
        policy(&page),
        four.replace(
            "https://short.example;",
            "https://short.example https://storage.example.com/prints/;"
        )
    );
    assert!(policy(&page).len() <= PLAIN.len() + ROOM);
    // One of the application's own, named by a page again, takes no room twice.
    tell(&[&own(0), &own(1), "https://storage.example.com/prints"]);
    assert_eq!(policy(&document(&app, &kays, "/admin/prints").await), policy(&page));
    let admin = laravel::resolve::<Admin>().await?;
    assert_eq!(admin.pictures_fit([own(0).as_str(), own(1).as_str()]), Ok(()));
    assert_eq!(admin.pictures_fit(["https://storage.example.com/prints"]), Ok(()));
    assert_eq!(admin.pictures_fit([own(7).as_str()]), Err(Unfit::TooLong));
    // Once a page was answered, a site that is not yet named is refused, and one that is named
    // is taken, as before.
    assert!(
        admin
            .pictures_from("https://late.example")
            .is_err_and(|said| said.contains("after its first page was answered"))
    );
    assert_eq!(admin.pictures_from(&own(2)), Ok(()));
    assert_eq!(policy(&app.get("/admin/login").await), four);
    // Nothing of this was left for the log to say while pages were answered.
    assert_eq!(said_aloud(), Vec::<String>::new());

    Ok(())
}

/// A site whose source is `bytes` long as a policy names it.
fn site_of(bytes: usize) -> String {
    // The source is the address and the slash that ends its folder.
    format!(
        "https://a.example/{}",
        "b".repeat(bytes - "https://a.example/".len() - 1)
    )
}

/// What that application was answered at start. It is its own: an application is made before
/// its test takes its turn, so two tests' applications can't share what they were answered.
fn answered_with_the_room_full() -> std::sync::MutexGuard<'static, Vec<Result<(), String>>> {
    static ANSWERED: Mutex<Vec<Result<(), String>>> = Mutex::new(Vec::new());

    ANSWERED.lock().unwrap_or_else(PoisonError::into_inner)
}

fn with_a_site_that_fills_the_room() -> Application {
    host(true, false)
        .with_services(|app| {
            let mut answered = answered_with_the_room_full();
            answered.clear();
            // One byte more than the room has, with the space in front of it; then exactly the
            // room; then anything more.
            answered.push(app.admin().pictures_from(&site_of(ROOM)));
            answered.push(app.admin().pictures_from(&site_of(ROOM - 1)));
            answered.push(app.admin().pictures_from("https://z.example"));
        })
        .create()
}

/// The room is counted at start as an answer counts it: each source with the space in front.
#[laravel::test(app = with_a_site_that_fills_the_room)]
async fn the_room_for_the_applications_own_sources_is_counted_to_the_byte(app: Application) -> laravel::Result<()> {
    let _alone = alone().await;
    let answered = answered_with_the_room_full().clone();
    assert!(
        answered[0]
            .as_ref()
            .is_err_and(|said| said.contains("already named take 0") && said.contains("needs 1025")),
        "{answered:?}"
    );
    assert_eq!(answered[1], Ok(()));
    assert!(
        answered[2]
            .as_ref()
            .is_err_and(|said| said.contains("already named take 1024") && said.contains("needs 18")),
        "{answered:?}"
    );
    let sign_in = app.get("/admin/login").await;
    assert_eq!(policy(&sign_in).len(), PLAIN.len() + ROOM);
    assert_eq!(policy(&sign_in), naming(&format!("{}/", site_of(ROOM - 1))));

    Ok(())
}

fn with_a_policy_of_the_applications_own() -> Application {
    host(true, true).create()
}

#[laravel::test(app = with_a_policy_of_the_applications_own)]
async fn the_policy_has_one_author_whatever_a_layer_inside_writes(app: Application) -> laravel::Result<()> {
    let _alone = alone().await;
    people().await?;
    tell(&["https://storage.example.com/prints"]);
    let kays = enter(&app, "Kay").await;
    let one = |answer: &TestResponse| {
        let all: Vec<String> = answer
            .headers()
            .get_all("content-security-policy")
            .iter()
            .map(|value| value.to_str().unwrap_or_default().to_owned())
            .collect();
        assert_eq!(all.len(), 1, "{all:?}");

        all[0].clone()
    };

    // The application's middleware for the admin wrote two policies onto each of these, and
    // the application's own page a third: what arrives is the admin's, once.
    assert_eq!(one(&app.get("/admin/login").await), PLAIN);
    assert_eq!(one(&document(&app, &kays, "/admin").await), PLAIN);
    let own = document(&app, &kays, "/admin/own-page").await;
    own.assert_ok();
    assert_eq!(own.text(), "a page of the application's own");
    assert_eq!(one(&own), PLAIN);
    assert_eq!(
        one(&document(&app, &kays, "/admin/prints").await),
        naming("https://storage.example.com/prints/")
    );
    let inside = visit(&app, &kays, "/admin/prints").await;
    assert_loads_as_a_document(&inside, "/admin/prints");
    assert_eq!(one(&inside), PLAIN);
    assert_eq!(one(&app.get("/admin/prints").await), PLAIN);

    Ok(())
}

/// A resource that fails when it is asked names nothing, and its page is answered: as a
/// document without its sources, and inside the open page for a visit. The failure is an error
/// line of the request that met it, each time, as any failing request writes one.
#[laravel::test(app = create)]
async fn a_resource_that_fails_names_nothing_and_its_page_is_answered(app: Application) -> laravel::Result<()> {
    let _alone = alone().await;
    people().await?;
    tell(&["https://storage.example.com/prints"]);
    FAILS.store(true, Ordering::SeqCst);
    let (kays, pias) = (enter(&app, "Kay").await, enter(&app, "Pia").await);
    logged("");

    // Its own page, and a form of another resource that shows its files.
    for (session, path) in [(&kays, "/admin/prints"), (&pias, "/admin/essays/new")] {
        let page = document(&app, session, path).await;
        page.assert_ok();
        assert_eq!(policy(&page), PLAIN, "{path}");
    }
    assert_drawn_inside(&visit(&app, &kays, "/admin/prints").await, "List", "/admin/prints");
    assert_drawn_inside(
        &visit(&app, &pias, "/admin/essays/new").await,
        "Edit",
        "/admin/essays/new",
    );
    assert_eq!(asked(), 4);
    // One line for each request that met it.
    let said = logged("failed when it was asked");
    assert_eq!(said.len(), 4, "{said:?}");
    for line in &said {
        assert!(
            line.starts_with("ERROR ") && line.contains("resource=\"prints\""),
            "{line}"
        );
    }

    Ok(())
}
