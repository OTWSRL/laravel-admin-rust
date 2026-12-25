//! The step after the password that a package adds: who is asked for a code, where, how often,
//! and that nobody gets past a door of the admin's without one.

mod common;
#[path = "common/step.rs"]
mod step;

use std::sync::Mutex;

use common::*;
use laravel::auth::events::LoggedIn;
use laravel::event::Event;
use laravel::model::update;
use laravel::testing::TestRequest;
use laravel::testing::prelude::*;
use laravel::time::ToSpan;
use otwdesign_admin::{Person, RegistersAdmin, SignInStep, Visit, Ways};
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
        browser.get("/admin").await.assert_ok();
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
        // Nor does a new sign-in begin, or send.
        let mut third = Browser::new(&app);
        let answer = third.sign_in(&ada, false).await;
        assert!(said(answer).contains("Too many wrong codes"));
        answer.assert_redirect_to("/admin/login").assert_guest();
        assert_eq!(step.heard(), ["ways at sign-in"]);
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
        async fn check(&self, _: &Person, _: &str, _: &str) -> laravel::Result<bool> {
            Ok(true)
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
        assert_eq!(passed.len(), 64);
        step.heard();

        // A new session, from the two cookies.
        let back = |remember: &str, passed: &str| {
            app.get("/admin")
                .cookie("remember_web", remember)
                .cookie("admin_passed", passed)
        };
        let answer = back(&remember, &passed).await;
        answer.assert_ok().assert_authenticated_as(&ada);
        assert!(step.heard().is_empty(), "the step was not even asked");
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
        assert!(browser.holds("admin_browser").is_none());

        step.state().remember_days = 30;
        let mut browser = Browser::new(&app);
        browser.sign_in(&ada, false).await;
        assert_eq!(browser.page(CODE).await["props"]["options"]["days"], 30);
        browser.post(CODE, &ticked).await.assert_authenticated_as(&ada);
        let value = browser.holds("admin_browser").expect("the browser's cookie");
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
        for odd in ["", "short", &"é".repeat(20), &"-".repeat(40)] {
            let form = [("email", ada.email.as_str()), ("password", PASSWORD)];
            app.post("/admin/login")
                .cookie("admin_browser", odd)
                .form(form)
                .await
                .assert_redirect_to(CODE);
        }

        // A step that can't remember doesn't keep out who passed.
        step.state().remember = Mood::Fails;
        let mut browser = Browser::new(&app);
        browser.sign_in(&ada, false).await;
        browser.post(CODE, &ticked).await.assert_authenticated_as(&ada);
        assert!(browser.holds("admin_browser").is_none());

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
