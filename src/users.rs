//! The Users screen: the application's users, listed, added, edited and deleted.

use std::collections::BTreeSet;
use std::marker::PhantomData;
use std::time::Duration;

use laravel::db::Builder;
use laravel::hash::{MAX_PASSWORD_BYTES, Password};
use laravel::prelude::Request;
use spatie_permission::{GrantModel, Permission, Role, Scope, Subject};
use tokio::time::Instant;

use crate::access::{
    Access, Allowed, Hold, Room, look_in_turn, manager_now, manager_of, password_mark, registrar, to_the_end,
};
use crate::behind::{FOR_A_PACKAGE, Made, given_up, one_after_another, one_change};
use crate::belongings::{Gives, NotGiven, WAITS, an_uneven_pause, gives_nothing};
use crate::capability::{
    ACCESS_ADMIN, ADMINISTRATOR, CREATE_USERS, DELETE_USERS, EDIT_USERS, LIST_USERS, SUBSCRIBER, role_label,
};
use crate::config::LostPassword;
use crate::http::{enters, settings};
use crate::lost_password;
use crate::mail::leaves_site;
use crate::new_hash::{self, NewHash};
use crate::registry::Admin;
use crate::resource::{
    Action, BulkAction, Column, Field, Invalid, ListQuery, Listing, Notice, Resource, Row, Values, View, fingerprint,
    say_saved, seen, shown,
};
use crate::roles::Known;
use crate::sign_in::Held;
use crate::unmade::Unmade;
use crate::user::{AdminUser, EmailChangedByManager, NewUser, UserChanges, UserColumn};

/// The fewest characters a password set on the Users screen may have.
pub(crate) const MIN_PASSWORD: usize = 8;

/// The key of the action that deletes people.
const DELETE: &str = "delete";

/// The page that asks before it does, below the admin.
pub(crate) const DELETION: &str = "users/delete";

/// The key of the action that has a link to set a new password mailed to people.
const SEND_RESET: &str = "send_reset";

/// How many administrators are read at a time, to ask each whether they can still manage.
const ASKED: u64 = 25;

/// The key of the field that shows what a user holds apart from their role.
const DIRECT: &str = "direct_grants";

/// The key of the tick box that takes those away.
const REMOVE_DIRECT: &str = "remove_direct_grants";

/// The role field's value for "no role". The field is required, so a form that leaves the role
/// out is refused, and never read as taking the role away.
const NO_ROLE: &str = "_none";

/// The application's users, at `{admin}/users`.
pub(crate) struct Users<U>(PhantomData<fn() -> U>);

impl<U> Users<U> {
    pub(crate) const fn new() -> Self {
        Self(PhantomData)
    }
}

const COLUMNS: [(UserColumn, &str, &str); 2] = [
    (UserColumn::Name, "name", "Name"),
    (UserColumn::Email, "email", "Email"),
];

/// The key that the text `id` is the spelling of, when it is one. A user's key is an integer, and
/// only the digits it is written with stand for it: `07`, `+7` and `7.0` are nobody's key, where
/// a looser reading would make each of them user `7`'s. (White space round a value never gets
/// here from a request: the framework takes it off first, and ` 7` arrives as `7`.)
pub(crate) fn key<U: AdminUser>(id: &str) -> Option<U::Key> {
    <U::Key as crate::user::IntegerKey>::spelled(id)
}

/// A user with the roles they have and the capabilities given to them directly.
pub(crate) struct Person<U> {
    pub(crate) user: U,
    roles: Vec<String>,
    direct: BTreeSet<String>,
}

impl<U: AdminUser> Person<U> {
    fn id(&self) -> String {
        self.user.auth_id().to_string()
    }

    fn is_administrator(&self) -> bool {
        self.roles.iter().any(|role| role == ADMINISTRATOR)
    }

    /// The capabilities given to this user directly, for a person to read.
    fn direct_grants(&self) -> String {
        self.direct.iter().map(String::as_str).collect::<Vec<_>>().join(", ")
    }

    /// What the edit form shows of this user. A save compares it with what its form showed.
    fn shown(&self) -> Values {
        Values::from([
            ("name".to_owned(), self.user.admin_name()),
            ("email".to_owned(), self.user.admin_email()),
            (
                "role".to_owned(),
                self.roles.first().cloned().unwrap_or_else(|| NO_ROLE.to_owned()),
            ),
            (DIRECT.to_owned(), self.direct_grants()),
            // For the form's fingerprint: something that changes with the password, and not even its hash.
            ("password".to_owned(), password_mark(&self.user).to_string()),
        ])
    }
}

/// The users `users` selects, each with their roles and direct grants, in a fixed number of
/// queries however many users there are.
async fn people<U: AdminUser>(users: Builder<U>) -> laravel::Result<Vec<Person<U>>> {
    let registrar = registrar().await?;
    let guard = registrar.config().default_guard.clone();
    let scope = Scope {
        guard: &guard,
        team: None,
    };

    Ok(registrar
        .models_with_relations(&scope, users)
        .await?
        .into_iter()
        .map(|loaded| Person {
            user: loaded.model,
            roles: loaded.roles.into_iter().map(|role| role.name).collect(),
            direct: loaded
                .permissions
                .iter()
                .map(|permission| permission.grant_name().to_owned())
                .collect(),
        })
        .collect())
}

/// The user `id` names, among the users the application lets the admin show. The id is the
/// key's own spelling: `7`, never ` 7`, `07` or `+7`.
async fn find<U: AdminUser>(id: &str) -> laravel::Result<Option<Person<U>>> {
    found(id, None).await
}

/// [`find`], holding the user's row until the transaction ends. A save holds it so that it and
/// the user's own Profile save, which holds the same row, come one after the other.
async fn find_and_hold<U: AdminUser>(id: &str, hold: Hold) -> laravel::Result<Option<Person<U>>> {
    found(id, Some(hold)).await
}

async fn found<U: AdminUser>(id: &str, hold: Option<Hold>) -> laravel::Result<Option<Person<U>>> {
    let Some(key) = key::<U>(id) else {
        return Ok(None);
    };
    let user = U::admin_users().filter(U::META.key.eq(key));
    let user = match hold {
        Some(hold) => hold.on(user),
        None => user,
    };

    Ok(people(user).await?.pop().filter(|person| person.id() == id))
}

/// Whether someone other than `leaving` holds the Administrator role and can still manage
/// users and roles. Each is asked through Spatie, so an administrator that the application's
/// own rules turn away doesn't count as the one who remains. The first who can is enough, so
/// on most sites one is asked.
///
/// A holder of the Administrator role is the one kind of manager that stays one whatever is
/// added later: every install gives that role every capability. So one of them must remain when
/// an administrator is deleted or given another role.
pub(crate) async fn a_manager_remains<U: AdminUser>(now: &Access, leaving: &[String]) -> laravel::Result<bool> {
    let registrar = registrar().await?;
    let guard = registrar.config().default_guard.clone();
    let scope = Scope {
        guard: &guard,
        team: None,
    };
    let roles = now.roles().await?;
    let Some(administrator) = roles.iter().find(|known| known.name() == ADMINISTRATOR) else {
        return Ok(false);
    };
    let leaving: Vec<U::Key> = leaving.iter().filter_map(|id| key::<U>(id)).collect();
    let mut page = 1;
    loop {
        let others = registrar
            .query_role(&scope, &[ADMINISTRATOR.into()], false, U::admin_users())
            .await?
            .filter(U::META.key.is_not_in(leaving.clone()))
            .order_by(U::META.key.asc())
            .for_page(page, ASKED);
        let others: Vec<U> = Builder::<U>::get(&others).await?;
        let last = (others.len() as u64) < ASKED;
        for other in others {
            if Access::for_user(&other)
                .await?
                .holds_all(&administrator.capabilities)
                .await?
            {
                return Ok(true);
            }
        }
        if last {
            return Ok(false);
        }
        page += 1;
    }
}

/// How many of those who may edit users are read at a time to find the managers among them.
const READ_AT_ONCE: usize = 500;

/// Those who manage users and roles, the oldest first, `most` at the most: who hold everything the
/// Administrator role holds, through roles, directly or both. Whom the application keeps out of the Users
/// screen manages nobody. Five or six statements, and three more for each five hundred people who may edit
/// users: a site may let its whole support do that, and the managers are looked for behind them too.
pub(crate) async fn managers<U: AdminUser>(most: usize) -> laravel::Result<Vec<U>> {
    let known = crate::roles::load().await?;
    let of = |name: &str| {
        known
            .iter()
            .find(|role| role.name() == name)
            .map(|role| &role.capabilities)
    };
    let Some(needed) = of(ADMINISTRATOR).filter(|needed| needed.contains(EDIT_USERS)) else {
        return Ok(Vec::new());
    };
    let registrar = registrar().await?;
    let guard = registrar.config().default_guard.clone();
    let scope = Scope {
        guard: &guard,
        team: None,
    };
    let holding = registrar
        .query_permission(&scope, &[EDIT_USERS.into()], false, U::admin_users())
        .await?
        .order_by(U::META.key.asc())
        .limit(READ_AT_ONCE as u64)
        .use_write_connection();

    let mut found = Vec::new();
    let mut some = holding.clone();
    loop {
        let people = people(some).await?;
        let last = people
            .last()
            .filter(|_| people.len() == READ_AT_ONCE)
            .map(|person| U::META.key.get(&person.user).clone());
        found.extend(people.into_iter().filter(|person| {
            let through_roles = person.roles.iter().filter_map(|role| of(role)).flatten();
            let held: BTreeSet<&String> = through_roles.chain(&person.direct).collect();

            needed.iter().all(|capability| held.contains(capability))
        }));
        match last.filter(|_| found.len() < most) {
            Some(last) => some = holding.clone().filter(U::META.key.gt(last)),
            None => break,
        }
    }
    found.truncate(most);

    Ok(found.into_iter().map(|person| person.user).collect())
}

/// The people on the Users screen who hold `capability`, through a role or directly, as a query to go on with: for a
/// [lookup](crate::Field::lookup) that offers whoever may do something, and for the look whether the one who was chosen is among
/// them. One small statement, and the query is another.
///
/// ```ignore
/// let writers = otwdesign_admin::who_can::<U>("edit_posts").await?;
/// let chosen = writers.filter(U::META.key.eq(key)).first().await?;
/// ```
///
/// It goes by what is stored. Somebody whom only a rule of the application's own lets do it, with no role and no grant that says
/// so, isn't found. Nor is anybody for a capability that isn't installed.
///
/// # Errors
///
/// Fails with the database.
pub async fn who_can<U: AdminUser>(capability: &str) -> laravel::Result<Builder<U>> {
    let registrar = registrar().await?;
    let guard = registrar.config().default_guard.clone();
    let scope = Scope {
        guard: &guard,
        team: None,
    };
    let holding = registrar
        .query_permission(&scope, &[capability.into()], false, U::admin_users())
        .await;

    match holding {
        Err(error) if crate::install::missing(&error) => {
            Ok(U::admin_users().filter(U::META.key.is_in(Vec::<U::Key>::new())))
        }
        holding => holding,
    }
}

/// What is said when a change would leave nobody who can manage users and roles.
pub(crate) const NOBODY_LEFT: &str =
    "That would leave no administrator who can manage users and roles. Make someone else an administrator first.";

/// Takes away every role and direct grant kept under the user's key, in every guard. A new user
/// starts with nothing: rows left behind by a user who was deleted without Spatie's knowledge
/// are not inherited, whichever guard they were given in.
pub(crate) async fn forget_grants<U: AdminUser>(user: &U) -> laravel::Result<()> {
    let registrar = registrar().await?;
    let mut guards: BTreeSet<String> = <Role as GrantModel>::query()
        .distinct()
        .pluck(Role::GUARD)
        .await?
        .into_iter()
        .collect();
    let of_permissions: Vec<String> = <Permission as GrantModel>::query()
        .distinct()
        .pluck(Permission::GUARD)
        .await?;
    guards.extend(of_permissions);
    guards.insert(registrar.config().default_guard.clone());
    for guard in guards {
        let grants = registrar.user(Subject::for_model(user, &guard))?;
        grants.sync_roles(None::<&str>).await?;
        grants.sync_permissions(None::<&str>).await?;
    }

    Ok(())
}

/// The fields that say who a user is and how they sign in: the same on the Users screen and on
/// a person's own Profile, so that neither takes what the other refuses. `adding` is a form for somebody new, who has no
/// password yet.
pub(crate) fn identity_fields(adding: bool) -> Vec<Field> {
    let keeps = if adding {
        ""
    } else {
        " Leave it empty to keep the current password."
    };

    vec![
        Field::text("name", "Name").required(),
        Field::email("email", "Email").required(),
        Field::password("password", "Password").help(format!("At least {MIN_PASSWORD} characters.{keeps}")),
    ]
}

/// What is said to a manager of the user `id`, whom they gave `role` or none, where that leaves them no way in to the admin: the
/// sign-in form won't say why. The save is made by now, so nothing here fails it.
async fn no_way_in<U: AdminUser>(access: &Access, id: &str, role: Option<&str>) -> Option<&'static str> {
    let look = async || -> laravel::Result<_> {
        let lets_in = |known: &Known| role == Some(ADMINISTRATOR) || known.capabilities.contains(ACCESS_ADMIN);
        // The names are at hand, and settle it for whoever has a way in.
        if let Some(role) = role
            && access
                .roles()
                .await?
                .iter()
                .any(|known| known.name() == role && lets_in(known))
        {
            return Ok(None);
        }
        // They may have another: a capability of their own, or a rule of the application's.
        let Some(key) = key::<U>(id) else { return Ok(None) };
        let user: Option<U> = Builder::<U>::first(&U::admin_users().filter(U::META.key.eq(key))).await?;
        let Some(user) = user else { return Ok(None) };

        Ok((!enters(&user).await?).then_some(match role {
            None => "Without a role they can't sign in to the admin.",
            Some(_) => "Their role doesn't let them in to the admin.",
        }))
    };

    look().await.unwrap_or_else(|error: laravel::Error| {
        tracing::error!(user = %id, %error, "Admin: a user was saved, and whether they may enter the admin can't be read");
        None
    })
}

/// The role the form asks for: `None` when the form has no role field, `Some(None)` for no role.
fn asked_role(values: &Values) -> Option<Option<&str>> {
    values
        .get("role")
        .map(|role| Some(role.as_str()).filter(|role| *role != NO_ROLE))
}

/// A new password, when one was typed and it can be one.
pub(crate) fn password(values: &Values) -> Result<Option<Password>, Invalid> {
    let typed = values.get("password").map(String::as_str).unwrap_or_default();
    if typed.is_empty() {
        return Ok(None);
    }
    // Sign-in reads a field of spaces as one left empty, so such a password could never be used.
    if typed.trim().is_empty() {
        return Err(Invalid::field("password", "A password can't be spaces alone."));
    }
    if typed.chars().count() < MIN_PASSWORD {
        return Err(Invalid::field(
            "password",
            format!("Password must be at least {MIN_PASSWORD} characters."),
        ));
    }
    // What the hash reads. The framework refuses a longer one rather than cut it short.
    if typed.len() > MAX_PASSWORD_BYTES {
        return Err(Invalid::field(
            "password",
            format!(
                "Password can be at most {MAX_PASSWORD_BYTES} bytes, which is fewer characters when they aren't plain letters."
            ),
        ));
    }

    Ok(Some(Password::from(typed)))
}

/// The address to store for a new user, or for one whose address is being changed: plain ASCII,
/// in lowercase. Sign-in looks an address up in lowercase when the typed spelling isn't stored,
/// and takes plain addresses only.
pub(crate) fn email(values: &Values) -> Result<String, Invalid> {
    let typed = values.get("email").map(String::as_str).unwrap_or_default();
    if !crate::form::looks_like_email(typed) {
        return Err(Invalid::field(
            "email",
            "Enter an email address in plain letters and digits, such as name@example.com.",
        ));
    }

    Ok(typed.to_lowercase())
}

pub(crate) fn name(values: &Values) -> String {
    values.get("name").cloned().unwrap_or_default()
}

fn ticked(values: &Values, key: &str) -> bool {
    values.get(key).is_some_and(|value| value == "1")
}

/// A failed write, as a message beside the email field when the address is already in use.
fn written<T>(result: laravel::Result<T>) -> laravel::Result<Result<T, Invalid>> {
    match result {
        Ok(value) => Ok(Ok(value)),
        Err(error) if laravel::db::is_unique_violation(&error) => Ok(Err(Invalid::field(
            "email",
            "A user with this email address already exists.",
        ))),
        Err(error) => Err(error),
    }
}

/// What is said of a deletion that waited for an account until its time was over. On PostgreSQL that can go on for as long as
/// rows that refer to the person are added without a pause, by a session of theirs perhaps, and those don't hold up what ends
/// that session ([`Hold::AsItIs`]).
const DELETION_WAITS: &str = "Something else is using their account or yours. Try again in a minute. If it goes on, take their \
     role away and set a new password for them first, in Edit User: that signs them out at once, and less can hold it up.";

/// The same of a new address.
const ADDRESS_WAITS: &str = "Nothing was changed. Something else is using their account or yours, and a new email address waits \
     for that. Try again in a minute. If it goes on, save the rest without the new address: less can hold that up.";

/// What a save found once it had the lock and had read everything again.
enum Saved {
    Done(Change),
    Gone,
    Refused(Invalid),
}

/// What a save changed, for the record of it.
struct Change {
    actor: String,
    user: String,
    password: bool,
    email: bool,
    role: bool,
    direct_grants_removed: bool,
}

/// Whether the admin mails links that set a new password, for the Users screen to offer it.
fn mails_links() -> bool {
    settings().lost_password() == LostPassword::Own
}

/// Has a link to set a new password mailed to the ticked users, for a manager: the same mail, with
/// the same link, that "Lost your password?" sends. Whoever sends it never sees the link.
async fn send_links<U: AdminUser>(access: Access, keys: Vec<U::Key>) -> laravel::Result<Notice> {
    // Asked in front of everything, and said as it is: a link in a log would be a way in.
    if !leaves_site().await.may_arrive() {
        return Ok(Notice::error(lost_password::NO_MAIL_FOR_MANAGERS));
    }
    let (me, ticked) = to_the_end(Room::Managers(access.clone()), |allowed| async move {
        one_change(&allowed, async || {
            // Who is asking is read again, right before: a session that ended or a right that was
            // taken away since the request arrived sends nothing. Nothing of a user is changed, so the
            // lock that changes to users take isn't.
            let (actor, now) = manager_now::<U>(&access).await?;
            if !now.can(EDIT_USERS).await? {
                laravel::abort!(403);
            }
            let ticked: Vec<U> = U::admin_users()
                .filter(U::META.key.is_in(keys.clone()))
                .order_by(U::META.key.asc())
                .get()
                .await?;

            Ok((actor.auth_id().to_string(), ticked))
        })
        .await?
        .known_to_be()
    })
    .await?;
    let all = ticked.len();
    let going: Vec<U> = ticked
        .into_iter()
        .filter(|user| user.auth_id().to_string() != me)
        .collect();
    let own = if going.len() < all {
        " Your own account was left out: set your password on your profile."
    } else {
        ""
    };
    let to = match &going[..] {
        [] if own.is_empty() => return Ok(Notice::error("No link was sent.")),
        [] => {
            return Ok(Notice::error(
                "Set your own password on your profile. No link was sent.",
            ));
        }
        [one] => format!("The site is sending {} a link to set a new password.", one.admin_name()),
        several => format!(
            "The site is sending {} users a link to set a new password. Whoever can't sign in to the admin gets none.",
            several.len()
        ),
    };

    Ok(match lost_password::send_to(going, me).await? {
        Ok(()) => Notice::success(format!("{to}{own}")),
        Err(why) => Notice::error(format!("{why}{own}")),
    })
}

/// The page of the list that `query` asks for, as `whoever` sees it.
async fn listed<U: AdminUser>(whoever: String, query: ListQuery) -> laravel::Result<Listing> {
    let mut users = U::admin_users();
    if let Some(view) = &query.view {
        let registrar = registrar().await?;
        let guard = registrar.config().default_guard.clone();
        let scope = Scope {
            guard: &guard,
            team: None,
        };
        users = registrar
            .query_role(&scope, &[view.as_str().into()], false, users)
            .await?;
    }
    if let Some(condition) = query.search.as_deref().and_then(U::admin_search) {
        users = users.filter(condition);
    }
    let total = users.count().await?;
    let sorted = query.sort.as_ref().and_then(|sort| {
        let (column, ..) = COLUMNS.into_iter().find(|(_, key, _)| *key == sort.column)?;
        U::admin_order(column, sort.descending)
    });
    if let Some(order) = sorted {
        users = users.order_by(order);
    }
    // The key settles the order of equal rows, so a row is on one page and one page only.
    let page = users.order_by(U::META.key.asc()).for_page(query.page, query.per_page);
    let rows = people(page)
        .await?
        .into_iter()
        .map(|person| {
            let mut shown: Vec<String> = person.roles.iter().map(|role| role_label(role).to_owned()).collect();
            // What a user holds apart from their role is said here, where it would
            // otherwise show nowhere.
            match person.direct.len() {
                0 => {}
                1 => shown.push("+1 capability given directly".to_owned()),
                more => shown.push(format!("+{more} capabilities given directly")),
            }
            let row = Row::new(U::META.key.get(&person.user))
                .cell("name", person.user.admin_name())
                .cell("email", person.user.admin_email())
                .cell("role", shown.join(", "));
            if person.id() == whoever {
                row.without(SEND_RESET).without(DELETE)
            } else {
                row
            }
        })
        .collect();

    Ok(Listing { rows, total })
}

impl<U: AdminUser> Resource for Users<U> {
    fn slug(&self) -> &str {
        "users"
    }

    fn label(&self) -> &str {
        "Users"
    }

    fn noun(&self) -> (&str, &str) {
        ("user", "users")
    }

    /// Each of these is needed, and for anything but the list, so is being a manager:
    /// [`Access::manages`].
    fn capability(&self, action: Action<'_>) -> &str {
        match action {
            Action::List => LIST_USERS,
            Action::Create => CREATE_USERS,
            // Whoever may set somebody's password may have them set it themselves.
            Action::Edit | Action::Bulk(SEND_RESET) => EDIT_USERS,
            Action::Bulk(_) => DELETE_USERS,
        }
    }

    fn columns(&self) -> Vec<Column> {
        COLUMNS
            .into_iter()
            .map(|(column, key, label)| {
                let shown = Column::new(key, label);
                if U::admin_order(column, false).is_some() {
                    shown.sortable()
                } else {
                    shown
                }
            })
            .chain([Column::new("role", "Role")])
            .collect()
    }

    fn searchable(&self) -> bool {
        U::admin_search("").is_some()
    }

    fn bulk_actions(&self) -> Vec<BulkAction> {
        // Without the page that asks, which says whose they are, this one deletes and leaves what was theirs.
        let delete = BulkAction::new(DELETE, "Delete")
            .on_row()
            .confirm("Delete the selected users? This can't be undone.");
        let send = BulkAction::new(SEND_RESET, "Send password reset").on_row().plain();

        [delete].into_iter().chain(mails_links().then_some(send)).collect()
    }

    /// One's own password is set on one's Profile.
    async fn withholds(&self, request: &Request, id: &str) -> laravel::Result<Vec<String>> {
        let own = Access::of(request).is_some_and(|access| access.user_id() == id);

        Ok(if own {
            vec![SEND_RESET.to_owned(), DELETE.to_owned()]
        } else {
            Vec::new()
        })
    }

    fn page_of(&self, action: &str) -> Option<&str> {
        (action == DELETE).then_some(DELETION)
    }

    fn creatable(&self) -> bool {
        true
    }

    fn editable(&self) -> bool {
        true
    }

    /// Who may do what is decided here, so an open session alone isn't enough.
    fn confirms_password(&self) -> bool {
        true
    }

    /// Only a manager uses this screen's forms and actions, and is asked for a password for them.
    fn managers_only(&self) -> bool {
        true
    }

    /// One view for each role.
    async fn views(&self, request: &Request) -> laravel::Result<Vec<View>> {
        let Some(access) = Access::of(request) else {
            return Ok(Vec::new());
        };

        Ok(access
            .roles()
            .await?
            .iter()
            .map(|known| View::new(known.name(), known.label()))
            .collect())
    }

    /// Name, email, password and role. Nobody chooses their own role. Only a manager sees the
    /// form.
    async fn fields(&self, request: &Request, id: Option<&str>) -> laravel::Result<Vec<Field>> {
        let Some(access) = Access::of(request) else {
            laravel::abort!(403);
        };
        if !access.manages().await? {
            laravel::abort!(403);
        }
        let mut fields = identity_fields(id.is_none());
        let own = id == Some(access.user_id());
        if !own {
            let roles = access.roles().await?;
            let initial = roles
                .iter()
                .find(|known| known.name() == SUBSCRIBER)
                .map_or(NO_ROLE.to_owned(), |known| known.name().to_owned());
            let options = [(NO_ROLE.to_owned(), "— No role —".to_owned())].into_iter().chain(
                roles
                    .iter()
                    .filter(|known| known.name() != NO_ROLE)
                    .map(|known| (known.name().to_owned(), known.label().to_owned())),
            );
            let role = Field::select("role", "Role", options).required().initial(initial);
            // A user an application gave several roles: the box shows the first, so the form
            // says the others, and what a save does with them. The user was read for this
            // form a moment ago (`find`), which noted them; nothing is asked again.
            let beside = id.map(|_| access.roles_beside()).unwrap_or_default();
            fields.push(if beside.is_empty() {
                role
            } else {
                let beside: Vec<&str> = beside.iter().map(|role| role_label(role)).collect();
                role.help(format!(
                    "This user also holds: {}. Left as it is, a save changes none of their roles. Another role \
                     chosen here is the one role the user is left with.",
                    beside.join(", ")
                ))
            });
        }
        // As in WordPress, only where there are any.
        if access.has_direct() {
            fields.push(
                Field::text(DIRECT, "Capabilities given directly")
                    .disabled()
                    .help(if own {
                        "You have them beside those of your role."
                    } else {
                        "This user has them beside those of their role. Another role leaves them in place."
                    }),
            );
            if !own {
                fields.push(Field::checkbox(REMOVE_DIRECT, "Remove the capabilities given directly"));
            }
        }

        Ok(fields)
    }

    async fn list(&self, request: &Request, query: &ListQuery) -> laravel::Result<Listing> {
        // No index answers a search for a part of a name, nor an order by one.
        let Some(access) = Access::of(request) else {
            laravel::abort!(403);
        };

        look_in_turn(request, listed::<U>(access.user_id().to_owned(), query.clone())).await
    }

    /// Deletes the ticked users, for a manager: never themselves, and never the last
    /// administrator who can manage.
    async fn bulk(&self, request: &Request, action: &str, ids: &[String]) -> laravel::Result<Notice> {
        let Some(access) = Access::of(request) else {
            laravel::abort!(403);
        };
        let keys: Vec<U::Key> = ids.iter().filter_map(|id| key::<U>(id)).collect();
        match action {
            DELETE => {}
            SEND_RESET if mails_links() => return send_links::<U>(access, keys).await,
            _ => laravel::abort!(403),
        }
        // Each is a change of its own, and what the application does once somebody is deleted is done for each: of
        // several in one change, the framework stops at the first for whom that fails.
        let deleted = delete_each::<U>(&access, keys, None).await?;

        Ok(deleted.told(ids.len(), None))
    }

    async fn find(&self, request: &Request, id: &str) -> laravel::Result<Option<Values>> {
        let Some(access) = Access::of(request) else {
            return Ok(None);
        };
        if !access.manages().await? {
            laravel::abort!(403);
        }
        let person: Option<Person<U>> = find(id).await?;
        if person.as_ref().is_some_and(|person| !person.direct.is_empty()) {
            access.note_direct();
        }
        if let Some(person) = &person
            && person.roles.len() > 1
        {
            access.note_roles_beside(person.roles[1..].to_vec());
        }
        if let Some(person) = &person {
            access.note_address_and_role(person.user.admin_email(), person.roles.first().cloned());
        }
        // For the sections beside the form. One's own are on one's Profile.
        if let Some(person) = &person
            && id != access.user_id()
            && !laravel::resolve::<Admin>().await?.sections().is_empty()
        {
            access.note_about(crate::sign_in::Person::of(&person.user).await?);
        }

        Ok(person.map(|person| person.shown()))
    }

    async fn create(&self, request: &Request, values: &Values) -> laravel::Result<Result<String, Invalid>> {
        let Some(access) = Access::of(request) else {
            laravel::abort!(403);
        };
        // The field is required when adding, so a password was typed.
        let password = match password(values) {
            Ok(Some(password)) => password,
            Ok(None) => return Ok(Err(Invalid::field("password", "Password is required."))),
            Err(invalid) => return Ok(Err(invalid)),
        };
        let role = asked_role(values).flatten().map(str::to_owned);
        let email = match email(values) {
            Ok(email) => email,
            Err(invalid) => return Ok(Err(invalid)),
        };
        let new = NewUser {
            name: name(values),
            email,
            password,
        };
        let line = laravel::resolve::<Admin>().await?.rooms().hashing.clone();
        let sender = access.clone();
        let created = to_the_end(Room::Managers(access.clone()), |allowed| async move {
            let role = role.as_deref();
            let change = || async {
                let (actor, now) = manager_now::<U>(&access).await?;
                // The roles there are now, not the ones the form was drawn with.
                if let Some(role) = role
                    && !now.roles().await?.iter().any(|known| known.name() == role)
                {
                    return Ok(Err(Invalid::field("role", "Choose one of the options for Role.")));
                }
                new_hash::is_there::<U>(Some(&new.password))?;
                let user = U::admin_create(new.clone()).await?;
                // A new user starts with the role chosen here and nothing else.
                forget_grants(&user).await?;
                registrar().await?.for_model(&user)?.sync_roles(role).await?;

                Ok(Ok((actor.auth_id().to_string(), user)))
            };
            let mut hash = NewHash::of(Some(&new.password), !allowed.had_to_wait()).in_line(line);
            let created = loop {
                if let Some(created) = hash.at_hand(one_after_another(&allowed, change)).await? {
                    break created;
                }
            };

            // Said once the user is kept, and by the task that added them.
            created.said(|created, kept| {
                if let Ok((actor, user)) = created {
                    tracing::info!(actor = %actor, user = %user.auth_id().to_string(), kept, "Admin: a user was added");
                }
            })
        })
        .await;

        Ok(match written(created)? {
            Ok(Ok((_, user))) => {
                let id = U::META.key.get(&user).to_string();
                if let Some(but) = no_way_in::<U>(&sender, &id, asked_role(values).flatten()).await {
                    say_saved(request, format!("User added. {but}"));
                }

                Ok(id)
            }
            Ok(Err(invalid)) | Err(invalid) => Err(invalid),
        })
    }

    async fn update(
        &self,
        request: &Request,
        id: &str,
        values: &Values,
    ) -> laravel::Result<Option<Result<(), Invalid>>> {
        let Some(access) = Access::of(request) else {
            laravel::abort!(403);
        };
        let password = match password(values) {
            Ok(password) => password,
            Err(invalid) => return Ok(Some(Err(invalid))),
        };
        let typed_email = values.get("email").cloned().unwrap_or_default();
        // What this person's form of this user shows, for the look behind the lock.
        let fields = Resource::fields(self, request, Some(id)).await?;
        let typed = values;
        let (values, id, drawn) = (values.clone(), id.to_owned(), seen(request).map(str::to_owned));
        let hold = if access.leaves_address(&typed_email) {
            Hold::AsItIs
        } else {
            Hold::Whole
        };
        // Only a new address or another role is something that a form of this person may still be refused for.
        let leaves_them = hold == Hold::AsItIs && access.leaves_role(asked_role(&values));
        let sender = access.clone();
        let line = laravel::resolve::<Admin>().await?.rooms().hashing.clone();
        // Who is asking, who the user is and what roles there are: all read behind the lock,
        // so nothing they were a moment ago decides what is written.
        let saved = to_the_end(Room::Managers(access.clone()), |allowed| async move {
            let (values, id) = (&values, id.as_str());
            let change = || async {
                let (actor, now) = manager_of::<U>(&access, key::<U>(id).map(|key| (key, hold))).await?;
                let me = actor.auth_id().to_string();
                let Some(person) = find_and_hold::<U>(id, hold).await? else {
                    return Ok(Saved::Gone);
                };
                // The form was drawn from this user as they were then. Saved as drawn, it would put
                // back a role that someone has since taken away.
                if drawn
                    .as_deref()
                    .is_some_and(|seen| seen != fingerprint(&shown(&fields, &person.shown())))
                {
                    return Ok(Saved::Refused(Invalid::stale()));
                }
                // The role changes only when the form had the field and asks for something else.
                // Nobody's own form has that field, or the tick box below: `fields` leaves both out
                // for one's own account, and a value for a field the form doesn't have never
                // arrives here. So nobody changes their own role or takes away their own grants.
                //
                // The form shows the first of the roles a user holds. Left as it was shown, it
                // asks for nothing, and a user an application gave several roles keeps them all;
                // another role chosen is the one role the user is left with.
                let current = person.roles.first().map(String::as_str);
                let role = asked_role(values).filter(|asked| *asked != current);
                if let Some(Some(asked)) = role
                    && !now.roles().await?.iter().any(|known| known.name() == asked)
                {
                    return Ok(Saved::Refused(Invalid::field(
                        "role",
                        "Choose one of the options for Role.",
                    )));
                }
                let strips = ticked(values, REMOVE_DIRECT) && !person.direct.is_empty();
                // Whoever is saving stays, and is a manager. What could go is the last holder of
                // the Administrator role.
                let demoted = person.is_administrator() && role.is_some_and(|asked| asked != Some(ADMINISTRATOR));
                if demoted && !a_manager_remains::<U>(&now, &[person.id()]).await? {
                    return Ok(Saved::Refused(Invalid::field("role", NOBODY_LEFT)));
                }
                // An address that is left as it is stored stays as it is stored, whatever its
                // spelling. A new one is held to what the Users screen stores.
                let stored_email = person.user.admin_email();
                let email = if typed_email == stored_email {
                    stored_email.clone()
                } else {
                    match email(values) {
                        Ok(email) => email,
                        Err(invalid) => return Ok(Saved::Refused(invalid)),
                    }
                };
                let changes = UserChanges {
                    name: name(values),
                    email,
                    password: password.clone(),
                };
                let change = Change {
                    actor: me,
                    user: person.id(),
                    password: changes.password.is_some(),
                    email: changes.email != stored_email,
                    role: role.is_some(),
                    direct_grants_removed: strips,
                };
                new_hash::is_there::<U>(changes.password.as_ref())?;
                let registrar = registrar().await?;
                let grants = registrar.for_model(&person.user)?;
                if let Some(asked) = role {
                    grants.sync_roles(asked).await?;
                }
                if strips {
                    grants.sync_permissions(None::<&str>).await?;
                }
                let told = (change.email && change.actor != change.user).then(|| EmailChangedByManager {
                    user: person.user.clone(),
                    email: changes.email.clone(),
                    by: change.actor.clone(),
                });
                let sets_password = changes.password.is_some();
                person.user.admin_update(changes).await?;
                // Whatever set the last one, this one is a manager's.
                if sets_password {
                    crate::by_mail::forget(id).await?;
                }
                if let Some(told) = told {
                    laravel::event::dispatch(told).await?;
                }

                Ok(Saved::Done(change))
            };
            let mut hash = NewHash::of(password.as_ref(), leaves_them && !allowed.had_to_wait()).in_line(line);
            let saved = loop {
                if let Some(saved) = hash.at_hand(one_after_another(&allowed, change)).await? {
                    break saved;
                }
            };
            // Said once the change is kept, and by the task that made it: a save that fails or
            // is taken back leaves no record, and one that is kept can't be left without.
            saved.said(|saved, kept| {
                if let Saved::Done(change) = saved {
                    tracing::info!(
                        actor = %change.actor,
                        user = %change.user,
                        password_changed = change.password,
                        email_changed = change.email,
                        role_changed = change.role,
                        direct_grants_removed = change.direct_grants_removed,
                        kept,
                        "Admin: a user was changed"
                    );
                }
            })
        })
        .await;
        let saved = match saved {
            Err(error) if hold == Hold::Whole && sender.waited_in_vain(&error) => {
                Ok(Saved::Refused(Invalid::form(ADDRESS_WAITS)))
            }
            saved => saved,
        };

        Ok(match written(saved)? {
            Ok(Saved::Done(change)) => {
                if change.role
                    && let Some(but) = no_way_in::<U>(&sender, &change.user, asked_role(typed).flatten()).await
                {
                    say_saved(request, format!("User updated. {but}"));
                }

                Some(Ok(()))
            }
            Ok(Saved::Gone) => None,
            Ok(Saved::Refused(invalid)) | Err(invalid) => Some(Err(invalid)),
        })
    }
}

/// What came of deleting one of the ticked users.
enum One {
    Gone { actor: String, user: String, given: usize },
    NotThere,
    Own,
    LastManager,
}

/// How long what people have is given away before they are deleted, in one press: what is left of its time is the deletion's.
const GIVES_FOR: Duration = Duration::from_secs(10);

/// Deletes the users `keys`, for a manager, each in a change of its own: of several in one change, the framework stops at the first
/// for whom what the application does afterwards fails. With `gives`, what is theirs is given away first.
pub(crate) async fn delete_each<U: AdminUser>(
    access: &Access,
    keys: Vec<U::Key>,
    gives: Option<Gives>,
) -> laravel::Result<Deleted> {
    let (access, until) = (access.clone(), Instant::now() + GIVES_FOR);

    to_the_end(Room::Managers(access.clone()), |allowed| async move {
        let (mut deleted, mut with_them) = (Deleted::default(), keys.clone());
        for key in keys {
            let one = delete_one::<U>(
                (&allowed, &access),
                (&key, &with_them),
                (gives.as_ref(), until),
                &mut deleted.given,
            )
            .await;
            with_them.clear();
            // Said once the deletion is kept, and by the task that made it: one that is taken
            // back leaves no record, and one that is kept can't be left without.
            let said = one.and_then(|one| {
                one.said(|one, kept| {
                    if let One::Gone { actor, user, given } = one {
                        let to = gives.as_ref().filter(|_| *given > 0).map(|gives| gives.to.id());
                        let given = to.map(|_| *given);
                        tracing::info!(actor = %actor, user = %user, given, to, kept, "Admin: a user was deleted");
                    }
                })
            });
            match said {
                Ok(One::Gone { given, .. }) => {
                    deleted.gone += 1;
                    deleted.given += given;
                }
                Ok(One::NotThere) => {}
                Ok(One::Own) => deleted.own = true,
                Ok(One::LastManager) => {
                    deleted.last_manager = true;
                    if deleted.gone == 0 {
                        break;
                    }
                }
                Err(error) if error.is::<NotGiven>() => {
                    deleted.not_given = Some(error.to_string());
                    break;
                }
                Err(error) if access.waited_in_vain(&error) || error.is::<Held>() => {
                    deleted.waited = true;
                    break;
                }
                // Whoever may not any more is told no more.
                Err(error) if deleted.gone == 0 && (deleted.given == 0 || error.status().as_u16() == 403) => {
                    return Err(error);
                }
                Err(error) => {
                    laravel::report(error);
                    deleted.stopped = true;
                    break;
                }
            }
            // What the application does for this one goes on, and may hold a connection. It is not
            // joined by the next one's.
            if allowed.has_gone_on() {
                deleted.stopped = true;
                break;
            }
        }

        Ok(deleted)
    })
    .await
}

/// Deletes one user. What is theirs is given away in the change that deletes them. Is it more than others are to wait for, or
/// takes it longer, most of it is given before that, `until` then, and `given` counts it.
async fn delete_one<U: AdminUser>(
    (allowed, access): (&Allowed, &Access),
    (key, with_them): (&U::Key, &[U::Key]),
    (gives, until): (Option<&Gives>, Instant),
    given: &mut usize,
) -> laravel::Result<Made<One>> {
    let mut began = Instant::now();
    // How much was given when all that is theirs was last gone through, outside the deletion.
    let mut gone_through = None;
    loop {
        let deleted = one_after_another(allowed, async || {
            delete::<U>(access, key.clone(), with_them, gives).await
        })
        .await;
        let (Err(error), Some(gives)) = (&deleted, gives) else {
            return deleted;
        };
        match error.downcast_ref::<NotGiven>() {
            Some(NotGiven::More(package)) if gone_through == Some(0) => {
                return Err(gives_nothing(package, &key.to_string()));
            }
            Some(NotGiven::Late) if gone_through.is_some() => return Err(given_up(FOR_A_PACKAGE)),
            Some(NotGiven::More(_) | NotGiven::Late) => {
                gone_through = Some(give_first::<U>((allowed, access), &key.to_string(), (gives, until), given).await?);
                // Whatever has an account then hasn't been waited for yet.
                began = Instant::now();
            }
            _ if error.is::<Held>() && began.elapsed() < WAITS => an_uneven_pause().await,
            _ if Unmade::of(error) == Some(Unmade::InTheWay) && began.elapsed() < WAITS => {}
            _ => return deleted,
        }
    }
}

/// Gives what is `user`'s away in pieces, and says how much that was. `given` counts it, also when this fails.
async fn give_first<U: AdminUser>(
    asked: (&Allowed, &Access),
    user: &str,
    (gives, until): (&Gives, Instant),
    given: &mut usize,
) -> laravel::Result<usize> {
    let (began, mut in_pieces) = (Instant::now(), 0);
    let through = gives.in_pieces::<U>(asked, user, until, &mut in_pieces).await;
    if in_pieces > 0 {
        tracing::info!(
            actor = asked.1.user_id(),
            user,
            given = in_pieces,
            to = gives.to.id(),
            "Admin: what a user has was given to somebody else, before they are deleted"
        );
        *given += in_pieces;
    }
    match through {
        // Another press would begin where this one did, and come as far.
        Err(error) if in_pieces == 0 && began.elapsed() >= GIVES_FOR / 2 => match error.downcast_ref::<NotGiven>() {
            Some(NotGiven::OutOfTime(package)) => Err(gives_nothing(package, user)),
            _ => Err(error),
        },
        through => through.map(|()| in_pieces),
    }
}

/// Deletes one user, for a manager, inside a change. Everything that decides is read here, behind the lock, and
/// nowhere before it. `with_them` are the ones who are to go with this one: together they may be all who could
/// manage, and then nobody is deleted.
async fn delete<U: AdminUser>(
    access: &Access,
    key: U::Key,
    with_them: &[U::Key],
    gives: Option<&Gives>,
) -> laravel::Result<One> {
    let (actor, now) = manager_of::<U>(access, Some((key.clone(), Hold::Whole))).await?;
    let me = actor.auth_id().to_string();
    if !with_them.is_empty() {
        let ticked = U::admin_users().filter(U::META.key.is_in(with_them.to_vec()));
        let ticked: Vec<Person<U>> = people(ticked).await?;
        let going: Vec<&Person<U>> = ticked.iter().filter(|person| person.id() != me).collect();
        let leaving: Vec<String> = going.iter().map(|person| person.id()).collect();
        if going.iter().any(|person| person.is_administrator()) && !a_manager_remains::<U>(&now, &leaving).await? {
            return Ok(One::LastManager);
        }
    }
    let theirs = Hold::Whole.on(U::admin_users().filter(U::META.key.eq(key)));
    let Some(person) = people(theirs).await?.into_iter().next() else {
        return Ok(One::NotThere);
    };
    let user = person.id();
    if user == me {
        return Ok(One::Own);
    }
    // Whoever is deleting stays, and is a manager. What could go is the last holder of
    // the Administrator role.
    if person.is_administrator() && !a_manager_remains::<U>(&now, std::slice::from_ref(&user)).await? {
        return Ok(One::LastManager);
    }
    let given = match gives {
        Some(gives) => gives.with_the_deletion(&user).await?,
        None => 0,
    };
    person.user.admin_delete().await?;

    Ok(One::Gone { actor: me, user, given })
}

/// What came of deleting the ticked users.
#[derive(Default)]
pub(crate) struct Deleted {
    pub(crate) gone: usize,
    /// How many things of theirs were given to somebody else.
    pub(crate) given: usize,
    /// Why what somebody has wasn't given away, and they weren't deleted.
    pub(crate) not_given: Option<String>,
    own: bool,
    last_manager: bool,
    /// It ended before all of them were asked for.
    stopped: bool,
    /// The same, since something else had the account of the next one for all the time there was.
    waited: bool,
}

impl Deleted {
    /// Whether the same can be asked for again, to go on where this one ended.
    pub(crate) const fn goes_on(&self) -> bool {
        self.waited || self.not_given.is_some() || (self.stopped && self.gone == 0)
    }

    /// What is said of it, for `of` users whose things went to `to`.
    pub(crate) fn told(&self, of: usize, to: Option<&str>) -> Notice {
        let given = to.filter(|_| self.given > 0).map_or_else(String::new, |to| {
            let items = if self.given == 1 { "item was" } else { "items were" };

            format!(" {} {items} given to {to}.", self.given)
        });

        self.told_of_them(of).and(&given)
    }

    fn told_of_them(&self, of: usize) -> Notice {
        let noun = |count: usize| if count == 1 { "user" } else { "users" };
        if let Some(why) = &self.not_given {
            let first = match self.gone {
                0 => "No users were deleted.".to_owned(),
                gone => format!("{gone} of {of} {} deleted.", noun(of)),
            };

            return Notice::error(format!("{first} {why}"));
        }
        if self.waited {
            let first = match self.gone {
                0 => "No users were deleted.".to_owned(),
                gone => format!("{gone} of {of} {} deleted.", noun(of)),
            };

            return Notice::error(format!("{first} {DELETION_WAITS}"));
        }
        if self.stopped {
            return Notice::error(format!(
                "{} of {of} {} deleted. It stopped there, and the log says why. Look at who is left before you delete them.",
                self.gone,
                noun(of)
            ));
        }
        if self.gone == 0 {
            return Notice::error(if self.last_manager {
                "That would leave no administrator who can manage users and roles, so nothing was deleted."
            } else if self.own {
                "You can't delete your own account."
            } else {
                "No users were deleted."
            });
        }
        let mut told = format!("{} {} deleted.", self.gone, noun(self.gone));
        if self.last_manager {
            told.push_str(" The last administrator who can manage users and roles was kept.");
        }
        if self.own {
            told.push_str(" Your own account was kept.");
        }

        Notice::success(told)
    }
}
