//! A page of the admin's stays as it is, with what was typed, when a change comes from it while nobody is let in any more:
//! the session is over, or a code is asked for first. Whatever can't say so to whoever is there is sent to where it is done.

mod common;
#[path = "common/step.rs"]
mod step;

use common::*;
use laravel::db;
use laravel::prelude::{Params, Request};
use laravel::testing::prelude::*;
use laravel::testing::{TestRequest, TestResponse};
use otwdesign_admin::{Access, RegistersAdmin};
use serde_json::json;
use step::*;

/// What sends a change.
#[derive(Debug, Clone, Copy, PartialEq)]
enum By {
    /// A page that runs the script which is served now.
    Page,
    /// One that was opened before an update.
    OldPage,
    /// One whose script says nothing of its version.
    PageOfNoVersion,
    /// The admin's own buttons, and a program.
    Script,
    /// A form of no script's.
    Form,
}

impl By {
    async fn asks(self, app: &Application, request: TestRequest) -> TestRequest {
        match self {
            Self::Page => request
                .header("x-inertia", "true")
                .header("x-inertia-version", admin_version(app).await),
            Self::OldPage => request
                .header("x-inertia", "true")
                .header("x-inertia-version", "/vendor/admin/app.js?id=of-the-release-before"),
            Self::PageOfNoVersion => request.header("x-inertia", "true"),
            Self::Script => request.header("accept", "application/json"),
            Self::Form => request,
        }
    }
}

/// What a page is told that stays as it is. The header names what comes first: `code` where that is all that is missing.
fn assert_stays(answer: &TestResponse, asks: Option<&str>, what: &str) {
    assert_eq!(answer.status().as_u16(), 401, "{what}: {}", answer.text());
    assert_eq!(answer.header("x-admin-asks"), asks.or(Some("sign-in")), "{what}");
    assert_eq!(answer.header("x-inertia"), None, "{what}: it is no page");
    assert_eq!(answer.header("x-inertia-location"), None, "{what}: nothing is loaded");
    assert_eq!(answer.header("location"), None, "{what}");
    assert_eq!(
        answer.json(),
        json!({ "message": "Unauthenticated.", "nothing_changed": true }),
        "{what}: nothing else is told"
    );
}

/// What a script is told, which is no word more than before.
fn assert_script_is_told(answer: &TestResponse, asks: Option<&str>, what: &str) {
    assert_eq!(answer.status().as_u16(), 401, "{what}: {}", answer.text());
    assert_eq!(answer.header("x-admin-asks"), asks, "{what}");
    let said = answer.json();
    assert!(said.get("nothing_changed").is_none(), "{what}: {said}");
}

/// The page is loaded anew, at `address`.
fn assert_sent_to(answer: &TestResponse, by: By, address: &str, what: &str) {
    if by == By::Form {
        answer.assert_redirect_to(address);
    } else {
        assert_eq!(answer.status().as_u16(), 409, "{what}: {}", answer.text());
        assert_eq!(answer.header("x-inertia-location"), Some(address), "{what}");
    }
    assert_eq!(answer.header("x-admin-asks"), None, "{what}");
}

const LOGIN: &str = "/admin/login";
const EVERYBODY: [By; 5] = [By::Page, By::OldPage, By::PageOfNoVersion, By::Script, By::Form];

/// Whatever changes something, from whom nobody is signed in with.
#[laravel::test(app = create)]
async fn a_change_from_an_open_page_is_told_that_the_session_is_over(app: Application) -> laravel::Result<()> {
    let ben = account("Ben", false).await?;
    let edit = format!("/admin/users/{}/edit", ben.id);
    let form = [("values[name]", "Mallory"), ("action", "delete")];
    let changes: [(&str, &str); 6] = [
        ("POST", "/admin/users"),
        ("PUT", &edit),
        ("POST", "/admin/users/bulk"),
        ("PUT", "/admin/profile"),
        ("POST", "/admin/confirm"),
        ("POST", "/admin/no-such-list"),
    ];
    for (method, path) in changes {
        for by in EVERYBODY {
            let what = format!("{by:?}, {method} {path}");
            let request = if method == "PUT" { app.put(path) } else { app.post(path) };
            let answer = by.asks(&app, request.form(form)).await.await;
            match by {
                By::Page => assert_stays(&answer, None, &what),
                By::Script => assert_script_is_told(&answer, None, &what),
                _ => assert_sent_to(&answer, by, LOGIN, &what),
            }
            // The way back after signing in is not to a change.
            assert!(answer.session("admin.intended").is_none(), "{what}");
        }
    }
    assert_eq!(Account::query().count().await?, 1);

    // A page that is asked for is a page: there is nothing typed in it.
    for path in ["/admin", "/admin/users", edit.as_str()] {
        for by in [By::Page, By::OldPage, By::Form] {
            let answer = by.asks(&app, app.get(path)).await.await;
            // An old one is loaded anew at its own address, and from there it is sent on.
            let next = if by == By::OldPage { path } else { LOGIN };
            assert_sent_to(&answer, by, next, &format!("{by:?}, GET {path}"));
        }
    }
    // Logging out is what they want, however the session stands.
    for by in [By::Page, By::OldPage] {
        let answer = by.asks(&app, app.post("/admin/logout")).await.await;
        assert_sent_to(&answer, by, LOGIN, &format!("{by:?}, Log Out"));
    }

    Ok(())
}

/// A long text is refused before it is read, and whoever wrote it hears why.
#[laravel::test]
async fn a_long_text_from_an_open_page_is_told_the_same_unread() -> laravel::Result<()> {
    let step = Step::default();
    let app = with_step(&step).create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        step.clone().asks(&ada);
        let long = "x".repeat(200 * 1024);
        let mut waits = Browser::new(&app);
        waits.get(&format!("/own-sign-in/{}/false", ada.id)).await;
        let nobody = Browser::new(&app);
        for (browser, asks) in [(&nobody, None), (&waits, Some("code"))] {
            for by in EVERYBODY {
                let what = format!("{by:?}, {asks:?}");
                let request = app.post("/admin/accounts").form([("values[name]", long.as_str())]);
                let answer = by.asks(&app, browser.cookies(request)).await.await;
                match by {
                    By::Page => assert_stays(&answer, asks, &what),
                    By::Script => assert_script_is_told(&answer, asks, &what),
                    _ => {
                        assert_eq!(answer.status().as_u16(), 413, "{what}");
                        assert_eq!(answer.header("x-admin-asks"), None, "{what}");
                    }
                }
            }
        }

        Ok(())
    })
    .await
}

/// Somebody whose session waits for a code from its start, and somebody of whom one is asked at the change itself.
#[laravel::test]
async fn a_change_from_an_open_page_is_told_that_a_code_is_missing() -> laravel::Result<()> {
    let step = Step::default();
    let app = with_step(&step).create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let ben = account("Ben", false).await?;
        let edit = format!("/admin/users/{}/edit", ben.id);
        let name = |name: &'static str| {
            [
                ("values[name]", name),
                ("values[email]", "ben@example.test"),
                ("values[password]", ""),
                ("values[role]", "_none"),
            ]
        };
        for at_the_change in [false, true] {
            for by in EVERYBODY {
                let what = format!("{by:?}, at the change: {at_the_change}");
                step.state().asked.clear();
                let mut browser = Browser::new(&app);
                if at_the_change {
                    // Let in before the way was set up: they read on, and the first change asks.
                    browser.sign_in(&ada, false).await.assert_redirect_to("/admin");
                    browser.post("/admin/confirm", &[("password", PASSWORD)]).await;
                    step.clone().asks(&ada);
                } else {
                    step.clone().asks(&ada);
                    browser.get(&format!("/own-sign-in/{}/false", ada.id)).await;
                }
                let request = app
                    .put(&edit)
                    .header("referer", format!("http://localhost{edit}"))
                    .form(name("Mallory"));
                let request = by.asks(&app, request).await;
                let answer = browser.send(request).await;
                match by {
                    By::Page => assert_stays(answer, Some("code"), &what),
                    By::Script => assert_script_is_told(answer, Some("code"), &what),
                    _ => assert_sent_to(answer, by, CODE, &what),
                }
                assert_eq!(named("Ben").await?.name, "Ben", "{what}");

                // A page that was left goes on where it stood. One that stays has every page of theirs ask for the code
                // now, so it is typed in another tab, and nobody has to be led back to the first.
                let is_left = !matches!(by, By::Page | By::Script);
                if !is_left {
                    browser.get("/admin").await.assert_redirect_to(CODE);
                }
                let after = if is_left { edit.as_str() } else { "/admin" };
                if at_the_change {
                    browser.type_code(RIGHT).await.assert_redirect_to(after);
                } else {
                    browser.type_code(RIGHT).await;
                    browser.post("/admin/confirm", &[("password", PASSWORD)]).await;
                }

                // The same press goes through then.
                if by == By::Page {
                    let again = by.asks(&app, app.put(&edit).form(name("Ben B."))).await;
                    browser.send(again).await.assert_redirect_to(&edit);
                    assert_eq!(named("Ben B.").await?.id, ben.id, "{what}");
                    let back = by.asks(&app, app.put(&edit).form(name("Ben"))).await;
                    browser.send(back).await.assert_redirect_to(&edit);
                }
            }
        }

        Ok(())
    })
    .await
}

/// Two changes one after another, where a way is set up between them: the first is kept, and the second asks for a code.
/// `alone`, there is no first, and `swallowed`, what the second came to is not said.
async fn one_and_another(
    step: Step,
    Params((id, how)): Params<(i64, String)>,
    request: Request,
) -> laravel::Result<&'static str> {
    let Some(access) = Access::of(&request) else {
        laravel::abort!(403)
    };
    let renames = async |name: &'static str| {
        access
            .made_within(8, async |_| {
                access.now::<Account>().await?;
                let theirs = db::table("accounts").filter(db::col("id").eq(id));

                theirs.update(db::values! { name: name }).await.map(drop)
            })
            .await?
            .said(|(), _| ())
    };
    if !how.contains("alone") {
        renames("The first").await?;
    }
    step.state().asked.insert(access.user_id().to_owned());
    match renames("The second").await {
        Err(_) if how.contains("swallowed") => Ok("As far as it came."),
        answer => answer.map(|()| "Both were renamed."),
    }
}

/// What a page that stays is told has to be so: nothing was changed.
#[laravel::test]
async fn a_change_that_is_done_in_part_is_not_told_as_undone() -> laravel::Result<()> {
    let step = Step::default();
    let asks = step.clone();
    let app = with_step(&step)
        .with_services(move |app| {
            let step = asks.clone();
            app.admin().routes(|route| {
                route.post("/one-and-another/{id}/{how}", async move |params, request| {
                    one_and_another(step.clone(), params, request).await
                });
            });
        })
        .create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let cy = account("Cy", false).await?;
        for (how, named) in [
            ("alone", "Cy"),
            ("alone-swallowed", "Cy"),
            ("told", "The first"),
            ("swallowed", "The first"),
        ] {
            for by in EVERYBODY {
                let what = format!("{by:?}, {how}");
                step.state().asked.clear();
                db::table("accounts")
                    .filter(db::col("id").eq(cy.id))
                    .update(db::values! { name: "Cy" })
                    .await?;
                let mut browser = Browser::new(&app);
                browser.sign_in(&ada, false).await.assert_redirect_to("/admin");
                let request = app.post(format!("/admin/one-and-another/{}/{how}", cy.id));
                let answer = browser.send(by.asks(&app, request).await).await;
                match (by, how) {
                    (By::Page, "alone") => assert_stays(answer, Some("code"), &what),
                    (By::Script, "swallowed" | "alone-swallowed") => {
                        assert_eq!(answer.text(), "As far as it came.", "{what}");
                        assert_eq!(answer.header("x-admin-asks"), None, "{what}");
                    }
                    (By::Script, _) => assert_script_is_told(answer, Some("code"), &what),
                    _ => assert_sent_to(answer, by, CODE, &what),
                }
                assert_eq!(Account::find(cy.id).await?.unwrap().name, named, "{what}");
                browser.get("/admin").await.assert_redirect_to(CODE);
            }
        }

        Ok(())
    })
    .await
}

/// The words of a change that ran into a limit are for a page that can read them, too: see `tests/stays.rs`.
#[laravel::test(app = create)]
async fn a_page_from_before_an_update_is_told_nothing_it_can_not_read(app: Application) -> laravel::Result<()> {
    account("Ada", true).await?;
    let session = enter(&app, "Ada").await;
    let gone = "/admin/users/987654/edit";
    for by in EVERYBODY {
        let request = app
            .put(gone)
            .with_cookies_from(&session)
            .form([("values[name]", "Mallory"), ("values[email]", "m@example.test")]);
        let answer = by.asks(&app, request).await.await;
        assert_eq!(answer.status().as_u16(), 404, "{by:?}");
        let is_said = answer.text().contains("nothing_changed");
        assert_eq!(
            is_said,
            matches!(by, By::Page | By::Script),
            "{by:?}: {}",
            answer.text()
        );
        if matches!(by, By::OldPage | By::PageOfNoVersion) {
            assert_eq!(
                answer.json()["component"],
                "Error",
                "{by:?}: it is a page that any script draws"
            );
        }
    }

    Ok(())
}
