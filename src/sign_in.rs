//! A second step after the password, which a package adds to the admin's sign-in.
//!
//! The package says who has to pass it and by which ways, sends what has to be sent, and judges
//! what was typed. Everything round that is the admin's: the sign-in that waits, the page that
//! asks, the count of wrong codes, and the door every other page is behind.
//!
//! ```ignore
//! struct Watchword;
//!
//! impl SignInStep for Watchword {
//!     fn name(&self) -> &str {
//!         "watchword"
//!     }
//!
//!     async fn ways(&self, person: &Person, _: &Visit) -> laravel::Result<Ways> {
//!         Ok(match watchword_of(person.id()).await? {
//!             Some(_) => Ways::of([Way::new("word", "Use your watchword", "Type your watchword.")]),
//!             None => Ways::none(),
//!         })
//!     }
//!
//!     async fn check(&self, person: &Person, _way: &str, code: &str) -> laravel::Result<bool> {
//!         watchword_is(person.id(), code).await
//!     }
//! }
//!
//! // In a provider's `register`, or the application's `with_services`:
//! app.admin().sign_in_step(Watchword);
//! ```

use std::fmt;
use std::pin::Pin;

use laravel::db::{self, col};
use serde::Serialize;
use spatie_permission::{Role, RoleModel, Subject};

use crate::access::registrar;
use crate::registry::Added;
use crate::user::AdminUser;

/// A step every sign-in to the admin passes after the password. An application has one: with two
/// it doesn't start, and says which two. Register it with
/// [`Admin::sign_in_step`](crate::Admin::sign_in_step).
///
/// **It fails closed.** An error from any of these, a panic and an answer that takes too long let
/// nobody in: the person is told that it can't be done right now, and the reason goes to the log.
/// `ways` has five seconds, `check` ten and `send` twenty.
pub trait SignInStep: Send + Sync + 'static {
    /// What the step is called in a message to a developer: its crate's name, say.
    fn name(&self) -> &str;

    /// The ways `person` can pass, the first of them the one the page shows first.
    /// [`Ways::none`] lets them in without a code.
    ///
    /// It is asked once at a sign-in, and again whenever the code page is shown or used. Someone
    /// it answered "none" for is asked about again a quarter of an hour later, at their next
    /// request, so somebody who sets a way up, or whose role needs one from now on, isn't left
    /// out for the life of a session. No other admin page asks.
    fn ways(&self, person: &Person, visit: &Visit) -> impl Future<Output = laravel::Result<Ways>> + Send;

    /// Sends a code by `way`, one of the ways [`ways`](Self::ways) gave that
    /// [sends](Way::sends). How often a code may be sent, to an address and to a person, is the
    /// step's own to limit: whoever holds a password can ask for one again and again.
    fn send(&self, person: &Person, way: &str) -> impl Future<Output = laravel::Result<Sending>> + Send {
        let _ = (person, way);

        async { Ok(Sending::Refused("Nothing can be sent this way.".to_owned())) }
    }

    /// Whether `code`, typed for `way`, lets `person` in. White space round and inside it is
    /// taken off, and it is 64 characters at most.
    ///
    /// A code that is right is used up here: the admin doesn't ask twice, and two requests may
    /// bring the same code at the same moment, to two copies of the application. Compare in
    /// constant time. The admin counts wrong codes, five in fifteen minutes for an account over
    /// all its sign-ins, before it asks this.
    fn check(&self, person: &Person, way: &str, code: &str) -> impl Future<Output = laravel::Result<bool>> + Send;

    /// Remembers a browser for `days`, after a pass in which the person ticked "Don't ask again
    /// on this device". `browser` is what [`Visit::browser`] gives from then on: the SHA-256 of a
    /// random value only that browser has. The page has the tick box when [`ways`](Self::ways)
    /// says so with [`Ways::remember_for`].
    fn remember(&self, person: &Person, browser: &str, days: u16) -> impl Future<Output = laravel::Result<()>> + Send {
        let _ = (person, browser, days);

        async { Ok(()) }
    }
}

/// Someone who signs in to the admin or is looked at in it.
#[derive(Clone)]
pub struct Person {
    id: String,
    name: String,
    email: String,
    subject: Subject,
}

impl Person {
    /// `user` as the admin's packages see them.
    pub(crate) async fn of<U: AdminUser>(user: &U) -> laravel::Result<Self> {
        Ok(Self {
            id: user.auth_id().to_string(),
            name: user.admin_name(),
            email: user.admin_email(),
            subject: registrar().await?.for_model(user)?.subject().clone(),
        })
    }

    /// Their key in the users table, as text.
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The name the admin shows for them.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The address they sign in by.
    #[must_use]
    pub fn email(&self) -> &str {
        &self.email
    }

    /// The ids of the roles they hold, as text, which is how [`role_choices`](crate::role_choices)
    /// names a role. One statement, each time it is asked.
    ///
    /// # Errors
    ///
    /// Fails when Spatie's tables can't be read.
    pub async fn roles(&self) -> laravel::Result<Vec<String>> {
        let Some(key) = crate::access::key_spelled(&self.id) else {
            return Ok(Vec::new());
        };
        let held: Vec<i64> = db::table(Role::MODEL_ROLES)
            .filter(col("model_type").eq(self.subject.model_type.clone()) & col(Role::MODEL_MORPH_KEY).eq(key))
            .pluck(Role::ROLE_PIVOT_KEY)
            .await?;

        Ok(held.into_iter().map(|role| role.to_string()).collect())
    }
}

/// Who it is, by their id alone: a log line that quotes a person says no address.
impl fmt::Debug for Person {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Person").field("id", &self.id).finish()
    }
}

/// The browser that is signing in, and how it came to the step.
#[derive(Debug, Clone)]
pub struct Visit {
    pub(crate) browser: Option<String>,
    pub(crate) at_sign_in: bool,
}

impl Visit {
    /// What [`SignInStep::remember`] was given for this browser, when it still has it: whether it
    /// is remembered for this person, and until when, is the step's to know.
    #[must_use]
    pub fn browser(&self) -> Option<&str> {
        self.browser.as_deref()
    }

    /// Whether the person typed their password at the admin's own sign-in page for this. `false`
    /// for a session that was opened some other way: the application's own sign-in page, a link in
    /// a mail, its cookie that remembers a sign-in.
    #[must_use]
    pub const fn at_sign_in(&self) -> bool {
        self.at_sign_in
    }
}

/// One way to pass the step.
#[derive(Debug, Clone, Serialize)]
pub struct Way {
    pub(crate) id: String,
    label: String,
    prompt: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(crate) sends: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    numeric: bool,
}

impl Way {
    /// A way named `id`: lowercase letters, digits and `_`, starting with a letter. `label` is
    /// how the page offers it beside the others, "Use a backup code", and `prompt` is what stands
    /// over the box for its code.
    ///
    /// Both are shown to whoever typed the password, and that may not be the person: name an
    /// address by a letter or two of it.
    pub fn new(id: impl Into<String>, label: impl Into<String>, prompt: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            prompt: prompt.into(),
            sends: false,
            numeric: false,
        }
    }

    /// Says that a code has to be sent first, by [`SignInStep::send`]. When the first way is one
    /// that sends, the admin has it sent when the password was right at its own sign-in page.
    #[must_use]
    pub const fn sends(mut self) -> Self {
        self.sends = true;
        self
    }

    /// Says that a code is digits alone, so that a phone shows its number keys.
    #[must_use]
    pub const fn numeric(mut self) -> Self {
        self.numeric = true;
        self
    }
}

/// The ways a person can pass the step.
#[derive(Debug, Clone, Default)]
pub struct Ways {
    pub(crate) ways: Vec<Way>,
    pub(crate) remember_days: u16,
}

impl Ways {
    /// No code is needed: the password was enough.
    #[must_use]
    pub const fn none() -> Self {
        Self {
            ways: Vec::new(),
            remember_days: 0,
        }
    }

    /// A code by any of `ways`, in the order they are offered. An empty list is
    /// [`none`](Self::none).
    pub fn of(ways: impl IntoIterator<Item = Way>) -> Self {
        Self {
            ways: ways.into_iter().collect(),
            remember_days: 0,
        }
    }

    /// Gives the page a box to tick, "Don't ask again on this device for 30 days", which leads to
    /// [`SignInStep::remember`]. Nothing is offered for 0.
    #[must_use]
    pub const fn remember_for(mut self, days: u16) -> Self {
        self.remember_days = days;
        self
    }

    pub(crate) fn find(&self, id: &str) -> Option<&Way> {
        self.ways.iter().find(|way| way.id == id)
    }
}

/// What became of a code that was asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sending {
    /// It is on its way.
    Sent,
    /// It wasn't sent, and why, in words for the person: "Wait a minute before you ask for
    /// another code."
    Refused(String),
}

pub(crate) type Pending<'a, T> = Pin<Box<dyn Future<Output = laravel::Result<T>> + Send + 'a>>;

/// A [`SignInStep`] behind a pointer.
pub(crate) trait AnyStep: Send + Sync {
    fn name(&self) -> &str;
    fn ways<'a>(&'a self, person: &'a Person, visit: &'a Visit) -> Pending<'a, Ways>;
    fn send<'a>(&'a self, person: &'a Person, way: &'a str) -> Pending<'a, Sending>;
    fn check<'a>(&'a self, person: &'a Person, way: &'a str, code: &'a str) -> Pending<'a, bool>;
    fn remember<'a>(&'a self, person: &'a Person, browser: &'a str, days: u16) -> Pending<'a, ()>;
}

impl<S: SignInStep> AnyStep for S {
    fn name(&self) -> &str {
        SignInStep::name(self)
    }

    fn ways<'a>(&'a self, person: &'a Person, visit: &'a Visit) -> Pending<'a, Ways> {
        Box::pin(SignInStep::ways(self, person, visit))
    }

    fn send<'a>(&'a self, person: &'a Person, way: &'a str) -> Pending<'a, Sending> {
        Box::pin(SignInStep::send(self, person, way))
    }

    fn check<'a>(&'a self, person: &'a Person, way: &'a str, code: &'a str) -> Pending<'a, bool> {
        Box::pin(SignInStep::check(self, person, way, code))
    }

    fn remember<'a>(&'a self, person: &'a Person, browser: &'a str, days: u16) -> Pending<'a, ()> {
        Box::pin(SignInStep::remember(self, person, browser, days))
    }
}

/// The steps that were registered.
pub(crate) type Steps = Added<dyn AnyStep>;

/// What is wrong with the steps that were registered, in words for the developer.
pub(crate) fn problem(steps: &Steps) -> Option<String> {
    let names: Vec<String> = steps.all().iter().map(|step| format!("`{}`", step.name())).collect();

    (names.len() > 1).then(|| {
        format!(
            "the admin's sign-in takes one step after the password, and {} add one each: remove all but one of them",
            names.join(" and ")
        )
    })
}
