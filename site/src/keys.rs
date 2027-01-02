//! Who has the key: a box and a column that one package adds to the screens of two others, the door signs and the
//! shelves, which know nothing of keys ([`Extension`]).
//!
//! It is kept in memory, as they are. A package keeps what it adds in a table of its own, and writes it in the
//! transaction that writes the record.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use laravel::prelude::Request;
use otwdesign_admin::{Cells, Column, Extension, Field, Invalid, Person, Values, When};

/// By the resource and the record.
static KEYS: Mutex<BTreeMap<(&str, String), Values>> = Mutex::new(BTreeMap::new());

fn keys() -> MutexGuard<'static, BTreeMap<(&'static str, String), Values>> {
    KEYS.lock().unwrap_or_else(PoisonError::into_inner)
}

const KINDS: [(&str, &str); 3] = [("none", "Doesn't lock"), ("key", "A key"), ("card", "A card")];

/// The keys to the records of one resource.
pub struct Keys(pub &'static str);

impl Extension for Keys {
    fn id(&self) -> &str {
        "keys"
    }

    fn title(&self) -> Option<&str> {
        Some("Lock and key")
    }

    async fn fields(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
        Ok(vec![
            Field::select("opens", "Opens with", KINDS).required().initial("none"),
            Field::text("card", "Number of the card")
                .required()
                .max(8)
                .when(When::is("opens", "card")),
            Field::color("tag", "Its tag").when(When::is("opens", "key")),
            Field::text("holder", "Who has it")
                .max(40)
                .help("Left empty, it hangs at the desk.")
                .when(When::is("opens", "key").or(When::is("opens", "card"))),
        ])
    }

    async fn load(&self, id: &str) -> laravel::Result<Values> {
        Ok(keys().get(&(self.0, id.to_owned())).cloned().unwrap_or_default())
    }

    async fn save(&self, id: &str, values: &Values, _: &Person) -> laravel::Result<Result<(), Invalid>> {
        let mut keys = keys();
        let place = (self.0, id.to_owned());
        if let Some(card) = values.get("card")
            && keys
                .iter()
                .any(|(other, kept)| *other != place && kept.get("card") == Some(card))
        {
            return Ok(Err(Invalid::field("card", "That card opens another door.")));
        }
        keys.insert(place, values.clone());

        Ok(Ok(()))
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("holder", "Key")]
    }

    async fn cells(&self, _: &Request, ids: &[String]) -> laravel::Result<Cells> {
        let keys = keys();
        let says = |id: &String| {
            let kept = keys.get(&(self.0, id.clone()))?;
            let holder = match kept.get("holder")?.as_str() {
                "" => "At the desk",
                holder => holder,
            };

            Some((id.clone(), Values::from([("holder".to_owned(), holder.to_owned())])))
        };

        Ok(ids.iter().filter_map(says).collect())
    }

    async fn gone(&self, ids: &[String]) -> laravel::Result<()> {
        keys().retain(|(resource, id), _| *resource != self.0 || !ids.contains(id));

        Ok(())
    }
}
