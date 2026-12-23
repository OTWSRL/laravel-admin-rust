//! What a record already holds is not what someone typed: a choice, a text or a length that the
//! form's rules would refuse today stays when its form is saved untouched, and the rules are
//! asked of what changed.

mod common;

use std::sync::{Arc, Mutex};

use common::*;
use laravel::prelude::Request;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use otwdesign_admin::{Action, Column, Field, Invalid, ListQuery, Listing, RegistersAdmin, Resource, Values};
use serde_json::Value;

/// Cards, kept in memory: a title of twenty characters, a kind chosen from two, an owner found by
/// searching, and a formatted body at the default limit.
#[derive(Clone, Default)]
struct Cards {
    cards: Arc<Mutex<Vec<Values>>>,
    /// Every value `allows_choice` was asked about.
    asked: Arc<Mutex<Vec<String>>>,
}

impl Cards {
    fn holding(cards: Vec<Values>) -> Self {
        Self {
            cards: Arc::new(Mutex::new(cards)),
            asked: Arc::default(),
        }
    }

    fn card(&self, index: usize) -> Values {
        self.cards.lock().unwrap()[index].clone()
    }
}

fn card(title: &str, kind: &str, owner: &str, body: &str) -> Values {
    [("title", title), ("kind", kind), ("owner", owner), ("body", body)]
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value.to_owned()))
        .collect()
}

impl Resource for Cards {
    fn slug(&self) -> &str {
        "cards"
    }

    fn label(&self) -> &str {
        "Cards"
    }

    fn capability(&self, _: Action<'_>) -> &str {
        "access_admin"
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("title", "Title")]
    }

    async fn fields(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
        Ok(vec![
            Field::text("title", "Title").required().max(20),
            Field::select("kind", "Kind", [("call", "A call"), ("visit", "A visit")]).required(),
            Field::lookup("owner", "Owner", [("n1", "Nia"), ("n2", "Noor")]),
            Field::rich_text("body", "Body"),
        ])
    }

    /// Kept in memory, which holds what it is handed: there is no database to read back.
    fn checks_what_it_stored(&self) -> bool {
        true
    }

    fn creatable(&self) -> bool {
        true
    }

    fn editable(&self) -> bool {
        true
    }

    async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
        Ok(Listing {
            total: 0,
            rows: Vec::new(),
        })
    }

    async fn find(&self, _: &Request, id: &str) -> laravel::Result<Option<Values>> {
        Ok(id
            .parse::<usize>()
            .ok()
            .and_then(|index| self.cards.lock().unwrap().get(index).cloned()))
    }

    async fn allows_choice(&self, _: &Request, _: Option<&str>, _: &str, value: &str) -> laravel::Result<bool> {
        self.asked.lock().unwrap().push(value.to_owned());

        Ok(matches!(value, "n1" | "n2"))
    }

    async fn create(&self, _: &Request, values: &Values) -> laravel::Result<Result<String, Invalid>> {
        let mut cards = self.cards.lock().unwrap();
        cards.push(values.clone());

        Ok(Ok((cards.len() - 1).to_string()))
    }

    async fn update(&self, _: &Request, id: &str, values: &Values) -> laravel::Result<Option<Result<(), Invalid>>> {
        let Ok(index) = id.parse::<usize>() else {
            return Ok(None);
        };
        self.cards.lock().unwrap()[index] = values.clone();

        Ok(Some(Ok(())))
    }
}

fn with(cards: &Cards) -> Application {
    let registered = cards.clone();

    bare()
        .with_services(move |app| {
            app.admin().resource(registered.clone());
        })
        .create()
}

async fn save(app: &Application, session: &TestResponse, id: usize, card: &Values) -> TestResponse {
    let form: Vec<(String, String)> = card
        .iter()
        .map(|(key, value)| (format!("values[{key}]"), value.clone()))
        .collect();

    app.put(format!("/admin/cards/{id}/edit"))
        .with_cookies_from(session)
        .form(form)
        .await
}

/// What the form of card `id` says is wrong, after `answer` sent the person back to it.
async fn errors(app: &Application, answer: &TestResponse, id: usize) -> Value {
    answer.assert_redirect_to(format!("/admin/cards/{id}/edit"));

    inertia(app, answer, &format!("/admin/cards/{id}/edit")).await["props"]["errors"].clone()
}

fn changed(card: &Values, key: &str, value: &str) -> Values {
    let mut card = card.clone();
    card.insert(key.to_owned(), value.to_owned());

    card
}

#[laravel::test]
async fn a_choice_the_record_holds_stays_when_its_form_is_saved_untouched() -> laravel::Result<()> {
    // A kind that is no option any more, and an owner something else wrote with a tab in it.
    let held = card("Old", "gone", "n\t5", "");
    let cards = Cards::holding(vec![held.clone()]);
    let app = with(&cards);
    app.scope(async || {
        account_as("Dev", "subscriber").await?;
        let devs = enter(&app, "Dev").await;

        // Only the title changed: both choices are sent back as the record holds them.
        save(&app, &devs, 0, &changed(&held, "title", "Old, renamed"))
            .await
            .assert_redirect_to("/admin/cards/0/edit");
        assert_eq!(cards.card(0), changed(&held, "title", "Old, renamed"));
        assert_eq!(
            *cards.asked.lock().unwrap(),
            Vec::<String>::new(),
            "a choice that didn't change is not asked about"
        );

        // Changed, each is held to what may be chosen.
        let refused = save(&app, &devs, 0, &changed(&held, "kind", "nosuch")).await;
        assert_eq!(
            errors(&app, &refused, 0).await["kind"],
            "Choose one of the options for Kind."
        );
        let refused = save(&app, &devs, 0, &changed(&held, "owner", "n\t6")).await;
        assert_eq!(
            errors(&app, &refused, 0).await["owner"],
            "Choose one of the options for Owner."
        );
        // A value that only begins with the stored one is another value.
        let refused = save(&app, &devs, 0, &changed(&held, "kind", "gone-too")).await;
        assert_eq!(
            errors(&app, &refused, 0).await["kind"],
            "Choose one of the options for Kind."
        );
        let refused = save(&app, &devs, 0, &changed(&held, "owner", "n\t56")).await;
        assert_eq!(
            errors(&app, &refused, 0).await["owner"],
            "Choose one of the options for Owner."
        );
        let refused = save(&app, &devs, 0, &changed(&held, "owner", "n7")).await;
        assert_eq!(
            errors(&app, &refused, 0).await["owner"],
            "Choose one of the options for Owner."
        );
        assert_eq!(
            *cards.asked.lock().unwrap(),
            ["n7"],
            "a changed choice of the right shape is asked about"
        );
        assert_eq!(cards.card(0)["kind"], "gone", "a refused save changed nothing");

        // And a real choice is taken.
        let chosen = changed(&changed(&held, "kind", "visit"), "owner", "n2");
        save(&app, &devs, 0, &chosen)
            .await
            .assert_redirect_to("/admin/cards/0/edit");
        assert_eq!(cards.card(0), chosen);

        // An empty choice is no stored choice: a required select that holds nothing is required.
        let cards_empty = changed(&chosen, "kind", "");
        let refused = save(&app, &devs, 0, &cards_empty).await;
        assert_eq!(errors(&app, &refused, 0).await["kind"], "Kind is required.");

        Ok(())
    })
    .await
}

/// What a person is told about a change to a text the record holds more of than its field takes.
fn longer_than(label: &str, limit: usize) -> String {
    format!(
        "{label} is already longer than the {limit} characters this field takes. It can be saved shorter than it is \
         now, in characters and in bytes, and not longer: a letter with an accent or an emoji takes more bytes than a \
         plain letter."
    )
}

#[laravel::test]
async fn a_text_longer_than_its_field_takes_can_be_made_shorter_a_part_at_a_time() -> laravel::Result<()> {
    // A title of thirty characters in a field of twenty, and a body of about 19,000 in one of
    // 16,000: a record from before the limits.
    let paragraphs = |count: usize| "<p>A paragraph of a long text.</p>".repeat(count);
    let held = card(&"t".repeat(30), "call", "n1", &paragraphs(560));
    assert!(held["body"].chars().count() > 16_000);
    let cards = Cards::holding(vec![held.clone()]);
    let app = with(&cards);
    app.scope(async || {
        account_as("Dev", "subscriber").await?;
        let devs = enter(&app, "Dev").await;

        // Shorter than it was, and still past the limit: saved.
        let shorter = changed(&changed(&held, "title", &"t".repeat(25)), "body", &paragraphs(559));
        save(&app, &devs, 0, &shorter)
            .await
            .assert_redirect_to("/admin/cards/0/edit");
        assert_eq!(cards.card(0), shorter);

        // Longer than the record now holds: refused, each by its field's own limit.
        let longer = changed(&changed(&shorter, "title", &"t".repeat(26)), "body", &paragraphs(560));
        let refused = save(&app, &devs, 0, &longer).await;
        let said = errors(&app, &refused, 0).await;
        assert_eq!(said["title"], longer_than("Title", 20));
        assert_eq!(said["body"], longer_than("Body", 16_000));
        assert_eq!(cards.card(0), shorter);

        // No longer in characters and four times the bytes: refused too. A column that counts
        // bytes held the stored text, and that is all it is known to hold.
        let wider = paragraphs(559).replace("A paragraph of a long text.", &"\u{1F600}".repeat(27));
        assert_eq!(wider.chars().count(), shorter["body"].chars().count());
        let refused = save(&app, &devs, 0, &changed(&shorter, "body", &wider)).await;
        assert_eq!(errors(&app, &refused, 0).await["body"], longer_than("Body", 16_000));
        let refused = save(&app, &devs, 0, &changed(&shorter, "title", &"\u{e9}".repeat(25))).await;
        assert_eq!(errors(&app, &refused, 0).await["title"], longer_than("Title", 20));
        assert_eq!(cards.card(0), shorter);

        // What a new record may hold is the field's limit and nothing more.
        let added = app
            .post("/admin/cards")
            .with_cookies_from(&devs)
            .form([
                ("values[title]", "New"),
                ("values[kind]", "call"),
                ("values[body]", paragraphs(480).as_str()),
            ])
            .await;
        added.assert_redirect_to("/admin/cards/new");
        assert_eq!(
            inertia(&app, &added, "/admin/cards/new").await["props"]["errors"]["body"],
            "Body can be at most 16000 characters.",
            "a formatted text takes 16,000 characters unless its field says more"
        );
        assert_eq!(cards.cards.lock().unwrap().len(), 1);

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_text_that_only_looks_like_the_stored_one_is_a_changed_text() -> laravel::Result<()> {
    // A body someone trusted with any HTML wrote, with a script in it.
    let trusted = "<p>Hello</p><script>window.x()</script>";
    let held = card("A card", "call", "n1", trusted);
    let cards = Cards::holding(vec![held.clone()]);
    let app = with(&cards);
    app.scope(async || {
        account_as("Dev", "subscriber").await?;
        let devs = enter(&app, "Dev").await;

        // Sent back as it is stored: kept, script and all.
        save(&app, &devs, 0, &changed(&held, "title", "Renamed"))
            .await
            .assert_redirect_to("/admin/cards/0/edit");
        assert_eq!(cards.card(0)["body"], trusted);

        // Other capitals, and the stored text with more after it, are each a text this person
        // wrote: filtered like any other of theirs.
        for theirs in [
            "<p>hello</p><script>window.x()</script>".to_owned(),
            format!("{trusted}<p>and more</p>"),
            format!("<p>before</p>{trusted}"),
        ] {
            save(&app, &devs, 0, &changed(&held, "body", &theirs))
                .await
                .assert_redirect_to("/admin/cards/0/edit");
            let stored = cards.card(0)["body"].clone();
            assert!(!stored.contains("<script"), "`{theirs}` was stored as `{stored}`");
            assert!(stored.to_lowercase().contains("hello"), "`{stored}`");
            cards.cards.lock().unwrap()[0] = held.clone();
        }

        Ok(())
    })
    .await
}

#[laravel::test]
async fn what_a_browser_draws_is_not_nothing() -> laravel::Result<()> {
    let cards = Cards::default();
    let app = with(&cards);
    app.scope(async || {
        account("Ada", true).await?;
        account_as("Dev", "subscriber").await?;
        let stored = async |session: &TestResponse, body: &str| {
            app.post("/admin/cards")
                .with_cookies_from(session)
                .form([
                    ("values[title]", "A card"),
                    ("values[kind]", "call"),
                    ("values[body]", body),
                ])
                .await
                .assert_redirect_to("/admin/cards");

            cards.cards.lock().unwrap().pop().expect("the card")["body"].clone()
        };
        for session in [enter(&app, "Ada").await, enter(&app, "Dev").await] {
            // A browser reads the numbers 128 to 159 as Windows-1252: an ellipsis, a dagger. And
            // the ogham space mark is a stroke.
            for drawn in [
                "&#133;",
                "&#x85;",
                "<p>&#133;&#133;&#133;</p>",
                "&#134;",
                "&#x1680;",
                // At the very ends of a value the mark is trimmed with all other white space
                // before the admin reads it: inside the text it stays.
                "<p>\u{1680}</p>",
            ] {
                assert_ne!(stored(&session, drawn).await, "", "`{drawn}` shows something");
            }
            // White space, written as itself or as a reference, is nothing.
            for space in ["&#160;", "&#x3000;", "<p>&nbsp;</p>", "<p>\u{2003}</p>", "&#32;&#9;"] {
                assert_eq!(stored(&session, space).await, "", "`{space}` shows nothing");
            }
        }

        Ok(())
    })
    .await
}
