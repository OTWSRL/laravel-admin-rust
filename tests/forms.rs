//! A resource's add and edit screens, with a resource that keeps its records in memory.

mod common;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use common::*;
use laravel::prelude::Request;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use laravel::validation::InvalidInput;
use otwdesign_admin::{
    Action, Column, Field, Invalid, ListQuery, Listing, RegistersAdmin, Resource, Row, Values, fingerprint, seen, shown,
};
use serde_json::Value;

/// API keys: a name, a plan, a secret that is write-only, and a note.
#[derive(Default, Clone)]
struct Keys(Arc<Mutex<Vec<Values>>>);

impl Resource for Keys {
    fn slug(&self) -> &str {
        "keys"
    }

    fn label(&self) -> &str {
        "Keys"
    }

    fn noun(&self) -> (&str, &str) {
        ("key", "keys")
    }

    fn capability(&self, _: Action<'_>) -> &str {
        "access_admin"
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("name", "Name")]
    }

    async fn fields(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
        Ok(vec![
            Field::text("name", "Name").required().max(20),
            Field::select("plan", "Plan", [("free", "Free"), ("pro", "Pro")]).required(),
            Field::password("secret", "Secret"),
            Field::checkbox("active", "Active"),
            Field::textarea("note", "Note").help("Shown to nobody."),
        ])
    }

    fn creatable(&self) -> bool {
        true
    }

    fn editable(&self) -> bool {
        true
    }

    async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
        let records = self.0.lock().unwrap();
        let rows = records
            .iter()
            .enumerate()
            .map(|(index, record)| Row::new(index).cell("name", &record["name"]))
            .collect();

        Ok(Listing {
            rows,
            total: records.len() as u64,
        })
    }

    /// Hands back everything it holds, the secret and an internal value included: the admin is
    /// what keeps those from the browser.
    async fn find(&self, _: &Request, id: &str) -> laravel::Result<Option<Values>> {
        let records = self.0.lock().unwrap();
        let record = id.parse::<usize>().ok().and_then(|index| records.get(index));

        Ok(record.map(|record| {
            let mut found = record.clone();
            found.insert("internal".to_owned(), "never shown".to_owned());
            found
        }))
    }

    async fn create(&self, _: &Request, values: &Values) -> laravel::Result<Result<String, Invalid>> {
        if values["name"] == "taken" {
            return Ok(Err(Invalid::field("name", "That name is taken.")));
        }
        if values["name"] == "framework" {
            return Err(InvalidInput::new().with("name", "The framework's own refusal.").into());
        }
        let mut records = self.0.lock().unwrap();
        records.push(values.clone());

        Ok(Ok((records.len() - 1).to_string()))
    }

    async fn update(&self, _: &Request, id: &str, values: &Values) -> laravel::Result<Option<Result<(), Invalid>>> {
        let mut records = self.0.lock().unwrap();
        let Some(record) = id.parse::<usize>().ok().and_then(|index| records.get_mut(index)) else {
            return Ok(None);
        };
        let secret = record["secret"].clone();
        *record = values.clone();
        if values["secret"].is_empty() {
            record.insert("secret".to_owned(), secret);
        }

        Ok(Some(Ok(())))
    }
}

fn with_keys() -> (Application, Keys) {
    let keys = Keys::default();
    let registered = keys.clone();
    let app = bare()
        .with_services(move |app| {
            app.admin().resource(registered.clone());
        })
        .create();

    (app, keys)
}

fn app_with_keys() -> Application {
    with_keys().0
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

async fn visit(app: &Application, session: &TestResponse, path: &str) -> Value {
    let version = admin_version(app).await;
    let response = app
        .get(path)
        .header("x-inertia", "true")
        .header("x-inertia-version", &version)
        .with_cookies_from(session)
        .await;
    response.assert_ok();

    response.json()
}

const SECRET: &str = "sk-live-not-for-browsers";

/// A password as the admin's page sends it: a JSON string, quotes and all, so that the
/// framework's trimming of every string it reads leaves the password's own spaces alone. An
/// empty one is sent empty.
fn typed(password: &str) -> String {
    if password.is_empty() {
        String::new()
    } else {
        serde_json::to_string(password).unwrap()
    }
}

fn key_form(name: &str, plan: &str, secret: &str) -> Vec<(&'static str, String)> {
    vec![
        ("values[name]", name.to_owned()),
        ("values[plan]", plan.to_owned()),
        ("values[secret]", typed(secret)),
        ("values[active]", "1".to_owned()),
        ("values[note]", "line one\nline two".to_owned()),
        ("values[internal]", "set by the browser".to_owned()),
    ]
}

#[laravel::test(app = app_with_keys)]
async fn a_record_is_added_edited_and_its_password_never_shown(app: Application) -> laravel::Result<()> {
    let session = sign_in(&app).await?;

    let blank = visit(&app, &session, "/admin/keys/new").await;
    assert_eq!(blank["props"]["fields"][1]["type"], "select");
    assert_eq!(
        blank["props"]["fields"][1]["options"],
        serde_json::json!([["free", "Free"], ["pro", "Pro"]])
    );
    assert_eq!(blank["props"]["fields"][4]["help"], "Shown to nobody.");
    assert_eq!(blank["props"]["values"]["active"], "");

    let added = app
        .post("/admin/keys")
        .with_cookies_from(&session)
        .form(key_form("First", "pro", SECRET))
        .await;
    added.assert_redirect_to("/admin/keys");
    let list = visit(&app, &added, "/admin/keys").await;
    assert_eq!(list["props"]["admin"]["notice"]["message"], "Key added.");
    assert_eq!(list["props"]["rows"][0]["cells"]["name"], "First");

    let shown = app
        .get("/admin/keys/0/edit")
        .header("x-inertia", "true")
        .header("x-inertia-version", admin_version(&app).await)
        .with_cookies_from(&session)
        .await;
    shown.assert_ok();
    assert_eq!(
        shown.json()["props"]["values"],
        serde_json::json!({ "name": "First", "plan": "pro", "secret": "", "active": "1", "note": "line one\nline two" }),
        "only the resource's fields, and the password empty"
    );
    assert!(!shown.text().contains(SECRET));
    assert!(!shown.text().contains("never shown"));
    assert!(!shown.text().contains("set by the browser"));

    // An empty password field reaches the resource empty, and it keeps what it had.
    let mut changed = key_form("Renamed", "free", "");
    changed.retain(|(key, _)| *key != "values[active]");
    let saved = app
        .put("/admin/keys/0/edit")
        .with_cookies_from(&session)
        .form(changed)
        .await;
    saved.assert_redirect_to("/admin/keys/0/edit");
    let after = visit(&app, &saved, "/admin/keys/0/edit").await;
    assert_eq!(after["props"]["admin"]["notice"]["message"], "Key updated.");
    assert_eq!(after["props"]["values"]["name"], "Renamed");
    assert_eq!(
        after["props"]["values"]["active"], "",
        "an unticked box is sent as nothing"
    );

    // A form says what it showed when it was drawn. The one drawn before that save shows the
    // record as it was: saved now, it would undo the save, so nothing of it is taken.
    let drawn = shown.json()["props"]["seen"]
        .as_str()
        .expect("a form says what it shows")
        .to_owned();
    let mut stale = key_form("First again", "pro", "");
    stale.push(("seen", drawn.clone()));
    let refused = app
        .put("/admin/keys/0/edit")
        .with_cookies_from(&session)
        .form(stale)
        .await;
    refused.assert_redirect_to("/admin/keys/0/edit");
    let now = visit(&app, &refused, "/admin/keys/0/edit").await;
    assert_eq!(
        now["props"]["admin"]["notice"],
        serde_json::json!({
            "kind": "error",
            "message": "Somebody else saved this key after you opened it, so yours isn't saved yet.",
        })
    );
    assert_eq!(
        now["props"]["values"]["name"], "Renamed",
        "nothing of the old form was saved"
    );
    // By this the open page knows that what was typed goes on in the form as it is now.
    assert_eq!(now["props"]["errors"], serde_json::json!({ "_stale": "" }));
    // The form as it is now says something else, and its save is taken.
    let fresh = now["props"]["seen"].as_str().unwrap().to_owned();
    assert_ne!(fresh, drawn);
    let mut again = key_form("Renamed", "free", "");
    again.retain(|(key, _)| *key != "values[active]");
    again.push(("seen", fresh));
    let taken = app
        .put("/admin/keys/0/edit")
        .with_cookies_from(&session)
        .form(again)
        .await;
    taken.assert_redirect_to("/admin/keys/0/edit");
    let after = visit(&app, &taken, "/admin/keys/0/edit").await;
    assert_eq!(after["props"]["admin"]["notice"]["message"], "Key updated.");

    Ok(())
}

#[laravel::test]
async fn what_a_resource_is_given_is_what_its_fields_allow() -> laravel::Result<()> {
    let (app, keys) = with_keys();
    app.scope(async || {
        let session = sign_in(&app).await?;

        app.post("/admin/keys")
            .with_cookies_from(&session)
            .form(key_form("  Spaced  ", "pro", SECRET))
            .await
            .assert_redirect_to("/admin/keys");
        let stored = keys.0.lock().unwrap()[0].clone();
        assert_eq!(
            stored.keys().collect::<Vec<_>>(),
            ["active", "name", "note", "plan", "secret"],
            "no key but the resource's own fields"
        );
        assert_eq!(stored["name"], "Spaced");
        assert_eq!(stored["secret"], SECRET);

        // A password is the one value that keeps its spaces, through the framework's trimming.
        app.post("/admin/keys")
            .with_cookies_from(&session)
            .form(key_form("Padded", "pro", "  two spaces each side  "))
            .await
            .assert_redirect_to("/admin/keys");
        assert_eq!(keys.0.lock().unwrap()[1]["secret"], "  two spaces each side  ");
        // Sent bare, it would have been trimmed on the way, so it isn't taken at all.
        let mut bare_secret = key_form("Bare", "pro", "");
        bare_secret.retain(|(key, _)| *key != "values[secret]");
        bare_secret.push(("values[secret]", "  not as the page sends it  ".to_owned()));
        let refused = app
            .post("/admin/keys")
            .with_cookies_from(&session)
            .form(bare_secret)
            .await;
        refused.assert_redirect_to("/admin/keys/new");
        let page = visit(&app, &refused, "/admin/keys/new").await;
        assert_eq!(
            page["props"]["errors"].as_object().unwrap().keys().collect::<Vec<_>>(),
            ["secret"]
        );
        keys.0.lock().unwrap().truncate(1);

        for (form, field) in [
            (key_form("", "pro", SECRET), "name"),
            (key_form("A name of more than twenty characters", "pro", SECRET), "name"),
            (key_form("Second", "enterprise", SECRET), "plan"),
            (key_form("Second", "", SECRET), "plan"),
            (key_form("Second", "pro", ""), "secret"),
            (key_form("taken", "pro", SECRET), "name"),
            (key_form("framework", "pro", SECRET), "name"),
            // A line break or a NUL inside a password, and a name that reads as another.
            (key_form("Second", "pro", "two\nlines"), "secret"),
            (key_form("Second", "pro", "cut\u{0}short"), "secret"),
            (key_form("Seco\u{202E}nd", "pro", SECRET), "name"),
            (key_form("Seco\u{2028}nd", "pro", SECRET), "name"),
        ] {
            let refused = app
                .post("/admin/keys")
                .with_cookies_from(&session)
                .form(form.clone())
                .await;
            refused.assert_redirect_to("/admin/keys/new");
            refused.assert_session_missing("_old_input");
            let page = visit(&app, &refused, "/admin/keys/new").await;
            let errors = page["props"]["errors"].as_object().expect("the page has errors");
            assert_eq!(errors.keys().collect::<Vec<_>>(), [field], "{form:?}");
            assert!(!page.to_string().contains(SECRET));
        }
        assert_eq!(keys.0.lock().unwrap().len(), 1, "nothing else was added");

        Ok(())
    })
    .await
}

#[laravel::test(app = app_with_keys)]
async fn a_resource_without_the_screens_does_not_answer_for_them(app: Application) -> laravel::Result<()> {
    let session = sign_in(&app).await?;
    let form = [("values[name]", "x")];

    // The host's accounts list has no fields, so it has neither screen.
    let list = visit(&app, &session, "/admin/accounts").await;
    assert_eq!(list["props"]["resource"]["creatable"], false);
    assert_eq!(list["props"]["resource"]["editable"], false);
    app.get("/admin/accounts/new")
        .with_cookies_from(&session)
        .await
        .assert_not_found();
    app.get("/admin/accounts/1/edit")
        .with_cookies_from(&session)
        .await
        .assert_not_found();
    app.post("/admin/accounts")
        .with_cookies_from(&session)
        .form(form)
        .await
        .assert_not_found();
    app.put("/admin/accounts/1/edit")
        .with_cookies_from(&session)
        .form(form)
        .await
        .assert_not_found();

    // A record that isn't there, and a resource that isn't there.
    app.get("/admin/keys/7/edit")
        .with_cookies_from(&session)
        .await
        .assert_not_found();
    app.put("/admin/keys/7/edit")
        .with_cookies_from(&session)
        .form(form)
        .await
        .assert_not_found();
    app.get("/admin/nothing/new")
        .with_cookies_from(&session)
        .await
        .assert_not_found();
    app.post("/admin/nothing")
        .with_cookies_from(&session)
        .form(form)
        .await
        .assert_not_found();

    Ok(())
}

/// Records under any id at all: whatever the admin passes on is found, and saved.
#[derive(Default, Clone)]
struct Things {
    found: Arc<Mutex<Vec<String>>>,
    saved: Arc<Mutex<Vec<(String, Values)>>>,
}

impl Resource for Things {
    fn slug(&self) -> &str {
        "things"
    }

    fn label(&self) -> &str {
        "Things"
    }

    fn capability(&self, _: Action<'_>) -> &str {
        "access_admin"
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("name", "Name")]
    }

    async fn fields(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
        Ok(vec![
            Field::text("name", "Name"),
            Field::text("locked", "Locked").disabled(),
            Field::checkbox("frozen", "Frozen").disabled(),
        ])
    }

    fn editable(&self) -> bool {
        true
    }

    async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
        Ok(Listing::default())
    }

    async fn find(&self, _: &Request, id: &str) -> laravel::Result<Option<Values>> {
        self.found.lock().unwrap().push(id.to_owned());

        Ok(Some(Values::from([
            ("name".to_owned(), id.to_owned()),
            ("locked".to_owned(), "as stored".to_owned()),
        ])))
    }

    async fn update(&self, _: &Request, id: &str, values: &Values) -> laravel::Result<Option<Result<(), Invalid>>> {
        self.saved.lock().unwrap().push((id.to_owned(), values.clone()));

        Ok(Some(Ok(())))
    }
}

fn with_things() -> (Application, Things) {
    let things = Things::default();
    let registered = things.clone();
    let app = bare()
        .with_services(move |app| {
            app.admin().resource(registered.clone());
        })
        .create();

    (app, things)
}

#[laravel::test]
async fn an_id_longer_than_an_id_never_reaches_the_resource() -> laravel::Result<()> {
    let (app, things) = with_things();
    app.scope(async || {
        let session = sign_in(&app).await?;
        let form = [("values[name]", "x")];
        let (longest, too_long) = ("9".repeat(191), "9".repeat(192));

        app.get(format!("/admin/things/{longest}/edit"))
            .with_cookies_from(&session)
            .await
            .assert_ok();
        app.put(format!("/admin/things/{longest}/edit"))
            .with_cookies_from(&session)
            .form(form)
            .await
            .assert_redirect_to(format!("/admin/things/{longest}/edit"));
        assert_eq!(things.saved.lock().unwrap().len(), 1);
        let asked = things.found.lock().unwrap().len();

        app.get(format!("/admin/things/{too_long}/edit"))
            .with_cookies_from(&session)
            .await
            .assert_not_found();
        app.put(format!("/admin/things/{too_long}/edit"))
            .with_cookies_from(&session)
            .form(form)
            .await
            .assert_not_found();
        assert_eq!(things.found.lock().unwrap().len(), asked, "the resource was not asked");
        assert_eq!(things.saved.lock().unwrap().len(), 1, "and nothing was saved");

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_saved_record_is_shown_again_under_its_own_id() -> laravel::Result<()> {
    let (app, things) = with_things();
    app.scope(async || {
        let session = sign_in(&app).await?;

        // A space is `%20` in the address. As `+` it would name the record `n+3`.
        for (address, id) in [
            ("/admin/things/n%203/edit", "n 3"),
            ("/admin/things/n%2B3/edit", "n+3"),
            ("/admin/things/a%2Fb%3Fc%23d/edit", "a/b?c#d"),
            ("/admin/things/%C3%A9/edit", "é"),
            ("/admin/things/a-b_c.d~e/edit", "a-b_c.d~e"),
        ] {
            let saved = app
                .put(address)
                .with_cookies_from(&session)
                .form([("values[name]", "x")])
                .await;
            saved.assert_redirect_to(address);
            assert_eq!(things.saved.lock().unwrap().last().unwrap().0, id);
            let shown = visit(&app, &saved, address).await;
            assert_eq!(shown["props"]["id"], id);
            assert_eq!(shown["props"]["values"]["name"], id);
            assert_eq!(things.found.lock().unwrap().last().unwrap(), id);
        }

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_disabled_field_is_shown_and_what_the_browser_sends_for_it_is_dropped() -> laravel::Result<()> {
    let (app, things) = with_things();
    app.scope(async || {
        let session = sign_in(&app).await?;

        let shown = visit(&app, &session, "/admin/things/7/edit").await;
        assert_eq!(shown["props"]["values"]["locked"], "as stored");
        app.put("/admin/things/7/edit")
            .with_cookies_from(&session)
            .form([
                ("values[name]", "Renamed"),
                ("values[locked]", "set by the browser"),
                ("values[frozen]", "1"),
            ])
            .await
            .assert_redirect_to("/admin/things/7/edit");
        let (_, values) = things.saved.lock().unwrap().last().unwrap().clone();
        assert_eq!(values["name"], "Renamed");
        // A disabled field is handed on under no key: not what the browser sent, and not an
        // empty value either, which a resource that writes back what it is handed would store
        // over what it holds.
        assert!(!values.contains_key("locked"), "{values:?}");
        assert!(!values.contains_key("frozen"), "{values:?}");
        let mut record = Values::from([
            ("name".to_owned(), "Thing 7".to_owned()),
            ("locked".to_owned(), "as stored".to_owned()),
        ]);
        record.extend(values);
        assert_eq!(record["name"], "Renamed");
        assert_eq!(record["locked"], "as stored", "what the record held stays");

        Ok(())
    })
    .await
}

/// Notes, where seeing the list, adding and editing each take a capability of their own.
#[derive(Default, Clone)]
struct Notes(Arc<Mutex<Vec<Values>>>);

impl Resource for Notes {
    fn slug(&self) -> &str {
        "notes"
    }

    fn label(&self) -> &str {
        "Notes"
    }

    fn noun(&self) -> (&str, &str) {
        ("note", "notes")
    }

    fn capability(&self, action: Action<'_>) -> &str {
        match action {
            Action::Create => "create_notes",
            Action::Edit => "edit_notes",
            _ => "list_notes",
        }
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("name", "Name")]
    }

    async fn fields(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
        Ok(vec![Field::text("name", "Name").required()])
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
        let records = self.0.lock().unwrap();

        Ok(id
            .strip_prefix("n ")
            .and_then(|index| index.parse::<usize>().ok())
            .and_then(|index| records.get(index).cloned()))
    }

    /// Ids with a space in them, so the way back to a new record has something to encode.
    async fn create(&self, _: &Request, values: &Values) -> laravel::Result<Result<String, Invalid>> {
        let mut records = self.0.lock().unwrap();
        records.push(values.clone());

        Ok(Ok(format!("n {}", records.len() - 1)))
    }

    async fn update(&self, _: &Request, id: &str, values: &Values) -> laravel::Result<Option<Result<(), Invalid>>> {
        let mut records = self.0.lock().unwrap();
        let index = id.strip_prefix("n ").and_then(|index| index.parse::<usize>().ok());
        let Some(record) = index.and_then(|index| records.get_mut(index)) else {
            return Ok(None);
        };
        *record = values.clone();

        Ok(Some(Ok(())))
    }
}

fn with_notes() -> (Application, Notes) {
    let notes = Notes::default();
    let registered = notes.clone();
    let app = bare()
        .with_services(move |app| {
            for (name, label) in [
                ("list_notes", "See notes"),
                ("create_notes", "Add notes"),
                ("edit_notes", "Edit notes"),
            ] {
                app.admin().capability(name, label);
            }
            app.admin().resource(registered.clone());
        })
        .create();

    (app, notes)
}

/// Makes an account with the role `role`, and signs it in.
async fn enter_as(app: &Application, name: &str, role: &str) -> laravel::Result<TestResponse> {
    let account = account_as(name, role).await?;
    let entered = app
        .post("/admin/login")
        .form([("email", account.email.as_str()), ("password", PASSWORD)])
        .await;
    entered.assert_redirect_to("/admin");

    Ok(entered)
}

/// Each door of a resource's screens asks the capability of what it does, on the door itself:
/// the screen that adds and the add, the screen that edits and the save. Someone who holds
/// every other capability of the resource is refused at each, and nothing is added or changed.
#[laravel::test]
async fn each_door_of_a_form_asks_the_capability_of_what_it_does() -> laravel::Result<()> {
    let (app, notes) = with_notes();
    app.scope(async || {
        role_with("no-adding", &["access_admin", "list_notes", "edit_notes"]).await?;
        role_with("no-editing", &["access_admin", "list_notes", "create_notes"]).await?;
        role_with("all", &["access_admin", "list_notes", "create_notes", "edit_notes"]).await?;
        let (all, no_adding, no_editing) = (
            enter_as(&app, "Al", "all").await?,
            enter_as(&app, "Noa", "no-adding").await?,
            enter_as(&app, "Ned", "no-editing").await?,
        );
        let kept = || notes.0.lock().unwrap().clone();
        let named = |name: &str| [("values[name]", name.to_owned())];
        // One note, by someone who may do everything.
        app.post("/admin/notes")
            .with_cookies_from(&all)
            .form(named("First"))
            .await
            .assert_redirect_to("/admin/notes");
        let before = kept();
        assert_eq!(before.len(), 1);
        let edit = "/admin/notes/n%200/edit";

        // Adding: the screen and the add.
        app.get("/admin/notes/new")
            .with_cookies_from(&no_adding)
            .await
            .assert_forbidden();
        app.post("/admin/notes")
            .with_cookies_from(&no_adding)
            .form(named("Not theirs to add"))
            .await
            .assert_forbidden();
        assert_eq!(kept(), before, "someone who may not add added nothing");
        // Editing: the screen and the save.
        app.get(edit).with_cookies_from(&no_editing).await.assert_forbidden();
        app.put(edit)
            .with_cookies_from(&no_editing)
            .form(named("Not theirs to change"))
            .await
            .assert_forbidden();
        assert_eq!(kept(), before, "someone who may not edit changed nothing");
        // Each of them is let through the doors that are theirs: the refusals above were the
        // doors' own, and not the admin's to everyone.
        app.get(edit).with_cookies_from(&no_adding).await.assert_ok();
        app.put(edit)
            .with_cookies_from(&no_adding)
            .form(named("Changed"))
            .await
            .assert_redirect_to(edit);
        assert_eq!(kept()[0]["name"], "Changed");
        app.get("/admin/notes/new")
            .with_cookies_from(&no_editing)
            .await
            .assert_ok();
        app.post("/admin/notes")
            .with_cookies_from(&no_editing)
            .form(named("Second"))
            .await
            .assert_redirect_to("/admin/notes");
        assert_eq!(kept().len(), 2);

        Ok(())
    })
    .await
}

/// What a field starts with on the add screen, and what a password field was given to start
/// with by whatever way.
const SUGGESTED: &str = "suggested-password-marker";
const STARTS_AS: &str = "starts-as-marker";

/// Tokens: a label that starts with something, and two secrets someone tried to start with one.
#[derive(Default, Clone)]
struct Tokens;

impl Resource for Tokens {
    fn slug(&self) -> &str {
        "tokens"
    }

    fn label(&self) -> &str {
        "Tokens"
    }

    fn capability(&self, _: Action<'_>) -> &str {
        "access_admin"
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("label", "Label")]
    }

    async fn fields(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
        // Written straight into the field, past the method that would leave it out.
        let mut pin = Field::password("pin", "PIN").optional();
        pin.initial = SUGGESTED.to_owned();

        Ok(vec![
            Field::text("label", "Label").initial(STARTS_AS),
            Field::password("secret", "Secret").optional().initial(SUGGESTED),
            pin,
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

    async fn find(&self, _: &Request, _: &str) -> laravel::Result<Option<Values>> {
        Ok(Some(Values::from([
            ("label".to_owned(), "Kept".to_owned()),
            ("secret".to_owned(), "stored-secret-marker".to_owned()),
            ("pin".to_owned(), "stored-pin-marker".to_owned()),
        ])))
    }
}

fn app_with_tokens() -> Application {
    bare()
        .with_services(|app| {
            app.admin().resource(Tokens);
        })
        .create()
}

/// A password's value reaches a browser in no form: not what is stored, and not a value the
/// resource gave its field to start with. What any other field starts with is its value on
/// the add screen, and is sent with nothing else: an edit screen carries none of it.
#[laravel::test(app = app_with_tokens)]
async fn what_a_field_starts_with_is_sent_as_its_value_on_the_add_screen_and_a_passwords_never(
    app: Application,
) -> laravel::Result<()> {
    let session = sign_in(&app).await?;

    let adding = visit(&app, &session, "/admin/tokens/new").await;
    assert_eq!(adding["props"]["values"]["label"], STARTS_AS);
    assert_eq!(adding["props"]["values"]["secret"], "");
    assert_eq!(adding["props"]["values"]["pin"], "");
    let editing = visit(&app, &session, "/admin/tokens/1/edit").await;
    assert_eq!(editing["props"]["values"]["label"], "Kept");
    assert_eq!(editing["props"]["values"]["secret"], "");
    assert_eq!(editing["props"]["values"]["pin"], "");
    for page in [&adding, &editing] {
        for field in page["props"]["fields"].as_array().expect("the form has fields") {
            assert!(field.get("initial").is_none(), "{field}");
        }
    }
    // Nowhere in what was sent, as the page's data or as the document a browser loads first.
    for path in ["/admin/tokens/new", "/admin/tokens/1/edit"] {
        let document = app.get(path).with_cookies_from(&session).await;
        document.assert_ok();
        let sent = [document.text(), visit(&app, &session, path).await.to_string()].concat();
        for marker in [SUGGESTED, "stored-secret-marker", "stored-pin-marker"] {
            assert!(!sent.contains(marker), "{path} carries {marker}");
        }
        assert_eq!(sent.contains(STARTS_AS), path.ends_with("/new"), "{path}");
    }

    Ok(())
}

fn app_with_notes() -> Application {
    bare()
        .with_services(|app| {
            for (name, label) in [
                ("list_notes", "See notes"),
                ("create_notes", "Add notes"),
                ("edit_notes", "Edit notes"),
            ] {
                app.admin().capability(name, label);
            }
            app.admin().resource(Notes::default());
        })
        .create()
}

/// After adding, a person is sent to a page they may see, where the message has a place.
#[laravel::test(app = app_with_notes)]
async fn someone_who_may_add_is_sent_where_they_are_let_in(app: Application) -> laravel::Result<()> {
    role_with("adder", &["access_admin", "create_notes"]).await?;
    role_with("writer", &["access_admin", "create_notes", "edit_notes"]).await?;
    role_with("keeper", &["access_admin", "create_notes", "edit_notes", "list_notes"]).await?;
    for (name, role) in [("Ivy", "adder"), ("Wes", "writer"), ("Kit", "keeper")] {
        account_as(name, role).await?;
    }
    let form = [("values[name]", "A note")];

    // Only adding: back to the add form, not to a list that would refuse them.
    let ivy = enter(&app, "Ivy").await;
    app.get("/admin/notes").with_cookies_from(&ivy).await.assert_forbidden();
    let added = app.post("/admin/notes").with_cookies_from(&ivy).form(form).await;
    added.assert_redirect_to("/admin/notes/new");
    let page = inertia(&app, &added, "/admin/notes/new").await;
    assert_eq!(page["props"]["admin"]["notice"]["message"], "Note added.");

    // Adding and editing: to the new record's edit screen, its id encoded for a path.
    let wes = enter(&app, "Wes").await;
    let added = app.post("/admin/notes").with_cookies_from(&wes).form(form).await;
    added.assert_redirect_to("/admin/notes/n%201/edit");
    let page = inertia(&app, &added, "/admin/notes/n%201/edit").await;
    assert_eq!(page["props"]["admin"]["notice"]["message"], "Note added.");
    assert_eq!(page["props"]["values"]["name"], "A note");

    // Seeing the list as well: to the list, as before.
    let kit = enter(&app, "Kit").await;
    app.post("/admin/notes")
        .with_cookies_from(&kit)
        .form(form)
        .await
        .assert_redirect_to("/admin/notes");

    Ok(())
}

/// A resource whose form has a field named `0`.
struct Misnamed(&'static str, Arc<Mutex<usize>>);

impl Resource for Misnamed {
    fn slug(&self) -> &str {
        "misnamed"
    }

    fn label(&self) -> &str {
        "Misnamed"
    }

    fn capability(&self, _: Action<'_>) -> &str {
        "access_admin"
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("name", "Name")]
    }

    async fn fields(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
        Ok(vec![Field::text("name", "Name"), Field::text(self.0, "Odd")])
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

    async fn find(&self, _: &Request, _: &str) -> laravel::Result<Option<Values>> {
        Ok(Some(Values::new()))
    }

    async fn create(&self, _: &Request, _: &Values) -> laravel::Result<Result<String, Invalid>> {
        *self.1.lock().unwrap() += 1;

        Ok(Ok("1".to_owned()))
    }

    async fn update(&self, _: &Request, _: &str, _: &Values) -> laravel::Result<Option<Result<(), Invalid>>> {
        *self.1.lock().unwrap() += 1;

        Ok(Some(Ok(())))
    }
}

/// A field's name is a name in the page's own objects, where some names mean something else.
#[laravel::test]
async fn a_field_whose_name_is_not_plain_fails_loudly_and_reaches_nothing() -> laravel::Result<()> {
    for key in [
        "__proto__",
        "constructor",
        "Name",
        "a-b",
        "a b",
        "",
        "values[name]",
        "9lives",
    ] {
        let written = Arc::new(Mutex::new(0));
        let counted = Arc::clone(&written);
        let app = bare()
            .with_services(move |app| {
                app.admin().resource(Misnamed(key, Arc::clone(&counted)));
            })
            .create();
        app.scope(async || {
            let session = sign_in(&app).await?;
            let form = [("values[name]", "x")];

            for response in [
                app.get("/admin/misnamed/new").with_cookies_from(&session).await,
                app.get("/admin/misnamed/1/edit").with_cookies_from(&session).await,
                app.post("/admin/misnamed").with_cookies_from(&session).form(form).await,
                app.put("/admin/misnamed/1/edit")
                    .with_cookies_from(&session)
                    .form(form)
                    .await,
            ] {
                assert_eq!(response.status().as_u16(), 500, "`{key}`");
            }
            assert_eq!(*written.lock().unwrap(), 0, "`{key}`: nothing was written");

            Ok::<(), laravel::Error>(())
        })
        .await?;
    }

    Ok(())
}

/// What was typed into a form is in the open page alone. So a save of a record that is gone, or that somebody may not change any
/// more, is answered with words for that page in place of the page of an error, and nothing is saved.
#[laravel::test]
async fn a_record_that_can_not_be_saved_any_more_leaves_the_open_form_as_it_stands() -> laravel::Result<()> {
    let (app, notes) = with_notes();
    app.scope(async || {
        role_with("no-editing", &["access_admin", "list_notes", "create_notes"]).await?;
        role_with("all", &["access_admin", "list_notes", "create_notes", "edit_notes"]).await?;
        let (all, no_editing) = (
            enter_as(&app, "Al", "all").await?,
            enter_as(&app, "Ned", "no-editing").await?,
        );
        let named = [("values[name]", "First")];
        app.post("/admin/notes")
            .with_cookies_from(&all)
            .form(named)
            .await
            .assert_redirect_to("/admin/notes");
        let version = admin_version(&app).await;
        let saves = async |session: &TestResponse, header: (&'static str, &str)| {
            app.put("/admin/notes/n%200/edit")
                .header(header.0, header.1)
                .header("x-inertia-version", &version)
                .with_cookies_from(session)
                .form([("values[name]", "Changed")])
                .await
        };
        let before = notes.0.lock().unwrap().clone();
        for (session, status, why) in [
            (&no_editing, 403, "isn't yours to change"),
            // Somebody else deleted it.
            (&all, 404, "isn't there"),
        ] {
            if status == 404 {
                notes.0.lock().unwrap().clear();
            }
            let typed = " What you typed is still here: copy it before you leave this page.";
            // A program has no page that holds what was typed.
            for (reads, more) in [(("x-inertia", "true"), typed), (("accept", "application/json"), "")] {
                let answer = saves(session, reads).await;
                answer.assert_status(status);
                assert_eq!(answer.header("x-inertia"), None, "{reads:?}");
                assert_eq!(
                    answer.json(),
                    serde_json::json!({
                        "message": format!("This note {why} any more, so nothing was saved.{more}"),
                        "nothing_changed": true,
                    })
                );
            }
            // Whoever has no page of the admin's open gets the page of an error.
            let answer = saves(session, ("accept", "text/html")).await;
            answer.assert_status(status);
            assert!(answer.text().contains("<!DOCTYPE html>"), "{}", answer.text());
            if status == 403 {
                assert_eq!(*notes.0.lock().unwrap(), before);
            }
        }
        assert!(notes.0.lock().unwrap().is_empty());
        // A form that there never was has nobody's words.
        let nowhere = app
            .put(format!("/admin/notes/{}/edit", "n".repeat(1_000)))
            .header("x-inertia", "true")
            .header("x-inertia-version", &version)
            .with_cookies_from(&all)
            .form(named)
            .await;
        nowhere.assert_status(404);
        assert!(!nowhere.text().contains("any more"), "{}", nowhere.text());

        Ok(())
    })
    .await
}

/// One card: a name everyone is shown, a PIN nobody is, and a limit that only some are. Its
/// `find` hands back all three, as a resource that reads a whole row does.
#[derive(Clone)]
struct Cards {
    card: Arc<Mutex<Values>>,
    /// Whether the person asking is given the limit's field.
    shows_limit: Arc<AtomicBool>,
    /// Someone else's change, landing between the admin's look at the card and this resource's.
    changed_meanwhile: Arc<AtomicBool>,
    /// What each save was handed as "what the form showed".
    handed: Arc<Mutex<Vec<Option<String>>>>,
}

impl Cards {
    fn new() -> Self {
        let card = [("name", "Gold"), ("pin", "4821"), ("limit", "5000")];

        Self {
            card: Arc::new(Mutex::new(
                card.into_iter()
                    .map(|(key, value)| (key.to_owned(), value.to_owned()))
                    .collect(),
            )),
            shows_limit: Arc::default(),
            changed_meanwhile: Arc::default(),
            handed: Arc::default(),
        }
    }

    fn set(&self, key: &str, value: &str) {
        self.card.lock().unwrap().insert(key.to_owned(), value.to_owned());
    }

    fn holds(&self, key: &str) -> String {
        self.card.lock().unwrap()[key].clone()
    }
}

impl Resource for Cards {
    fn slug(&self) -> &str {
        "cards"
    }

    fn label(&self) -> &str {
        "Cards"
    }

    fn noun(&self) -> (&str, &str) {
        ("card", "cards")
    }

    fn capability(&self, _: Action<'_>) -> &str {
        "access_admin"
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("name", "Name")]
    }

    async fn fields(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
        let mut fields = vec![Field::text("name", "Name").required(), Field::password("pin", "PIN")];
        if self.shows_limit.load(Ordering::SeqCst) {
            fields.push(Field::text("limit", "Limit"));
        }

        Ok(fields)
    }

    fn editable(&self) -> bool {
        true
    }

    async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
        Ok(Listing::default())
    }

    async fn find(&self, _: &Request, _: &str) -> laravel::Result<Option<Values>> {
        Ok(Some(self.card.lock().unwrap().clone()))
    }

    /// Looks at the card again once it holds it, as the README says a resource may.
    async fn update(
        &self,
        request: &Request,
        id: &str,
        values: &Values,
    ) -> laravel::Result<Option<Result<(), Invalid>>> {
        let fields = self.fields(request, Some(id)).await?;
        let mut card = self.card.lock().unwrap();
        if self.changed_meanwhile.swap(false, Ordering::SeqCst) {
            card.insert("name".to_owned(), "Renamed by someone else".to_owned());
        }
        let handed = seen(request).map(str::to_owned);
        self.handed.lock().unwrap().push(handed.clone());
        if handed.is_some_and(|seen| seen != fingerprint(&shown(&fields, &card))) {
            return Ok(Some(Err(Invalid::stale())));
        }
        for (key, value) in values {
            if key != "pin" || !value.is_empty() {
                card.insert(key.clone(), value.clone());
            }
        }

        Ok(Some(Ok(())))
    }
}

fn with_cards() -> (Application, Cards) {
    let cards = Cards::new();
    let registered = cards.clone();
    let app = bare()
        .with_services(move |app| {
            app.admin().resource(registered.clone());
        })
        .create();

    (app, cards)
}

const CARD: &str = "/admin/cards/c1/edit";

/// Whoever has a form's fingerprint could try passwords against a mark they can make themselves.
#[laravel::test]
async fn the_mark_of_a_password_is_made_with_the_applications_key() -> laravel::Result<()> {
    let mut marks = Vec::new();
    for letter in ["A", "E", "A"] {
        let key = format!("base64:{}=", letter.repeat(43));
        let app = bare().with_env("APP_KEY", key).create();
        let mark = app.scope(async || {
            let found = Values::from([("pin".to_owned(), "4821".to_owned())]);

            shown(&[Field::password("pin", "PIN")], &found).remove("pin")
        });
        marks.push(mark.await.expect("a mark"));
    }
    assert_ne!(marks[0], marks[1]);
    assert_eq!(marks[0], marks[2]);

    Ok(())
}

/// What a form says it showed goes to the browser, where whoever has it can try values against
/// it for as long as they like. So it is made of what the page holds anyway: not of a field this person isn't
/// given, and of a password only as a mark that nobody can make without the application's key, and that is
/// too short to say which password it was.
#[laravel::test]
async fn what_a_form_says_it_showed_is_made_only_of_what_it_showed() -> laravel::Result<()> {
    let (app, cards) = with_cards();
    app.scope(async || {
        let session = sign_in(&app).await?;
        let page = async || {
            let page = visit(&app, &session, CARD).await;
            let values: Values = serde_json::from_value(page["props"]["values"].clone()).unwrap();

            (values, page["props"]["seen"].as_str().unwrap().to_owned())
        };

        // Shown the name only: the PIN's field is empty, the limit has none.
        let (values, without_limit) = page().await;
        assert_eq!(
            serde_json::json!(values),
            serde_json::json!({ "name": "Gold", "pin": "" })
        );
        // Nobody makes it from what the page holds and the right PIN.
        for pin in ["", "4821"] {
            let guessed: Values = [("name", "Gold"), ("pin", pin)]
                .map(|(key, value)| (key.to_owned(), value.to_owned()))
                .into();
            assert_ne!(without_limit, fingerprint(&guessed));
        }
        let field = [Field::password("pin", "PIN")];
        let marks: Vec<String> = ["4821", "0000", ""]
            .map(|pin| shown(&field, &[("pin".to_owned(), pin.to_owned())].into())["pin"].clone())
            .into();
        assert_eq!(marks.iter().map(String::len).collect::<Vec<_>>(), [4, 4, 0]);
        assert_ne!(marks[0], marks[1]);
        // It says nothing of the field it wasn't shown.
        cards.set("limit", "1");
        assert_eq!(page().await.1, without_limit);

        // Shown the limit too, it is made of the limit too.
        cards.shows_limit.store(true, Ordering::SeqCst);
        let (values, with_limit) = page().await;
        assert_eq!(
            serde_json::json!(values),
            serde_json::json!({ "name": "Gold", "pin": "", "limit": "1" })
        );
        assert_ne!(with_limit, without_limit);
        cards.set("limit", "2");
        assert_ne!(
            page().await.1,
            with_limit,
            "a change to what the form shows is still seen"
        );

        // A form drawn before the limit changed saves nothing, and neither does one drawn before somebody else set
        // another PIN, whether or not it sets one too.
        let stale = [
            ("values[name]", "Platinum"),
            ("values[pin]", ""),
            ("values[limit]", "1"),
            ("seen", &with_limit),
        ];
        app.put(CARD)
            .with_cookies_from(&session)
            .form(stale)
            .await
            .assert_redirect_to(CARD);
        assert_eq!(cards.holds("name"), "Gold");
        let old = page().await.1;
        cards.set("pin", "1234");
        let fresh = page().await.1;
        for (pin, drawn, name) in [("", &old, "Gold"), ("7777", &old, "Gold"), ("", &fresh, "Platinum")] {
            let form = [
                ("values[name]", "Platinum"),
                ("values[pin]", pin),
                ("values[limit]", "2"),
                ("seen", drawn),
            ];
            app.put(CARD)
                .with_cookies_from(&session)
                .form(form)
                .await
                .assert_redirect_to(CARD);
            assert_eq!((&*cards.holds("name"), &*cards.holds("pin")), (name, "1234"));
        }
        assert_eq!(
            cards.holds("pin"),
            "1234",
            "an empty password field keeps what there was"
        );

        Ok(())
    })
    .await
}

/// A resource that reads its record again under its own lock is handed what the form showed, and
/// its "this has changed" is answered as the admin's own is: nothing saved, the person told, and
/// the form drawn again as things are.
#[laravel::test]
async fn a_resource_that_looks_again_is_handed_what_the_form_showed() -> laravel::Result<()> {
    let (app, cards) = with_cards();
    app.scope(async || {
        let session = sign_in(&app).await?;
        let drawn = visit(&app, &session, CARD).await["props"]["seen"]
            .as_str()
            .unwrap()
            .to_owned();
        let form = |name: &'static str, seen: Option<&str>| {
            let mut form = vec![("values[name]", name.to_owned()), ("values[pin]", String::new())];
            form.extend(seen.map(|seen| ("seen", seen.to_owned())));

            form
        };

        // The card is as the form showed it when the admin looks, and changed when the resource does.
        cards.changed_meanwhile.store(true, Ordering::SeqCst);
        let refused = app
            .put(CARD)
            .with_cookies_from(&session)
            .form(form("Platinum", Some(&drawn)))
            .await;
        refused.assert_redirect_to(CARD);
        assert_eq!(*cards.handed.lock().unwrap(), [Some(drawn.clone())]);
        assert_eq!(cards.holds("name"), "Renamed by someone else");
        let now = visit(&app, &refused, CARD).await;
        assert_eq!(
            now["props"]["admin"]["notice"],
            serde_json::json!({
                "kind": "error",
                "message": "Somebody else saved this card after you opened it, so yours isn't saved yet.",
            })
        );
        assert_eq!(
            now["props"]["errors"],
            serde_json::json!({ "_stale": "" }),
            "it is no problem with a field"
        );
        assert_eq!(now["props"]["values"]["name"], "Renamed by someone else");

        // A save that doesn't say what it saw hands the resource nothing, and is taken as it is.
        app.put(CARD)
            .with_cookies_from(&session)
            .form(form("Platinum", None))
            .await
            .assert_redirect_to(CARD);
        assert_eq!(cards.handed.lock().unwrap().last(), Some(&None));
        assert_eq!(cards.holds("name"), "Platinum");
        // An empty one says nothing either, and is nothing to the resource: not an old form.
        app.put(CARD)
            .with_cookies_from(&session)
            .form(form("Titanium", Some("")))
            .await
            .assert_redirect_to(CARD);
        assert_eq!(cards.handed.lock().unwrap().last(), Some(&None));
        assert_eq!(cards.holds("name"), "Titanium");

        Ok(())
    })
    .await
}
