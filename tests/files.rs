//! Forms with files in them, sent to the admin's addresses.
//!
//! The framework writes the files of such a form to the temporary folder as they arrive, when
//! the forgery check reads the form to look for its token: before the admin knows who is asking,
//! and up to 16 MB unless a route says otherwise. No form of the admin's has a file in it. These
//! tests point the framework's temporary files at a folder of their own and watch what is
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
use laravel::http::{Middleware, Next, Response};
use laravel::prelude::Request;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use otwdesign_admin::RegistersAdmin;
use percent_encoding::percent_decode_str;

/// What a form's text needs, and the most the admin takes of a form with a file in it.
const FORM: u64 = 64 * 1024;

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

/// The README's few lines for such a page: its capability is asked in front of the form.
struct MayImport;

impl Middleware for MayImport {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        otwdesign_admin::authorize(&request, "delete_accounts").await?;

        Ok(next.run(request).await)
    }
}

/// The usual host, with pages of its own under the admin that a form is sent to: one that says
/// nothing of files, one whose route says how large a form with files it takes, and two that
/// take a file from whoever holds a capability, the second asking for it in front of the form.
fn with_pages_of_its_own() -> Application {
    folder();

    bare()
        .with_services(|app| {
            app.admin().routes(|route| {
                route.post("/reports", taken);
                route
                    .post("/reports/import", taken)
                    .middleware(LimitUploads::bytes(3 * MEGABYTE));
                route
                    .post("/reports/late", imported)
                    .middleware(LimitUploads::bytes(3 * MEGABYTE));
                route
                    .post("/reports/sales", imported)
                    .middleware(LimitUploads::bytes(3 * MEGABYTE))
                    .middleware(MayImport);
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

/// Every address a form can be sent to under the admin's path, but a page whose own route says
/// how large.
const DOORS: [(&str, &str); 9] = [
    ("POST", "/admin/login"),
    ("POST", "/admin/logout"),
    ("POST", "/admin/confirm"),
    ("PUT", "/admin/profile"),
    ("POST", "/admin/accounts"),
    ("POST", "/admin/accounts/bulk"),
    ("PUT", "/admin/accounts/1/edit"),
    ("POST", "/admin/reports"),
    ("POST", "/admin/nowhere"),
];

/// No address under the admin's path takes more of a form with files than a form's text
/// needs, whoever sends it: megabytes are refused, and no more than that little of them is
/// ever in the temporary folder. A stranger could otherwise have the site store files by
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
            // Two megabytes are inside the framework's own limit for a body, so nothing but a
            // limit on forms with files refuses them by their size.
            let (answer, most) = send(&app, method, path, session.as_ref(), 2 * MEGABYTE).await;
            assert_eq!(answer.status().as_u16(), 413, "{who}, {method} {path}");
            assert!(most <= FORM, "{who}, {method} {path}: {most} bytes were written");
            // Twelve are over both: refused by the length they state.
            let (answer, most) = send(&app, method, path, session.as_ref(), 12 * MEGABYTE).await;
            assert_eq!(answer.status().as_u16(), 413, "{who}, {method} {path}");
            assert!(most <= FORM, "{who}, {method} {path}: {most} bytes were written");
        }
        // An address under the path that nothing serves reads nothing of what was sent there.
        let (answer, most) = send(
            &app,
            "POST",
            "/admin/no-such/address/here",
            session.as_ref(),
            2 * MEGABYTE,
        )
        .await;
        assert_eq!(answer.status().as_u16(), 413, "{who}");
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
                assert!(
                    most <= FORM,
                    "from another site, {method} {path}: {most} bytes were written"
                );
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
        assert_eq!(answer.status().as_u16(), 413, "{who}, a form of no stated length");
        assert!(
            most <= FORM,
            "{who}, a form of no stated length: {most} bytes were written"
        );
    }
    // The page with a limit of its own is held to that one, and no stranger gets a file onto
    // it: a guest's long form is refused before it is read.
    let (answer, most) = send(&app, "POST", "/admin/reports/import", Some(&ada), 4 * MEGABYTE).await;
    assert_eq!(answer.status().as_u16(), 413);
    assert!(most <= 3 * MEGABYTE as u64, "{most} bytes were written");
    let watch = Watch::start();
    let answer = app
        .post("/admin/reports/import")
        .header("sec-fetch-site", "cross-site")
        .attach("file", Attachment::from_data(vec![b'a'; 2 * MEGABYTE], "takings.csv"))
        .await;
    assert_eq!(answer.status().as_u16(), 413);
    assert_eq!(watch.most(), 0, "a guest's long form was written");
    // Whatever was written while a request was answered is gone once it is.
    assert_eq!(in_the_folder(), (0, 0), "nothing of a form stays behind");
    // The admin still works for the people it let in.
    app.get("/admin").with_cookies_from(&ada).await.assert_ok();

    Ok(())
}

/// A route's own limit says how much of a form with files is taken from anyone who may enter
/// the admin, whatever the page then asks of them: the files are written while the form is
/// read, and a page reads its form before its own first line runs. A page for some people asks
/// for its capability in front of the form, in a middleware on its route, as the README shows.
#[laravel::test(app = with_pages_of_its_own)]
async fn a_page_that_takes_a_file_asks_who_is_sending_it_before_the_form_is_read(
    app: Application,
) -> laravel::Result<()> {
    let _alone = ONE_AT_A_TIME.lock().await;
    account("Ada", true).await?;
    account_as("Sue", "subscriber").await?;
    let (ada, sue) = (enter(&app, "Ada").await, enter(&app, "Sue").await);

    // Asked by the handler alone, the capability comes after the form: Sue is refused, and her
    // two megabytes were in the temporary folder first.
    at_the_page();
    let (answer, _) = send(&app, "POST", "/admin/reports/late", Some(&sue), 2 * MEGABYTE).await;
    answer.assert_forbidden();
    let there = at_the_page();
    assert!(
        there >= 2 * MEGABYTE as u64,
        "{there} bytes were written before the page asked"
    );
    // Asked in front of the form, nothing of hers is written, and the page is never called.
    let (answer, most) = send(&app, "POST", "/admin/reports/sales", Some(&sue), 2 * MEGABYTE).await;
    answer.assert_forbidden();
    assert_eq!(most, 0, "a form from someone the page isn't for was written");
    assert_eq!(at_the_page(), 0, "the page was called for someone it isn't for");
    // Ada holds the capability: her file is taken, at both.
    for path in ["/admin/reports/late", "/admin/reports/sales"] {
        let (answer, _) = send(&app, "POST", path, Some(&ada), 2 * MEGABYTE).await;
        answer.assert_ok();
        assert_eq!(answer.text(), "Imported.");
        let there = at_the_page();
        assert!(there >= 2 * MEGABYTE as u64, "{path}: the page found {there} bytes");
    }
    // A guest's is refused unread at both, as everywhere under the admin.
    for path in ["/admin/reports/late", "/admin/reports/sales"] {
        let (answer, most) = send(&app, "POST", path, None, 2 * MEGABYTE).await;
        assert!(
            answer.status().is_client_error() || answer.status().is_redirection(),
            "{path}"
        );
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

/// The README's page asks its capability in front of the form, and that is in front of the
/// form only where the check that a change comes from this site needs nothing of the form's
/// body: the browser's own word (`Sec-Fetch-Site: same-origin`, which a page of this site
/// sends), or the token in a header. A request with neither has its form read by that check,
/// to look for a `_token` field after the file, before any middleware of the route is asked:
/// from someone signed in, up to the route's limit is written and removed again, and the
/// answer is that check's `403`.
#[laravel::test(app = with_pages_of_its_own)]
async fn a_form_whose_token_has_to_be_looked_for_is_read_before_the_page_is_asked(
    app: Application,
) -> laravel::Result<()> {
    let _alone = ONE_AT_A_TIME.lock().await;
    account("Ada", true).await?;
    account_as("Sue", "subscriber").await?;
    let (ada, sue) = (enter(&app, "Ada").await, enter(&app, "Sue").await);
    let (token, as_set) = tokens(&sue);
    let form = |session: &TestResponse| {
        app.post("/admin/reports/sales")
            .with_cookies_from(session)
            .attach("file", Attachment::from_data(vec![b'a'; 2 * MEGABYTE], "takings.csv"))
    };
    let elsewhere = "cross-site";

    // The control, with the folder open: each of the three ways is taken from a request that
    // doesn't say it comes from this site, and the page is reached. So where Sue is refused
    // below, it is the page's own question that refused her.
    let (hers, hers_as_set) = tokens(&ada);
    for sent in [
        form(&ada)
            .header("sec-fetch-site", elsewhere)
            .header("x-csrf-token", &hers),
        form(&ada)
            .header("sec-fetch-site", elsewhere)
            .header("x-xsrf-token", &hers_as_set),
        form(&ada)
            .header("sec-fetch-site", elsewhere)
            .form([("_token", hers.as_str())]),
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
        let taken = form(&ada).await;
        assert!(taken.status().is_server_error(), "{}", taken.status());
        // From this site's own page, and with the token in a header: Sue is refused by the page's
        // own question, and nothing was written, or the answer would be the server's error.
        form(&sue).await.assert_forbidden();
        form(&sue)
            .header("sec-fetch-site", elsewhere)
            .header("x-csrf-token", &token)
            .await
            .assert_forbidden();
        form(&sue)
            .header("sec-fetch-site", elsewhere)
            .header("x-xsrf-token", &as_set)
            .await
            .assert_forbidden();
        // And a plain form whose `_token` field stands in front of its file.
        form(&sue)
            .header("sec-fetch-site", elsewhere)
            .form([("_token", token.as_str())])
            .await
            .assert_forbidden();
        // With neither, the form is read to look for its token, before the page's question.
        let read = form(&sue).header("sec-fetch-site", elsewhere).await;
        assert!(
            read.status().is_server_error(),
            "the form was read before anyone asked who sent it: {}",
            read.status()
        );
    }
    // The same request with the folder open: read, refused by the check, and gone.
    form(&sue).header("sec-fetch-site", elsewhere).await.assert_forbidden();
    assert_eq!(at_the_page(), 0, "the page itself was never called for her");
    assert_eq!(in_the_folder(), (0, 0), "nothing of a form stays behind");

    Ok(())
}

/// A form's own text still goes through when it is sent as a form with files is, and a small
/// file beside it is passed over: it is in the folder while the request is answered, a form's
/// worth of it at most, and gone afterwards.
#[laravel::test(app = with_pages_of_its_own)]
async fn a_small_file_beside_a_forms_text_is_passed_over_and_gone_afterwards(app: Application) -> laravel::Result<()> {
    let _alone = ONE_AT_A_TIME.lock().await;
    let ada = account("Ada", true).await?;
    let small = || Attachment::from_data(vec![b'a'; 20_000], "small.txt");

    let watch = Watch::start();
    let session = app
        .post("/admin/login")
        .attach("file", small())
        .form([("email", ada.email.as_str()), ("password", PASSWORD)])
        .await;
    let most = watch.most();
    session.assert_redirect_to("/admin").assert_authenticated_as(&ada);
    assert!(most <= FORM, "{most} bytes were written");
    assert_eq!(in_the_folder(), (0, 0), "nothing of a form stays behind");
    // A guest's small form is answered as a guest's form is, and leaves nothing.
    let (answer, most) = send(&app, "POST", "/admin/accounts", None, 20_000).await;
    answer.assert_redirect_to("/admin/login");
    assert!(most <= FORM, "{most} bytes were written");
    assert_eq!(in_the_folder(), (0, 0), "nothing of a form stays behind");

    Ok(())
}
