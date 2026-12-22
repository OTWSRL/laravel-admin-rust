//! Capabilities and the roles the admin brings.
//!
//! A capability is a Spatie permission, and a role is a Spatie role: both are rows in Spatie's
//! tables, in its default guard. The admin asks Spatie whenever it wants to know what a user may
//! do, so the application and every other package get the same answer.

use serde::Serialize;

/// Enter the admin. Every role the admin brings has it.
pub const ACCESS_ADMIN: &str = "access_admin";
/// See the Users screen.
pub const LIST_USERS: &str = "list_users";
/// Add users.
pub const CREATE_USERS: &str = "create_users";
/// Edit users' names, email addresses and passwords.
pub const EDIT_USERS: &str = "edit_users";
/// Delete users.
pub const DELETE_USERS: &str = "delete_users";
/// Change users' roles.
pub const PROMOTE_USERS: &str = "promote_users";
/// Add, edit and delete roles.
pub const MANAGE_ROLES: &str = "manage_roles";
/// See the Packages screen: what the application is built from.
pub const LIST_PACKAGES: &str = "list_packages";
/// Save any HTML into a formatted text, scripts and styles included, as WordPress's capability
/// of the same name. The Administrator and Editor roles get it. What anyone else saves is
/// filtered first: see [`filter_html`](crate::filter_html).
pub const UNFILTERED_HTML: &str = "unfiltered_html";

/// The role that holds every capability registered with the admin.
pub const ADMINISTRATOR: &str = "administrator";
/// WordPress's Editor role.
pub const EDITOR: &str = "editor";
/// WordPress's Author role.
pub const AUTHOR: &str = "author";
/// WordPress's Contributor role.
pub const CONTRIBUTOR: &str = "contributor";
/// WordPress's Subscriber role, which new users get unless another is chosen.
pub const SUBSCRIBER: &str = "subscriber";

/// The roles `admin:install` creates, as `(name, label)`, highest first.
pub const BUILT_IN_ROLES: [(&str, &str); 5] = [
    (ADMINISTRATOR, "Administrator"),
    (EDITOR, "Editor"),
    (AUTHOR, "Author"),
    (CONTRIBUTOR, "Contributor"),
    (SUBSCRIBER, "Subscriber"),
];

/// The name a role is shown by: a built-in role's label, or the name of any other role.
#[must_use]
pub fn role_label(name: &str) -> &str {
    BUILT_IN_ROLES
        .iter()
        .find(|(built_in, _)| *built_in == name)
        .map_or(name, |(_, label)| label)
}

/// Whether `name` is one of the roles the admin brings.
#[must_use]
pub fn is_built_in(name: &str) -> bool {
    BUILT_IN_ROLES.iter().any(|(built_in, _)| *built_in == name)
}

/// A capability that the application or a package registered with the admin.
#[derive(Debug, Clone, Serialize)]
pub struct Capability {
    /// The name of its Spatie permission, such as `edit_posts`: lowercase letters, digits and `_`.
    pub name: String,
    /// What the Roles screen calls it, such as `Edit posts`.
    pub label: String,
    /// The roles that get it when `admin:install` first creates it, besides Administrator.
    #[serde(skip)]
    pub roles: Vec<String>,
}

impl Capability {
    /// Names the roles that get this capability when `admin:install` first creates it. The
    /// Administrator role always gets it. Later, the Roles screen decides.
    pub fn roles<R: Into<String>>(&mut self, roles: impl IntoIterator<Item = R>) -> &mut Self {
        self.roles = roles.into_iter().map(Into::into).collect();
        self
    }
}

/// Whether `name` can be a capability's name.
pub(crate) fn is_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_role_is_shown_by_its_label() {
        assert_eq!(role_label("administrator"), "Administrator");
        assert_eq!(role_label("Shop manager"), "Shop manager");
        assert!(is_built_in("subscriber"));
        assert!(!is_built_in("Subscriber"));
    }

    #[test]
    fn a_capability_name_is_plain() {
        for good in ["edit_posts", "access_admin", "a1"] {
            assert!(is_name(good), "{good}");
        }
        for bad in ["", "Edit", "edit posts", "edit-posts", "can[x]", "é"] {
            assert!(!is_name(bad), "{bad}");
        }
        assert!(!is_name(&"a".repeat(65)));
    }
}
