//! What a step after the password, a section, a settings screen and a box on the Dashboard cost the admin's other
//! pages: no statement, and no byte of page data.

mod common;
#[path = "common/step.rs"]
mod step;

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use common::*;
use laravel::db;
use laravel::prelude::Request;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use laravel::time::ToSpan;
use otwdesign_admin::capability::ACCESS_ADMIN;
use otwdesign_admin::{
    About, Act, Answer, Card, DashboardBox, Field, Group, Invalid, Person, RegistersAdmin, Section, SettingsScreen,
    Values,
};
use serde_json::Value;
use step::*;

/// A section with one line, kept nowhere.
struct Line;

impl Section for Line {
    fn id(&self) -> &str {
        "line"
    }

    fn title(&self) -> &str {
        "Line"
    }

    async fn show(&self, _: &About) -> laravel::Result<Option<Card>> {
        Ok(Some(Card::new().text("A line.")))
    }

    async fn act(&self, _: &Act) -> laravel::Result<Answer> {
        Ok(Answer::done("Done."))
    }
}

/// A settings screen for managers with one field, kept nowhere.
struct Knob;

impl SettingsScreen for Knob {
    fn slug(&self) -> &str {
        "knob"
    }

    fn label(&self) -> &str {
        "Knob"
    }

    fn capability(&self) -> &str {
        "turn_the_knob"
    }

    /// Whether the menu shows it is asked on every page.
    fn managers_only(&self) -> bool {
        true
    }

    async fn groups(&self, _: &Request) -> laravel::Result<Vec<Group>> {
        Ok(vec![Group::new("Knob").field(Field::text("turn", "Turn"))])
    }

    async fn load(&self) -> laravel::Result<Values> {
        Ok(Values::default())
    }

    async fn save(&self, _: Values, _: &Person) -> laravel::Result<Result<(), Invalid>> {
        Ok(Ok(()))
    }
}

/// A box on the Dashboard that counts the accounts.
struct People;

impl DashboardBox for People {
    fn id(&self) -> &str {
        "people"
    }

    fn title(&self) -> &str {
        "People"
    }

    fn capability(&self) -> &str {
        ACCESS_ADMIN
    }

    async fn show(&self, _: &Request) -> laravel::Result<Option<Card>> {
        Ok(Some(Card::new().text(Account::query().count().await?.to_string())))
    }
}

/// Every statement run since the last look, but for what the cache's store clears by itself.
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

    fn seen(&self) -> Vec<String> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

const PAGES: [&str; 6] = [
    "/admin",
    "/admin/packages",
    "/admin/roles",
    "/admin/users",
    "/admin/users/new",
    "/admin/accounts",
];

/// How many bytes of data a page carries, its digits left out. A page names ids, and each application borrows a copy of
/// the database whose server goes on counting from what the tests before it made: an id can be longer or shorter than
/// the same one was a moment ago. What a package adds has letters.
fn length(page: &Value) -> usize {
    page.to_string().bytes().filter(|byte| !byte.is_ascii_digit()).count()
}

/// What each page runs, and how long its data is, for someone who is signed in at the admin's
/// own page and, where a step is there, has passed it.
async fn each_page(app: &Application, step: Option<&Step>) -> laravel::Result<Vec<(Vec<String>, usize)>> {
    let ada = account("Ada", true).await?;
    if let Some(step) = step {
        step.clone().asks(&ada);
    }
    let queries = Queries::listen();
    let mut browser = Browser::new(app);
    browser.sign_in(&ada, false).await;
    if step.is_some() {
        browser.type_code(RIGHT).await.assert_redirect_to("/admin");
        // Later it would be counted with a page.
        beside(&queries, 1).await;
    }
    // The first answer after a sign-in carries what only that one does.
    browser.page("/admin").await;
    if let Some(step) = step {
        step.heard();
    }
    let mut cost = Vec::new();
    for path in PAGES {
        queries.take();
        let page = browser.page(path).await;
        cost.push((queries.take(), length(&page)));
    }
    if let Some(step) = step {
        assert!(step.heard().is_empty(), "a page asked the step");
    }

    Ok(cost)
}

#[laravel::test]
async fn what_packages_add_costs_the_other_pages_no_statement() -> laravel::Result<()> {
    let app = bare().create();
    let without = app.scope(async || each_page(&app, None).await).await?;
    let step = Step::default();
    let app = with_step(&step)
        .with_services(|app| {
            app.admin().section(Line);
            app.admin().capability("turn_the_knob", "Turn the knob");
            app.admin().settings(Knob);
        })
        .create();
    let with = app.scope(async || each_page(&app, Some(&step)).await).await?;

    for ((path, without), with) in PAGES.iter().zip(&without).zip(&with) {
        assert_eq!(without.0, with.0, "{path} runs other statements");
        // The settings screen's item in the menu, and nothing else.
        let more = with.1 - without.1;
        assert!(more < 120, "{path} carries {more} bytes more");
    }

    Ok(())
}

/// What a sign-in ran, once it has run what it runs beside its answer: `looks` at whether the password came by mail, which
/// nobody waits for.
async fn beside(queries: &Queries, looks: usize) -> Vec<String> {
    let is_a_look = |sql: &String| sql.contains("admin_password_links");
    let began = Instant::now();
    while queries.seen().iter().filter(|sql| is_a_look(sql)).count() < looks {
        assert!(
            began.elapsed() < Duration::from_secs(20),
            "it ran {:#?}",
            queries.seen()
        );
        laravel::task::sleep(5.milliseconds()).await;
    }
    // One too many would come a moment later.
    laravel::task::sleep(150.milliseconds()).await;
    let (ran, own): (Vec<String>, Vec<String>) = queries.take().into_iter().partition(is_a_look);
    assert_eq!(ran.len(), looks, "{ran:#?}");

    own
}

/// A sign-in with a step costs what the step itself asks, one read of the account at the code
/// page, and its place in the count of tries. Beside the answer of one that is through runs one
/// statement more.
#[laravel::test]
async fn a_sign_in_with_a_step_runs_a_fixed_number_of_statements() -> laravel::Result<()> {
    let step = Step::default();
    let app = with_step(&step).create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let queries = Queries::listen();

        // Nobody asks Ada for a code: what a sign-in ran before there was a step.
        let mut browser = Browser::new(&app);
        browser.sign_in(&ada, false).await.assert_redirect_to("/admin");
        let without = beside(&queries, 1).await;

        step.clone().asks(&ada);
        let mut browser = Browser::new(&app);
        browser.sign_in(&ada, false).await.assert_redirect_to(CODE);
        // Nobody is through yet.
        let held = beside(&queries, 0).await;
        assert!(
            held.len() <= without.len(),
            "a sign-in that is held ran:\n  {}",
            held.join("\n  ")
        );
        browser.page(CODE).await;
        let page = queries.take();
        browser.type_code(RIGHT).await.assert_redirect_to("/admin");
        let passed = beside(&queries, 1).await;
        // The account and what it holds, before the page is drawn and before a code is judged.
        assert_eq!(page.len(), 2, "the code page ran:\n  {}", page.join("\n  "));
        assert_eq!(passed.len(), 2, "a right code ran:\n  {}", passed.join("\n  "));

        Ok(())
    })
    .await
}

/// A section costs the two pages that show it what the section itself reads, and a settings
/// screen what its own `load` and `groups` read.
#[laravel::test]
async fn a_section_and_a_settings_screen_cost_what_they_read_themselves() -> laravel::Result<()> {
    let app = bare()
        .with_services(|app| {
            app.admin().section(Line);
            app.admin().capability("turn_the_knob", "Turn the knob");
            app.admin().settings(Knob);
        })
        .create();
    app.scope(async || {
        account("Ada", true).await?;
        let ben = account_as("Ben", "editor").await?;
        let session: TestResponse = enter(&app, "Ada").await;
        let queries = Queries::listen();
        // The numbers of `tests/queries.rs`, unchanged. The screen is for managers alone: its door reads the
        // roles and what they hold, as the Users screen's does.
        for (path, budget) in [
            ("/admin/profile".to_owned(), 2),
            (format!("/admin/users/{}/edit", ben.id), 9),
            ("/admin/settings/knob".to_owned(), 4),
        ] {
            queries.take();
            inertia(&app, &session, &path).await;
            let ran = queries.take();
            assert_eq!(ran.len(), budget, "{path} ran:\n  {}", ran.join("\n  "));
        }

        Ok(())
    })
    .await
}

/// A box costs the Dashboard no statement, and as many bytes as say where it stands; and the other pages nothing. What it
/// asks itself is asked behind the page, with the two statements of every request to the admin.
#[laravel::test]
async fn a_box_costs_the_dashboard_its_place_and_no_statement() -> laravel::Result<()> {
    let app = bare().create();
    let without = app.scope(async || each_page(&app, None).await).await?;
    let app = bare()
        .with_services(|app| {
            app.admin().dashboard(People);
        })
        .create();
    let with = app.scope(async || each_page(&app, None).await).await?;
    for ((path, without), with) in PAGES.iter().zip(&without).zip(&with) {
        assert_eq!(without.0, with.0, "{path} runs other statements");
        let more = with.1 - without.1;
        if *path == "/admin" {
            assert!((1..200).contains(&more), "{path} carries {more} bytes more");
        } else {
            assert_eq!(more, 0, "{path}");
        }
    }

    app.scope(async || {
        account("Ben", true).await?;
        let session = enter(&app, "Ben").await;
        inertia(&app, &session, "/admin").await;
        let queries = Queries::listen();
        app.get("/admin/dashboard.boxes")
            .with_cookies_from(&session)
            .await
            .assert_ok();
        let ran = queries.take();
        assert_eq!(ran.len(), 3, "the boxes ran:\n  {}", ran.join("\n  "));

        Ok(())
    })
    .await
}
