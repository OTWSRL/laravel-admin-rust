//! Roles: Spatie's own rows, read and changed through Spatie, and the Roles screen.

use std::collections::BTreeSet;
use std::marker::PhantomData;

use laravel::db;
use laravel::model::update;
use laravel::prelude::Request;
use spatie_permission::{GrantModel, PermissionModel, Role, RoleModel};

use crate::access::{Access, Room, manager_now, registrar, to_the_end};
use crate::behind::one_after_another;
use crate::capability::{ADMINISTRATOR, BUILT_IN_ROLES, MANAGE_ROLES, is_built_in, role_label};
use crate::registry::Admin;
use crate::resource::{
    Action, BulkAction, Column, Field, Invalid, ListQuery, Listing, Notice, Resource, Row, Values, fingerprint, seen,
    shown as form_shows,
};
use crate::user::AdminUser;
use crate::users::{NOBODY_LEFT, a_manager_remains};

/// The longest name a role may be given, in characters.
const MAX_NAME: usize = 64;

/// What a capability's tick box is called in the role form.
fn tick(capability: &str) -> String {
    format!("can_{capability}")
}

/// A role and the names of the permissions it holds.
#[derive(Clone)]
pub(crate) struct Known {
    pub(crate) role: Role,
    pub(crate) capabilities: BTreeSet<String>,
}

impl Known {
    pub(crate) fn name(&self) -> &str {
        &self.role.name
    }

    pub(crate) fn label(&self) -> &str {
        role_label(&self.role.name)
    }
}

/// Every role of Spatie's default guard with what it holds, oldest first: two queries. A
/// request reads them once, through [`Access::roles`].
pub(crate) async fn load() -> laravel::Result<Vec<Known>> {
    let guard = registrar().await?.config().default_guard.clone();
    let roles = Role::query()
        .filter(Role::guard_name.eq(guard))
        .with(Role::permissions)
        .order_by(Role::id)
        .get()
        .await?;

    Ok(roles
        .into_iter()
        .map(|role| {
            let capabilities = role
                .permissions
                .try_loaded()
                .unwrap_or_default()
                .iter()
                .map(|permission| permission.grant_name().to_owned())
                .collect();
            Known { role, capabilities }
        })
        .collect())
}

/// Every role of the guard the admin uses, by its id and the name the Roles screen shows: the
/// choices for a field that names some of them, as in
/// `Field::checklist("roles", "Roles that need a code", role_choices(request).await?)`.
///
/// The value is the role's id, so a role that is renamed stays chosen, and
/// [`Person::roles`](crate::Person::roles) says which of them somebody holds. Two statements,
/// once for a request however often it is asked.
///
/// # Errors
///
/// Fails with a `403` on a request the admin has let nobody in for, and when Spatie's tables
/// can't be read.
pub async fn role_choices(request: &Request) -> laravel::Result<Vec<(String, String, usize)>> {
    let Some(access) = Access::of(request) else {
        laravel::abort!(403);
    };

    Ok(access
        .roles()
        .await?
        .iter()
        .map(|known| (known.role.id.to_string(), known.label().to_owned(), 0))
        .collect())
}

async fn find(access: &Access, id: &str) -> laravel::Result<Option<Known>> {
    // The id is the key's own spelling: `3`, never `+3` or `03`.
    Ok(access
        .roles()
        .await?
        .iter()
        .find(|known| known.role.id.to_string() == id)
        .cloned())
}

/// What is wrong with `name` as a new name for a role, among the roles there are.
///
/// A name is lowercase letters, digits, `-` and `_`, and starts with a letter: letters that only
/// look like others, capitals and characters that don't show have no way in, so two roles never
/// read alike. It also keeps a role from taking the form's own word for "no role".
fn name_problem(name: &str, others: &[&Known]) -> Option<String> {
    let plain = name.len() <= MAX_NAME
        && name.starts_with(|first: char| first.is_ascii_lowercase())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_');
    if !plain {
        return Some(format!(
            "A role's name is lowercase letters, digits, `-` and `_`, starting with a letter, and at most \
             {MAX_NAME} characters: `shop-manager`."
        ));
    }
    let taken = BUILT_IN_ROLES.iter().any(|(built_in, _)| *built_in == name)
        || others.iter().any(|other| other.name().to_lowercase() == name);

    taken.then(|| "A role with this name already exists.".to_owned())
}

/// The roles, at `{admin}/roles`.
pub(crate) struct Roles<U>(PhantomData<fn() -> U>);

impl<U> Roles<U> {
    pub(crate) const fn new() -> Self {
        Self(PhantomData)
    }
}

impl<U: AdminUser> Resource for Roles<U> {
    fn slug(&self) -> &str {
        "roles"
    }

    fn label(&self) -> &str {
        "Roles"
    }

    fn noun(&self) -> (&str, &str) {
        ("role", "roles")
    }

    fn capability(&self, _: Action<'_>) -> &str {
        MANAGE_ROLES
    }

    fn columns(&self) -> Vec<Column> {
        vec![
            Column::new("name", "Role"),
            Column::new("capabilities", "Capabilities").numeric(),
        ]
    }

    fn bulk_actions(&self) -> Vec<BulkAction> {
        vec![BulkAction::new("delete", "Delete").confirm("Delete the selected roles? This can't be undone.")]
    }

    fn creatable(&self) -> bool {
        true
    }

    fn editable(&self) -> bool {
        true
    }

    /// What a role holds decides what its holders may do, so an open session alone isn't enough.
    fn confirms_password(&self) -> bool {
        true
    }

    /// Only a manager uses this screen's forms and actions, and is asked for a password for them.
    fn managers_only(&self) -> bool {
        true
    }

    /// The role's name, then a tick box for each registered capability. A box is disabled when
    /// the person doesn't hold that capability: it isn't theirs to give or to take.
    async fn fields(&self, request: &Request, id: Option<&str>) -> laravel::Result<Vec<Field>> {
        let Some(access) = Access::of(request) else {
            laravel::abort!(403);
        };
        if !access.manages().await? {
            laravel::abort!(403);
        }
        let role = match id {
            Some(id) => find(&access, id).await?,
            None => None,
        };
        let name = role.as_ref().map(Known::name);
        let administrator = name == Some(ADMINISTRATOR);
        let mut title = Field::text("name", "Name")
            .required()
            .max(MAX_NAME)
            .help("Lowercase letters, digits, hyphens and underscores, starting with a letter.");
        if name.is_some_and(is_built_in) {
            title = title.disabled().help(if administrator {
                "The Administrator role always holds every capability."
            } else {
                "A built-in role keeps its name."
            });
        }
        let mut fields = vec![title];
        for known in laravel::resolve::<Admin>().await?.capabilities() {
            let theirs = access.can(&known.name).await?;
            let field = Field::checkbox(tick(&known.name), &known.label);
            fields.push(if administrator || !theirs {
                field.disabled()
            } else {
                field
            });
        }

        Ok(fields)
    }

    async fn list(&self, request: &Request, query: &ListQuery) -> laravel::Result<Listing> {
        let Some(access) = Access::of(request) else {
            laravel::abort!(403);
        };
        // Roles are a manager's to see as well as to change: the list says what each role holds.
        if !access.manages().await? {
            laravel::abort!(403);
        }
        let roles = access.roles().await?;
        let total = roles.len() as u64;
        let (skip, take) = (query.offset() as usize, query.per_page as usize);
        let rows = roles
            .iter()
            .skip(skip)
            .take(take)
            .map(|known| {
                let row = Row::new(known.role.id)
                    .cell("name", known.label())
                    .cell("capabilities", known.capabilities.len());

                if is_built_in(known.name()) {
                    row.without("delete")
                } else {
                    row
                }
            })
            .collect();

        Ok(Listing { rows, total })
    }

    async fn find(&self, request: &Request, id: &str) -> laravel::Result<Option<Values>> {
        let Some(access) = Access::of(request) else {
            return Ok(None);
        };
        if !access.manages().await? {
            laravel::abort!(403);
        }
        let Some(known) = find(&access, id).await? else {
            return Ok(None);
        };

        Ok(Some(shown(&known).await?))
    }

    async fn create(&self, request: &Request, values: &Values) -> laravel::Result<Result<String, Invalid>> {
        let Some(access) = Access::of(request) else {
            laravel::abort!(403);
        };
        let name = values.get("name").cloned().unwrap_or_default();
        let values = values.clone();
        let created = to_the_end(Room::Managers(access.clone()), |allowed| async move {
            let values = &values;
            let created = one_after_another(&allowed, async || {
                let (actor, now) = manager_now::<U>(&access).await?;
                let roles = now.roles().await?;
                if let Some(problem) = name_problem(&name, &roles.iter().collect::<Vec<_>>()) {
                    return Ok(Err(Invalid::field("name", problem)));
                }
                let wanted = ticked(&now, values, &BTreeSet::new()).await?;
                let registrar = registrar().await?;
                let guard = registrar.config().default_guard.clone();
                let role = registrar.create_role(&name, &guard, None).await?;
                let grants = registrar.role(&role).await?;
                for capability in &wanted.give {
                    let permission = registrar.find_or_create_permission(capability, &guard).await?;
                    grants.give_permission_to(permission.identifier()).await?;
                }

                Ok(Ok((actor.auth_id().to_string(), role.id)))
            })
            .await?;

            // Said once the role is kept, and by the task that added it.
            created.said(|created, kept| {
                if let Ok((actor, id)) = created {
                    tracing::info!(actor = %actor, role = %id, kept, "Admin: a role was added");
                }
            })
        })
        .await;

        match created {
            Ok(Ok((_, id))) => Ok(Ok(id.to_string())),
            Ok(Err(invalid)) => Ok(Err(invalid)),
            Err(error) if db::is_unique_violation(&error) => {
                Ok(Err(Invalid::field("name", "A role with this name already exists.")))
            }
            Err(error) => Err(error),
        }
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
        // A built-in role's name field is disabled, so its value arrives empty and is left alone.
        let name = values.get("name").cloned().unwrap_or_default();
        // What this person's form of this role shows, for the look behind the lock.
        let fields = Resource::fields(self, request, Some(id)).await?;
        let (values, id, drawn) = (values.clone(), id.to_owned(), seen(request).map(str::to_owned));
        // The role, the other roles and the person asking are read behind the lock.
        let saved = to_the_end(Room::Managers(access.clone()), |allowed| async move {
            let (values, id) = (&values, id.as_str());
            let saved = one_after_another(&allowed, async || {
                let (actor, now) = manager_now::<U>(&access).await?;
                let roles = now.roles().await?;
                let Some(known) = roles.iter().find(|known| known.role.id.to_string() == id) else {
                    return Ok(None);
                };
                // The form was drawn from the role as it was then. Saved as drawn, it would give
                // back what someone has since taken from the role.
                if let Some(seen) = drawn.as_deref()
                    && seen != fingerprint(&form_shows(&fields, &shown(known).await?))
                {
                    return Ok(Some(Err(Invalid::stale())));
                }
                if known.name() == ADMINISTRATOR {
                    return Ok(Some(Err(Invalid::form(
                        "The Administrator role always holds every capability, so it can't be changed.",
                    ))));
                }
                let renamed = !is_built_in(known.name()) && name != known.name();
                if renamed {
                    let others: Vec<&Known> = roles.iter().filter(|other| other.role.id != known.role.id).collect();
                    if let Some(problem) = name_problem(&name, &others) {
                        return Ok(Some(Err(Invalid::field("name", problem))));
                    }
                }
                let wanted = ticked(&now, values, &known.capabilities).await?;
                let registrar = registrar().await?;
                let guard = registrar.config().default_guard.clone();
                if renamed {
                    let mut role = known.role.clone();
                    update!(role { name: name }).await?;
                }
                let grants = registrar.role(&known.role).await?;
                for capability in &wanted.give {
                    let permission = registrar.find_or_create_permission(capability, &guard).await?;
                    grants.give_permission_to(permission.identifier()).await?;
                }
                for capability in &wanted.take {
                    grants.revoke_permission_to(capability.as_str()).await?;
                }
                // Someone may manage by this role alone, the person saving among them. With a
                // capability taken from it, either they still manage, or an administrator does:
                // otherwise nobody would be left to give it back, and the change is taken back.
                if !wanted.take.is_empty() {
                    let after = Access::for_user(&actor).await?;
                    if !after.manages().await? && !a_manager_remains::<U>(&after, &[]).await? {
                        return Err(laravel::Error::new(422, NobodyLeft));
                    }
                }

                Ok(Some(Ok(Changed {
                    actor: actor.auth_id().to_string(),
                    role: known.role.id.to_string(),
                    renamed,
                    given: wanted.give.len(),
                    taken: wanted.take.len(),
                })))
            })
            .await?;

            // Said once the change is kept, and by the task that made it.
            saved.said(|saved, kept| {
                if let Some(Ok(changed)) = saved {
                    tracing::info!(
                        actor = %changed.actor,
                        role = %changed.role,
                        renamed = changed.renamed,
                        given = changed.given,
                        taken = changed.taken,
                        kept,
                        "Admin: a role was changed"
                    );
                }
            })
        })
        .await;

        match saved {
            Ok(Some(Ok(_))) => Ok(Some(Ok(()))),
            Ok(Some(Err(invalid))) => Ok(Some(Err(invalid))),
            Ok(None) => Ok(None),
            Err(error) if error.downcast_ref::<NobodyLeft>().is_some() => Ok(Some(Err(Invalid::form(NOBODY_LEFT)))),
            Err(error) if db::is_unique_violation(&error) => Ok(Some(Err(Invalid::field(
                "name",
                "A role with this name already exists.",
            )))),
            Err(error) => Err(error),
        }
    }

    async fn bulk(&self, request: &Request, action: &str, ids: &[String]) -> laravel::Result<Notice> {
        if action != "delete" {
            laravel::abort!(403);
        }
        let Some(access) = Access::of(request) else {
            laravel::abort!(403);
        };
        let ids = ids.to_vec();
        // Whether a role is still in use is asked behind the lock that giving a role takes too.
        let (_, gone, kept) = to_the_end(Room::Managers(access.clone()), |allowed| async move {
            let deleted = one_after_another(&allowed, async || {
                let (actor, now) = manager_now::<U>(&access).await?;
                let registrar = registrar().await?;
                let (mut gone, mut kept) = (Vec::new(), BTreeSet::new());
                for known in now.roles().await?.iter() {
                    if !ids.contains(&known.role.id.to_string()) {
                        continue;
                    }
                    if is_built_in(known.name()) {
                        kept.insert("Built-in roles can't be deleted.");
                    } else if in_use(&known.role).await? {
                        kept.insert("A role that someone still has can't be deleted.");
                    } else {
                        registrar.delete_role(&known.role).await?;
                        gone.push(known.role.id.to_string());
                    }
                }

                Ok((actor.auth_id().to_string(), gone, kept))
            })
            .await?;

            // Said once the deletion is kept, and by the task that made it.
            deleted.said(|(actor, gone, _), kept| {
                for role in gone {
                    tracing::info!(actor = %actor, role = %role, kept, "Admin: a role was deleted");
                }
            })
        })
        .await?;
        let deleted = gone.len();
        let kept = kept.into_iter().collect::<Vec<_>>().join(" ");
        if deleted == 0 {
            let refusal = if kept.is_empty() {
                "No roles were deleted."
            } else {
                &kept
            };
            return Ok(Notice::error(refusal));
        }
        let noun = if deleted == 1 { "role" } else { "roles" };
        let kept = if kept.is_empty() { kept } else { format!(" {kept}") };

        Ok(Notice::success(format!("{deleted} {noun} deleted.{kept}")))
    }
}

/// What the edit form shows of a role: its name, and a tick for each registered capability it
/// holds. A save compares it with what its form showed.
async fn shown(known: &Known) -> laravel::Result<Values> {
    let mut values = Values::from([("name".to_owned(), known.name().to_owned())]);
    for registered in laravel::resolve::<Admin>().await?.capabilities() {
        let held = known.capabilities.contains(&registered.name);
        values.insert(tick(&registered.name), if held { "1" } else { "" }.to_owned());
    }

    Ok(values)
}

/// A change to a role that would leave nobody who can manage users and roles. It is an error so
/// that the transaction it is raised in takes back what was written.
#[derive(Debug)]
struct NobodyLeft;

impl std::fmt::Display for NobodyLeft {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(NOBODY_LEFT)
    }
}

impl std::error::Error for NobodyLeft {}

/// Whether anyone, of any model, still has `role`. Deleting it would take it from them.
async fn in_use(role: &Role) -> laravel::Result<bool> {
    db::table(<Role as RoleModel>::MODEL_ROLES)
        .filter(db::col(<Role as RoleModel>::ROLE_PIVOT_KEY).eq(role.id))
        .exists()
        .await
}

/// What a save changed about a role, for the record of it.
struct Changed {
    actor: String,
    role: String,
    renamed: bool,
    given: usize,
    taken: usize,
}

/// The changes a role form asks for, among the capabilities the person holds.
struct Wanted {
    give: Vec<String>,
    take: Vec<String>,
}

/// Compares the form's tick boxes with what the role `holds`. A capability the person doesn't
/// hold stays as it is, whatever the form says.
async fn ticked(access: &Access, values: &Values, holds: &BTreeSet<String>) -> laravel::Result<Wanted> {
    let mut wanted = Wanted {
        give: Vec::new(),
        take: Vec::new(),
    };
    for registered in laravel::resolve::<Admin>().await?.capabilities() {
        if !access.can(&registered.name).await? {
            continue;
        }
        let ticked = values.get(&tick(&registered.name)).is_some_and(|value| value == "1");
        match (ticked, holds.contains(&registered.name)) {
            (true, false) => wanted.give.push(registered.name.clone()),
            (false, true) => wanted.take.push(registered.name.clone()),
            _ => {}
        }
    }

    Ok(wanted)
}
