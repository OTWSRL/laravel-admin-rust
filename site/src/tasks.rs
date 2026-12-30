//! Tasks: a form whose two choices both have to be made, a kind among three and an owner found
//! by searching, and with a number that may be left out. Kept in memory. The browser tests go by
//! it for what a choice shows before one is made, and for what is typed for a number.

use std::sync::{LazyLock, Mutex};

use laravel::prelude::Request;
use otwdesign_admin::{Action, Column, Field, Invalid, ListQuery, Listing, Resource, Row, Values, say_saved, searched};

use crate::notes::{owners, people, place};

/// The tasks. The first is from before "A fax" stopped being a kind, and before a task took no
/// more than a day: its form shows what it holds, and keeps it until someone changes it.
static TASKS: LazyLock<Mutex<Vec<Values>>> = LazyLock::new(|| {
    Mutex::new(vec![Values::from(
        [
            ("title", "An old task"),
            ("kind", "fax"),
            ("owner", "1"),
            ("minutes", "9000"),
        ]
        .map(|(key, value)| (key.to_owned(), value.to_owned())),
    )])
});

const KINDS: [(&str, &str); 3] = [("call", "A call"), ("visit", "A visit"), ("letter", "A letter")];

pub struct Tasks;

fn tasks() -> std::sync::MutexGuard<'static, Vec<Values>> {
    TASKS.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The name of whoever a task is given to.
fn owner(values: &Values) -> String {
    people()
        .find(|(number, _)| values.get("owner") == Some(number))
        .map(|(_, name)| name)
        .unwrap_or_default()
}

impl Resource for Tasks {
    fn slug(&self) -> &str {
        "tasks"
    }

    fn label(&self) -> &str {
        "Tasks"
    }

    fn noun(&self) -> (&str, &str) {
        ("task", "tasks")
    }

    fn capability(&self, _: Action<'_>) -> &str {
        "list_accounts"
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("title", "Title")]
    }

    async fn fields(&self, request: &Request, id: Option<&str>) -> laravel::Result<Vec<Field>> {
        let current = id
            .and_then(place)
            .and_then(|index| tasks().get(index).and_then(|task| task.get("owner").cloned()));
        let owners = owners(searched(request, "owner").as_deref(), current.as_deref());

        Ok(vec![
            Field::text("title", "Title").required(),
            // Neither starts on a choice: each has to be made.
            Field::select("kind", "Kind", KINDS).required(),
            Field::lookup("owner", "Owner", owners).required(),
            Field::number("minutes", "How many minutes it takes").between(1, 1440),
        ])
    }

    fn creatable(&self) -> bool {
        true
    }

    fn editable(&self) -> bool {
        true
    }

    /// Whoever adds a task plans it: they go on in its form.
    fn opens_added(&self) -> bool {
        true
    }

    async fn list(&self, _: &Request, query: &ListQuery) -> laravel::Result<Listing> {
        let tasks = tasks();
        let rows = tasks
            .iter()
            .enumerate()
            .rev()
            .skip(usize::try_from(query.offset()).unwrap_or(usize::MAX))
            .take(usize::try_from(query.per_page).unwrap_or(usize::MAX))
            .map(|(index, task)| Row::new(index).cell("title", &task["title"]))
            .collect();

        Ok(Listing {
            rows,
            total: tasks.len() as u64,
        })
    }

    async fn find(&self, _: &Request, id: &str) -> laravel::Result<Option<Values>> {
        Ok(place(id).and_then(|index| tasks().get(index).cloned()))
    }

    async fn allows_choice(&self, _: &Request, _: Option<&str>, key: &str, value: &str) -> laravel::Result<bool> {
        Ok(key == "owner" && people().any(|(number, _)| number == value))
    }

    async fn create(&self, request: &Request, values: &Values) -> laravel::Result<Result<String, Invalid>> {
        say_saved(request, format!("Task added, and given to {}.", owner(values)));
        let mut tasks = tasks();
        tasks.push(values.clone());

        Ok(Ok((tasks.len() - 1).to_string()))
    }

    async fn update(
        &self,
        request: &Request,
        id: &str,
        values: &Values,
    ) -> laravel::Result<Option<Result<(), Invalid>>> {
        let mut tasks = tasks();
        let Some(task) = place(id).and_then(|index| tasks.get_mut(index)) else {
            return Ok(None);
        };
        // Read where the task is held: of two people who hand it on, each is told of their own.
        if task.get("owner") != values.get("owner") {
            say_saved(request, format!("Task handed to {}.", owner(values)));
        }
        *task = values.clone();

        Ok(Some(Ok(())))
    }
}
