//! Notes: a list with a filter, formatted text and a date, kept in memory. The browser tests
//! write them with the admin's editor.

use std::sync::{LazyLock, Mutex};

use laravel::prelude::Request;
use otwdesign_admin::{Action, Column, Field, Filter, Invalid, ListQuery, Listing, Resource, Row, Values};

/// The notes, starting with one whose text holds code, as someone trusted with any HTML may
/// write it. The editor is shown it as it is, and runs none of it.
static NOTES: LazyLock<Mutex<Vec<Values>>> = LazyLock::new(|| {
    let old = [
        ("title", "From before"),
        (
            "body",
            "<p onclick=\"top.steal()\">Old text <img src=\"x\" onerror=\"top.steal()\"><script>top.steal()</script>\
             <a href=\"javascript:top.steal()\">a link</a></p><iframe srcdoc=\"<script>top.steal()</script>\"></iframe>",
        ),
        ("status", "published"),
        ("at", ""),
    ];

    // And one that is nobody's to open here: the list shows it locked, and the resource refuses it.
    let kept = [
        ("title", KEPT),
        ("body", "<p>Not yours.</p>"),
        ("status", "published"),
        ("at", ""),
    ];
    let note = |pairs: [(&str, &str); 4]| -> Values {
        pairs
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value.to_owned()))
            .collect()
    };

    Mutex::new(vec![note(old), note(kept)])
});

/// The title of the note that nobody may open.
const KEPT: &str = "Someone else's";

/// Refuses the note that isn't anyone's to open.
fn refuse_kept(note: &Values) -> laravel::Result<()> {
    if note.get("title").is_some_and(|title| title == KEPT) {
        laravel::abort!(403);
    }

    Ok(())
}

const STATUSES: [(&str, &str); 2] = [("draft", "Draft"), ("published", "Published")];

pub struct Notes;

impl Resource for Notes {
    fn slug(&self) -> &str {
        "notes"
    }

    fn label(&self) -> &str {
        "Notes"
    }

    fn noun(&self) -> (&str, &str) {
        ("note", "notes")
    }

    fn capability(&self, _: Action<'_>) -> &str {
        "list_accounts"
    }

    fn columns(&self) -> Vec<Column> {
        vec![
            Column::new("title", "Title"),
            Column::new("status", "Status"),
            Column::new("at", "Date"),
        ]
    }

    async fn filters(&self, _: &Request) -> laravel::Result<Vec<Filter>> {
        Ok(vec![Filter::new("status", "All statuses", STATUSES)])
    }

    async fn fields(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
        Ok(vec![
            // Laid out as WordPress lays out a post: the title on top, the editor, Publish at the side.
            Field::text("title", "Title").required().title(),
            Field::rich_text("body", "Body"),
            Field::select("status", "Status", STATUSES)
                .required()
                .initial("draft")
                .side("Publish")
                .post_status("draft", "pending", "published"),
            Field::date_time("at", "Publish on").side("Publish"),
        ])
    }

    fn creatable(&self) -> bool {
        true
    }

    fn editable(&self) -> bool {
        true
    }

    async fn list(&self, _: &Request, query: &ListQuery) -> laravel::Result<Listing> {
        let notes = NOTES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let rows: Vec<Row> = notes
            .iter()
            .enumerate()
            .filter(|(_, note)| {
                query
                    .filters
                    .get("status")
                    .is_none_or(|status| note.get("status") == Some(status))
            })
            .map(|(index, note)| {
                let row = Row::new(index)
                    .cell("title", &note["title"])
                    .cell("status", &note["status"])
                    .cell("at", note["at"].replace('T', " "));
                if note["title"] == KEPT { row.locked() } else { row }
            })
            .collect();

        Ok(Listing {
            total: rows.len() as u64,
            rows,
        })
    }

    async fn find(&self, _: &Request, id: &str) -> laravel::Result<Option<Values>> {
        let notes = NOTES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);

        let Some(note) = id.parse::<usize>().ok().and_then(|index| notes.get(index)) else {
            return Ok(None);
        };
        refuse_kept(note)?;

        Ok(Some(note.clone()))
    }

    async fn create(&self, _: &Request, values: &Values) -> laravel::Result<Result<String, Invalid>> {
        let mut notes = NOTES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        notes.push(values.clone());

        Ok(Ok((notes.len() - 1).to_string()))
    }

    async fn update(&self, _: &Request, id: &str, values: &Values) -> laravel::Result<Option<Result<(), Invalid>>> {
        let mut notes = NOTES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(note) = id.parse::<usize>().ok().and_then(|index| notes.get_mut(index)) else {
            return Ok(None);
        };
        refuse_kept(note)?;
        *note = values.clone();

        Ok(Some(Ok(())))
    }
}
