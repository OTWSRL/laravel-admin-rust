//! What the admin says to the step after the password about a password that a mailed link set.

mod common;
#[path = "common/post.rs"]
mod post;
#[path = "common/step.rs"]
mod step;

use common::*;
use laravel::auth::Passwords;
use laravel::auth::events::PasswordReset;
use laravel::db;
use laravel::hash::{self, Password};
use laravel::model::update;
use laravel::testing::prelude::*;
use laravel::time::ToSpan;
use otwdesign_admin::by_mail;
use post::{Post, link_for, set, with_post};
use serde_json::json;
use step::{Browser, CODE, RIGHT, Step, with_step};

const ANOTHER: &str = "another password";

/// A step that asks the admin where a password came from, and an application with it and `post`.
fn host(post: &Post) -> (Step, Application) {
    let step = Step::default();
    step.state().asks_where_from = true;

    (step.clone(), with_post(with_step(&step), post).create())
}

/// A page of the application's own that sets Ada's password as the framework has it done: with the
/// token of the mail its `Passwords` sent.
async fn own_reset(passwords: Passwords<Account>) -> laravel::Result<&'static str> {
    let mailed = std::sync::Mutex::new(String::new());
    passwords
        .send_reset_link_with("ada@example.test", async |_, token| {
            *mailed.lock().unwrap() = token;
            Ok(())
        })
        .await?;
    let token = mailed.into_inner().unwrap();
    passwords
        .reset("ada@example.test", &token, &Password::from(ANOTHER.to_owned()))
        .await?;

    Ok("Set.")
}

/// Ada's password is set by a link.
async fn reset(app: &Application, post: &Post) {
    // Past the wait after an earlier one.
    app.travel(8 * 24.hours());
    let secret = link_for(app, post, "ada@example.test").await.secret();
    set(app, &secret, ANOTHER).await.assert_ok();
    post.letter().await;
}

/// What the step is told at a sign-in with `password`: about each question it was asked, by a
/// browser that types no code.
async fn told(app: &Application, step: &Step, password: &str) -> Vec<bool> {
    let mut browser = Browser::new(app);
    step.state().came_by_mail.clear();
    browser
        .post("/admin/login", &[("email", "ada@example.test"), ("password", password)])
        .await;
    // What a sign-in notes is noted beside its answer.
    laravel::task::sleep(150.milliseconds()).await;

    std::mem::take(&mut step.state().came_by_mail)
}

/// Signs Ada in all the way.
async fn through(app: &Application, password: &str) {
    let mut browser = Browser::new(app);
    browser
        .post("/admin/login", &[("email", "ada@example.test"), ("password", password)])
        .await
        .assert_redirect_to(CODE);
    browser.type_code(RIGHT).await.assert_redirect_to("/admin");
    browser.get("/admin").await.assert_ok();
    laravel::task::sleep(150.milliseconds()).await;
}

#[laravel::test]
async fn the_step_is_told_until_somebody_passes_it() -> laravel::Result<()> {
    let post = Post::default();
    let (step, app) = host(&post);
    app.scope(async || {
        let ada = account("Ada", true).await?;
        step.clone().asks(&ada);
        assert_eq!(told(&app, &step, PASSWORD).await, [false]);

        reset(&app, &post).await;
        // The password alone ends nothing, nor does a wrong code, however often.
        for _ in 0..2 {
            assert_eq!(told(&app, &step, ANOTHER).await, [true]);
        }
        let mut browser = Browser::new(&app);
        browser
            .post("/admin/login", &[("email", "ada@example.test"), ("password", ANOTHER)])
            .await;
        browser.type_code("000000").await;
        browser.get(CODE).await.assert_ok();
        laravel::task::sleep(150.milliseconds()).await;
        assert_eq!(told(&app, &step, ANOTHER).await, [true]);

        through(&app, ANOTHER).await;
        assert_eq!(told(&app, &step, ANOTHER).await, [false]);

        // And from the next link on again.
        reset(&app, &post).await;
        assert_eq!(told(&app, &step, ANOTHER).await, [true]);

        Ok(())
    })
    .await
}

#[laravel::test]
async fn whom_the_step_asks_nothing_signs_in_all_the_way_with_the_password() -> laravel::Result<()> {
    let post = Post::default();
    let (step, app) = host(&post);
    app.scope(async || {
        account("Ada", true).await?;
        reset(&app, &post).await;
        assert_eq!(told(&app, &step, ANOTHER).await, [true]);
        assert_eq!(told(&app, &step, ANOTHER).await, [false]);

        // The application's own sign-in passes at the admin's door, and that ends it as well.
        reset(&app, &post).await;
        let ada = named("Ada").await?;
        let mut browser = Browser::new(&app);
        browser.get(&format!("/own-sign-in/{}/false", ada.id)).await;
        step.state().came_by_mail.clear();
        browser.get("/admin").await.assert_ok();
        laravel::task::sleep(150.milliseconds()).await;
        assert_eq!(std::mem::take(&mut step.state().came_by_mail), [true]);
        assert_eq!(told(&app, &step, ANOTHER).await, [false]);

        Ok(())
    })
    .await
}

/// The password was right a moment ago, and a link sets another before the sign-in is through.
#[laravel::test]
async fn a_sign_in_ends_it_for_its_own_password_only() -> laravel::Result<()> {
    const NEXT: &str = "a third password";
    let post = Post::default();
    let (step, app) = host(&post);
    app.scope(async || {
        account("Ada", true).await?;
        reset(&app, &post).await;
        app.travel(8 * 24.hours());
        let secret = link_for(&app, &post, "ada@example.test").await.secret();
        step.heard();
        step.state().held = true;
        let signing_in = told(&app, &step, ANOTHER);
        let setting = async {
            while step.heard().is_empty() {
                laravel::task::sleep(1.milliseconds()).await;
            }
            set(&app, &secret, NEXT).await.assert_ok();
            step.state().held = false;
        };
        let (told_then, ()) = futures_util::future::join(signing_in, setting).await;
        assert_eq!(told_then, [true]);
        assert_eq!(told(&app, &step, NEXT).await, [true], "the older sign-in ended it");
        assert_eq!(told(&app, &step, NEXT).await, [false]);

        Ok(())
    })
    .await
}

/// Whoever has the mailbox has the password as well, and the application may let them set another
/// one without a code.
#[laravel::test]
async fn another_password_of_ones_own_is_no_end_of_it_and_a_managers_is() -> laravel::Result<()> {
    let post = Post::default();
    let (step, app) = host(&post);
    app.scope(async || {
        let mut ada = account("Ada", true).await?;
        let ben = account("Ben", true).await?;
        step.clone().asks(&ada);
        reset(&app, &post).await;
        // On a page of the application's own, which tells the admin nothing.
        update!(ada {
            password: hash::make("of the thief's own").await?
        })
        .await?;
        assert_eq!(told(&app, &step, "of the thief's own").await, [true]);

        // A manager saves the user without a new password, which says nothing of it.
        let save = async |password: &str| {
            let saved = app
                .put(format!("/admin/users/{}/edit", ada.id))
                .acting_as(&ben)
                .with_session(typed_by(&ben))
                .json(json!({ "values": {
                    "name": "Ada",
                    "email": "ada@example.test",
                    "role": "administrator",
                    "password": serde_json::to_string(password).unwrap(),
                } }))
                .await;
            saved.assert_redirect_to(format!("/admin/users/{}/edit", ada.id));
        };
        save("").await;
        assert_eq!(told(&app, &step, "of the thief's own").await, [true]);
        save("from the manager").await;
        assert_eq!(told(&app, &step, "from the manager").await, [false]);

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_package_ends_it_and_so_does_nothing_it_was_not_asked() -> laravel::Result<()> {
    let post = Post::default();
    let (step, app) = host(&post);
    app.scope(async || {
        let ada = account("Ada", true).await?;
        step.clone().asks(&ada);
        reset(&app, &post).await;
        assert_eq!(told(&app, &step, ANOTHER).await, [true]);
        // It says whether there was anything to end.
        assert!(by_mail::forget(&ada.id.to_string()).await?);
        assert!(!by_mail::forget(&ada.id.to_string()).await?);
        assert!(!by_mail::forget("0").await?);
        assert_eq!(told(&app, &step, ANOTHER).await, [false]);

        // A step that doesn't ask: signing in ends it all the same.
        reset(&app, &post).await;
        step.state().asks_where_from = false;
        through(&app, ANOTHER).await;
        step.state().asks_where_from = true;
        assert_eq!(told(&app, &step, ANOTHER).await, [false]);

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_reset_on_a_page_of_the_applications_own_counts_too() -> laravel::Result<()> {
    let step = Step::default();
    step.state().asks_where_from = true;
    let app = with_step(&step)
        .with_routing(|routing, _| {
            routing.web(|route| {
                route.get("/own-reset", own_reset);
            });
        })
        .create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        step.clone().asks(&ada);
        app.get("/own-reset").await.assert_ok();
        laravel::task::sleep(150.milliseconds()).await;
        assert_eq!(told(&app, &step, ANOTHER).await, [true]);
        // Said once more, late, for the same password: what ended stays so.
        through(&app, ANOTHER).await;
        laravel::event::dispatch(PasswordReset {
            user: named("Ada").await?,
        })
        .await?;
        laravel::task::sleep(150.milliseconds()).await;
        assert_eq!(told(&app, &step, ANOTHER).await, [false]);

        Ok(())
    })
    .await
}

#[laravel::test]
async fn without_a_step_nothing_is_noted_and_who_is_deleted_leaves_nothing() -> laravel::Result<()> {
    let post = Post::default();
    let app = with_post(bare(), &post).create();
    app.scope(async || {
        account("Ada", true).await?;
        reset(&app, &post).await;
        let nothing = db::col("by_mail").is_null();
        assert_eq!(db::table("admin_password_links").filter(nothing).count().await?, 1);
        named("Ada").await?.delete().await?;
        assert_eq!(db::table("admin_password_links").count().await?, 0);

        Ok(())
    })
    .await
}
