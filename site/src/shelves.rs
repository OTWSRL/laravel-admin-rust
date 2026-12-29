//! Shelves: records of a few short fields, whose form stands beside their list. Kept in memory.

use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};

use laravel::prelude::Request;
use otwdesign_admin::{
    Action, Boxes, BulkAction, Column, Field, Invalid, ListQuery, Listing, Notice, Resource, Row, Values,
};

/// The shelves, each with its place in the list as its id. A deleted one leaves its place empty.
static SHELVES: LazyLock<Mutex<Vec<Option<Values>>>> = LazyLock::new(Mutex::default);

const ROOMS: [(&str, &str); 2] = [("hall", "The hall"), ("attic", "The attic")];

pub struct Shelves;

fn shelves() -> MutexGuard<'static, Vec<Option<Values>>> {
    SHELVES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The place `id` names, when it is a number.
fn place(id: &str) -> Option<usize> {
    id.parse().ok()
}

impl Resource for Shelves {
    fn slug(&self) -> &str {
        "shelves"
    }

    fn label(&self) -> &str {
        "Shelves"
    }

    fn noun(&self) -> (&str, &str) {
        ("shelf", "shelves")
    }

    fn capability(&self, _: Action<'_>) -> &str {
        "list_accounts"
    }

    fn columns(&self) -> Vec<Column> {
        vec![
            Column::new("name", "Name").sortable(),
            Column::new("room", "Room"),
            Column::new("note", "Note"),
        ]
    }

    fn searchable(&self) -> bool {
        true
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
        Ok(vec![
            Field::text("name", "Name")
                .required()
                .max(40)
                .help("What is written on it."),
            Field::select("room", "Room", ROOMS),
            Field::textarea("note", "Note").max(200),
        ])
    }

    async fn list(&self, _: &Request, query: &ListQuery) -> laravel::Result<Listing> {
        let shelves = shelves();
        let mut rows: Vec<(usize, &Values)> = shelves
            .iter()
            .enumerate()
            .filter_map(|(index, shelf)| Some((index, shelf.as_ref()?)))
            .filter(|(_, shelf)| {
                query
                    .search
                    .as_ref()
                    .is_none_or(|search| shelf["name"].contains(search))
            })
            .collect();
        rows.sort_by(|(_, one), (_, other)| one["name"].cmp(&other["name"]));
        if query.sort.as_ref().is_some_and(|sort| sort.descending) {
            rows.reverse();
        }
        let total = rows.len() as u64;
        let rows = rows
            .into_iter()
            .skip(usize::try_from(query.offset()).unwrap_or(usize::MAX))
            .take(usize::try_from(query.per_page).unwrap_or(usize::MAX))
            .map(|(index, shelf)| {
                let room = ROOMS.iter().find(|(room, _)| *room == shelf["room"]);
                Row::new(index)
                    .cell("name", &shelf["name"])
                    .cell("room", room.map_or("", |(_, label)| label))
                    .cell("note", &shelf["note"])
            })
            .collect();

        Ok(Listing { rows, total })
    }

    async fn find(&self, _: &Request, id: &str) -> laravel::Result<Option<Values>> {
        Ok(place(id).and_then(|index| shelves().get(index).cloned().flatten()))
    }

    async fn create(&self, request: &Request, values: &Values) -> laravel::Result<Result<String, Invalid>> {
        let index = {
            let mut shelves = shelves();
            if shelves.iter().flatten().any(|shelf| shelf["name"] == values["name"]) {
                return Ok(Err(Invalid::field("name", "There is a shelf with that name already.")));
            }
            shelves.push(Some(values.clone()));

            shelves.len() - 1
        };
        // In memory there is no transaction to take the shelf back.
        if let Err(error) = Boxes::of(request).save(index).await {
            shelves()[index] = None;
            return Err(error);
        }

        Ok(Ok(index.to_string()))
    }

    /// What other packages keep for a shelf is kept with it.
    fn extendable(&self) -> bool {
        true
    }

    async fn update(
        &self,
        request: &Request,
        id: &str,
        values: &Values,
    ) -> laravel::Result<Option<Result<(), Invalid>>> {
        // First, since nothing after it can fail: in memory there is no transaction to take it back.
        Boxes::of(request).save(id).await?;
        let mut shelves = shelves();
        let Some(Some(shelf)) = place(id).and_then(|index| shelves.get_mut(index)) else {
            return Ok(None);
        };
        *shelf = values.clone();

        Ok(Some(Ok(())))
    }

    async fn bulk(&self, _: &Request, _: &str, ids: &[String]) -> laravel::Result<Notice> {
        Boxes::gone("shelves", ids).await?;
        let mut shelves = shelves();
        for index in ids.iter().filter_map(|id| place(id)) {
            if let Some(shelf) = shelves.get_mut(index) {
                *shelf = None;
            }
        }

        Ok(Notice::success("The shelves were deleted."))
    }
}
