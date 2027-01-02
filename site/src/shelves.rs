//! Shelves: records of a few short fields, whose form stands beside their list, and an action of that list with a page of
//! its own: "Move" asks where to. Kept in memory.

use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};

use laravel::prelude::*;
use otwdesign_admin::{
    Action, AdminPage, Answer, Asks, Boxes, BulkAction, Button, Card, CardItem, Column, Field, Invalid, ListQuery,
    Listing, Notice, Press, Resource, Row, Values,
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
            Column::new("name", "Name").sortable().opens_sorted(),
            Column::new("room", "Room"),
            Column::new("note", "Note"),
        ]
    }

    fn searchable(&self) -> bool {
        true
    }

    fn bulk_actions(&self) -> Vec<BulkAction> {
        vec![
            BulkAction::new("move", "Move").on_row(),
            BulkAction::new("delete", "Delete").on_row(),
        ]
    }

    /// Where to is more than a question can ask.
    fn page_of(&self, action: &str) -> Option<&str> {
        (action == "move").then_some("move-shelves")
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
            Field::color("paint", "Paint").help("Leave it empty for bare wood."),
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

    async fn bulk(&self, _: &Request, action: &str, ids: &[String]) -> laravel::Result<Notice> {
        // Only a list that was opened before "Move" had its page sends it here, or a script.
        if action != "delete" {
            return Ok(Notice::error(
                "Nothing was moved. Load the list afresh, and choose the room on the page that Move opens.",
            ));
        }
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

/// What the list puts behind the address: `?ids=3,7`. Anybody can type one.
#[laravel::query]
struct Ticked {
    ids: Option<String>,
}

/// The places of the ticked shelves.
async fn ticked(request: &Request) -> laravel::Result<Vec<usize>> {
    let ids = request.query::<Ticked>().await?.ids.unwrap_or_default();

    Ok(ids.split(',').filter_map(place).collect())
}

/// The page that "Move" opens, with the ticked shelves on it and the rooms to choose from.
pub struct Moving;

impl AdminPage for Moving {
    fn slug(&self) -> &str {
        "move-shelves"
    }

    fn label(&self) -> &str {
        "Move Shelves"
    }

    fn capability(&self) -> &str {
        "list_accounts"
    }

    async fn show(&self, request: &Request) -> laravel::Result<Card> {
        let ticked = ticked(request).await?;
        let shelves = shelves();
        let chosen: Vec<&Values> = ticked
            .iter()
            .filter_map(|&index| shelves.get(index)?.as_ref())
            .collect();
        let to_the_list = CardItem::new("Shelves").icon("archive").to("shelves");
        if chosen.is_empty() {
            return Ok(Card::new()
                .text("Tick the shelves to move in their list, and choose Move there.")
                .items([to_the_list]));
        }
        let mut card = Card::new();
        for shelf in chosen {
            let room = ROOMS.iter().find(|(room, _)| *room == shelf["room"]);
            card = card.row(&shelf["name"], room.map_or("In no room", |(_, label)| label), None);
        }

        Ok(card
            .field(Field::select("room", "Move to", ROOMS))
            .buttons([Button::new("move", "Move").primary()])
            .items([to_the_list]))
    }

    fn asks(&self, _: &str) -> Asks {
        Asks::Never
    }

    async fn press(&self, request: &Request, press: &Press) -> laravel::Result<Answer> {
        if press.action() != "move" {
            laravel::abort!(404);
        }
        let Some((room, label)) = ROOMS.iter().find(|(room, _)| *room == press.value("room")) else {
            return Ok(Answer::refused(Invalid::field("room", "Choose a room.")));
        };
        let ticked = ticked(request).await?;
        let mut shelves = shelves();
        let mut moved = 0;
        for index in ticked {
            if let Some(Some(shelf)) = shelves.get_mut(index) {
                shelf.insert("room".to_owned(), (*room).to_owned());
                moved += 1;
            }
        }

        Ok(Answer::done(format!(
            "{moved} {} moved to {}.",
            if moved == 1 { "shelf was" } else { "shelves were" },
            label.to_lowercase()
        )))
    }
}
