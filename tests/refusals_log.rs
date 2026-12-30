//! What an error that refuses says of itself is for the log, on the line that names who tried. The person is told that they may
//! not, or what a resource says to them in words of its own.
//!
//! One test, so that nothing else in this binary writes to the log it reads.

mod common;

use common::*;
use laravel::prelude::Request;
use laravel::testing::prelude::*;
use otwdesign_admin::{
    Action, BulkAction, Column, Field, Invalid, ListQuery, Listing, Notice, RegistersAdmin, Resource, Values,
};

/// Letters that nobody may change: each is refused in a way of its own.
struct Letters;

fn refuses(id: &str) -> laravel::Error {
    match id {
        "noted" => {
            laravel::abort_with(403, "This letter is the archive's. Ask Ada.").context("letter 7 of box 12 is locked")
        }
        "from-below" => laravel::Error::new(403, std::io::Error::other("box 12 of the store is locked by process 7")),
        "from-below-noted" => laravel::abort(403).context("box 12 answered with a refusal"),
        _ => laravel::abort(403),
    }
}

impl Resource for Letters {
    fn slug(&self) -> &str {
        "letters"
    }

    fn label(&self) -> &str {
        "Letters"
    }

    fn noun(&self) -> (&str, &str) {
        ("letter", "letters")
    }

    fn capability(&self, _: Action<'_>) -> &str {
        "access_admin"
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("name", "Name")]
    }

    async fn fields(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
        Ok(vec![Field::text("name", "Name")])
    }

    fn editable(&self) -> bool {
        true
    }

    fn bulk_actions(&self) -> Vec<BulkAction> {
        vec![BulkAction::new("send", "Send")]
    }

    async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
        Ok(Listing::default())
    }

    async fn find(&self, _: &Request, id: &str) -> laravel::Result<Option<Values>> {
        Err(refuses(id))
    }

    async fn update(&self, _: &Request, id: &str, _: &Values) -> laravel::Result<Option<Result<(), Invalid>>> {
        Err(refuses(id))
    }

    async fn bulk(&self, _: &Request, _: &str, ids: &[String]) -> laravel::Result<Notice> {
        Err(refuses(&ids[0]))
    }
}

#[laravel::test]
async fn an_error_that_refuses_is_told_to_the_log_and_not_to_the_person() -> laravel::Result<()> {
    const MAY_NOT: &str = "Sorry, you are not allowed to do this with this";
    keep_the_log();
    let app = bare()
        .with_services(|app| {
            app.admin().resource(Letters);
        })
        .create();
    app.scope(async || {
        let version = admin_version(&app).await;
        for (who, id, asked, because) in [
            (
                "Ada",
                "noted",
                "This letter is the archive's. Ask Ada.",
                "letter 7 of box 12 is locked: This letter is the archive's. Ask Ada.",
            ),
            (
                "Bea",
                "from-below",
                MAY_NOT,
                "box 12 of the store is locked by process 7",
            ),
            (
                "Cem",
                "from-below-noted",
                MAY_NOT,
                "box 12 answered with a refusal: Forbidden",
            ),
            // There is nothing to say beyond the line itself.
            ("Dan", "plain", MAY_NOT, ""),
        ] {
            // A person of its own: ten lines a minute are written for one.
            account(who, true).await?;
            let session = enter(&app, who).await;
            for by_a_page in [true, false] {
                let bulk = app
                    .post("/admin/letters/bulk")
                    .form([("action", "send"), ("ids[]", id)]);
                let save = app
                    .put(format!("/admin/letters/{id}/edit"))
                    .form([("values[name]", "Mine")]);
                for (sent, says) in [(bulk, asked), (save, "This letter isn't yours to change any more")] {
                    logged("");
                    let sent = sent.with_cookies_from(&session);
                    let sent = if by_a_page {
                        sent.header("x-inertia", "true").header("x-inertia-version", &version)
                    } else {
                        sent.header("accept", "application/json")
                    };
                    let refused = sent.await;
                    refused.assert_forbidden();
                    let told = refused.text();
                    assert!(told.contains(says) && !told.contains("box 12"), "{id}: {told}");
                    let lines = logged("a change was refused");
                    assert_eq!(lines.len(), 1, "{lines:?}");
                    let reason = lines[0]
                        .split_once("because=")
                        .map_or("", |(_, reason)| reason.trim_end());
                    let expected = if because.is_empty() {
                        String::new()
                    } else {
                        format!("{because:?}")
                    };
                    assert_eq!(reason, expected, "{}", lines[0]);
                }
            }
        }

        Ok(())
    })
    .await
}
