//! A package's section on Profile and on Edit User: who sees it, who presses its buttons, when
//! the password is asked for, and that a change is held to the person's rights as it is made.

mod common;

use std::sync::{Arc, Mutex, PoisonError};

use common::*;
use laravel::foundation::ApplicationBuilder;
use laravel::model::update;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use laravel::time::ToSpan;
use otwdesign_admin::capability::ADMINISTRATOR;
use otwdesign_admin::{About, Act, Answer, Asks, Button, Card, Field, Invalid, Notice, RegistersAdmin, Section};
use serde_json::{Value, json};
use spatie_permission::HasRoles;

/// What a test has the section do beside its work, and what it saw.
#[derive(Default)]
struct State {
    fails: bool,
    hangs: bool,
    /// Where `show` panics: before it is asked anything, or in the middle of it.
    panics: Option<&'static str>,
    /// Whom to take the Administrator role from before the change begins.
    demote: Option<i64>,
    /// Whose password to change before the change begins.
    reset: Option<i64>,
    /// Whether a change never comes to its end.
    sticks: bool,
    pressed: Vec<String>,
}

/// Whether somebody is on the staff: a mark of the application's own on its accounts.
#[derive(Clone, Default)]
struct Staff(Arc<Mutex<State>>);

impl Staff {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Section for Staff {
    fn id(&self) -> &str {
        "staff"
    }

    fn title(&self) -> &str {
        "Staff"
    }

    async fn show(&self, about: &About) -> laravel::Result<Option<Card>> {
        let (fails, hangs, panics) = {
            let state = self.state();
            (state.fails, state.hangs, state.panics)
        };
        assert_ne!(panics, Some("at once"), "one person's data nobody thought of");
        if panics.is_some() {
            laravel::task::sleep(1.milliseconds()).await;
            panic!("one person's data nobody thought of");
        }
        if fails {
            return Err(laravel::Error::msg("the list of staff is gone"));
        }
        if hangs {
            std::future::pending::<()>().await;
        }
        if about.person().name() == "Nobody" {
            return Ok(None);
        }
        let account = named(about.person().name()).await?;

        Ok(Some(
            Card::new()
                .text(if about.own() {
                    "Whether you are on the staff."
                } else {
                    "Whether they are on the staff."
                })
                .row(
                    "Staff",
                    if account.staff { "Yes" } else { "No" },
                    Some(Button::new("join", "Join").primary().with("list", "kitchen")),
                )
                .field(Field::text("reason", "Reason").initial("None given"))
                .field(Field::password("secret", "Secret").initial("never sent"))
                .buttons([Button::new("leave", "Leave").removes().confirm("Leave the staff?")]),
        ))
    }

    fn asks(&self, action: &str) -> Asks {
        match action {
            "peek" => Asks::Never,
            "leave" => Asks::EachTime,
            _ => Asks::Lately,
        }
    }

    async fn act(&self, act: &Act) -> laravel::Result<Answer> {
        let (demote, reset) = {
            let mut state = self.state();
            state.pressed.push(format!(
                "{} {} {}{}",
                act.action(),
                act.value("list"),
                act.value("reason"),
                act.value("secret")
            ));
            (state.demote, state.reset)
        };
        let joins = match act.action() {
            "join" => true,
            "leave" => false,
            "peek" => return Ok(Answer::show(Card::new().codes(["shown-once"])).say(Notice::success("Look."))),
            "break" => return Err(laravel::Error::msg("the kitchen is on fire")),
            _ => return Ok(Answer::refused(Invalid::form("There is no such button."))),
        };
        if act.value("reason") == "refuse" {
            return Ok(Answer::refused(Invalid::field("reason", "That is no reason.")));
        }
        if let Some(id) = demote {
            Account::find(id).await?.unwrap().remove_role(ADMINISTRATOR).await?;
        }
        if let Some(id) = reset {
            let mut account = Account::find(id).await?.unwrap();
            update!(account {
                password: "another-password-1"
            })
            .await?;
        }
        let (name, late) = (
            act.about().person().name().to_owned(),
            act.value("reason") == "refuse late",
        );
        let sticks = self.state().sticks;
        act.change(async move {
            let mut account = named(&name).await?;
            update!(account { staff: joins }).await?;
            if sticks {
                std::future::pending::<()>().await;
            }
            if late {
                return Err(Invalid::field("reason", "Not today.").into());
            }

            Ok(())
        })
        .await?;

        Ok(Answer::done(if joins { "Joined." } else { "Left." }))
    }
}

fn with_section(section: &Staff) -> ApplicationBuilder {
    let section = section.clone();

    bare().with_services(move |app| {
        app.admin().section(section.clone());
    })
}

/// Presses a button as the page does.
async fn press(app: &Application, session: &TestResponse, url: &str, body: Value) -> TestResponse {
    app.post(url).json(body).with_cookies_from(session).await
}

const OWN: &str = "/admin/profile/sections/staff";

#[laravel::test]
async fn a_section_is_on_one_s_profile_and_on_edit_user() -> laravel::Result<()> {
    let app = with_section(&Staff::default()).create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let ben = account_as("Ben", "editor").await?;
        let session = enter(&app, "Ada").await;
        let profile = inertia(&app, &session, "/admin/profile").await;
        let sections = &profile["props"]["sections"];
        assert_eq!(sections["at"], "/admin/profile/sections");
        assert!(sections["src"].as_str().unwrap().contains("/panels.js"));
        let parts = &sections["sections"][0]["card"]["parts"];
        assert_eq!(parts[0]["text"], "Whether you are on the staff.");
        assert_eq!(parts[1]["button"]["action"], "join");
        assert_eq!(parts[1]["button"]["with"]["list"], "kitchen");
        assert_eq!(parts[2]["value"], "None given");
        assert_eq!(parts[3]["value"], "", "a password is never sent");
        assert!(!profile.to_string().contains("never sent"));

        let edit = |id: i64| format!("/admin/users/{id}/edit");
        let theirs = inertia(&app, &session, &edit(ben.id)).await;
        let sections = &theirs["props"]["sections"];
        assert_eq!(sections["at"], format!("/admin/users/{}/sections", ben.id));
        assert_eq!(
            sections["sections"][0]["card"]["parts"][0]["text"],
            "Whether they are on the staff."
        );
        // One's own are on one's Profile, and the add screen is about nobody.
        assert!(inertia(&app, &session, &edit(ada.id)).await["props"]["sections"].is_null());
        assert!(inertia(&app, &session, "/admin/users/new").await["props"]["sections"].is_null());

        // Somebody who edits users and manages none sees what the Users screen shows them.
        role_with("clerk", &["access_admin", "list_users", "edit_users"]).await?;
        account_as("Cleo", "clerk").await?;
        let hers = enter(&app, "Cleo").await;
        let refused = app.get(edit(ben.id)).with_cookies_from(&hers).await;
        assert!(!refused.text().contains("on the staff"));

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_section_with_nothing_to_show_is_left_out() -> laravel::Result<()> {
    let app = with_section(&Staff::default()).create();
    app.scope(async || {
        account("Nobody", true).await?;
        let session = enter(&app, "Nobody").await;
        assert!(inertia(&app, &session, "/admin/profile").await["props"]["sections"].is_null());

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_button_does_its_work_and_the_section_is_drawn_as_it_is_now() -> laravel::Result<()> {
    let section = Staff::default();
    let app = with_section(&section).create();
    app.scope(async || {
        let ben = account_as("Ben", "editor").await?;
        account("Ada", true).await?;
        // Their own: an editor, who manages nobody.
        let his = enter(&app, "Ben").await;
        // A password field's value comes with its own spaces.
        let body = json!({
            "values": { "list": "kitchen", "reason": "Hungry" },
            "secrets": { "secret": "\" s \"" },
        });
        let answer = press(&app, &his, &format!("{OWN}/join"), body.clone()).await;
        answer.assert_ok();
        let told = answer.json();
        assert_eq!(told["notice"]["message"], "Joined.");
        assert_eq!(told["card"]["parts"][1]["text"], "Yes", "as it is now");
        assert!(named("Ben").await?.staff);
        assert_eq!(section.state().pressed, ["join kitchen Hungry s "]);
        // Somebody else's is not for an editor to press, whatever address he writes.
        for id in [named("Ada").await?.id, ben.id] {
            let url = format!("/admin/users/{id}/sections/staff/join");
            assert_eq!(press(&app, &his, &url, body.clone()).await.status().as_u16(), 403);
        }

        // A manager presses it for him.
        let hers = enter(&app, "Ada").await;
        let theirs = |action: &str| format!("/admin/users/{}/sections/staff/{action}", ben.id);
        let leave = json!({ "values": {}, "password": serde_json::to_string(PASSWORD)? });
        let answer = press(&app, &hers, &theirs("leave"), leave).await;
        answer.assert_ok();
        assert_eq!(
            answer.json()["card"]["parts"][0]["text"],
            "Whether they are on the staff."
        );
        assert!(!named("Ben").await?.staff);
        // One's own is on one's Profile, and nobody has these.
        for id in ["1000", "x", &named("Ada").await?.id.to_string()] {
            let url = format!("/admin/users/{id}/sections/staff/join");
            assert_eq!(
                press(&app, &hers, &url, body.clone()).await.status().as_u16(),
                404,
                "{id}"
            );
        }
        for url in [
            "/admin/profile/sections/none/join",
            "/admin/profile/sections/staff/No%20Key",
        ] {
            assert_eq!(
                press(&app, &hers, url, body.clone()).await.status().as_u16(),
                404,
                "{url}"
            );
        }

        // What is shown once is in the one answer.
        let answer = press(&app, &his, &format!("{OWN}/peek"), json!({})).await;
        assert_eq!(answer.json()["card"]["parts"][0]["codes"][0], "shown-once");
        assert_eq!(answer.header("cache-control"), Some("no-store, private"));
        let profile = inertia(&app, &his, "/admin/profile").await;
        assert!(!profile.to_string().contains("shown-once"));

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_refusal_names_its_field_and_undoes_what_was_written() -> laravel::Result<()> {
    let app = with_section(&Staff::default()).create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let join = format!("{OWN}/join");
        named("Ada").await?;
        let mut ada = named("Ada").await?;
        update!(ada { staff: false }).await?;
        for (reason, why) in [("refuse", "That is no reason."), ("refuse late", "Not today.")] {
            let answer = press(&app, &session, &join, json!({ "values": { "reason": reason } })).await;
            assert_eq!(answer.status().as_u16(), 422);
            assert_eq!(answer.json(), json!({ "errors": { "reason": why } }));
            assert!(!named("Ada").await?.staff, "{reason}");
        }
        // What a page can't have sent is refused before the section hears of it.
        let long = "x".repeat(1001);
        let many: serde_json::Map<String, Value> = (0..21).map(|n| (format!("k{n}"), json!("v"))).collect();
        for values in [
            json!({ "reason": long }),
            json!({ "reason": "a\u{0}b" }),
            json!({ "No Key": "a" }),
            Value::Object(many),
        ] {
            let answer = press(&app, &session, &join, json!({ "values": values })).await;
            assert_eq!(answer.status().as_u16(), 422, "{values}");
        }
        // A section that breaks is an error of the application's, which says nothing of why.
        let answer = press(&app, &session, &format!("{OWN}/break"), json!({})).await;
        assert_eq!(answer.status().as_u16(), 500);

        Ok(())
    })
    .await
}

/// What a package waits for inside a change, everybody waits for: on Edit User whoever changes a user
/// or a role, on every copy.
#[laravel::test]
async fn a_change_that_never_ends_is_given_up_and_undone() -> laravel::Result<()> {
    let section = Staff::default();
    let app = with_section(&section).create();
    app.scope(async || {
        let ben = account_as("Ben", "editor").await?;
        account("Ada", true).await?;
        for name in ["Ada", "Ben"] {
            let mut account = named(name).await?;
            update!(account { staff: true }).await?;
        }
        let session = enter(&app, "Ada").await;
        let leave = json!({ "values": {}, "password": serde_json::to_string(PASSWORD)? });
        let theirs = format!("/admin/users/{}/sections/staff/leave", ben.id);
        // More than there are places on a copy: each has to be given back.
        for (url, name) in [(&*theirs, "Ben"), (&format!("{OWN}/leave"), "Ada")].repeat(2) {
            section.state().sticks = true;
            let from = std::time::Instant::now();
            let answer = press(&app, &session, url, leave.clone()).await;
            assert_eq!(answer.status().as_u16(), 504, "{url}");
            assert!(from.elapsed().as_secs() < 8, "{url}: {:?}", from.elapsed());
            assert!(named(name).await?.staff, "what it had written is undone");
        }
        section.state().sticks = false;
        for (url, name) in [(&*theirs, "Ben"), (&format!("{OWN}/leave"), "Ada")] {
            press(&app, &session, url, leave.clone()).await.assert_ok();
            assert!(
                !named(name).await?.staff,
                "{url}: whoever comes next finds nothing held"
            );
        }

        Ok(())
    })
    .await
}

/// The password, as each action takes it.
#[laravel::test]
async fn the_password_is_asked_for_when_the_section_says() -> laravel::Result<()> {
    let section = Staff::default();
    let app = with_section(&section).create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let url = |action: &str| format!("{OWN}/{action}");
        let typed = |password: &str| json!({ "password": serde_json::to_string(password).unwrap() });
        // Typed at the sign-in a moment ago: that is enough for one, and not for the other.
        press(&app, &session, &url("join"), json!({})).await.assert_ok();
        let answer = press(&app, &session, &url("leave"), json!({})).await;
        assert_eq!(answer.status().as_u16(), 422);
        assert_eq!(answer.json(), json!({ "password": "Type your password to go on." }));
        let answer = press(&app, &session, &url("leave"), typed("a guess")).await;
        assert_eq!(answer.json(), json!({ "password": "That isn't your password." }));
        assert!(named("Ada").await?.staff, "nothing was done");
        press(&app, &session, &url("leave"), typed(PASSWORD)).await.assert_ok();
        assert!(!named("Ada").await?.staff);

        // A quarter of an hour later it is asked for, until it is typed.
        app.travel(15.minutes());
        press(&app, &session, &url("peek"), json!({})).await.assert_ok();
        let answer = press(&app, &session, &url("join"), json!({})).await;
        assert_eq!(answer.json(), json!({ "password": "Type your password to go on." }));
        press(&app, &session, &url("join"), typed(PASSWORD)).await.assert_ok();

        // Its tries are the sign-in page's: five, and then the right one isn't looked at.
        for _ in 0..5 {
            press(&app, &session, &url("leave"), typed("a guess")).await;
        }
        let answer = press(&app, &session, &url("leave"), typed(PASSWORD)).await;
        assert!(
            answer.json()["password"].as_str().unwrap().contains("Too many"),
            "{}",
            answer.text()
        );
        assert!(named("Ada").await?.staff);

        Ok(())
    })
    .await
}

/// Switched off for the application, it is asked for only where a section wants it each time.
#[laravel::test]
async fn an_application_without_the_confirmation_still_has_each_time() -> laravel::Result<()> {
    let app = with_section(&Staff::default())
        .with_env("ADMIN_CONFIRM_PASSWORD", "false")
        .create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        app.travel(16.minutes());
        press(&app, &session, &format!("{OWN}/join"), json!({}))
            .await
            .assert_ok();
        assert_eq!(
            press(&app, &session, &format!("{OWN}/leave"), json!({}))
                .await
                .status()
                .as_u16(),
            422
        );

        Ok(())
    })
    .await
}

/// The request was let in, and before its change begins the person's rights are taken away, or
/// their password is changed by somebody taking the account back.
#[laravel::test]
async fn a_change_is_held_to_the_rights_of_its_own_moment() -> laravel::Result<()> {
    for managed in [false, true] {
        for reset in [false, true] {
            let section = Staff::default();
            let app = with_section(&section).create();
            app.scope(async || {
                let ada = account("Ada", true).await?;
                account("Eve", true).await?;
                let ben = account_as("Ben", "editor").await?;
                let session = enter(&app, "Ada").await;
                let (url, whose) = if managed {
                    (format!("/admin/users/{}/sections/staff/join", ben.id), "Ben")
                } else {
                    (format!("{OWN}/leave"), "Ada")
                };
                let before = named(whose).await?.staff;
                if reset {
                    section.state().reset = Some(ada.id);
                } else {
                    section.state().demote = Some(ada.id);
                }
                let body = json!({ "password": serde_json::to_string(PASSWORD)? });
                let answer = press(&app, &session, &url, body).await;
                assert_eq!(answer.status().as_u16(), 403, "managed {managed}, reset {reset}");
                assert_eq!(section.state().pressed.len(), 1, "it got as far as the section");
                assert_eq!(named(whose).await?.staff, before, "managed {managed}, reset {reset}");

                Ok::<_, laravel::Error>(())
            })
            .await?;
        }
    }

    Ok(())
}

#[laravel::test]
async fn nobody_presses_a_button_without_being_let_in() -> laravel::Result<()> {
    let section = Staff::default();
    let app = with_section(&section).create();
    app.scope(async || {
        let eve = account("Eve", false).await?;
        let url = format!("{OWN}/peek");
        assert_eq!(app.post(&url).json(json!({})).await.status().as_u16(), 401);
        assert_eq!(
            app.post(&url).json(json!({})).acting_as(&eve).await.status().as_u16(),
            403
        );
        assert!(section.state().pressed.is_empty());

        Ok(())
    })
    .await
}

/// Edit User's buttons are for whoever manages users: holding `edit_users` alone is not that, for a
/// button that changes nothing either.
#[laravel::test]
async fn a_button_on_edit_user_is_for_whoever_manages_users() -> laravel::Result<()> {
    let section = Staff::default();
    let app = with_section(&section).create();
    app.scope(async || {
        account("Ada", true).await?;
        let ben = account_as("Ben", "editor").await?;
        role_with("helper", &["access_admin", "list_users", "edit_users"]).await?;
        account_as("Cleo", "helper").await?;
        let url = format!("/admin/users/{}/sections/staff/peek", ben.id);
        let hers = enter(&app, "Cleo").await;
        assert_eq!(press(&app, &hers, &url, json!({})).await.status().as_u16(), 403);
        assert!(section.state().pressed.is_empty(), "the section was not asked");
        let ada = enter(&app, "Ada").await;
        press(&app, &ada, &url, json!({})).await.assert_ok();

        Ok(())
    })
    .await
}

/// A section that can't say what it shows is a line on the page, and the page is there.
#[laravel::test]
async fn a_section_that_fails_or_hangs_leaves_the_page_standing() -> laravel::Result<()> {
    keep_the_log();
    let section = Staff::default();
    let app = with_section(&section).create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        logged("");
        section.state().fails = true;
        let page = inertia(&app, &session, "/admin/profile").await;
        assert_eq!(page["props"]["values"]["name"], "Ada");
        assert_eq!(page["props"]["sections"]["sections"][0]["title"], "Staff");
        assert!(page["props"]["sections"]["sections"][0]["card"].is_null());
        assert!(!page.to_string().contains("is gone"));
        *section.state() = State {
            hangs: true,
            ..State::default()
        };
        let page = inertia(&app, &session, "/admin/profile").await;
        assert!(page["props"]["sections"]["sections"][0]["card"].is_null());
        for panics in ["at once", "in the middle"] {
            *section.state() = State {
                panics: Some(panics),
                ..State::default()
            };
            let page = inertia(&app, &session, "/admin/profile").await;
            assert_eq!(page["props"]["values"]["name"], "Ada", "{panics}");
            assert!(page["props"]["sections"]["sections"][0]["card"].is_null(), "{panics}");
            assert!(!page.to_string().contains("nobody thought of"), "{panics}");
        }
        assert_eq!(logged("a section").len(), 4);

        Ok(())
    })
    .await
}

#[laravel::test]
async fn two_sections_of_one_name_are_an_application_that_does_not_start() {
    let app = with_section(&Staff::default())
        .with_services(|app| {
            app.admin().section(Staff::default());
        })
        .create();
    let said = app.boot().await.expect_err("it doesn't start").to_string();
    assert!(said.contains("two of the admin's sections are named `staff`"), "{said}");
}

/// Without a section the pages say nothing of sections, and their address is nobody's.
#[laravel::test(app = create)]
async fn without_a_section_there_is_none(app: Application) -> laravel::Result<()> {
    account("Ada", true).await?;
    let session = enter(&app, "Ada").await;
    let page = inertia(&app, &session, "/admin/profile").await;
    assert!(page["props"].get("sections").is_none());
    assert_eq!(
        press(&app, &session, &format!("{OWN}/join"), json!({}))
            .await
            .status()
            .as_u16(),
        404
    );

    Ok(())
}
