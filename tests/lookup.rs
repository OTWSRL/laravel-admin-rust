//! A field that chooses one of many by searching: the form is sent one page of choices, a
//! search asks the form again, and the resource is asked whether the value that comes back is
//! a choice.

mod common;

use std::sync::{Arc, Mutex};

use common::*;
use laravel::prelude::Request;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use otwdesign_admin::{
    Action, Column, Field, Invalid, ListQuery, Listing, MAX_LOOKUP_OPTIONS, RegistersAdmin, Resource, Row, Values,
    searched,
};
use serde_json::Value;

/// How many people there are to choose from: more than one page of choices.
const PEOPLE: usize = 300;

fn person(number: usize) -> String {
    match number {
        7 => "Ada <b>Lovelace</b>".to_owned(),
        _ => format!("Person {number:03}"),
    }
}

/// What the resource was handed by each search, each value it was asked about as a choice
/// (with the record's id, on an edit), and what it was asked to save.
#[derive(Default)]
struct Heard {
    typed: Vec<Option<String>>,
    asked: Vec<(Option<String>, String, String)>,
    saved: Vec<Values>,
}

/// Tasks, each with an owner chosen among three hundred people, and a reviewer nobody may change.
#[derive(Default, Clone)]
struct Tasks(Arc<Mutex<Heard>>);

impl Resource for Tasks {
    fn slug(&self) -> &str {
        "tasks"
    }

    fn label(&self) -> &str {
        "Tasks"
    }

    fn noun(&self) -> (&str, &str) {
        ("task", "tasks")
    }

    fn capability(&self, _: Action<'_>) -> &str {
        "list_users"
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("title", "Title")]
    }

    async fn fields(&self, request: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
        let typed = searched(request, "owner");
        self.0.lock().unwrap().typed.push(typed.clone());
        // Every match, however many: the admin sends one page of them.
        let people = (1..=PEOPLE)
            .map(|number| (number.to_string(), person(number)))
            .filter(|(_, name)| typed.as_ref().is_none_or(|typed| name.contains(typed.as_str())));

        Ok(vec![
            Field::text("title", "Title").required(),
            Field::lookup("owner", "Owner", people).required(),
            Field::lookup("reviewer", "Reviewer", [("1", "Person 001")]).disabled(),
        ])
    }

    fn creatable(&self) -> bool {
        true
    }

    fn editable(&self) -> bool {
        true
    }

    async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
        Ok(Listing {
            rows: vec![Row::new(0).cell("title", "First")],
            total: 1,
        })
    }

    async fn find(&self, _: &Request, id: &str) -> laravel::Result<Option<Values>> {
        let heard = self.0.lock().unwrap();

        Ok(id
            .parse::<usize>()
            .ok()
            .and_then(|index| heard.saved.get(index))
            .cloned())
    }

    /// The admin doesn't hold a lookup's value to the choices it sent: it asks here.
    async fn allows_choice(&self, _: &Request, id: Option<&str>, key: &str, value: &str) -> laravel::Result<bool> {
        let mut heard = self.0.lock().unwrap();
        heard
            .asked
            .push((id.map(str::to_owned), key.to_owned(), value.to_owned()));

        Ok(key == "owner" && (1..=PEOPLE).any(|number| number.to_string() == value))
    }

    /// And so `create` and `update` store what they are handed.
    async fn create(&self, _: &Request, values: &Values) -> laravel::Result<Result<String, Invalid>> {
        let mut heard = self.0.lock().unwrap();
        heard.saved.push(values.clone());

        Ok(Ok((heard.saved.len() - 1).to_string()))
    }

    async fn update(&self, _: &Request, id: &str, values: &Values) -> laravel::Result<Option<Result<(), Invalid>>> {
        let mut heard = self.0.lock().unwrap();
        let Some(task) = id.parse::<usize>().ok().and_then(|index| heard.saved.get_mut(index)) else {
            return Ok(None);
        };
        *task = values.clone();

        Ok(Some(Ok(())))
    }
}

/// Things, as a package's author writes them when the one sentence about a lookup's value was
/// not read: a lookup among its fields, and a `create` and an `update` that store what they
/// are handed. Nothing says which values are choices.
#[derive(Default, Clone)]
struct Things(Arc<Mutex<Vec<Values>>>);

impl Resource for Things {
    fn slug(&self) -> &str {
        "things"
    }

    fn label(&self) -> &str {
        "Things"
    }

    fn capability(&self, _: Action<'_>) -> &str {
        "list_users"
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("title", "Title")]
    }

    async fn fields(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
        Ok(vec![
            Field::text("title", "Title").required(),
            Field::lookup("owner", "Owner", [("1", "Person 001"), ("2", "Person 002")]),
        ])
    }

    fn creatable(&self) -> bool {
        true
    }

    fn editable(&self) -> bool {
        true
    }

    async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
        Ok(Listing::default())
    }

    async fn find(&self, _: &Request, id: &str) -> laravel::Result<Option<Values>> {
        let things = self.0.lock().unwrap();

        Ok(id.parse::<usize>().ok().and_then(|index| things.get(index)).cloned())
    }

    async fn create(&self, _: &Request, values: &Values) -> laravel::Result<Result<String, Invalid>> {
        let mut things = self.0.lock().unwrap();
        things.push(values.clone());

        Ok(Ok((things.len() - 1).to_string()))
    }

    async fn update(&self, _: &Request, id: &str, values: &Values) -> laravel::Result<Option<Result<(), Invalid>>> {
        let mut things = self.0.lock().unwrap();
        let Some(thing) = id.parse::<usize>().ok().and_then(|index| things.get_mut(index)) else {
            return Ok(None);
        };
        *thing = values.clone();

        Ok(Some(Ok(())))
    }
}

fn with_tasks() -> (Application, Tasks) {
    let tasks = Tasks::default();
    let registered = tasks.clone();
    let app = bare()
        .with_services(move |app| {
            app.admin().resource(registered.clone());
        })
        .create();

    (app, tasks)
}

fn app_with_tasks() -> Application {
    with_tasks().0
}

async fn sign_in(app: &Application) -> laravel::Result<TestResponse> {
    let ada = account("Ada", true).await?;
    let response = app
        .post("/admin/login")
        .form([("email", ada.email.as_str()), ("password", PASSWORD)])
        .await;
    response.assert_redirect_to("/admin");

    Ok(response)
}

/// The form asked again as the page's search box asks it: for its fields only.
async fn search(app: &Application, session: &TestResponse, address: &str) -> TestResponse {
    let version = admin_version(app).await;

    app.get(address)
        .header("x-inertia", "true")
        .header("x-inertia-version", &version)
        .header("x-inertia-partial-component", "Edit")
        .header("x-inertia-partial-data", "fields")
        .with_cookies_from(session)
        .await
}

/// The fields a refused form is sent back with a problem for.
async fn problems(app: &Application, refused: &TestResponse) -> Vec<String> {
    let page = inertia(app, refused, "/admin/tasks/new").await;

    page["props"]["errors"]
        .as_object()
        .map(|errors| errors.keys().cloned().collect())
        .unwrap_or_default()
}

fn options(page: &Value, field: usize) -> Vec<(String, String)> {
    page["props"]["fields"][field]["options"]
        .as_array()
        .unwrap()
        .iter()
        .map(|pair| {
            (
                pair[0].as_str().unwrap().to_owned(),
                pair[1].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

#[laravel::test(app = app_with_tasks)]
async fn a_lookup_is_sent_one_page_of_choices_however_many_the_resource_gave(app: Application) -> laravel::Result<()> {
    let session = sign_in(&app).await?;

    let form = inertia(&app, &session, "/admin/tasks/new").await;

    assert_eq!(form["props"]["fields"][1]["type"], "lookup");
    let sent = options(&form, 1);
    assert_eq!(MAX_LOOKUP_OPTIONS, 100);
    assert_eq!(sent.len(), MAX_LOOKUP_OPTIONS, "the resource gave {PEOPLE}");
    assert_eq!(sent[0], ("1".to_owned(), "Person 001".to_owned()));
    assert_eq!(form["props"]["values"]["owner"], "");

    Ok(())
}

#[laravel::test]
async fn a_search_asks_the_form_again_and_the_resource_reads_what_was_typed() -> laravel::Result<()> {
    let (app, tasks) = with_tasks();
    app.scope(async || {
        let session = sign_in(&app).await?;
        let heard = |tasks: &Tasks| tasks.0.lock().unwrap().typed.last().cloned().flatten();

        // The search box of the owner's field, typed into: `?lookup=owner&s=…`.
        let found = search(&app, &session, "/admin/tasks/new?lookup=owner&s=Person+01").await;
        found.assert_ok();
        let page = found.json();
        assert_eq!(heard(&tasks).as_deref(), Some("Person 01"));
        let names: Vec<String> = options(&page, 1).into_iter().map(|(_, name)| name).collect();
        assert_eq!(names.len(), 10, "{names:?}");
        assert!(names.iter().all(|name| name.starts_with("Person 01")), "{names:?}");
        // Asked for its fields, the form sends its fields and not the values the page holds.
        assert!(page["props"].get("values").is_none(), "{}", page["props"]);

        // Trimmed, as everything typed is.
        search(&app, &session, "/admin/tasks/new?lookup=owner&s=%20%20Ada%20%20").await;
        assert_eq!(heard(&tasks).as_deref(), Some("Ada"));

        // What the resource is handed is what was typed, whatever it is made of. It is text.
        for (sent, typed) in [
            ("%25", "%"),
            ("_", "_"),
            ("a%27b%22c", "a'b\"c"),
            ("%3Cscript%3Etop.steal()%3C%2Fscript%3E", "<script>top.steal()</script>"),
            ("%5C", "\\"),
        ] {
            let answer = search(&app, &session, &format!("/admin/tasks/new?lookup=owner&s={sent}")).await;
            answer.assert_ok();
            assert_eq!(heard(&tasks).as_deref(), Some(typed), "{sent}");
        }

        // Nothing is handed on that isn't a line someone could have typed into the box.
        let long = "a".repeat(101);
        let longer = "a".repeat(10_000);
        for nothing in [
            "/admin/tasks/new".to_owned(),
            "/admin/tasks/new?lookup=owner".to_owned(),
            "/admin/tasks/new?lookup=owner&s=".to_owned(),
            "/admin/tasks/new?lookup=owner&s=%20%20".to_owned(),
            "/admin/tasks/new?s=Ada".to_owned(),
            // Another field's search, and a field the form doesn't have.
            "/admin/tasks/new?lookup=reviewer&s=Ada".to_owned(),
            "/admin/tasks/new?lookup=nothing&s=Ada".to_owned(),
            "/admin/tasks/new?lookup=Owner&s=Ada".to_owned(),
            "/admin/tasks/new?lookup=owner&s=a%00b".to_owned(),
            "/admin/tasks/new?lookup=owner&s=a%0Ab".to_owned(),
            "/admin/tasks/new?lookup=owner&s=a%09b".to_owned(),
            "/admin/tasks/new?lookup=owner&s=a%C2%9Bb".to_owned(),
            // What a lookup's own value may not hold, its search text may not either: the line
            // and paragraph separators, and each character that embeds, overrides or isolates
            // a direction of reading.
            "/admin/tasks/new?lookup=owner&s=a%E2%80%A8b".to_owned(),
            "/admin/tasks/new?lookup=owner&s=a%E2%80%A9b".to_owned(),
            "/admin/tasks/new?lookup=owner&s=a%E2%80%AAb".to_owned(),
            "/admin/tasks/new?lookup=owner&s=a%E2%80%ABb".to_owned(),
            "/admin/tasks/new?lookup=owner&s=a%E2%80%ACb".to_owned(),
            "/admin/tasks/new?lookup=owner&s=a%E2%80%ADb".to_owned(),
            "/admin/tasks/new?lookup=owner&s=a%E2%80%AEb".to_owned(),
            "/admin/tasks/new?lookup=owner&s=a%E2%81%A6b".to_owned(),
            "/admin/tasks/new?lookup=owner&s=a%E2%81%A7b".to_owned(),
            "/admin/tasks/new?lookup=owner&s=a%E2%81%A8b".to_owned(),
            "/admin/tasks/new?lookup=owner&s=a%E2%81%A9b".to_owned(),
            // Bytes that are no text, and the character they would be read as.
            "/admin/tasks/new?lookup=owner&s=a%FF%FEb".to_owned(),
            "/admin/tasks/new?lookup=owner&s=%C3".to_owned(),
            "/admin/tasks/new?lookup=owner&s=a%EF%BF%BDb".to_owned(),
            format!("/admin/tasks/new?lookup=owner&s={long}"),
            format!("/admin/tasks/new?lookup=owner&s={longer}"),
            // Said twice, it says nothing: which of the two was meant is anyone's guess.
            "/admin/tasks/new?lookup=owner&s=Ada&s=Person".to_owned(),
            "/admin/tasks/new?lookup=owner&lookup=reviewer&s=Ada".to_owned(),
        ] {
            let answer = search(&app, &session, &nothing).await;
            answer.assert_ok();
            assert_eq!(heard(&tasks), None, "{}", &nothing[..nothing.len().min(80)]);
            assert_eq!(options(&answer.json(), 1).len(), MAX_LOOKUP_OPTIONS);
        }
        // The marks that set a text's direction are part of writing Hebrew and Arabic, and are
        // kept, in a search as in a value; so is a character that only shows nothing.
        for (sent, typed) in [
            ("%D7%A9%E2%80%8F1", "\u{5e9}\u{200f}1"),
            ("a%E2%80%8Eb", "a\u{200e}b"),
            ("%D8%B9%D8%9C1", "\u{639}\u{61c}1"),
            ("a%E2%80%8Bb", "a\u{200b}b"),
            ("a%EF%BB%BFb", "a\u{feff}b"),
        ] {
            search(&app, &session, &format!("/admin/tasks/new?lookup=owner&s={sent}")).await;
            assert_eq!(heard(&tasks).as_deref(), Some(typed), "{sent}");
        }
        // A hundred characters are still a search.
        let hundred = "é".repeat(100);
        search(&app, &session, &format!("/admin/tasks/new?lookup=owner&s={hundred}")).await;
        assert_eq!(heard(&tasks), Some(hundred));

        Ok::<_, laravel::Error>(())
    })
    .await
}

#[laravel::test(app = app_with_tasks)]
async fn a_choices_name_reaches_the_page_as_text(app: Application) -> laravel::Result<()> {
    let session = sign_in(&app).await?;

    // The document a browser loads, with a search in its address and a name that holds markup.
    let document = app
        .get("/admin/tasks/new?lookup=owner&s=%3Cb%3ELovelace%3C%2Fb%3E")
        .with_cookies_from(&session)
        .await;
    document.assert_ok();
    let html = document.text();

    assert!(
        !html.contains("<b>Lovelace</b>"),
        "the name stands in the document as markup"
    );
    assert!(
        html.contains("Lovelace"),
        "the document doesn't carry the choice at all"
    );

    Ok(())
}

#[laravel::test]
async fn a_lookups_value_is_a_plain_line_that_the_resource_says_is_a_choice() -> laravel::Result<()> {
    let (app, tasks) = with_tasks();
    app.scope(async || {
        let session = sign_in(&app).await?;
        let add = |owner: String| {
            app.post("/admin/tasks").with_cookies_from(&session).form([
                ("values[title]".to_owned(), "A task".to_owned()),
                ("values[owner]".to_owned(), owner),
                ("values[reviewer]".to_owned(), "250".to_owned()),
            ])
        };
        let saved = |tasks: &Tasks| tasks.0.lock().unwrap().saved.len();

        // Person 250 is not among the hundred choices the form was sent. The admin passes the
        // value on all the same: the choices are one page of many.
        let added = add("250".to_owned()).await;
        added.assert_redirect_to("/admin/tasks");
        assert_eq!(saved(&tasks), 1);
        assert_eq!(tasks.0.lock().unwrap().saved[0]["owner"], "250");
        // A disabled lookup is shown and never read: the resource is handed nothing under its key.
        assert!(!tasks.0.lock().unwrap().saved[0].contains_key("reviewer"));

        // The resource was asked about the one lookup that is read, and about nothing else.
        let asked = |tasks: &Tasks| tasks.0.lock().unwrap().asked.clone();
        assert_eq!(asked(&tasks), [(None, "owner".to_owned(), "250".to_owned())]);

        // A value that names nobody, and each spelling of one that does which is not its own:
        // the resource says no, the form goes back with the field's problem, nothing is stored.
        for unknown in ["999999", "0", "07", "+7", "７", "7.0", "Person 007"] {
            let answer = add(unknown.to_owned()).await;
            answer.assert_redirect_to("/admin/tasks/new");
            assert_eq!(problems(&app, &answer).await, ["owner"], "{unknown}");
            assert_eq!(saved(&tasks), 1, "{unknown} was stored");
            assert_eq!(asked(&tasks).last().unwrap().2, unknown);
        }
        let questions = asked(&tasks).len();

        // What the admin does hold it to: a line of plain text, no longer than the field takes.
        for refused in [
            String::new(),
            "9".repeat(256),
            "1\u{2028}2".to_owned(),
            "1\u{2029}2".to_owned(),
            "1\u{202E}2".to_owned(),
            "1\u{2066}2".to_owned(),
            "1\u{202a}2".to_owned(),
            "1\u{202b}2".to_owned(),
            "1\u{202c}2".to_owned(),
            "1\u{202d}2".to_owned(),
            "1\u{2067}2".to_owned(),
            "1\u{2068}2".to_owned(),
            "1\u{2069}2".to_owned(),
            "1\u{fffd}2".to_owned(),
            "1\n2".to_owned(),
            "1\u{0}2".to_owned(),
            "1\u{1b}2".to_owned(),
            "1\u{9b}2".to_owned(),
        ] {
            let answer = add(refused.clone()).await;
            answer.assert_redirect_to("/admin/tasks/new");
            assert_eq!(problems(&app, &answer).await, ["owner"], "{refused:?}");
            assert_eq!(saved(&tasks), 1, "{refused:?} reached the resource");
            assert_eq!(asked(&tasks).len(), questions, "{refused:?} was asked about");
        }

        // On an edit the question carries the record's id. A value sent back as the record
        // holds it is not asked about; a changed one is, and a no stores nothing.
        let edit = |owner: &'static str| {
            app.put("/admin/tasks/0/edit")
                .with_cookies_from(&session)
                .form([("values[title]", "A task, renamed"), ("values[owner]", owner)])
        };
        edit("250").await.assert_redirect_to("/admin/tasks/0/edit");
        assert_eq!(tasks.0.lock().unwrap().saved[0]["title"], "A task, renamed");
        assert_eq!(asked(&tasks).len(), questions, "an unchanged choice was asked about");
        edit("12").await.assert_redirect_to("/admin/tasks/0/edit");
        assert_eq!(
            asked(&tasks).last().unwrap(),
            &(Some("0".to_owned()), "owner".to_owned(), "12".to_owned())
        );
        assert_eq!(tasks.0.lock().unwrap().saved[0]["owner"], "12");
        edit("999999").await.assert_redirect_to("/admin/tasks/0/edit");
        assert_eq!(
            tasks.0.lock().unwrap().saved[0]["owner"],
            "12",
            "a value that is no choice was stored"
        );

        Ok::<_, laravel::Error>(())
    })
    .await
}

#[laravel::test]
async fn an_edit_form_with_a_lookup_goes_stale_as_one_with_a_select_does() -> laravel::Result<()> {
    let (app, tasks) = with_tasks();
    app.scope(async || {
        let session = sign_in(&app).await?;
        app.post("/admin/tasks")
            .with_cookies_from(&session)
            .form([("values[title]", "A task"), ("values[owner]", "3")])
            .await
            .assert_redirect_to("/admin/tasks");

        let form = inertia(&app, &session, "/admin/tasks/0/edit").await;
        assert_eq!(form["props"]["values"]["owner"], "3");
        let seen = form["props"]["seen"].as_str().unwrap().to_owned();
        // A search changes the choices and nothing of what the form showed of the record.
        let searching = search(&app, &session, "/admin/tasks/0/edit?lookup=owner&s=Person+2").await;
        searching.assert_ok();
        assert_eq!(options(&searching.json(), 1).len(), MAX_LOOKUP_OPTIONS);

        // Someone else gives the task to another owner.
        tasks.0.lock().unwrap().saved[0].insert("owner".to_owned(), "4".to_owned());
        let late = app
            .put("/admin/tasks/0/edit")
            .with_cookies_from(&session)
            .form([
                ("values[title]", "A task"),
                ("values[owner]", "250"),
                ("seen", seen.as_str()),
            ])
            .await;
        late.assert_redirect_to("/admin/tasks/0/edit");
        assert_eq!(tasks.0.lock().unwrap().saved[0]["owner"], "4", "an old form was saved");

        // From the form as it is now, the save is taken.
        let fresh = inertia(&app, &late, "/admin/tasks/0/edit").await["props"]["seen"]
            .as_str()
            .unwrap()
            .to_owned();
        app.put("/admin/tasks/0/edit")
            .with_cookies_from(&session)
            .form([
                ("values[title]", "A task"),
                ("values[owner]", "250"),
                ("seen", fresh.as_str()),
            ])
            .await
            .assert_redirect_to("/admin/tasks/0/edit");
        assert_eq!(tasks.0.lock().unwrap().saved[0]["owner"], "250");

        Ok::<_, laravel::Error>(())
    })
    .await
}

#[laravel::test]
async fn a_search_is_answered_only_to_someone_who_may_open_the_form() -> laravel::Result<()> {
    let (app, tasks) = with_tasks();
    app.scope(async || {
        let asked = |tasks: &Tasks| tasks.0.lock().unwrap().typed.len();
        let version = admin_version(&app).await;
        let before = asked(&tasks);

        // Signed out: sent to sign in, as by any admin address, and the resource is not asked.
        let guest = app
            .get("/admin/tasks/new?lookup=owner&s=Person")
            .header("x-inertia", "true")
            .header("x-inertia-version", &version)
            .header("x-inertia-partial-component", "Edit")
            .header("x-inertia-partial-data", "fields")
            .await;
        assert_eq!(guest.status().as_u16(), 409);
        assert_eq!(guest.header("x-inertia-location"), Some("/admin/login"));
        assert!(!guest.text().contains("Person"), "{}", guest.text());

        // Signed in without the screen's capability: refused, and the resource is not asked.
        account_as("Sam", "subscriber").await?;
        let sam = enter(&app, "Sam").await;
        let refused = search(&app, &sam, "/admin/tasks/new?lookup=owner&s=Person").await;
        assert!(
            matches!(refused.status().as_u16(), 403 | 404 | 409),
            "{}",
            refused.status()
        );
        assert!(!refused.text().contains("Person 0"), "{}", refused.text());
        assert_eq!(asked(&tasks), before, "the resource was asked for choices");

        Ok::<_, laravel::Error>(())
    })
    .await
}

#[laravel::test]
async fn a_resource_that_does_not_say_which_values_are_choices_stores_none() -> laravel::Result<()> {
    let things = Things::default();
    let registered = things.clone();
    let app = bare()
        .with_services(move |app| {
            app.admin().resource(registered.clone());
        })
        .create();
    app.scope(async || {
        let session = sign_in(&app).await?;
        let stored = || things.0.lock().unwrap().clone();

        // With no owner chosen the thing is added: nothing was asked for.
        app.post("/admin/things")
            .with_cookies_from(&session)
            .form([("values[title]", "A thing"), ("values[owner]", "")])
            .await
            .assert_redirect_to("/admin/things");
        assert_eq!(stored().len(), 1);

        // A value nobody was offered, markup, and a value the form did offer: each is refused
        // as no choice, on the add form and on the edit form, and the resource stores nothing.
        for owner in [
            "n9999",
            "no such choice at all",
            "<script>window.__hit(9)</script>",
            "'; drop table x; --",
            "1",
        ] {
            let added = app
                .post("/admin/things")
                .with_cookies_from(&session)
                .form([("values[title]", "Another"), ("values[owner]", owner)])
                .await;
            added.assert_redirect_to("/admin/things/new");
            let page = inertia(&app, &added, "/admin/things/new").await;
            assert_eq!(
                page["props"]["errors"]["owner"], "Choose one of the options for Owner.",
                "{owner}"
            );
            let saved = app
                .put("/admin/things/0/edit")
                .with_cookies_from(&session)
                .form([("values[title]", "A thing"), ("values[owner]", owner)])
                .await;
            saved.assert_redirect_to("/admin/things/0/edit");
            assert_eq!(stored().len(), 1, "{owner}");
            assert_eq!(stored()[0]["owner"], "", "{owner}");
        }

        Ok::<_, laravel::Error>(())
    })
    .await
}
