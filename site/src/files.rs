//! Files: a small library kept in memory, for the browser tests of the admin's building blocks
//! for files. It is shown as a grid, takes uploads, and is the library the editor's "Add Media"
//! button and an attachment field choose from. A real one is a package: the media library.
//! Beside it, a list whose records each hold one file of the library.

use std::collections::BTreeMap;
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::notes::place;
use laravel::http::UploadedFile;
use laravel::prelude::*;
use otwdesign_admin::{
    Access, Action, Attachment, BulkAction, Column, Field, Filter, Invalid, Library, ListQuery, Listing, Notice,
    Resource, Row, Uploads, Values,
};

/// A kept file: its name and what it holds. One that was deleted holds nothing and has no name.
type Kept = (String, Vec<u8>);

static FILES: LazyLock<Mutex<Vec<Kept>>> = LazyLock::new(|| Mutex::new(Vec::new()));

fn files() -> std::sync::MutexGuard<'static, Vec<Kept>> {
    FILES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The smaller sizes of a picture: name, label, width, height, and how long after the upload it is made for a picture
/// named `slow-…`, as by a queue worker.
const SIZES: [(&str, &str, u32, u32, Duration); 2] = [
    ("thumbnail", "Thumbnail", 150, 150, Duration::from_millis(500)),
    ("medium", "Medium", 300, 225, Duration::from_secs(3)),
];

/// When the pictures whose sizes are made later were uploaded, by their place among the files.
static UPLOADED: LazyLock<Mutex<BTreeMap<usize, Instant>>> = LazyLock::new(|| Mutex::new(BTreeMap::new()));

/// Whether a size that is made `after` the upload is there. One of a picture named `never-…` never is, as where no worker
/// runs, and every other picture has its sizes at once.
fn is_made(index: usize, name: &str, after: Duration) -> bool {
    if name.starts_with("never-") {
        return false;
    }
    let uploaded = UPLOADED.lock().unwrap_or_else(PoisonError::into_inner);

    !name.starts_with("slow-") || uploaded.get(&index).is_none_or(|at| at.elapsed() >= after)
}

fn is_picture(name: &str) -> bool {
    name.ends_with(".png")
}

/// A PNG's width and height, from its header.
fn measures(bytes: &[u8]) -> (u32, u32) {
    let side = |at: usize| {
        bytes
            .get(at..at + 4)
            .and_then(|side| side.try_into().ok())
            .map_or(1, u32::from_be_bytes)
    };

    (side(16), side(20))
}

/// Another site that serves this library's files, for the browser tests of pictures that come
/// from elsewhere: this same application under another name, such as `http://localhost:8765`
/// beside `http://127.0.0.1:8765`, which a browser takes for another site. `e2e/serve.sh` sets
/// it. Left unset, every file is served by the site itself and the library names no source.
fn elsewhere() -> Option<&'static str> {
    static ELSEWHERE: LazyLock<Option<String>> =
        LazyLock::new(|| std::env::var("FILES_ELSEWHERE").ok().filter(|site| !site.is_empty()));

    ELSEWHERE.as_deref()
}

/// Where a file is served. A file named `far-…` is served by the other site, from the folder
/// the library names as a picture source; one named `stray-…` from a folder of that site which
/// the library does not name, so no page of the admin shows it.
fn address_of(index: usize, name: &str) -> String {
    match elsewhere() {
        Some(site) if name.starts_with("far-") => format!("{site}/kept/{index}"),
        Some(site) if name.starts_with("stray-") => format!("{site}/stray/{index}"),
        _ => format!("/kept/{index}"),
    }
}

fn shown(index: usize, name: &str, bytes: &[u8]) -> Attachment {
    let address = address_of(index, name);
    let file = Attachment::new(
        &address,
        name,
        if is_picture(name) {
            "image/png"
        } else {
            "application/pdf"
        },
    )
    .title(name.rsplit_once('.').map_or(name, |(stem, _)| stem))
    .alt(format!("Alternative text of {name}"));
    if !is_picture(name) {
        return file;
    }
    let (width, height) = measures(bytes);

    // The one picture stands for each of its sizes here: a real library keeps smaller copies.
    SIZES.iter().filter(|(.., after)| is_made(index, name, *after)).fold(
        file.picture(width, height),
        |file, (size, label, width, height, _)| {
            file.size(*size, *label, format!("{address}?size={size}"), *width, *height)
        },
    )
}

/// The file a record's id names. `None` for an id that names no file, or one that was deleted:
/// a deleted file leaves its place empty, so its id is never another file's.
fn named(id: &str) -> Option<Attachment> {
    let files = files();
    let index = place(id)?;
    let (name, bytes) = files.get(index).filter(|(name, _)| !name.is_empty())?;

    Some(shown(index, name, bytes))
}

/// What a file's name says of it, for the browser tests. Each ends with two hyphens, so that no test gives a file such a name
/// without meaning it.
const LOCKED: &str = "locked--";
const UNOPENED: &str = "unopened--";
const NEVER_DELETED: &str = "never-deleted--";

fn row(index: usize, name: &str, bytes: &[u8]) -> Row {
    let to_come = SIZES
        .iter()
        .filter(|(.., after)| is_picture(name) && !is_made(index, name, *after));

    let row = Row::new(index)
        .cell("name", name)
        .cell("size", bytes.len())
        .attachment(shown(index, name, bytes))
        .sizes_to_come(to_come.map(|(size, ..)| *size));

    // A file of somebody else's, one that is only deleted, and one that never is.
    match name {
        _ if name.starts_with(LOCKED) => row.locked(),
        _ if name.starts_with(UNOPENED) => row.without_edit(),
        _ if name.starts_with(NEVER_DELETED) => row.without("delete"),
        _ => row,
    }
}

pub struct Files;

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
            Action::Bulk(_) => "delete_accounts",
            _ => "list_accounts",
        }
    }

    fn columns(&self) -> Vec<Column> {
        vec![
            Column::new("name", "File"),
            // Whoever sorts by it looks for the biggest.
            Column::new("size", "Bytes").sortable().highest_first().numeric(),
        ]
    }

    fn searchable(&self) -> bool {
        true
    }

    fn per_page(&self) -> u64 {
        4
    }

    fn grid(&self) -> bool {
        true
    }

    /// The file behind an id, for any form that keeps one: what makes this a library that other
    /// packages' forms can use.
    async fn attachment(&self, _: &Request, id: &str) -> laravel::Result<Option<Attachment>> {
        Ok(named(id))
    }

    /// The choice of the filter below that lists pictures alone.
    fn pictures(&self) -> Option<(&str, &str)> {
        Some(("kind", "picture"))
    }

    fn editable(&self) -> bool {
        true
    }

    fn uploads(&self) -> Option<Uploads> {
        Some(Uploads::new(200_000).accept(["png", "pdf"]))
    }

    fn bulk_actions(&self) -> Vec<BulkAction> {
        vec![
            BulkAction::new("delete", "Delete permanently")
                .confirm("Delete these files for good?")
                .on_row(),
        ]
    }

    /// Pictures or everything else: a drop-down above the list, for the browser tests of a
    /// list that names a picture source and is narrowed.
    async fn filters(&self, _: &Request) -> laravel::Result<Vec<Filter>> {
        Ok(vec![Filter::new(
            "kind",
            "All files",
            [("picture", "Pictures"), ("document", "Documents")],
        )])
    }

    async fn fields(&self, _: &Request, id: Option<&str>) -> laravel::Result<Vec<Field>> {
        let files = files();
        let kept = id
            .and_then(|id| id.parse::<usize>().ok())
            .and_then(|index| Some((index, files.get(index)?)));
        let mut file = Field::attachment("file", "File").disabled();
        if let Some((index, (name, bytes))) = kept {
            file = file.shows(shown(index, name, bytes));
        }

        Ok(vec![Field::text("name", "Name").required().title(), file])
    }

    async fn find(&self, _: &Request, id: &str) -> laravel::Result<Option<Values>> {
        let files = files();
        let found = id
            .parse::<usize>()
            .ok()
            .and_then(|index| files.get(index))
            .filter(|(name, _)| !name.is_empty());

        Ok(
            found
                .map(|(name, _)| Values::from([("name".to_owned(), name.clone()), ("file".to_owned(), id.to_owned())])),
        )
    }

    async fn update(&self, _: &Request, id: &str, values: &Values) -> laravel::Result<Option<Result<(), Invalid>>> {
        let mut files = files();
        let Some(kept) = id.parse::<usize>().ok().and_then(|index| files.get_mut(index)) else {
            return Ok(None);
        };
        // The name keeps its ending: it says what the file is.
        let ending = kept.0.rsplit_once('.').map_or("", |(_, ending)| ending).to_owned();
        let stem = values["name"]
            .rsplit_once('.')
            .map_or(values["name"].as_str(), |(stem, _)| stem);
        kept.0 = format!("{stem}.{ending}");

        Ok(Some(Ok(())))
    }

    async fn list(&self, _: &Request, query: &ListQuery) -> laravel::Result<Listing> {
        let files = files();
        let mut found: Vec<(usize, &Kept)> = files
            .iter()
            .enumerate()
            .filter(|(_, (name, _))| !name.is_empty())
            .filter(|(_, (name, _))| {
                query
                    .search
                    .as_ref()
                    .is_none_or(|search| name.contains(search.as_str()))
            })
            .filter(|(_, (name, _))| match query.filters.get("kind").map(String::as_str) {
                Some("picture") => is_picture(name),
                Some("document") => !is_picture(name),
                _ => true,
            })
            .collect();
        let total = found.len() as u64;
        // The newest first, as a library shows them. Of files of one size too.
        found.reverse();
        if let Some(sort) = &query.sort {
            found.sort_by(|(_, (_, one)), (_, (_, other))| {
                let order = one.len().cmp(&other.len());
                if sort.descending { order.reverse() } else { order }
            });
        }
        let rows = found
            .into_iter()
            .skip(query.offset() as usize)
            .take(query.per_page as usize)
            .map(|(index, (name, bytes))| row(index, name, bytes))
            .collect();

        Ok(Listing { rows, total })
    }

    async fn upload(&self, _: &Request, file: &UploadedFile) -> laravel::Result<Result<Row, Invalid>> {
        let name: String = file
            .client_name()
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ' '))
            .collect();
        let bytes = file.bytes().await?;
        // A picture by its first bytes, or a PDF by its: nothing else, whatever it is named.
        let png = name.ends_with(".png") && bytes.starts_with(b"\x89PNG\r\n\x1a\n");
        let pdf = name.ends_with(".pdf") && bytes.starts_with(b"%PDF-");
        if !png && !pdf {
            return Ok(Err(Invalid::form(
                "Sorry, you are not allowed to upload this file type.",
            )));
        }
        let mut files = files();
        files.push((name.clone(), bytes.clone()));
        UPLOADED
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(files.len() - 1, Instant::now());

        Ok(Ok(row(files.len() - 1, &name, &bytes)))
    }

    /// The folder of the other site that some of the pictures are served from. The admin names
    /// it in the content security policy of this library's own pages, and of a form that shows
    /// its files: a browser loads each of those as a document.
    async fn picture_sources(&self, _: &Request) -> laravel::Result<Vec<String>> {
        Ok(elsewhere().map(|site| format!("{site}/kept")).into_iter().collect())
    }

    async fn bulk(&self, _: &Request, action: &str, ids: &[String]) -> laravel::Result<Notice> {
        if action != "delete" {
            laravel::abort!(403);
        }
        let mut files = files();
        let is_kept = |id: &String| {
            place(id)
                .and_then(|index| files.get(index))
                .is_some_and(|(name, _)| name.starts_with(LOCKED) || name.starts_with(NEVER_DELETED))
        };
        if ids.iter().any(is_kept) {
            laravel::abort!(403);
        }
        let mut deleted = 0;
        for id in ids {
            if let Some(kept) = id.parse::<usize>().ok().and_then(|index| files.get_mut(index))
                && !kept.0.is_empty()
            {
                *kept = (String::new(), Vec::new());
                deleted += 1;
            }
        }

        Ok(match deleted {
            0 => Notice::error("No files were deleted."),
            1 => Notice::success("File permanently deleted."),
            count => Notice::success(format!("{count} files permanently deleted.")),
        })
    }
}

/// `GET /kept/{index}` and `GET /stray/{index}`: a kept file, as the site serves it: as what its
/// ending says it is, and never to be read as anything else.
pub async fn kept(Params(index): Params<String>) -> laravel::Result<Response> {
    let files = files();
    let Some((name, bytes)) = index
        .parse::<usize>()
        .ok()
        .and_then(|index| files.get(index))
        .filter(|(name, _)| !name.is_empty())
    else {
        laravel::abort!(404);
    };
    let kind = if is_picture(name) {
        "image/png"
    } else {
        "application/pdf"
    };

    Ok(Response::new(bytes.clone())
        .with_header("content-type", kind)
        .with_header("x-content-type-options", "nosniff"))
}

/// Covers: records that each hold a name, a file and a picture, both chosen from the library and
/// kept by their ids, in memory. It knows nothing of [`Files`] but what any package would: it
/// asks the admin for the library, whichever that is. An editor may make covers and not see
/// the library, so the browser tests have someone whose form has neither field.
pub struct Covers;

static COVERS: LazyLock<Mutex<Vec<Values>>> = LazyLock::new(|| Mutex::new(Vec::new()));

fn covers() -> std::sync::MutexGuard<'static, Vec<Values>> {
    COVERS.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Resource for Covers {
    fn slug(&self) -> &str {
        "covers"
    }

    fn label(&self) -> &str {
        "Covers"
    }

    fn noun(&self) -> (&str, &str) {
        ("cover", "covers")
    }

    fn capability(&self, _: Action<'_>) -> &str {
        "make_covers"
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("name", "Name")]
    }

    fn creatable(&self) -> bool {
        true
    }

    fn editable(&self) -> bool {
        true
    }

    async fn fields(&self, request: &Request, id: Option<&str>) -> laravel::Result<Vec<Field>> {
        let mut fields = vec![Field::text("name", "Name").required()];
        // The library, for whoever may choose from it: nobody else's form has the two fields.
        let Some(access) = Access::of(request) else {
            return Ok(fields);
        };
        let Some(library) = Library::of(&access).await? else {
            return Ok(fields);
        };
        let held = id.and_then(place).and_then(|index| covers().get(index).cloned());
        for mut field in [
            Field::attachment("file", "File"),
            Field::attachment("picture", "Picture").pictures().buttons(
                "Set picture",
                "Replace picture",
                "Remove picture",
            ),
        ] {
            // The file the record holds now, for the field to show.
            let id = held.as_ref().and_then(|cover| cover.get(&field.key));
            if let Some(id) = id.filter(|id| !id.is_empty())
                && let Some(file) = library.attachment(request, id).await?
            {
                field = field.shows(file);
            }
            fields.push(field);
        }

        Ok(fields)
    }

    async fn find(&self, _: &Request, id: &str) -> laravel::Result<Option<Values>> {
        Ok(place(id).and_then(|index| covers().get(index).cloned()))
    }

    async fn create(&self, _: &Request, values: &Values) -> laravel::Result<Result<String, Invalid>> {
        let mut covers = covers();
        covers.push(values.clone());

        Ok(Ok((covers.len() - 1).to_string()))
    }

    async fn update(&self, _: &Request, id: &str, values: &Values) -> laravel::Result<Option<Result<(), Invalid>>> {
        let mut covers = covers();
        let Some(cover) = place(id).and_then(|index| covers.get_mut(index)) else {
            return Ok(None);
        };
        // What the person's form had no field for has no value here, and stays as it is.
        cover.extend(values.clone());

        Ok(Some(Ok(())))
    }

    async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
        let rows: Vec<Row> = covers()
            .iter()
            .enumerate()
            .map(|(index, cover)| Row::new(index).cell("name", &cover["name"]))
            .collect();

        Ok(Listing {
            total: rows.len() as u64,
            rows,
        })
    }
}

/// Scans: a box that takes larger files from whoever may enter the admin and keeps nothing of
/// them. It is here for the browser tests of uploads that find no place: a file large enough
/// that a browser is still sending it when the answer is given, and three people to send one.
pub struct Scans;

/// How many scans were handed in.
static SCANNED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

impl Resource for Scans {
    fn slug(&self) -> &str {
        "scans"
    }

    fn label(&self) -> &str {
        "Scans"
    }

    fn noun(&self) -> (&str, &str) {
        ("scan", "scans")
    }

    fn capability(&self, action: Action<'_>) -> &str {
        match action {
            Action::Create => otwdesign_admin::capability::ACCESS_ADMIN,
            _ => "list_accounts",
        }
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("name", "Scan")]
    }

    fn uploads(&self) -> Option<Uploads> {
        Some(Uploads::new(16 * 1024 * 1024))
    }

    async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
        Ok(Listing::default())
    }

    async fn upload(&self, _: &Request, file: &UploadedFile) -> laravel::Result<Result<Row, Invalid>> {
        let name: String = file
            .client_name()
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
            .collect();
        let number = SCANNED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);

        Ok(Ok(Row::new(number).cell("name", name)))
    }
}

/// `POST {admin}/scans/import`: a page of the application's own that takes a file, made as the
/// admin's README says. The form has arrived by the time this runs, so who is sending is asked
/// once more.
pub async fn import(request: Request) -> laravel::Result<&'static str> {
    let Some(arrived) = otwdesign_admin::Access::of(&request) else {
        laravel::abort!(403);
    };
    if !arrived
        .now::<crate::models::Account>()
        .await?
        .can(otwdesign_admin::capability::ACCESS_ADMIN)
        .await?
    {
        laravel::abort!(403);
    }

    Ok("Imported.")
}
