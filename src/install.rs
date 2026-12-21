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

/// What to do with roles and permissions that are already in Spatie's tables under the admin's
/// names, and that the admin didn't put there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Existing {
    /// Stop and name them. Installing would make them the admin's: the holders of such a role
    /// would get its capabilities, and the holders of such a permission would be let in by it.
    Refuse,
    /// Use them as the admin's own: the application says their holders are meant to have them.
    /// Each capability is given to the roles it is registered for, as on any first install.
    Adopt,
    /// They are the admin's own already, from an install made before the installer left its
    /// mark. They are left exactly as they are, whatever the Roles screen did to them since, and
    /// the mark is left for next time.
    InstalledBefore,
}

/// Roles and permissions of the application's own that carry the admin's names. [`install`]
/// refuses to take them for the admin's.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AlreadyThere {
    /// Roles under one of the admin's five role names.
    pub roles: Vec<String>,
    /// Permissions under the name of a registered capability.
    pub permissions: Vec<String>,
}

impl AlreadyThere {
    fn is_empty(&self) -> bool {
        self.roles.is_empty() && self.permissions.is_empty()
    }
}

fn named(names: &[String]) -> String {
    names
        .iter()
        .map(|name| format!("`{name}`"))
        .collect::<Vec<_>>()
        .join(", ")
}

impl std::fmt::Display for AlreadyThere {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Spatie's tables already hold")?;
        if !self.roles.is_empty() {
            write!(f, " roles named {}", named(&self.roles))?;
        }
        if !self.roles.is_empty() && !self.permissions.is_empty() {
            write!(f, " and")?;
        }
        if !self.permissions.is_empty() {
            write!(f, " permissions named {}", named(&self.permissions))?;
        }
        write!(
            f,
            ", and nothing says the admin created them. If they are the application's own, installing would make \
             them the admin's: whoever holds such a role would get the admin's capabilities, and whoever holds \
             such a permission would be let in by it. Rename them, or run `admin:install --adopt-existing` to \
             use them as the admin's own. If an earlier version of the admin created them, run \
             `admin:install --installed-before`, which leaves them as they are."
        )
    }
}

impl std::error::Error for AlreadyThere {}

/// The permission that says the admin was installed here. Nobody is given it, and no screen
/// shows it. The admin's roles and capabilities have ordinary names that an application may have
/// used first, so none of them can say it.
const INSTALLED: &str = "otwdesign_admin_installed";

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
/// A role or permission that is already there under one of the admin's names, and that the
/// admin didn't create, is the application's own. Installing fails with [`AlreadyThere`] rather
/// than take it for the admin's; [`install_with`] can adopt it.
pub async fn install() -> laravel::Result<Installed> {
    install_with(Existing::Refuse).await
}

/// [`install`], saying what to do with roles and permissions the application already has under
/// the admin's names.
///
/// # Errors
///
/// With [`Existing::Refuse`], fails with [`AlreadyThere`] when there are any.
pub async fn install_with(existing: Existing) -> laravel::Result<Installed> {
    let admin = laravel::resolve::<Admin>().await?;
    db::transaction(async |_| {
        let registrar = registrar().await?;
        let guard = registrar.config().default_guard.clone();
        let mut installed = Installed::default();
        let mut theirs = AlreadyThere::default();
        // Until the admin has left its mark, whatever carries one of its names is somebody else's.
        let marked = match registrar.find_permission(INSTALLED, &guard).await {
            Ok(mark) if mark.grant_name() == INSTALLED => true,
            // A database that reads another spelling as the mark's name would refuse the mark.
            Ok(mark) => return Err(respelled("permission", mark.grant_name(), INSTALLED)),
            Err(error) if missing(&error) => false,
            Err(error) => return Err(error),
        };
        // The word that an earlier version installed here is taken only where the tables look
        // like it: the five roles are there, and the Administrator role holds the capability to
        // enter. Said of an application's own roles, it would hand them the admin's capabilities.
        if existing == Existing::InstalledBefore && !marked {
            let mut as_installed = true;
            // A name the database reads as one of the admin's is said first, as it is without
            // this word: it is what has to be put right, whatever else is missing.
            for (name, _) in BUILT_IN_ROLES {
                match registrar.find_role(name, &guard, None).await {
                    Ok(found) if found.name != *name => return Err(respelled("role", &found.name, name)),
                    Ok(_) => {}
                    Err(error) if missing(&error) => as_installed = false,
                    Err(error) => return Err(error),
                }
            }
            for capability in admin.capabilities() {
                match registrar.find_permission(capability.name.as_str(), &guard).await {
                    Ok(permission) if permission.grant_name() != capability.name => {
                        return Err(respelled("permission", permission.grant_name(), &capability.name));
                    }
                    Ok(_) => {}
                    Err(error) if missing(&error) => {}
                    Err(error) => return Err(error),
                }
            }
            if as_installed {
                let administrator = registrar.find_role(ADMINISTRATOR, &guard, None).await?;
                as_installed = registrar
                    .role(&administrator)
                    .await?
                    .has_permission_to(ACCESS_ADMIN)
                    .await
                    .or_else(|error| if missing(&error) { Ok(false) } else { Err(error) })?;
            }
            if !as_installed {
                return Err(laravel::Error::msg(
                    "`--installed-before` is for an application that an earlier version of the admin was installed \
                     in, and this isn't one: its five roles aren't all there, or its Administrator role can't enter \
                     the admin. Nothing was changed. If the roles that are there are the application's own, rename \
                     them, or run `admin:install --adopt-existing` to use them as the admin's.",
                ));
            }
        }
        let installed_before = marked || existing == Existing::InstalledBefore;
        for (name, _) in BUILT_IN_ROLES {
            match registrar.find_role(name, &guard, None).await {
                // A database that reads `Editor` as `editor` hands that role back. The admin
                // knows its roles by their exact names, so it can't take that one for its own.
                Ok(found) if found.name != *name => return Err(respelled("role", &found.name, name)),
                Ok(_) if installed_before => {}
                Ok(_) => theirs.roles.push((*name).to_owned()),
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
                Ok(permission) if permission.grant_name() != capability.name => {
                    return Err(respelled("permission", permission.grant_name(), &capability.name));
                }
                Ok(permission) => (permission, false),
                Err(error) if missing(&error) => (registrar.create_permission(&capability.name, &guard).await?, true),
                Err(error) => return Err(error),
            };
            // Every install gives the Administrator role every capability, and the Roles screen
            // can't take one away. A permission it doesn't hold was not made by an install.
            let ours = new
                || (installed_before
                    && registrar
                        .role(&administrator)
                        .await?
                        .has_permission_to(permission.identifier())
                        .await?);
            if !ours {
                theirs.permissions.push(capability.name.clone());
            }
            registrar
                .role(&administrator)
                .await?
                .give_permission_to(permission.identifier())
                .await?;
            if new {
                installed.capabilities += 1;
            }
            // A capability goes to the roles it was registered for when it is new, and when it
            // is adopted, since nothing gave it to them before. One that an install made is left
            // as the Roles screen has it.
            if ours && !new {
                continue;
            }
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
        // An error leaves the transaction, so what was written above is taken back.
        if !theirs.is_empty() && existing == Existing::Refuse {
            return Err(laravel::Error::new(500, theirs));
        }
        if !marked {
            registrar.create_permission(INSTALLED, &guard).await?;
        }

        Ok(installed)
    })
    .await
}

/// Create the admin's roles and capabilities in Spatie's permission tables.
#[command("admin:install")]
async fn run(
    /// Use roles and permissions the application already has under the admin's names as the
    /// admin's own, and give them the admin's capabilities.
    #[arg(long)]
    adopt_existing: bool,
    /// The roles and capabilities that are there are the admin's, from a version that left no
    /// mark of its install. Leave them as they are.
    #[arg(long)]
    installed_before: bool,
    console: &mut Console,
) -> laravel::Result<()> {
    if !db::default_connection()?.schema().has_table(Role::META.table).await? {
        return Err(laravel::Error::msg(
            "Spatie's permission tables are missing. Add a migration that calls \
             `spatie_permission::migrate(tx)`, run `migrate`, then run this again.",
        ));
    }
    let existing = match (adopt_existing, installed_before) {
        (true, true) => {
            return Err(laravel::Error::msg(
                "`--adopt-existing` and `--installed-before` say opposite things about what is there. Use one.",
            ));
        }
        (true, false) => Existing::Adopt,
        (false, true) => Existing::InstalledBefore,
        (false, false) => Existing::Refuse,
    };
    let installed = install_with(existing).await?;
    console.success(format!(
        "The admin's roles and capabilities are installed: {} roles and {} capabilities were added.",
        installed.roles, installed.capabilities
    ));

    Ok(())
}
