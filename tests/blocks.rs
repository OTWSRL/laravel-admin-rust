//! The building blocks for files: a list shown as a grid, the upload route and who it reads a
//! body for, the chooser's rows, a form's attachment field, the actions offered for one row, and
//! the sites the admin's pages may load pictures from.

mod common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use common::*;
use laravel::http::UploadedFile;
use laravel::http::client::Attachment as Sent;
use laravel::model;
use laravel::prelude::Request;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use otwdesign_admin::{
    Action, Admin, Attachment, BulkAction, Column, Field, Invalid, ListQuery, Listing, Notice, RegistersAdmin,
    Resource, Row, Uploads, Values,
};
use serde_json::Value;

/// The largest file the test's library takes.
const LARGEST: u64 = 100_000;

/// A file's name and what it holds.
type Kept = (String, Vec<u8>);

/// A library of files kept in memory, one for each application: the tests run side by side.
#[derive(Clone, Default)]
struct Files {
    kept: Arc<Mutex<Vec<Kept>>>,
    /// How often `upload` was called, whatever it answered.
    asked: Arc<AtomicUsize>,
    /// What the last `list` was asked for.
    grids: Arc<Mutex<Vec<bool>>>,
}

impl Files {
    fn names(&self) -> Vec<String> {
        let kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);

        kept.iter().map(|(name, _)| name.clone()).collect()
    }

    fn row(index: usize, name: &str, bytes: &[u8]) -> Row {
        let mut file = Attachment::new(format!("/kept/{index}"), name, "text/plain").title(name.to_uppercase());
        if name.ends_with(".png") {
            file = file.picture(640, 480).alt("A picture").size(
                "thumbnail",
                "Thumbnail",
                format!("/kept/{index}?size=thumbnail"),
                150,
                150,
            );
        }

        Row::new(index)
            .cell("name", name)
            .cell("size", bytes.len())
            .attachment(file)
    }
}

impl Resource for Files {
    fn slug(&self) -> &str {
        "files"
    }

    fn label(&self) -> &str {
        "Files"
    }

    fn noun(&self) -> (&str, &str) {
        ("file", "files")
    }

    fn capability(&self, action: Action<'_>) -> &str {
        match action {
            Action::List | Action::Edit => "see_files",
            Action::Create => "add_files",
            Action::Bulk(_) => "delete_files",
        }
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("name", "Name"), Column::new("size", "Size").numeric()]
    }

    fn searchable(&self) -> bool {
        true
    }

    fn per_page(&self) -> u64 {
        2
    }

    fn grid(&self) -> bool {
        true
    }

    fn uploads(&self) -> Option<Uploads> {
        Some(Uploads::new(LARGEST).accept(["png", "txt"]))
    }

    fn editable(&self) -> bool {
        true
    }

    fn bulk_actions(&self) -> Vec<BulkAction> {
        vec![
            BulkAction::new("delete", "Delete permanently")
                .confirm("Delete this file for good?")
                .on_row(),
            BulkAction::new("archive", "Archive"),
        ]
    }

    async fn fields(&self, _: &Request, id: Option<&str>) -> laravel::Result<Vec<Field>> {
        let kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        let shown = id
            .and_then(|id| id.parse::<usize>().ok())
            .and_then(|index| Some((index, kept.get(index)?)));
        let mut file = Field::attachment("file", "File").disabled();
        if let Some((index, (name, _))) = shown {
            file = file.shows(Attachment::new(format!("/kept/{index}"), name, "text/plain"));
        }

        Ok(vec![Field::text("name", "Name").required(), file])
    }

    async fn find(&self, _: &Request, id: &str) -> laravel::Result<Option<Values>> {
        let kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        let found = id.parse::<usize>().ok().and_then(|index| kept.get(index));

        Ok(
            found
                .map(|(name, _)| Values::from([("name".to_owned(), name.clone()), ("file".to_owned(), id.to_owned())])),
        )
    }

    async fn list(&self, _: &Request, query: &ListQuery) -> laravel::Result<Listing> {
        self.grids
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(query.grid);
        let kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        let found: Vec<Row> = kept
            .iter()
            .enumerate()
            .filter(|(_, (name, _))| {
                query
                    .search
                    .as_ref()
                    .is_none_or(|search| name.contains(search.as_str()))
            })
            .map(|(index, (name, bytes))| Self::row(index, name, bytes))
            .collect();
        let total = found.len() as u64;
        let rows = found
            .into_iter()
            .skip(query.offset() as usize)
            .take(query.per_page as usize)
            .collect();

        Ok(Listing { rows, total })
    }

    async fn upload(&self, _: &Request, file: &UploadedFile) -> laravel::Result<Result<Row, Invalid>> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        let name = file.client_name().to_owned();
        if name.ends_with(".exe") {
            return Ok(Err(Invalid::form("Programs are not taken here.")));
        }
        let bytes = file.bytes().await?;
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        kept.push((name.clone(), bytes.clone()));

        Ok(Ok(Self::row(kept.len() - 1, &name, &bytes)))
    }

    async fn bulk(&self, _: &Request, action: &str, ids: &[String]) -> laravel::Result<Notice> {
        if action != "delete" {
            laravel::abort!(403);
        }
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        for id in ids {
            if let Some(index) = id.parse::<usize>().ok().filter(|index| *index < kept.len()) {
                kept[index].0 = String::new();
            }
        }

        Ok(Notice::success("Deleted."))
    }
}

/// A screen whose form chooses a file of the library, and one with formatted text.
struct Papers;

impl Resource for Papers {
    fn slug(&self) -> &str {
        "papers"
    }

    fn label(&self) -> &str {
        "Papers"
    }

    fn capability(&self, _: Action<'_>) -> &str {
        "write_papers"
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("title", "Title")]
    }

    fn creatable(&self) -> bool {
        true
    }

    async fn fields(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
        Ok(vec![
            Field::text("title", "Title").required(),
            Field::attachment("cover", "Cover"),
            Field::attachment("kept", "Kept").disabled(),
            Field::rich_text("body", "Body"),
        ])
    }

    async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
        Ok(Listing::default())
    }

    async fn create(&self, _: &Request, values: &Values) -> laravel::Result<Result<String, Invalid>> {
        // A paper titled "Echo" is refused with what the admin handed on, for the test to read.
        if values["title"] == "Echo" {
            return Ok(Err(Invalid::form(format!(
                "cover={} kept={}",
                values["cover"], values["kept"]
            ))));
        }

        Ok(Ok("1".to_owned()))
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
        "write_papers"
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

/// The host, with the library registered as `files`. `named` says whether the admin is told
/// that it is its library.
fn host(files: Files, named: bool) -> laravel::foundation::ApplicationBuilder {
    base()
        .with_auth(|auth, _| {
            auth.session::<model::Users<Account>>();
        })
        .with_providers(|providers| {
            providers.add(otwdesign_admin::service_provider::<Account>());
        })
        .with_services(move |app| {
            let admin = app.admin();
            for (name, label) in [
                ("see_files", "See files"),
                ("add_files", "Add files"),
                ("delete_files", "Delete files"),
                ("write_papers", "Write papers"),
                ("list_accounts", "See accounts"),
                ("delete_accounts", "Delete accounts"),
            ] {
                admin.capability(name, label);
            }
            admin.resource(files.clone());
            admin.resource(Papers);
            admin.resource(Letters);
            admin.resource(Accounts);
            if named {
                admin.library("files");
            }
        })
}

/// Every test's library, reachable from the tests: each test tells its own apart by the mark
/// its files' names start with, since the tests run side by side.
fn library() -> &'static Mutex<Vec<Files>> {
    static MADE: Mutex<Vec<Files>> = Mutex::new(Vec::new());
    &MADE
}

fn create() -> Application {
    let files = Files::default();
    let app = host(files.clone(), true).create();
    library().lock().unwrap_or_else(PoisonError::into_inner).push(files);

    app
}

/// The library that holds a file whose name starts with `mark`.
fn files_with(mark: &str) -> Files {
    let made = library().lock().unwrap_or_else(PoisonError::into_inner);

    made.iter()
        .find(|files| files.names().iter().any(|name| name.starts_with(mark)))
        .cloned()
        .unwrap_or_else(|| panic!("no library holds a file marked {mark}"))
}

async fn people() -> laravel::Result<()> {
    role_with("keeper", &["access_admin", "see_files", "add_files", "delete_files"]).await?;
    role_with("reader", &["access_admin", "see_files"]).await?;
    role_with("writer", &["access_admin", "write_papers"]).await?;
    role_with("picker", &["access_admin", "write_papers", "see_files"]).await?;
    account_as("Kay", "keeper").await?;
    account_as("Ray", "reader").await?;
    account_as("Wes", "writer").await?;
    account_as("Pia", "picker").await?;
    account_as("Sue", "subscriber").await?;

    Ok(())
}

fn upload(app: &Application, session: &TestResponse, name: &str, bytes: &[u8]) -> laravel::testing::TestRequest {
    app.post("/admin/files/upload")
        .with_cookies_from(session)
        .attach("file", Sent::from_data(bytes.to_vec(), name))
}

/// The files whose names start with `mark`: a test's own.
fn kept_as(mark: &str) -> Vec<String> {
    let names = files_with(mark).names();

    names.into_iter().filter(|name| name.starts_with(mark)).collect()
}

/// How often the library that holds the files marked `mark` was handed an upload.
fn asked_of(mark: &str) -> usize {
    files_with(mark).asked.load(Ordering::SeqCst)
}

#[laravel::test(app = create)]
async fn a_list_with_a_grid_is_shown_as_one_and_as_a_table_when_asked(app: Application) -> laravel::Result<()> {
    people().await?;
    let kays = enter(&app, "Kay").await;
    for name in ["grid-a.png", "grid-b.txt", "grid-c.txt"] {
        upload(&app, &kays, name, b"x").await.assert_status(201);
    }

    let grid = inertia(&app, &kays, "/admin/files").await;
    assert_eq!(grid["component"], "List");
    let props = &grid["props"];
    assert_eq!(props["resource"]["grid"], true);
    assert_eq!(props["shown"]["mode"], "grid");
    // The grid's own file is named, by path alone, for the page to fetch.
    let blocks = props["blocks"].as_str().expect("the grid's file");
    assert!(blocks.starts_with("/vendor/admin/media.js"), "{blocks}");
    app.get(blocks).await.assert_ok();
    // Each row carries the file it stands for.
    let first = &props["rows"][0];
    assert_eq!(first["cells"]["name"], "grid-a.png");
    assert_eq!(first["file"]["url"], "/kept/0");
    assert_eq!(first["file"]["title"], "GRID-A.PNG");
    assert_eq!(first["file"]["picture"], true);
    assert_eq!(first["file"]["sizes"][0]["name"], "thumbnail");
    assert_eq!(props["rows"][1]["file"]["picture"], false);
    // The add button leads to the upload screen, for someone who may add.
    assert_eq!(props["resource"]["creatable"], true);
    assert_eq!(props["resource"]["uploads"], true);
    // And the action offered for a row alone says so.
    assert_eq!(props["resource"]["bulk_actions"][0]["row"], true);
    assert_eq!(props["resource"]["bulk_actions"][1]["row"], false);

    // As a table: the same rows, and the grid's file is not asked for.
    let table = inertia(&app, &kays, "/admin/files?mode=list").await;
    assert_eq!(table["props"]["shown"]["mode"], "list");
    assert_eq!(table["props"]["blocks"], Value::Null);
    assert_eq!(table["props"]["rows"][0]["file"]["url"], "/kept/0");
    // The resource is told which of the two it fetches rows for.
    let grids = files_with("grid-")
        .grids
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    assert_eq!(&grids[grids.len() - 2..], [true, false]);

    // A page past the end goes to the last page, of the table when the table was asked for.
    app.get("/admin/files?mode=list&paged=9")
        .with_cookies_from(&kays)
        .await
        .assert_redirect_to("/admin/files?mode=list&paged=2");
    app.get("/admin/files?paged=9")
        .with_cookies_from(&kays)
        .await
        .assert_redirect_to("/admin/files?paged=2");
    // A bulk action leads back to the view it was run from.
    app.post("/admin/files/bulk?mode=list")
        .with_cookies_from(&kays)
        .form([("action", "delete"), ("ids[]", "2")])
        .await
        .assert_redirect_to("/admin/files?mode=list");

    // A list with no grid says nothing of one.
    role_with("clerk", &["access_admin", "list_accounts"]).await?;
    account_as("Cal", "clerk").await?;
    let cals = enter(&app, "Cal").await;
    let plain = inertia(&app, &cals, "/admin/accounts?mode=list").await;
    assert_eq!(plain["props"]["resource"]["grid"], Value::Null);
    assert_eq!(plain["props"]["shown"]["mode"], Value::Null);
    assert_eq!(plain["props"]["blocks"], Value::Null);
    assert_eq!(plain["props"]["rows"][0]["file"], Value::Null);

    Ok(())
}

#[laravel::test(app = create)]
async fn an_upload_is_taken_from_someone_who_may_add_and_becomes_a_row(app: Application) -> laravel::Result<()> {
    people().await?;
    let kays = enter(&app, "Kay").await;

    let taken = upload(&app, &kays, "taken-note.txt", b"hello").await;
    taken.assert_status(201);
    let row = &taken.json()["row"];
    assert_eq!(row["cells"]["name"], "taken-note.txt");
    assert_eq!(row["cells"]["size"], "5");
    assert_eq!(row["file"]["name"], "taken-note.txt");
    assert_eq!(kept_as("taken-"), ["taken-note.txt"]);
    // The answer is the admin's own, with its headers.
    assert_eq!(taken.header("cache-control"), Some("no-store, private"));
    assert!(taken.header("content-security-policy").is_some());

    // What the resource refuses is said, in its own words, and nothing is kept.
    let refused = upload(&app, &kays, "taken-tool.exe", b"MZ").await;
    refused.assert_status(422);
    assert_eq!(refused.json()["error"], "Programs are not taken here.");
    assert_eq!(refused.json()["row"], Value::Null);
    assert_eq!(kept_as("taken-"), ["taken-note.txt"]);

    // A request with no file in it.
    let empty = app
        .post("/admin/files/upload")
        .with_cookies_from(&kays)
        .form([("file", "not a file")])
        .await;
    empty.assert_status(422);
    assert_eq!(empty.json()["error"], "No file was sent.");
    // A file under another field's name is no file either.
    let misnamed = app
        .post("/admin/files/upload")
        .with_cookies_from(&kays)
        .attach("other", Sent::from_data(b"x".to_vec(), "taken-other.txt"))
        .await;
    misnamed.assert_status(422);
    assert_eq!(kept_as("taken-"), ["taken-note.txt"]);

    Ok(())
}

#[laravel::test(app = create)]
async fn a_file_larger_than_the_resource_takes_is_refused_and_never_handed_on(app: Application) -> laravel::Result<()> {
    people().await?;
    let kays = enter(&app, "Kay").await;
    upload(&app, &kays, "large-first.txt", b"x").await.assert_status(201);
    let before = asked_of("large-");

    // As large as the resource takes, to the byte.
    upload(&app, &kays, "large-most.txt", &vec![b'a'; LARGEST as usize])
        .await
        .assert_status(201);
    // One byte more: the route still reads it, since it reads room for the form around a
    // file, and the admin measures the file itself.
    let over = upload(&app, &kays, "large-over.txt", &vec![b'a'; LARGEST as usize + 1]).await;
    over.assert_status(413);
    assert!(
        over.json()["error"]
            .as_str()
            .unwrap_or_default()
            .contains("large-over.txt is larger"),
        "{}",
        over.text()
    );
    // Far more than is read for this resource at all: refused at the door by the length it
    // declares, before any of it is read, so its name is not known to be said.
    let huge = upload(&app, &kays, "large-huge.txt", &vec![b'a'; 400_000]).await;
    huge.assert_status(413);
    assert_eq!(
        huge.json()["error"],
        "This upload is larger than the largest file taken here.",
        "{}",
        huge.text()
    );

    assert_eq!(kept_as("large-"), ["large-first.txt", "large-most.txt"]);
    assert_eq!(
        asked_of("large-"),
        before + 1,
        "a file over the limit reached the resource"
    );

    Ok(())
}

/// A body no multipart reader can read. Whoever reads it answers `400`; whoever refuses the
/// request without reading it answers something else.
fn unreadable(app: &Application, path: &str) -> laravel::testing::TestRequest {
    app.post(path)
        .header("content-type", "multipart/form-data; boundary=never")
        .body(b"--other\r\nthis is not a multipart body".to_vec())
}

#[laravel::test(app = create)]
async fn an_uploads_body_is_read_only_for_someone_who_may_add(app: Application) -> laravel::Result<()> {
    people().await?;
    let kays = enter(&app, "Kay").await;
    upload(&app, &kays, "gate-first.txt", b"x").await.assert_status(201);
    let before = asked_of("gate-");

    // Read for someone who may add: the reader finds the body unreadable and says so.
    unreadable(&app, "/admin/files/upload")
        .with_cookies_from(&kays)
        .await
        .assert_status(400);

    // Someone who may see the library and not add to it, someone who may only enter, and a
    // guest: each is refused before the body is read, so none is told that it can't be read.
    for name in ["Ray", "Sue"] {
        let session = enter(&app, name).await;
        let refused = unreadable(&app, "/admin/files/upload")
            .with_cookies_from(&session)
            .await;
        refused.assert_status(403);
        upload(&app, &session, "gate-theirs.txt", b"x").await.assert_status(403);
    }
    let guest = unreadable(&app, "/admin/files/upload").await;
    assert!(
        guest.status().is_redirection() || guest.status().as_u16() == 409,
        "a guest's upload answered {}",
        guest.status()
    );
    unreadable(&app, "/admin/files/upload")
        .header("accept", "application/json")
        .await
        .assert_status(401);

    // A screen that takes no uploads has no such address, for someone who may add to it; and
    // an address that names no screen is answered as any other is.
    role_with("author-of-papers", &["access_admin", "write_papers", "list_packages"]).await?;
    account_as("Amy", "author-of-papers").await?;
    let amys = enter(&app, "Amy").await;
    unreadable(&app, "/admin/papers/upload")
        .with_cookies_from(&amys)
        .await
        .assert_status(404);
    unreadable(&app, "/admin/nothing/upload")
        .with_cookies_from(&amys)
        .await
        .assert_status(404);
    unreadable(&app, "/admin/nothing/upload")
        .with_cookies_from(&kays)
        .await
        .assert_status(403);

    assert_eq!(kept_as("gate-"), ["gate-first.txt"]);
    assert_eq!(asked_of("gate-"), before);

    Ok(())
}

#[laravel::test(app = create)]
async fn a_form_with_a_file_proves_where_it_comes_from_before_anything_of_it_is_read(
    app: Application,
) -> laravel::Result<()> {
    people().await?;
    let kays = enter(&app, "Kay").await;
    upload(&app, &kays, "sent-first.txt", b"x").await.assert_status(201);
    let unproven = |refused: &TestResponse, what: &str| {
        refused.assert_status(403);
        assert!(
            refused.json()["error"]
                .as_str()
                .unwrap_or_default()
                .starts_with("This form has a file in it and doesn't prove that it comes from this site"),
            "{what}: {}",
            refused.text()
        );
    };

    // From another site, with no token: the framework's own check would read the whole body to
    // look for a token among its fields. The admin refuses first, in its own words, and the
    // unreadable body is never found unreadable.
    for site in ["cross-site", "same-site", "none", ""] {
        let refused = unreadable(&app, "/admin/files/upload")
            .with_cookies_from(&kays)
            .header("sec-fetch-site", site)
            .await;
        unproven(&refused, site);
        // The same from a stranger with no session at all.
        let stranger = unreadable(&app, "/admin/files/upload")
            .header("sec-fetch-site", site)
            .await;
        unproven(&stranger, site);
    }
    // A token header that is empty, and one that is filled with something that is no token of
    // this session, prove nothing: the header has to be right, not there.
    for (name, value) in [
        ("x-xsrf-token", ""),
        ("x-csrf-token", ""),
        ("x-xsrf-token", "not-the-token"),
        ("x-csrf-token", "not-the-token"),
    ] {
        let refused = unreadable(&app, "/admin/files/upload")
            .with_cookies_from(&kays)
            .header("sec-fetch-site", "cross-site")
            .header(name, value)
            .await;
        unproven(&refused, name);
    }
    // The session's own token in a header is proof, and the body is then read: by the reader,
    // which finds it unreadable.
    let token = kays
        .session("_token")
        .and_then(|token| token.as_str())
        .expect("the session has a token");
    unreadable(&app, "/admin/files/upload")
        .with_cookies_from(&kays)
        .header("sec-fetch-site", "cross-site")
        .header("x-csrf-token", token)
        .await
        .assert_status(400);

    // An address shaped like an upload's is held to this whatever resource it names. Every
    // other address of the admin takes no form with a file at all, proof or none.
    let elsewhere = unreadable(&app, "/admin/nothing/upload")
        .with_cookies_from(&kays)
        .header("sec-fetch-site", "cross-site")
        .await;
    unproven(&elsewhere, "/admin/nothing/upload");
    for path in ["/admin/files/bulk", "/admin/login", "/admin/papers"] {
        for site in ["cross-site", "same-origin"] {
            let elsewhere = unreadable(&app, path)
                .with_cookies_from(&kays)
                .header("sec-fetch-site", site)
                .await;
            elsewhere.assert_status(415);
            assert_eq!(
                elsewhere.json()["error"],
                "This address takes no form with a file in it.",
                "{path}"
            );
        }
    }

    assert_eq!(kept_as("sent-"), ["sent-first.txt"]);

    Ok(())
}

/// A form with a file in it is written to the copy's temporary folder as it arrives, before
/// a handler's first line. So no address of the admin's takes one at all but the one that
/// takes files, whoever sends it (tests/uploads.rs counts what is read of it: nothing).
#[laravel::test(app = create)]
async fn no_address_but_an_uploads_takes_a_form_with_a_file_in_it(app: Application) -> laravel::Result<()> {
    people().await?;
    let kays = enter(&app, "Kay").await;
    let file = || Sent::from_data(vec![b'a'; 70_000], "elsewhere-big.txt");

    // From a stranger, with and without the browser's word that the form comes from this site.
    for path in ["/admin/login", "/admin/logout", "/admin/files/bulk", "/admin/nowhere"] {
        for site in ["cross-site", "same-origin"] {
            let refused = app
                .post(path)
                .header("sec-fetch-site", site)
                .attach("file", file())
                .await;
            assert_eq!(refused.status(), 415, "{path} from {site}: {}", refused.text());
        }
    }
    // And from someone signed in, wherever a form is sent to.
    for (method, path) in [
        ("POST", "/admin/papers"),
        ("POST", "/admin/files/bulk"),
        ("POST", "/admin/confirm"),
        ("PUT", "/admin/profile"),
        ("PUT", "/admin/papers/1/edit"),
        ("POST", "/admin/nowhere"),
    ] {
        let request = if method == "PUT" { app.put(path) } else { app.post(path) };
        let refused = request.with_cookies_from(&kays).attach("file", file()).await;
        assert_eq!(refused.status(), 415, "{method} {path}: {}", refused.text());
    }
    // However small the file: the refusal is of the kind of form, since it is made before any
    // of the form is read. A form sent without files, as a plain form is, goes through.
    let small = app
        .post("/admin/files/bulk")
        .with_cookies_from(&kays)
        .attach("file", Sent::from_data(vec![b'a'; 1_000], "small.txt"))
        .await;
    assert_eq!(small.status(), 415);
    let plain = app
        .post("/admin/files/bulk")
        .with_cookies_from(&kays)
        .form([("action", "nothing")])
        .await;
    assert_ne!(plain.status(), 415);
    // The address that takes files takes this one.
    upload(&app, &kays, "elsewhere-big.txt", &vec![b'a'; 70_000])
        .await
        .assert_status(201);

    Ok(())
}

#[laravel::test(app = create)]
async fn the_add_screen_of_a_resource_that_takes_uploads_is_the_upload_screen(app: Application) -> laravel::Result<()> {
    people().await?;
    let kays = enter(&app, "Kay").await;

    let screen = inertia(&app, &kays, "/admin/files/new").await;
    assert_eq!(screen["component"], "Upload");
    let props = &screen["props"];
    assert_eq!(props["uploads"]["max_bytes"], LARGEST);
    assert_eq!(props["uploads"]["accept"], serde_json::json!(["png", "txt"]));
    assert_eq!(props["lists"], true);
    assert_eq!(props["edits"], true);
    assert!(
        props["blocks"]
            .as_str()
            .unwrap_or_default()
            .starts_with("/vendor/admin/media.js")
    );

    // Not for someone who may see the library and not add to it.
    let rays = enter(&app, "Ray").await;
    app.get("/admin/files/new")
        .with_cookies_from(&rays)
        .await
        .assert_status(403);
    // And their list has no way to it.
    let list = inertia(&app, &rays, "/admin/files").await;
    assert_eq!(list["props"]["resource"]["creatable"], false);
    assert_eq!(list["props"]["resource"]["uploads"], Value::Null);
    assert_eq!(list["props"]["resource"]["bulk_actions"], serde_json::json!([]));

    Ok(())
}

#[laravel::test(app = create)]
async fn the_chooser_reads_the_librarys_rows_as_its_list_gives_them(app: Application) -> laravel::Result<()> {
    people().await?;
    let kays = enter(&app, "Kay").await;
    for name in ["pick-a.png", "pick-b.txt", "pick-c.png"] {
        upload(&app, &kays, name, b"x").await.assert_status(201);
    }

    // Whoever may see the library's list may choose from it.
    let rays = enter(&app, "Ray").await;
    let first = app.get("/admin/files/pick").with_cookies_from(&rays).await;
    first.assert_ok();
    assert_eq!(first.header("cache-control"), Some("no-store, private"));
    let read = first.json();
    assert_eq!(
        (read["page"].as_u64(), read["pages"].as_u64(), read["total"].as_u64()),
        (Some(1), Some(2), Some(3))
    );
    assert_eq!(read["rows"].as_array().map(Vec::len), Some(2));
    assert_eq!(read["rows"][0]["file"]["url"], "/kept/0");
    let second = app
        .get("/admin/files/pick?paged=2")
        .with_cookies_from(&rays)
        .await
        .json();
    assert_eq!(second["rows"][0]["cells"]["name"], "pick-c.png");
    let found = app
        .get("/admin/files/pick?s=pick-b")
        .with_cookies_from(&rays)
        .await
        .json();
    assert_eq!(found["total"], 1);
    // The rows are always asked for as a grid's, whatever the address says.
    app.get("/admin/files/pick?mode=list")
        .with_cookies_from(&rays)
        .await
        .assert_ok();
    let grids = files_with("pick-")
        .grids
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    assert_eq!(grids.last(), Some(&true));

    // Nobody else: someone who may only enter, someone who writes papers, a guest.
    for name in ["Sue", "Wes"] {
        let session = enter(&app, name).await;
        app.get("/admin/files/pick")
            .with_cookies_from(&session)
            .await
            .assert_status(403);
    }
    app.get("/admin/files/pick")
        .header("accept", "application/json")
        .await
        .assert_status(401);
    // A list with no grid has no chooser.
    role_with("clerk", &["access_admin", "list_accounts"]).await?;
    account_as("Cal", "clerk").await?;
    let cals = enter(&app, "Cal").await;
    app.get("/admin/accounts/pick")
        .with_cookies_from(&cals)
        .await
        .assert_status(404);

    Ok(())
}

#[laravel::test(app = create)]
async fn a_form_is_told_of_the_library_only_what_its_person_may_do_there(app: Application) -> laravel::Result<()> {
    people().await?;
    let library_of = async |name: &str, path: &str| {
        let session = enter(&app, name).await;
        inertia(&app, &session, path).await["props"]["library"].clone()
    };

    // Someone who writes papers and may not see the library: an attachment field is still
    // drawn, by the library's own file, and there is nothing to choose from.
    let wes = library_of("Wes", "/admin/papers/new").await;
    assert!(
        wes["src"]
            .as_str()
            .unwrap_or_default()
            .starts_with("/vendor/admin/media.js")
    );
    assert_eq!(wes["pick"], Value::Null);
    assert_eq!(wes["uploads"], Value::Null);
    // With formatted text alone there is then nothing to tell: no button, no file to fetch.
    assert_eq!(library_of("Wes", "/admin/letters/new").await, Value::Null);

    // Someone who may see the library chooses from it, and adds nothing.
    let pia = library_of("Pia", "/admin/papers/new").await;
    assert_eq!(pia["pick"], "/admin/files");
    assert_eq!(pia["uploads"], Value::Null);
    assert_eq!(library_of("Pia", "/admin/letters/new").await["pick"], "/admin/files");

    // Someone who may add as well is told what the library takes.
    role_with("all", &["access_admin", "write_papers", "see_files", "add_files"]).await?;
    account_as("Ada", "all").await?;
    let ada = library_of("Ada", "/admin/papers/new").await;
    assert_eq!(ada["pick"], "/admin/files");
    assert_eq!(ada["uploads"]["max_bytes"], LARGEST);

    Ok(())
}

fn unnamed() -> Application {
    host(Files::default(), false).create()
}

#[laravel::test(app = unnamed)]
async fn without_a_library_named_no_form_is_offered_one(app: Application) -> laravel::Result<()> {
    people().await?;
    role_with("all", &["access_admin", "write_papers", "see_files", "add_files"]).await?;
    account_as("Ada", "all").await?;
    let adas = enter(&app, "Ada").await;

    let papers = inertia(&app, &adas, "/admin/papers/new").await;
    assert_eq!(papers["props"]["library"]["pick"], Value::Null);
    assert!(papers["props"]["library"]["src"].is_string());
    let letters = inertia(&app, &adas, "/admin/letters/new").await;
    assert_eq!(letters["props"]["library"], Value::Null);

    Ok(())
}

#[laravel::test(app = create)]
async fn an_attachment_field_hands_on_an_id_and_a_disabled_one_nothing(app: Application) -> laravel::Result<()> {
    people().await?;
    let wes = enter(&app, "Wes").await;
    let fields = inertia(&app, &wes, "/admin/papers/new").await["props"]["fields"].clone();
    assert_eq!(fields[1]["type"], "attachment");
    assert_eq!(fields[1]["attachment"], Value::Null);

    let saved = |cover: &'static str| {
        app.post("/admin/papers").with_cookies_from(&wes).form([
            ("values[title]", "A paper"),
            ("values[cover]", cover),
            ("values[kept]", "9"),
        ])
    };
    // The id as it was sent, and for the disabled field nothing, whatever was sent.
    let echoed = app
        .post("/admin/papers")
        .with_cookies_from(&wes)
        .form([
            ("values[title]", "Echo"),
            ("values[cover]", " 12 "),
            ("values[kept]", "9"),
        ])
        .await;
    let errors = inertia(&app, &echoed, "/admin/papers/new").await["props"]["errors"].clone();
    assert_eq!(errors["_form"], "cover=12 kept=");
    let added = saved("12").await;
    added.assert_redirect();
    let notice = inertia(&app, &added, "/admin/papers").await;
    assert_eq!(notice["props"]["admin"]["notice"]["message"], "Item added.");
    // Empty is no file.
    saved("").await.assert_redirect_to("/admin/papers");
    // What can't be an id is refused before the resource is asked.
    let long = "9".repeat(192);
    for (wrong, said) in [
        ("..", "Choose a file for Cover from the library."),
        (".", "Choose a file for Cover from the library."),
        ("a\u{1}b", "Choose a file for Cover from the library."),
        (long.as_str(), "Cover can be at most 191 characters."),
    ] {
        let refused = app
            .post("/admin/papers")
            .with_cookies_from(&wes)
            .form([("values[title]", "A paper"), ("values[cover]", wrong)])
            .await;
        refused.assert_redirect_to("/admin/papers/new");
        let errors = inertia(&app, &refused, "/admin/papers/new").await["props"]["errors"].clone();
        assert_eq!(errors["cover"], said, "{wrong:?}");
    }

    Ok(())
}

#[laravel::test(app = create)]
async fn a_records_own_screen_offers_the_actions_meant_for_one_row_to_whoever_may_run_them(
    app: Application,
) -> laravel::Result<()> {
    people().await?;
    let kays = enter(&app, "Kay").await;
    upload(&app, &kays, "own-a.txt", b"x").await.assert_status(201);

    let screen = inertia(&app, &kays, "/admin/files/0/edit").await;
    let actions = &screen["props"]["actions"];
    assert_eq!(actions.as_array().map(Vec::len), Some(1), "{actions}");
    assert_eq!(actions[0]["key"], "delete");
    assert_eq!(actions[0]["label"], "Delete permanently");
    assert_eq!(actions[0]["confirm"], "Delete this file for good?");
    // The file's own preview is a field that is shown and never read.
    let file = &screen["props"]["fields"][1];
    assert_eq!(
        (file["type"].as_str(), file["disabled"].as_bool()),
        (Some("attachment"), Some(true))
    );
    assert_eq!(file["attachment"]["url"], "/kept/0");
    assert_eq!(file["attachment"]["name"], "own-a.txt");

    // Someone who may see and not delete is offered nothing, and the action's own door is shut.
    let rays = enter(&app, "Ray").await;
    let theirs = inertia(&app, &rays, "/admin/files/0/edit").await;
    assert_eq!(theirs["props"]["actions"], serde_json::json!([]));
    app.post("/admin/files/bulk")
        .with_cookies_from(&rays)
        .form([("action", "delete"), ("ids[]", "0")])
        .await
        .assert_status(403);
    assert_eq!(kept_as("own-"), ["own-a.txt"]);

    Ok(())
}

async fn policy_of(app: &Application) -> String {
    let page = app.get("/admin/login").await;
    page.assert_ok();

    page.header("content-security-policy").unwrap_or_default().to_owned()
}

#[laravel::test(app = create)]
async fn the_admins_pages_load_pictures_from_this_site_alone_unless_another_is_named(
    app: Application,
) -> laravel::Result<()> {
    let policy = policy_of(&app).await;
    assert!(policy.contains("img-src 'self' data:;"), "{policy}");
    assert!(policy.contains("script-src 'self';"), "{policy}");
    assert!(!policy.contains("http"), "{policy}");

    Ok(())
}

fn with_pictures() -> Application {
    host(Files::default(), true)
        .with_services(|app| {
            let admin = app.admin();
            admin.pictures_from("https://cdn.example.com").unwrap();
            admin.pictures_from("http://127.0.0.1:9961").unwrap();
            // Named twice, a site is named once.
            admin.pictures_from("https://cdn.example.com").unwrap();
        })
        .create()
}

#[laravel::test(app = with_pictures)]
async fn a_site_named_for_pictures_is_named_for_pictures_and_for_nothing_else(app: Application) -> laravel::Result<()> {
    let policy = policy_of(&app).await;
    assert!(
        policy.contains("img-src 'self' data: http://127.0.0.1:9961 https://cdn.example.com;"),
        "{policy}"
    );
    // Everything else is as it was: scripts, styles, frames and connections from this site alone.
    let without = policy.replace(" http://127.0.0.1:9961 https://cdn.example.com", "");
    assert_eq!(
        without,
        "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src \
         'self' data:; connect-src 'self'; object-src 'none'; base-uri 'self'; form-action 'self'; frame-ancestors \
         'none'"
    );
    // Every answer carries the same one: a page inside, a refusal, the chooser's rows.
    let unknown = app.get("/admin/files/pick").header("accept", "application/json").await;
    assert_eq!(unknown.header("content-security-policy"), Some(policy.as_str()));

    // Once a page was answered the policy stands: a site named now is refused, and one named
    // before is still fine to name.
    let admin = laravel::resolve::<Admin>().await?;
    let late = admin.pictures_from("https://late.example.com").unwrap_err();
    assert!(late.contains("after its first page was answered"), "{late}");
    admin.pictures_from("https://cdn.example.com").unwrap();
    assert_eq!(policy_of(&app).await, policy);

    Ok(())
}

fn with_a_bucket() -> Application {
    host(Files::default(), true)
        .with_services(|app| {
            let admin = app.admin();
            // A bucket addressed by path, on a host every other owner's bucket is on too.
            admin
                .pictures_from("https://s3.eu-west-1.amazonaws.com/my-bucket")
                .unwrap();
            // A host written in another script.
            admin.pictures_from("https://b\u{fc}cher.example/media").unwrap();
        })
        .create()
}

fn with_sites_not_read_as_typed() -> Application {
    host(Files::default(), true)
        .with_services(|app| {
            let admin = app.admin();
            // Addresses a reader of addresses changes without saying so: it drops a tab and a
            // line end, reads `\\` as `/`, and decodes `%`. The caller here goes on without the
            // site, whatever it was answered, as a caller may.
            for address in [
                "https://cdn.exa\tmple.com",
                "https://cdn.exa\nmple.com",
                "https://cdn.example.com\\evil",
                "https://cdn.ex%61mple.com",
                "https://cdn.example.com/a\rb",
            ] {
                let _ = admin.pictures_from(address);
            }
        })
        .create()
}

/// An address that is not read as it is typed is named nowhere: the policy a page is served
/// with names this site and nothing else for pictures.
#[laravel::test(app = with_sites_not_read_as_typed)]
async fn a_site_that_is_not_read_as_it_is_typed_is_not_in_the_policy_a_page_carries(
    app: Application,
) -> laravel::Result<()> {
    let policy = policy_of(&app).await;
    assert!(policy.contains("img-src 'self' data:;"), "{policy}");
    assert!(!policy.contains("example.com"), "{policy}");

    Ok(())
}

/// A bucket that is addressed by a path is named with its path: the host alone is every
/// owner's on it, and a picture from anyone's bucket there would load in an admin page.
#[laravel::test(app = with_a_bucket)]
async fn a_bucket_under_a_path_is_named_with_its_path_and_not_as_its_whole_host(
    app: Application,
) -> laravel::Result<()> {
    let policy = policy_of(&app).await;
    assert!(
        policy.contains(
            "img-src 'self' data: https://s3.eu-west-1.amazonaws.com/my-bucket/ https://xn--bcher-kva.example/media/;"
        ),
        "{policy}"
    );
    // The host is never named without its path.
    for bare in [
        "amazonaws.com ",
        "amazonaws.com;",
        "bcher-kva.example ",
        "bcher-kva.example;",
    ] {
        assert!(!policy.contains(bare), "{bare:?} in {policy}");
    }
    // Named again in any spelling that reads the same, it is the same source.
    let admin = laravel::resolve::<Admin>().await?;
    admin
        .pictures_from("https://S3.eu-west-1.amazonaws.com/my-bucket/")
        .unwrap();
    // The host alone was not named, and can't be named now.
    let late = admin.pictures_from("https://s3.eu-west-1.amazonaws.com").unwrap_err();
    assert!(late.contains("after its first page was answered"), "{late}");
    assert_eq!(policy_of(&app).await, policy);

    Ok(())
}

#[test]
fn only_what_a_policy_can_name_is_named_in_the_policy() {
    let admin = Admin::default();
    for site in [
        "https://cdn.example.com",
        "http://127.0.0.1:9000",
        "https://media.example.co.uk:8443",
        "http://localhost",
        "https://xn--bcher-kva.example",
        "https://a-b.example",
        "https://cdn.example.com/",
        "https://cdn.example.com/uploads",
        "https://storage.googleapis.com/my-bucket",
        "https://CDN.example.com",
        "https://cdn.ex\u{e4}mple.com",
    ] {
        admin.pictures_from(site).unwrap_or_else(|why| panic!("{site}: {why}"));
    }
    let long = format!("https://{}.example", "a".repeat(64));
    for other in [
        "",
        "cdn.example.com",
        "//cdn.example.com",
        "ftp://cdn.example.com",
        "data:",
        "blob:",
        "*",
        "https://*",
        "https://*.example.com",
        "https:",
        "https://",
        "https://cdn.example.com?x",
        "https://cdn.example.com#x",
        "https://user@cdn.example.com",
        "https://cdn.example.com:x",
        "https://cdn.example.com:99999",
        "https://cdn.example.com:80:80",
        "https://cdn..example.com",
        "https://-cdn.example.com",
        "https://cdn.example.com.",
        "https://[::1]",
        "https://my_bucket.example.com",
        "https://cdn.example.com 'unsafe-inline'",
        "https://cdn.example.com; script-src *",
        "https://cdn.example.com,https://evil.example",
        "https://cdn.example.com\nscript-src *",
        "https://cdn.example.com\u{a0}",
        " https://cdn.example.com",
        "https://cdn.example.com/a; script-src *",
        "https://cdn.example.com/a,https://evil.example",
        "https://cdn.example.com/a b",
        "https://cdn.example.com/a%20b",
        "https://cdn.example.com/a/../b",
        "https://cdn.example.com/*",
        "https://cdn.example.com/http://evil.example",
        "'self'",
        "'unsafe-inline'",
        long.as_str(),
    ] {
        let refused = admin.pictures_from(other);
        assert!(refused.is_err(), "{other:?} was taken for a site");
        // The refusal says which address and why, with nothing in it that isn't printed.
        let why = refused.unwrap_err();
        assert!(why.contains("can't name in its content security policy: "), "{why}");
        assert!(!why.chars().any(char::is_control), "{why:?}");
    }
    // A host a policy can't name is refused with the reason, for the caller to act on.
    let ipv6 = admin.pictures_from("http://[::1]:9841/media-m1").unwrap_err();
    assert!(ipv6.contains("IPv6 address"), "{ipv6}");
    let underscore = admin.pictures_from("https://my_bucket.example.com").unwrap_err();
    assert!(
        underscore.contains("its host has something other than letters"),
        "{underscore}"
    );
}

fn misnamed() -> laravel::foundation::ApplicationBuilder {
    host(Files::default(), false).with_services(|app| {
        app.admin().library("nowhere");
    })
}

#[laravel::test]
async fn an_application_whose_library_names_no_resource_does_not_start() {
    let refused = match misnamed().create().boot().await {
        Ok(()) => String::new(),
        Err(error) => error.to_string(),
    };
    assert!(
        refused.contains("the admin's library is named `nowhere`, and no resource has that slug"),
        "{refused}"
    );
}

/// A page of the application's own that names a picture source while it answers, as a settings
/// screen does when an administrator saves a bucket: a read answers with a text, a change sends
/// the person on to the list of files.
async fn names_a_source(request: Request) -> laravel::Result<laravel::http::Response> {
    let admin = laravel::resolve::<Admin>().await?;
    admin
        .pictures_also_from("https://late.example.com/files")
        .map_err(laravel::Error::msg)?;

    Ok(if request.method() == laravel::http::Method::GET {
        "named".into_response()
    } else {
        laravel::http::Redirect::to("/admin/files").into_response()
    })
}

fn naming_later() -> Application {
    host(Files::default(), true)
        .with_services(|app| {
            let admin = app.admin();
            admin.pictures_from("https://cdn.example.com").unwrap();
            admin.routes(|route| {
                route.get("/names-a-source", names_a_source);
                route.post("/names-a-source", names_a_source);
                route.get("/names-nothing", async || "nothing");
            });
        })
        .create()
}

#[laravel::test(app = naming_later)]
async fn a_source_named_while_the_application_runs_is_in_every_answer_from_the_one_that_named_it(
    app: Application,
) -> laravel::Result<()> {
    account("Ada", true).await?;
    let adas = enter(&app, "Ada").await;
    let version = admin_version(&app).await;
    let policy = |answer: &TestResponse| answer.header("content-security-policy").unwrap_or_default().to_owned();
    let first = policy_of(&app).await;
    assert!(
        first.contains("img-src 'self' data: https://cdn.example.com;"),
        "{first}"
    );
    let as_a_visit = |path: &str| {
        app.get(path)
            .header("x-inertia", "true")
            .header("x-inertia-version", &version)
            .with_cookies_from(&adas)
    };

    // A visit that names nothing is answered as it always was.
    let plain = as_a_visit("/admin/names-nothing").await;
    assert_eq!(plain.status().as_u16(), 200);
    assert_eq!(policy(&plain), first);

    // The visit that names a source carries the source, and is turned into a fresh load of the
    // page it asked for: the page in the browser was loaded with a policy that lacks it.
    let naming = as_a_visit("/admin/names-a-source?x=1").await;
    assert_eq!(naming.status().as_u16(), 409);
    assert_eq!(naming.header("x-inertia-location"), Some("/admin/names-a-source?x=1"));
    let with = "img-src 'self' data: https://cdn.example.com https://late.example.com/files/;";
    assert!(policy(&naming).contains(with), "{}", policy(&naming));
    // Everything else in the policy is as it was.
    assert_eq!(policy(&naming).replace(" https://late.example.com/files/", ""), first);

    // Named again, by the same visit or another, nothing is loaded afresh a second time.
    let again = as_a_visit("/admin/names-a-source?x=1").await;
    assert_eq!(again.status().as_u16(), 200);
    assert!(again.header("x-inertia-location").is_none());
    assert!(policy(&again).contains(with));
    assert!(policy_of(&app).await.contains(with));
    assert!(policy(&as_a_visit("/admin/names-nothing").await).contains(with));

    // What can't be named is refused as it is at the start, and changes nothing.
    let admin = laravel::resolve::<Admin>().await?;
    for other in [
        "javascript:alert(1)",
        "https://[::1]/x",
        "https://late.example.com/a b",
        "https://x.example/;script-src *",
    ] {
        assert!(admin.pictures_also_from(other).is_err(), "{other}");
    }
    assert!(policy_of(&app).await.contains(with));
    // A source named at the start needs no naming again, and is no new one.
    admin.pictures_also_from("https://cdn.example.com").unwrap();
    assert_eq!(policy_of(&app).await.matches("https://cdn.example.com").count(), 1);
    // No more than sixteen are named this way: the policy is a header of every answer.
    let mut refused = None;
    for number in 0..20 {
        if let Err(why) = admin.pictures_also_from(&format!("https://bucket-{number}.example.com")) {
            refused.get_or_insert((number, why));
        }
    }
    let (number, why) = refused.expect("a seventeenth source is refused");
    assert_eq!(number, 15, "{why}");
    assert!(why.contains("16 sources were named already"), "{why}");
    assert!(policy_of(&app).await.len() < 1200);

    Ok(())
}

fn naming_later_by_a_change() -> Application {
    naming_later()
}

#[laravel::test(app = naming_later_by_a_change)]
async fn a_change_that_names_a_source_sends_the_browser_on_with_a_fresh_load(app: Application) -> laravel::Result<()> {
    account("Ada", true).await?;
    let adas = enter(&app, "Ada").await;
    let version = admin_version(&app).await;

    // Sent by the admin's own page: where it would have been redirected, it is told to load
    // that page afresh.
    let changed = app
        .post("/admin/names-a-source")
        .header("x-inertia", "true")
        .header("x-inertia-version", &version)
        .with_cookies_from(&adas)
        .await;
    assert_eq!(changed.status().as_u16(), 409, "{}", changed.text());
    assert_eq!(changed.header("x-inertia-location"), Some("/admin/files"));
    assert!(changed.header("location").is_none());
    assert!(
        changed
            .header("content-security-policy")
            .unwrap_or_default()
            .contains("https://late.example.com/files/")
    );

    Ok(())
}

fn naming_later_by_a_plain_form() -> Application {
    naming_later()
}

#[laravel::test(app = naming_later_by_a_plain_form)]
async fn a_form_sent_without_the_admins_page_is_redirected_as_ever(app: Application) -> laravel::Result<()> {
    account("Ada", true).await?;
    let adas = enter(&app, "Ada").await;

    // A browser that follows the redirect loads a whole page, with the policy of that moment.
    let changed = app.post("/admin/names-a-source").with_cookies_from(&adas).await;
    changed.assert_redirect();
    assert_eq!(changed.header("location"), Some("/admin/files"));
    assert!(changed.header("x-inertia-location").is_none());

    Ok(())
}
