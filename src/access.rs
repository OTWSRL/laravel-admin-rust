//! What the signed-in user may do, asked of Spatie once for each request.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::marker::PhantomData;
use std::sync::{Arc, Mutex, PoisonError};

use laravel::container::Inject;
use laravel::db::{self, col};
use laravel::http::{Middleware, Next};
use laravel::model::Model;
use laravel::prelude::*;
use spatie_permission::{
    GrantModel, Permission, PermissionKey, PermissionModel, PermissionRegistrar, Role, RoleModel, Subject,
};

use crate::capability::ADMINISTRATOR;
use crate::roles::{self, Known};
use crate::user::AdminUser;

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
    /// The session the request came in on. `None` for an access that was read for a user and
    /// not for a request.
    session: Option<String>,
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

/// The name of every permission `subject` holds, directly or through a role, in one query.
///
/// Spatie's `get_all_permissions` gives the same names in six. This reads the same rows of
/// Spatie's tables, named by Spatie's own models, and a test holds the two answers together.
/// It is used only where [`grants_decide`] says names are the whole answer.
pub(crate) async fn held(subject: &Subject) -> laravel::Result<BTreeSet<String>> {
    let key = <Role as RoleModel>::ModelKey::parse(&subject.id)?;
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
    pub async fn for_user<U: AdminUser>(user: &U) -> laravel::Result<Self> {
        let registrar = registrar().await?;
        let subject = registrar.for_model(user)?.subject().clone();
        let grants = if grants_decide(&registrar) {
            let names = held(&subject).await?;
            let exact_for = if spellings_may_merge()? {
                Some(exact_names(&subject, &names).await?)
            } else {
                None
            };
            Grants::Held { names, exact_for }
        } else {
            Grants::Asked
        };

        Ok(Self(Arc::new(Inner {
            id: user.auth_id().to_string(),
            name: user.admin_name(),
            password: password_mark(user),
            subject,
            grants,
            asked: Mutex::default(),
            roles: Mutex::default(),
            session: None,
        })))
    }

    /// This access, for a request that came in on the session `session`.
    fn on_session(mut self, session: Option<String>) -> Self {
        // Nobody else holds it yet: it was read a moment ago.
        if let Some(inner) = Arc::get_mut(&mut self.0) {
            inner.session = session;
        }

        self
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
    /// and make this look its first read.
    ///
    /// Whether the session is still stored is asked for the framework's `database` and `file`
    /// session drivers, by reading where the framework's settings say that driver keeps a
    /// session. The framework gives no way to ask a session store itself, so with `redis`,
    /// `memory`, `cookie` or a driver of the application's own, a session that was ended while
    /// the request was on its way is not noticed here.
    ///
    /// What is asked is whether the session the request came in on is still stored: its row or
    /// its file. It is not asked whether that session is still signed in as this person. The
    /// admin's sign-out and the framework's take the session away, and that is noticed. A
    /// sign-out of the application's own that keeps the session and forgets the user in it is
    /// not: an application with such a sign-out ends the session there as well.
    ///
    /// # Errors
    ///
    /// Fails with a `403` as said above, and when the user, their grants or the session can't be
    /// read.
    pub async fn now<U: AdminUser>(&self) -> laravel::Result<Self> {
        let actor = match crate::users::key::<U>(self.user_id()) {
            Some(key) => {
                // Asked where changes are written, since a copy for reading may not know yet.
                let own = U::admin_users().filter(U::META.key.eq(key)).use_write_connection();
                own.first().await?
            }
            None => None,
        };
        let Some(actor) = actor else {
            laravel::abort!(403);
        };
        if password_mark(&actor) != self.0.password {
            laravel::abort!(403);
        }
        if let Some(session) = &self.0.session
            && !still_stored(session).await?
        {
            laravel::abort!(403);
        }
        let now = Self::for_user(&actor).await?.on_session(self.0.session.clone());
        if !now.can(crate::capability::ACCESS_ADMIN).await? {
            laravel::abort!(403);
        }

        Ok(now)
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

    /// The signed-in user's access, on any admin route. `None` for a guest.
    #[must_use]
    pub fn of(request: &Request) -> Option<Self> {
        request.extension::<Self>().cloned()
    }

    /// Whether the user holds `capability`, as Spatie's `can` answers: an unknown capability
    /// is one nobody holds.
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

    /// Whether the user holds every one of `capabilities`.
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
    pub async fn manages(&self) -> laravel::Result<bool> {
        let roles = self.roles().await?;
        let Some(administrator) = roles.iter().find(|known| known.name() == ADMINISTRATOR) else {
            return Ok(false);
        };

        self.holds_all(&administrator.capabilities).await
    }

    /// Whether the user holds every one of `capabilities`, and there is at least one to hold: a
    /// role that holds nothing makes nobody a manager.
    pub(crate) async fn holds_all(&self, capabilities: &BTreeSet<String>) -> laravel::Result<bool> {
        Ok(!capabilities.is_empty() && self.can_all(capabilities.iter().map(String::as_str)).await?)
    }

    /// The signed-in user's key, as text.
    #[must_use]
    pub fn user_id(&self) -> &str {
        &self.0.id
    }

    /// The name the admin shows for the signed-in user.
    pub(crate) fn user_name(&self) -> &str {
        &self.0.name
    }
}

/// Whether the session `id` is still where the framework's own store for it keeps sessions:
/// its row in the session table for the `database` driver, its file for the `file` driver.
/// Signing out, and a new password, take a session from there. For any other driver the answer
/// is yes, unasked: see [`Access::now`].
///
/// The store itself can't be asked: the framework keeps it to itself. So this reads what the
/// framework's settings name, the way its built-in stores do, and asks only whether the
/// session is there, not how long it has been idle.
async fn still_stored(id: &str) -> laravel::Result<bool> {
    use laravel::config::session::Driver;

    let config = laravel::config();
    match &config.session.driver {
        Driver::Database | Driver::File if !names_a_session(id) => Ok(false),
        Driver::Database => {
            let connection = match &config.session.connection {
                Some(name) => db::connection(name)?,
                None => db::default_connection()?,
            };
            // Asked where the store writes, since a copy for reading may not know yet.
            connection
                .table(config.session.table.as_str())
                .filter(col("id").eq(id.to_owned()))
                .use_write_connection()
                .exists()
                .await
        }
        Driver::File => Ok(config.app.base_path.join(&config.session.files).join(id).is_file()),
        _ => Ok(true),
    }
}

/// Whether `id` can be a session's id: the framework makes one of forty letters and digits,
/// and takes no other from a cookie. Anything else names no session, and is never made part
/// of a file's path. The framework's own rule stands in front of this one, so no request
/// arrives with another kind of id: this is the second look, for the day that rule changes.
fn names_a_session(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

/// Runs a change to its end, whatever becomes of the request that asked for it.
///
/// The framework stops a handler at its next wait once its client has gone. A change cut there
/// may already be written, and what was to follow the write, the record of it, would never run:
/// whoever sends a change and hangs up at the right moment would change something and leave no
/// line. So a change runs as a task of its own, its record with it, and the handler waits for
/// the task. A client that leaves takes the wait away and nothing else.
///
/// A change holds a database connection for as long as it runs, and it runs for as long as the
/// database makes it wait for a lock. So only a few are let run at once: three changes to
/// users and roles, two saves of people's own profiles. One that finds no room is
/// answered `503` at once and has changed nothing. However long a lock is held, by the admin
/// or by something outside it, the changes waiting for it never hold more than these few of
/// the application's connections, and the rest of the application goes on being served.
pub(crate) async fn to_the_end<T, F>(room: Room, change: F) -> laravel::Result<T>
where
    F: Future<Output = laravel::Result<T>> + Send + 'static,
    T: Send + 'static,
{
    let admin = laravel::resolve::<crate::registry::Admin>().await?;
    let rooms = admin.rooms();
    let room = match room {
        Room::Managers => rooms.managers.clone(),
        Room::Own => rooms.own.clone(),
    };
    let Ok(place) = room.try_acquire_owned() else {
        laravel::abort!(503);
    };
    // The place goes with the task, and is given back when the change has ended, not when the
    // request that asked for it has.
    let change = async move {
        let _place = place;
        change.await
    };
    match laravel::task::spawn(change).await {
        Ok(done) => done,
        Err(stopped) => Err(laravel::Error::msg(format!(
            "a change in the admin stopped before its end: {stopped}"
        ))),
    }
}

/// Which of the two kinds of change is asking for a place.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Room {
    /// A change to users or roles.
    Managers,
    /// A person's save of their own profile.
    Own,
}

/// A number that is the same while a user's stored password is the same, and changes when it
/// does. A request carries the mark of the account it was let in as; a change that reads the
/// account again compares, so a request that was already on its way when the password was reset
/// doesn't act for an account its session no longer belongs to.
pub(crate) fn password_mark<U: AdminUser>(user: &U) -> u64 {
    use std::hash::{Hash, Hasher};

    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    user.auth_password().map(|hash| hash.as_str()).hash(&mut hasher);

    hasher.finish()
}

/// Takes the lock that every change to users and roles holds until it is done: the
/// Administrator role's row. Inside a transaction, it puts those changes one after another, so
/// that what each one reads about who may do what is still true when it writes.
pub(crate) async fn lock_management() -> laravel::Result<()> {
    let guard = registrar().await?.config().default_guard.clone();
    // A change waits here, and for the rows it holds, as long as the database makes it wait.
    // A limit of the admin's own on that wait was tried and taken out: giving up on a
    // statement doesn't take it out of the database's queue, where it went on holding this
    // lock for a change that had already been answered.
    Role::query()
        .filter(Role::name.eq(ADMINISTRATOR) & Role::guard_name.eq(guard))
        .lock_for_update()
        .first()
        .await?;

    Ok(())
}

/// The signed-in user as they are now, read again: themselves and what they may do. A request
/// carries what was true when it arrived; a change to users or roles asks again, inside its
/// transaction and behind [`lock_management`], and goes on only for a manager.
pub(crate) async fn manager_now<U: AdminUser>(access: &Access) -> laravel::Result<(U, Access)> {
    // The manager's own row is held too, until the change is done. Their own Profile changes
    // that row without the lock above, so without this a password they set there, to take the
    // account back from whoever holds a session of it, could land between this look and the
    // change, and the change would be made all the same.
    let actor = match crate::users::key::<U>(access.user_id()) {
        Some(key) => {
            let own = U::admin_users().filter(U::META.key.eq(key)).lock_for_update();
            own.first().await?
        }
        None => None,
    };
    let Some(actor) = actor else {
        laravel::abort!(403);
    };
    // A password reset is how a session is taken from whoever holds it. A request that was let
    // in before the reset, and reads the account after it, comes from such a session.
    if password_mark(&actor) != access.0.password {
        laravel::abort!(403);
    }
    let now = Access::for_user(&actor).await?;
    if !now.manages().await? {
        laravel::abort!(403);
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
pub(crate) struct LoadAccess<U>(PhantomData<fn() -> U>);

impl<U> LoadAccess<U> {
    pub(crate) const fn new() -> Self {
        Self(PhantomData)
    }
}

impl<U: AdminUser> Middleware for LoadAccess<U> {
    async fn handle(&self, mut request: Request, next: Next) -> laravel::Result<Response> {
        let user: Option<U> = request.user().await?;
        if let Some(user) = user {
            let session = request.session().ok().map(Session::id);
            let access = Access::for_user(&user).await?.on_session(session);
            request.extensions_mut().insert(access);
        }

        Ok(next.run(request).await)
    }
}

#[cfg(test)]
mod tests {
    use spatie_permission::PermissionConfig;

    use super::*;

    /// This reads the function and nothing else, and it is the one test that holds the guard:
    /// taken out of `still_stored`, where it is used, the guard fails no test. No test through
    /// the server can hold it, because nothing a client sends or an operator sets gets that
    /// far. In the framework release this crate is held to (`laravel-rust-http` 0.4.0,
    /// `session/middleware.rs` and `session/mod.rs`) a session's id is made in three places and
    /// no other: the cookie's value, taken only when it is forty letters and digits; the
    /// framework's own random letters and digits when it is not; and the same again when a
    /// session is regenerated or invalidated. No public call sets an id, no setting names one,
    /// and for a store of the application's own `still_stored` answers before it builds a path.
    /// So the guard is a second layer, for the day the framework's rule changes, and this test
    /// says what it has to refuse then.
    #[test]
    fn only_letters_and_digits_name_a_session() {
        assert!(names_a_session(&"aZ9".repeat(13)));
        assert!(names_a_session("a"));
        for other in [
            "",
            ".",
            "..",
            "../sessions/x",
            "a/b",
            "a\\b",
            "a b",
            "a\0b",
            "a\nb",
            "a%2fb",
            "\u{e4}",
            "a-b",
            "a.b",
        ] {
            assert!(!names_a_session(other), "{other:?}");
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
}
