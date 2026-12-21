//! The Users screen: the application's users, listed, added, edited and deleted.

use std::collections::{BTreeMap, BTreeSet};
use std::marker::PhantomData;

use laravel::db::{self, Builder};
use laravel::hash::Password;
use laravel::prelude::Request;
use serde_json::Value;
use spatie_permission::{GrantModel, Role, Scope};

use crate::access::{Access, registrar};
use crate::capability::{
    ADMINISTRATOR, CREATE_USERS, DELETE_USERS, EDIT_USERS, LIST_USERS, PROMOTE_USERS, SUBSCRIBER, role_label,
};
use crate::resource::{
    Action, BulkAction, Column, Field, Invalid, ListQuery, Listing, Notice, Resource, Row, Values, View,
};
use crate::roles;
use crate::user::{AdminUser, NewUser, UserChanges, UserColumn};

/// The fewest characters a password set on the Users screen may have.
const MIN_PASSWORD: usize = 8;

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
fn key<U: AdminUser>(id: &str) -> Option<U::Key> {
    serde_json::from_str(id)
        .ok()
        .or_else(|| serde_json::from_value(Value::String(id.to_owned())).ok())
}

/// A user with the roles they have and everything those roles, and their own grants, let them do.
struct Person<U> {
    user: U,
    roles: Vec<String>,
    capabilities: BTreeSet<String>,
}

impl<U: AdminUser> Person<U> {
    fn id(&self) -> String {
        self.user.auth_id().to_string()
    }

    fn is_administrator(&self) -> bool {
        self.roles.iter().any(|role| role == ADMINISTRATOR)
    }

    /// Whether the person asking holds everything this user does. Only then may they edit or
    /// delete this user, or change their role: `edit_users` in the hands of an editor must not
    /// reach an administrator's password.
    async fn within(&self, access: &Access) -> laravel::Result<bool> {
        access.can_all(self.capabilities.iter().map(String::as_str)).await
    }
}

/// The users `users` selects, each with their roles and capabilities, in a fixed number of
/// queries however many users there are.
async fn people<U: AdminUser>(access: &Access, users: Builder<U>) -> laravel::Result<Vec<Person<U>>> {
    let registrar = registrar().await?;
    let guard = registrar.config().default_guard.clone();
    let scope = Scope {
        guard: &guard,
        team: None,
    };
    let roles = access.roles().await?;
    let by_role: BTreeMap<i64, &BTreeSet<String>> =
        roles.iter().map(|known| (known.role.id, &known.capabilities)).collect();

    Ok(registrar
        .models_with_relations(&scope, users)
        .await?
        .into_iter()
        .map(|loaded| {
            let mut capabilities: BTreeSet<String> = loaded
                .permissions
                .iter()
                .map(|permission| permission.grant_name().to_owned())
                .collect();
            for role in &loaded.roles {
                capabilities.extend(by_role.get(&role.id).into_iter().flat_map(|held| held.iter().cloned()));
            }
            Person {
                user: loaded.model,
                roles: loaded.roles.into_iter().map(|role| role.name).collect(),
                capabilities,
            }
        })
        .collect())
}

/// The user `id` names, among the users the application lets the admin show.
async fn find<U: AdminUser>(access: &Access, id: &str) -> laravel::Result<Option<Person<U>>> {
    let Some(key) = key::<U>(id) else {
        return Ok(None);
    };

    Ok(people(access, U::admin_users().filter(U::META.key.eq(key)))
        .await?
        .pop())
}

/// The same user, when the person asking may act on them.
async fn reachable<U: AdminUser>(access: &Access, id: &str) -> laravel::Result<Option<Person<U>>> {
    match find::<U>(access, id).await? {
        Some(person) if person.within(access).await? => Ok(Some(person)),
        _ => Ok(None),
    }
}

/// The roles the person asking may give: those that hold nothing they don't.
async fn offered(access: &Access) -> laravel::Result<Vec<roles::Known>> {
    let mut offered = Vec::new();
    for known in access.roles().await?.iter() {
        if known.name() != NO_ROLE && known.within(access).await? {
            offered.push(known.clone());
        }
    }

    Ok(offered)
}

/// Whether the admin would still have an administrator after `leaving` of them go. The
/// Administrator role's row is locked first, so two people who remove each other at the same
/// moment are answered one after the other.
async fn administrators_remain<U: AdminUser>(leaving: u64) -> laravel::Result<bool> {
    let registrar = registrar().await?;
    let guard = registrar.config().default_guard.clone();
    let role = Role::query()
        .filter(Role::name.eq(ADMINISTRATOR) & Role::guard_name.eq(guard.clone()))
        .lock_for_update()
        .first()
        .await?;
    if role.is_none() {
        return Ok(true);
    }
    let scope = Scope {
        guard: &guard,
        team: None,
    };
    let administrators = registrar
        .query_role(&scope, &[ADMINISTRATOR.into()], false, U::admin_users())
        .await?
        .count()
        .await?;

    Ok(administrators > leaving)
}

/// The role the form asks for: `None` when the form has no role field, `Some(None)` for no role.
fn asked_role(values: &Values) -> Option<Option<&str>> {
    values
        .get("role")
        .map(|role| Some(role.as_str()).filter(|role| *role != NO_ROLE))
}

/// A new password, when one was typed and it is long enough.
fn password(values: &Values) -> Result<Option<Password>, Invalid> {
    let typed = values.get("password").map(String::as_str).unwrap_or_default();
    if typed.is_empty() {
        return Ok(None);
    }
    if typed.chars().count() < MIN_PASSWORD {
        return Err(Invalid::field(
            "password",
            format!("Password must be at least {MIN_PASSWORD} characters."),
        ));
    }

    Ok(Some(Password::from(typed)))
}

/// Sign-in compares addresses in lowercase, so that is how they are stored.
fn email(values: &Values) -> String {
    values
        .get("email")
        .map(|email| email.to_lowercase())
        .unwrap_or_default()
}

fn name(values: &Values) -> String {
    values.get("name").cloned().unwrap_or_default()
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

    /// Name, email and password, and the role where the person asking may choose it: for a new
    /// user, and for another user when they may change roles. Nobody chooses their own.
    async fn fields(&self, request: &Request, id: Option<&str>) -> laravel::Result<Vec<Field>> {
        let mut fields = vec![
            Field::text("name", "Name").required(),
            Field::email("email", "Email").required(),
            Field::password("password", "Password").help(format!(
                "At least {MIN_PASSWORD} characters. When editing, leave it empty to keep the current password."
            )),
        ];
        let Some(access) = Access::of(request) else {
            return Ok(fields);
        };
        let chooses = match id {
            None => true,
            Some(id) => id != access.user_id() && access.can(PROMOTE_USERS).await?,
        };
        if chooses {
            let offered = offered(&access).await?;
            let initial = offered
                .iter()
                .find(|known| known.name() == SUBSCRIBER)
                .map_or(NO_ROLE.to_owned(), |known| known.name().to_owned());
            let options = [(NO_ROLE.to_owned(), "— No role —".to_owned())].into_iter().chain(
                offered
                    .iter()
                    .map(|known| (known.name().to_owned(), known.label().to_owned())),
            );
            fields.push(Field::select("role", "Role", options).required().initial(initial));
        }

        Ok(fields)
    }

    async fn list(&self, request: &Request, query: &ListQuery) -> laravel::Result<Listing> {
        let Some(access) = Access::of(request) else {
            laravel::abort!(403);
        };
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
        let rows = people(&access, page)
            .await?
            .into_iter()
            .map(|person| {
                let roles: Vec<&str> = person.roles.iter().map(|role| role_label(role)).collect();
                Row::new(U::META.key.get(&person.user))
                    .cell("name", person.user.admin_name())
                    .cell("email", person.user.admin_email())
                    .cell("role", roles.join(", "))
            })
            .collect();

        Ok(Listing { rows, total })
    }

    /// Deletes the ticked users that the person asking may delete: never themselves, never a
    /// user who can do more than they can, and never the last administrator.
    async fn bulk(&self, request: &Request, _: &str, ids: &[String]) -> laravel::Result<Notice> {
        let Some(access) = Access::of(request) else {
            return Ok(Notice::error("Sign in again to delete users."));
        };
        let keys: Vec<U::Key> = ids.iter().filter_map(|id| key::<U>(id)).collect();
        let mut own = false;
        let (mut going, mut beyond) = (Vec::new(), 0_usize);
        for person in people(&access, U::admin_users().filter(U::META.key.is_in(keys))).await? {
            if person.id() == access.user_id() {
                own = true;
            } else if person.within(&access).await? {
                going.push(person);
            } else {
                beyond += 1;
            }
        }
        let mut kept = Vec::new();
        if own {
            kept.push("Your own account was kept.".to_owned());
        }
        if beyond > 0 {
            let who = if beyond == 1 {
                "1 user"
            } else {
                &format!("{beyond} users")
            };
            kept.push(format!(
                "{who} can do more than you can, and so can't be deleted by you."
            ));
        }
        if going.is_empty() {
            let refusal = match (own, beyond) {
                (true, 0) => "You can't delete your own account.".to_owned(),
                (false, 0) => "No users were deleted.".to_owned(),
                _ => kept.join(" "),
            };
            return Ok(Notice::error(refusal));
        }

        let administrators = going.iter().filter(|person| person.is_administrator()).count() as u64;
        let deleted = going.len();
        let done = db::transaction(async |_| {
            if administrators > 0 && !administrators_remain::<U>(administrators).await? {
                return Ok(false);
            }
            for person in going {
                person.user.admin_delete().await?;
            }

            Ok(true)
        })
        .await?;
        if !done {
            return Ok(Notice::error(
                "That would leave no administrator, so nothing was deleted.",
            ));
        }
        let noun = if deleted == 1 { "user" } else { "users" };
        let kept = if kept.is_empty() {
            String::new()
        } else {
            format!(" {}", kept.join(" "))
        };

        Ok(Notice::success(format!("{deleted} {noun} deleted.{kept}")))
    }

    async fn find(&self, request: &Request, id: &str) -> laravel::Result<Option<Values>> {
        let Some(access) = Access::of(request) else {
            return Ok(None);
        };
        let person: Option<Person<U>> = reachable(&access, id).await?;

        Ok(person.map(|person| {
            Values::from([
                ("name".to_owned(), person.user.admin_name()),
                ("email".to_owned(), person.user.admin_email()),
                (
                    "role".to_owned(),
                    person.roles.first().cloned().unwrap_or_else(|| NO_ROLE.to_owned()),
                ),
            ])
        }))
    }

    async fn create(&self, request: &Request, values: &Values) -> laravel::Result<Result<String, Invalid>> {
        let Some(access) = Access::of(request) else {
            return Ok(Err(Invalid::form("Sign in again to add a user.")));
        };
        // The field is required when adding, so a password was typed.
        let password = match password(values) {
            Ok(Some(password)) => password,
            Ok(None) => return Ok(Err(Invalid::field("password", "Password is required."))),
            Err(invalid) => return Ok(Err(invalid)),
        };
        // The form's options were this person's to give when the page was drawn. Asked again
        // here, they are this request's.
        let role = asked_role(values).flatten();
        if let Some(role) = role
            && !offered(&access).await?.iter().any(|known| known.name() == role)
        {
            return Ok(Err(Invalid::field("role", "Choose one of the options for Role.")));
        }
        let new = NewUser {
            name: name(values),
            email: email(values),
            password,
        };
        let created = db::transaction(async |_| {
            let user = U::admin_create(new).await?;
            if let Some(role) = role {
                registrar().await?.for_model(&user)?.sync_roles([role]).await?;
            }

            Ok(user)
        })
        .await;

        Ok(written(created)?.map(|user| U::META.key.get(&user).to_string()))
    }

    async fn update(
        &self,
        request: &Request,
        id: &str,
        values: &Values,
    ) -> laravel::Result<Option<Result<(), Invalid>>> {
        let Some(access) = Access::of(request) else {
            return Ok(None);
        };
        let Some(person) = reachable::<U>(&access, id).await? else {
            return Ok(None);
        };
        let password = match password(values) {
            Ok(password) => password,
            Err(invalid) => return Ok(Some(Err(invalid))),
        };
        // The role changes only when the form had the field and asks for something else.
        let current = person.roles.first().map(String::as_str);
        let role = asked_role(values).filter(|asked| *asked != current || person.roles.len() > 1);
        if let Some(asked) = role {
            let allowed = person.id() != access.user_id() && access.can(PROMOTE_USERS).await?;
            if !allowed {
                return Ok(Some(Err(Invalid::field("role", "You can't change this user's role."))));
            }
            if let Some(asked) = asked
                && !offered(&access).await?.iter().any(|known| known.name() == asked)
            {
                return Ok(Some(Err(Invalid::field("role", "Choose one of the options for Role."))));
            }
        }
        let changes = UserChanges {
            name: name(values),
            email: email(values),
            password,
        };
        let demoted = person.is_administrator() && role.is_some_and(|asked| asked != Some(ADMINISTRATOR));
        let saved = db::transaction(async |_| {
            if demoted && !administrators_remain::<U>(1).await? {
                return Ok(false);
            }
            if let Some(asked) = role {
                registrar().await?.for_model(&person.user)?.sync_roles(asked).await?;
            }
            person.user.admin_update(changes).await?;

            Ok(true)
        })
        .await;

        Ok(Some(match written(saved)? {
            Ok(true) => Ok(()),
            Ok(false) => Err(Invalid::field(
                "role",
                "This is the only administrator. Make someone else an administrator first.",
            )),
            Err(invalid) => Err(invalid),
        }))
    }
}
