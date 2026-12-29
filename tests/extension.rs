//! Boxes and columns that a package adds to another package's screens ([`Extension`]).

mod common;

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use common::*;
use futures_util::future::join;
use laravel::db;
use laravel::foundation::ApplicationBuilder;
use laravel::prelude::*;
use laravel::task::sleep;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use laravel::time::ToSpan;
use otwdesign_admin::{
    Access, Action, Boxes, BulkAction, Cells, Column, Extension, Field, Invalid, ListQuery, Listing, Notice, Person,
    RegistersAdmin, Resource, Row, Values, When, seen,
};
use serde_json::{Value, json};
use spatie_permission::HasRoles;

/// What an extension does when it is asked something.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Does {
    #[default]
    Answers,
    Fails,
    Hangs,
    Panics,
}

impl Does {
    async fn run(self) -> laravel::Result<()> {
        match self {
            Self::Answers => Ok(()),
            Self::Fails => Err(laravel::Error::msg("the drawer is stuck")),
            Self::Hangs => std::future::pending().await,
            Self::Panics => panic!("the drawer fell out"),
        }
    }
}

/// What happens between the moment a save was judged and the one at which it is made.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Meanwhile {
    #[default]
    Nothing,
    /// Somebody else saves the box.
    Changed,
    /// The person loses their role.
    Demoted,
}

#[derive(Default)]
struct State {
    /// What was asked of the extension, in order.
    asked: Vec<String>,
    fields: Does,
    load: Does,
    save: Does,
    cells: Does,
    gone: Does,
    /// The extension's word against a deletion.
    keeps: Option<&'static str>,
    meanwhile: Meanwhile,
    /// Whether the resource leaves out what it promised.
    forgets: bool,
    /// Whether it changes a record without holding its row.
    holds_nothing: bool,
    /// How long the extension takes to store, in milliseconds.
    takes: i64,
    required: bool,
}

#[derive(Clone, Default)]
struct Shared(Arc<Mutex<State>>);

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn asked(&self) -> Vec<String> {
        std::mem::take(&mut self.state().asked)
    }
}

/// The list and the form of printers, whose package knows of no other.
#[derive(Clone, Default)]
struct Printers(Shared);

fn key(id: &str) -> i64 {
    id.parse().unwrap_or_default()
}

async fn name_of(id: &str) -> laravel::Result<Option<String>> {
    db::table("printers")
        .filter(db::col("id").eq(key(id)))
        .value::<String>("name")
        .await
}

impl Resource for Printers {
    fn slug(&self) -> &str {
        "printers"
    }

    fn label(&self) -> &str {
        "Printers"
    }

    fn noun(&self) -> (&str, &str) {
        ("printer", "printers")
    }

    fn capability(&self, _: Action<'_>) -> &str {
        "access_admin"
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("name", "Name")]
    }

    fn per_page(&self) -> u64 {
        20
    }

    fn bulk_actions(&self) -> Vec<BulkAction> {
        vec![BulkAction::new("delete", "Delete").on_row()]
    }

    fn creatable(&self) -> bool {
        true
    }

    fn editable(&self) -> bool {
        true
    }

    fn extendable(&self) -> bool {
        true
    }

    async fn fields(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
        Ok(vec![Field::text("name", "Name").required().max(20)])
    }

    async fn list(&self, _: &Request, query: &ListQuery) -> laravel::Result<Listing> {
        #[derive(db::FromRow)]
        struct Printer {
            id: i64,
            name: String,
        }

        let printers: Vec<Printer> = db::table("printers")
            .order_by(db::col("id").asc())
            .limit(query.per_page)
            .get()
            .await?;
        let total = db::table("printers").count().await?;

        Ok(Listing {
            rows: printers
                .into_iter()
                .map(|printer| Row::new(printer.id).cell("name", printer.name))
                .collect(),
            total,
        })
    }

    async fn find(&self, _: &Request, id: &str) -> laravel::Result<Option<Values>> {
        Ok(name_of(id).await?.map(|name| Values::from([("name".to_owned(), name)])))
    }

    async fn create(&self, request: &Request, values: &Values) -> laravel::Result<Result<String, Invalid>> {
        let access = Access::of(request).expect("an address of the admin's");
        let boxes = Boxes::of(request);
        let id = access
            .made_within(8, async |_| {
                let id: i64 = db::table("printers")
                    .insert_get_id(db::values! { name: values["name"].clone() }, "id")
                    .await?;
                boxes.save(id).await?;

                Ok(id)
            })
            .await?
            .said(|_, _| ())?;

        Ok(Ok(id.to_string()))
    }

    async fn update(
        &self,
        request: &Request,
        id: &str,
        values: &Values,
    ) -> laravel::Result<Option<Result<(), Invalid>>> {
        let access = Access::of(request).expect("an address of the admin's");
        let boxes = Boxes::of(request);
        assert!(
            seen(request).is_none_or(|seen| !seen.contains('.')),
            "what the resource is told the form showed is its own"
        );
        let (forgets, holds, meanwhile) = {
            let state = self.0.state();
            (state.forgets, !state.holds_nothing, state.meanwhile)
        };
        match meanwhile {
            Meanwhile::Nothing => {}
            Meanwhile::Changed => put("warranty", id, "2031", "all").await?,
            Meanwhile::Demoted => drop(named("Eve").await?.sync_roles(["stranger"]).await?),
        }
        let is_there = access
            .made_within(8, async |_| {
                let row = db::table("printers").filter(db::col("id").eq(key(id)));
                let row = if holds { row.lock_for_update() } else { row };
                let Some(name) = row.value::<String>("name").await? else {
                    return Ok(false);
                };
                // As a package does that has nothing to write.
                if name != values["name"] {
                    db::table("printers")
                        .filter(db::col("id").eq(key(id)))
                        .update(db::values! { name: values["name"].clone() })
                        .await?;
                }
                if !forgets {
                    boxes.save(id).await?;
                }

                Ok(true)
            })
            .await?
            .said(|_, _| ())?;

        Ok(is_there.then_some(Ok(())))
    }

    async fn bulk(&self, request: &Request, _: &str, ids: &[String]) -> laravel::Result<Notice> {
        let access = Access::of(request).expect("an address of the admin's");
        access
            .made_within(8, async |_| {
                let keys: Vec<i64> = ids.iter().map(|id| key(id)).collect();
                db::table("printers")
                    .filter(db::col("id").is_in(keys.clone()))
                    .delete()
                    .await?;

                Boxes::gone("printers", &keys).await
            })
            .await?
            .said(|(), _| ())?;

        Ok(Notice::success("Deleted."))
    }
}

/// How long a printer is under warranty: a box and a column of a package that knows printers by the name of their list
/// alone.
#[derive(Clone)]
struct Warranty {
    id: &'static str,
    capability: Option<&'static str>,
    shared: Shared,
}

impl Warranty {
    fn new(shared: &Shared) -> Self {
        Self {
            id: "warranty",
            capability: None,
            shared: shared.clone(),
        }
    }

    fn note(&self, what: String) {
        self.shared.state().asked.push(what);
    }
}

#[derive(db::FromRow)]
struct Kept {
    printer_id: i64,
    until: String,
    covers: String,
}

async fn kept_for(kept_by: &str, ids: Vec<i64>) -> laravel::Result<Vec<Kept>> {
    db::table("printer_words")
        .filter(db::col("kept_by").eq(kept_by.to_owned()) & db::col("printer_id").is_in(ids))
        .get()
        .await
}

async fn put(kept_by: &str, id: &str, until: &str, covers: &str) -> laravel::Result<()> {
    db::table("printer_words")
        .upsert(
            db::values! {
                kept_by: kept_by.to_owned(),
                printer_id: key(id),
                until: until.to_owned(),
                covers: covers.to_owned(),
            },
            ["kept_by", "printer_id"],
            ["until", "covers"],
        )
        .await?;

    Ok(())
}

/// What is stored for the printer `id`.
async fn kept(kept_by: &str, id: &str) -> laravel::Result<Option<String>> {
    let kept = kept_for(kept_by, vec![key(id)]).await?;

    Ok(kept.first().map(|kept| format!("{} {}", kept.until, kept.covers)))
}

impl Extension for Warranty {
    fn id(&self) -> &str {
        self.id
    }

    fn title(&self) -> Option<&str> {
        Some("Warranty")
    }

    fn capability(&self) -> Option<&str> {
        self.capability
    }

    async fn fields(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
        let (does, required) = {
            let state = self.shared.state();
            (state.fields, state.required)
        };
        does.run().await?;
        let until = Field::text("until", "Until").max(10);

        Ok(vec![
            if required { until.required() } else { until },
            Field::select("covers", "Covers", [("all", "Everything"), ("parts", "Parts")]).initial("parts"),
            // The name the resource's own field has.
            Field::text("name", "Of whom").when(When::is("covers", "nobody")),
        ])
    }

    async fn load(&self, id: &str) -> laravel::Result<Values> {
        self.note(format!("load {id}"));
        let does = self.shared.state().load;
        does.run().await?;
        let kept = kept_for(self.id, vec![key(id)]).await?.pop();

        Ok(kept.map_or_else(Values::new, |kept| {
            Values::from([
                ("until".to_owned(), kept.until),
                ("covers".to_owned(), kept.covers),
                ("secret".to_owned(), "in no field".to_owned()),
            ])
        }))
    }

    async fn save(&self, id: &str, values: &Values, by: &Person) -> laravel::Result<Result<(), Invalid>> {
        self.note(format!("save {id} {values:?} by {}", by.name()));
        put(self.id, id, &values["until"], &values["covers"]).await?;
        let (does, takes) = {
            let state = self.shared.state();
            (state.save, state.takes)
        };
        if takes > 0 {
            sleep(takes.milliseconds()).await;
        }
        does.run().await?;

        Ok(match values["until"].as_str() {
            "never" => Err(Invalid::field("until", "Nothing lasts for ever.")),
            "today" => Err(Invalid::form("Not today.")),
            _ => Ok(()),
        })
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("until", "Warranty")]
    }

    async fn cells(&self, _: &Request, ids: &[String]) -> laravel::Result<Cells> {
        self.note(format!("cells {}", ids.join(",")));
        let does = self.shared.state().cells;
        does.run().await?;
        let kept = kept_for(self.id, ids.iter().map(|id| key(id)).collect()).await?;

        Ok(kept
            .into_iter()
            .map(|kept| {
                let says = [
                    ("until".to_owned(), kept.until),
                    ("covers".to_owned(), "in no column".to_owned()),
                ];
                (kept.printer_id.to_string(), Values::from(says))
            })
            .collect())
    }

    async fn gone(&self, ids: &[String]) -> laravel::Result<()> {
        self.note(format!("gone {}", ids.join(",")));
        let keys: Vec<i64> = ids.iter().map(|id| key(id)).collect();
        db::table("printer_words")
            .filter(db::col("kept_by").eq(self.id) & db::col("printer_id").is_in(keys))
            .delete()
            .await?;
        let (does, keeps) = {
            let state = self.shared.state();
            (state.gone, state.keeps)
        };
        if let Some(why) = keeps {
            return Err(Invalid::form(why).into());
        }

        does.run().await
    }
}

fn extended(builder: ApplicationBuilder, shared: &Shared, extensions: Vec<Warranty>) -> ApplicationBuilder {
    let shared = shared.clone();

    builder.with_services(move |app| {
        app.admin().capability("see_warranties", "See warranties");
        // Which of the two comes first doesn't matter.
        for extension in &extensions {
            app.admin().extend("printers", extension.clone());
        }
        app.admin().resource(Printers(shared.clone()));
    })
}

fn with(shared: &Shared) -> Application {
    extended(bare(), shared, vec![Warranty::new(shared)]).create()
}

async fn printer(name: &str) -> laravel::Result<String> {
    let id: i64 = db::table("printers")
        .insert_get_id(db::values! { name: name.to_owned() }, "id")
        .await?;

    Ok(id.to_string())
}

/// The form of the printer `id` as its page has it.
async fn form(app: &Application, session: &TestResponse, id: &str) -> Value {
    inertia(app, session, &format!("/admin/printers/{id}/edit")).await["props"].clone()
}

/// Saves the form as `drawn`, with `typed` in the box, or with a box nobody touched.
async fn save(
    app: &Application,
    session: &TestResponse,
    drawn: &Value,
    name: &str,
    typed: Option<Value>,
) -> TestResponse {
    let typed = typed.map(|typed| typed.to_string()).unwrap_or_default();

    sends(app, session, drawn, json!({ "name": name, "box-warranty": typed })).await
}

async fn sends(app: &Application, session: &TestResponse, drawn: &Value, values: Value) -> TestResponse {
    let id = drawn["id"].as_str().expect("a record");

    app.put(format!("/admin/printers/{id}/edit"))
        .form_json(json!({ "seen": drawn["seen"], "values": values }), session)
        .await
}

/// Sends the form that adds a printer.
async fn add(app: &Application, session: &TestResponse, values: Value) -> TestResponse {
    app.post("/admin/printers")
        .form_json(json!({ "values": values }), session)
        .await
}

/// A request as the page's own script sends a form: JSON, and answered with a page.
trait SendsForms {
    async fn form_json(self, body: Value, session: &TestResponse) -> TestResponse;
}

impl SendsForms for laravel::testing::TestRequest {
    async fn form_json(self, body: Value, session: &TestResponse) -> TestResponse {
        self.json(body)
            .header("accept", "text/html, application/xhtml+xml")
            .header("x-inertia", "true")
            .with_cookies_from(session)
            .await
    }
}

fn status(response: &TestResponse) -> u16 {
    response.status().as_u16()
}

/// What the page says that a request leads back to: the notice over it, and what is wrong in the form.
async fn says(app: &Application, answer: &TestResponse, page: &str) -> (Value, Value) {
    assert!((302..304).contains(&status(answer)), "{}", status(answer));
    let page = inertia(app, answer, page).await;

    (
        page["props"]["admin"]["notice"]["message"].clone(),
        page["props"]["errors"].clone(),
    )
}

/// The same for the form of the printer `id`.
async fn after(app: &Application, answer: &TestResponse, id: &str) -> (Value, Value) {
    says(app, answer, &format!("/admin/printers/{id}/edit")).await
}

/// Held by a test that reads the log: it is one for the whole file.
static READS_THE_LOG: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const UPDATED: &str = "Printer updated.";

#[laravel::test]
async fn a_box_stands_on_the_form_and_is_saved_with_the_record() -> laravel::Result<()> {
    let shared = Shared::default();
    let app = with(&shared);
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let id = printer("Laser").await?;
        put("warranty", &id, "2030", "parts").await?;

        let drawn = form(&app, &session, &id).await;
        let drawn_box = &drawn["fields"][1];
        assert_eq!(drawn_box["key"], "box-warranty");
        assert_eq!(drawn_box["label"], "Warranty");
        assert_eq!(
            (&drawn_box["type"], &drawn_box["place"]),
            (&json!("box"), &json!("row"))
        );
        let src = drawn_box["src"].as_str().unwrap_or_default();
        assert!(src.starts_with("/vendor/admin/box.js?id="), "{src}");
        assert_eq!(
            drawn_box["first"],
            json!({ "until": "2030", "covers": "parts", "name": "" })
        );
        assert_eq!(
            drawn_box.get("apart"),
            None,
            "a printer has no history to be left out of"
        );
        assert_eq!(drawn["values"], json!({ "name": "Laser", "box-warranty": "" }));
        assert!(
            !drawn.to_string().contains("in no field"),
            "only what a field shows is sent"
        );
        assert_eq!(shared.asked(), [format!("load {id}")]);

        // The box alone, the record alone, and both.
        let typed = json!({ "until": " 2040 ", "covers": "all" });
        let saved = save(&app, &session, &drawn, "Laser", Some(typed)).await;
        assert_eq!(
            shared.asked(),
            [
                format!("load {id}"),
                format!("load {id}"),
                format!("save {id} {{\"covers\": \"all\", \"until\": \"2040\"}} by Ada"),
            ]
        );
        assert_eq!(after(&app, &saved, &id).await, (json!(UPDATED), json!({})));
        assert_eq!(kept("warranty", &id).await?.as_deref(), Some("2040 all"));

        let drawn = form(&app, &session, &id).await;
        shared.asked();
        assert_eq!(status(&save(&app, &session, &drawn, "Inkjet", None).await), 303);
        assert_eq!(name_of(&id).await?.as_deref(), Some("Inkjet"));
        assert_eq!(shared.asked(), Vec::<String>::new(), "a box nobody touched");

        let drawn = form(&app, &session, &id).await;
        let typed = json!({ "until": "2041", "covers": "all" });
        save(&app, &session, &drawn, "Dots", Some(typed.clone())).await;
        assert_eq!(name_of(&id).await?.as_deref(), Some("Dots"));
        assert_eq!(kept("warranty", &id).await?.as_deref(), Some("2041 all"));

        // Sent as it is stored, it is not stored again.
        let drawn = form(&app, &session, &id).await;
        shared.asked();
        save(&app, &session, &drawn, "Dots", Some(typed)).await;
        assert_eq!(shared.asked(), [format!("load {id}")]);

        Ok(())
    })
    .await
}

#[laravel::test]
async fn what_is_typed_into_a_box_is_judged_as_the_forms_own_is() -> laravel::Result<()> {
    let shared = Shared::default();
    let app = with(&shared);
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let id = printer("Laser").await?;
        let drawn = form(&app, &session, &id).await;
        assert_eq!(
            drawn["fields"][1]["first"]["covers"], "parts",
            "nothing is stored: as on a new one"
        );
        shared.asked();
        let misshapen = json!({ "_form": "That form can't be read. Reload the page and try again." });
        for (typed, name, wrong) in [
            (
                json!({ "until": "a year from now", "covers": "all" }),
                "Laser",
                json!({ "box-warranty-until": "Until can be at most 10 characters." }),
            ),
            (
                json!({ "until": "a\u{7}b", "covers": "all" }),
                "Laser",
                json!({ "box-warranty-until": "Until has characters that can't be used." }),
            ),
            (
                json!({ "until": "", "covers": "the moon" }),
                "Laser",
                json!({ "box-warranty-covers": "Choose one of the options for Covers." }),
            ),
            // What is wrong in the form and in the box is said together.
            (
                json!({ "until": "a year from now", "covers": "all" }),
                "",
                json!({ "name": "Name is required.", "box-warranty-until": "Until can be at most 10 characters." }),
            ),
            (json!(["until"]), "Laser", misshapen.clone()),
            (json!({ "until": { "a": 1 } }), "Laser", misshapen.clone()),
        ] {
            let refused = save(&app, &session, &drawn, name, Some(typed)).await;
            assert_eq!(after(&app, &refused, &id).await, (Value::Null, wrong));
        }
        assert_eq!(kept("warranty", &id).await?, None);
        assert!(!shared.asked().iter().any(|asked| asked.starts_with("save")));

        // Dropped, as in the form's own: a field that isn't shown for the choice made, and one the box doesn't have.
        let typed = json!({ "until": "2030", "covers": "all", "name": "Eve", "secret": "x" });
        let saved = save(&app, &session, &drawn, "Laser", Some(typed)).await;
        let stored = format!("save {id} {{\"covers\": \"all\", \"until\": \"2030\"}} by Ada");
        assert!(shared.asked().contains(&stored));
        assert_eq!(after(&app, &saved, &id).await.0, UPDATED);

        // A box nobody has any more: its words are not dropped without a word.
        for (sent, wrong) in [("{\"a\":\"b\"}", misshapen), ("", json!({}))] {
            let drawn = form(&app, &session, &id).await;
            let values = json!({ "name": "Other", "box-other": sent });
            let answer = sends(&app, &session, &drawn, values).await;
            assert_eq!(after(&app, &answer, &id).await.1, wrong);
            let name = if sent.is_empty() { "Other" } else { "Laser" };
            assert_eq!(name_of(&id).await?.as_deref(), Some(name));
        }

        Ok(())
    })
    .await
}

/// Whatever ends the box's part ends the whole: the record was written before it.
#[laravel::test]
async fn a_box_that_is_not_stored_leaves_the_record_as_it_was() -> laravel::Result<()> {
    let _alone = READS_THE_LOG.lock().await;
    keep_the_log();
    let shared = Shared::default();
    let app = with(&shared);
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let id = printer("Laser").await?;
        put("warranty", &id, "2030", "parts").await?;
        let drawn = form(&app, &session, &id).await;
        let failed = "What stands in “Warranty” couldn't be saved, so nothing was saved. Try again in a minute.";
        for (until, does, wrong) in [
            (
                "never",
                Does::Answers,
                json!({ "box-warranty-until": "Nothing lasts for ever." }),
            ),
            ("today", Does::Answers, json!({ "box-warranty": "Not today." })),
            ("2040", Does::Fails, json!({ "_form": failed })),
            ("2040", Does::Panics, json!({ "_form": failed })),
            ("2040", Does::Hangs, json!({ "_form": failed })),
        ] {
            shared.state().save = does;
            logged("");
            let began = Instant::now();
            let typed = json!({ "until": until, "covers": "all" });
            let refused = save(&app, &session, &drawn, "Inkjet", Some(typed)).await;
            let took = began.elapsed().as_secs_f32();
            assert!(does != Does::Hangs || (2.9..4.5).contains(&took), "{took}");
            assert_eq!(after(&app, &refused, &id).await, (Value::Null, wrong), "{does:?}");
            assert_eq!(name_of(&id).await?.as_deref(), Some("Laser"), "{until} {does:?}");
            assert_eq!(kept("warranty", &id).await?.as_deref(), Some("2030 parts"), "{does:?}");
            let said = warned("a box couldn't be stored");
            assert_eq!(said.len(), usize::from(does != Does::Answers), "{said:?}");
            let names_it =
                |line: &String| line.contains("warranty") && line.contains("printers") && !line.contains("2040");
            assert!(said.iter().all(names_it), "{said:?}");
        }

        // So is one that is being added.
        shared.state().save = Does::Fails;
        let refused = add(&app, &session, json!({ "name": "New", "box-warranty": "" })).await;
        let said = says(&app, &refused, "/admin/printers/new").await;
        assert_eq!(said.1, json!({ "_form": failed }));
        assert_eq!(db::table("printers").count().await?, 1);

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_box_that_fails_is_missing_and_the_form_is_not() -> laravel::Result<()> {
    let shared = Shared::default();
    let app = with(&shared);
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let id = printer("Laser").await?;
        for (fields, load) in [
            (Does::Fails, Does::Answers),
            (Does::Panics, Does::Answers),
            (Does::Hangs, Does::Answers),
            (Does::Answers, Does::Fails),
            (Does::Answers, Does::Panics),
            (Does::Answers, Does::Hangs),
        ] {
            let which = format!("{fields:?} {load:?}");
            (shared.state().fields, shared.state().load) = (fields, load);
            let began = Instant::now();
            let drawn = form(&app, &session, &id).await;
            assert!(began.elapsed().as_secs_f32() < 6.5, "{:?}", began.elapsed());
            assert_eq!(drawn["fields"][1]["key"], "box-warranty", "its place says so");
            assert_eq!(drawn["fields"][1]["fields"], json!([]));
            // The rest of the form is saved without it.
            assert_eq!(status(&save(&app, &session, &drawn, &which, None).await), 303);
            assert_eq!(name_of(&id).await?.as_deref(), Some(&*which));
            // Words that were typed before it failed are nobody's to drop.
            let good = json!({ "id": id, "seen": form(&app, &session, &id).await["seen"] });
            let refused = save(&app, &session, &good, "Other", Some(json!({ "until": "2040" }))).await;
            (shared.state().fields, shared.state().load) = Default::default();
            assert_eq!(
                after(&app, &refused, &id).await.1,
                json!({
                    "_form": "What stands in “Warranty” couldn't be saved, so nothing was saved. Try again in a minute."
                }),
                "{which}"
            );
            assert_eq!(name_of(&id).await?.as_deref(), Some(&*which));
            assert_eq!(kept("warranty", &id).await?, None);
        }

        // A record is added without a box that can't say what is in it: nobody saw one.
        shared.state().fields = Does::Fails;
        let added = add(&app, &session, json!({ "name": "New", "box-warranty": "" })).await;
        assert_eq!(status(&added), 302);
        assert_eq!(db::table("printers").count().await?, 2);

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_box_with_a_capability_is_there_for_whoever_holds_it() -> laravel::Result<()> {
    let shared = Shared::default();
    let warranty = Warranty {
        capability: Some("see_warranties"),
        ..Warranty::new(&shared)
    };
    let app = extended(bare(), &shared, vec![warranty]).create();
    app.scope(async || {
        role_with("stranger", &["access_admin"]).await?;
        role_with("clerk", &["access_admin", "see_warranties"]).await?;
        account_as("Bob", "stranger").await?;
        account_as("Eve", "clerk").await?;
        let (bob, eve) = (enter(&app, "Bob").await, enter(&app, "Eve").await);
        let id = printer("Laser").await?;
        put("warranty", &id, "2030", "parts").await?;

        // Bob is told nothing of it, and it takes nothing from him.
        let bobs = form(&app, &bob, &id).await;
        assert_eq!(bobs["fields"].as_array().map(Vec::len), Some(1));
        assert_eq!(bobs["values"], json!({ "name": "Laser" }));
        let list = inertia(&app, &bob, "/admin/printers").await;
        assert!(!list.to_string().to_lowercase().contains("warranty"), "{list}");
        let typed = json!({ "until": "2040", "covers": "all" });
        let refused = save(&app, &bob, &bobs, "Bob's", Some(typed.clone())).await;
        assert_eq!(status(&refused), 403);
        assert_eq!(name_of(&id).await?.as_deref(), Some("Laser"));
        let values = json!({ "name": "New", "box-warranty": typed.to_string() });
        assert_eq!(status(&add(&app, &bob, values).await), 403);
        assert_eq!(db::table("printers").count().await?, 1);
        // A form that was drawn before he lost it sends its empty box still.
        let saved = save(&app, &bob, &bobs, "Bob's", None).await;
        assert_eq!(after(&app, &saved, &id).await.0, UPDATED);
        assert_eq!(
            status(&add(&app, &bob, json!({ "name": "New", "box-warranty": "" })).await),
            302
        );
        assert_eq!(shared.asked(), Vec::<String>::new(), "nothing was asked for him");

        // Eve sees it, and loses her role between the look at what she sent and the change.
        let eves = form(&app, &eve, &id).await;
        assert_eq!(eves["fields"][1]["key"], "box-warranty");
        let list = inertia(&app, &eve, "/admin/printers").await["props"].clone();
        assert_eq!(list["rows"][0]["cells"]["warranty-until"], "2030");
        shared.state().meanwhile = Meanwhile::Demoted;
        let refused = save(&app, &eve, &eves, "Eve's", Some(typed)).await;
        assert_eq!(status(&refused), 403);
        assert_eq!(name_of(&id).await?.as_deref(), Some("Bob's"));
        assert_eq!(kept("warranty", &id).await?.as_deref(), Some("2030 parts"));

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_box_somebody_else_changed_is_not_overwritten() -> laravel::Result<()> {
    let shared = Shared::default();
    let app = with(&shared);
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let id = printer("Laser").await?;
        let stale = "Printer was changed after this form was opened, so nothing was saved. The form shows it as it is \
                     now: make your change again.";

        // Before the form was sent, and between the look at what was sent and the change.
        for meanwhile in [Meanwhile::Nothing, Meanwhile::Changed] {
            put("warranty", &id, "2030", "parts").await?;
            let drawn = form(&app, &session, &id).await;
            if meanwhile == Meanwhile::Nothing {
                put("warranty", &id, "2031", "all").await?;
            }
            shared.state().meanwhile = meanwhile;
            let typed = json!({ "until": "2040", "covers": "all" });
            let refused = save(&app, &session, &drawn, "Inkjet", Some(typed)).await;
            shared.state().meanwhile = Meanwhile::Nothing;
            assert_eq!(
                after(&app, &refused, &id).await,
                (json!(stale), json!({})),
                "{meanwhile:?}"
            );
            assert_eq!(name_of(&id).await?.as_deref(), Some("Laser"), "{meanwhile:?}");
            assert_eq!(
                kept("warranty", &id).await?.as_deref(),
                Some("2031 all"),
                "{meanwhile:?}"
            );
        }

        // Whoever left the box alone doesn't meet whoever changed it.
        let drawn = form(&app, &session, &id).await;
        put("warranty", &id, "2032", "all").await?;
        let saved = save(&app, &session, &drawn, "Inkjet", None).await;
        assert_eq!(after(&app, &saved, &id).await.0, UPDATED);
        assert_eq!(kept("warranty", &id).await?.as_deref(), Some("2032 all"));

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_new_record_takes_what_its_box_held() -> laravel::Result<()> {
    let shared = Shared::default();
    let app = with(&shared);
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let page = inertia(&app, &session, "/admin/printers/new").await["props"].clone();
        assert_eq!(
            page["fields"][1]["first"],
            json!({ "until": "", "covers": "parts", "name": "" })
        );
        assert_eq!(page["values"], json!({ "name": "", "box-warranty": "" }));
        assert_eq!(shared.asked(), Vec::<String>::new(), "there is nothing to load");
        let newest = async || -> laravel::Result<String> {
            let id: Option<i64> = db::table("printers").order_by(db::col("id").desc()).value("id").await?;

            Ok(id.unwrap_or_default().to_string())
        };

        // Untouched, it is stored as it stands.
        add(&app, &session, json!({ "name": "One", "box-warranty": "" })).await;
        assert_eq!(kept("warranty", &newest().await?).await?.as_deref(), Some(" parts"));
        let typed = json!({ "until": "2040", "covers": "all" }).to_string();
        add(&app, &session, json!({ "name": "Two", "box-warranty": typed })).await;
        assert_eq!(kept("warranty", &newest().await?).await?.as_deref(), Some("2040 all"));
        shared.asked();

        // A script that adds a record sends no box, and none is stored.
        let added = app
            .post("/admin/printers")
            .json(json!({ "values": { "name": "Three" } }))
            .with_cookies_from(&session)
            .await;
        assert_eq!(status(&added), 201);
        let three = newest().await?;
        assert_eq!(kept("warranty", &three).await?, None);
        assert_eq!(shared.asked(), Vec::<String>::new());

        // What has to be filled in has to be, also where nobody touched the box.
        shared.state().required = true;
        let refused = add(&app, &session, json!({ "name": "Four", "box-warranty": "" })).await;
        let said = says(&app, &refused, "/admin/printers/new").await;
        assert_eq!(said.1, json!({ "box-warranty-until": "Until is required." }));
        assert_eq!(newest().await?, three);

        Ok(())
    })
    .await
}

#[laravel::test]
async fn columns_are_asked_once_for_the_page_of_a_list() -> laravel::Result<()> {
    let _alone = READS_THE_LOG.lock().await;
    keep_the_log();
    let shared = Shared::default();
    let app = with(&shared);
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let empty = inertia(&app, &session, "/admin/printers").await["props"].clone();
        assert_eq!(empty["resource"]["columns"][1]["key"], "warranty-until");
        assert_eq!(shared.asked(), Vec::<String>::new(), "a list without rows asks nothing");
        let mut ids = Vec::new();
        for number in 0..3 {
            ids.push(printer(&format!("Printer {number}")).await?);
        }
        put("warranty", &ids[1], "2030", "parts").await?;

        let list = inertia(&app, &session, "/admin/printers").await["props"].clone();
        assert_eq!(
            list["resource"]["columns"][1],
            json!({ "key": "warranty-until", "label": "Warranty", "sortable": false, "numeric": false })
        );
        let cells = |list: &Value, row: usize| list["rows"][row]["cells"].clone();
        assert_eq!(cells(&list, 0), json!({ "name": "Printer 0", "warranty-until": "" }));
        assert_eq!(
            cells(&list, 1),
            json!({ "name": "Printer 1", "warranty-until": "2030" })
        );
        assert_eq!(shared.asked(), [format!("cells {}", ids.join(","))]);

        for does in [Does::Fails, Does::Panics, Does::Hangs] {
            shared.state().cells = does;
            logged("");
            let list = inertia(&app, &session, "/admin/printers").await["props"].clone();
            assert_eq!(
                cells(&list, 1),
                json!({ "name": "Printer 1", "warranty-until": "—" }),
                "{does:?}"
            );
            assert_eq!(
                warned("the columns of an extension couldn't be filled").len(),
                1,
                "{does:?}"
            );
        }

        Ok(())
    })
    .await
}

/// Columns alone, on a list of the admin's own.
struct Badges;

impl Extension for Badges {
    fn id(&self) -> &str {
        "badges"
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("number", "Badge").numeric()]
    }

    async fn cells(&self, _: &Request, ids: &[String]) -> laravel::Result<Cells> {
        let badge = |id: &String| (id.clone(), Values::from([("number".to_owned(), format!("7{id}"))]));

        Ok(ids.iter().map(badge).collect())
    }
}

#[laravel::test]
async fn a_column_is_added_to_the_list_of_users() -> laravel::Result<()> {
    let app = bare()
        .with_services(|app| {
            app.admin().extend("users", Badges);
        })
        .create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let list = inertia(&app, &session, "/admin/users").await["props"].clone();
        let columns = list["resource"]["columns"].as_array().expect("columns");
        assert_eq!(
            columns.last(),
            Some(&json!({ "key": "badges-number", "label": "Badge", "sortable": false, "numeric": true }))
        );
        assert_eq!(list["rows"][0]["cells"]["badges-number"], format!("7{}", ada.id));

        Ok(())
    })
    .await
}

#[laravel::test]
async fn what_a_box_kept_goes_with_the_record_that_is_deleted() -> laravel::Result<()> {
    let _alone = READS_THE_LOG.lock().await;
    keep_the_log();
    let shared = Shared::default();
    let app = with(&shared);
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let mut ids = Vec::new();
        for number in 0..3 {
            let id = printer(&format!("Printer {number}")).await?;
            put("warranty", &id, "2030", "parts").await?;
            ids.push(id);
        }
        let delete = async || {
            app.post("/admin/printers/bulk")
                .form_json(json!({ "action": "delete", "ids": &ids[..2] }), &session)
                .await
        };
        let there = async || -> laravel::Result<(i64, i64)> {
            Ok((
                db::table("printers").count().await?.try_into()?,
                db::table("printer_words").count().await?.try_into()?,
            ))
        };
        let failed = "Nothing was deleted: what “Warranty” keeps for it couldn't be deleted. Try again in a minute.";
        for (does, keeps, told) in [
            (Does::Fails, None, failed),
            (Does::Panics, None, failed),
            (Does::Hangs, None, failed),
            (Does::Answers, Some("It is still on loan."), "It is still on loan."),
        ] {
            (shared.state().gone, shared.state().keeps) = (does, keeps);
            logged("");
            let refused = delete().await;
            assert_eq!(says(&app, &refused, "/admin/printers").await.0, told);
            assert_eq!(there().await?, (3, 3), "{does:?}");
            let said = warned("so they weren't either").len();
            assert_eq!(said, usize::from(keeps.is_none()), "{does:?}");
        }
        shared.state().keeps = None;
        shared.asked();
        let deleted = delete().await;
        assert_eq!(shared.asked(), [format!("gone {},{}", ids[0], ids[1])]);
        assert_eq!(says(&app, &deleted, "/admin/printers").await.0, "Deleted.");
        assert_eq!(there().await?, (1, 1));
        assert_eq!(kept("warranty", &ids[2]).await?.as_deref(), Some("2030 parts"));

        // For a list nobody extends nothing is asked, and many go a thousand at a time.
        shared.asked();
        Boxes::gone("accounts", [1, 2]).await?;
        assert_eq!(shared.asked(), Vec::<String>::new());
        db::transaction(async |_| Boxes::gone("printers", 10_001..=11_001).await).await?;
        let asked = shared.asked();
        assert_eq!(asked.len(), 2);
        assert!(asked[0].ends_with(",11000") && asked[1] == "gone 11001");

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_resource_that_forgets_a_box_is_found_out() -> laravel::Result<()> {
    let _alone = READS_THE_LOG.lock().await;
    keep_the_log();
    let shared = Shared::default();
    let app = with(&shared);
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let id = printer("Laser").await?;
        shared.state().forgets = true;
        let drawn = form(&app, &session, &id).await;
        logged("");
        let typed = json!({ "until": "2040", "covers": "all" });
        let saved = save(&app, &session, &drawn, "Inkjet", Some(typed)).await;
        assert_eq!(warned("Boxes::of(request).save(id)").len(), 1);
        assert_eq!(
            after(&app, &saved, &id).await.0,
            "Printer updated. What stands in “Warranty” wasn't: this screen doesn't save it."
        );
        // Nothing was forgotten where nothing was typed.
        let drawn = form(&app, &session, &id).await;
        let saved = save(&app, &session, &drawn, "Laser", None).await;
        assert_eq!(after(&app, &saved, &id).await.0, UPDATED);

        Ok(())
    })
    .await
}

/// Two extensions of one screen have the same names for everything but themselves, and never meet.
#[laravel::test]
async fn two_extensions_do_not_take_each_others_words() -> laravel::Result<()> {
    let shared = Shared::default();
    let other = Warranty {
        id: "price",
        ..Warranty::new(&shared)
    };
    let app = extended(bare(), &shared, vec![Warranty::new(&shared), other]).create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let id = printer("Laser").await?;
        put("price", &id, "old", "parts").await?;
        let typed = |until: &str| json!({ "until": until, "covers": "all" }).to_string();
        let drawn = form(&app, &session, &id).await;
        let values = json!({ "name": "Laser", "box-warranty": typed("2040"), "box-price": typed("cheap") });
        let saved = sends(&app, &session, &drawn, values).await;
        assert_eq!(after(&app, &saved, &id).await.0, UPDATED);
        assert_eq!(kept("warranty", &id).await?.as_deref(), Some("2040 all"));
        assert_eq!(kept("price", &id).await?.as_deref(), Some("cheap all"));
        let list = inertia(&app, &session, "/admin/printers").await["props"].clone();
        assert_eq!(
            list["rows"][0]["cells"],
            json!({ "name": "Laser", "warranty-until": "2040", "price-until": "cheap" })
        );

        // One that refuses takes the other's words back too.
        let drawn = form(&app, &session, &id).await;
        let values = json!({ "name": "Laser", "box-warranty": typed("2050"), "box-price": typed("never") });
        let refused = sends(&app, &session, &drawn, values).await;
        assert_eq!(
            after(&app, &refused, &id).await.1,
            json!({ "box-price-until": "Nothing lasts for ever." })
        );
        assert_eq!(kept("warranty", &id).await?.as_deref(), Some("2040 all"));

        Ok(())
    })
    .await
}

#[laravel::test]
async fn the_application_does_not_start_with_an_extension_it_can_not_show() {
    #[derive(Clone)]
    struct Odd {
        id: &'static str,
        title: Option<&'static str>,
        capability: Option<&'static str>,
        columns: Vec<Column>,
    }

    impl Extension for Odd {
        fn id(&self) -> &str {
            self.id
        }

        fn title(&self) -> Option<&str> {
            self.title
        }

        fn capability(&self) -> Option<&str> {
            self.capability
        }

        fn columns(&self) -> Vec<Column> {
            self.columns.clone()
        }
    }

    let odd = |id| Odd {
        id,
        title: Some("Odd"),
        capability: None,
        columns: Vec::new(),
    };
    let starts = async |on: &'static str, all: Vec<Odd>| {
        let app = bare()
            .with_services(move |app| {
                app.admin().resource(Printers::default());
                for one in &all {
                    app.admin().extend(on, one.clone());
                }
            })
            .create();

        app.boot().await.map_err(|error| error.to_string())
    };
    let with_columns = |columns| Odd { columns, ..odd("seo") };
    for (on, all, says) in [
        (
            "printers",
            vec![odd("Seo")],
            "the extension `Seo` of `printers` needs a name of lowercase letters",
        ),
        (
            "printers",
            vec![odd("seo"), odd("seo")],
            "two extensions of `printers` are named `seo`",
        ),
        (
            "accounts",
            vec![odd("seo")],
            "the extension `seo` has a box for `accounts`, whose package doesn't say",
        ),
        ("users", vec![odd("seo")], "on a person's page is a section"),
        (
            "printers",
            vec![Odd {
                title: None,
                ..odd("seo")
            }],
            "the extension `seo` of `printers` has neither a box nor a column",
        ),
        (
            "printers",
            vec![Odd {
                capability: Some("fly"),
                ..odd("seo")
            }],
            "asks for the capability `fly`, which isn't registered",
        ),
        (
            "printers",
            vec![with_columns(vec![Column::new("a-b", "A")])],
            "a column named `a-b`",
        ),
        (
            "printers",
            vec![with_columns(vec![Column::new("a", "A"), Column::new("a", "B")])],
            "a column named `a`",
        ),
        (
            "printers",
            vec![with_columns(vec![Column::new("a", "A").sortable()])],
            "a sortable column `a`",
        ),
    ] {
        let said = starts(on, all).await.expect_err(says);
        assert!(said.contains(says), "{said}");
    }
    // A column needs no word of the list's own package, and a package that isn't installed is no mistake.
    let column = Odd {
        title: None,
        ..with_columns(vec![Column::new("a", "A")])
    };
    for on in ["accounts", "users", "nowhere"] {
        starts(on, vec![column.clone()]).await.expect(on);
    }
    starts("nowhere", vec![odd("seo")])
        .await
        .expect("a box as little as a column");
}

/// Every statement run since the last look.
#[derive(Clone, Default)]
struct Queries(Arc<Mutex<Vec<String>>>);

impl Queries {
    fn listen() -> Self {
        let queries = Self::default();
        let seen = queries.clone();
        db::listen(move |query| {
            seen.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(query.sql.clone());
        });

        queries
    }

    fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// What a site pays: nothing without an extension, and with some a statement for each on a list and on a form, however
/// many rows there are.
#[laravel::test]
async fn each_extension_costs_a_list_and_a_form_one_statement() -> laravel::Result<()> {
    #[derive(Debug, Default)]
    struct Cost {
        list: (usize, usize),
        form: (usize, usize),
        new: (usize, usize),
        untouched: usize,
        touched: usize,
    }

    let measured = async |many: usize| -> laravel::Result<Cost> {
        let shared = Shared::default();
        let extensions = ["warranty", "price", "place"][..many]
            .iter()
            .map(|id| Warranty {
                id,
                ..Warranty::new(&shared)
            })
            .collect();
        let app = extended(bare(), &shared, extensions).create();
        app.scope(async || {
            account("Ada", true).await?;
            let session = enter(&app, "Ada").await;
            let mut id = String::new();
            for number in 0..20 {
                id = printer(&format!("Printer {number:02}")).await?;
                for kept_by in ["warranty", "price", "place"] {
                    put(kept_by, &id, "2030", "parts").await?;
                }
            }
            inertia(&app, &session, "/admin").await;
            // Beside a sign-in's answer runs a look at how the password came, which nobody waits for.
            sleep(500.milliseconds()).await;
            let queries = Queries::listen();
            let page = async |path: &str| {
                queries.take();
                let page = inertia(&app, &session, path).await;

                (queries.take().len(), page["props"].to_string().len())
            };
            let mut cost = Cost {
                list: page("/admin/printers").await,
                form: page(&format!("/admin/printers/{id}/edit")).await,
                new: page("/admin/printers/new").await,
                ..Cost::default()
            };
            for (name, is_touched) in [("One", false), ("Two", true)] {
                let drawn = form(&app, &session, &id).await;
                let mut values = json!({ "name": name });
                if many > 0 {
                    let typed = json!({ "until": "2041", "covers": "all" }).to_string();
                    values["box-warranty"] = json!(if is_touched { typed } else { String::new() });
                }
                queries.take();
                let saved = sends(&app, &session, &drawn, values).await;
                let run = queries.take().len();
                assert_eq!(after(&app, &saved, &id).await.0, UPDATED);
                *(if is_touched {
                    &mut cost.touched
                } else {
                    &mut cost.untouched
                }) = run;
            }

            Ok(cost)
        })
        .await
    };
    let (none, one, three) = (measured(0).await?, measured(1).await?, measured(3).await?);
    println!("statements and bytes of page data with no, one and three extensions:\n{none:?}\n{one:?}\n{three:?}");
    for (cost, more) in [(&one, 1), (&three, 3)] {
        assert_eq!(cost.list.0 - none.list.0, more, "a list of 20");
        assert_eq!(cost.form.0 - none.form.0, more, "a form");
        assert_eq!(cost.new.0, none.new.0, "an empty form");
        assert_eq!(cost.untouched, none.untouched, "boxes nobody touched");
        assert_eq!(
            cost.touched - none.touched,
            3,
            "one box: read, read again behind the row, written"
        );
    }

    Ok(())
}

/// Two people save the box of one printer at the same moment, and leave the printer itself as it is. The first holds
/// the printer's row for a while. The second waits for it, and is told that the box was changed. Only a resource that
/// holds the row can tell: beside one that doesn't, the later one overwrites what the other stored, and neither hears
/// of it.
#[laravel::test]
async fn two_who_save_one_box_at_once_come_one_after_the_other() -> laravel::Result<()> {
    let shared = Shared::default();
    let builder = builder_on_a_database_of_its_own("admin_two_boxes").await?;
    let app = extended(builder, &shared, vec![Warranty::new(&shared)]).create();
    app.scope(async || {
        app.command("migrate --force").await.assert_exit_code(0);
        account("Ada", true).await?;
        account("Bob", true).await?;
        let (ada, bob) = (enter(&app, "Ada").await, enter(&app, "Bob").await);
        for holds_nothing in [false, true] {
            let id = printer("Laser").await?;
            put("warranty", &id, "2030", "parts").await?;
            let drawn = form(&app, &ada, &id).await;
            {
                let mut state = shared.state();
                (state.takes, state.holds_nothing) = (700, holds_nothing);
            }
            let typed = |until: &str| Some(json!({ "until": until, "covers": "all" }));
            let began = Instant::now();
            let (first, second) = join(save(&app, &ada, &drawn, "Laser", typed("Ada's")), async {
                sleep(250.milliseconds()).await;

                save(&app, &bob, &drawn, "Laser", typed("Bob's")).await
            })
            .await;
            shared.state().takes = 0;
            let took = began.elapsed().as_millis();
            let (first, second) = (
                after(&app, &first, &id).await.0.to_string(),
                after(&app, &second, &id).await.0.to_string(),
            );
            let stored = kept("warranty", &id).await?;
            println!(
                "the row is held: {}; {took} ms; {first} {second} {stored:?}",
                !holds_nothing
            );
            assert!(first.contains(UPDATED), "{first}");
            // SQLite lets one writer in at a time, whatever a resource holds.
            if holds_nothing && on_a_server() {
                assert!(second.contains(UPDATED), "{second}");
                assert_eq!(stored.as_deref(), Some("Bob's all"));
            } else {
                assert!(
                    second.contains("Printer was changed after this form was opened"),
                    "{second}"
                );
                assert_eq!(stored.as_deref(), Some("Ada's all"));
            }
        }

        Ok(())
    })
    .await
}

/// A deadlock that the database breaks in a box's statement reaches whoever opened the change as the database said it,
/// for them to make the change again. It is no failure of the box's.
#[laravel::test]
async fn what_the_database_ends_is_not_the_boxs_failure() -> laravel::Result<()> {
    struct Unlucky;

    impl Extension for Unlucky {
        fn id(&self) -> &str {
            "unlucky"
        }

        fn title(&self) -> Option<&str> {
            Some("Unlucky")
        }

        async fn fields(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
            Ok(vec![Field::text("word", "Word")])
        }

        async fn save(&self, _: &str, _: &Values, _: &Person) -> laravel::Result<Result<(), Invalid>> {
            let sql = if database().0 == "postgres" {
                "do $$ begin raise exception 'met another' using errcode = '40P01'; end $$"
            } else {
                "signal sqlstate '40001' set mysql_errno = 1213, message_text = 'met another'"
            };
            db::default_connection()?.query(sql).unprepared().await?;

            Ok(Ok(()))
        }
    }

    static SAID: Mutex<Vec<String>> = Mutex::new(Vec::new());

    struct Again;

    impl Resource for Again {
        fn slug(&self) -> &str {
            "again"
        }

        fn label(&self) -> &str {
            "Again"
        }

        fn capability(&self, _: Action<'_>) -> &str {
            "access_admin"
        }

        fn columns(&self) -> Vec<Column> {
            Vec::new()
        }

        fn creatable(&self) -> bool {
            true
        }

        fn extendable(&self) -> bool {
            true
        }

        async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
            Ok(Listing::default())
        }

        async fn fields(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
            Ok(vec![Field::text("name", "Name")])
        }

        async fn create(&self, request: &Request, _: &Values) -> laravel::Result<Result<String, Invalid>> {
            let access = Access::of(request).expect("an address of the admin's");
            let boxes = Boxes::of(request);
            let made = access.made_within(5, async |_| boxes.save(1).await).await;
            let Err(error) = made.map(drop) else {
                return Ok(Ok("1".to_owned()));
            };
            let kind = error
                .downcast_ref::<db::DatabaseError>()
                .and_then(db::DatabaseError::as_server_error)
                .map(|server| format!("{:?}", server.kind));
            SAID.lock().unwrap().push(kind.unwrap_or_else(|| format!("{error:#}")));

            Ok(Err(Invalid::form("Met another.")))
        }
    }

    // SQLite has no statement that says such a thing.
    if !on_a_server() {
        return Ok(());
    }
    let app = bare()
        .with_services(|app| {
            app.admin().resource(Again);
            app.admin().extend("again", Unlucky);
        })
        .create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        app.post("/admin/again")
            .form_json(json!({ "values": { "name": "x", "box-unlucky": "" } }), &session)
            .await;
        assert_eq!(*SAID.lock().unwrap(), ["Deadlock"]);

        Ok(())
    })
    .await
}
