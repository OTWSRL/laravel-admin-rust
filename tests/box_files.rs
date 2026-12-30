//! A picture or a file of the library in a box that a package has on another's form ([`Extension`], [`Field::attachment`]):
//! what the form is told, what the library is asked, and what a save hands on.

mod common;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use common::*;
use laravel::db;
use laravel::prelude::*;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use otwdesign_admin::{
    Access, Action, Attachment, Boxes, Column, Extension, Field, Invalid, Library, ListQuery, Listing, Person,
    RegistersAdmin, Resource, Row, Values, When,
};
use serde_json::{Value, json};
use spatie_permission::PermissionRegistrar;

/// What the library does when it is asked for files.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Does {
    #[default]
    Answers,
    Fails,
    Hangs,
    /// Hands out a file nobody asked for, and one of its own under another's id.
    Chats,
}

#[derive(Clone, Copy)]
enum Meanwhile {
    /// Somebody else saves this picture.
    Chose(&'static str),
    /// The makers of albums may not see the library any more.
    Lost,
}

#[derive(Default)]
struct State {
    /// The files there are, by id.
    files: BTreeMap<String, String>,
    /// Every question the library was asked.
    asked: Vec<String>,
    does: Does,
    /// The site its pictures come from.
    bucket: Option<&'static str>,
    /// What the packages were asked to load and to store.
    told: Vec<String>,
    /// Whose the albums are, by the user's id: for others the form isn't there.
    whose: Option<String>,
    /// What happens between the moment a save was judged and the one at which it is made.
    meanwhile: Option<Meanwhile>,
    required: bool,
    disabled: bool,
    /// What a new album's picture starts with.
    initial: &'static str,
    /// The file the package says it has, as if that were its to say.
    shows: bool,
    /// Whether albums are added beside their list.
    is_beside: bool,
}

#[derive(Clone, Default)]
struct Shared(Arc<Mutex<State>>);

impl Shared {
    fn new() -> Self {
        let shared = Self::default();
        shared.state().files = [("1", "hills.png"), ("2", "terms.pdf"), ("3", "sea.png")]
            .map(|(id, name)| (id.to_owned(), name.to_owned()))
            .into();

        shared
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn asked(&self) -> Vec<String> {
        std::mem::take(&mut self.state().asked)
    }

    fn told(&self) -> Vec<String> {
        std::mem::take(&mut self.state().told)
    }
}

fn file(id: &str, name: &str) -> Attachment {
    let file = Attachment::new(format!("/kept/{id}"), name, "application/octet-stream").title(name);
    if name.ends_with(".png") {
        file.picture(640, 480)
    } else {
        file
    }
}

/// The library: it answers for several files at once.
struct Files(Shared);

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

    async fn picture_sources(&self, _: &Request) -> laravel::Result<Vec<String>> {
        Ok(self.0.state().bucket.map(str::to_owned).into_iter().collect())
    }

    async fn attachment(&self, _: &Request, id: &str) -> laravel::Result<Option<Attachment>> {
        self.0.state().asked.push(format!("one: {id}"));

        Ok(self.0.state().files.get(id).map(|name| file(id, name)))
    }

    async fn attachments(&self, _: &Request, ids: &[String]) -> laravel::Result<Vec<(String, Attachment)>> {
        let does = {
            let mut state = self.0.state();
            state.asked.push(ids.join(" "));
            state.does
        };
        match does {
            Does::Fails => return Err(laravel::Error::msg("the files can't be read")),
            Does::Hangs => std::future::pending::<()>().await,
            Does::Chats => return Ok(vec![("9".to_owned(), file("9", "nobody-asked.png"))]),
            Does::Answers => {}
        }
        let state = self.0.state();

        Ok(ids
            .iter()
            .filter_map(|id| Some((id.clone(), file(id, state.files.get(id)?))))
            .collect())
    }

    async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
        Ok(Listing::default())
    }
}

fn key(id: &str) -> i64 {
    id.parse().unwrap_or_default()
}

/// Albums, whose package knows nothing of files.
struct Albums(Shared);

impl Resource for Albums {
    fn slug(&self) -> &str {
        "albums"
    }

    fn label(&self) -> &str {
        "Albums"
    }

    fn noun(&self) -> (&str, &str) {
        ("album", "albums")
    }

    fn capability(&self, _: Action<'_>) -> &str {
        "make_albums"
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

    fn extendable(&self) -> bool {
        true
    }

    fn adds_beside_list(&self) -> bool {
        self.0.state().is_beside
    }

    async fn fields(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
        Ok(vec![Field::text("name", "Name").required()])
    }

    async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
        Ok(Listing {
            rows: vec![Row::new(1).cell("name", "One")],
            total: 1,
        })
    }

    async fn find(&self, request: &Request, id: &str) -> laravel::Result<Option<Values>> {
        let whose = self.0.state().whose.clone();
        if let Some(whose) = whose
            && Access::of(request).is_none_or(|access| access.user_id() != whose)
        {
            return Ok(None);
        }
        let name = db::table("printers")
            .filter(db::col("id").eq(key(id)))
            .value::<String>("name")
            .await?;

        Ok(name.map(|name| Values::from([("name".to_owned(), name)])))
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
        let meanwhile = self.0.state().meanwhile;
        match meanwhile {
            Some(Meanwhile::Chose(picture)) => put("sharing", id, "", picture).await?,
            Some(Meanwhile::Lost) => may_see_files(false).await?,
            None => {}
        }
        access
            .made_within(8, async |_| {
                db::table("printers")
                    .filter(db::col("id").eq(key(id)))
                    .update(db::values! { name: values["name"].clone() })
                    .await?;

                boxes.save(id).await
            })
            .await?
            .said(|(), _| ())?;

        Ok(Some(Ok(())))
    }
}

/// What a package keeps for an album: some words and one file.
async fn put(kept_by: &str, id: &str, words: &str, file: &str) -> laravel::Result<()> {
    db::table("printer_words")
        .upsert(
            db::values! {
                kept_by: kept_by.to_owned(),
                printer_id: key(id),
                until: words.to_owned(),
                covers: file.to_owned(),
            },
            ["kept_by", "printer_id"],
            ["until", "covers"],
        )
        .await?;

    Ok(())
}

#[derive(db::FromRow)]
struct Kept {
    until: String,
    covers: String,
}

/// The words and the file that are stored for the album `id`.
async fn kept(kept_by: &str, id: &str) -> laravel::Result<Option<(String, String)>> {
    let kept: Vec<Kept> = db::table("printer_words")
        .filter(db::col("kept_by").eq(kept_by.to_owned()) & db::col("printer_id").eq(key(id)))
        .get()
        .await?;

    Ok(kept.into_iter().next().map(|kept| (kept.until, kept.covers)))
}

fn holds(words: &str, file: &str) -> Option<(String, String)> {
    Some((words.to_owned(), file.to_owned()))
}

/// The picture shown where an album is shared.
struct Sharing(Shared);

impl Extension for Sharing {
    fn id(&self) -> &str {
        "sharing"
    }

    fn title(&self) -> Option<&str> {
        Some("Sharing")
    }

    async fn fields(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
        let state = self.0.state();
        let mut picture = Field::attachment("picture", "Picture").pictures();
        if state.required {
            picture = picture.required();
        }
        if state.disabled {
            picture = picture.disabled();
        }
        if state.shows {
            picture = picture.shows(file("77", "the-packages-own-word.png"));
        }

        Ok(vec![Field::text("words", "Words"), picture.initial(state.initial)])
    }

    async fn load(&self, id: &str) -> laravel::Result<Values> {
        self.0.state().told.push(format!("load {id}"));
        let kept = kept("sharing", id).await?;

        Ok(kept.map_or_else(Values::new, |(words, picture)| {
            Values::from([("words".to_owned(), words), ("picture".to_owned(), picture)])
        }))
    }

    async fn save(&self, id: &str, values: &Values, _: &Person) -> laravel::Result<Result<(), Invalid>> {
        self.0.state().told.push(format!("save {values:?}"));
        // As a package writes it that thinks of nobody who can't see the picture.
        let of = |key: &str| values.get(key).cloned().unwrap_or_default();
        put("sharing", id, &of("words"), &of("picture")).await?;

        Ok(Ok(()))
    }
}

/// What was paid for an album: any file, for those that were bought.
struct Receipt;

impl Extension for Receipt {
    fn id(&self) -> &str {
        "receipt"
    }

    fn title(&self) -> Option<&str> {
        Some("Receipt")
    }

    async fn fields(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
        Ok(vec![
            Field::select("came", "Came", [("gift", "As a gift"), ("bought", "From a shop")])
                .required()
                .initial("gift"),
            Field::attachment("paper", "Paper").when(When::is("came", "bought")),
        ])
    }

    async fn load(&self, id: &str) -> laravel::Result<Values> {
        let kept = kept("receipt", id).await?;

        Ok(kept.map_or_else(Values::new, |(came, paper)| {
            Values::from([("came".to_owned(), came), ("paper".to_owned(), paper)])
        }))
    }

    async fn save(&self, id: &str, values: &Values, _: &Person) -> laravel::Result<Result<(), Invalid>> {
        let paper = values
            .get("paper")
            .cloned()
            .unwrap_or_else(|| "not handed on".to_owned());
        put("receipt", id, &values["came"], &paper).await?;

        Ok(Ok(()))
    }
}

/// A box that holds a file and nothing else.
struct Cover;

impl Extension for Cover {
    fn id(&self) -> &str {
        "cover"
    }

    fn title(&self) -> Option<&str> {
        Some("Cover")
    }

    async fn fields(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
        Ok(vec![Field::attachment("cover", "Cover")])
    }

    async fn load(&self, id: &str) -> laravel::Result<Values> {
        let kept = kept("cover", id).await?;

        Ok(kept.map_or_else(Values::new, |(_, cover)| Values::from([("cover".to_owned(), cover)])))
    }

    async fn save(&self, id: &str, values: &Values, _: &Person) -> laravel::Result<Result<(), Invalid>> {
        put("cover", id, "", &values["cover"]).await?;

        Ok(Ok(()))
    }
}

/// A box without a file.
struct Plain;

impl Extension for Plain {
    fn id(&self) -> &str {
        "plain"
    }

    fn title(&self) -> Option<&str> {
        Some("Plain")
    }

    async fn fields(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
        Ok(vec![Field::text("note", "Note")])
    }
}

/// Which boxes an application has, and whether it has a library.
#[derive(Clone, Copy, PartialEq)]
enum With {
    Everything,
    NoLibrary,
    PlainAlone,
}

fn site(shared: &Shared, with: With) -> Application {
    let shared = shared.clone();

    bare()
        .with_services(move |app| {
            let admin = app.admin();
            admin.capability("see_files", "See files");
            admin.capability("make_albums", "Make albums");
            admin.resource(Files(shared.clone()));
            admin.resource(Albums(shared.clone()));
            admin.extend("albums", Plain);
            if with != With::PlainAlone {
                admin.extend("albums", Sharing(shared.clone()));
                admin.extend("albums", Receipt);
                admin.extend("albums", Cover);
            }
            if with != With::NoLibrary {
                admin.library("files");
            }
        })
        .create()
}

/// Meg makes albums with files of the library; Pat makes albums and may not see it.
async fn people(app: &Application) -> laravel::Result<(TestResponse, TestResponse)> {
    role_with("maker", &["access_admin", "make_albums", "see_files"]).await?;
    role_with("writer", &["access_admin", "make_albums"]).await?;
    account_as("Meg", "maker").await?;
    account_as("Pat", "writer").await?;

    Ok((enter(app, "Meg").await, enter(app, "Pat").await))
}

/// Whether the makers of albums may see the library, from now on.
async fn may_see_files(may: bool) -> laravel::Result<()> {
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;
    let role = registrar.find_role("maker", "web", None).await?;
    let role = registrar.role(&role).await?;
    if may {
        role.give_permission_to("see_files").await
    } else {
        role.revoke_permission_to("see_files").await
    }
}

async fn album() -> laravel::Result<String> {
    let id: i64 = db::table("printers")
        .insert_get_id(db::values! { name: "Summer".to_owned() }, "id")
        .await?;

    Ok(id.to_string())
}

fn status(response: &TestResponse) -> u16 {
    response.status().as_u16()
}

async fn form(app: &Application, session: &TestResponse, id: &str) -> Value {
    inertia(app, session, &format!("/admin/albums/{id}/edit")).await["props"].clone()
}

/// The box named `id` on a form, `null` where there is none.
fn the_box<'a>(form: &'a Value, id: &str) -> &'a Value {
    let key = format!("box-{id}");

    form["fields"]
        .as_array()
        .expect("fields")
        .iter()
        .find(|field| field["key"] == key.as_str())
        .unwrap_or(&Value::Null)
}

/// The file that draws a box, without the hash of what is in it.
fn drawn_by(shown: &Value) -> &str {
    let src = shown["src"].as_str().expect("an address");

    src.split_once("?id=").expect("a hash").0
}

/// Saves the form as `drawn`, with `typed` in the box `sharing` where it was typed into.
async fn save(app: &Application, session: &TestResponse, drawn: &Value, boxes: &[(&str, Value)]) -> TestResponse {
    let id = drawn["id"].as_str().expect("a record");
    let mut values = json!({ "name": "Summer" });
    for (name, typed) in boxes {
        values[format!("box-{name}")] = json!(typed.to_string());
    }

    app.put(format!("/admin/albums/{id}/edit"))
        .json(json!({ "seen": drawn["seen"], "values": values }))
        .header("accept", "text/html, application/xhtml+xml")
        .header("x-inertia", "true")
        .with_cookies_from(session)
        .await
}

async fn add(app: &Application, session: &TestResponse, boxes: &[(&str, &str)]) -> TestResponse {
    let mut values = json!({ "name": "Winter" });
    for (name, typed) in boxes {
        values[format!("box-{name}")] = json!(typed);
    }

    app.post("/admin/albums")
        .json(json!({ "values": values }))
        .header("accept", "text/html, application/xhtml+xml")
        .header("x-inertia", "true")
        .with_cookies_from(session)
        .await
}

/// What the page says after a request: the notice over it, and what is wrong in the form.
async fn says(app: &Application, answer: &TestResponse, page: &str) -> (Value, Value) {
    let status = answer.status().as_u16();
    assert!((302..304).contains(&status), "{status}");
    let page = inertia(app, answer, page).await;

    (
        page["props"]["admin"]["notice"]["message"].clone(),
        page["props"]["errors"].clone(),
    )
}

async fn after(app: &Application, answer: &TestResponse, id: &str) -> (Value, Value) {
    says(app, answer, &format!("/admin/albums/{id}/edit")).await
}

/// The album that was added last.
async fn last() -> laravel::Result<String> {
    let id: Option<i64> = db::table("printers").max("id").await?;

    Ok(id.expect("an album").to_string())
}

const UPDATED: &str = "Album updated.";
const STALE: &str = "Album was changed after this form was opened, so nothing was saved. The form shows it as it is \
                     now: make your change again.";

fn no_picture(key: &str) -> Value {
    json!({ key: "Choose a picture for Picture from the library." })
}

fn nothing() -> Value {
    json!({})
}

#[laravel::test]
async fn a_box_shows_the_files_it_holds_and_the_library_is_asked_once() -> laravel::Result<()> {
    let shared = Shared::new();
    let app = site(&shared, With::Everything);
    app.scope(async || {
        let (megs, _) = people(&app).await?;
        let id = album().await?;

        // Nothing held: the fields, where the library is, and no question.
        let drawn = form(&app, &megs, &id).await;
        let sharing = the_box(&drawn, "sharing");
        assert_eq!(drawn_by(sharing), "/vendor/admin/box-files.js");
        assert_eq!(sharing["fields"][1]["key"], "picture");
        assert_eq!(sharing["fields"][1]["pictures"], true);
        assert_eq!(sharing["fields"][1].get("attachment"), None);
        assert_eq!(sharing["first"], json!({ "words": "", "picture": "" }));
        assert_eq!(sharing["files"]["pick"], "/admin/files");
        assert!(
            sharing["files"]["src"]
                .as_str()
                .unwrap()
                .starts_with("/vendor/admin/media.js?id=")
        );
        assert_eq!(sharing["files"].get("uploads"), None);
        // The form itself has no such field, and a box without one is the box it was.
        assert_eq!(drawn["library"], Value::Null);
        assert_eq!(drawn_by(the_box(&drawn, "plain")), "/vendor/admin/box.js");
        assert_eq!(the_box(&drawn, "plain").get("files"), None);
        assert_eq!(shared.asked(), Vec::<String>::new());

        // Three boxes hold four files, one of them twice: one question, and each file is asked for once. The one
        // behind a choice that isn't made is there for when it is.
        put("sharing", &id, "Look", "3").await?;
        put("receipt", &id, "gift", "2").await?;
        put("cover", &id, "", "3").await?;
        let drawn = form(&app, &megs, &id).await;
        assert_eq!(the_box(&drawn, "sharing")["fields"][1]["attachment"]["name"], "sea.png");
        assert_eq!(
            the_box(&drawn, "receipt")["fields"][1]["attachment"]["name"],
            "terms.pdf"
        );
        assert_eq!(the_box(&drawn, "cover")["fields"][0]["attachment"]["name"], "sea.png");
        assert_eq!(shared.asked(), ["2 3"]);

        // The form for a new one shows what it starts with.
        shared.state().initial = "1";
        let new = inertia(&app, &megs, "/admin/albums/new").await["props"].clone();
        assert_eq!(the_box(&new, "sharing")["fields"][1]["attachment"]["name"], "hills.png");
        assert_eq!(shared.asked(), ["1"]);

        // What the package says of a file by itself is not what is shown.
        shared.state().shows = true;
        let drawn = form(&app, &megs, &id).await;
        assert_eq!(the_box(&drawn, "sharing")["fields"][1]["attachment"]["name"], "sea.png");
        put("sharing", &id, "Look", "").await?;
        let drawn = form(&app, &megs, &id).await;
        assert_eq!(the_box(&drawn, "sharing")["fields"][1].get("attachment"), None);

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_form_without_such_a_box_is_told_nothing_of_the_library() -> laravel::Result<()> {
    let shared = Shared::new();
    // A box without a file, and a site without a library.
    for with in [With::PlainAlone, With::NoLibrary] {
        let app = site(&shared, with);
        app.scope(async || {
            let (megs, _) = people(&app).await?;
            let id = album().await?;
            put("sharing", &id, "Look", "3").await?;
            put("cover", &id, "", "3").await?;
            let drawn = form(&app, &megs, &id).await;
            assert_eq!(drawn_by(the_box(&drawn, "plain")), "/vendor/admin/box.js");
            assert!(!drawn.to_string().contains("box-files.js"), "{drawn}");
            assert!(!drawn.to_string().contains("media.js"), "{drawn}");
            assert!(!drawn.to_string().contains("sea.png"), "{drawn}");
            assert_eq!(shared.asked(), Vec::<String>::new());
            if with == With::NoLibrary {
                let sharing = the_box(&drawn, "sharing");
                assert_eq!(sharing["first"], json!({ "words": "Look" }));
                assert_eq!(sharing["fields"].as_array().map(Vec::len), Some(1));
                assert_eq!(drawn_by(sharing), "/vendor/admin/box.js");
                assert_eq!(the_box(&drawn, "cover"), &Value::Null);

                // Its other words are saved, and the file stays for when there is a library again.
                let saved = save(&app, &megs, &drawn, &[("sharing", json!({ "words": "Look here" }))]).await;
                assert_eq!(after(&app, &saved, &id).await, (json!(UPDATED), nothing()));
                assert_eq!(kept("sharing", &id).await?, holds("Look here", "3"));
            }

            Ok::<_, laravel::Error>(())
        })
        .await?;
    }

    Ok(())
}

#[laravel::test]
async fn only_a_file_the_library_has_is_stored_from_a_box() -> laravel::Result<()> {
    let shared = Shared::new();
    let app = site(&shared, With::Everything);
    app.scope(async || {
        let (megs, _) = people(&app).await?;
        let id = album().await?;
        let drawn = form(&app, &megs, &id).await;
        let chosen = |picture: &str| [("sharing", json!({ "words": "Look", "picture": picture }))];

        // No file, no picture, and what can't be an id: the same words, at the field, and nothing is saved.
        for (wrong, asked) in [("8", vec!["8"]), ("2", vec!["2"]), ("..", vec![])] {
            let saved = save(&app, &megs, &drawn, &chosen(wrong)).await;
            assert_eq!(shared.asked(), asked, "{wrong}");
            let said = after(&app, &saved, &id).await;
            assert_eq!(said, (Value::Null, no_picture("box-sharing-picture")), "{wrong}");
            assert_eq!(kept("sharing", &id).await?, None, "{wrong}");
        }

        // The files of two boxes: one question, and the problems of both.
        let both = [
            ("sharing", json!({ "words": "", "picture": "2" })),
            ("cover", json!({ "cover": "8" })),
        ];
        let saved = save(&app, &megs, &drawn, &both).await;
        assert_eq!(shared.asked(), ["2 8"]);
        assert_eq!(
            after(&app, &saved, &id).await.1,
            json!({
                "box-sharing-picture": "Choose a picture for Picture from the library.",
                "box-cover-cover": "Choose a file for Cover from the library.",
            })
        );

        // A library that answers for others than those it was asked for is not believed.
        shared.state().does = Does::Chats;
        let saved = save(&app, &megs, &drawn, &chosen("1")).await;
        assert_eq!(after(&app, &saved, &id).await.1, no_picture("box-sharing-picture"));
        shared.state().does = Does::Answers;

        shared.asked();
        let saved = save(&app, &megs, &drawn, &chosen("1")).await;
        assert_eq!(shared.asked(), ["1"]);
        assert_eq!(after(&app, &saved, &id).await, (json!(UPDATED), nothing()));
        assert_eq!(kept("sharing", &id).await?, holds("Look", "1"));

        // Taken off again.
        let drawn = form(&app, &megs, &id).await;
        shared.asked();
        let saved = save(&app, &megs, &drawn, &chosen("")).await;
        assert_eq!(shared.asked(), Vec::<String>::new());
        assert_eq!(after(&app, &saved, &id).await.0, UPDATED);
        assert_eq!(kept("sharing", &id).await?, holds("Look", ""));

        // On a new album it is judged just so.
        let refused = add(&app, &megs, &[("sharing", r#"{"words":"","picture":"2"}"#)]).await;
        assert_eq!(
            says(&app, &refused, "/admin/albums/new").await.1,
            no_picture("box-sharing-picture")
        );
        let added = add(&app, &megs, &[("sharing", r#"{"words":"","picture":"3"}"#)]).await;
        assert_eq!(says(&app, &added, "/admin/albums").await.0, "Album added.");
        assert_eq!(kept("sharing", &last().await?).await?, holds("", "3"));

        Ok(())
    })
    .await
}

#[laravel::test]
async fn what_is_sent_back_as_it_is_stored_is_not_asked_about() -> laravel::Result<()> {
    let shared = Shared::new();
    let app = site(&shared, With::Everything);
    app.scope(async || {
        let (megs, _) = people(&app).await?;
        let id = album().await?;
        // A paper where a picture is wanted: something else wrote it.
        put("sharing", &id, "Look", "2").await?;
        let drawn = form(&app, &megs, &id).await;
        shared.asked();
        let typed = json!({ "words": "Look here", "picture": "2" });
        let saved = save(&app, &megs, &drawn, &[("sharing", typed)]).await;
        assert_eq!(shared.asked(), Vec::<String>::new());
        assert_eq!(after(&app, &saved, &id).await, (json!(UPDATED), nothing()));
        assert_eq!(kept("sharing", &id).await?, holds("Look here", "2"));

        // What counts is what is stored, whatever the request says that the form showed.
        put("sharing", &id, "Look here", "3").await?;
        let mut drawn = form(&app, &megs, &id).await;
        drawn["seen"] = Value::Null;
        shared.asked();
        let typed = json!({ "words": "Look here", "picture": "2" });
        let saved = save(&app, &megs, &drawn, &[("sharing", typed)]).await;
        assert_eq!(shared.asked(), ["2"]);
        assert_eq!(after(&app, &saved, &id).await.1, no_picture("box-sharing-picture"));
        assert_eq!(kept("sharing", &id).await?, holds("Look here", "3"));

        // A request that leaves the field out says nothing of it.
        let drawn = form(&app, &megs, &id).await;
        let saved = save(&app, &megs, &drawn, &[("sharing", json!({ "words": "Once more" }))]).await;
        assert_eq!(after(&app, &saved, &id).await.0, UPDATED);
        assert_eq!(kept("sharing", &id).await?, holds("Once more", "3"));

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_file_that_is_gone_leaves_the_field_empty_and_goes_with_the_next_change() -> laravel::Result<()> {
    let shared = Shared::new();
    let app = site(&shared, With::Everything);
    app.scope(async || {
        let (megs, _) = people(&app).await?;
        let id = album().await?;
        put("sharing", &id, "Look", "8").await?;
        let drawn = form(&app, &megs, &id).await;
        let sharing = the_box(&drawn, "sharing");
        assert_eq!(sharing["first"], json!({ "words": "Look", "picture": "" }));
        assert_eq!(sharing["fields"][1].get("attachment"), None);
        assert!(!sharing.to_string().contains("\"8\""), "{sharing}");

        // The form is saved, and nobody touched the box.
        let saved = save(&app, &megs, &drawn, &[]).await;
        assert_eq!(after(&app, &saved, &id).await.0, UPDATED);
        assert_eq!(kept("sharing", &id).await?, holds("Look", "8"));

        // The box is saved as it stood there.
        let typed = json!({ "words": "Look here", "picture": "" });
        let saved = save(&app, &megs, &drawn, &[("sharing", typed)]).await;
        assert_eq!(after(&app, &saved, &id).await, (json!(UPDATED), nothing()));
        assert_eq!(kept("sharing", &id).await?, holds("Look here", ""));

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_library_that_can_not_answer_is_not_taken_for_an_empty_field() -> laravel::Result<()> {
    let shared = Shared::new();
    let app = site(&shared, With::Everything);
    app.scope(async || {
        let (megs, _) = people(&app).await?;
        let id = album().await?;
        put("sharing", &id, "Look", "3").await?;
        let before = form(&app, &megs, &id).await;
        let typed = |picture: &str| [("sharing", json!({ "words": "Look", "picture": picture }))];
        for does in [Does::Fails, Does::Hangs] {
            shared.asked();
            shared.state().does = does;
            let drawn = form(&app, &megs, &id).await;
            // A new file can't be judged, so nothing is saved.
            let refused = save(&app, &megs, &before, &typed("1")).await;
            assert_eq!(shared.asked(), ["3", "1"], "{does:?}");
            shared.state().does = Does::Answers;
            let words = "What stands in “Sharing” couldn't be saved, so nothing was saved. Try again in a minute.";
            assert_eq!(
                after(&app, &refused, &id).await.1,
                json!({ "_form": words }),
                "{does:?}"
            );

            // The box that holds a file can't be shown. One that holds none is there, and so is the form.
            assert_eq!(the_box(&drawn, "sharing")["fields"], json!([]), "{does:?}");
            assert_eq!(the_box(&drawn, "sharing")["first"], json!({}), "{does:?}");
            assert_eq!(the_box(&drawn, "receipt")["fields"].as_array().map(Vec::len), Some(2));
            assert_eq!(drawn["fields"][0]["key"], "name");

            // The form without a word in the box, and the box with its file as it is, need no answer.
            for (form, boxes) in [(&drawn, &[][..]), (&before, &typed("3")[..])] {
                shared.asked();
                shared.state().does = does;
                let saved = save(&app, &megs, form, boxes).await;
                shared.state().does = Does::Answers;
                assert_eq!(shared.asked(), Vec::<String>::new(), "{does:?}");
                assert_eq!(after(&app, &saved, &id).await.0, UPDATED, "{does:?}");
            }
            assert_eq!(kept("sharing", &id).await?, holds("Look", "3"), "{does:?}");
        }

        Ok(())
    })
    .await
}

#[laravel::test]
async fn who_may_not_see_the_library_loses_no_file_and_is_told_of_none() -> laravel::Result<()> {
    let shared = Shared::new();
    let app = site(&shared, With::Everything);
    app.scope(async || {
        let (megs, pats) = people(&app).await?;
        let id = album().await?;
        put("sharing", &id, "Look", "3").await?;
        put("cover", &id, "", "3").await?;
        shared.state().required = true;

        let drawn = form(&app, &pats, &id).await;
        let sharing = the_box(&drawn, "sharing");
        assert_eq!(sharing["first"], json!({ "words": "Look" }));
        assert_eq!(sharing["fields"].as_array().map(Vec::len), Some(1));
        assert_eq!(drawn_by(sharing), "/vendor/admin/box.js");
        assert_eq!(sharing.get("files"), None);
        // A box with nothing else in it isn't there.
        assert_eq!(the_box(&drawn, "cover"), &Value::Null);
        for word in ["sea.png", "media.js", "/admin/files", "picture"] {
            assert!(!drawn["fields"].to_string().contains(word), "{word}: {drawn}");
        }
        // Whether another picture lies there can't be told from what the form carries.
        put("sharing", &id, "Look", "1").await?;
        assert_eq!(form(&app, &pats, &id).await["seen"], drawn["seen"]);
        put("sharing", &id, "Look", "3").await?;

        // The words are saved, and the package is handed the file that lies there.
        let saved = save(&app, &pats, &drawn, &[("sharing", json!({ "words": "Look here" }))]).await;
        assert_eq!(after(&app, &saved, &id).await, (json!(UPDATED), nothing()));
        assert_eq!(kept("sharing", &id).await?, holds("Look here", "3"));

        // What is sent for it all the same changes nothing: another file, a file that isn't there, no file. The one that
        // lies there gets the same answer as any other, or trying them one by one would tell which it is.
        let drawn = form(&app, &pats, &id).await;
        for sent in ["1", "8", "3", " 3 "] {
            let typed = json!({ "words": "Mine", "picture": sent });
            let saved = save(&app, &pats, &drawn, &[("sharing", typed)]).await;
            assert_eq!(after(&app, &saved, &id).await.1, no_picture("box-sharing-picture"));
            assert_eq!(kept("sharing", &id).await?, holds("Look here", "3"), "{sent}");
        }
        let saved = save(&app, &pats, &drawn, &[("cover", json!({ "cover": "1" }))]).await;
        assert_eq!(
            after(&app, &saved, &id).await.1,
            json!({ "box-cover-cover": "Choose a file for Cover from the library." })
        );
        let typed = json!({ "words": "Without", "picture": "" });
        let saved = save(
            &app,
            &pats,
            &drawn,
            &[("sharing", typed), ("cover", json!({ "cover": "" }))],
        )
        .await;
        assert_eq!(after(&app, &saved, &id).await.0, UPDATED);
        assert_eq!(kept("sharing", &id).await?, holds("Without", "3"));
        assert_eq!(kept("cover", &id).await?, holds("", "3"));

        // A new album, on which the picture is one that has to be there for whoever can choose it.
        let new = inertia(&app, &pats, "/admin/albums/new").await["props"].clone();
        assert_eq!(the_box(&new, "sharing")["first"], json!({ "words": "" }));
        for typed in ["", r#"{"words":""}"#] {
            let added = add(&app, &pats, &[("sharing", typed)]).await;
            assert_eq!(says(&app, &added, "/admin/albums").await.0, "Album added.", "{typed}");
            assert_eq!(kept("sharing", &last().await?).await?, holds("", ""), "{typed}");
        }
        let refused = add(&app, &megs, &[("sharing", "")]).await;
        assert_eq!(
            says(&app, &refused, "/admin/albums/new").await.1,
            json!({ "box-sharing-picture": "Picture is required." })
        );
        assert_eq!(
            shared.asked(),
            Vec::<String>::new(),
            "the library was asked for somebody who may not see it"
        );

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_right_to_the_library_that_came_or_went_is_a_changed_form() -> laravel::Result<()> {
    let shared = Shared::new();
    let app = site(&shared, With::Everything);
    app.scope(async || {
        let (megs, pats) = people(&app).await?;
        let id = album().await?;
        put("sharing", &id, "Look", "3").await?;
        let (with, without) = (form(&app, &megs, &id).await, form(&app, &pats, &id).await);

        // Pat's form had no picture, and she may choose one by now: what she sends doesn't say that there is none.
        let saved = save(&app, &megs, &without, &[("sharing", json!({ "words": "Mine" }))]).await;
        assert_eq!(after(&app, &saved, &id).await.0, STALE);
        // Meg's had one, and she may not choose any more.
        let typed = json!({ "words": "Mine", "picture": "1" });
        let saved = save(&app, &pats, &with, &[("sharing", typed)]).await;
        assert_eq!(after(&app, &saved, &id).await.0, STALE);
        assert_eq!(kept("sharing", &id).await?, holds("Look", "3"));

        Ok(())
    })
    .await
}

/// Whoever may choose a file when a save arrives, and may not any more when it is made, chose none.
#[laravel::test]
async fn a_right_to_the_library_that_is_lost_while_a_save_waits_ends_it() -> laravel::Result<()> {
    let shared = Shared::new();
    let app = site(&shared, With::Everything);
    app.scope(async || {
        let (megs, _) = people(&app).await?;
        let id = album().await?;
        put("sharing", &id, "Look", "3").await?;
        let drawn = form(&app, &megs, &id).await;
        shared.state().meanwhile = Some(Meanwhile::Lost);
        let typed = |words: &str, picture: &str| [("sharing", json!({ "words": words, "picture": picture }))];
        assert_eq!(status(&save(&app, &megs, &drawn, &typed("Look", "1")).await), 403);
        assert_eq!(kept("sharing", &id).await?, holds("Look", "3"));

        // Without another file the box is theirs to save, and what lies there stays.
        may_see_files(true).await?;
        let saved = save(&app, &megs, &drawn, &typed("Mine", "3")).await;
        assert_eq!(after(&app, &saved, &id).await.0, UPDATED);
        assert_eq!(kept("sharing", &id).await?, holds("Mine", "3"));

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_file_somebody_else_chose_meanwhile_is_not_overwritten() -> laravel::Result<()> {
    let shared = Shared::new();
    let app = site(&shared, With::Everything);
    app.scope(async || {
        let (megs, pats) = people(&app).await?;
        let id = album().await?;
        put("sharing", &id, "Look", "3").await?;

        // Two forms are open, and one is saved: the other is told.
        let (first, second) = (form(&app, &megs, &id).await, form(&app, &megs, &id).await);
        let saved = save(
            &app,
            &megs,
            &first,
            &[("sharing", json!({ "words": "Look", "picture": "1" }))],
        )
        .await;
        assert_eq!(after(&app, &saved, &id).await.0, UPDATED);
        let saved = save(
            &app,
            &megs,
            &second,
            &[("sharing", json!({ "words": "Mine", "picture": "3" }))],
        )
        .await;
        assert_eq!(after(&app, &saved, &id).await.0, STALE);
        assert_eq!(kept("sharing", &id).await?, holds("Look", "1"));

        // Between the moment a save is judged and the one at which it is made, also for somebody who can't see that
        // there is a file: what they would hand on is the one from before.
        for session in [&megs, &pats] {
            let drawn = form(&app, session, &id).await;
            shared.state().meanwhile = Some(Meanwhile::Chose("3"));
            let saved = save(&app, session, &drawn, &[("sharing", json!({ "words": "Mine" }))]).await;
            assert_eq!(after(&app, &saved, &id).await.0, STALE);
            assert_eq!(kept("sharing", &id).await?, holds("", "3"));
            shared.state().meanwhile = None;
            put("sharing", &id, "Look", "1").await?;
        }

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_file_that_is_hidden_or_disabled_is_not_handed_on() -> laravel::Result<()> {
    let shared = Shared::new();
    let app = site(&shared, With::Everything);
    app.scope(async || {
        let (megs, pats) = people(&app).await?;
        let id = album().await?;
        put("receipt", &id, "bought", "2").await?;
        for session in [&megs, &pats] {
            let drawn = form(&app, session, &id).await;
            shared.asked();
            // Hidden by the choice that is made.
            let typed = json!({ "came": "gift", "paper": "8" });
            let saved = save(&app, session, &drawn, &[("receipt", typed)]).await;
            assert_eq!(after(&app, &saved, &id).await.0, UPDATED);
            assert_eq!(kept("receipt", &id).await?, holds("gift", "not handed on"));
            put("receipt", &id, "bought", "2").await?;
        }

        // Disabled: shown to whoever may see the library, and what is sent for it is dropped.
        shared.state().disabled = true;
        put("sharing", &id, "Look", "3").await?;
        let drawn = form(&app, &megs, &id).await;
        assert_eq!(the_box(&drawn, "sharing")["fields"][1]["attachment"]["name"], "sea.png");
        shared.asked();
        shared.told();
        let saved = save(
            &app,
            &megs,
            &drawn,
            &[("sharing", json!({ "words": "Mine", "picture": "8" }))],
        )
        .await;
        assert_eq!(after(&app, &saved, &id).await.0, UPDATED);
        assert_eq!(
            shared.told()[..3],
            [
                "load ".to_owned() + &id,
                "load ".to_owned() + &id,
                r#"save {"words": "Mine"}"#.to_owned()
            ]
        );
        let asked = shared.asked();
        assert!(!asked.iter().any(|asked| asked.contains('8')), "{asked:?}");

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_record_that_is_not_theirs_has_no_box_and_nobody_is_asked() -> laravel::Result<()> {
    let shared = Shared::new();
    let app = site(&shared, With::Everything);
    app.scope(async || {
        let (megs, pats) = people(&app).await?;
        let id = album().await?;
        put("sharing", &id, "Look", "3").await?;
        let drawn = form(&app, &megs, &id).await;
        shared.asked();
        shared.told();
        shared.state().whose = Some(named("Pat").await?.id.to_string());
        let address = format!("/admin/albums/{id}/edit");
        let answer = app.get(&address).with_cookies_from(&megs).await;
        answer.assert_status(404);
        assert!(!answer.text().contains("sea.png"));
        let saved = save(
            &app,
            &megs,
            &drawn,
            &[("sharing", json!({ "words": "Mine", "picture": "1" }))],
        )
        .await;
        saved.assert_status(404);
        assert_eq!((shared.asked(), shared.told()), (vec![], vec![]));
        assert_eq!(kept("sharing", &id).await?, holds("Look", "3"));
        app.get(&address).with_cookies_from(&pats).await.assert_ok();

        Ok(())
    })
    .await
}

/// The policy an answer came with.
fn policy(answer: &TestResponse) -> String {
    answer.header("content-security-policy").unwrap_or_default().to_owned()
}

#[laravel::test]
async fn the_form_names_the_place_the_librarys_pictures_come_from() -> laravel::Result<()> {
    const BUCKET: &str = "https://pictures.example.com";

    let shared = Shared::new();
    for is_beside in [false, true] {
        shared.state().is_beside = is_beside;
        let with_a_file = site(&shared, With::Everything);
        with_a_file
            .scope(async || {
                let app = &with_a_file;
                let (megs, pats) = people(app).await?;
                let id = album().await?;
                let edit = format!("/admin/albums/{id}/edit");
                let adds = if is_beside {
                    "/admin/albums"
                } else {
                    "/admin/albums/new"
                };
                shared.state().bucket = Some(BUCKET);
                for path in [adds, &edit] {
                    // As a document it is named, for whoever may see the library.
                    let page = app.get(path).with_cookies_from(&megs).await;
                    page.assert_ok();
                    assert!(policy(&page).contains(BUCKET), "{path}: {}", policy(&page));
                    let page = app.get(path).with_cookies_from(&pats).await;
                    page.assert_ok();
                    assert!(!policy(&page).contains(BUCKET), "{path}: {}", policy(&page));

                    // A visit inside the open page brings no policy, so it loads as a document. Pat's doesn't.
                    let version = admin_version(app).await;
                    for (session, answered) in [(&megs, 409), (&pats, 200)] {
                        let visit = app
                            .get(path)
                            .header("x-inertia", "true")
                            .header("x-inertia-version", &version)
                            .with_cookies_from(session)
                            .await;
                        visit.assert_status(answered);
                        let address = (answered == 409).then_some(path);
                        assert_eq!(visit.header("x-inertia-location"), address, "{path}");
                    }
                }
                shared.state().bucket = None;

                Ok::<_, laravel::Error>(())
            })
            .await?;

        // A box without a file costs no such thing.
        let without = site(&shared, With::PlainAlone);
        without
            .scope(async || {
                let (megs, _) = people(&without).await?;
                let id = album().await?;
                shared.state().bucket = Some(BUCKET);
                let path = format!("/admin/albums/{id}/edit");
                let page = without.get(&path).with_cookies_from(&megs).await;
                assert!(!policy(&page).contains(BUCKET), "{}", policy(&page));
                form(&without, &megs, &id).await;
                shared.state().bucket = None;

                Ok::<_, laravel::Error>(())
            })
            .await?;
    }

    Ok(())
}

#[laravel::test]
async fn a_form_beside_its_list_takes_a_file_in_a_box() -> laravel::Result<()> {
    let shared = Shared::new();
    shared.state().is_beside = true;
    shared.state().initial = "1";
    let app = site(&shared, With::Everything);
    app.scope(async || {
        let (megs, _) = people(&app).await?;
        let list = inertia(&app, &megs, "/admin/albums").await["props"].clone();
        let sharing = the_box(&list["adding"], "sharing");
        assert_eq!(drawn_by(sharing), "/vendor/admin/box-files.js");
        assert_eq!(sharing["files"]["pick"], "/admin/files");
        assert_eq!(sharing["fields"][1]["attachment"]["name"], "hills.png");
        assert_eq!(shared.asked(), ["1"]);
        let added = add(&app, &megs, &[("sharing", r#"{"words":"","picture":"3"}"#)]).await;
        assert_eq!(says(&app, &added, "/admin/albums").await.0, "Album added.");
        assert_eq!(kept("sharing", &last().await?).await?, holds("", "3"));

        Ok(())
    })
    .await
}

/// A library from before it could be asked for several files at once.
struct OneByOne(Shared);

impl Resource for OneByOne {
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

    async fn attachment(&self, request: &Request, id: &str) -> laravel::Result<Option<Attachment>> {
        Files(self.0.clone()).attachment(request, id).await
    }

    async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
        Ok(Listing::default())
    }
}

/// Asks the library for several files, from an address of its own in the admin.
struct Asks;

impl Resource for Asks {
    fn slug(&self) -> &str {
        "asks"
    }

    fn label(&self) -> &str {
        "Asks"
    }

    fn capability(&self, _: Action<'_>) -> &str {
        "see_files"
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("files", "Files")]
    }

    async fn list(&self, request: &Request, query: &ListQuery) -> laravel::Result<Listing> {
        let ids: Vec<String> = match query.search.as_deref() {
            Some("many") => (1..=450).map(|id| id.to_string()).collect(),
            asked => asked.unwrap_or_default().split(',').map(str::to_owned).collect(),
        };
        let access = Access::of(request).expect("an address of the admin's");
        let library = Library::of(&access).await?.expect("a library");
        let files = library.attachments(request, &ids).await?;
        let said: Vec<String> = files.iter().map(|(id, file)| format!("{id} {}", file.name)).collect();

        Ok(Listing {
            rows: vec![Row::new(1).cell("files", said.join(", "))],
            total: 1,
        })
    }

    fn searchable(&self) -> bool {
        true
    }
}

#[laravel::test]
async fn the_library_answers_for_several_files_at_once() -> laravel::Result<()> {
    let shared = Shared::new();
    for is_old in [false, true] {
        let library = shared.clone();
        let app = bare()
            .with_services(move |app| {
                let admin = app.admin();
                admin.capability("see_files", "See files");
                if is_old {
                    admin.resource(OneByOne(library.clone()));
                } else {
                    admin.resource(Files(library.clone()));
                }
                admin.resource(Asks);
                admin.library("files");
            })
            .create();
        app.scope(async || {
            role_with("maker", &["access_admin", "see_files"]).await?;
            account_as("Meg", "maker").await?;
            let megs = enter(&app, "Meg").await;
            let ask = async |ids: &str| {
                let page = inertia(&app, &megs, &format!("/admin/asks?s={ids}")).await;

                page["props"]["rows"][0]["cells"]["files"].clone()
            };

            // Each once, what can't be an id not at all, and what isn't there isn't in the answer.
            assert_eq!(ask("3,1,3,..,8").await, "1 hills.png, 3 sea.png");
            let asked = shared.asked();
            if is_old {
                assert_eq!(asked, ["one: 1", "one: 3", "one: 8"]);
            } else {
                assert_eq!(asked, ["1 3 8"]);
            }
            assert_eq!(ask("..").await, "");
            assert_eq!(shared.asked(), Vec::<String>::new());

            // As many as fit in one statement go into one question.
            assert_eq!(ask("many").await, "1 hills.png, 2 terms.pdf, 3 sea.png");
            let asked = shared.asked();
            if !is_old {
                let sizes: Vec<usize> = asked.iter().map(|asked| asked.split(' ').count()).collect();
                assert_eq!(sizes, [200, 200, 50]);

                // Its answer is held to the question.
                shared.state().does = Does::Chats;
                assert_eq!(ask("1").await, "");
                shared.state().does = Does::Answers;
                shared.asked();
            }

            Ok::<_, laravel::Error>(())
        })
        .await?;
    }

    Ok(())
}

#[test]
fn what_draws_a_box_without_a_file_holds_nothing_of_files() {
    let built = |name: &str| {
        std::fs::read_to_string(format!("{}/dist/{name}", env!("CARGO_MANIFEST_DIR"))).expect("a built file")
    };
    let (alone, with_files) = (built("box.js"), built("box-files.js"));
    // The words by which a field is told to be a file, and by which the library's own script is fetched.
    for word in ["attachment", "import("] {
        assert!(with_files.contains(word), "box-files.js has no `{word}`");
        assert!(
            !alone.contains(word),
            "box.js has `{word}`: a box without a file pays for it"
        );
    }
    assert!(
        alone.len() + 300 < with_files.len(),
        "{} and {}",
        alone.len(),
        with_files.len()
    );
}
