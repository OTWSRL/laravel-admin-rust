//! The admin's library, as a form of a package that knows nothing of it asks it: who is offered a
//! file of it, which file stands behind an id, what a save may store, and what the form says when
//! the library has no answer. The library here is a list kept in memory.

mod common;

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use common::*;
use laravel::db;
use laravel::prelude::Request;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use otwdesign_admin::{
    Access, Action, Attachment, Column, Field, Filter, Invalid, Library, ListQuery, Listing, RegistersAdmin, Resource,
    Row, Values,
};
use serde_json::{Value, json};

/// The files there are at the start, by id: two pictures and a paper.
const FILES: [(&str, &str); 3] = [("1", "hills.png"), ("2", "terms.pdf"), ("3", "sea.png")];

/// The library: files by their ids. It says which file stands behind an id, unless it fails.
#[derive(Clone)]
struct Files {
    kept: Arc<Mutex<BTreeMap<String, String>>>,
    /// Every id it was asked about.
    asked: Arc<Mutex<Vec<String>>>,
    /// Whether it can't be read at the moment.
    fails: Arc<AtomicBool>,
    /// The filter that lists pictures, when this library names one.
    pictures: Option<(&'static str, &'static str)>,
    /// What the last list was asked to narrow by.
    narrowed: Arc<Mutex<BTreeMap<String, String>>>,
}

fn file(id: &str, name: &str) -> Attachment {
    let file = Attachment::new(format!("/kept/{id}"), name, "application/octet-stream").title(name);
    if name.ends_with(".png") {
        file.picture(640, 480)
    } else {
        file
    }
}

impl Resource for Files {
    fn slug(&self) -> &str {
        "files"
    }

    fn label(&self) -> &str {
        "Files"
    }

    fn capability(&self, _: Action<'_>) -> &str {
        "see_files"
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("name", "Name")]
    }

    fn grid(&self) -> bool {
        true
    }

    async fn attachment(&self, _: &Request, id: &str) -> laravel::Result<Option<Attachment>> {
        self.asked.lock().unwrap().push(id.to_owned());
        if self.fails.load(Ordering::SeqCst) {
            return Err(laravel::Error::msg("the files can't be read"));
        }

        Ok(self.kept.lock().unwrap().get(id).map(|name| file(id, name)))
    }

    fn pictures(&self) -> Option<(&str, &str)> {
        self.pictures
    }

    async fn filters(&self, _: &Request) -> laravel::Result<Vec<Filter>> {
        // As a library that offers only the kinds it holds: pictures are not among them.
        Ok(vec![
            Filter::new("kind", "All files", [("paper", "Papers")]),
            Filter::new("year", "All years", [("2026", "2026")]),
        ])
    }

    async fn list(&self, _: &Request, query: &ListQuery) -> laravel::Result<Listing> {
        self.narrowed.lock().unwrap().clone_from(&query.filters);
        let kept = self.kept.lock().unwrap();
        let rows: Vec<Row> = kept
            .iter()
            .filter(|(_, name)| {
                query.filters.get("kind").map(String::as_str) != Some("picture") || name.ends_with(".png")
            })
            .map(|(id, name)| {
                let to_come: &[&str] = if name == "sea.png" { &["medium"] } else { &[] };

                Row::new(id)
                    .cell("name", name)
                    .attachment(file(id, name))
                    .sizes_to_come(to_come.iter().copied())
            })
            .collect();

        Ok(Listing {
            total: rows.len() as u64,
            rows,
        })
    }
}

/// A list with a grid that says nothing of the file behind an id.
struct Silent;

impl Resource for Silent {
    fn slug(&self) -> &str {
        "silent"
    }

    fn label(&self) -> &str {
        "Silent"
    }

    fn capability(&self, _: Action<'_>) -> &str {
        "see_files"
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("name", "Name")]
    }

    fn grid(&self) -> bool {
        true
    }

    async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
        Ok(Listing::default())
    }
}

/// A package's records, each with a picture and a paper of the library, written as the admin's
/// README says.
#[derive(Clone, Default)]
struct Posters {
    kept: Arc<Mutex<Vec<Values>>>,
    /// Gives the two fields to everyone, as a package that forgot to ask would.
    careless: bool,
    updates: Arc<AtomicUsize>,
}

impl Posters {
    fn holds(&self, key: &str) -> Option<String> {
        self.kept.lock().unwrap()[0].get(key).cloned()
    }

    fn put(&self, key: &str, id: &str) {
        self.kept.lock().unwrap()[0].insert(key.to_owned(), id.to_owned());
    }
}

impl Resource for Posters {
    fn slug(&self) -> &str {
        "posters"
    }

    fn label(&self) -> &str {
        "Posters"
    }

    fn capability(&self, _: Action<'_>) -> &str {
        "make_posters"
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("name", "Name")]
    }

    fn creatable(&self) -> bool {
        true
    }

    fn editable(&self) -> bool {
        true
    }

    async fn fields(&self, request: &Request, id: Option<&str>) -> laravel::Result<Vec<Field>> {
        let mut fields = vec![Field::text("name", "Name").required()];
        let offered = [
            Field::attachment("picture", "Picture").pictures().buttons(
                "Set picture",
                "Replace picture",
                "Remove picture",
            ),
            Field::attachment("paper", "Paper"),
        ];
        let library = match Access::of(request) {
            Some(access) => Library::of(&access).await?,
            None => None,
        };
        let Some(library) = library else {
            if self.careless {
                fields.extend(offered);
            }
            return Ok(fields);
        };
        let held = id.and_then(|_| self.kept.lock().unwrap().first().cloned());
        for mut field in offered {
            if let Some(id) = held.as_ref().and_then(|held| held.get(&field.key))
                && !id.is_empty()
                && let Some(file) = library.attachment(request, id).await?
            {
                field = field.shows(file);
            }
            fields.push(field);
        }

        Ok(fields)
    }

    async fn find(&self, _: &Request, _: &str) -> laravel::Result<Option<Values>> {
        Ok(self.kept.lock().unwrap().first().cloned())
    }

    async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
        Ok(Listing::default())
    }

    async fn create(&self, _: &Request, values: &Values) -> laravel::Result<Result<String, Invalid>> {
        let mut kept = self.kept.lock().unwrap();
        kept.push(values.clone());

        Ok(Ok((kept.len() - 1).to_string()))
    }

    async fn update(&self, _: &Request, _: &str, values: &Values) -> laravel::Result<Option<Result<(), Invalid>>> {
        self.updates.fetch_add(1, Ordering::SeqCst);
        // What the form had no field for has no value here, and stays as it is.
        self.kept.lock().unwrap()[0].extend(values.clone());

        Ok(Some(Ok(())))
    }
}

/// What an application is made with.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Named {
    /// The library that answers.
    Files,
    /// The list that doesn't say which file stands behind an id.
    Silent,
    /// A list with no grid to choose from.
    Table,
    /// No library.
    Nothing,
}

struct Site {
    app: Application,
    files: Files,
    posters: Posters,
}

/// An application with one poster, whose picture and paper are the files `picture` and `paper`.
fn site(named: Named, pictures: Option<(&'static str, &'static str)>, careless: bool) -> Site {
    let files = Files {
        kept: Arc::new(Mutex::new(
            FILES
                .into_iter()
                .map(|(id, name)| (id.to_owned(), name.to_owned()))
                .collect(),
        )),
        asked: Arc::default(),
        fails: Arc::default(),
        pictures,
        narrowed: Arc::default(),
    };
    let posters = Posters {
        kept: Arc::new(Mutex::new(vec![Values::from([
            ("name".to_owned(), "A poster".to_owned()),
            ("picture".to_owned(), String::new()),
            ("paper".to_owned(), String::new()),
        ])])),
        careless,
        updates: Arc::default(),
    };
    let (library, records) = (files.clone(), posters.clone());
    let app = bare()
        .with_env("APP_DEBUG", "true")
        .with_services(move |app| {
            let admin = app.admin();
            admin.capability("see_files", "See files");
            admin.capability("make_posters", "Make posters");
            admin.resource(library.clone());
            admin.resource(Silent);
            admin.resource(records.clone());
            match named {
                Named::Files => {
                    admin.library("files");
                }
                Named::Silent => {
                    admin.library("silent");
                }
                Named::Table => {
                    admin.library("accounts");
                }
                Named::Nothing => {}
            }
        })
        .create();

    Site { app, files, posters }
}

fn a_site() -> Site {
    site(Named::Files, Some(("kind", "picture")), false)
}

/// Meg makes posters from the library; Pat makes posters and may not see it.
async fn people(app: &Application) -> laravel::Result<(TestResponse, TestResponse)> {
    role_with("maker", &["access_admin", "make_posters", "see_files"]).await?;
    role_with("poster", &["access_admin", "make_posters"]).await?;
    account_as("Meg", "maker").await?;
    account_as("Pat", "poster").await?;

    Ok((enter(app, "Meg").await, enter(app, "Pat").await))
}

async fn form(app: &Application, session: &TestResponse) -> Value {
    inertia(app, session, "/admin/posters/0/edit").await["props"].clone()
}

/// Saves the poster with `pairs`, and answers with what is wrong with it, by field: `null` when
/// it was saved.
async fn save(app: &Application, session: &TestResponse, pairs: &[(&str, &str)]) -> Value {
    let mut sent = vec![("values[name]".to_owned(), "A poster".to_owned())];
    sent.extend(
        pairs
            .iter()
            .map(|(key, value)| (format!("values[{key}]"), (*value).to_owned())),
    );
    let saved = app
        .put("/admin/posters/0/edit")
        .with_cookies_from(session)
        .form(sent)
        .await;
    saved.assert_redirect();

    form_errors(app, &saved).await
}

async fn form_errors(app: &Application, saved: &TestResponse) -> Value {
    let errors = form(app, saved).await["errors"].clone();
    if errors.as_object().is_none_or(serde_json::Map::is_empty) {
        Value::Null
    } else {
        errors
    }
}

fn asked(site: &Site) -> Vec<String> {
    std::mem::take(&mut *site.files.asked.lock().unwrap())
}

#[laravel::test]
async fn a_form_shows_the_file_behind_the_id_it_holds() -> laravel::Result<()> {
    let site = a_site();
    site.app
        .scope(async || {
            let (megs, _) = people(&site.app).await?;

            // Nothing held: the two fields, and nothing asked of the library.
            let props = form(&site.app, &megs).await;
            let fields = &props["fields"];
            assert_eq!(
                (&fields[1]["key"], &fields[2]["key"]),
                (&json!("picture"), &json!("paper"))
            );
            // A field that takes any file says nothing more than it did.
            assert_eq!(fields[1]["pictures"], true);
            assert_eq!(fields[2].get("pictures"), None);
            assert_eq!(
                fields[1]["buttons"],
                json!(["Set picture", "Replace picture", "Remove picture"])
            );
            assert_eq!(fields[2].get("buttons"), None);
            assert_eq!(fields[1].get("attachment"), None);
            assert_eq!(props["library"]["pick"], "/admin/files");
            assert_eq!(asked(&site), Vec::<String>::new());

            // Held: the file each id names, asked once for each.
            site.posters.put("picture", "3");
            site.posters.put("paper", "2");
            let props = form(&site.app, &megs).await;
            assert_eq!(props["fields"][1]["attachment"]["name"], "sea.png");
            assert_eq!(props["fields"][1]["attachment"]["picture"], true);
            assert_eq!(props["fields"][2]["attachment"]["name"], "terms.pdf");
            assert_eq!(asked(&site), ["3", "2"]);

            // What can't be an id is no file either, and the library isn't asked.
            site.posters.put("paper", "..");
            let props = form(&site.app, &megs).await;
            assert_eq!(props["fields"][2].get("attachment"), None);
            assert_eq!(asked(&site), ["3"]);
            site.posters.put("paper", "2");

            // Deleted from the library: the field has no file to show, and nothing fails.
            site.files.kept.lock().unwrap().remove("3");
            let props = form(&site.app, &megs).await;
            assert_eq!(props["fields"][1].get("attachment"), None);
            assert_eq!(props["fields"][2]["attachment"]["name"], "terms.pdf");

            Ok(())
        })
        .await
}

#[laravel::test]
async fn only_a_file_the_library_has_is_stored() -> laravel::Result<()> {
    let site = a_site();
    site.app
        .scope(async || {
            let (megs, _) = people(&site.app).await?;
            let no_picture = json!({ "picture": "Choose a picture for Picture from the library." });
            let no_file = json!({ "paper": "Choose a file for Paper from the library." });

            // A picture, and any file where any is taken: a picture is one.
            assert_eq!(
                save(&site.app, &megs, &[("picture", "1"), ("paper", "2")]).await,
                Value::Null
            );
            assert_eq!(site.posters.holds("picture").as_deref(), Some("1"));
            assert_eq!(
                save(&site.app, &megs, &[("picture", "1"), ("paper", "3")]).await,
                Value::Null
            );
            assert_eq!(site.posters.holds("paper").as_deref(), Some("3"));

            // Refused, each with its field's own words, and nothing stored of the whole save: a file
            // that is no picture, one there never was, one that was deleted, and what can't be an id,
            // about which the library isn't asked.
            site.files.kept.lock().unwrap().remove("2");
            let stored = site.posters.updates.load(Ordering::SeqCst);
            asked(&site);
            site.files
                .kept
                .lock()
                .unwrap()
                .insert("4".to_owned(), "notes.pdf".to_owned());
            for wrong in ["4", "9", "2"] {
                assert_eq!(
                    save(&site.app, &megs, &[("picture", wrong), ("paper", "3")]).await,
                    no_picture,
                    "{wrong}"
                );
                assert!(asked(&site).contains(&wrong.to_owned()), "{wrong}");
            }
            for wrong in ["..", "a\u{1}b"] {
                assert_eq!(
                    save(&site.app, &megs, &[("picture", wrong), ("paper", "3")]).await,
                    no_picture,
                    "{wrong:?}"
                );
                assert!(!asked(&site).contains(&wrong.to_owned()), "{wrong:?}");
            }
            assert_eq!(
                save(&site.app, &megs, &[("picture", "1"), ("paper", "9")]).await,
                no_file
            );
            assert_eq!(site.posters.updates.load(Ordering::SeqCst), stored);
            assert_eq!(site.posters.holds("picture").as_deref(), Some("1"));

            // The same at the form that adds a record.
            let added = site
                .app
                .post("/admin/posters")
                .with_cookies_from(&megs)
                .form([("values[name]", "Another"), ("values[picture]", "4")])
                .await;
            added.assert_redirect_to("/admin/posters/new");
            let errors = inertia(&site.app, &added, "/admin/posters/new").await["props"]["errors"].clone();
            assert_eq!(errors, no_picture);
            assert_eq!(site.posters.kept.lock().unwrap().len(), 1);

            // Emptied, the record has none.
            assert_eq!(
                save(&site.app, &megs, &[("picture", ""), ("paper", "3")]).await,
                Value::Null
            );
            assert_eq!(site.posters.holds("picture").as_deref(), Some(""));

            Ok(())
        })
        .await
}

#[laravel::test]
async fn a_file_sent_back_as_the_record_holds_it_is_not_judged_again() -> laravel::Result<()> {
    let site = a_site();
    site.app
        .scope(async || {
            let (megs, _) = people(&site.app).await?;
            // One that was deleted, and one that is no picture, which something else stored.
            site.posters.put("picture", "7");
            site.posters.put("paper", "8");
            asked(&site);

            // The form says there is no file, and the save asks for none: only the form that is drawn
            // after it does.
            let saved = site
                .app
                .put("/admin/posters/0/edit")
                .with_cookies_from(&megs)
                .form([
                    ("values[name]", "Renamed"),
                    ("values[picture]", "7"),
                    ("values[paper]", "8"),
                ])
                .await;
            saved.assert_redirect();
            assert_eq!(site.posters.holds("name").as_deref(), Some("Renamed"));
            assert_eq!(site.posters.holds("picture").as_deref(), Some("7"));

            // Another field's value is another value: the paper's id is no picture to choose.
            assert_eq!(
                save(&site.app, &megs, &[("picture", "8"), ("paper", "8")]).await,
                json!({ "picture": "Choose a picture for Picture from the library." })
            );

            Ok(())
        })
        .await
}

#[laravel::test]
async fn someone_who_may_not_see_the_library_is_offered_nothing_and_changes_nothing() -> laravel::Result<()> {
    let site = a_site();
    site.app
        .scope(async || {
            let (_, pats) = people(&site.app).await?;
            site.posters.put("picture", "1");
            let props = form(&site.app, &pats).await;
            assert_eq!(props["fields"].as_array().map(Vec::len), Some(1));
            assert_eq!(props["library"], Value::Null);
            assert_eq!(props["values"], json!({ "name": "A poster" }));

            // Sent all the same, by hand: dropped, and what is stored stays.
            assert_eq!(save(&site.app, &pats, &[("picture", "3")]).await, Value::Null);
            assert_eq!(site.posters.holds("picture").as_deref(), Some("1"));
            assert_eq!(asked(&site), Vec::<String>::new());

            Ok(())
        })
        .await
}

/// The admin asks whose field it is, also where the package gave it to everyone.
#[laravel::test]
async fn a_field_given_to_someone_who_may_not_see_the_library_takes_nothing() -> laravel::Result<()> {
    let site = site(Named::Files, None, true);
    site.app
        .scope(async || {
            let (_, pats) = people(&site.app).await?;
            site.posters.put("picture", "1");
            assert_eq!(
                save(&site.app, &pats, &[("picture", "3"), ("paper", "")]).await,
                json!({ "picture": "Choose a picture for Picture from the library." })
            );
            assert_eq!(site.posters.holds("picture").as_deref(), Some("1"));
            assert_eq!(asked(&site), Vec::<String>::new());

            Ok(())
        })
        .await
}

#[laravel::test]
async fn without_a_library_there_is_no_field_and_no_file() -> laravel::Result<()> {
    let site = site(Named::Nothing, None, false);
    site.app
        .scope(async || {
            let (megs, _) = people(&site.app).await?;
            site.posters.put("picture", "1");
            let props = form(&site.app, &megs).await;
            assert_eq!(props["fields"].as_array().map(Vec::len), Some(1));
            assert_eq!(props["library"], Value::Null);
            assert_eq!(save(&site.app, &megs, &[("picture", "3")]).await, Value::Null);
            assert_eq!(site.posters.holds("picture").as_deref(), Some("1"));

            Ok(())
        })
        .await
}

#[laravel::test]
async fn a_list_without_a_grid_is_no_library_and_the_application_does_not_start() {
    // The list of accounts has nothing wrong with it: beside a library, or without one, it starts.
    for named in [Named::Files, Named::Nothing] {
        site(named, None, false)
            .app
            .boot()
            .await
            .expect("the application starts");
    }
    let refused = match site(Named::Table, None, false).app.boot().await {
        Ok(()) => String::new(),
        Err(error) => error.to_string(),
    };
    assert!(
        refused.ends_with(
            "failed: the admin's library is named `accounts`, and that list has no grid to choose a file from: write `fn \
             grid(&self) -> bool { true }` in its resource, and give each of its rows an `Attachment`"
        ),
        "{refused:?}"
    );
}

#[laravel::test]
async fn a_library_that_cant_say_fails_the_page_and_the_save_and_changes_nothing() -> laravel::Result<()> {
    let site = a_site();
    site.app
        .scope(async || {
            let (megs, _) = people(&site.app).await?;
            site.posters.put("picture", "1");
            let open = async |to: &str| site.app.get(to).with_cookies_from(&megs).await.status().as_u16();
            let send = async |picture: &str| {
                site.app
                    .put("/admin/posters/0/edit")
                    .with_cookies_from(&megs)
                    .form([
                        ("values[name]", "Renamed"),
                        ("values[picture]", picture),
                        ("values[paper]", ""),
                    ])
                    .await
                    .status()
                    .as_u16()
            };
            site.files.fails.store(true, Ordering::SeqCst);

            // Never shown as empty: a save of that would take the picture off the record.
            assert_eq!(open("/admin/posters/0/edit").await, 500);
            assert_eq!(send("3").await, 500);
            assert_eq!(site.posters.holds("picture").as_deref(), Some("1"));
            assert_eq!(site.posters.holds("name").as_deref(), Some("A poster"));
            // What asks nothing of the library works: the form that adds a record.
            assert_eq!(open("/admin/posters/new").await, 200);

            // It can be read again, and everything is as it was.
            site.files.fails.store(false, Ordering::SeqCst);
            assert_eq!(
                form(&site.app, &megs).await["fields"][1]["attachment"]["name"],
                "hills.png"
            );

            Ok(())
        })
        .await
}

#[laravel::test]
async fn a_library_that_never_says_which_file_is_told_so() -> laravel::Result<()> {
    let site = site(Named::Silent, None, false);
    site.app
        .scope(async || {
            let (megs, _) = people(&site.app).await?;
            // Nothing held, nothing asked: the form opens.
            assert_eq!(form(&site.app, &megs).await["library"]["pick"], "/admin/silent");
            let chosen = site
                .app
                .put("/admin/posters/0/edit")
                .header("accept", "application/json")
                .with_cookies_from(&megs)
                .form([("values[name]", "A poster"), ("values[picture]", "1")])
                .await;
            assert_eq!(chosen.status().as_u16(), 500);
            // What a developer reads, on the page and in the log.
            assert_eq!(
                chosen.json()["message"],
                "the admin resource `silent` is asked for the file behind an id and doesn't say which it is: \
                 implement `Resource::attachment` for it"
            );

            Ok(())
        })
        .await
}

/// Such as a library of papers for the people who work there. Its site's page asks for a file, and somebody signed in is no
/// exception: the page is the same for everybody.
#[laravel::test]
async fn a_library_that_says_nothing_of_visitors_keeps_its_files_and_the_log_says_why() -> laravel::Result<()> {
    keep_the_log();
    let app = bare()
        .with_services(|app| {
            app.admin().capability("see_files", "See the files");
            app.admin().resource(Silent);
            app.admin().library("silent");
        })
        .create();
    app.scope(async || {
        warned("");
        for _ in 0..3 {
            assert!(Library::for_visitors(&[1, 2]).await?.is_empty());
        }
        let said = warned("which of them visitors may see");
        assert_eq!(said.len(), 1, "it is said once: {said:?}");
        assert!(
            said[0].contains("silent") && said[0].contains("Resource::for_visitors"),
            "{said:?}"
        );

        Ok(())
    })
    .await
}

#[laravel::test]
async fn the_chooser_of_a_field_of_pictures_lists_pictures() -> laravel::Result<()> {
    let site = a_site();
    site.app
        .scope(async || {
            let (megs, _) = people(&site.app).await?;
            let pick = async |query: &str| {
                let read = site
                    .app
                    .get(format!("/admin/files/pick{query}"))
                    .with_cookies_from(&megs)
                    .await;
                read.assert_ok();

                read.json()
            };
            let offered = |read: &Value| -> Vec<String> {
                let filters = read["filters"].as_array().unwrap();

                filters
                    .iter()
                    .map(|filter| filter["key"].as_str().unwrap().to_owned())
                    .collect()
            };

            let all = pick("").await;
            assert_eq!(
                (&all["total"], offered(&all)),
                (&json!(3), vec!["kind".to_owned(), "year".to_owned()])
            );
            // The library's own filter is chosen, though this one doesn't offer the choice, and is no
            // longer the person's to change. The others are.
            let pictures = pick("?pictures=1&filter[kind]=paper&filter[year]=2026").await;
            assert_eq!(
                (&pictures["total"], offered(&pictures)),
                (&json!(2), vec!["year".to_owned()])
            );
            assert_eq!(
                *site.files.narrowed.lock().unwrap(),
                BTreeMap::from([
                    ("kind".to_owned(), "picture".to_owned()),
                    ("year".to_owned(), "2026".to_owned())
                ])
            );
            // Nothing else in its place asks for them.
            for other in ["?pictures=0", "?pictures=", "?pictures=true"] {
                assert_eq!(pick(other).await["total"], 3, "{other}");
            }

            Ok(())
        })
        .await
}

#[laravel::test]
async fn the_chooser_asks_again_for_the_file_of_one_record() -> laravel::Result<()> {
    let site = a_site();
    site.app
        .scope(async || {
            let (megs, pats) = people(&site.app).await?;
            let again = async |session: &TestResponse, path: &str| {
                let sent = site.app.get(path).with_cookies_from(session);

                sent.header("accept", "application/json").await
            };

            let listed = statements(again(&megs, "/admin/files/pick")).await;
            asked(&site);
            let one = statements(async {
                let answer = again(&megs, "/admin/files/pick?id=1").await;
                answer.assert_ok();
                let read = answer.json();
                assert_eq!(read["file"]["name"], "hills.png");
                assert_eq!(read["rows"], Value::Null, "the list isn't in the answer: {read}");
            })
            .await;
            assert_eq!(asked(&site), ["1"]);
            // This library's list runs no statement: what is left is who asks.
            assert_eq!(one, listed);

            // No such file, and what can't be an id at all: the library isn't asked about that.
            assert_eq!(
                again(&megs, "/admin/files/pick?id=9").await.json(),
                json!({ "file": null })
            );
            assert_eq!(asked(&site), ["9"]);
            for id in ["..", "1%092", &"1".repeat(500)] {
                let answer = again(&megs, &format!("/admin/files/pick?id={id}")).await;
                assert_eq!(answer.json(), json!({ "file": null }), "{id}");
            }
            assert_eq!(asked(&site), Vec::<String>::new());

            // Whoever may not see the list, nobody at all, and a list that is not the library.
            again(&pats, "/admin/files/pick?id=1").await.assert_status(403);
            let nobody = site.app.get("/admin/files/pick?id=1");
            nobody.header("accept", "application/json").await.assert_status(401);
            again(&megs, "/admin/silent/pick?id=1").await.assert_status(404);
            again(&megs, "/admin/silent/pick").await.assert_ok();
            assert_eq!(asked(&site), Vec::<String>::new());

            // What can't be read is no "there is no such file".
            site.files.fails.store(true, Ordering::SeqCst);
            again(&megs, "/admin/files/pick?id=1").await.assert_status(500);

            Ok(())
        })
        .await
}

#[laravel::test]
async fn a_question_for_one_file_leaves_the_word_that_waits_for_the_next_page() -> laravel::Result<()> {
    let site = a_site();
    site.app
        .scope(async || {
            let (megs, _) = people(&site.app).await?;
            let saved = site
                .app
                .put("/admin/posters/0/edit")
                .with_cookies_from(&megs)
                .form([("values[name]", "A poster")])
                .await;
            saved.assert_redirect();
            for _ in 0..3 {
                let again = site.app.get("/admin/files/pick?id=1").with_cookies_from(&saved).await;
                again.assert_ok();
            }
            let page = inertia(&site.app, &saved, "/admin/posters/0/edit").await;
            assert_eq!(page["props"]["admin"]["notice"]["message"], "Item updated.", "{page}");
            let page = inertia(&site.app, &saved, "/admin/posters/0/edit").await;
            assert_eq!(page["props"]["admin"]["notice"], Value::Null, "it is said once");

            Ok(())
        })
        .await
}

#[laravel::test]
async fn only_the_chooser_is_told_which_sizes_are_still_to_come() -> laravel::Result<()> {
    let site = a_site();
    site.app
        .scope(async || {
            let (megs, _) = people(&site.app).await?;
            let read = site.app.get("/admin/files/pick").with_cookies_from(&megs).await.json();
            let to_come: Vec<&Value> = read["rows"]
                .as_array()
                .unwrap()
                .iter()
                .map(|row| &row["sizes_to_come"])
                .collect();
            assert_eq!(to_come, [&Value::Null, &Value::Null, &json!(["medium"])]);
            for path in ["/admin/files", "/admin/files?mode=list"] {
                let page = inertia(&site.app, &megs, path).await;
                assert_eq!(page["props"]["rows"].as_array().map(Vec::len), Some(3), "{path}");
                assert!(!page.to_string().contains("sizes_to_come"), "{path}: {page}");
            }

            Ok(())
        })
        .await
}

#[laravel::test]
async fn a_library_that_names_no_filter_for_pictures_is_asked_for_all_it_has() -> laravel::Result<()> {
    let site = site(Named::Files, None, false);
    site.app
        .scope(async || {
            let (megs, _) = people(&site.app).await?;
            let read = site
                .app
                .get("/admin/files/pick?pictures=1")
                .with_cookies_from(&megs)
                .await;
            read.assert_ok();
            let read = read.json();
            assert_eq!(read["total"], 3);
            assert_eq!(read["filters"][0]["key"], "kind");

            Ok(())
        })
        .await
}

/// Every statement run while `ask` is answered.
async fn statements<T>(ask: impl Future<Output = T>) -> usize {
    let run = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&run);
    db::listen(move |_| {
        counted.fetch_add(1, Ordering::SeqCst);
    });
    ask.await;

    run.load(Ordering::SeqCst)
}

#[laravel::test]
async fn asking_for_the_library_costs_the_admin_no_query() -> laravel::Result<()> {
    let site = a_site();
    site.app
        .scope(async || {
            let (megs, pats) = people(&site.app).await?;
            site.posters.put("picture", "1");
            // Who is asking and what they hold: two, on every page of the admin.
            for session in [&megs, &pats] {
                assert_eq!(statements(form(&site.app, session)).await, 2);
            }

            Ok(())
        })
        .await
}
