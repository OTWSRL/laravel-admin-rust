//! A file of the library and a searched choice on a settings screen ([`Field::attachment`], [`Field::lookup`]): what the page
//! is told, what the library and the screen are asked, and what a save hands on.

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use common::*;
use laravel::prelude::Request;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use laravel::time::ToSpan;
use otwdesign_admin::{
    Action, Asks, Attachment, Column, Field, Group, Invalid, ListQuery, Listing, Person, RegistersAdmin, Resource,
    SettingsScreen, Values, When, fingerprint, searched,
};
use serde_json::{Value, json};
use spatie_permission::PermissionRegistrar;

/// What the library does when it is asked for files.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Does {
    #[default]
    Answers,
    Fails,
    /// Hands out a file nobody asked for.
    Chats,
}

/// What happens between the moment a save was judged and the one at which it is made.
#[derive(Clone)]
enum Meanwhile {
    /// Somebody else saves these.
    Saved(&'static [(&'static str, &'static str)]),
    /// Meg may not see the library any more.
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
    /// What is stored.
    kept: Values,
    /// What the screen was asked.
    told: Vec<String>,
    /// The people who are shown to nobody who asks now, by id.
    unseen: Vec<&'static str>,
    /// Whether it can't say who may be chosen.
    is_lost: bool,
    meanwhile: Option<Meanwhile>,
    asks: Option<Asks>,
    managers_only: bool,
    required: bool,
    disabled: bool,
    /// The file the screen says it has, as if that were its to say.
    shows: bool,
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

    /// Stores these beside what is stored.
    fn put(&self, values: &[(&str, &str)]) {
        let values = values
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()));
        self.state().kept.extend(values);
    }

    fn kept(&self, key: &str) -> String {
        self.state().kept.get(key).cloned().unwrap_or_default()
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

    async fn attachments(&self, _: &Request, ids: &[String]) -> laravel::Result<Vec<(String, Attachment)>> {
        let mut state = self.0.state();
        state.asked.push(ids.join(" "));
        match state.does {
            Does::Fails => return Err(laravel::Error::msg("the files can't be read")),
            Does::Chats => return Ok(vec![("9".to_owned(), file("9", "nobody-asked.png"))]),
            Does::Answers => {}
        }

        Ok(ids
            .iter()
            .filter_map(|id| Some((id.clone(), file(id, state.files.get(id)?))))
            .collect())
    }

    async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
        Ok(Listing::default())
    }
}

const PEOPLE: [(&str, &str); 4] = [
    ("1", "Ada"),
    ("2", "Grace <b>Hopper</b>"),
    ("3", "Linus"),
    ("4", "Barbara"),
];

/// What a guest finds at the front desk: the sign over it, the house rules and who greets them.
struct Desk(Shared);

impl Desk {
    /// Who may be chosen by whoever asks now.
    fn people(&self) -> Vec<(&'static str, &'static str)> {
        let state = self.0.state();

        PEOPLE
            .into_iter()
            .filter(|(id, _)| !state.unseen.contains(id))
            .collect()
    }
}

impl SettingsScreen for Desk {
    fn slug(&self) -> &str {
        "desk"
    }

    fn label(&self) -> &str {
        "Front desk"
    }

    fn capability(&self) -> &str {
        "run_the_desk"
    }

    fn asks(&self) -> Asks {
        self.0.state().asks.unwrap_or(Asks::Lately)
    }

    fn managers_only(&self) -> bool {
        self.0.state().managers_only
    }

    async fn groups(&self, request: &Request) -> laravel::Result<Vec<Group>> {
        let now = self.0.kept("greeter");
        let typed = searched(request, "greeter");
        self.0.state().told.push(format!("groups {typed:?}"));
        // The one who greets now stands first, for whoever may see them, and then whom the search finds.
        let (held, others): (Vec<_>, Vec<_>) = self.people().into_iter().partition(|(id, _)| *id == now);
        let found = others
            .into_iter()
            .filter(|(_, name)| typed.as_ref().is_none_or(|typed| name.contains(typed.as_str())));
        let (required, disabled, shows) = {
            let state = self.0.state();
            (state.required, state.disabled, state.shows)
        };
        let as_it_is = |mut field: Field| {
            field = if required { field.required() } else { field };
            if disabled { field.disabled() } else { field }
        };
        let sign = Field::attachment("sign", "Sign").pictures();
        let sign = if shows {
            sign.shows(file("77", "the-screens-own-word.png"))
        } else {
            sign
        };

        Ok(vec![
            Group::new("Over the desk").field(as_it_is(sign)),
            Group::new("At the desk")
                .field(Field::text("words", "Words"))
                .field(as_it_is(Field::lookup(
                    "greeter",
                    "Who greets",
                    held.into_iter().chain(found),
                )))
                .field(Field::checkbox("has_rules", "There are house rules"))
                .field_when(Field::attachment("rules", "House rules"), When::is("has_rules", "1"))
                .field_when(
                    Field::lookup("keeper", "Who sees to them", self.people()),
                    When::is("has_rules", "1"),
                ),
        ])
    }

    async fn allows_choice(&self, _: &Request, key: &str, value: &str) -> laravel::Result<bool> {
        self.0.state().told.push(format!("choice {key} {value}"));
        if self.0.state().is_lost {
            return Err(laravel::Error::msg("who may be chosen can't be read"));
        }

        Ok(self.people().iter().any(|(id, _)| *id == value))
    }

    async fn load(&self) -> laravel::Result<Values> {
        let mut state = self.0.state();
        state.told.push("load".to_owned());

        Ok(state.kept.clone())
    }

    async fn check(&self, values: &Values, _: &Person) -> laravel::Result<Result<(), Invalid>> {
        self.0.state().told.push(format!("check {values:?}"));
        let meanwhile = self.0.state().meanwhile.take();
        match meanwhile {
            Some(Meanwhile::Saved(values)) => self.0.put(values),
            Some(Meanwhile::Lost) => may_see_files(false).await?,
            None => {}
        }

        Ok(Ok(()))
    }

    async fn save(&self, values: Values, _: &Person) -> laravel::Result<Result<(), Invalid>> {
        let mut state = self.0.state();
        state.told.push("save".to_owned());
        // As a package writes it that thinks of nobody who can't see one of them.
        state.kept = values;

        Ok(Ok(()))
    }
}

/// A screen of another package's, whose one choice is searched for and which doesn't say who may be chosen.
struct Quiet;

impl SettingsScreen for Quiet {
    fn slug(&self) -> &str {
        "quiet"
    }

    fn label(&self) -> &str {
        "Quiet"
    }

    fn capability(&self) -> &str {
        "run_the_desk"
    }

    async fn groups(&self, _: &Request) -> laravel::Result<Vec<Group>> {
        Ok(vec![Group::new("Who").field(Field::lookup("who", "Who", PEOPLE))])
    }

    async fn load(&self) -> laravel::Result<Values> {
        Ok(Values::new())
    }

    async fn save(&self, _: Values, _: &Person) -> laravel::Result<Result<(), Invalid>> {
        panic!("a choice that nobody allowed was stored");
    }
}

/// A screen without either of the two.
struct Hours;

impl SettingsScreen for Hours {
    fn slug(&self) -> &str {
        "hours"
    }

    fn label(&self) -> &str {
        "Hours"
    }

    fn capability(&self) -> &str {
        "run_the_desk"
    }

    async fn groups(&self, _: &Request) -> laravel::Result<Vec<Group>> {
        Ok(vec![Group::new("Open").field(Field::text("from", "From"))])
    }

    async fn load(&self) -> laravel::Result<Values> {
        Ok(Values::new())
    }

    async fn save(&self, _: Values, _: &Person) -> laravel::Result<Result<(), Invalid>> {
        Ok(Ok(()))
    }
}

const PAGE: &str = "/admin/settings/desk";

fn site(shared: &Shared, has_library: bool) -> Application {
    let shared = shared.clone();

    bare()
        .with_services(move |app| {
            let admin = app.admin();
            admin.capability("see_files", "See files");
            admin.capability("run_the_desk", "Run the front desk");
            admin.resource(Files(shared.clone()));
            admin.settings(Desk(shared.clone()));
            admin.settings(Quiet);
            admin.settings(Hours);
            if has_library {
                admin.library("files");
            }
        })
        .create()
}

/// Meg runs the desk with files of the library; Pat runs it and may not see the library.
async fn people(app: &Application) -> laravel::Result<(TestResponse, TestResponse)> {
    role_with("host", &["access_admin", "run_the_desk", "see_files"]).await?;
    role_with("porter", &["access_admin", "run_the_desk"]).await?;
    account_as("Meg", "host").await?;
    account_as("Pat", "porter").await?;

    Ok((enter(app, "Meg").await, enter(app, "Pat").await))
}

/// Whether Meg may see the library, from now on.
async fn may_see_files(may: bool) -> laravel::Result<()> {
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;
    let role = registrar.find_role("host", "web", None).await?;
    let role = registrar.role(&role).await?;
    if may {
        role.give_permission_to("see_files").await
    } else {
        role.revoke_permission_to("see_files").await
    }
}

/// What the screen's page is told.
async fn screen(app: &Application, session: &TestResponse) -> Value {
    inertia(app, session, PAGE).await["props"]["options"].clone()
}

/// The field `key` of a screen, `null` where there is none.
fn field<'a>(screen: &'a Value, key: &str) -> &'a Value {
    screen["groups"]
        .as_array()
        .expect("groups")
        .iter()
        .flat_map(|group| group["fields"].as_array().expect("fields"))
        .map(|shows| &shows["field"])
        .find(|field| field["key"] == key)
        .unwrap_or(&Value::Null)
}

/// The mark of the form that was `drawn`, as whoever has it makes it from the values they were sent, had it held this one too.
fn mark_with(drawn: &Value, key: &str, value: &str) -> Value {
    let mut values: Values = serde_json::from_value(drawn["values"].clone()).expect("the values");
    values.insert(key.to_owned(), value.to_owned());

    fingerprint(&values).into()
}

/// Saves the screen as it was `drawn`, with `values` typed into it: what isn't named is left out, as the page leaves out each
/// file and each searched choice that nobody touched.
async fn save(app: &Application, session: &TestResponse, drawn: &Value, values: Value) -> TestResponse {
    app.put(PAGE)
        .json(json!({ "seen": drawn["seen"], "values": values }))
        .header("accept", "text/html, application/xhtml+xml")
        .header("x-inertia", "true")
        .with_cookies_from(session)
        .await
}

/// What the page says after a save: the notice over it, and what is wrong in the form.
async fn says(app: &Application, answer: &TestResponse) -> (Value, Value) {
    let status = answer.status().as_u16();
    assert!((302..304).contains(&status), "{status}: {}", answer.text());
    let page = inertia(app, answer, PAGE).await;

    (
        page["props"]["admin"]["notice"]["message"].clone(),
        page["props"]["errors"].clone(),
    )
}

/// What a script is answered that searches for `typed` in the field `key`.
async fn search(app: &Application, session: &TestResponse, query: &str) -> TestResponse {
    app.get(format!("{PAGE}?{query}"))
        .header("accept", "application/json")
        .header("x-requested-with", "XMLHttpRequest")
        .with_cookies_from(session)
        .await
}

const SAVED: &str = "Settings saved.";
const STALE: &str = "was changed after this form was opened";

fn is_stale(said: &(Value, Value)) -> bool {
    said.0.as_str().is_some_and(|said| said.contains(STALE))
}

fn nothing() -> Value {
    json!({})
}

fn no_file(key: &str, words: &str) -> Value {
    json!({ key: words })
}

const NO_SIGN: &str = "Choose a picture for Sign from the library.";
const NOT_A_CHOICE: &str = "Choose one of the options for Who greets.";

#[laravel::test]
async fn a_screen_shows_the_files_it_holds_and_the_library_is_asked_once() -> laravel::Result<()> {
    let shared = Shared::new();
    let app = site(&shared, true);
    app.scope(async || {
        let (megs, _) = people(&app).await?;

        // Nothing held: the fields, where the library is, and no question. The form's mark is one of what was sent.
        let drawn = screen(&app, &megs).await;
        assert_eq!(drawn["seen"], mark_with(&drawn, "sign", ""));
        assert_eq!(field(&drawn, "sign")["type"], "attachment");
        assert_eq!(field(&drawn, "sign")["pictures"], true);
        assert_eq!(field(&drawn, "sign").get("attachment"), None);
        assert_eq!(drawn["files"]["pick"], "/admin/files");
        let src = drawn["files"]["src"].as_str().unwrap();
        assert!(src.starts_with("/vendor/admin/media.js?id="), "{src}");
        assert_eq!(drawn.get("kept"), None);
        assert_eq!(shared.asked(), Vec::<String>::new());

        // Two files: one question. The one behind a tick box that isn't ticked is there for when it is.
        shared.put(&[("sign", "3"), ("rules", "2")]);
        let drawn = screen(&app, &megs).await;
        assert_eq!(drawn["values"]["sign"], "3");
        assert_eq!(field(&drawn, "sign")["attachment"]["name"], "sea.png");
        assert_eq!(field(&drawn, "rules")["attachment"]["name"], "terms.pdf");
        assert_eq!(shared.asked(), ["2 3"]);

        // What the screen itself says of a file is not what is shown.
        shared.state().shows = true;
        assert_eq!(
            field(&screen(&app, &megs).await, "sign")["attachment"]["name"],
            "sea.png"
        );
        shared.put(&[("sign", "")]);
        assert_eq!(field(&screen(&app, &megs).await, "sign").get("attachment"), None);

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_screen_without_such_a_field_is_told_of_none() -> laravel::Result<()> {
    let shared = Shared::new();
    let app = site(&shared, true);
    app.scope(async || {
        let (megs, pats) = people(&app).await?;
        let drawn_by = async |session: &TestResponse, path: &str| {
            let page = inertia(&app, session, path).await;
            let options = page["props"]["options"].as_object().unwrap();
            let src = page["props"]["src"].as_str().unwrap();
            let (file, mark) = src.split_once("?id=").unwrap();
            assert!(!mark.is_empty(), "{src}");

            (file.to_owned(), options.keys().cloned().collect::<BTreeSet<_>>())
        };
        let known = BTreeSet::from(["action", "groups", "seen", "values"].map(str::to_owned));

        // Neither kind: the file that every screen had, and not a word more.
        let hours = drawn_by(&megs, "/admin/settings/hours").await;
        assert_eq!(hours, ("/vendor/admin/panels.js".to_owned(), known.clone()));
        // A searched choice and no file: nothing of the library.
        let quiet = drawn_by(&megs, "/admin/settings/quiet").await;
        assert_eq!(quiet, ("/vendor/admin/settings.js".to_owned(), known.clone()));
        // Who may see the library and who may not are sent the same file: theirs stays on the screen when that changes.
        let desk = drawn_by(&megs, PAGE).await;
        let with_files = known.iter().cloned().chain(["files".to_owned()]).collect();
        assert_eq!(desk, ("/vendor/admin/settings.js".to_owned(), with_files));
        assert_eq!(drawn_by(&pats, PAGE).await, quiet);
        assert_eq!(shared.asked(), Vec::<String>::new());

        Ok(())
    })
    .await
}

#[laravel::test]
async fn only_a_file_the_library_has_is_stored() -> laravel::Result<()> {
    let shared = Shared::new();
    let app = site(&shared, true);
    app.scope(async || {
        let (megs, _) = people(&app).await?;
        let drawn = screen(&app, &megs).await;

        // No file, no picture, and what can't be an id: the same words, at the field, and nothing is saved.
        for (wrong, asked) in [("8", vec!["8"]), ("2", vec!["2"]), ("..", vec![])] {
            let saved = save(&app, &megs, &drawn, json!({ "sign": wrong })).await;
            assert_eq!(shared.asked(), asked, "{wrong}");
            assert_eq!(
                says(&app, &saved).await,
                (Value::Null, no_file("sign", NO_SIGN)),
                "{wrong}"
            );
        }
        // Two files: one question, and the problems of both.
        let both = json!({ "sign": "2", "has_rules": "1", "rules": "8" });
        let saved = save(&app, &megs, &drawn, both).await;
        assert_eq!(shared.asked(), ["2 8"]);
        assert_eq!(
            says(&app, &saved).await.1,
            json!({ "sign": NO_SIGN, "rules": "Choose a file for House rules from the library." })
        );
        // A library that answers for others than those it was asked for is not believed.
        shared.state().does = Does::Chats;
        let saved = save(&app, &megs, &drawn, json!({ "sign": "1" })).await;
        assert_eq!(says(&app, &saved).await.1, no_file("sign", NO_SIGN));
        shared.state().does = Does::Answers;
        assert_eq!(shared.kept("sign"), "");
        let told = shared.told();
        assert!(!told.iter().any(|told| told.starts_with("check")), "{told:?}");

        shared.asked();
        let saved = save(&app, &megs, &drawn, json!({ "sign": "1" })).await;
        assert_eq!(shared.asked(), ["1"]);
        assert_eq!(says(&app, &saved).await, (json!(SAVED), nothing()));
        assert_eq!(shared.kept("sign"), "1");

        // Taken off again.
        let drawn = screen(&app, &megs).await;
        shared.asked();
        let saved = save(&app, &megs, &drawn, json!({ "sign": "" })).await;
        assert_eq!(shared.asked(), Vec::<String>::new());
        assert_eq!(says(&app, &saved).await.0, SAVED);
        assert_eq!(shared.kept("sign"), "");

        Ok(())
    })
    .await
}

/// Each save of a settings screen is one of all of it. What nobody touched isn't sent, and stays.
#[laravel::test]
async fn what_a_save_leaves_out_is_what_was_there() -> laravel::Result<()> {
    let shared = Shared::new();
    let app = site(&shared, true);
    app.scope(async || {
        let (megs, pats) = people(&app).await?;
        // Where both have to be there, too.
        for required in [false, true] {
            shared.state().required = required;
            for session in [&megs, &pats] {
                shared.put(&[("sign", "3"), ("greeter", "2"), ("words", "Ring the bell")]);
                let drawn = screen(&app, session).await;
                shared.asked();
                shared.told();
                let saved = save(&app, session, &drawn, json!({ "words": "Come in" })).await;
                assert_eq!(shared.asked(), Vec::<String>::new(), "nobody chose a file");
                let told = shared.told();
                assert!(!told.iter().any(|told| told.starts_with("choice")), "{told:?}");
                assert_eq!(says(&app, &saved).await, (json!(SAVED), nothing()));
                let kept = ["sign", "greeter", "words"].map(|key| shared.kept(key));
                assert_eq!(kept, ["3", "2", "Come in"]);
            }
        }
        // Where nothing is there and something has to be, that is said.
        shared.put(&[("sign", ""), ("greeter", "")]);
        let drawn = screen(&app, &megs).await;
        let missing = json!({ "sign": "Sign is required.", "greeter": "Who greets is required." });
        for sent in [
            json!({ "words": "Come in" }),
            json!({ "words": "Come in", "sign": "", "greeter": "" }),
        ] {
            let saved = save(&app, &megs, &drawn, sent).await;
            assert_eq!(says(&app, &saved).await.1, missing);
        }

        Ok(())
    })
    .await
}

/// It may be gone, out of reach for a moment or not shown to the one who asks: nothing of it is told, and somebody who changes
/// another setting takes nothing off.
#[laravel::test]
async fn a_file_that_is_not_shown_is_said_to_be_there_and_stays() -> laravel::Result<()> {
    let shared = Shared::new();
    let app = site(&shared, true);
    app.scope(async || {
        let (megs, _) = people(&app).await?;
        shared.put(&[("sign", "987654"), ("rules", "2")]);
        let drawn = screen(&app, &megs).await;
        assert_eq!(drawn["kept"], json!(["sign"]));
        assert_eq!(drawn["values"]["sign"], "");
        assert_eq!(drawn["values"]["rules"], "2");
        assert_eq!(field(&drawn, "sign").get("attachment"), None);
        assert!(!drawn.to_string().contains("987654"), "{drawn}");
        // Nor is it found by trying one id after the other against the form's mark, as it is made of everything else.
        assert_ne!(drawn["seen"], mark_with(&drawn, "sign", "987654"));

        let saved = save(&app, &megs, &drawn, json!({ "words": "Come in" })).await;
        assert_eq!(says(&app, &saved).await, (json!(SAVED), nothing()));
        assert_eq!(shared.kept("sign"), "987654");

        // A guess at it is answered as any other.
        let drawn = screen(&app, &megs).await;
        for guess in ["987654", "987653"] {
            let saved = save(&app, &megs, &drawn, json!({ "sign": guess })).await;
            assert_eq!(says(&app, &saved).await.1, no_file("sign", NO_SIGN), "{guess}");
        }
        // Another takes its place, and so does none.
        for chosen in ["1", ""] {
            shared.put(&[("sign", "987654")]);
            let drawn = screen(&app, &megs).await;
            let saved = save(&app, &megs, &drawn, json!({ "sign": chosen })).await;
            assert_eq!(says(&app, &saved).await.0, SAVED);
            assert_eq!(shared.kept("sign"), chosen);
        }

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_library_that_can_not_answer_is_an_error_and_nothing_is_saved() -> laravel::Result<()> {
    let shared = Shared::new();
    let app = site(&shared, true);
    app.scope(async || {
        let (megs, pats) = people(&app).await?;
        shared.put(&[("sign", "3")]);
        let drawn = screen(&app, &megs).await;
        shared.state().does = Does::Fails;
        app.get(PAGE).with_cookies_from(&megs).await.assert_status(500);
        save(&app, &megs, &drawn, json!({ "sign": "1" }))
            .await
            .assert_status(500);
        assert_eq!(shared.kept("sign"), "3");
        // Whoever chose no file needs no answer, and for whoever can't see the library it isn't asked.
        shared.asked();
        let saved = save(&app, &megs, &drawn, json!({ "words": "Come in" })).await;
        saved.assert_redirect_to(PAGE);
        assert_eq!(shared.kept("words"), "Come in");
        assert_eq!(shared.kept("sign"), "3");
        app.get(PAGE).with_cookies_from(&pats).await.assert_ok();
        assert_eq!(shared.asked(), Vec::<String>::new());

        Ok(())
    })
    .await
}

#[laravel::test]
async fn who_may_not_see_the_library_loses_no_file_and_is_told_of_none() -> laravel::Result<()> {
    let shared = Shared::new();
    // The same on a site without a library, whoever asks.
    for has_library in [true, false] {
        let app = site(&shared, has_library);
        app.scope(async || {
            let (megs, pats) = people(&app).await?;
            let session = if has_library { &pats } else { &megs };
            shared.state().required = true;
            shared.put(&[("sign", "3"), ("rules", "2"), ("has_rules", "1"), ("greeter", "1")]);
            let drawn = screen(&app, session).await;
            // A group with nothing else in it isn't there.
            let titles: Vec<&Value> = drawn["groups"]
                .as_array()
                .unwrap()
                .iter()
                .map(|group| &group["title"])
                .collect();
            assert_eq!(titles, ["At the desk"]);
            assert_eq!(field(&drawn, "rules"), &Value::Null);
            for word in [
                "\"sign\"",
                "\"rules\"",
                "sea.png",
                "media.js",
                "/admin/files",
                "attachment",
            ] {
                assert!(!drawn.to_string().contains(word), "{word}: {drawn}");
            }
            assert_eq!(drawn.get("files"), None);
            // Whether another file lies there, or none, can't be told from what the form carries.
            for other in ["1", ""] {
                shared.put(&[("sign", other)]);
                assert_eq!(screen(&app, session).await, drawn);
            }
            shared.put(&[("sign", "3")]);

            let typed = json!({ "words": "Come in", "has_rules": "1" });
            let saved = save(&app, session, &drawn, typed).await;
            assert_eq!(says(&app, &saved).await, (json!(SAVED), nothing()));
            assert_eq!([shared.kept("sign"), shared.kept("rules")], ["3", "2"]);

            // What is sent for it all the same changes nothing. The one that lies there gets the same answer as any other, or
            // trying them one by one would tell which it is.
            let drawn = screen(&app, session).await;
            for sent in ["1", "8", "3", " 3 "] {
                let saved = save(&app, session, &drawn, json!({ "words": "Mine", "sign": sent })).await;
                assert_eq!(says(&app, &saved).await.1, no_file("sign", NO_SIGN), "{sent}");
                assert_eq!(shared.kept("words"), "Come in");
            }
            let typed = json!({ "words": "Without", "has_rules": "1", "sign": "", "rules": "" });
            let saved = save(&app, session, &drawn, typed).await;
            assert_eq!(says(&app, &saved).await.0, SAVED);
            assert_eq!([shared.kept("sign"), shared.kept("rules")], ["3", "2"]);

            // Where there has to be one and is none, nobody waits for somebody who can't choose it.
            shared.put(&[("sign", "")]);
            let drawn = screen(&app, session).await;
            let saved = save(&app, session, &drawn, json!({ "words": "Go on" })).await;
            assert_eq!(says(&app, &saved).await, (json!(SAVED), nothing()));
            assert_eq!(
                shared.asked(),
                Vec::<String>::new(),
                "the library was asked for somebody who may not see it"
            );

            Ok::<_, laravel::Error>(())
        })
        .await?;
    }

    Ok(())
}

#[laravel::test]
async fn a_right_to_the_library_that_came_or_went_is_a_changed_screen() -> laravel::Result<()> {
    let shared = Shared::new();
    let app = site(&shared, true);
    app.scope(async || {
        let (megs, pats) = people(&app).await?;
        shared.put(&[("sign", "3")]);
        let (with, without) = (screen(&app, &megs).await, screen(&app, &pats).await);
        // Meg sends the form that Pat was shown, and Pat hers: as if their rights had changed since.
        let saved = save(&app, &megs, &without, json!({ "words": "Mine" })).await;
        assert!(is_stale(&says(&app, &saved).await));
        let saved = save(&app, &pats, &with, json!({ "words": "Mine", "sign": "1" })).await;
        assert!(is_stale(&says(&app, &saved).await));
        assert_eq!([shared.kept("sign"), shared.kept("words")], ["3", ""]);

        Ok(())
    })
    .await
}

/// Whoever may choose a file when a save arrives, and may not any more when it is made, chose none.
#[laravel::test]
async fn a_right_to_the_library_that_is_lost_while_a_save_waits_ends_it() -> laravel::Result<()> {
    let shared = Shared::new();
    let app = site(&shared, true);
    app.scope(async || {
        let (megs, _) = people(&app).await?;
        shared.put(&[("sign", "3")]);
        let drawn = screen(&app, &megs).await;
        shared.state().meanwhile = Some(Meanwhile::Lost);
        save(&app, &megs, &drawn, json!({ "sign": "1" }))
            .await
            .assert_status(403);
        assert_eq!(shared.kept("sign"), "3");

        // Without another file the screen is hers to save, and what lies there stays.
        may_see_files(true).await?;
        shared.state().meanwhile = Some(Meanwhile::Lost);
        let saved = save(&app, &megs, &drawn, json!({ "words": "Mine" })).await;
        assert_eq!(says(&app, &saved).await.0, SAVED);
        assert_eq!([shared.kept("sign"), shared.kept("words")], ["3", "Mine"]);

        Ok(())
    })
    .await
}

#[laravel::test]
async fn what_somebody_else_saved_meanwhile_is_not_overwritten() -> laravel::Result<()> {
    let shared = Shared::new();
    let app = site(&shared, true);
    app.scope(async || {
        let (megs, pats) = people(&app).await?;
        shared.put(&[("sign", "3"), ("greeter", "2")]);

        // Two forms are open, and one is saved: the other is told.
        for other in [json!({ "sign": "1" }), json!({ "greeter": "3" })] {
            let (first, second) = (screen(&app, &megs).await, screen(&app, &megs).await);
            let saved = save(&app, &megs, &first, other.clone()).await;
            assert_eq!(says(&app, &saved).await.0, SAVED);
            let saved = save(&app, &megs, &second, json!({ "words": "Mine" })).await;
            assert!(is_stale(&says(&app, &saved).await), "{other}");
        }
        assert_eq!([shared.kept("sign"), shared.kept("greeter")], ["1", "3"]);

        // Between the moment a save is judged and the one at which it is made, also for somebody who can't see what was
        // changed: what was checked is what is stored, or nothing is.
        shared.state().unseen = vec!["2", "4"];
        for (session, other) in [
            (&megs, &[("sign", "3")][..]),
            (&pats, &[("sign", "3")]),
            (&megs, &[("greeter", "2")]),
            (&megs, &[("greeter", "4")]),
        ] {
            let drawn = screen(&app, session).await;
            shared.state().meanwhile = Some(Meanwhile::Saved(other));
            shared.told();
            let saved = save(&app, session, &drawn, json!({ "words": "Mine" })).await;
            assert!(is_stale(&says(&app, &saved).await), "{other:?}");
            assert!(!shared.told().contains(&"save".to_owned()), "{other:?}");
            assert_eq!(shared.kept(other[0].0), other[0].1);
            shared.put(&[("sign", "1")]);
        }

        Ok(())
    })
    .await
}

#[laravel::test]
async fn what_is_hidden_or_disabled_stays_whatever_is_sent() -> laravel::Result<()> {
    let shared = Shared::new();
    let app = site(&shared, true);
    app.scope(async || {
        let (megs, pats) = people(&app).await?;
        shared.put(&[("rules", "2"), ("keeper", "1")]);
        for session in [&megs, &pats] {
            let drawn = screen(&app, session).await;
            shared.asked();
            shared.told();
            // Hidden by the box that isn't ticked.
            let typed = json!({ "has_rules": "", "rules": "8", "keeper": "9" });
            let saved = save(&app, session, &drawn, typed).await;
            assert_eq!(shared.asked(), Vec::<String>::new());
            assert!(!shared.told().iter().any(|told| told.starts_with("choice")));
            assert_eq!(says(&app, &saved).await, (json!(SAVED), nothing()));
            assert_eq!([shared.kept("rules"), shared.kept("keeper")], ["2", "1"]);
        }

        // Disabled: shown, and what is sent for it is dropped.
        shared.state().disabled = true;
        shared.put(&[("sign", "3"), ("greeter", "2")]);
        let drawn = screen(&app, &megs).await;
        assert_eq!(field(&drawn, "sign")["attachment"]["name"], "sea.png");
        shared.asked();
        shared.told();
        let saved = save(&app, &megs, &drawn, json!({ "sign": "8", "greeter": "9" })).await;
        assert_eq!(shared.asked(), Vec::<String>::new());
        assert!(!shared.told().iter().any(|told| told.starts_with("choice")));
        assert_eq!(says(&app, &saved).await.0, SAVED);
        assert_eq!([shared.kept("sign"), shared.kept("greeter")], ["3", "2"]);

        Ok(())
    })
    .await
}

/// The policy an answer came with.
fn policy(answer: &TestResponse) -> String {
    answer.header("content-security-policy").unwrap_or_default().to_owned()
}

#[laravel::test]
async fn the_page_names_the_place_the_librarys_pictures_come_from() -> laravel::Result<()> {
    const BUCKET: &str = "https://pictures.example.com";

    let shared = Shared::new();
    shared.state().bucket = Some(BUCKET);
    let app = site(&shared, true);
    app.scope(async || {
        let (megs, pats) = people(&app).await?;
        let version = admin_version(&app).await;
        let hours = "/admin/settings/hours";
        for (session, path, names) in [(&megs, PAGE, true), (&pats, PAGE, false), (&megs, hours, false)] {
            let page = app.get(path).with_cookies_from(session).await;
            page.assert_ok();
            assert_eq!(policy(&page).contains(BUCKET), names, "{path}: {}", policy(&page));

            // A visit inside the open page brings no policy, so it loads as a document where one is needed.
            shared.told();
            let visit = app
                .get(path)
                .header("x-inertia", "true")
                .header("x-inertia-version", &version)
                .with_cookies_from(session)
                .await;
            visit.assert_status(if names { 409 } else { 200 });
            assert_eq!(visit.header("x-inertia-location"), names.then_some(path), "{path}");
            assert!(!names || !shared.told().contains(&"load".to_owned()));
        }

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_searched_choice_is_shown_with_its_first_page_and_a_search_is_answered_with_pairs() -> laravel::Result<()> {
    let shared = Shared::new();
    let app = site(&shared, true);
    app.scope(async || {
        let (megs, _) = people(&app).await?;
        shared.put(&[("greeter", "3"), ("sign", "3")]);
        let drawn = screen(&app, &megs).await;
        assert_eq!(field(&drawn, "greeter")["type"], "lookup");
        assert_eq!(
            field(&drawn, "greeter")["options"],
            json!([
                ["3", "Linus"],
                ["1", "Ada"],
                ["2", "Grace <b>Hopper</b>"],
                ["4", "Barbara"]
            ])
        );
        assert_eq!(drawn["values"]["greeter"], "3");
        assert_eq!(drawn.get("kept"), None);

        shared.asked();
        shared.told();
        let found = search(&app, &megs, "lookup=greeter&s=+bar+").await;
        found.assert_ok();
        assert!(found.header("content-type").unwrap().starts_with("application/json"));
        assert_eq!(found.json(), json!([["3", "Linus"], ["4", "Barbara"]]));
        let found = search(&app, &megs, "lookup=greeter&s=Grace").await;
        assert_eq!(found.json(), json!([["3", "Linus"], ["2", "Grace <b>Hopper</b>"]]));
        // Nothing of the settings was loaded for it, and no file asked for.
        assert_eq!(shared.told(), [r#"groups Some("bar")"#, r#"groups Some("Grace")"#]);
        assert_eq!(shared.asked(), Vec::<String>::new());
        // What is no search of theirs shows the first page: too long, or of two lines.
        for query in [
            format!("lookup=greeter&s={}", "a".repeat(101)),
            "lookup=greeter&s=a%0Ab".to_owned(),
            "lookup=greeter".to_owned(),
        ] {
            let found = search(&app, &megs, &query).await;
            assert_eq!(
                found.json(),
                field(&screen(&app, &megs).await, "greeter")["options"],
                "{query}"
            );
        }
        // An ordinary visit to the same address is the screen.
        let page = app
            .get(format!("{PAGE}?lookup=greeter&s=Grace"))
            .with_cookies_from(&megs)
            .await;
        page.assert_ok();
        assert!(page.text().contains("Front desk"));

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_search_is_answered_to_whoever_may_open_the_screen() -> laravel::Result<()> {
    let shared = Shared::new();
    let app = site(&shared, true);
    app.scope(async || {
        let (megs, _) = people(&app).await?;
        account("Ada", true).await?;
        account_as("Ben", "editor").await?;
        let (adas, bens) = (enter(&app, "Ada").await, enter(&app, "Ben").await);
        let query = "lookup=greeter&s=Grace";
        shared.told();
        let nobody = search(&app, &app.get("/admin/login").await, query).await;
        nobody.assert_status(401);
        search(&app, &bens, query).await.assert_status(403);
        shared.state().managers_only = true;
        search(&app, &megs, query).await.assert_status(403);
        search(&app, &adas, query).await.assert_ok();
        shared.state().managers_only = false;
        assert_eq!(
            shared.told(),
            [r#"groups Some("Grace")"#],
            "the refused were asked about"
        );

        // What isn't searched for on this screen, and a name that is given twice.
        for query in ["lookup=words&s=a", "lookup=nothing&s=a", "lookup=sign&s=a"] {
            search(&app, &megs, query).await.assert_status(404);
        }
        let twice = search(&app, &megs, "lookup=greeter&lookup=keeper&s=Grace").await;
        assert!(!twice.text().starts_with('['), "{}", twice.text());

        // The password was typed too long ago: that is said, and the session is as it was.
        app.travel(16.minutes());
        for asks in [Asks::Lately, Asks::EachTime] {
            shared.state().asks = Some(asks);
            shared.told();
            let refused = search(&app, &megs, query).await;
            refused.assert_status(403);
            assert!(refused.text().contains("Type your password again first"));
            assert!(refused.session("admin.confirm.back").is_none());
            assert_eq!(shared.told(), Vec::<String>::new());
        }
        shared.state().asks = Some(Asks::Never);
        search(&app, &megs, query).await.assert_ok();

        Ok(())
    })
    .await
}

#[laravel::test]
async fn nothing_is_asked_before_the_password_is_typed() -> laravel::Result<()> {
    let shared = Shared::new();
    let app = site(&shared, true);
    app.scope(async || {
        let (megs, _) = people(&app).await?;
        shared.put(&[("sign", "3")]);
        let drawn = screen(&app, &megs).await;
        app.travel(16.minutes());
        shared.asked();
        shared.told();
        app.get(PAGE)
            .with_cookies_from(&megs)
            .await
            .assert_redirect_to("/admin/confirm");
        save(&app, &megs, &drawn, json!({ "sign": "1", "greeter": "1" }))
            .await
            .assert_redirect_to("/admin/confirm");
        assert_eq!((shared.asked(), shared.told()), (vec![], vec![]));
        assert_eq!(shared.kept("sign"), "3");

        Ok(())
    })
    .await
}

#[laravel::test]
async fn only_a_choice_the_screen_allows_is_stored() -> laravel::Result<()> {
    let shared = Shared::new();
    let app = site(&shared, true);
    app.scope(async || {
        let (megs, _) = people(&app).await?;
        let drawn = screen(&app, &megs).await;
        // It is asked about a line of plain text and nothing else, and before the screen checks anything.
        for (wrong, asked) in [
            ("9", vec!["choice greeter 9"]),
            ("1\n2", vec![]),
            (&*"1".repeat(256), vec![]),
        ] {
            shared.told();
            let saved = save(&app, &megs, &drawn, json!({ "greeter": wrong })).await;
            let told = shared.told();
            assert!(
                !told.iter().any(|told| told.starts_with("check") || told == "save"),
                "{told:?}"
            );
            let choices: Vec<&String> = told.iter().filter(|told| told.starts_with("choice")).collect();
            assert_eq!(choices, asked.iter().collect::<Vec<_>>());
            let wrong = says(&app, &saved).await.1;
            assert!(
                wrong["greeter"]
                    .as_str()
                    .is_some_and(|said| said.contains("Who greets"))
            );
        }
        // What is wrong with a choice and with a file is said together.
        let saved = save(&app, &megs, &drawn, json!({ "greeter": "9", "sign": "8" })).await;
        assert_eq!(
            says(&app, &saved).await.1,
            json!({ "greeter": NOT_A_CHOICE, "sign": NO_SIGN })
        );

        shared.told();
        let saved = save(&app, &megs, &drawn, json!({ "greeter": "3" })).await;
        let told = shared.told();
        assert_eq!(
            told.iter().filter(|told| told.starts_with("choice")).count(),
            1,
            "{told:?}"
        );
        assert_eq!(says(&app, &saved).await.0, SAVED);
        assert_eq!(shared.kept("greeter"), "3");

        // The one that is there, sent back by a script that sends everything, is no new choice.
        let drawn = screen(&app, &megs).await;
        shared.state().is_lost = true;
        let saved = save(&app, &megs, &drawn, json!({ "words": "Come in", "greeter": "3" })).await;
        assert_eq!(says(&app, &saved).await.0, SAVED);
        // When the screen can't say whether another is one, that is an error, and nothing is stored.
        let drawn = screen(&app, &megs).await;
        save(&app, &megs, &drawn, json!({ "greeter": "1" }))
            .await
            .assert_status(500);
        assert_eq!(shared.kept("greeter"), "3");
        shared.state().is_lost = false;

        // Taken away again.
        let saved = save(&app, &megs, &drawn, json!({ "greeter": "" })).await;
        assert_eq!(says(&app, &saved).await.0, SAVED);
        assert_eq!(shared.kept("greeter"), "");

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_screen_that_does_not_say_who_may_be_chosen_stores_nobody() -> laravel::Result<()> {
    let app = site(&Shared::new(), true);
    app.scope(async || {
        let (megs, _) = people(&app).await?;
        let drawn = inertia(&app, &megs, "/admin/settings/quiet").await["props"]["options"].clone();
        assert_eq!(field(&drawn, "who")["options"].as_array().map(Vec::len), Some(4));
        let saved = app
            .put("/admin/settings/quiet")
            .json(json!({ "seen": drawn["seen"], "values": { "who": "1" } }))
            .with_cookies_from(&megs)
            .await;
        let wrong = saved.session("errors").map(ToString::to_string).unwrap_or_default();
        assert!(wrong.contains("Choose one of the options for Who."), "{wrong}");

        Ok(())
    })
    .await
}

/// What is stored may be somebody that whoever asks isn't shown. They are told that there is a choice and nothing of it.
#[laravel::test]
async fn a_choice_that_is_not_among_theirs_is_told_to_nobody_and_stays() -> laravel::Result<()> {
    let shared = Shared::new();
    let app = site(&shared, true);
    app.scope(async || {
        let (megs, _) = people(&app).await?;
        shared.state().unseen = vec!["2", "4"];
        shared.put(&[("greeter", "4")]);
        let drawn = screen(&app, &megs).await;
        assert_eq!(drawn["kept"], json!(["greeter"]));
        assert_eq!(drawn["values"]["greeter"], "");
        assert!(!drawn.to_string().contains("Barbara"), "{drawn}");
        assert_ne!(drawn["seen"], mark_with(&drawn, "greeter", "4"));
        // Another that they aren't shown makes no difference to what they are told. None does, and so does one they see.
        shared.put(&[("greeter", "2")]);
        assert_eq!(screen(&app, &megs).await, drawn);
        for other in ["", "1"] {
            shared.put(&[("greeter", other)]);
            let now = screen(&app, &megs).await;
            assert_ne!(now["seen"], drawn["seen"]);
            assert_eq!(now.get("kept"), None);
        }
        shared.put(&[("greeter", "4")]);

        let saved = save(&app, &megs, &drawn, json!({ "words": "Come in" })).await;
        assert_eq!(says(&app, &saved).await, (json!(SAVED), nothing()));
        assert_eq!(shared.kept("greeter"), "4");

        // A guess at it is asked about and answered as any other.
        let drawn = screen(&app, &megs).await;
        for guess in ["4", "2", "9"] {
            shared.told();
            let saved = save(&app, &megs, &drawn, json!({ "greeter": guess })).await;
            let told = shared.told();
            assert!(told.contains(&format!("choice greeter {guess}")), "{told:?}");
            assert_eq!(
                says(&app, &saved).await,
                (Value::Null, json!({ "greeter": NOT_A_CHOICE })),
                "{guess}"
            );
        }
        // So is one of two lines, which something else may have stored.
        shared.put(&[("greeter", "4\n5")]);
        let drawn = screen(&app, &megs).await;
        for guess in ["4\n5", "4\n6"] {
            shared.told();
            let saved = save(&app, &megs, &drawn, json!({ "greeter": guess })).await;
            assert!(!shared.told().iter().any(|told| told.starts_with("choice")));
            assert_eq!(says(&app, &saved).await.1, json!({ "greeter": NOT_A_CHOICE }));
        }
        // Another takes its place, and so does none.
        for chosen in ["1", ""] {
            shared.put(&[("greeter", "4")]);
            let drawn = screen(&app, &megs).await;
            let saved = save(&app, &megs, &drawn, json!({ "greeter": chosen })).await;
            assert_eq!(says(&app, &saved).await.0, SAVED);
            assert_eq!(shared.kept("greeter"), chosen);
        }

        Ok(())
    })
    .await
}
