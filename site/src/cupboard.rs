//! What is left in the stationery cupboard: the example of a page of a package's own that a card
//! draws ([`AdminPage`]). It is kept in memory.
//!
//! `/admin/cupboard?only=pens` shows one thing, and goes on showing it when a button is pressed.

use std::collections::BTreeMap;
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};

use laravel::prelude::*;
use otwdesign_admin::{Access, AdminPage, Answer, Asks, Button, Card, Field, Invalid, Notice, Press};

use crate::models::Account;

/// The capability to see what is left, and to take something.
pub const SEE: &str = "see_cupboard";
/// The capability to fill it again.
pub const FILL: &str = "fill_cupboard";

static LEFT: LazyLock<Mutex<BTreeMap<&'static str, u32>>> =
    LazyLock::new(|| Mutex::new(BTreeMap::from([("envelopes", 3), ("pens", 2)])));

fn left() -> MutexGuard<'static, BTreeMap<&'static str, u32>> {
    LEFT.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the address asks for: `?only=pens`.
#[laravel::query]
struct Asked {
    only: Option<String>,
}

pub struct Cupboard;

impl AdminPage for Cupboard {
    fn slug(&self) -> &str {
        "cupboard"
    }

    fn label(&self) -> &str {
        "Cupboard"
    }

    fn title(&self) -> &str {
        "What is left in the cupboard"
    }

    fn capability(&self) -> &str {
        SEE
    }

    async fn show(&self, request: &Request) -> laravel::Result<Card> {
        let only = request.query::<Asked>().await?.only;
        let mut card = Card::new();
        for (&what, &many) in left().iter() {
            if only.as_deref().is_some_and(|only| only != what) {
                continue;
            }
            let take = Button::new("take", "Take one").with("what", what);
            card = card.row(what, many.to_string(), (many > 0).then_some(take));
        }
        let Some(access) = Access::of(request) else {
            laravel::abort!(403);
        };
        if !access.can(FILL).await? {
            return Ok(card);
        }

        Ok(card
            .field(Field::text("many", "How many of each").initial("5").max(2))
            .buttons([Button::new("fill", "Fill it up").primary()]))
    }

    /// Whoever takes a pen isn't asked for a password.
    fn asks(&self, action: &str) -> Asks {
        match action {
            "take" => Asks::Never,
            _ => Asks::Lately,
        }
    }

    async fn press(&self, request: &Request, press: &Press) -> laravel::Result<Answer> {
        match press.action() {
            "take" => {
                let mut left = left();
                let Some(many) = left.get_mut(press.value("what")) else {
                    laravel::abort!(404);
                };
                let Some(fewer) = many.checked_sub(1) else {
                    return Ok(Answer::done("").say(Notice::error("Somebody took the last one before you.")));
                };
                *many = fewer;

                Ok(Answer::done("Taken."))
            }
            "fill" => {
                let Ok(many @ 1..=99) = press.value("many").parse::<u32>() else {
                    return Ok(Answer::refused(Invalid::field("many", "A number from 1 to 99.")));
                };
                // Asked again right before it is done.
                let Some(access) = Access::of(request) else {
                    laravel::abort!(403);
                };
                if !access.now::<Account>().await?.can(FILL).await? {
                    laravel::abort!(403);
                }
                left().values_mut().for_each(|left| *left = many);

                Ok(Answer::done("The cupboard is full."))
            }
            _ => laravel::abort!(404),
        }
    }
}
