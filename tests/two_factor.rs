//! An application whose users can have the framework's own two-factor sign-in on: a user model with
//! a `two_factor` field, and a challenge page of the application's. Whoever set it up types a code
//! before the admin's sign-in opens a session, once and not twice, and nobody else is asked.
//!
//! A test binary of its own: the challenge page it marks is found by the crate it is in.

mod common;
#[path = "common/post.rs"]
mod post;
#[path = "common/step.rs"]
mod step;

use std::sync::{Arc, Mutex};

use common::*;
use laravel::auth::events::{LoggedIn, TwoFactorChallenged};
use laravel::auth::{Auth, Authenticatable, RememberToken, TwoFactor, TwoFactorCredentials};
use laravel::crypt::Encrypted;
use laravel::db;
use laravel::event::Event;
use laravel::foundation::ApplicationBuilder;
use laravel::hash::{Password, PasswordHash};
use laravel::model::{self, create, model, update};
use laravel::testing::prelude::*;
use laravel::validation::Valid;
use otwdesign_admin::capability::{ACCESS_ADMIN, ADMINISTRATOR};
use otwdesign_admin::{Access, RegistersAdmin};
use post::{Post, link_for, set, with_post};
use serde_json::json;
use spatie_permission::HasRoles;
use step::{Browser, CODE, RIGHT, Step, said};

const CHALLENGE: &str = "/two-factor-challenge";
const OFF: &str = "/two-factor-off";

#[model(table = "keepers")]
#[derive(Authenticatable)]
struct Keeper {
    id: i64,
    name: String,
    email: String,
    #[serde(skip)]
    password: PasswordHash,
    #[serde(skip)]
    remember_token: Option<RememberToken>,
    #[serde(skip)]
    two_factor: Option<Encrypted<TwoFactorCredentials>>,
}

otwdesign_admin::admin_user!(Keeper);

#[laravel::input]
#[validate(anyone)]
struct Typed {
    #[validate(required)]
    code: Password,
}

/// The application's challenge page, as the framework's guide has it, and what its form does, as the
/// admin's README does.
#[laravel::auth::page(two_factor_challenge)]
async fn show_challenge(two_factor: TwoFactor<Keeper>) -> laravel::Result<String> {
    Ok(match two_factor.challenged_user().await? {
        Some(keeper) => format!("Enter a code, {}.", keeper.name),
        None => "Nobody is signing in.".to_owned(),
    })
}

async fn challenge(two_factor: TwoFactor<Keeper>, Valid(form): Valid<Typed>) -> laravel::Result<Redirect> {
    let user = two_factor.challenge(&form.code).await?;
    let access = Access::for_user(&user).await?;

    Ok(if access.can(ACCESS_ADMIN).await? {
        Redirect::to("/admin")
    } else {
        Redirect::intended(home, ())
    })
}

/// The application's own way to turn it off.
async fn turns_it_off(two_factor: TwoFactor<Keeper>) -> laravel::Result<&'static str> {
    two_factor.disable().await?;

    Ok("It is off.")
}

async fn home(auth: Auth<Keeper>) -> laravel::Result<String> {
    let signed_in = auth.user().await?.map_or("nobody".to_owned(), |keeper| keeper.name);

    Ok(format!("Signed in: {signed_in}."))
}

fn host() -> ApplicationBuilder {
    base()
        .with_auth(|auth, _| {
            auth.session::<model::Users<Keeper>>();
            auth.discover(env!("CARGO_CRATE_NAME"));
        })
        .with_providers(|providers| {
            providers.add(otwdesign_admin::service_provider::<Keeper>());
        })
        .with_routing(|routing, _| {
            routing.web(|route| {
                route.get("/", home);
                route.get(CHALLENGE, show_challenge);
                route.post(CHALLENGE, challenge);
                route.post(OFF, turns_it_off);
            });
        })
}

fn host_with(step: &Step) -> Application {
    let step = step.clone();

    host()
        .with_services(move |app| {
            app.admin().sign_in_step(step.clone());
        })
        .create()
}

/// A keeper, who has the framework's two-factor sign-in on when `codes` are theirs. An
/// administrator holds that role; anybody else holds none, and may not enter.
async fn keeper(name: &str, administrator: bool, codes: Option<&TwoFactorCredentials>) -> laravel::Result<Keeper> {
    otwdesign_admin::install().await?;
    let email = format!("{}@example.test", name.to_lowercase());
    let keeper = create!(Keeper {
        name: name,
        email: email,
        password: PASSWORD,
        two_factor: codes.cloned()
    })
    .await?;
    if administrator {
        keeper.assign_role(ADMINISTRATOR).await?;
    }

    Ok(keeper)
}

/// The admin's sign-in form as `keeper` fills it in.
fn form(keeper: &Keeper) -> [(&'static str, &str); 2] {
    [("email", &keeper.email), ("password", PASSWORD)]
}

/// Whom the application was told of, by name: those signed in, and those asked for the framework's code.
static SIGNED_IN: Mutex<Vec<String>> = Mutex::new(Vec::new());
static CHALLENGED: Mutex<Vec<String>> = Mutex::new(Vec::new());

async fn signed_in(event: Event<LoggedIn<Keeper>>) {
    SIGNED_IN.lock().unwrap().push(event.user.name.clone());
}

async fn challenged(event: Event<TwoFactorChallenged<Keeper>>) {
    CHALLENGED.lock().unwrap().push(event.user.name.clone());
}

fn told(events: &Mutex<Vec<String>>, name: &str) -> usize {
    events.lock().unwrap().iter().filter(|told| *told == name).count()
}

#[laravel::test]
async fn whoever_has_it_on_is_signed_in_by_a_code_and_not_by_the_password() -> laravel::Result<()> {
    keep_the_log();
    let app = host()
        .with_events(|events, _| {
            events.listen(signed_in).listen(challenged);
        })
        .create();
    app.scope(async || {
        let codes = TwoFactorCredentials::generate()?;
        // The one test that signs a Zoe in: what the application is told is this binary's.
        let zoe = keeper("Zoe", false, Some(&codes)).await?;
        // The log is this binary's too: she has a number that nobody has in another test.
        let row = db::table("keepers").filter(db::col("id").eq(zoe.id));
        row.update(db::values! { id: 4_711 }).await?;
        let zoe = Keeper::find_or_fail(4_711).await?;
        zoe.assign_role(ADMINISTRATOR).await?;
        let mut browser = Browser::new(&app);
        browser.get("/admin/users").await.assert_redirect_to("/admin/login");
        let mut remembered = form(&zoe).to_vec();
        remembered.push(("remember", "1"));
        let answer = browser.post("/admin/login", &remembered).await;
        answer.assert_redirect_to(CHALLENGE).assert_guest();
        assert!(
            answer.cookie("remember_web").is_none(),
            "no cookie that signs anybody in"
        );
        assert_eq!((told(&SIGNED_IN, "Zoe"), told(&CHALLENGED, "Zoe")), (0, 1));
        let id = format!("user={} ", zoe.id);
        let lines = logged(&id);
        assert!(
            lines.len() == 1 && lines[0].contains("the password was right"),
            "the log says what there was, and no sign-in: {lines:?}"
        );

        // Nobody is signed in: not in the admin, and not on the site.
        for path in ["/admin", "/admin/users", "/admin/profile"] {
            browser
                .get(path)
                .await
                .assert_redirect_to("/admin/login")
                .assert_guest();
        }
        browser.get("/").await.assert_see("Signed in: nobody.");

        browser.get(CHALLENGE).await.assert_see("Enter a code, Zoe.");
        let wrong = browser.post(CHALLENGE, &[("code", "not a code")]).await;
        wrong.assert_guest();
        assert!(said(wrong).contains("invalid"), "{}", said(wrong));
        browser.get("/admin").await.assert_redirect_to("/admin/login");

        // Then their code, and the whole site has them, the admin with it. "Remember Me" held.
        let code = codes.current_code();
        let answer = browser.post(CHALLENGE, &[("code", &code)]).await;
        answer.assert_redirect_to("/admin").assert_authenticated_as(&zoe);
        assert!(answer.cookie("remember_web").is_some(), "Remember Me was ticked");
        assert_eq!((told(&SIGNED_IN, "Zoe"), told(&CHALLENGED, "Zoe")), (1, 1));
        browser.get("/admin").await.assert_ok();
        // They typed their password a moment ago, and aren't asked for it again.
        browser.get("/admin/users/new").await.assert_ok();

        Ok(())
    })
    .await
}

/// The admin's page sends the form by a script, which would draw the next page into its own. The
/// challenge page is the application's, so the browser is told to load it.
#[laravel::test]
async fn the_admins_page_leaves_for_the_challenge_page() -> laravel::Result<()> {
    let app = host().create();
    app.scope(async || {
        let codes = TwoFactorCredentials::generate()?;
        let ada = keeper("Ada", true, Some(&codes)).await?;
        let version = admin_version(&app).await;
        let answer = app
            .post("/admin/login")
            .header("x-inertia", "true")
            .header("x-inertia-version", &version)
            .form(form(&ada))
            .await;
        assert_eq!(answer.status().as_u16(), 409);
        assert_eq!(answer.header("x-inertia-location"), Some(CHALLENGE));
        answer.assert_guest();
        app.get(CHALLENGE)
            .with_cookies_from(&answer)
            .await
            .assert_see("Enter a code, Ada.");

        // A script that asks for JSON is told as the framework's own sign-in tells it.
        let answer = app
            .post("/admin/login")
            .header("accept", "application/json")
            .form(form(&ada))
            .await;
        answer
            .assert_ok()
            .assert_exact_json(json!({ "two_factor": true }))
            .assert_guest();

        Ok(())
    })
    .await
}

#[laravel::test]
async fn whoever_has_it_off_signs_in_as_before() -> laravel::Result<()> {
    let app = host().create();
    app.scope(async || {
        let ada = keeper("Ada", true, None).await?;
        app.get("/admin/login").await.assert_ok();
        let ran = Arc::new(Mutex::new(Vec::new()));
        let seen = ran.clone();
        db::listen(move |query| seen.lock().unwrap().push(query.sql.clone()));
        app.post("/admin/login")
            .form(form(&ada))
            .await
            .assert_redirect_to("/admin")
            .assert_authenticated_as(&ada);
        // The address in its stored spelling, the account, what it may do.
        let ran = ran.lock().unwrap().clone();
        assert_eq!(ran.len(), 3, "a sign-in ran:\n  {}", ran.join("\n  "));

        Ok(())
    })
    .await
}

/// The right password of somebody who may not enter is a wrong one in every part of the answer, so
/// it doesn't lead to the page that asks for their code.
#[laravel::test]
async fn whoever_may_not_enter_is_refused_and_not_asked() -> laravel::Result<()> {
    let app = host().create();
    app.scope(async || {
        let codes = TwoFactorCredentials::generate()?;
        let sam = keeper("Sam", false, Some(&codes)).await?;
        let answer = app.post("/admin/login").from("/admin/login").form(form(&sam)).await;
        answer.assert_redirect_to("/admin/login").assert_guest();
        assert!(said(&answer).contains("do not match"), "{}", said(&answer));
        app.get(CHALLENGE)
            .with_cookies_from(&answer)
            .await
            .assert_see("Nobody is signing in.");

        Ok(())
    })
    .await
}

/// With a package's step after the password there is one code: the step's where it asks for one, and
/// the framework's where it doesn't.
#[laravel::test]
async fn a_step_that_got_its_code_is_not_followed_by_another() -> laravel::Result<()> {
    let step = Step::default();
    let app = host_with(&step);
    app.scope(async || {
        let codes = TwoFactorCredentials::generate()?;
        let ada = keeper("Ada", true, Some(&codes)).await?;
        step.state().asked.insert(ada.id.to_string());
        let mut browser = Browser::new(&app);
        browser
            .post("/admin/login", &form(&ada))
            .await
            .assert_redirect_to(CODE)
            .assert_guest();
        browser.get(CHALLENGE).await.assert_see("Nobody is signing in.");
        browser
            .type_code(RIGHT)
            .await
            .assert_redirect_to("/admin")
            .assert_authenticated_as(&ada);
        browser.get("/admin").await.assert_ok();

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_step_that_asks_for_nothing_leaves_the_frameworks_code_to_ask() -> laravel::Result<()> {
    let step = Step::default();
    let app = host_with(&step);
    app.scope(async || {
        let codes = TwoFactorCredentials::generate()?;
        let ada = keeper("Ada", true, Some(&codes)).await?;
        let mut browser = Browser::new(&app);
        browser
            .post("/admin/login", &form(&ada))
            .await
            .assert_redirect_to(CHALLENGE)
            .assert_guest();
        assert_eq!(step.heard(), ["ways at sign-in"]);
        browser.get("/admin").await.assert_redirect_to("/admin/login");
        let code = codes.current_code();
        browser
            .post(CHALLENGE, &[("code", &code)])
            .await
            .assert_authenticated_as(&ada);
        // The admin's door asks the step about a session it didn't open, and it asks for nothing.
        browser.get("/admin").await.assert_ok();
        assert_eq!(step.heard(), ["ways at the door"]);
        browser.get("/admin").await.assert_ok();
        assert!(step.heard().is_empty());

        // A browser the step remembers types no code of the step's either.
        let state = |days| step.state().remember_days = days;
        state(30);
        step.state().asked.insert(ada.id.to_string());
        let mut browser = Browser::new(&app);
        browser.post("/admin/login", &form(&ada)).await.assert_redirect_to(CODE);
        browser
            .post(CODE, &[("way", "app"), ("code", RIGHT), ("trust", "1")])
            .await
            .assert_authenticated_as(&ada);
        browser.post("/admin/logout", &[]).await.assert_guest();
        browser
            .post("/admin/login", &form(&ada))
            .await
            .assert_redirect_to(CHALLENGE)
            .assert_guest();

        Ok(())
    })
    .await
}

/// Somebody who is signed in and sets a new password on their Profile stays signed in: they had
/// their code when they came.
#[laravel::test]
async fn a_new_password_of_ones_own_asks_for_no_code() -> laravel::Result<()> {
    let app = host().create();
    app.scope(async || {
        let codes = TwoFactorCredentials::generate()?;
        let ada = keeper("Ada", true, Some(&codes)).await?;
        let mut browser = Browser::new(&app);
        browser.post("/admin/login", &form(&ada)).await;
        let code = codes.current_code();
        browser
            .post(CHALLENGE, &[("code", &code)])
            .await
            .assert_authenticated_as(&ada);

        let typed = |password: &str| serde_json::to_string(password).unwrap();
        let (now, new) = (typed(PASSWORD), typed("another-horse-battery"));
        let saved = app.put("/admin/profile").form(vec![
            ("values[name]", "Ada"),
            ("values[current_password]", &now),
            ("values[password]", &new),
        ]);
        browser.send(saved).await.assert_redirect_to("/admin/profile");
        assert_ne!(
            Keeper::find_or_fail(ada.id).await?.password.as_str(),
            ada.password.as_str(),
            "the password is set"
        );
        browser.get("/admin").await.assert_ok();
        browser.get("/admin/users/new").await.assert_ok();

        Ok(())
    })
    .await
}

/// A link that sets a new password is no way round the code: it signs nobody in, and the new
/// password leads to the challenge page as the old one did.
#[laravel::test]
async fn a_new_password_by_a_link_is_followed_by_the_code() -> laravel::Result<()> {
    let post = Post::default();
    let app = with_post(host(), &post).create();
    app.scope(async || {
        let codes = TwoFactorCredentials::generate()?;
        let ada = keeper("Ada", true, Some(&codes)).await?;
        let secret = link_for(&app, &post, &ada.email).await.secret();
        let new = "another-horse-battery";
        set(&app, &secret, new).await.assert_ok().assert_guest();
        assert!(Keeper::find_or_fail(ada.id).await?.two_factor.is_some());
        app.post("/admin/login")
            .form([("email", ada.email.as_str()), ("password", new)])
            .await
            .assert_redirect_to(CHALLENGE)
            .assert_guest();

        Ok(())
    })
    .await
}

/// Nor is one that is set from the console, which says that the code stays, to nobody but whom it is so for.
#[laravel::test]
async fn a_new_password_from_the_console_is_followed_by_the_code() -> laravel::Result<()> {
    let new = "another-horse-battery";
    let app = host().with_env("ADMIN_NEW_PASSWORD", new).create();
    app.scope(async || {
        let codes = TwoFactorCredentials::generate()?;
        let ada = keeper("Ada", true, Some(&codes)).await?;
        let ben = keeper("Ben", true, None).await?;
        for (keeper, leads_to) in [(&ada, CHALLENGE), (&ben, "/admin")] {
            let ran = app
                .command(&format!("admin:new-password --no-interaction {}", keeper.email))
                .await;
            ran.assert_successful();
            let said = format!("{} {}", ran.output(), ran.error_output());
            let said = said.split_whitespace().collect::<Vec<_>>().join(" ");
            let stays = said.contains("two-factor sign-in, and are still asked for its code");
            assert_eq!(stays, keeper.two_factor.is_some(), "{said}");
            app.post("/admin/login")
                .form([("email", keeper.email.as_str()), ("password", new)])
                .await
                .assert_redirect_to(leads_to);
        }
        assert!(Keeper::find_or_fail(ada.id).await?.two_factor.is_some());

        Ok(())
    })
    .await
}

/// A browser that `keeper` is signed in to and remembered by, with `code` where they are asked for one.
async fn remembered<'a>(app: &'a Application, keeper: &Keeper, code: Option<&str>) -> Browser<'a> {
    let mut browser = Browser::new(app);
    let mut fields = form(keeper).to_vec();
    fields.push(("remember", "1"));
    browser.post("/admin/login", &fields).await;
    if let Some(code) = code {
        browser.post(CHALLENGE, &[("code", code)]).await;
    }
    browser.last().assert_authenticated_as(keeper);

    browser
}

/// The framework marks a session with the second factor as well as with the password. Signing out goes by that mark: the
/// other browsers forget somebody who has a code to type as they forget anybody else.
#[laravel::test]
async fn signing_out_forgets_whoever_has_it_on_in_every_browser() -> laravel::Result<()> {
    let app = host().create();
    app.scope(async || {
        let codes = TwoFactorCredentials::generate()?;
        let ada = keeper("Ada", true, Some(&codes)).await?;
        let mut here = remembered(&app, &ada, Some(&codes.recovery_codes()[0])).await;
        let there = remembered(&app, &ada, Some(&codes.recovery_codes()[1])).await;
        let kept = there.holds("remember_web").expect("it is remembered");

        here.post("/admin/logout", &[])
            .await
            .assert_redirect_to("/admin/login")
            .assert_guest();
        app.get("/")
            .cookie("remember_web", &kept)
            .await
            .assert_see("Signed in: nobody.");

        Ok(())
    })
    .await
}

/// Where somebody turned it off, their token says which sessions are of the time after that. A new token goes on saying it:
/// what is open elsewhere stays open, and what was open before they turned it on stays over.
#[laravel::test]
async fn signing_out_brings_back_no_session_from_before_it_was_on() -> laravel::Result<()> {
    let app = host().create();
    app.scope(async || {
        let ada = keeper("Ada", true, None).await?;
        let mut long_ago = remembered(&app, &ada, None).await;
        let codes = TwoFactorCredentials::generate()?;
        let mut on = Keeper::find_or_fail(ada.id).await?;
        update!(on {
            two_factor: Some(codes.clone())
        })
        .await?;
        let mut here = remembered(&app, &ada, Some(&codes.recovery_codes()[0])).await;
        here.post(OFF, &[]).await.assert_see("It is off.");
        let mut there = remembered(&app, &ada, None).await;
        let kept = there.holds("remember_web").expect("it is remembered");
        let token = async || Ok::<_, laravel::Error>(Keeper::find_or_fail(ada.id).await?.remember_token);
        let before = token().await?;

        here.post("/admin/logout", &[])
            .await
            .assert_redirect_to("/admin/login")
            .assert_guest();
        assert_ne!(token().await?, before, "there is a new one");
        app.get("/")
            .cookie("remember_web", &kept)
            .await
            .assert_see("Signed in: nobody.");
        there.get("/").await.assert_see("Signed in: Ada.");
        long_ago.get("/").await.assert_see("Signed in: nobody.");

        Ok(())
    })
    .await
}

#[laravel::test]
async fn the_log_doesnt_say_that_a_password_is_all_there_is() -> laravel::Result<()> {
    keep_the_log();
    host().create().get("/admin/login").await.assert_ok();
    let said = logged("Admin: people sign in at");
    assert!(!said.is_empty());
    for line in said {
        assert!(
            line.contains("a code after it only where they turned on the framework's two-factor sign-in")
                && !line.contains("nothing else"),
            "{line}"
        );
    }

    Ok(())
}
