//! A change that ran into a limit is answered with what its page says of it, and with no page in that one's place: what was
//! typed stays where it is. Whether nothing was changed, a part was, or nobody knows is said as it is.

mod common;

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use common::*;
use laravel::db::{self, AssertSqlSafe};
use laravel::foundation::ApplicationBuilder;
use laravel::prelude::Request;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use otwdesign_admin::{
    Access, Action, BeginAgain, BulkAction, Column, Field, Group, Invalid, ListQuery, Listing, Notice, Person,
    RegistersAdmin, Resource, SettingsScreen, Unmade, Values, change_within, look_in_turn, made_within,
};

const NOTHING: &str = "This took too long and was given up. Nothing was changed: send it again.";
const IN_THE_WAY: &str = "Another change was in the way of this one. Nothing was changed: send it again.";
const A_PART: &str = "This took too long and was given up after a part of it was done. Look how it stands now before you send \
                      it again.";
const NOT_TOLD: &str =
    "This took too long to be answered. It can't be told whether it was done: look before you send it again.";
const OURS: &str = "Nothing was changed: others were at “Rake”. Send it again.";
const NOT_THEIRS: &str = "Sorry, you are not allowed to do this with all of the items you ticked.";
const NOT_ALL_THEIRS: &str = "Sorry, you are not allowed to do this with all of the items you ticked. A part of it was done \
                              before that: look how it stands now.";
const WHY: &str = "box 12 of the shed is held by process 7";
const LOOK: &str = "Look whether “Rake” is there before you send it again.";

/// Tools, kept in memory: a save, an add and a bulk action do what the name says.
#[derive(Clone, Default)]
struct Tools(Arc<Mutex<Vec<String>>>);

impl Tools {
    fn kept(&self) -> MutexGuard<'_, Vec<String>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

async fn never() -> laravel::Result<()> {
    std::future::pending::<()>().await;

    Ok(())
}

/// The database's own error with this number.
async fn says(number: &str) -> laravel::Result<()> {
    let words = match database().0.as_str() {
        "postgres" => format!("do $$ begin raise exception using errcode = '{number}'; end $$"),
        _ => format!("signal sqlstate 'HY000' set mysql_errno = {number}"),
    };

    db::default_connection()?
        .query(AssertSqlSafe(words))
        .unprepared()
        .await
        .map(drop)
}

async fn does(request: &Request, what: &str) -> laravel::Result<()> {
    let access = Access::of(request).expect("a page of the admin's");
    let kept = async || access.made_within(5, async |_| Ok(())).await?.said(|(), _| ());
    match what {
        "hangs" => access.made_within(1, async |_| never().await).await?.said(|(), _| ()),
        "looks for ever" => {
            let looks = look_in_turn(request, async {
                goes_by(Duration::from_secs(28)).await;

                never().await
            });

            looks.await
        }
        "has no time left" => {
            // The framework looks at the clock once a request waits for something.
            tokio::time::sleep(Duration::from_millis(20)).await;
            goes_by(Duration::from_secs(29)).await;

            kept().await
        }
        "keeps one and hangs" => {
            kept().await?;

            access.made_within(1, async |_| never().await).await?.said(|(), _| ())
        }
        "keeps one elsewhere and hangs" => {
            // By a function that is told nothing of the request, and in a task of the package's own.
            laravel::task::spawn(async { made_within(5, async |_| Ok(())).await?.said(|(), _| ()) }).await??;

            change_within(1, never()).await
        }
        "is given up by the database" => access
            .made_within(5, async |_| says(gives_up()).await)
            .await?
            .said(|(), _| ()),
        "is told by a statement of its own" => says(gives_up()).await,
        "is in the way" => {
            let made = access.made_within(5, async |_| Err::<(), _>(BeginAgain.into())).await;

            made?.said(|(), _| ())
        }
        "keeps one" => kept().await,
        "is not theirs" => laravel::abort!(403),
        "is lent" => laravel::abort!(403, "{WHY}"),
        "is lent out" => Err(LentOut.into()),
        "is lost" => laravel::abort!(404, "{WHY}"),
        "is shut" => laravel::abort!(503, "{WHY}"),
        "says it itself" => Err(Unmade::WaitedInVain.said(OURS)),
        "keeps one and says it itself" => {
            kept().await?;
            let made = access.made_within(5, async |_| Err::<(), _>(BeginAgain.into())).await;

            made.map(drop).map_err(in_our_words)
        }
        "keeps one and says it itself elsewhere" => {
            kept().await?;
            let made =
                laravel::task::spawn(async { change_within(5, async { Err::<(), _>(BeginAgain.into()) }).await });

            made.await?.map_err(in_our_words)
        }
        "says itself that it can't be told" => Err(Unmade::NotKnown.said(LOOK)),
        "gives up by itself" => {
            // What it tried before was undone. What else it did nobody here knows.
            let undone = access.made_within(5, async |_| Err::<(), _>(BeginAgain.into())).await;
            assert!(undone.is_err());

            laravel::abort!(504)
        }
        "stands still" => {
            tokio::time::sleep(Duration::from_millis(20)).await;
            goes_by(Duration::from_secs(30)).await;

            never().await
        }
        "fails" => Err(laravel::Error::msg("the shed is gone")),
        "is made, and what follows fails" => {
            db::transaction(async |_| db::after_commit(|| async { Err(Unmade::InTheWay.said(OURS)) }).await).await
        }
        _ => Ok(()),
    }
}

/// A refusal that a site draws a page of its own for.
#[derive(Debug)]
struct LentOut;

impl std::fmt::Display for LentOut {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(WHY)
    }
}

impl std::error::Error for LentOut {}

fn in_our_words(error: laravel::Error) -> laravel::Error {
    Unmade::of(&error).expect("another was in its way").said(OURS)
}

/// What the database says of a statement that waited for too long.
fn gives_up() -> &'static str {
    match database().0.as_str() {
        "postgres" => "55P03",
        _ => "1205",
    }
}

impl Resource for Tools {
    fn slug(&self) -> &str {
        "tools"
    }

    fn label(&self) -> &str {
        "Tools"
    }

    fn capability(&self, _: Action<'_>) -> &str {
        "access_admin"
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("name", "Name")]
    }

    async fn fields(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
        Ok(vec![Field::text("name", "Name")])
    }

    fn searchable(&self) -> bool {
        true
    }

    fn creatable(&self) -> bool {
        true
    }

    fn editable(&self) -> bool {
        true
    }

    fn bulk_actions(&self) -> Vec<BulkAction> {
        vec![BulkAction::new("lend", "Lend")]
    }

    async fn list(&self, request: &Request, query: &ListQuery) -> laravel::Result<Listing> {
        does(request, query.search.as_deref().unwrap_or_default()).await?;

        Ok(Listing::default())
    }

    async fn find(&self, _: &Request, _: &str) -> laravel::Result<Option<Values>> {
        Ok(Some(Values::from([("name".to_owned(), "Rake".to_owned())])))
    }

    async fn create(&self, request: &Request, values: &Values) -> laravel::Result<Result<String, Invalid>> {
        does(request, &values["name"]).await?;
        self.kept().push(values["name"].clone());

        Ok(Ok("7".to_owned()))
    }

    async fn update(
        &self,
        request: &Request,
        _: &str,
        values: &Values,
    ) -> laravel::Result<Option<Result<(), Invalid>>> {
        does(request, &values["name"]).await?;
        self.kept().push(values["name"].clone());

        Ok(Some(Ok(())))
    }

    async fn bulk(&self, request: &Request, _: &str, ids: &[String]) -> laravel::Result<Notice> {
        for id in ids {
            does(request, &id.replace('-', " ")).await?;
        }

        Ok(Notice::success("Lent."))
    }
}

/// A screen whose check asks a service that never answers.
struct Asks;

impl SettingsScreen for Asks {
    fn slug(&self) -> &str {
        "asks"
    }

    fn label(&self) -> &str {
        "Asks"
    }

    fn capability(&self) -> &str {
        "access_admin"
    }

    async fn groups(&self, _: &Request) -> laravel::Result<Vec<Group>> {
        Ok(vec![Group::new("").field(Field::text("host", "Host"))])
    }

    async fn load(&self) -> laravel::Result<Values> {
        Ok(Values::new())
    }

    async fn check(&self, _: &Values, _: &Person) -> laravel::Result<Result<(), Invalid>> {
        tokio::time::sleep(Duration::from_millis(20)).await;
        goes_by(Duration::from_secs(20)).await;
        never().await?;

        Ok(Ok(()))
    }

    async fn save(&self, _: Values, _: &Person) -> laravel::Result<Result<(), Invalid>> {
        Ok(Ok(()))
    }
}

fn builder(tools: &Tools) -> ApplicationBuilder {
    let tools = tools.clone();

    bare().with_services(move |app| {
        app.admin().resource(tools).order(10);
        app.admin().settings(Asks);
    })
}

fn app(tools: &Tools) -> Application {
    builder(tools).create()
}

/// Who sends a change.
#[derive(Clone, Copy, PartialEq)]
enum By {
    /// The admin's page.
    Page,
    /// A program that asks for JSON, as the admin's own buttons do.
    Program,
    /// Anybody else.
    Else,
}

async fn sends(app: &Application, session: &TestResponse, by: By, path: &str, form: &[(&str, &str)]) -> TestResponse {
    let sent = if path.ends_with("/edit") || path.contains("/settings/") {
        app.put(path)
    } else {
        app.post(path)
    };
    let sent = match by {
        By::Page => sent
            .header("x-inertia", "true")
            .header("x-inertia-version", admin_version(app).await),
        By::Program => sent.header("accept", "application/json"),
        By::Else => sent,
    };

    sent.with_cookies_from(session).form(form.to_vec()).await
}

/// The status, what is said, and whether it says that nothing was changed.
fn said(answer: &TestResponse) -> (u16, String, bool) {
    assert_eq!(answer.headers().get("x-inertia"), None, "no page is drawn of it");
    let said = answer.json();
    let one = |name: &str| said.get(name).unwrap_or_else(|| panic!("no {name}: {said}"));
    assert_eq!(
        said.as_object().map(serde_json::Map::len),
        Some(2),
        "nothing else is told"
    );

    (
        answer.status().as_u16(),
        one("message").as_str().unwrap_or_default().to_owned(),
        one("nothing_changed").as_bool().expect("yes or no"),
    )
}

/// Whether an answer is that of an error like any other.
fn is_told_nothing(answer: &TestResponse) -> bool {
    !answer.text().contains("nothing_changed")
}

const FORM: &str = "/admin/tools/7/edit";
const ADD: &str = "/admin/tools";
const BULK: &str = "/admin/tools/bulk";

#[laravel::test]
async fn a_change_that_took_too_long_is_told_as_it_is() -> laravel::Result<()> {
    let tools = Tools::default();
    let app = app(&tools);
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let mut cases = vec![
            ("hangs", 504, NOTHING, true),
            ("looks for ever", 504, NOTHING, true),
            ("has no time left", 504, NOTHING, true),
            ("keeps one and hangs", 504, A_PART, false),
            ("keeps one elsewhere and hangs", 504, A_PART, false),
            ("is in the way", 500, IN_THE_WAY, true),
            ("says it itself", 409, OURS, true),
            // The words are the package's own, and whether anything is kept is told as it is.
            ("keeps one and says it itself", 409, OURS, false),
            ("keeps one and says it itself elsewhere", 409, OURS, false),
            ("says itself that it can't be told", 504, LOOK, false),
            ("gives up by itself", 504, NOT_TOLD, false),
            ("stands still", 503, NOT_TOLD, false),
        ];
        if on_a_server() {
            cases.push(("is given up by the database", 500, NOTHING, true));
        }
        for (what, status, words, again) in cases {
            for path in [FORM, ADD] {
                for by in [By::Page, By::Program] {
                    let answer = sends(&app, &session, by, path, &[("values[name]", what)]).await;
                    assert_eq!(said(&answer), (status, words.to_owned(), again), "{what}, {path}");
                }
            }
        }
        assert_eq!(*tools.kept(), Vec::<String>::new());

        Ok(())
    })
    .await
}

/// What is no matter of time keeps the page of its error, and so does whoever is no page of the admin's.
#[laravel::test]
async fn every_other_error_has_its_page() -> laravel::Result<()> {
    // With what an error is told as on a site, and not as where one is made.
    let app = builder(&Tools::default()).with_env("APP_DEBUG", "false").create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let mut others = vec!["fails", "is made, and what follows fails"];
        // A statement of the package's own, of which nobody here knows what went before it.
        if on_a_server() {
            others.push("is told by a statement of its own");
        }
        for what in others {
            let answer = sends(&app, &session, By::Page, FORM, &[("values[name]", what)]).await;
            assert_eq!(answer.status().as_u16(), 500, "{what}");
            assert!(is_told_nothing(&answer), "{what}");
            assert_eq!(answer.json()["component"], "Error", "{what}");
        }

        let answer = sends(&app, &session, By::Else, FORM, &[("values[name]", "hangs")]).await;
        assert_eq!(answer.status().as_u16(), 504);
        assert!(is_told_nothing(&answer));
        assert!(answer.text().starts_with("<!DOCTYPE html>"), "{}", answer.text());

        // And a page that is only looked at: there is nothing in its place to go on with.
        let looks = app
            .get("/admin/tools?s=hangs")
            .header("x-inertia", "true")
            .header("x-inertia-version", admin_version(&app).await)
            .with_cookies_from(&session)
            .await;
        assert_eq!(looks.status().as_u16(), 504);
        assert!(is_told_nothing(&looks));
        assert_eq!(looks.json()["component"], "Error");

        Ok(())
    })
    .await
}

/// The page of an error shows what its status is for, and has no more than that in its data either.
#[laravel::test]
async fn the_page_of_an_error_is_told_nothing_that_it_does_not_show() -> laravel::Result<()> {
    let app = builder(&Tools::default())
        .with_env("APP_DEBUG", "false")
        .with_errors(|errors, _| {
            errors.status::<LentOut>(403).render(|_: &LentOut, _, status| {
                Some((status, laravel::view::Html::raw(format!("<p>Ours: {WHY}</p>"))))
            });
        })
        .create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let version = admin_version(&app).await;
        let looks = async |what: &str, headers: &[[&str; 2]]| {
            let asked = app
                .get(format!("/admin/tools?s={}", what.replace(' ', "+")))
                .with_cookies_from(&session);

            headers
                .iter()
                .fold(asked, |asked, [name, value]| asked.header(name, *value))
                .await
        };
        for (what, status, name) in [
            ("is lost", 404, "Not Found"),
            ("is shut", 503, "Service Unavailable"),
            ("is not theirs", 403, "Forbidden"),
            ("is lent", 403, "Forbidden"),
        ] {
            let error = serde_json::json!({ "status": status, "message": name });
            let visit = looks(what, &[["x-inertia", "true"], ["x-inertia-version", &version]]).await;
            assert_eq!(visit.status().as_u16(), status, "{what}");
            let page = visit.json();
            assert_eq!(page["component"], "Error", "{what}");
            assert_eq!(page["props"]["error"], error, "{what}");
            // With the frame around it.
            assert_eq!(page["props"]["admin"]["user"]["name"], "Ada", "{what}");
            let document = looks(what, &[]).await;
            assert_eq!(document.status().as_u16(), status, "{what}");
            assert!(
                document.text().contains(&error.to_string()),
                "{what}: {}",
                document.text()
            );
            assert!(!document.text().contains("box 12"), "{what}");

            // A program is told what the framework tells it everywhere.
            let told = looks(what, &[["accept", "application/json"]]).await;
            assert_eq!(told.status().as_u16(), status, "{what}");
            let says = if what == "is not theirs" { name } else { WHY };
            assert_eq!(told.json(), serde_json::json!({ "message": says }), "{what}");
        }

        // What a site draws itself is left as it drew it.
        let ours = looks("is lent out", &[]).await;
        assert_eq!(
            (ours.status().as_u16(), ours.text()),
            (403, format!("<p>Ours: {WHY}</p>"))
        );

        Ok(())
    })
    .await
}

/// Of several that are done one after another the first may be done by then.
#[laravel::test]
async fn a_bulk_action_that_took_too_long_or_is_refused_says_whether_a_part_is_done() -> laravel::Result<()> {
    let app = app(&Tools::default());
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        for (ticked, status, words, again) in [
            (["hangs", "is-fine"], 504, NOTHING, true),
            (["is-fine", "keeps-one-and-hangs"], 504, A_PART, false),
            (["is-fine", "says-it-itself"], 409, OURS, true),
            (["keeps-one", "says-it-itself"], 409, OURS, false),
            (["is-fine", "is-not-theirs"], 403, NOT_THEIRS, true),
            (["keeps-one", "is-not-theirs"], 403, NOT_ALL_THEIRS, false),
        ] {
            let form = [("action", "lend"), ("ids[]", ticked[0]), ("ids[]", ticked[1])];
            let answer = sends(&app, &session, By::Page, BULK, &form).await;
            assert_eq!(said(&answer), (status, words.to_owned(), again), "{ticked:?}");
        }

        Ok(())
    })
    .await
}

/// Nothing is stored before a screen's check has had its say.
#[laravel::test]
async fn a_check_that_never_answers_changed_nothing() -> laravel::Result<()> {
    let app = app(&Tools::default());
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let page = inertia(&app, &session, "/admin/settings/asks").await;
        let seen = page["props"]["options"]["seen"].as_str().expect("a mark").to_owned();
        let form = [("values[host]", "Wall"), ("seen", seen.as_str())];
        let answer = sends(&app, &session, By::Page, "/admin/settings/asks", &form).await;
        assert_eq!(said(&answer), (504, NOTHING.to_owned(), true));

        Ok(())
    })
    .await
}

/// What one request asked for says nothing of the next one's.
#[laravel::test]
async fn each_request_is_told_of_its_own_changes() -> laravel::Result<()> {
    let app = app(&Tools::default());
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let form = |what| [("values[name]", what)];
        let first = sends(&app, &session, By::Page, FORM, &form("keeps one and hangs")).await;
        let second = sends(&app, &session, By::Page, FORM, &form("hangs")).await;
        assert_eq!([said(&first).1, said(&second).1], [A_PART, NOTHING].map(str::to_owned));

        Ok(())
    })
    .await
}

#[test]
fn a_package_s_own_words_are_known_again() {
    for why in [
        Unmade::InTheWay,
        Unmade::WaitedInVain,
        Unmade::OutOfTime,
        Unmade::NotKnown,
    ] {
        let error = why.said(OURS);
        assert_eq!((Unmade::of(&error), error.to_string()), (Some(why), OURS.to_owned()));
    }
    let status = |why: Unmade| why.said(LOOK).status().as_u16();
    assert_eq!([status(Unmade::InTheWay), status(Unmade::NotKnown)], [409, 504]);
}
