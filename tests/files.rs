//! Forms with files in them, sent to the admin's addresses.
//!
//! The framework writes the files of such a form to the temporary folder as they arrive, when
//! the forgery check reads the form to look for its token: before the admin knows who is asking,
//! and up to 16 MB unless a route says otherwise. No form of the admin's has a file in it, and none
//! is taken but at an address that was made for one: anywhere else such a form is refused from
//! its headers, with nothing of it written. These tests point the framework's temporary files at a folder of their own and watch what is
//! written there while a request is answered.
#![cfg(unix)]

mod common;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread::JoinHandle;

use common::*;
use laravel::http::client::Attachment;
use laravel::http::middleware::LimitUploads;
use laravel::prelude::Request;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use otwdesign_admin::RegistersAdmin;
use percent_encoding::percent_decode_str;

/// One megabyte.
const MEGABYTE: usize = 1024 * 1024;

/// The tests here share one folder and count what is in it, so they run one at a time.
static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// The folder the framework writes a form's files to while these tests run: one of this test
/// program's own, under Cargo's folder for tests, so that nothing else writes there.
fn folder() -> &'static Path {
    static FOLDER: OnceLock<PathBuf> = OnceLock::new();

    FOLDER.get_or_init(|| {
        let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("form-files-{}", std::process::id()));
        std::fs::create_dir_all(&folder).expect("a folder for the forms' files");
        tempfile::env::override_temp_dir(&folder).expect("nothing chose the temporary folder before this");

        folder
    })
}

/// The files of forms that are in the folder now, and their sizes together.
fn in_the_folder() -> (usize, u64) {
    let Ok(entries) = std::fs::read_dir(folder()) else {
        return (0, 0);
    };
    let (mut files, mut bytes) = (0, 0);
    for entry in entries.flatten() {
        if entry.file_name().to_string_lossy().starts_with("laravel-upload-") {
            files += 1;
            bytes += entry.metadata().map_or(0, |file| file.len());
        }
    }

    (files, bytes)
}

/// Looks into the folder again and again while a request is answered, and keeps the most it saw.
struct Watch {
    stop: Arc<AtomicBool>,
    most: Arc<AtomicU64>,
    looking: JoinHandle<()>,
}

impl Watch {
    fn start() -> Self {
        let (stop, most) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicU64::new(0)));
        let (stopped, seen) = (Arc::clone(&stop), Arc::clone(&most));
        let looking = std::thread::spawn(move || {
            while !stopped.load(Ordering::Relaxed) {
                seen.fetch_max(in_the_folder().1, Ordering::Relaxed);
            }
        });

        Self { stop, most, looking }
    }

    /// The most bytes that were in the folder at any look.
    fn most(self) -> u64 {
        self.stop.store(true, Ordering::Relaxed);
        self.looking.join().expect("the watch ran to its end");

        self.most.load(Ordering::Relaxed)
    }
}

/// What a page's handler found in the folder when it was called: the form has been read by
/// then, files and all, and they are there until the request is answered.
///
/// The watch can't be asked that. It looks again and again from a thread of its own, and on a
/// busy machine it gets a turn while a file is half written and its next turn when the file is
/// gone: fifteen of forty runs of this file failed that way beside sixty busy loops, each with
/// "the watch saw" some part of the two megabytes. What the watch must NOT see (more than a
/// form's worth, anything at all) it can only fail to see, which fails no test; what must have
/// been there is read here, by the page itself, at a moment that doesn't depend on a turn.
static AT_THE_PAGE: AtomicU64 = AtomicU64::new(0);

/// The bytes the last page that was called found in the folder, once.
fn at_the_page() -> u64 {
    AT_THE_PAGE.swap(0, Ordering::SeqCst)
}

/// Reads the form it is sent, as a page that takes a file does.
async fn taken(mut request: Request) -> laravel::Result<&'static str> {
    AT_THE_PAGE.store(in_the_folder().1, Ordering::SeqCst);
    request.load_input().await?;

    Ok("Taken.")
}

/// A page that takes a file as the handler alone would write it: the form is read, files and
/// all, before the first line that asks who is sending it.
async fn imported(mut request: Request) -> laravel::Result<&'static str> {
    AT_THE_PAGE.store(in_the_folder().1, Ordering::SeqCst);
    otwdesign_admin::authorize(&request, "delete_accounts").await?;
    request.load_input().await?;

    Ok("Imported.")
}

/// The usual host, with pages of its own under the admin that a form is sent to: one that says
/// nothing of files, one whose route only names a limit, which was not made to take files, and
/// two that were: for whoever may enter the admin, and for whoever holds a capability.
fn with_pages_of_its_own() -> Application {
    folder();

    bare()
        .with_services(|app| {
            app.admin().routes(|route| {
                route.post("/reports", taken);
                otwdesign_admin::takes_files(route.post("/reports/import", taken), 3, "access_admin");
                route
                    .post("/reports/bare", imported)
                    .middleware(LimitUploads::bytes(3 * MEGABYTE));
                otwdesign_admin::takes_files(route.post("/reports/sales", imported), 3, "delete_accounts");
            });
        })
        .create()
}

/// A form with one file of `bytes` bytes in it, sent to `path`. `session` is whose cookies it
/// carries; a guest has none.
async fn send(
    app: &Application,
    method: &str,
    path: &str,
    session: Option<&TestResponse>,
    bytes: usize,
) -> (TestResponse, u64) {
    let asked = laravel::http::Method::from_bytes(method.as_bytes()).expect("a method");
    let mut request = app
        .request(asked, path)
        .attach("file", Attachment::from_data(vec![b'a'; bytes], "takings.csv"));
    if let Some(session) = session {
        request = request.with_cookies_from(session);
    }
    let watch = Watch::start();
    let answer = request.await;

    (answer, watch.most())
}

/// Every address a form can be sent to under the admin's path, but a page that was made to take
/// files.
const DOORS: [(&str, &str); 10] = [
    ("POST", "/admin/login"),
    ("POST", "/admin/logout"),
    ("POST", "/admin/confirm"),
    ("PUT", "/admin/profile"),
    ("POST", "/admin/accounts"),
    ("POST", "/admin/accounts/bulk"),
    ("PUT", "/admin/accounts/1/edit"),
    ("POST", "/admin/reports"),
    ("POST", "/admin/reports/bare"),
    ("POST", "/admin/nowhere"),
];

/// No address under the admin's path takes anything of a form with files unless it was made to,
/// whoever sends it: the form is refused from its headers, and nothing of it is ever in the
/// temporary folder. (The framework answers first where the length a form states is over the
/// limits of its route: `413`, with nothing read either.) A stranger could otherwise have the site store files by
/// sending them to the sign-in address, and so could anyone signed in to the application.
#[laravel::test(app = with_pages_of_its_own)]
async fn no_address_of_the_admins_takes_the_files_of_a_form(app: Application) -> laravel::Result<()> {
    let _alone = ONE_AT_A_TIME.lock().await;
    account("Ada", true).await?;
    account_as("Sue", "subscriber").await?;
    // What is written is there to be seen: the page that names a limit of its own takes two
    // megabytes, and they were in the folder when it was called.
    let ada = enter(&app, "Ada").await;
    at_the_page();
    let (answer, _) = send(&app, "POST", "/admin/reports/import", Some(&ada), 2 * MEGABYTE).await;
    answer.assert_ok();
    assert_eq!(answer.text(), "Taken.");
    let there = at_the_page();
    assert!(
        there >= 2 * MEGABYTE as u64,
        "the page found {there} bytes of a file of two megabytes"
    );

    for (who, name) in [
        ("a guest", None),
        ("a subscriber", Some("Sue")),
        ("an administrator", Some("Ada")),
    ] {
        let session = match name {
            Some(name) => Some(enter(&app, name).await),
            None => None,
        };
        for (method, path) in DOORS {
            // A megabyte is inside the framework's own limit for a body. The forms of a few
            // fields and a list's bulk action state a smaller one of their own.
            let small = ["/login", "/logout", "/confirm", "/profile", "/bulk"]
                .iter()
                .any(|form| path.ends_with(form));
            let (answer, most) = send(&app, method, path, session.as_ref(), MEGABYTE).await;
            let status = if small { 413 } else { 415 };
            assert_eq!(answer.status().as_u16(), status, "{who}, {method} {path}");
            assert_eq!(most, 0, "{who}, {method} {path}: {most} bytes were written");
            // Twelve are over every limit there is: refused by the length they state.
            let (answer, most) = send(&app, method, path, session.as_ref(), 12 * MEGABYTE).await;
            assert_eq!(answer.status().as_u16(), 413, "{who}, {method} {path}");
            assert_eq!(most, 0, "{who}, {method} {path}: {most} bytes were written");
            // A small one is under every limit, and refused by what it is.
            let (answer, most) = send(&app, method, path, session.as_ref(), 20_000).await;
            assert_eq!(answer.status().as_u16(), 415, "{who}, {method} {path}");
            assert_eq!(most, 0, "{who}, {method} {path}: {most} bytes were written");
        }
        // An address under the path that nothing serves reads nothing of what was sent there.
        let (answer, most) = send(&app, "POST", "/admin/no-such/address/here", session.as_ref(), MEGABYTE).await;
        assert_eq!(answer.status().as_u16(), 404, "{who}");
        assert_eq!(most, 0, "{who}: a form sent to no address was written");
        // Nor does it matter where a guest's form says it comes from: the forgery check is what
        // reads a form to look for its token.
        if session.is_none() {
            for (method, path) in DOORS {
                let asked = laravel::http::Method::from_bytes(method.as_bytes()).expect("a method");
                let watch = Watch::start();
                let answer = app
                    .request(asked, path)
                    .header("sec-fetch-site", "cross-site")
                    .attach("file", Attachment::from_data(vec![b'a'; 12 * MEGABYTE], "takings.csv"))
                    .await;
                let most = watch.most();
                assert_eq!(answer.status().as_u16(), 413, "from another site, {method} {path}");
                assert_eq!(most, 0, "from another site, {method} {path}: {most} bytes were written");
            }
        }
        // The same for a form that doesn't say how long it is.
        let asked = app
            .post("/admin/accounts")
            .header("transfer-encoding", "chunked")
            .attach("file", Attachment::from_data(vec![b'a'; 2 * MEGABYTE], "takings.csv"));
        let asked = match &session {
            Some(session) => asked.with_cookies_from(session),
            None => asked,
        };
        let watch = Watch::start();
        let answer = asked.await;
        let most = watch.most();
        assert_eq!(answer.status().as_u16(), 415, "{who}, a form of no stated length");
        assert_eq!(most, 0, "{who}, a form of no stated length: {most} bytes were written");
    }
    // The page with a limit of its own is held to that one, and no stranger gets a file onto
    // it: a guest's long form is refused before it is read.
    let (answer, most) = send(&app, "POST", "/admin/reports/import", Some(&ada), 4 * MEGABYTE).await;
    assert_eq!(answer.status().as_u16(), 413);
    assert_eq!(
        most, 0,
        "{most} bytes of a form that states too great a length were written"
    );
    let watch = Watch::start();
    let answer = app
        .post("/admin/reports/import")
        .header("sec-fetch-site", "cross-site")
        .attach("file", Attachment::from_data(vec![b'a'; 2 * MEGABYTE], "takings.csv"))
        .await;
    assert_eq!(answer.status().as_u16(), 403);
    assert_eq!(watch.most(), 0, "a guest's long form was written");
    // Whatever was written while a request was answered is gone once it is.
    assert_eq!(in_the_folder(), (0, 0), "nothing of a form stays behind");
    // The admin still works for the people it let in.
    app.get("/admin").with_cookies_from(&ada).await.assert_ok();

    Ok(())
}

/// A page that was made to take files asks who is sending one before anything of it is read:
/// `takes_files` puts the capability in front of the form. A route that only names a limit was
/// not made to, and takes none from anyone: its handler would be asked after the files were
/// written.
#[laravel::test(app = with_pages_of_its_own)]
async fn a_page_that_takes_a_file_asks_who_is_sending_it_before_the_form_is_read(
    app: Application,
) -> laravel::Result<()> {
    let _alone = ONE_AT_A_TIME.lock().await;
    account("Ada", true).await?;
    account_as("Sue", "subscriber").await?;
    let (ada, sue) = (enter(&app, "Ada").await, enter(&app, "Sue").await);

    at_the_page();
    for session in [&ada, &sue] {
        let (answer, most) = send(&app, "POST", "/admin/reports/bare", Some(session), MEGABYTE).await;
        assert_eq!(answer.status().as_u16(), 415);
        assert_eq!(most, 0, "a form at a page that only names a limit was written");
    }
    // Asked in front of the form, nothing of hers is written, and the page is never called.
    let (answer, most) = send(&app, "POST", "/admin/reports/sales", Some(&sue), 2 * MEGABYTE).await;
    answer.assert_forbidden();
    assert_eq!(most, 0, "a form from someone the page isn't for was written");
    assert_eq!(at_the_page(), 0, "the page was called for someone it isn't for");
    // Ada holds the capability: her file is taken.
    let (answer, _) = send(&app, "POST", "/admin/reports/sales", Some(&ada), 2 * MEGABYTE).await;
    answer.assert_ok();
    assert_eq!(answer.text(), "Imported.");
    let there = at_the_page();
    assert!(there >= 2 * MEGABYTE as u64, "the page found {there} bytes");
    // A guest's is refused unread at both, as everywhere under the admin.
    for (path, status) in [("/admin/reports/bare", 415), ("/admin/reports/sales", 302)] {
        let (answer, most) = send(&app, "POST", path, None, MEGABYTE).await;
        assert_eq!(answer.status().as_u16(), status, "{path}");
        assert_eq!(most, 0, "{path}: a guest's form was written");
    }
    assert_eq!(in_the_folder(), (0, 0), "nothing of a form stays behind");

    Ok(())
}

/// The folder, shut: nothing can be written to it until this is dropped. A form whose files the
/// framework tries to write is then answered with an error of the server's, and a form it
/// doesn't read is answered as it would have been: which of the two happened doesn't hang on
/// anyone looking into the folder at the right moment.
struct Shut;

impl Shut {
    /// `None` where shutting the folder doesn't keep this process out of it (a test run as the
    /// system's administrator): what follows can't be shown there.
    fn the_folder() -> Option<Self> {
        use std::os::unix::fs::PermissionsExt;

        std::fs::set_permissions(folder(), std::fs::Permissions::from_mode(0o555)).expect("the folder is ours");
        let shut = Self;
        let probe = folder().join("probe");
        if std::fs::File::create(&probe).is_ok() {
            let _ = std::fs::remove_file(&probe);
            return None;
        }

        Some(shut)
    }
}

impl Drop for Shut {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;

        let _ = std::fs::set_permissions(folder(), std::fs::Permissions::from_mode(0o755));
    }
}

/// A session's token, as a form sends it and as it stands in the cookie a page's script reads
/// and sends back in a header.
fn tokens(session: &TestResponse) -> (String, String) {
    let token = session
        .cookie("XSRF-TOKEN")
        .expect("a signed-in answer carries the token's cookie");
    let as_set = session
        .headers()
        .get_all("set-cookie")
        .iter()
        .filter_map(|cookie| cookie.to_str().ok()?.strip_prefix("XSRF-TOKEN="))
        .filter_map(|cookie| cookie.split(';').next())
        .map(|value| percent_decode_str(value).decode_utf8_lossy().into_owned())
        .next()
        .expect("the token's cookie, as it was set");

    (token, as_set)
}

/// A form with files proves where it comes from in a header, or nothing of it is read: the
/// browser's own word (`Sec-Fetch-Site: same-origin`, which a page of this site sends), or the
/// session's token in a header. One that has its token in a field alone would have to be read
/// for it, files and all, before anyone asked who sent it: it is refused, wherever in the form
/// the field stands and whoever sends it.
#[laravel::test(app = with_pages_of_its_own)]
async fn a_form_with_files_whose_token_is_in_no_header_is_refused_unread(app: Application) -> laravel::Result<()> {
    let _alone = ONE_AT_A_TIME.lock().await;
    account("Ada", true).await?;
    account_as("Sue", "subscriber").await?;
    let (ada, sue) = (enter(&app, "Ada").await, enter(&app, "Sue").await);
    let form = |session: &TestResponse| {
        app.post("/admin/reports/sales")
            .with_cookies_from(session)
            .attach("file", Attachment::from_data(vec![b'a'; 2 * MEGABYTE], "takings.csv"))
            .header("sec-fetch-site", "cross-site")
    };
    let (token, as_set) = tokens(&ada);

    // The control, with the folder open: with the token in either header it is taken, though the
    // request says it comes from another site.
    for sent in [
        form(&ada).header("x-csrf-token", &token),
        form(&ada).header("x-xsrf-token", &as_set),
    ] {
        let answer = sent.await;
        answer.assert_ok();
        assert_eq!(answer.text(), "Imported.");
    }
    at_the_page();

    {
        let Some(_shut) = Shut::the_folder() else {
            return Ok(());
        };
        // The control: with the folder shut, a file that is written is an error of the server's.
        let taken = form(&ada).header("x-csrf-token", &token).await;
        assert!(taken.status().is_server_error(), "{}", taken.status());
        // With no token, and with it in a field in front of the file: refused, and nothing was
        // written, or the answer would be the server's error. Ada holds the page's capability.
        let (hers, _) = tokens(&sue);
        for (session, token) in [(&ada, &token), (&sue, &hers)] {
            form(session).await.assert_forbidden();
            form(session)
                .form([("_token", token.as_str())])
                .await
                .assert_forbidden();
        }
        // With the token in a header, someone the page isn't for is refused by the page's own
        // question, before the form is read too.
        let (hers, as_set) = tokens(&sue);
        form(&sue).header("x-csrf-token", &hers).await.assert_forbidden();
        form(&sue).header("x-xsrf-token", &as_set).await.assert_forbidden();
    }
    assert_eq!(at_the_page(), 0, "the page itself was never called");
    assert_eq!(in_the_folder(), (0, 0), "nothing of a form stays behind");

    Ok(())
}

/// Nor does a small file beside a form's text pass: the refusal is of the kind of form, so
/// signing in with such a form signs nobody in and writes nothing. The same text sent as a form
/// without files goes through.
#[laravel::test(app = with_pages_of_its_own)]
async fn a_small_file_beside_a_forms_text_is_refused_with_it(app: Application) -> laravel::Result<()> {
    let _alone = ONE_AT_A_TIME.lock().await;
    let ada = account("Ada", true).await?;
    let typed = [("email", ada.email.as_str()), ("password", PASSWORD)];

    let watch = Watch::start();
    let refused = app
        .post("/admin/login")
        .attach("file", Attachment::from_data(vec![b'a'; 20_000], "small.txt"))
        .form(typed)
        .await;
    assert_eq!(refused.status().as_u16(), 415);
    assert!(
        refused.headers().get("set-cookie").is_none(),
        "a session was begun for it"
    );
    assert_eq!(watch.most(), 0, "a file beside a sign-in was written");
    app.post("/admin/login")
        .form(typed)
        .await
        .assert_redirect_to("/admin")
        .assert_authenticated_as(&ada);
    assert_eq!(in_the_folder(), (0, 0), "nothing of a form stays behind");

    Ok(())
}
