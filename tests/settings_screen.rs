//! A settings screen a package asks for by naming its fields.

mod common;

use std::sync::{Arc, Mutex, PoisonError};

use common::*;
use laravel::db;
use laravel::foundation::ApplicationBuilder;
use laravel::prelude::Request;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use laravel::time::ToSpan;
use otwdesign_admin::{Field, Group, Invalid, Person, RegistersAdmin, SettingsScreen, Values, When, role_choices};
use serde_json::{Value, json};
use spatie_permission::HasRoles;

#[derive(Default)]
struct State {
    kept: Values,
    managers_only: bool,
    /// Whom to take the Administrator role from once the request was let in.
    demote: Option<i64>,
    saves: usize,
}

/// How letters are sent: kept in memory.
#[derive(Clone, Default)]
struct Letters(Arc<Mutex<State>>);

impl Letters {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl SettingsScreen for Letters {
    fn slug(&self) -> &str {
        "letters"
    }

    fn label(&self) -> &str {
        "Letters"
    }

    fn capability(&self) -> &str {
        "manage_letters"
    }

    fn managers_only(&self) -> bool {
        self.state().managers_only
    }

    async fn groups(&self, request: &Request) -> laravel::Result<Vec<Group>> {
        let demote = self.state().demote;
        if let Some(id) = demote {
            // An editor may enter the admin still, and holds nothing of this screen's.
            Account::find(id).await?.unwrap().sync_roles(["editor"]).await?;
        }

        Ok(vec![
            Group::new("Sending")
                .text("How a letter leaves.")
                .field(
                    Field::select("by", "Send by", [("mail", "Email"), ("http", "A web service")])
                        .required()
                        .initial("mail"),
                )
                .field_when(Field::text("address", "Address").required(), When::is("by", "http"))
                .field_when(Field::password("token", "Token").optional(), When::is("by", "http")),
            Group::new("Who").field(Field::checklist("roles", "Roles", role_choices(request).await?)),
        ])
    }

    async fn load(&self) -> laravel::Result<Values> {
        Ok(self.state().kept.clone())
    }

    async fn save(&self, values: Values, by: &Person) -> laravel::Result<Result<(), Invalid>> {
        assert_eq!(by.name(), "Ada", "the screen is told who saves");
        // A row of the database's too, for what a refusal leaves of it.
        db::table("accounts")
            .filter(db::col("name").eq("Ada"))
            .update(db::values! { staff: false })
            .await?;
        if values["address"].starts_with("http://") {
            return Ok(Err(Invalid::field("address", "The address starts with https://.")));
        }
        let mut state = self.state();
        state.saves += 1;
        state.kept = values;

        Ok(Ok(()))
    }
}

fn with_screen(screen: &Letters) -> ApplicationBuilder {
    let screen = screen.clone();

    bare().with_services(move |app| {
        app.admin().capability("manage_letters", "Change how letters are sent");
        app.admin().settings(screen.clone()).icon("email");
    })
}

const PAGE: &str = "/admin/settings/letters";

async fn save(app: &Application, session: &TestResponse, seen: &str, values: &[(&str, &str)]) -> TestResponse {
    let mut form = vec![("seen".to_owned(), seen.to_owned())];
    form.extend(
        values
            .iter()
            .map(|(key, value)| (format!("values[{key}]"), (*value).to_owned())),
    );

    app.put(PAGE).form(form).with_cookies_from(session).await
}

fn options(page: &Value) -> &Value {
    &page["props"]["options"]
}

fn seen(page: &Value) -> String {
    options(page)["seen"].as_str().unwrap().to_owned()
}

fn said(response: &TestResponse) -> String {
    response.session("errors").map(ToString::to_string).unwrap_or_default()
}

#[laravel::test]
async fn a_settings_screen_is_drawn_saved_and_shown_again() -> laravel::Result<()> {
    let screen = Letters::default();
    let app = with_screen(&screen).create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let page = inertia(&app, &session, PAGE).await;
        assert_eq!(page["component"], "Panel");
        assert_eq!(page["props"]["title"], "Letters");
        assert_eq!(
            options(&page)["values"],
            json!({ "by": "mail", "address": "", "token": "", "roles": "" })
        );
        let fields = &options(&page)["groups"][0]["fields"];
        assert!(fields[0].get("when").is_none());
        assert_eq!(fields[1]["when"], json!({ "is": ["by", "http"] }));
        let roles = options(&page)["groups"][1]["fields"][0]["field"]["options"].clone();
        let editor = roles
            .as_array()
            .unwrap()
            .iter()
            .find(|role| role[1] == "Editor")
            .expect("the editors' role")[0]
            .as_str()
            .unwrap()
            .to_owned();
        let menu = page["props"]["admin"]["menu"].to_string();
        assert!(
            menu.contains("settings/letters") && menu.contains("\"email\""),
            "{menu}"
        );

        let values = [
            ("by", "http"),
            ("address", "https://post.example.test"),
            ("token", "\" a secret \""),
            ("roles", editor.as_str()),
        ];
        save(&app, &session, &seen(&page), &values)
            .await
            .assert_redirect_to(PAGE);
        {
            let state = screen.state();
            assert_eq!(state.kept["address"], "https://post.example.test");
            assert_eq!(state.kept["token"], " a secret ");
            assert_eq!(state.kept["roles"], editor);
        }
        let page = inertia(&app, &session, PAGE).await;
        assert_eq!(options(&page)["values"]["by"], "http");
        assert!(
            !page.to_string().contains("a secret"),
            "a password never goes to the page"
        );

        // Left empty, the package isn't handed one, and a field that doesn't show comes as stored.
        let values = [("by", "mail"), ("address", "typed all the same"), ("token", "")];
        save(&app, &session, &seen(&page), &values)
            .await
            .assert_redirect_to(PAGE);
        let state = screen.state();
        assert_eq!(state.kept["address"], "https://post.example.test");
        assert!(!state.kept.contains_key("token"));

        Ok(())
    })
    .await
}

#[laravel::test]
async fn what_is_wrong_is_said_and_nothing_is_saved() -> laravel::Result<()> {
    let screen = Letters::default();
    let app = with_screen(&screen).create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let page = inertia(&app, &session, PAGE).await;
        let seen = seen(&page);
        for (values, why) in [
            (vec![("by", "pigeon")], "Send by"),
            (vec![("by", "http"), ("address", "")], "Address is required"),
            (vec![("by", "mail"), ("roles", "nobody")], "Roles"),
            (
                vec![("by", "http"), ("address", "http://plain.test")],
                "starts with https://",
            ),
        ] {
            let answer = save(&app, &session, &seen, &values).await;
            answer.assert_redirect_to(PAGE);
            assert!(said(&answer).contains(why), "{values:?}: {}", said(&answer));
        }
        assert_eq!(screen.state().saves, 0);
        assert!(named("Ada").await?.staff, "what a refused save had written is undone");
        // A form drawn before somebody else saved.
        save(&app, &session, &seen, &[("by", "http"), ("address", "https://a.test")]).await;
        let late = save(&app, &session, &seen, &[("by", "mail")]).await;
        late.assert_redirect_to(PAGE);
        assert!(
            late.session("admin.notice")
                .unwrap()
                .to_string()
                .contains("was changed after this form was opened")
        );
        assert_eq!(screen.state().saves, 1);
        assert_eq!(screen.state().kept["by"], "http");

        Ok(())
    })
    .await
}

#[laravel::test]
async fn the_screen_is_for_whoever_holds_its_capability() -> laravel::Result<()> {
    let screen = Letters::default();
    let app = with_screen(&screen).create();
    app.scope(async || {
        account("Ada", true).await?;
        role_with("clerk", &["access_admin", "manage_letters"]).await?;
        account_as("Cleo", "clerk").await?;
        account_as("Ben", "editor").await?;
        let hers = enter(&app, "Cleo").await;
        let page = inertia(&app, &hers, PAGE).await;
        let his = enter(&app, "Ben").await;
        assert_eq!(app.get(PAGE).with_cookies_from(&his).await.status().as_u16(), 403);
        assert_eq!(
            save(&app, &his, &seen(&page), &[("by", "mail")])
                .await
                .status()
                .as_u16(),
            403
        );
        assert!(
            !inertia(&app, &his, "/admin")
                .await
                .to_string()
                .contains("settings/letters")
        );
        assert_eq!(
            app.get("/admin/settings/none")
                .with_cookies_from(&hers)
                .await
                .status()
                .as_u16(),
            404
        );
        app.get(PAGE).await.assert_redirect_to("/admin/login");
        // Settings that decide who may sign in are for managers.
        screen.state().managers_only = true;
        assert_eq!(app.get(PAGE).with_cookies_from(&hers).await.status().as_u16(), 403);
        assert_eq!(
            save(&app, &hers, &seen(&page), &[("by", "mail")])
                .await
                .status()
                .as_u16(),
            403
        );
        let ada = enter(&app, "Ada").await;
        inertia(&app, &ada, PAGE).await;
        assert_eq!(screen.state().saves, 0);

        Ok(())
    })
    .await
}

#[laravel::test]
async fn the_password_is_asked_for_before_the_screen_and_before_a_save() -> laravel::Result<()> {
    let screen = Letters::default();
    let app = with_screen(&screen).create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let page = inertia(&app, &session, PAGE).await;
        app.travel(16.minutes());
        app.get(PAGE)
            .with_cookies_from(&session)
            .await
            .assert_redirect_to("/admin/confirm");
        save(&app, &session, &seen(&page), &[("by", "mail")])
            .await
            .assert_redirect_to("/admin/confirm");
        assert_eq!(screen.state().saves, 0);

        Ok(())
    })
    .await
}

/// The rights go between the request and its save.
#[laravel::test]
async fn a_save_is_held_to_the_rights_of_its_own_moment() -> laravel::Result<()> {
    for managers_only in [false, true] {
        let screen = Letters::default();
        screen.state().managers_only = managers_only;
        let app = with_screen(&screen).create();
        app.scope(async || {
            let ada = account("Ada", true).await?;
            account("Eve", true).await?;
            let session = enter(&app, "Ada").await;
            let page = inertia(&app, &session, PAGE).await;
            screen.state().demote = Some(ada.id);
            let answer = save(&app, &session, &seen(&page), &[("by", "mail")]).await;
            assert_eq!(answer.status().as_u16(), 403);
            assert_eq!(screen.state().saves, 0);

            Ok::<_, laravel::Error>(())
        })
        .await?;
    }

    Ok(())
}

#[laravel::test]
async fn two_screens_of_one_name_are_an_application_that_does_not_start() {
    let app = with_screen(&Letters::default())
        .with_services(|app| {
            app.admin().settings(Letters::default());
        })
        .create();
    let said = app.boot().await.expect_err("it doesn't start").to_string();
    assert!(
        said.contains("two of the admin's settings screens are named `letters`"),
        "{said}"
    );
}
