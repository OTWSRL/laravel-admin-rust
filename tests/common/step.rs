//! A step after the password for the tests, kept in memory, with an application round it that has
//! a sign-in of its own, and a browser that keeps its cookies.
#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError};

use laravel::auth::Auth;
use laravel::db;
use laravel::foundation::ApplicationBuilder;
use laravel::prelude::{Json, Params};
use laravel::testing::prelude::*;
use laravel::testing::{TestRequest, TestResponse};
use otwdesign_admin::{Checked, Person, RegistersAdmin, Sending, SignInStep, Visit, Way, Ways};
use serde_json::{Value, json};

use crate::common::*;

pub const RIGHT: &str = "246810";
pub const CODE: &str = "/admin/login/code";

/// How the step answers.
#[derive(Clone, Copy, Default, PartialEq)]
pub enum Mood {
    #[default]
    Well,
    Fails,
    /// It never answers.
    Hangs,
}

#[derive(Default)]
pub struct State {
    /// The accounts asked for a code. Everyone else passes.
    pub asked: BTreeSet<String>,
    /// What each question is answered with.
    pub ways: Mood,
    pub send: Mood,
    pub check: Mood,
    pub remember: Mood,
    /// What a code can't be sent for.
    pub unsent: Option<String>,
    pub remember_days: u16,
    /// What the step was asked, in order.
    pub log: Vec<String>,
    /// The browsers it remembers.
    pub browsers: BTreeMap<String, u16>,
    /// Its mark, and how it answers for it.
    pub mark: String,
    pub mark_mood: Mood,
    /// Why it looks at no code.
    pub unread: Option<String>,
    /// What each code it was asked about came with: the browser its owner had passed in.
    pub passed_before: Vec<Option<String>>,
    /// Whether it has a third way, whose codes nobody can guess.
    pub backup: bool,
    /// What it says when nobody can pass now.
    pub closed: Option<String>,
    /// Whether it asks the admin where the person's password came from, and what it was told each
    /// time.
    pub asks_where_from: bool,
    pub came_by_mail: Vec<bool>,
    /// While it is so, a question waits for its answer.
    pub held: bool,
    /// Whether whoever has an account named "Way of " and their id is asked too.
    pub in_a_table: bool,
    /// Whether the table that query reads is gone.
    pub query_fails: bool,
    /// Whether the step knows by itself whom it asks, and gives no query for anybody else.
    pub knows_by_itself: bool,
    /// Whether it says that what a session passed for has changed since. Each person's mark is in a table then, where
    /// [`marked`] puts it.
    pub marks: bool,
    /// Whether it gives no mark with the ways, so that the admin asks for it.
    pub keeps_its_mark: bool,
    /// The mark somebody has once their next code was looked at.
    pub marked_at_the_code: Option<String>,
    /// Whose mark is another by now, as the step knows by itself with no query to find it by.
    pub marked_by_itself: BTreeSet<String>,
    /// The command it says takes away what somebody set up.
    pub reset_command: Option<&'static str>,
}

/// A step kept in memory: an app and a mail.
#[derive(Clone, Default)]
pub struct Step(Arc<Mutex<State>>);

impl Step {
    pub fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn asks(self, account: &Account) -> Self {
        self.state().asked.insert(account.id.to_string());
        self
    }

    /// What it was asked since the last look.
    pub fn heard(&self) -> Vec<String> {
        std::mem::take(&mut self.state().log)
    }

    fn note(&self, what: String) {
        self.state().log.push(what);
    }
}

async fn in_a(mood: Mood) -> laravel::Result<()> {
    match mood {
        Mood::Well => Ok(()),
        Mood::Fails => Err(laravel::Error::msg("the step's own store is gone")),
        Mood::Hangs => std::future::pending().await,
    }
}

/// What somebody may have set up: an account named after them.
fn way_of(user_id: &str) -> db::Builder {
    db::table("accounts").filter(db::col("name").eq(format!("Way of {user_id}")))
}

fn mark_of(user_id: &str) -> db::Builder {
    db::table("accounts").filter(db::col("name").eq(format!("Mark of {user_id}")))
}

/// Gives the person with the id `user_id` this mark, one of its own for each person: an account named after them has it as
/// its address.
pub async fn marked(user_id: i64, mark: &str) -> laravel::Result<String> {
    let (whose, mark) = (user_id.to_string(), format!("{mark}-{user_id}@marks.test"));
    if !mark_of(&whose).exists().await? {
        account(&format!("Mark of {user_id}"), false).await?;
    }
    mark_of(&whose).update(db::values! { email: &mark }).await?;

    Ok(mark)
}

async fn mark_kept_of(user_id: &str) -> laravel::Result<String> {
    let mark: Option<String> = mark_of(user_id).use_write_connection().value("email").await?;

    Ok(mark.unwrap_or_default())
}

impl SignInStep for Step {
    fn name(&self) -> &str {
        "test step"
    }

    async fn ways(&self, person: &Person, visit: &Visit) -> laravel::Result<Ways> {
        self.note(format!(
            "ways {}",
            if visit.at_sign_in() {
                "at sign-in"
            } else {
                "at the door"
            }
        ));
        let mood = self.state().ways;
        in_a(mood).await?;
        while self.state().held {
            laravel::task::sleep(laravel::time::Span::new().milliseconds(1)).await;
        }
        let looks = self.state().in_a_table;
        let in_a_table = looks && way_of(person.id()).exists().await?;
        let gives_its_mark = {
            let state = self.state();
            state.marks && !state.keeps_its_mark && (in_a_table || state.asked.contains(person.id()))
        };
        let mark = if gives_its_mark {
            Some(mark_kept_of(person.id()).await?)
        } else {
            None
        };
        let asks = self.state().asks_where_from;
        if asks {
            let so = person.password_came_by_mail().await?;
            self.state().came_by_mail.push(so);
        }
        let state = self.state();
        let known = visit
            .browser()
            .is_some_and(|browser| state.browsers.contains_key(browser));
        if known || !(in_a_table || state.asked.contains(person.id())) {
            return Ok(Ways::none());
        }

        if let Some(why) = &state.closed {
            return Ok(Ways::closed(why));
        }
        let backup = Way::new("backup", "Backup code", "Type a backup code.").beyond_guessing();
        let ways = Ways::of(
            [
                Way::new("mail", "Email", "Type the code from the mail.")
                    .sends()
                    .numeric(),
                Way::new("app", "Authenticator app", "Type the code your app shows.").numeric(),
            ]
            .into_iter()
            .chain(state.backup.then_some(backup)),
        )
        .remember_for(state.remember_days);

        Ok(match mark {
            Some(mark) => ways.marked(mark),
            None => ways,
        })
    }

    fn may_ask(&self, user_id: &str, _: &Visit) -> Option<db::Builder> {
        let state = self.state();
        if state.query_fails {
            return Some(db::table("no_such_table"));
        }
        if state.asked.contains(user_id) {
            return Some(db::table("accounts").filter(db::col("id").eq(user_id.parse::<i64>().ok()?)));
        }
        if state.knows_by_itself {
            return None;
        }

        Some(way_of(user_id))
    }

    async fn send(&self, _: &Person, way: &str, _: &Visit) -> laravel::Result<Sending> {
        self.note(format!("send {way}"));
        let (mood, unsent) = {
            let state = self.state();
            (state.send, state.unsent.clone())
        };
        in_a(mood).await?;

        Ok(unsent.map_or(Sending::Sent, Sending::Refused))
    }

    async fn check(&self, person: &Person, way: &str, code: &str, visit: &Visit) -> laravel::Result<Checked> {
        self.note(format!("check {way} {code}"));
        let meanwhile = self.state().marked_at_the_code.take();
        if let Some(mark) = meanwhile {
            marked(person.id().parse().expect("a number"), &mark).await?;
        }
        let (mood, refused) = {
            let mut state = self.state();
            state.passed_before.push(visit.passed_before().map(str::to_owned));
            (state.check, state.unread.clone())
        };
        in_a(mood).await?;

        Ok(refused.map_or_else(|| (code == RIGHT).into(), Checked::Refused))
    }

    async fn remember(&self, _: &Person, browser: &str, days: u16) -> laravel::Result<()> {
        self.note("remember".to_owned());
        let mood = self.state().remember;
        in_a(mood).await?;
        self.state().browsers.insert(browser.to_owned(), days);

        Ok(())
    }

    async fn mark(&self, person: &Person) -> laravel::Result<String> {
        self.note("mark".to_owned());
        let (mood, mark, marks) = {
            let state = self.state();
            (state.mark_mood, state.mark.clone(), state.marks)
        };
        in_a(mood).await?;

        if marks {
            mark_kept_of(person.id()).await
        } else {
            Ok(mark)
        }
    }

    fn mark_stands(&self, user_id: &str, mark: &str) -> Option<db::Builder> {
        let state = self.state();
        if !state.marks {
            return None;
        }
        if state.query_fails {
            return Some(db::table("no_such_table"));
        }
        if state.marked_by_itself.contains(user_id) {
            return Some(db::table("accounts").filter(db::col("id").is_null()));
        }

        Some(mark_of(user_id).filter(db::col("email").eq(mark)))
    }

    fn reset_command(&self) -> Option<&str> {
        self.state().reset_command
    }
}

/// The application's own sign-in, which knows nothing of the step.
async fn own_sign_in(
    auth: Auth<Account>,
    Params((id, remember)): Params<(i64, bool)>,
) -> laravel::Result<&'static str> {
    let account = Account::find(id).await?.expect("an account");
    auth.login(&account).remember(remember).await?;

    Ok("Signed in.")
}

/// A package's own page in the admin, which asks for nothing itself: the door is the admin's.
async fn package_page() -> Json<Value> {
    Json(json!({ "secret": "of the admin's" }))
}

/// The application's own page where people change their address, as its README has it done.
async fn own_address(auth: Auth<Account>, request: Request) -> laravel::Result<&'static str> {
    let Some(me) = auth.user().await? else {
        laravel::abort!(403)
    };

    Ok(if otwdesign_admin::has_passed_sign_in_step(&request, &me).await? {
        "Changed."
    } else {
        "A code first."
    })
}

/// The usual host with `step`, a sign-in of its own, and a package's page.
pub fn with_step(step: &Step) -> ApplicationBuilder {
    let step = step.clone();

    bare()
        .with_services(move |app| {
            app.admin().sign_in_step(step.clone());
            app.admin().routes(|route| {
                route.get("/of-a-package", package_page);
            });
        })
        .with_routing(|routing, _| {
            routing.web(|route| {
                route.get("/own-sign-in/{id}/{remember}", own_sign_in);
                route.get("/own-address", own_address);
                route.get("/", async || "The site's own home page.");
            });
        })
}

/// A browser: it keeps the cookies it was sent.
pub struct Browser<'a> {
    app: &'a Application,
    seen: Vec<TestResponse>,
}

impl<'a> Browser<'a> {
    pub const fn new(app: &'a Application) -> Self {
        Self { app, seen: Vec::new() }
    }

    pub fn cookies(&self, mut request: TestRequest) -> TestRequest {
        for response in &self.seen {
            request = request.with_cookies_from(response);
        }

        request
    }

    pub async fn send(&mut self, request: TestRequest) -> &TestResponse {
        let response = self.cookies(request).await;
        self.seen.push(response);

        self.last()
    }

    pub fn last(&self) -> &TestResponse {
        self.seen.last().expect("an answer")
    }

    pub async fn get(&mut self, path: &str) -> &TestResponse {
        self.send(self.app.get(path)).await
    }

    pub async fn post(&mut self, path: &str, form: &[(&str, &str)]) -> &TestResponse {
        self.send(self.app.post(path).form(form.to_vec())).await
    }

    pub async fn sign_in(&mut self, account: &Account, remember: bool) -> &TestResponse {
        let email = account.email.clone();
        let mut form = vec![("email", email.as_str()), ("password", PASSWORD)];
        if remember {
            form.push(("remember", "1"));
        }

        self.post("/admin/login", &form).await
    }

    pub async fn type_code(&mut self, code: &str) -> &TestResponse {
        self.post(CODE, &[("way", "app"), ("code", code)]).await
    }

    /// What the page says, as the Inertia client gets it.
    pub async fn page(&mut self, path: &str) -> Value {
        let version = admin_version(self.app).await;
        let request = self
            .app
            .get(path)
            .header("x-inertia", "true")
            .header("x-inertia-version", &version);
        let response = self.send(request).await;
        response.assert_ok();

        response.json()
    }

    /// The value a cookie was last sent with, as the application reads it.
    pub fn holds(&self, name: &str) -> Option<String> {
        self.seen.iter().rev().find_map(|response| response.cookie(name))
    }
}

/// What a refused form says, wherever it says it.
pub fn said(response: &TestResponse) -> String {
    response.session("errors").map(ToString::to_string).unwrap_or_default()
}
