//! A resource's add and edit screens, with a resource that keeps its records in memory.

mod common;

use std::sync::{Arc, Mutex};

use common::*;
use laravel::prelude::Request;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use laravel::validation::InvalidInput;
use otwdesign_admin::{Action, Column, Field, Invalid, ListQuery, Listing, RegistersAdmin, Resource, Row, Values};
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

fn key_form<'a>(name: &'a str, plan: &'a str, secret: &'a str) -> Vec<(&'static str, &'a str)> {
    vec![
        ("values[name]", name),
        ("values[plan]", plan),
        ("values[secret]", secret),
        ("values[active]", "1"),
        ("values[note]", "line one\nline two"),
        ("values[internal]", "set by the browser"),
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

        for (form, field) in [
            (key_form("", "pro", SECRET), "name"),
            (key_form("A name of more than twenty characters", "pro", SECRET), "name"),
            (key_form("Second", "enterprise", SECRET), "plan"),
            (key_form("Second", "", SECRET), "plan"),
            (key_form("Second", "pro", ""), "secret"),
            (key_form("taken", "pro", SECRET), "name"),
            (key_form("framework", "pro", SECRET), "name"),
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
