//! Who answers the phone: the example of a settings screen with a choice among more people than a
//! page carries. Kept in memory.
//!
//! An editor sets it as well, and finds only the people who are in the phone book. When somebody
//! else was chosen, the screen says so to them and doesn't say who.

use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};

use laravel::prelude::Request;
use otwdesign_admin::{
    Access, Asks, Field, Group, Invalid, MAX_LOOKUP_OPTIONS, Person, SettingsScreen, Values, searched,
};

use crate::notes::people;

static PHONE: LazyLock<Mutex<Values>> = LazyLock::new(Mutex::default);

/// The capability to see and change it, which the application registers with the admin.
pub const MANAGE: &str = "manage_phone";

pub struct Phone;

fn kept() -> MutexGuard<'static, Values> {
    PHONE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Every second person is in the phone book.
fn is_in_the_book(number: &str) -> bool {
    number.parse::<u32>().is_ok_and(|number| number.is_multiple_of(2))
}

/// The people whom the person asking finds: everyone, for who may see accounts, and for anybody else those in
/// the phone book.
async fn found_by(request: &Request) -> laravel::Result<impl Iterator<Item = (String, String)>> {
    let finds_everyone = match Access::of(request) {
        Some(access) => access.can("list_accounts").await?,
        None => false,
    };

    Ok(people().filter(move |(number, _)| finds_everyone || is_in_the_book(number)))
}

/// The choices for the field `key`: the one that is stored first, so that the form can name them, then those
/// whose name has what was typed, one page of them at most.
async fn choices(request: &Request, key: &str) -> laravel::Result<Vec<(String, String)>> {
    let typed = searched(request, key).unwrap_or_default().to_lowercase();
    let current = kept().get(key).cloned();
    let (own, others): (Vec<_>, Vec<_>) = found_by(request)
        .await?
        .partition(|(number, _)| Some(number) == current.as_ref());
    let found = others
        .into_iter()
        .filter(|(_, name)| name.to_lowercase().contains(&typed));

    Ok(own.into_iter().chain(found).take(MAX_LOOKUP_OPTIONS).collect())
}

impl SettingsScreen for Phone {
    fn slug(&self) -> &str {
        "phone"
    }

    fn label(&self) -> &str {
        "Phone"
    }

    fn capability(&self) -> &str {
        MANAGE
    }

    /// Nobody gains anything by changing it.
    fn asks(&self) -> Asks {
        Asks::Never
    }

    async fn groups(&self, request: &Request) -> laravel::Result<Vec<Group>> {
        Ok(vec![
            Group::new("Who answers")
                .field(Field::lookup("first", "First", choices(request, "first").await?).required())
                .field(
                    Field::lookup("then", "Then", choices(request, "then").await?)
                        .help("Whose phone rings when nobody has answered for half a minute."),
                ),
        ])
    }

    /// The same people, by their own number.
    async fn allows_choice(&self, request: &Request, _: &str, value: &str) -> laravel::Result<bool> {
        Ok(found_by(request).await?.any(|(number, _)| number == value))
    }

    async fn load(&self) -> laravel::Result<Values> {
        Ok(kept().clone())
    }

    async fn save(&self, values: Values, _by: &Person) -> laravel::Result<Result<(), Invalid>> {
        *kept() = values;

        Ok(Ok(()))
    }
}
