//! What the application and other packages add to the admin while it starts.

use std::sync::Arc;

use laravel::container::Registrar;
use serde::Serialize;

use crate::capability::{self, ACCESS_ADMIN, Capability};
use crate::packages::Packages;
use crate::resource::{Action, AnyResource, Resource};

/// The admin's own pages, which a resource can't be named after.
const RESERVED: [&str; 2] = ["login", "logout"];

/// One item of the admin's menu.
#[derive(Debug, Clone, Serialize)]
pub struct MenuItem {
    /// The text shown.
    pub label: String,
    /// The path inside the admin, such as `users`. The empty path is the dashboard.
    pub path: String,
    /// The icon's name in the admin's icon set, such as `users`.
    pub icon: String,
    /// Where the item sits: lower numbers come first, and equal numbers keep the order they
    /// were added in.
    pub order: i32,
    /// The capability a person needs to see the item. It hides the item only: the page behind
    /// it does its own check.
    #[serde(skip)]
    pub capability: String,
}

impl MenuItem {
    /// Sets the icon by its name in the admin's icon set, such as `users` or `settings`. An
    /// unknown name shows the general icon.
    pub fn icon(&mut self, icon: impl Into<String>) -> &mut Self {
        self.icon = icon.into();
        self
    }

    /// Sets where the item sits in the menu.
    pub fn order(&mut self, order: i32) -> &mut Self {
        self.order = order;
        self
    }

    /// Shows the item only to people who hold `capability`. Without this, everyone who may
    /// enter the admin sees it.
    pub fn capability(&mut self, capability: impl Into<String>) -> &mut Self {
        self.capability = capability.into();
        self
    }
}

/// The admin's registry. Reach it with [`RegistersAdmin::admin`] inside a provider's `register`
/// or the application's `with_services`.
#[derive(Debug, Default)]
pub struct Admin {
    menu: Vec<MenuItem>,
    resources: Vec<Arc<dyn AnyResource>>,
    capabilities: Vec<Capability>,
    packages: Packages,
}

impl Admin {
    /// Adds an item to the menu. `path` is inside the admin, such as `users`.
    pub fn menu(&mut self, label: impl Into<String>, path: impl Into<String>) -> &mut MenuItem {
        self.menu.push(MenuItem {
            label: label.into(),
            path: path.into().trim_matches('/').to_owned(),
            icon: "admin".to_owned(),
            order: 50,
            capability: ACCESS_ADMIN.to_owned(),
        });
        let last = self.menu.len() - 1;
        &mut self.menu[last]
    }

    /// Adds a list of records, at `{admin}/{slug}`, with an item in the menu for the people who
    /// may see the list. The item is returned, to set its icon and its place.
    pub fn resource(&mut self, resource: impl Resource) -> &mut MenuItem {
        let resource: Arc<dyn AnyResource> = Arc::new(resource);
        let (label, slug) = (resource.label().to_owned(), resource.slug().to_owned());
        let needed = resource.capability(Action::List).to_owned();
        self.resources.push(resource);

        self.menu(label, slug).capability(needed)
    }

    /// Registers a capability: a Spatie permission named `name`, which the Roles screen shows
    /// as `label`. `admin:install` creates it and gives it to the Administrator role, and to
    /// the roles named with [`Capability::roles`].
    pub fn capability(&mut self, name: impl Into<String>, label: impl Into<String>) -> &mut Capability {
        self.capabilities.push(Capability {
            name: name.into(),
            label: label.into(),
            roles: Vec::new(),
        });
        let last = self.capabilities.len() - 1;
        &mut self.capabilities[last]
    }

    /// Gives the Packages screen the application's dependencies, as
    /// [`packages!`](crate::packages) reads them when the application is built.
    pub fn packages(&mut self, packages: Packages) -> &mut Self {
        self.packages = packages;
        self
    }

    /// What the Packages screen lists.
    pub(crate) const fn installed(&self) -> &Packages {
        &self.packages
    }

    /// The registered capabilities, in the order they were added.
    #[must_use]
    pub fn capabilities(&self) -> &[Capability] {
        &self.capabilities
    }

    fn knows(&self, capability: &str) -> bool {
        self.capabilities.iter().any(|known| known.name == capability)
    }

    /// The resource listed at `slug`.
    pub(crate) fn find(&self, slug: &str) -> Option<Arc<dyn AnyResource>> {
        self.resources.iter().find(|resource| resource.slug() == slug).cloned()
    }

    /// What is wrong with what was added, in words for the developer. Each one would otherwise
    /// show as a list that can't be reached, or as a check that nobody passes.
    pub(crate) fn problems(&self) -> Vec<String> {
        let mut problems = Vec::new();
        for (index, known) in self.capabilities.iter().enumerate() {
            let name = &known.name;
            if !capability::is_name(name) {
                problems.push(format!(
                    "the admin capability `{name}` needs a name of lowercase letters, digits and `_`"
                ));
            } else if self.capabilities[..index].iter().any(|earlier| &earlier.name == name) {
                problems.push(format!("the admin capability `{name}` is registered twice"));
            }
        }
        for resource in &self.resources {
            let bulk = resource.bulk_actions();
            let actions = [Action::List, Action::Create, Action::Edit]
                .into_iter()
                .chain(bulk.iter().map(|action| Action::Bulk(&action.key)));
            for action in actions {
                let needed = resource.capability(action);
                if !self.knows(needed) {
                    problems.push(format!(
                        "the admin resource `{}` asks for the capability `{needed}`, which isn't registered",
                        resource.slug()
                    ));
                    break;
                }
            }
        }
        for resource in &self.resources {
            let slug = resource.slug();
            let columns = resource.columns();
            let bulk = resource.bulk_actions();
            let named = columns
                .iter()
                .map(|column| ("column", &column.key))
                .chain(bulk.iter().map(|action| ("bulk action", &action.key)));
            for (what, key) in named {
                if !crate::resource::is_key(key) {
                    problems.push(format!(
                        "the admin resource `{slug}` has a {what} named `{key}`, but its name must be lowercase \
                         letters, digits and `_`, starting with a letter"
                    ));
                }
            }
        }
        for item in &self.menu {
            if !self.knows(&item.capability) {
                problems.push(format!(
                    "the admin menu item `{}` asks for the capability `{}`, which isn't registered",
                    item.label, item.capability
                ));
            }
        }
        for (index, resource) in self.resources.iter().enumerate() {
            let slug = resource.slug();
            if !is_slug(slug) {
                problems.push(format!(
                    "the admin resource `{slug}` needs a slug of lowercase letters, digits, `-` and `_`"
                ));
            } else if RESERVED.contains(&slug) {
                problems.push(format!(
                    "the admin resource `{slug}` is named after one of the admin's own pages"
                ));
            } else if self.resources[..index].iter().any(|earlier| earlier.slug() == slug) {
                problems.push(format!("two admin resources are named `{slug}`"));
            }
        }

        problems
    }

    /// The menu, in the order it is shown.
    #[must_use]
    pub fn menu_items(&self) -> Vec<MenuItem> {
        let mut items = self.menu.clone();
        items.sort_by_key(|item| item.order);
        items
    }
}

fn is_slug(slug: &str) -> bool {
    !slug.is_empty()
        && slug
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-' || byte == b'_')
}

/// Gives a [`Registrar`] the admin's registry.
pub trait RegistersAdmin {
    /// The admin's registry.
    fn admin(&mut self) -> &mut Admin;
}

impl RegistersAdmin for Registrar {
    fn admin(&mut self) -> &mut Admin {
        self.builder()
    }
}
