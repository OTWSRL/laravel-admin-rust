//! The Users screen: the application's users, listed, added, edited and deleted.

use std::collections::BTreeSet;
use std::marker::PhantomData;

use laravel::db::{self, Builder};
use laravel::hash::{MAX_PASSWORD_BYTES, Password};
use laravel::prelude::Request;
use laravel::rate_limit::{self, Limit};
use serde_json::Value;
use spatie_permission::{GrantModel, Scope};

use crate::access::{Access, lock_management, manager_now, registrar};
use crate::capability::{ADMINISTRATOR, CREATE_USERS, DELETE_USERS, EDIT_USERS, LIST_USERS, SUBSCRIBER, role_label};
use crate::resource::{
    Action, BulkAction, Column, Field, Invalid, ListQuery, Listing, Notice, Resource, Row, Values, View,
};
use crate::user::{AdminUser, NewUser, UserChanges, UserColumn};

/// The fewest characters a password set on the Users screen may have.
const MIN_PASSWORD: usize = 8;

/// How many administrators are asked whether they can still manage, when one is about to go.
const ASKED: u64 = 25;

/// The key of the field that shows what a user holds apart from their role.
const DIRECT: &str = "direct_grants";

/// The key of the tick box that takes those away.
const REMOVE_DIRECT: &str = "remove_direct_grants";

/// The key of the field for the person's own password.
const CURRENT_PASSWORD: &str = "current_password";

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

/// The key that the text `id` stands for, when it is one: a number for a numeric key, or the
/// text itself for a key such as a UUID.
pub(crate) fn key<U: AdminUser>(id: &str) -> Option<U::Key> {
    serde_json::from_str(id)
        .ok()
        .or_else(|| serde_json::from_value(Value::String(id.to_owned())).ok())
}

/// A user with the roles they have and the capabilities given to them directly.
struct Person<U> {
    user: U,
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
    let Some(key) = key::<U>(id) else {
        return Ok(None);
    };

    Ok(people(U::admin_users().filter(U::META.key.eq(key)))
        .await?
        .pop()
        .filter(|person| person.id() == id))
}

/// Whether someone other than `leaving` holds the Administrator role and can still manage
/// users and roles. Each is asked through Spatie, so an administrator that the application's
/// own rules turn away doesn't count as the one who remains.
async fn a_manager_remains<U: AdminUser>(now: &Access, leaving: &[String]) -> laravel::Result<bool> {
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
    let others = registrar
        .query_role(&scope, &[ADMINISTRATOR.into()], false, U::admin_users())
        .await?
        .filter(U::META.key.is_not_in(leaving))
        .order_by(U::META.key.asc())
        .limit(ASKED);
    let others: Vec<U> = Builder::<U>::get(&others).await?;
    for other in others {
        if Access::for_user(&other)
            .await?
            .holds_all(&administrator.capabilities)
            .await?
        {
            return Ok(true);
        }
    }

    Ok(false)
}

/// The role the form asks for: `None` when the form has no role field, `Some(None)` for no role.
fn asked_role(values: &Values) -> Option<Option<&str>> {
    values
        .get("role")
        .map(|role| Some(role.as_str()).filter(|role| *role != NO_ROLE))
}

/// A new password, when one was typed and it can be one.
fn password(values: &Values) -> Result<Option<Password>, Invalid> {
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

/// Sign-in looks an address up in lowercase when the typed spelling isn't stored, so that is
/// how the Users screen stores them.
fn email(values: &Values) -> String {
    values
        .get("email")
        .map(|email| email.to_lowercase())
        .unwrap_or_default()
}

fn name(values: &Values) -> String {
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

/// Whether the person asking typed their own password. Setting a password or an address, for
/// anyone, takes more than an open session: whoever sits down at an unlocked browser doesn't
/// have it. Five tries a minute for each person, counted before the password is looked at.
async fn confirmed<U: AdminUser>(actor: &U, values: &Values) -> laravel::Result<Result<(), Invalid>> {
    let typed = values.get(CURRENT_PASSWORD).map(String::as_str).unwrap_or_default();
    if typed.is_empty() {
        return Ok(Err(Invalid::field(
            CURRENT_PASSWORD,
            "Type your own password to add a user, or to change a password or an email address.",
        )));
    }
    let tries = format!("admin-confirm:{}", actor.auth_id().to_string());
    if rate_limit::attempt(&tries, Limit::per_minute(5)).await?.is_err() {
        return Ok(Err(Invalid::field(
            CURRENT_PASSWORD,
            "Too many tries. Wait a minute, then type your password again.",
        )));
    }
    let theirs = match actor.auth_password() {
        Some(hash) => laravel::hash::check(typed, hash.as_str()).await,
        None => false,
    };
    if !theirs {
        tracing::warn!(actor = %actor.auth_id().to_string(), "Admin: a wrong password was typed to confirm a change to a user");
        return Ok(Err(Invalid::field(CURRENT_PASSWORD, "That isn't your password.")));
    }
    // Only wrong tries are held against someone: a person who adds six users in a minute typed
    // their password right six times.
    rate_limit::clear(&tries).await?;

    Ok(Ok(()))
}

/// What a save found once it had the lock and had read everything again.
enum Saved {
    Done,
    Gone,
    Refused(Invalid),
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
            Action::Edit => EDIT_USERS,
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
        vec![BulkAction::new("delete", "Delete").confirm("Delete the selected users? This can't be undone.")]
    }

    fn creatable(&self) -> bool {
        true
    }

    fn editable(&self) -> bool {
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

    /// Name, email, password and role, and the person's own password to confirm what touches a
    /// password or an address. Nobody chooses their own role. Only a manager sees the form.
    async fn fields(&self, request: &Request, id: Option<&str>) -> laravel::Result<Vec<Field>> {
        let Some(access) = Access::of(request) else {
            laravel::abort!(403);
        };
        if !access.manages().await? {
            laravel::abort!(403);
        }
        let mut fields = vec![
            Field::text("name", "Name").required(),
            Field::email("email", "Email").required(),
            Field::password("password", "Password").help(format!(
                "At least {MIN_PASSWORD} characters. When editing, leave it empty to keep the current password."
            )),
        ];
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
            fields.push(Field::select("role", "Role", options).required().initial(initial));
        }
        if id.is_some() {
            fields.push(
                Field::text(DIRECT, "Capabilities given directly")
                    .disabled()
                    .help("Given to this user in Spatie, apart from their role. A role change leaves them in place."),
            );
            if !own {
                fields.push(Field::checkbox(REMOVE_DIRECT, "Remove the capabilities given directly"));
            }
        }
        fields.push(
            Field::password(CURRENT_PASSWORD, "Your password")
                .optional()
                .help("Needed to add a user, or to change a password or an email address."),
        );

        Ok(fields)
    }

    async fn list(&self, request: &Request, query: &ListQuery) -> laravel::Result<Listing> {
        if Access::of(request).is_none() {
            laravel::abort!(403);
        }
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
                Row::new(U::META.key.get(&person.user))
                    .cell("name", person.user.admin_name())
                    .cell("email", person.user.admin_email())
                    .cell("role", shown.join(", "))
            })
            .collect();

        Ok(Listing { rows, total })
    }

    /// Deletes the ticked users, for a manager: never themselves, and never the last
    /// administrator who can manage.
    async fn bulk(&self, request: &Request, action: &str, ids: &[String]) -> laravel::Result<Notice> {
        if action != "delete" {
            laravel::abort!(403);
        }
        let Some(access) = Access::of(request) else {
            laravel::abort!(403);
        };
        let keys: Vec<U::Key> = ids.iter().filter_map(|id| key::<U>(id)).collect();
        // Everything that decides is read here, behind the lock, and nowhere before it.
        let outcome = db::transaction(async |_| {
            lock_management().await?;
            let (actor, now) = manager_now::<U>(&access).await?;
            let me = actor.auth_id().to_string();
            let mut own = false;
            let mut going = Vec::new();
            for person in people(U::admin_users().filter(U::META.key.is_in(keys))).await? {
                if person.id() == me {
                    own = true;
                } else {
                    going.push(person);
                }
            }
            if going.is_empty() {
                return Ok(Err(if own {
                    "You can't delete your own account."
                } else {
                    "No users were deleted."
                }));
            }
            if going.iter().any(Person::is_administrator) {
                let leaving: Vec<String> = going.iter().map(Person::id).collect();
                if !a_manager_remains::<U>(&now, &leaving).await? {
                    return Ok(Err("That would leave no administrator, so nothing was deleted."));
                }
            }
            let deleted = going.len();
            for person in going {
                tracing::info!(actor = %me, user = %person.id(), "Admin: a user was deleted");
                person.user.admin_delete().await?;
            }

            Ok(Ok((deleted, own)))
        })
        .await?;
        let (deleted, own) = match outcome {
            Ok(done) => done,
            Err(refusal) => return Ok(Notice::error(refusal)),
        };
        let noun = if deleted == 1 { "user" } else { "users" };
        let kept = if own { " Your own account was kept." } else { "" };

        Ok(Notice::success(format!("{deleted} {noun} deleted.{kept}")))
    }

    async fn find(&self, request: &Request, id: &str) -> laravel::Result<Option<Values>> {
        let Some(access) = Access::of(request) else {
            return Ok(None);
        };
        if !access.manages().await? {
            laravel::abort!(403);
        }
        let person: Option<Person<U>> = find(id).await?;

        Ok(person.map(|person| {
            let direct = if person.direct.is_empty() {
                "None".to_owned()
            } else {
                person.direct_grants()
            };
            Values::from([
                ("name".to_owned(), person.user.admin_name()),
                ("email".to_owned(), person.user.admin_email()),
                (
                    "role".to_owned(),
                    person.roles.first().cloned().unwrap_or_else(|| NO_ROLE.to_owned()),
                ),
                (DIRECT.to_owned(), direct),
            ])
        }))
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
        let role = asked_role(values).flatten();
        let new = NewUser {
            name: name(values),
            email: email(values),
            password,
        };
        let created = db::transaction(async |_| {
            lock_management().await?;
            let (actor, now) = manager_now::<U>(&access).await?;
            // The roles there are now, not the ones the form was drawn with.
            if let Some(role) = role
                && !now.roles().await?.iter().any(|known| known.name() == role)
            {
                return Ok(Err(Invalid::field("role", "Choose one of the options for Role.")));
            }
            if let Err(invalid) = confirmed(&actor, values).await? {
                return Ok(Err(invalid));
            }
            let user = U::admin_create(new).await?;
            // A new user starts with the role chosen here and nothing else. Rows left behind
            // under this key, by a user deleted without Spatie's knowledge, are not inherited.
            let registrar = registrar().await?;
            let grants = registrar.for_model(&user)?;
            grants.sync_roles(role).await?;
            grants.sync_permissions(None::<&str>).await?;
            tracing::info!(actor = %actor.auth_id().to_string(), user = %user.auth_id().to_string(), "Admin: a user was added");

            Ok(Ok(user))
        })
        .await;

        Ok(match written(created)? {
            Ok(Ok(user)) => Ok(U::META.key.get(&user).to_string()),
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
        let changes = UserChanges {
            name: name(values),
            email: email(values),
            password,
        };
        // Who is asking, who the user is and what roles there are: all read behind the lock,
        // so nothing they were a moment ago decides what is written.
        let saved = db::transaction(async |_| {
            lock_management().await?;
            let (actor, now) = manager_now::<U>(&access).await?;
            let me = actor.auth_id().to_string();
            let Some(person) = find::<U>(id).await? else {
                return Ok(Saved::Gone);
            };
            let own = person.id() == me;
            // The role changes only when the form had the field and asks for something else.
            let current = person.roles.first().map(String::as_str);
            let role = asked_role(values).filter(|asked| *asked != current || person.roles.len() > 1);
            if let Some(asked) = role {
                if own {
                    return Ok(Saved::Refused(Invalid::field(
                        "role",
                        "You can't change your own role.",
                    )));
                }
                if let Some(asked) = asked
                    && !now.roles().await?.iter().any(|known| known.name() == asked)
                {
                    return Ok(Saved::Refused(Invalid::field(
                        "role",
                        "Choose one of the options for Role.",
                    )));
                }
                let demoted = person.is_administrator() && asked != Some(ADMINISTRATOR);
                if demoted && !a_manager_remains::<U>(&now, &[person.id()]).await? {
                    return Ok(Saved::Refused(Invalid::field(
                        "role",
                        "This is the only administrator. Make someone else an administrator first.",
                    )));
                }
            }
            let strips = ticked(values, REMOVE_DIRECT) && !person.direct.is_empty();
            if strips && own {
                return Ok(Saved::Refused(Invalid::field(
                    REMOVE_DIRECT,
                    "You can't take away your own capabilities.",
                )));
            }
            let credentials = changes.password.is_some() || changes.email != person.user.admin_email();
            if credentials && let Err(invalid) = confirmed(&actor, values).await? {
                return Ok(Saved::Refused(invalid));
            }
            let registrar = registrar().await?;
            let grants = registrar.for_model(&person.user)?;
            if let Some(asked) = role {
                grants.sync_roles(asked).await?;
            }
            if strips {
                grants.sync_permissions(None::<&str>).await?;
            }
            tracing::info!(
                actor = %me,
                user = %person.id(),
                password_changed = changes.password.is_some(),
                email_changed = changes.email != person.user.admin_email(),
                role_changed = role.is_some(),
                direct_grants_removed = strips,
                "Admin: a user was changed"
            );
            person.user.admin_update(changes).await?;

            Ok(Saved::Done)
        })
        .await;

        Ok(match written(saved)? {
            Ok(Saved::Done) => Some(Ok(())),
            Ok(Saved::Gone) => None,
            Ok(Saved::Refused(invalid)) | Err(invalid) => Some(Err(invalid)),
        })
    }
}
