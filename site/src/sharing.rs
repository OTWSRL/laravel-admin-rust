//! The picture that is shown where a bookmark is shared: a box at the side of a form, with a picture of the library in it
//! and nothing else ([`Extension`]).

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use laravel::prelude::Request;
use otwdesign_admin::{Extension, Field, Invalid, Person, Values};

/// The ids of the pictures, by the bookmark's.
static PICTURES: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());

fn pictures() -> MutexGuard<'static, BTreeMap<String, String>> {
    PICTURES.lock().unwrap_or_else(PoisonError::into_inner)
}

pub struct Sharing;

impl Extension for Sharing {
    fn id(&self) -> &str {
        "sharing"
    }

    fn title(&self) -> Option<&str> {
        Some("Sharing")
    }

    fn at_side(&self) -> bool {
        true
    }

    async fn fields(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
        Ok(vec![
            Field::attachment("picture", "Shared picture")
                .pictures()
                .buttons("Set picture", "Replace picture", "Remove picture")
                .help("Shown where the bookmark is shared."),
        ])
    }

    async fn load(&self, id: &str) -> laravel::Result<Values> {
        let picture = pictures().get(id).cloned();

        Ok(picture
            .map(|picture| ("picture".to_owned(), picture))
            .into_iter()
            .collect())
    }

    async fn save(&self, id: &str, values: &Values, _: &Person) -> laravel::Result<Result<(), Invalid>> {
        pictures().insert(id.to_owned(), values.get("picture").cloned().unwrap_or_default());

        Ok(Ok(()))
    }

    async fn gone(&self, ids: &[String]) -> laravel::Result<()> {
        pictures().retain(|id, _| !ids.contains(id));

        Ok(())
    }
}
