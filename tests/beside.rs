//! The form that adds a record beside its list: who finds it there, where a save leads, and what
//! can't stand there. With a resource kept in memory.

mod common;

use std::sync::{Arc, Mutex};

use common::*;
use laravel::prelude::Request;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use otwdesign_admin::{
    Action, BulkAction, Column, Field, Filter, Invalid, ListQuery, Listing, Notice, RegistersAdmin, Resource, Row,
    Uploads, Values,
};
use serde_json::{Value, json};

const REFUSED: &str = "There is a jar with that name already.";

/// Jars: what each test needs of them is switched on.
#[derive(Clone, Default)]
struct Jars {
    kept: Arc<Mutex<Vec<String>>>,
    slug: &'static str,
    on_a_screen: bool,
    confirms: bool,
    uploads: bool,
    odd: Option<fn() -> Field>,
}

impl Resource for Jars {
    fn slug(&self) -> &str {
        self.slug
    }

    fn label(&self) -> &str {
        "Jars"
    }

    fn noun(&self) -> (&str, &str) {
        ("jar", "jars")
    }

    fn capability(&self, action: Action<'_>) -> &str {
        match action {
            Action::Create => "add_jars",
            Action::List => "see_jars",
            _ => "access_admin",
        }
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("name", "Name").sortable()]
    }

    fn searchable(&self) -> bool {
        true
    }

    fn per_page(&self) -> u64 {
        2
    }

    fn bulk_actions(&self) -> Vec<BulkAction> {
        vec![BulkAction::new("empty", "Empty")]
    }

    fn creatable(&self) -> bool {
        true
    }

    fn adds_beside_list(&self) -> bool {
        !self.on_a_screen
    }

    fn confirms_password(&self) -> bool {
        self.confirms
    }

    fn uploads(&self) -> Option<Uploads> {
        self.uploads.then(|| Uploads::new(1024))
    }

    async fn filters(&self, _: &Request) -> laravel::Result<Vec<Filter>> {
        Ok(vec![Filter::new("lid", "All lids", [("on", "On")])])
    }

    async fn fields(&self, _: &Request, id: Option<&str>) -> laravel::Result<Vec<Field>> {
        assert_eq!(id, None);
        let mut fields = vec![
            Field::text("name", "Name").required().max(10),
            Field::text("size", "Size").initial("small"),
            Field::password("lock", "Lock").initial("a secret"),
        ];
        fields.extend(self.odd.map(|odd| odd()));

        Ok(fields)
    }

    async fn list(&self, _: &Request, query: &ListQuery) -> laravel::Result<Listing> {
        let kept = self.kept.lock().unwrap();
        let found: Vec<&String> = kept
            .iter()
            .filter(|name| query.search.as_ref().is_none_or(|search| name.contains(search)))
            .collect();

        Ok(Listing {
            total: found.len() as u64,
            rows: found
                .into_iter()
                .enumerate()
                .skip(usize::try_from(query.offset()).unwrap())
                .take(2)
                .map(|(index, name)| Row::new(index).cell("name", name))
                .collect(),
        })
    }

    async fn create(&self, _: &Request, values: &Values) -> laravel::Result<Result<String, Invalid>> {
        let mut kept = self.kept.lock().unwrap();
        if kept.contains(&values["name"]) {
            return Ok(Err(Invalid::field("name", REFUSED)));
        }
        kept.push(values["name"].clone());

        Ok(Ok((kept.len() - 1).to_string()))
    }

    async fn bulk(&self, _: &Request, _: &str, _: &[String]) -> laravel::Result<Notice> {
        self.kept.lock().unwrap().clear();

        Ok(Notice::success("Emptied."))
    }
}

fn jars(slug: &'static str) -> Jars {
    Jars {
        slug,
        ..Jars::default()
    }
}

/// An admin with jars of every sort.
fn with_jars() -> Application {
    bare()
        .with_services(|app| {
            let admin = app.admin();
            admin.capability("add_jars", "Add jars");
            admin.capability("see_jars", "See jars");
            admin.resource(jars("jars"));
            admin.resource(Jars {
                on_a_screen: true,
                ..jars("screened")
            });
            admin.resource(Jars {
                confirms: true,
                ..jars("confirmed")
            });
            admin.resource(Jars {
                uploads: true,
                ..jars("uploaded")
            });
            admin.resource(Jars {
                odd: Some(|| Field::checklist("herbs", "Herbs", [("1", "Mint", 0)])),
                ..jars("boxed")
            });
            for (slug, odd) in [
                ("written", (|| Field::rich_text("label", "Label")) as fn() -> Field),
                ("pictured", || Field::attachment("picture", "Picture")),
                ("owned", || Field::lookup("owner", "Owner", [("1", "Ada")])),
            ] {
                admin.resource(Jars {
                    odd: Some(odd),
                    ..jars(slug)
                });
            }
        })
        .create()
}

async fn person(app: &Application, name: &str, capabilities: &[&str]) -> laravel::Result<TestResponse> {
    let role = name.to_lowercase();
    role_with(&role, &[&["access_admin"], capabilities].concat()).await?;
    account_as(name, &role).await?;

    Ok(enter(app, name).await)
}

async fn sent(app: &Application, session: &TestResponse, path: &str, name: &str) -> TestResponse {
    app.post(path)
        .with_cookies_from(session)
        .form([("values[name]", name), ("values[lock]", "\"shut\"")])
        .await
}

async fn props(app: &Application, session: &TestResponse, path: &str) -> Value {
    inertia(app, session, path).await["props"].clone()
}

#[laravel::test(app = with_jars)]
async fn the_form_stands_beside_the_list_for_whoever_may_add_and_see(app: Application) -> laravel::Result<()> {
    let ada = person(&app, "Ada", &["add_jars", "see_jars"]).await?;
    let lea = person(&app, "Lea", &["see_jars"]).await?;
    let abe = person(&app, "Abe", &["add_jars"]).await?;

    let list = props(&app, &ada, "/admin/jars").await;
    let keys: Vec<&str> = list["adding"]["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|field| field["key"].as_str().unwrap())
        .collect();
    assert_eq!(keys, ["name", "size", "lock"]);
    // As on a screen of its own, and no value of a password.
    assert_eq!(
        list["adding"]["values"],
        json!({ "name": "", "size": "small", "lock": "" })
    );
    assert_eq!(list["adding"].get("boxes"), None);
    // There is no other screen for a button to lead to.
    assert_eq!(list["resource"]["creatable"], false);
    app.get("/admin/jars/new")
        .with_cookies_from(&ada)
        .await
        .assert_redirect_to("/admin/jars");
    // A form with one of the two fields that are drawn by a file of their own names the file.
    let boxes = props(&app, &ada, "/admin/boxed").await["adding"]["boxes"].clone();
    assert!(
        boxes.as_str().is_some_and(|boxes| boxes.contains("fields.js")),
        "{boxes}"
    );

    // Whoever may not add is told of no form.
    let hers = props(&app, &lea, "/admin/jars").await;
    assert_eq!(
        (hers.get("adding"), &hers["resource"]["creatable"]),
        (None, &json!(false))
    );
    app.get("/admin/jars/new")
        .with_cookies_from(&lea)
        .await
        .assert_forbidden();
    sent(&app, &lea, "/admin/jars", "Hers").await.assert_forbidden();
    // And whoever may add and not see the list has the form on a screen, and comes back to it.
    assert_eq!(props(&app, &abe, "/admin/jars/new").await["values"]["size"], "small");
    let long = sent(&app, &abe, "/admin/jars", "Longer than ten").await;
    long.assert_redirect_to("/admin/jars/new");
    sent(&app, &abe, "/admin/jars", "His")
        .await
        .assert_redirect_to("/admin/jars/new");

    // Nor does it stand beside the lists that ask for a password, take files, or don't ask for it.
    for slug in ["screened", "confirmed", "uploaded"] {
        let list = props(&app, &ada, &format!("/admin/{slug}")).await;
        assert_eq!(
            (list.get("adding"), &list["resource"]["creatable"]),
            (None, &json!(true)),
            "{slug}"
        );
        app.get(format!("/admin/{slug}/new"))
            .with_cookies_from(&ada)
            .await
            .assert_ok();
    }

    Ok(())
}

/// Added or refused, the person is on the list as they had it.
#[laravel::test(app = with_jars)]
async fn a_save_leads_back_to_the_list_as_it_was_shown(app: Application) -> laravel::Result<()> {
    let ada = person(&app, "Ada", &["add_jars", "see_jars"]).await?;
    for name in ["Plum", "Plum jam", "Plum 3", "Fig"] {
        sent(&app, &ada, "/admin/jars", name)
            .await
            .assert_redirect_to("/admin/jars");
    }
    let shown = "/admin/jars?filter%5Blid%5D=on&s=Plum&orderby=name&order=desc&paged=2";

    let added = sent(&app, &ada, shown, "Quince").await;
    added.assert_redirect_to(shown);
    let list = props(&app, &added, shown).await;
    assert_eq!(list["admin"]["notice"]["message"], "Jar added.");
    assert_eq!(list["errors"], json!({}));
    assert_eq!(
        (&list["shown"]["page"], &list["shown"]["s"]),
        (&json!(2), &json!("Plum"))
    );

    let refused = sent(&app, &ada, shown, "Fig").await;
    refused.assert_redirect_to(shown);
    let list = props(&app, &refused, shown).await;
    assert_eq!(
        (&list["errors"], &list["admin"]["notice"]),
        (&json!({ "name": REFUSED }), &Value::Null)
    );
    // What the fields themselves refuse goes the same way.
    let long = sent(&app, &ada, shown, "Longer than ten").await;
    long.assert_redirect_to(shown);
    let said = props(&app, &long, shown).await["errors"]["name"].clone();
    assert_eq!(said, "Name can be at most 10 characters.");
    let list = props(&app, &ada, "/admin/jars").await;
    assert_eq!(list["shown"]["total"], 5);

    // The address is made of what the list offers, and of nothing else that was sent.
    let odd = "/admin/jars?view=none&orderby=secret&filter[lid]=off&paged=0&next=https://example.com//";
    sent(&app, &ada, odd, "Fig").await.assert_redirect_to("/admin/jars");

    // Where the page the form stood on has gone meanwhile, what was said is said on the page there is.
    app.post("/admin/jars/bulk")
        .with_cookies_from(&ada)
        .form([("action", "empty"), ("ids[]", "1")])
        .await
        .assert_redirect();
    sent(&app, &ada, "/admin/jars", "Fig")
        .await
        .assert_redirect_to("/admin/jars");
    let refused = sent(&app, &ada, "/admin/jars?paged=2", "Fig").await;
    refused.assert_redirect_to("/admin/jars?paged=2");
    let on = app.get("/admin/jars?paged=2").with_cookies_from(&refused).await;
    on.assert_redirect_to("/admin/jars");
    let list = props(&app, &on, "/admin/jars").await;
    assert_eq!(list["errors"], json!({ "name": REFUSED }));

    Ok(())
}

/// A form that needs a screen of its own is the author's mistake, and is told them where they look.
#[laravel::test(app = with_jars)]
async fn a_field_that_needs_a_screen_stops_the_list(app: Application) -> laravel::Result<()> {
    let ada = person(&app, "Ada", &["add_jars", "see_jars"]).await?;

    for (slug, field) in [("written", "label"), ("pictured", "picture"), ("owned", "owner")] {
        let list = app.get(format!("/admin/{slug}")).with_cookies_from(&ada).await;
        assert_eq!(list.status(), 500, "{slug}");
        let said = format!("the field `{field}` of the admin resource `{slug}` needs a screen of its own");
        assert!(list.text().contains(&said), "{slug}: {}", list.text());
    }

    Ok(())
}
