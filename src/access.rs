//! What the signed-in user may do, asked of Spatie once for each request.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::marker::PhantomData;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use laravel::config::session::Driver;
use laravel::container::Inject;
use laravel::cookie::Cookie;
use laravel::db::{self, Transaction, col};
use laravel::http::{Middleware, Next};
use laravel::model::Model;
use laravel::prelude::*;
use laravel::time::ToSpan;
use spatie_permission::{
    GrantModel, Permission, PermissionKey, PermissionModel, PermissionRegistrar, Role, RoleModel, Subject,
};

use crate::behind::{FOR_A_PACKAGE, TookTooLong, at_most, one_after_another};
use crate::capability::{
    ACCESS_ADMIN, ADMINISTRATOR, CREATE_USERS, DELETE_USERS, EDIT_USERS, LIST_USERS, MANAGE_ROLES, PROMOTE_USERS,
    UNFILTERED_HTML,
};
use crate::code::{LetInForNow, Stand, Waiting, stand};
use crate::http::Refusals;
use crate::registry::{MayHold, MaySave};
use crate::roles::{self, Known};
use crate::sign_in::{Pending, Person, Steps};
use crate::stays::Stays;
use crate::user::AdminUser;
use crate::whose::Whose;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, watch};
use tokio::task::{AbortHandle, JoinHandle};
use tokio::time::Instant;

/// Spatie's registrar, which holds its guard and answers every question about grants.
pub(crate) async fn registrar() -> laravel::Result<Inject<PermissionRegistrar>> {
    laravel::resolve::<PermissionRegistrar>().await
}

/// What the signed-in user may do in the admin.
///
/// Every answer is Spatie's own: `can` here and `can` on Spatie's user say the same. A resource
/// reads it from the request it is given:
///
/// ```ignore
/// let allowed = match Access::of(request) {
///     Some(access) => access.can("publish_posts").await?,
///     None => false,
/// };
/// ```
#[derive(Clone)]
pub struct Access(Arc<Inner>);

struct Inner {
    id: String,
    name: String,
    /// What the account's password was when this was read, as a number that changes with it.
    password: u64,
    subject: Subject,
    grants: Grants,
    /// What Spatie itself answered, for the names it was asked about in this request.
    asked: Mutex<BTreeMap<String, bool>>,
    /// Every role with what it holds, read the first time this request asks.
    roles: Mutex<Option<Arc<Vec<Known>>>>,
    /// What let the request in. `None` for an access that was read for a user and not for a request.
    let_in_by: Option<LetInBy>,
    /// The roles of the user this request's form is about, beside the one the form shows: noted
    /// when the user is read, for the form's own words. They live as long as the request does.
    beside: Mutex<Vec<String>>,
    /// Whether that user was given capabilities directly, noted at the same time.
    has_direct: AtomicBool,
    /// The user this request's form is about, when a package has a section to show about them.
    about: Mutex<Option<Person>>,
    /// The address and the first role of the user this request's form is about, as they were read for that.
    address_and_role: Mutex<Option<(String, Option<String>)>>,
    /// Whether a change of this request waits for an account, or did as it was given up.
    waits: AtomicBool,
    /// When this was read, which for a request is as it came in.
    since: Instant,
    /// By when the request is answered, on the admin's own pages: [`Access::answers_within`].
    answer_by: Mutex<Option<Instant>>,
    /// Reads the account again behind the lock, by the application's type of user, which nothing
    /// else here names: [`manager_now`].
    manager: fn(Access) -> Pending<'static, Access>,
    /// Set for a session that the step after the password let in for now: a change may have it asked again. One for the
    /// whole request, whoever asks: that a code is wanted is said to all of them.
    for_now: Option<Arc<LetInForNow>>,
}

/// What a request is let in by, which a change looks for again.
#[derive(Clone)]
enum LetInBy {
    /// The session its cookie names, by its id.
    Session(String),
    /// The cookie of "Remember Me" alone: [`mark`] of the token in it. The session that the framework begins in that request
    /// is stored with the answer, so there is no other to look for until then.
    Remembered(u64),
}

enum Grants {
    /// The names of every permission the user holds, directly or through a role. Where
    /// `exact_for` is `None`, any name is compared as it is spelled. On a database that may
    /// read two spellings as one name, only the names in `exact_for` are: every other name is
    /// asked of Spatie, which asks the database.
    Held {
        names: BTreeSet<String>,
        exact_for: Option<BTreeSet<String>>,
    },
    /// Spatie is asked about each capability.
    Asked,
}

impl fmt::Debug for Access {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Access").field("user", &self.0.id).finish()
    }
}

/// Whether the names a user holds alone decide what Spatie's `can` answers, so that one query
/// for those names answers every question of the request.
///
/// They don't when the application gave the registrar a `before` callback or switched wildcards
/// on. Spatie doesn't say whether a callback is set, except in its debug text. Anything but a
/// plain "no callback" there means every capability is asked of Spatie itself, which is slower
/// and always right. Teams need no check: Spatie refuses them for its built-in role model,
/// which is the one the admin uses.
fn grants_decide(registrar: &PermissionRegistrar) -> bool {
    if registrar.config().enable_wildcard_permission {
        return false;
    }
    let shown = format!("{registrar:?}");

    shown.contains("before: None") && !shown.contains("before: Some")
}

/// Whether the database may read two spellings as one name. MySQL and MariaDB compare text
/// without regard to capitals, and by default to accents, so `List_Users` there is the
/// permission `list_users`. PostgreSQL and SQLite compare text as it is written.
fn spellings_may_merge() -> laravel::Result<bool> {
    Ok(matches!(
        db::default_connection()?.driver(),
        db::Driver::MySql | db::Driver::MariaDb
    ))
}

/// The names that can be compared as they are spelled, on a database that may read two
/// spellings as one: the registered capabilities, as long as nothing this user holds could be
/// another spelling of one of them.
///
/// A capability's name is plain: lowercase letters, digits and `_`. No two plain names are one
/// name to any database. So when every name held is plain, a plain name is held exactly when it
/// is among them. When one isn't plain, the database is asked, once, whether any of those is a
/// registered capability under another spelling. If one is, nothing is compared here and Spatie
/// answers everything.
async fn exact_names(subject: &Subject, held: &BTreeSet<String>) -> laravel::Result<BTreeSet<String>> {
    let registered: BTreeSet<String> = laravel::resolve::<crate::registry::Admin>()
        .await?
        .capabilities()
        .iter()
        .map(|capability| capability.name.clone())
        .filter(|name| crate::capability::is_name(name))
        .collect();
    let odd: Vec<String> = held
        .iter()
        .filter(|name| !crate::capability::is_name(name))
        .cloned()
        .collect();
    if odd.is_empty() {
        return Ok(registered);
    }
    let respelled = <Permission as GrantModel>::query()
        .filter(
            Permission::GUARD.eq(subject.guard.clone())
                & Permission::NAME.is_in(odd)
                & Permission::NAME.is_in(registered.iter().cloned().collect::<Vec<_>>()),
        )
        .exists()
        .await?;

    Ok(if respelled { BTreeSet::new() } else { registered })
}

/// The key Spatie keeps a user under, when `id` is that key's own spelling.
///
/// Spatie reads the key out of text, and its reading takes `07` and `+7` for `7`. Only the
/// digits a number is written with are someone's key: any other text holds nothing, whoever's
/// number it reads as. [`AdminUser`]'s key is an integer, so a user's own id always is its own
/// spelling; this is for a subject that came some other way.
pub(crate) fn key_spelled(id: &str) -> Option<<Role as RoleModel>::ModelKey> {
    let key = <Role as RoleModel>::ModelKey::parse(id).ok()?;

    (key.to_string() == id).then_some(key)
}

/// The name of every permission `subject` holds, directly or through a role, in one query.
///
/// Spatie's `get_all_permissions` gives the same names in six. This reads the same rows of
/// Spatie's tables, named by Spatie's own models, and a test holds the two answers together.
/// It is used only where [`grants_decide`] says names are the whole answer. Where `only` isn't so, there are none.
pub(crate) async fn held(subject: &Subject, only: Option<db::Condition>) -> laravel::Result<BTreeSet<String>> {
    let Some(key) = key_spelled(&subject.id) else {
        return Ok(BTreeSet::new());
    };
    let theirs = |table: &'static str| {
        db::table(table).filter(col("model_type").eq(subject.model_type.clone()) & col(Role::MODEL_MORPH_KEY).eq(key))
    };
    let direct = theirs(Permission::MODEL_PERMISSIONS).select([Role::PERMISSION_PIVOT_KEY]);
    let roles_of_guard = <Role as GrantModel>::query()
        .filter(Role::GUARD.eq(subject.guard.clone()))
        .select_column(Role::META.key);
    let their_roles = theirs(Role::MODEL_ROLES)
        .filter(col(Role::ROLE_PIVOT_KEY).is_in(roles_of_guard))
        .select([Role::ROLE_PIVOT_KEY]);
    let through_roles = db::table(Role::ROLE_PERMISSIONS)
        .filter(col(Role::ROLE_PIVOT_KEY).is_in(their_roles))
        .select([Role::PERMISSION_PIVOT_KEY]);
    let names: Vec<String> = <Permission as GrantModel>::query()
        .filter(
            Permission::GUARD.eq(subject.guard.clone())
                & (Permission::META.key.is_in(direct) | Permission::META.key.is_in(through_roles)),
        )
        .filter(only)
        .pluck(Permission::NAME)
        .await?;

    Ok(names.into_iter().collect())
}

impl Access {
    /// What `user` may do, read from Spatie now. On an admin route the request already carries
    /// it ([`Access::of`]); this is for the rest of the application, such as a page that shows
    /// a link to the admin only to those who may enter:
    ///
    /// ```ignore
    /// let enters = Access::for_user(&user).await?.can(capability::ACCESS_ADMIN).await?;
    /// ```
    ///
    /// # Errors
    ///
    /// Fails for a user whose id (the one a session carries, `auth_id`) is not their key in the
    /// users table, and when Spatie's tables can't be read.
    pub async fn for_user<U: AdminUser>(user: &U) -> laravel::Result<Self> {
        Self::for_user_only(user, None).await
    }

    /// The same for as long as `only` is so, a condition on the default connection. Where it isn't, `user` may do nothing.
    pub(crate) async fn for_user_only<U: AdminUser>(user: &U, only: Option<db::Condition>) -> laravel::Result<Self> {
        // Everything the admin reads of a person afterwards, it reads by key from their id.
        if !crate::user::carries_own_key(user) {
            return Err(laravel::Error::msg(crate::user::NOT_KEYED));
        }
        let registrar = registrar().await?;
        let subject = registrar.for_model(user)?.subject().clone();
        let grants = if grants_decide(&registrar) {
            let names = held(&subject, only).await?;
            let exact_for = if spellings_may_merge()? {
                Some(exact_names(&subject, &names).await?)
            } else {
                None
            };
            Grants::Held { names, exact_for }
        } else if only.is_none() || <Permission as GrantModel>::query().filter(only).exists().await? {
            Grants::Asked
        } else {
            Grants::Held {
                names: BTreeSet::new(),
                exact_for: None,
            }
        };

        Ok(Self(Arc::new(Inner {
            id: user.auth_id().to_string(),
            name: user.admin_name(),
            password: password_mark(user),
            subject,
            grants,
            asked: Mutex::default(),
            roles: Mutex::default(),
            let_in_by: None,
            beside: Mutex::default(),
            has_direct: AtomicBool::new(false),
            about: Mutex::default(),
            address_and_role: Mutex::default(),
            waits: AtomicBool::new(false),
            since: Instant::now(),
            answer_by: Mutex::default(),
            manager: manager_again::<U>,
            for_now: None,
        })))
    }

    /// This access, for a request that `let_in_by` let in.
    fn of_a_request(mut self, let_in_by: Option<LetInBy>, for_now: Option<Arc<LetInForNow>>) -> Self {
        // Nobody else holds it yet: it was read a moment ago.
        if let Some(inner) = Arc::get_mut(&mut self.0) {
            inner.let_in_by = let_in_by;
            inner.for_now = for_now;
        }

        self
    }

    /// Whether the step after the password may ask this request's session for a code at a change.
    pub(crate) fn is_for_now(&self) -> bool {
        self.0.for_now.is_some()
    }

    /// Whether a change of this request's was refused for want of a code. The session is asked for one
    /// from here on.
    pub(crate) fn wants_a_code(&self) -> bool {
        self.0.for_now.as_ref().is_some_and(|session| session.wants_a_code())
    }

    /// Fails when the session hasn't typed the code that `user`, who was just read again, needs by
    /// now. It costs a session that goes on whatever comes nothing, and any other the step's one question.
    pub(crate) async fn step_goes_on<U: AdminUser>(&self, user: &U) -> laravel::Result<()> {
        match &self.0.for_now {
            Some(session) => session.asks_nothing(user).await,
            None => Ok(()),
        }
    }

    /// The signed-in person as they are now, read again: what they may do at this moment, or
    /// a `403` when they are no longer who the request was let in as.
    ///
    /// A request carries what was true when it arrived ([`Access::of`]). Between then and the
    /// moment a handler changes something, time passes: an upload's body takes as long as its
    /// sender makes it take, and a change may wait for a lock. So a handler, or a resource
    /// inside its own change, asks again right before it writes, and asks its own capability of
    /// the answer:
    ///
    /// ```ignore
    /// let Some(access) = Access::of(request) else { laravel::abort!(403) };
    /// let now = access.now::<User>().await?;
    /// if !now.can("add_files").await? {
    ///     laravel::abort!(403);
    /// }
    /// ```
    ///
    /// The answer is a `403` unless all of this holds: the user is still among
    /// [`AdminUser::admin_users`]; their stored password is the one the request was let in
    /// with, so a session taken from its holder by a new password acts no more; the session
    /// the request came in on is still stored, where the admin can ask (see below); and the
    /// person may still enter the admin.
    ///
    /// It is a look, and it holds nothing: the user's row is read and not locked. A lock on it,
    /// held to the end of a caller's transaction, would be held for as long as the slowest
    /// thing that transaction does, a file's write to a store included, and every other
    /// request of that person would wait for it with a database connection of its own. So
    /// whatever follows the look is done for the person as they were at the look: a change
    /// made to them after it is seen by their next request, not by this one. Where the look
    /// stands decides how long that is. Ask after anything slow and right before the change
    /// is kept, not before a file's write: the slow part, then this look, then the change.
    ///
    /// Inside a transaction, what the look can see of a change made meanwhile is the
    /// database's to say. On MySQL and MariaDB, as they come, a transaction goes on reading
    /// what it first read, so a look that is not the transaction's first read sees the person
    /// as they were at that first read. There, do the slow part before the transaction begins
    /// and make this look its first read. A PostgreSQL that is set to `repeatable read` or `serializable`
    /// does the same, but in the changes made with [`made_within`](Self::made_within). A change that begins with
    /// the look, and holds the person's account from there on, is [`made_held_within`](Self::made_held_within).
    ///
    /// Whether the session is still stored is asked for the framework's `database` session driver, by
    /// reading where the framework's settings say that it keeps a session: in the statement that reads the
    /// user, where both are on one connection. The framework gives no way to ask a session store itself, so
    /// with `redis`, `memory`, `cookie` or a driver of the application's own, a session that was ended while
    /// the request was on its way is not noticed here.
    ///
    /// What is asked is whether the session the request came in on is still stored. It is not
    /// asked whether that session is still signed in as this person. The admin's sign-out and the
    /// framework's take the session away, and that is noticed. A sign-out of the application's
    /// own that keeps the session and forgets the user in it is not: an application with such a
    /// sign-out ends the session there as well. A request that was signed in by the cookie of
    /// "Remember Me" alone came in on no session: with every driver, it is asked whether that cookie would
    /// still sign the person in.
    ///
    /// All of it is asked where changes are written, with `DB_READ_HOSTS` too, since a copy for reading may not know
    /// yet that somebody's role is gone. The rest of the request reads there as well, as it does after a write.
    ///
    /// # Errors
    ///
    /// Fails with a `403` as said above, with a `401` where the step after the password
    /// ([`SignInStep`](crate::SignInStep)) wants a code of this session by now, and when the user, their grants or the
    /// session can't be read.
    pub async fn now<U: AdminUser>(&self) -> laravel::Result<Self> {
        self.look_again::<U>().await
    }

    /// The same as the first thing of a change, which so holds the person's account alone to its end
    /// ([`made_held_within`](Self::made_held_within)). It waits for whatever holds the account, and what it says is so after
    /// that wait. Asked for later in a change it wouldn't be, on MySQL and MariaDB: they go on reading what they first read.
    async fn now_held<U: AdminUser>(&self) -> laravel::Result<Self> {
        db::default_connection()?.use_write_connection_when_reading(true);
        let session = self.0.for_now.as_deref();
        let (actor, now, goes_on) = self.behind_its_own_row::<U>(OfThem::Edited, session, None).await?;
        if !goes_on {
            self.step_goes_on(&actor).await?;
        }

        Ok(self.goes_on_as(now))
    }

    /// Holds the account of the person behind the request until the caller's transaction ends, and reads what they may
    /// do now. The last of the three says whether `session` goes on by the step's own query, or has to be asked about. It is
    /// a `403` for whoever is no longer who the request was let in as, or may not enter any more, or isn't one of `them`.
    ///
    /// A statement that waited for a row answers with what stood beside it before the wait, and on MySQL and MariaDB every
    /// read after it may do so too. Whoever held the account may have set a way up, taken a role or ended the session.
    /// So the one that waits asks for nothing but the account, and all the rest is asked by the one after it, which reads
    /// what the person holds: it costs no statement, and finds that they hold nothing where the session is gone.
    ///
    /// `whom` the change is about, where that is somebody else, is waited for and held next, by a statement of its own: what
    /// goes during that wait counts too. It comes second in every change, since whoever holds their own account may write
    /// somebody else's: the other way round the two would wait for each other.
    ///
    /// Both are held in the way the change needs for `whom`. With a part of its sender's account in hand, a change that waits for
    /// all of the other could itself be waited for by what adds a row that refers to both, and neither would go on.
    async fn behind_its_own_row<U: AdminUser>(
        &self,
        them: OfThem,
        session: Option<&LetInForNow>,
        whom: Option<(U::Key, Hold)>,
    ) -> laravel::Result<(U, Self, bool)> {
        let Some(key) = crate::users::key::<U>(self.user_id()) else {
            laravel::abort!(403);
        };
        let hold = whom.as_ref().map_or(Hold::AsItIs, |(_, hold)| *hold);
        let holds = |key: U::Key| everyone::<U>().map(|all| hold.on(all.filter(U::META.key.eq(key))));
        self.0.waits.store(true, Ordering::Relaxed);
        let actor = holds(key.clone())?.first::<U>().await?;
        if let Some((whom, _)) = whom.filter(|(whom, _)| whom.to_string() != self.user_id()) {
            holds(whom)?.first::<U>().await?;
        }
        self.0.waits.store(false, Ordering::Relaxed);
        let Some(actor) = actor.filter(|actor| self.is_theirs_still(actor)) else {
            laravel::abort!(403);
        };
        // From here on nothing is taken that was made before the wait: the application's own words for whom the admin edits
        // and a step's query may come from its memory.
        let is_edited =
            matches!(them, OfThem::Edited).then(|| db::exists(U::admin_users().filter(U::META.key.eq(key))));
        let is_there = match self.session_row()? {
            Some((row, true)) => Some(db::exists(row)),
            Some((row, false)) => {
                if !row.use_write_connection().exists().await? {
                    laravel::abort!(403);
                }
                None
            }
            None => None,
        };
        let is_them = [is_edited, is_there]
            .into_iter()
            .flatten()
            .reduce(|one, other| one & other);
        let goes_on = session.and_then(|session| session.goes_on_while(self.user_id()));
        let both = [is_them.clone(), goes_on.clone()].into_iter().flatten();
        let now = Self::for_user_only(&actor, both.reduce(|one, other| one & other)).await?;
        if now.can(ACCESS_ADMIN).await? {
            return Ok((actor, now, true));
        }
        if goes_on.is_some() {
            let now = Self::for_user_only(&actor, is_them).await?;
            if now.can(ACCESS_ADMIN).await? {
                return Ok((actor, now, false));
            }
        }

        laravel::abort!(403)
    }

    async fn look_again<U: AdminUser>(&self) -> laravel::Result<Self> {
        // What they may do is Spatie's to say, and its own reads take no word on where to ask. They are on this connection.
        db::default_connection()?.use_write_connection_when_reading(true);
        let Some(key) = crate::users::key::<U>(self.user_id()) else {
            laravel::abort!(403);
        };
        // Asked where changes are written, since a copy for reading may not know yet.
        let own = || {
            let own = U::admin_users().filter(U::META.key.eq(key.clone()));

            self.on_its_session::<U>(own.use_write_connection())
        };
        // A session that was let in for now goes on only while the step's query says so. That one goes along, and the step is
        // asked where it says no.
        let goes_on = self.0.for_now.as_deref();
        let mut asks = false;
        let mut actor = match goes_on.and_then(|session| session.goes_on_while(self.user_id())) {
            Some(goes_on) => {
                let actor = own()?.filter(goes_on).first().await?;
                asks = actor.is_none();
                actor
            }
            None => own()?.first().await?,
        };
        if asks {
            actor = own()?.first().await?;
        }
        let Some(actor) = actor else {
            laravel::abort!(403);
        };
        if !self.is_let_in_still(&actor).await? {
            laravel::abort!(403);
        }
        let now = Self::for_user(&actor).await?;
        if !now.can(ACCESS_ADMIN).await? {
            laravel::abort!(403);
        }
        if asks {
            self.step_goes_on(&actor).await?;
        }

        Ok(self.goes_on_as(now))
    }

    /// `now`, which was read a moment ago for the same request.
    fn goes_on_as(&self, now: Self) -> Self {
        let now = now.of_a_request(self.0.let_in_by.clone(), self.0.for_now.clone());
        if let Some(answer_by) = self.answer_by() {
            now.answers_by(answer_by);
        }

        now
    }

    /// Every role with what it holds, read once for the request however many parts of a page
    /// ask. A handler that changes roles reads them before it writes, and not again.
    pub(crate) async fn roles(&self) -> laravel::Result<Arc<Vec<Known>>> {
        let read = self.0.roles.lock().unwrap_or_else(PoisonError::into_inner).clone();
        if let Some(read) = read {
            return Ok(read);
        }
        let read = Arc::new(roles::load().await?);
        *self.0.roles.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(&read));

        Ok(read)
    }

    /// Notes the roles the user this request's form is about holds beside the one the form shows.
    /// A request reads one user for a form and draws the form of that one: nothing outside this
    /// crate reads or draws one.
    pub(crate) fn note_roles_beside(&self, roles: Vec<String>) {
        *self.0.beside.lock().unwrap_or_else(PoisonError::into_inner) = roles;
    }

    /// The roles noted in this request, none when its form shows all there are.
    pub(crate) fn roles_beside(&self) -> Vec<String> {
        self.0.beside.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Notes that the user this request's form is about was given capabilities directly.
    pub(crate) fn note_direct(&self) {
        self.0.has_direct.store(true, Ordering::Relaxed);
    }

    /// Whether that was noted in this request.
    pub(crate) fn has_direct(&self) -> bool {
        self.0.has_direct.load(Ordering::Relaxed)
    }

    /// Notes the user this request's form is about, for the sections beside the form.
    pub(crate) fn note_about(&self, person: Person) {
        *self.0.about.lock().unwrap_or_else(PoisonError::into_inner) = Some(person);
    }

    /// Notes the address and the role of the user this request's form is about, as they were read for that.
    pub(crate) fn note_address_and_role(&self, address: String, role: Option<String>) {
        *lock(&self.0.address_and_role) = Some((address, role));
    }

    /// Whether `typed` is the address noted in this request, so that a save of the form leaves it as it is.
    pub(crate) fn leaves_address(&self, typed: &str) -> bool {
        lock(&self.0.address_and_role)
            .as_ref()
            .is_some_and(|(address, _)| address == typed)
    }

    /// The same of the role that the form `asks` for, where it has that field.
    pub(crate) fn leaves_role(&self, asks: Option<Option<&str>>) -> bool {
        asks.is_none_or(|asks| {
            lock(&self.0.address_and_role)
                .as_ref()
                .is_some_and(|(_, role)| role.as_deref() == asks)
        })
    }

    /// Whether `error` is that of a change of this request that waited for an account until its time was over.
    pub(crate) fn waited_in_vain(&self, error: &laravel::Error) -> bool {
        error.is::<TookTooLong>() && self.0.waits.load(Ordering::Relaxed)
    }

    /// The user noted in this request.
    pub(crate) fn about(&self) -> Option<Person> {
        self.0.about.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// The signed-in user's access, on any admin route. `None` for a guest, and for someone
    /// signed in whose session has not passed the step after the password
    /// ([`SignInStep`](crate::SignInStep)).
    #[must_use]
    pub fn of(request: &Request) -> Option<Self> {
        request.extension::<Self>().cloned()
    }

    /// Whether the user holds `capability`, as Spatie's `can` answers: an unknown capability
    /// is one nobody holds.
    ///
    /// # Errors
    ///
    /// Fails when the database has to be asked for it and doesn't answer, and with what the application's own `before`
    /// callback of Spatie's fails with. Most questions ask nothing: what the person holds was read as the request came in.
    pub async fn can(&self, capability: &str) -> laravel::Result<bool> {
        match &self.0.grants {
            Grants::Held { names, exact_for: None } => return Ok(names.contains(capability)),
            Grants::Held {
                names,
                exact_for: Some(exact),
            } if exact.contains(capability) => return Ok(names.contains(capability)),
            _ => {}
        }
        let answers = &self.0.asked;
        let known = answers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(capability)
            .copied();
        if let Some(known) = known {
            return Ok(known);
        }
        let allowed = registrar().await?.user(self.0.subject.clone())?.can(capability).await?;
        answers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(capability.to_owned(), allowed);

        Ok(allowed)
    }

    /// Whether the user may save any HTML they write into a formatted text, as they wrote it:
    /// they hold `unfiltered_html`, and the application hasn't switched that off for everyone
    /// with `ADMIN_UNFILTERED_HTML`. Everyone else's is filtered.
    ///
    /// The admin asks this when a form arrives, of what the request carries, and hands the
    /// resource a finished text. A resource that reads the person again inside its change,
    /// behind the rows it holds, asks this again of what it read there: where it was yes when
    /// the request arrived and is no now, the text came through on a right the person no longer
    /// holds, and the change is one to refuse.
    ///
    /// ```ignore
    /// let Some(arrived) = Access::of(request) else {
    ///     laravel::abort!(403);
    /// };
    /// let was = arrived.writes_any_html().await?;
    /// // Inside the transaction, once the rows are held. `now` refuses whoever has signed out
    /// // meanwhile, has a new password or needs a code now; `for_user` asks for none of these.
    /// let now = arrived.now::<User>().await?;
    /// if was && !now.writes_any_html().await? {
    ///     laravel::abort!(403);
    /// }
    /// ```
    ///
    /// # Errors
    ///
    /// As [`can`](Self::can), and never where the application has switched it off for everyone.
    pub async fn writes_any_html(&self) -> laravel::Result<bool> {
        if !crate::http::settings().unfiltered_html {
            return Ok(false);
        }

        self.can(UNFILTERED_HTML).await
    }

    /// Whether the user holds every one of `capabilities`.
    ///
    /// # Errors
    ///
    /// As [`can`](Self::can). Those behind the first one they don't hold aren't asked about.
    pub async fn can_all<'a>(&self, capabilities: impl IntoIterator<Item = &'a str>) -> laravel::Result<bool> {
        for capability in capabilities {
            if !self.can(capability).await? {
                return Ok(false);
            }
        }

        Ok(true)
    }

    /// Whether the user may manage users and roles: they hold everything the Administrator role
    /// holds, as Spatie answers it.
    ///
    /// Adding, editing and deleting users, changing their roles, and changing roles themselves
    /// are open to nobody else. The capabilities for those screens are each needed, and none of
    /// them is enough alone: whoever can set a password or give a role can become anyone, so
    /// the admin doesn't try to judge who is "below" whom from a list of grants.
    ///
    /// # Errors
    ///
    /// Fails when the roles can't be read from the database, which is asked for them once in a request, and as
    /// [`can`](Self::can).
    pub async fn manages(&self) -> laravel::Result<bool> {
        let roles = self.roles().await?;
        let Some(administrator) = roles.iter().find(|known| known.name() == ADMINISTRATOR) else {
            return Ok(false);
        };

        self.holds_all(&administrator.capabilities).await
    }

    /// Makes a change of a package's that only someone who manages users may make. It is one
    /// transaction, and goes to its end once it has begun, whether or not the browser is still there.
    ///
    /// ```ignore
    /// async fn update(&self, request: &Request, id: &str, values: &Values) -> laravel::Result<Option<Result<(), Invalid>>> {
    ///     let Some(access) = Access::of(request) else { laravel::abort!(403) };
    ///     // Anything slow goes here, before the lock.
    ///     let (id, host) = (id.to_owned(), values["host"].clone());
    ///     let what = format!("printer {id}");
    ///
    ///     access.manage("manage_printers", what, async move { store(&id, &host).await }).await.map(Some)
    /// }
    /// ```
    ///
    /// `change` runs once the admin holds the lock on every change to users and roles, and has
    /// looked again behind it: the person is still there, with the password this request was let in
    /// with, manages users and holds `capability`. Anyone else gets a `403` and nothing is written.
    /// So two such changes come one after the other, and what one reads is true until it has written.
    ///
    /// The log gets a line for a change that was kept, with who made it and `what`: a few plain words
    /// that name the thing that was changed, and never a value that is a secret.
    ///
    /// Everyone else's change to users, roles and settings waits while it runs. So it has three
    /// seconds and is undone after them, and what is slow, or isn't a statement on the database,
    /// goes before it or after it.
    ///
    /// It runs at read committed on PostgreSQL, whatever the application sets there: see
    /// [`change_within`](crate::change_within).
    ///
    /// # Errors
    ///
    /// Fails as said above, with a `503` when too many such changes are on their way, a `504` when
    /// `change` takes too long, and with what `change` failed with. Nothing is kept then. An
    /// [`Invalid`](crate::Invalid) is an error too: `Err(Invalid::field(..).into())` inside `change`
    /// undoes what it had written, and handed on by a resource it is the form's problem with that
    /// field.
    pub async fn manage<T: Send + 'static>(
        &self,
        capability: &str,
        what: impl Into<String>,
        change: impl Future<Output = laravel::Result<T>> + Send + 'static,
    ) -> laravel::Result<T> {
        let access = self.clone();
        let (capability, what) = (capability.to_owned(), what.into());

        to_the_end(Room::Managers(self.clone()), |allowed| async move {
            let changed = one_after_another(&allowed, async || {
                let now = (access.0.manager)(access.clone()).await?;
                if !now.can(&capability).await? {
                    laravel::abort!(403);
                }

                at_most(FOR_A_PACKAGE, change).await
            })
            .await?;

            changed.said(|_, kept| {
                tracing::info!(
                    actor = access.user_id(),
                    what,
                    kept,
                    "Admin: a manager made a change to a package's records"
                );
            })
        })
        .await
    }

    /// Whether the user may be one who manages users and roles: they hold every capability over both. All
    /// who manage do, and this needs none of the roles, which the menu of every page would read for it
    /// otherwise. It opens nothing: a page asks [`manages`](Self::manages).
    pub(crate) async fn seems_to_manage(&self) -> laravel::Result<bool> {
        self.can_all([
            LIST_USERS,
            CREATE_USERS,
            EDIT_USERS,
            DELETE_USERS,
            PROMOTE_USERS,
            MANAGE_ROLES,
        ])
        .await
    }

    /// Whether the user holds every one of `capabilities`, and there is at least one to hold: a
    /// role that holds nothing makes nobody a manager.
    pub(crate) async fn holds_all(&self, capabilities: &BTreeSet<String>) -> laravel::Result<bool> {
        Ok(!capabilities.is_empty() && self.can_all(capabilities.iter().map(String::as_str)).await?)
    }

    /// Says that whoever sent this request is answered within `time` from when it came in, whatever it does:
    /// so a change it makes is made by then or not at all. An address of a package's has a limit of its own,
    /// which nothing tells the admin, and there nothing is said.
    pub(crate) fn answers_within(&self, time: Duration) {
        // The framework gives the request up at the end of it.
        self.answers_by(answered(self.0.since, time));
    }

    /// How many of `seconds` a change of this request may still take, so that whoever asked is told what became of
    /// it. The framework answers a request for good after its limit, and a change that ends later would be made
    /// by somebody who was told that it failed.
    ///
    /// The admin's own changes ask this. A package that makes its changes with
    /// [`transaction_within`](crate::transaction_within) or [`made_within`](crate::made_within) asks it before each
    /// one, and before each time it tries one again:
    ///
    /// ```ignore
    /// let made = made_within(access.seconds_left(8)?, async |_| store(&printer).await).await?;
    /// ```
    ///
    /// It is known for a save, a bulk action and an add on the admin's own screens, for a version that is restored and
    /// for a form that is kept while somebody types. At an address of a package's own, whose limit nothing tells the
    /// admin, the answer is `seconds`.
    ///
    /// # Errors
    ///
    /// Fails with a `504` when the request's time is used up, and then nothing has been begun.
    pub fn seconds_left(&self, seconds: u16) -> laravel::Result<u16> {
        seconds_left(self.answer_by(), seconds)
    }

    /// Makes a change of a package's for this request, as [`made_within`](crate::made_within) does, for `seconds` or for
    /// what the request has left ([`seconds_left`](Self::seconds_left)).
    ///
    /// ```ignore
    /// access.made_within(8, async |_| store(&printer).await)
    ///     .await?
    ///     .said(|_, kept| tracing::info!(actor = access.user_id(), kept, "Printers: one was changed"))
    /// ```
    ///
    /// A few of one person's are made at a time, in each copy of the application: three, and fewer where that has less than
    /// eight connections. All people's together leave three connections to the pages and to the admin's own changes and
    /// looks, or one in a pool of five or less. The next waits for its turn, without a connection and for as long as the
    /// request may still take, and has its `seconds` from then on. So whoever sends a thousand saves at once waits for
    /// themselves. Thirty of one person's wait, each with the form it came with, and one more is refused at once. A turn is
    /// over once the change is kept or undone: what the application does after it keeps nobody's next save waiting.
    ///
    /// Each has its turn, also of those that one request makes side by side. So make what a change waits for, in a task
    /// that has been given it, with [`made_within`](crate::made_within): it would wait here for the turn of the change that
    /// waits for it, until that one is given up.
    ///
    /// Use it for whatever a person can send as often as they like: a form, a button, an autosave. Work that nobody asked
    /// for with a request (a command, a job, a listener), and what has to be made whoever else is at it, such as a wrong
    /// try that has to be counted, is [`made_within`](crate::made_within).
    ///
    /// It runs at read committed on PostgreSQL, whatever the application sets there: see
    /// [`change_within`](crate::change_within).
    ///
    /// # Errors
    ///
    /// As [`made_within`](crate::made_within), with a `429` when too many of the person's wait already, and with a `504`
    /// when the request's time is used up before it is its turn. Nothing was begun then.
    pub async fn made_within<T>(
        &self,
        seconds: u16,
        change: impl AsyncFnOnce(&mut Transaction<'_>) -> laravel::Result<T>,
    ) -> laravel::Result<crate::Made<T>> {
        crate::behind::in_no_other()?;
        let admin = laravel::resolve::<crate::Admin>().await?;

        self.made_in_turn(admin.rooms(), seconds, change).await
    }

    /// Makes a change of a package's for this request, as [`made_within`](Self::made_within) does, that holds the account of the
    /// person behind it, alone and from its first statement to its end. `change` is given who they are by then, as
    /// [`now`](Self::now) says it.
    ///
    /// ```ignore
    /// access
    ///     .made_held_within::<User, _>(8, async |_, now| {
    ///         if !now.can("write_notes").await? {
    ///             laravel::abort!(403);
    ///         }
    ///
    ///         keep(&note).await
    ///     })
    ///     .await?
    ///     .said(|(), _| ())
    /// ```
    ///
    /// It is for a row that is deleted with the account, and that nobody is to write while that goes on. It waits for
    /// whatever holds the account, a manager's change or a new password, and what `change` is told is so after that wait: a
    /// role that was taken, a session that was ended, a way that was set up and a code that counts no more count. Every other
    /// change of that person's waits for this one, so do what is slow before it.
    ///
    /// It runs at read committed on PostgreSQL, whatever the application sets there: see
    /// [`change_within`](crate::change_within).
    ///
    /// # Errors
    ///
    /// As [`made_within`](Self::made_within), and as [`now`](Self::now) before `change` is asked for anything.
    pub async fn made_held_within<U: AdminUser, T>(
        &self,
        seconds: u16,
        change: impl AsyncFnOnce(&mut Transaction<'_>, Self) -> laravel::Result<T>,
    ) -> laravel::Result<crate::Made<T>> {
        self.made_within(seconds, async |tx| {
            let now = self.now_held::<U>().await?;

            change(tx, now).await
        })
        .await
    }

    async fn made_in_turn<T>(
        &self,
        rooms: &crate::registry::Rooms,
        seconds: u16,
        change: impl AsyncFnOnce(&mut Transaction<'_>) -> laravel::Result<T>,
    ) -> laravel::Result<crate::Made<T>> {
        let allowed = self.allowed_in_turn(rooms).await?;

        crate::behind::made_for(&allowed, seconds, async |tx| {
            allowed.is_made_with(tx).await?;

            change(tx).await
        })
        .await
    }

    /// Makes a change of a package's for this request, and makes it again from its start where another change was in its way. It
    /// goes in turn and has `seconds` or what the request has left, as with [`made_within`](Self::made_within). What is tried
    /// again, and what may be in `change` and what may not, is said at [`tried_within`](crate::tried_within).
    ///
    /// ```ignore
    /// access.tried_within(8, async move |_| store(&printer).await)
    ///     .await?
    ///     .said(|_, kept| tracing::info!(actor = access.user_id(), kept, "Printers: one was changed"))
    /// ```
    ///
    /// The turn is one, from the first try to the last: nobody behind this change waits for longer than for any other.
    ///
    /// # Errors
    ///
    /// As [`made_within`](Self::made_within).
    pub async fn tried_within<T>(
        &self,
        seconds: u16,
        change: impl AsyncFnOnce(&mut Transaction<'_>) -> laravel::Result<T> + Clone,
    ) -> laravel::Result<crate::Made<T>> {
        crate::behind::in_no_other()?;
        let admin = laravel::resolve::<crate::Admin>().await?;
        let allowed = self.allowed_in_turn(admin.rooms()).await?;

        crate::behind::tried_for(&allowed, seconds, async |tx: &mut Transaction<'_>| {
            allowed.is_made_with(tx).await?;

            change(tx).await
        })
        .await
    }

    /// Makes a change of a package's for this request that holds the account of the person behind it, and makes it again from
    /// its start where another change was in its way. It is [`made_held_within`](Self::made_held_within) with the tries of
    /// [`tried_within`](Self::tried_within): each of them holds the account anew, and is given who they are by then.
    ///
    /// # Errors
    ///
    /// As [`made_held_within`](Self::made_held_within).
    pub async fn tried_held_within<U: AdminUser, T>(
        &self,
        seconds: u16,
        change: impl AsyncFnOnce(&mut Transaction<'_>, Self) -> laravel::Result<T> + Clone,
    ) -> laravel::Result<crate::Made<T>> {
        self.tried_within(seconds, async |tx: &mut Transaction<'_>| {
            let now = self.now_held::<U>().await?;

            change(tx, now).await
        })
        .await
    }

    /// The leave for a change of a package's, once it is its turn.
    async fn allowed_in_turn(&self, rooms: &crate::registry::Rooms) -> laravel::Result<Allowed> {
        Ok(Allowed {
            answer_by: self.answer_by(),
            whose: Some(Arc::from(self.user_id())),
            turn: Arc::new(Mutex::new(Some(self.a_turn(rooms).await?))),
            ..Allowed::default()
        })
    }

    /// Waits for the turn of a change of a package's, for as long as whoever asked does.
    async fn a_turn(&self, rooms: &crate::registry::Rooms) -> laravel::Result<MaySave> {
        let until = self.answer_by().unwrap_or_else(|| Instant::now() + SAVE_WAIT);
        let Ok(turn) = tokio::time::timeout_at(until, rooms.a_turn_to_save(self.user_id())).await else {
            tracing::error!(
                actor = self.user_id(),
                "Admin: a change was not begun, since the changes before it took all of the request's time"
            );
            return Err(laravel::Error::new(504, NoTimeLeft));
        };

        turn
    }

    /// Waits for the connection that a file of this request has on its way to a store, for as long as whoever sent it does.
    pub(crate) async fn a_connection_for_a_file(&self) -> laravel::Result<Option<crate::registry::MayHold>> {
        let admin = laravel::resolve::<crate::Admin>().await?;
        let until = self.answer_by().unwrap_or_else(|| Instant::now() + SAVE_WAIT);

        tokio::time::timeout_at(until, admin.rooms().a_connection_for_a_file())
            .await
            .ok()
            .transpose()
    }

    /// The same for a part of the request that is given up sooner.
    pub(crate) fn answers_by(&self, moment: Instant) {
        let mut answer_by = self.0.answer_by.lock().unwrap_or_else(PoisonError::into_inner);
        *answer_by = Some(answer_by.map_or(moment, |sooner| sooner.min(moment)));
    }

    /// Until when whoever asked waits for something that follows their change and takes `at_most`: a second in any case.
    pub(crate) fn waits_until(&self, at_most: Duration) -> Instant {
        waits_until(self.answer_by(), at_most)
    }

    fn answer_by(&self) -> Option<Instant> {
        *self.0.answer_by.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The signed-in user's key, as text.
    #[must_use]
    pub fn user_id(&self) -> &str {
        &self.0.id
    }

    /// What the account's password was when this was read, as [`password_mark`] gives it.
    pub(crate) fn password(&self) -> u64 {
        self.0.password
    }

    /// The row in which the framework's `database` driver keeps the session the request came in on, by its settings, and
    /// whether it is beside the users, on the application's own connection. Signing out, and a new password, take that row
    /// away. The store itself can't be asked: the framework keeps it to itself. For any other driver there is none.
    fn session_row(&self) -> laravel::Result<Option<(db::Builder, bool)>> {
        let config = laravel::config();
        let (Some(LetInBy::Session(id)), Driver::Database) = (&self.0.let_in_by, &config.session.driver) else {
            return Ok(None);
        };
        let default = &config.database.default;
        let its_own = config.session.connection.as_ref().unwrap_or(default);
        let row = db::connection(its_own)?.table(config.session.table.as_str());

        Ok(Some((row.filter(col("id").eq(id.clone())), its_own == default)))
    }

    /// `own`, which reads the person behind the request, and nobody where the session it came in on isn't stored any more.
    /// So it costs no statement. As it is where that can't be asked there.
    fn on_its_session<U: AdminUser>(&self, own: db::Builder<U>) -> laravel::Result<db::Builder<U>> {
        Ok(match self.session_row()? {
            Some((row, true)) => own.filter(db::exists(row)),
            _ => own,
        })
    }

    /// Whether what let the request in would let `actor`, who was just read by a statement of [`on_its_session`](Self::on_its_session),
    /// in now. It costs a statement where the sessions are on another connection than the users.
    async fn is_let_in_still<U: AdminUser>(&self, actor: &U) -> laravel::Result<bool> {
        if !self.is_theirs_still(actor) {
            return Ok(false);
        }

        match self.session_row()? {
            // Asked where the store writes, since a copy for reading may not know yet.
            Some((row, false)) => row.use_write_connection().exists().await,
            _ => Ok(true),
        }
    }

    /// Whether `actor`, who was just read, has the password the request was let in with, and the token of "Remember Me"
    /// where that alone did.
    fn is_theirs_still<U: AdminUser>(&self, actor: &U) -> bool {
        let remembered = match &self.0.let_in_by {
            Some(LetInBy::Remembered(token)) => mark(actor.remember_token()) == *token,
            _ => true,
        };

        password_mark(actor) == self.0.password && remembered
    }

    /// The name the admin shows for the signed-in user.
    pub(crate) fn user_name(&self) -> &str {
        &self.0.name
    }
}

/// What let `user` in with `request`: the session its cookie names, or else the token of "Remember Me", with which the
/// framework began a new one.
fn let_in_by<U: AdminUser>(request: &Request, user: &U) -> Option<LetInBy> {
    let session = request.session().ok()?.id();
    let named = request.cookie(&laravel::config().session.cookie);

    Some(if named.is_some_and(|named| named == session) {
        LetInBy::Session(session)
    } else {
        LetInBy::Remembered(mark(user.remember_token()))
    })
}

/// How many of `seconds` a change may still take when it is answered at `answer_by`, one of them left for the database
/// to keep it in. With none left it is not begun: it would be made after its answer, which can't say so.
fn seconds_left(answer_by: Option<Instant>, seconds: u16) -> laravel::Result<u16> {
    let Some(answer_by) = answer_by else {
        return Ok(seconds);
    };
    let left = answer_by.saturating_duration_since(Instant::now()).as_secs();
    let left = u16::try_from(left).unwrap_or(u16::MAX).saturating_sub(1);
    if left == 0 {
        tracing::error!(
            "Admin: a change was not begun, since what its request did before it took all of the request's time"
        );
        return Err(laravel::Error::new(504, NoTimeLeft));
    }

    Ok(seconds.min(left))
}

/// What a change is refused with, as a `504`, when what came before it in its request took all of that one's time.
#[derive(Debug)]
pub(crate) struct NoTimeLeft;

impl fmt::Display for NoTimeLeft {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("nothing was changed: what came before this change took all of the request's time")
    }
}

impl std::error::Error for NoTimeLeft {}

/// Until when whoever is answered at `answer_by` waits for something that takes `at_most`: a second in any case.
fn waits_until(answer_by: Option<Instant>, at_most: Duration) -> Instant {
    let now = Instant::now();
    let by = now + at_most;

    answer_by.map_or(by, |answer_by| by.min(answer_by.max(now + Duration::from_secs(1))))
}

/// By when a request that came in at `since` and has `time` for its answer is answered: the framework gives it
/// up at the end of that.
fn answered(since: Instant, time: Duration) -> Instant {
    since + time.saturating_sub(Duration::from_secs(1))
}

/// The same for a request that comes in now, of somebody who isn't signed in.
pub(crate) fn answers_until(time: Duration) -> Instant {
    answered(Instant::now(), time)
}

/// Runs a change to its end, whatever becomes of the request that asked for it.
///
/// The framework stops a handler at its next wait once its client has gone. A change cut there
/// may already be written, and what was to follow the write, the record of it, would never run:
/// whoever sends a change and hangs up at the right moment would change something and leave no
/// line. So a change runs as a task of its own, its record with it, and the handler waits for
/// the task. A client that leaves takes the wait away and nothing else.
///
/// A change holds a database connection for as long as it runs, which is some seconds at most
/// ([`behind`](crate::behind)), and other changes wait behind it. So only a few are let run at once: three
/// changes to users and roles, two saves of people's own profiles, one save of settings. However long a lock is
/// held, by the admin or by something outside it, the changes waiting for it never hold more than these few
/// of the application's connections, and the rest of the application goes on being served.
///
/// Who may take one of those places is asked before it is taken, each kind in its own way: see
/// [`Room`]. A place is given back when the change is through, and its leave to hold a connection once what the application
/// does after it is as well: that may hold one too. See [`Allowed`].
pub(crate) async fn to_the_end<T, F>(room: Room, change: impl FnOnce(Allowed) -> F) -> laravel::Result<T>
where
    F: Future<Output = laravel::Result<T>> + Send + 'static,
    T: Send + 'static,
{
    let admin = laravel::resolve::<crate::registry::Admin>().await?;
    let rooms = admin.rooms();
    let whose = match &room {
        Room::Managers(access) | Room::Own(access) | Room::Settings(access) => access.user_id(),
        Room::ByLink { user, .. } => user,
    };
    let whose: String = whose.to_owned();
    let (answer_by, held) = match room {
        Room::Managers(access) => {
            // Asked of what the request already carries, before anything is taken. Taken first,
            // a place would be held by everyone the look behind the lock then refuses, for as
            // long as they wait for that lock: someone who may reach a screen and doesn't
            // manage could keep every place, and every manager out.
            if !access.manages().await? {
                laravel::abort!(403);
            }

            (access.answer_by(), a_managers_place(rooms, access.user_id()).await?)
        }
        Room::Own(access) => {
            let held = a_place_of_ones_own(rooms, &rooms.own, access.user_id()).await?;

            (access.answer_by(), held)
        }
        Room::ByLink { user, answer_by } => (Some(answer_by), a_place_by_link(rooms, &user).await?),
        Room::Settings(access) => {
            let held = a_place_of_ones_own(rooms, &rooms.settings, access.user_id()).await?;

            (access.answer_by(), held)
        }
    };
    let allowed = Allowed::with(held, answer_by, &whose);
    // What is held goes with the change, and is given back when that has ended, not when
    // the request that asked for it has.
    let (waits, change) = crate::behind::heard(Box::pin(change(allowed)));
    let change = outlives(change);
    match change.await {
        Ok(()) => waits.came_to(),
        Err(stopped) => Err(laravel::Error::msg(format!(
            "a change in the admin stopped before its end: {stopped}"
        ))),
    }
}

/// Runs `work` in a task that whoever asked for it can't end by leaving.
///
/// An application that is told to stop waits for the requests it is answering, and for background work, up to its own limit;
/// it doesn't wait for a task like this one. So while the work runs a piece of background work stands for it: what was asked
/// for by somebody who left is done and logged before the process ends. At the limit that is let go of, and it ends the work
/// with it: a change that got its lock a moment later would be made while its client is told that the server stopped. It is
/// refused once the application is stopping: this request is one it is still answering then, and it waits for that.
pub(crate) fn outlives<T: Send + 'static>(work: impl Future<Output = T> + Send + 'static) -> JoinHandle<T> {
    let (running, mut ended) = watch::channel(());
    let work = laravel::task::spawn(async move {
        // Dropped when the work has ended, has failed or has panicked.
        let _running = running;
        work.await
    });
    let ending = work.abort_handle();
    let _ = laravel::task::background(async move {
        // Made here, in the work itself: work that is refused is dropped without having begun,
        // and ends nothing.
        let _ends = Ends(ending);
        while ended.changed().await.is_ok() {}

        Ok(())
    });

    work
}

/// What a change was let in with: its place among those on their way and its leave to hold a connection, which are given
/// back when the last copy of this is dropped, the moment by which whoever asked for it is told what became of it, and who
/// that is. A change that a package makes by itself, or that nobody asked for in a request, as a command's is, has none.
#[derive(Clone, Default)]
pub(crate) struct Allowed {
    answer_by: Option<Instant>,
    place: Option<Arc<Mutex<Option<Held>>>>,
    /// Of those there are for all of them together: see [`Rooms::a_connection`](crate::registry::Rooms::a_connection).
    _leave: Option<Arc<MayHold>>,
    has_gone_on: Arc<AtomicBool>,
    whose: Option<Arc<str>>,
    /// Whether another change of that person's was made while this one waited for its turn.
    had_to_wait: bool,
    /// Of a change that a package makes for a request, until it is made or undone.
    turn: Arc<Mutex<Option<MaySave>>>,
}

impl Allowed {
    fn with(held: Held, answer_by: Option<Instant>, whose: &str) -> Self {
        Self {
            answer_by,
            _leave: Some(Arc::clone(&held.leave)),
            had_to_wait: held.turn.as_ref().is_some_and(|turn| turn.had_to_wait),
            place: Some(Arc::new(Mutex::new(Some(held)))),
            whose: Some(Arc::from(whose)),
            ..Self::default()
        }
    }

    /// One that holds the only place there is, and leave to hold the only connection: that place, and then that leave.
    #[cfg(test)]
    pub(crate) fn in_the_only_place() -> (Self, [Arc<Semaphore>; 2]) {
        let there_are = [Arc::new(Semaphore::new(1)), Arc::new(Semaphore::new(1))];
        let one = |of: &Arc<Semaphore>| Arc::clone(of).try_acquire_owned().expect("nobody has it");
        let held = Held {
            _place: one(&there_are[0]),
            turn: None,
            leave: Arc::new(vec![one(&there_are[1])]),
        };

        (Self::with(held, None, "7"), there_are)
    }

    /// How many of `seconds` a change may still take: see [`Access::seconds_left`].
    pub(crate) fn seconds_left(&self, seconds: u16) -> laravel::Result<u16> {
        seconds_left(self.answer_by, seconds)
    }

    /// Until when whoever asked waits for something that takes `at_most`: a second in any case.
    pub(crate) fn answer_by(&self, at_most: Duration) -> Instant {
        waits_until(self.answer_by, at_most)
    }

    /// Whether it stood in line behind another change of the same person: what was read for it before that may be so no more.
    pub(crate) fn had_to_wait(&self) -> bool {
        self.had_to_wait
    }

    /// The key of the person who asked for it.
    pub(crate) fn whose(&self) -> Option<&str> {
        self.whose.as_deref()
    }

    /// Whether what the application does after a change made with this goes on still, with nobody waiting for it.
    pub(crate) fn has_gone_on(&self) -> bool {
        self.has_gone_on.load(Ordering::Acquire)
    }

    /// Has `tx` say that the change is made once it is kept. It is the first of all that waits for the commit. Where the
    /// server is asked to keep the change that is said by then.
    async fn is_made_with(&self, tx: &mut Transaction<'_>) -> laravel::Result<()> {
        let of_this = self.clone();

        tx.after_commit(async move || {
            of_this.is_made();

            Ok(())
        })
        .await
    }

    /// For a change that is made: the next one of a package's may begin.
    pub(crate) fn is_made(&self) {
        let was = lock(&self.turn).take();
        drop(was);
    }

    /// For a change that is made, while what the application does after it goes on: its place and its person's turn are
    /// free for the next. It keeps its leave to hold a connection, which it may do, so there are never more of these than
    /// the application can spare connections for.
    pub(crate) fn goes_on(&self) {
        self.has_gone_on.store(true, Ordering::Release);
        if let Some(place) = &self.place {
            let was = lock(place).take();
            drop(was);
        }
    }
}

pub(crate) fn lock<T>(what: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Ends a change when it is dropped. A change that has ended by itself is left as it is.
struct Ends(AbortHandle);

impl Drop for Ends {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// `person`'s turn among their own changes to users and roles, and then one of the places for those, waited for as a save of
/// one's own is: `503` when [`OWN_WAIT`] seconds run out. These changes go one after another behind one lock, so more than a
/// few with a database connection would be a longer queue for that lock and nothing else. And one person has one of the
/// places at the most: whoever sends change after change would have them all, and nobody else could take the account away.
async fn a_managers_place(rooms: &crate::registry::Rooms, person: &str) -> laravel::Result<Held> {
    let waited = waited_for(
        (&rooms.managing, &rooms.managers),
        rooms.a_connection(),
        person,
        OWN_WAIT,
    );
    if let Some(held) = waited.await? {
        return Ok(held);
    }
    if !rooms.managing.is_said(person) {
        tracing::warn!(
            person,
            "Admin: a change to users or roles waited {OWN_WAIT} seconds for those before it, and wasn't begun"
        );
    }

    Err(laravel::Error::new(503, NoRoom))
}

/// `person`'s turn among their own saves, and then one of the places in `room`, each waited for in the order of
/// arrival, for [`OWN_WAIT`] seconds in all; `503` when that runs out. Nothing of the database is held while it
/// waits.
async fn a_place_of_ones_own(
    rooms: &crate::registry::Rooms,
    room: &Arc<Semaphore>,
    person: &str,
) -> laravel::Result<Held> {
    let waited = waited_for((&rooms.turns, room), rooms.a_connection_of_ones_own(), person, OWN_WAIT);
    if let Some(held) = waited.await? {
        return Ok(held);
    }
    if !rooms.turns.is_said(person) {
        tracing::warn!(
            person,
            "Admin: a change of this person's own waited {OWN_WAIT} seconds for those before it, and wasn't begun"
        );
    }

    Err(laravel::Error::new(503, NoRoom))
}

/// The same for a new password by a link, in a line of its own: it ends the sessions of whoever sends that person's saves,
/// and mustn't wait behind them. Its connection is one of those that people's own saves leave to the managers: what follows
/// those may go on for ever, and whoever has a link can't sign in and ask for help.
async fn a_place_by_link(rooms: &crate::registry::Rooms, person: &str) -> laravel::Result<Held> {
    let waited = waited_for((&rooms.links, &rooms.by_link), rooms.a_connection(), person, OWN_WAIT);
    let Some(held) = waited.await? else {
        laravel::abort!(503);
    };

    Ok(held)
}

/// `person`'s turn among `turns`, one of the places in `room` and then a `connection`, waited for `seconds` in all: `None`
/// when that wasn't enough.
async fn waited_for(
    (turns, room): (&Turns, &Arc<Semaphore>),
    connection: impl Future<Output = laravel::Result<MayHold>>,
    person: &str,
    seconds: i64,
) -> laravel::Result<Option<Held>> {
    let waited = laravel::task::timeout(seconds.seconds(), async {
        let turn = turns.take(person).await?;
        let place = Arc::clone(room).acquire_owned().await?;

        Ok(Held {
            _place: place,
            turn: Some(turn),
            leave: Arc::new(connection.await?),
        })
    })
    .await;

    waited.ok().transpose()
}

/// How long a look waits for its turn and for a place, in seconds, before it is refused with a `503`.
const LOOK_WAIT: i64 = 10;
/// How long a look may take once it has begun, in seconds: as long as the framework waits for an answer, unless told
/// otherwise.
const LOOK: u16 = 30;

tokio::task_local! {
    /// Set while a look has its place: one inside it has it too.
    static LOOKING: ();
}

/// Does `look`, a read that goes through a whole table, once it is its turn: one at a time for each person, and three
/// at once for everybody. It is for the list or the search of a table that may be large and that no index answers: the
/// database works on each for as long as it takes, and a few dozen of them at once, which one person can send, would
/// have every connection the application has, and nobody could sign in meanwhile.
///
/// It waits with no connection in hand, in the order the looks arrived, and one that has waited for ten seconds is a
/// `503`. Once it has begun it goes on also where nobody waits for it any more: a client that leaves leaves its
/// statement at the database, with the connection it is asked on, and the next look would be made beside it. So it is
/// a task of its own, and takes what it needs with it. It has 30 seconds; whoever still waits then gets a `504`, or the
/// framework's own `503` where its limit for a request, 30 seconds as it comes, is over first. The database is told to
/// stop as well: that takes a transaction for it, so on a server a look costs a few small statements more (four on
/// PostgreSQL, six on MySQL and MariaDB), and it is asked where changes are made and not at a copy for reading.
///
/// A look inside another has the place of that one. Read alone in it, one statement after another and outside any
/// transaction, and nothing that waits for something else: whoever comes next waits for it too. The README ("What reads
/// much is looked at in turn") says what else is another in it than outside, and that SQLite does otherwise.
///
/// ```ignore
/// async fn list(&self, request: &Request, query: &ListQuery) -> laravel::Result<Listing> {
///     otwdesign_admin::look_in_turn(request, found(query.clone())).await
/// }
/// ```
///
/// # Errors
///
/// Fails with a `403` for a guest and on a route outside the admin, with a `503` where no place was free in time, and
/// with the look's own error.
pub async fn look_in_turn<T: Send + 'static>(
    request: &Request,
    look: impl Future<Output = laravel::Result<T>> + Send + 'static,
) -> laravel::Result<T> {
    let Some(access) = Access::of(request) else {
        laravel::abort!(403);
    };
    // On the heap, as a change is: what is around it holds it more than once.
    let look = Box::pin(look);
    if is_looking() {
        return look.await;
    }
    let admin = laravel::resolve::<crate::Admin>().await?;

    looked(admin.rooms(), (access.user_id(), access.answer_by()), look).await
}

/// Whether this is asked in a look.
pub(crate) fn is_looking() -> bool {
    LOOKING.try_with(|()| ()).is_ok()
}

async fn looked<T: Send + 'static>(
    rooms: &crate::registry::Rooms,
    (person, answer_by): (&str, Option<Instant>),
    look: impl Future<Output = laravel::Result<T>> + Send + 'static,
) -> laravel::Result<T> {
    let place = a_place_to_look(rooms, person).await?;
    let allowed = Allowed::with(place, answer_by, person);
    let look = LOOKING.scope((), look);

    crate::behind::to_its_end(async move { crate::behind::one_look(&allowed, LOOK, look).await }).await
}

async fn a_place_to_look(rooms: &crate::registry::Rooms, person: &str) -> laravel::Result<Held> {
    let waited = waited_for(
        (&rooms.looking, &rooms.looks),
        rooms.a_connection_to_look(),
        person,
        LOOK_WAIT,
    );
    let Some(held) = waited.await? else {
        laravel::abort!(503);
    };

    Ok(held)
}

/// How long a change of a package's waits for its person's turn where nothing tells the admin how long the request has.
const SAVE_WAIT: Duration = Duration::from_secs(10);

/// How long a save of someone's own profile, or of settings, waits for its turn and for a place, in seconds,
/// before it is refused. It holds no database connection while it waits.
const OWN_WAIT: i64 = 5;

/// What a change holds while it is on its way.
struct Held {
    _place: OwnedSemaphorePermit,
    turn: Option<Turn>,
    leave: Arc<MayHold>,
}

/// Which kind of change is asking for a place, and for whom.
#[derive(Debug, Clone)]
pub(crate) enum Room {
    /// A change to users or roles, for the person this request was let in as. Only someone who manages takes a place, and
    /// one person has one of the three at the most. These changes go one after another behind one lock, so more of them with
    /// a connection each would be a longer queue for that lock and nothing else.
    Managers(Access),
    /// A person's save of their own profile. Anyone who may enter the admin sends these, so nobody gets more than
    /// their share: one person's saves go one after another, and only the one whose turn it is stands in line for a
    /// place. A save waits for both in the order it arrived, for a few seconds at most. So however many connections
    /// one account sends on, it is one in the line, and everyone else's save comes after one of theirs and not after
    /// all of them.
    Own(Access),
    /// A new password by a link that was mailed to a person, who isn't signed in. It is let in as one's own profile is,
    /// to places of its own.
    ByLink { user: String, answer_by: Instant },
    /// A save of settings, by whoever holds the screen's capability. It waits for the lock of the changes to users
    /// and roles, which can be long, so it has a place of its own: in one of the two above it would keep people from
    /// saving their own profile. There is one, since these go one after another in any case, and whoever finds it
    /// taken waits for it as above.
    Settings(Access),
}

/// Whose saves of one kind are on their way or waiting: a line for each such person, kept only while someone stands in
/// it.
#[derive(Debug, Clone)]
pub(crate) struct Turns {
    lines: Arc<Mutex<HashMap<Whose, Line>>>,
    /// How many of one person's wait at the most.
    wait: usize,
}

#[derive(Debug)]
struct Line {
    turns: Arc<Semaphore>,
    /// How many stand in it, waiting for a turn or having one.
    standing: usize,
    /// Whether the log says that somebody found it full. It does once, until the line is empty.
    said: bool,
}

/// How many saves of one person's wait at the most. Each does with the form it came with, all of it in memory. A browser
/// with a tab for each of a few dozen entries sends fewer at a moment, since each is made in a few milliseconds.
const SAVES_WAIT: usize = 30;

/// What the next one is refused with, as a `429`.
#[derive(Debug)]
pub(crate) struct ManyWait;

impl fmt::Display for ManyWait {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(
            "Many of your changes are waiting already, so nothing was changed by this one. Try it again in a moment.",
        )
    }
}

impl std::error::Error for ManyWait {}

/// What a change is refused with, as a `503`, when those before it left it no room.
#[derive(Debug)]
pub(crate) struct NoRoom;

impl fmt::Display for NoRoom {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(
            "Other changes are still being made, so nothing was changed by this one. Try it again in a moment.",
        )
    }
}

impl std::error::Error for NoRoom {}

impl Turns {
    /// Of what comes with a form.
    pub(crate) fn of_saves() -> Self {
        Self::of(SAVES_WAIT)
    }

    /// Of what comes with an address and nothing else.
    pub(crate) fn of_looks() -> Self {
        Self::of(usize::MAX)
    }

    #[cfg(test)]
    pub(crate) fn of_nobody_waiting() -> Self {
        Self::of(0)
    }

    fn of(wait: usize) -> Self {
        Self {
            lines: Arc::default(),
            wait,
        }
    }

    /// Waits for `person`'s turn, behind the saves of theirs that arrived before.
    async fn take(&self, person: &str) -> laravel::Result<Turn> {
        self.take_one_of(1, person).await
    }

    /// The same where `at_once` of a person's may be on their way beside each other: as many for everybody who asks here.
    ///
    /// # Errors
    ///
    /// Fails with a `429` at once when as many as may wait do so already.
    pub(crate) async fn take_one_of(&self, at_once: usize, person: &str) -> laravel::Result<Turn> {
        // Joined before the wait, so that a client who leaves while waiting leaves the line too.
        let (turns, standing) = match self.join(at_once, Whose::is(person)) {
            Ok(joined) => joined,
            Err(IsFull { said }) => {
                // Once for all who find it full. Each has its answer, and whoever sends thousands fills no log.
                if !said {
                    tracing::warn!(
                        person,
                        waiting = self.wait,
                        "Admin: more of a person's changes came at once than wait"
                    );
                }

                return Err(laravel::Error::new(429, ManyWait));
            }
        };

        let at_once = Arc::clone(&turns).try_acquire_owned().ok();
        let had_to_wait = at_once.is_none();
        let first = match at_once {
            Some(first) => first,
            None => turns.acquire_owned().await?,
        };

        Ok(Turn {
            _first: first,
            _standing: standing,
            had_to_wait,
        })
    }

    fn join(&self, at_once: usize, whose: Whose) -> Result<(Arc<Semaphore>, Standing), IsFull> {
        let mut lines = lock(&self.lines);
        let line = lines.entry(whose.clone()).or_insert_with(|| Line {
            turns: Arc::new(Semaphore::new(at_once)),
            standing: 0,
            said: false,
        });
        if line.standing >= at_once.saturating_add(self.wait) {
            return Err(IsFull {
                said: std::mem::replace(&mut line.said, true),
            });
        }
        line.standing += 1;
        let standing = Standing {
            turns: self.clone(),
            whose,
        };

        Ok((Arc::clone(&line.turns), standing))
    }

    /// Whether the log says already that more of `person`'s came than had room. It does from now on, until their line is
    /// empty.
    fn is_said(&self, person: &str) -> bool {
        lock(&self.lines)
            .get_mut(&Whose::is(person))
            .is_some_and(|line| std::mem::replace(&mut line.said, true))
    }

    /// How many people have a line now.
    #[cfg(test)]
    fn lines(&self) -> usize {
        lock(&self.lines).len()
    }
}

/// As many wait in a person's line as may, and whether the log says so already.
struct IsFull {
    said: bool,
}

/// A person's turn. Its fields are given back in this order: the turn first, to whoever of
/// theirs is next, and then the place in the line.
pub(crate) struct Turn {
    _first: OwnedSemaphorePermit,
    _standing: Standing,
    had_to_wait: bool,
}

/// A place in a person's line, waiting or at its head.
struct Standing {
    turns: Turns,
    whose: Whose,
}

impl Drop for Standing {
    /// Takes the line away when this was the last one standing in it, so that the lines kept
    /// are those of the saves on their way and no more.
    fn drop(&mut self) {
        let mut lines = lock(&self.turns.lines);
        let Some(line) = lines.get_mut(&self.whose) else {
            return;
        };
        line.standing -= 1;
        if line.standing == 0 {
            lines.remove(&self.whose);
        }
    }
}

/// A number that is the same while a user's stored password is the same, and changes when it
/// does. A request carries the mark of the account it was let in as; a change that reads the
/// account again compares, so a request that was already on its way when the password was reset
/// doesn't act for an account its session no longer belongs to.
pub(crate) fn password_mark<U: AdminUser>(user: &U) -> u64 {
    mark(user.auth_password().map(|hash| hash.as_str()))
}

/// A number that stands for `secret`, so that the request keeps no copy of it.
fn mark(secret: Option<&str>) -> u64 {
    use std::hash::{Hash, Hasher};

    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    secret.hash(&mut hasher);

    hasher.finish()
}

/// Takes the lock that every change to users and roles holds until it is done: the
/// Administrator role's row. Inside a transaction, it puts those changes one after another, so
/// that what each one reads about who may do what is still true when it writes.
pub(crate) async fn lock_management() -> laravel::Result<()> {
    let guard = registrar().await?.config().default_guard.clone();
    Role::query()
        .filter(Role::name.eq(ADMINISTRATOR) & Role::guard_name.eq(guard))
        .lock_for_update()
        .first()
        .await?;

    Ok(())
}

/// [`manager_now`], for an access that doesn't name the type of its user.
fn manager_again<U: AdminUser>(access: Access) -> Pending<'static, Access> {
    Box::pin(async move { Ok(manager_now::<U>(&access).await?.1) })
}

/// The signed-in user as they are now, read again: themselves and what they may do. A request
/// carries what was true when it arrived; a change to users or roles asks again, inside its
/// transaction and behind [`lock_management`], and goes on only for a manager.
pub(crate) async fn manager_now<U: AdminUser>(access: &Access) -> laravel::Result<(U, Access)> {
    manager_of(access, None).await
}

/// The same for a change to somebody, `whom`, whose row is held too. Where that has to be waited for, it comes before the look
/// at who asks: whatever was taken from them meanwhile, by a command or by the application's own code, counts.
pub(crate) async fn manager_of<U: AdminUser>(
    access: &Access,
    whom: Option<(U::Key, Hold)>,
) -> laravel::Result<(U, Access)> {
    // The manager's own row is held too, until the change is done. Their own Profile changes
    // that row without the lock above, so without this a password they set there, to take the
    // account back from whoever holds a session of it, could land between this look and the
    // change, and the change would be made all the same.
    let (actor, now) = as_let_in::<U>(access, OfThem::Edited, whom).await?;
    if !now.manages().await? {
        laravel::abort!(403);
    }

    Ok((actor, now))
}

/// The same for someone who changes their own account as the admin edits it: on Profile, which is there for whoever may
/// enter.
pub(crate) async fn edited_now<U: AdminUser>(access: &Access) -> laravel::Result<(U, Access)> {
    as_let_in::<U>(access, OfThem::Edited, None).await
}

/// The same for someone who changes what is their own, or settings: who they are and what they may do
/// now, with their own row held until the transaction ends. It asks whether they may still enter, and not
/// whether the admin edits their account: an application may keep an account out of its Users
/// screen, and that one has a sign-in of its own to look after too.
pub(crate) async fn actor_now<U: AdminUser>(access: &Access) -> laravel::Result<(U, Access)> {
    as_let_in::<U>(access, OfThem::Everyone, None).await
}

/// The connection the model says.
pub(crate) fn users_connection<U: AdminUser>() -> laravel::Result<db::Connection> {
    U::META.connection.map_or_else(db::default_connection, db::connection)
}

/// The users table itself, without what [`AdminUser::admin_users`] leaves out of it, on the connection the model says.
pub(crate) fn users_table<U: AdminUser>() -> laravel::Result<db::Builder> {
    Ok(users_connection::<U>()?.table(U::META.table))
}

/// Everybody in that table, as the application's model reads them.
pub(crate) fn everyone<U: AdminUser>() -> laravel::Result<db::Builder> {
    // The model's own columns, by name. PostgreSQL refuses a statement it has prepared for every column there is when one is
    // added, once on each connection.
    Ok(users_table::<U>()?.select(
        U::META
            .columns
            .iter()
            .map(|column| db::col(column.name))
            .collect::<Vec<_>>(),
    ))
}

/// How a change holds an account until it is through: nothing else changes it meanwhile, either way. PostgreSQL alone tells
/// the two apart. MySQL and MariaDB hold all of it for both, and let a change that waits have its turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Hold {
    /// For every change but the two below. What only refers to the account, such as an order that is added for them, goes on
    /// beside it. On PostgreSQL each such row passes whoever waits to have all of the account, so where one is added before
    /// the last is through, a password would never be set and a role never taken.
    AsItIs,
    /// For a deletion and a new address, which PostgreSQL makes only while no such row is being added. They ask for all of it
    /// at once: with a part in hand, the change and what adds the row could each wait for the other.
    Whole,
}

impl Hold {
    /// Reads `row`, and holds it.
    pub(crate) fn on<M>(self, row: db::Builder<M>) -> db::Builder<M> {
        match self {
            Self::AsItIs => row.lock_for_no_key_update(),
            Self::Whole => row.lock_for_update(),
        }
    }
}

/// Whose account a change may be sent from.
enum OfThem {
    /// Of those the admin edits ([`AdminUser::admin_users`]).
    Edited,
    Everyone,
}

/// The account this request was let in as, held, and what it may do now. A `403` when it is gone or the session the
/// request came in on is, when its password is not the one the request was let in with, and when it may not enter the
/// admin any more.
async fn as_let_in<U: AdminUser>(
    access: &Access,
    them: OfThem,
    whom: Option<(U::Key, Hold)>,
) -> laravel::Result<(U, Access)> {
    // A password reset is how a session is taken from whoever holds it. A request that was let
    // in before the reset, and reads the account after it, comes from such a session.
    //
    // A session the step asked nothing of is asked about at each of these changes. One that typed a code is where the step's
    // query says so, which is asked along with what the person may do.
    let session = access.0.for_now.as_deref().filter(|session| session.is_by_a_code());
    let (actor, now, goes_on) = access.behind_its_own_row(them, session, whom).await?;
    if session.is_none() || !goes_on {
        access.step_goes_on(&actor).await?;
    }

    Ok((actor, now))
}

/// The signed-in user's access, when they hold `capability`. Anyone else gets a `403`. It is
/// for a handler on an admin route, such as one added with [`Admin::routes`](crate::Admin::routes).
///
/// # Errors
///
/// Fails with a `403` for a guest, on a route outside the admin, and for a user without the
/// capability. Fails when Spatie's answer can't be read.
pub async fn authorize(request: &Request, capability: &str) -> laravel::Result<Access> {
    let Some(access) = Access::of(request) else {
        laravel::abort!(403);
    };
    if !access.can(capability).await? {
        laravel::abort!(403);
    }

    Ok(access)
}

/// Reads the signed-in user's access for every admin route, before anything asks about it.
///
/// Where a package added a step after the password ([`SignInStep`](crate::SignInStep)), this is
/// the admin's door for it. Whoever may enter and has not passed it gets no [`Access`], and
/// everything behind this goes by that: a page, an upload, an answer to a script, a package's
/// own route. So an address that asks nothing about the step is closed, not open. What such a
/// request carries instead is [`Waiting`], which says where to send it.
///
/// On its way back every answer passes [`Stays`] and then [`Refusals`] here, which are no layers of their own.
pub(crate) struct LoadAccess<U> {
    steps: Steps,
    user: PhantomData<fn() -> U>,
}

impl<U> LoadAccess<U> {
    pub(crate) const fn new(steps: Steps) -> Self {
        Self {
            steps,
            user: PhantomData,
        }
    }
}

impl<U: AdminUser> LoadAccess<U> {
    /// Hands `request` on with what is known of whoever asks. Answers with a cookie for them, where the step has one to give.
    async fn learn(&self, request: &mut Request) -> laravel::Result<Option<Cookie>> {
        let user: Option<U> = request.user().await?;
        let Some(user) = user else {
            return Ok(None);
        };
        let access = Access::for_user(&user).await?;
        let step = self.steps.first();
        // Someone who may not enter is told so, and is asked for no code first.
        let (stand, cookie) = match &step {
            Some(step) if access.can(ACCESS_ADMIN).await? => stand(&**step, request, &user).await?,
            _ => (Stand::Passed(None), None),
        };
        match stand {
            Stand::Passed(_) | Stand::AskedNothing => {
                let let_in_by = let_in_by(request, &user);
                let for_now = match step {
                    Some(step) => LetInForNow::here(step, &stand, request, &user)?.map(Arc::new),
                    None => None,
                };
                request.extensions_mut().insert(access.of_a_request(let_in_by, for_now));
            }
            Stand::Waits => {
                request.extensions_mut().insert(Waiting::ForACode);
            }
            Stand::Unanswered => {
                request.extensions_mut().insert(Waiting::ForAnAnswer);
            }
        }

        Ok(cookie)
    }
}

impl<U: AdminUser> Middleware for LoadAccess<U> {
    async fn handle(&self, mut request: Request, next: Next) -> laravel::Result<Response> {
        let cookie = self.learn(&mut request).await?;
        let (stays, refusals) = (Stays::of(&request), Refusals::of(&request));
        let response = stays.on(next.run(request).await).await;
        if let Some(refusals) = refusals.filter(|_| response.status().as_u16() == 403) {
            refusals.write_down(response.error()).await;
        }

        Ok(match cookie {
            Some(cookie) => response.with_cookie(cookie),
            None => response,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::any::Any;
    use std::pin::pin;

    use futures_util::future::poll_immediate;
    use spatie_permission::PermissionConfig;

    use super::*;

    #[test]
    fn only_a_keys_own_spelling_holds_what_the_key_holds() {
        assert_eq!(key_spelled("7"), Some(7));
        // Spatie's own reading takes the first two of these for user 7.
        for other in ["07", "+7", " 7", "7 ", "7.0", "", "abc", "７"] {
            assert_eq!(key_spelled(other), None, "{other:?}");
        }
    }

    #[test]
    fn a_registrar_without_a_callback_is_answered_from_grants() {
        assert!(grants_decide(&PermissionRegistrar::default()));
    }

    #[test]
    fn a_callback_or_wildcards_send_every_question_to_spatie() {
        let with_callback = PermissionRegistrar::default().before(|_| async { Ok(Some(true)) });
        assert!(!grants_decide(&with_callback));

        let wildcards = PermissionRegistrar::new(PermissionConfig {
            enable_wildcard_permission: true,
            ..PermissionConfig::default()
        })
        .unwrap();
        assert!(!grants_decide(&wildcards));

        // Teams can't be on for the role model the admin uses, so names stay the whole answer.
        let teams = PermissionRegistrar::new(PermissionConfig {
            teams: true,
            ..PermissionConfig::default()
        });
        assert!(teams.is_err());

        // A cache key can't talk the admin into the short way.
        let named = PermissionRegistrar::new(PermissionConfig {
            cache_key: "before: None".to_owned(),
            ..PermissionConfig::default()
        })
        .unwrap()
        .before(|_| async { Ok(None) });
        assert!(!grants_decide(&named));
    }

    /// A change has what its request has left, less a second for the database to keep it in, and no more than it
    /// may have in any case. With nothing left it is not begun.
    #[test]
    fn a_change_has_what_its_request_has_left() {
        let in_seconds = |seconds: f64| Some(Instant::now() + Duration::from_secs_f64(seconds));

        assert_eq!(seconds_left(None, 8).unwrap(), 8);
        assert_eq!(seconds_left(in_seconds(1e9), 8).unwrap(), 8);
        assert_eq!(seconds_left(in_seconds(9.5), 8).unwrap(), 8);
        assert_eq!(seconds_left(in_seconds(8.5), 8).unwrap(), 7);
        assert_eq!(seconds_left(in_seconds(2.5), 8).unwrap(), 1);
        for late in [in_seconds(1.5), in_seconds(0.0), Some(Instant::now())] {
            assert_eq!(seconds_left(late, 8).unwrap_err().status().as_u16(), 504);
        }
    }

    /// Whether `person` gets a turn within a moment.
    async fn in_a_moment(turns: &Turns, person: &str) -> Option<Turn> {
        laravel::task::timeout(50.milliseconds(), turns.take(person))
            .await
            .ok()?
            .ok()
    }

    /// Whether a place of `person`'s own is had within a moment.
    async fn own_in_a_moment(rooms: &crate::registry::Rooms, person: &str) -> Option<Held> {
        laravel::task::timeout(50.milliseconds(), a_place_of_ones_own(rooms, &rooms.own, person))
            .await
            .ok()
            .and_then(Result::ok)
    }

    /// What a save of someone's own profile is given, by the function the save calls: one
    /// person's second save waits for their first, and takes no place while it waits, so two
    /// other people's saves both find one.
    #[laravel::test(app = crate::tests::application)]
    async fn a_save_of_ones_own_stands_in_its_persons_line_before_it_takes_a_place() {
        let rooms = crate::registry::Rooms::beside(10);
        let first = own_in_a_moment(&rooms, "7").await.expect("nobody was before it");
        assert!(
            own_in_a_moment(&rooms, "7").await.is_none(),
            "the same person's next save waits for its turn"
        );
        // It took none of the two places while it waited: one is the first save's, and the
        // other is there for someone else.
        assert_eq!(rooms.own.available_permits(), 1);
        let other = own_in_a_moment(&rooms, "8").await.expect("a place for another person");
        // Both places are taken now, and a third person waits for one.
        assert!(own_in_a_moment(&rooms, "9").await.is_none());
        drop(first);
        let next = own_in_a_moment(&rooms, "7")
            .await
            .expect("the turn and the place were given back");
        drop((next, other));
        assert_eq!(rooms.own.available_permits(), 2);
        assert_eq!(rooms.turns.lines(), 0, "no line is kept for nobody");
    }

    /// One manager's changes to users and roles go one after another, so whoever sends many has one of the three places,
    /// and somebody else can take the account away meanwhile. A fourth manager's waits for a place behind those before it,
    /// and not behind what they send after that.
    #[laravel::test(app = crate::tests::application)]
    async fn one_managers_changes_keep_no_other_manager_out() {
        let soon = 20.milliseconds();
        let rooms = crate::registry::Rooms::beside(10);
        let first = a_managers_place(&rooms, "1").await.expect("nobody was before it");
        for _ in 0..5 {
            let next = laravel::task::timeout(soon, a_managers_place(&rooms, "1")).await;
            assert!(next.is_err(), "the same person's next change waits for its turn");
        }
        let second = a_managers_place(&rooms, "2").await.expect("another manager's");
        let third = a_managers_place(&rooms, "3").await.expect("and one more");

        let mut fourth = pin!(a_managers_place(&rooms, "4"));
        assert!(
            laravel::task::timeout(soon, &mut fourth).await.is_err(),
            "there are three"
        );
        let mut again = pin!(async {
            drop(first);
            a_managers_place(&rooms, "1").await
        });
        assert!(
            laravel::task::timeout(soon, &mut again).await.is_err(),
            "it comes after the fourth's"
        );
        assert!(
            laravel::task::timeout(soon, fourth)
                .await
                .is_ok_and(|place| place.is_ok()),
            "a place that is given back is the next one's in line"
        );
        drop((second, third));
        assert!(again.await.is_ok());
        assert_eq!(rooms.managing.lines(), 0, "no line is kept for nobody");
    }

    /// What somebody sends of their own, as whoever has a session of theirs does, keeps no new password by a link waiting:
    /// it ends that session.
    #[laravel::test(app = crate::tests::application)]
    async fn a_full_line_of_somebodys_own_saves_keeps_no_new_password_of_theirs_waiting() {
        let rooms = crate::registry::Rooms::beside(10);
        let first = a_place_of_ones_own(&rooms, &rooms.own, "7").await.expect("a place");
        let mut waiting: Vec<_> = (0..SAVES_WAIT)
            .map(|_| Box::pin(a_place_of_ones_own(&rooms, &rooms.own, "7")))
            .collect();
        for one in &mut waiting {
            assert!(poll_immediate(one).await.is_none(), "it waits");
        }
        let full = a_place_of_ones_own(&rooms, &rooms.own, "7").await;
        assert_eq!(full.err().expect("the line is full").status().as_u16(), 429);

        let by_link = laravel::task::timeout(20.milliseconds(), a_place_by_link(&rooms, "7")).await;
        assert!(by_link.is_ok_and(|place| place.is_ok()), "a link's isn't behind them");
        drop((first, waiting));
        assert_eq!(rooms.turns.lines(), 0, "no line is kept for nobody");
    }

    /// The stack that a look needs doesn't grow several times with what it looks with: see the same of a change.
    #[laravel::test]
    async fn a_large_look_is_not_a_large_future_around_it() {
        let large = || async {
            let large = [0_u8; 100_000];
            tokio::task::yield_now().await;

            Ok(large.len())
        };
        let request = Request::from_http(laravel_http::axum::http::Request::new(
            laravel_http::axum::body::Body::empty(),
        ));
        // Each is given it, and holds it once more until it is on the heap.
        let size = size_of_val(&look_in_turn(&request, large()));
        assert!(size < 220_000, "{size}");
        let size = size_of_val(&crate::change_within(5, large()));
        assert!(size < 220_000, "{size}");
        let room = Room::ByLink {
            user: "1".to_owned(),
            answer_by: Instant::now(),
        };
        let size = size_of_val(&to_the_end(room, |_| large()));
        assert!(size < 20_000, "{size}");
    }

    /// All that may take long holds no more connections than all but two, whichever kinds they are and whether or not the
    /// application is at something after them. In a pool of three one change can be made still, and one look goes on
    /// beside it. In a smaller one there is one for both.
    #[laravel::test]
    async fn what_takes_long_leaves_the_rest_two_connections() {
        /// A place of each kind for `person`, as far as there is one within a moment.
        async fn of_each_kind(rooms: &crate::registry::Rooms, person: &str) -> Vec<Held> {
            let moment = 20.milliseconds();
            let had = [
                laravel::task::timeout(moment, a_managers_place(rooms, person)).await,
                laravel::task::timeout(moment, a_place_of_ones_own(rooms, &rooms.own, person)).await,
                laravel::task::timeout(moment, a_place_of_ones_own(rooms, &rooms.settings, person)).await,
                laravel::task::timeout(moment, a_place_to_look(rooms, person)).await,
            ];

            had.into_iter().flatten().flatten().collect()
        }

        let fills = async |rooms: &crate::registry::Rooms| {
            let mut held = Vec::new();
            for person in ["1", "2", "3", "4", "5"] {
                for (at, place) in of_each_kind(rooms, person).await.into_iter().enumerate() {
                    let allowed = Allowed::with(place, None, person);
                    // What goes on after a change gives the change's place back, and not its connection.
                    if at < 3 {
                        allowed.goes_on();
                    }
                    held.push(allowed);
                }
            }

            held.len()
        };
        let app = Application::configure()
            .for_testing(env!("CARGO_MANIFEST_DIR"))
            .create();
        app.scope(async || {
            for (pool, together) in [(1, 1), (2, 1), (3, 2), (4, 2), (5, 3), (10, 8), (40, 15)] {
                let rooms = crate::registry::Rooms::beside(pool);
                assert_eq!(fills(&rooms).await, together, "of a pool of {pool}");
                assert_eq!(fills(&rooms).await, together, "again, of a pool of {pool}");

                // Whoever looks without end, each for half a minute, keeps nobody from being removed.
                let mut looks = Vec::new();
                for person in ["1", "2", "3", "4", "5"] {
                    let look = laravel::task::timeout(20.milliseconds(), a_place_to_look(&rooms, person)).await;
                    looks.extend(look.into_iter().flatten());
                }
                assert!(!looks.is_empty(), "of a pool of {pool}");
                let change = laravel::task::timeout(20.milliseconds(), a_managers_place(&rooms, "1"));
                if pool > 2 {
                    assert!(change.await.is_ok_and(|change| change.is_ok()), "of a pool of {pool}");
                    continue;
                }
                // There it waits for the look, and not for the next.
                let change = async { change.await.is_ok() };
                assert!(!change.await, "of a pool of {pool}");
                let (_, change) = tokio::join!(
                    async {
                        laravel::task::sleep(5.milliseconds()).await;
                        looks.clear();
                    },
                    laravel::task::timeout(20.milliseconds(), a_managers_place(&rooms, "1"))
                );
                assert!(change.is_ok_and(|change| change.is_ok()), "of a pool of {pool}");
            }
        })
        .await;
    }

    /// What packages change for people: so many of one person's at once, and of everybody's all but three of the pool, or
    /// all but one in a small one. One person has about half of them at the most, where there is more than one.
    /// Whoever leaves while they wait leaves no line behind.
    #[laravel::test(app = crate::tests::application)]
    async fn packages_changes_go_a_few_at_a_time() {
        for (pool, of_one, of_all) in [
            (1, 1, 1),
            (2, 1, 1),
            (3, 1, 2),
            (4, 1, 3),
            (5, 2, 4),
            (6, 2, 3),
            (8, 3, 5),
            (10, 3, 7),
        ] {
            let rooms = crate::registry::Rooms::beside(pool);
            let mut had = Vec::new();
            for person in 0..5 {
                let person = person.to_string();
                let before = had.len();
                while let Ok(leave) = laravel::task::timeout(20.milliseconds(), rooms.a_turn_to_save(&person)).await {
                    had.push(leave.expect("nobody closes a count"));
                }
                let left = of_all - before;
                assert_eq!(had.len() - before, of_one.min(left), "of a pool of {pool}");
            }
            had.clear();
            assert_eq!(rooms.saves.lines(), 0, "no line is kept for nobody");
        }
    }

    /// Files on their way to a store are some of what packages have at once. Whoever records one in a change for its sender
    /// finds a turn for that beside all of them, in the smallest pool as well.
    #[laravel::test(app = crate::tests::application)]
    async fn files_on_their_way_leave_a_turn_to_record_them() {
        for (pool, files) in [(1, 1), (2, 1), (3, 1), (4, 2), (5, 2), (6, 2), (8, 3), (10, 4), (20, 9)] {
            let rooms = crate::registry::Rooms::beside(pool);
            let soon = 20.milliseconds();
            let mut had = Vec::new();
            while let Ok(leave) = laravel::task::timeout(soon, rooms.a_connection_for_a_file()).await {
                had.push(leave.expect("nobody closes a count"));
            }
            assert_eq!(had.len(), files, "of a pool of {pool}");
            let turn = laravel::task::timeout(soon, rooms.a_turn_to_save("7")).await;
            assert!(turn.is_ok_and(|turn| turn.is_ok()), "of a pool of {pool}");
        }
    }

    /// The two counts are of one pool. Whoever fills both, in whichever order and with files on their way to a store among
    /// them, leaves the pages a connection. In a pool of six or more neither takes the last from the other.
    #[laravel::test(app = crate::tests::application)]
    async fn packages_changes_and_the_admins_own_together_leave_the_pages_a_connection() {
        for pool in 3..=12 {
            for (packages_first, with_files) in [(true, false), (true, true), (false, false), (false, true)] {
                let rooms = crate::registry::Rooms::beside(pool);
                let soon = 20.milliseconds();
                let (mut packages, mut files, mut own) = (Vec::new(), Vec::new(), Vec::new());
                for round in if packages_first { [0, 1] } else { [1, 0] } {
                    if round == 0 {
                        while with_files
                            && let Ok(leave) = laravel::task::timeout(soon, rooms.a_connection_for_a_file()).await
                        {
                            files.push(leave.expect("nobody closes a count"));
                        }
                        for person in 0..5 {
                            let person = person.to_string();
                            while let Ok(leave) = laravel::task::timeout(soon, rooms.a_turn_to_save(&person)).await {
                                packages.push(leave.expect("nobody closes a count"));
                            }
                        }
                    } else {
                        while let Ok(leave) = laravel::task::timeout(soon, rooms.a_connection()).await {
                            own.push(leave.expect("nobody closes a count"));
                        }
                        while let Ok(leave) = laravel::task::timeout(soon, rooms.a_connection_to_look()).await {
                            own.push(leave.expect("nobody closes a count"));
                        }
                        while let Ok(leave) = laravel::task::timeout(soon, rooms.a_connection_for_an_address()).await {
                            own.push(leave.expect("nobody closes a count"));
                        }
                    }
                }
                let had = packages.len() + files.len() + own.len();
                assert_eq!(
                    had,
                    usize::try_from(pool).unwrap() - 1,
                    "of a pool of {pool}, {packages_first}, {with_files}"
                );
                if pool > 5 {
                    assert!(
                        packages.len() + files.len() > 0,
                        "nothing of a package's goes on in a pool of {pool}"
                    );
                    assert!(
                        !own.is_empty(),
                        "nothing of the admin's own goes on in a pool of {pool}"
                    );
                }
            }
        }
    }

    /// However many saves of packages', saves of people's own and looks go on, in whichever order they came: in a pool of six
    /// or more somebody can be removed meanwhile. Whatever the saves of packages wait for, and however slow a store is, a look
    /// finds a connection too.
    #[laravel::test(app = crate::tests::application)]
    async fn whatever_goes_on_leaves_a_change_of_people_its_connection() {
        let soon = 20.milliseconds();
        for pool in 6..=12 {
            for order in [
                "pol", "plo", "opl", "olp", "lpo", "lop", "fpol", "fplo", "pflo", "plof", "ofpl", "lfpo", "flop",
                "lopf",
            ] {
                let rooms = crate::registry::Rooms::beside(pool);
                let mut had = Vec::new();
                for kind in order.chars() {
                    let before = had.len();
                    for person in 0..5 {
                        let person = person.to_string();
                        while let Ok(leave) = laravel::task::timeout(soon, async {
                            match kind {
                                'p' => rooms
                                    .a_turn_to_save(&person)
                                    .await
                                    .map(|leave| Box::new(leave) as Box<dyn Any>),
                                'o' => rooms.a_connection_of_ones_own().await.map(|leave| Box::new(leave) as _),
                                'f' => rooms.a_connection_for_a_file().await.map(|leave| Box::new(leave) as _),
                                _ => rooms.a_connection_to_look().await.map(|leave| Box::new(leave) as _),
                            }
                        })
                        .await
                        {
                            had.push(leave.expect("nobody closes a count"));
                        }
                    }
                    let (earlier, _) = order.split_once(kind).expect("one of them");
                    let goes_on = before == 0 || (kind == 'l' && !earlier.contains('o'));
                    assert!(
                        had.len() > before || !goes_on,
                        "nothing of {kind:?} goes on in a pool of {pool}, {order}"
                    );
                }
                assert!(
                    laravel::task::timeout(soon, rooms.a_connection()).await.is_ok(),
                    "nobody can be removed in a pool of {pool}, {order}"
                );
            }
        }
    }

    /// What the application does after changes may never end, and may hold a connection of its own. However many of them
    /// go on so, everybody can look still, and whoever saves only their own profile keeps nobody from being removed.
    #[laravel::test]
    async fn what_never_ends_after_changes_keeps_nobody_from_looking() {
        async fn in_a_moment<T>(place: impl Future<Output = laravel::Result<T>>) -> Option<T> {
            laravel::task::timeout(20.milliseconds(), place)
                .await
                .ok()
                .and_then(Result::ok)
        }

        let app = Application::configure()
            .for_testing(env!("CARGO_MANIFEST_DIR"))
            .create();
        app.scope(async || {
            // How many go on so until none is let in: of one person's own saves, and of managers' changes after them.
            // Whoever has a link, or wants one, isn't kept out by the first.
            for (pool, own, managers) in [
                (1, 1, 0),
                (2, 1, 0),
                (3, 1, 0),
                (4, 1, 0),
                (5, 1, 1),
                (6, 2, 1),
                (10, 6, 1),
            ] {
                let rooms = crate::registry::Rooms::beside(pool);
                let mut go_on = Vec::new();
                while let Some(place) = in_a_moment(a_place_of_ones_own(&rooms, &rooms.own, "7")).await {
                    let allowed = Allowed::with(place, None, "7");
                    allowed.goes_on();
                    go_on.push(allowed);
                }
                assert_eq!(go_on.len(), own, "of a pool of {pool}");
                let by_link = in_a_moment(a_place_by_link(&rooms, "8")).await;
                assert_eq!(by_link.is_some(), managers > 0, "of a pool of {pool}");
                drop(by_link);
                let asks = in_a_moment(async { rooms.a_connection_for_an_address().await }).await;
                assert!(asks.is_some(), "of a pool of {pool}");
                drop(asks);
                while let Some(place) = in_a_moment(a_managers_place(&rooms, "1")).await {
                    let allowed = Allowed::with(place, None, "1");
                    allowed.goes_on();
                    go_on.push(allowed);
                }
                assert_eq!(go_on.len() - own, managers, "of a pool of {pool}");
                let look = in_a_moment(a_place_to_look(&rooms, "7")).await;
                assert_eq!(look.is_some(), pool > 2, "of a pool of {pool}");
            }
            // The same of managers' changes alone, and of different people's own saves after them: the README's table.
            for (pool, managers, own) in [(1, 1, 0), (2, 1, 0), (3, 1, 0), (4, 1, 0), (5, 2, 0), (10, 7, 0)] {
                let rooms = crate::registry::Rooms::beside(pool);
                let mut go_on = Vec::new();
                while let Some(place) = in_a_moment(a_managers_place(&rooms, "1")).await {
                    let allowed = Allowed::with(place, None, "1");
                    allowed.goes_on();
                    go_on.push(allowed);
                }
                assert_eq!(go_on.len(), managers, "of a pool of {pool}");
                for whose in ["2", "3", "4"] {
                    if let Some(place) = in_a_moment(a_place_of_ones_own(&rooms, &rooms.own, whose)).await {
                        let allowed = Allowed::with(place, None, whose);
                        allowed.goes_on();
                        go_on.push(allowed);
                    }
                }
                assert_eq!(go_on.len() - managers, own, "of a pool of {pool}");
                let look = in_a_moment(a_place_to_look(&rooms, "7")).await;
                assert_eq!(look.is_some(), pool > 2, "of a pool of {pool}");
            }
        })
        .await;
    }

    /// A look whose connection is silent, or that computes for minutes, has its place no longer than its limit.
    #[laravel::test]
    async fn a_look_is_let_go_of_at_its_limit() {
        let rooms = crate::registry::Rooms::beside(10);
        let app = Application::configure()
            .for_testing(env!("CARGO_MANIFEST_DIR"))
            .with_env("DB_CONNECTION", "sqlite")
            .with_env("DATABASE_URL", "sqlite::memory:")
            .create();
        app.scope(async || {
            let begun = Instant::now();
            let answer_by = Some(begun + Duration::from_millis(2_500));
            let look = looked(&rooms, ("7", answer_by), std::future::pending::<laravel::Result<()>>());
            let given_up = laravel::task::timeout(10.seconds(), look)
                .await
                .expect("it has a limit");
            let error = given_up.unwrap_err();
            assert_eq!(error.status().as_u16(), 504);
            assert!(error.to_string().starts_with("the search was not through"), "{error}");
            assert!(begun.elapsed() < Duration::from_secs(3), "{:?}", begun.elapsed());
            let next = laravel::task::timeout(3.seconds(), a_place_to_look(&rooms, "7")).await;
            assert!(next.is_ok_and(|next| next.is_ok()), "its place is taken still");
        })
        .await;
    }

    /// The statement of a client that left is at the database still.
    #[laravel::test]
    async fn a_look_that_nobody_waits_for_any_more_has_its_place_until_it_is_through() {
        let rooms = crate::registry::Rooms::beside(10);
        let look = async || {
            let (let_go, waits) = tokio::sync::oneshot::channel::<()>();
            let look = looked(&rooms, ("7", None), async { Ok(waits.await?) });

            (laravel::task::timeout(50.milliseconds(), look).await.is_ok(), let_go)
        };
        let next = async || {
            laravel::task::timeout(50.milliseconds(), a_place_to_look(&rooms, "7"))
                .await
                .is_ok()
        };
        let app = Application::configure()
            .for_testing(env!("CARGO_MANIFEST_DIR"))
            .with_env("DB_CONNECTION", "sqlite")
            .with_env("DATABASE_URL", "sqlite::memory:")
            .create();
        app.scope(async || {
            let (through, let_go) = look().await;
            assert!(!through);
            assert!(!next().await, "it is made still");
            let _ = let_go.send(());
            assert!(next().await);
        })
        .await;
    }

    #[laravel::test(app = crate::tests::application)]
    async fn three_look_at_once_and_one_person_once() {
        let rooms = crate::registry::Rooms::beside(10);
        let in_a_moment = async |person: &'static str| {
            laravel::task::timeout(50.milliseconds(), a_place_to_look(&rooms, person))
                .await
                .ok()
                .and_then(Result::ok)
        };
        let first = in_a_moment("7").await.expect("nobody was before it");
        assert!(in_a_moment("7").await.is_none(), "the same person's next look waits");
        let others = [in_a_moment("8").await, in_a_moment("9").await];
        assert!(others.iter().all(Option::is_some), "two others look beside it");
        assert!(in_a_moment("10").await.is_none(), "a fourth waits");
        // Neither keeps the person from saving anything.
        assert!(own_in_a_moment(&rooms, "7").await.is_some());
        drop(first);
        assert!(in_a_moment("7").await.is_some());
        drop(others);
        assert_eq!((rooms.looks.available_permits(), rooms.looking.lines()), (3, 0));
    }

    /// One that is on its way for a request of `person`'s, which is answered by then.
    fn asked_by(person: &str, answer_by: Option<Instant>) -> Access {
        Access(Arc::new(Inner {
            id: person.to_owned(),
            name: person.to_owned(),
            password: 0,
            subject: Subject::new("user", person, "web"),
            grants: Grants::Asked,
            asked: Mutex::default(),
            roles: Mutex::default(),
            let_in_by: None,
            beside: Mutex::default(),
            has_direct: AtomicBool::new(false),
            about: Mutex::default(),
            address_and_role: Mutex::default(),
            waits: AtomicBool::new(false),
            since: Instant::now(),
            answer_by: Mutex::new(answer_by),
            manager: |_| Box::pin(async { Err(laravel::Error::msg("nobody asks this")) }),
            for_now: None,
        }))
    }

    /// A change of a package's that waits for its turn, or that has it, ends with its request: whoever asked is told that
    /// nothing was changed, and nothing is made after that.
    #[laravel::test]
    async fn a_change_in_turn_ends_with_its_request() {
        let app = Application::configure()
            .for_testing(env!("CARGO_MANIFEST_DIR"))
            .with_env("DB_CONNECTION", "sqlite")
            .with_env("DATABASE_URL", "sqlite::memory:")
            .create();
        app.scope(async || {
            let rooms = crate::registry::Rooms::beside(3);
            let has_it = rooms.a_turn_to_save("7").await.expect("nobody was before it");
            let begun = Instant::now();
            let soon = asked_by("7", Some(begun + Duration::from_millis(300)));
            let waits = laravel::task::timeout(3.seconds(), soon.made_in_turn(&rooms, 8, async |_| Ok(())));
            let error = waits.await.expect("its request is answered by now").unwrap_err();
            assert_eq!(error.status().as_u16(), 504);
            assert_eq!(rooms.saves.lines(), 1, "it left the line");
            drop(has_it);

            // One second of what is left is the database's.
            let begun = Instant::now();
            let soon = asked_by("7", Some(begun + Duration::from_millis(3_500)));
            let goes_on = async |_: &mut Transaction<'_>| {
                laravel::task::sleep(20.seconds()).await;

                Ok(())
            };
            let error = soon.made_in_turn(&rooms, 8, goes_on).await.unwrap_err();
            assert_eq!(error.status().as_u16(), 504);
            assert!(begun.elapsed() < Duration::from_millis(3_500), "{:?}", begun.elapsed());
            assert_eq!(rooms.saves.lines(), 0, "its turn is over");
        })
        .await;
    }

    #[laravel::test(app = crate::tests::application)]
    async fn one_persons_saves_take_turns_and_nobody_waits_for_someone_elses() {
        let turns = Turns::of_saves();
        let first = in_a_moment(&turns, "7").await.expect("nobody was before it");
        assert!(
            in_a_moment(&turns, "7").await.is_none(),
            "the same person's next save waits"
        );
        // Someone else's save is not behind it.
        let other = in_a_moment(&turns, "8")
            .await
            .expect("another person's line is their own");
        assert_eq!(turns.lines(), 2);
        drop(first);
        let next = in_a_moment(&turns, "7").await.expect("the turn was given back");
        drop((next, other));
        assert_eq!(turns.lines(), 0, "no line is kept for nobody");
    }

    #[laravel::test(app = crate::tests::application)]
    async fn a_save_that_leaves_while_it_waits_leaves_the_line() {
        let turns = Turns::of_saves();
        let first = in_a_moment(&turns, "7").await.expect("nobody was before it");
        for _ in 0..3 {
            // Each waits, is given up on, and is gone: the wait is dropped where it stands, as a
            // handler is when its client leaves.
            assert!(in_a_moment(&turns, "7").await.is_none());
        }
        assert_eq!(turns.lines(), 1, "the one whose turn it is still stands there");
        drop(first);
        assert_eq!(turns.lines(), 0);
        // And the line it left is not one the next save is stuck behind.
        assert!(in_a_moment(&turns, "7").await.is_some());
    }

    #[laravel::test(app = crate::tests::application)]
    async fn a_save_that_panics_gives_its_turn_back() {
        let turns = Turns::of_saves();
        let turn = in_a_moment(&turns, "7").await.expect("nobody was before it");
        let fell = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            let _turn = turn;
            panic!("a change that fell over");
        }));
        assert!(fell.is_err());
        assert_eq!(turns.lines(), 0);
        assert!(in_a_moment(&turns, "7").await.is_some());
    }

    #[laravel::test(app = crate::tests::application)]
    async fn the_turns_go_in_the_order_the_saves_arrived() {
        use std::pin::Pin;
        use std::task::{Context, Poll, Waker};

        let turns = Turns::of_saves();
        let first = in_a_moment(&turns, "7").await.expect("nobody was before it");
        let mut waiting: Vec<Pin<Box<dyn Future<Output = laravel::Result<Turn>>>>> = Vec::new();
        for _ in 0..5 {
            let turns = turns.clone();
            waiting.push(Box::pin(async move { turns.take("7").await }));
        }
        let mut context = Context::from_waker(Waker::noop());
        for save in &mut waiting {
            assert!(save.as_mut().poll(&mut context).is_pending(), "each joins the line");
        }
        drop(first);
        for next in 0..5 {
            // The later ones are asked first, and none of them is let in ahead of an earlier one.
            for later in (next + 1..5).rev() {
                assert!(waiting[later].as_mut().poll(&mut context).is_pending());
            }
            let Poll::Ready(turn) = waiting[next].as_mut().poll(&mut context) else {
                panic!("save {next} was next and did not get its turn");
            };
            assert!(turn.is_ok());
        }
        drop(waiting);
        assert_eq!(turns.lines(), 0);
    }
}
