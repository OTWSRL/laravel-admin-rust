//! A choice added from under a tree of tick boxes: who is offered it, what a script is answered,
//! and what stands in front of it. And an action that is left off one record. With resources kept
//! in memory.

mod common;

use std::sync::{Arc, Mutex};

use common::*;
use laravel::prelude::Request;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use laravel::time::ToSpan;
use otwdesign_admin::{
    Action, BulkAction, Column, Field, Invalid, ListQuery, Listing, Notice, RegistersAdmin, Resource, Row, Uploads,
    Values,
};
use serde_json::{Value, json};

const REFUSED: &str = "There is a shelf with that name already.";

/// Shelves, each perhaps in a room. The first is never thrown out.
#[derive(Clone, Default)]
struct Shelves {
    kept: Arc<Mutex<Vec<Values>>>,
    slug: &'static str,
    closed: bool,
    confirms: bool,
    uploads: bool,
}

impl Resource for Shelves {
    fn slug(&self) -> &str {
        self.slug
    }

    fn label(&self) -> &str {
        "Shelves"
    }

    fn noun(&self) -> (&str, &str) {
        ("shelf", "shelves")
    }

    fn capability(&self, action: Action<'_>) -> &str {
        match action {
            Action::Create => "add_shelves",
            _ => "access_admin",
        }
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("name", "Name")]
    }

    fn bulk_actions(&self) -> Vec<BulkAction> {
        vec![
            BulkAction::new("paint", "Paint").on_row(),
            BulkAction::new("throw", "Throw out").on_row(),
        ]
    }

    fn creatable(&self) -> bool {
        !self.closed
    }

    fn editable(&self) -> bool {
        true
    }

    fn adds_beside_list(&self) -> bool {
        true
    }

    fn confirms_password(&self) -> bool {
        self.confirms
    }

    fn uploads(&self) -> Option<Uploads> {
        self.uploads.then(|| Uploads::new(1024))
    }

    async fn fields(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
        let kept = self.kept.lock().unwrap();
        let above: Vec<_> = (0..kept.len())
            .map(|index| (index.to_string(), &kept[index]["name"]))
            .collect();

        Ok(vec![
            Field::text("name", "Name").required().max(10),
            Field::select("above", "Above", above),
            Field::text("wood", "Wood").initial("oak"),
            Field::password("lock", "Lock").optional(),
        ])
    }

    async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
        let kept = self.kept.lock().unwrap();
        let rows: Vec<Row> = (0..kept.len())
            .map(|index| {
                let row = Row::new(index).cell("name", &kept[index]["name"]);
                if index == 0 { row.without("throw") } else { row }
            })
            .collect();

        Ok(Listing {
            total: rows.len() as u64,
            rows,
        })
    }

    async fn find(&self, _: &Request, id: &str) -> laravel::Result<Option<Values>> {
        let kept = self.kept.lock().unwrap();

        Ok(id.parse::<usize>().ok().and_then(|index| kept.get(index)).cloned())
    }

    async fn withholds(&self, _: &Request, id: &str) -> laravel::Result<Vec<String>> {
        Ok(if id == "0" {
            vec!["throw".to_owned()]
        } else {
            Vec::new()
        })
    }

    async fn create(&self, _: &Request, values: &Values) -> laravel::Result<Result<String, Invalid>> {
        let mut kept = self.kept.lock().unwrap();
        if kept.iter().any(|shelf| shelf["name"] == values["name"]) {
            return Ok(Err(Invalid::field("name", REFUSED)));
        }
        kept.push(values.clone());

        Ok(Ok((kept.len() - 1).to_string()))
    }

    async fn bulk(&self, _: &Request, _: &str, ids: &[String]) -> laravel::Result<Notice> {
        Ok(Notice::success(format!("Asked for {}.", ids.join(" and "))))
    }
}

/// Books, on any number of shelves. `to` is what their box adds a shelf to.
struct Books {
    slug: &'static str,
    to: &'static str,
    disabled: bool,
}

impl Resource for Books {
    fn slug(&self) -> &str {
        self.slug
    }

    fn label(&self) -> &str {
        "Books"
    }

    fn capability(&self, _: Action<'_>) -> &str {
        "access_admin"
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("title", "Title")]
    }

    fn creatable(&self) -> bool {
        true
    }

    fn editable(&self) -> bool {
        true
    }

    async fn fields(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
        let shelves = Field::checklist("shelves", "Shelves", [("0", "Top", 0)])
            .adds(self.to, "name", Some("above"))
            .levels(4);

        Ok(vec![
            Field::text("title", "Title"),
            if self.disabled { shelves.disabled() } else { shelves },
        ])
    }

    async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
        Ok(Listing::default())
    }

    async fn find(&self, _: &Request, _: &str) -> laravel::Result<Option<Values>> {
        Ok(Some(Values::new()))
    }
}

fn shelves(slug: &'static str) -> Shelves {
    let top = Values::from([("name".to_owned(), "Top".to_owned())]);

    Shelves {
        slug,
        kept: Arc::new(Mutex::new(vec![top])),
        ..Shelves::default()
    }
}

struct Library {
    app: Application,
    shelves: Shelves,
}

fn library() -> Library {
    let kept = shelves("shelves");
    let ours = kept.clone();
    let app = bare()
        .with_services(move |app| {
            let admin = app.admin();
            admin.capability("add_shelves", "Add shelves");
            admin.resource(ours);
            admin.resource(Shelves {
                closed: true,
                ..shelves("closed")
            });
            admin.resource(Shelves {
                confirms: true,
                ..shelves("confirmed")
            });
            admin.resource(Shelves {
                uploads: true,
                ..shelves("uploaded")
            });
            for (slug, to, disabled) in [
                ("books", "shelves", false),
                ("shown", "shelves", true),
                ("to-closed", "closed", false),
                ("to-confirmed", "confirmed", false),
                ("to-uploaded", "uploaded", false),
                ("to-nothing", "cellars", false),
            ] {
                admin.resource(Books { slug, to, disabled });
            }
        })
        .create();

    Library { app, shelves: kept }
}

async fn person(app: &Application, name: &str, capabilities: &[&str]) -> laravel::Result<TestResponse> {
    let role = name.to_lowercase();
    role_with(&role, &[&["access_admin"], capabilities].concat()).await?;
    account_as(name, &role).await?;

    Ok(enter(app, name).await)
}

/// What the box of the form at `path` is told of adding a choice.
async fn told(app: &Application, session: &TestResponse, path: &str) -> Option<Value> {
    let page = inertia(app, session, path).await;
    let fields = page["props"]["fields"].as_array().expect("a form has fields");

    fields
        .iter()
        .find(|field| field["key"] == "shelves")
        .expect("the box is there")
        .get("adds")
        .cloned()
}

/// Adds a shelf as the box's script does.
async fn sent(app: &Application, session: &TestResponse, path: &str, pairs: &[(&str, &str)]) -> TestResponse {
    let form: Vec<(String, &str)> = pairs
        .iter()
        .map(|(key, value)| (format!("values[{key}]"), *value))
        .collect();

    app.post(path)
        .header("accept", "application/json")
        .header("x-requested-with", "XMLHttpRequest")
        .with_cookies_from(session)
        .form(form)
        .await
}

#[laravel::test]
async fn a_box_offers_to_add_a_choice_to_whoever_may_and_to_nobody_else() -> laravel::Result<()> {
    let Library { app, .. } = library();
    app.scope(async || {
        let ada = person(&app, "Ada", &["add_shelves"]).await?;
        let lea = person(&app, "Lea", &[]).await?;

        let offered = json!({ "to": "shelves", "name": "name", "parent": "above", "levels": 4, "noun": "Shelf" });
        for path in ["/admin/books/new", "/admin/books/7/edit"] {
            assert_eq!(told(&app, &ada, path).await, Some(offered.clone()), "{path}");
            assert_eq!(told(&app, &lea, path).await, None, "{path}");
        }
        // Nor where nothing can be added this way, whoever asks: a box that is only shown, and a
        // resource that takes no new record, wants the password first, or takes files.
        for slug in ["shown", "to-closed", "to-confirmed", "to-uploaded"] {
            assert_eq!(told(&app, &ada, &format!("/admin/{slug}/new")).await, None, "{slug}");
        }
        // A resource that isn't there is the author's mistake, and is told them where they look.
        let wrong = app.get("/admin/to-nothing/new").with_cookies_from(&ada).await;
        assert_eq!(wrong.status(), 500);
        let said = "the field `shelves` adds choices to the admin resource `cellars`, and there is none";
        assert!(wrong.text().contains(said), "{}", wrong.text());

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_script_is_answered_with_the_new_records_id_or_with_what_is_wrong() -> laravel::Result<()> {
    let Library { app, shelves } = library();
    app.scope(async || {
        let ada = person(&app, "Ada", &["add_shelves"]).await?;
        let count = || shelves.kept.lock().unwrap().len();

        let added = sent(&app, &ada, "/admin/shelves", &[("name", "  Low  "), ("above", "0")]).await;
        assert_eq!((added.status().as_u16(), added.json()), (201, json!({ "id": "1" })));
        // What the box doesn't ask for is as the resource's own form starts, and a password is empty.
        assert_eq!(
            shelves.kept.lock().unwrap()[1],
            Values::from(
                [("name", "Low"), ("above", "0"), ("wood", "oak"), ("lock", "")]
                    .map(|(key, value)| (key.to_owned(), value.to_owned()))
            )
        );

        for (pairs, field, said) in [
            (vec![("name", "Low")], "name", REFUSED),
            (vec![("name", " ")], "name", "Name is required."),
            (vec![], "name", "Name is required."),
            (
                vec![("name", "Longer than ten")],
                "name",
                "Name can be at most 10 characters.",
            ),
            (
                vec![("name", "Lower"), ("above", "9")],
                "above",
                "Choose one of the options for Above.",
            ),
        ] {
            let refused = sent(&app, &ada, "/admin/shelves", &pairs).await;
            assert_eq!(
                (refused.status().as_u16(), refused.json()),
                (422, json!({ "message": said, "errors": { field: [said] } })),
                "{pairs:?}"
            );
        }
        let unread = app
            .post("/admin/shelves")
            .header("accept", "application/json")
            .with_cookies_from(&ada)
            .form([("values", "nonsense")])
            .await;
        assert_eq!(
            (unread.status().as_u16(), unread.json()["errors"]["_form"][0].clone()),
            (422, json!("That form can't be read. Reload the page and try again."))
        );
        assert_eq!(count(), 2);

        // The next page is told nothing of any of it: it is still the form the person was filling in.
        let next = inertia(&app, &ada, "/admin/books/new").await["props"].clone();
        assert_eq!(
            (&next["admin"]["notice"], &next["errors"]),
            (&Value::Null, &json!({})),
            "{next}"
        );
        // A form that isn't a script's is answered as ever.
        app.post("/admin/shelves")
            .with_cookies_from(&ada)
            .form([("values[name]", "Third")])
            .await
            .assert_redirect_to("/admin/shelves");
        assert_eq!(shelves.kept.lock().unwrap()[2]["wood"], "");

        Ok(())
    })
    .await
}

/// The box is an offer. Each of these was sent past it.
#[laravel::test]
async fn a_script_adds_nothing_for_someone_who_may_not() -> laravel::Result<()> {
    let Library { app, shelves } = library();
    app.scope(async || {
        let ada = person(&app, "Ada", &["add_shelves"]).await?;
        let lea = person(&app, "Lea", &[]).await?;
        let pairs = [("name", "Low")];

        sent(&app, &lea, "/admin/shelves", &pairs).await.assert_forbidden();
        let closed = sent(&app, &ada, "/admin/closed", &pairs).await;
        assert_eq!(closed.status(), 404);
        let ended = app.post("/admin/logout").with_cookies_from(&ada).await;
        let stranger = sent(&app, &ended, "/admin/shelves", &pairs).await;
        assert_eq!(stranger.status(), 401, "{}", stranger.text());
        assert_eq!(shelves.kept.lock().unwrap().len(), 1);

        Ok(())
    })
    .await
}

/// Signing in counts as typing the password, so the time since has to pass.
#[laravel::test]
async fn a_script_adds_nothing_where_the_password_is_wanted_first() -> laravel::Result<()> {
    let Library { app, .. } = library();
    app.scope(async || {
        let ada = person(&app, "Ada", &["add_shelves"]).await?;
        let pairs = [("name", "Low")];

        assert_eq!(sent(&app, &ada, "/admin/confirmed", &pairs).await.status(), 201);
        app.travel(16.minutes());
        let late = sent(&app, &ada, "/admin/confirmed", &[("name", "Later")]).await;
        assert_eq!(late.status(), 403);
        assert_eq!(
            late.json()["error"],
            "Type your password again first: reload the page and you are asked for it."
        );

        Ok(())
    })
    .await
}

/// The keys of the actions offered.
fn keys(actions: &Value) -> Vec<&str> {
    let actions = actions.as_array().expect("a list of actions");

    actions.iter().filter_map(|action| action["key"].as_str()).collect()
}

#[laravel::test]
async fn an_action_is_left_off_the_one_record_it_is_never_run_on() -> laravel::Result<()> {
    let Library { app, .. } = library();
    app.scope(async || {
        let ada = person(&app, "Ada", &["add_shelves"]).await?;
        sent(&app, &ada, "/admin/shelves", &[("name", "Low")])
            .await
            .assert_created();

        let list = inertia(&app, &ada, "/admin/shelves").await["props"].clone();
        // Said of that row, and nothing is sent for any other.
        assert_eq!(list["rows"][0]["without"], json!(["throw"]));
        assert_eq!(list["rows"][1].get("without"), None);
        // The controls above the list are for every row, and the record can still be asked for there.
        assert_eq!(keys(&list["resource"]["bulk_actions"]), ["paint", "throw"]);
        let asked = app
            .post("/admin/shelves/bulk")
            .with_cookies_from(&ada)
            .form([("action", "throw"), ("ids[]", "0")])
            .await;
        let after = inertia(&app, &asked, "/admin/shelves").await["props"].clone();
        assert_eq!(after["admin"]["notice"]["message"], "Asked for 0.");

        for (path, offered) in [
            ("/admin/shelves/0/edit", vec!["paint"]),
            ("/admin/shelves/1/edit", vec!["paint", "throw"]),
        ] {
            let edit = inertia(&app, &ada, path).await["props"].clone();
            assert_eq!(keys(&edit["actions"]), offered, "{path}");
        }

        Ok(())
    })
    .await
}
