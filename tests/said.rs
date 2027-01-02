//! What a resource says of a save it made, and where somebody goes on who added a record.

mod common;

use std::sync::{Arc, Mutex};

use common::*;
use laravel::prelude::Request;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use otwdesign_admin::{
    Action, Column, Field, Invalid, ListQuery, Listing, RegistersAdmin, Resource, Values, say_saved,
};
use serde_json::{Value, json};

/// Letters, which are sent once. A letter to nobody is refused after its words were said.
#[derive(Clone, Default)]
struct Letters {
    kept: Arc<Mutex<Vec<Values>>>,
    /// Those that change hands: two saves of one of them stand here until both have come, before either holds it.
    meet: Option<Arc<tokio::sync::Barrier>>,
    /// The state each save found the letter in as it came.
    found: Arc<Mutex<Vec<String>>>,
}

impl Letters {
    fn say(request: &Request, was: Option<&Values>, values: &Values) -> Option<Invalid> {
        if values["state"] == "sent" && was.is_none_or(|was| was["state"] != "sent") {
            say_saved(request, "A first word.");
            say_saved(request, format!("Letter sent to <b>{}</b>.", values["to"]));
        }

        match &*values["to"] {
            "nobody" => Some(Invalid::field("to", "Write to somebody.")),
            "the moon" => Some(
                Invalid::form("Nothing goes out today.")
                    .and("to", "Nobody lives there.")
                    .and("stamp", "It has no stamp.")
                    .and("weight", "It is too heavy."),
            ),
            _ => None,
        }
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

    fn capability(&self, action: Action<'_>) -> &str {
        match action {
            Action::Edit => "edit_letters",
            _ => "access_admin",
        }
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("to", "To")]
    }

    async fn fields(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
        Ok(vec![
            Field::text("to", "To").required(),
            Field::select("state", "State", [("draft", "Draft"), ("sent", "Sent")])
                .required()
                .initial("draft"),
        ])
    }

    fn creatable(&self) -> bool {
        true
    }

    fn editable(&self) -> bool {
        true
    }

    fn opens_added(&self) -> bool {
        true
    }

    async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
        Ok(Listing::default())
    }

    async fn find(&self, _: &Request, id: &str) -> laravel::Result<Option<Values>> {
        Ok(self.kept.lock().unwrap().get(id.parse::<usize>().unwrap()).cloned())
    }

    async fn create(&self, request: &Request, values: &Values) -> laravel::Result<Result<String, Invalid>> {
        if let Some(refused) = Self::say(request, None, values) {
            return Ok(Err(refused));
        }
        let mut kept = self.kept.lock().unwrap();
        kept.push(values.clone());

        Ok(Ok((kept.len() - 1).to_string()))
    }

    async fn update(
        &self,
        request: &Request,
        id: &str,
        values: &Values,
    ) -> laravel::Result<Option<Result<(), Invalid>>> {
        let nth = id.parse::<usize>().unwrap();
        let found = self.kept.lock().unwrap()[nth]["state"].clone();
        self.found.lock().unwrap().push(found);
        if let Some(meet) = &self.meet {
            meet.wait().await;
        }
        let mut kept = self.kept.lock().unwrap();
        let letter = &mut kept[nth];
        if let Some(refused) = Self::say(request, Some(letter), values) {
            return Ok(Some(Err(refused)));
        }
        *letter = values.clone();

        Ok(Some(Ok(())))
    }
}

fn with_letters(letters: Letters) -> Application {
    bare()
        .with_services(move |app| {
            app.admin().capability("edit_letters", "Edit letters");
            app.admin().resource(letters.clone());
        })
        .create()
}

fn letter(to: &str, state: &str) -> [(&'static str, String); 2] {
    [("values[to]", to.to_owned()), ("values[state]", state.to_owned())]
}

/// Saves the first letter, as a program does that doesn't say what it was shown.
async fn save(app: &Application, session: &TestResponse, to: &str, state: &str) -> TestResponse {
    app.put("/admin/letters/0/edit")
        .with_cookies_from(session)
        .form(letter(to, state))
        .await
}

/// What the page says that comes after `answered`, at `path`.
async fn said(app: &Application, answered: &TestResponse, path: &str) -> Value {
    answered.assert_redirect_to(path);

    inertia(app, answered, path).await["props"]["admin"]["notice"].clone()
}

#[laravel::test]
async fn the_page_says_what_the_resource_said_of_a_save_that_is_kept() -> laravel::Result<()> {
    let app = with_letters(Letters::default());
    app.scope(async || {
        role_with("writer", &["access_admin", "edit_letters"]).await?;
        account_as("Wes", "writer").await?;
        let wes = enter(&app, "Wes").await;
        let success = |words: &str| json!({ "kind": "success", "message": words });
        let form = "/admin/letters/0/edit";

        // It says nothing of this one: the admin's own words, in the form of the letter.
        let added = app
            .post("/admin/letters")
            .with_cookies_from(&wes)
            .form(letter("Ada", "draft"))
            .await;
        assert_eq!(said(&app, &added, form).await, success("Letter added."));
        let saved = save(&app, &wes, "Eve", "draft").await;
        assert_eq!(said(&app, &saved, form).await, success("Letter updated."));

        // Of one that is refused after its words were said, the page says what is wrong and nothing else.
        let refused = save(&app, &wes, "nobody", "sent").await;
        refused.assert_redirect_to(form);
        let page = inertia(&app, &refused, form).await;
        assert_eq!(page["props"]["admin"]["notice"], Value::Null);
        assert_eq!(page["props"]["errors"], json!({ "to": "Write to somebody." }));
        // And the next save doesn't say it either.
        let saved = save(&app, &wes, "Eve", "draft").await;
        assert_eq!(said(&app, &saved, form).await, success("Letter updated."));

        // Its last words, as text.
        let saved = save(&app, &wes, "Eve", "sent").await;
        assert_eq!(said(&app, &saved, form).await, success("Letter sent to <b>Eve</b>."));
        let added = app
            .post("/admin/letters")
            .with_cookies_from(&wes)
            .form(letter("Kit", "sent"))
            .await;
        assert_eq!(
            said(&app, &added, "/admin/letters/1/edit").await,
            success("Letter sent to <b>Kit</b>.")
        );

        Ok(())
    })
    .await
}

/// The form has no stamp and no weight on it, so nobody would be shown what is said at those.
#[laravel::test]
async fn what_is_wrong_with_a_field_that_is_not_on_the_form_is_said_above_it() -> laravel::Result<()> {
    let app = with_letters(Letters::default());
    app.scope(async || {
        role_with("writer", &["access_admin", "edit_letters"]).await?;
        account_as("Wes", "writer").await?;
        let wes = enter(&app, "Wes").await;
        let add = |to: &str| {
            app.post("/admin/letters")
                .with_cookies_from(&wes)
                .form(letter(to, "draft"))
        };
        add("Ada").await.assert_redirect();
        let wrong = json!({
            "to": "Nobody lives there.",
            "_form": "Nothing goes out today. It has no stamp. It is too heavy.",
        });
        for form in ["/admin/letters/new", "/admin/letters/0/edit"] {
            let refused = match form {
                "/admin/letters/new" => add("the moon").await,
                _ => save(&app, &wes, "the moon", "draft").await,
            };
            refused.assert_redirect_to(form);
            assert_eq!(inertia(&app, &refused, form).await["props"]["errors"], wrong, "{form}");
        }
        // A page's script that adds one is told the same.
        let refused = add("the moon").header("accept", "application/json").await;
        refused.assert_status(422);
        assert_eq!(
            refused.json()["errors"],
            json!({ "to": [wrong["to"]], "_form": [wrong["_form"]] })
        );

        Ok(())
    })
    .await
}

/// Both saves found a draft when they came. The one that held the letter first has sent it.
#[laravel::test]
async fn of_two_saves_at_one_moment_the_one_that_did_it_says_so() -> laravel::Result<()> {
    let letters = Letters {
        kept: Arc::new(Mutex::new(vec![Values::from(
            [("to", "Ada"), ("state", "draft")].map(|(key, value)| (key.to_owned(), value.to_owned())),
        )])),
        meet: Some(Arc::new(tokio::sync::Barrier::new(2))),
        ..Letters::default()
    };
    let app = with_letters(letters.clone());
    app.scope(async || {
        role_with("writer", &["access_admin", "edit_letters"]).await?;
        for name in ["Wes", "Kit"] {
            account_as(name, "writer").await?;
        }
        let (wes, kit) = (enter(&app, "Wes").await, enter(&app, "Kit").await);
        let form = "/admin/letters/0/edit";

        let (one, other) = tokio::join!(save(&app, &wes, "Eve", "sent"), save(&app, &kit, "Eve", "sent"));
        assert_eq!(
            *letters.found.lock().unwrap(),
            ["draft", "draft"],
            "both came before it was sent"
        );
        let mut words = [said(&app, &one, form).await, said(&app, &other, form).await]
            .map(|notice| notice["message"].as_str().unwrap_or_default().to_owned());
        words.sort();
        assert_eq!(words, ["Letter sent to <b>Eve</b>.", "Letter updated."]);

        Ok(())
    })
    .await
}

#[laravel::test]
async fn whoever_adds_a_record_that_opens_goes_on_in_its_form_where_they_may() -> laravel::Result<()> {
    let app = with_letters(Letters::default());
    app.scope(async || {
        role_with("writer", &["access_admin", "edit_letters"]).await?;
        role_with("adder", &["access_admin"]).await?;
        for (name, role, next) in [
            ("Wes", "writer", "/admin/letters/0/edit"),
            // Someone who may see the list and edit nothing.
            ("Ivy", "adder", "/admin/letters"),
        ] {
            account_as(name, role).await?;
            let session = enter(&app, name).await;
            let added = app
                .post("/admin/letters")
                .with_cookies_from(&session)
                .form(letter("Ada", "draft"))
                .await;
            assert_eq!(
                said(&app, &added, next).await,
                json!({ "kind": "success", "message": "Letter added." }),
                "{name}"
            );
        }

        Ok(())
    })
    .await
}
