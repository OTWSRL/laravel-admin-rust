//! What a request with a file in it makes a copy read, keep and hand on: a form with a file is
//! read only for a request that proves where it comes from, each resource's uploads up to that
//! resource's own limit, and only for someone who may add there, asked again once the body has
//! arrived.
//!
//! The requests here are made by hand and sent to the application without a socket, with a body
//! that arrives piece by piece. A test counts what was pulled from the body and looks into the
//! temporary folder while the body's end is still held back: a status alone says nothing of what
//! was read before it.

mod common;
#[path = "common/step.rs"]
mod step;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::convert::Infallible;
use std::future::Future;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use common::*;
use futures_util::StreamExt;
use laravel::http::middleware::LimitUploads;
use laravel::http::{HeaderMap, Middleware, Next, UploadedFile};
use laravel::prelude::{Request, Response};
use laravel::testing::prelude::*;
use laravel::testing::{TestRequest, TestResponse};
use laravel_http::axum::body::{Body, Bytes};
use laravel_http::axum::extract::ConnectInfo;
use laravel_http::axum::http;
use otwdesign_admin::{
    Action, Column, Invalid, ListQuery, Listing, RegistersAdmin, Resource, Row, UploadPlace, Uploads,
};
use spatie_permission::{HasRoles, PermissionRegistrar};
use step::{CODE, RIGHT, Step, marked};
use tower::ServiceExt;
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Metadata, Subscriber};

/// The largest film taken, and the largest stamp: two resources whose limits lie far apart.
const FILM: u64 = 50_000_000;
const STAMP: u64 = 50_000;

/// How much of a body the framework's own check may look at, in memory, for a token among the
/// fields in front of the first file: 64 kB, and the piece that crossed it.
const PEEKED: usize = 2 * PIECE;

/// The size of the pieces a body arrives in.
const PIECE: usize = 64 * 1024;

/// The temporary folder of this test binary, and of nothing else: the framework writes a form's
/// files there as they arrive.
fn temporary() -> &'static Path {
    static FOLDER: OnceLock<PathBuf> = OnceLock::new();
    FOLDER.get_or_init(|| {
        let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join("admin-uploads");
        std::fs::create_dir_all(&folder).expect("the tests' temporary folder");
        // What a run that was stopped left behind.
        for (path, _) in files_in(&folder) {
            let _ = std::fs::remove_file(path);
        }
        match tempfile::env::override_temp_dir(&folder) {
            Ok(()) => folder,
            Err(already) => already,
        }
    })
}

/// The files the framework has written for forms on their way, with their sizes.
fn files_in(folder: &Path) -> Vec<(PathBuf, u64)> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Vec::new();
    };

    entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().starts_with("laravel-upload-"))
        .map(|entry| {
            let size = entry.metadata().map_or(0, |metadata| metadata.len());
            (entry.path(), size)
        })
        .collect()
}

/// The same once it has stopped growing. The last piece a held upload was asked for before the one it
/// holds back may still be on its way from the framework's writer to the file: seen once in the whole
/// script on MySQL, where the folder grew by 1,184 bytes under a test that counts it.
async fn on_disk_when_settled() -> (usize, u64) {
    let mut last = on_disk();
    loop {
        laravel::task::sleep(100.milliseconds()).await;
        let now = on_disk();
        if now == last {
            return now;
        }
        last = now;
    }
}

/// How many files lie in the temporary folder, and their bytes together.
fn on_disk() -> (usize, u64) {
    let files = files_in(temporary());

    (files.len(), files.iter().map(|(_, size)| size).sum())
}

/// The tests of this file run one at a time: each looks into the one temporary folder.
async fn alone() -> tokio::sync::MutexGuard<'static, ()> {
    static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let guard = ONE.lock().await;
    assert_eq!(on_disk(), (0, 0), "the temporary folder is empty between tests");

    guard
}

/// Every line the admin logged in this test binary: where it was written, and then its own
/// `field=value` pairs.
///
/// The framework's own log starts a line with the request it was written in
/// (`request{id=… method=… path=… route=…}:`), which it takes from the context of the task that
/// writes the line, and then names each span the line was written in. So does this one, from
/// the same two places, since a line is what a reader of the log gets and not its fields alone.
static LINES: Mutex<Vec<String>> = Mutex::new(Vec::new());

struct Log;

thread_local! {
    /// The spans this thread is in, by name.
    static IN: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
}

/// The names of the spans made in this test binary, by the number each was given.
static SPANS: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

struct Line<'a>(&'a mut String);

impl Visit for Line<'_> {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        use std::fmt::Write as _;
        let _ = write!(self.0, "{}={value:?} ", field.name());
    }
}

impl Subscriber for Log {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.is_span() || metadata.target().starts_with("otwdesign_admin")
    }

    fn new_span(&self, span: &Attributes<'_>) -> Id {
        let mut spans = SPANS.lock().unwrap_or_else(PoisonError::into_inner);
        spans.push(span.metadata().name());

        Id::from_u64(spans.len() as u64)
    }

    fn record(&self, _: &Id, _: &Record<'_>) {}

    fn record_follows_from(&self, _: &Id, _: &Id) {}

    fn event(&self, event: &Event<'_>) {
        let mut line = String::new();
        if laravel::context::Context::current().is_some_and(|context| context.is_request()) {
            line.push_str("request{…}: ");
        }
        if event.is_contextual() {
            IN.with(|within| {
                for span in within.borrow().iter() {
                    line.push_str(span);
                    line.push_str(": ");
                }
            });
        }
        event.record(&mut Line(&mut line));
        LINES.lock().unwrap_or_else(PoisonError::into_inner).push(line);
    }

    fn enter(&self, span: &Id) {
        let spans = SPANS.lock().unwrap_or_else(PoisonError::into_inner);
        let name = usize::try_from(span.into_u64())
            .ok()
            .and_then(|number| spans.get(number - 1).copied())
            .unwrap_or("?");
        IN.with(|within| within.borrow_mut().push(name));
    }

    fn exit(&self, _: &Id) {
        IN.with(|within| within.borrow_mut().pop());
    }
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

/// What the test's resources were handed, for the application of the running test.
#[derive(Clone, Default)]
struct Handed(Arc<Mutex<Vec<String>>>, Kept);

/// What a resource holds on to after its request is over, as one does whose work outlives it.
#[derive(Clone, Default)]
struct Kept {
    places: Arc<Mutex<Vec<UploadPlace>>>,
    /// Told when a resource has begun to take its time over a file.
    slow: Arc<tokio::sync::Notify>,
    /// Told by a test when the slow part of a resource's work on a file is over.
    stored: Arc<tokio::sync::Notify>,
    /// Set when the attic has stopped taking uploads.
    shut: Arc<std::sync::atomic::AtomicBool>,
}

impl Handed {
    fn names(&self) -> Vec<String> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Lets go of the places the resources kept.
    fn let_go(&self) {
        self.1.places.lock().unwrap_or_else(PoisonError::into_inner).clear();
    }
}

thread_local! {
    /// A test runs on one thread, and makes its application there.
    static HANDED: RefCell<Option<Handed>> = const { RefCell::new(None) };
}

fn handed() -> Handed {
    HANDED.with(|handed| handed.borrow().clone().expect("the test's application was made"))
}

/// A resource that takes uploads up to `largest` bytes from whoever holds `capability`.
#[derive(Clone)]
struct Shelf {
    slug: &'static str,
    capability: &'static str,
    largest: Option<u64>,
    /// Whether the screen is one that asks for the password again.
    confirms: bool,
    handed: Handed,
}

impl Resource for Shelf {
    fn slug(&self) -> &str {
        self.slug
    }

    fn label(&self) -> &str {
        self.slug
    }

    fn capability(&self, _: Action<'_>) -> &str {
        self.capability
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("name", "Name")]
    }

    fn uploads(&self) -> Option<Uploads> {
        // The attic takes uploads until it is shut, which a test does while one is on its way.
        if self.slug == "attic" && self.handed.1.shut.load(Ordering::SeqCst) {
            return None;
        }
        self.largest.map(Uploads::new)
    }

    fn confirms_password(&self) -> bool {
        self.confirms
    }

    async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
        Ok(Listing::default())
    }

    async fn upload(&self, request: &Request, file: &UploadedFile) -> laravel::Result<Result<Row, Invalid>> {
        let sent = file.client_name();
        if sent.ends_with(".exe") {
            return Ok(Err(Invalid::form("Programs are not taken here.")));
        }
        // A file the resource takes ten minutes over: longer than an upload's handler is given.
        if sent.starts_with("slow-") {
            self.handed.1.slow.notify_one();
            tokio::time::sleep(std::time::Duration::from_secs(600)).await;
        }
        // A file the resource takes forty seconds over: longer than a page's handler is given,
        // and well inside what an upload's is.
        if sent.starts_with("unhurried-") {
            self.handed.1.slow.notify_one();
            tokio::time::sleep(std::time::Duration::from_secs(40)).await;
        }
        // A file the resource does as the README tells a package to: the slow part first (here
        // it lasts until the test says so), then who is sending, as they are now, and then
        // the change, right behind the look.
        if sent.starts_with("stored-first-") {
            self.handed.1.slow.notify_one();
            self.handed.1.stored.notified().await;
            let Some(arrived) = otwdesign_admin::Access::of(request) else {
                laravel::abort!(403);
            };
            if !arrived.now::<Account>().await?.can(self.capability).await? {
                laravel::abort!(403);
            }
        }
        // A file the resource writes a line of the log about, from inside its request.
        if sent.starts_with("noted-") {
            tracing::warn!(target: "otwdesign_admin::tests", "a line a resource wrote while it had a file");
        }
        // A file the resource goes on holding after the request: it keeps the upload's place.
        if sent.starts_with("keep-") {
            let place = UploadPlace::of(request).expect("an upload has a place");
            let mut places = self.handed.1.places.lock().unwrap_or_else(PoisonError::into_inner);
            places.push(place);
        }
        let name = format!("{}/{}", self.slug, sent);
        let mut handed = self.handed.0.lock().unwrap_or_else(PoisonError::into_inner);
        handed.push(name.clone());

        Ok(Ok(Row::new(handed.len()).cell("name", name)))
    }
}

/// The page of the application's own that takes a file, as the README writes it. By the time
/// its first line runs, the framework has read the form, so it asks who is sending once more.
async fn import(request: Request) -> laravel::Result<&'static str> {
    let Some(arrived) = otwdesign_admin::Access::of(&request) else {
        laravel::abort!(403);
    };
    if !arrived.now::<Account>().await?.can("import_reports").await? {
        laravel::abort!(403);
    }

    Ok("Imported.")
}

async fn own_page() -> &'static str {
    "The application's own."
}

fn host(handed: Handed) -> laravel::foundation::ApplicationBuilder {
    host_of(handed, otwdesign_admin::service_provider::<Account>())
}

fn host_of(
    handed: Handed,
    the_admin: otwdesign_admin::AdminServiceProvider<Account>,
) -> laravel::foundation::ApplicationBuilder {
    base()
        .with_auth(|auth, _| {
            auth.session::<laravel::model::Users<Account>>();
        })
        .with_providers(|providers| {
            providers.add(the_admin);
        })
        .with_services(move |app| {
            let admin = app.admin();
            for (name, label) in [
                ("add_films", "Add films"),
                ("add_stamps", "Add stamps"),
                ("add_deeds", "Add deeds"),
                ("write_papers", "Write papers"),
                ("import_reports", "Import reports"),
            ] {
                admin.capability(name, label);
            }
            let shelf = |slug, capability, largest| Shelf {
                slug,
                capability,
                largest,
                confirms: slug == "deeds",
                handed: handed.clone(),
            };
            admin.resource(shelf("films", "add_films", Some(FILM)));
            admin.resource(shelf("stamps", "add_stamps", Some(STAMP)));
            admin.resource(shelf("papers", "write_papers", None));
            // A screen that takes uploads and asks for the password again.
            admin.resource(shelf("deeds", "add_deeds", Some(FILM)));
            // A screen that can stop taking uploads while one is on its way.
            admin.resource(shelf("attic", "add_films", Some(FILM)));
            admin.routes(|route| {
                // As the README writes it, line for line.
                otwdesign_admin::takes_files(route.post("/reports/import", import), 5, "import_reports");
                // A page of the application's own at an address shaped like an upload's.
                route.post("/reports/upload", own_page);
                // A page that names a limit for forms with files and was not made to take them.
                route
                    .post("/reports/bare", own_page)
                    .middleware(LimitUploads::megabytes(5));
                // Pages that name no limit, one for each method.
                route.get("/reports", own_page);
                route.put("/reports/kept", own_page);
                route.patch("/reports/kept", own_page);
                route.delete("/reports/kept", own_page);
            });
        })
}

fn create() -> Application {
    temporary();
    keep_the_log();
    let handed = Handed::default();
    HANDED.with(|made| *made.borrow_mut() = Some(handed.clone()));

    host(handed).create()
}

/// The same application with one place for an upload on its way: a place that isn't given
/// back shows at the very next upload.
fn create_with_one_place() -> Application {
    temporary();
    let handed = Handed::default();
    HANDED.with(|made| *made.borrow_mut() = Some(handed.clone()));

    host(handed).with_env("ADMIN_UPLOADS_AT_ONCE", "1").create()
}

/// The same application on sessions kept in the database, where ending one can be seen.
fn create_on_database_sessions() -> Application {
    temporary();
    let handed = Handed::default();
    HANDED.with(|made| *made.borrow_mut() = Some(handed.clone()));

    host(handed).with_env("SESSION_DRIVER", "database").create()
}

/// The same application with the README's lines for a body anyone may send: 64 kB everywhere,
/// said in front of everything the framework does itself.
fn create_with_a_limit_on_every_body() -> Application {
    temporary();
    let handed = Handed::default();
    HANDED.with(|made| *made.borrow_mut() = Some(handed.clone()));

    host(handed)
        .with_middleware(|middleware, _| {
            middleware.prepend(laravel::http::middleware::LimitBody::bytes(64 * 1024));
        })
        .create()
}

async fn people() -> laravel::Result<()> {
    role_with("director", &["access_admin", "add_films", "add_stamps"]).await?;
    role_with("collector", &["access_admin", "add_stamps"]).await?;
    account_as("Dee", "director").await?;
    account_as("Cole", "collector").await?;
    account_as("Sue", "subscriber").await?;

    Ok(())
}

/// A form with one file of `file` bytes in it, in the pieces it arrives in.
struct Form {
    pieces: Vec<Bytes>,
    length: usize,
}

const BOUNDARY: &str = "the-tests-own-boundary";

fn form_with(fields: &[(&str, &str)], name: &str, file: usize) -> Form {
    let mut head = String::new();
    for (key, value) in fields {
        head.push_str(&format!(
            "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"{key}\"\r\n\r\n{value}\r\n"
        ));
    }
    head.push_str(&format!(
        "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\nContent-Type: \
         application/octet-stream\r\n\r\n"
    ));
    let filler = Bytes::from(vec![b'a'; PIECE]);
    let mut pieces = vec![Bytes::from(head)];
    let mut left = file;
    while left > 0 {
        let take = left.min(PIECE);
        pieces.push(filler.slice(..take));
        left -= take;
    }
    pieces.push(Bytes::from(format!("\r\n--{BOUNDARY}--\r\n")));
    let length = pieces.iter().map(Bytes::len).sum();

    Form { pieces, length }
}

fn form(file: usize) -> Form {
    form_with(&[], "a.bin", file)
}

/// A form with no file in it at all: one field of `text` bytes, which a reader keeps in memory.
fn all_text(text: usize) -> Form {
    let head = format!("--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"note\"\r\n\r\n");
    let filler = Bytes::from(vec![b'a'; PIECE]);
    let mut pieces = vec![Bytes::from(head)];
    let mut left = text;
    while left > 0 {
        let take = left.min(PIECE);
        pieces.push(filler.slice(..take));
        left -= take;
    }
    pieces.push(Bytes::from(format!("\r\n--{BOUNDARY}--\r\n")));
    let length = pieces.iter().map(Bytes::len).sum();

    Form { pieces, length }
}

/// A request made by hand: nothing is added to it that it doesn't name.
struct Wire {
    method: &'static str,
    path: String,
    headers: Vec<(String, Vec<u8>)>,
    form: Form,
    /// Whether the body's length is declared, as a browser declares it.
    declared: bool,
}

impl Wire {
    fn post(path: &str, form: Form) -> Self {
        Self {
            method: "POST",
            path: path.to_owned(),
            headers: vec![(
                "content-type".to_owned(),
                format!("multipart/form-data; boundary={BOUNDARY}").into_bytes(),
            )],
            form,
            declared: true,
        }
    }

    fn header(mut self, name: &str, value: impl AsRef<[u8]>) -> Self {
        self.headers.push((name.to_owned(), value.as_ref().to_vec()));
        self
    }

    /// Takes the headers of this name away, the content type the request was made with included.
    fn without(mut self, name: &str) -> Self {
        self.headers.retain(|(known, _)| known != name);
        self
    }

    fn undeclared(mut self) -> Self {
        self.declared = false;
        self
    }

    /// The cookies a browser holds after `response`, sent as it would send them.
    fn cookies(self, response: &TestResponse) -> Self {
        let cookies = cookies_of(response);

        self.header("cookie", cookies)
    }
}

/// What a browser keeps of `response`'s cookies: each as it was set, encrypted.
fn cookies_of(response: &TestResponse) -> String {
    let set: Vec<String> = response
        .headers()
        .get_all("set-cookie")
        .iter()
        .filter_map(|value| value.to_str().ok())
        .filter_map(|value| value.split(';').next())
        .map(str::to_owned)
        .collect();
    assert!(!set.is_empty(), "the response set no cookie");

    set.join("; ")
}

/// The token the admin's page sends in `X-XSRF-TOKEN`: the cookie of that name, decoded as a
/// script decodes it.
fn xsrf_of(response: &TestResponse) -> String {
    let cookies = cookies_of(response);
    let raw = cookies
        .split("; ")
        .find_map(|pair| pair.strip_prefix("XSRF-TOKEN="))
        .expect("the response set the token's cookie");

    percent_encoding::percent_decode_str(raw)
        .decode_utf8()
        .expect("the token's cookie is text")
        .into_owned()
}

/// The session's own token, as a page's markup may carry it for `X-CSRF-TOKEN`.
fn csrf_of(response: &TestResponse) -> String {
    response
        .session("_token")
        .and_then(|token| token.as_str())
        .expect("the session has a token")
        .to_owned()
}

/// What a request made by hand was answered, and what it made the copy read.
struct Answered {
    status: u16,
    headers: HeaderMap,
    body: String,
    /// The bytes pulled from the request's body.
    pulled: usize,
    /// The size of the body's first piece: the form's opening lines, up to where its file begins.
    first: usize,
    /// The files in the temporary folder, and their bytes, when the body's last piece was asked
    /// for. `None` when it never was.
    kept: Option<(usize, u64)>,
}

impl Answered {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|value| value.to_str().ok())
    }

    /// Nothing of the body was pulled but its first piece, and nothing of it was kept anywhere.
    ///
    /// The first piece is the framework's own to take, before it has chosen a route and so
    /// before anything of the admin's runs: it looks at the fields in front of a form's first
    /// file, in memory, for the method a form may name. A test below shows that this look and
    /// nothing else takes it.
    #[track_caller]
    fn assert_unread(&self, what: &str) {
        assert!(
            self.pulled <= self.first && self.kept.is_none(),
            "{what}: answered {} after pulling {} bytes of the body, whose first piece is {}; in the temporary \
             folder when the last piece was asked for: {:?}",
            self.status,
            self.pulled,
            self.first,
            self.kept
        );
    }
}

/// A request on its way. Its body's last piece can be held back, as a sender holds it back who
/// wants the copy to wait: the request is then answered only once the test lets the piece go.
struct Flight {
    answer: Pin<Box<dyn Future<Output = (http::response::Parts, Bytes)>>>,
    /// Told when the body's last piece is asked for.
    asked: tokio::sync::oneshot::Receiver<()>,
    /// Lets the last piece go.
    release: Option<tokio::sync::oneshot::Sender<()>>,
    answered: Option<(http::response::Parts, Bytes)>,
    pulled: Arc<AtomicUsize>,
    kept: Arc<Mutex<Option<(usize, u64)>>>,
    first: usize,
}

impl Flight {
    /// Starts the request. The application has started by then: see [`started`].
    fn launch(app: &Application, wire: Wire, hold: bool) -> Self {
        let origin = app.config().app.url.trim_end_matches('/').to_owned();
        let host = origin.split("://").nth(1).unwrap_or("localhost").to_owned();
        let mut request = http::Request::builder()
            .method(wire.method)
            .uri(format!("{origin}{}", wire.path))
            .header("host", host);
        for (name, value) in &wire.headers {
            request = request.header(name.as_str(), value.as_slice());
        }
        if wire.declared {
            request = request.header("content-length", wire.form.length);
        }
        let pulled = Arc::new(AtomicUsize::new(0));
        let kept = Arc::new(Mutex::new(None));
        let first = wire.form.pieces[0].len();
        let mut pieces = wire.form.pieces;
        let last = pieces.pop().expect("a form has an end");
        let (tell, asked) = tokio::sync::oneshot::channel();
        let (release, held) = tokio::sync::oneshot::channel::<()>();
        let counted = Arc::clone(&pulled);
        let before = futures_util::stream::iter(pieces).map(move |piece| {
            counted.fetch_add(piece.len(), Ordering::SeqCst);

            Ok::<_, Infallible>(piece)
        });
        let (counted, looked) = (Arc::clone(&pulled), Arc::clone(&kept));
        let end = futures_util::stream::once(async move {
            let _ = tell.send(());
            if hold {
                // Let go by the test, or by the test giving the request up.
                let _ = held.await;
            }
            // Everything but the end has been taken: what was written of it is there now.
            *looked.lock().unwrap_or_else(PoisonError::into_inner) = Some(on_disk());
            counted.fetch_add(last.len(), Ordering::SeqCst);

            Ok::<_, Infallible>(last)
        });
        let mut request = request
            .body(Body::from_stream(before.chain(end)))
            .expect("the request is well formed");
        request
            .extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 0))));
        let router = app.clone().into_router();
        let answer = Box::pin(async move {
            let response = router.oneshot(request).await.unwrap_or_else(|never| match never {});
            let (parts, body) = response.into_parts();
            let body = laravel_http::axum::body::to_bytes(body, usize::MAX)
                .await
                .expect("the answer can be read");

            (parts, body)
        });

        Self {
            answer,
            asked,
            release: Some(release),
            answered: None,
            pulled,
            kept,
            first,
        }
    }

    /// Carries the request on until its body's last piece is asked for. `false` when it was
    /// answered before that.
    async fn until_held(&mut self) -> bool {
        match futures_util::future::select(&mut self.asked, &mut self.answer).await {
            futures_util::future::Either::Left(_) => true,
            futures_util::future::Either::Right((answered, _)) => {
                self.answered = Some(answered);
                false
            }
        }
    }

    /// Whether the application still holds the request's body: it has not let go of it, as it
    /// does when it has answered and when the request is given up. The body's own count is
    /// what is looked at: the body holds it for as long as the body is anyone's.
    fn open(&self) -> bool {
        Arc::strong_count(&self.pulled) > 1
    }

    /// Lets the last piece go and waits for the answer.
    async fn finish(mut self) -> Answered {
        if let Some(release) = self.release.take() {
            let _ = release.send(());
        }
        let (parts, body) = match self.answered.take() {
            Some(answered) => answered,
            None => self.answer.await,
        };

        Answered {
            status: parts.status.as_u16(),
            headers: parts.headers,
            body: String::from_utf8_lossy(&body).into_owned(),
            pulled: self.pulled.load(Ordering::SeqCst),
            first: self.first,
            kept: *self.kept.lock().unwrap_or_else(PoisonError::into_inner),
        }
    }
}

/// The application, started: a request made by hand doesn't start it.
async fn started(app: &Application) -> &Application {
    app.boot().await.expect("the application starts");

    app
}

async fn send(app: &Application, wire: Wire) -> Answered {
    Flight::launch(started(app).await, wire, false).finish().await
}

/// Sends the request, holds its body's last piece back while `meanwhile` runs, lets it go, and
/// returns the answer: what a sender does who makes a copy wait in the middle of an upload.
async fn send_while(app: &Application, wire: Wire, meanwhile: impl AsyncFnOnce() -> laravel::Result<()>) -> Answered {
    let mut flight = Flight::launch(started(app).await, wire, true);
    assert!(
        flight.until_held().await,
        "the request was answered before its body's end was asked for"
    );
    meanwhile().await.expect("what happens meanwhile");

    flight.finish().await
}

/// A 9 MB form: more than any address but the films' may take, and less than the films' limit.
fn nine_megabytes() -> Form {
    form(9_000_000)
}

/// The helper itself counts: a form sent the honest way is pulled whole and its file is in the
/// temporary folder while its end is on the way. Without this, "nothing was pulled" could be a
/// body nobody ever counts.
#[laravel::test(app = create)]
async fn the_tests_own_count_sees_a_form_that_is_read(app: Application) -> laravel::Result<()> {
    let _one = alone().await;
    people().await?;
    let dees = enter(&app, "Dee").await;

    let sent = form(3_000_000);
    let length = sent.length;
    let taken = send(
        &app,
        Wire::post("/admin/films/upload", sent)
            .cookies(&dees)
            .header("sec-fetch-site", "same-origin"),
    )
    .await;
    assert_eq!(taken.status, 201, "{}", taken.body);
    assert_eq!(taken.pulled, length);
    let (files, bytes) = taken.kept.expect("the last piece was asked for");
    assert_eq!(files, 1, "one file was being written");
    assert!(bytes > 2_000_000, "{bytes} bytes of it were there");
    assert_eq!(handed().names(), ["films/a.bin"]);
    assert_eq!(on_disk(), (0, 0), "the file is gone with its request");

    Ok(())
}

/// A plain form with no file in it, of a megabyte, from anyone, to any address: how much of it
/// was pulled.
async fn pulled_of_a_plain_form(app: &Application, path: &str) -> usize {
    let wire = Wire::post(path, form(1_000_000))
        .without("content-type")
        .header("content-type", "application/x-www-form-urlencoded");

    send(app, wire).await.pulled
}

/// The framework looks into a plain form for the method it names before it has chosen a route,
/// and reads all of it for that, up to its limit on a body (2 MB): at every address, the admin's
/// and everyone else's, before anything of the admin's runs. When this test fails, a release of
/// the framework has stopped, and the README's lines for it can go.
#[laravel::test(app = create)]
async fn a_plain_form_is_read_by_the_framework_before_a_route_is_chosen(app: Application) -> laravel::Result<()> {
    let _one = alone().await;
    people().await?;
    for path in ["/nobodys-address", "/admin/login"] {
        assert!(pulled_of_a_plain_form(&app, path).await >= 1_000_000, "{path}");
    }

    Ok(())
}

/// An application that names a limit of its own in front of the framework's look has none of
/// such a form read, at any address.
#[laravel::test(app = create_with_a_limit_on_every_body)]
async fn an_application_that_limits_every_body_has_no_long_form_read_before_a_route_is_chosen(
    app: Application,
) -> laravel::Result<()> {
    let _one = alone().await;
    people().await?;
    for path in [
        "/nobodys-address",
        "/admin/login",
        "/admin/films/upload",
        "/admin/films",
    ] {
        assert_eq!(pulled_of_a_plain_form(&app, path).await, 0, "{path}");
    }

    Ok(())
}

/// What an unproven form is answered at an upload's address: its refusal, or, where the path ends
/// in a slash, that there is no such address.
fn refusal_at(path: &str) -> u16 {
    let path = path.split('?').next().unwrap_or(path);

    if path.ends_with('/') { 404 } else { 403 }
}

/// A header that is there is not a header that is right. A stranger's form with a token header
/// of any content, to any address under the admin, is refused with nothing of it read: the
/// framework's own check, handed such a header, would read the whole form to look for a token
/// among its fields.
#[laravel::test(app = create)]
async fn a_strangers_form_with_a_made_up_token_is_refused_with_nothing_read(app: Application) -> laravel::Result<()> {
    let _one = alone().await;
    people().await?;
    // A guest who has been given a session, as anyone is who asks for the sign-in page.
    let guest = app.get("/admin/login").await;
    guest.assert_ok();

    for path in [
        // A resource that takes uploads, one that takes none, and no resource at all.
        "/admin/films/upload",
        "/admin/papers/upload",
        "/admin/nothing/upload",
        // Spellings the router serves as the address for uploads. The admin serves an address
        // under one spelling, so the ones with a slash after it are no address of its: `404`,
        // in front of everything else.
        "/admin/films/upload/",
        "/admin/films/upload//",
        "/admin/films/upload/?x=1",
        "/admin/films/upload?x=1",
    ] {
        for token in ["x-xsrf-token", "x-csrf-token"] {
            for with_cookie in [false, true] {
                let mut wire = Wire::post(path, nine_megabytes()).header(token, "x");
                if with_cookie {
                    wire = wire.cookies(&guest);
                }
                let refused = send(&app, wire).await;
                let what = format!("{path} with {token}: x, a guest's cookie: {with_cookie}");
                refused.assert_unread(&what);
                assert_eq!(refused.status, refusal_at(path), "{what}: {}", refused.body);
            }
        }
        // And with no header at all.
        let bare = send(&app, Wire::post(path, nine_megabytes())).await;
        bare.assert_unread(&format!("{path} with no header"));
        assert_eq!(bare.status, refusal_at(path), "{path}: {}", bare.body);
    }
    // A form of that kind with no file in it, all text: the framework's look before routing
    // stops at 64 kB and the piece that crossed it, and nothing looks further.
    for path in ["/admin/films/upload", "/admin/login"] {
        for token in ["x-xsrf-token", "x-csrf-token"] {
            let refused = send(
                &app,
                Wire::post(path, all_text(9_000_000))
                    .undeclared()
                    .cookies(&guest)
                    .header(token, "x"),
            )
            .await;
            // The sign-in takes no form of this kind at all; the address for uploads asks for proof.
            let expected = if path == "/admin/login" { 415 } else { refusal_at(path) };
            assert_eq!(refused.status, expected, "{path}: {}", refused.body);
            assert!(
                refused.pulled <= PEEKED + refused.first && refused.kept.is_none(),
                "{path}: {} bytes of a form that is all text were pulled",
                refused.pulled
            );
        }
    }
    assert_eq!(handed().names(), Vec::<String>::new());

    Ok(())
}

/// What `assert_unread` allows is the framework's own look for a form's method, taken before a
/// route is chosen: a request that names its method in a header is not looked at that way, and
/// then nothing at all is pulled from a refused form.
#[laravel::test(app = create)]
async fn nothing_but_the_frameworks_look_before_routing_takes_the_first_piece(app: Application) -> laravel::Result<()> {
    let _one = alone().await;
    people().await?;
    let guest = app.get("/admin/login").await;

    for path in [
        "/admin/films/upload",
        "/admin/films/upload/",
        "/admin/nothing/upload",
        "/admin/login",
        "/admin/reports/import",
    ] {
        for token in [None, Some("x-xsrf-token"), Some("x-csrf-token")] {
            let mut wire = Wire::post(path, form(4_900_000))
                .undeclared()
                .cookies(&guest)
                .header("x-http-method-override", "POST");
            if let Some(token) = token {
                wire = wire.header(token, "x");
            }
            let refused = send(&app, wire).await;
            let expected = if path == "/admin/login" { 415 } else { refusal_at(path) };
            assert_eq!(
                (refused.status, refused.pulled, refused.kept),
                (expected, 0, None),
                "{path} with {token:?}: {}",
                refused.body
            );
        }
    }

    Ok(())
}

/// The same at the page the README teaches, which asks for proof as the address for uploads
/// does, and at the addresses that take no form with a file at all, where a form's length is
/// not declared so that the framework's own limit can't answer first.
#[laravel::test(app = create)]
async fn a_strangers_form_is_not_read_at_the_sign_in_or_at_an_applications_own_page(
    app: Application,
) -> laravel::Result<()> {
    let _one = alone().await;
    people().await?;
    let guest = app.get("/admin/login").await;

    for token in [None, Some("x-xsrf-token"), Some("x-csrf-token")] {
        for with_cookie in [false, true] {
            let dress = |mut wire: Wire| {
                if let Some(token) = token {
                    wire = wire.header(token, "x");
                }
                if with_cookie {
                    wire = wire.cookies(&guest);
                }
                wire
            };
            let what = format!("{token:?}, a guest's cookie: {with_cookie}");

            // The page as the README writes it takes 5 MB: a form just under that.
            let page = send(&app, dress(Wire::post("/admin/reports/import", form(4_900_000)))).await;
            page.assert_unread(&format!("/admin/reports/import with {what}"));
            assert_eq!(page.status, 403, "{what}: {}", page.body);

            for path in [
                "/admin/login",
                "/admin/logout",
                "/admin/confirm",
                "/admin/papers",
                "/admin/films/bulk",
            ] {
                let refused = send(&app, dress(Wire::post(path, nine_megabytes()).undeclared())).await;
                refused.assert_unread(&format!("{path} with {what}"));
                assert_eq!(refused.status, 415, "{path} with {what}: {}", refused.body);
            }
            // A change sent to an address nothing serves is the framework's to answer, before
            // any route's middleware: it reads nothing either.
            let nowhere = send(
                &app,
                dress(Wire::post("/admin/nowhere/at/all", nine_megabytes()).undeclared()),
            )
            .await;
            nowhere.assert_unread(&format!("an address nothing serves with {what}"));
            assert_eq!(nowhere.status, 404, "{what}");
        }
    }

    Ok(())
}

/// The rule is for every request that changes something, whatever its method is and however
/// the method was named: `PUT` and the others outright, in the header a script may name them
/// in, and in the field a form names them in.
#[laravel::test(app = create)]
async fn a_form_with_a_file_is_held_to_the_rule_under_every_method_that_changes(
    app: Application,
) -> laravel::Result<()> {
    let _one = alone().await;
    people().await?;
    let guest = app.get("/admin/login").await;

    for (method, path) in [
        ("PUT", "/admin/profile"),
        ("PUT", "/admin/papers/1/edit"),
        ("PUT", "/admin/films/upload"),
        ("PATCH", "/admin/films/upload"),
        ("DELETE", "/admin/films/upload"),
    ] {
        for token in [None, Some("x-xsrf-token")] {
            let dress = |mut wire: Wire| {
                wire = wire.undeclared().cookies(&guest);
                if let Some(token) = token {
                    wire = wire.header(token, "x");
                }
                wire
            };
            let what = format!("{method} {path} with {token:?}");
            // The method outright.
            let outright = send(
                &app,
                dress(Wire {
                    method,
                    ..Wire::post(path, nine_megabytes())
                }),
            )
            .await;
            outright.assert_unread(&what);
            // An address this method isn't served at is the framework's to answer.
            let served = path != "/admin/films/upload";
            assert_eq!(outright.status, if served { 415 } else { 405 }, "{what}");
            // Named in a header, and named in a field in front of the file.
            let by_header = send(
                &app,
                dress(Wire::post(path, nine_megabytes()).header("x-http-method-override", method)),
            )
            .await;
            assert_eq!(
                (by_header.status, by_header.pulled, by_header.kept),
                (if served { 415 } else { 405 }, 0, None),
                "{what}, named in a header"
            );
            let by_field = send(
                &app,
                dress(Wire::post(path, form_with(&[("_method", method)], "a.bin", 9_000_000))),
            )
            .await;
            by_field.assert_unread(&format!("{what}, named in a field"));
            assert_eq!(
                by_field.status,
                if served { 415 } else { 405 },
                "{what}, named in a field"
            );
        }
    }

    Ok(())
}

/// What says that a body is a form with files is read as widely as anything behind could read
/// it: a second copy of the header, other capitals, another kind of multipart, no length.
#[laravel::test(app = create)]
async fn a_form_with_files_is_known_by_any_spelling_of_its_kind(app: Application) -> laravel::Result<()> {
    let _one = alone().await;
    people().await?;
    let form_data = format!("multipart/form-data; boundary={BOUNDARY}");
    // Each with whether the framework itself takes the body for a form with files. Where it
    // doesn't, a body that declares 9 MB is over the framework's limit for any other body, and
    // the framework says so before any route's middleware runs.
    let kinds: Vec<(&str, bool, Vec<String>)> = vec![
        (
            "other capitals",
            true,
            vec![format!("Multipart/Form-Data; boundary={BOUNDARY}")],
        ),
        (
            "all capitals",
            true,
            vec![format!("MULTIPART/FORM-DATA; BOUNDARY={BOUNDARY}")],
        ),
        (
            "spaces before",
            true,
            vec![format!("  multipart/form-data ; boundary={BOUNDARY}")],
        ),
        (
            "another multipart",
            false,
            vec![format!("multipart/mixed; boundary={BOUNDARY}")],
        ),
        ("no boundary", true, vec!["multipart/form-data".to_owned()]),
        (
            "a second copy, the form first",
            true,
            vec![form_data.clone(), "text/plain".to_owned()],
        ),
        (
            "a second copy, the form last",
            false,
            vec!["text/plain".to_owned(), form_data.clone()],
        ),
        ("a list in one header", false, vec![format!("text/plain, {form_data}")]),
    ];
    let guest = app.get("/admin/login").await;
    for (what, a_form, kinds) in &kinds {
        for declared in [true, false] {
            // Where files are taken, with a made-up token; and where none is, with a visitor's
            // own session and token, which is proof of where a request comes from.
            for (path, refusal) in [("/admin/films/upload", 403), ("/admin/login", 415)] {
                let mut wire = Wire::post(path, nine_megabytes()).without("content-type");
                wire = if refusal == 403 {
                    wire.header("x-xsrf-token", "x")
                } else {
                    as_the_page(wire, &guest)
                };
                for kind in kinds {
                    wire = wire.header("content-type", kind);
                }
                if !declared {
                    wire = wire.undeclared();
                }
                let refused = send(&app, wire).await;
                refused.assert_unread(&format!("{what} at {path}, length declared: {declared}"));
                // A length declared over the framework's own limits is the framework's to answer,
                // before any route's middleware: where no file is taken that is 64 kB for a form
                // with files, and 2 MB for any other body.
                let expected = if declared && (!a_form || refusal == 415) {
                    413
                } else {
                    refusal
                };
                assert_eq!(
                    refused.status, expected,
                    "{what} at {path}, length declared: {declared}"
                );
            }
        }
    }
    // A kind that is not text at all still names itself. The framework reads it as no form,
    // so the length is left undeclared for the admin to be the one that answers.
    let odd = send(
        &app,
        Wire::post("/admin/films/upload", nine_megabytes())
            .undeclared()
            .without("content-type")
            .header("content-type", b"multipart/form-data; boundary=\xff".as_slice())
            .header("x-xsrf-token", "x"),
    )
    .await;
    odd.assert_unread("a kind with a byte that is no text");
    assert_eq!(odd.status, 403, "{}", odd.body);

    Ok(())
}

/// The honest ways in still work, each by the header alone: a browser's own word that the page
/// is this site's, the token the admin's page sends, and the session's token itself.
#[laravel::test(app = create)]
async fn an_upload_that_proves_where_it_comes_from_is_taken(app: Application) -> laravel::Result<()> {
    let _one = alone().await;
    people().await?;
    let dees = enter(&app, "Dee").await;

    let page = send(
        &app,
        Wire::post("/admin/films/upload", form_with(&[], "by-page.bin", 300_000))
            .cookies(&dees)
            .header("x-xsrf-token", xsrf_of(&dees)),
    )
    .await;
    assert_eq!(page.status, 201, "the page's own header: {}", page.body);
    let token = send(
        &app,
        Wire::post("/admin/films/upload", form_with(&[], "by-token.bin", 300_000))
            .cookies(&dees)
            .header("x-csrf-token", csrf_of(&dees)),
    )
    .await;
    assert_eq!(token.status, 201, "the session's token: {}", token.body);
    let browser = send(
        &app,
        Wire::post("/admin/films/upload", form_with(&[], "by-browser.bin", 300_000))
            .cookies(&dees)
            .header("sec-fetch-site", "same-origin"),
    )
    .await;
    assert_eq!(browser.status, 201, "the browser's word: {}", browser.body);
    assert_eq!(
        handed().names(),
        ["films/by-page.bin", "films/by-token.bin", "films/by-browser.bin"]
    );

    // The right token of another session, a token cut short, the page's token in the other
    // header, the session's in the page's: none is this session's proof.
    let other = enter(&app, "Cole").await;
    let (xsrf, csrf) = (xsrf_of(&dees), csrf_of(&dees));
    for (what, name, value) in [
        ("another session's page token", "x-xsrf-token", xsrf_of(&other)),
        ("another session's token", "x-csrf-token", csrf_of(&other)),
        ("a token cut short", "x-csrf-token", csrf[..csrf.len() - 1].to_owned()),
        ("a token with one more", "x-csrf-token", format!("{csrf}a")),
        ("the page's token as the session's", "x-csrf-token", xsrf.clone()),
        ("the session's token as the page's", "x-xsrf-token", csrf.clone()),
        ("an empty token", "x-csrf-token", String::new()),
    ] {
        let refused = send(
            &app,
            Wire::post("/admin/films/upload", nine_megabytes())
                .cookies(&dees)
                .header(name, value),
        )
        .await;
        refused.assert_unread(what);
        assert_eq!(refused.status, 403, "{what}: {}", refused.body);
        // It says that, and nothing of what its sender may do.
        assert!(
            refused
                .body
                .contains(r#"{"error":"This form has a file in it and doesn't prove"#),
            "{what}: {}",
            refused.body
        );
    }
    // A wrong token in the header the framework reads first is not mended by a right one in
    // the header it reads second: the framework would refuse it, and so nothing is read for it.
    let both = send(
        &app,
        Wire::post("/admin/films/upload", nine_megabytes())
            .cookies(&dees)
            .header("x-csrf-token", "x")
            .header("x-xsrf-token", &xsrf),
    )
    .await;
    both.assert_unread("a wrong first header and a right second");
    assert_eq!(both.status, 403, "{}", both.body);
    // The admin's own refusal: the request never reaches the framework's check.
    assert!(
        both.body.contains("doesn't prove that it comes from this site"),
        "{}",
        both.body
    );
    assert_eq!(both.header("x-csrf-error"), None);
    // The browser's word is one word, said once.
    for said in [
        vec!["cross-site"],
        vec!["same-site"],
        vec!["none"],
        vec![""],
        vec!["Same-Origin"],
        vec!["same-origin "],
        vec!["same-origin, cross-site"],
        vec!["same-origin", "cross-site"],
        vec!["cross-site", "same-origin"],
        vec!["same-origin", "same-origin"],
    ] {
        let mut wire = Wire::post("/admin/films/upload", nine_megabytes()).cookies(&dees);
        for word in &said {
            wire = wire.header("sec-fetch-site", word);
        }
        let refused = send(&app, wire).await;
        refused.assert_unread(&format!("Sec-Fetch-Site {said:?}"));
        assert_eq!(refused.status, 403, "{said:?}: {}", refused.body);
    }
    assert_eq!(handed().names().len(), 3);

    Ok(())
}

/// Whatever the admin's check lets through, the framework's check behind it lets through
/// without reading the form to its end: a guest who proves where the request comes from, each
/// way there is, gets as far as the sign-in's refusal with the form unread.
#[laravel::test(app = create)]
async fn a_form_the_admin_lets_through_is_not_read_by_the_check_behind_it(app: Application) -> laravel::Result<()> {
    let _one = alone().await;
    people().await?;
    let guest = app.get("/admin/login").await;
    let json = |wire: Wire| wire.header("accept", "application/json");

    let browser = send(
        &app,
        json(Wire::post("/admin/films/upload", nine_megabytes()).header("sec-fetch-site", "same-origin")),
    )
    .await;
    browser.assert_unread("a guest, by the browser's word");
    assert_eq!(browser.status, 401, "{}", browser.body);

    for (what, name, value) in [
        ("the session's token", "x-csrf-token", csrf_of(&guest)),
        ("the page's token", "x-xsrf-token", xsrf_of(&guest)),
    ] {
        let let_through = send(
            &app,
            json(Wire::post("/admin/films/upload", nine_megabytes()))
                .cookies(&guest)
                .header(name, value),
        )
        .await;
        // The sign-in's refusal, and not the framework's for a token that doesn't match.
        assert_eq!(let_through.status, 401, "{what}: {}", let_through.body);
        assert_eq!(let_through.header("x-csrf-error"), None, "{what}");
        // The framework looks, in memory, at the fields in front of the first file. No more.
        assert!(
            let_through.pulled <= PEEKED,
            "{what}: {} bytes were pulled",
            let_through.pulled
        );
        assert_eq!(let_through.kept, None, "{what}: the form's end was asked for");
        assert_eq!(on_disk(), (0, 0), "{what}");

        // The sign-in address takes no form with a file from anyone, proof or none.
        let sign_in = send(
            &app,
            Wire::post("/admin/login", nine_megabytes())
                .undeclared()
                .cookies(&guest)
                .header(
                    name,
                    if name == "x-csrf-token" {
                        csrf_of(&guest)
                    } else {
                        xsrf_of(&guest)
                    },
                ),
        )
        .await;
        assert_eq!(sign_in.status, 415, "{what}: {}", sign_in.body);
        sign_in.assert_unread(&format!("{what} at the sign-in"));
        assert_eq!(on_disk(), (0, 0), "{what}: nothing is left of it");
    }

    Ok(())
}

/// A token among the form's fields, in front of the file, is still read by the framework, in
/// memory, and a wrong one there refuses the request whatever the header says. A right one
/// there opens nothing by itself: the header is what lets a form with a file be read.
#[laravel::test(app = create)]
async fn a_token_among_the_fields_opens_nothing_without_the_header(app: Application) -> laravel::Result<()> {
    let _one = alone().await;
    people().await?;
    let dees = enter(&app, "Dee").await;
    let csrf = csrf_of(&dees);

    let field_alone = send(
        &app,
        Wire::post(
            "/admin/films/upload",
            form_with(&[("_token", &csrf)], "field.bin", 9_000_000),
        )
        .cookies(&dees),
    )
    .await;
    field_alone.assert_unread("the right token as a field and no header");
    assert_eq!(field_alone.status, 403, "{}", field_alone.body);

    let filler = send(
        &app,
        Wire::post(
            "/admin/films/upload",
            form_with(&[("_token", &csrf)], "field.bin", 9_000_000),
        )
        .cookies(&dees)
        .header("x-xsrf-token", "x"),
    )
    .await;
    filler.assert_unread("the right token as a field and a made-up header");
    assert_eq!(filler.status, 403, "{}", filler.body);

    let wrong_field = send(
        &app,
        Wire::post(
            "/admin/films/upload",
            form_with(&[("_token", "x")], "field.bin", 9_000_000),
        )
        .cookies(&dees)
        .header("x-csrf-token", &csrf),
    )
    .await;
    assert_eq!(wrong_field.status, 403, "{}", wrong_field.body);
    assert_eq!(wrong_field.header("x-csrf-error"), Some("token-mismatch"));
    assert!(wrong_field.pulled <= PEEKED, "{} bytes were pulled", wrong_field.pulled);
    assert_eq!(wrong_field.kept, None);
    assert_eq!(handed().names(), Vec::<String>::new());

    Ok(())
}

/// A form without files is as it was: the rule is for the kind of body that is written to the
/// temporary folder.
#[laravel::test(app = create)]
async fn a_form_without_files_is_not_held_to_the_rule(app: Application) -> laravel::Result<()> {
    let _one = alone().await;
    people().await?;
    let dees = enter(&app, "Dee").await;

    // A form sent the plain way, from another site: the framework's own refusal, as before.
    let plain = app
        .post("/admin/films/bulk")
        .with_cookies_from(&dees)
        .header("sec-fetch-site", "cross-site")
        .form([("action", "delete")])
        .await;
    plain.assert_status(403);
    assert_eq!(plain.header("x-csrf-error"), Some("token-mismatch"));
    // The same with its token as a field goes through to the handler, as before.
    let with_field = app
        .post("/admin/films/bulk")
        .with_cookies_from(&dees)
        .header("sec-fetch-site", "cross-site")
        .form([("action", "delete"), ("_token", csrf_of(&dees).as_str())])
        .await;
    assert_ne!(with_field.header("x-csrf-error"), Some("token-mismatch"));

    Ok(())
}

/// A request that only reads is refused as well when it says it carries a form with files: the
/// framework reads the body of any request whose handler takes the request, a `GET` too, and
/// the sign-in page is such a handler that anyone reaches. No page of the admin's, and no
/// browser's visit, sends such a body with a `GET`.
#[laravel::test(app = create)]
async fn a_request_that_reads_and_carries_a_form_with_files_is_held_to_the_rule_too(
    app: Application,
) -> laravel::Result<()> {
    let _one = alone().await;
    people().await?;
    let guest = app.get("/admin/login").await;

    for method in ["GET", "HEAD"] {
        for path in [
            "/admin/login",
            "/admin",
            "/admin/films",
            "/admin/films/new",
            "/admin/nowhere/at/all",
        ] {
            for with_cookie in [false, true] {
                let mut wire = Wire {
                    method,
                    ..Wire::post(path, nine_megabytes())
                }
                .undeclared()
                .header("x-http-method-override", "POST");
                if with_cookie {
                    wire = wire.cookies(&guest);
                }
                let refused = send(&app, wire).await;
                assert_eq!(
                    (refused.status, refused.pulled, refused.kept),
                    (415, 0, None),
                    "{method} {path}, a guest's cookie: {with_cookie}"
                );
            }
        }
    }
    // The browser's word and the session's token open nothing there: a page takes no form with
    // a file, however short and whoever sends it.
    let page = send(
        &app,
        Wire {
            method: "GET",
            ..Wire::post("/admin/login", form(10))
        }
        .header("sec-fetch-site", "same-origin"),
    )
    .await;
    assert_eq!(page.status, 415, "{}", page.body);
    let long = send(
        &app,
        Wire {
            method: "GET",
            ..Wire::post("/admin/login", nine_megabytes())
        }
        .undeclared()
        .cookies(&guest)
        .header("x-csrf-token", csrf_of(&guest)),
    )
    .await;
    assert_eq!(long.status, 415, "{}", long.body);
    long.assert_unread("a visit with a form in it and a visitor's own token");
    // A visit without any body is a visit.
    app.get("/admin/login")
        .header("sec-fetch-site", "cross-site")
        .await
        .assert_ok();

    Ok(())
}

/// The session's token in the header the admin's page sends it in, with the session's cookies:
/// what an honest upload carries when a browser adds no word of its own.
fn as_the_page(wire: Wire, session: &TestResponse) -> Wire {
    wire.cookies(session).header("x-xsrf-token", xsrf_of(session))
}

/// Each resource's uploads are read up to that resource's own limit, whatever another takes.
/// Someone who may add only where 50 kB is taken can't have a copy read, and write to its
/// temporary folder, what the resource that takes 50 MB would.
#[laravel::test(app = create)]
async fn an_upload_is_read_no_further_than_its_own_resource_takes(app: Application) -> laravel::Result<()> {
    let _one = alone().await;
    people().await?;
    let coles = enter(&app, "Cole").await;
    // The small resource's limit, the form around it, and the pieces on the way when the
    // reader stops.
    let most = STAMP as usize + 64 * 1024 + 2 * PIECE;

    for declared in [false, true] {
        let mut wire = as_the_page(Wire::post("/admin/stamps/upload", form(30_000_000)), &coles);
        if !declared {
            wire = wire.undeclared();
        }
        let over = send(&app, wire).await;
        assert_eq!(over.status, 413, "length declared: {declared}: {}", over.body);
        assert!(
            over.pulled <= most,
            "length declared: {declared}: {} bytes of a 30 MB upload were pulled where {STAMP} are taken",
            over.pulled
        );
        assert_eq!(
            over.kept, None,
            "length declared: {declared}: the upload's end was asked for"
        );
        assert_eq!(on_disk(), (0, 0), "length declared: {declared}");
        // A length that says so itself is believed: nothing of such an upload is read at all.
        if declared {
            over.assert_unread("an upload that declares more than its resource takes");
            assert!(
                over.body
                    .contains("This upload is larger than the largest file taken here")
            );
        }
    }
    assert_eq!(handed().names(), Vec::<String>::new(), "nothing was handed on");

    // What the small resource does take, to the byte, and one byte more: that one is read,
    // since the route reads room for the form, and the admin measures the file itself.
    let whole = send(
        &app,
        as_the_page(
            Wire::post("/admin/stamps/upload", form_with(&[], "whole.bin", STAMP as usize)),
            &coles,
        ),
    )
    .await;
    assert_eq!(whole.status, 201, "{}", whole.body);
    let one_more = send(
        &app,
        as_the_page(
            Wire::post("/admin/stamps/upload", form_with(&[], "more.bin", STAMP as usize + 1)),
            &coles,
        ),
    )
    .await;
    assert_eq!(one_more.status, 413, "{}", one_more.body);
    assert!(
        one_more
            .body
            .contains("more.bin is larger than the largest file taken here")
    );
    // Where they may not add, nothing is read for them however much that resource takes.
    let not_theirs = send(
        &app,
        as_the_page(Wire::post("/admin/films/upload", form(30_000_000)), &coles),
    )
    .await;
    not_theirs.assert_unread("someone who may not add to the large resource");
    assert_eq!(not_theirs.status, 403, "{}", not_theirs.body);
    // And the large resource still takes what it takes, from someone who may add to it.
    let dees = enter(&app, "Dee").await;
    let film = send(
        &app,
        as_the_page(
            Wire::post("/admin/films/upload", form_with(&[], "film.bin", 30_000_000)),
            &dees,
        ),
    )
    .await;
    assert_eq!(film.status, 201, "{}", film.body);
    assert_eq!(handed().names(), ["stamps/whole.bin", "films/film.bin"]);

    Ok(())
}

/// An address shaped like an upload's that is no resource's upload route answers as a screen
/// does that isn't there or isn't this person's, alike for both, with nothing read: who may
/// not see what is installed can't tell a resource that takes uploads from no resource.
#[laravel::test(app = create)]
async fn an_address_shaped_like_an_uploads_takes_nothing_and_tells_nothing(app: Application) -> laravel::Result<()> {
    let _one = alone().await;
    people().await?;
    role_with("author", &["access_admin", "write_papers", "list_packages"]).await?;
    account_as("Amy", "author").await?;
    let (sues, coles, amys) = (
        enter(&app, "Sue").await,
        enter(&app, "Cole").await,
        enter(&app, "Amy").await,
    );
    let answers = async |session: &TestResponse, path: &str| {
        let answered = send(&app, as_the_page(Wire::post(path, nine_megabytes()), session)).await;
        answered.assert_unread(path);
        answered.status
    };

    // Someone who may only enter: a resource that takes uploads, one that takes none, and no
    // resource at all are one answer.
    for path in [
        "/admin/films/upload",
        "/admin/stamps/upload",
        "/admin/papers/upload",
        "/admin/nothing/upload",
    ] {
        assert_eq!(answers(&sues, path).await, 403, "{path} for someone who may only enter");
    }
    // Someone who may add stamps and may not see what is installed.
    for path in ["/admin/films/upload", "/admin/papers/upload", "/admin/nothing/upload"] {
        assert_eq!(answers(&coles, path).await, 403, "{path} for someone who adds stamps");
    }
    // Someone who may see what is installed is told that a screen isn't there, and that one
    // that is there takes no uploads; one they may not add to refuses them like any other.
    assert_eq!(answers(&amys, "/admin/nothing/upload").await, 404);
    assert_eq!(answers(&amys, "/admin/papers/upload").await, 404);
    assert_eq!(answers(&amys, "/admin/films/upload").await, 403);
    // A guest is sent to sign in from each alike.
    for path in ["/admin/films/upload", "/admin/papers/upload", "/admin/nothing/upload"] {
        let guest = send(
            &app,
            Wire::post(path, nine_megabytes())
                .header("sec-fetch-site", "same-origin")
                .header("accept", "application/json"),
        )
        .await;
        guest.assert_unread(path);
        assert_eq!(guest.status, 401, "{path} for a guest");
    }
    // A length that is declared tells a stranger nothing either: the framework answers one
    // over a route's limit before anything of the admin's runs, and that answer is the same
    // at a resource that takes much, one that takes little, one that takes nothing and none.
    for declares in [70_000, 200_000, 9_000_000, 60_000_000] {
        for dressed in [false, true] {
            let mut statuses = Vec::new();
            for path in [
                "/admin/films/upload",
                "/admin/stamps/upload",
                "/admin/papers/upload",
                "/admin/nothing/upload",
            ] {
                let mut wire = Wire::post(path, form(declares));
                if dressed {
                    wire = wire.cookies(&sues).header("x-xsrf-token", xsrf_of(&sues));
                }
                let answered = send(&app, wire).await;
                answered.assert_unread(&format!("{path} declaring {declares}"));
                statuses.push(answered.status);
            }
            assert!(
                statuses.iter().all(|status| *status == statuses[0]),
                "declaring {declares} bytes, signed in as someone who may only enter: {dressed}: {statuses:?}"
            );
        }
    }
    // The router reads an address with slashes after it as that resource's own route. The admin
    // serves an address under one spelling, so nobody's form is taken there, or read.
    for path in [
        "/admin/stamps/upload/",
        "/admin/stamps/upload//",
        "/admin/stamps/upload/?x=1",
    ] {
        let over = send(
            &app,
            as_the_page(Wire::post(path, form(30_000_000)).undeclared(), &coles),
        )
        .await;
        assert_eq!(over.status, 404, "{path}: {}", over.body);
        over.assert_unread(path);
        assert_eq!(answers(&sues, path).await, 404, "{path} for someone who may only enter");
    }
    // Spellings the router doesn't read as that route take nothing.
    for path in [
        "/admin/stamps/UPLOAD",
        "/admin/stamps/%75pload",
        "/admin/stamps//upload",
        "/admin//stamps/upload",
        "/admin/stamps/upload;x",
        "/admin/stamps/./upload",
        "/admin/stamps/x/../upload",
        "/admin/stamps%2Fupload",
    ] {
        let odd = send(
            &app,
            as_the_page(Wire::post(path, form(30_000_000)).undeclared(), &coles),
        )
        .await;
        assert!(
            odd.pulled <= 64 * 1024 + 2 * PIECE && odd.kept.is_none(),
            "{path}: answered {} after {} bytes",
            odd.status,
            odd.pulled
        );
        assert_ne!(odd.status, 201, "{path}");
    }
    assert_eq!(handed().names(), Vec::<String>::new());

    Ok(())
}

/// A page of the application's own at `{admin}/{segment}/upload` is its own: no rule of the
/// admin's goes by the shape of an address.
#[laravel::test(app = create)]
async fn an_applications_own_page_at_an_address_shaped_like_an_uploads_is_its_own(
    app: Application,
) -> laravel::Result<()> {
    let _one = alone().await;
    people().await?;
    let dees = enter(&app, "Dee").await;
    let token = csrf_of(&dees);

    // A plain form with its token as a field, from a browser that says nothing of where it
    // comes from: the page answers, as at any other address of the application's own.
    let plain = app
        .post("/admin/reports/upload")
        .with_cookies_from(&dees)
        .header("sec-fetch-site", "none")
        .form([("_token", token.as_str())])
        .await;
    plain.assert_ok();
    assert_eq!(plain.text(), "The application's own.");
    // Its neighbour without a token is the framework's refusal, not the admin's words for an upload.
    let forged = app
        .post("/admin/reports/upload")
        .with_cookies_from(&dees)
        .header("sec-fetch-site", "cross-site")
        .form([("note", "x")])
        .await;
    forged.assert_status(403);
    assert_eq!(forged.header("x-csrf-error"), Some("token-mismatch"));

    Ok(())
}

/// The README's page that takes a file, registered as the README writes it: its form is read
/// only for someone who holds the page's capability, asked in front of the handler, since the
/// framework has read the form by the time a handler's first line runs.
#[laravel::test(app = create)]
async fn the_readmes_page_that_takes_a_file_reads_it_only_for_whoever_holds_its_capability(
    app: Application,
) -> laravel::Result<()> {
    let _one = alone().await;
    people().await?;
    role_with("importer", &["access_admin", "import_reports"]).await?;
    account_as("Ines", "importer").await?;
    let (sues, ines) = (enter(&app, "Sue").await, enter(&app, "Ines").await);
    let five = || form(4_900_000);

    // Signed in, let into the admin, with a valid token, and without the page's capability.
    for declared in [true, false] {
        let mut wire = as_the_page(Wire::post("/admin/reports/import", five()), &sues);
        if !declared {
            wire = wire.undeclared();
        }
        let refused = send(&app, wire).await;
        refused.assert_unread(&format!("someone without the capability, length declared: {declared}"));
        assert_eq!(refused.status, 403, "{}", refused.body);
    }
    // A guest, by each way of proving where the request comes from.
    let guest = app.get("/admin/login").await;
    for wire in [
        Wire::post("/admin/reports/import", five()).header("sec-fetch-site", "same-origin"),
        as_the_page(Wire::post("/admin/reports/import", five()), &guest),
    ] {
        let refused = send(&app, wire.header("accept", "application/json")).await;
        assert_eq!(refused.status, 401, "{}", refused.body);
        assert!(
            refused.pulled <= PEEKED && refused.kept.is_none(),
            "{} pulled",
            refused.pulled
        );
    }
    // Whoever holds it has the form read, whole, and no further than the route says.
    let sent = five();
    let length = sent.length;
    let taken = send(&app, as_the_page(Wire::post("/admin/reports/import", sent), &ines)).await;
    assert_eq!((taken.status, taken.body.as_str()), (200, "Imported."));
    assert_eq!(taken.pulled, length);
    let over = send(
        &app,
        as_the_page(Wire::post("/admin/reports/import", form(9_000_000)).undeclared(), &ines),
    )
    .await;
    assert_eq!(over.status, 413, "{}", over.body);
    assert!(over.pulled <= 5 * 1024 * 1024 + 2 * PIECE, "{} pulled", over.pulled);
    assert_eq!(on_disk(), (0, 0));

    Ok(())
}

/// What can happen to a person while their upload's body is on its way.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Meanwhile {
    Nothing,
    SomeoneElseLosesTheirRole,
    RoleTakenAway,
    CapabilityTakenFromTheirRole,
    EntryTakenFromTheirRole,
    PasswordChanged,
    AccountDeleted,
    SessionsEnded,
}

/// Uploads a film as a new person with a role of their own, holds the upload's end back while
/// `meanwhile` happens to them, and returns the answer with whether the file was handed on.
async fn upload_while(app: &Application, number: usize, meanwhile: Meanwhile) -> laravel::Result<(Answered, bool)> {
    let (name, role) = (format!("Uma{number}"), format!("uploader{number}"));
    role_with(&role, &["access_admin", "add_films"]).await?;
    account_as(&name, &role).await?;
    let session = enter(app, &name).await;
    let file = format!("held-{number}.bin");
    let sent = form_with(&[], &file, 300_000);
    let length = sent.length;
    let wire = as_the_page(Wire::post("/admin/films/upload", sent), &session);

    let answered = send_while(app, wire, async || {
        let registrar = laravel::resolve::<PermissionRegistrar>().await?;
        match meanwhile {
            Meanwhile::Nothing => {}
            Meanwhile::SomeoneElseLosesTheirRole => named("Dee").await?.remove_role("director").await?,
            Meanwhile::RoleTakenAway => named(&name).await?.remove_role(role.as_str()).await?,
            Meanwhile::CapabilityTakenFromTheirRole => {
                let role = registrar.find_role(role.as_str(), "web", None).await?;
                registrar.role(&role).await?.revoke_permission_to("add_films").await?;
            }
            Meanwhile::EntryTakenFromTheirRole => {
                let role = registrar.find_role(role.as_str(), "web", None).await?;
                registrar
                    .role(&role)
                    .await?
                    .revoke_permission_to("access_admin")
                    .await?;
            }
            Meanwhile::PasswordChanged => {
                let changed = laravel::db::table("accounts")
                    .filter(laravel::db::col("name").eq(name.clone()))
                    .update(laravel::db::values! { password: "another-password-altogether" })
                    .await?;
                assert_eq!(changed, 1);
            }
            Meanwhile::AccountDeleted => named(&name).await?.delete().await?,
            Meanwhile::SessionsEnded => {
                let ended = laravel::db::table("sessions").delete().await?;
                assert!(ended >= 1, "the session was a row");
            }
        }

        Ok(())
    })
    .await;
    // The body was read whole either way: it was this person's to send when it began.
    assert_eq!(answered.pulled, length, "{meanwhile:?}");
    let handed_on = handed().names().contains(&format!("films/{file}"));

    Ok((answered, handed_on))
}

/// Who is asking is asked again once an upload's body has arrived, of the person as they are
/// then. A body takes as long as its sender makes it take: someone whose role, capability,
/// entry, password, account or session is taken from them meanwhile has nothing handed on.
#[laravel::test(app = create_on_database_sessions)]
async fn an_upload_is_handed_on_only_for_who_its_sender_still_is_when_it_has_arrived(
    app: Application,
) -> laravel::Result<()> {
    let _one = alone().await;
    people().await?;

    // Held back the same way with nothing happening, and with something happening to someone
    // else: the upload goes through.
    for (number, meanwhile) in [Meanwhile::Nothing, Meanwhile::SomeoneElseLosesTheirRole]
        .into_iter()
        .enumerate()
    {
        let (answered, handed_on) = upload_while(&app, number, meanwhile).await?;
        assert_eq!(answered.status, 201, "{meanwhile:?}: {}", answered.body);
        assert!(handed_on, "{meanwhile:?}");
    }
    for (number, meanwhile) in [
        Meanwhile::RoleTakenAway,
        Meanwhile::CapabilityTakenFromTheirRole,
        Meanwhile::EntryTakenFromTheirRole,
        Meanwhile::PasswordChanged,
        Meanwhile::AccountDeleted,
        Meanwhile::SessionsEnded,
    ]
    .into_iter()
    .enumerate()
    {
        let (answered, handed_on) = upload_while(&app, 10 + number, meanwhile).await?;
        assert_eq!(answered.status, 403, "{meanwhile:?}: {}", answered.body);
        assert!(!handed_on, "{meanwhile:?}: the file was handed to the resource");
        // Whoever is still let in and may add nothing here any more is told so. Of anybody else no more is known than
        // that they aren't who the file came from.
        let known = matches!(meanwhile, Meanwhile::CapabilityTakenFromTheirRole);
        assert_eq!(says_who_may(&answered), known, "{meanwhile:?}: {}", answered.body);
    }
    assert_eq!(handed().names().len(), 2, "{:?}", handed().names());
    assert_eq!(on_disk(), (0, 0));

    Ok(())
}

/// Whether a refused upload is told, in the upload's own answer, that its sender may add no files here.
fn says_who_may(answered: &Answered) -> bool {
    answered
        .body
        .contains(r#"{"error":"Sorry, you are not allowed to upload files."}"#)
}

/// What a browser holds for all its tabs: of each name the cookie it was given last.
struct Tabs<'a> {
    app: &'a Application,
    holds: BTreeMap<String, String>,
}

impl<'a> Tabs<'a> {
    async fn signed_in(app: &'a Application, name: &str) -> laravel::Result<Self> {
        account_as(name, "director").await?;
        let mut tabs = Self {
            app,
            holds: BTreeMap::new(),
        };
        tabs.sign_in(name, PASSWORD).await;

        Ok(tabs)
    }

    /// Takes the cookies of an answer, as a browser does, and says which ones it was given.
    fn take(&mut self, headers: &HeaderMap) -> Vec<String> {
        let mut given = Vec::new();
        for line in headers.get_all("set-cookie") {
            let mut parts = line.to_str().expect("a cookie is text").split(';');
            let (name, value) = parts
                .next()
                .and_then(|pair| pair.split_once('='))
                .expect("a cookie has a name");
            if parts.any(|part| part.trim().eq_ignore_ascii_case("max-age=0")) {
                self.holds.remove(name);
            } else {
                self.holds.insert(name.to_owned(), value.to_owned());
            }
            given.push(name.to_owned());
        }
        given.sort();

        given
    }

    fn cookies(&self) -> String {
        let pairs: Vec<String> = self
            .holds
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect();

        pairs.join("; ")
    }

    async fn send(&mut self, request: TestRequest) -> TestResponse {
        let response = request.header("cookie", self.cookies()).await;
        self.take(response.headers());

        response
    }

    async fn sign_in(&mut self, name: &str, password: &str) {
        let email = format!("{}@example.test", name.to_lowercase());
        let form = [("email", email.as_str()), ("password", password), ("remember", "1")];
        self.send(self.app.post("/admin/login").form(form))
            .await
            .assert_redirect_to("/admin");
    }

    /// An upload as the admin's page sends it, with the cookies of this moment.
    fn upload(&self, file: &str) -> Wire {
        Wire::post("/admin/films/upload", form_with(&[], file, 300_000))
            .header("cookie", self.cookies())
            .header("sec-fetch-site", "same-origin")
            .header("accept", "application/json")
    }
}

/// What somebody does in another tab while an upload of theirs is on its way. Each gives their browser another session.
#[derive(Debug, Clone, Copy, PartialEq)]
enum InAnotherTab {
    NewPassword,
    Code,
    SignedOutAndIn,
}

impl InAnotherTab {
    async fn is_done(self, tabs: &mut Tabs<'_>, name: &str, step: &Step) -> laravel::Result<()> {
        let app = tabs.app;
        let save = |now: &str, next: &str| {
            app.put("/admin/profile").form([
                ("values[name]", name.to_owned()),
                ("values[email]", format!("{}@example.test", name.to_lowercase())),
                ("values[current_password]", now.to_owned()),
                ("values[password]", next.to_owned()),
            ])
        };
        match self {
            Self::NewPassword => {
                let (now, next) = (format!("\"{PASSWORD}\""), "\"a password of her own\"");
                tabs.send(save(&now, next)).await.assert_redirect_to("/admin/profile");
            }
            // They set the step up in another browser, so the next save here asks for a code.
            Self::Code => {
                let their = named(name).await?;
                marked(their.id, "new").await?;
                step.clone().asks(&their).state().marks = true;
                tabs.send(save("", "")).await.assert_redirect_to(CODE);
                tabs.send(app.post(CODE).form([("way", "app"), ("code", RIGHT)]))
                    .await
                    .assert_redirect();
            }
            Self::SignedOutAndIn => {
                tabs.send(app.post("/admin/logout"))
                    .await
                    .assert_redirect_to("/admin/login");
                tabs.sign_in(name, PASSWORD).await;
            }
        }
        tabs.send(app.get("/admin")).await.assert_ok();

        Ok(())
    }
}

/// An upload is on its way for minutes, and its sender goes on in another tab: a new password, a code and a sign-in each
/// give their browser another session there. The answer that refuses the upload leaves the browser that session, whether
/// the upload began before or arrives whole afterwards, as from a proxy that collects it first.
#[laravel::test]
async fn a_refused_upload_leaves_the_browser_the_session_it_has_by_now() -> laravel::Result<()> {
    let _one = alone().await;
    temporary();
    for sessions in ["database", "memory"] {
        let (handed, step) = (Handed::default(), Step::default());
        let asks = step.clone();
        let app = host(handed.clone())
            .with_services(move |app| {
                app.admin().sign_in_step(asks.clone());
            })
            .with_env("SESSION_DRIVER", sessions)
            .create();
        app.scope(async || {
            people().await?;
            for (number, what) in [
                InAnotherTab::NewPassword,
                InAnotherTab::Code,
                InAnotherTab::SignedOutAndIn,
            ]
            .into_iter()
            .enumerate()
            {
                for arrives_late in [false, true] {
                    // Nobody can ask such a store whether a session is over, so an upload that began before is taken.
                    if sessions != "database" && what == InAnotherTab::SignedOutAndIn && !arrives_late {
                        continue;
                    }
                    let said = format!("sessions in {sessions}, {what:?}, arrives late: {arrives_late}");
                    let name = format!("Uma{number}{arrives_late}");
                    let mut tabs = Tabs::signed_in(&app, &name).await?;
                    let upload = tabs.upload("late.bin");
                    let answered = if arrives_late {
                        what.is_done(&mut tabs, &name, &step).await?;
                        send(&app, upload).await
                    } else {
                        send_while(&app, upload, async || what.is_done(&mut tabs, &name, &step).await).await
                    };
                    assert!(
                        matches!(answered.status, 401 | 403),
                        "{said}: {} {}",
                        answered.status,
                        answered.body
                    );
                    let given = tabs.take(&answered.headers);
                    assert_eq!(given, Vec::<String>::new(), "{said}: the cookies it gives");
                    let next = tabs.send(app.get("/admin")).await;
                    assert_eq!(next.status().as_u16(), 200, "{said}: the next page");
                }
            }
            assert_eq!(handed.names(), Vec::<String>::new());

            Ok::<_, laravel::Error>(())
        })
        .await?;
    }

    Ok(())
}

/// An application's own rule in front of the admin, which gives the browser a cookie of its own.
struct Greets;

impl Middleware for Greets {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        Ok(next
            .run(request)
            .await
            .with_header("set-cookie", "greeting=hello; Path=/"))
    }
}

/// Only the cookies of a sign-in stay behind, and only where an upload is refused: one that is taken goes on renewing its
/// sender's session, since a queue of files may take longer than a session lasts.
#[laravel::test]
async fn an_answer_to_an_upload_gives_every_other_cookie() -> laravel::Result<()> {
    let _one = alone().await;
    temporary();
    let provider = otwdesign_admin::service_provider::<Account>().middleware(Greets);
    let app = host_of(Handed::default(), provider)
        .with_env("SESSION_DRIVER", "database")
        .create();
    app.scope(async || {
        people().await?;
        let mut tabs = Tabs::signed_in(&app, "Uma").await?;
        let taken = send(&app, tabs.upload("taken.bin")).await;
        assert_eq!(taken.status, 201, "{}", taken.body);
        assert_eq!(tabs.take(&taken.headers), ["XSRF-TOKEN", "greeting", "laravel_session"]);

        // Refused for want of the capability, from the headers.
        named("Uma").await?.remove_role("director").await?;
        named("Uma").await?.assign_role("collector").await?;
        let refused = send(&app, tabs.upload("refused.bin")).await;
        assert_eq!(refused.status, 403, "{}", refused.body);
        assert!(says_who_may(&refused), "{}", refused.body);
        assert_eq!(tabs.take(&refused.headers), ["greeting"]);
        // What carries no file is answered at once, and gives them all as ever.
        let refused = tabs.send(app.get("/admin/films/new")).await;
        assert_eq!(refused.status().as_u16(), 403);
        assert_eq!(
            tabs.take(refused.headers()),
            ["XSRF-TOKEN", "greeting", "laravel_session"]
        );

        // And for want of a session. What the browser remembers of a sign-in may be from the one since, and stays too.
        let late = tabs.upload("late.bin");
        InAnotherTab::NewPassword
            .is_done(&mut tabs, "Uma", &Step::default())
            .await?;
        let refused = send(&app, late).await;
        assert_eq!(refused.status, 401, "{}", refused.body);
        assert!(!says_who_may(&refused), "{}", refused.body);
        assert_eq!(tabs.take(&refused.headers), ["greeting"]);
        tabs.send(app.get("/admin")).await.assert_ok();

        Ok::<_, laravel::Error>(())
    })
    .await
}

/// A resource that does the slow part of its work first and then asks who is sending, right
/// before it keeps the change, as the README tells a package to, hands nothing on for someone
/// whose role was taken away while the slow part ran. The admin's own look, made when the body
/// had arrived, was before that and saw nothing wrong.
#[laravel::test(app = create)]
async fn a_resource_that_looks_after_its_slow_part_sees_a_role_taken_away_meanwhile(
    app: Application,
) -> laravel::Result<()> {
    let _one = alone().await;
    people().await?;
    let dees = enter(&app, "Dee").await;
    started(&app).await;
    let (began, stored) = (handed().1.slow.clone(), handed().1.stored.clone());
    let sent_and_stored = async |name: &str, meanwhile: bool| -> laravel::Result<Answered> {
        let mut flight = Flight::launch(&app, film(name, &dees), false);
        match futures_util::future::select(Box::pin(began.notified()), &mut flight.answer).await {
            futures_util::future::Either::Left(_) => {}
            futures_util::future::Either::Right(_) => panic!("answered before the resource had the file"),
        }
        if meanwhile {
            named("Dee").await?.remove_role("director").await?;
        }
        stored.notify_one();

        Ok(flight.finish().await)
    };

    let through = sent_and_stored("stored-first-and-kept.bin", false).await?;
    assert_eq!(through.status, 201, "{}", through.body);
    let late = sent_and_stored("stored-first-and-refused.bin", true).await?;
    assert_eq!(late.status, 403, "{}", late.body);
    assert_eq!(handed().names(), ["films/stored-first-and-kept.bin"]);

    Ok(())
}

/// What an upload costs the database: the signed-in person and their grants as every admin
/// request reads them, and both once more when the body has arrived. Raising the number is a
/// decision, as in tests/queries.rs.
#[laravel::test(app = create)]
async fn an_upload_reads_its_sender_twice_and_nothing_else(app: Application) -> laravel::Result<()> {
    let _one = alone().await;
    people().await?;
    let dees = enter(&app, "Dee").await;
    let ran = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&ran);
    laravel::db::listen(move |query| {
        seen.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(query.sql.clone());
    });

    let taken = send(
        &app,
        as_the_page(Wire::post("/admin/films/upload", form(10_000)), &dees),
    )
    .await;
    assert_eq!(taken.status, 201, "{}", taken.body);
    let ran = ran.lock().unwrap_or_else(PoisonError::into_inner).clone();
    assert_eq!(ran.len(), 4, "an upload ran:\n  {}", ran.join("\n  "));
    // The second look holds no row. A lock on the person's row, kept by a resource's own
    // transaction for as long as it writes a file to a store, made every other request of that
    // person wait for the write, each with a database connection of its own. (A server says
    // `for update` where it holds a row; SQLite has no such words, so this speaks on the others.
    // The lock put back therefore passes `./test-all.sh --quick`, which runs on SQLite alone,
    // and is caught by the whole script, which runs this test on PostgreSQL, MySQL and MariaDB.)
    let holds: Vec<&String> = ran
        .iter()
        .filter(|sql| {
            let sql = sql.to_lowercase();
            sql.contains("for update") || sql.contains("for share") || sql.contains("lock in share mode")
        })
        .collect();
    assert!(
        holds.is_empty(),
        "an upload's looks at its sender hold a row:\n  {holds:?}"
    );

    Ok(())
}

/// A film of 300 kB named `name`, sent as the admin's page sends it.
fn film(name: &str, session: &TestResponse) -> Wire {
    as_the_page(
        Wire::post("/admin/films/upload", form_with(&[], name, 300_000)),
        session,
    )
}

/// A stamp of 10 kB, sent as the admin's page sends it.
fn stamp(name: &str, session: &TestResponse) -> Wire {
    as_the_page(
        Wire::post("/admin/stamps/upload", form_with(&[], name, 10_000)),
        session,
    )
}

/// What an upload without a place is answered: told to come back in a second, in the upload's
/// own format, at once: nothing of its body was asked for but the first piece, which is the
/// framework's own to take, and nothing of it was kept.
///
/// Answered once its body had gone by, a browser still sending would read the answer, and one
/// person's refused uploads could fill a copy's memory. So nothing waits.
#[track_caller]
fn assert_told_to_come_back(answered: &Answered, what: &str) {
    answered.assert_unread(what);
    assert_eq!(answered.status, 429, "{what}: {}", answered.body);
    assert_eq!(answered.header("retry-after"), Some("1"), "{what}");
    let said: serde_json::Value = serde_json::from_str(&answered.body).expect("the upload's own format");
    assert!(
        said["error"]
            .as_str()
            .unwrap_or_default()
            .starts_with("Too many uploads are on their way"),
        "{what}: {}",
        answered.body
    );
}

/// Uploads on their way are counted at the door. One person with one session who sends forty
/// at once and holds each one's end back has two let in: the other thirty-eight are told to
/// come back before anything of them is read, so two files wait in the temporary folder and
/// not forty.
#[laravel::test(app = create)]
async fn one_person_has_two_uploads_on_their_way_and_no_more(app: Application) -> laravel::Result<()> {
    let _one = alone().await;
    people().await?;
    let dees = enter(&app, "Dee").await;
    started(&app).await;

    let mut flights: Vec<Flight> = (0..40)
        .map(|number| Flight::launch(&app, film(&format!("many-{number}.bin"), &dees), true))
        .collect();
    // Two are carried to their last piece, with their files written so far. The other
    // thirty-eight are answered before that, with nothing of them read.
    let held = futures_util::future::join_all(flights.iter_mut().map(Flight::until_held)).await;
    assert_eq!(
        held.iter().filter(|held| **held).count(),
        2,
        "uploads of forty whose end the copy waits for"
    );
    let (files, bytes) = on_disk();
    assert!(
        files == 2 && bytes <= 700_000,
        "{files} files, {bytes} bytes wait in the temporary folder for forty uploads of one person"
    );
    // The two go through when their senders let them, and the rest are told to come back.
    let answers = futures_util::future::join_all(flights.into_iter().map(Flight::finish)).await;
    let let_in = answers.iter().filter(|answered| answered.status == 201).count();
    assert_eq!(let_in, 2, "{let_in} of forty uploads at once were let in");
    for answered in answers.iter().filter(|answered| answered.status != 201) {
        assert_told_to_come_back(answered, "one of the thirty-eight");
    }
    assert_eq!(handed().names().len(), 2);
    // Both places are theirs again.
    for name in ["after-a.bin", "after-b.bin"] {
        let after = send(&app, film(name, &dees)).await;
        assert_eq!(after.status, 201, "{}", after.body);
    }
    // A third while two wait is told to come back with nothing of it read: the folder holds
    // the two that have places and nothing else.
    let mut two: Vec<Flight> = (0..2)
        .map(|number| Flight::launch(&app, film(&format!("two-{number}.bin"), &dees), true))
        .collect();
    assert_eq!(
        futures_util::future::join_all(two.iter_mut().map(Flight::until_held)).await,
        [true, true]
    );
    let waiting = on_disk_when_settled().await;
    let third = send(&app, film("third.bin", &dees)).await;
    assert_told_to_come_back(&third, "a third while two wait");
    assert_eq!(on_disk(), waiting, "the folder after the third was told to come back");
    for flight in two {
        assert_eq!(flight.finish().await.status, 201);
    }
    assert_eq!(on_disk(), (0, 0));

    Ok(())
}

/// A copy has four places for everyone together unless it is told otherwise. Five people at
/// once: four are let in and the fifth is told to come back. The log says so once, with the
/// count and nothing a request chose.
#[laravel::test(app = create)]
async fn a_copy_has_four_uploads_on_their_way_for_everyone_together(app: Application) -> laravel::Result<()> {
    let _one = alone().await;
    people().await?;
    role_with("filmer", &["access_admin", "add_films"]).await?;
    let mut sessions = Vec::new();
    for number in 0..6 {
        account_as(&format!("Flo{number}"), "filmer").await?;
        sessions.push(enter(&app, &format!("Flo{number}")).await);
    }
    started(&app).await;
    logged("");

    let mut flights: Vec<Flight> = sessions[..5]
        .iter()
        .enumerate()
        .map(|(number, session)| Flight::launch(&app, film(&format!("crowd-{number}.bin"), session), true))
        .collect();
    let held = futures_util::future::join_all(flights.iter_mut().map(Flight::until_held)).await;
    assert_eq!(
        held.iter().filter(|held| **held).count(),
        4,
        "uploads of five people whose end the copy waits for"
    );
    assert_eq!(
        on_disk().0,
        4,
        "files in the temporary folder for five people's uploads"
    );
    // A sixth person, a moment later, is told to come back, and so is the fifth again.
    for session in [&sessions[5], &sessions[4]] {
        let late = send(&app, film("late-<script>.bin", session)).await;
        assert_told_to_come_back(&late, "someone who comes while every place is taken");
        assert_eq!(on_disk().0, 4);
    }
    let said = logged("every place for an upload on its way is taken");
    assert_eq!(said.len(), 1, "the log said it {} times: {said:?}", said.len());
    assert!(said[0].contains("places=4"), "{}", said[0]);
    for chosen in ["Flo", "films", "late", "script", "crowd"] {
        assert!(!said[0].contains(chosen), "the line names {chosen}: {}", said[0]);
    }
    let answers = futures_util::future::join_all(flights.into_iter().map(Flight::finish)).await;
    assert_eq!(answers.iter().filter(|answered| answered.status == 201).count(), 4);
    for answered in answers.iter().filter(|answered| answered.status != 201) {
        assert_told_to_come_back(answered, "the fifth");
    }
    // One person's own limit comes first: at their two, they are turned away with room left.
    let mut two: Vec<Flight> = (0..3)
        .map(|number| Flight::launch(&app, film(&format!("own-{number}.bin"), &sessions[0]), true))
        .collect();
    futures_util::future::join_all(two.iter_mut().map(Flight::until_held)).await;
    assert_eq!(on_disk().0, 2, "files of one person's three uploads at once");
    let other = send(&app, film("room-left.bin", &sessions[1])).await;
    assert_eq!(other.status, 201, "someone else, with two places left: {}", other.body);
    drop(two);
    assert_eq!(on_disk(), (0, 0));

    Ok(())
}

/// A place is given back however the upload ends: taken, refused by the resource, too large,
/// unreadable, given up by its sender, or too slow to be dealt with. The copy has one place
/// here, so a place that was kept shows at the next upload. (A body too slow to arrive is ended
/// by the framework's server, which a request sent without a socket doesn't pass: not run here.)
#[laravel::test(app = create_with_one_place)]
async fn a_place_is_given_back_however_the_upload_ends(app: Application) -> laravel::Result<()> {
    let _one = alone().await;
    people().await?;
    let (dees, coles) = (enter(&app, "Dee").await, enter(&app, "Cole").await);
    started(&app).await;
    let next_is_taken = async |after: &str| {
        let next = send(
            &app,
            film(&format!("next-after-{}.bin", after.replace(' ', "-")), &dees),
        )
        .await;
        assert_eq!(next.status, 201, "the upload after one that {after}: {}", next.body);
    };

    // Taken.
    assert_eq!(send(&app, film("taken.bin", &dees)).await.status, 201);
    next_is_taken("was taken").await;
    // Refused by the resource, measured too large by the admin, and unreadable.
    assert_eq!(send(&app, film("tool.exe", &dees)).await.status, 422);
    next_is_taken("the resource refused").await;
    let large = send(
        &app,
        as_the_page(
            Wire::post("/admin/stamps/upload", form_with(&[], "large.bin", STAMP as usize + 1)),
            &dees,
        ),
    )
    .await;
    assert_eq!(large.status, 413, "{}", large.body);
    next_is_taken("was too large").await;
    let mut torn = film("torn.bin", &dees);
    torn.form.pieces.truncate(3);
    assert_eq!(send(&app, torn.undeclared()).await.status, 400);
    next_is_taken("could not be read").await;

    // Given up by its sender, in the middle. While it waited, the place was taken.
    let mut gone = Flight::launch(&app, film("gone.bin", &dees), true);
    assert!(gone.until_held().await);
    assert_told_to_come_back(
        &send(&app, stamp("meanwhile.bin", &coles)).await,
        "someone else meanwhile",
    );
    assert_eq!(
        on_disk().0,
        1,
        "the upload that waits has its file in the temporary folder"
    );
    drop(gone);
    assert_eq!(on_disk(), (0, 0), "nothing is left of an upload its sender gave up");
    next_is_taken("its sender gave up").await;

    // Too slow to be dealt with: an upload's handler is given five minutes.
    let mut dealt = Flight::launch(&app, film("slow-film.bin", &dees), false);
    let resource_began = handed().1.slow.clone();
    match futures_util::future::select(Box::pin(resource_began.notified()), &mut dealt.answer).await {
        futures_util::future::Either::Left(_) => {}
        futures_util::future::Either::Right(_) => panic!("the slow upload was answered before the resource had it"),
    }
    assert_told_to_come_back(
        &send(&app, stamp("meanwhile.bin", &coles)).await,
        "someone else meanwhile",
    );
    tokio::time::pause();
    tokio::time::advance(std::time::Duration::from_secs(301)).await;
    tokio::time::resume();
    let timed_out = dealt.finish().await;
    assert_eq!(timed_out.status, 503, "{}", timed_out.body);
    next_is_taken("its handler ran out of time").await;

    // A resource that goes on holding the file after the request keeps the place with it, and
    // gives it back when it lets go.
    assert_eq!(send(&app, film("keep-this.bin", &dees)).await.status, 201);
    assert_told_to_come_back(
        &send(&app, film("too-soon.bin", &dees)).await,
        "while the resource holds on",
    );
    handed().let_go();
    next_is_taken("the resource held on to and let go").await;
    assert_eq!(on_disk(), (0, 0));

    Ok(())
}

/// The number of places is a whole number from 1 up, written in digits. Anything else stops the
/// application at the start, with the setting's name.
#[laravel::test]
async fn the_number_of_places_is_a_whole_number_from_one_up_or_the_application_does_not_start() {
    temporary();
    for said in ["0", "-1", "+4", "4.5", "four", "1e2", "99999999999999999999"] {
        let refused = match host(Handed::default())
            .with_env("ADMIN_UPLOADS_AT_ONCE", said)
            .create()
            .boot()
            .await
        {
            Ok(()) => String::new(),
            Err(error) => error.to_string(),
        };
        assert!(
            refused.contains("ADMIN_UPLOADS_AT_ONCE") && refused.contains("whole number from 1 up"),
            "{said:?}: {refused}"
        );
    }
    for said in ["1", "4", "64"] {
        host(Handed::default())
            .with_env("ADMIN_UPLOADS_AT_ONCE", said)
            .create()
            .boot()
            .await
            .unwrap_or_else(|error| panic!("{said}: {error}"));
    }
}

/// A screen that asks for the password again and takes uploads asks for it at both doors: the
/// upload screen sends someone who typed it too long ago to type it, and the upload address
/// takes nothing from them, before the body is read and again once it has arrived.
#[laravel::test(app = create)]
async fn a_screen_that_asks_for_the_password_again_takes_no_upload_without_it(app: Application) -> laravel::Result<()> {
    use laravel::time::ToSpan;

    let _one = alone().await;
    people().await?;
    role_with("notary", &["access_admin", "add_deeds"]).await?;
    account_as("Nora", "notary").await?;
    let noras = enter(&app, "Nora").await;
    let deed =
        |name: &str, bytes: usize| as_the_page(Wire::post("/admin/deeds/upload", form_with(&[], name, bytes)), &noras);

    // Signing in is typing the password: the screen is the upload screen, and an upload is taken.
    let screen = inertia(&app, &noras, "/admin/deeds/new").await;
    assert_eq!(screen["component"], "Upload");
    assert_eq!(send(&app, deed("fresh.bin", 20_000)).await.status, 201);

    // One that is on its way when the fifteen minutes run out is not handed on: the question
    // is asked again once the body has arrived.
    let late = send_while(&app, deed("meanwhile.bin", 300_000), async || {
        app.travel(16.minutes());
        Ok(())
    })
    .await;
    assert_eq!(late.status, 403, "{}", late.body);
    assert!(late.body.contains("Type your password again first"), "{}", late.body);

    // Sixteen minutes on, the screen sends the person to type it, and comes back afterwards.
    let asked = app.get("/admin/deeds/new").with_cookies_from(&noras).await;
    asked.assert_redirect_to("/admin/confirm");
    // And the upload address takes nothing: told so at once, with none of the body asked for.
    let refused = send(&app, deed("aged.bin", 9_000_000)).await;
    assert_eq!(refused.status, 403, "{}", refused.body);
    assert!(
        refused.body.contains("Type your password again first"),
        "{}",
        refused.body
    );
    refused.assert_unread("an upload that needed the password first");
    assert_eq!(handed().names(), ["deeds/fresh.bin"]);
    // A screen that doesn't ask is not held to it.
    role_with("filmer", &["access_admin", "add_films"]).await?;
    named("Nora").await?.assign_role("filmer").await?;
    let film = send(&app, film("no-password-needed.bin", &noras)).await;
    assert_eq!(film.status, 201, "{}", film.body);

    Ok(())
}

/// Three answers at these addresses are the framework's own, made before anything of the
/// admin's runs. One is new with the limits on forms with files: a form that declares a
/// length over its route's limit, and over the framework's 2 MB for any body, is answered
/// `413` with none of the admin's headers and no session, and nothing of it read.
#[laravel::test(app = create)]
async fn a_form_that_declares_too_much_is_answered_by_the_framework_without_the_admins_headers(
    app: Application,
) -> laravel::Result<()> {
    let _one = alone().await;
    people().await?;
    let dees = enter(&app, "Dee").await;
    // What the admin puts on every answer of its own. The framework has defaults of its own
    // for some of these names, so each is held against the admin's value.
    const THE_ADMINS: [(&str, Option<&str>); 5] = [
        ("content-security-policy", None),
        ("cache-control", Some("no-store, private")),
        ("x-frame-options", Some("DENY")),
        ("referrer-policy", Some("same-origin")),
        ("set-cookie", None),
    ];
    let carries = |answered: &Answered, (name, value): (&str, Option<&str>)| match (answered.header(name), value) {
        (None, _) => false,
        (Some(_), None) => true,
        (Some(sent), Some(admins)) => sent == admins,
    };

    for (path, declares) in [
        // Over the route's limit for a form with files and over the framework's 2 MB for a body.
        ("/admin/login", 3_000_000),
        ("/admin/papers", 3_000_000),
        ("/admin/films/upload", 60_000_000),
        ("/admin/reports/import", 6_000_000),
    ] {
        for signed_in in [false, true] {
            let mut wire = Wire::post(path, form(declares));
            if signed_in {
                wire = as_the_page(wire, &dees);
            }
            let answered = send(&app, wire).await;
            answered.assert_unread(path);
            assert_eq!(answered.status, 413, "{path}");
            for header in THE_ADMINS {
                assert!(
                    !carries(&answered, header),
                    "{path}, signed in: {signed_in}: {} is {:?}",
                    header.0,
                    answered.header(header.0)
                );
            }
        }
    }
    // A body of another kind that declares more than the framework's 2 MB is answered the same
    // way, by the framework: JSON and a plain form.
    for kind in ["application/json", "application/x-www-form-urlencoded"] {
        for path in ["/admin/login", "/admin/papers", "/admin/films/upload"] {
            let wire = Wire::post(path, form(3_000_000))
                .without("content-type")
                .header("content-type", kind);
            let answered = send(&app, wire).await;
            answered.assert_unread(&format!("{kind} at {path}"));
            assert_eq!(answered.status, 413, "{kind} at {path}");
            for header in THE_ADMINS {
                assert!(
                    !carries(&answered, header),
                    "{kind} at {path}: {} is {:?}",
                    header.0,
                    answered.header(header.0)
                );
            }
        }
    }
    // A form without a declared length, and one that declares less than its route's limits,
    // get as far as the admin, and its headers: all but a cookie, since the admin refuses such a
    // form in front of the session.
    for wire in [
        Wire::post("/admin/login", form(3_000_000)).undeclared(),
        Wire::post("/admin/login", form(50_000)),
    ] {
        let answered = send(&app, wire).await;
        assert_eq!(answered.status, 415);
        for header in THE_ADMINS {
            assert_eq!(
                carries(&answered, header),
                header.0 != "set-cookie",
                "{}: {:?}",
                header.0,
                answered.header(header.0)
            );
        }
    }

    Ok(())
}

/// What a form with files is told at an address that takes none.
#[track_caller]
fn assert_takes_no_files(answered: &Answered, what: &str) {
    assert_eq!(answered.status, 415, "{what}: {}", answered.body);
    let said: serde_json::Value = serde_json::from_str(&answered.body).expect("the upload's own format");
    assert_eq!(said["error"], "This address takes no form with a file in it.", "{what}");
    answered.assert_unread(what);
}

/// An address of the admin that takes no file takes no form with a file, whoever sends it and
/// whatever proves where it comes from. A visitor has such proof: the session and token a
/// visit to the sign-in page gives anyone, or a line a browser sets and a script can type. A
/// bound on each such form is not a bound on how many are on their way, so none is read at all.
#[laravel::test(app = create)]
async fn an_address_that_takes_no_file_takes_no_form_with_a_file_whoever_sends_it(
    app: Application,
) -> laravel::Result<()> {
    let _one = alone().await;
    people().await?;
    let guest = app.get("/admin/login").await;
    let dees = enter(&app, "Dee").await;
    // Each address with methods it is surely served by. Any other method there is served by
    // another route of the same shape, or is the framework's to answer before a route's
    // middleware: nothing is read either way.
    let addresses: [(&str, &[&str]); 16] = [
        ("/admin/login", &["GET", "POST"]),
        ("/admin/logout", &["POST"]),
        ("/admin/confirm", &["GET", "POST"]),
        ("/admin/profile", &["GET", "PUT"]),
        ("/admin", &["GET"]),
        ("/admin/papers", &["GET", "POST"]),
        ("/admin/films", &["GET", "POST"]),
        ("/admin/films/bulk", &["POST"]),
        ("/admin/films/pick", &["GET"]),
        ("/admin/films/new", &["GET"]),
        ("/admin/papers/1/edit", &["GET", "PUT"]),
        // Pages of the application's own that name no limit, one that names a bare limit
        // without having been made to take files, and a page nothing serves.
        ("/admin/reports/upload", &["POST"]),
        ("/admin/reports/kept", &["PUT", "PATCH", "DELETE"]),
        ("/admin/reports/bare", &["POST"]),
        ("/admin/reports", &["GET", "POST"]),
        ("/admin/nowhere/at/all", &["GET"]),
    ];
    let senders: [(&str, &dyn Fn(Wire) -> Wire); 4] = [
        ("a visitor's own session and token", &|wire| as_the_page(wire, &guest)),
        ("the browser's word, typed by hand", &|wire| {
            wire.header("sec-fetch-site", "same-origin")
        }),
        ("someone signed in who may add films", &|wire| as_the_page(wire, &dees)),
        ("nothing at all", &|wire| wire),
    ];
    for (path, served) in addresses {
        for method in ["POST", "PUT", "PATCH", "DELETE", "GET", "HEAD", "OPTIONS"] {
            for (who, dress) in &senders {
                // As large as the forms that filled a copy's folder: just under 64 kB.
                let wire = dress(Wire {
                    method,
                    ..Wire::post(path, form(63_000))
                });
                let answered = send(&app, wire).await;
                let what = format!("{method} {path} with {who}");
                answered.assert_unread(&what);
                if served.contains(&method) {
                    assert_takes_no_files(&answered, &what);
                } else {
                    // The router's to say: another route of that shape, no route at all, or the
                    // framework's own answer to a question about methods.
                    assert!(
                        [415, 404, 405, 200, 204].contains(&answered.status) && answered.status != 201,
                        "{what}: answered {}",
                        answered.status
                    );
                }
                assert_eq!(on_disk(), (0, 0), "{what}");
            }
        }
    }

    // The refusal goes by what the request says its body is, and what it says is what the
    // framework reads it by: a form's bytes that say nothing of their kind, or say another, are
    // no form with files to the reader either, and nothing of them is written to the folder.
    for kind in [None, Some("text/plain"), Some("application/octet-stream")] {
        let mut wire = as_the_page(Wire::post("/admin/login", nine_megabytes()), &guest)
            .without("content-type")
            .undeclared();
        if let Some(kind) = kind {
            wire = wire.header("content-type", kind);
        }
        let unnamed = send(&app, wire).await;
        assert!(
            unnamed.kept.is_none_or(|kept| kept == (0, 0)),
            "a body that says it is {kind:?}: {:?} in the temporary folder",
            unnamed.kept
        );
        assert_ne!(unnamed.status, 201, "{kind:?}");
        assert_eq!(on_disk(), (0, 0), "{kind:?}");
    }

    // Many at once, each with its end held back, as whoever wants a copy to keep them sends
    // them: none is waited for, and the folder stays empty.
    started(&app).await;
    for (who, dress) in &senders[..2] {
        let mut flights: Vec<Flight> = (0..300)
            .map(|_| Flight::launch(&app, dress(Wire::post("/admin/login", form(63_000))), true))
            .collect();
        let held = futures_util::future::join_all(flights.iter_mut().map(Flight::until_held)).await;
        assert_eq!(
            held.iter().filter(|held| **held).count(),
            0,
            "{who}: forms the copy waits for the end of"
        );
        assert_eq!(on_disk(), (0, 0), "{who}: three hundred forms on their way");
        for flight in flights {
            assert_takes_no_files(&flight.finish().await, who);
        }
    }
    assert_eq!(handed().names(), Vec::<String>::new());

    Ok(())
}

/// A sign-out asks nothing of the form that comes with it. The page's own is read to its end all
/// the same, since a browser that is still sending when the connection ends may lose the answer.
/// One with a file in it is refused by its kind, as at every address that takes none: nothing of
/// it is read, however small it is and whoever sends it, and it signs nobody out.
#[laravel::test(app = create)]
async fn a_sign_out_reads_the_pages_own_form_and_nothing_of_one_with_a_file(app: Application) -> laravel::Result<()> {
    let _one = alone().await;
    people().await?;
    let guest = app.get("/admin/login").await;
    let dees = enter(&app, "Dee").await;
    let from_here = |wire: Wire| wire.header("sec-fetch-site", "same-origin");
    let the_pages = || Form {
        pieces: ["{", "}"].map(Bytes::from).to_vec(),
        length: 2,
    };

    for (who, session) in [("a visitor", &guest), ("someone signed in", &dees)] {
        for file in [10, 63_000, 9_000_000] {
            for kind in [
                "multipart/form-data; boundary=the-tests-own-boundary",
                "Multipart/Mixed",
            ] {
                for declared in [true, false] {
                    let mut wire = from_here(Wire::post("/admin/logout", form(file)).without("content-type"))
                        .header("content-type", kind)
                        .cookies(session);
                    wire.declared = declared;
                    let what = format!("{who}, a file of {file}, {kind}, its length declared: {declared}");
                    let refused = send(&app, wire).await;
                    // What declares more than the framework takes at all is the framework's to refuse.
                    if declared && file == 9_000_000 {
                        refused.assert_unread(&what);
                        assert_eq!(refused.status, 413, "{what}");
                    } else {
                        assert_takes_no_files(&refused, &what);
                    }
                    assert_eq!(on_disk(), (0, 0), "{what}");
                }
            }
        }
    }
    app.get("/admin").with_cookies_from(&dees).await.assert_ok();

    let page = Wire::post("/admin/logout", the_pages())
        .without("content-type")
        .header("content-type", "application/json");
    let left = send(&app, from_here(page).cookies(&dees)).await;
    assert_eq!((left.status, left.pulled), (302, 2), "{}", left.body);
    assert_eq!(app.get("/admin").with_cookies_from(&dees).await.status(), 302);

    Ok(())
}

/// A form refused at an address that takes none is refused in front of the session: nothing is
/// stored for whoever sent it, and the answer sets no cookie. It still carries the admin's
/// headers.
#[laravel::test(app = create_on_database_sessions)]
async fn a_form_refused_where_no_file_is_taken_starts_no_session(app: Application) -> laravel::Result<()> {
    let _one = alone().await;
    people().await?;
    let sessions = async || laravel::db::table("sessions").count().await;
    let before = sessions().await?;

    for path in [
        "/admin/login",
        "/admin/confirm",
        "/admin/papers",
        "/admin/reports/upload",
    ] {
        for typed in [false, true] {
            let mut wire = Wire::post(path, form(63_000));
            if typed {
                wire = wire.header("sec-fetch-site", "same-origin");
            }
            let refused = send(&app, wire).await;
            assert_takes_no_files(&refused, path);
            assert_eq!(refused.header("set-cookie"), None, "{path}");
            assert_eq!(refused.header("cache-control"), Some("no-store, private"), "{path}");
            assert!(refused.header("content-security-policy").is_some(), "{path}");
        }
    }
    assert_eq!(sessions().await?, before, "sessions stored for refused forms");
    // The count sees a session when one is started: a visit to the sign-in page is one.
    app.get("/admin/login").await.assert_ok();
    assert_eq!(sessions().await?, before + 1);

    Ok(())
}

/// The admin's own forms are JSON, and a form without files is a form: both are taken at these
/// addresses as before, and so is an upload at the address made for uploads.
#[laravel::test(app = create)]
async fn the_admins_own_forms_and_an_honest_upload_are_taken_as_before(app: Application) -> laravel::Result<()> {
    let _one = alone().await;
    people().await?;

    // Signing in, as the admin's page sends it and as a plain form sends it.
    let by_page = app
        .post("/admin/login")
        .json(serde_json::json!({ "email": "dee@example.test", "password": PASSWORD }))
        .await;
    by_page.assert_redirect_to("/admin");
    let dees = enter(&app, "Dee").await;
    dees.assert_redirect_to("/admin");
    // A save, sent as a plain form and as the admin's page sends it.
    for (number, json) in [false, true].into_iter().enumerate() {
        let name = format!("Dee {number}");
        let save = app.put("/admin/profile").with_cookies_from(&dees);
        let saved = if json {
            save.json(serde_json::json!({ "values": {
                "name": name, "email": "dee@example.test", "current_password": "", "password": ""
            } }))
            .await
        } else {
            save.form([
                ("values[name]", name.as_str()),
                ("values[email]", "dee@example.test"),
                ("values[current_password]", ""),
                ("values[password]", ""),
            ])
            .await
        };
        assert_eq!(saved.status().as_u16(), 302, "as JSON: {json}: {}", saved.text());
        saved.assert_redirect_to("/admin/profile");
        assert_eq!(named(&name).await?.email, "dee@example.test", "as JSON: {json}");
    }
    // A plain form without files, with its token as a field.
    let bulk = app
        .post("/admin/films/bulk")
        .with_cookies_from(&dees)
        .form([("action", "delete"), ("_token", csrf_of(&dees).as_str())])
        .await;
    // It reaches the list's own handler, which has no such action for films: not the admin's
    // refusal of a form with files, and not the framework's of a forged one.
    assert!(![413, 415].contains(&bulk.status().as_u16()), "{}", bulk.status());
    assert_eq!(bulk.header("x-csrf-error"), None);
    // And an upload.
    let taken = send(&app, film("honest.bin", &dees)).await;
    assert_eq!(taken.status, 201, "{}", taken.body);
    assert_eq!(handed().names(), ["films/honest.bin"]);

    Ok(())
}

/// A page of the application's own made with `takes_files` is counted as a resource's upload
/// address is, from the same count: one person who holds its capability and opens forty
/// unfinished forms there has two let in, and the rest are told to come back with nothing of
/// theirs written. A route that only names a limit was not made to take files, and takes none.
#[laravel::test(app = create)]
async fn a_page_made_to_take_files_is_counted_among_the_uploads_on_their_way(app: Application) -> laravel::Result<()> {
    let _one = alone().await;
    people().await?;
    role_with("importer", &["access_admin", "import_reports", "add_films"]).await?;
    account_as("Ines", "importer").await?;
    let (ines, dees) = (enter(&app, "Ines").await, enter(&app, "Dee").await);
    started(&app).await;
    let report = |session: &TestResponse| as_the_page(Wire::post("/admin/reports/import", form(4_900_000)), session);

    let mut flights: Vec<Flight> = (0..40).map(|_| Flight::launch(&app, report(&ines), true)).collect();
    let held = futures_util::future::join_all(flights.iter_mut().map(Flight::until_held)).await;
    // Two of them are at their last piece, with their file written so far. The others were
    // answered before that.
    assert_eq!(
        held.iter().filter(|held| **held).count(),
        2,
        "forms of forty whose end the copy waits for"
    );
    let (files, bytes) = on_disk();
    assert!(
        files <= 2 && bytes <= 2 * 4_900_000,
        "{files} files, {bytes} bytes wait in the temporary folder for forty forms of one person"
    );
    // The count is the one the upload address has: with two forms on their way at the page,
    // the same person's upload finds no place, and someone else's does.
    assert_eq!(send(&app, film("while-importing.bin", &ines)).await.status, 429);
    assert_eq!(send(&app, film("someone-else.bin", &dees)).await.status, 201);
    let answers = futures_util::future::join_all(flights.into_iter().map(Flight::finish)).await;
    let taken = answers.iter().filter(|answered| answered.status == 200).count();
    assert_eq!(taken, 2, "forms taken of forty sent at once");
    for answered in answers.iter().filter(|answered| answered.status != 200) {
        assert_told_to_come_back(answered, "one of the thirty-eight forms");
    }
    assert_eq!(on_disk(), (0, 0));
    // The places are theirs again.
    assert_eq!(send(&app, report(&ines)).await.status, 200);

    // A route that names a limit and nothing else was not made to take files: the safe side.
    for session in [&ines, &dees] {
        let bare = send(
            &app,
            as_the_page(Wire::post("/admin/reports/bare", form(4_900_000)), session),
        )
        .await;
        assert_takes_no_files(&bare, "a route with a bare limit");
    }
    // Without a file in it, the same page is a page.
    let plain = app
        .post("/admin/reports/bare")
        .with_cookies_from(&dees)
        .form([("_token", csrf_of(&dees).as_str())])
        .await;
    plain.assert_ok();

    Ok(())
}

/// A film of `bytes`, sent as the admin's page sends it.
fn film_of(name: &str, bytes: usize, session: &TestResponse) -> Wire {
    as_the_page(Wire::post("/admin/films/upload", form_with(&[], name, bytes)), session)
}

/// An upload that finds no place, sent by someone who may add there, is answered at once: none
/// of its body is asked for beyond the first piece, and nothing of it is kept or waited for.
///
/// Let go by to its end before it is answered, a browser still sending would read the answer, and one
/// person's uploads could fill a copy's memory. So the copy waits for nothing it will not take, and
/// the page tries again by itself where it hears that there was no place.
#[laravel::test(app = create_with_one_place)]
async fn an_upload_that_finds_no_place_is_answered_at_once_with_its_body_unread(
    app: Application,
) -> laravel::Result<()> {
    let _one = alone().await;
    people().await?;
    role_with("filmer", &["access_admin", "add_films"]).await?;
    for name in ["Fay", "Gil"] {
        account_as(name, "filmer").await?;
    }
    let (dees, fays, gils) = (
        enter(&app, "Dee").await,
        enter(&app, "Fay").await,
        enter(&app, "Gil").await,
    );
    let (coles, sues) = (enter(&app, "Cole").await, enter(&app, "Sue").await);
    started(&app).await;

    // The copy's one place is taken.
    let mut holder = Flight::launch(&app, film("holds-the-place.bin", &dees), true);
    assert!(holder.until_held().await);
    let held = on_disk_when_settled().await;
    assert_eq!(held.0, 1, "the upload that holds the place has its file in the folder");

    // Three megabytes from someone who may add films, whose end never comes: answered all the
    // same, before the end was asked for.
    let mut late = Flight::launch(&app, film_of("no-place.bin", 3_000_000, &fays), true);
    assert!(
        !late.until_held().await,
        "the copy waits for the end of an upload it has no place for"
    );
    assert!(
        !late.open(),
        "the copy still holds the body of an upload it turned away"
    );
    assert_eq!(on_disk(), held, "something of an upload without a place was written");
    assert_told_to_come_back(&late.finish().await, "an upload that found no place");
    assert!(!handed().names().contains(&"films/no-place.bin".to_owned()));
    // It held no place: the holder ends, and someone else is taken at once.
    assert_eq!(holder.finish().await.status, 201);
    assert_eq!(send(&app, film("meanwhile.bin", &gils)).await.status, 201);

    // Whoever may not add there is answered at once as well, as before: someone who may only
    // enter, someone who adds elsewhere, and a guest.
    let mut holder = Flight::launch(&app, film("holds-once-more.bin", &dees), true);
    assert!(holder.until_held().await);
    for (who, session) in [("a subscriber", &sues), ("someone who adds stamps", &coles)] {
        let refused = send(&app, film_of("not-theirs.bin", 3_000_000, session)).await;
        refused.assert_unread(who);
        assert_eq!(refused.status, 403, "{who}");
    }
    let guest = send(
        &app,
        Wire::post("/admin/films/upload", form(3_000_000))
            .header("sec-fetch-site", "same-origin")
            .header("accept", "application/json"),
    )
    .await;
    guest.assert_unread("a guest");
    assert_eq!(guest.status, 401);
    // A length declared over the resource's room is told so, place or no place.
    let over = send(
        &app,
        as_the_page(Wire::post("/admin/stamps/upload", form(3_000_000)), &coles),
    )
    .await;
    over.assert_unread("an upload that declares too much, with no place free");
    assert_eq!(over.status, 413);
    // One that declares none is told to come back like any other. It is measured when it has
    // a place: then it is read as far as the resource takes and told that it is too large.
    let undeclared = || as_the_page(Wire::post("/admin/stamps/upload", form(3_000_000)).undeclared(), &coles);
    assert_told_to_come_back(
        &send(&app, undeclared()).await,
        "an upload that declares no length, with no place free",
    );
    assert_eq!(holder.finish().await.status, 201);
    let measured = send(&app, undeclared()).await;
    assert_eq!(measured.status, 413, "{}", measured.body);
    assert!(
        measured.pulled <= STAMP as usize + 64 * 1024 + 2 * PIECE,
        "{} bytes of an upload were read where {STAMP} are taken",
        measured.pulled
    );
    assert_eq!(on_disk(), (0, 0));

    Ok(())
}

/// Sends every one of `uploads` with its body's end held back and never let go, and asserts:
/// each was answered before its end was asked for, with nothing of it read beyond its first
/// piece, and the application has let go of every one of them: none is left waiting. Returns
/// the answers.
///
/// They are started twenty at a time, and those already started stay as they are while the next
/// twenty go: an upload that the application waits for is still waited for at the end, however
/// many came after it. (Each asks the database who is sending, and a test has one connection
/// to it, which is waited for five seconds: three hundred at one moment on a busy machine ran
/// out of that time, which says nothing of uploads.)
async fn none_is_waited_for(app: &Application, uploads: Vec<Wire>, what: &str) -> Vec<Answered> {
    let sent = uploads.len();
    let mut uploads = uploads.into_iter().peekable();
    let mut flights = Vec::with_capacity(sent);
    let mut waited = 0;
    while uploads.peek().is_some() {
        let mut wave: Vec<Flight> = uploads
            .by_ref()
            .take(20)
            .map(|upload| Flight::launch(app, upload, true))
            .collect();
        let held = futures_util::future::join_all(wave.iter_mut().map(Flight::until_held)).await;
        waited += held.iter().filter(|held| **held).count();
        flights.append(&mut wave);
    }
    assert_eq!(waited, 0, "{what}: uploads of {sent} whose end the copy waits for");
    assert_eq!(
        flights.iter().filter(|flight| flight.open()).count(),
        0,
        "{what}: uploads of {sent} the copy still holds"
    );
    let answers = futures_util::future::join_all(flights.into_iter().map(Flight::finish)).await;
    for answered in &answers {
        answered.assert_unread(what);
    }

    answers
}

/// One person who holds their two places and opens three hundred more uploads, each declaring
/// ten megabytes and never sending its end, has every one of them answered at once. Nothing of
/// them is read or kept, and afterwards the copy holds no upload of theirs but the two that
/// have places: no request is left waiting.
///
/// A body's pieces are there for the asking in these tests, so "nothing but the first piece
/// was asked for" says more than a slow sender would show: not even what had been sent was
/// taken. While refused uploads were let go by, each of these was read to its last piece and
/// waited for there, for five minutes, with no count of how many.
#[laravel::test(app = create)]
async fn someone_who_holds_their_places_has_every_further_upload_answered_at_once(
    app: Application,
) -> laravel::Result<()> {
    let _one = alone().await;
    people().await?;
    let (dees, coles) = (enter(&app, "Dee").await, enter(&app, "Cole").await);
    started(&app).await;

    let mut holders: Vec<Flight> = (0..2)
        .map(|number| Flight::launch(&app, film(&format!("holds-{number}.bin"), &dees), true))
        .collect();
    assert_eq!(
        futures_util::future::join_all(holders.iter_mut().map(Flight::until_held)).await,
        [true, true]
    );
    let held = on_disk_when_settled().await;
    assert_eq!(held.0, 2);
    // The count sees an upload that is waited for: the two that have places are open.
    assert_eq!(holders.iter().filter(|holder| holder.open()).count(), 2);

    let flood: Vec<Wire> = (0..300)
        .map(|number| film_of(&format!("flood-{number}.bin"), 10_000_000, &dees))
        .collect();
    for answered in none_is_waited_for(&app, flood, "someone who holds their two places").await {
        assert_told_to_come_back(&answered, "one of three hundred further uploads");
    }
    assert_eq!(
        on_disk(),
        held,
        "the temporary folder after three hundred further uploads"
    );
    // Someone else is taken meanwhile, and the two that have places go through.
    assert_eq!(send(&app, stamp("someone-else.bin", &coles)).await.status, 201);
    for holder in holders {
        assert_eq!(holder.finish().await.status, 201);
    }
    assert_eq!(on_disk(), (0, 0));
    // Both places are theirs again.
    for name in ["after-a.bin", "after-b.bin"] {
        assert_eq!(send(&app, film(name, &dees)).await.status, 201);
    }

    Ok(())
}

/// The same at a page of the application's own made with `takes_files`: it has the one door.
#[laravel::test(app = create)]
async fn someone_who_holds_their_places_at_a_page_made_for_files_has_every_further_form_answered_at_once(
    app: Application,
) -> laravel::Result<()> {
    let _one = alone().await;
    people().await?;
    role_with("importer", &["access_admin", "import_reports"]).await?;
    account_as("Ines", "importer").await?;
    let (ines, dees) = (enter(&app, "Ines").await, enter(&app, "Dee").await);
    started(&app).await;
    let report = || as_the_page(Wire::post("/admin/reports/import", form(4_900_000)), &ines);

    let mut holders: Vec<Flight> = (0..2).map(|_| Flight::launch(&app, report(), true)).collect();
    assert_eq!(
        futures_util::future::join_all(holders.iter_mut().map(Flight::until_held)).await,
        [true, true]
    );
    let held = on_disk_when_settled().await;

    let flood: Vec<Wire> = (0..300).map(|_| report()).collect();
    for answered in none_is_waited_for(&app, flood, "someone who holds their two places at a page").await {
        assert_told_to_come_back(&answered, "one of three hundred further forms");
    }
    assert_eq!(
        on_disk(),
        held,
        "the temporary folder after three hundred further forms"
    );
    assert_eq!(send(&app, film("someone-else.bin", &dees)).await.status, 201);
    for holder in holders {
        assert_eq!(holder.finish().await.status, 200);
    }
    assert_eq!(on_disk(), (0, 0));

    Ok(())
}

/// Another refusal that waits for no body: at a screen that asks for the password again, an
/// upload from someone who typed it too long ago is told so at once, with none of its body
/// asked for, however many they send, for the reason given at `an_upload_that_finds_no_place_is_answered_at_once_with_its_body_unread`.
#[laravel::test(app = create)]
async fn an_upload_that_needs_the_password_first_is_answered_at_once_with_its_body_unread(
    app: Application,
) -> laravel::Result<()> {
    use laravel::time::ToSpan;

    let _one = alone().await;
    people().await?;
    role_with("notary", &["access_admin", "add_deeds"]).await?;
    account_as("Nora", "notary").await?;
    let noras = enter(&app, "Nora").await;
    started(&app).await;
    app.travel(16.minutes());

    let aged: Vec<Wire> = (0..300)
        .map(|number| {
            let sent = form_with(&[], &format!("aged-{number}.bin"), 10_000_000);
            as_the_page(Wire::post("/admin/deeds/upload", sent), &noras)
        })
        .collect();
    for answered in none_is_waited_for(&app, aged, "someone who typed the password too long ago").await {
        assert_eq!(answered.status, 403, "{}", answered.body);
        assert!(
            answered.body.contains("Type your password again first"),
            "{}",
            answered.body
        );
    }
    assert_eq!(on_disk(), (0, 0), "something of them was written");
    assert_eq!(handed().names(), Vec::<String>::new());

    Ok(())
}

/// The same application with one place, and no limit of the framework's on the wait for a
/// piece of a body.
fn create_with_one_place_and_no_wait_per_piece() -> Application {
    temporary();
    let handed = Handed::default();
    HANDED.with(|made| *made.borrow_mut() = Some(handed.clone()));

    host(handed)
        .with_env("ADMIN_UPLOADS_AT_ONCE", "1")
        .with_env("SERVER_BODY_TIMEOUT", "0")
        .create()
}

/// A refused upload whose body stops coming is not waited for: it is answered with the rest of
/// it unasked, and the copy has let go of it. No time is given to it at all: the answer is there
/// while the body's end is still held back.
#[laravel::test(app = create_with_one_place)]
async fn a_refused_upload_whose_body_stops_coming_is_answered_with_the_rest_unasked(
    app: Application,
) -> laravel::Result<()> {
    answered_with_the_rest_unasked(&app).await
}

/// And where the framework waits for a piece without limit, the same: nothing here rests on a
/// limit, since nothing waits.
#[laravel::test(app = create_with_one_place_and_no_wait_per_piece)]
async fn a_refused_upload_is_not_waited_for_where_the_framework_waits_without_limit(
    app: Application,
) -> laravel::Result<()> {
    answered_with_the_rest_unasked(&app).await
}

async fn answered_with_the_rest_unasked(app: &Application) -> laravel::Result<()> {
    let _one = alone().await;
    people().await?;
    role_with("filmer", &["access_admin", "add_films"]).await?;
    account_as("Fay", "filmer").await?;
    let (dees, fays) = (enter(app, "Dee").await, enter(app, "Fay").await);
    started(app).await;
    let mut holder = Flight::launch(app, film("holds-the-place.bin", &dees), true);
    assert!(holder.until_held().await);

    let mut stalled = Flight::launch(app, film_of("stalled.bin", 3_000_000, &fays), true);
    assert!(
        !stalled.until_held().await,
        "the copy waits for the end of an upload it has no place for"
    );
    assert!(
        !stalled.open(),
        "the copy still holds the body of an upload it turned away"
    );
    assert!(holder.open(), "the upload that has the place is still waited for");
    assert_told_to_come_back(&stalled.finish().await, "an upload whose body stops coming");
    assert_eq!(holder.finish().await.status, 201);
    assert_eq!(on_disk(), (0, 0));

    Ok(())
}

/// The log line that says a copy's places are all taken names who holds them: the ids of the
/// signed-in users, each with how many. It names nobody else, and nothing of any request: it
/// is written apart from the request that was turned away, so the whole line, with what the
/// log puts in front of a line's own fields, says nothing of that request either.
#[laravel::test(app = create)]
async fn the_log_names_who_holds_a_copys_places_and_nothing_of_a_request(app: Application) -> laravel::Result<()> {
    let _one = alone().await;
    people().await?;
    role_with("filmer", &["access_admin", "add_films"]).await?;
    let mut sessions = Vec::new();
    let mut ids = Vec::new();
    for name in ["Hal", "Ivy", "Jon"] {
        ids.push(account_as(name, "filmer").await?.id.to_string());
        sessions.push(enter(&app, name).await);
    }
    started(&app).await;
    logged("");

    // The log sees where a line is written: one a resource writes while it has a file is
    // written in its request, and in the framework's span for it.
    assert_eq!(
        send(&app, film("noted-by-the-resource.bin", &sessions[2])).await.status,
        201
    );
    let control = logged("a line a resource wrote while it had a file");
    assert_eq!(control.len(), 1, "{control:?}");
    assert!(
        control[0].starts_with("request{…}: request: "),
        "a line written in a request does not say so: {}",
        control[0]
    );

    // Two people hold two places each: all four of the copy's.
    let mut flights: Vec<Flight> = [0, 0, 1, 1]
        .into_iter()
        .enumerate()
        .map(|(number, who)| Flight::launch(&app, film(&format!("held-{number}.bin"), &sessions[who]), true))
        .collect();
    let held = futures_util::future::join_all(flights.iter_mut().map(Flight::until_held)).await;
    assert_eq!(held, [true; 4]);
    // A third person is turned away, twice, with a name of their own choosing on the file.
    for _ in 0..2 {
        let late = send(&app, film("late-<script>.bin", &sessions[2])).await;
        assert_eq!(late.status, 429, "{}", late.body);
    }
    let said = logged("every place for an upload on its way is taken");
    assert_eq!(said.len(), 1, "the log said it {} times: {said:?}", said.len());
    let both: std::collections::BTreeMap<&str, usize> = [(ids[0].as_str(), 2), (ids[1].as_str(), 2)].into();
    let holders = format!("holders={both:?} others=0");
    assert!(said[0].contains(&holders), "{} is not in: {}", holders, said[0]);
    assert!(said[0].contains("places=4"), "{}", said[0]);
    // The whole line begins with its own words: no request and no span stands in front.
    assert!(
        said[0].starts_with("message=Admin: every place"),
        "the line was written in a request, or in a span: {}",
        said[0]
    );
    for chosen in [
        "Hal",
        "Ivy",
        "Jon",
        "example.test",
        "films",
        "late",
        "script",
        "held-",
        "request",
        "POST",
        "/admin",
        &format!("{:?}", ids[2]),
    ] {
        assert!(!said[0].contains(chosen), "the line names {chosen}: {}", said[0]);
    }
    for flight in flights {
        assert_eq!(flight.finish().await.status, 201);
    }

    Ok(())
}

/// An upload's handler is given five minutes where a page's has thirty seconds: a file its
/// resource takes forty seconds over is taken.
#[laravel::test(app = create)]
async fn an_upload_is_given_longer_than_a_page_is(app: Application) -> laravel::Result<()> {
    let _one = alone().await;
    people().await?;
    let dees = enter(&app, "Dee").await;
    started(&app).await;

    let mut slow = Flight::launch(&app, film("unhurried-film.bin", &dees), false);
    let resource_began = handed().1.slow.clone();
    match futures_util::future::select(Box::pin(resource_began.notified()), &mut slow.answer).await {
        futures_util::future::Either::Left(_) => {}
        futures_util::future::Either::Right(_) => panic!("answered before the resource had the file"),
    }
    tokio::time::pause();
    // Past a page's thirty seconds, with the resource still at work: no answer yet. (Moved in
    // two steps: in one, the resource would be done at the moment the time is looked at.)
    tokio::time::advance(std::time::Duration::from_secs(31)).await;
    let early = futures_util::future::poll_immediate(&mut slow.answer).await;
    assert_eq!(
        early.map(|(parts, _)| parts.status.as_u16()),
        None,
        "answered at a page's thirty seconds"
    );
    tokio::time::advance(std::time::Duration::from_secs(10)).await;
    tokio::time::resume();
    let taken = slow.finish().await;
    assert_eq!(taken.status, 201, "{}", taken.body);
    assert_eq!(handed().names(), ["films/unhurried-film.bin"]);

    Ok(())
}

/// A resource that stops taking uploads while one is on its way is handed nothing: the
/// handler asks again whether uploads are taken, once the body has arrived.
#[laravel::test(app = create)]
async fn a_resource_that_stops_taking_uploads_meanwhile_is_handed_nothing(app: Application) -> laravel::Result<()> {
    let _one = alone().await;
    people().await?;
    let dees = enter(&app, "Dee").await;
    let attic = |name: &str| as_the_page(Wire::post("/admin/attic/upload", form_with(&[], name, 300_000)), &dees);

    assert_eq!(send(&app, attic("while-open.bin")).await.status, 201);
    let shut = handed().1.shut.clone();
    let late = send_while(&app, attic("while-shutting.bin"), async || {
        shut.store(true, Ordering::SeqCst);
        Ok(())
    })
    .await;
    assert_eq!(late.status, 404, "{}", late.body);
    assert_eq!(handed().names(), ["attic/while-open.bin"]);

    Ok(())
}

/// The same application with seventeen places.
fn create_with_seventeen_places() -> Application {
    temporary();
    keep_the_log();
    let handed = Handed::default();
    HANDED.with(|made| *made.borrow_mut() = Some(handed.clone()));

    host(handed).with_env("ADMIN_UPLOADS_AT_ONCE", "17").create()
}

/// A copy told to have many places names sixteen holders in a line and says how many more
/// there are: the line's length is not the number of places.
#[laravel::test(app = create_with_seventeen_places)]
async fn the_log_names_sixteen_holders_at_most_and_counts_the_rest(app: Application) -> laravel::Result<()> {
    let _one = alone().await;
    people().await?;
    role_with("filmer", &["access_admin", "add_films"]).await?;
    let mut sessions = Vec::new();
    for number in 0..18 {
        account_as(&format!("Kit{number}"), "filmer").await?;
        sessions.push(enter(&app, &format!("Kit{number}")).await);
    }
    started(&app).await;
    logged("");

    let mut flights: Vec<Flight> = sessions[..17]
        .iter()
        .map(|session| Flight::launch(&app, film("one-of-many.bin", session), true))
        .collect();
    futures_util::future::join_all(flights.iter_mut().map(Flight::until_held)).await;
    assert_eq!(on_disk().0, 17);
    assert_eq!(send(&app, film("the-eighteenth.bin", &sessions[17])).await.status, 429);
    let said = logged("every place for an upload on its way is taken");
    assert_eq!(said.len(), 1, "{said:?}");
    let named = said[0]
        .split("holders={")
        .nth(1)
        .and_then(|rest| rest.split('}').next())
        .expect("the line names holders");
    assert_eq!(named.matches(": 1").count(), 16, "{}", said[0]);
    assert!(said[0].contains("others=1 "), "{}", said[0]);
    assert!(said[0].contains("places=17"), "{}", said[0]);
    drop(flights);
    assert_eq!(on_disk(), (0, 0));

    Ok(())
}
