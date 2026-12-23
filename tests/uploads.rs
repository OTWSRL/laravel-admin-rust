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

use std::cell::RefCell;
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
use laravel::http::{HeaderMap, UploadedFile};
use laravel::prelude::Request;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use laravel_http::axum::body::{Body, Bytes};
use laravel_http::axum::extract::ConnectInfo;
use laravel_http::axum::http;
use otwdesign_admin::{
    Action, Column, Holds, Invalid, ListQuery, Listing, RegistersAdmin, Resource, Row, UploadPlace, Uploads,
};
use spatie_permission::{HasRoles, PermissionRegistrar};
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

/// Every line the admin logged in this test binary, as `field=value` pairs.
static LINES: Mutex<Vec<String>> = Mutex::new(Vec::new());

struct Log;

struct Line<'a>(&'a mut String);

impl Visit for Line<'_> {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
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
        let mut line = String::new();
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

/// What the test's resources were handed, for the application of the running test.
#[derive(Clone, Default)]
struct Handed(Arc<Mutex<Vec<String>>>, Kept);

/// What a resource holds on to after its request is over, as one does whose work outlives it.
#[derive(Clone, Default)]
struct Kept {
    places: Arc<Mutex<Vec<UploadPlace>>>,
    /// Told when a resource has begun to take its time over a file.
    slow: Arc<tokio::sync::Notify>,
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
/// its first line runs, the framework has read the form.
async fn import(request: Request) -> laravel::Result<&'static str> {
    otwdesign_admin::authorize(&request, "import_reports").await?;

    Ok("Imported.")
}

async fn own_page() -> &'static str {
    "The application's own."
}

fn host(handed: Handed) -> laravel::foundation::ApplicationBuilder {
    base()
        .with_auth(|auth, _| {
            auth.session::<laravel::model::Users<Account>>();
        })
        .with_providers(|providers| {
            providers.add(otwdesign_admin::service_provider::<Account>());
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
            admin.routes(|route| {
                // As the README writes it, line for line.
                route
                    .post("/reports/import", import)
                    .middleware(LimitUploads::megabytes(5))
                    .middleware(Holds("import_reports"));
                // A page of the application's own at an address shaped like an upload's.
                route.post("/reports/upload", own_page);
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

/// Where the application on file sessions keeps them.
fn session_files() -> PathBuf {
    temporary().join("sessions")
}

/// And on sessions kept in files.
fn create_on_file_sessions() -> Application {
    temporary();
    let handed = Handed::default();
    HANDED.with(|made| *made.borrow_mut() = Some(handed.clone()));
    let _ = std::fs::remove_dir_all(session_files());

    host(handed)
        .with_env("SESSION_DRIVER", "file")
        .with_config(|config, _| config.session.files = session_files())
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
        // Spellings the router serves as the address for uploads.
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
                assert_eq!(refused.status, 403, "{what}: {}", refused.body);
            }
        }
        // And with no header at all.
        let bare = send(&app, Wire::post(path, nine_megabytes())).await;
        bare.assert_unread(&format!("{path} with no header"));
        assert_eq!(bare.status, 403, "{path}: {}", bare.body);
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
            assert_eq!(refused.status, 403, "{path}: {}", refused.body);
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
            assert_eq!(
                (refused.status, refused.pulled, refused.kept),
                (403, 0, None),
                "{path} with {token:?}: {}",
                refused.body
            );
        }
    }

    Ok(())
}

/// The same at the addresses that take a form from anyone or from an application's own page:
/// the sign-in, where a form's length is not declared so that the framework's own limit can't
/// answer first, and the page the README teaches.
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
                assert_eq!(refused.status, 403, "{path} with {what}: {}", refused.body);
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
            assert_eq!(outright.status, if served { 403 } else { 405 }, "{what}");
            // Named in a header, and named in a field in front of the file.
            let by_header = send(
                &app,
                dress(Wire::post(path, nine_megabytes()).header("x-http-method-override", method)),
            )
            .await;
            assert_eq!(
                (by_header.status, by_header.pulled, by_header.kept),
                (if served { 403 } else { 405 }, 0, None),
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
                if served { 403 } else { 405 },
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
    for (what, a_form, kinds) in &kinds {
        for declared in [true, false] {
            let mut wire = Wire::post("/admin/films/upload", nine_megabytes())
                .without("content-type")
                .header("x-xsrf-token", "x");
            for kind in kinds {
                wire = wire.header("content-type", kind);
            }
            if !declared {
                wire = wire.undeclared();
            }
            let refused = send(&app, wire).await;
            refused.assert_unread(&format!("{what}, length declared: {declared}"));
            let expected = if declared && !a_form { 413 } else { 403 };
            assert_eq!(refused.status, expected, "{what}, length declared: {declared}");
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

        // The sign-in address takes a form from anyone who proves where it comes from, and reads
        // it: no further than the 64 kB every address but an upload's takes of a form with files.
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
        assert_eq!(sign_in.status, 413, "{what}: {}", sign_in.body);
        assert!(
            sign_in.pulled <= 64 * 1024 + 2 * PIECE,
            "{what}: the sign-in pulled {} bytes",
            sign_in.pulled
        );
        assert_eq!(sign_in.kept, None, "{what}");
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

/// A request that only reads is held to the rule as well when it says it carries a form with
/// files: the framework reads the body of any request whose handler takes the request, a `GET`
/// too, and the sign-in page is such a handler that anyone reaches. No page of the admin's, and
/// no browser's visit, sends such a body with a `GET`.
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
                    (403, 0, None),
                    "{method} {path}, a guest's cookie: {with_cookie}"
                );
            }
        }
    }
    // With the browser's word, or the session's token, the page is a page, and reads what a
    // form's text needs and no more.
    let page = send(
        &app,
        Wire {
            method: "GET",
            ..Wire::post("/admin/login", form(10))
        }
        .header("sec-fetch-site", "same-origin"),
    )
    .await;
    assert_eq!(page.status, 200, "{}", page.body);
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
    assert_eq!(long.status, 413, "{}", long.body);
    assert!(long.pulled <= 64 * 1024 + 2 * PIECE, "{} pulled", long.pulled);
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
    // The other spellings of an upload's address are the router's to read, and it reads them
    // as that resource's own route: the same limit and the same person asked.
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
        assert_eq!(over.status, 413, "{path}: {}", over.body);
        assert!(
            over.pulled <= STAMP as usize + 64 * 1024 + 2 * PIECE,
            "{path}: {} pulled",
            over.pulled
        );
        assert_eq!(answers(&sues, path).await, 403, "{path} for someone who may only enter");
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
            Meanwhile::SessionsEnded => match laravel::config().session.driver {
                laravel::config::session::Driver::Database => {
                    let ended = laravel::db::table("sessions").delete().await?;
                    assert!(ended >= 1, "the session was a row");
                }
                laravel::config::session::Driver::File => {
                    let files: Vec<_> = std::fs::read_dir(session_files())?.filter_map(Result::ok).collect();
                    assert!(!files.is_empty(), "the session was a file");
                    for file in files {
                        std::fs::remove_file(file.path())?;
                    }
                }
                _ => panic!("this application's sessions can't be seen ending"),
            },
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
    }
    assert_eq!(handed().names().len(), 2, "{:?}", handed().names());
    assert_eq!(on_disk(), (0, 0));

    Ok(())
}

/// The same where sessions are files: a session that was ended is a file that is gone.
#[laravel::test(app = create_on_file_sessions)]
async fn a_session_kept_in_a_file_and_ended_meanwhile_hands_nothing_on(app: Application) -> laravel::Result<()> {
    let _one = alone().await;
    people().await?;

    let (through, handed_on) = upload_while(&app, 0, Meanwhile::Nothing).await?;
    assert_eq!(through.status, 201, "{}", through.body);
    assert!(handed_on);
    let (refused, handed_on) = upload_while(&app, 1, Meanwhile::SessionsEnded).await?;
    assert_eq!(refused.status, 403, "{}", refused.body);
    assert!(!handed_on);
    let (refused, handed_on) = upload_while(&app, 2, Meanwhile::RoleTakenAway).await?;
    assert_eq!(refused.status, 403, "{}", refused.body);
    assert!(!handed_on);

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
/// own format, with nothing of it read.
#[track_caller]
fn assert_told_to_come_back(answered: &Answered, what: &str) {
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
    answered.assert_unread(what);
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
    let held = futures_util::future::join_all(flights.iter_mut().map(Flight::until_held)).await;
    let let_in = held.iter().filter(|held| **held).count();
    assert_eq!(let_in, 2, "{let_in} of forty uploads at once were let in");
    let (files, bytes) = on_disk();
    assert!(
        files <= 2 && bytes <= 700_000,
        "{files} files, {bytes} bytes wait in the temporary folder"
    );
    // The two go through when their senders let them, and the rest were answered long before.
    let answers = futures_util::future::join_all(flights.into_iter().map(Flight::finish)).await;
    for (answered, held) in answers.iter().zip(&held) {
        if *held {
            assert_eq!(answered.status, 201, "{}", answered.body);
        } else {
            assert_told_to_come_back(answered, "one of the thirty-eight");
        }
    }
    assert_eq!(handed().names().len(), 2);
    // Both places are theirs again.
    for name in ["after-a.bin", "after-b.bin"] {
        let after = send(&app, film(name, &dees)).await;
        assert_eq!(after.status, 201, "{}", after.body);
    }
    // With the method named in a header the framework's own look before routing steps aside,
    // and with the browser's word in place of a token so does its look for a token field: then
    // nothing at all is pulled of an upload that finds no place.
    let mut two: Vec<Flight> = (0..2)
        .map(|number| Flight::launch(&app, film(&format!("two-{number}.bin"), &dees), true))
        .collect();
    assert_eq!(
        futures_util::future::join_all(two.iter_mut().map(Flight::until_held)).await,
        [true, true]
    );
    let third = send(
        &app,
        Wire::post("/admin/films/upload", form_with(&[], "third.bin", 300_000))
            .cookies(&dees)
            .header("sec-fetch-site", "same-origin")
            .header("x-http-method-override", "POST"),
    )
    .await;
    assert_eq!(
        (third.status, third.pulled, third.kept),
        (429, 0, None),
        "{}",
        third.body
    );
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
    assert_eq!(held.iter().filter(|held| **held).count(), 4, "{held:?}");
    // A sixth person, a moment later, is told the same, and so is the fifth again.
    for session in [&sessions[5], &sessions[4]] {
        let late = send(&app, film("late-<script>.bin", session)).await;
        assert_told_to_come_back(&late, "someone who comes while every place is taken");
    }
    let said = logged("every place for an upload on its way is taken");
    assert_eq!(said.len(), 1, "the log said it {} times: {said:?}", said.len());
    assert!(said[0].contains("places=4"), "{}", said[0]);
    for chosen in ["Flo", "films", "late", "script", "crowd"] {
        assert!(!said[0].contains(chosen), "the line names {chosen}: {}", said[0]);
    }
    let answers = futures_util::future::join_all(flights.into_iter().map(Flight::finish)).await;
    for (answered, held) in answers.iter().zip(&held) {
        if *held {
            assert_eq!(answered.status, 201, "{}", answered.body);
        } else {
            assert_told_to_come_back(answered, "the fifth");
        }
    }
    // One person's own limit comes first: at their two, they are turned away with room left.
    let mut two: Vec<Flight> = (0..3)
        .map(|number| Flight::launch(&app, film(&format!("own-{number}.bin"), &sessions[0]), true))
        .collect();
    let held = futures_util::future::join_all(two.iter_mut().map(Flight::until_held)).await;
    assert_eq!(held.iter().filter(|held| **held).count(), 2);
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
    // And the upload address takes nothing, with none of the body asked for.
    let refused = send(&app, deed("aged.bin", 9_000_000)).await;
    assert_eq!(refused.status, 403, "{}", refused.body);
    assert!(
        refused.body.contains("Type your password again first"),
        "{}",
        refused.body
    );
    assert!(
        refused.pulled <= PEEKED && refused.kept.is_none(),
        "{} bytes of an upload that needed the password first were pulled",
        refused.pulled
    );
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
    // A form without a declared length, and one that declares less than the framework's 2 MB,
    // get as far as the admin, and its headers.
    for wire in [
        Wire::post("/admin/login", form(3_000_000)).undeclared(),
        Wire::post("/admin/login", form(70_000)),
    ] {
        let answered = send(&app, wire).await;
        assert_eq!(answered.status, 403);
        for header in THE_ADMINS {
            assert!(
                carries(&answered, header),
                "{}: {:?}",
                header.0,
                answered.header(header.0)
            );
        }
    }

    Ok(())
}
