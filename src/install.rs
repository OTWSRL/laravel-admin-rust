//! `admin:install`: the roles the admin brings and the capabilities registered with it, written
//! to Spatie's tables.

use laravel::console::{Console, command};
use laravel::db;
use laravel::model::Model;
use spatie_permission::{Error, PermissionModel, Role};

use crate::access::registrar;
use crate::capability::{ADMINISTRATOR, BUILT_IN_ROLES};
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

/// Creates what is missing in Spatie's tables: the admin's five roles, and a permission for
/// each registered capability. A capability that is new goes to the roles it was registered
/// for; the Administrator role gets every capability, new or not. It can run any number of
/// times, and it leaves alone whatever the Roles screen or the application changed.
///
/// Run it after Spatie's migration, and again after adding a package that brings capabilities.
pub async fn install() -> laravel::Result<Installed> {
    let admin = laravel::resolve::<Admin>().await?;
    db::transaction(async |_| {
        let registrar = registrar().await?;
        let guard = registrar.config().default_guard.clone();
        let mut installed = Installed::default();
        for (name, _) in BUILT_IN_ROLES {
            match registrar.find_role(name, &guard, None).await {
                Ok(_) => {}
                Err(error) if missing(&error) => {
                    registrar.create_role(name, &guard, None).await?;
                    installed.roles += 1;
                }
                Err(error) => return Err(error),
            }
        }
        let administrator = registrar.find_role(ADMINISTRATOR, &guard, None).await?;
        for capability in admin.capabilities() {
            let (permission, new) = match registrar.find_permission(capability.name.as_str(), &guard).await {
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
async fn run(console: &mut Console) -> laravel::Result<()> {
    if !db::default_connection()?.schema().has_table(Role::META.table).await? {
        return Err(laravel::Error::msg(
            "Spatie's permission tables are missing. Add a migration that calls \
             `spatie_permission::migrate(tx)`, run `migrate`, then run this again.",
        ));
    }
    let installed = install().await?;
    console.success(format!(
        "The admin's roles and capabilities are installed: {} roles and {} capabilities were added.",
        installed.roles, installed.capabilities
    ));

    Ok(())
}
