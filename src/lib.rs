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
mod account;
mod behind;
mod belongings;
mod brand;
pub mod by_mail;
pub mod capability;
mod card;
pub mod code;
mod config;
pub mod confirm;
mod counted;
mod dashboard;
mod deletion;
mod extension;
mod first_admin;
mod form;
mod history;
mod html;
pub mod http;
mod install;
mod library;
mod list;
mod lock_file;
mod lost_password;
pub mod mail;
mod new_hash;
mod new_password;
mod on_site;
pub mod outside;
mod packages;
mod page;
pub mod profile;
mod quiet;
mod registry;
mod reset_link;
mod resource;
mod roles;
mod section;
mod set_password;
mod settings;
mod sign_in;
mod stays;
mod tables;
#[cfg(feature = "testing")]
pub mod testing;
mod texts;
mod tree;
mod unmade;
mod user;
mod users;
mod whose;

use std::marker::PhantomData;

use laravel::config::cache::{Cache, StoreConfig};
use laravel::config::session::{Driver, Session};
use laravel::config::{Config, Env};
use laravel::container::{Container, Registrar};
use laravel::foundation::{Providers, ServiceProvider};
use laravel::http::middleware::{LimitUploads, Timeout};
use laravel::http::{IntoMiddleware, MiddlewareGroup};
use spatie_permission::Role;

pub use access::{Access, authorize, look_in_turn};
pub use behind::{Made, NotKnown, change_within, made_within, silent_connections, transaction_within, tried_within};
pub use belongings::{Belongings, Given, Piece};
pub use capability::Capability;
pub use card::Press;
pub use code::has_passed_sign_in_step;
pub use config::{AdminConfig, LostPassword, time_zone};
pub use dashboard::DashboardBox;
pub use extension::{Boxes, Cells, Extension};
pub use form::takes_files;
pub use history::{AnyHistory, Autosaved, History, KeptBeside, Version, Versions, Which};
pub use html::{HtmlPiece, HtmlTag, ends_inside_a_tag, filter_html, read_html};
pub use install::{AlreadyThere, Existing, Installed, install, install_with};
pub use library::Library;
pub use on_site::{AnyOnSite, OnSite, SiteAddress};
pub use packages::Packages;
pub use page::{AdminPage, Framed, framed};
pub use registry::{Admin, MenuItem, RegistersAdmin, Unfit, UploadPlace};
pub use resource::{
    Action, Adds, Attachment, BulkAction, Column, Field, FieldKind, Filter, Invalid, ListQuery, Listing,
    MAX_LOOKUP_OPTIONS, MAX_PER_PAGE, Names, Notice, Place, PostStatus, Resource, Row, Size, Sort, Uploads, Values,
    View, fingerprint, kept_as_stored, say_saved, searched, seen, shown, stored_as_written,
};
pub use roles::role_choices;
pub use section::{About, Act, Answer, Asks, Button, Card, CardItem, Section};
pub use settings::{Group, SettingsScreen, When};
pub use sign_in::{Checked, Held, Person, Sending, SignInStep, Visit, Way, Ways};
pub use tables::begin_again;
pub use texts::{FoundText, Text, Texts, TextsHolding};
pub use tree::TreePage;
pub use unmade::{BeginAgain, Unmade};
pub use user::{AdminUser, EmailChangedByManager, IntegerKey, NewUser, UserChanges, UserColumn};
pub use users::who_can;

/// The framework, under a name the crate's macros can reach whatever the application calls it.
#[doc(hidden)]
pub use laravel as __laravel;

/// What [`packages!`] has the compiler run.
#[doc(hidden)]
pub mod __lock_file {
    pub use crate::lock_file::{Found, Kept, Unread, room};
}

laravel::db::migrations!(fn migrations = "database/migrations");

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
    /// Runs the application's own middleware on every admin route but the one that signs out,
    /// the sign-in page included. Signing out is answered in front of it, so that someone it
    /// turns away can still end their session.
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
        // Before anything the application's own code sets, which comes after this and stands.
        let nothing = config.section_mut::<AdminConfig>().close_what_is_set_to_nothing(env);
        config.set(nothing);
        // What the site set stays; the rest is the brand's. A brand that can't be read is
        // reported by `boot`, which can refuse to start.
        if let Ok(brand) = brand::Brand::shipped() {
            brand.fill(config.section_mut::<AdminConfig>());
        }
    }

    fn register(&self, app: &mut Registrar) {
        let settings = app.config().section::<AdminConfig>().clone();
        let root = settings.root();

        mail::write_the_log(app);
        let elsewhere = why_users_are_elsewhere::<U>(app.config());
        let is_beside = elsewhere.is_none();
        let admin = app.admin();
        admin.users_are_elsewhere(elsewhere);
        admin.mail_line(lost_password::LINE);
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
        app.migrations().add(migrations());
        app.events()
            .listen_at_dispatch(by_mail::goes_with::<U>)
            .listen(by_mail::goes_after::<U>)
            .listen(by_mail::was_reset::<U>);
        // The commands that have to know the application's user type.
        app.commands()
            .add::<first_admin::FirstAdmin<U>>()
            .add::<set_password::NewPassword<U>>();
        app.views().namespace("admin", laravel::embed!("resources/views"));
        app.routing().assets("admin", laravel::embed!("dist"));
        // A path that isn't plain would be read as a route pattern. `boot` reports it, so no
        // route is registered under it here.
        if !settings.has_plain_path() {
            return;
        }
        // One door for every stack: the cache store is asked by one asking at a time, and that it
        // keeps is remembered in one place.
        let counts = counts(app.config());
        let off = !is_beside || why_sessions_go_on(app.config()).is_some() || matches!(counts.kept, Kept::Nowhere);
        let steps = app.admin().steps();
        let (sections, screens, cards) = (app.admin().sections(), app.admin().screens(), app.admin().cards());
        let boxes = app.admin().boxes();
        let door = http::Door::new(
            off,
            counts.leaves.clone(),
            first_lines(app.config(), &settings, &counts, U::TWO_FACTOR_FIELD.is_some()),
            steps.clone(),
        );
        let stack = http::stack::<U>(&self.middleware, &door, steps.clone());
        // Signing out is answered in front of what the application gave the admin to ask of
        // everyone: someone its rule turns away, with a second factor not yet given or an
        // account that is suspended, must still be able to end the session it turns away.
        let leaving = http::leaving::<U>(off);
        let pages = app.admin().pages();
        let previewed = app.admin().previewed();
        let largest = app.admin().largest_upload();
        // With a sign-in page of the application's own, the admin has none: there is one way in.
        let own_sign_in = settings.login.is_none();
        let lost_password = settings.lost_password() == LostPassword::Own;
        app.routing().routes(move |route| {
            // No form of the admin's own has a file in it, and `form::NoFormsWithFiles`, in the
            // stack, refuses a form with files from its headers at every address that was not
            // made to take one. So nothing gets as far as this limit with such a form: the two
            // kinds of route that take files, the address for uploads below and a page made
            // with `takes_files`, each name a limit of their own, and the limit closest to a
            // route wins. It stays as a second layer: should a form with files ever reach a
            // handler here, the framework, which takes 16 MB of one unless told otherwise,
            // reads no more of it than a form's text needs.
            let form = http::FORM_WITH_FILES;
            route
                .prefix(&root)
                .middleware(leaving.clone())
                .middleware(form)
                .group(|route| {
                    route.post("/logout", http::logout::<U>);
                });
            // The site's own page, drawn as a preview, behind all that the admin's pages are behind but
            // what draws those: a site that draws its pages with Inertia brings its own.
            if !previewed.is_empty() {
                route
                    .prefix(&root)
                    .middleware(stack.clone())
                    .without_middleware::<http::AdminInertia<U>>()
                    .without_middleware::<http::EveryPage>()
                    .middleware(form)
                    .middleware(http::RequireAdmin)
                    .group(|route| {
                        for resource in previewed.all() {
                            on_site::route(route, &resource);
                        }
                    });
            }
            // What the Dashboard's boxes show, which the page asks for by itself.
            if !boxes.is_empty() {
                route
                    .prefix(&root)
                    .middleware(http::GivesNoSession::BehindAPage)
                    .middleware(stack.clone())
                    .middleware(form)
                    .middleware(http::RequireAdmin)
                    .group(|route| {
                        route.get(&format!("/{}", dashboard::AT), dashboard::boxes);
                    });
            }
            route
                .prefix(&root)
                .middleware(stack.clone())
                .middleware(form)
                .group(|route| {
                    if own_sign_in {
                        route.get("/login", http::show_login);
                        route
                            .post("/login", http::login::<U>)
                            .middleware(http::SMALL_FORM)
                            .middleware(http::OnItsOwnPage("login"));
                    }
                    // For someone who lost their password: for a guest, and for whoever is signed in
                    // here, as themselves or as somebody else.
                    if lost_password {
                        route.get("/login/lost-password", lost_password::show);
                        route
                            .post("/login/lost-password", lost_password::ask::<U>)
                            .middleware(http::SMALL_FORM)
                            .middleware(http::OnItsOwnPage(lost_password::PAGE));
                        route.get("/login/new-password", new_password::show);
                        route
                            .post("/login/new-password", new_password::set::<U>)
                            .middleware(Timeout::after(http::PAGE_TIME))
                            .middleware(http::SMALL_FORM)
                            .middleware(http::OnItsOwnPage(new_password::PAGE));
                        route
                            .post("/login/new-password/link", new_password::look_at::<U>)
                            .middleware(http::SMALL_FORM)
                            .middleware(http::OnItsOwnPage(new_password::PAGE));
                    }
                    // Where the step after the password asks for its code: also for an
                    // application with a sign-in page of its own, whose sessions the admin's
                    // door sends here. This runs once every package has registered.
                    if !steps.is_empty() {
                        route.get("/login/code", code::show::<U>);
                        route
                            .post("/login/code", code::check::<U>)
                            .middleware(http::SMALL_FORM)
                            .middleware(http::OnItsOwnPage(code::PAGE));
                        route
                            .post("/login/code/send", code::send::<U>)
                            .middleware(http::SMALL_FORM)
                            .middleware(http::OnItsOwnPage(code::PAGE));
                    }
                    // An address asked for by a method it isn't served by is the framework's to
                    // answer, with its bare `405`. Routes of the admin's own for every other method
                    // would take those addresses from an application that serves a page of its own
                    // there by another method, and its application would no longer start.
                    route.middleware(http::RequireAdmin).group(|route| {
                        route.get("/confirm", confirm::show);
                        route
                            .post("/confirm", confirm::confirm::<U>)
                            .middleware(http::OnItsOwnPage("confirm"))
                            .middleware(http::SMALL_FORM);
                        route.get("/profile", profile::show::<U>);
                        // A change is made while whoever asked can be told, so each page that makes one says how
                        // long that is, whatever the application gives its own pages.
                        let page = || Timeout::after(http::PAGE_TIME);
                        route
                            .put("/profile", profile::update::<U>)
                            .middleware(page())
                            .middleware(http::SMALL_FORM);
                        // What packages add: boxes on the Dashboard, a section's buttons, and settings screens.
                        if boxes.is_empty() {
                            route.get("/", http::dashboard);
                        } else {
                            route.get("/", dashboard::show);
                            route
                                .post(&format!("/{}/{{box}}", dashboard::AT), dashboard::press::<U>)
                                .middleware(page())
                                .middleware(http::SMALL_FORM);
                        }
                        if !sections.is_empty() {
                            route
                                .post("/profile/sections/{section}/{action}", section::act_own::<U>)
                                .middleware(page())
                                .middleware(http::SMALL_FORM);
                            route
                                .post("/users/{id}/sections/{section}/{action}", section::act_managed::<U>)
                                .middleware(page())
                                .middleware(http::SMALL_FORM);
                        }
                        if !screens.is_empty() {
                            route.get("/settings/{slug}", settings::show);
                            route.put("/settings/{slug}", settings::update::<U>).middleware(page());
                        }
                        page::routes::<U>(route, &cards.all());
                        // The application's own pages, behind all that the admin's are behind.
                        pages.register(route);
                        // Before a resource's own addresses, which these look like.
                        deletion::routes::<U>(route);
                        route.get("/{resource}", list::index);
                        route.post("/{resource}", form::create::<U>).middleware(page());
                        route
                            .post("/{resource}/bulk", list::bulk::<U>)
                            .middleware(page())
                            .middleware(http::BULK_FORM);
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
                        route.put("/{resource}/{id}/edit", form::update::<U>).middleware(page());
                        // A record that is looked at and not changed, and the buttons of a card.
                        route.get("/{resource}/{id}/card", card::show);
                        route
                            .post("/{resource}/{id}/card", card::press_on_record::<U>)
                            .middleware(page())
                            .middleware(http::SMALL_FORM);
                        route
                            .post("/{resource}/card", card::press_on_list::<U>)
                            .middleware(page())
                            .middleware(http::SMALL_FORM);
                        // The earlier versions of a record, and a form that is kept before it is saved.
                        route.get("/{resource}/{id}/revisions", history::screen);
                        route.get("/{resource}/{id}/revisions/{version}", history::version);
                        route
                            .post("/{resource}/{id}/revisions/{version}/restore", history::restore::<U>)
                            .middleware(page())
                            .middleware(http::SMALL_FORM);
                        route
                            .post("/{resource}/{id}/autosave", history::autosave)
                            .middleware(page());
                        route
                            .post("/{resource}/autosave", history::autosave_new)
                            .middleware(page());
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
        // A switch the environment set to nothing was read as its closed side: said here, where
        // there is a log to say it in.
        if let Some(nothing) = app.config().get::<config::SetToNothing>() {
            for said in settings.said_of(nothing) {
                tracing::warn!("{said}");
            }
        }
        if !settings.has_plain_path() {
            return Err(laravel::Error::msg(format!(
                "ADMIN_PATH is `{}`, but it must be a plain path such as `admin` or `site/admin`, and its first \
                 segment none that the framework serves addresses of its own under: {}. The admin's own files \
                 are served under `vendor`.",
                settings.path,
                config::RESERVED.map(|reserved| format!("`{reserved}`")).join(", ")
            )));
        }
        if !settings.has_plain_login() {
            return Err(laravel::Error::msg(format!(
                "ADMIN_LOGIN is `{}`, but it must be a plain path on this site such as `/login`",
                settings.login.as_deref().unwrap_or_default()
            )));
        }
        if !settings.has_plain_lost_password() {
            return Err(laravel::Error::msg(format!(
                "ADMIN_LOST_PASSWORD is `{}`, but it must be `true` for the admin's own pages, `false` for none, or \
                 the application's own page: a plain path on this site that isn't the admin's, such as \
                 `/forgot-password`, or an address that starts with `https://`",
                settings.lost_password.as_deref().unwrap_or_default()
            )));
        }
        if settings.zone().is_none() {
            return Err(laravel::Error::msg(format!(
                "ADMIN_TIMEZONE is `{}`, which is no time zone's name. Name one from the time zone database, such as \
                 `Europe/Rome`, or leave it unset for UTC.",
                settings.timezone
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
        outside::networks_in(&settings.networks_inside).map_err(laravel::Error::msg)?;
        if !settings.has_login_outside() {
            return Err(laravel::Error::msg(format!(
                "ADMIN_LOGIN is `{}`, a path inside the admin. With ADMIN_LOGIN set the admin has no sign-in page \
                 of its own, so a guest would be sent round in a circle. Name the application's sign-in page, or \
                 leave ADMIN_LOGIN unset to use the admin's.",
                settings.login.as_deref().unwrap_or_default()
            )));
        }
        // Signing out has to end the session. One in a cookie can't be ended: a copy of the
        // cookie keeps working until it expires or the password changes. One in a file comes back:
        // the framework writes the file at the end of a request, whether or not it was taken away
        // meanwhile. On such sessions the admin answers nothing ([`http::stack`]). It can't refuse to start instead: the framework
        // boots every provider before it knows which command was asked for, so a refusal here
        // stops `key:generate` and `migrate` too, on the driver a new application starts with.
        if let Some(why) = why_sessions_go_on(app.config()) {
            tracing::error!(
                "The admin is switched off: it answers `503` at every address it serves. It needs sessions that \
                 signing out can end, and {why}"
            );
        }
        // The tries at a password are counted in the application's cache store, and so are the
        // lines the admin holds to a few a minute. A store the settings themselves call one that keeps nothing is said here, at every
        // start. What a store does that the settings call a keeping one is asked of the store,
        // by the first request ([`http::Door`]).
        let counts = counts(app.config());
        if matches!(counts.kept, Kept::Nowhere) {
            tracing::error!(
                "The admin is switched off: it answers `503` at every address it serves. It counts the tries at a \
                 password in the application's cache store, the one CACHE_STORE names: {} a store that keeps \
                 nothing, or one of a kind the admin doesn't know, so any number of wrong passwords would be \
                 looked at. Set CACHE_STORE to a store that keeps what it is given, such as `database`.",
                counts.named()
            );
        }
        let admin = app.resolve::<Admin>().await?;
        if let Some(why) = admin.why_users_are_elsewhere() {
            tracing::error!("The admin is switched off: it answers `503` at every address it serves. {why}");
        }
        if let Some(problem) = admin.problems().into_iter().next() {
            return Err(laravel::Error::msg(problem));
        }

        Ok(())
    }
}

/// What becomes of what the admin counts in a cache store, from the best to the worst.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kept {
    /// It is kept in a store that outlives a process and that every copy can share.
    Shared,
    /// It is kept by a driver of the application's own, which the settings say nothing of:
    /// in a store every copy shares, or in each process's memory.
    TheDriverKnows,
    /// It is kept in the memory of each process.
    EachCopy,
    /// It is kept nowhere: the store keeps nothing, so every count stays at nothing.
    Nowhere,
}

/// Where the application's default cache store keeps what the admin counts, by its settings.
struct Counts {
    /// The worst that any store behind the default one does.
    kept: Kept,
    /// Whether the default store is a list of stores tried in turn.
    listed: bool,
    /// The stores behind such a list, however deep a list in a list goes: each may come to
    /// hold the counts while the ones before it are down, so each is asked what it keeps.
    leaves: Vec<String>,
    /// The stores among them all that a driver of the application's own keeps.
    own: Vec<String>,
}

impl Counts {
    /// How a line names the store: the one CACHE_STORE names, or one of its list.
    const fn named(&self) -> &'static str {
        if self.listed {
            "a list of stores tried in turn, and one of them is"
        } else {
            "it is"
        }
    }
}

/// Asks the framework's own settings which store its rate limiter counts in, the default one,
/// and what the settings say that store does with a count.
///
/// The settings say two things for sure: a store of the kind that keeps nothing keeps nothing,
/// and a store in a process's memory is that process's own. What a store of any other kind
/// does they can't say, because an application may put a driver of its own under any name: the
/// store itself is asked that, when the first request arrives ([`http::Door`]). Whether every
/// copy shares a store no asking can tell, so a store the settings give to a driver of the
/// application's own is said by name ([`first_lines`]).
///
/// A list of stores tried in turn counts in whichever of them answers, so it is as good as the
/// worst of them, however deep a list in a list goes: while the stores before a store that
/// keeps nothing are down, nothing is counted, and whoever wants a password guessed can wait
/// for that or bring it about.
fn counts(config: &Config) -> Counts {
    let cache = config.section::<Cache>();
    let listed = matches!(cache.stores.get(&cache.default), Some(StoreConfig::Failover(_)));
    let mut leaves = Vec::new();
    let kept = judged(cache, &cache.default, &mut Vec::new(), &mut leaves);
    let own = leaves
        .iter()
        .filter(|name| matches!(cache.stores.get(*name), Some(StoreConfig::Custom(_))))
        .cloned()
        .collect();
    if !listed {
        // The default store is asked itself: nothing stands behind it.
        leaves.clear();
    }

    Counts {
        kept,
        listed,
        leaves,
        own,
    }
}

/// What the settings say the store `name` does with a count. `above` holds the lists this one
/// was reached through: the framework refuses a list that leads back to itself, and should
/// that ever get here it is a store that keeps nothing. `leaves` gathers the stores that are
/// no lists.
fn judged<'a>(cache: &'a Cache, name: &'a str, above: &mut Vec<&'a str>, leaves: &mut Vec<String>) -> Kept {
    let leaf = |leaves: &mut Vec<String>| {
        if !leaves.iter().any(|known| known == name) {
            leaves.push(name.to_owned());
        }
    };
    match cache.stores.get(name) {
        Some(StoreConfig::Database(_) | StoreConfig::Redis(_)) => {
            leaf(leaves);
            Kept::Shared
        }
        Some(StoreConfig::Custom(_)) => {
            leaf(leaves);
            Kept::TheDriverKnows
        }
        Some(StoreConfig::Memory) => {
            leaf(leaves);
            Kept::EachCopy
        }
        Some(StoreConfig::Failover(list)) if !above.contains(&name) => {
            above.push(name);
            let worst = list
                .stores
                .iter()
                .map(|member| judged(cache, member, above, leaves))
                .max()
                // A list of no stores has nowhere to keep anything.
                .unwrap_or(Kept::Nowhere);
            above.pop();
            worst
        }
        // A store that keeps nothing, a name no store has, a list that leads back to itself; and
        // a kind of store a later framework adds, which this version can't read: the safe side.
        Some(StoreConfig::Discard | StoreConfig::Failover(_) | _) | None => Kept::Nowhere,
    }
}

/// Whether `url` is the address of a site that people reach from other machines.
fn leads_here(url: &str) -> bool {
    let Ok(url) = url::Url::parse(url) else {
        return false;
    };

    matches!(url.scheme(), "http" | "https")
        && match url.host() {
            Some(url::Host::Domain(name)) => name != "localhost" && !name.ends_with(".localhost"),
            Some(url::Host::Ipv4(address)) => !address.is_loopback() && !address.is_unspecified(),
            Some(url::Host::Ipv6(address)) => !address.is_loopback() && !address.is_unspecified(),
            None => false,
        }
}

/// What a process that serves says once, when the first request to the admin arrives: what an
/// operator should know about the setup the admin runs on, and can still be served on. `two_factor`
/// is whether the application's users can have the framework's own two-factor sign-in on.
fn first_lines(config: &Config, settings: &AdminConfig, counts: &Counts, two_factor: bool) -> Vec<http::Said> {
    use http::Said::{Info, PasswordAlone, Warn};

    let mut lines = Vec::new();
    match &config.section::<Session>().driver {
        // Only with the application's word that it accepts them: without it the admin is off.
        Driver::Cookie => lines.push(Warn(
            "The admin runs on cookie sessions, as ADMIN_COOKIE_SESSIONS allows: a copied session cookie keeps \
             working after sign-out, and for what is left of the fifteen minutes it also counts as having typed \
             the password that the Users and Roles screens ask for."
                .to_owned(),
        )),
        // Sessions in a process's own memory end at sign-out as they should, and are each
        // copy's own, as the counts are on such a store: said the same way.
        Driver::Memory => lines.push(Warn(
            "The admin's sessions are kept by each copy of the application for itself: SESSION_DRIVER is \
             `memory`. Where more than one copy runs, someone signed in at one copy is a guest at the next, \
             and a copy that starts again has signed everyone out. Set SESSION_DRIVER to a store every copy \
             shares, such as `database`."
                .to_owned(),
        )),
        Driver::Custom(driver) => lines.push(Warn(format!(
            "The admin can't tell whether signing out ends a session here: SESSION_DRIVER is `{driver}`, a \
             driver of the application's own. The admin takes it for one that forgets a session when it is \
             told to. If it doesn't, a copy of a session's cookie keeps working after sign-out."
        ))),
        _ => {}
    }
    // Which sign-in is on, with the setting as it was read. The admin's own page signs people
    // in to the whole site on a password alone, and nothing an application gives the admin as
    // middleware stands in front of that: an application whose own sign-in asks more has to
    // know that this is a second one. So it is a warning, and the other is not.
    lines.push(match &settings.login {
        None => PasswordAlone(format!(
            "Admin: people sign in at the admin's own page, `{}`, {}, and that \
             signs them in to the whole site. A package can add a step after the password. An application whose \
             own sign-in asks more than a password (a second factor, a confirmed address) or turns some accounts \
             away sets ADMIN_LOGIN to that page, such as ADMIN_LOGIN=/login; the admin then has no sign-in page \
             of its own.",
            settings.sign_in(),
            if two_factor {
                "with a password, and with a code after it only where they turned on the framework's two-factor \
                 sign-in"
            } else {
                "with a password and nothing else"
            }
        )),
        Some(login) => Info(format!(
            "Admin: people sign in at the application's own page, `{login}`, as ADMIN_LOGIN says. The admin \
             has no sign-in page of its own."
        )),
    });
    // The links the admin mails to people who lost their password lead to the application's own
    // address, and never to the one a request claims.
    if settings.lost_password() == LostPassword::Own && config.app.env.is_production() && !leads_here(&config.app.url) {
        lines.push(Warn(format!(
            "The links that the admin mails to people who lost their password lead to the address APP_URL names, \
             and that is `{}`, where nobody but this machine finds this site. Set APP_URL to the site's own \
             address, such as `https://example.com`.",
            config.app.url
        )));
    }
    // The tries at a password are counted in the application's cache store, and so are the
    // lines the admin holds to a few a minute.
    match counts.kept {
        Kept::EachCopy => lines.push(Warn(format!(
            "The admin's counts are kept by each copy of the application for itself: they live in the store \
             CACHE_STORE names, and {} a store in the process's own memory. Where more than one copy runs, \
             each gives a client its own five tries a minute at a password, and a copy that starts again has \
             forgotten them. Set CACHE_STORE to a store every copy shares, such as `database`.",
            counts.named()
        ))),
        // Whether a store is shared can't be asked of it: a value read back from a process's
        // own memory and one read back from a server every copy shares look the same. So the
        // admin says what it can't know, by the store's name, and serves.
        Kept::TheDriverKnows => {
            let own: Vec<String> = counts.own.iter().map(|name| format!("`{name}`")).collect();
            lines.push(Warn(format!(
                "The admin can't tell whether every copy of the application shares its counts. They live in the \
                 store CACHE_STORE names: it is {} a driver of the application's own keeps. Each copy counts for \
                 itself unless this store is one every copy shares: where the driver keeps what it is given in the \
                 process's own memory and more than one copy runs, each gives a client its own five tries a minute \
                 at a password, and a copy that starts again has forgotten them.",
                if counts.listed {
                    format!("a list of stores tried in turn, and of them {}", own.join(", "))
                } else {
                    format!("{}, which", own.join(", "))
                }
            )));
        }
        Kept::Shared | Kept::Nowhere => {}
    }

    lines
}

/// Why the admin can't be served with the users where they are, and what to do, or `None` where they are on the
/// application's own connection, whether the model names that or none.
///
/// It goes by the name. Two connections that lead to one database are two transactions all the same: what one of them holds
/// the other waits for, and what one undoes the other has kept.
fn why_users_are_elsewhere<U: AdminUser>(config: &Config) -> Option<String> {
    let own = config.database.default.as_str();
    let theirs = U::META.connection.filter(|theirs| *theirs != own)?;

    Some(format!(
        "It needs the users on the application's own database connection, `{own}`, and the user model `{}` names another, \
         `{theirs}`. The admin makes each change of a user, a role or a password in one transaction, which is open on one \
         connection alone, also where both lead to the same database. Take `connection = \"{theirs}\"` off the model. Where \
         the users' table isn't in the database of `{own}` yet, move it there first.",
        std::any::type_name::<U>()
    ))
}

/// Why signing out doesn't end the sessions the application is set up with, and what to do, or `None` where it does. The
/// admin is served on any others, and on cookie sessions once the application has said that it accepts them.
fn why_sessions_go_on(config: &Config) -> Option<&'static str> {
    match config.section::<Session>().driver {
        Driver::Cookie if !config.section::<AdminConfig>().cookie_sessions => Some(
            "SESSION_DRIVER is `cookie`, the framework's default: a copy of the cookie outlives the sign-out. Set \
             SESSION_DRIVER to `database` or `redis`. To run on cookie sessions anyway, and accept that, set \
             ADMIN_COOKIE_SESSIONS=true.",
        ),
        Driver::File => Some(
            "SESSION_DRIVER is `file`: a page that is on its way while its reader signs out writes the session's file \
             again. Set SESSION_DRIVER to `redis`, or to `database`. That one keeps them in the table `sessions`: where \
             there is none yet, add a migration of one line, `laravel::session::table!();`, and run `migrate` first. \
             Everybody signs in once more.",
        ),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use laravel::prelude::*;

    /// An application with nothing in it, for a test of something that is counted for the connection it runs under.
    pub(crate) fn application() -> Application {
        Application::configure()
            .for_testing(env!("CARGO_MANIFEST_DIR"))
            .create()
    }
}
