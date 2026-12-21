//! A WordPress-style admin panel for Laravel Rust applications.
//!
//! Add the provider in `src/app.rs`, naming the application's user type:
//!
//! ```ignore
//! .with_providers(|providers| {
//!     providers.add(otwdesign_admin::service_provider::<User>());
//! })
//! ```
//!
//! The admin lives under `/admin`, brings its own pages and assets, and leaves the application's
//! own routes and frontend alone.

mod access;
pub mod capability;
mod config;
mod form;
pub mod http;
mod install;
mod list;
mod packages;
mod registry;
mod resource;
mod roles;
mod user;
mod users;

use std::marker::PhantomData;

use laravel::config::{Config, Env};
use laravel::container::{Container, Registrar};
use laravel::foundation::{Providers, ServiceProvider};
use spatie_permission::Role;

pub use access::Access;
pub use capability::Capability;
pub use config::AdminConfig;
pub use install::{Installed, install};
pub use packages::Packages;
pub use registry::{Admin, MenuItem, RegistersAdmin};
pub use resource::{
    Action, BulkAction, Column, Field, FieldKind, Invalid, ListQuery, Listing, MAX_PER_PAGE, Notice, Resource, Row,
    Sort, Values, View,
};
pub use user::{AdminUser, NewUser, UserChanges, UserColumn};

/// The admin's service provider, for an application whose users are `U`.
#[derive(Debug)]
pub struct AdminServiceProvider<U>(PhantomData<fn() -> U>);

/// The admin's service provider, for an application whose users are `U`.
#[must_use]
pub const fn service_provider<U: AdminUser>() -> AdminServiceProvider<U> {
    AdminServiceProvider(PhantomData)
}

impl<U: AdminUser> ServiceProvider for AdminServiceProvider<U> {
    /// Roles and permissions are Spatie's. Its provider comes along, and runs once even when
    /// the application adds it too.
    fn providers(&self, providers: &mut Providers) {
        providers.add(spatie_permission::service_provider::<U, Role>());
    }

    fn config(&self, config: &mut Config, env: &Env) {
        config.discover(env!("CARGO_CRATE_NAME"), env);
    }

    fn register(&self, app: &mut Registrar) {
        let settings = app.config().section::<AdminConfig>().clone();
        let root = settings.root();

        let admin = app.admin();
        admin.capability(capability::ACCESS_ADMIN, "Enter the admin").roles([
            capability::EDITOR,
            capability::AUTHOR,
            capability::CONTRIBUTOR,
            capability::SUBSCRIBER,
        ]);
        admin.capability(capability::LIST_USERS, "See the list of users");
        admin.capability(capability::CREATE_USERS, "Add users");
        admin.capability(capability::EDIT_USERS, "Edit users");
        admin.capability(capability::DELETE_USERS, "Delete users");
        admin.capability(capability::PROMOTE_USERS, "Change users' roles");
        admin.capability(capability::MANAGE_ROLES, "Add, edit and delete roles");
        admin.capability(capability::LIST_PACKAGES, "See the installed packages");
        admin.menu("Dashboard", "").icon("dashboard").order(0);
        admin.resource(users::Users::<U>::new()).icon("users").order(70);
        admin.resource(roles::Roles).icon("groups").order(71);
        admin.resource(packages::Screen).icon("plugins").order(65);
        app.discover(env!("CARGO_CRATE_NAME"));
        app.views().namespace("admin", laravel::embed!("resources/views"));
        app.routing().assets("admin", laravel::embed!("dist"));
        // A path that isn't plain would be read as a route pattern. `boot` reports it, so no
        // route is registered under it here.
        if !settings.has_plain_path() {
            return;
        }
        app.routing().routes(move |route| {
            route.prefix(&root).middleware(http::stack::<U>()).group(|route| {
                route.get("/login", http::show_login);
                route.post("/login", http::login::<U>);
                route.post("/logout", http::logout::<U>);
                route.middleware(http::RequireAdmin).group(|route| {
                    route.get("/", http::dashboard);
                    route.get("/{resource}", list::index);
                    route.post("/{resource}", form::create);
                    route.post("/{resource}/bulk", list::bulk);
                    route.get("/{resource}/new", form::new);
                    route.get("/{resource}/{id}/edit", form::edit);
                    route.put("/{resource}/{id}/edit", form::update);
                });
            });
        });
    }

    async fn boot(&self, app: &Container) -> laravel::Result<()> {
        let settings = app.config().section::<AdminConfig>();
        if !settings.has_plain_path() {
            return Err(laravel::Error::msg(format!(
                "ADMIN_PATH is `{}`, but it must be a plain path such as `admin` or `site/admin`",
                settings.path
            )));
        }
        if let Some(problem) = app.resolve::<Admin>().await?.problems().into_iter().next() {
            return Err(laravel::Error::msg(problem));
        }

        Ok(())
    }
}
