//! When the notes remind somebody of themselves: the example of a settings screen. Kept in
//! memory. A real one keeps its values in a table, or in a settings package of the application's.

use std::sync::{LazyLock, Mutex, PoisonError};

use laravel::prelude::Request;
use otwdesign_admin::{Asks, Field, Group, Invalid, Person, SettingsScreen, Values, When, role_choices};

static REMINDERS: LazyLock<Mutex<Values>> = LazyLock::new(Mutex::default);

/// The capability to see and change them, which the application registers with the admin.
pub const MANAGE: &str = "manage_reminders";

pub struct Reminders;

impl SettingsScreen for Reminders {
    fn slug(&self) -> &str {
        "reminders"
    }

    fn label(&self) -> &str {
        "Reminders"
    }

    fn capability(&self) -> &str {
        MANAGE
    }

    /// The form has a box for the person's own password, and each save takes it.
    fn asks(&self) -> Asks {
        Asks::EachTime
    }

    async fn groups(&self, request: &Request) -> laravel::Result<Vec<Group>> {
        let on = || When::is("reminds", "1");

        Ok(vec![
            Group::new("When")
                .field(Field::checkbox("reminds", "Remind about old drafts"))
                .field_when(
                    Field::select(
                        "every",
                        "How often",
                        [
                            ("day", "Every day"),
                            ("week", "Every week"),
                            ("other", "Every few days"),
                        ],
                    )
                    .required()
                    .initial("week"),
                    on(),
                )
                .field_when(
                    Field::text("days", "How many days").required().max(3).initial("3"),
                    on().and(When::is("every", "other")),
                ),
            Group::new("Who")
                .text("Everyone with one of these roles gets a reminder.")
                .field(Field::checklist("roles", "Roles", role_choices(request).await?)),
        ])
    }

    async fn load(&self) -> laravel::Result<Values> {
        Ok(REMINDERS.lock().unwrap_or_else(PoisonError::into_inner).clone())
    }

    async fn save(&self, values: Values, _by: &Person) -> laravel::Result<Result<(), Invalid>> {
        let days = values.get("days").and_then(|days| days.parse::<u16>().ok());
        if !days.is_some_and(|days| (1..=365).contains(&days)) {
            return Ok(Err(Invalid::field("days", "A whole number of days, from 1 to 365.")));
        }
        *REMINDERS.lock().unwrap_or_else(PoisonError::into_inner) = values;

        Ok(Ok(()))
    }
}
