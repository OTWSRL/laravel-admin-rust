//! "Lost your password?": who is sent a link, what everybody is told, how often, and what the link
//! does.

mod common;
#[path = "common/post.rs"]
mod post;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError};

use common::*;
use laravel::auth::UserProvider;
use laravel::db::{self, col, values};
use laravel::event::Event;
use laravel::foundation::ApplicationBuilder;
use laravel::hash::PasswordHash;
use laravel::model::{Updated, update};
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use laravel::time::ToSpan;
use otwdesign_admin::AdminConfig;
use otwdesign_admin::capability::ACCESS_ADMIN;
use post::*;
use serde_json::{Value, json};
use spatie_permission::HasRoles;

/// A password that begins and ends with what the framework takes off every value of a request.
const ANOTHER: &str = " a new one, with spaces ";

fn host(post: &Post) -> Application {
    with_post(bare(), post).create()
}

/// `app` with this in its settings.
fn that_says(app: ApplicationBuilder, lost_password: &'static str) -> ApplicationBuilder {
    app.with_env("ADMIN_LOST_PASSWORD", lost_password)
}

/// Whether the sign-in form lets this account in with `password`.
async fn signs_in(app: &Application, email: &str, password: &str) -> bool {
    let answer = app
        .post("/admin/login")
        .form([("email", email), ("password", password)])
        .await;

    answer.header("location") == Some("/admin")
}

fn dead() -> Value {
    json!({ "dead": true })
}

#[laravel::test]
async fn a_link_sets_a_new_password_once_and_signs_nobody_in() -> laravel::Result<()> {
    let post = Post::default();
    let app = host(&post);
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        session.assert_authenticated_as(&ada);

        app.get("/admin/login").await.assert_see("lost-password");
        app.get(LOST).await.assert_ok().assert_see("Get New Password");
        let letter = link_for(&app, &post, "ada@example.test").await;
        let secret = letter.secret();
        assert_eq!(letter.address(), format!("{SITE}{NEW}#{secret}"));
        assert!(letter.private, "a log of the site's mails may not keep the link");
        let line = Some("admin.new-password");
        assert_eq!(letter.line, line, "a flood of another page's mails doesn't hold it up");
        assert_eq!(letter.subject, "[OTW Admin] Password reset");
        for body in [&letter.text, &letter.html] {
            for told in [
                "Someone asked for a link to set a new password",
                "127.0.0.1",
                "ada@example.test",
                "OTW Admin",
                "24 hours",
                "ignore this email",
                &secret,
            ] {
                assert!(body.contains(told), "{told}: {body}");
            }
        }

        // Opening the page, and asking whether the link works, change nothing, however often.
        for _ in 0..3 {
            let page = app.get(NEW).await;
            page.assert_ok().assert_see("Save Password");
            assert_eq!(looked_at(&app, &secret).await, "ada@example.test");
        }
        assert_eq!(named("Ada").await?.password.as_str(), ada.password.as_str());

        let done = set(&app, &secret, ANOTHER).await;
        done.assert_ok()
            .assert_exact_json(json!({ "to": "/admin/login" }))
            .assert_guest();
        // The sign-in page says so once.
        let page = app.get("/admin/login").with_cookies_from(&done).await;
        page.assert_see("Your password has been reset.").assert_guest();

        // Its owner is told, by a mail without a link that opens anything.
        let told = post.letter().await;
        assert_eq!(
            (&*told.to, &*told.subject),
            ("ada@example.test", "[OTW Admin] Your password was changed")
        );
        assert!(
            told.text.contains(&format!("{SITE}{LOST}")) && !told.text.contains('#'),
            "{}",
            told.text
        );

        // Used up, and so is every session the old password opened.
        assert_eq!(looked_at(&app, &secret).await, Value::Null);
        set(&app, &secret, "yet another one").await.assert_exact_json(dead());
        app.get("/admin")
            .with_cookies_from(&session)
            .await
            .assert_redirect_to("/admin/login");
        assert!(!signs_in(&app, "ada@example.test", PASSWORD).await);
        assert!(signs_in(&app, "ada@example.test", ANOTHER).await, "spaces and all");
        post.none().await;

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_remembered_sign_in_ends_with_the_password() -> laravel::Result<()> {
    let post = Post::default();
    let app = host(&post);
    app.scope(async || {
        account("Ada", true).await?;
        let session = app
            .post("/admin/login")
            .form([("email", "ada@example.test"), ("password", PASSWORD), ("remember", "1")])
            .await;
        let remembered = session.cookie("remember_web").expect("a cookie that remembers");
        let by_cookie = async || app.get("/admin").cookie("remember_web", &remembered).await;
        by_cookie().await.assert_ok();

        let secret = link_for(&app, &post, "ada@example.test").await.secret();
        set(&app, &secret, ANOTHER).await.assert_ok();
        by_cookie().await.assert_redirect_to("/admin/login");

        Ok(())
    })
    .await
}

// ── Nobody learns whose address it is ───────────────────────────────────────────────────────

/// A statement, and the task that ran it.
type Ran = (Option<tokio::task::Id>, String);

/// Every statement that was run: an answer's own, and those of the work that is done once it is on
/// its way.
#[derive(Clone, Default)]
struct Statements(Arc<Mutex<Vec<Ran>>>);

impl Statements {
    fn listen() -> Self {
        let statements = Self::default();
        let heard = statements.clone();
        db::listen(move |query| {
            heard
                .0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push((tokio::task::try_id(), query.sql.clone()));
        });

        statements
    }

    /// Since the last look: the ones of the task that asks, and the ones of all others.
    fn taken(&self) -> (Vec<String>, Vec<String>) {
        let here = tokio::task::try_id();
        let ran = std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner));
        let (answers, others): (Vec<Ran>, Vec<Ran>) = ran.into_iter().partition(|(task, _)| *task == here);
        let sql = |ran: Vec<Ran>| ran.into_iter().map(|(_, sql)| sql).collect();

        (sql(answers), sql(others))
    }
}

/// All of an answer that a stranger gets to see, but for the values that are random in every one.
fn seen(answer: &TestResponse) -> (String, BTreeMap<String, Vec<String>>, String) {
    let mut headers: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (name, value) in answer.headers() {
        let mut value = value.to_str().unwrap().to_owned();
        if name == "set-cookie" {
            // The name, what the browser is told of it, and how long the value is.
            let (name, rest) = value.split_once('=').unwrap();
            let (held, told) = rest.split_once(';').unwrap();
            let told: Vec<&str> = told.split(';').filter(|part| !part.contains("xpires")).collect();
            value = format!("{name}={};{}", held.len(), told.join(";"));
        }
        headers.entry(name.to_string()).or_default().push(value);
    }
    headers.remove("date");
    headers.remove("x-request-id");
    let body = answer.text();
    let body = match body.split_once("name=\"_token\" value=\"") {
        Some((before, after)) => format!("{before}{}", after.split_once('"').unwrap().1),
        None => body,
    };

    (answer.status().to_string(), headers, body)
}

#[laravel::test]
async fn every_address_gets_one_answer() -> laravel::Result<()> {
    let post = Post::default();
    let app = host(&post);
    app.scope(async || {
        account("Ada", true).await?;
        account_as("Ed", "editor").await?;
        account("Nora", false).await?;
        let statements = Statements::listen();
        let mut answers = Vec::new();
        // An account that is sent a link, the same again, one that is held back; one that may not
        // enter; nobody; and an address longer than any there is a column for.
        let long = format!("{}@example.test", "n".repeat(64));
        for email in [
            "ada@example.test",
            "ada@example.test",
            "ed@example.test",
            "nora@example.test",
            "nobody@example.test",
            "ADA@example.test",
            &long,
        ] {
            app.get(LOST).await;
            statements.taken();
            let answer = ask(&app, email).await;
            let ran = statements.taken().0;
            // What the browser asks for next, in the session it was given.
            let page = app.get(LOST).with_cookies_from(&answer).await;
            let next = statements.taken().0;
            // And a second request, a moment later.
            let again = ask(&app, email).await;
            let ran_again = statements.taken().0;
            assert_eq!(said(&answer), said(&again));
            laravel::task::sleep(150.milliseconds()).await;
            let beside = statements.taken().1;
            assert!(beside.iter().any(|sql| sql.contains("accounts")), "{email}: {beside:?}");
            answers.push((email, (seen(&answer), ran, seen(&page), next, seen(&again), ran_again)));
            laravel::task::sleep(150.milliseconds()).await;
        }
        let (_, first) = &answers[0];
        assert!(
            first.2.2.contains("If an account with that address can sign in here"),
            "{}",
            first.2.2
        );
        for (email, answer) in &answers[1..] {
            assert_eq!(answer, first, "{email}");
        }
        assert!(
            first
                .1
                .iter()
                .chain(&first.5)
                .all(|sql| !sql.contains("accounts") && !sql.contains("admin_password_links")),
            "the answer looks nobody up: {:?}",
            first.1
        );
        // The two who may, once each.
        let mut to: Vec<String> = post.letters(2).await.into_iter().map(|letter| letter.to).collect();
        to.sort();
        assert_eq!(to, ["ada@example.test", "ed@example.test"]);

        Ok(())
    })
    .await
}

/// What each page and form costs the database. Raising a number here is a decision, not a fix.
#[laravel::test]
async fn each_page_runs_a_fixed_number_of_statements() -> laravel::Result<()> {
    let post = Post::default();
    let app = host(&post);
    app.scope(async || {
        account("Ada", true).await?;
        let statements = Statements::listen();
        let ran = async || {
            laravel::task::sleep(250.milliseconds()).await;
            let (answers, beside) = statements.taken();
            (answers.len(), beside.len())
        };
        for page in ["/admin/login", LOST, NEW] {
            app.get(page).await.assert_ok();
            assert_eq!(ran().await, (0, 0), "{page}");
        }
        // Beside: the address, the account, what it may and the session's own question; and in a transaction of its own
        // the count and the turn that is taken.
        ask(&app, "ada@example.test").await;
        let secret = post.letter().await.secret();
        assert_eq!(ran().await, (0, 8), "asking");
        ask(&app, "nobody@example.test").await;
        assert_eq!(ran().await, (0, 2), "asking with nobody's address");
        // The account, what it may, and the session's own question.
        looked_at(&app, &secret).await;
        assert_eq!(ran().await, (3, 0), "looking");
        set(&app, &secret, ANOTHER).await.assert_ok();
        post.letter().await;
        // The same, and in a transaction that nothing breaks off: the account held, what it may, the
        // password, and the account as it is then.
        assert_eq!(ran().await, (3, 6), "setting");

        Ok(())
    })
    .await
}

#[laravel::test]
async fn what_is_no_address_is_said_whoever_has_one() -> laravel::Result<()> {
    let post = Post::default();
    let app = host(&post);
    app.scope(async || {
        account("Ada", true).await?;
        assert_eq!(said(&ask(&app, "").await), "Type your email address.");
        assert_eq!(
            said(&app.post(LOST).form([("name", "Ada")]).await),
            "Type your email address."
        );
        let not_one = "That isn't an email address. Write it out in full, such as name@example.com.";
        for odd in [
            "ada",
            "ada@",
            "ada@example",
            "ada@example.test, ed@example.test",
            "ada@example.test\nbcc: ed@example.test",
            "Ada <ada@example.test>",
            "adá@example.test",
            "ada@example.test\u{200b}",
            &format!("{}@example.test", "a".repeat(20_000)),
        ] {
            let answer = ask(&app, odd).await;
            assert_eq!(said(&answer), not_one, "{odd}");
            // And nothing of it is on the page, or kept for it.
            let page = app.get(LOST).with_cookies_from(&answer).await;
            page.assert_see(not_one)
                .assert_dont_see("ada@")
                .assert_session_missing("_old_input");
        }
        // White space round an address is no part of it, as at sign-in.
        ask(&app, "  ada@example.test ").await;
        post.letter().await;

        Ok(())
    })
    .await
}

#[laravel::test]
async fn the_link_leads_to_the_configured_address_whatever_a_request_claims() -> laravel::Result<()> {
    let post = Post::default();
    let app = with_post(bare(), &post)
        // Even where a proxy is believed about the host.
        .with_env("TRUSTED_PROXIES", "*")
        .create();
    app.scope(async || {
        account("Ada", true).await?;
        app.post(LOST)
            .header("host", "evil.example")
            .header("x-forwarded-host", "evil.example")
            .header("x-forwarded-proto", "http")
            .header("x-original-host", "evil.example")
            .header("forwarded", "host=evil.example")
            .form([("email", "ada@example.test")])
            .await;
        let letter = post.letter().await;
        for body in [&letter.text, &letter.html, &letter.subject] {
            assert!(!body.contains("evil"), "{body}");
        }
        assert!(
            letter.address().starts_with(&format!("{SITE}{NEW}#")),
            "{}",
            letter.address()
        );
        app.post(NEW)
            .header("host", "evil.example")
            .header("x-forwarded-host", "evil.example")
            .json(sent(&letter.secret(), ANOTHER))
            .await
            .assert_ok();
        let told = post.letter().await;
        assert!(
            !told.text.contains("evil") && !told.html.contains("evil"),
            "{}",
            told.html
        );

        Ok(())
    })
    .await
}

// ── Who gets one: whoever the sign-in form lets in ──────────────────────────────────────────

/// The application's own way to find its users, which leaves some out.
#[derive(Clone, Default)]
struct Open {
    /// Left out at sign-in, and of a session that is open.
    suspended: Arc<Mutex<BTreeSet<i64>>>,
    /// Found at sign-in, but their session is over at the next request.
    sessions_end: Arc<Mutex<BTreeSet<i64>>>,
    /// The address about which whatever is asked never answers.
    hangs_for: Arc<Mutex<Option<String>>>,
    /// How often it was asked about that one.
    hangs: Arc<Mutex<usize>>,
    /// The address of somebody who has no account yet: it is made as they are first looked for, as from a directory of
    /// the people of a house.
    comes_first: Option<&'static str>,
    /// How long it takes to find somebody.
    takes: std::time::Duration,
}

impl UserProvider for Open {
    type User = Account;

    async fn find(&self, id: &i64) -> laravel::Result<Option<Account>> {
        let out = self.suspended.lock().unwrap().contains(id) || self.sessions_end.lock().unwrap().contains(id);

        Ok(Account::find(*id).await?.filter(|_| !out))
    }

    async fn find_for_login(&self, login: &str) -> laravel::Result<Option<Account>> {
        if self.hangs_for.lock().unwrap().as_deref() == Some(login) {
            *self.hangs.lock().unwrap() += 1;
            std::future::pending::<()>().await;
        }
        tokio::time::sleep(self.takes).await;
        let mut found = Account::query().filter(Account::email.eq(login)).first().await?;
        if found.is_none() && self.comes_first == Some(login) {
            let name = login.split('@').next().unwrap_or_default().to_owned();
            found = Some(otwdesign_admin::change_within(3, async move { account(&name, true).await }).await?);
        }

        Ok(found.filter(|account| !self.suspended.lock().unwrap().contains(&account.id)))
    }

    async fn update_password(&self, user: &Account, password: &PasswordHash) -> laravel::Result<()> {
        let mut user = user.clone();
        update!(user {
            password: password.clone()
        })
        .await
    }

    async fn update_remember_token(&self, user: &Account, token: &str) -> laravel::Result<()> {
        db::table("accounts")
            .filter(db::col("id").eq(user.id))
            .update(db::values! { remember_token: token })
            .await?;

        Ok(())
    }
}

/// A host that finds its users by [`Open`].
fn that_suspends(post: &Post, open: &Open) -> Application {
    finds_by(open, with_post(base(), post)).create()
}

fn finds_by(open: &Open, app: ApplicationBuilder) -> ApplicationBuilder {
    let open = open.clone();
    app.with_auth(|auth, _| {
        auth.session::<Open>();
    })
    .with_providers(|providers| {
        providers.add(otwdesign_admin::service_provider::<Account>());
    })
    .with_services(move |app| {
        app.singleton(move |_| {
            let open = open.clone();
            async move { Ok(open) }
        });
    })
}

#[laravel::test]
async fn whoever_can_sign_in_gets_a_link_and_nobody_else() -> laravel::Result<()> {
    let post = Post::default();
    let open = Open::default();
    let app = that_suspends(&post, &open);
    app.scope(async || {
        account("Admin", true).await?;
        role_with("team", &[ACCESS_ADMIN]).await?;
        role_with("outside", &["list_users"]).await?;
        account_as("Team", "team").await?;
        account_as("Outside", "outside").await?;
        account("Direct", false).await?.give_permission_to(ACCESS_ADMIN).await?;
        account("None", false).await?;
        let gone = account("Gone", true).await?;
        gone.delete().await?;
        let suspended = account("Suspended", true).await?;
        open.suspended.lock().unwrap().insert(suspended.id);
        // An address the application stored with capitals, which is typed so as well.
        let mut capitals = account("Capitals", true).await?;
        update!(capitals {
            email: "Capitals@Example.test"
        })
        .await?;

        for (email, enters) in [
            ("admin@example.test", true),
            ("team@example.test", true),
            ("outside@example.test", false),
            ("direct@example.test", true),
            ("none@example.test", false),
            ("gone@example.test", false),
            ("suspended@example.test", false),
            ("Capitals@Example.test", true),
        ] {
            assert_eq!(signs_in(&app, email, PASSWORD).await, enters, "{email} at the form");
            ask(&app, email).await.assert_redirect_to(LOST);
            let letters = post.letters(usize::from(enters)).await;
            if let [letter] = &letters[..] {
                // A mail server's name has no case.
                assert!(letter.to.eq_ignore_ascii_case(email), "{}", letter.to);
                assert_eq!(looked_at(&app, &letter.secret()).await, email);
            }
        }

        Ok(())
    })
    .await
}

#[laravel::test]
async fn who_has_no_password_or_no_lasting_session_gets_none() -> laravel::Result<()> {
    let post = Post::default();
    let open = Open::default();
    let app = that_suspends(&post, &open);
    app.scope(async || {
        // No session of theirs is let in at the next request, though the form takes the password.
        let brief = account("Brief", true).await?;
        open.sessions_end.lock().unwrap().insert(brief.id);
        ask(&app, "brief@example.test").await;
        // An account another service signs in has no hash here: a link would give it a password.
        let other = account("Other", true).await?;
        db::table("accounts")
            .filter(db::col("id").eq(other.id))
            .update(db::values! { password: "" })
            .await?;
        ask(&app, "other@example.test").await;
        post.none().await;

        Ok(())
    })
    .await
}

// ── A link after something changed ──────────────────────────────────────────────────────────

#[laravel::test]
async fn a_link_is_dead_once_the_account_is_another() -> laravel::Result<()> {
    let post = Post::default();
    let open = Open::default();
    let app = that_suspends(&post, &open);
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let changes: [&str; 7] = [
            "the profile",
            "a manager",
            "another link",
            "the address",
            "the role",
            "a suspension",
            "a deletion",
        ];
        for (number, change) in changes.into_iter().enumerate() {
            let name = format!("Ben{number}");
            let ben = account(&name, true).await?;
            let secret = link_for(&app, &post, &ben.email).await.secret();
            assert_eq!(looked_at(&app, &secret).await, json!(ben.email), "{change}");
            match change {
                "the profile" => {
                    let own = enter(&app, &name).await;
                    let saved = app
                        .put("/admin/profile")
                        .with_cookies_from(&own)
                        .json(json!({ "values": {
                            "name": name,
                            "current_password": format!("\"{PASSWORD}\""),
                            "password": format!("\"{ANOTHER}\""),
                        } }))
                        .await;
                    saved.assert_redirect_to("/admin/profile");
                }
                "a manager" => {
                    let saved = app
                        .put(format!("/admin/users/{}/edit", ben.id))
                        .with_cookies_from(&session)
                        .json(json!({ "values": {
                            "name": name,
                            "email": ben.email,
                            "role": "administrator",
                            "password": format!("\"{ANOTHER}\""),
                        } }))
                        .await;
                    saved.assert_redirect_to(format!("/admin/users/{}/edit", ben.id));
                }
                "another link" => {
                    app.travel(61.seconds());
                    let second = link_for(&app, &post, &ben.email).await.secret();
                    // The first works beside it, until one of them is used.
                    assert_eq!(looked_at(&app, &secret).await, json!(ben.email));
                    set(&app, &second, ANOTHER).await.assert_ok();
                    post.letter().await;
                }
                "the address" => {
                    let mut ben = ben.clone();
                    update!(ben {
                        email: "ben@elsewhere.test"
                    })
                    .await?;
                }
                "the role" => ben.remove_role("administrator").await?,
                "a suspension" => {
                    open.suspended.lock().unwrap().insert(ben.id);
                    open.sessions_end.lock().unwrap().insert(ben.id);
                }
                _ => ben.clone().delete().await?,
            }
            let before = db::table("accounts")
                .filter(db::col("id").eq(ben.id))
                .value::<Option<String>>("password")
                .await?;
            assert_eq!(looked_at(&app, &secret).await, Value::Null, "{change}");
            set(&app, &secret, "taken by an old link")
                .await
                .assert_exact_json(dead());
            let after = db::table("accounts")
                .filter(db::col("id").eq(ben.id))
                .value::<Option<String>>("password")
                .await?;
            assert_eq!(before, after, "{change}");
        }
        assert_eq!(named("Ada").await?.password.as_str(), ada.password.as_str());

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_link_works_for_a_day() -> laravel::Result<()> {
    let post = Post::default();
    let app = host(&post);
    app.scope(async || {
        account("Ada", true).await?;
        let secret = link_for(&app, &post, "ada@example.test").await.secret();
        app.travel((24 * 60 * 60 - 5).seconds());
        assert_eq!(looked_at(&app, &secret).await, "ada@example.test");
        app.travel(6.seconds());
        assert_eq!(looked_at(&app, &secret).await, Value::Null);
        set(&app, &secret, ANOTHER).await.assert_exact_json(dead());

        Ok(())
    })
    .await
}

/// A new key of the application kills no link while the old one is among its previous ones.
#[laravel::test]
async fn a_link_is_signed_with_the_applications_key() -> laravel::Result<()> {
    let key = |letter: &str| format!("base64:{}", letter.repeat(43) + "=");
    let post = Post::default();
    let first = with_post(bare(), &post).with_env("APP_KEY", key("A")).create();
    let (secret, was) = first
        .scope(async || {
            let ada = account("Ada", true).await?;
            let secret = link_for(&first, &post, "ada@example.test").await.secret();

            Ok::<_, laravel::Error>((secret, ada))
        })
        .await?;
    for (previous, works) in [(Some(key("A")), true), (None, false)] {
        let mut app = with_post(bare(), &post).with_env("APP_KEY", key("E"));
        if let Some(previous) = previous {
            app = app.with_env("APP_PREVIOUS_KEYS", previous);
        }
        let app = app.create();
        app.scope(async || {
            // The same account. A server goes on counting ids from one test to the next.
            account("Ada", true).await?;
            db::table("accounts")
                .update(db::values! { id: was.id, password: was.password.as_str() })
                .await?;
            db::table("model_has_roles")
                .update(db::values! { model_id: was.id })
                .await?;
            let seen = looked_at(&app, &secret).await;
            assert_eq!(seen, if works { json!("ada@example.test") } else { Value::Null });

            Ok::<_, laravel::Error>(())
        })
        .await?;
    }

    Ok(())
}

#[laravel::test]
async fn a_link_is_one_persons_in_one_spelling() -> laravel::Result<()> {
    let post = Post::default();
    let app = host(&post);
    app.scope(async || {
        account("Ada", true).await?;
        let eve = account("Eve", true).await?;
        let ada = named("Ada").await?;
        let secret = link_for(&app, &post, "eve@example.test").await.secret();
        let [id, end, signature] = secret.split('.').collect::<Vec<_>>()[..] else {
            panic!("{secret}")
        };
        assert_eq!(id, eve.id.to_string());
        let later = end.parse::<i64>().unwrap() + 1;
        let turned = if signature.starts_with('0') { "1" } else { "0" };
        for other in [
            // Somebody else's id, a later end, another signature.
            format!("{}.{end}.{signature}", ada.id),
            format!("{id}.{later}.{signature}"),
            format!("{id}.{end}.{turned}{}", &signature[1..]),
            // The same in another spelling.
            format!("0{secret}"),
            format!("+{secret}"),
            format!("{id}.0{end}.{signature}"),
            format!("{id}.{end}.{}", signature.to_uppercase()),
            format!("{secret}.x"),
            format!("{secret}0"),
            format!("{id}.{end}.{}", &signature[..62]),
            format!("{id}.{end}."),
            format!("{id}.{end}"),
            format!("#{secret}"),
            format!("{id}\u{0660}.{end}.{signature}"),
            String::new(),
            "x".repeat(60_000),
            format!("{}.{end}.{signature}", "9".repeat(20)),
            format!("{id}.{}.{signature}", "9".repeat(40_000)),
        ] {
            // An upper-case signature is another text, though it is the same number.
            assert_eq!(looked_at(&app, &other).await, Value::Null, "{:.90}", other);
            set(&app, &other, ANOTHER).await.assert_exact_json(dead());
        }
        // A form of another shape sets nothing.
        for body in [
            json!({}),
            json!({ "link": null, "password": null }),
            json!({ "link": [secret], "password": "x" }),
        ] {
            let answer = app.post(NEW).json(body).await;
            assert!(answer.status() == 422 || answer.json() == dead(), "{}", answer.text());
        }
        assert_eq!(looked_at(&app, &secret).await, "eve@example.test");
        // Over the limit of a small form, whoever sends it.
        let answer = app.post(LOOK).json(json!({ "link": "x".repeat(100_000) })).await;
        answer.assert_status(413);

        Ok(())
    })
    .await
}

#[laravel::test]
async fn the_password_is_held_to_the_rule_and_the_link_waits_for_a_better_one() -> laravel::Result<()> {
    let post = Post::default();
    let app = host(&post);
    app.scope(async || {
        account("Ada", true).await?;
        let secret = link_for(&app, &post, "ada@example.test").await.secret();
        let long = "é".repeat(40);
        for (password, why) in [
            ("", "Type a new password."),
            ("short", "Password must be at least 8 characters."),
            ("          ", "A password can't be spaces alone."),
            (
                long.as_str(),
                "Password can be at most 72 bytes, which is fewer characters when they aren't plain letters.",
            ),
        ] {
            let answer = set(&app, &secret, password).await;
            answer.assert_ok().assert_exact_json(json!({ "wrong": why }));
        }
        // Sent as it is, and not as the page sends it.
        let answer = app
            .post(NEW)
            .json(json!({ "link": secret, "password": "not in quotes" }))
            .await;
        answer.assert_exact_json(json!({ "wrong": "Type a new password." }));
        set(&app, &secret, ANOTHER)
            .await
            .assert_exact_json(json!({ "to": "/admin/login" }));

        Ok(())
    })
    .await
}

// ── The browser it is opened in ─────────────────────────────────────────────────────────────

#[laravel::test]
async fn somebody_else_who_is_signed_in_stays_so_and_becomes_nobody_else() -> laravel::Result<()> {
    let post = Post::default();
    let app = host(&post);
    app.scope(async || {
        let ada = account("Ada", true).await?;
        account("Ben", true).await?;
        let adas = enter(&app, "Ada").await;
        let secret = link_for(&app, &post, "ben@example.test").await.secret();
        app.get(NEW).with_cookies_from(&adas).await.assert_ok();
        let done = app
            .post(NEW)
            .with_cookies_from(&adas)
            .json(sent(&secret, ANOTHER))
            .await;
        // The page says it is done.
        done.assert_exact_json(json!({ "to": null }));
        let next = app.get("/admin/profile").with_cookies_from(&adas).await;
        next.assert_ok().assert_authenticated_as(&ada);
        assert!(signs_in(&app, "ben@example.test", ANOTHER).await);
        assert!(signs_in(&app, "ada@example.test", PASSWORD).await);

        // Their own: the session ends with the password that opened it.
        post.letters(1).await;
        let secret = link_for(&app, &post, "ada@example.test").await.secret();
        let done = app
            .post(NEW)
            .with_cookies_from(&adas)
            .json(sent(&secret, ANOTHER))
            .await;
        done.assert_exact_json(json!({ "to": "/admin/login" })).assert_guest();
        let page = app.get("/admin/login").with_cookies_from(&done).await;
        page.assert_ok().assert_see("Your password has been reset.");
        app.get("/admin")
            .with_cookies_from(&adas)
            .await
            .assert_redirect_to("/admin/login");

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_form_from_another_site_does_nothing() -> laravel::Result<()> {
    let post = Post::default();
    let app = host(&post);
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let secret = link_for(&app, &post, "ada@example.test").await.secret();
        app.travel(61.seconds());
        for site in ["cross-site", "same-site"] {
            let asked = app
                .post(LOST)
                .header("sec-fetch-site", site)
                .form([("email", "ada@example.test")])
                .await;
            asked.assert_status(403);
            let set = app
                .post(NEW)
                .header("sec-fetch-site", site)
                .json(sent(&secret, ANOTHER))
                .await;
            set.assert_status(403);
            let looked = app
                .post(LOOK)
                .header("sec-fetch-site", site)
                .json(json!({ "link": secret }))
                .await;
            looked.assert_status(403);
        }
        post.none().await;
        assert_eq!(named("Ada").await?.password.as_str(), ada.password.as_str());

        Ok(())
    })
    .await
}

// ── How often ───────────────────────────────────────────────────────────────────────────────

#[laravel::test]
async fn a_flood_neither_fills_a_mailbox_nor_keeps_the_person_from_a_link() -> laravel::Result<()> {
    let post = Post::default();
    let app = host(&post);
    app.scope(async || {
        account("Ada", true).await?;
        let mut sent_at = Vec::new();
        let mut newest = String::new();
        let mut last = None;
        let statements = Statements::listen();
        // Somebody asks every four minutes for two days, each time from another address.
        for number in 0..(2 * 24 * 15_u32) {
            let from = format!("203.0.{}.{}", number / 250, number % 250 + 1);
            statements.taken();
            app.post(LOST)
                .with_ip(from.parse::<std::net::IpAddr>().unwrap())
                .form([("email", "ada@example.test")])
                .await
                .assert_redirect_to(LOST);
            // It is looked up beside the answer: once her count was read, and written if it is time.
            for _ in 0..5_000 {
                laravel::task::sleep(1.milliseconds()).await;
                if statements
                    .taken()
                    .1
                    .iter()
                    .any(|sql| sql.contains("admin_password_links"))
                {
                    break;
                }
            }
            // A test has one connection, so what the look-up writes next stands in line before these.
            let mut written: Option<i64> = None;
            for _ in 0..4 {
                written = db::table("admin_password_links").value("sent_at").await?;
            }
            if written != last {
                last = written;
                sent_at.push(number * 4);
                newest = post.letter().await.secret();
            }
            assert!(post.taken().is_empty());
            // Whatever they do, the newest link in her mailbox works.
            if number % 24 == 0 {
                assert_eq!(
                    looked_at(&app, &newest).await,
                    "ada@example.test",
                    "after {} minutes",
                    number * 4
                );
            }
            app.travel(4.minutes());
        }
        assert_eq!(sent_at, [0, 4, 12, 44, 164, 884, 2084], "minutes");
        // She uses it, and asking counts afresh: her new password is another account to a link.
        set(&app, &newest, ANOTHER)
            .await
            .assert_exact_json(json!({ "to": "/admin/login" }));
        post.letter().await;
        link_for(&app, &post, "ada@example.test").await;

        Ok(())
    })
    .await
}

#[laravel::test]
async fn the_count_for_a_person_outlives_the_cache() -> laravel::Result<()> {
    let post = Post::default();
    let app = host(&post);
    app.scope(async || {
        account("Ada", true).await?;
        link_for(&app, &post, "ada@example.test").await;
        laravel::cache::flush().await?;
        ask(&app, "ada@example.test").await;
        post.none().await;

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_visitor_has_twenty_at_once_and_nobody_elses_are_counted_with_them() -> laravel::Result<()> {
    let post = Post::default();
    let app = host(&post);
    app.scope(async || {
        account("Ada", true).await?;
        let from = |ip: &str, email: String| {
            app.post(LOST)
                .with_ip(ip.parse::<std::net::IpAddr>().unwrap())
                .form([("email", email)])
        };
        for number in 0..20 {
            let answer = from("203.0.113.7", format!("nobody{number}@example.test")).await;
            assert!(
                said(&answer).starts_with("If an account"),
                "{number}: {}",
                said(&answer)
            );
        }
        let over = "You asked for many links in a short time. Try again in a few minutes.";
        assert_eq!(said(&from("203.0.113.7", "ada@example.test".to_owned()).await), over);
        post.none().await;
        // Everybody else gets theirs, one of the same block among them.
        for other in ["203.0.113.8", "2001:db8::1"] {
            let answer = from(other, "nobody@example.test".to_owned()).await;
            assert!(said(&answer).starts_with("If an account"), "{other}");
        }
        // An IPv6 line is one visitor, however many addresses it has.
        for number in 0..19 {
            from(&format!("2001:db8::{number:x}"), "nobody@example.test".to_owned()).await;
        }
        assert_eq!(said(&from("2001:db8::ffff", "ada@example.test".to_owned()).await), over);
        // Three minutes later there is one more.
        app.travel(181.seconds());
        let answer = from("203.0.113.7", "ada@example.test".to_owned()).await;
        assert!(said(&answer).starts_with("If an account"));
        post.letter().await;
        assert_eq!(said(&from("203.0.113.7", "ada@example.test".to_owned()).await), over);

        // Behind a proxy nobody named, every visitor comes from one address: nobody is counted.
        for _ in 0..60 {
            let answer = from("10.0.0.2", "nobody@example.test".to_owned()).await;
            assert!(said(&answer).starts_with("If an account"));
        }

        Ok(())
    })
    .await
}

/// Whoever has more asked than can be looked at fills nothing but their own time: the memory it may
/// take has an end, everybody is told the same meanwhile, and a look-up that never answers is given up.
#[laravel::test]
async fn asks_that_pile_up_have_an_end() -> laravel::Result<()> {
    let post = Post::default();
    let open = Open::default();
    let app = that_suspends(&post, &open);
    app.scope(async || {
        account("Ada", true).await?;
        *open.hangs_for.lock().unwrap() = Some("hangs@example.test".to_owned());
        let began = std::time::Instant::now();
        for number in 0..1_000 {
            assert!(said(&ask(&app, "hangs@example.test").await).starts_with("If an account"));
            // Two are looked at, and the others wait for them.
            while number == 1 && *open.hangs.lock().unwrap() < 2 {
                laravel::task::sleep(10.milliseconds()).await;
            }
        }
        for email in ["ada@example.test", "nobody@example.test"] {
            assert!(said(&ask(&app, email).await).starts_with("Too many people are asking"));
        }
        // As if whatever hung answered again: those that wait are looked at, once the two that were
        // begun have had their time.
        *open.hangs_for.lock().unwrap() = None;
        for _ in 0..150 {
            laravel::task::sleep(100.milliseconds()).await;
            if said(&ask(&app, "ada@example.test").await).starts_with("If an account") {
                post.letter().await;
                assert!(began.elapsed().as_secs() >= 9, "nothing hung");
                assert_eq!(*open.hangs.lock().unwrap(), 2);
                return Ok(());
            }
        }
        panic!("nobody can ask any more");
    })
    .await
}

async fn runs(sql: &str) -> laravel::Result<()> {
    db::default_connection()?
        .query(db::AssertSqlSafe(sql.to_owned()))
        .unprepared()
        .await
        .map(drop)
}

/// How many statements wait for a table or a row at the server, and for how many seconds the oldest of them does.
async fn wait_at_the_server() -> laravel::Result<(i64, i64)> {
    let waits = if database().0 == "postgres" {
        "select count(*), coalesce(max(extract(epoch from clock_timestamp() - query_start)), 0)::bigint from \
         pg_stat_activity where datname = current_database() and wait_event_type = 'Lock'"
    } else {
        "select count(*), cast(coalesce(max(time), 0) as signed) from information_schema.processlist where db = database() \
         and (state like 'Waiting for%lock' or state = 'updating')"
    };

    Ok(db::default_connection()?
        .query(waits)
        .select_one_as()
        .await?
        .unwrap_or_default())
}

/// An application as it is served, on a database of its own, with one account.
async fn served(name: &str, post: &Post) -> laravel::Result<Application> {
    served_with(name, post, "CACHE_STORE", "memory").await
}

/// The same with its cache in the database.
async fn served_with_a_cache(name: &str, post: &Post) -> laravel::Result<Application> {
    served_with(name, post, "CACHE_STORE", "database").await
}

async fn served_with(name: &str, post: &Post, key: &str, value: &str) -> laravel::Result<Application> {
    served_as(name, |app| {
        with_post(app, post)
            .with_env(key, value)
            .with_auth(|auth, _| {
                auth.session::<laravel::model::Users<Account>>();
            })
            .with_providers(|providers| {
                providers.add(otwdesign_admin::service_provider::<Account>());
            })
    })
    .await
}

async fn served_as(
    name: &str,
    is: impl FnOnce(ApplicationBuilder) -> ApplicationBuilder,
) -> laravel::Result<Application> {
    on_a_database_of_its_own(name).await?;
    let (connection, url) = database();
    let (server, _) = url.rsplit_once('/').expect("the address names a database");
    let app = Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_env("APP_ENV", "staging")
        .with_env("DB_CONNECTION", &connection)
        .with_env("DATABASE_URL", format!("{server}/{name}"))
        .with_migrations(migrations());
    let app = is(app).create();
    app.scope(async || {
        app.command("migrate --force").await.assert_exit_code(0);

        account("Ada", true).await
    })
    .await?;

    Ok(app)
}

/// Two are looked at at a time while something holds `held`, and each is given up after so many seconds. Nothing of theirs is at
/// the server for longer than `ends_after`, where it is ended, and beside the two there is only what isn't ended yet.
async fn none_stays(given_up_after: i64, ends_after: i64, held: &str) -> laravel::Result<()> {
    // One comes after the other in each of the two places.
    let at_once = 2 * (1 + ends_after / given_up_after);
    let seconds = given_up_after + ends_after + 2;
    let (began, mut most) = (std::time::Instant::now(), 0);
    while began.elapsed().as_secs() < seconds.unsigned_abs() {
        let (wait, oldest) = wait_at_the_server().await?;
        // It is the server's clock, which a busy machine here doesn't slow. The server may look only once in a second.
        assert!(
            oldest <= ends_after + 2,
            "one waits for {oldest} s at the server: {held}"
        );
        assert!(wait <= at_once, "{wait} wait at the server: {held}");
        most = most.max(wait);
        laravel::task::sleep(100.milliseconds()).await;
    }
    assert!(most >= 2, "two are looked at at a time, and here {most} were: {held}");

    Ok(())
}

/// A backup or a change of its columns may hold a table for minutes. Whoever asks for links meanwhile, and any stranger
/// may, has two looked for at a time, and none of them stays at the server once it is given up here: that ends it a second
/// later than the admin gives it up, and for so long it stands beside the one that comes after it.
#[laravel::test]
async fn what_strangers_ask_does_not_pile_up_at_the_server() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let post = Post::default();
    let app = served_with_a_cache("admin_lost_held", &post).await?;
    app.scope(async || {
        // He holds no role, so he can't sign in, which the log says once in an hour: the cache counts it.
        account("Ben", false).await?;
        // The first request finds out whether the cache keeps what it is given.
        ask(&app, "nobody@example.test").await;
        // A look has ten seconds, and what is noted after it five. Whether somebody may sign in is a look of the admin's own
        // as well.
        for (table, email, given_up_after) in [
            ("accounts", "ada@example.test", 10),
            ("model_has_roles", "ada@example.test", 10),
            ("cache", "ben@example.test", 5),
            ("admin_password_links", "ada@example.test", 5),
        ] {
            let mut holds = db::begin().await?;
            holds
                .scope(async |_| {
                    if database().0 == "postgres" {
                        runs(&format!("lock table {table} in access exclusive mode")).await
                    } else {
                        runs(&format!("lock tables {table} write")).await
                    }
                })
                .await?;
            for _ in 0..12 {
                assert!(said(&ask(&app, email).await).starts_with("If an account"));
            }
            none_stays(given_up_after, given_up_after + 1, table).await?;
            if database().0 != "postgres" {
                holds.scope(async |_| runs("unlock tables").await).await?;
            }
            holds.rollback().await?;
        }
        // Those that were not given up are looked at, and one of them has a link.
        post.letter().await;

        Ok(())
    })
    .await
}

/// The same where it is the person's row that something holds, in a transaction of the application's.
#[laravel::test]
async fn a_turn_that_waits_for_a_row_does_not_stay_at_the_server() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let post = Post::default();
    let app = served("admin_lost_row", &post).await?;
    app.scope(async || {
        ask(&app, "ada@example.test").await;
        post.letter().await;
        // So long ago that the next is due.
        db::table("admin_password_links").update(values! { sent_at: 0 }).await?;
        let mut holds = db::begin().await?;
        holds
            .scope(async |_| db::table("admin_password_links").update(values! { sent_at: 1 }).await)
            .await?;
        for asked in 0..12 {
            assert!(said(&ask(&app, "ada@example.test").await).starts_with("If an account"));
            if asked == 0 {
                // The second begins while the first waits. Were the row named by the person's key, it would wait on MySQL for
                // what the first has of that index, and then for the row, each for all the time there is.
                laravel::task::sleep(2.seconds()).await;
            }
        }
        none_stays(5, 6, "a row").await?;

        holds.rollback().await
    })
    .await
}

/// A look asks two questions, whose address it is and what they may do, and has ten seconds for both. Where the first has
/// waited for most of that, the second is told at the server what is left, and isn't there long after the look is given up.
#[laravel::test]
async fn the_second_question_of_a_look_has_what_the_first_left() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let post = Post::default();
    let app = served("admin_lost_second", &post).await?;
    app.scope(async || {
        let on_postgres = database().0 == "postgres";
        let mut held = Vec::new();
        for table in ["accounts", "model_has_roles"] {
            let mut holds = db::begin().await?;
            let locks = if on_postgres {
                format!("lock table {table} in access exclusive mode")
            } else {
                format!("lock tables {table} write")
            };
            holds.scope(async |_| runs(&locks).await).await?;
            held.push(holds);
        }
        let lets_go = async |mut holds: db::Transaction<'static>| {
            if !on_postgres {
                holds.scope(async |_| runs("unlock tables").await).await?;
            }

            holds.rollback().await
        };
        let roles = held.pop().expect("the table of who has which role");
        let accounts = held.pop().expect("that of the accounts");

        ask(&app, "ada@example.test").await;
        let began = std::time::Instant::now();
        laravel::task::sleep(6.seconds()).await;
        lets_go(accounts).await?;
        laravel::task::sleep(1.seconds()).await;
        assert_eq!(wait_at_the_server().await?.0, 1, "the second question waits");
        // Given up after ten, with a second for the server and one for how often it looks.
        laravel::task::sleep((13_500 - i64::try_from(began.elapsed().as_millis()).unwrap()).milliseconds()).await;
        assert_eq!(wait_at_the_server().await?.0, 0, "nobody waits for its answer any more");

        lets_go(roles).await
    })
    .await
}

/// The mail service refuses many at the same moment while something holds the table of what was sent: what is noted
/// about each waits for a connection as the looks do, and leaves the application the rest.
#[laravel::test]
async fn what_is_noted_of_refused_mails_leaves_connections() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let post = Post::default();
    let app = served_with("admin_lost_refused", &post, "DB_MAX_CONNECTIONS", "5").await?;
    app.scope(async || {
        let names: Vec<_> = (0..12).map(|nth| format!("n{nth}@example.test")).collect();
        for nth in 0..12 {
            account(&format!("N{nth}"), true).await?;
        }
        for email in &names {
            ask(&app, email).await;
        }
        post.letters(12).await;
        // From the fifth link on, one that failed is noted.
        db::table("admin_password_links").update(values! { sent: 5 }).await?;
        app.travel(21.hours());
        post.state().mood = Mood::HoldsBack;
        for email in &names {
            ask(&app, email).await;
        }
        for _ in 0..500 {
            if post.state().asked == 24 {
                break;
            }
            laravel::task::sleep(20.milliseconds()).await;
        }
        assert_eq!(post.state().asked, 24, "a mail for each");

        let mut holds = db::begin().await?;
        holds
            .scope(async |_| {
                if database().0 == "postgres" {
                    runs("lock table admin_password_links in access exclusive mode").await
                } else {
                    runs("lock tables admin_password_links write").await
                }
            })
            .await?;
        post.state().mood = Mood::Fails;
        let waiting = async || {
            let wait = laravel::task::timeout(2.seconds(), wait_at_the_server()).await;

            wait.expect("a connection for the rest")
        };
        for _ in 0..100 {
            if waiting().await?.0 >= 2 {
                break;
            }
            laravel::task::sleep(50.milliseconds()).await;
        }
        laravel::task::sleep(500.milliseconds()).await;
        assert_eq!(waiting().await?.0, 2);
        if database().0 != "postgres" {
            holds.scope(async |_| runs("unlock tables").await).await?;
        }
        holds.rollback().await?;
        for _ in 0..500 {
            let is_noted = db::table("admin_password_links").filter(col("sent").eq(4));
            if is_noted.count().await? == 12 {
                return Ok(());
            }
            laravel::task::sleep(20.milliseconds()).await;
        }
        panic!("each is noted once there is room");
    })
    .await
}

/// An application may write as it finds somebody: it makes their account, from a directory of its own. That is kept, and
/// so the link that is mailed to them opens it.
#[laravel::test]
async fn what_the_application_writes_as_it_finds_somebody_is_kept() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let post = Post::default();
    let open = Open {
        comes_first: Some("bea@example.test"),
        ..Open::default()
    };
    let app = served_as("admin_lost_finds", |app| finds_by(&open, with_post(app, &post))).await?;
    app.scope(async || {
        let secret = link_for(&app, &post, "bea@example.test").await.secret();
        assert_eq!(db::table("accounts").count().await?, 2, "their account is there");
        set(&app, &secret, ANOTHER).await.assert_ok();
        assert!(signs_in(&app, "bea@example.test", ANOTHER).await);

        Ok(())
    })
    .await
}

/// A backup holds the cache's table, or the server it is on says nothing: whoever is counted there waits. The two who are
/// looked at are given up with that, and whoever comes after them has a link.
#[laravel::test]
async fn who_waits_for_the_cache_keeps_nobody_from_a_link() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let post = Post::default();
    let app = served_with_a_cache("admin_lost_cache", &post).await?;
    app.scope(async || {
        for name in ["Ben", "Cy"] {
            // They hold no role, so they can't sign in, which the log says once in an hour.
            account(name, false).await?;
        }
        // The first request finds out whether the cache keeps what it is given.
        ask(&app, "nobody@example.test").await;
        let mut holds = db::begin().await?;
        holds
            .scope(async |_| {
                if database().0 == "postgres" {
                    runs("lock table cache in access exclusive mode").await
                } else {
                    runs("lock tables cache write").await
                }
            })
            .await?;
        for email in ["ben@example.test", "cy@example.test"] {
            assert!(said(&ask(&app, email).await).starts_with("If an account"));
        }
        let began = std::time::Instant::now();
        while wait_at_the_server().await?.0 < 2 {
            assert!(began.elapsed().as_secs() < 5, "both wait for the cache");
            laravel::task::sleep(50.milliseconds()).await;
        }
        ask(&app, "ada@example.test").await;
        assert_eq!(post.letter().await.to, "ada@example.test");
        if database().0 != "postgres" {
            holds.scope(async |_| runs("unlock tables").await).await?;
        }
        holds.rollback().await
    })
    .await
}

/// Finding somebody took most of the time there is for that, and their turn for a link takes a while too. It has a time of
/// its own: were it given up just as it is kept, no link would come, and none for whoever asks again.
#[laravel::test]
async fn a_turn_has_its_own_time_however_long_the_look_took() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let post = Post::default();
    let open = Open {
        takes: std::time::Duration::from_secs(7),
        ..Open::default()
    };
    let app = served_as("admin_lost_slow_turn", |app| finds_by(&open, with_post(app, &post))).await?;
    app.scope(async || {
        let trigger = "create trigger takes_long before insert on admin_password_links for each row";
        if database().0 == "postgres" {
            runs(
                "create function takes_long() returns trigger language plpgsql as $$ begin perform pg_sleep(4); return \
                 new; end $$",
            )
            .await?;
            runs(&format!("{trigger} execute procedure takes_long()")).await?;
        } else {
            runs(&format!("{trigger} begin do sleep(4); end")).await?;
        }
        ask(&app, "ada@example.test").await;
        laravel::task::sleep(8.seconds()).await;
        assert_eq!(post.letter().await.to, "ada@example.test");

        Ok(())
    })
    .await
}

/// The database ends one of two transactions that wait for each other, whatever the other is about. Whoever asked for a
/// link then has one all the same.
#[laravel::test]
async fn a_turn_that_the_database_ended_for_something_else_is_taken_again() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let post = Post::default();
    let app = served("admin_lost_deadlock", &post).await?;
    app.scope(async || {
        // The first row that is written ends as in a deadlock. How often one was is no part of any transaction.
        if database().0 == "postgres" {
            runs("create sequence written").await?;
            runs(
                "create function ends_the_first() returns trigger language plpgsql as $$ begin if nextval('written') = 1 \
                 then raise exception 'deadlock detected' using errcode = '40P01'; end if; return new; end $$",
            )
            .await?;
            runs(
                "create trigger ends_the_first before insert on admin_password_links for each row execute procedure \
                 ends_the_first()",
            )
            .await?;
        } else {
            runs("create table written (n int) engine=MyISAM").await?;
            runs(
                "create trigger ends_the_first before insert on admin_password_links for each row begin insert into \
                 written values (1); if (select count(*) from written) = 1 then signal sqlstate '40001' set mysql_errno = \
                 1213, message_text = 'Deadlock found'; end if; end",
            )
            .await?;
        }
        ask(&app, "ada@example.test").await;
        assert_eq!(post.letter().await.to, "ada@example.test");
        // One that has a link, and asks again, is sent no other.
        ask(&app, "ada@example.test").await;
        post.none().await;

        Ok(())
    })
    .await
}

/// The application deletes people in a transaction of its own that goes on for a while. Whoever asks for a link
/// meanwhile is sent one, and sets a password with it; and what was written about those who are deleted after that
/// transaction first looked at the database is gone with them. MySQL and MariaDB lock the place where a row belongs that
/// they don't find, and the row of anybody who never asked before may belong there.
#[laravel::test]
async fn people_deleted_in_a_long_transaction_keep_nobody_from_a_link() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let post = Post::default();
    let app = served("admin_lost_deleted", &post).await?;
    app.scope(async || {
        for name in ["Ben", "Cy", "Dan"] {
            account_as(name, "editor").await?;
        }
        let mut goes_on = db::begin().await?;
        goes_on.scope(async |_| Account::query().count().await).await?;
        link_for(&app, &post, "dan@example.test").await;
        goes_on
            .scope(async |_| {
                named("Ben").await?.delete().await?;
                named("Dan").await?.delete().await
            })
            .await?;

        let began = std::time::Instant::now();
        let secret = link_for(&app, &post, "cy@example.test").await.secret();
        set(&app, &secret, "another password").await.assert_ok();
        assert!(began.elapsed().as_secs() < 3, "it waited: {:?}", began.elapsed());

        goes_on.commit().await?;
        let cy = named("Cy").await?.id.to_string();
        for _ in 0..50 {
            if db::table("admin_password_links").pluck::<String>("user_id").await? == [&*cy] {
                return Ok(());
            }
            laravel::task::sleep(100.milliseconds()).await;
        }

        panic!("something is left of those who are gone");
    })
    .await
}

// ── The mail service ────────────────────────────────────────────────────────────────────────

#[laravel::test]
async fn a_slow_mail_service_holds_nobody_up() -> laravel::Result<()> {
    let post = Post::default();
    // The queue that sends while something is queued.
    let app = with_post(bare(), &post).with_env("QUEUE_CONNECTION", "sync").create();
    app.scope(async || {
        account("Ada", true).await?;
        account("Ben", true).await?;
        post.state().mood = Mood::Hangs;
        let started = std::time::Instant::now();
        for email in ["ada@example.test", "nobody@example.test", "ada@example.test"] {
            assert!(said(&ask(&app, email).await).starts_with("If an account"));
        }
        assert!(started.elapsed().as_secs() < 5);
        for _ in 0..200 {
            if post.state().asked == 1 {
                break;
            }
            laravel::task::sleep(10.milliseconds()).await;
        }
        assert_eq!(post.state().asked, 1);
        // While that mail hangs, somebody else gets theirs, and signing in works.
        post.state().mood = Mood::Well;
        link_for(&app, &post, "ben@example.test").await;
        assert!(signs_in(&app, "ada@example.test", PASSWORD).await);

        Ok(())
    })
    .await
}

/// The names of a table's columns. What the framework asks PostgreSQL for them, 11 has no answer for.
async fn columns(table: &str) -> laravel::Result<Vec<String>> {
    let database = db::default_connection()?;
    if database.driver() != db::Driver::Postgres {
        let columns = database.schema().columns(table).await?;

        return Ok(columns.into_iter().map(|column| column.name).collect());
    }

    database
        .query(
            "select attname::text from pg_attribute where attrelid = $1::regclass and attnum > 0 and not attisdropped",
        )
        .bind(table.to_owned())
        .select_as()
        .await
}

/// Every value in every table, as text.
async fn stored() -> laravel::Result<String> {
    let database = db::default_connection()?;
    let (quote, text) = match database.driver() {
        db::Driver::MySql | db::Driver::MariaDb => ('`', "char"),
        _ => ('"', "text"),
    };
    let mut all = String::new();
    for table in database.schema().tables().await? {
        for column in columns(&table.name).await? {
            let sql = format!(
                "select cast({quote}{column}{quote} as {text}) from {quote}{}{quote}",
                table.name
            );
            let values: Vec<Option<String>> = database.query(db::AssertSqlSafe(sql)).select_as().await?;
            for value in values.into_iter().flatten() {
                all.push_str(&format!("{}.{column}: {value}\n", table.name));
            }
        }
    }

    Ok(all)
}

/// Whoever reads the database, or a copy of it, has no link and no password: not after a mail that
/// failed, in words that quote it, and not after all of it.
#[laravel::test]
async fn nothing_that_opens_an_account_is_stored() -> laravel::Result<()> {
    let post = Post::default();
    let app = with_post(bare(), &post)
        .with_envs([
            ("QUEUE_CONNECTION", "database"),
            ("CACHE_STORE", "database"),
            ("SESSION_DRIVER", "database"),
        ])
        .create();
    app.scope(async || {
        account("Ada", true).await?;
        post.state().mood = Mood::Fails;
        ask(&app, "ada@example.test").await;
        for _ in 0..200 {
            if post.state().asked == 1 {
                break;
            }
            laravel::task::sleep(10.milliseconds()).await;
        }
        post.state().mood = Mood::Well;
        laravel::task::sleep(100.milliseconds()).await;
        app.travel(1.minutes());
        // No worker runs here: the link goes out without one.
        let secret = link_for(&app, &post, "ada@example.test").await.secret();
        set(&app, &secret, ANOTHER).await.assert_ok();
        // What tells them that it was done waits for one, and holds no secret.
        for _ in 0..200 {
            if db::table("jobs").count().await? > 0 {
                break;
            }
            laravel::task::sleep(10.milliseconds()).await;
        }
        let all = stored().await?;
        for there in ["accounts.email: ada@example.test", "jobs.payload", "sessions.payload"] {
            assert!(all.contains(there), "{there}");
        }
        for secret in ["new-password#", &secret, &secret[secret.len() - 64..], ANOTHER] {
            let found: Vec<&str> = all.lines().filter(|line| line.contains(secret)).collect();
            assert!(found.is_empty(), "{found:#?}");
        }

        Ok(())
    })
    .await
}

/// Asks for a link for Ada `minutes` after the last time, and says whether the mail was given one to send.
async fn asks_after(app: &Application, post: &Post, minutes: i64) -> bool {
    app.travel(minutes.minutes());
    let before = post.state().asked;
    let answer = ask(app, "ada@example.test").await;
    assert!(said(&answer).starts_with("If an account"));
    laravel::task::sleep(250.milliseconds()).await;

    post.state().asked > before
}

/// An error is no proof that nothing went: the mail may be delivered, and only the answer lost. Each ask would
/// mail the person again, past the limit.
#[laravel::test]
async fn a_mail_that_fails_may_have_gone_so_it_counts() -> laravel::Result<()> {
    let post = Post::default();
    let app = host(&post);
    app.scope(async || {
        account("Ada", true).await?;
        post.state().mood = Mood::TakesAndFails;
        assert!(asks_after(&app, &post, 0).await);
        for _ in 0..3 {
            assert!(!asks_after(&app, &post, 0).await);
        }
        for (minutes, goes) in [
            (1, true),
            (4, false),
            (1, true),
            (29, false),
            (1, true),
            (119, false),
            (1, true),
        ] {
            assert_eq!(asks_after(&app, &post, minutes).await, goes, "{minutes} minutes later");
        }
        post.letters(5).await;

        Ok(())
    })
    .await
}

/// Whoever asked while the mail was broken has no link to use meanwhile. So after a mail that failed the wait
/// grows to two hours and no further, whoever asked and however often.
#[laravel::test]
async fn whoever_asks_while_the_mail_is_broken_waits_two_hours_at_most() -> laravel::Result<()> {
    let post = Post::default();
    let app = host(&post);
    app.scope(async || {
        account("Ada", true).await?;
        for mood in [Mood::Fails, Mood::TakesAndFails] {
            // A stranger asks for her every half hour, for a day and a half.
            post.state().mood = mood;
            for _ in 0..(36 * 2) {
                app.travel(30.minutes());
                ask(&app, "ada@example.test").await;
                laravel::task::sleep(30.milliseconds()).await;
            }
            post.state().mood = Mood::Well;
            post.taken();
            // It works again. She has her link after two hours at the latest, and its wait is a usual one.
            let mut tries = Vec::new();
            for _ in 0..13 {
                tries.push(asks_after(&app, &post, 10).await);
            }
            assert_eq!(tries.iter().filter(|goes| **goes).count(), 1, "{mood:?}: {tries:?}");
            post.letter().await;
            app.travel(8.days());
        }

        Ok(())
    })
    .await
}

#[laravel::test]
async fn where_mail_reaches_nobody_everybody_is_told_and_no_link_is_made() -> laravel::Result<()> {
    let post = Post::default();
    let app = host(&post);
    app.scope(async || {
        account("Ada", true).await?;
        let why = "This site can't send email at the moment, so no link can be sent. Ask an administrator of the site";
        for reaches in [Reaches::Nobody, Reaches::SwitchedOff] {
            post.state().reaches = reaches;
            let page = app.get(LOST).await;
            page.assert_ok().assert_see(why).assert_dont_see("Get New Password");
            for email in ["ada@example.test", "nobody@example.test"] {
                let answer = ask(&app, email).await;
                assert!(said(&answer).starts_with(why), "{reaches:?}");
                let page = app.get(LOST).with_cookies_from(&answer).await;
                assert_eq!(page.text().matches("so no link can be sent").count(), 1);
            }
            post.none().await;
            assert_eq!(post.state().asked, 0);
            assert_eq!(
                db::table("admin_password_links").count().await?,
                0,
                "nobody's turn is used up"
            );
        }

        // Not knowing is no "no": the usual answer, and the mail.
        post.state().reaches = Reaches::CantTell;
        app.get(LOST)
            .await
            .assert_see("Get New Password")
            .assert_dont_see("send email");
        let answer = ask(&app, "ada@example.test").await;
        assert!(said(&answer).starts_with("If an account"));
        post.letter().await;

        Ok(())
    })
    .await
}

// ── Switched off, and an application's own ──────────────────────────────────────────────────

#[laravel::test]
async fn switched_off_there_is_no_link_and_no_page() -> laravel::Result<()> {
    for (setting, login, link) in [
        (Some("false"), None, None),
        (Some(""), None, None),
        (Some("/forgot-password"), None, Some("/forgot-password")),
        (
            Some("https://id.example.com/lost?site=1"),
            None,
            Some("https://id.example.com/lost?site=1"),
        ),
        (None, None, Some(LOST)),
        // Beside a sign-in page of the application's own, only when it is asked for.
        (None, Some("/login"), None),
        (Some("true"), Some("/login"), Some("")),
    ] {
        let post = Post::default();
        let mut app = with_post(bare(), &post);
        if let Some(setting) = setting {
            app = that_says(app, setting);
        }
        if let Some(login) = login {
            app = app.with_env("ADMIN_LOGIN", login);
        }
        let app = app.create();
        app.scope(async || {
            let ada = account("Ada", true).await?;
            let ben = account("Ben", true).await?;
            let own = link == Some(LOST) || link == Some("");
            if login.is_none() {
                let page = app.get("/admin/login").await;
                page.assert_inertia().equals("lost", json!(link));
            }
            for path in [LOST, NEW] {
                let status = app.get(path).await.status();
                assert_eq!(status == 200, own, "{setting:?} {login:?} {path}: {status}");
            }
            for path in [LOST, NEW, LOOK] {
                let status = app.post(path).json(json!({ "email": ada.email })).await.status();
                assert_eq!(
                    status == 404 || status == 405 || status == 302,
                    !own || path == LOST,
                    "{setting:?} {path}: {status}"
                );
            }
            // Nor can a manager have one sent.
            let sent = app
                .post("/admin/users/bulk")
                .acting_as(&ada)
                .with_session(typed_by(&ada))
                .form([("action", "send_reset"), ("ids[0]", &ben.id.to_string())])
                .await;
            assert_eq!(sent.status() == 302, own, "{setting:?} {login:?}: {}", sent.status());
            post.letters(if own { 2 } else { 0 }).await;

            Ok::<_, laravel::Error>(())
        })
        .await?;
    }

    Ok(())
}

#[laravel::test]
async fn an_application_sets_it_in_code_and_a_wrong_setting_stops_the_start() -> laravel::Result<()> {
    let app = bare()
        .with_config(|config, _| {
            config.section_mut::<AdminConfig>().lost_password = Some("/account/lost".to_owned());
        })
        .create();
    app.scope(async || {
        let page = app.get("/admin/login").await;
        page.assert_inertia().equals("lost", json!("/account/lost"));

        Ok::<_, laravel::Error>(())
    })
    .await?;

    for wrong in ["yes", "http://example.com/lost", "/admin/lost", "//example.com"] {
        let refused = that_says(bare(), wrong).create().boot().await;
        let why = refused.err().map(|error| error.to_string()).unwrap_or_default();
        assert!(
            why.contains("ADMIN_LOST_PASSWORD is") && why.contains(wrong),
            "{wrong}: {why}"
        );
    }

    Ok(())
}

#[laravel::test]
async fn beside_the_applications_own_sign_in_the_page_says_it_is_done() -> laravel::Result<()> {
    let post = Post::default();
    let app = that_says(with_post(bare(), &post), "true")
        .with_env("ADMIN_LOGIN", "/login")
        .create();
    app.scope(async || {
        account("Ada", true).await?;
        app.get(LOST).await.assert_see("href=\"/login\"");
        let secret = link_for(&app, &post, "ada@example.test").await.secret();
        app.get(NEW).await.assert_see("href=\"/login\"");
        let done = set(&app, &secret, ANOTHER).await;
        done.assert_exact_json(json!({ "to": null })).assert_guest();

        Ok(())
    })
    .await
}

// ── What the application does beside it ──────────────────────────────────────────────────────

/// What the application does as an account is changed, inside the change. For one of them it never ends.
async fn asks_a_service(event: Event<Updated<Account>>) -> laravel::Result<()> {
    if event.model.name == "Never" {
        std::future::pending::<()>().await;
    }

    Ok(())
}

/// What it does once the change is kept. For one of them it fails.
async fn tells_a_service(event: Event<Updated<Account>>) -> laravel::Result<()> {
    if event.model.name == "Fails" {
        return Err(laravel::Error::msg("the service doesn't answer"));
    }

    Ok(())
}

#[laravel::test]
async fn what_the_application_does_beside_it_neither_hides_nor_holds_it() -> laravel::Result<()> {
    let post = Post::default();
    let app = with_post(bare(), &post)
        .with_events(|events, _| {
            events.listen_at_dispatch(asks_a_service);
            events.listen(tells_a_service);
        })
        .create();
    app.scope(async || {
        // It failed when the password was set already: the person is told what is so, on the page and by the mail.
        account("Fails", true).await?;
        let secret = link_for(&app, &post, "fails@example.test").await.secret();
        let answer = set(&app, &secret, ANOTHER).await;
        answer.assert_ok();
        assert_eq!(answer.json()["to"], "/admin/login");
        assert!(post.letter().await.subject.contains("Your password was changed"));
        assert!(signs_in(&app, "fails@example.test", ANOTHER).await);

        // One that never ends: the change is given up, and neither the person's row nor the place stays taken.
        account("Never", true).await?;
        let secret = link_for(&app, &post, "never@example.test").await.secret();
        for _ in 0..2 {
            let answer = laravel::task::timeout(20.seconds(), set(&app, &secret, ANOTHER)).await?;
            assert_eq!(answer.status().as_u16(), 504, "{}", answer.text());
        }
        assert!(signs_in(&app, "never@example.test", PASSWORD).await);
        post.none().await;

        Ok(())
    })
    .await
}
