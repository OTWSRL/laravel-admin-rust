//! The picture sources a page names for its own answer: who is asked and when, what is named
//! and what is left out, how long the header may get, and that nothing of it is kept for the
//! next answer.

mod common;

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use common::*;
use laravel::http::{Middleware, Next};
use laravel::model;
use laravel::prelude::{Request, Response};
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use laravel::time::ToSpan;
use otwdesign_admin::{
    Action, Admin, Attachment, Column, Field, ListQuery, Listing, RegistersAdmin, Resource, Row, Unfit, Uploads, Values,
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
    for counter in [&ASKED, &MAPS_ASKED] {
        counter.store(0, Ordering::SeqCst);
    }
    FAILS.store(false, Ordering::SeqCst);
    *told() = Vec::new();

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
/// Whether the library fails when it is asked.
static FAILS: AtomicBool = AtomicBool::new(false);

fn asked() -> usize {
    ASKED.load(Ordering::SeqCst)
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
        Ok((id == "0").then(|| Values::from([("name".to_owned(), "a.png".to_owned())])))
    }

    async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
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

/// A screen whose form shows the library's files: an attachment field and formatted text.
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

    async fn fields(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
        Ok(vec![
            Field::text("title", "Title"),
            Field::attachment("cover", "Cover"),
            Field::rich_text("body", "Body"),
        ])
    }

    async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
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

    // A visit inside the open page keeps the policy its document came with: nothing is named,
    // and nobody is asked.
    for path in [
        "/admin/prints",
        "/admin/prints?mode=list",
        "/admin/prints/new",
        "/admin/prints/0/edit",
    ] {
        let page = visit(&app, &kays, path).await;
        page.assert_ok();
        assert_eq!(policy(&page), every, "a visit of {path}");
    }
    // Nor for the chooser's rows, which are no document.
    let rows = app.get("/admin/prints/pick").with_cookies_from(&kays).await;
    rows.assert_ok();
    assert_eq!(policy(&rows), every);
    // Nor for a page past the end, which is answered with a redirect.
    document(&app, &kays, "/admin/prints?paged=9").await.assert_redirect();
    // Nor on any other page: the dashboard, another resource's list, the profile, the sign-in
    // page. What the answers before named is in none of them: nothing was kept.
    for path in ["/admin", "/admin/accounts", "/admin/profile"] {
        let page = document(&app, &kays, path).await;
        page.assert_ok();
        assert_eq!(policy(&page), every, "{path}");
    }
    assert_eq!(policy(&app.get("/admin/login").await), every);
    assert_eq!(
        asked(),
        so_far,
        "a visit, the chooser, a redirect or another page asked the resource"
    );

    // Nobody is asked for someone who may not see the page: a guest, and someone signed in
    // without the resource's capability.
    let guests = app.get("/admin/prints").await;
    guests.assert_redirect();
    assert_eq!(policy(&guests), every);
    let sues = enter(&app, "Sue").await;
    for path in ["/admin/prints", "/admin/prints/new", "/admin/prints/0/edit"] {
        let refused = document(&app, &sues, path).await;
        refused.assert_status(403);
        assert_eq!(policy(&refused), every, "{path}");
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

    Ok(())
}

#[laravel::test(app = create)]
async fn a_form_that_shows_the_librarys_files_names_the_librarys_sources(app: Application) -> laravel::Result<()> {
    let _alone = alone().await;
    people().await?;
    tell(&["https://storage.example.com/prints"]);
    let librarys = naming("https://storage.example.com/prints/");
    let (wes, pia, kay) = (
        enter(&app, "Wes").await,
        enter(&app, "Pia").await,
        enter(&app, "Kay").await,
    );

    // An attachment field shows a file of the library to whoever is given the form.
    let form = document(&app, &wes, "/admin/essays/new").await;
    form.assert_ok();
    assert_eq!(policy(&form), librarys);
    assert_eq!(asked(), 1);
    // So does formatted text, which holds the pictures that were put into it: to someone who
    // may not see the library, and so has no "Add Media" button, as to someone who has it.
    let without = document(&app, &wes, "/admin/letters/new").await;
    without.assert_ok();
    assert_eq!(policy(&without), librarys);
    assert_eq!(asked(), 2);
    assert_eq!(policy(&document(&app, &pia, "/admin/letters/new").await), librarys);
    assert_eq!(asked(), 3);
    // (That the two differ in what they are offered: the chooser's address is Pia's alone.)
    let offered =
        async |session| inertia(&app, session, "/admin/letters/new").await["props"]["library"]["pick"].clone();
    assert_eq!(offered(&wes).await, serde_json::Value::Null);
    assert_eq!(offered(&pia).await, "/admin/prints");
    // A visit inside the open page asks nobody.
    assert_eq!(policy(&visit(&app, &pia, "/admin/letters/new").await), PLAIN);
    assert_eq!(policy(&visit(&app, &wes, "/admin/essays/new").await), PLAIN);
    assert_eq!(asked(), 3);
    // A list is no form: the list of a resource that names nothing names nothing.
    assert_eq!(policy(&document(&app, &pia, "/admin/essays").await), PLAIN);
    assert_eq!(asked(), 3);
    // Nor is a form without such a field one that shows the library's files.
    account("Ada", true).await?;
    let plain = document(&app, &enter(&app, "Ada").await, "/admin/users/new").await;
    plain.assert_ok();
    assert_eq!(policy(&plain), PLAIN);
    assert_eq!(asked(), 3);

    // The library's own record has an attachment field too: the library is asked once, not
    // once as the page's resource and once more as the library.
    assert_eq!(policy(&document(&app, &kay, "/admin/prints/0/edit").await), librarys);
    assert_eq!(asked(), 4);

    // A resource with sources of its own, whose form shows the library's files as well: both
    // are asked, each once, and both are named.
    let maps = document(&app, &wes, "/admin/maps/new").await;
    maps.assert_ok();
    assert_eq!(
        policy(&maps),
        naming("https://maps.example.com/tiles/ https://storage.example.com/prints/")
    );
    assert_eq!((asked(), MAPS_ASKED.load(Ordering::SeqCst)), (5, 1));
    // Its list shows nothing of the library: the resource alone is asked.
    assert_eq!(
        policy(&document(&app, &wes, "/admin/maps").await),
        naming("https://maps.example.com/tiles/")
    );
    assert_eq!((asked(), MAPS_ASKED.load(Ordering::SeqCst)), (5, 2));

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
    let wes = enter(&app, "Wes").await;

    let form = document(&app, &wes, "/admin/essays/new").await;
    form.assert_ok();
    assert_eq!(policy(&form), PLAIN);
    assert_eq!(asked(), 0);

    Ok(())
}

#[laravel::test(app = create)]
async fn an_address_a_policy_cant_name_is_left_out_and_the_log_says_so_without_it(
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

    let page = document(&app, &kays, "/admin/prints").await;
    page.assert_ok();
    // The one that can be named is, and nothing of the others is anywhere in the answer's headers.
    assert_eq!(policy(&page), naming("https://fine.example.com/kept/"));
    assert!(page.header("x-injected").is_none());
    for (name, value) in page.headers() {
        let value = value.to_str().unwrap_or_default();
        assert!(
            !value.contains("marked") && !value.contains("x.example"),
            "{name}: {value}"
        );
    }
    // One line says so, with the resource's name and how many, and with nothing of an address.
    let said = logged("can't name");
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].starts_with("WARN "), "{}", said[0]);
    assert!(
        said[0].contains("resource=\"prints\"") && said[0].contains("left_out=16"),
        "{}",
        said[0]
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
        assert!(!said[0].contains(part), "{part} in: {}", said[0]);
    }
    // Loaded again and again, the page is answered the same, and the log is not filled: the
    // line is written once a minute for a resource.
    for _ in 0..5 {
        let again = document(&app, &kays, "/admin/prints").await;
        assert_eq!(policy(&again), naming("https://fine.example.com/kept/"));
    }
    assert_eq!(logged("can't name"), Vec::<String>::new());
    // The minute over, it is written again: once.
    app.travel(61.seconds());
    for _ in 0..3 {
        document(&app, &kays, "/admin/prints").await.assert_ok();
    }
    assert_eq!(logged("can't name").len(), 1);

    Ok(())
}

#[laravel::test(app = create)]
async fn a_line_that_was_written_keeps_no_other_line_from_the_log(app: Application) -> laravel::Result<()> {
    let _alone = alone().await;
    people().await?;
    let (kays, wes) = (enter(&app, "Kay").await, enter(&app, "Wes").await);
    logged("");

    // Three things to say about one resource in one minute: each is said, once.
    tell(&["https://user:secret@storage.example.com/x"]);
    for _ in 0..3 {
        document(&app, &kays, "/admin/prints").await.assert_ok();
    }
    let long = eleven_long();
    tell(&long.iter().map(String::as_str).collect::<Vec<_>>());
    for _ in 0..3 {
        document(&app, &kays, "/admin/prints").await.assert_ok();
    }
    FAILS.store(true, Ordering::SeqCst);
    for _ in 0..3 {
        document(&app, &kays, "/admin/prints").await.assert_ok();
    }
    FAILS.store(false, Ordering::SeqCst);
    let said = logged("Admin:");
    assert_eq!(said.len(), 3, "{said:?}");
    assert!(said[0].contains("can't name"), "{}", said[0]);
    assert!(said[1].contains("longer"), "{}", said[1]);
    assert!(said[2].contains("failed when it was asked"), "{}", said[2]);
    // And what was said of the library's own page keeps nothing of another resource's page
    // from the log: the form of a resource whose page is too long with the library's sources.
    document(&app, &wes, "/admin/maps/new").await.assert_ok();
    let said = logged("longer");
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains("maps"), "{}", said[0]);

    Ok(())
}

/// Where the framework's limiter keeps the minute of the line "can't name" about `prints`: the
/// first sixteen bytes of the SHA-256 of the admin's key `admin-pictures:refused:prints:said`.
const MINUTE_OF_THE_LINE: &str = "rate_limit:a681e87fd87ed36c04eefc26b494f7bf";

#[laravel::test(app = create)]
async fn a_minute_that_cant_be_read_silences_no_line_and_fails_no_page(app: Application) -> laravel::Result<()> {
    let _alone = alone().await;
    people().await?;
    // The cache holds, where the minute is kept, something that is no time: reading it fails.
    laravel::cache::put(MINUTE_OF_THE_LINE, "not a time", 1.hours()).await?;
    assert!(
        laravel::rate_limit::check(
            "admin-pictures:refused:prints:said",
            laravel::rate_limit::Limit::per_minute(1)
        )
        .await
        .is_err(),
        "the minute of this test can be read"
    );
    tell(&[
        "https://fine.example.com/kept",
        "https://user:secret@storage.example.com/x",
    ]);
    let kays = enter(&app, "Kay").await;
    logged("");

    for _ in 0..3 {
        let page = document(&app, &kays, "/admin/prints").await;
        page.assert_ok();
        assert_eq!(policy(&page), naming("https://fine.example.com/kept/"));
    }
    assert_eq!(logged("can't name").len(), 3);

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
    assert_eq!(logged("Admin:"), Vec::<String>::new());

    Ok(())
}

/// The eleven places of the review's probe (`p09_header.py`): each a public address of 292
/// characters with a folder of 196 behind it, which together were a policy of 4,275 bytes on
/// every answer.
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
    // The log says how many were left out, and for which resource, and nothing of an address.
    let said = logged("longer");
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(
        said[0].starts_with("WARN ") && said[0].contains("prints") && said[0].contains("left_out=9"),
        "{}",
        said[0]
    );
    assert!(!said[0].contains("9894") && !said[0].contains("xxxx"), "{}", said[0]);

    // The same two every time, in whatever order the resource gives its addresses: which
    // pictures show doesn't change from one load to the next. And the line is not written
    // again within its minute.
    for _ in 0..12 {
        assert_eq!(policy(&document(&app, &kays, "/admin/prints").await), named);
    }
    assert_eq!(logged("longer"), Vec::<String>::new());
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
    // Room for twelve sources of 84 bytes each, a bucket's address with a folder, and for no
    // thirteenth.
    let buckets: Vec<String> = (10..23)
        .map(|number| {
            format!(
                "https://bucket-{number}.s3.eu-central-1.amazonaws.com/{}",
                "f".repeat(35)
            )
        })
        .collect();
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

/// A site of 300 bytes, of which an application names five at start: more than one answer names.
fn own(number: usize) -> String {
    format!("https://own-{number}.example.com/{}", "o".repeat(300 - 26))
}

fn with_too_many_of_its_own() -> Application {
    host(true, false)
        .with_services(|app| {
            for number in 0..5 {
                app.admin().pictures_from(&own(number)).unwrap();
            }
        })
        .create()
}

#[laravel::test(app = with_too_many_of_its_own)]
async fn the_applications_own_sources_are_held_to_the_same_length(app: Application) -> laravel::Result<()> {
    let _alone = alone().await;
    people().await?;
    assert_eq!(own(0).len(), 300);
    let kays = enter(&app, "Kay").await;

    // Three of the five fit, on every answer, the sign-in page's included.
    let three = naming(&format!("{}/ {}/ {}/", own(0), own(1), own(2)));
    let sign_in = app.get("/admin/login").await;
    assert_eq!(policy(&sign_in), three);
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
        three.replace(
            &format!("{}/;", own(2)),
            &format!("{}/ https://storage.example.com/prints/;", own(2))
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
    // The log said once that two of the application's own are in no policy.
    let said = logged("pictures_from");
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(
        said[0].starts_with("WARN ") && said[0].contains("left_out=2"),
        "{}",
        said[0]
    );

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
    assert_eq!(one(&visit(&app, &kays, "/admin/prints").await), PLAIN);
    assert_eq!(one(&app.get("/admin/prints").await), PLAIN);

    Ok(())
}

#[laravel::test(app = create)]
async fn a_resource_that_fails_names_nothing_and_its_page_is_answered(app: Application) -> laravel::Result<()> {
    let _alone = alone().await;
    people().await?;
    tell(&["https://storage.example.com/prints"]);
    FAILS.store(true, Ordering::SeqCst);
    let (kays, wes) = (enter(&app, "Kay").await, enter(&app, "Wes").await);
    logged("");

    // Its own page, and a form of another resource that shows its files.
    for (session, path) in [(&kays, "/admin/prints"), (&wes, "/admin/essays/new")] {
        let page = document(&app, session, path).await;
        page.assert_ok();
        assert_eq!(policy(&page), PLAIN, "{path}");
    }
    assert_eq!(asked(), 2);
    // Said once for the resource, not once for every page that asked it.
    let said = logged("failed when it was asked");
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(
        said[0].starts_with("ERROR ") && said[0].contains("resource=\"prints\""),
        "{}",
        said[0]
    );

    Ok(())
}
