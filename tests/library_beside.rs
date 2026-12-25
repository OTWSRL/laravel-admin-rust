//! The admin's library beside what a package adds to signing in, to Profile and to settings: a
//! sign-in that waits for its code learns nothing of a file, and a place that couldn't hold a
//! file to the library doesn't offer one.

mod common;
#[path = "common/step.rs"]
mod step;

use std::sync::{Arc, Mutex, PoisonError};

use common::*;
use laravel::foundation::ApplicationBuilder;
use laravel::prelude::Request;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use otwdesign_admin::{
    About, Access, Act, Action, Answer, Asks, Attachment, Button, Card, Column, Field, Group, Invalid, Library,
    ListQuery, Listing, Notice, Person, RegistersAdmin, Resource, Row, Section, SettingsScreen, Values,
};
use step::*;

/// What the library was asked, and what the poster's picture is.
#[derive(Clone, Default)]
struct Kept {
    asked: Arc<Mutex<Vec<String>>>,
    picture: Arc<Mutex<String>>,
}

impl Kept {
    fn note(&self, what: String) {
        self.asked.lock().unwrap_or_else(PoisonError::into_inner).push(what);
    }

    fn asked(&self) -> Vec<String> {
        std::mem::take(&mut self.asked.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn picture(&self) -> String {
        self.picture.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

fn hills() -> Attachment {
    Attachment::new("/kept/1", "hills.png", "image/png").picture(640, 480)
}

/// A library of one picture, whose id is 1.
struct Files(Kept);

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
        self.0.note(format!("file {id}"));

        Ok((id == "1").then(hills))
    }

    async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
        self.0.note("list".to_owned());

        Ok(Listing {
            total: 1,
            rows: vec![Row::new("1").cell("name", "hills.png").attachment(hills())],
        })
    }
}

/// One poster with a picture of the library.
struct Posters(Kept);

impl Resource for Posters {
    fn slug(&self) -> &str {
        "posters"
    }

    fn label(&self) -> &str {
        "Posters"
    }

    fn capability(&self, _: Action<'_>) -> &str {
        "see_files"
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("name", "Name")]
    }

    fn editable(&self) -> bool {
        true
    }

    async fn fields(&self, request: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
        let Some(access) = Access::of(request) else {
            return Ok(Vec::new());
        };

        Ok(match Library::of(&access).await? {
            Some(_) => vec![Field::attachment("picture", "Picture").pictures()],
            None => Vec::new(),
        })
    }

    async fn find(&self, _: &Request, _: &str) -> laravel::Result<Option<Values>> {
        Ok(Some(Values::from([("picture".to_owned(), self.0.picture())])))
    }

    async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
        Ok(Listing::default())
    }

    async fn update(&self, _: &Request, _: &str, values: &Values) -> laravel::Result<Option<Result<(), Invalid>>> {
        self.0.picture.lock().unwrap().clone_from(&values["picture"]);

        Ok(Some(Ok(())))
    }
}

fn with_files(builder: ApplicationBuilder, kept: &Kept) -> ApplicationBuilder {
    let kept = kept.clone();

    builder.with_services(move |app| {
        let admin = app.admin();
        admin.capability("see_files", "See files");
        admin.resource(Files(kept.clone()));
        admin.resource(Posters(kept.clone()));
        admin.library("files");
    })
}

/// What an answer says to somebody who compares two of them.
fn told(answer: &TestResponse) -> (u16, Option<String>, String) {
    (
        answer.status().as_u16(),
        answer.header("location").map(ToString::to_string),
        answer.text(),
    )
}

/// Everything that lists a file, shows one or judges one is behind the code, and an id that names
/// a file is answered as one that names none.
#[laravel::test]
async fn a_sign_in_that_waits_for_its_code_learns_nothing_of_the_library() -> laravel::Result<()> {
    let (step, kept) = (Step::default(), Kept::default());
    let app = with_files(with_step(&step), &kept).create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        step.clone().asks(&ada);
        let (mut held, mut elsewhere) = (Browser::new(&app), Browser::new(&app));
        held.sign_in(&ada, false).await.assert_redirect_to(CODE);
        elsewhere
            .get(&format!("/own-sign-in/{}/false", ada.id))
            .await
            .assert_ok();
        for (browser, sent_to) in [(&held, "/admin/login"), (&elsewhere, CODE)] {
            for path in ["/admin/files", "/admin/files/pick", "/admin/files/pick?pictures=1"] {
                browser.cookies(app.get(path)).await.assert_redirect_to(sent_to);
                let script = browser
                    .cookies(app.get(path).header("accept", "application/json"))
                    .await;
                assert_eq!(script.status().as_u16(), 401, "{path}: {}", script.text());
                assert!(!script.text().contains("hills"));
            }
            browser
                .cookies(app.get("/admin/posters/0/edit"))
                .await
                .assert_redirect_to(sent_to);
            let mut answers = Vec::new();
            for id in ["1", "2"] {
                let save = app.put("/admin/posters/0/edit").form([("values[picture]", id)]);
                answers.push(told(&browser.cookies(save).await));
            }
            assert_eq!(answers[0], answers[1]);
            assert_eq!(answers[0].1.as_deref(), Some(sent_to));
        }
        assert_eq!(kept.asked(), Vec::<String>::new());
        assert_eq!(kept.picture(), "");

        // The code opens all of it.
        held.type_code(RIGHT).await;
        held.get("/admin/files/pick?pictures=1").await.assert_ok();
        held.send(app.put("/admin/posters/0/edit").form([("values[picture]", "1")]))
            .await
            .assert_redirect();
        assert_eq!(kept.asked(), ["list", "file 1"]);
        assert_eq!(kept.picture(), "1");

        Ok(())
    })
    .await
}

/// A screen that keeps a logo as if it were a form of records.
struct Look(Kept);

impl SettingsScreen for Look {
    fn slug(&self) -> &str {
        "look"
    }

    fn label(&self) -> &str {
        "Look"
    }

    fn capability(&self) -> &str {
        "see_files"
    }

    fn asks(&self) -> otwdesign_admin::Asks {
        otwdesign_admin::Asks::Never
    }

    async fn groups(&self, _: &Request) -> laravel::Result<Vec<Group>> {
        Ok(vec![
            Group::new("Look").field(Field::attachment("logo", "Logo").pictures()),
        ])
    }

    async fn load(&self) -> laravel::Result<Values> {
        Ok(Values::new())
    }

    async fn save(&self, _: Values, _: &Person) -> laravel::Result<Result<(), Invalid>> {
        self.0.note("saved".to_owned());

        Ok(Ok(()))
    }
}

/// A section that does the same, on the page or only on the card a button answers with.
struct Portrait {
    at_once: bool,
}

impl Portrait {
    fn card() -> Card {
        Card::new().field(Field::attachment("portrait", "Portrait").pictures().shows(hills()))
    }
}

impl Section for Portrait {
    fn id(&self) -> &str {
        "portrait"
    }

    fn title(&self) -> &str {
        "Portrait"
    }

    async fn show(&self, _: &About) -> laravel::Result<Option<Card>> {
        Ok(Some(if self.at_once {
            Self::card()
        } else {
            Card::new().buttons([Button::new("change", "Change")])
        }))
    }

    fn asks(&self, _: &str) -> Asks {
        Asks::Never
    }

    async fn act(&self, _: &Act) -> laravel::Result<Answer> {
        Ok(Answer::show(Self::card()).say(Notice::success("Choose one.")))
    }
}

/// Nothing would ask the library about the value, so the screen doesn't open and saves nothing.
#[laravel::test]
async fn a_settings_screen_with_a_file_of_the_library_does_not_open() -> laravel::Result<()> {
    let kept = Kept::default();
    let screens = kept.clone();
    let app = with_files(bare(), &kept)
        .with_env("APP_DEBUG", "true")
        .with_services(move |app| {
            app.admin().settings(Look(screens.clone()));
        })
        .create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        for request in [
            app.get("/admin/settings/look"),
            app.put("/admin/settings/look").form([("values[logo]", "1")]),
        ] {
            let answer = request.with_cookies_from(&session).await;
            assert_eq!(answer.status().as_u16(), 500);
            let why = "the field `logo`, of a kind a settings screen doesn";
            assert!(answer.text().contains(why), "{}", answer.text());
        }
        assert_eq!(kept.asked(), Vec::<String>::new());

        Ok(())
    })
    .await
}

/// The same on Profile: a line in the section's place, on the page and on an action's answer.
#[laravel::test]
async fn a_section_with_a_file_of_the_library_is_a_section_that_failed() -> laravel::Result<()> {
    keep_the_log();
    const WHY: &str = "the field `portrait`, of a kind a section doesn't draw";
    for at_once in [true, false] {
        let app = with_files(bare(), &Kept::default())
            .with_services(move |app| {
                app.admin().section(Portrait { at_once });
            })
            .create();
        app.scope(async || {
            account("Ada", true).await?;
            let session = enter(&app, "Ada").await;
            logged("");
            let page = inertia(&app, &session, "/admin/profile").await;
            let section = &page["props"]["sections"]["sections"][0];
            assert_eq!(section["title"], "Portrait");
            assert_eq!(section["card"].is_null(), at_once);
            assert!(!page.to_string().contains("hills"));
            assert_eq!(logged(WHY).len(), usize::from(at_once));

            let answer = app
                .post("/admin/profile/sections/portrait/change")
                .form([("values[portrait]", "1")])
                .header("accept", "application/json")
                .with_cookies_from(&session)
                .await;
            answer.assert_ok();
            let answer: serde_json::Value = answer.json();
            assert_eq!(answer["notice"]["message"], "Choose one.");
            assert!(answer["card"].is_null());
            assert_eq!(logged(WHY).len(), 1);

            Ok::<_, laravel::Error>(())
        })
        .await?;
    }

    Ok(())
}
