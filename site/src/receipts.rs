//! What a key cost: a box with a file of the library, which one package adds to the door signs and to the shelves
//! ([`Extension`]). Any file will do, a scan as well as a paper.
//!
//! It knows nothing of signs, of shelves or of the library. What it keeps is the file's id, in memory.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use laravel::prelude::Request;
use otwdesign_admin::{Extension, Field, Invalid, Person, Values};

/// By the resource and the record.
static RECEIPTS: Mutex<BTreeMap<(&str, String), Values>> = Mutex::new(BTreeMap::new());

fn receipts() -> MutexGuard<'static, BTreeMap<(&'static str, String), Values>> {
    RECEIPTS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The receipts for the records of one resource.
pub struct Receipts(pub &'static str);

impl Extension for Receipts {
    fn id(&self) -> &str {
        "receipts"
    }

    fn title(&self) -> Option<&str> {
        Some("What it cost")
    }

    async fn fields(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
        Ok(vec![
            Field::number("paid", "Paid").help("Without the cents."),
            Field::attachment("receipt", "Receipt"),
        ])
    }

    async fn load(&self, id: &str) -> laravel::Result<Values> {
        Ok(receipts().get(&(self.0, id.to_owned())).cloned().unwrap_or_default())
    }

    async fn save(&self, id: &str, values: &Values, _: &Person) -> laravel::Result<Result<(), Invalid>> {
        receipts().insert((self.0, id.to_owned()), values.clone());

        Ok(Ok(()))
    }

    async fn gone(&self, ids: &[String]) -> laravel::Result<()> {
        receipts().retain(|(resource, id), _| *resource != self.0 || !ids.contains(id));

        Ok(())
    }
}
