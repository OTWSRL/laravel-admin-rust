//! Tools for the tests of a package that adds to the admin: a site with the admin in it, people who may do what a test
//! says, and a browser that signs in, saves forms and presses buttons as they would.
//!
//! They come with this crate's feature `testing`, which a package asks for among its own `[dev-dependencies]`, as the README
//! shows under "Testing a package". No site that uses the package gets any of it: Cargo gives nobody else's program what
//! stands there.
//!
//! ```ignore
//! use laravel::testing::prelude::*;
//! use otwdesign_admin::testing::{Browser, site, user};
//!
//! fn create() -> Application {
//!     site(env!("CARGO_MANIFEST_DIR"))
//!         .with_providers(|providers| {
//!             providers.add(site_notices::service_provider());
//!         })
//!         .refresh_database()
//!         .create()
//! }
//!
//! #[laravel::test(app = create)]
//! async fn whoever_may_write_a_notice_adds_one(app: Application) -> laravel::Result<()> {
//!     let cal = user("Cal", &["access_admin", "edit_site_notices"]).await?;
//!     let mut browser = Browser::of(&app, &cal).await;
//!
//!     let said = browser.saves("site-notices/new", &[("title", "Closed today")]).await;
//!     assert_eq!(said.notice(), "Site notice added.");
//!     assert_eq!(browser.list("site-notices").await.column("title"), ["Closed today"]);
//!
//!     let refused = browser.saves("site-notices/new", &[("title", "")]).await;
//!     assert_eq!(refused.problem("title"), "Title is required.");
//!
//!     Ok(())
//! }
//! ```
//!
//! Everybody signs in at the admin's sign-in page here, with a password. Nothing in this module makes somebody signed in
//! without it: the framework's own [`acting_as`](laravel::testing::TestRequest::acting_as) is what a test uses for that,
//! and it goes past every check the admin makes at a sign-in.

mod browser;

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use laravel::auth::{Authenticatable, RememberToken};
use laravel::foundation::{Application, ApplicationBuilder};
use laravel::hash::PasswordHash;
use laravel::model::{self, create, model};
use spatie_permission::{HasRoles as _, PermissionRegistrar};

pub use browser::{Browser, OpenCard, OpenForm, OpenList, Reply};

laravel::db::migrations!(fn migrations = "src/testing/migrations");

/// The password of everybody whom [`user`] and [`user_in`] make.
pub const PASSWORD: &str = "correct-horse-battery";

/// Somebody with an account on the [`site`] of a test.
#[model(table = "users")]
#[derive(Authenticatable)]
pub struct User {
    /// Their id.
    pub id: i64,
    /// Their name.
    pub name: String,
    /// Their address, which they sign in with.
    pub email: String,
    /// Their password, as the database holds it.
    #[serde(skip)]
    pub password: PasswordHash,
    /// What "Remember Me" is known by.
    #[serde(skip)]
    pub remember_token: Option<RememberToken>,
}

crate::admin_user!(User);

/// A site for a test: the framework's application for tests with the admin in it, whose people are [`User`]s, and with the
/// migrations for people, roles, sessions and jobs. A package adds itself with `with_providers`, and what else a test needs
/// with the builder's other functions. With `refresh_database` each test has the tables to itself, as the framework says
/// there. `directory` is the package's own: `env!("CARGO_MANIFEST_DIR")`.
///
/// Its address is `https://example.test`. Its database is SQLite, in memory. With `ADMIN_TEST_DATABASE_URL` in the
/// environment, such as `postgres://postgres@127.0.0.1:5432/my_tests`, it is that server's. So one `cargo test` for each
/// server runs the same tests on every one that a site may have. The package's `[dev-dependencies]` name the framework's
/// feature for each, such as `database-sqlite`.
pub fn site(directory: impl AsRef<Path>) -> ApplicationBuilder {
    let (connection, address) = database();

    Application::configure()
        .for_testing(directory)
        .with_env("DB_CONNECTION", connection)
        .with_env("DATABASE_URL", address)
        .with_env("APP_URL", "https://example.test")
        .with_migrations(migrations())
        .with_auth(|auth, _| {
            auth.session::<model::Users<User>>();
        })
        .with_providers(|providers| {
            providers.add(crate::service_provider::<User>());
        })
}

fn database() -> (String, String) {
    match std::env::var("ADMIN_TEST_DATABASE_URL") {
        Ok(address) if !address.is_empty() => {
            let connection = match address.split("://").next().unwrap_or_default() {
                "postgresql" => "postgres",
                scheme => scheme,
            };

            (connection.to_owned(), address)
        }
        _ => ("sqlite".to_owned(), "sqlite::memory:".to_owned()),
    }
}

/// Makes an account for `name` with a role that holds `capabilities` and nothing else. Whoever is to enter the admin needs
/// `access_admin` among them. `Cal` signs in as `cal@example.test`, with [`PASSWORD`].
///
/// # Errors
///
/// A capability that neither the admin nor a package has added is an error that names it, and so is a second account of one
/// name.
pub async fn user(name: &str, capabilities: &[&str]) -> laravel::Result<User> {
    let made = account(name).await?;
    let registrar = laravel::resolve::<PermissionRegistrar>().await?;
    let theirs = format!("What {name} may");
    let role = registrar.find_or_create_role(&theirs, "web", None).await?;
    registrar
        .role(&role)
        .await?
        .give_permissions_to(capabilities.iter().copied())
        .await?;
    made.assign_role(theirs.as_str()).await?;

    Ok(made)
}

/// Makes an account for `name`, as [`user`] does, with a role that is there already: one of the admin's own, such as
/// `administrator`, or one that the test made.
///
/// # Errors
///
/// A role that isn't there is an error that names it.
pub async fn user_in(name: &str, role: &str) -> laravel::Result<User> {
    let made = account(name).await?;
    made.assign_role(role).await?;

    Ok(made)
}

/// An account without a role. The admin's roles and capabilities are there from the first one on, as `admin:install` leaves
/// them.
async fn account(name: &str) -> laravel::Result<User> {
    crate::install().await?;

    create!(User {
        name: name,
        email: format!("{}@example.test", name.to_lowercase().replace(' ', ".")),
        password: PASSWORD,
    })
    .await
}

/// Every statement that the database was asked, for a test of how many a page takes.
///
/// ```ignore
/// let queries = Queries::listen();
/// browser.get("site-notices").await.assert_ok();
/// assert_eq!(queries.take().len(), 6);
/// ```
#[derive(Debug, Clone, Default)]
pub struct Queries(Arc<Mutex<Vec<String>>>);

impl Queries {
    /// Listens from here on, to the application that the test runs in.
    #[must_use]
    pub fn listen() -> Self {
        let queries = Self::default();
        let heard = Arc::clone(&queries.0);
        laravel::db::listen(move |query| {
            heard
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(query.sql.clone());
        });

        queries
    }

    /// The statements since the last time this was asked, or since it began to listen. Ask once before what is counted, for what
    /// came earlier.
    pub fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}
