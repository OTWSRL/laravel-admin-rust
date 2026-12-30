//! Notes: a list with a filter, formatted text, a date and an owner found by searching, kept in
//! memory. The browser tests write them with the admin's editor.

use std::sync::{LazyLock, Mutex};

use laravel::prelude::Request;
use otwdesign_admin::{
    Action, Boxes, Column, Field, Filter, Invalid, ListQuery, Listing, MAX_LOOKUP_OPTIONS, Resource, Row, Values,
    say_saved, searched, time_zone,
};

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
        laravel::abort!(403, "the note is locked by its owner");
    }

    Ok(())
}

const STATUSES: [(&str, &str); 2] = [("draft", "Draft"), ("published", "Published")];

const FIRST_NAMES: [&str; 20] = [
    "Ada", "Alan", "Barbara", "Claude", "Dennis", "Edsger", "Frances", "Grace", "Hedy", "Ivan", "Joan", "Ken", "Linus",
    "Margaret", "Niklaus", "Olga", "Radia", "Sophie", "Tim", "Vint",
];
const LAST_NAMES: [&str; 15] = [
    "Allen",
    "Bartik",
    "Cerf",
    "Dijkstra",
    "Easley",
    "Feigenbaum",
    "Goldberg",
    "Hopper",
    "Iverson",
    "Johnson",
    "Kay",
    "Lamarr",
    "Moore",
    "Naur",
    "Perlman",
];

/// The people a note can belong to, by number: three hundred of them, more than a form carries.
pub(crate) fn people() -> impl Iterator<Item = (String, String)> {
    FIRST_NAMES
        .iter()
        .flat_map(|first| LAST_NAMES.iter().map(move |last| format!("{first} {last}")))
        .enumerate()
        .map(|(index, name)| ((index + 1).to_string(), name))
}

/// The owner's choices for one request: the note's own owner first, so the form can name them,
/// then the people whose name holds what was typed, one page of them at most.
pub(crate) fn owners(typed: Option<&str>, current: Option<&str>) -> Vec<(String, String)> {
    let typed = typed.map(str::to_lowercase);
    let own = people().filter(|(number, _)| current == Some(number.as_str()));
    let found = people()
        .filter(|(number, _)| current != Some(number.as_str()))
        .filter(|(_, name)| typed.as_ref().is_none_or(|typed| name.to_lowercase().contains(typed)));

    own.chain(found).take(MAX_LOOKUP_OPTIONS).collect()
}

pub struct Notes;

/// The place in a list that `id` names: a number in its own spelling and no other. An id comes
/// from an address, and `00`, `+0` and `000` would each read as 0 to a plain parse: three
/// addresses for one record, where every rule that goes by an id's text reads three records.
pub fn place(id: &str) -> Option<usize> {
    id.parse::<usize>().ok().filter(|place| place.to_string() == id)
}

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

    async fn fields(&self, request: &Request, id: Option<&str>) -> laravel::Result<Vec<Field>> {
        let current = {
            let notes = NOTES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            id.and_then(place)
                .and_then(|index| notes.get(index))
                .and_then(|note| note.get("owner").cloned())
        };
        let owners = owners(searched(request, "owner").as_deref(), current.as_deref());

        Ok(vec![
            // Laid out as WordPress lays out a post: the title on top, the editor, Publish at the side.
            Field::text("title", "Title").required().title(),
            // The notes are kept in memory, where nothing cuts a long text: a table's column
            // would have to hold this many characters at four bytes each.
            Field::rich_text("body", "Body").max(200_000),
            Field::select("status", "Status", STATUSES)
                .required()
                .initial("draft")
                .side("Publish")
                .post_status("draft", "pending", "published"),
            Field::date_time("at", "Publish on")
                .in_zone(&time_zone())
                .side("Publish"),
            Field::lookup("owner", "Owner", owners).side("Owner"),
        ])
    }

    /// Kept in memory, which holds what it is handed: there is no database to read back.
    fn checks_what_it_stored(&self) -> bool {
        true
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

        let Some(note) = place(id).and_then(|index| notes.get(index)) else {
            return Ok(None);
        };
        refuse_kept(note)?;

        Ok(Some(note.clone()))
    }

    /// The admin sends one page of owners and can't hold what comes back to it, so it asks
    /// here before it calls `create` or `update`: one of the people, by their own number.
    async fn allows_choice(&self, _: &Request, _: Option<&str>, key: &str, value: &str) -> laravel::Result<bool> {
        Ok(key == "owner" && people().any(|(number, _)| number == value))
    }

    async fn create(&self, request: &Request, values: &Values) -> laravel::Result<Result<String, Invalid>> {
        let index = {
            let mut notes = NOTES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            notes.push(values.clone());

            notes.len() - 1
        };
        // The boxes of this example refuse nothing. In a database this stands in the transaction that adds the note.
        Boxes::of(request).save(index).await?;

        Ok(Ok(index.to_string()))
    }

    /// What other packages keep for a note is kept with it.
    fn extendable(&self) -> bool {
        true
    }

    async fn update(
        &self,
        request: &Request,
        id: &str,
        values: &Values,
    ) -> laravel::Result<Option<Result<(), Invalid>>> {
        Boxes::of(request).save(id).await?;
        let mut notes = NOTES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(note) = place(id).and_then(|index| notes.get_mut(index)) else {
            return Ok(None);
        };
        refuse_kept(note)?;
        if values["status"] == "published" && note["status"] != "published" {
            say_saved(request, "Note published.");
        }
        *note = values.clone();

        Ok(Some(Ok(())))
    }
}

#[cfg(test)]
mod tests {
    use super::place;

    #[test]
    fn an_id_names_a_record_in_its_own_spelling_only() {
        assert_eq!(place("0"), Some(0));
        assert_eq!(place("17"), Some(17));
        for other in [
            "00", "+0", "000", "017", "+17", " 17", "17 ", "1_7", "0x11", "-0", "", "١٧",
        ] {
            assert_eq!(place(other), None, "{other:?}");
        }
    }
}
