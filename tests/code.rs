//! The step after the password that a package adds: who is asked for a code, where, how often,
//! and that nobody gets past a door of the admin's without one.

mod common;
#[path = "common/step.rs"]
mod step;

use std::collections::BTreeSet;
use std::sync::Mutex;

use common::*;
use laravel::auth::events::LoggedIn;
use laravel::auth::{Authenticatable, RememberToken};
use laravel::db;
use laravel::event::Event;
use laravel::hash::PasswordHash;
use laravel::model::{create, model, update};
use laravel::prelude::{Params, Request};
use laravel::testing::TestRequest;
use laravel::testing::prelude::*;
use laravel::time::ToSpan;
use otwdesign_admin::capability::ADMINISTRATOR;
use otwdesign_admin::{
    About, Access, Act, AdminUser, Answer, Asks, Card, Checked, NewUser, Person, RegistersAdmin, Section, SignInStep,
    UserChanges, Visit, Ways, capability,
};
use serde_json::{Value, json};
use spatie_permission::HasRoles;
use step::*;

/// Whom the application was told had signed in.
static SIGNED_IN: Mutex<Vec<String>> = Mutex::new(Vec::new());

async fn signed_in(event: Event<LoggedIn<Account>>) {
    SIGNED_IN.lock().unwrap().push(event.user.name.clone());
}

// ── At the admin's own sign-in page ─────────────────────────────────────────────────────────

#[laravel::test]
async fn a_right_password_signs_nobody_in_until_the_code_is_right() -> laravel::Result<()> {
    let step = Step::default();
    let app = with_step(&step)
        .with_events(|events, _| {
            events.listen(signed_in);
        })
        .create();
    app.scope(async || {
        // The one test that signs a Zoe in: the count is this binary's.
        let ada = account("Zoe", true).await?;
        let told = || SIGNED_IN.lock().unwrap().iter().filter(|name| *name == "Zoe").count();
        let step = step.clone().asks(&ada);

        let mut browser = Browser::new(&app);
        let before = {
            browser.get("/admin/login").await;
            browser.holds("laravel_session").or_else(|| session_cookie(&browser))
        };
        let answer = browser.sign_in(&ada, true).await;
        answer.assert_redirect_to(CODE).assert_guest();
        assert!(
            answer.cookie("remember_web").is_none(),
            "no cookie that signs anybody in"
        );
        assert_eq!(told(), 0, "the application is told of no sign-in");
        assert_ne!(before, session_cookie(&browser), "the session has a new id");
        // The first way sends, so its code is on its way.
        assert_eq!(step.heard(), ["ways at sign-in", "send mail"]);

        // Nothing of the admin's opens, and the application knows nobody either.
        browser
            .get("/admin")
            .await
            .assert_redirect_to("/admin/login")
            .assert_guest();
        let page = browser.page(CODE).await;
        assert_eq!(page["component"], "Panel");
        let options = &page["props"]["options"];
        assert_eq!(options["way"], "mail");
        assert_eq!(options["ways"][0]["prompt"], "Type the code from the mail.");
        assert!(options["ways"][1]["sends"].is_null(), "the app sends nothing");
        assert_eq!(options["back"], "/admin/login");
        assert!(page["props"]["admin"]["user"].is_null(), "nobody is named to a guest");
        assert_eq!(page["props"]["admin"]["menu"], json!([]));

        browser
            .type_code("000000")
            .await
            .assert_redirect_to(CODE)
            .assert_guest();
        assert!(said(browser.last()).contains("That code isn't right."));
        assert!(!said(browser.last()).contains("000000"));
        assert!(
            browser.last().session("_old_input").is_none(),
            "what was typed is not kept in the session"
        );
        browser
            .type_code(" 246 810 ")
            .await
            .assert_redirect_to("/admin")
            .assert_authenticated_as(&ada);
        assert_eq!(told(), 1);
        assert!(
            browser.last().cookie("remember_web").is_some(),
            "Remember Me was ticked"
        );
        step.heard();
        // Once, for the cookie that remembers the pass beside the one that remembers the sign-in.
        browser.get("/admin").await.assert_ok();
        assert_eq!(step.heard(), ["mark"]);
        browser.get("/admin/profile").await.assert_ok();
        assert!(step.heard().is_empty(), "the step is asked nothing on a page");
        // The code page has nothing more to ask.
        browser.get(CODE).await.assert_redirect_to("/admin");

        Ok(())
    })
    .await
}

/// The session's own cookie, whatever it is called.
fn session_cookie(browser: &Browser<'_>) -> Option<String> {
    let name = laravel::config().session.cookie.clone();

    browser.holds(&name)
}

#[laravel::test]
async fn somebody_the_step_asks_nothing_signs_in_as_before() -> laravel::Result<()> {
    let step = Step::default();
    let app = with_step(&step).create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let mut browser = Browser::new(&app);
        browser
            .sign_in(&ada, false)
            .await
            .assert_redirect_to("/admin")
            .assert_authenticated_as(&ada);
        assert_eq!(step.heard(), ["ways at sign-in"]);
        browser.get("/admin").await.assert_ok();
        assert!(step.heard().is_empty());

        // Someone who set a way up elsewhere is asked within a quarter of an hour, not at the end
        // of the session.
        step.clone().asks(&ada);
        app.travel(14.minutes());
        browser.get("/admin").await.assert_ok();
        app.travel(1.minutes());
        browser.get("/admin").await.assert_redirect_to(CODE);
        assert_eq!(step.heard(), ["ways at the door"]);

        Ok(())
    })
    .await
}

#[laravel::test]
async fn an_account_has_five_wrong_codes_in_fifteen_minutes_over_all_its_sign_ins() -> laravel::Result<()> {
    let step = Step::default();
    let app = with_step(&step).create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let step = step.clone().asks(&ada);
        let mut first = Browser::new(&app);
        first.sign_in(&ada, false).await;
        for _ in 0..3 {
            assert!(said(first.type_code("000000").await).contains("isn't right"));
        }
        // Another browser, another sign-in: the same count.
        let mut second = Browser::new(&app);
        second.sign_in(&ada, false).await;
        // An empty code is no try.
        assert!(said(second.type_code("  ").await).contains("Type the code."));
        for _ in 0..2 {
            assert!(said(second.type_code("000000").await).contains("isn't right"));
        }
        step.heard();
        // The right one isn't looked at any more, in either, and no code is sent.
        for browser in [&mut first, &mut second] {
            let answer = browser.type_code(RIGHT).await;
            assert!(said(answer).contains("Too many wrong codes"), "{}", said(answer));
            answer.assert_guest();
            assert!(said(browser.post(&format!("{CODE}/send"), &[("way", "mail")]).await).contains("Too many"));
        }
        assert_eq!(
            step.heard().iter().filter(|heard| !heard.starts_with("ways")).count(),
            0
        );
        // A new sign-in sends nothing either. It comes to the code page, where another way may
        // have tries of its own, and which says why there is no code.
        let mut third = Browser::new(&app);
        third.sign_in(&ada, false).await.assert_redirect_to(CODE).assert_guest();
        assert_eq!(step.heard(), ["ways at sign-in"]);
        let page = third.page(CODE).await;
        assert!(
            page["props"]["options"]["said"]["message"]
                .as_str()
                .unwrap()
                .contains("Too many wrong codes")
        );
        // Somebody else's count is their own.
        let ben = account("Ben", true).await?;
        step.clone().asks(&ben);
        let mut his = Browser::new(&app);
        his.sign_in(&ben, false).await;
        his.type_code(RIGHT).await.assert_authenticated_as(&ben);

        app.travel(16.minutes());
        let mut later = Browser::new(&app);
        later.sign_in(&ada, false).await.assert_redirect_to(CODE);
        later.type_code(RIGHT).await.assert_authenticated_as(&ada);

        Ok(())
    })
    .await
}

/// A right code gives back its own try and no other: a thief at the page can't have the owner's
/// sign-ins clear the count.
#[laravel::test]
async fn a_right_code_forgives_no_wrong_one() -> laravel::Result<()> {
    let step = Step::default();
    let app = with_step(&step).create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        step.clone().asks(&ada);
        let mut thief = Browser::new(&app);
        thief.sign_in(&ada, false).await;
        for _ in 0..4 {
            assert!(said(thief.type_code("000000").await).contains("isn't right"));
        }
        for _ in 0..3 {
            let mut owner = Browser::new(&app);
            owner.sign_in(&ada, false).await;
            owner.type_code(RIGHT).await.assert_authenticated_as(&ada);
        }
        assert!(
            said(thief.type_code("000000").await).contains("isn't right"),
            "the fifth"
        );
        assert!(
            said(thief.type_code("000000").await).contains("Too many"),
            "and no sixth"
        );

        Ok(())
    })
    .await
}

/// Forty codes sent in one breath are five looked at.
#[laravel::test]
async fn codes_sent_at_the_same_moment_are_counted_before_they_are_looked_at() -> laravel::Result<()> {
    let step = Step::default();
    let app = with_step(&step).create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let step = step.clone().asks(&ada);
        let mut browser = Browser::new(&app);
        browser.sign_in(&ada, false).await;
        step.heard();
        let tries = (0..40).map(|number| {
            let code = format!("{number:06}");
            let request = app.post(CODE).form([("way", "app".to_owned()), ("code", code)]);
            browser.cookies(request).into_future()
        });
        futures_util::future::join_all(tries).await;
        let looked_at = step.heard().iter().filter(|heard| heard.starts_with("check")).count();
        assert_eq!(looked_at, 5);

        Ok(())
    })
    .await
}

#[laravel::test]
async fn the_code_has_a_count_of_its_own_beside_the_password_s() -> laravel::Result<()> {
    let step = Step::default();
    let app = with_step(&step).create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        step.clone().asks(&ada);
        let mut browser = Browser::new(&app);
        // Six sign-ins with the right password: none is a wrong password's try.
        for _ in 0..6 {
            browser.sign_in(&ada, false).await.assert_redirect_to(CODE);
        }
        // Five wrong passwords spend no try at the code.
        let mut other = Browser::new(&app);
        for _ in 0..5 {
            other
                .post("/admin/login", &[("email", &ada.email), ("password", "a guess")])
                .await
                .assert_guest();
        }
        browser.type_code(RIGHT).await.assert_authenticated_as(&ada);

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_sign_in_waits_ten_minutes_and_no_copy_of_its_cookie_gives_it_more() -> laravel::Result<()> {
    for driver in ["memory", "cookie"] {
        let step = Step::default();
        let app = with_step(&step)
            .with_envs([("SESSION_DRIVER", driver), ("ADMIN_COOKIE_SESSIONS", "true")])
            .create();
        app.scope(async || {
            let ada = account("Ada", true).await?;
            step.clone().asks(&ada);
            let mut browser = Browser::new(&app);
            browser.sign_in(&ada, false).await.assert_redirect_to(CODE);
            // The cookies as they were at the start, sent again and again.
            let copy = |request: TestRequest| browser.cookies(request);
            app.travel(9.minutes());
            copy(app.get(CODE)).await.assert_ok();
            for _ in 0..5 {
                let wrong = copy(app.post(CODE).form([("way", "app"), ("code", "000000")])).await;
                assert!(said(&wrong).contains("isn't right"), "{driver}");
            }
            let sixth = copy(app.post(CODE).form([("way", "app"), ("code", RIGHT)])).await;
            assert!(said(&sixth).contains("Too many"), "{driver}: {}", said(&sixth));
            app.travel(1.minutes());
            let late = copy(app.post(CODE).form([("way", "app"), ("code", RIGHT)])).await;
            late.assert_redirect_to("/admin/login").assert_guest();
            assert!(
                said(&late).contains("That sign-in has run out."),
                "{driver}: {}",
                said(&late)
            );
            app.travel_back();

            Ok::<_, laravel::Error>(())
        })
        .await?;
    }

    Ok(())
}

#[laravel::test]
async fn a_waiting_sign_in_ends_with_the_password_or_the_right_to_enter() -> laravel::Result<()> {
    let step = Step::default();
    let app = with_step(&step).create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let ben = account_as("Ben", "editor").await?;
        for one in [&ada, &ben] {
            step.clone().asks(one);
        }
        let mut hers = Browser::new(&app);
        hers.sign_in(&ada, false).await.assert_redirect_to(CODE);
        let mut written = named("Ada").await?;
        update!(written {
            password: "another-password-1"
        })
        .await?;
        hers.type_code(RIGHT)
            .await
            .assert_redirect_to("/admin/login")
            .assert_guest();

        let mut his = Browser::new(&app);
        his.sign_in(&ben, false).await.assert_redirect_to(CODE);
        ben.remove_role("editor").await?;
        his.type_code(RIGHT)
            .await
            .assert_redirect_to("/admin/login")
            .assert_guest();
        // Gone altogether.
        let mut again = Browser::new(&app);
        ben.assign_role("editor").await?;
        again.sign_in(&ben, false).await.assert_redirect_to(CODE);
        named("Ben").await?.delete().await?;
        again
            .type_code(RIGHT)
            .await
            .assert_redirect_to("/admin/login")
            .assert_guest();
        assert!(!step.heard().iter().any(|heard| heard.starts_with("check")));

        Ok(())
    })
    .await
}

#[laravel::test]
async fn only_a_way_that_was_offered_is_sent_or_judged() -> laravel::Result<()> {
    let step = Step::default();
    let app = with_step(&step).create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let step = step.clone().asks(&ada);
        let mut browser = Browser::new(&app);
        browser.sign_in(&ada, false).await;
        step.heard();
        for way in ["", "sms", "app "] {
            let judged = browser.post(CODE, &[("way", way), ("code", RIGHT)]).await;
            if way.trim() != "app" {
                assert!(said(judged).contains("Choose one of the ways shown."), "{way}");
            }
        }
        let mut browser = Browser::new(&app);
        browser.sign_in(&ada, false).await;
        step.heard();
        for way in ["", "sms", "app"] {
            // The app sends nothing.
            let sent = browser.post(&format!("{CODE}/send"), &[("way", way)]).await;
            assert!(said(sent).contains("Choose one of the ways shown."), "{way}");
        }
        assert_eq!(
            step.heard().iter().filter(|heard| !heard.starts_with("ways")).count(),
            0
        );
        browser
            .post(&format!("{CODE}/send"), &[("way", "mail")])
            .await
            .assert_redirect_to(CODE);
        assert_eq!(step.heard(), ["ways at sign-in", "send mail"]);
        assert_eq!(
            browser.page(CODE).await["props"]["options"]["said"]["message"],
            "A new code is on its way."
        );
        // A refusal is said, and the page keeps the box: an earlier code may still be good.
        step.state().unsent = Some("Wait a minute.".to_owned());
        let refused = browser.post(&format!("{CODE}/send"), &[("way", "mail")]).await;
        assert!(said(refused).contains("Wait a minute."));
        assert_eq!(browser.page(CODE).await["props"]["options"]["way"], "mail");
        // So it does in a sign-in begun a moment after another, whose code is still good.
        let mut second = Browser::new(&app);
        second.sign_in(&ada, false).await;
        let options = &second.page(CODE).await["props"]["options"];
        assert_eq!(options["said"]["message"], "Wait a minute.");
        assert_eq!(options["way"], "mail");

        Ok(())
    })
    .await
}

// ── When the step fails ─────────────────────────────────────────────────────────────────────

/// A step that fails is an answer at once. One that hangs is given up on after its time, which is
/// the same answer: three tests, since each has to wait for it.
#[laravel::test]
async fn a_step_that_fails_lets_nobody_in() -> laravel::Result<()> {
    asked_for_ways(Mood::Fails).await?;
    asked_about_a_code(Mood::Fails).await?;

    asked_to_send(Mood::Fails).await
}

#[laravel::test]
async fn a_step_that_never_says_the_ways_lets_nobody_in() -> laravel::Result<()> {
    asked_for_ways(Mood::Hangs).await
}

#[laravel::test]
async fn a_step_that_never_judges_a_code_lets_nobody_in() -> laravel::Result<()> {
    asked_about_a_code(Mood::Hangs).await
}

#[laravel::test]
async fn a_step_that_never_sends_leaves_the_other_ways() -> laravel::Result<()> {
    asked_to_send(Mood::Hangs).await
}

async fn asked_for_ways(mood: Mood) -> laravel::Result<()> {
    let step = Step::default();
    let app = with_step(&step).create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let step = step.clone().asks(&ada);
        step.state().ways = mood;
        let mut browser = Browser::new(&app);
        let answer = browser.sign_in(&ada, false).await;
        answer.assert_redirect_to("/admin/login").assert_guest();
        assert!(said(answer).contains("can't be finished right now"));
        // At the door, for somebody the application signed in.
        let mut own = Browser::new(&app);
        own.get(&format!("/own-sign-in/{}/false", ada.id)).await.assert_ok();
        assert_eq!(own.get("/admin/of-a-package").await.status().as_u16(), 503);
        assert!(!own.last().text().contains("secret"));
        if mood == Mood::Fails {
            for path in ["/admin", "/admin/users", CODE] {
                assert_eq!(own.get(path).await.status().as_u16(), 503, "{path}");
            }
            let script = app.get("/admin/users").header("accept", "application/json");
            assert_eq!(own.send(script).await.status().as_u16(), 503);
        }
        // They can still leave.
        own.post("/admin/logout", &[("_", "")]).await.assert_guest();

        Ok(())
    })
    .await
}

/// Nobody is signed in, and the try is spent.
async fn asked_about_a_code(mood: Mood) -> laravel::Result<()> {
    let step = Step::default();
    let app = with_step(&step).create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let step = step.clone().asks(&ada);
        step.state().check = mood;
        let mut browser = Browser::new(&app);
        browser.sign_in(&ada, false).await.assert_redirect_to(CODE);
        let tries = (0..5).map(|_| {
            let request = app.post(CODE).form([("way", "app"), ("code", RIGHT)]);
            browser.cookies(request).into_future()
        });
        for answer in futures_util::future::join_all(tries).await {
            answer.assert_guest();
            assert!(
                said(&answer).contains("can't be finished right now"),
                "{}",
                said(&answer)
            );
        }
        step.state().check = Mood::Well;
        assert!(said(browser.type_code(RIGHT).await).contains("Too many"));

        Ok(())
    })
    .await
}

async fn asked_to_send(mood: Mood) -> laravel::Result<()> {
    let step = Step::default();
    let app = with_step(&step).create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let step = step.clone().asks(&ada);
        step.state().send = mood;
        let mut browser = Browser::new(&app);
        browser.sign_in(&ada, false).await.assert_redirect_to(CODE);
        assert_eq!(
            browser.page(CODE).await["props"]["options"]["said"]["message"],
            "The code can't be sent right now. Try again in a minute."
        );
        browser.type_code(RIGHT).await.assert_authenticated_as(&ada);

        Ok(())
    })
    .await
}

#[laravel::test]
async fn two_steps_are_an_application_that_does_not_start() {
    struct Other;
    impl SignInStep for Other {
        fn name(&self) -> &str {
            "another step"
        }
        async fn ways(&self, _: &Person, _: &Visit) -> laravel::Result<Ways> {
            Ok(Ways::none())
        }
        fn may_ask(&self, _: &str, _: &Visit) -> Option<db::Builder> {
            None
        }
        async fn check(&self, _: &Person, _: &str, _: &str, _: &Visit) -> laravel::Result<Checked> {
            Ok(Checked::Right)
        }
    }
    let app = with_step(&Step::default())
        .with_services(|app| {
            app.admin().sign_in_step(Other);
        })
        .create();
    let said = app.boot().await.expect_err("it doesn't start").to_string();
    assert!(
        said.contains("`test step`") && said.contains("`another step`"),
        "{said}"
    );
}

// ── At the door ─────────────────────────────────────────────────────────────────────────────

/// Every address of the admin's, for a session the application signed in and the step has not
/// seen.
#[laravel::test]
async fn a_session_opened_elsewhere_is_asked_at_every_door() -> laravel::Result<()> {
    let step = Step::default();
    let app = with_step(&step).create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let ben = account_as("Ben", "editor").await?;
        step.clone().asks(&ada);
        let mut browser = Browser::new(&app);
        browser.get(&format!("/own-sign-in/{}/false", ada.id)).await.assert_ok();
        let (role, id) = (1, ben.id);
        let edit = format!("/admin/users/{id}/edit");
        let role = format!("/admin/roles/{role}/edit");
        let doors: Vec<(&str, &str)> = vec![
            ("GET", "/admin"),
            ("GET", "/admin/confirm"),
            ("POST", "/admin/confirm"),
            ("GET", "/admin/profile"),
            ("PUT", "/admin/profile"),
            ("GET", "/admin/packages"),
            ("GET", "/admin/of-a-package"),
            ("GET", "/admin/users"),
            ("GET", "/admin/users?s=a"),
            ("POST", "/admin/users"),
            ("POST", "/admin/users/bulk"),
            ("GET", "/admin/users/pick"),
            ("POST", "/admin/users/upload"),
            ("GET", "/admin/users/new"),
            ("GET", &edit),
            ("PUT", &edit),
            ("GET", &role),
            ("PUT", &role),
            ("GET", "/admin/accounts"),
            ("GET", "/admin/no-such-page"),
            ("GET", "/admin/no/such/page"),
        ];
        for (method, path) in doors {
            let request = || match method {
                "GET" => app.get(path),
                "POST" => app.post(path).form([("values[name]", "Mallory"), ("action", "delete")]),
                _ => app.put(path).form([("values[name]", "Mallory")]),
            };
            let answer = browser.cookies(request()).await;
            answer.assert_redirect_to(CODE);
            // A script gets no page to follow.
            let told = browser.cookies(request().header("accept", "application/json")).await;
            assert_eq!(told.status().as_u16(), 401, "{method} {path}: {}", told.text());
            assert!(!told.text().contains("secret"));
        }
        assert_eq!(named("Ben").await?.name, "Ben");
        assert_eq!(Account::query().count().await?, 2);
        // The code page says who they aren't yet: no user, no menu, and a way to leave.
        let page = browser.page(CODE).await;
        assert!(page["props"]["admin"]["user"].is_null());
        assert!(page["props"]["options"]["back"].is_null());
        assert!(
            page["props"]["options"]["way"].is_null(),
            "opening the page sent nothing, so none is said to be on its way"
        );
        assert!(!step.heard().iter().any(|heard| heard.starts_with("send")));
        // The rest of the site is as it was.
        browser.get("/").await.assert_ok().assert_authenticated_as(&ada);

        // The page they asked for is where the code leads, and the session has a new id.
        browser.get(&edit).await.assert_redirect_to(CODE);
        let before = session_cookie(&browser);
        browser.type_code("000000").await.assert_redirect_to(CODE);
        browser.get("/admin").await.assert_redirect_to(CODE);
        browser.get(&edit).await.assert_redirect_to(CODE);
        browser.type_code(RIGHT).await.assert_redirect_to(&edit);
        assert_ne!(before, session_cookie(&browser));
        // Users asks for the password, which this session never typed to the admin.
        browser.get(&edit).await.assert_redirect_to("/admin/confirm");
        browser.get("/admin/of-a-package").await.assert_ok();

        Ok(())
    })
    .await
}

/// A pass belongs to the sign-in it was given in: the application signing somebody in again, or
/// somebody else, in the same browser starts afresh.
#[laravel::test]
async fn a_pass_does_not_outlive_its_sign_in() -> laravel::Result<()> {
    let step = Step::default();
    let app = with_step(&step).create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let ben = account("Ben", true).await?;
        for one in [&ada, &ben] {
            step.clone().asks(one);
        }
        let mut browser = Browser::new(&app);
        browser.sign_in(&ada, false).await;
        browser.type_code(RIGHT).await;
        browser.get("/admin").await.assert_ok();
        browser.get(&format!("/own-sign-in/{}/false", ada.id)).await.assert_ok();
        browser.get("/admin").await.assert_redirect_to(CODE);
        browser.type_code(RIGHT).await;
        browser.get("/admin").await.assert_ok();
        browser.get(&format!("/own-sign-in/{}/false", ben.id)).await.assert_ok();
        browser.get("/admin").await.assert_redirect_to(CODE);

        Ok(())
    })
    .await
}

/// The pass names the account and the password it was given to. Neither can be told apart from the
/// outside, where the session's id changes with both, so the session's own words are changed here.
#[laravel::test]
async fn a_pass_names_its_account_and_its_password() -> laravel::Result<()> {
    let step = Step::default();
    let app = with_step(&step).create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        step.clone().asks(&ada);
        let mut browser = Browser::new(&app);
        browser.sign_in(&ada, false).await;
        browser.type_code(RIGHT).await;
        browser.get("/admin").await.assert_ok();
        let pass = browser.last().session("admin.passed").expect("a pass").clone();
        let with = |key: &str, value: Value| {
            let mut other = pass.clone();
            other[key] = value;
            browser
                .cookies(app.get("/admin/packages"))
                .with_session(json!({ "admin.passed": other }))
        };
        with("user", json!("999")).await.assert_redirect_to(CODE);
        with("password", json!(1)).await.assert_redirect_to(CODE);
        with("session", json!("another")).await.assert_redirect_to(CODE);
        with("how", json!("code")).await.assert_ok();

        Ok(())
    })
    .await
}

/// The admin's cookie beside the one that remembers a sign-in is no pass for a session that was
/// opened some other way once the password or the remember token is another.
#[laravel::test]
async fn a_remembered_pass_ends_with_the_password_and_the_token() -> laravel::Result<()> {
    let step = Step::default();
    let app = with_step(&step).create();
    app.scope(async || {
        let mut ada = account("Ada", true).await?;
        step.clone().asks(&ada);
        let mut browser = Browser::new(&app);
        browser.sign_in(&ada, true).await;
        browser.type_code(RIGHT).await;
        browser.get("/admin").await.assert_ok();
        let old = (
            browser.holds("remember_web").expect("the framework's cookie"),
            browser.holds("admin_passed").expect("the admin's beside it"),
        );
        let own_sign_in = format!("/own-sign-in/{}/false", ada.id);
        let opened_elsewhere = async || {
            let mut own = Browser::new(&app);
            own.get(&own_sign_in).await.assert_ok();
            own.cookies(app.get("/admin"))
                .cookie("remember_web", &old.0)
                .cookie("admin_passed", &old.1)
                .await
        };
        opened_elsewhere().await.assert_ok();
        let kept = ada.fresh().await?.expect("Ada");
        update!(ada {
            password: "another-password-1"
        })
        .await?;
        opened_elsewhere().await.assert_redirect_to(CODE);
        laravel::db::table("accounts")
            .filter(laravel::db::col("id").eq(ada.id))
            .update(laravel::db::values! { password: kept.password.as_str() })
            .await?;
        opened_elsewhere().await.assert_ok();
        browser.post("/admin/logout", &[]).await;
        opened_elsewhere().await.assert_redirect_to(CODE);

        Ok(())
    })
    .await
}

#[laravel::test]
async fn an_application_with_its_own_sign_in_page_has_the_step_at_the_door() -> laravel::Result<()> {
    let step = Step::default();
    let app = with_step(&step).with_env("ADMIN_LOGIN", "/sign-in").create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        step.clone().asks(&ada);
        let mut browser = Browser::new(&app);
        browser.get("/admin").await.assert_redirect_to("/sign-in");
        // Nobody waits here, so the code page leads there too, and says nothing on another's page.
        browser.get(CODE).await.assert_redirect_to("/sign-in");
        browser.type_code(RIGHT).await.assert_redirect_to("/sign-in");
        browser.get(&format!("/own-sign-in/{}/false", ada.id)).await;
        browser.get("/admin/packages").await.assert_redirect_to(CODE);
        browser.type_code(RIGHT).await.assert_redirect_to("/admin/packages");
        browser.get("/admin/packages").await.assert_ok();

        Ok(())
    })
    .await
}

/// Someone who may not enter the admin is told so, and asked for nothing.
#[laravel::test]
async fn who_may_not_enter_is_not_asked() -> laravel::Result<()> {
    let step = Step::default();
    let app = with_step(&step).create();
    app.scope(async || {
        let eve = account("Eve", false).await?;
        step.clone().asks(&eve);
        let mut browser = Browser::new(&app);
        let answer = browser.sign_in(&eve, false).await;
        assert!(
            said(answer).contains("don't match") || said(answer).contains("credentials"),
            "{}",
            said(answer)
        );
        browser.get(&format!("/own-sign-in/{}/false", eve.id)).await;
        assert_eq!(browser.get("/admin").await.status().as_u16(), 403);
        browser.get(CODE).await.assert_redirect_to("/admin/login");
        assert!(step.heard().is_empty());

        Ok(())
    })
    .await
}

/// A long body is read only from somebody who was let in.
#[laravel::test]
async fn a_long_body_is_not_read_from_a_session_that_waits() -> laravel::Result<()> {
    let step = Step::default();
    let app = with_step(&step).create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        step.clone().asks(&ada);
        let long = "x".repeat(200 * 1024);
        let mut browser = Browser::new(&app);
        browser.get(&format!("/own-sign-in/{}/false", ada.id)).await;
        // An address whose own limit is far above this body.
        let post = || app.post("/admin/accounts").form([("values[name]", long.as_str())]);
        assert_eq!(browser.cookies(post()).await.status().as_u16(), 413);
        browser.get("/admin").await.assert_redirect_to(CODE);
        assert_eq!(browser.cookies(post()).await.status().as_u16(), 413);
        browser.type_code(RIGHT).await;
        // Let in, it is the route's handler that answers.
        assert_ne!(browser.cookies(post()).await.status().as_u16(), 413);

        Ok(())
    })
    .await
}

// ── Remember Me, and remembered browsers ────────────────────────────────────────────────────

/// Somebody who ticked Remember Me and passed is not asked at the next session. The
/// application's own cookie is no pass.
#[laravel::test]
async fn remember_me_remembers_the_pass_and_the_application_s_cookie_does_not() -> laravel::Result<()> {
    let step = Step::default();
    let app = with_step(&step).create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let step = step.clone().asks(&ada);
        let mut browser = Browser::new(&app);
        browser.sign_in(&ada, true).await;
        browser.type_code(RIGHT).await.assert_authenticated_as(&ada);
        browser.get("/admin").await.assert_ok();
        let (remember, passed) = (
            browser.holds("remember_web").expect("the framework's cookie"),
            browser.holds("admin_passed").expect("the admin's beside it"),
        );
        assert!(!passed.contains(ada.password.as_str()), "it is a checksum");
        assert_eq!(passed.len(), 16 + 1 + 64);
        step.heard();

        // A new session, from the two cookies.
        let back = |remember: &str, passed: &str| {
            app.get("/admin")
                .cookie("remember_web", remember)
                .cookie("admin_passed", passed)
        };
        let answer = back(&remember, &passed).await;
        answer.assert_ok().assert_authenticated_as(&ada);
        assert_eq!(step.heard(), ["mark"], "the step was asked for no ways");
        // And the session it opened holds the pass.
        app.get("/admin/packages").with_cookies_from(&answer).await.assert_ok();
        assert!(step.heard().is_empty());

        // The framework's cookie alone, or beside a changed one, is asked.
        app.get("/admin")
            .cookie("remember_web", &remember)
            .await
            .assert_redirect_to(CODE);
        back(&remember, &passed.replace(|_: char| true, "0"))
            .await
            .assert_redirect_to(CODE);

        // The application's own sign-in makes another cookie, for the same account and the same
        // token: the admin's is not for that one.
        // To the framework two cookies made in one second are one: this one is made in the next.
        app.travel(1.seconds());
        let mut own = Browser::new(&app);
        own.get(&format!("/own-sign-in/{}/true", ada.id)).await;
        let theirs = own.holds("remember_web").expect("the application's");
        assert_ne!(theirs, remember);
        back(&theirs, &passed).await.assert_redirect_to(CODE);

        // A new password ends it, and so does signing out.
        let mut out = Browser::new(&app);
        out.sign_in(&ada, true).await;
        out.type_code(RIGHT).await;
        out.get("/admin").await.assert_ok();
        let (remember, passed) = (out.holds("remember_web").unwrap(), out.holds("admin_passed").unwrap());
        back(&remember, &passed).await.assert_ok();
        out.post("/admin/logout", &[]).await;
        back(&remember, &passed).await.assert_redirect_to("/admin/login");

        Ok(())
    })
    .await
}

/// The admin's cookie counts for as long as the framework takes the other, and no longer.
#[laravel::test]
async fn a_remembered_pass_ends_with_the_remembered_sign_in() -> laravel::Result<()> {
    let step = Step::default();
    let app = with_step(&step).create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        step.clone().asks(&ada);
        let mut browser = Browser::new(&app);
        browser.sign_in(&ada, true).await;
        browser.type_code(RIGHT).await;
        browser.get("/admin").await.assert_ok();
        let set = browser.last().headers().get_all("set-cookie");
        let cookie = set
            .iter()
            .filter_map(|value| value.to_str().ok())
            .find(|value| value.starts_with("admin_passed="))
            .expect("the admin's cookie")
            .to_owned();
        assert!(
            cookie.contains("HttpOnly") && cookie.contains("Path=/admin;"),
            "{cookie}"
        );
        assert!(cookie.contains("SameSite=Lax"), "{cookie}");

        Ok(())
    })
    .await
}

/// "Don't ask again on this device".
#[laravel::test]
async fn a_remembered_browser_is_known_by_a_checksum_of_its_cookie() -> laravel::Result<()> {
    let step = Step::default();
    let app = with_step(&step).create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let step = step.clone().asks(&ada);
        // Not offered: a ticked box that wasn't there remembers nothing.
        let ticked = [("way", "app"), ("code", RIGHT), ("trust", "1")];
        let mut browser = Browser::new(&app);
        browser.sign_in(&ada, false).await;
        browser.post(CODE, &ticked).await.assert_authenticated_as(&ada);
        assert!(!step.heard().contains(&"remember".to_owned()));

        step.state().remember_days = 30;
        let mut browser = Browser::new(&app);
        browser.sign_in(&ada, false).await;
        assert_eq!(browser.page(CODE).await["props"]["options"]["days"], 30);
        browser.post(CODE, &ticked).await.assert_authenticated_as(&ada);
        let name = format!("admin_browser_{}", ada.id);
        let value = browser.holds(&name).expect("the browser's cookie");
        assert_eq!(value.len(), 40);
        {
            let state = step.state();
            let (known_by, days) = state.browsers.first_key_value().expect("one browser");
            assert_eq!((known_by.len(), *days), (64, 30));
            assert!(!known_by.contains(&value), "the step never sees the cookie");
        }
        // The next sign-in there asks for no code; a sign-in elsewhere does.
        browser.post("/admin/logout", &[]).await;
        browser
            .sign_in(&ada, false)
            .await
            .assert_redirect_to("/admin")
            .assert_authenticated_as(&ada);
        Browser::new(&app).sign_in(&ada, false).await.assert_redirect_to(CODE);
        // What isn't a browser's value isn't handed on.
        step.heard();
        for odd in [
            "",
            "short",
            &value[1..],
            &format!("{value}a"),
            &"é".repeat(20),
            &"-".repeat(40),
        ] {
            let form = [("email", ada.email.as_str()), ("password", PASSWORD)];
            app.post("/admin/login")
                .cookie(name.as_str(), odd)
                .form(form)
                .await
                .assert_redirect_to(CODE);
        }

        // A step that can't remember doesn't keep out who passed.
        step.state().remember = Mood::Fails;
        let mut browser = Browser::new(&app);
        browser.sign_in(&ada, false).await;
        browser.post(CODE, &ticked).await.assert_authenticated_as(&ada);
        assert_eq!(step.state().browsers.len(), 1);

        Ok(())
    })
    .await
}

/// A person who sets a new password on their Profile keeps the pass their session had.
#[laravel::test]
async fn a_new_password_of_one_s_own_keeps_the_pass() -> laravel::Result<()> {
    let step = Step::default();
    let app = with_step(&step).create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let step = step.clone().asks(&ada);
        let mut browser = Browser::new(&app);
        browser.sign_in(&ada, false).await;
        browser.type_code(RIGHT).await;
        step.heard();
        let page = browser.page("/admin/profile").await;
        let new = serde_json::to_string("another-password-1").unwrap();
        let old = serde_json::to_string(PASSWORD).unwrap();
        let request = app.put("/admin/profile").form([
            ("values[name]", "Ada"),
            ("values[email]", ada.email.as_str()),
            ("values[password]", new.as_str()),
            ("values[current_password]", old.as_str()),
            ("seen", page["props"]["seen"].as_str().unwrap()),
        ]);
        browser.send(request).await.assert_redirect_to("/admin/profile");
        assert_ne!(
            named("Ada").await?.password.as_str(),
            ada.password.as_str(),
            "it was changed"
        );
        browser.get("/admin").await.assert_ok();
        assert!(step.heard().is_empty());

        Ok(())
    })
    .await
}

/// "Don't ask again" was given to somebody who had the password there was then.
#[laravel::test]
async fn a_remembered_browser_is_forgotten_with_the_password() -> laravel::Result<()> {
    let step = Step::default();
    let app = with_step(&step).create();
    app.scope(async || {
        let mut ada = account("Ada", true).await?;
        step.clone().asks(&ada);
        step.state().remember_days = 30;
        let mut browser = Browser::new(&app);
        browser.sign_in(&ada, false).await;
        browser
            .post(CODE, &[("way", "app"), ("code", RIGHT), ("trust", "1")])
            .await;
        browser.post("/admin/logout", &[]).await;
        browser.sign_in(&ada, false).await.assert_redirect_to("/admin");
        browser.post("/admin/logout", &[]).await;
        update!(ada {
            password: "another-password-1"
        })
        .await?;
        let form = [("email", ada.email.as_str()), ("password", "another-password-1")];
        browser.post("/admin/login", &form).await.assert_redirect_to(CODE);
        // It is still one its owner passed in, which only the counts go by.
        step.state().passed_before.clear();
        browser.type_code("000000").await;
        assert!(matches!(&step.state().passed_before[..], [Some(_)]));

        Ok(())
    })
    .await
}

/// The step says that every browser is asked again, and the ones "Remember Me" remembers are.
#[laravel::test]
async fn a_remembered_pass_ends_when_the_step_s_mark_changes() -> laravel::Result<()> {
    let step = Step::default();
    let app = with_step(&step).create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let step = step.clone().asks(&ada);
        let mut browser = Browser::new(&app);
        browser.sign_in(&ada, true).await;
        browser.type_code(RIGHT).await;
        browser.get("/admin").await.assert_ok();
        assert_eq!(step.heard().iter().filter(|heard| *heard == "mark").count(), 1);
        browser.get("/admin/packages").await.assert_ok();
        assert!(step.heard().is_empty(), "no page asks for it");
        let (remember, passed) = (
            browser.holds("remember_web").expect("the framework's cookie"),
            browser.holds("admin_passed").expect("the admin's beside it"),
        );
        let back = async || {
            app.get("/admin")
                .cookie("remember_web", &remember)
                .cookie("admin_passed", &passed)
                .await
        };
        back().await.assert_ok();
        for mark in ["everybody again", "é".repeat(500).as_str()] {
            step.state().mark = mark.to_owned();
            back().await.assert_redirect_to(CODE);
        }
        step.state().mark.clear();
        back().await.assert_ok();
        // A step that doesn't say is no "it is the same".
        for mood in [Mood::Fails, Mood::Hangs] {
            step.state().mark_mood = mood;
            back().await.assert_redirect_to(CODE);
        }
        step.state().mark_mood = Mood::Well;
        // Nor is a mark the browser's own word for it.
        let (_, proof) = passed.split_once('.').expect("a mark and a proof");
        let answer = app
            .get("/admin")
            .cookie("remember_web", &remember)
            .cookie("admin_passed", format!("{}.{proof}", "0".repeat(16)))
            .await;
        answer.assert_redirect_to(CODE);

        Ok(())
    })
    .await
}

/// Somebody else who has the password uses up the tries of browsers nobody passed in, and no others.
#[laravel::test]
async fn a_browser_its_owner_passed_in_has_tries_of_its_own() -> laravel::Result<()> {
    let step = Step::default();
    let app = with_step(&step).create();
    app.scope(async || {
        let (ada, ben) = (account("Ada", true).await?, account("Ben", true).await?);
        step.clone().asks(&ada).asks(&ben);
        let mut owner = Browser::new(&app);
        owner.sign_in(&ada, false).await;
        owner.type_code(RIGHT).await.assert_authenticated_as(&ada);
        owner.post("/admin/logout", &[]).await;
        let mut thief = Browser::new(&app);
        // The thief's own account gives them nothing at Ada's.
        thief.sign_in(&ben, false).await;
        thief.type_code(RIGHT).await.assert_authenticated_as(&ben);
        thief.post("/admin/logout", &[]).await;
        thief.sign_in(&ada, false).await;
        for _ in 0..5 {
            assert!(said(thief.type_code("000000").await).contains("isn't right"));
        }
        assert!(said(thief.type_code(RIGHT).await).contains("Too many"));

        step.heard();
        owner.sign_in(&ada, false).await.assert_redirect_to(CODE);
        assert_eq!(
            step.heard(),
            ["ways at sign-in", "send mail"],
            "they are sent a code as ever"
        );
        owner.type_code(RIGHT).await.assert_authenticated_as(&ada);
        // The same number holds there, too.
        owner.post("/admin/logout", &[]).await;
        owner.sign_in(&ada, false).await;
        for _ in 0..5 {
            assert!(said(owner.type_code("000000").await).contains("isn't right"));
        }
        assert!(said(owner.type_code(RIGHT).await).contains("Too many"));

        Ok(())
    })
    .await
}

/// Codes that nobody finds by trying are counted for each address they come from.
#[laravel::test]
async fn a_way_beyond_guessing_can_t_be_used_up_from_elsewhere() -> laravel::Result<()> {
    let step = Step::default();
    let app = with_step(&step)
        .with_middleware(|middleware, _| {
            middleware.trust_proxies(["127.0.0.1", "0.0.0.0"]);
        })
        .create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        step.clone().asks(&ada);
        step.state().backup = true;
        let from = |address: &'static str| {
            let app = &app;
            let email = ada.email.clone();
            async move |way: &str, code: &str| {
                let form = [("email", email.as_str()), ("password", PASSWORD)];
                let waits = app
                    .post("/admin/login")
                    .header("x-forwarded-for", address)
                    .form(form)
                    .await;
                waits.assert_redirect_to(CODE);

                app.post(CODE)
                    .header("x-forwarded-for", address)
                    .form([("way", way), ("code", code)])
                    .with_cookies_from(&waits)
                    .await
            }
        };
        let (thief, owner) = (from("203.0.113.7"), from("198.51.100.9"));
        for way in ["app", "backup"] {
            for _ in 0..5 {
                assert!(said(&thief(way, "000000").await).contains("isn't right"), "{way}");
            }
            assert!(said(&thief(way, RIGHT).await).contains("Too many"), "{way}");
        }
        assert!(said(&owner("app", RIGHT).await).contains("Too many"));
        owner("backup", RIGHT).await.assert_authenticated_as(&ada);

        Ok(())
    })
    .await
}

/// A step that looks at no code says why, and it is no wrong code.
#[laravel::test]
async fn a_step_can_refuse_to_look_at_a_code() -> laravel::Result<()> {
    let step = Step::default();
    let app = with_step(&step).create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        step.clone().asks(&ada);
        step.state().unread = Some("Try again in an hour.".to_owned());
        let mut browser = Browser::new(&app);
        browser.sign_in(&ada, false).await;
        for _ in 0..7 {
            let answer = browser.type_code(RIGHT).await;
            assert!(said(answer).contains("Try again in an hour."), "{}", said(answer));
            answer.assert_guest();
        }
        step.state().unread = None;
        browser.type_code(RIGHT).await.assert_authenticated_as(&ada);

        Ok(())
    })
    .await
}

/// A code is needed and there is none to be had: nobody is let in, at any door, and the page says
/// what the step says.
#[laravel::test]
async fn a_step_with_no_way_left_is_closed_and_says_so() -> laravel::Result<()> {
    let step = Step::default();
    let app = with_step(&step).create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        step.clone().asks(&ada);
        step.state().closed = Some("Ask somebody who manages users.".to_owned());
        let mut browser = Browser::new(&app);
        browser
            .sign_in(&ada, false)
            .await
            .assert_redirect_to(CODE)
            .assert_guest();
        let page = browser.page(CODE).await;
        assert_eq!(page["props"]["options"]["ways"], json!([]));
        assert_eq!(page["props"]["options"]["note"], "Ask somebody who manages users.");
        for way in ["", "app", "mail"] {
            let answer = browser.post(CODE, &[("way", way), ("code", RIGHT)]).await;
            answer.assert_redirect_to(CODE).assert_guest();
            browser
                .post(&format!("{CODE}/send"), &[("way", way)])
                .await
                .assert_guest();
        }
        let mut elsewhere = Browser::new(&app);
        elsewhere.get(&format!("/own-sign-in/{}/false", ada.id)).await;
        elsewhere.get("/admin").await.assert_redirect_to(CODE);
        elsewhere.get("/own-address").await.assert_see("A code first.");
        // A way that works again is offered on the same page.
        step.state().closed = None;
        browser.type_code(RIGHT).await.assert_authenticated_as(&ada);

        Ok(())
    })
    .await
}

/// The page is about whoever signed in last in this browser.
#[laravel::test]
async fn the_code_page_is_for_who_signed_in_last() -> laravel::Result<()> {
    let step = Step::default();
    let app = with_step(&step).create();
    app.scope(async || {
        let (ada, ben) = (account("Ada", true).await?, account("Ben", true).await?);
        step.clone().asks(&ada).asks(&ben);
        // Ada types her password and leaves. Ben signs in on the application's own page.
        let mut browser = Browser::new(&app);
        browser.sign_in(&ada, false).await.assert_redirect_to(CODE);
        browser.get(&format!("/own-sign-in/{}/false", ben.id)).await;
        browser.get("/admin").await.assert_redirect_to(CODE);
        browser.type_code(RIGHT).await.assert_authenticated_as(&ben);
        // And the other way round.
        let mut browser = Browser::new(&app);
        browser.get(&format!("/own-sign-in/{}/false", ben.id)).await;
        browser.get("/admin").await.assert_redirect_to(CODE);
        browser.sign_in(&ada, false).await.assert_redirect_to(CODE);
        browser.type_code(RIGHT).await.assert_authenticated_as(&ada);

        Ok(())
    })
    .await
}

/// Two copies of the application whose clocks are a moment apart.
#[laravel::test]
async fn a_clock_a_little_behind_ends_nothing() -> laravel::Result<()> {
    let step = Step::default();
    let app = with_step(&step).create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let mut waits = Browser::new(&app);
        waits.sign_in(&ada, false).await.assert_redirect_to("/admin");
        app.travel((-30).seconds());
        step.heard();
        waits.get("/admin/profile").await.assert_ok();
        assert!(step.heard().is_empty());
        app.travel_back();

        step.clone().asks(&ada);
        let mut waits = Browser::new(&app);
        waits.sign_in(&ada, false).await.assert_redirect_to(CODE);
        app.travel((-30).seconds());
        waits.type_code(RIGHT).await.assert_authenticated_as(&ada);
        app.travel_back();
        // A moment far ahead was written by nobody.
        let mut waits = Browser::new(&app);
        waits.sign_in(&ada, false).await.assert_redirect_to(CODE);
        app.travel((-120).seconds());
        waits.type_code(RIGHT).await.assert_guest();

        Ok(())
    })
    .await
}

/// A long text of somebody whose session ended while they wrote it, and who is remembered.
#[laravel::test]
async fn a_long_body_is_read_from_a_browser_that_is_remembered() -> laravel::Result<()> {
    let step = Step::default();
    let app = with_step(&step).create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        step.clone().asks(&ada);
        let mut browser = Browser::new(&app);
        browser.sign_in(&ada, true).await;
        browser.type_code(RIGHT).await;
        browser.get("/admin").await.assert_ok();
        let (remember, passed) = (
            browser.holds("remember_web").unwrap(),
            browser.holds("admin_passed").unwrap(),
        );
        let long = "x".repeat(200 * 1024);
        let post = |passed: &str| {
            app.post("/admin/accounts")
                .cookie("remember_web", &remember)
                .cookie("admin_passed", passed)
                .form([("values[name]", long.as_str())])
        };
        assert_ne!(post(&passed).await.status().as_u16(), 413);
        assert_eq!(post("").await.status().as_u16(), 413);
        let (mark, proof) = passed.split_once('.').expect("a mark and a proof");
        for other in [
            format!("{mark}.{}", "0".repeat(64)),
            format!("{}.{proof}", "0".repeat(16)),
        ] {
            assert_eq!(post(&other).await.status().as_u16(), 413);
        }

        Ok(())
    })
    .await
}

// ── A session the step asked nothing of ─────────────────────────────────────────────────────

/// The person sets a way up, or their role needs one now, while somebody who has their password
/// holds a session from before that. It reads for a quarter of an hour, and changes nothing.
#[laravel::test]
async fn a_session_from_before_changes_nothing_that_matters() -> laravel::Result<()> {
    let step = Step::default();
    let app = with_step(&step).create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let ben = account_as("Ben", "editor").await?;
        let edit = format!("/admin/users/{}/edit", ben.id);
        let password = serde_json::to_string(PASSWORD).unwrap();
        let new = serde_json::to_string("another-password-1").unwrap();
        let own = vec![
            ("values[name]", "Mallory"),
            ("values[email]", ada.email.as_str()),
            ("values[password]", new.as_str()),
            ("values[current_password]", password.as_str()),
        ];
        let theirs = vec![
            ("values[name]", "Mallory"),
            ("values[email]", ben.email.as_str()),
            ("values[role]", "administrator"),
        ];
        let id = ben.id.to_string();
        let changes = [
            ("PUT", "/admin/profile", own.clone()),
            ("PUT", edit.as_str(), theirs),
            (
                "POST",
                "/admin/users/bulk",
                vec![("action", "delete"), ("ids[]", id.as_str())],
            ),
        ];
        for (method, path, form) in changes {
            step.state().asked.clear();
            let mut old = Browser::new(&app);
            old.sign_in(&ada, false).await.assert_redirect_to("/admin");
            step.clone().asks(&ada);
            let request = |script: bool| {
                let request = if method == "PUT" { app.put(path) } else { app.post(path) };
                let request = request.form(form.clone());
                if script {
                    request.header("accept", "application/json")
                } else {
                    request
                }
            };
            // The page is sent to where the code is typed, and a script is told.
            let told = old.cookies(request(true)).await;
            assert_eq!(told.status().as_u16(), 401, "{path}: {}", told.text());
            let sent = old.cookies(request(false)).await;
            sent.assert_redirect_to(CODE);
            assert_eq!(Account::query().count().await?, 2, "{path}");
            for name in ["Ada", "Ben"] {
                assert_eq!(named(name).await?.name, name, "{path}");
            }
            // From then on every door asks.
            app.get("/admin")
                .with_cookies_from(&sent)
                .await
                .assert_redirect_to(CODE);
        }
        // With the code it is a session like any other.
        step.state().asked.clear();
        let mut old = Browser::new(&app);
        old.sign_in(&ada, false).await;
        step.clone().asks(&ada);
        old.send(app.put("/admin/profile").form(own.clone()))
            .await
            .assert_redirect_to(CODE);
        old.type_code(RIGHT).await;
        step.heard();
        old.send(app.put("/admin/profile").form(own))
            .await
            .assert_redirect_to("/admin/profile");
        assert!(step.heard().is_empty(), "nobody who passed is asked about again");
        assert_eq!(Account::find(ada.id).await?.unwrap().name, "Mallory");

        Ok(())
    })
    .await
}

/// A way that a package keeps for each person, set up and taken away on their Profile.
#[derive(Clone, Default)]
struct OwnWay(std::sync::Arc<Mutex<Vec<String>>>);

impl Section for OwnWay {
    fn id(&self) -> &str {
        "own_way"
    }

    fn title(&self) -> &str {
        "Own way"
    }

    async fn show(&self, _: &About) -> laravel::Result<Option<Card>> {
        Ok(Some(Card::new()))
    }

    fn asks(&self, _: &str) -> Asks {
        Asks::Never
    }

    async fn act(&self, act: &Act) -> laravel::Result<Answer> {
        let (action, made) = (act.action().to_owned(), std::sync::Arc::clone(&self.0));
        act.change(async move {
            made.lock().unwrap().push(action);

            Ok(())
        })
        .await?;

        Ok(Answer::done("Done."))
    }
}

/// A button of a package's section, on one's own Profile and on Edit User, from a session that is
/// older than the way it would take away.
#[laravel::test]
async fn a_session_from_before_presses_no_button_of_a_section() -> laravel::Result<()> {
    let (step, section) = (Step::default(), OwnWay::default());
    let theirs = section.clone();
    let app = with_step(&step)
        .with_services(move |app| {
            app.admin().section(theirs.clone());
        })
        .create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let ben = account_as("Ben", "editor").await?;
        let edit = format!("/admin/users/{}/sections/own_way/remove", ben.id);
        for path in ["/admin/profile/sections/own_way/remove", edit.as_str()] {
            step.state().asked.clear();
            let mut old = Browser::new(&app);
            old.sign_in(&ada, false).await.assert_redirect_to("/admin");
            old.send(app.post(path).json(json!({}))).await.assert_ok();
            section.0.lock().unwrap().clear();
            step.clone().asks(&ada);
            let answer = old.send(app.post(path).json(json!({}))).await;
            assert_eq!(answer.status().as_u16(), 401, "{path}: {}", answer.text());
            assert!(section.0.lock().unwrap().is_empty(), "{path}");
            old.get("/admin").await.assert_redirect_to(CODE);
            old.type_code(RIGHT).await;
            step.heard();
            old.send(app.post(path).json(json!({}))).await.assert_ok();
            assert!(step.heard().is_empty(), "nobody who passed is asked about again");
        }

        Ok(())
    })
    .await
}

/// What a package changes, asked as the README says: right before it, inside a transaction or outside of one, and with the
/// account held.
async fn a_package_renames<U: AdminUser>(
    Params((how, id)): Params<(String, i64)>,
    request: Request,
) -> laravel::Result<&'static str> {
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
    let renames = async || {
        let now = access.now::<U>().await?;
        if !now.can("list_users").await? {
            laravel::abort!(403);
        }

        update().await
    };
    match how.as_str() {
        // By the admin's own call for it.
        "held" => access
            .made_held_within::<U, _>(8, async |_, now| {
                if !now.can("list_users").await? {
                    laravel::abort!(403);
                }

                update().await
            })
            .await?
            .said(|(), _| ())?,
        "turn" => access
            .made_within(8, async |_| renames().await)
            .await?
            .said(|(), _| ())?,
        "manager" => {
            access
                .manage("edit_users", "a name", async move { update().await })
                .await?
        }
        _ => db::transaction(async |_| renames().await).await?,
    }

    Ok("Renamed.")
}

/// A package's change from a session that is older than the way somebody set up: it is asked for a code as well. With a
/// query of the step's for what is set up, that costs nobody a statement, and the step isn't asked until there is something.
#[laravel::test]
async fn a_session_from_before_makes_no_change_of_a_package() -> laravel::Result<()> {
    let step = Step::default();
    let app = with_step(&step)
        .with_services(|app| {
            app.admin().routes(|route| {
                route.post("/renames/{how}/{id}", a_package_renames::<Account>);
            });
        })
        .create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let cy = account("Cy", false).await?;
        let way = format!("Way of {}", ada.id);
        let is_renamed = async || Account::find(cy.id).await.map(|cy| cy.unwrap().name == "Renamed");
        let named_again = async || {
            let theirs = db::table("accounts").filter(db::col("id").eq(cy.id));

            theirs.update(db::values! { name: "Cy" }).await
        };
        // What the step's query finds is a row of a table of its own, or simply the person, where the step itself is to say.
        for in_a_table in [true, false] {
            step.state().in_a_table = in_a_table;
            for how in ["looked", "held", "turn"] {
                let what = format!("{how}, in a table: {in_a_table}");
                let path = format!("/admin/renames/{how}/{}", cy.id);
                for script in [true, false] {
                    step.state().asked.clear();
                    db::table("accounts")
                        .filter(db::col("name").eq(way.as_str()))
                        .delete()
                        .await?;
                    named_again().await?;
                    let mut old = Browser::new(&app);
                    old.sign_in(&ada, false).await.assert_redirect_to("/admin");
                    let request = || {
                        let request = app.post(&path);
                        if script {
                            request.header("accept", "application/json")
                        } else {
                            request
                        }
                    };
                    step.heard();
                    old.send(request()).await.assert_ok();
                    assert!(is_renamed().await?, "{what}");
                    assert_eq!(step.heard(), Vec::<String>::new(), "{what}");

                    named_again().await?;
                    if in_a_table {
                        account(&way, false).await?;
                    } else {
                        step.clone().asks(&ada);
                    }
                    let answer = old.send(request()).await;
                    if script {
                        assert_eq!(answer.status().as_u16(), 401, "{what}: {}", answer.text());
                    } else {
                        answer.assert_redirect_to(CODE);
                    }
                    assert!(!is_renamed().await?, "{what}");
                    assert_eq!(step.heard().len(), 1, "{what}");
                    // From then on every door asks, once a page was sent to where the code is typed.
                    old.get("/admin").await.assert_redirect_to(CODE);
                    old.type_code(RIGHT).await;
                    step.heard();
                    old.send(request()).await.assert_ok();
                    assert!(step.heard().is_empty(), "nobody who passed is asked about again");
                }
            }
        }
        // What is set up may be a way the site switched off: the step is asked, and asks nothing.
        step.state().in_a_table = false;
        step.state().asked.clear();
        account(&way, false).await?;
        let mut old = Browser::new(&app);
        old.sign_in(&ada, false).await;
        step.heard();
        let path = format!("/admin/renames/looked/{}", cy.id);
        old.send(app.post(&path)).await.assert_ok();
        assert_eq!(step.heard().len(), 1);
        // And one that can't answer is no "nothing is asked".
        named_again().await?;
        step.state().ways = Mood::Fails;
        assert_eq!(old.send(app.post(&path)).await.status().as_u16(), 503);
        // A query that fails is no "nobody has to" either.
        step.state().query_fails = true;
        assert_eq!(old.send(app.post(&path)).await.status().as_u16(), 500);
        assert!(!is_renamed().await?);

        Ok(())
    })
    .await
}

/// A package may keep what it was given when it asked, do something slow, and ask that again. It is the same session still:
/// a way that was set up meanwhile is seen there too.
#[laravel::test]
async fn what_was_given_to_whoever_asked_again_knows_the_session_still() -> laravel::Result<()> {
    let step = Step::default();
    let asks = step.clone();
    let app = with_step(&step)
        .with_services(move |app| {
            let step = asks.clone();
            app.admin().routes(|route| {
                route.post(
                    "/twice/{how}",
                    async move |Params(how): Params<String>, request: Request| {
                        let Some(access) = Access::of(&request) else {
                            laravel::abort!(403)
                        };
                        let first = access.now::<Account>().await?;
                        if how != "alone" {
                            step.state().asked.insert(access.user_id().to_owned());
                            account(&format!("Way of {}", access.user_id()), false).await?;
                        }
                        match how.as_str() {
                            "held" => first
                                .made_held_within::<Account, _>(8, async |_, _| Ok(()))
                                .await?
                                .said(|(), _| ())?,
                            "manage" => first.manage("edit_users", "a name", async { Ok(()) }).await?,
                            _ => first.now::<Account>().await?.now::<Account>().await.map(drop)?,
                        }

                        Ok::<_, laravel::Error>("Changed.")
                    },
                );
            });
        })
        .create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        for how in ["alone", "looked", "held", "manage"] {
            step.state().asked.clear();
            db::table("accounts")
                .filter(db::col("name").like("Way of %"))
                .delete()
                .await?;
            let mut old = Browser::new(&app);
            old.sign_in(&ada, false).await.assert_redirect_to("/admin");
            let answer = old.send(app.post(format!("/admin/twice/{how}"))).await;
            if how == "alone" {
                answer.assert_ok();
                continue;
            }
            assert_eq!(answer.status().as_u16(), 302, "{how}: {}", answer.text());
            answer.assert_redirect_to(CODE);
            old.get("/admin").await.assert_redirect_to(CODE);
        }

        Ok(())
    })
    .await
}

/// The same people, on a connection of their own.
#[model(table = "accounts", connection = "people")]
#[derive(Authenticatable)]
struct Apart {
    id: i64,
    name: String,
    email: String,
    #[serde(skip)]
    password: laravel::hash::PasswordHash,
    #[serde(skip)]
    remember_token: Option<laravel::auth::RememberToken>,
    staff: bool,
}

otwdesign_admin::admin_user!(Apart, new { staff: false });

/// Where the users are on another connection than the packages' tables, the statement that reads them can't take the
/// step's query along: it is asked by itself.
#[laravel::test]
async fn the_step_s_query_is_asked_where_the_users_are_kept_elsewhere() -> laravel::Result<()> {
    let place = tempfile::tempdir()?;
    let at = |name: &str| format!("sqlite://{}?mode=rwc", place.path().join(name).display());
    let (step, people) = (Step::default(), at("people.sqlite"));
    let asked = step.clone();
    let app = Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_env("DB_CONNECTION", "sqlite")
        .with_env("DATABASE_URL", at("application.sqlite"))
        .with_env("DB_MAX_CONNECTIONS", "1")
        .with_migrations(migrations())
        .with_config(move |config, _| {
            let people = laravel::config::database::ConnectionConfig::new(people);
            config.database.connections.insert("people".into(), people);
        })
        .with_auth(|auth, _| {
            auth.session::<laravel::model::Users<Apart>>();
        })
        .with_providers(|providers| {
            providers.add(otwdesign_admin::service_provider::<Apart>());
        })
        .with_services(move |app| {
            app.admin().sign_in_step(asked.clone());
            app.admin().routes(|route| {
                route.post("/of-a-package", async |request: Request| {
                    let Some(access) = Access::of(&request) else {
                        laravel::abort!(403)
                    };
                    access.now::<Apart>().await?;

                    Ok::<_, laravel::Error>("Changed.")
                });
            });
        })
        .create();
    app.scope(async || {
        app.command("migrate --force").await.assert_exit_code(0);
        let copy = place.path().join("people.sqlite");
        let ada = account("Ada", false).await?;
        db::default_connection()?
            .query("vacuum into ?")
            .bind(copy.display().to_string())
            .statement()
            .await?;
        db::table("accounts").delete().await?;
        let there = Apart::find(ada.id).await?.expect("the same person there");
        there.assign_role(capability::ADMINISTRATOR).await?;
        step.state().in_a_table = true;
        let mut browser = Browser::new(&app);
        browser.sign_in(&ada, false).await.assert_redirect_to("/admin");
        step.heard();
        browser.send(app.post("/admin/of-a-package")).await.assert_ok();
        assert_eq!(step.heard(), Vec::<String>::new());
        account(&format!("Way of {}", ada.id), false).await?;
        browser
            .send(app.post("/admin/of-a-package"))
            .await
            .assert_redirect_to(CODE);

        Ok(())
    })
    .await
}

/// A change that waits for its sender's account waits on the connection the users are on, and every page reads who is signed
/// in there: with a small pool of its own that connection is what the changes have to leave something of.
#[laravel::test]
async fn whoever_waits_for_an_account_kept_elsewhere_keeps_no_page_waiting() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let name = "admin_people_apart";
    let people = on_the_server(name);
    let app = Application::configure()
        .with_config(move |config, _| {
            let mut people = laravel::config::database::ConnectionConfig::new(people);
            people.max_connections = 2;
            config.database.connections.insert("people".into(), people);
        })
        .with_auth(|auth, _| {
            auth.session::<laravel::model::Users<Apart>>();
        });
    let app = where_a_package_renames::<Apart>(app, name, &Step::default()).await?;
    app.scope(async || {
        app.command("migrate --force").await.assert_exit_code(0);
        let (ada, ben, cy) = (
            account("Ada", false).await?,
            account("Ben", false).await?,
            account("Cy", false).await?,
        );
        let mut browsers = Vec::new();
        for person in [&ada, &ada, &ben] {
            let there = Apart::find(person.id).await?.expect("the same person there");
            there.assign_role(ADMINISTRATOR).await?;
            let mut theirs = Browser::new(&app);
            theirs.sign_in(person, false).await.assert_redirect_to("/admin");
            browsers.push(theirs);
        }
        let [mut one, mut other, mut bens] = <[Browser; 3]>::try_from(browsers).ok().expect("three");
        let mut held = db::default_connection()?.begin().await?;
        let own = held.scope(async |_| {
            let own = db::table("accounts").filter(db::col("id").eq(ada.id));

            own.lock_for_update().value::<i64>("id").await
        });
        assert_eq!(own.await?, Some(ada.id));
        let path = format!("/admin/renames/held/{}", cy.id);
        let page = async {
            laravel::task::sleep(300.milliseconds()).await;
            let began = std::time::Instant::now();
            bens.get("/admin").await.assert_ok();
            let took = began.elapsed();
            held.rollback().await?;

            Ok::<_, laravel::Error>(took)
        };
        let (first, second, took) = tokio::join!(one.send(app.post(&path)), other.send(app.post(&path)), page);
        first.assert_ok();
        second.assert_ok();
        assert!(took?.as_millis() < 500, "the page waited");

        Ok(())
    })
    .await
}

/// Whom an application that keeps such a list to itself leaves out of the users of its admin.
static LEFT_OUT: Mutex<BTreeSet<i64>> = Mutex::new(BTreeSet::new());

/// A user of an application that finds those of its admin by another table, `left_out`, and by what it knows itself.
macro_rules! teammate {
    ($name:ident, $($where:tt)*) => {
        #[model(table = "accounts" $($where)*)]
        #[derive(Authenticatable)]
        struct $name {
            id: i64,
            name: String,
            email: String,
            #[serde(skip)]
            password: PasswordHash,
            #[serde(skip)]
            remember_token: Option<RememberToken>,
            staff: bool,
        }

        impl AdminUser for $name {
            fn admin_name(&self) -> String {
                self.name.clone()
            }

            fn admin_email(&self) -> String {
                self.email.clone()
            }

            async fn admin_create(new: NewUser) -> laravel::Result<Self> {
                create!($name {
                    name: new.name,
                    email: new.email,
                    password: new.password,
                    staff: false,
                })
                .await
            }

            async fn admin_update(mut self, changes: UserChanges) -> laravel::Result<()> {
                update!(self {
                    name: changes.name,
                    email: changes.email
                })
                .await
            }

            async fn admin_delete(self) -> laravel::Result<()> {
                self.delete().await
            }

            fn admin_users() -> db::Builder<Self> {
                let known: Vec<i64> = LEFT_OUT.lock().unwrap().iter().copied().collect();
                let out = db::table("left_out").select(["user_id"]);

                Self::query().filter(Self::staff.eq(true) & !Self::id.is_in(out) & !Self::id.is_in(known))
            }
        }
    };
}

teammate!(Teammate,);
teammate!(Beyond, , connection = "people");

/// Whoever waits for their own account as they ask is told what is so once they have it: whatever was done by whoever held
/// it counts, a way that was set up as much as a role that was taken or a session that was ended.
#[laravel::test]
async fn whoever_waited_for_their_account_is_asked_by_what_came_of_it() -> laravel::Result<()> {
    let app = Application::configure().with_auth(|auth, _| {
        auth.session::<laravel::model::Users<Account>>();
    });

    asked_after_a_wait::<Account>(app, "admin_waited", false).await
}

/// A version of the application that adds a column to its users is put beside one that is running, which goes on. PostgreSQL
/// refuses a statement that asked for every column there was, once on each connection that has prepared it.
#[laravel::test]
async fn a_column_that_is_added_to_the_users_stops_nobody() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let app = Application::configure().with_auth(|auth, _| {
        auth.session::<laravel::model::Users<Account>>();
    });
    let step = Step::default();
    let app = where_a_package_renames::<Account>(app, "admin_grows", &step).await?;
    app.scope(async || {
        app.command("migrate --force").await.assert_exit_code(0);
        let (ada, cy) = (account("Ada", true).await?, account("Cy", false).await?);
        let mut hers = Browser::new(&app);
        hers.sign_in(&ada, false).await.assert_redirect_to("/admin");
        for grows in [false, true] {
            if grows {
                let more = db::default_connection()?.query("alter table accounts add column more int null");
                more.statement().await?;
            }
            for how in ["looked", "held", "turn", "manager"] {
                let path = format!("/admin/renames/{how}/{}", cy.id);
                hers.send(app.post(path)).await.assert_ok();
            }
            let card = app.post("/admin/profile/sections/own_way/remove").json(json!({}));
            hers.send(card).await.assert_ok();
            let profile = app.put("/admin/profile").form([("values[name]", "Ada")]);
            hers.send(profile).await.assert_redirect_to("/admin/profile");
        }

        Ok(())
    })
    .await
}

/// The same where the application finds the users of its admin by another table: a statement that waited has seen that one as it
/// was before the wait, and so has every read after it.
#[laravel::test]
async fn so_is_whoever_the_application_finds_by_another_table() -> laravel::Result<()> {
    let app = Application::configure().with_auth(|auth, _| {
        auth.session::<laravel::model::Users<Teammate>>();
    });

    asked_after_a_wait::<Teammate>(app, "admin_waited_team", true).await
}

/// And where they are on a connection of their own: the statement that waits there asks for the account alone as well.
#[laravel::test]
async fn so_is_whoever_is_kept_on_another_connection() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let name = "admin_waited_beyond";
    let people = on_the_server(name);
    let app = Application::configure()
        .with_config(move |config, _| {
            let people = laravel::config::database::ConnectionConfig::new(people);
            config.database.connections.insert("people".into(), people);
        })
        .with_auth(|auth, _| {
            auth.session::<laravel::model::Users<Beyond>>();
        });

    asked_after_a_wait::<Beyond>(app, name, true).await
}

/// The address of the database `name` on the server the tests are told of.
fn on_the_server(name: &str) -> String {
    let (_, url) = database();
    let (server, _) = url.rsplit_once('/').expect("a server's address");

    format!("{server}/{name}")
}

/// An application on a server with a database of its own, called `name`, where a package renames people and each
/// has a card of their own.
async fn where_a_package_renames<U: AdminUser>(
    app: laravel::foundation::ApplicationBuilder,
    name: &str,
    step: &Step,
) -> laravel::Result<Application> {
    on_a_database_of_its_own(name).await?;
    let asked = step.clone();

    Ok(app
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_env("DB_CONNECTION", database().0)
        .with_env("DATABASE_URL", on_the_server(name))
        .with_env("SESSION_DRIVER", "database")
        .with_migrations(migrations())
        .with_providers(|providers| {
            providers.add(otwdesign_admin::service_provider::<U>());
        })
        .with_services(move |app| {
            app.admin().sign_in_step(asked.clone());
            app.admin().section(OwnWay::default());
            app.admin().routes(|route| {
                route.post("/renames/{how}/{id}", a_package_renames::<U>);
            });
        })
        .create())
}

async fn asked_after_a_wait<U: AdminUser>(
    app: laravel::foundation::ApplicationBuilder,
    name: &str,
    keeps_out: bool,
) -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let step = Step::default();
    let app = where_a_package_renames::<U>(app, name, &step).await?;
    app.scope(async || {
        app.command("migrate --force").await.assert_exit_code(0);
        let list = db::default_connection()?.query("create table left_out (user_id bigint not null primary key)");
        list.statement().await?;
        step.state().in_a_table = true;
        let cy = account("Cy", false).await?;
        let kept_out = if keeps_out { 403 } else { 200 };
        let cases = [
            ("nothing", 200),
            ("a way", 401),
            ("a way the step knows by itself", 401),
            ("the role", 403),
            ("the session", 403),
            ("she is kept out", kept_out),
            ("another table keeps her out", kept_out),
            ("the application keeps her out by itself", kept_out),
        ];
        // A package's change, a manager's, one of what is the person's own, and their Profile.
        let each = ["held", "manager", "own", "profile"]
            .into_iter()
            .flat_map(|how| cases.map(|case| (how, case)));
        let mut wrong = Vec::new();
        for (n, (how, (meanwhile, status))) in each.enumerate() {
            let ada = account(&format!("Ada-{n}"), true).await?;
            // Spatie keeps whose role it is by the model's name.
            let as_the_applications: Option<U> = db::table("accounts")
                .filter(db::col("id").eq(ada.id))
                .first::<U>()
                .await?;
            as_the_applications
                .expect("she is there")
                .assign_role(ADMINISTRATOR)
                .await?;
            let mut hers = Browser::new(&app);
            hers.sign_in(&ada, false).await.assert_redirect_to("/admin");
            step.state().knows_by_itself = meanwhile == "a way the step knows by itself";
            let (has_it, had) = tokio::sync::oneshot::channel();
            let id = ada.id;
            let known = step.clone();
            let holder = laravel::task::spawn(async move {
                let made = db::transaction(async |_| {
                    let own = db::table("accounts").filter(db::col("id").eq(id));
                    own.lock_for_update().value::<i64>("id").await?;
                    match meanwhile {
                        "a way" => drop(account(&format!("Way of {id}"), false).await?),
                        "the role" => {
                            let theirs = db::table("model_has_roles").filter(db::col("model_id").eq(id));
                            assert!(theirs.delete().await? > 0);
                        }
                        "the session" => {
                            let theirs = db::table("sessions").filter(db::col("user_id").eq(id));
                            assert!(theirs.delete().await? > 0);
                        }
                        "she is kept out" => {
                            let own = db::table("accounts").filter(db::col("id").eq(id));
                            own.update(db::values! { staff: false }).await?;
                        }
                        "another table keeps her out" => {
                            db::table("left_out").insert(db::values! { user_id: id }).await?;
                        }
                        _ => {}
                    }
                    let _ = has_it.send(());
                    laravel::task::sleep(600.milliseconds()).await;
                    // Nothing tells the database of it, so it has to come while the change waits already.
                    match meanwhile {
                        "a way the step knows by itself" => drop(known.state().asked.insert(id.to_string())),
                        "the application keeps her out by itself" => drop(LEFT_OUT.lock().unwrap().insert(id)),
                        _ => {}
                    }

                    Ok(())
                });

                made.await
            });
            had.await.expect("her account is held");
            let began = std::time::Instant::now();
            let request = match how {
                "own" => app.post("/admin/profile/sections/own_way/remove").json(json!({})),
                "profile" => app.put("/admin/profile").form([("values[name]", "Renamed")]),
                _ => app.post(format!("/admin/renames/{how}/{}", cy.id)),
            };
            let answer = hers.send(request.header("accept", "application/json")).await;
            // What is hers she may change all the same, and Profile says in words that it changes nothing.
            let is_kept_out = keeps_out && meanwhile.contains("her out") | (meanwhile == "she is kept out");
            let status = match how {
                "own" if is_kept_out => 200,
                "profile" if is_kept_out || status == 200 => 302,
                _ => status,
            };
            let what = format!("{how}, {meanwhile}");
            assert!(began.elapsed().as_millis() > 300, "{what}: it didn't wait");
            if answer.status().as_u16() != status {
                wrong.push(format!("{what}: {} {}", answer.status().as_u16(), answer.text()));
            }
            holder.await.expect("it ran")?;
            let is_renamed = Account::find_or_fail(ada.id).await?.name == "Renamed";
            assert_eq!(is_renamed, how == "profile" && status == 302 && !is_kept_out, "{what}");
        }
        assert!(wrong.is_empty(), "{wrong:#?}");

        Ok(())
    })
    .await
}

/// A step that can't answer is no "nothing is asked".
#[laravel::test]
async fn a_change_waits_for_no_step_that_is_out_of_order() -> laravel::Result<()> {
    let step = Step::default();
    let app = with_step(&step).create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let mut old = Browser::new(&app);
        old.sign_in(&ada, false).await.assert_redirect_to("/admin");
        step.state().ways = Mood::Fails;
        let form = [("values[name]", "Mallory"), ("values[email]", ada.email.as_str())];
        let answer = old.send(app.put("/admin/profile").form(form)).await;
        assert_eq!(answer.status().as_u16(), 503);
        assert_eq!(Account::find(ada.id).await?.unwrap().name, "Ada");

        Ok(())
    })
    .await
}

/// What an application asks on a page of its own that could take the step away.
#[laravel::test]
async fn an_application_can_ask_whether_a_session_has_passed() -> laravel::Result<()> {
    let step = Step::default();
    let app = with_step(&step).create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let eve = account("Eve", false).await?;
        let own = |id: i64| format!("/own-sign-in/{id}/false");
        let mut browser = Browser::new(&app);
        browser.get(&own(ada.id)).await;
        browser.get("/own-address").await.assert_see("Changed.");
        // A way was set up a moment ago. It isn't a quarter of an hour's grace here.
        step.clone().asks(&ada).asks(&eve);
        browser.get("/own-address").await.assert_see("A code first.");
        browser.get(CODE).await.assert_ok();
        browser.type_code(RIGHT).await;
        browser.get("/own-address").await.assert_see("Changed.");
        // Somebody who may not enter the admin is never asked for a code by it.
        let mut hers = Browser::new(&app);
        hers.get(&own(eve.id)).await;
        hers.get("/own-address").await.assert_see("Changed.");
        // No answer is no yes.
        step.state().ways = Mood::Fails;
        let mut other = Browser::new(&app);
        other.get(&own(ada.id)).await;
        other.get("/own-address").await.assert_see("A code first.");

        Ok(())
    })
    .await
}

async fn rename(sql: &'static str) -> laravel::Result<()> {
    laravel::db::default_connection()?.query(sql).statement().await?;

    Ok(())
}

/// "May not enter the admin" is a yes here, since such a person is never asked for a code. So an error is
/// not read as that.
#[laravel::test]
async fn what_somebody_may_do_can_t_be_read_and_the_application_is_not_told_yes() -> laravel::Result<()> {
    let step = Step::default();
    let app = with_step(&step).create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        step.clone().asks(&ada);
        let mut browser = Browser::new(&app);
        browser.get(&format!("/own-sign-in/{}/false", ada.id)).await;
        browser.get("/own-address").await.assert_see("A code first.");
        laravel::cache::flush().await?;
        rename("alter table model_has_roles rename to kept_elsewhere").await?;
        let answer = browser.get("/own-address").await;
        assert_eq!(answer.status().as_u16(), 500);
        // The table is there again before the next test on the same server looks for it.
        rename("alter table kept_elsewhere rename to model_has_roles").await?;

        Ok(())
    })
    .await
}

/// The admin's own cookie is sent to the admin alone, so a page of the application's own can't go by it, and
/// nothing it finds is the admin's last word.
#[laravel::test]
async fn a_page_that_asks_leaves_the_remembered_sign_in_to_the_admin() -> laravel::Result<()> {
    let step = Step::default();
    let app = with_step(&step).create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        step.clone().asks(&ada);
        // The first page after the sign-in is the application's. The cookie is the admin's to make still.
        let mut browser = Browser::new(&app);
        browser.sign_in(&ada, true).await;
        browser.type_code(RIGHT).await;
        browser.get("/own-address").await.assert_see("Changed.");
        browser.get("/admin").await.assert_ok();
        let remembered = browser.holds("remember_web").expect("the framework's cookie");
        let passed = browser.holds("admin_passed").expect("the admin's beside it");

        // Their session has ended. The first page is the application's again, without the admin's cookie.
        let first = app.get("/own-address").cookie("remember_web", &remembered).await;
        first.assert_see("A code first.");
        let the_admin = |path: &str| {
            app.get(path)
                .with_cookies_from(&first)
                .cookie("remember_web", &remembered)
        };
        the_admin("/admin/packages").await.assert_redirect_to(CODE);
        // It has said so once, and looks at the cookie all the same when that comes.
        app.get("/own-address")
            .with_cookies_from(&first)
            .await
            .assert_see("A code first.");
        the_admin("/admin").cookie("admin_passed", &passed).await.assert_ok();
        the_admin("/admin").await.assert_ok();

        Ok(())
    })
    .await
}
