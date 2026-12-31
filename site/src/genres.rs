//! Genres: a tree of records whose form stands beside their list, kept in memory. The bookmarks'
//! box of genres is made of them, and adds one.

use std::collections::BTreeMap;
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};

use laravel::prelude::Request;
use otwdesign_admin::{
    Action, BulkAction, Column, Field, Invalid, ListQuery, Listing, Notice, Resource, Row, TreePage, Values,
};

/// A genre: its id, its name, and how deep it stands under the ones before it.
type Genre = (usize, String, usize);

/// How many levels deep a genre stands at most.
pub const LEVELS: usize = 3;

/// The genre a bookmark has when it has no other, which stays.
const UNSORTED: usize = 1;

static GENRES: LazyLock<Mutex<Vec<Genre>>> = LazyLock::new(|| {
    Mutex::new(vec![
        (UNSORTED, "Unsorted".to_owned(), 0),
        (2, "Fiction".to_owned(), 0),
        (3, "Crime".to_owned(), 1),
    ])
});

fn genres() -> MutexGuard<'static, Vec<Genre>> {
    GENRES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Every genre as a choice, in the order of the tree.
pub fn choices() -> Vec<(String, String, usize)> {
    genres()
        .iter()
        .map(|(id, name, depth)| (id.to_string(), name.clone(), *depth))
        .collect()
}

pub struct Genres;

impl Resource for Genres {
    fn slug(&self) -> &str {
        "genres"
    }

    fn label(&self) -> &str {
        "Genres"
    }

    fn noun(&self) -> (&str, &str) {
        ("genre", "genres")
    }

    fn capability(&self, _: Action<'_>) -> &str {
        "list_accounts"
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("name", "Name")]
    }

    fn bulk_actions(&self) -> Vec<BulkAction> {
        vec![BulkAction::new("delete", "Delete").on_row()]
    }

    fn creatable(&self) -> bool {
        true
    }

    fn adds_beside_list(&self) -> bool {
        true
    }

    fn editable(&self) -> bool {
        true
    }

    async fn fields(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
        let above = choices().into_iter().filter(|(.., depth)| depth + 1 < LEVELS);
        let above = above.map(|(id, name, _)| (id, name));

        Ok(vec![
            Field::text("name", "Name").required().max(30),
            Field::select("under", "Parent Genre", above),
        ])
    }

    async fn list(&self, _: &Request, query: &ListQuery) -> laravel::Result<Listing> {
        let genres = genres();
        // The line of genres down to the one before, for what each is under.
        let mut line: Vec<usize> = Vec::new();
        let keys: Vec<(usize, Option<usize>)> = genres
            .iter()
            .map(|(id, _, depth)| {
                line.truncate(*depth);
                let above = line.last().copied();
                line.push(*id);
                (*id, above)
            })
            .collect();
        let names: BTreeMap<usize, &str> = genres.iter().map(|(id, name, _)| (*id, name.as_str())).collect();

        Ok(TreePage::of(keys, query).listing(|id| {
            let row = Row::new(id).cell("name", names.get(&id)?);
            Some(if id == UNSORTED { row.without("delete") } else { row })
        }))
    }

    async fn find(&self, _: &Request, id: &str) -> laravel::Result<Option<Values>> {
        let genres = genres();

        Ok(genres.iter().find(|genre| genre.0.to_string() == id).map(|genre| {
            Values::from([
                ("name".to_owned(), genre.1.clone()),
                ("under".to_owned(), String::new()),
            ])
        }))
    }

    async fn withholds(&self, _: &Request, id: &str) -> laravel::Result<Vec<String>> {
        Ok(if id == UNSORTED.to_string() {
            vec!["delete".to_owned()]
        } else {
            Vec::new()
        })
    }

    async fn create(&self, _: &Request, values: &Values) -> laravel::Result<Result<String, Invalid>> {
        let mut genres = genres();
        if genres.iter().any(|(_, name, _)| *name == values["name"]) {
            return Ok(Err(Invalid::field("name", "There is a genre with that name already.")));
        }
        let above = genres
            .iter()
            .position(|(id, ..)| id.to_string() == values["under"])
            .map(|index| (index + 1, genres[index].2 + 1));
        let (place, depth) = above.unwrap_or((genres.len(), 0));
        let id = genres.iter().map(|(id, ..)| *id).max().unwrap_or_default() + 1;
        genres.insert(place, (id, values["name"].clone(), depth));

        Ok(Ok(id.to_string()))
    }

    async fn bulk(&self, _: &Request, _: &str, ids: &[String]) -> laravel::Result<Notice> {
        let kept = UNSORTED.to_string();
        genres().retain(|(id, ..)| id.to_string() == kept || !ids.contains(&id.to_string()));

        Ok(if ids.contains(&kept) {
            Notice::error("Unsorted can't be deleted.")
        } else {
            Notice::success("The genres were deleted.")
        })
    }
}
