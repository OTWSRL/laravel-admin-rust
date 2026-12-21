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
    subject: Subject,
    grants: Grants,
    /// Every role with what it holds, read the first time this request asks.
    roles: Mutex<Option<Arc<Vec<Known>>>>,
}

enum Grants {
    /// The names of every permission the user holds, directly or through a role.
    Held(BTreeSet<String>),
    /// Spatie is asked about each capability, and its answers are kept for the request.
    Asked(Mutex<BTreeMap<String, bool>>),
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
            Grants::Held(held(&subject).await?)
        } else {
            Grants::Asked(Mutex::default())
        };

        Ok(Self(Arc::new(Inner {
            id: user.auth_id().to_string(),
            name: user.admin_name(),
            subject,
            grants,
            roles: Mutex::default(),
        })))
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
        let answers = match &self.0.grants {
            Grants::Held(held) => return Ok(held.contains(capability)),
            Grants::Asked(answers) => answers,
        };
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

    /// Whether the user holds every one of `capabilities`. Someone may act on a user or a role
    /// only when they hold everything it does.
    pub async fn can_all<'a>(&self, capabilities: impl IntoIterator<Item = &'a str>) -> laravel::Result<bool> {
        for capability in capabilities {
            if !self.can(capability).await? {
                return Ok(false);
            }
        }

        Ok(true)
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

/// The signed-in user's access, when they hold `capability`. Anyone else gets a `403`.
pub(crate) async fn authorize(request: &Request, capability: &str) -> laravel::Result<Access> {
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
            let access = Access::for_user(&user).await?;
            request.extensions_mut().insert(access);
        }

        Ok(next.run(request).await)
    }
}

#[cfg(test)]
mod tests {
    use spatie_permission::PermissionConfig;

    use super::*;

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
