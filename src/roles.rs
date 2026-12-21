//! Roles: Spatie's own rows, read and changed through Spatie, and the Roles screen.

use std::collections::BTreeSet;

use laravel::db;
use laravel::model::update;
use laravel::prelude::Request;
use spatie_permission::{GrantModel, PermissionModel, Role, RoleModel};

use crate::access::{Access, registrar};
use crate::capability::{ADMINISTRATOR, BUILT_IN_ROLES, MANAGE_ROLES, is_built_in, role_label};
use crate::registry::Admin;
use crate::resource::{Action, BulkAction, Column, Field, Invalid, ListQuery, Listing, Notice, Resource, Row, Values};

/// The longest name a role may be given, in characters.
const MAX_NAME: usize = 60;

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

    /// Whether the person holds everything this role does. Only then may they give the role to
    /// someone, take it away, or delete it.
    pub(crate) async fn within(&self, access: &Access) -> laravel::Result<bool> {
        access.can_all(self.capabilities.iter().map(String::as_str)).await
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

async fn find(access: &Access, id: &str) -> laravel::Result<Option<Known>> {
    let Ok(id) = id.parse::<i64>() else {
        return Ok(None);
    };

    Ok(access.roles().await?.iter().find(|known| known.role.id == id).cloned())
}

/// Why `name` can't be a role's name, if it can't. Two roles that read alike would let one
/// pass for the other, so names are compared without case, against labels too.
fn name_problem(name: &str, others: &[&Known]) -> Option<String> {
    if name.chars().count() > MAX_NAME {
        return Some(format!("Name can be at most {MAX_NAME} characters."));
    }
    let wanted = name.to_lowercase();
    let reads_as = |taken: &str| taken.to_lowercase() == wanted;
    let taken = BUILT_IN_ROLES
        .iter()
        .any(|(built_in, label)| reads_as(built_in) || reads_as(label))
        || others
            .iter()
            .any(|other| reads_as(other.name()) || reads_as(other.label()));

    taken.then(|| "A role with this name already exists.".to_owned())
}

/// The roles, at `{admin}/roles`.
pub(crate) struct Roles;

impl Resource for Roles {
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

    /// The role's name, then a tick box for each registered capability. A box is disabled when
    /// the person doesn't hold that capability: it isn't theirs to give or to take.
    async fn fields(&self, request: &Request, id: Option<&str>) -> laravel::Result<Vec<Field>> {
        let access = Access::of(request);
        let role = match (&access, id) {
            (Some(access), Some(id)) => find(access, id).await?,
            _ => None,
        };
        let name = role.as_ref().map(Known::name);
        let administrator = name == Some(ADMINISTRATOR);
        let mut title = Field::text("name", "Name").required().max(MAX_NAME);
        if name.is_some_and(is_built_in) {
            title = title.disabled().help(if administrator {
                "The Administrator role always holds every capability."
            } else {
                "A built-in role keeps its name."
            });
        }
        let mut fields = vec![title];
        for known in laravel::resolve::<Admin>().await?.capabilities() {
            let theirs = match &access {
                Some(access) => access.can(&known.name).await?,
                None => false,
            };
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
        let roles = access.roles().await?;
        let total = roles.len() as u64;
        let (skip, take) = (query.offset() as usize, query.per_page as usize);
        let rows = roles
            .iter()
            .skip(skip)
            .take(take)
            .map(|known| {
                Row::new(known.role.id)
                    .cell("name", known.label())
                    .cell("capabilities", known.capabilities.len())
            })
            .collect();

        Ok(Listing { rows, total })
    }

    async fn find(&self, request: &Request, id: &str) -> laravel::Result<Option<Values>> {
        let Some(access) = Access::of(request) else {
            return Ok(None);
        };
        let Some(known) = find(&access, id).await? else {
            return Ok(None);
        };
        let mut values = Values::from([("name".to_owned(), known.label().to_owned())]);
        for registered in laravel::resolve::<Admin>().await?.capabilities() {
            let held = known.capabilities.contains(&registered.name);
            values.insert(tick(&registered.name), if held { "1" } else { "" }.to_owned());
        }

        Ok(Some(values))
    }

    async fn create(&self, request: &Request, values: &Values) -> laravel::Result<Result<String, Invalid>> {
        let Some(access) = Access::of(request) else {
            return Ok(Err(Invalid::form("Sign in again to add a role.")));
        };
        let name = values.get("name").cloned().unwrap_or_default();
        let roles = access.roles().await?;
        if let Some(problem) = name_problem(&name, &roles.iter().collect::<Vec<_>>()) {
            return Ok(Err(Invalid::field("name", problem)));
        }
        let wanted = ticked(&access, values, &BTreeSet::new()).await?;
        let created = db::transaction(async |_| {
            let registrar = registrar().await?;
            let guard = registrar.config().default_guard.clone();
            let role = registrar.create_role(&name, &guard, None).await?;
            let grants = registrar.role(&role).await?;
            for capability in &wanted.give {
                let permission = registrar.find_or_create_permission(capability, &guard).await?;
                grants.give_permission_to(permission.identifier()).await?;
            }

            Ok(role.id)
        })
        .await;

        match created {
            Ok(id) => Ok(Ok(id.to_string())),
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
            return Ok(Some(Err(Invalid::form("Sign in again to edit this role."))));
        };
        let roles = access.roles().await?;
        let Some(known) = roles.iter().find(|known| known.role.id.to_string() == id) else {
            return Ok(None);
        };
        if known.name() == ADMINISTRATOR {
            return Ok(Some(Err(Invalid::form(
                "The Administrator role always holds every capability, so it can't be changed.",
            ))));
        }
        // A built-in role's name field is disabled, so its value arrives empty and is left alone.
        let name = values.get("name").cloned().unwrap_or_default();
        let renamed = !is_built_in(known.name()) && name != known.name();
        if renamed {
            let others: Vec<&Known> = roles.iter().filter(|other| other.role.id != known.role.id).collect();
            if let Some(problem) = name_problem(&name, &others) {
                return Ok(Some(Err(Invalid::field("name", problem))));
            }
        }
        let wanted = ticked(&access, values, &known.capabilities).await?;
        let saved = db::transaction(async |_| {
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

            Ok(())
        })
        .await;

        match saved {
            Ok(()) => Ok(Some(Ok(()))),
            Err(error) if db::is_unique_violation(&error) => Ok(Some(Err(Invalid::field(
                "name",
                "A role with this name already exists.",
            )))),
            Err(error) => Err(error),
        }
    }

    /// Deletes the ticked roles that may go: not a built-in one, not one that someone still
    /// has, and only one whose every capability the person holds.
    async fn bulk(&self, request: &Request, _: &str, ids: &[String]) -> laravel::Result<Notice> {
        let Some(access) = Access::of(request) else {
            return Ok(Notice::error("Sign in again to delete roles."));
        };
        let registrar = registrar().await?;
        let (mut deleted, mut kept) = (0_usize, BTreeSet::new());
        for known in access.roles().await?.iter() {
            if !ids.contains(&known.role.id.to_string()) {
                continue;
            }
            if is_built_in(known.name()) {
                kept.insert("Built-in roles can't be deleted.");
            } else if in_use(&known.role).await? {
                kept.insert("A role that someone still has can't be deleted.");
            } else if !known.within(&access).await? {
                kept.insert("You can delete a role only when you hold all of its capabilities.");
            } else {
                registrar.delete_role(&known.role).await?;
                deleted += 1;
            }
        }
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

/// Whether anyone, of any model, still has `role`. Deleting it would take it from them.
async fn in_use(role: &Role) -> laravel::Result<bool> {
    db::table(<Role as RoleModel>::MODEL_ROLES)
        .filter(db::col(<Role as RoleModel>::ROLE_PIVOT_KEY).eq(role.id))
        .exists()
        .await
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
