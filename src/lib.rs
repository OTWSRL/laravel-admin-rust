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
mod brand;
pub mod capability;
mod config;
pub mod confirm;
mod form;
mod html;
pub mod http;
mod install;
mod list;
mod packages;
pub mod profile;
mod registry;
mod resource;
mod roles;
mod user;
mod users;

use std::marker::PhantomData;

use laravel::config::session::{Driver, Session};
use laravel::config::{Config, Env};
use laravel::container::{Container, Registrar};
use laravel::foundation::{Providers, ServiceProvider};
use laravel::http::middleware::{LimitUploads, Timeout};
use laravel::http::{IntoMiddleware, MiddlewareGroup};
use spatie_permission::Role;

pub use access::{Access, authorize};
pub use capability::Capability;
pub use config::AdminConfig;
pub use form::takes_files;
pub use html::filter_html;
pub use install::{AlreadyThere, Existing, Installed, install, install_with};
pub use packages::Packages;
pub use registry::{Admin, MenuItem, RegistersAdmin, Unfit, UploadPlace};
pub use resource::{
    Action, Attachment, BulkAction, Column, Field, FieldKind, Filter, Invalid, ListQuery, Listing, MAX_PER_PAGE,
    Notice, Place, PostStatus, Resource, Row, Size, Sort, Uploads, Values, View, fingerprint, seen, shown,
};
pub use user::{AdminUser, NewUser, UserChanges, UserColumn};

/// The framework, under a name the crate's macros can reach whatever the application calls it.
#[doc(hidden)]
pub use laravel as __laravel;

/// The admin's service provider, for an application whose users are `U`.
pub struct AdminServiceProvider<U> {
    middleware: MiddlewareGroup,
    user: PhantomData<fn() -> U>,
}

impl<U> std::fmt::Debug for AdminServiceProvider<U> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AdminServiceProvider")
            .field("middleware", &self.middleware.names().collect::<Vec<_>>())
            .finish()
    }
}

/// The admin's service provider, for an application whose users are `U`.
#[must_use]
pub fn service_provider<U: AdminUser>() -> AdminServiceProvider<U> {
    AdminServiceProvider {
        middleware: MiddlewareGroup::new(),
        user: PhantomData,
    }
}

impl<U> AdminServiceProvider<U> {
    /// Runs the application's own middleware on every admin route, the sign-in page included.
    ///
    /// The admin's routes sit outside the `web` group, so nothing added to `web` runs for them.
    /// Whatever the application asks of its own pages and wants asked of the admin goes here: a
    /// second factor, a list of allowed addresses, a check for suspended accounts. It runs after
    /// the session has started and before the admin reads who is signed in.
    ///
    /// ```ignore
    /// providers.add(otwdesign_admin::service_provider::<User>().middleware(RequireSecondFactor));
    /// ```
    #[must_use]
    pub fn middleware(mut self, middleware: impl IntoMiddleware) -> Self {
        self.middleware.append(middleware);
        self
    }
}

impl<U: AdminUser> ServiceProvider for AdminServiceProvider<U> {
    /// Roles and permissions are Spatie's. Its provider comes along, and runs once even when
    /// the application adds it too.
    fn providers(&self, providers: &mut Providers) {
        providers.add(spatie_permission::service_provider::<U, Role>());
    }

    fn config(&self, config: &mut Config, env: &Env) {
        config.discover(env!("CARGO_CRATE_NAME"), env);
        // What the site set stays; the rest is the brand's. A brand that can't be read is
        // reported by `boot`, which can refuse to start.
        if let Ok(brand) = brand::Brand::shipped() {
            brand.fill(config.section_mut::<AdminConfig>());
        }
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
        admin
            .capability(capability::UNFILTERED_HTML, "Save any HTML, scripts included")
            .roles([capability::EDITOR]);
        admin.menu("Dashboard", "").icon("dashboard").order(0);
        admin.resource(users::Users::<U>::new()).icon("users").order(70);
        admin.resource(roles::Roles::<U>::new()).icon("groups").order(71);
        admin.resource(packages::Screen).icon("plugins").order(65);
        app.discover(env!("CARGO_CRATE_NAME"));
        app.views().namespace("admin", laravel::embed!("resources/views"));
        app.routing().assets("admin", laravel::embed!("dist"));
        // A path that isn't plain would be read as a route pattern. `boot` reports it, so no
        // route is registered under it here.
        if !settings.has_plain_path() {
            return;
        }
        let stack = http::stack::<U>(&self.middleware);
        let pages = app.admin().pages();
        let largest = app.admin().largest_upload();
        // With a sign-in page of the application's own, the admin has none: there is one way in.
        let own_sign_in = settings.login.is_none();
        app.routing().routes(move |route| {
            // No form of the admin's own has a file in it, and `form::NoFormsWithFiles`, in the
            // stack, refuses a form with files from its headers at every address that was not
            // made to take one. So nothing gets as far as this limit with such a form: the two
            // kinds of route that take files, the address for uploads below and a page made
            // with `takes_files`, each name a limit of their own, and the limit closest to a
            // route wins. It stays as a second layer: should a form with files ever reach a
            // handler here, the framework, which takes 16 MB of one unless told otherwise,
            // reads no more of it than a form's text needs.
            let form = LimitUploads::bytes(registry::Largest::FORM);
            route
                .prefix(&root)
                .middleware(stack.clone())
                .middleware(form)
                .group(|route| {
                    if own_sign_in {
                        route.get("/login", http::show_login);
                        route.post("/login", http::login::<U>);
                    }
                    route.post("/logout", http::logout::<U>);
                    // An address asked for by a method it isn't served by is the framework's to
                    // answer, with its bare `405`. Routes of the admin's own for every other method
                    // would take those addresses from an application that serves a page of its own
                    // there by another method, and its application would no longer start.
                    route.middleware(http::RequireAdmin).group(|route| {
                        route.get("/", http::dashboard);
                        route.get("/confirm", confirm::show);
                        route.post("/confirm", confirm::confirm::<U>);
                        route.get("/profile", profile::show::<U>);
                        route.put("/profile", profile::update::<U>);
                        // The application's own pages, behind all that the admin's are behind.
                        pages.register(route);
                        route.get("/{resource}", list::index);
                        route.post("/{resource}", form::create);
                        route.post("/{resource}/bulk", list::bulk);
                        route.get("/{resource}/pick", list::pick);
                        // One address shape for every resource's uploads, and one limit on it,
                        // the largest any resource takes: the framework answers a length that is
                        // declared over a route's limit before any middleware, to anyone, and a
                        // limit for each resource would tell a stranger which resources take
                        // uploads and how large. What is read is another matter: `MayUpload`
                        // lets a body be read only for someone who may add to the resource, and
                        // then only up to what that resource takes. An upload may take longer
                        // to arrive than a page takes to answer. It is the one route of the
                        // admin's own that takes a form with files, and says so.
                        route
                            .post("/{resource}/upload", form::upload::<U>)
                            .without_middleware::<form::NoFormsWithFiles>()
                            .middleware(LimitUploads::bytes(largest.room()))
                            .middleware(Timeout::after(form::UPLOAD_TIME))
                            .middleware(form::MayUpload);
                        route.get("/{resource}/new", form::new);
                        route.get("/{resource}/{id}/edit", form::edit);
                        route.put("/{resource}/{id}/edit", form::update);
                        // A page under the admin that isn't there is answered through the admin's
                        // middleware too, not by the framework's bare `404`.
                        route.fallback(http::unknown);
                    });
                });
        });
    }

    async fn boot(&self, app: &Container) -> laravel::Result<()> {
        brand::Brand::shipped()?;
        let settings = app.config().section::<AdminConfig>();
        if !settings.has_plain_path() {
            return Err(laravel::Error::msg(format!(
                "ADMIN_PATH is `{}`, but it must be a plain path such as `admin` or `site/admin`, and not under \
                 `vendor`, where the admin's own files are served",
                settings.path
            )));
        }
        if !settings.has_plain_login() {
            return Err(laravel::Error::msg(format!(
                "ADMIN_LOGIN is `{}`, but it must be a plain path on this site such as `/login`",
                settings.login.as_deref().unwrap_or_default()
            )));
        }
        if !settings.has_pictures_here() {
            return Err(laravel::Error::msg(
                "ADMIN_LOGO and ADMIN_ICON each name a file this site serves, by its path, such as \
                 `/images/logo.svg`: letters, digits, `-`, `_` and `.` between single slashes, and no address of \
                 another site",
            ));
        }
        if !settings.has_plain_color() {
            return Err(laravel::Error::msg(format!(
                "ADMIN_COLOR is `{}`, but it must be a colour written as `#` and six hexadecimal digits, such as \
                 `#3858e9`",
                settings.color.as_deref().unwrap_or_default()
            )));
        }
        if !settings.has_plain_footer() {
            return Err(laravel::Error::msg(
                "ADMIN_FOOTER must be one line of text, of two hundred characters at most",
            ));
        }
        if settings.uploads_at_once().is_none() {
            return Err(laravel::Error::msg(format!(
                "ADMIN_UPLOADS_AT_ONCE is `{}`, but it must be a whole number from 1 up, written in digits, such \
                 as `4`: how many uploads may be on their way at once in one copy of the application",
                settings.uploads_at_once
            )));
        }
        if !settings.has_login_outside() {
            return Err(laravel::Error::msg(format!(
                "ADMIN_LOGIN is `{}`, a path inside the admin. With ADMIN_LOGIN set the admin has no sign-in page \
                 of its own, so a guest would be sent round in a circle. Name the application's sign-in page, or \
                 leave ADMIN_LOGIN unset to use the admin's.",
                settings.login.as_deref().unwrap_or_default()
            )));
        }
        // Signing out has to end the session, and a cookie session can't be ended: a copy of the
        // cookie keeps working until it expires or the password changes.
        if app.config().section::<Session>().driver == Driver::Cookie {
            if !settings.cookie_sessions {
                return Err(laravel::Error::msg(
                    "The admin needs sessions that signing out can end, and SESSION_DRIVER is `cookie`, the \
                     framework's default. Set SESSION_DRIVER to `database`, `redis` or `file`. To run on cookie \
                     sessions anyway, and accept that a copied cookie outlives sign-out, set \
                     ADMIN_COOKIE_SESSIONS=true.",
                ));
            }
            tracing::warn!(
                "The admin runs on cookie sessions, as ADMIN_COOKIE_SESSIONS allows: a copied session cookie keeps \
                 working after sign-out."
            );
        }
        if let Some(problem) = app.resolve::<Admin>().await?.problems().into_iter().next() {
            return Err(laravel::Error::msg(problem));
        }

        Ok(())
    }
}
