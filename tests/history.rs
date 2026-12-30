//! A record's earlier versions and what is kept of its form: who is let in, what a resource may get wrong
//! without harm, and that restoring one is a save like any other.

mod common;
#[path = "common/fussy.rs"]
mod fussy_store;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use common::*;
use fussy_store::{store_that_is_silent, store_that_refuses};
use laravel::foundation::ApplicationBuilder;
use laravel::http::middleware::Timeout;
use laravel::prelude::Request;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use laravel::time::tz::TimeZone;
use laravel::time::{Timestamp, ZonedDateTime};
use otwdesign_admin::{
    Access, Action, AnyHistory, Asks, Autosaved, Column, Field, History, Invalid, KeptBeside, ListQuery, Listing,
    RegistersAdmin, Resource, Uploads, Values, Version, Versions, Which, seen,
};
use serde_json::{Value, json};

/// What another package's code may do when it is asked something.
#[derive(Clone, Copy, Default, PartialEq)]
enum Does {
    #[default]
    Answers,
    Fails,
    Hangs,
    Panics,
    /// It says that the record isn't what it was.
    Stale,
    Refuses,
    /// It answers with a version of another record.
    OfAnother,
    /// It answers with another version of the record than the one that was asked for.
    OfAnotherDay,
    /// It answers with somebody else's autosave.
    Somebodys,
    /// It answers with a mark no address can hold, or with the wrong kind of answer.
    Nonsense,
}

impl Does {
    async fn run(self) -> laravel::Result<()> {
        match self {
            Self::Fails => Err(laravel::Error::msg("the letter box is on fire")),
            Self::Hangs => std::future::pending().await,
            Self::Panics => panic!("a letter bit the postman"),
            _ => Ok(()),
        }
    }

    fn refusal(self) -> Option<Invalid> {
        match self {
            Self::Stale => Some(Invalid::stale()),
            Self::Refuses => Some(Invalid::field("title", "Not that title.")),
            _ => None,
        }
    }
}

struct State {
    letters: BTreeMap<String, Values>,
    /// The versions of the letter 7, the newest first: id, words, when.
    earlier: Vec<(u32, Values, i64)>,
    /// By letter and person: mark, words, when.
    autosaves: BTreeMap<(String, String), (String, Values, i64)>,
    does: Does,
    /// The same of what it does when a form that was kept has been saved.
    forgets: Does,
    /// How many seconds go by when it is asked for the fields, before anything is changed.
    slow: u64,
    /// How many go by while it makes a change.
    busy: u64,
    texts: Vec<&'static str>,
    keeps: bool,
    editable: bool,
    creatable: bool,
    /// New letters are files somebody uploads.
    uploads: bool,
    asks: Asks,
    /// The keys of the fields this person's form doesn't have, and of those it only shows.
    without: Vec<&'static str>,
    disabled: Vec<&'static str>,
    /// The zone in which this person types the date of a letter. Without one the form has no date.
    dated_in: Option<TimeZone>,
    /// Everything this was asked, in order.
    asked: Vec<String>,
    /// How many seconds the last change was given.
    left: Option<u16>,
}

const MINE: [(&str, &str); 4] = [
    ("title", "Dear all"),
    ("text", "<p>Come at noon.</p>"),
    ("note", "Bring cake."),
    ("state", "sent"),
];

fn values(pairs: &[(&str, &str)]) -> Values {
    pairs
        .iter()
        .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
        .collect()
}

impl Default for State {
    fn default() -> Self {
        Self {
            letters: BTreeMap::from([
                ("7".to_owned(), values(&MINE)),
                ("8".to_owned(), values(&MINE)),
                ("locked".to_owned(), values(&MINE)),
            ]),
            earlier: vec![
                (
                    12,
                    values(&[("title", "Dear some"), ("text", "<p>Come at ten.</p>"), ("note", "")]),
                    200,
                ),
                (
                    11,
                    values(&[("title", ""), ("text", "<p>Come.</p>"), ("note", "x")]),
                    100,
                ),
            ],
            autosaves: BTreeMap::new(),
            does: Does::Answers,
            forgets: Does::Answers,
            slow: 0,
            busy: 0,
            texts: vec!["title", "text", "note"],
            keeps: true,
            editable: true,
            creatable: true,
            uploads: false,
            asks: Asks::Never,
            without: Vec::new(),
            disabled: Vec::new(),
            dated_in: None,
            asked: Vec::new(),
            left: None,
        }
    }
}

/// Letters, with their earlier versions.
#[derive(Clone, Default)]
struct Letters(Arc<Mutex<State>>);

impl Letters {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn asked(&self) -> Vec<String> {
        std::mem::take(&mut self.state().asked)
    }

    fn note(&self, what: impl Into<String>) -> Does {
        let mut state = self.state();
        state.asked.push(what.into());

        state.does
    }

    /// Makes a change in as many of eight seconds as `request` has left, and notes how many that are.
    async fn changes(&self, request: &Request) -> laravel::Result<()> {
        let left = Access::of(request).expect("an admin route").seconds_left(8)?;
        let busy = {
            let mut state = self.state();
            state.left = Some(left);
            state.busy
        };
        if busy > 0 {
            // The framework looks at the clock once a request waits for something.
            let moment = Duration::from_millis(20);
            tokio::time::sleep(moment).await;
            goes_by(Duration::from_secs(busy)).await;
            tokio::time::sleep(moment).await;
        }

        Ok(())
    }
}

fn at(second: i64) -> ZonedDateTime {
    Timestamp::from_second(second).unwrap().to_zoned_datetime(TimeZone::UTC)
}

fn me(request: &Request) -> String {
    Access::of(request).expect("an admin route").user_id().to_owned()
}

/// `values` in one line, for what was asked.
fn line(values: &Values) -> String {
    values
        .iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect::<Vec<_>>()
        .join("|")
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
            Action::List => "see_letters",
            Action::Create => "add_letters",
            _ => "change_letters",
        }
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("title", "Title")]
    }

    fn creatable(&self) -> bool {
        self.state().creatable
    }

    fn uploads(&self) -> Option<Uploads> {
        self.state().uploads.then(|| Uploads::new(1024))
    }

    fn editable(&self) -> bool {
        self.state().editable
    }

    fn asks(&self) -> Asks {
        self.state().asks
    }

    fn checks_what_it_stored(&self) -> bool {
        true
    }

    async fn fields(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
        let slow = self.state().slow;
        if slow > 0 {
            goes_by(Duration::from_secs(slow)).await;
        }
        let state = self.state();

        Ok([
            Field::text("title", "Title").required(),
            Field::rich_text("text", "Text"),
            Field::textarea("note", "Note").max(40),
            Field::select("state", "State", [("new", "New"), ("sent", "Sent")]).required(),
        ]
        .into_iter()
        .chain(
            state
                .dated_in
                .as_ref()
                .map(|zone| Field::date_time("on", "Sent on").in_zone(zone)),
        )
        .filter(|field| !state.without.iter().any(|key| field.key == *key))
        .map(|field| {
            if state.disabled.iter().any(|key| field.key == *key) {
                field.disabled()
            } else {
                field
            }
        })
        .collect())
    }

    async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
        Ok(Listing {
            rows: Vec::new(),
            total: 0,
        })
    }

    async fn find(&self, _: &Request, id: &str) -> laravel::Result<Option<Values>> {
        if id == "locked" {
            laravel::abort!(403);
        }

        Ok(self.state().letters.get(id).cloned())
    }

    async fn create(&self, _: &Request, _: &Values) -> laravel::Result<Result<String, Invalid>> {
        Ok(Ok("9".to_owned()))
    }

    async fn update(
        &self,
        request: &Request,
        id: &str,
        values: &Values,
    ) -> laravel::Result<Option<Result<(), Invalid>>> {
        let does = self.note(format!("update {id} {} {}", line(values), seen(request).is_some()));
        does.run().await?;
        self.changes(request).await?;
        if let Some(refusal) = does.refusal() {
            return Ok(Some(Err(refusal)));
        }
        self.state().letters.insert(id.to_owned(), values.clone());

        Ok(Some(Ok(())))
    }

    fn history(&self) -> Option<&dyn AnyHistory> {
        Some(self)
    }
}

impl History for Letters {
    fn texts(&self) -> Vec<&str> {
        self.state().texts.clone()
    }

    fn autosaves(&self) -> bool {
        self.state().keeps
    }

    async fn kept(&self, request: &Request, id: &str) -> laravel::Result<KeptBeside> {
        let does = self.note(format!("kept {id}"));
        does.run().await?;
        let state = self.state();
        let mark = state
            .autosaves
            .get(&(id.to_owned(), me(request)))
            .map(|(mark, ..)| mark.clone());
        let mark = if does == Does::Nonsense {
            Some("a mark\r\n".to_owned())
        } else {
            mark
        };

        Ok(KeptBeside::revisions(state.earlier.len() as u64).with_autosave(mark))
    }

    async fn versions(
        &self,
        request: &Request,
        id: &str,
        older_than: Option<&str>,
        limit: usize,
    ) -> laravel::Result<Versions> {
        let does = self.note(format!("versions {id} {older_than:?} {limit}"));
        does.run().await?;
        let before = older_than.map_or(u32::MAX, |id| id.parse().unwrap_or(0));
        let state = self.state();
        let of = if does == Does::OfAnother { "8" } else { id };
        let person = me(request);
        let whose = if does == Does::Somebodys {
            "somebody else"
        } else {
            &person
        };

        Ok(Versions::current(Some("Ada".to_owned()), at(300))
            .autosave(
                state
                    .autosaves
                    .get(&(id.to_owned(), person.clone()))
                    .map(|(mark, _, when)| {
                        Version::autosave(of, whose, mark)
                            .by(Some("Ada".to_owned()))
                            .at(at(*when))
                    }),
            )
            .earlier(
                state
                    .earlier
                    .iter()
                    .filter(|(number, ..)| *number < before)
                    .take(limit)
                    .map(|(number, _, when)| {
                        Version::revision(number, of)
                            .by(Some("Ben <b>".to_owned()))
                            .at(at(*when))
                    })
                    .collect(),
            ))
    }

    async fn version(&self, request: &Request, id: &str, which: Which<'_>) -> laravel::Result<Option<Version>> {
        let does = self.note(format!("version {id} {which:?}"));
        does.run().await?;
        let state = self.state();
        let of = if does == Does::OfAnother { "8" } else { id };
        let person = me(request);
        let whose = if does == Does::Somebodys {
            "somebody else"
        } else {
            &person
        };
        // A resource may hand over more than its words. None of it is shown.
        let more = |words: &Values| {
            let mut words = words.clone();
            words.insert("secret".to_owned(), "a grudge".to_owned());
            words
        };

        Ok(match which {
            Which::Autosave => state
                .autosaves
                .get(&(id.to_owned(), person.clone()))
                .map(|(mark, words, when)| Version::autosave(of, whose, mark).at(at(*when)).values(more(words))),
            Which::Revision(asked) => state
                .earlier
                .iter()
                .find(|(number, ..)| (number.to_string() == asked) != (does == Does::OfAnotherDay))
                .map(|(number, words, when)| Version::revision(number, of).at(at(*when)).values(more(words))),
        })
    }

    async fn autosave(
        &self,
        request: &Request,
        id: Option<&str>,
        values: &Values,
    ) -> laravel::Result<Option<Result<Autosaved, Invalid>>> {
        let does = self.note(format!("autosave {id:?} {}", line(values)));
        does.run().await?;
        self.changes(request).await?;
        if let Some(refusal) = does.refusal() {
            return Ok(Some(Err(refusal)));
        }
        let mut state = self.state();
        let number = state.asked.len() + 400 + state.autosaves.len();
        Ok(Some(Ok(match id {
            _ if does == Does::Nonsense => id.map_or(Autosaved::same(), Autosaved::added),
            None => {
                state.letters.insert(number.to_string(), values.clone());
                Autosaved::added(number)
            }
            Some(id) => {
                let mark = format!("m{number}");
                state
                    .autosaves
                    .insert((id.to_owned(), me(request)), (mark.clone(), values.clone(), 400));
                Autosaved::beside(mark)
            }
        })))
    }

    async fn forget_autosave(&self, _: &Request, id: &str, mark: &str) -> laravel::Result<()> {
        self.note(format!("forget {id} {mark}"));
        let forgets = self.state().forgets;

        forgets.run().await
    }
}

fn with(letters: &Letters) -> ApplicationBuilder {
    let letters = letters.clone();

    bare().with_services(move |app| {
        for name in ["see_letters", "add_letters", "change_letters"] {
            app.admin().capability(name, name);
        }
        app.admin().resource(letters.clone());
    })
}

fn letters(change: impl FnOnce(&mut State)) -> Letters {
    let mut state = State::default();
    change(&mut state);

    Letters(Arc::new(Mutex::new(state)))
}

fn status(response: &TestResponse) -> u16 {
    response.status().as_u16()
}

async fn post(app: &Application, session: &TestResponse, path: &str, body: Value) -> TestResponse {
    app.post(path)
        .header("accept", "application/json")
        .json(body)
        .with_cookies_from(session)
        .await
}

/// The words of a version, as the compare screen asks for them.
async fn words(app: &Application, session: &TestResponse, version: &str) -> TestResponse {
    app.get(format!("/admin/letters/7/revisions/{version}"))
        .header("accept", "application/json")
        .with_cookies_from(session)
        .await
}

/// Whoever reads the log, which is one for all tests of this file, reads it alone.
static LOG: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const EDIT: &str = "/admin/letters/7/edit";
const COMPARE: &str = "/admin/letters/7/revisions";
const NAME: &str = "0123456789abcdef0123456789abcdef";

fn notice(response: &TestResponse) -> String {
    response
        .session("admin.notice")
        .map(ToString::to_string)
        .unwrap_or_default()
}

#[laravel::test]
async fn the_form_is_told_what_there_is_beside_the_record() -> laravel::Result<()> {
    let letters = letters(|_| {});
    let app = with(&letters).create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let page = inertia(&app, &session, EDIT).await;
        assert_eq!(
            page["props"]["history"],
            json!({ "keeps": ["title", "text", "note"], "revisions": 2 })
        );
        assert_eq!(letters.asked(), ["kept 7"], "it is asked once");

        let kept = post(
            &app,
            &session,
            "/admin/letters/7/autosave",
            json!({ "values": { "title": "Dear" } }),
        )
        .await;
        let mark = kept.json()["mark"].clone();
        let page = inertia(&app, &session, EDIT).await;
        assert_eq!(page["props"]["history"]["autosave"], mark);

        // A new one has nothing beside it, and is kept all the same.
        letters.asked();
        let page = inertia(&app, &session, "/admin/letters/new").await;
        assert_eq!(page["props"]["history"], json!({ "keeps": ["title", "text", "note"] }));
        assert!(letters.asked().is_empty());

        // A field that isn't this person's to change is not kept, and one they aren't shown is named to nobody.
        letters.state().without = vec!["note"];
        letters.state().disabled = vec!["title"];
        let page = inertia(&app, &session, EDIT).await;
        assert_eq!(page["props"]["history"]["keeps"], json!(["text"]));

        // A resource without a history says nothing of one.
        let page = inertia(&app, &session, "/admin/users/new").await;
        assert!(page["props"].get("history").is_none(), "{}", page["props"]["history"]);

        Ok(())
    })
    .await
}

/// "Draft saved at .." is the time where the form's own dates are typed, and the site's where it has none.
#[laravel::test]
async fn a_form_that_is_kept_is_told_what_time_it_is_there() -> laravel::Result<()> {
    let letters = letters(|_| {});
    let app = with(&letters).with_env("ADMIN_TIMEZONE", "Europe/Rome").create();
    app.scope(async || {
        app.travel_to("2026-12-22T23:05:00Z".parse::<Timestamp>().unwrap());
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let kept_at = async |path: &str, title: &str| {
            let typed = json!({ "title": title, "text": "", "note": "" });
            let kept = post(&app, &session, path, json!({ "values": typed, "form": NAME })).await;
            kept.assert_ok();

            kept.json()["at"].clone()
        };
        assert_eq!(kept_at("/admin/letters/7/autosave", "One").await, "12:05 am");
        letters.state().dated_in = TimeZone::get("America/New_York").ok();
        assert_eq!(kept_at("/admin/letters/7/autosave", "Two").await, "6:05 pm");
        assert_eq!(kept_at("/admin/letters/autosave", "Three").await, "6:05 pm");
        let page = inertia(&app, &session, EDIT).await;
        let fields = page["props"]["fields"].as_array().unwrap();
        assert_eq!(fields.last().unwrap()["zone"], "America/New_York");
        assert!(
            fields[..4].iter().all(|field| field.get("zone").is_none()),
            "{fields:?}"
        );

        Ok(())
    })
    .await
}

#[laravel::test]
async fn the_form_stands_whatever_becomes_of_the_history() -> laravel::Result<()> {
    let _alone = LOG.lock().await;
    keep_the_log();
    let letters = letters(|_| {});
    let app = with(&letters).create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        for does in [Does::Fails, Does::Panics, Does::Hangs] {
            letters.state().does = does;
            logged("");
            let page = inertia(&app, &session, EDIT).await;
            assert_eq!(page["props"]["values"]["title"], "Dear all");
            assert_eq!(
                page["props"]["history"],
                json!({ "keeps": ["title", "text", "note"], "unread": true })
            );
            assert_eq!(warned("the page is answered without it").len(), 1);
        }
        // A mark that can't be handed back is none.
        letters.state().does = Does::Nonsense;
        let page = inertia(&app, &session, EDIT).await;
        assert!(page["props"]["history"].get("autosave").is_none());

        Ok(())
    })
    .await
}

/// The person and their grants, on every page. What a history costs more is the resource's own.
#[laravel::test]
async fn the_admin_reads_nothing_of_its_own_for_a_history() -> laravel::Result<()> {
    let letters = letters(|_| {});
    let app = with(&letters).create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let ran = Arc::new(Mutex::new(0));
        let counts = Arc::clone(&ran);
        laravel::db::listen(move |_| *counts.lock().unwrap() += 1);
        let ran = || std::mem::take(&mut *ran.lock().unwrap());
        for path in [EDIT, COMPARE, "/admin/letters/new"] {
            inertia(&app, &session, path).await;
            assert_eq!(ran(), 2, "{path}");
        }
        words(&app, &session, "12").await.assert_ok();
        assert_eq!(ran(), 2, "a version");
        let typed = json!({ "form": NAME, "values": { "title": "x", "text": "", "note": "" } });
        for path in ["/admin/letters/7/autosave", "/admin/letters/autosave"] {
            post(&app, &session, path, typed.clone()).await.assert_ok();
            assert_eq!(ran(), 2, "{path}");
        }

        Ok(())
    })
    .await
}

/// Every address of a history, by what it takes to be let in. Nothing is asked of the resource's history for
/// somebody who isn't.
#[laravel::test]
async fn nobody_reads_or_keeps_what_they_may_not_edit() -> laravel::Result<()> {
    let letters = letters(|_| {});
    let app = with(&letters).create();
    app.scope(async || {
        account("Ada", true).await?;
        role_with("reader", &["access_admin", "see_letters", "add_letters"]).await?;
        account_as("Ben", "reader").await?;
        let (ada, ben) = (enter(&app, "Ada").await, enter(&app, "Ben").await);
        let addresses = |id: &str| {
            [
                (false, format!("/admin/letters/{id}/revisions")),
                (false, format!("/admin/letters/{id}/revisions/12")),
                (false, format!("/admin/letters/{id}/revisions/autosave")),
                (false, format!("/admin/letters/{id}/revisions/current")),
                (true, format!("/admin/letters/{id}/revisions/12/restore")),
                (true, format!("/admin/letters/{id}/autosave")),
            ]
        };
        let ask = async |session: Option<&TestResponse>, (changes, path): &(bool, String)| {
            let request = if *changes {
                app.post(path)
                    .json(json!({ "values": { "title": "x" }, "seen": "x", "mark": "x" }))
            } else {
                app.get(path)
            };
            let request = request.header("accept", "application/json");
            status(&match session {
                Some(session) => request.with_cookies_from(session).await,
                None => request.await,
            })
        };
        for address in addresses("7") {
            assert_eq!(ask(None, &address).await, 401, "{address:?} for a guest");
            assert_eq!(ask(Some(&ben), &address).await, 403, "{address:?} for a reader");
        }
        for address in addresses("locked") {
            assert_eq!(ask(Some(&ada), &address).await, 403, "{address:?} for what is refused");
        }
        // An id no record can have is asked of nobody, whatever a resource makes of it.
        let long = "x".repeat(300);
        letters.state().letters.insert(long.clone(), values(&MINE));
        for id in ["none".to_owned(), long] {
            for address in addresses(&id) {
                assert_eq!(ask(Some(&ada), &address).await, 404, "{address:?} for no letter");
            }
        }
        // Somebody who may add and not edit has no form that is kept, and makes no draft.
        let page = inertia(&app, &ben, "/admin/letters/new").await;
        assert!(page["props"].get("history").is_none());
        let draft = json!({ "form": NAME, "values": { "title": "x" } });
        assert_eq!(
            status(&post(&app, &ben, "/admin/letters/autosave", draft.clone()).await),
            403
        );
        let guest = app
            .post("/admin/letters/autosave")
            .header("accept", "application/json")
            .json(draft)
            .await;
        assert_eq!(status(&guest), 401);
        // Nor does somebody who may edit and not add.
        role_with("proofreader", &["access_admin", "see_letters", "change_letters"]).await?;
        account_as("Cy", "proofreader").await?;
        let cy = enter(&app, "Cy").await;
        let draft = json!({ "form": NAME, "values": { "title": "x", "text": "", "note": "" } });
        assert_eq!(
            status(&post(&app, &cy, "/admin/letters/autosave", draft.clone()).await),
            403
        );
        // A page left open overnight keeps on sending what was typed, however long that is.
        let long = json!({ "values": { "note": "x".repeat(200_000) } });
        let guest = app
            .post("/admin/letters/7/autosave")
            .header("accept", "application/json")
            .json(long)
            .await;
        assert_eq!(status(&guest), 401);
        // A list without a history has none of the addresses.
        for path in ["accounts/1/revisions", "accounts/1/revisions/1", "users/1/revisions"] {
            assert_eq!(ask(Some(&ada), &(false, format!("/admin/{path}"))).await, 404, "{path}");
        }
        for path in ["accounts/1/revisions/1/restore", "users/1/autosave", "users/autosave"] {
            assert_eq!(ask(Some(&ada), &(true, format!("/admin/{path}"))).await, 404, "{path}");
        }
        assert_eq!(letters.asked(), Vec::<String>::new());

        Ok(())
    })
    .await
}

#[laravel::test]
async fn the_screen_offers_the_versions_in_the_order_they_were_written() -> laravel::Result<()> {
    let _alone = LOG.lock().await;
    keep_the_log();
    let letters = letters(|_| {});
    let app = with(&letters).create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let key = ("7".to_owned(), ada.id.to_string());
        letters
            .state()
            .autosaves
            .insert(key.clone(), ("m1".to_owned(), values(&[("title", "Mine")]), 400));
        let ids = |page: &Value| {
            let versions = page["props"]["options"]["versions"].as_array().unwrap();
            versions
                .iter()
                .map(|version| version["id"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        let page = inertia(&app, &session, &format!("{COMPARE}?revision=12")).await;
        assert_eq!(page["component"], "Panel");
        assert_eq!(page["props"]["title"], "Compare Revisions of “Dear all”");
        assert_eq!(ids(&page), ["11", "12", "current", "autosave"]);
        let options = &page["props"]["options"];
        assert_eq!(options["open"], "12");
        assert_eq!(options["restores"], true);
        assert_eq!(options["newest"], true);
        assert_eq!(
            options["texts"],
            json!([["title", "Title"], ["text", "Text"], ["note", "Note"]])
        );
        assert_eq!(
            options["versions"][1],
            json!({ "id": "12", "by": "Ben <b>", "at": 200, "said": "1 Jan 1970 @ 00:03" })
        );
        // The words of the versions are in no page.
        assert!(!page.to_string().contains("Come at ten"), "{page}");

        // An autosave from before the last save stands before it.
        letters
            .state()
            .autosaves
            .insert(key, ("m1".to_owned(), values(&[]), 250));
        let page = inertia(&app, &session, COMPARE).await;
        assert_eq!(ids(&page), ["11", "12", "autosave", "current"]);

        // What isn't of this letter, and what isn't theirs, is shown to nobody.
        for (does, left) in [
            (Does::OfAnother, vec!["current"]),
            (Does::Somebodys, vec!["11", "12", "current"]),
        ] {
            letters.state().does = does;
            logged("");
            assert_eq!(ids(&inertia(&app, &session, COMPARE).await), left);
            assert!(!warned("a version of another record").is_empty());
        }

        // A title of nothing.
        letters.state().does = Does::Answers;
        letters
            .state()
            .letters
            .get_mut("7")
            .unwrap()
            .insert("title".to_owned(), " ".to_owned());
        let page = inertia(&app, &session, COMPARE).await;
        assert_eq!(page["props"]["title"], "Compare Revisions of “(no title)”");

        // More than a page of them.
        letters.state().earlier = (1..=250).rev().map(|number| (number, values(&[]), 50)).collect();
        let page = inertia(&app, &session, COMPARE).await;
        assert_eq!(ids(&page).len(), 102);
        let older = page["props"]["options"]["older"].as_str().unwrap().to_owned();
        assert_eq!(older, format!("{COMPARE}?before=151"));
        let page = inertia(&app, &session, &older).await;
        assert_eq!(ids(&page)[0], "51");
        assert_eq!(page["props"]["options"]["newest"], false);
        let page = inertia(&app, &session, &format!("{COMPARE}?before=51")).await;
        assert_eq!(page["props"]["options"]["older"], Value::Null);

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_version_is_read_with_its_record_and_by_its_own_person() -> laravel::Result<()> {
    let _alone = LOG.lock().await;
    keep_the_log();
    let letters = letters(|_| {});
    let app = with(&letters).create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        letters.state().autosaves.insert(
            ("7".to_owned(), ada.id.to_string()),
            ("m1".to_owned(), values(&[("title", "Mine")]), 400),
        );
        let answer = words(&app, &session, "12").await;
        answer.assert_ok();
        assert_eq!(answer.header("cache-control"), Some("no-store, private"));
        assert_eq!(
            answer.json()["values"],
            json!({ "title": "Dear some", "text": "<p>Come at ten.</p>", "note": "" }),
            "the words, and nothing else the resource handed over"
        );
        assert_eq!(
            words(&app, &session, "autosave").await.json()["values"]["title"],
            "Mine"
        );
        assert_eq!(
            words(&app, &session, "current").await.json()["values"]["title"],
            "Dear all"
        );
        let long = "9".repeat(300);
        for other in ["13", "012", &long] {
            assert_eq!(status(&words(&app, &session, other).await), 404, "{other}");
        }
        // A field this person's form doesn't have is not theirs to read in an earlier version either.
        letters.state().without = vec!["note"];
        let answer = words(&app, &session, "12").await.json();
        assert!(answer["values"].get("note").is_none(), "{answer}");
        letters.state().without = Vec::new();

        for (does, version) in [
            (Does::OfAnother, "12"),
            (Does::OfAnotherDay, "12"),
            (Does::OfAnother, "autosave"),
            (Does::Somebodys, "autosave"),
        ] {
            letters.state().does = does;
            logged("");
            assert_eq!(status(&words(&app, &session, version).await), 404, "{version}");
            assert_eq!(warned("a version of another record").len(), 1);
        }

        Ok(())
    })
    .await
}

/// What the button of the compare screen sends for `version`.
async fn restored(app: &Application, session: &TestResponse, version: &str) -> TestResponse {
    let page = inertia(app, session, COMPARE).await;
    let mark = words(app, session, version).await.json()["mark"].clone();
    let body = json!({ "seen": page["props"]["options"]["seen"], "mark": mark });

    app.post(format!("{COMPARE}/{version}/restore"))
        .json(body)
        .with_cookies_from(session)
        .await
}

#[laravel::test]
async fn restoring_is_a_save_of_the_record_with_the_words_of_the_version() -> laravel::Result<()> {
    let letters = letters(|_| {});
    let app = with(&letters).create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let done = restored(&app, &session, "12").await;
        done.assert_redirect_to(EDIT);
        assert!(
            notice(&done).contains("Letter restored to revision from 1 Jan 1970 @ 00:03."),
            "{}",
            notice(&done)
        );
        let asked = letters.asked();
        assert_eq!(
            asked.last().unwrap(),
            "update 7 note=|state=sent|text=<p>Come at ten.</p>|title=Dear some true",
            "the state is the letter's own, and the save is told what the screen showed"
        );

        // An autosave goes with the save, by its own mark.
        let key = ("7".to_owned(), ada.id.to_string());
        let kept = |title: &str| {
            (
                "m5".to_owned(),
                values(&[("title", title), ("text", ""), ("note", "")]),
                400,
            )
        };
        letters.state().autosaves.insert(key.clone(), kept("Mine"));
        let done = restored(&app, &session, "autosave").await;
        assert!(
            notice(&done).contains("Letter restored to autosave from "),
            "{}",
            notice(&done)
        );
        assert_eq!(letters.asked().last().unwrap(), "forget 7 m5");

        // Every way it can end without a save says why, and changes nothing.
        letters.state().autosaves.insert(key.clone(), kept("Mine"));
        let screen = inertia(&app, &session, COMPARE).await["props"]["options"]["seen"].clone();
        let mark = words(&app, &session, "autosave").await.json()["mark"].clone();
        letters.state().autosaves.insert(key, kept("Mine, a minute later"));
        let now = words(&app, &session, "12").await.json()["mark"].clone();
        letters.asked();
        let send = async |version: &str, body: Value| {
            let answer = app
                .post(format!("{COMPARE}/{version}/restore"))
                .json(body)
                .with_cookies_from(&session)
                .await;
            assert_eq!(status(&answer), 302);
            assert!(
                !letters.asked().iter().any(|asked| asked.starts_with("update")),
                "{version}"
            );
            notice(&answer)
        };
        for (version, body, why) in [
            (
                "autosave",
                json!({ "seen": screen, "mark": mark }),
                "What you typed was kept again",
            ),
            (
                "12",
                json!({ "seen": "another", "mark": now }),
                "was changed after this screen was opened",
            ),
            (
                "99",
                json!({ "seen": screen, "mark": now }),
                "That version isn't there any more.",
            ),
            ("12", json!({ "mark": now }), "That form can't be read."),
            ("12", json!({ "seen": screen }), "That form can't be read."),
            ("12", json!({ "seen": screen, "mark": [1] }), "That form can't be read."),
        ] {
            let said = send(version, body).await;
            assert!(said.contains(why), "{version}: {said}");
        }
        // The current one is no version to restore.
        let said = send("current", json!({ "seen": screen, "mark": now })).await;
        assert!(said.contains("That version isn't there any more."), "{said}");
        // The title has to be filled in, as at any save.
        let refused = restored(&app, &session, "11").await;
        refused.assert_redirect_to(format!("{COMPARE}?revision=11"));
        assert!(
            notice(&refused).contains("Nothing was restored. "),
            "{}",
            notice(&refused)
        );
        assert!(!letters.asked().iter().any(|asked| asked.starts_with("update")));

        for (does, why) in [
            (Does::Stale, "was changed after this screen was opened"),
            (Does::Refuses, "Nothing was restored. Not that title."),
        ] {
            letters.state().does = does;
            let refused = restored(&app, &session, "12").await;
            assert!(notice(&refused).contains(why), "{}", notice(&refused));
        }
        letters.state().does = Does::Answers;

        // Where one of the texts isn't theirs to change, nothing is put back.
        for change in [
            |state: &mut State| state.disabled = vec!["note"],
            |state: &mut State| state.without = vec!["note"],
        ] {
            change(&mut letters.state());
            let page = inertia(&app, &session, COMPARE).await;
            assert_eq!(page["props"]["options"]["restores"], false);
            assert_eq!(status(&restored(&app, &session, "12").await), 403);
            *letters.state() = State {
                asked: Vec::new(),
                ..State::default()
            };
        }

        Ok(())
    })
    .await
}

/// Whatever a version holds, somebody whose own text is filtered puts back no more than they could write.
#[laravel::test]
async fn a_restored_text_is_filtered_as_a_typed_one_is() -> laravel::Result<()> {
    let letters = letters(|state| {
        state.earlier[0]
            .1
            .insert("text".to_owned(), "<p>Hi</p><script>steal()</script>".to_owned());
    });
    let app = with(&letters).create();
    app.scope(async || {
        role_with("writer", &["access_admin", "see_letters", "change_letters"]).await?;
        account_as("Ben", "writer").await?;
        account("Ada", true).await?;
        for (name, text) in [
            ("Ben", "<p>Hi</p>steal()"),
            ("Ada", "<p>Hi</p><script>steal()</script>"),
        ] {
            let session = enter(&app, name).await;
            restored(&app, &session, "12").await.assert_redirect_to(EDIT);
            assert_eq!(letters.state().letters["7"]["text"], text, "{name}");
            // So is what is kept of a form.
            let script = json!({ "values": { "title": "", "text": "<p>Hi</p><script>steal()</script>", "note": "" } });
            letters.asked();
            post(&app, &session, "/admin/letters/8/autosave", script)
                .await
                .assert_ok();
            assert!(letters.asked()[0].contains(&format!("|text={text}|")), "{name}");
        }

        Ok(())
    })
    .await
}

#[laravel::test]
async fn what_is_typed_is_kept_whatever_is_still_missing() -> laravel::Result<()> {
    let _alone = LOG.lock().await;
    keep_the_log();
    let letters = letters(|_| {});
    let app = with(&letters).create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let send =
            async |values: Value| post(&app, &session, "/admin/letters/7/autosave", json!({ "values": values })).await;
        let keep = async |typed: Value| {
            let mut values = json!({ "title": "", "text": "", "note": "" });
            values
                .as_object_mut()
                .unwrap()
                .extend(typed.as_object().unwrap().clone());
            send(values).await
        };
        // The title is missing, and the state is no word of the letter's.
        let kept = keep(json!({ "title": "", "text": "<p>Come</p>", "note": "x", "state": "new" })).await;
        kept.assert_ok();
        assert!(kept.json()["mark"].is_string(), "{}", kept.json());
        assert_eq!(letters.asked(), ["autosave Some(\"7\") note=x|text=<p>Come</p>|title="]);
        assert_eq!(letters.state().letters["7"], values(&MINE), "the letter is as it was");

        // A text no save would take is refused in the words of a save.
        let refused = keep(json!({ "note": "x".repeat(41) })).await;
        assert_eq!(status(&refused), 422);
        assert!(
            refused.json()["errors"]["note"][0].as_str().unwrap().contains("40"),
            "{}",
            refused.json()
        );
        // A form that doesn't say what stands in one of its texts takes the place of nothing that was kept: left out
        // is not empty.
        for part in [
            json!([1]),
            json!(null),
            json!({}),
            json!({ "title": "x", "text": "" }),
            json!({ "Title": "x", "text": "", "note": "" }),
        ] {
            let refused = send(part.clone()).await;
            assert_eq!(status(&refused), 422, "{part}");
            assert_eq!(
                refused.json()["message"],
                "That form can't be read. Reload the page and try again."
            );
        }
        assert!(letters.asked().is_empty());

        // What the letter's own field doesn't allow this person is not handed on.
        letters.state().disabled = vec!["title"];
        keep(json!({ "title": "Mine" })).await.assert_ok();
        send(json!({ "text": "", "note": "" })).await.assert_ok();
        assert!(letters.asked().iter().all(|asked| !asked.contains("title=")));
        letters.state().disabled = Vec::new();

        for (does, answer) in [
            (Does::Stale, 409),
            (Does::Refuses, 422),
            (Does::Fails, 500),
            (Does::Panics, 500),
        ] {
            letters.state().does = does;
            let answered = keep(json!({ "title": "x" })).await;
            assert_eq!(status(&answered), answer);
            if does == Does::Refuses {
                assert_eq!(answered.json()["message"], "Not that title.");
            }
        }
        letters.state().does = Does::Nonsense;
        assert_eq!(
            status(&keep(json!({ "title": "x" })).await),
            500,
            "a new letter in place of this one"
        );

        // One that keeps nothing has no address for it, and its form isn't told to.
        letters.state().does = Does::Answers;
        letters.state().keeps = false;
        assert_eq!(status(&keep(json!({ "title": "x" })).await), 404);
        assert_eq!(
            inertia(&app, &session, EDIT).await["props"]["history"]["keeps"],
            json!([])
        );

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_new_form_becomes_one_draft_however_often_it_is_sent() -> laravel::Result<()> {
    let letters = letters(|_| {});
    let app = with(&letters).create();
    app.scope(async || {
        account("Ada", true).await?;
        account("Eve", true).await?;
        let (ada, eve) = (enter(&app, "Ada").await, enter(&app, "Eve").await);
        let keep = async |session: &TestResponse, form: Value, title: &str| {
            let body = json!({ "form": form, "values": { "title": title, "text": "", "note": "" } });
            post(&app, session, "/admin/letters/autosave", body).await
        };
        for blank in ["", " \u{a0}"] {
            assert_eq!(status(&keep(&ada, json!(NAME), blank).await), 422);
        }
        for name in [
            json!(null),
            json!(""),
            json!("0".repeat(31)),
            json!("G".repeat(32)),
            json!(7),
        ] {
            assert_eq!(status(&keep(&ada, name.clone(), "Dear").await), 422, "{name}");
        }
        assert!(letters.asked().is_empty());

        let first = keep(&ada, json!(NAME), "Dear").await;
        first.assert_ok();
        let id = first.json()["id"].as_str().unwrap().to_owned();
        assert_eq!(first.json()["mark"], Value::Null, "there is nothing beside a new one");
        assert_eq!(letters.asked(), ["autosave None note=|text=|title=Dear"]);

        // Its answer was lost. What the form says by now is kept beside the draft it became.
        let again = keep(&ada, json!(NAME), "Dear friend").await;
        assert_eq!(again.json()["id"], id);
        assert!(again.json()["mark"].is_string());
        assert_eq!(
            letters.asked(),
            [format!("autosave Some(\"{id}\") note=|text=|title=Dear friend")]
        );

        // Somebody else's form of that name is another one, and so is one whose draft is gone.
        let hers = keep(&eve, json!(NAME), "Dear").await.json()["id"].clone();
        assert_ne!(hers, id);
        letters.state().letters.remove(&id);
        letters.state().asked = vec![String::new(); 9];
        let new = keep(&ada, json!(NAME), "Dear").await.json()["id"].clone();
        assert_ne!(new, id);

        letters.state().does = Does::Nonsense;
        assert_eq!(
            status(&keep(&eve, json!("f".repeat(32)), "Dear").await),
            500,
            "no letter came of it"
        );

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_save_lets_go_of_what_it_was_told_was_kept() -> laravel::Result<()> {
    let _alone = LOG.lock().await;
    keep_the_log();
    let letters = letters(|_| {});
    let app = with(&letters).create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let save = async |mark: Value| {
            let body = json!({ "values": values(&MINE), "autosave": mark });
            app.put(EDIT).json(body).with_cookies_from(&session).await
        };
        save(json!("m7")).await.assert_redirect_to(EDIT);
        assert_eq!(letters.asked().last().unwrap(), "forget 7 m7");
        // A mark that is none is let go of nowhere, and the save is made.
        for mark in [json!(null), json!(""), json!("a b"), json!("é"), json!("m".repeat(101))] {
            let saved = save(mark.clone()).await;
            assert!(notice(&saved).contains("Letter updated."), "{mark}");
            assert!(
                letters.asked().iter().all(|asked| !asked.starts_with("forget")),
                "{mark}"
            );
        }
        // One that is refused ends nothing.
        letters.state().does = Does::Refuses;
        save(json!("m7")).await;
        assert!(letters.asked().iter().all(|asked| !asked.starts_with("forget")));

        Ok(())
    })
    .await
}

/// The doors that make a change, each with what a page of this session sends there.
async fn doors(app: &Application, session: &TestResponse) -> Vec<(&'static str, Value)> {
    let page = inertia(app, session, COMPARE).await;
    let mark = words(app, session, "12").await.json()["mark"].clone();
    let typed = json!({ "title": "Dear", "text": "", "note": "" });

    vec![
        (EDIT, json!({ "values": values(&MINE) })),
        (
            "/admin/letters/7/revisions/12/restore",
            json!({ "seen": page["props"]["options"]["seen"], "mark": mark }),
        ),
        ("/admin/letters/7/autosave", json!({ "values": typed })),
        ("/admin/letters/autosave", json!({ "form": NAME, "values": typed })),
    ]
}

async fn sent(app: &Application, session: &TestResponse, path: &str, body: Value) -> u16 {
    if path == EDIT {
        return status(&app.put(path).json(body).with_cookies_from(session).await);
    }

    status(&post(app, session, path, body).await)
}

/// A request is answered for good at its limit. A change that a letter's form asks for has what is left until then, by
/// whichever door it comes, and none is begun that could be made after its answer.
#[laravel::test]
async fn every_door_says_how_long_a_change_may_take() -> laravel::Result<()> {
    let letters = letters(|_| {});
    let app = with(&letters).create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        for (path, body) in doors(&app, &session).await {
            for (slow, left) in [(0, 8..9), (24, 3..5), (28, 0..0)] {
                {
                    let mut state = letters.state();
                    (state.slow, state.left) = (slow, None);
                }
                let answer = sent(&app, &session, path, body.clone()).await;
                let has = letters.state().left;
                if left.is_empty() {
                    assert_eq!((answer, has), (504, None), "{path}");
                } else {
                    assert!([200, 302, 303].contains(&answer), "{path}: {answer}");
                    assert!(left.contains(&has.expect(path)), "{path}: {has:?} after {slow} s");
                }
                letters.state().slow = 0;
                letters.state().letters.insert("7".to_owned(), values(&MINE));
            }
        }

        Ok(())
    })
    .await
}

/// The limit is the admin's own there, whatever the application gives its pages: a change that knows of thirty seconds
/// is no better for an answer after fifty.
#[laravel::test]
async fn every_door_that_makes_a_change_has_the_admins_own_limit() -> laravel::Result<()> {
    let letters = letters(|_| {});
    let app = with(&letters)
        .with_middleware(|middleware, _| {
            // In front of every route: the admin's are outside the `web` group.
            middleware.append(Timeout::none());
        })
        .create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        for (path, body) in doors(&app, &session).await {
            letters.state().busy = 31;
            let answer = sent(&app, &session, path, body).await;
            letters.state().busy = 0;
            assert_eq!(answer, 503, "{path}");
        }

        Ok(())
    })
    .await
}

/// A record that is saved is told as saved, also where nothing comes of letting go of what was kept until then.
#[laravel::test]
async fn a_save_is_answered_whatever_becomes_of_what_was_kept() -> laravel::Result<()> {
    let _alone = LOG.lock().await;
    keep_the_log();
    let letters = letters(|_| {});
    let app = with(&letters).create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        for forgets in [Does::Fails, Does::Panics, Does::Hangs] {
            letters.state().forgets = forgets;
            warned("");
            let began = Instant::now();
            let body = json!({ "values": values(&MINE), "autosave": "m1" });
            let saved = app.put(EDIT).json(body).with_cookies_from(&session).await;
            assert!(notice(&saved).contains("Letter updated."), "{}", notice(&saved));
            assert!(began.elapsed() < Duration::from_secs(9), "{:?}", began.elapsed());
            assert_eq!(
                warned("the autosave that was kept until then couldn't be let go of").len(),
                1
            );
        }

        Ok(())
    })
    .await
}

/// A resource that says it keeps forms and forgot the two calls that do.
struct Careless(Letters);

impl Resource for Careless {
    fn slug(&self) -> &str {
        "careless"
    }

    fn label(&self) -> &str {
        "Careless"
    }

    fn capability(&self, _: Action<'_>) -> &str {
        "change_letters"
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

    async fn fields(&self, request: &Request, id: Option<&str>) -> laravel::Result<Vec<Field>> {
        Resource::fields(&self.0, request, id).await
    }

    async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
        Ok(Listing {
            rows: Vec::new(),
            total: 0,
        })
    }

    async fn find(&self, request: &Request, id: &str) -> laravel::Result<Option<Values>> {
        Resource::find(&self.0, request, id).await
    }

    async fn update(
        &self,
        request: &Request,
        id: &str,
        values: &Values,
    ) -> laravel::Result<Option<Result<(), Invalid>>> {
        Resource::update(&self.0, request, id, values).await
    }

    fn history(&self) -> Option<&dyn AnyHistory> {
        Some(self)
    }
}

impl History for Careless {
    fn texts(&self) -> Vec<&str> {
        vec!["title", "text", "note"]
    }

    fn autosaves(&self) -> bool {
        true
    }

    async fn kept(&self, _: &Request, _: &str) -> laravel::Result<KeptBeside> {
        Ok(KeptBeside::default())
    }

    async fn versions(&self, _: &Request, _: &str, _: Option<&str>, _: usize) -> laravel::Result<Versions> {
        Ok(Versions::default())
    }

    async fn version(&self, _: &Request, _: &str, _: Which<'_>) -> laravel::Result<Option<Version>> {
        Ok(None)
    }
}

#[laravel::test]
async fn a_history_that_forgot_a_call_keeps_nothing_and_says_so() -> laravel::Result<()> {
    let _alone = LOG.lock().await;
    keep_the_log();
    let letters = letters(|_| {});
    let careless = letters.clone();
    let app = with(&letters)
        .with_services(move |app| {
            app.admin().resource(Careless(careless.clone()));
        })
        .create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let typed = json!({ "title": "x", "text": "", "note": "" });
        for (path, body) in [
            ("/admin/careless/7/autosave", json!({ "values": typed })),
            ("/admin/careless/autosave", json!({ "form": NAME, "values": typed })),
        ] {
            assert_eq!(status(&post(&app, &session, path, body).await), 500, "{path}");
        }
        // It doesn't say either that it reads back what its database made of a formatted text.
        let formatted = json!({ "values": { "title": "x", "text": "<p>x</p>", "note": "" } });
        let refused = post(&app, &session, "/admin/careless/7/autosave", formatted).await;
        assert_eq!(status(&refused), 422);
        let said = refused.json()["errors"]["text"][0].as_str().unwrap().to_owned();
        assert!(
            said.contains("can't be saved as formatted text on this screen yet"),
            "{said}"
        );
        // The save itself is made, and the log says what is missing.
        logged("");
        let saved = app
            .put("/admin/careless/7/edit")
            .json(json!({ "values": values(&MINE), "autosave": "m1" }))
            .with_cookies_from(&session)
            .await;
        assert!(notice(&saved).contains("updated."), "{}", notice(&saved));
        assert_eq!(warned("`History::forget_autosave` is not there").len(), 1);
        // A record without another version has a screen all the same.
        let page = inertia(&app, &session, "/admin/careless/7/revisions").await;
        assert_eq!(page["props"]["options"]["versions"].as_array().unwrap().len(), 1);

        Ok(())
    })
    .await
}

/// The draft is there once the resource has made it. That its form's name can't be noted then is for the log: told as
/// a failure, the page would send the form again and have a second one.
#[laravel::test]
async fn a_draft_that_cannot_be_noted_is_a_draft_all_the_same() -> laravel::Result<()> {
    let _alone = LOG.lock().await;
    keep_the_log();
    let letters = letters(|_| {});
    let notes = |what: &str, key: &str| what == "put" && key.contains("admin-autosave:");
    for app in [
        store_that_refuses(with(&letters), notes),
        store_that_is_silent(with(&letters), notes),
    ] {
        let app = app.create();
        app.scope(async || {
            account("Ada", true).await?;
            let session = enter(&app, "Ada").await;
            let typed = json!({ "form": NAME, "values": { "title": "Dear", "text": "", "note": "" } });
            warned("");
            let began = Instant::now();
            let made = post(&app, &session, "/admin/letters/autosave", typed).await;
            made.assert_ok();
            assert!(began.elapsed() < Duration::from_secs(9), "{:?}", began.elapsed());
            let id = made.json()["id"].as_str().expect("the page goes on with it").to_owned();
            assert_eq!(letters.state().letters[&id]["title"], "Dear");
            assert_eq!(warned("the draft a form became couldn't be noted").len(), 1);

            Ok::<_, laravel::Error>(())
        })
        .await?;
    }

    Ok(())
}

/// Where no form adds a letter, or none is kept, none becomes one.
#[laravel::test]
async fn a_form_there_is_none_of_makes_no_record() -> laravel::Result<()> {
    for change in [
        (|state| state.creatable = false) as fn(&mut State),
        |state| state.uploads = true,
        |state| state.keeps = false,
    ] {
        let letters = letters(change);
        let app = with(&letters).create();
        app.scope(async || {
            account("Ada", true).await?;
            let session = enter(&app, "Ada").await;
            let typed = json!({ "form": NAME, "values": { "title": "x", "text": "", "note": "" } });
            assert_eq!(
                status(&post(&app, &session, "/admin/letters/autosave", typed).await),
                404
            );
            assert_eq!(letters.asked(), Vec::<String>::new());

            Ok::<_, laravel::Error>(())
        })
        .await?;
    }

    Ok(())
}

/// Where a screen asks for a password typed lately, no door of its history stands open beside it: a session that was
/// left open reads nothing, restores nothing and keeps nothing.
#[laravel::test]
async fn a_password_typed_lately_is_asked_at_every_door() -> laravel::Result<()> {
    let letters = letters(|state| state.asks = Asks::Lately);
    let app = with(&letters).create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let typed = json!({ "form": NAME, "values": { "title": "x", "text": "", "note": "" } });
        // Signing in was typing it.
        words(&app, &session, "12").await.assert_ok();
        letters.asked();

        app.travel(16.minutes());
        let screen = app.get(COMPARE).with_cookies_from(&session).await;
        screen.assert_redirect_to("/admin/confirm");
        let restore = app
            .post(format!("{COMPARE}/12/restore"))
            .json(json!({ "seen": "x", "mark": "x" }))
            .with_cookies_from(&session)
            .await;
        restore.assert_redirect_to("/admin/confirm");
        let told = [
            words(&app, &session, "12").await,
            words(&app, &session, "current").await,
            words(&app, &session, "autosave").await,
            post(&app, &session, "/admin/letters/7/autosave", typed.clone()).await,
            post(&app, &session, "/admin/letters/autosave", typed).await,
        ];
        for answer in told {
            assert_eq!(status(&answer), 403);
            let said = answer.json()["message"].as_str().unwrap().to_owned();
            assert!(said.contains("password"), "{said}");
        }
        assert_eq!(letters.asked(), Vec::<String>::new());

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_history_the_admin_cannot_serve_stops_the_start() -> laravel::Result<()> {
    for (change, why) in [
        (
            (|state| state.editable = false) as fn(&mut State),
            "has a history and no edit screen",
        ),
        (
            |state| state.asks = Asks::EachTime,
            "asks for the password with each change",
        ),
        (|state| state.texts = Vec::new(), "names no field"),
        (
            |state| state.texts = vec!["title", "title"],
            "names the field `title` twice",
        ),
        (|state| state.texts = vec!["title", "a b"], "names the field `a b`"),
    ] {
        let failed = with(&letters(change)).create().boot().await.expect_err(why);
        assert!(failed.to_string().contains(why), "{failed}");
    }

    // Which kind a field is, is known once there is a form.
    let _alone = LOG.lock().await;
    keep_the_log();
    let letters = letters(|state| state.texts = vec!["title", "state"]);
    let app = with(&letters).create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let page = app.get(EDIT).with_cookies_from(&session).await;
        assert_eq!(status(&page), 500);

        Ok(())
    })
    .await
}
