//! A second step after the password, which a package adds to the admin's sign-in.
//!
//! The package says who has to pass it and by which ways, sends what has to be sent, and judges
//! what was typed. Everything round that is the admin's: the sign-in that waits, the page that
//! asks, the count of wrong codes, and the door every other page is behind.
//!
//! ```ignore
//! use laravel::db::{self, col};
//!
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
//!     fn may_ask(&self, user_id: &str, _: &Visit) -> Option<db::Builder> {
//!         let user: i64 = user_id.parse().ok()?;
//!
//!         Some(db::table("watchwords").filter(col("user_id").eq(user)))
//!     }
//!
//!     async fn check(&self, person: &Person, _way: &str, code: &str, _: &Visit) -> laravel::Result<Checked> {
//!         Ok(watchword_is(person.id(), code).await?.into())
//!     }
//! }
//!
//! // In a provider's `register`, or the application's `with_services`:
//! app.admin().sign_in_step(Watchword);
//! ```

use std::fmt;
use std::pin::Pin;
use std::sync::{Arc, OnceLock};

use laravel::db::{self, col};
use serde::Serialize;
use spatie_permission::{Role, RoleModel, Subject};

use crate::access::{registrar, users_connection};
use crate::registry::Added;
use crate::user::{AdminUser, IntegerKey};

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
    /// out for the life of a session. Before that they are asked about again for whatever changes a
    /// user, a role, a setting or something of a person's own: inside that change, behind its
    /// locks. So they are for a package's change, where [`may_ask`](Self::may_ask) finds something. No other admin
    /// page asks. A step that writes something here leaves it out there
    /// (`laravel::db::in_transaction()`): a change with a time of its own fails inside another.
    ///
    /// Someone who has to pass a code and can't get one now is [`Ways::closed`], never
    /// [`Ways::none`].
    fn ways(&self, person: &Person, visit: &Visit) -> impl Future<Output = laravel::Result<Ways>> + Send;

    /// A query that finds a row wherever this step may ask the person with the key `user_id` for a code by now. It is `None`
    /// where the step is known to ask them for nothing, as while it is switched off.
    ///
    /// It is for a session [`ways`](Self::ways) answered "none" for, whose person has set something up since, or has
    /// had this browser forgotten. When a package asks again who is there ([`Access::now`](crate::Access::now)), as
    /// posts and files do before each change, the query goes along in the statement that reads the person: it costs
    /// nobody a statement of its own, but where the users aren't on the application's default connection, which is where
    /// the query is taken to belong. Where it finds a row, `ways` is asked, and has the last word. Where it finds
    /// none, the change is made. So it leaves nobody out who has something set up. What it doesn't see, such as a role
    /// that needs a code from now on, is asked for within the quarter of an hour.
    ///
    /// It is called for each such change, and where one waits for the person's account, once that wait is over. So `None`
    /// may be said from memory too: it counts for this moment.
    ///
    /// It has to be as quick as a look by a key: a package's change holds a place among all such changes meanwhile, and
    /// `ways` is asked in that place too. So a step whose codes are another service's keeps in a table of the site's whom
    /// that service has something of, and asks this table here.
    fn may_ask(&self, user_id: &str, visit: &Visit) -> Option<db::Builder>;

    /// Sends a code by `way`, one of the ways [`ways`](Self::ways) gave that
    /// [sends](Way::sends). How often a code may be sent, to an address and to a person, is the
    /// step's own to limit: whoever holds a password can ask for one again and again. Give a browser
    /// that passed before ([`Visit::passed_before`]) a share of its own, so that nobody who only has
    /// the password can use up the person's.
    fn send(&self, person: &Person, way: &str, visit: &Visit) -> impl Future<Output = laravel::Result<Sending>> + Send {
        let _ = (person, way, visit);

        async { Ok(Sending::Refused("Nothing can be sent this way.".to_owned())) }
    }

    /// Whether `code`, typed for `way`, lets `person` in. White space round and inside it is
    /// taken off, and it is 64 characters at most.
    ///
    /// A code that is right is used up here: the admin doesn't ask twice, and two requests may
    /// bring the same code at the same moment, to two copies of the application. Compare in
    /// constant time.
    ///
    /// The admin counts wrong codes before it asks this: five in fifteen minutes for an account,
    /// over all its sign-ins, and five for each browser that passed before. The count is kept in the
    /// application's cache store and starts again when that is emptied, and it never grows. So a step whose codes can be
    /// guessed in time, as six digits can, keeps a count of its own as well, makes the wait longer
    /// while no right code comes, and says so with [`Checked::Refused`].
    ///
    /// An error keeps the try, since nobody knows what was found. So a code that couldn't be looked at because
    /// something else has the person's account ([`Held`]) is [`Checked::Refused`] as well: whoever types the right one
    /// again and again until that is through would be shut out for it.
    fn check(
        &self,
        person: &Person,
        way: &str,
        code: &str,
        visit: &Visit,
    ) -> impl Future<Output = laravel::Result<Checked>> + Send;

    /// Remembers a browser for `days`, after a pass in which the person ticked "Don't ask again
    /// on this device". `browser` is what [`Visit::browser`] gives from then on: a SHA-256 of a
    /// random value only that browser has, and of the person's password as it is, so a new password
    /// ends it. The page has the tick box when [`ways`](Self::ways) says so with
    /// [`Ways::remember_for`].
    fn remember(&self, person: &Person, browser: &str, days: u16) -> impl Future<Output = laravel::Result<()>> + Send {
        let _ = (person, browser, days);

        async { Ok(()) }
    }

    /// A text that changes when every browser should be asked for a code again, although it still
    /// remembers a sign-in that passed one: when the person says so, when what they had set up was
    /// taken away, when the settings remember for a shorter time. The admin makes it part of what it
    /// remembers beside "Remember Me", and a pass made while it was another is none.
    ///
    /// It is asked when such a pass is made, and when a browser comes back with one after its
    /// session has ended. No page asks. Five seconds; without an answer the browser is asked for a
    /// code.
    fn mark(&self, person: &Person) -> impl Future<Output = laravel::Result<String>> + Send {
        let _ = person;

        async { Ok(String::new()) }
    }

    /// A query that finds a row for as long as `mark` is the [mark](Self::mark) of the person with the key `user_id`: how a
    /// step says that what it let a session in for has changed since.
    ///
    /// Without it a session that typed a code goes on for as long as it is used, whatever the person did since. With it
    /// that session is asked again, by [`ways`](Self::ways), once its person has another mark: before any change it makes,
    /// and at a page within a quarter of an hour. So has the person's mark change whenever a code that was right yesterday
    /// is no word for who sits there today: what it came by was taken away, or they had every browser forgotten.
    ///
    /// ```ignore
    /// fn mark_stands(&self, user_id: &str, mark: &str) -> Option<db::Builder> {
    ///     let user: i64 = user_id.parse().ok()?;
    ///
    ///     Some(db::table("watchwords").filter(col("user_id").eq(user) & col("mark").eq(mark)))
    /// }
    /// ```
    ///
    /// Where it finds nothing, `ways` has the last word, also when the person has nothing left to be asked for: then the
    /// session goes on as one that was asked nothing. A row that is gone is a mark that is over, and so is an empty `mark`:
    /// it is what a session has that passed before the step had this method. `None` is "it is so still" from a step that
    /// knows without a look, or one that says nothing of it. That is every step without this method, and one that is switched
    /// off.
    ///
    /// The query goes along in a statement that each change runs anyway, on the application's default connection, like that
    /// of [`may_ask`](Self::may_ask), and has to be as quick. A page asks it by itself, once in a quarter of an hour. It costs
    /// nobody anything who typed no code.
    ///
    /// The mark a session passed with is kept in it as it is, so it is short and no secret, and the same text as `mark` gives.
    /// A mark that has a part for what browsers remember alone, such as one for fewer days in the settings, may leave that part
    /// out here: then a change of it ends "Remember Me" and asks no session that is open.
    /// Hand it to the admin with the ways, [`Ways::marked`], or else it asks `mark` before each code it has judged. Whoever
    /// changes their own mark in a [section](crate::Section) of the step's goes on with the one that
    /// [`Answer::marked`](crate::Answer::marked) names. Nothing else hands one on: what changes everybody's mark at once, such
    /// as a settings screen, has whoever saves it asked as well.
    fn mark_stands(&self, user_id: &str, mark: &str) -> Option<db::Builder> {
        let _ = (user_id, mark);

        None
    }

    /// The name of the console command, such as `watchword:reset`, that takes away what one person set up for this step.
    /// It takes that person's id for its one argument.
    ///
    /// The admin runs it nowhere. It names it to whoever helps somebody from the server: `admin:new-password` says that
    /// the step still asks, and with this also what to run when the person can't pass it any more. Without one it says
    /// only that the step still asks.
    fn reset_command(&self) -> Option<&str> {
        None
    }
}

/// What a step says of a code that was typed. `true` and `false` turn into the first two.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Checked {
    /// It lets the person in, and is used up.
    Right,
    /// It doesn't.
    Wrong,
    /// It wasn't looked at, and why, in words for the person: "Too many wrong codes. Try again in an
    /// hour." It is no wrong code to the admin.
    Refused(String),
}

impl From<bool> for Checked {
    fn from(right: bool) -> Self {
        if right { Self::Right } else { Self::Wrong }
    }
}

/// Someone who signs in to the admin or is looked at in it.
#[derive(Clone)]
pub struct Person {
    id: String,
    name: String,
    email: String,
    subject: Subject,
    /// Asks the application's users table for a key.
    there: fn(String, Holds) -> Pending<'static, bool>,
    /// Whether their password came by mail, once that was asked.
    by_mail: Arc<OnceLock<bool>>,
}

impl Person {
    /// `user` as the admin's packages see them, for a package that meets one somewhere else than in a
    /// call of the admin's: in a command, or in a listener of an event. No statement.
    ///
    /// # Errors
    ///
    /// Fails outside the application.
    pub async fn of<U: AdminUser>(user: &U) -> laravel::Result<Self> {
        Ok(Self {
            id: user.auth_id().to_string(),
            name: user.admin_name(),
            email: user.admin_email(),
            subject: registrar().await?.for_model(user)?.subject().clone(),
            there: |id, holds| Box::pin(is_a_user::<U>(id, holds)),
            by_mail: Arc::default(),
        })
    }

    /// The people who hold one of `roles`, named by their ids as [`role_choices`](crate::role_choices)
    /// names them, `many` at a time in the order of their keys: those that come after the person with the
    /// id `after`. Whom the application keeps out of the Users screen is among them. One statement.
    ///
    /// For a package whose settings name roles, and which has to do something for each of their people
    /// when that is saved. A site may have a hundred thousand, so ask for some hundreds at a time and
    /// write them in one statement, in front of any lock.
    ///
    /// # Errors
    ///
    /// Fails with the database.
    pub async fn holding<U: AdminUser>(roles: &[String], after: Option<&str>, many: u64) -> laravel::Result<Vec<Self>> {
        // A role's key as it is spelled, and nothing that only reads like one.
        let ids: Vec<i64> = roles
            .iter()
            .filter_map(|role| role.parse::<i64>().ok().filter(|id| id.to_string() == *role))
            .collect();
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let holding = db::table(Role::MODEL_ROLES)
            .filter(col("model_type").eq(U::META.morph) & col(Role::ROLE_PIVOT_KEY).is_in(ids))
            .select([Role::MODEL_MORPH_KEY]);
        let mut users = crate::access::everyone::<U>()?.filter(U::META.key.is_in(holding));
        if let Some(after) = after.and_then(<U::Key as IntegerKey>::spelled) {
            users = users.filter(U::META.key.gt(after));
        }
        let users: Vec<U> = users
            .order_by(U::META.key.asc())
            .limit(many)
            .use_write_connection()
            .get()
            .await?;
        let mut people = Vec::with_capacity(users.len());
        for user in &users {
            people.push(Self::of(user).await?);
        }

        Ok(people)
    }

    /// Whether they are in the application's users table still. A package that writes a row about somebody asks this
    /// first in the transaction it writes it in: the account is held until that is through, with others who only hold it,
    /// and can't be deleted or changed meanwhile. One statement, asked of the database that is written to.
    ///
    /// It waits for nobody. The application may delete or change somebody in a transaction that goes on for a while, and
    /// whoever waited for that would have a connection for as long: one person in a few tabs would have them all. It fails
    /// with [`Held`] then. Let go of the transaction, and make it again after a moment, for as long as whoever asked can
    /// wait. Let no two of those moments be alike: two that are in each other's way and wait for as long come back at the
    /// same time, and are again.
    ///
    /// ```ignore
    /// let began = Instant::now();
    /// let noted = loop {
    ///     match change_within(5, note(person.clone())).await {
    ///         Err(error) if error.is::<Held>() && began.elapsed().as_secs() < 3 => {
    ///             // Another each time: the last digits of a clock.
    ///             let uneven = i64::from(began.elapsed().subsec_micros() % 120);
    ///             sleep((40 + uneven).milliseconds()).await;
    ///         }
    ///         noted => break noted,
    ///     }
    /// };
    /// ```
    ///
    /// A row that only refers to the account, as an import writes many, holds nobody up.
    ///
    /// Keep that transaction short. On PostgreSQL, those of one person that overlap without a pause hold up every change of
    /// that person for as long as they go on, a new password too.
    ///
    /// It isn't for a transaction that changes the account itself, or deletes it: two of those that both hold it wait for
    /// each other then, and the database ends one of them. Those ask [`is_there_to_change`](Self::is_there_to_change).
    ///
    /// The listener that removes the rows is registered with `listen_at_dispatch`, which runs inside the transaction
    /// that deletes them, and once more with `listen`, for when that is through. MySQL and MariaDB show a transaction the
    /// rows there were when it first read anything, and not those that were written since. Hold nothing in the first
    /// that others need: it is held for as long as the application takes.
    ///
    /// # Errors
    ///
    /// Fails with [`Held`], a `503`, while something else changes or deletes the account, and with the database.
    pub async fn is_there(&self) -> laravel::Result<bool> {
        (self.there)(self.id.clone(), Holds::WithOthers).await
    }

    /// Whether they are in the application's users table still, and stay there until the caller's transaction is through:
    /// for a row about somebody that has no foreign key to them, such as a note or a count, and that must not be left
    /// behind when they go. It is asked first in the transaction that writes the row, as [`is_there`](Self::is_there), in
    /// one statement that waits for nobody.
    ///
    /// It promises no more than that. On PostgreSQL their password, their role and whatever else has no unique index may
    /// be changed meanwhile, and none of that waits for this transaction, however many of them overlap. Only a deletion
    /// and a new address do, as they do for a row with a foreign key. On MySQL and MariaDB, which have no such lock, it is
    /// `is_there`.
    ///
    /// Which of the two:
    ///
    /// - What is written is about them, whatever their account says by the time it is written: this one.
    /// - What is written holds only while the account is as it was read in this transaction, such as a code sent to the
    ///   address they have: `is_there`.
    /// - The transaction changes the account itself: [`is_there_to_change`](Self::is_there_to_change), and neither of
    ///   these before it.
    ///
    /// # Errors
    ///
    /// Fails with [`Held`], a `503`, while something else deletes the account or gives it another address, elsewhere than on
    /// PostgreSQL while something else changes it at all, and with the database.
    pub async fn stays_there(&self) -> laravel::Result<bool> {
        (self.there)(self.id.clone(), Holds::AgainstDeletion).await
    }

    /// Whether they are in the application's users table still, for a transaction that changes the account itself or deletes
    /// it: nobody else holds the account until that is through. Two that ask at the same moment go one after the other, the
    /// second when it tries again as [`is_there`](Self::is_there) says. Whatever else holds the account is in its way, a row
    /// that refers to it and isn't kept yet too.
    ///
    /// Ask this before the transaction does anything about them: not after [`is_there`](Self::is_there), and not after it
    /// wrote a row that refers to the account. Either holds the account with others, and of two that did and then ask for it
    /// alone neither has it: both begin anew, and only the uneven pause lets one of them through.
    ///
    /// # Errors
    ///
    /// Fails with [`Held`], a `503`, while something else holds the account, and with the database.
    pub async fn is_there_to_change(&self) -> laravel::Result<bool> {
        (self.there)(self.id.clone(), Holds::Alone).await
    }

    /// Whether the password they have was set by a link that was mailed to them, and they haven't
    /// signed in all the way with it yet. Whoever types it has shown that they have the mailbox,
    /// and a code or a link sent to the same mailbox shows nothing more. So a step that has such a
    /// way leaves it out while this is true, and says what else helps when nothing is left:
    ///
    /// ```ignore
    /// async fn ways(&self, person: &Person, _: &Visit) -> laravel::Result<Ways> {
    ///     let mut ways = ways_of(person).await?;
    ///     // Asked only where it matters: it is a statement.
    ///     if ways.iter().any(|way| way.goes_to(person.email())) && person.password_came_by_mail().await? {
    ///         ways.retain(|way| !way.goes_to(person.email()));
    ///         if ways.is_empty() {
    ///             return Ok(Ways::closed("Ask an administrator to set a new password for you."));
    ///         }
    ///     }
    ///     Ok(Ways::of(ways))
    /// }
    /// ```
    ///
    /// It is true from the moment such a password is set, at the admin's page or at one of the
    /// application's that uses the framework's `Passwords`, until they pass the step, a manager sets
    /// a new password for them, or a package ends it ([`by_mail::forget`](crate::by_mail::forget)).
    /// It is known while the application has a step, and asked for anew at every sign-in: one
    /// statement, however often this person is asked about in one request.
    ///
    /// # Errors
    ///
    /// Fails with the database. Not knowing is no "no": hand the error on, and nobody is let in on it.
    pub async fn password_came_by_mail(&self) -> laravel::Result<bool> {
        if let Some(known) = self.by_mail.get() {
            return Ok(*known);
        }
        let so = crate::by_mail::is_so(&self.id).await?;

        Ok(*self.by_mail.get_or_init(|| so))
    }

    /// What [`password_came_by_mail`](Self::password_came_by_mail) answered, when it was asked.
    pub(crate) fn known_by_mail(&self) -> Option<bool> {
        self.by_mail.get().copied()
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
            // A copy that lags behind could still say what was so before a role was given.
            .use_write_connection()
            .pluck(Role::ROLE_PIVOT_KEY)
            .await?;

        Ok(held.into_iter().map(|role| role.to_string()).collect())
    }
}

/// How a transaction holds an account.
#[derive(Debug, Clone, Copy)]
enum Holds {
    /// Nobody deletes it.
    AgainstDeletion,
    /// Nobody changes it either.
    WithOthers,
    Alone,
}

/// Whether `id` is in the users table still, held as `holds` says. It takes no place in line, so whatever has the row again
/// and again keeps it from ever being free; and PostgreSQL and MySQL wait here for whatever has the whole table.
async fn is_a_user<U: AdminUser>(id: String, holds: Holds) -> laravel::Result<bool> {
    let Some(key) = <U::Key as IntegerKey>::spelled(&id) else {
        return Ok(false);
    };

    // The table itself, and not `admin_users`: whom the application leaves out there signs in as well.
    let users = users_connection::<U>()?;
    let there = users
        .table(U::META.table)
        .filter(U::META.key.eq(key))
        .use_write_connection();
    let key = U::META.key.name();
    let there = match holds {
        Holds::AgainstDeletion if users.driver() == db::Driver::Postgres => {
            for_key_share(&users, there.select([key])).await
        }
        Holds::AgainstDeletion | Holds::WithOthers => there.shared_lock().no_wait().value::<i64>(key).await,
        Holds::Alone => there.lock_for_update().no_wait().value::<i64>(key).await,
    };
    match there {
        Ok(there) => Ok(there.is_some()),
        Err(error) if is_held(&error) => Err(laravel::Error::new(503, Held)),
        Err(error) => Err(error),
    }
}

/// The number that `asks` for, with its row held as a row with a foreign key to it holds it. Only PostgreSQL has that lock, and
/// the framework has no call for it: its words stand behind the statement that the framework writes.
async fn for_key_share(users: &db::Connection, asks: db::Builder) -> laravel::Result<Option<i64>> {
    let asks = asks.to_sql()?;
    let sql = db::AssertSqlSafe(format!("{} for key share nowait", asks.text()));
    let held = asks.bindings().iter().cloned().fold(users.query(sql), db::Query::bind);

    held.use_write_connection().scalar().await
}

/// The error of a question about somebody's account that something else is changing at this moment.
///
/// [`Person::is_there`] fails with it while something else changes or deletes their account, [`Person::stays_there`] while
/// something deletes it or gives it another address, and [`Person::is_there_to_change`] while something else holds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Held;

impl fmt::Display for Held {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(
            "Nothing was changed: something else is changing this person's account, and isn't through yet. Try it again in \
             a minute.",
        )
    }
}

impl std::error::Error for Held {}

/// Whether a server says that a row isn't to be had without waiting. MariaDB says it as it says that a wait was too long.
fn is_held(error: &laravel::Error) -> bool {
    error
        .downcast_ref::<db::DatabaseError>()
        .and_then(db::DatabaseError::as_server_error)
        .is_some_and(|server| {
            server.code.as_deref() == Some("55P03") || matches!(server.mysql_errno, Some(1205 | 3572))
        })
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
    pub(crate) passed_before: Option<String>,
    pub(crate) at_sign_in: bool,
}

impl Visit {
    /// What [`SignInStep::remember`] was given for this browser, when it still has it: whether it
    /// is remembered for this person, and until when, is the step's to know.
    #[must_use]
    pub fn browser(&self) -> Option<&str> {
        self.browser.as_deref()
    }

    /// What this browser is known by when this person typed a right code in it before, whatever they
    /// ticked: the SHA-256 of a random value only that browser has. It proves nothing about who sits
    /// there now, so nobody is let in on it. It is for counts of its own: with those, somebody else
    /// who has the password can't use up the tries, or the codes sent, of the person's own browsers.
    #[must_use]
    pub fn passed_before(&self) -> Option<&str> {
        self.passed_before.as_deref()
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
    #[serde(skip)]
    pub(crate) beyond_guessing: bool,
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
            beyond_guessing: false,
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

    /// Says that its codes are random and too long to be found by trying, as backup codes are: ten
    /// letters or more. Wrong ones are counted for each address they come from, beside the count for
    /// the account and not in it. So nobody who only has the password can use up the tries somebody
    /// needs who has lost their phone.
    #[must_use]
    pub const fn beyond_guessing(mut self) -> Self {
        self.beyond_guessing = true;
        self
    }
}

/// The ways a person can pass the step.
#[derive(Debug, Clone, Default)]
pub struct Ways {
    pub(crate) ways: Vec<Way>,
    pub(crate) remember_days: u16,
    /// Whether a code is needed although there is no way to pass one.
    closed: bool,
    pub(crate) said: Option<String>,
    pub(crate) mark: Option<String>,
}

impl Ways {
    /// No code is needed: the password was enough.
    #[must_use]
    pub const fn none() -> Self {
        Self {
            ways: Vec::new(),
            remember_days: 0,
            closed: false,
            said: None,
            mark: None,
        }
    }

    /// A code is needed, and there is no way to pass one now: a service is out of order, say. Nobody
    /// is let in. `why` is what the page says, and it is all the person sees, so it says what they
    /// can do: "Ask somebody who manages users to reset your two-step sign-in."
    pub fn closed(why: impl Into<String>) -> Self {
        Self {
            ways: Vec::new(),
            remember_days: 0,
            closed: true,
            said: Some(why.into()),
            mark: None,
        }
    }

    /// A code by any of `ways`, in the order they are offered. An empty list is
    /// [`none`](Self::none).
    pub fn of(ways: impl IntoIterator<Item = Way>) -> Self {
        Self {
            ways: ways.into_iter().collect(),
            remember_days: 0,
            closed: false,
            said: None,
            mark: None,
        }
    }

    /// Words of the step's under the code page's form: which of the person's ways can't be used now,
    /// say, and who can help them.
    #[must_use]
    pub fn say(mut self, words: impl Into<String>) -> Self {
        self.said = Some(words.into());
        self
    }

    /// The person's [mark](SignInStep::mark) as it was read together with the ways, for a step that says whether it
    /// [stands](SignInStep::mark_stands). A code that is right now lets the session in for as long as this one does. It costs no
    /// statement so, and what changes while the code is judged isn't missed.
    #[must_use]
    pub fn marked(mut self, mark: impl Into<String>) -> Self {
        self.mark = Some(mark.into());
        self
    }

    /// Whether the password was enough.
    pub(crate) const fn ask_nothing(&self) -> bool {
        self.ways.is_empty() && !self.closed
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
    fn may_ask(&self, user_id: &str, visit: &Visit) -> Option<db::Builder>;
    fn send<'a>(&'a self, person: &'a Person, way: &'a str, visit: &'a Visit) -> Pending<'a, Sending>;
    fn check<'a>(&'a self, person: &'a Person, way: &'a str, code: &'a str, visit: &'a Visit) -> Pending<'a, Checked>;
    fn remember<'a>(&'a self, person: &'a Person, browser: &'a str, days: u16) -> Pending<'a, ()>;
    fn mark<'a>(&'a self, person: &'a Person) -> Pending<'a, String>;
    fn mark_stands(&self, user_id: &str, mark: &str) -> Option<db::Builder>;
    fn reset_command(&self) -> Option<&str>;
}

impl<S: SignInStep> AnyStep for S {
    fn name(&self) -> &str {
        SignInStep::name(self)
    }

    fn ways<'a>(&'a self, person: &'a Person, visit: &'a Visit) -> Pending<'a, Ways> {
        Box::pin(SignInStep::ways(self, person, visit))
    }

    fn may_ask(&self, user_id: &str, visit: &Visit) -> Option<db::Builder> {
        SignInStep::may_ask(self, user_id, visit)
    }

    fn send<'a>(&'a self, person: &'a Person, way: &'a str, visit: &'a Visit) -> Pending<'a, Sending> {
        Box::pin(SignInStep::send(self, person, way, visit))
    }

    fn check<'a>(&'a self, person: &'a Person, way: &'a str, code: &'a str, visit: &'a Visit) -> Pending<'a, Checked> {
        Box::pin(SignInStep::check(self, person, way, code, visit))
    }

    fn remember<'a>(&'a self, person: &'a Person, browser: &'a str, days: u16) -> Pending<'a, ()> {
        Box::pin(SignInStep::remember(self, person, browser, days))
    }

    fn mark<'a>(&'a self, person: &'a Person) -> Pending<'a, String> {
        Box::pin(SignInStep::mark(self, person))
    }

    fn mark_stands(&self, user_id: &str, mark: &str) -> Option<db::Builder> {
        SignInStep::mark_stands(self, user_id, mark)
    }

    fn reset_command(&self) -> Option<&str> {
        SignInStep::reset_command(self)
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
