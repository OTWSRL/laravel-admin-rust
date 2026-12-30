//! Where a note's facts come from, and when it reminds somebody of itself: two boxes that packages of their own add to
//! the form of a note ([`Extension`]), one below the text and one at the side. Kept in memory, as the notes are.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use laravel::prelude::Request;
use otwdesign_admin::{Cells, Column, Extension, Field, Invalid, Person, Values};

/// What the boxes hold, by the box and the note.
static HELD: Mutex<BTreeMap<(&str, String), Values>> = Mutex::new(BTreeMap::new());

fn held() -> MutexGuard<'static, BTreeMap<(&'static str, String), Values>> {
    HELD.lock().unwrap_or_else(PoisonError::into_inner)
}

pub struct Sources;

impl Extension for Sources {
    fn id(&self) -> &str {
        "sources"
    }

    fn title(&self) -> Option<&str> {
        Some("Sources")
    }

    async fn fields(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
        Ok(vec![
            Field::textarea("links", "Links").max(1_000).help("One to a line."),
            Field::checklist(
                "seen",
                "Checked by",
                [("ada", "Ada", 0), ("grace", "Grace", 0), ("linus", "Linus", 0)],
            ),
            Field::number("pages", "Pages read").between(1, 9_999),
        ])
    }

    async fn load(&self, id: &str) -> laravel::Result<Values> {
        Ok(held().get(&("sources", id.to_owned())).cloned().unwrap_or_default())
    }

    async fn save(&self, id: &str, values: &Values, _: &Person) -> laravel::Result<Result<(), Invalid>> {
        held().insert(("sources", id.to_owned()), values.clone());

        Ok(Ok(()))
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("links", "Sources").numeric()]
    }

    async fn cells(&self, _: &Request, ids: &[String]) -> laravel::Result<Cells> {
        let held = held();
        let links = |id: &String| {
            let links = held
                .get(&("sources", id.clone()))
                .map_or(0, |values| values["links"].lines().count());

            (id.clone(), Values::from([("links".to_owned(), links.to_string())]))
        };

        Ok(ids.iter().map(links).collect())
    }
}

pub struct Reminder;

impl Extension for Reminder {
    fn id(&self) -> &str {
        "reminder"
    }

    fn title(&self) -> Option<&str> {
        Some("Reminder")
    }

    fn at_side(&self) -> bool {
        true
    }

    /// Whoever may change when notes remind at all.
    fn capability(&self) -> Option<&str> {
        Some(crate::reminders::MANAGE)
    }

    async fn fields(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
        Ok(vec![Field::date_time("on", "Remind me on")])
    }

    async fn load(&self, id: &str) -> laravel::Result<Values> {
        Ok(held().get(&("reminder", id.to_owned())).cloned().unwrap_or_default())
    }

    async fn save(&self, id: &str, values: &Values, _: &Person) -> laravel::Result<Result<(), Invalid>> {
        held().insert(("reminder", id.to_owned()), values.clone());

        Ok(Ok(()))
    }
}
