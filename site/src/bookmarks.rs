//! Bookmarks: a list whose records are filed under several topics and carry tags, kept in memory.
//! The browser tests fill in the tree of tick boxes and the box of tags on it.

use std::collections::BTreeMap;
use std::sync::{LazyLock, Mutex, PoisonError};

use laravel::http::Json;
use laravel::prelude::*;
use otwdesign_admin::{
    Action, Boxes, Column, Field, Invalid, ListQuery, Listing, Resource, Row, Values, authorize,
    capability::ACCESS_ADMIN, searched,
};

use crate::genres;
use crate::notes::place;

/// The topics, each with how deep it stands under the ones before it.
const TOPICS: [(&str, &str, usize); 6] = [
    ("1", "News", 0),
    ("2", "Local", 1),
    ("3", "Village <b>hall</b>", 2),
    ("4", "World", 1),
    ("5", "Science", 0),
    ("6", "Space", 1),
];

/// How many tags one bookmark takes.
const MOST: usize = 5;

static BOOKMARKS: LazyLock<Mutex<Vec<Values>>> = LazyLock::new(|| {
    let bookmark = |title: &str, topics: &str, tags: &str| {
        Values::from([
            ("title".to_owned(), title.to_owned()),
            ("topics".to_owned(), topics.to_owned()),
            ("tags".to_owned(), tags.to_owned()),
            ("genres".to_owned(), String::new()),
        ])
    };

    Mutex::new(vec![
        bookmark("Orbits", "4,6", "rust, <i>physics</i>"),
        bookmark("Crabs", "", "rust, rustaceans"),
        bookmark("Tides", "5", "physics"),
    ])
});

/// Each tag and how many bookmarks have it, by name.
fn counted() -> BTreeMap<String, usize> {
    let bookmarks = BOOKMARKS.lock().unwrap_or_else(PoisonError::into_inner);
    let mut counted = BTreeMap::new();
    for tag in bookmarks.iter().flat_map(|bookmark| bookmark["tags"].split(", ")) {
        if !tag.is_empty() {
            *counted.entry(tag.to_owned()).or_default() += 1;
        }
    }

    counted
}

/// `GET {admin}/bookmarks/names`: the tags that hold what was typed, or all of them.
pub async fn names(request: Request) -> laravel::Result<Json<Vec<(String, usize)>>> {
    authorize(&request, ACCESS_ADMIN).await?;
    let typed = searched(&request, "tags").unwrap_or_default().to_lowercase();

    Ok(Json(
        counted()
            .into_iter()
            .filter(|(name, _)| name.to_lowercase().contains(&typed))
            .take(20)
            .collect(),
    ))
}

pub struct Bookmarks;

impl Resource for Bookmarks {
    fn slug(&self) -> &str {
        "bookmarks"
    }

    fn label(&self) -> &str {
        "Bookmarks"
    }

    fn noun(&self) -> (&str, &str) {
        ("bookmark", "bookmarks")
    }

    fn capability(&self, _: Action<'_>) -> &str {
        "list_accounts"
    }

    fn columns(&self) -> Vec<Column> {
        vec![
            Column::new("title", "Title"),
            Column::new("topics", "Topics"),
            Column::new("tags", "Tags"),
        ]
    }

    async fn fields(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
        Ok(vec![
            Field::text("title", "Title").required().title(),
            Field::text("address", "Address").side("Publish"),
            Field::checklist("topics", "Topics", TOPICS).side("Topics"),
            Field::tags("tags", "Tags", "bookmarks/names", MOST)
                .max(20)
                .side("Tags"),
            Field::checklist("genres", "Genres", genres::choices())
                .side("Genres")
                .adds("genres", "name", Some("under"))
                .levels(genres::LEVELS),
        ])
    }

    fn creatable(&self) -> bool {
        true
    }

    fn editable(&self) -> bool {
        true
    }

    async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
        let bookmarks = BOOKMARKS.lock().unwrap_or_else(PoisonError::into_inner);
        let named = |topics: &str| {
            let named: Vec<&str> = TOPICS
                .iter()
                .filter(|(id, ..)| topics.split(',').any(|topic| topic == *id))
                .map(|(_, name, _)| *name)
                .collect();
            named.join(", ")
        };
        let rows: Vec<Row> = bookmarks
            .iter()
            .enumerate()
            .map(|(index, bookmark)| {
                Row::new(index)
                    .cell("title", &bookmark["title"])
                    .cell("topics", named(&bookmark["topics"]))
                    .cell("tags", &bookmark["tags"])
            })
            .collect();

        Ok(Listing {
            total: rows.len() as u64,
            rows,
        })
    }

    async fn find(&self, _: &Request, id: &str) -> laravel::Result<Option<Values>> {
        let bookmarks = BOOKMARKS.lock().unwrap_or_else(PoisonError::into_inner);

        Ok(place(id).and_then(|index| bookmarks.get(index)).cloned())
    }

    /// What other packages keep for a bookmark is kept with it.
    fn extendable(&self) -> bool {
        true
    }

    async fn create(&self, request: &Request, values: &Values) -> laravel::Result<Result<String, Invalid>> {
        let index = {
            let mut bookmarks = BOOKMARKS.lock().unwrap_or_else(PoisonError::into_inner);
            bookmarks.push(values.clone());

            bookmarks.len() - 1
        };
        // The box of this example refuses nothing. In a database this stands in the transaction that adds the bookmark.
        Boxes::of(request).save(index).await?;

        Ok(Ok(index.to_string()))
    }

    async fn update(
        &self,
        request: &Request,
        id: &str,
        values: &Values,
    ) -> laravel::Result<Option<Result<(), Invalid>>> {
        Boxes::of(request).save(id).await?;
        let mut bookmarks = BOOKMARKS.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(bookmark) = place(id).and_then(|index| bookmarks.get_mut(index)) else {
            return Ok(None);
        };
        *bookmark = values.clone();

        Ok(Some(Ok(())))
    }
}
