//! The password at the admin's sign-in form: whose count a try is in, and what becomes of a stored
//! hash that was made under other hashing settings than the site has now.

mod common;

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use common::*;
use laravel::auth::events::CredentialsValidated;
use laravel::auth::{Auth, UserProvider};
use laravel::db;
use laravel::event::Event;
use laravel::foundation::ApplicationBuilder;
use laravel::hash::{self, Password, PasswordHash};
use laravel::model::update;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use laravel::validation::Valid;

#[laravel::input]
#[validate(anyone)]
struct Own {
    #[validate(required)]
    email: String,
    #[validate(required)]
    password: Password,
}

/// The application's own sign-in, as the framework's guide has it.
async fn own_sign_in(auth: Auth<Account>, Valid(form): Valid<Own>) -> laravel::Result<&'static str> {
    auth.attempt(&form.email, &form.password).await?;

    Ok("Signed in.")
}

async fn typed(app: &Application, at: &str, email: &str, password: &str) -> TestResponse {
    app.post(at)
        .from("/admin/login")
        .form([("email", email), ("password", password)])
        .await
}

fn said(response: &TestResponse) -> String {
    response.session("errors").map(ToString::to_string).unwrap_or_default()
}

/// The admin's five tries are the admin's: whoever used up those of the application's own sign-in
/// page has all of them here.
#[laravel::test]
async fn the_tries_of_the_applications_own_sign_in_are_not_the_admins() -> laravel::Result<()> {
    let app = bare()
        .with_routing(|routing, _| {
            routing.web(|route| {
                route.post("/own-sign-in", own_sign_in);
            });
        })
        .create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        for _ in 0..5 {
            typed(&app, "/own-sign-in", &ada.email, "a guess").await.assert_guest();
        }
        // The framework's own count is used up: not even the right password is looked at there.
        typed(&app, "/own-sign-in", &ada.email, PASSWORD).await.assert_guest();

        for _ in 0..4 {
            let answer = typed(&app, "/admin/login", &ada.email, "a guess").await;
            assert!(said(&answer).contains("do not match"), "{}", said(&answer));
        }
        typed(&app, "/admin/login", &ada.email, PASSWORD)
            .await
            .assert_redirect_to("/admin")
            .assert_authenticated_as(&ada);

        Ok(())
    })
    .await
}

// ── A hash of other settings ────────────────────────────────────────────────────────────────

/// The tests hash at the least cost there is, 4, and a site of these at 5: what was stored before
/// is out of date there.
fn at_five(app: ApplicationBuilder) -> ApplicationBuilder {
    app.with_env("BCRYPT_ROUNDS", "5")
}

/// `password` as a site hashed it that has the cost 4.
async fn hashed_at_four(password: &'static str) -> laravel::Result<PasswordHash> {
    let app = Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .create();

    app.scope(async || hash::make(password).await).await
}

/// Has `account` keep `hash`, past the model and what listens to it.
async fn keeps(account: &Account, hash: &PasswordHash) -> laravel::Result<()> {
    db::table("accounts")
        .filter(db::col("id").eq(account.id))
        .update(db::values! { password: hash.as_str() })
        .await?;

    Ok(())
}

async fn stored(name: &str) -> laravel::Result<String> {
    Ok(named(name).await?.password.as_str().to_owned())
}

fn cost(hash: &str) -> &str {
    hash.split('$').nth(2).unwrap_or_default()
}

/// Whose password the application was told was right, with the cost of the hash it was told of.
static RIGHT: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

async fn was_right(event: Event<CredentialsValidated<Account>>) {
    let hash = event.user.password.as_str();
    RIGHT
        .lock()
        .unwrap()
        .push((event.user.name.clone(), cost(hash).to_owned()));
}

#[laravel::test]
async fn whoever_signs_in_has_their_password_hashed_as_the_site_does_now() -> laravel::Result<()> {
    let old = hashed_at_four(PASSWORD).await?;
    let app = at_five(bare())
        .with_events(|events, _| {
            events.listen(was_right);
        })
        .create();
    app.scope(async || {
        let zoe = account("Zoe", true).await?;
        keeps(&zoe, &old).await?;

        // A wrong password changes nothing.
        typed(&app, "/admin/login", &zoe.email, "a guess").await.assert_guest();
        assert_eq!(stored("Zoe").await?, old.as_str());

        let session = typed(&app, "/admin/login", &zoe.email, PASSWORD).await;
        session.assert_redirect_to("/admin");
        let made = stored("Zoe").await?;
        assert_eq!(cost(&made), "05");
        assert!(hash::check(PASSWORD, &PasswordHash::from(made.clone())).await);
        // The session is one of the new hash: it goes on.
        app.get("/admin").with_cookies_from(&session).await.assert_ok();
        // It is as the site makes them now, so the next sign-in leaves it.
        typed(&app, "/admin/login", &zoe.email, PASSWORD)
            .await
            .assert_redirect_to("/admin");
        assert_eq!(stored("Zoe").await?, made);
        let told = RIGHT.lock().unwrap().clone();
        let as_now = ("Zoe".to_owned(), "05".to_owned());
        assert_eq!(told, [as_now.clone(), as_now], "each right password is told once");

        Ok(())
    })
    .await
}

/// Every query run since the last `take`.
#[derive(Clone, Default)]
struct Queries(Arc<Mutex<Vec<String>>>);

impl Queries {
    fn listen() -> Self {
        let queries = Self::default();
        let seen = queries.clone();
        db::listen(move |query| {
            seen.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(query.sql.clone());
        });

        queries
    }

    fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// The new hash is for whoever signs in. Made for somebody who may not enter as well, it would take
/// one hash longer to refuse the first right password than a wrong one, and write to the account:
/// whoever typed it could tell that it was the account's.
#[laravel::test]
async fn the_right_password_of_an_old_hash_is_refused_as_a_wrong_one_is() -> laravel::Result<()> {
    let old = hashed_at_four(PASSWORD).await?;
    let app = at_five(bare()).create();
    app.scope(async || {
        let sam = account("Sam", false).await?;
        keeps(&sam, &old).await?;
        // The first try finds more out than the next ones, whatever is typed.
        typed(&app, "/admin/login", &sam.email, "a guess").await;

        let queries = Queries::listen();
        let wrong = typed(&app, "/admin/login", &sam.email, "a guess").await;
        let of_a_wrong_one = queries.take();
        let right = typed(&app, "/admin/login", &sam.email, PASSWORD).await;
        let of_the_right_one = queries.take();
        assert_eq!(
            of_the_right_one.len(),
            of_a_wrong_one.len(),
            "the right one ran:\n  {}\na wrong one:\n  {}",
            of_the_right_one.join("\n  "),
            of_a_wrong_one.join("\n  ")
        );
        assert_eq!(said(&right), said(&wrong));
        right.assert_guest();
        assert_eq!(stored("Sam").await?, old.as_str(), "nothing is written to the account");

        Ok(())
    })
    .await
}

/// What becomes of an account right after it was found for a sign-in.
#[derive(Clone, Copy)]
enum Meanwhile {
    /// Its password is another one.
    Changed,
    /// The same password was hashed again: another sign-in of theirs did it.
    HashedAgain,
    Gone,
}

/// The application's own way to find its users, where something happens to the account between the
/// moment it is found and the moment its new hash is written.
#[derive(Clone, Default)]
struct Busy(Arc<Mutex<Option<Meanwhile>>>);

const ANOTHER: &str = "another-horse-battery";

impl UserProvider for Busy {
    type User = Account;

    async fn find(&self, id: &i64) -> laravel::Result<Option<Account>> {
        Account::find(*id).await
    }

    async fn find_for_login(&self, login: &str) -> laravel::Result<Option<Account>> {
        let found = Account::query().filter(Account::email.eq(login)).first().await?;
        let meanwhile = self.0.lock().unwrap().take();
        if let (Some(meanwhile), Some(account)) = (meanwhile, &found) {
            match meanwhile {
                Meanwhile::Changed => keeps(account, &hash::make(ANOTHER).await?).await?,
                Meanwhile::HashedAgain => keeps(account, &hash::make(PASSWORD).await?).await?,
                Meanwhile::Gone => {
                    db::table("accounts")
                        .filter(db::col("id").eq(account.id))
                        .delete()
                        .await?;
                }
            }
        }

        Ok(found)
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

/// A new hash is of the password that was typed. It is written over the hash it was typed for and
/// over no other: a password that was changed a moment ago stays the new one.
#[laravel::test]
async fn a_new_hash_puts_no_old_password_back() -> laravel::Result<()> {
    let old = hashed_at_four(PASSWORD).await?;
    let busy = Busy::default();
    let finds = busy.clone();
    let app = at_five(base())
        .with_auth(|auth, _| {
            auth.session::<Busy>();
        })
        .with_providers(|providers| {
            providers.add(otwdesign_admin::service_provider::<Account>());
        })
        .with_services(move |app| {
            app.singleton(move |_| {
                let finds = finds.clone();
                async move { Ok(finds) }
            });
        })
        .create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let sign_in = async |meanwhile| {
            keeps(&ada, &old).await?;
            *busy.0.lock().unwrap() = Some(meanwhile);
            Ok::<_, laravel::Error>(typed(&app, "/admin/login", &ada.email, PASSWORD).await)
        };

        let answer = sign_in(Meanwhile::Changed).await?;
        answer.assert_redirect_to("/admin/login").assert_guest();
        assert!(said(&answer).contains("do not match"), "{}", said(&answer));
        let now = PasswordHash::from(stored("Ada").await?);
        assert!(hash::check(ANOTHER, &now).await, "the new password is still theirs");

        let session = sign_in(Meanwhile::HashedAgain).await?;
        session.assert_redirect_to("/admin");
        app.get("/admin").with_cookies_from(&session).await.assert_ok();

        let answer = sign_in(Meanwhile::Gone).await?;
        answer.assert_redirect_to("/admin/login").assert_guest();
        assert!(said(&answer).contains("do not match"), "{}", said(&answer));

        Ok(())
    })
    .await
}

/// A refusal takes one hash, whoever's address it is and however old the hash that is stored.
#[laravel::test]
async fn a_refusal_takes_as_long_for_nobodys_address() -> laravel::Result<()> {
    let old = hashed_at_four(PASSWORD).await?;
    let app = bare().with_env("BCRYPT_ROUNDS", "9").create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let ben = account("Ben", true).await?;
        keeps(&ben, &old).await?;
        let asked = [
            ("an account", &*ada.email),
            ("nobody", "nobody@example.test"),
            ("an old hash", &*ben.email),
        ];
        let mut least = [Duration::MAX; 3];
        // In turns, so that whatever else the machine does meanwhile meets all three.
        for _ in 0..4 {
            for (least, (_, email)) in least.iter_mut().zip(asked) {
                let begun = Instant::now();
                typed(&app, "/admin/login", email, "a guess").await.assert_guest();
                *least = begun.elapsed().min(*least);
            }
        }
        let hers = least[0];
        for (took, (whose, _)) in least.into_iter().zip(asked).skip(1) {
            assert!(
                took * 2 > hers && hers * 2 > took,
                "{whose}: {took:?}, and {hers:?} for an account"
            );
        }

        Ok(())
    })
    .await
}

/// The framework hashes no password over 72 bytes, and the form takes none.
#[laravel::test]
async fn a_password_too_long_to_hash_is_refused_by_the_form() -> laravel::Result<()> {
    let app = bare().create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let answer = typed(&app, "/admin/login", &ada.email, &"a".repeat(73)).await;
        answer.assert_redirect_to("/admin/login").assert_guest();
        assert!(said(&answer).contains("password"), "{}", said(&answer));

        Ok(())
    })
    .await
}
