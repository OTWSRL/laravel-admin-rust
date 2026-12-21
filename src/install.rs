//! `admin:install`: the roles the admin brings and the capabilities registered with it, written
//! to Spatie's tables.

use laravel::console::{Console, command};
use laravel::db;
use laravel::model::Model;
use spatie_permission::{Error, GrantModel, PermissionModel, Role};

use crate::access::registrar;
use crate::capability::{ACCESS_ADMIN, ADMINISTRATOR, BUILT_IN_ROLES};
use crate::registry::Admin;

/// What [`install`] added.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Installed {
    /// How many of the admin's roles were missing and are now there.
    pub roles: usize,
    /// How many registered capabilities were missing and are now there.
    pub capabilities: usize,
}

fn missing(error: &laravel::Error) -> bool {
    matches!(
        error.downcast_ref::<Error>(),
        Some(Error::RoleDoesNotExist(..) | Error::PermissionDoesNotExist(..))
    )
}

/// What to do with roles that are already in Spatie's tables under the admin's names, on an
/// application where the admin was never installed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Existing {
    /// Stop and name them. Installing would hand their holders the admin's capabilities.
    Refuse,
    /// Use them as the admin's roles: the application says their holders are meant to have them.
    Adopt,
}

/// Roles of the application's own that carry one of the admin's role names. [`install`] refuses
/// to give them the admin's capabilities.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RolesAlreadyThere(pub Vec<String>);

impl std::fmt::Display for RolesAlreadyThere {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Spatie's tables already hold roles named {}, which the admin did not create. Installing would give \
             them the admin's capabilities, and everyone who holds them would get those. Rename them, or run \
             `admin:install --adopt-existing-roles` to use them as the admin's own.",
            self.0
                .iter()
                .map(|name| format!("`{name}`"))
                .collect::<Vec<_>>()
                .join(", ")
        )
    }
}

impl std::error::Error for RolesAlreadyThere {}

/// A role or permission that this database reads as one of the admin's names, though it is
/// spelled otherwise. MySQL and MariaDB do this with capitals and accents.
fn respelled(what: &str, found: &str, wanted: &str) -> laravel::Error {
    laravel::Error::msg(format!(
        "Spatie's tables hold a {what} named `{found}`, which this database reads as `{wanted}`, one of the admin's \
         names. The admin knows its roles and capabilities by their exact names: rename `{found}` to `{wanted}`, or \
         to something else, and run `admin:install` again."
    ))
}

/// Creates what is missing in Spatie's tables: the admin's five roles, and a permission for
/// each registered capability. A capability that is new goes to the roles it was registered
/// for; the Administrator role gets every capability, new or not. It can run any number of
/// times, and it leaves alone whatever the Roles screen or the application changed.
///
/// Run it after Spatie's migration, and again after adding a package that brings capabilities.
///
/// # Errors
///
/// On an application where the admin was never installed, roles that already carry one of its
/// five names are the application's own. Installing fails with [`RolesAlreadyThere`] rather than
/// give their holders the admin's capabilities; [`install_with`] can adopt them.
pub async fn install() -> laravel::Result<Installed> {
    install_with(Existing::Refuse).await
}

/// [`install`], saying what to do with roles the application already has under the admin's names.
///
/// # Errors
///
/// With [`Existing::Refuse`], fails with [`RolesAlreadyThere`] when there are such roles.
pub async fn install_with(existing: Existing) -> laravel::Result<Installed> {
    let admin = laravel::resolve::<Admin>().await?;
    db::transaction(async |_| {
        let registrar = registrar().await?;
        let guard = registrar.config().default_guard.clone();
        let mut installed = Installed::default();
        // The admin has been installed here before when its Administrator role holds the
        // capability to enter it: every install gives it that, and the Roles screen can't take
        // it away. Until then, a role under one of the admin's names is somebody else's.
        let installed_before = match registrar.find_role(ADMINISTRATOR, &guard, None).await {
            Ok(administrator) => registrar
                .role(&administrator)
                .await?
                .has_permission_to(ACCESS_ADMIN)
                .await
                .or_else(|error| if missing(&error) { Ok(false) } else { Err(error) })?,
            Err(error) if missing(&error) => false,
            Err(error) => return Err(error),
        };
        let mut theirs = Vec::new();
        for (name, _) in BUILT_IN_ROLES {
            match registrar.find_role(name, &guard, None).await {
                // A database that reads `Editor` as `editor` hands that role back. The admin
                // knows its roles by their exact names, so it can't take that one for its own.
                Ok(found) if found.name != *name => return Err(respelled("role", &found.name, name)),
                Ok(_) if installed_before => {}
                Ok(_) => theirs.push((*name).to_owned()),
                Err(error) if missing(&error) => {
                    registrar.create_role(name, &guard, None).await?;
                    installed.roles += 1;
                }
                Err(error) => return Err(error),
            }
        }
        if !theirs.is_empty() && existing == Existing::Refuse {
            return Err(laravel::Error::new(500, RolesAlreadyThere(theirs)));
        }
        let administrator = registrar.find_role(ADMINISTRATOR, &guard, None).await?;
        for capability in admin.capabilities() {
            let (permission, new) = match registrar.find_permission(capability.name.as_str(), &guard).await {
                Ok(permission) if permission.grant_name() != capability.name => {
                    return Err(respelled("permission", permission.grant_name(), &capability.name));
                }
                Ok(permission) => (permission, false),
                Err(error) if missing(&error) => (registrar.create_permission(&capability.name, &guard).await?, true),
                Err(error) => return Err(error),
            };
            registrar
                .role(&administrator)
                .await?
                .give_permission_to(permission.identifier())
                .await?;
            if !new {
                continue;
            }
            installed.capabilities += 1;
            for role in &capability.roles {
                match registrar.find_role(role.as_str(), &guard, None).await {
                    Ok(role) => {
                        registrar
                            .role(&role)
                            .await?
                            .give_permission_to(permission.identifier())
                            .await?;
                    }
                    Err(error) if missing(&error) => {}
                    Err(error) => return Err(error),
                }
            }
        }

        Ok(installed)
    })
    .await
}

/// Create the admin's roles and capabilities in Spatie's permission tables.
#[command("admin:install")]
async fn run(
    /// Use roles the application already has under the admin's names as the admin's own.
    #[arg(long)]
    adopt_existing_roles: bool,
    console: &mut Console,
) -> laravel::Result<()> {
    if !db::default_connection()?.schema().has_table(Role::META.table).await? {
        return Err(laravel::Error::msg(
            "Spatie's permission tables are missing. Add a migration that calls \
             `spatie_permission::migrate(tx)`, run `migrate`, then run this again.",
        ));
    }
    let existing = if adopt_existing_roles {
        Existing::Adopt
    } else {
        Existing::Refuse
    };
    let installed = install_with(existing).await?;
    console.success(format!(
        "The admin's roles and capabilities are installed: {} roles and {} capabilities were added.",
        installed.roles, installed.capabilities
    ));

    Ok(())
}
