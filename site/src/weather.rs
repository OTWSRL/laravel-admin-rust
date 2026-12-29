//! The weather, told by a service that may be late or gone: the example of a box on the Dashboard that has nothing to do
//! with what the admin keeps. Its buttons say how the service behaves the next time it is asked.

use std::sync::{Mutex, PoisonError};

use laravel::prelude::Request;
use laravel::task;
use laravel::time::ToSpan;
use otwdesign_admin::capability::ACCESS_ADMIN;
use otwdesign_admin::{Answer, Asks, Button, Card, CardItem, DashboardBox, Press};

#[derive(Clone, Copy)]
enum Next {
    Answers,
    IsLate,
    IsGone,
}

static NEXT: Mutex<Next> = Mutex::new(Next::Answers);

pub struct Weather;

impl DashboardBox for Weather {
    fn id(&self) -> &str {
        "weather"
    }

    fn title(&self) -> &str {
        "Weather"
    }

    fn capability(&self) -> &str {
        ACCESS_ADMIN
    }

    async fn show(&self, _: &Request) -> laravel::Result<Option<Card>> {
        let next = std::mem::replace(&mut *NEXT.lock().unwrap_or_else(PoisonError::into_inner), Next::Answers);
        match next {
            Next::Answers => {}
            Next::IsLate => task::sleep(3.seconds()).await,
            Next::IsGone => return Err(laravel::Error::msg("the weather service doesn't answer")),
        }

        Ok(Some(
            Card::new()
                .text("Sunny, 21 °C.")
                // The site's own page, and one to be warned of.
                .items([CardItem::new("Storm on Sunday").warns().to("/")])
                .buttons([
                    Button::new("late", "Late next time"),
                    Button::new("gone", "Gone next time"),
                ]),
        ))
    }

    fn asks(&self, _: &str) -> Asks {
        Asks::Never
    }

    async fn press(&self, _: &Request, press: &Press) -> laravel::Result<Answer> {
        let (next, said) = match press.action() {
            "late" => (Next::IsLate, "The next report will be late."),
            "gone" => (Next::IsGone, "There will be no next report."),
            _ => laravel::abort!(404),
        };
        *NEXT.lock().unwrap_or_else(PoisonError::into_inner) = next;

        Ok(Answer::show(Card::new().text(said)))
    }
}
