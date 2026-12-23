//! Files: a small library kept in memory, for the browser tests of the admin's building blocks
//! for files. It is shown as a grid, takes uploads, and is the library the editor's "Add Media"
//! button and an attachment field choose from. A real one is a package: the media library.

use std::sync::{LazyLock, Mutex, PoisonError};

use laravel::http::UploadedFile;
use laravel::prelude::*;
use otwdesign_admin::{
    Action, Attachment, BulkAction, Column, Field, Invalid, ListQuery, Listing, Notice, Resource, Row, Uploads, Values,
};

/// A kept file: its name and what it holds. One that was deleted holds nothing and has no name.
type Kept = (String, Vec<u8>);

static FILES: LazyLock<Mutex<Vec<Kept>>> = LazyLock::new(|| Mutex::new(Vec::new()));

fn files() -> std::sync::MutexGuard<'static, Vec<Kept>> {
    FILES.lock().unwrap_or_else(PoisonError::into_inner)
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

fn shown(index: usize, name: &str, bytes: &[u8]) -> Attachment {
    let address = format!("/kept/{index}");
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
    file.picture(width, height)
        .size("thumbnail", "Thumbnail", format!("{address}?size=thumbnail"), 150, 150)
        .size("medium", "Medium", format!("{address}?size=medium"), 300, 225)
}

fn row(index: usize, name: &str, bytes: &[u8]) -> Row {
    Row::new(index)
        .cell("name", name)
        .cell("size", bytes.len())
        .attachment(shown(index, name, bytes))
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
        vec![Column::new("name", "File"), Column::new("size", "Bytes").numeric()]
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
        let found: Vec<Row> = files
            .iter()
            .enumerate()
            .filter(|(_, (name, _))| !name.is_empty())
            .filter(|(_, (name, _))| {
                query
                    .search
                    .as_ref()
                    .is_none_or(|search| name.contains(search.as_str()))
            })
            .map(|(index, (name, bytes))| row(index, name, bytes))
            .collect();
        let total = found.len() as u64;
        // The newest first, as a library shows them.
        let rows = found
            .into_iter()
            .rev()
            .skip(query.offset() as usize)
            .take(query.per_page as usize)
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

        Ok(Ok(row(files.len() - 1, &name, &bytes)))
    }

    async fn bulk(&self, _: &Request, action: &str, ids: &[String]) -> laravel::Result<Notice> {
        if action != "delete" {
            laravel::abort!(403);
        }
        let mut files = files();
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

/// `GET /kept/{index}`: a kept file, as the site serves it: as what its ending says it is, and
/// never to be read as anything else.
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
        Some(Uploads::new(4 * 1024 * 1024))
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
