//! A step after the password may say that what a session typed a code for has changed since
//! ([`SignInStep::mark_stands`](otwdesign_admin::SignInStep::mark_stands)). Such a session is asked again: before
//! whatever it changes, and at a page within a quarter of an hour.

mod common;
#[path = "common/step.rs"]
mod step;

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, PoisonError};

use common::*;
use laravel::db;
use laravel::prelude::{Params, Request};
use laravel::testing::TestRequest;
use laravel::testing::prelude::*;
use laravel::time::ToSpan;
use otwdesign_admin::capability::LIST_USERS;
use otwdesign_admin::{
    About, Access, Act, Answer, Asks, Card, Field, Group, Invalid, Person, RegistersAdmin, Section, SettingsScreen,
    Values,
};
use serde_json::json;
use step::*;

/// Every statement run since the last look.
#[derive(Clone, Default)]
struct Queries(Arc<Mutex<Vec<String>>>);

impl Queries {
    fn listen() -> Self {
        let queries = Self::default();
        let seen = queries.clone();
        db::listen(move |query| {
            // A look is taken back behind its answer, so in a test, which runs in a transaction, that comes to any count.
            if query.sql.starts_with("ROLLBACK TO") {
                return;
            }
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

// ── The site ────────────────────────────────────────────────────────────────────────────────

/// The section of the step's own: whoever presses "forget" gets another mark, and their session is told which.
struct Marks;

impl Section for Marks {
    fn id(&self) -> &str {
        "marks"
    }

    fn title(&self) -> &str {
        "Marks"
    }

    async fn show(&self, _: &About) -> laravel::Result<Option<Card>> {
        Ok(Some(Card::new()))
    }

    fn asks(&self, _: &str) -> Asks {
        Asks::Never
    }

    async fn act(&self, act: &Act) -> laravel::Result<Answer> {
        let id: i64 = act.about().person().id().parse().expect("a number");
        let (action, name) = (act.action().to_owned(), act.about().person().name().to_owned());
        let does = action.clone();
        let mark = act
            .change(async move {
                if does == "touch" {
                    db::table("accounts")
                        .filter(db::col("id").eq(id))
                        .update(db::values! { name: format!("{name}!") })
                        .await?;

                    return Ok(String::new());
                }

                // On the heap: a test's thread has less room than a server's.
                Box::pin(marked(id, &format!("by-{does}"))).await
            })
            .await?;
        // Somebody else had every browser forgotten right behind it.
        if action == "outrun" {
            marked(id, "somebody-s").await?;
        }
        let done = Answer::done("Done.");

        Ok(match action.as_str() {
            "touch" | "silent" => done,
            "proves" => done.passed(),
            "proves_anew" => done.marked(mark).passed(),
            _ => done.marked(mark),
        })
    }
}

/// A settings screen of a package's.
#[derive(Clone, Default)]
struct Knob(Arc<Mutex<usize>>);

impl SettingsScreen for Knob {
    fn slug(&self) -> &str {
        "knob"
    }

    fn label(&self) -> &str {
        "Knob"
    }

    fn capability(&self) -> &str {
        LIST_USERS
    }

    async fn groups(&self, _: &Request) -> laravel::Result<Vec<Group>> {
        Ok(vec![Group::new("Knob").field(Field::text("turn", "Turn"))])
    }

    async fn load(&self) -> laravel::Result<Values> {
        Ok(Values::new())
    }

    async fn save(&self, _: Values, _: &Person) -> laravel::Result<Result<(), Invalid>> {
        *self.0.lock().unwrap() += 1;

        Ok(Ok(()))
    }
}

/// What a package changes, asked for in each of the ways there are.
async fn renames(Params((how, id)): Params<(String, i64)>, request: Request) -> laravel::Result<&'static str> {
    let Some(access) = Access::of(&request) else {
        laravel::abort!(403)
    };
    let update = async move || {
        db::table("accounts")
            .filter(db::col("id").eq(id))
            .update(db::values! { name: "Renamed" })
            .await
            .map(drop)
    };
    match how.as_str() {
        "held" => access
            .made_held_within::<Account, _>(8, async |_, _| update().await)
            .await?
            .said(|(), _| ())?,
        "turn" => access
            .made_within(8, async |_| {
                access.now::<Account>().await?;

                update().await
            })
            .await?
            .said(|(), _| ())?,
        "manager" => {
            access
                .manage("edit_users", "a name", async move { update().await })
                .await?
        }
        _ => {
            db::transaction(async |_| {
                access.now::<Account>().await?;

                update().await
            })
            .await?
        }
    }

    Ok("Renamed.")
}

/// A site whose step says whether a mark stands, and the ways there are to change something in it.
fn site(step: &Step, knob: &Knob) -> Application {
    let knob = knob.clone();

    with_step(step)
        .with_services(move |app| {
            app.admin().section(Marks);
            app.admin().settings(knob.clone());
            app.admin().routes(|route| {
                route.post("/renames/{how}/{id}", renames);
            });
        })
        .create()
}

/// A browser in which `whom` typed a right code a moment ago, and what it was asked is forgotten.
async fn typed<'a>(app: &'a Application, step: &Step, whom: &Account) -> Browser<'a> {
    let mut browser = Browser::new(app);
    browser.sign_in(whom, false).await.assert_redirect_to(CODE);
    browser.type_code(RIGHT).await.assert_redirect_to("/admin");
    browser.get("/admin").await.assert_ok();
    step.heard();

    browser
}

/// Every kind of change, by its method, its address and its form.
fn changes(ada: &Account, cy: &Account) -> Vec<(&'static str, String, serde_json::Value)> {
    let id = cy.id;
    let theirs = json!({ "values": { "name": "Renamed", "email": cy.email, "role": "editor" } });
    let mut changes = vec![
        (
            "PUT",
            "/admin/profile".to_owned(),
            json!({ "values": { "name": "Renamed", "email": ada.email } }),
        ),
        ("PUT", format!("/admin/users/{id}/edit"), theirs),
        (
            "POST",
            "/admin/users/bulk".to_owned(),
            json!({ "action": "delete", "ids": [id.to_string()] }),
        ),
        (
            "POST",
            "/admin/roles".to_owned(),
            json!({ "values": { "name": "helpers", "can_access_admin": "1" } }),
        ),
        ("POST", "/admin/profile/sections/marks/touch".to_owned(), json!({})),
        ("POST", format!("/admin/users/{id}/sections/marks/touch"), json!({})),
        (
            "PUT",
            "/admin/settings/knob".to_owned(),
            json!({ "values": { "turn": "a" } }),
        ),
    ];
    for how in ["looked", "held", "turn", "manager"] {
        changes.push(("POST", format!("/admin/renames/{how}/{id}"), json!({})));
    }

    changes
}

fn request(app: &Application, (method, path, form): &(&'static str, String, serde_json::Value)) -> TestRequest {
    let request = if *method == "PUT" {
        app.put(path)
    } else {
        app.post(path)
    };

    request.json(form.clone())
}

/// What there is of the site that one of [`changes`] would change.
async fn kept(knob: &Knob) -> laravel::Result<(Vec<(i64, String)>, u64, usize)> {
    let named = db::table("accounts")
        .filter(!db::col("name").like("Mark of %"))
        .select(("id", "name"))
        .order_by(db::col("id").asc())
        .get()
        .await?;

    Ok((named, db::table("roles").count().await?, *knob.0.lock().unwrap()))
}

// ── Before a change ─────────────────────────────────────────────────────────────────────────

/// Every kind of change, by a page and by a script: nothing is kept before the code, and the step is asked only then.
#[laravel::test]
async fn a_session_that_typed_a_code_is_asked_again_before_it_changes_anything() -> laravel::Result<()> {
    let (step, knob) = (Step::default(), Knob::default());
    let app = site(&step, &knob);
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let cy = account_as("Cy", "editor").await?;
        step.state().marks = true;
        step.clone().asks(&ada);
        let mut wrong = Vec::new();
        for change in changes(&ada, &cy) {
            for script in [true, false] {
                let what = format!("{} {}, by a script: {script}", change.0, change.1);
                marked(ada.id, "first").await?;
                let mut browser = typed(&app, &step, &ada).await;
                // The settings' form says what it was shown.
                let mut change = change.clone();
                if change.1.contains("settings") {
                    let page = browser.page(&change.1).await;
                    change.2["seen"] = page["props"]["options"]["seen"].clone();
                }
                let before = kept(&knob).await?;
                step.heard();
                marked(ada.id, "second").await?;
                let sends = || {
                    let request = request(&app, &change);
                    if script {
                        request.header("accept", "application/json")
                    } else {
                        request.header("accept", "text/html")
                    }
                };
                let answer = browser.send(sends()).await;
                let is_told = if script {
                    answer.status().as_u16() == 401
                } else {
                    answer.header("location").is_some_and(|to| to.ends_with(CODE))
                };
                if !is_told {
                    wrong.push(format!("{what}: {}, {}", answer.status(), answer.text()));
                }
                if kept(&knob).await? != before {
                    wrong.push(format!("{what}: it was made"));
                }
                if step.heard() != ["ways at the door"] {
                    wrong.push(format!("{what}: the step was asked something else"));
                }
                if !wrong.is_empty() {
                    continue;
                }
                // From then on every door asks, and with the code it goes on.
                browser.get("/admin").await.assert_redirect_to(CODE);
                browser.type_code(RIGHT).await;
                step.heard();
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");

        Ok(())
    })
    .await
}

/// Whoever pressed Save goes back to the form once the code is typed, whatever was kept of it. The browser says which page
/// that is, and what is no page of the admin's is no place to go.
#[laravel::test]
async fn the_code_leads_back_to_the_form() -> laravel::Result<()> {
    let (step, knob) = (Step::default(), Knob::default());
    let app = site(&step, &knob);
    app.scope(async || {
        let (ada, cy) = (account("Ada", true).await?, account("Cy", true).await?);
        step.state().marks = true;
        step.clone().asks(&ada);
        let form = format!("/admin/users/{}/edit", cy.id);
        for (nth, (from, to)) in [
            (format!("http://localhost{form}"), form.as_str()),
            (format!("http://localhost{form}?a=b"), form.as_str()),
            ("https://elsewhere.test/admin/../x".to_owned(), "/admin"),
            ("http://localhost/own-address".to_owned(), "/admin"),
        ]
        .iter()
        .enumerate()
        {
            for later in [false, true] {
                marked(ada.id, &format!("before-{nth}-{later}")).await?;
                let mut browser = typed(&app, &step, &ada).await;
                marked(ada.id, &format!("after-{nth}-{later}")).await?;
                if later {
                    // The door asks by then, and not the change.
                    app.travel(16.minutes());
                }
                let request = app
                    .post(format!("/admin/renames/held/{}", cy.id))
                    .header("referer", from);
                browser.send(request).await.assert_redirect_to(CODE);
                browser.type_code(RIGHT).await.assert_redirect_to(*to);
            }
        }

        Ok(())
    })
    .await
}

/// While nothing changed, no change costs a statement more than it did for a step that says nothing of its marks, and
/// nobody is asked anything. That is so for somebody who typed no code as well.
#[laravel::test]
async fn a_mark_that_stands_costs_no_statement() -> laravel::Result<()> {
    let (step, knob) = (Step::default(), Knob::default());
    let app = site(&step, &knob);
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let cy = account_as("Cy", "editor").await?;
        marked(ada.id, "first").await?;
        let queries = Queries::listen();
        let mut costs = Vec::new();
        for (marks, asks) in [(false, true), (true, true), (false, false), (true, false)] {
            {
                let mut state = step.state();
                state.marks = marks;
                state.asked = BTreeSet::new();
            }
            let mut browser = Browser::new(&app);
            if asks {
                step.clone().asks(&ada);
                browser = typed(&app, &step, &ada).await;
            } else {
                browser.sign_in(&ada, false).await.assert_redirect_to("/admin");
                browser.get("/admin").await.assert_ok();
            }
            // A statement about where the password came from is run behind a sign-in's answer.
            laravel::task::sleep(300.milliseconds()).await;
            step.heard();
            let mut cost = Vec::new();
            for how in ["looked", "held", "turn", "manager"] {
                let path = format!("/admin/renames/{how}/{}", cy.id);
                queries.take();
                browser.send(app.post(&path)).await.assert_ok();
                cost.push((path, queries.take().len()));
            }
            for path in ["/admin", "/admin/users", "/admin/profile"] {
                queries.take();
                let page = browser.page(path).await;
                cost.push((path.to_owned(), queries.take().len()));
                cost.push((format!("the bytes of {path}"), page.to_string().len()));
            }
            queries.take();
            let form = [("values[name]", "Ada"), ("values[email]", ada.email.as_str())];
            browser.send(app.put("/admin/profile").form(form)).await;
            cost.push(("the save of Profile".to_owned(), queries.take().len()));
            let heard = step.heard();
            // Whoever typed no code is asked about at each change of the admin's own, as ever.
            assert_eq!(heard.is_empty(), asks, "marks: {marks}, asks: {asks}: {heard:?}");
            costs.push(cost);
        }
        assert_eq!(costs[0], costs[1], "whoever typed a code");
        assert_eq!(costs[2], costs[3], "whoever the step asked nothing of");

        Ok(())
    })
    .await
}

/// A step may know by itself that a mark is over, or that it still stands.
#[laravel::test]
async fn a_step_may_know_it_by_itself() -> laravel::Result<()> {
    let (step, knob) = (Step::default(), Knob::default());
    let app = site(&step, &knob);
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let cy = account_as("Cy", "editor").await?;
        step.state().marks = true;
        step.clone().asks(&ada);
        marked(ada.id, "first").await?;
        for how in ["looked", "held", "turn", "manager"] {
            step.state().marked_by_itself.clear();
            let mut browser = typed(&app, &step, &ada).await;
            let path = format!("/admin/renames/{how}/{}", cy.id);
            browser.send(app.post(&path)).await.assert_ok();
            step.state().marked_by_itself.insert(ada.id.to_string());
            browser.send(app.post(&path)).await.assert_redirect_to(CODE);
        }

        Ok(())
    })
    .await
}

/// A person whose last way is gone has nothing to be asked for. The change is made, and from then on the session is one
/// like any other that was asked nothing: it costs no more than that, and is asked once there is something again.
#[laravel::test]
async fn whoever_has_nothing_left_to_be_asked_for_goes_on() -> laravel::Result<()> {
    let (step, knob) = (Step::default(), Knob::default());
    let app = site(&step, &knob);
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let cy = account_as("Cy", "editor").await?;
        {
            let mut state = step.state();
            state.marks = true;
            state.in_a_table = true;
        }
        let way = format!("Way of {}", ada.id);
        let queries = Queries::listen();
        for how in ["looked", "held", "turn", "manager"] {
            let path = format!("/admin/renames/{how}/{}", cy.id);
            account(&way, false).await?;
            marked(ada.id, "first").await?;
            let mut browser = typed(&app, &step, &ada).await;
            db::table("accounts")
                .filter(db::col("name").eq(way.as_str()))
                .delete()
                .await?;
            marked(ada.id, "second").await?;
            browser.send(app.post(&path)).await.assert_ok();
            assert_eq!(step.heard(), ["ways at the door"], "{how}");
            queries.take();
            browser.send(app.post(&path)).await.assert_ok();
            let again = queries.take().len();
            step.heard();
            // As one that never typed a code.
            let mut other = Browser::new(&app);
            other.sign_in(&ada, false).await.assert_redirect_to("/admin");
            other.get("/admin").await.assert_ok();
            laravel::task::sleep(300.milliseconds()).await;
            queries.take();
            other.send(app.post(&path)).await.assert_ok();
            assert_eq!(again, queries.take().len(), "{how}");
            // A new way is asked for, as in every session that was asked nothing.
            account(&way, false).await?;
            browser.send(app.post(&path)).await.assert_redirect_to(CODE);
            db::table("accounts")
                .filter(db::col("name").eq(way.as_str()))
                .delete()
                .await?;
        }

        Ok(())
    })
    .await
}

/// No answer is no "it stands": nothing is changed, and nobody is let in.
#[laravel::test]
async fn a_step_that_can_t_say_makes_no_change() -> laravel::Result<()> {
    let (step, knob) = (Step::default(), Knob::default());
    let app = site(&step, &knob);
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let cy = account_as("Cy", "editor").await?;
        step.state().marks = true;
        step.clone().asks(&ada);
        marked(ada.id, "first").await?;
        for how in ["looked", "held", "manager"] {
            let path = format!("/admin/renames/{how}/{}", cy.id);
            let mut browser = typed(&app, &step, &ada).await;
            // The ways can't be told, once the mark is another.
            marked(ada.id, "second").await?;
            step.state().ways = Mood::Fails;
            assert_eq!(browser.send(app.post(&path)).await.status().as_u16(), 503, "{how}");
            step.state().ways = Mood::Well;
            marked(ada.id, "first").await?;
            browser.send(app.post(&path)).await.assert_ok();
            db::table("accounts")
                .filter(db::col("id").eq(cy.id))
                .update(db::values! { name: "Cy" })
                .await?;
            // The question itself fails: the table is gone.
            step.state().query_fails = true;
            let status = browser.send(app.post(&path)).await.status().as_u16();
            assert_eq!(status, 500, "{how}");
            step.state().query_fails = false;
            assert_eq!(Account::find(cy.id).await?.unwrap().name, "Cy", "{how}");
        }

        Ok(())
    })
    .await
}

/// A step without the method, or that says nothing of its marks, has its sessions go on as ever, whatever its mark is.
#[laravel::test]
async fn a_step_that_says_nothing_of_it_is_as_before() -> laravel::Result<()> {
    let (step, knob) = (Step::default(), Knob::default());
    let app = site(&step, &knob);
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let cy = account_as("Cy", "editor").await?;
        step.clone().asks(&ada);
        let mut browser = typed(&app, &step, &ada).await;
        assert!(
            !browser
                .last()
                .session("admin.passed")
                .is_some_and(|kept| kept.to_string().contains("mark")),
            "nothing more is kept in its session"
        );
        for mark in ["another", "and another"] {
            step.state().mark = mark.to_owned();
            app.travel(16.minutes());
            browser.get("/admin").await.assert_ok();
            browser
                .send(app.post(format!("/admin/renames/held/{}", cy.id)))
                .await
                .assert_ok();
        }
        assert!(step.heard().is_empty());

        Ok(())
    })
    .await
}

// ── At a page ───────────────────────────────────────────────────────────────────────────────

/// A page asks once in a quarter of an hour, by one statement, and only for whoever typed a code.
#[laravel::test]
async fn a_page_asks_within_a_quarter_of_an_hour() -> laravel::Result<()> {
    let (step, knob) = (Step::default(), Knob::default());
    let app = site(&step, &knob);
    app.scope(async || {
        let ada = account("Ada", true).await?;
        step.state().marks = true;
        step.clone().asks(&ada);
        marked(ada.id, "first").await?;
        let mut browser = typed(&app, &step, &ada).await;
        laravel::task::sleep(300.milliseconds()).await;
        let queries = Queries::listen();
        browser.get("/admin/users").await.assert_ok();
        let usual = queries.take().len();
        // Twice, so that the second quarter of an hour is counted from the first question.
        for _ in 0..2 {
            app.travel(14.minutes());
            browser.get("/admin/users").await.assert_ok();
            let seen = queries.take();
            assert_eq!(seen.len(), usual, "{seen:#?}");
            app.travel(2.minutes());
            browser.get("/admin/users").await.assert_ok();
            let asked = queries.take();
            assert_eq!(asked.len(), usual + 1, "{asked:#?}");
            browser.get("/admin/users").await.assert_ok();
            assert_eq!(queries.take().len(), usual);
        }
        assert!(
            step.heard().is_empty(),
            "the ways are asked for only once the mark is another"
        );

        // It was asked a moment ago, so pages open for a while.
        marked(ada.id, "second").await?;
        browser.get("/admin").await.assert_ok();
        app.travel(14.minutes());
        browser.get("/admin").await.assert_ok();
        app.travel(1.minute());
        browser.get("/admin/users").await.assert_redirect_to(CODE);
        // It goes where it was going.
        browser.type_code(RIGHT).await.assert_redirect_to("/admin/users");
        browser.get("/admin/users").await.assert_ok();

        // A script is told so by its status.
        marked(ada.id, "third").await?;
        app.travel(15.minutes());
        let request = app.get("/admin/users").header("accept", "application/json");
        assert_eq!(browser.send(request).await.status().as_u16(), 401);

        Ok(())
    })
    .await
}

/// Nobody is let in on a question that wasn't answered, and nobody is asked for a code for it either.
#[laravel::test]
async fn a_page_opens_for_nobody_while_the_step_can_t_say() -> laravel::Result<()> {
    let (step, knob) = (Step::default(), Knob::default());
    let app = site(&step, &knob);
    app.scope(async || {
        let ada = account("Ada", true).await?;
        step.state().marks = true;
        step.clone().asks(&ada);
        marked(ada.id, "first").await?;
        let mut browser = typed(&app, &step, &ada).await;
        app.travel(16.minutes());
        step.state().query_fails = true;
        for _ in 0..2 {
            assert_eq!(browser.get("/admin").await.status().as_u16(), 503);
        }
        // Signing out is open all the same.
        step.state().query_fails = false;
        browser.get("/admin").await.assert_ok();
        app.travel(16.minutes());
        step.state().query_fails = true;
        browser.post("/admin/logout", &[]).await.assert_guest();

        Ok(())
    })
    .await
}

/// A person whose last way is gone goes on at pages too, and isn't asked about at each of them.
#[laravel::test]
async fn a_page_goes_on_for_whoever_has_nothing_left() -> laravel::Result<()> {
    let (step, knob) = (Step::default(), Knob::default());
    let app = site(&step, &knob);
    app.scope(async || {
        let ada = account("Ada", true).await?;
        step.state().marks = true;
        step.clone().asks(&ada);
        marked(ada.id, "first").await?;
        let mut browser = typed(&app, &step, &ada).await;
        marked(ada.id, "second").await?;
        step.state().asked.clear();
        app.travel(16.minutes());
        browser.get("/admin").await.assert_ok();
        assert_eq!(step.heard(), ["ways at the door"]);
        browser.get("/admin").await.assert_ok();
        assert!(step.heard().is_empty());

        Ok(())
    })
    .await
}

// ── The session that made the change, and whose mark it goes by ─────────────────────────────

/// Whoever has every browser forgotten in the step's own section goes on in the one they pressed it in, and in no other.
#[laravel::test]
async fn the_session_that_changed_the_mark_goes_on() -> laravel::Result<()> {
    let (step, knob) = (Step::default(), Knob::default());
    let app = site(&step, &knob);
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let cy = account_as("Cy", "editor").await?;
        step.state().marks = true;
        step.clone().asks(&ada).asks(&cy);
        let path = format!("/admin/renames/held/{}", cy.id);
        let press = |action: &str| {
            app.post(format!("/admin/profile/sections/marks/{action}"))
                .json(json!({}))
        };
        for action in ["forget", "proves", "proves_anew"] {
            marked(ada.id, "first").await?;
            let (mut own, mut other) = (typed(&app, &step, &ada).await, typed(&app, &step, &ada).await);
            own.send(press(action)).await.assert_ok();
            // One that named no mark for a code that was proved is asked for it once.
            let asked: &[&str] = if action == "proves" { &["mark"] } else { &[] };
            assert_eq!(step.heard(), asked, "{action}");
            own.send(app.post(&path)).await.assert_ok();
            app.travel(16.minutes());
            own.get("/admin").await.assert_ok();
            other.get("/admin").await.assert_redirect_to(CODE);
            step.heard();
        }
        // One that says nothing of it is asked like the others, and so is one that was outrun.
        for action in ["silent", "outrun"] {
            marked(ada.id, "first").await?;
            let mut own = typed(&app, &step, &ada).await;
            own.send(press(action)).await.assert_ok();
            own.send(app.post(&path)).await.assert_redirect_to(CODE);
        }

        // On Edit User it is about somebody else, and says nothing of the session that pressed it.
        marked(ada.id, "first").await?;
        marked(cy.id, "first").await?;
        let (mut own, mut theirs) = (typed(&app, &step, &ada).await, typed(&app, &step, &cy).await);
        let reset = app.post(format!("/admin/users/{}/sections/marks/forget", cy.id));
        own.send(reset.json(json!({}))).await.assert_ok();
        own.send(app.post(&path)).await.assert_ok();
        app.travel(16.minutes());
        own.get("/admin").await.assert_ok();
        theirs.get("/admin").await.assert_redirect_to(CODE);

        Ok(())
    })
    .await
}

/// A mark that a section names makes no pass of a session that never typed a code.
#[laravel::test]
async fn a_mark_is_no_pass() -> laravel::Result<()> {
    let (step, knob) = (Step::default(), Knob::default());
    let app = site(&step, &knob);
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let cy = account_as("Cy", "editor").await?;
        step.state().marks = true;
        let mut old = Browser::new(&app);
        old.sign_in(&ada, false).await.assert_redirect_to("/admin");
        old.send(app.post("/admin/profile/sections/marks/forget").json(json!({})))
            .await
            .assert_ok();
        step.clone().asks(&ada);
        old.send(app.post(format!("/admin/renames/held/{}", cy.id)))
            .await
            .assert_redirect_to(CODE);

        Ok(())
    })
    .await
}

/// A code lets in for the mark there was before it was judged: what changes while it is looked at isn't missed, whether the
/// step gives its mark with the ways or is asked for it.
#[laravel::test]
async fn a_code_counts_for_the_mark_from_before_it() -> laravel::Result<()> {
    let (step, knob) = (Step::default(), Knob::default());
    let app = site(&step, &knob);
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let cy = account_as("Cy", "editor").await?;
        let path = format!("/admin/renames/held/{}", cy.id);
        step.clone().asks(&ada);
        for keeps_its_mark in [false, true] {
            {
                let mut state = step.state();
                state.marks = true;
                state.keeps_its_mark = keeps_its_mark;
            }
            marked(ada.id, "first").await?;
            let mut browser = Browser::new(&app);
            browser.sign_in(&ada, false).await;
            step.heard();
            browser.type_code(RIGHT).await.assert_redirect_to("/admin");
            let asked: &[&str] = if keeps_its_mark {
                &["ways at sign-in", "mark", "check app 246810"]
            } else {
                &["ways at sign-in", "check app 246810"]
            };
            assert_eq!(step.heard(), asked);
            browser.send(app.post(&path)).await.assert_ok();

            let mut browser = Browser::new(&app);
            browser.sign_in(&ada, false).await;
            step.state().marked_at_the_code = Some("second".to_owned());
            browser.type_code(RIGHT).await.assert_redirect_to("/admin");
            browser.send(app.post(&path)).await.assert_redirect_to(CODE);
        }
        // A mark that can't be had is no code that was looked at, and no try.
        for mood in [Mood::Fails, Mood::Hangs] {
            let mut browser = Browser::new(&app);
            browser.sign_in(&ada, false).await;
            step.heard();
            step.state().mark_mood = mood;
            let answer = browser.type_code(RIGHT).await;
            answer.assert_guest();
            assert!(
                said(answer).contains("Signing in can't be finished right now"),
                "{}",
                said(answer)
            );
            assert!(!step.heard().iter().any(|heard| heard.starts_with("check")));
            step.state().mark_mood = Mood::Well;
            browser.type_code(RIGHT).await.assert_redirect_to("/admin");
        }

        Ok(())
    })
    .await
}

/// A session that passed before the step said anything of its marks has none. It is asked once, and no more.
#[laravel::test]
async fn a_pass_without_a_mark_is_asked_once() -> laravel::Result<()> {
    let (step, knob) = (Step::default(), Knob::default());
    let app = site(&step, &knob);
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let cy = account_as("Cy", "editor").await?;
        step.clone().asks(&ada);
        marked(ada.id, "first").await?;
        let path = format!("/admin/renames/held/{}", cy.id);
        let (mut saves, mut reads) = (typed(&app, &step, &ada).await, typed(&app, &step, &ada).await);
        step.state().marks = true;
        saves.send(app.post(&path)).await.assert_redirect_to(CODE);
        saves.type_code(RIGHT).await;
        saves.send(app.post(&path)).await.assert_ok();
        reads.get("/admin").await.assert_ok();
        app.travel(16.minutes());
        reads.get("/admin").await.assert_redirect_to(CODE);
        reads.type_code(RIGHT).await;
        app.travel(16.minutes());
        reads.get("/admin").await.assert_ok();

        Ok(())
    })
    .await
}

/// A new password on one's own Profile keeps the pass, and with it what it stands for.
#[laravel::test]
async fn a_new_password_keeps_the_mark() -> laravel::Result<()> {
    let (step, knob) = (Step::default(), Knob::default());
    let app = site(&step, &knob);
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let cy = account_as("Cy", "editor").await?;
        let path = format!("/admin/renames/held/{}", cy.id);
        step.state().marks = true;
        step.clone().asks(&ada);
        marked(ada.id, "first").await?;
        let mut browser = typed(&app, &step, &ada).await;
        let (old, new) = (json!(PASSWORD).to_string(), json!("another-password-1").to_string());
        let form = [
            ("values[name]", "Ada"),
            ("values[email]", ada.email.as_str()),
            ("values[password]", new.as_str()),
            ("values[current_password]", old.as_str()),
        ];
        browser
            .send(app.put("/admin/profile").form(form))
            .await
            .assert_redirect_to("/admin/profile");
        assert_ne!(
            Account::find(ada.id).await?.unwrap().password.as_str(),
            ada.password.as_str()
        );
        browser.send(app.post(&path)).await.assert_ok();
        marked(ada.id, "second").await?;
        browser.send(app.post(&path)).await.assert_redirect_to(CODE);

        Ok(())
    })
    .await
}

// ── "Remember Me", and the application's own pages ──────────────────────────────────────────

/// The cookie that remembers the pass is made of the mark it was given for, and the session it opens later goes by that too.
#[laravel::test]
async fn a_remembered_pass_goes_by_the_mark_of_its_code() -> laravel::Result<()> {
    let (step, knob) = (Step::default(), Knob::default());
    let app = site(&step, &knob);
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let cy = account_as("Cy", "editor").await?;
        let path = format!("/admin/renames/held/{}", cy.id);
        step.state().marks = true;
        step.clone().asks(&ada);
        marked(ada.id, "first").await?;
        let mut browser = Browser::new(&app);
        browser.sign_in(&ada, true).await;
        browser.type_code(RIGHT).await;
        step.heard();
        browser.get("/admin").await.assert_ok();
        assert!(step.heard().is_empty(), "the mark is known");
        let cookies = |browser: &Browser<'_>| {
            (
                browser.holds("remember_web").expect("the framework's cookie"),
                browser.holds("admin_passed").expect("the admin's beside it"),
            )
        };
        let (remember, passed) = cookies(&browser);
        let back = |path: &str| {
            app.get(path)
                .cookie("remember_web", &remember)
                .cookie("admin_passed", &passed)
        };
        // Its session has ended, and it opens another without a code. That one is asked once the mark is another.
        let opened = back("/admin").await;
        opened.assert_ok();
        assert_eq!(step.heard(), ["mark"]);
        let changes = || app.post(&path).with_cookies_from(&opened);
        changes().await.assert_ok();
        marked(ada.id, "second").await?;
        changes().await.assert_redirect_to(CODE);
        back("/admin").await.assert_redirect_to(CODE);

        // Every browser was forgotten between the code and the first page after it: what the cookie remembers is over.
        marked(ada.id, "first").await?;
        let mut browser = Browser::new(&app);
        browser.sign_in(&ada, true).await;
        browser.type_code(RIGHT).await;
        marked(ada.id, "second").await?;
        browser.get("/admin").await.assert_ok();
        let (remember, passed) = cookies(&browser);
        let answer = app
            .get("/admin")
            .cookie("remember_web", &remember)
            .cookie("admin_passed", &passed)
            .await;
        answer.assert_redirect_to(CODE);

        Ok(())
    })
    .await
}

/// A page of the application's own that could take the step away asks each time, and that costs it no statement.
#[laravel::test]
async fn an_application_s_page_hears_of_it_at_once() -> laravel::Result<()> {
    let (step, knob) = (Step::default(), Knob::default());
    let app = site(&step, &knob);
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let cy = account_as("Cy", "editor").await?;
        step.clone().asks(&ada);
        marked(ada.id, "first").await?;
        let queries = Queries::listen();
        let mut costs = Vec::new();
        let mut browser = Browser::new(&app);
        for marks in [false, true] {
            step.state().marks = marks;
            browser = typed(&app, &step, &ada).await;
            laravel::task::sleep(300.milliseconds()).await;
            queries.take();
            browser.get("/own-address").await.assert_see("Changed.");
            costs.push(queries.take().len());
        }
        assert_eq!(costs[0], costs[1]);
        marked(ada.id, "second").await?;
        browser.get("/own-address").await.assert_see("A code first.");
        browser.get("/own-address").await.assert_see("A code first.");
        browser
            .send(app.post(format!("/admin/renames/held/{}", cy.id)).form([("a", "b")]))
            .await
            .assert_redirect_to(CODE);
        browser.get(CODE).await.assert_ok();
        browser.type_code(RIGHT).await;
        browser.get("/own-address").await.assert_see("Changed.");
        // Right behind a sign-in with Remember Me, before a page of the admin's was opened.
        let mut remembers = Browser::new(&app);
        remembers.sign_in(&ada, true).await;
        remembers.type_code(RIGHT).await;
        remembers.get("/own-address").await.assert_see("Changed.");
        marked(ada.id, "third").await?;
        remembers.get("/own-address").await.assert_see("A code first.");
        // With nothing left to ask for it goes on, and so does whoever may not enter the admin.
        step.state().asked.clear();
        remembers.get("/own-address").await.assert_see("Changed.");

        // No answer is no yes. It is no code that is over either: with an answer the session goes on.
        step.clone().asks(&ada);
        let mut browser = typed(&app, &step, &ada).await;
        step.state().query_fails = true;
        browser.get("/own-address").await.assert_see("A code first.");
        step.state().query_fails = false;
        browser.get("/own-address").await.assert_see("Changed.");
        assert!(step.heard().is_empty());

        Ok(())
    })
    .await
}
