//! A settings screen a package asks for by naming its fields.

mod common;

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use common::*;
use laravel::db;
use laravel::foundation::ApplicationBuilder;
use laravel::prelude::Request;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use laravel::time::ToSpan;
use otwdesign_admin::{
    Asks, Field, Group, Invalid, Person, RegistersAdmin, SettingsScreen, Values, When, role_choices,
};
use serde_json::{Value, json};
use spatie_permission::HasRoles;

struct State {
    kept: Values,
    managers_only: bool,
    asks: Option<Asks>,
    /// Whom to take the Administrator role from once the request was let in, and the role they get.
    demote: Option<i64>,
    to: &'static str,
    /// Whether the drop-down is one that a developer didn't mark as required.
    optional: bool,
    /// Whether a save never comes to its end.
    hangs: bool,
    /// How long the fields take to be said.
    slow: Option<Duration>,
    checked: usize,
    /// What somebody else saves while the values are checked.
    meanwhile: Option<Values>,
    saves: usize,
}

impl Default for State {
    fn default() -> Self {
        Self {
            kept: Values::new(),
            managers_only: false,
            asks: None,
            demote: None,
            // An editor may enter the admin still, and holds nothing of this screen's.
            to: "editor",
            optional: false,
            hangs: false,
            slow: None,
            checked: 0,
            meanwhile: None,
            saves: 0,
        }
    }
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

    fn asks(&self) -> Asks {
        self.state().asks.unwrap_or(Asks::Lately)
    }

    async fn groups(&self, request: &Request) -> laravel::Result<Vec<Group>> {
        let (demote, to) = {
            let state = self.state();
            (state.demote, state.to)
        };
        let slow = self.state().slow;
        if let Some(slow) = slow {
            goes_by(slow).await;
        }
        if let Some(id) = demote {
            Account::find(id).await?.unwrap().sync_roles([to]).await?;
        }
        let by = Field::select("by", "Send by", [("mail", "Email"), ("http", "A web service")]).initial("mail");
        let by = if self.state().optional { by } else { by.required() };

        Ok(vec![
            Group::new("Sending")
                .text("How a letter leaves.")
                .field(by)
                .field_when(Field::text("address", "Address").required(), When::is("by", "http"))
                .field_when(Field::password("token", "Token").optional(), When::is("by", "http")),
            Group::new("Who").field(Field::checklist("roles", "Roles", role_choices(request).await?)),
        ])
    }

    async fn load(&self) -> laravel::Result<Values> {
        Ok(self.state().kept.clone())
    }

    async fn check(&self, values: &Values, by: &Person) -> laravel::Result<Result<(), Invalid>> {
        assert_eq!(by.name(), "Ada", "the screen is told who saves");
        {
            let mut state = self.state();
            state.checked += 1;
            if let Some(other) = state.meanwhile.take() {
                state.kept = other;
            }
        }
        if values["address"] == "https://refused.test" {
            return Ok(Err(Invalid::field("address", "Nobody answers there.")));
        }

        Ok(Ok(()))
    }

    async fn save(&self, values: Values, by: &Person) -> laravel::Result<Result<(), Invalid>> {
        assert_eq!(by.name(), "Ada", "the screen is told who saves");
        // A row of the database's too, for what a refusal leaves of it.
        db::table("accounts")
            .filter(db::col("name").eq("Ada"))
            .update(db::values! { staff: false })
            .await?;
        if self.state().hangs {
            std::future::pending::<()>().await;
        }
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

/// A screen that belongs to no item of its package's stands under "Settings", or under "Appearance" when it says how the site
/// looks, and nobody added either. The item leads to the screen, is there for whoever may open that, and is no page itself.
async fn stands_under(parent: &'static str, label: &str) -> laravel::Result<()> {
    let app = bare()
        .with_services(move |app| {
            app.admin().capability("manage_letters", "Change how letters are sent");
            app.admin().settings(Letters::default()).under(parent).order(20);
        })
        .create();
    app.scope(async || {
        account("Ada", true).await?;
        account("Eve", false).await?.assign_role("editor").await?;
        // By itself it is no page: whoever asks for it is told what any other address that isn't there says.
        for (name, status, shown) in [
            (
                "Ada",
                404,
                vec![
                    json!([label, "settings/letters", null, parent]),
                    json!(["Letters", "settings/letters", "settings/letters", null]),
                ],
            ),
            ("Eve", 403, vec![]),
        ] {
            let session = enter(&app, name).await;
            let page = inertia(&app, &session, "/admin").await;
            let menu = page["props"]["admin"]["menu"].as_array().unwrap();
            let mut there: Vec<Value> = menu
                .iter()
                .filter(|item| item["path"].as_str().unwrap().starts_with("settings"))
                .map(|item| json!([item["label"], item["path"], item["under"], item["icon"]]))
                .collect();
            there.sort_by_key(|item| item[2].is_string());
            assert_eq!(there, shown, "{name}");
            for path in [format!("/admin/{parent}"), "/admin/no-such-page".to_owned()] {
                app.get(&path).with_cookies_from(&session).await.assert_status(status);
            }
        }

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_screen_put_under_settings_has_an_item_to_stand_under() -> laravel::Result<()> {
    stands_under("settings", "Settings").await
}

#[laravel::test]
async fn a_screen_put_under_appearance_has_an_item_to_stand_under() -> laravel::Result<()> {
    stands_under("appearance", "Appearance").await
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

/// A form's own `password` field goes as a JSON string, as the page sends it.
async fn save_with(
    app: &Application,
    session: &TestResponse,
    seen: &str,
    password: &str,
    values: &[(&str, &str)],
) -> TestResponse {
    let mut form = vec![
        ("seen".to_owned(), seen.to_owned()),
        ("password".to_owned(), serde_json::to_string(password).unwrap()),
    ];
    form.extend(
        values
            .iter()
            .map(|(key, value)| (format!("values[{key}]"), (*value).to_owned())),
    );

    app.put(PAGE).form(form).with_cookies_from(session).await
}

/// Each time means each time: however lately it was typed, and whatever the application switched off.
#[laravel::test]
async fn a_screen_can_take_the_password_with_every_save() -> laravel::Result<()> {
    for confirms in ["true", "false"] {
        let screen = Letters::default();
        screen.state().asks = Some(Asks::EachTime);
        let app = with_screen(&screen)
            .with_env("ADMIN_CONFIRM_PASSWORD", confirms)
            .create();
        app.scope(async || {
            account("Ada", true).await?;
            let session = enter(&app, "Ada").await;
            let page = inertia(&app, &session, PAGE).await;
            assert_eq!(options(&page)["password"], true, "the form has a box for it");
            let seen = seen(&page);

            let without = save(&app, &session, &seen, &[("by", "mail")]).await;
            without.assert_redirect_to(PAGE);
            assert!(
                said(&without).contains("Type your password to go on."),
                "{}",
                said(&without)
            );
            let wrong = save_with(&app, &session, &seen, "not hers", &[("by", "mail")]).await;
            wrong.assert_redirect_to(PAGE);
            assert!(said(&wrong).contains("That isn't your password."), "{}", said(&wrong));
            assert!(!said(&wrong).contains("not hers"));
            assert_eq!(screen.state().saves, 0);

            save_with(&app, &session, &seen, PASSWORD, &[("by", "mail")])
                .await
                .assert_redirect_to(PAGE);
            assert_eq!(screen.state().saves, 1);
            // It was typed a moment ago, and that counts for nothing here.
            let page = inertia(&app, &session, PAGE).await;
            let again = save(&app, &session, &self::seen(&page), &[("by", "mail")]).await;
            assert!(
                said(&again).contains("Type your password to go on."),
                "{}",
                said(&again)
            );
            assert_eq!(screen.state().saves, 1);

            Ok::<_, laravel::Error>(())
        })
        .await?;
    }

    Ok(())
}

/// The tries at the password here are the sign-in page's: five a minute.
#[laravel::test]
async fn a_password_typed_with_a_save_is_a_try_at_it() -> laravel::Result<()> {
    let screen = Letters::default();
    screen.state().asks = Some(Asks::EachTime);
    let app = with_screen(&screen).create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let seen = seen(&inertia(&app, &session, PAGE).await);
        for _ in 0..5 {
            save_with(&app, &session, &seen, "a guess", &[("by", "mail")]).await;
        }
        let answer = save_with(&app, &session, &seen, PASSWORD, &[("by", "mail")]).await;
        assert!(said(&answer).contains("Too many login attempts"), "{}", said(&answer));
        assert_eq!(screen.state().saves, 0);

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_screen_that_never_asks_is_open_to_an_old_session() -> laravel::Result<()> {
    let screen = Letters::default();
    screen.state().asks = Some(Asks::Never);
    let app = with_screen(&screen).create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        app.travel(16.minutes());
        let page = inertia(&app, &session, PAGE).await;
        assert_eq!(options(&page).get("password"), None);
        save(&app, &session, &seen(&page), &[("by", "mail")])
            .await
            .assert_redirect_to(PAGE);
        assert_eq!(screen.state().saves, 1);

        Ok(())
    })
    .await
}

/// What a package does under the admin's lock is everybody's wait, so it has an end.
#[laravel::test]
async fn a_save_that_takes_too_long_is_given_up_and_undone() -> laravel::Result<()> {
    let screen = Letters::default();
    screen.state().hangs = true;
    let app = with_screen(&screen).create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let page = inertia(&app, &session, PAGE).await;
        let from = std::time::Instant::now();
        let answer = save(&app, &session, &seen(&page), &[("by", "mail")]).await;
        assert_eq!(answer.status().as_u16(), 504);
        assert!(from.elapsed().as_secs() < 8, "{:?}", from.elapsed());
        assert!(named("Ada").await?.staff, "what it had written is undone");
        // Whoever comes next finds nothing held.
        screen.state().hangs = false;
        save(&app, &session, &seen(&page), &[("by", "mail")])
            .await
            .assert_redirect_to(PAGE);
        assert_eq!(screen.state().saves, 1);

        Ok(())
    })
    .await
}

/// A question that takes a while has a place of its own, in front of the locks.
#[laravel::test]
async fn a_screen_checks_its_values_before_anything_is_held() -> laravel::Result<()> {
    let screen = Letters::default();
    let app = with_screen(&screen).create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let page = inertia(&app, &session, PAGE).await;
        let values = [("by", "http"), ("address", "https://refused.test")];
        let answer = save(&app, &session, &seen(&page), &values).await;
        answer.assert_redirect_to(PAGE);
        assert!(said(&answer).contains("Nobody answers there."), "{}", said(&answer));
        assert_eq!(screen.state().saves, 0);
        assert_eq!(screen.state().checked, 1, "it was handed the values once");
        // What the form itself refuses isn't asked about.
        save(&app, &session, &seen(&page), &[("by", "http"), ("address", "")]).await;
        assert_eq!(screen.state().checked, 1);

        Ok(())
    })
    .await
}

/// Somebody who stops managing users while their save waits, and keeps the screen's capability.
#[laravel::test]
async fn a_screen_for_managers_asks_behind_the_lock_whether_they_still_manage() -> laravel::Result<()> {
    let screen = Letters::default();
    screen.state().managers_only = true;
    let app = with_screen(&screen).create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        account("Eve", true).await?;
        role_with("clerk", &["access_admin", "manage_letters"]).await?;
        let session = enter(&app, "Ada").await;
        let page = inertia(&app, &session, PAGE).await;
        {
            let mut state = screen.state();
            state.demote = Some(ada.id);
            state.to = "clerk";
        }
        let answer = save(&app, &session, &seen(&page), &[("by", "mail")]).await;
        assert_eq!(answer.status().as_u16(), 403);
        assert_eq!(screen.state().saves, 0);

        Ok(())
    })
    .await
}

/// A drop-down that starts on a choice always has one: an empty one never reaches the package.
#[laravel::test]
async fn a_drop_down_that_starts_on_a_choice_is_never_empty() -> laravel::Result<()> {
    let screen = Letters::default();
    screen.state().optional = true;
    let app = with_screen(&screen).create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let page = inertia(&app, &session, PAGE).await;
        assert_eq!(options(&page)["groups"][0]["fields"][0]["field"]["required"], true);
        for values in [&[][..], &[("by", "")]] {
            let answer = save(&app, &session, &seen(&page), values).await;
            assert!(said(&answer).contains("Send by"), "{values:?}: {}", said(&answer));
        }
        assert_eq!(screen.state().saves, 0);

        Ok(())
    })
    .await
}

/// The menu and the door ask one question.
#[laravel::test]
async fn a_screen_for_managers_is_in_no_other_menu() -> laravel::Result<()> {
    let screen = Letters::default();
    screen.state().managers_only = true;
    let app = with_screen(&screen).create();
    app.scope(async || {
        account("Ada", true).await?;
        role_with("clerk", &["access_admin", "manage_letters"]).await?;
        account_as("Cleo", "clerk").await?;
        for (name, sees) in [("Ada", true), ("Cleo", false)] {
            let session = enter(&app, name).await;
            let menu = inertia(&app, &session, "/admin").await["props"]["admin"]["menu"].to_string();
            assert_eq!(menu.contains("settings/letters"), sees, "{name}: {menu}");
        }

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_save_that_came_in_between_the_check_and_the_lock_is_not_written_over() -> laravel::Result<()> {
    let screen = Letters::default();
    let app = with_screen(&screen).create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let page = inertia(&app, &session, PAGE).await;
        let theirs =
            [("by", "http"), ("address", "https://theirs.test")].map(|(key, value)| (key.into(), value.into()));
        screen.state().meanwhile = Some(Values::from(theirs));
        let answer = save(&app, &session, &seen(&page), &[("by", "mail")]).await;
        answer.assert_redirect_to(PAGE);
        let said = answer.session("admin.notice").unwrap().to_string();
        assert!(said.contains("was changed after this form was opened"), "{said}");
        assert_eq!(screen.state().saves, 0);
        assert_eq!(screen.state().kept["address"], "https://theirs.test");

        Ok(())
    })
    .await
}

/// A request is answered for good at its limit. What it did before its change took that time from the change: one
/// that could end after the answer isn't begun, since its answer would say that it failed.
#[laravel::test]
async fn a_save_that_has_used_up_its_requests_time_changes_nothing() -> laravel::Result<()> {
    let screen = Letters::default();
    let app = with_screen(&screen).create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let mark = seen(&inertia(&app, &session, PAGE).await);
        let asked = async |seconds: u64| {
            screen.state().slow = Some(Duration::from_secs(seconds));
            let status = save(&app, &session, &mark, &[("by", "mail")]).await.status().as_u16();

            (status, screen.state().saves)
        };
        assert_eq!(asked(28).await, (504, 0));
        assert_eq!(asked(20).await, (302, 1));

        Ok(())
    })
    .await
}

/// A password is never on the page, so nobody sees there that somebody else has changed it.
#[laravel::test]
async fn a_password_that_somebody_else_has_changed_is_not_written_over() -> laravel::Result<()> {
    let screen = Letters::default();
    let app = with_screen(&screen).create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let with = |token: &'static str| [("by", "http"), ("address", "https://a.test"), ("token", token)];
        let drawn = seen(&inertia(&app, &session, PAGE).await);
        save(&app, &session, &drawn, &with("\"the first\"")).await;
        let drawn = seen(&inertia(&app, &session, PAGE).await);
        save(&app, &session, &drawn, &with("\"one manager's\"")).await;
        assert_eq!(screen.state().kept["token"], "one manager's");
        let answer = save(&app, &session, &drawn, &with("\"another's\"")).await;
        assert_eq!(screen.state().kept["token"], "one manager's", "{}", said(&answer));
        // What the page carries of it is of no use to whoever reads the page: it can't be made from a guess.
        let page = inertia(&app, &session, PAGE).await;
        assert!(!page.to_string().contains("manager's"));
        assert_eq!(options(&page)["values"]["token"], "", "and the box is empty");
        let mark = seen(&page);
        let state = screen.state().kept.clone();
        let guess = otwdesign_admin::fingerprint(&state);
        assert!(!mark.contains(&guess), "{mark}");
        drop(state);
        save(&app, &session, &mark, &with("\"another's\"")).await;
        assert_eq!(screen.state().kept["token"], "another's");

        Ok(())
    })
    .await
}
