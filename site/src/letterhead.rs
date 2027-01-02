//! What stands on the house's letters: the example of a settings screen with files of the library and a colour.
//! Kept in memory.
//!
//! An editor sets it as well, and may not see the library. They have the words, and both files stay
//! as they are when they save.

use std::sync::{LazyLock, Mutex, PoisonError};

use laravel::prelude::Request;
use otwdesign_admin::{Asks, Field, Group, Invalid, Person, SettingsScreen, Values, When};

static LETTERHEAD: LazyLock<Mutex<Values>> = LazyLock::new(Mutex::default);

/// The capability to see and change it, which the application registers with the admin.
pub const MANAGE: &str = "manage_letterhead";

pub struct Letterhead;

impl SettingsScreen for Letterhead {
    fn slug(&self) -> &str {
        "letterhead"
    }

    fn label(&self) -> &str {
        "Letterhead"
    }

    fn capability(&self) -> &str {
        MANAGE
    }

    /// Nobody gains anything by changing it.
    fn asks(&self) -> Asks {
        Asks::Never
    }

    async fn groups(&self, _: &Request) -> laravel::Result<Vec<Group>> {
        Ok(vec![
            Group::new("On every letter")
                .field(Field::text("name", "Name").required().initial("The example house"))
                .field(
                    Field::attachment("logo", "Logo")
                        .pictures()
                        .buttons("Set logo", "Replace logo", "Remove logo")
                        .help("It is printed 4 cm wide."),
                )
                .field(
                    Field::color("ink", "Ink")
                        .initial("#1d2327")
                        .help("What the name is printed in. Leave it empty for black."),
                ),
            Group::new("In the envelope")
                .field(Field::checkbox("encloses", "Enclose a leaflet"))
                .field_when(
                    Field::attachment("leaflet", "Leaflet").required(),
                    When::is("encloses", "1"),
                ),
        ])
    }

    async fn load(&self) -> laravel::Result<Values> {
        Ok(LETTERHEAD.lock().unwrap_or_else(PoisonError::into_inner).clone())
    }

    async fn save(&self, values: Values, _by: &Person) -> laravel::Result<Result<(), Invalid>> {
        *LETTERHEAD.lock().unwrap_or_else(PoisonError::into_inner) = values;

        Ok(Ok(()))
    }
}
