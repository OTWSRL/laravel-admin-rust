//! The admin's routes: signing in and out, the dashboard, and the middleware in front of them.

use std::marker::PhantomData;

use laravel::auth::Auth;
use laravel::cookie::EncryptCookies;
use laravel::hash::Password;
use laravel::http::middleware::PreventRequestForgery;
use laravel::http::{Middleware, MiddlewareGroup, Next};
use laravel::inertia::{self, Inertia, Page, Props, RootPage, props};
use laravel::prelude::*;
use laravel::rate_limit::Limit;
use laravel::session::StartSession;
use laravel::view::Html;

use crate::access::{Access, LoadAccess};
use crate::capability::ACCESS_ADMIN;
use crate::config::AdminConfig;
use crate::registry::{Admin, MenuItem};
use crate::resource::Notice;
use crate::user::AdminUser;

/// The session key of the admin page a guest asked for before signing in.
const INTENDED: &str = "admin.intended";

/// The session key of the message the next admin page shows.
pub(crate) const NOTICE: &str = "admin.notice";

pub(crate) fn settings() -> AdminConfig {
    laravel::config().section::<AdminConfig>().clone()
}

/// The middleware every admin route runs: the `web` group's own, then the admin's Inertia.
///
/// The admin's routes sit outside the `web` group. An application that runs its own Inertia
/// middleware there would otherwise judge the admin's visits by its own asset version and answer
/// each one with a reload.
pub(crate) fn stack<U: AdminUser>() -> MiddlewareGroup {
    MiddlewareGroup::new()
        .with(EncryptCookies::default())
        .with(StartSession)
        .with(PreventRequestForgery::default())
        // Read once, here, so the pages' shared values and every check below see one answer.
        .with(LoadAccess::<U>::new())
        .with(inertia::middleware(AdminInertia::<U>(PhantomData)))
}

/// What every admin page receives.
#[derive(serde::Serialize)]
struct Shared {
    name: String,
    root: String,
    menu: Vec<MenuItem>,
    user: Option<SharedUser>,
    notice: Option<Notice>,
}

#[derive(serde::Serialize)]
struct SharedUser {
    name: String,
}

/// The admin's own Inertia setup: its root view, its bundle's version, and what every page gets.
struct AdminInertia<U>(PhantomData<fn() -> U>);

impl<U: AdminUser> inertia::Middleware for AdminInertia<U> {
    fn root_view(&self, page: &RootPage<'_>) -> laravel::Result<Html> {
        page.view("admin::app").render()
    }

    /// The bundle's address carries a hash of its content, so a new bundle is a new version.
    fn version(&self) -> Option<String> {
        Some(laravel::url::vendor_asset("admin", "app.js"))
    }

    async fn share(&self, request: &Request) -> laravel::Result<Props> {
        let settings = settings();
        // A guest, or a user who may not enter, learns the admin's name and nothing else.
        let user = match Access::of(request) {
            Some(access) if access.can(ACCESS_ADMIN).await? => Some(access),
            _ => None,
        };
        let mut menu = Vec::new();
        if let Some(access) = &user {
            for item in laravel::resolve::<Admin>().await?.menu_items() {
                if access.can(&item.capability).await? {
                    menu.push(item);
                }
            }
        }
        let notice = match (&user, request.session()) {
            (Some(_), Ok(session)) => session.get::<Notice>(NOTICE),
            _ => None,
        };

        Ok(props! {
            admin => Shared {
                name: settings.name.clone(),
                root: settings.root(),
                menu,
                user: user.map(|access| SharedUser {
                    name: access.user_name().to_owned(),
                }),
                notice,
            },
        })
    }

    fn error_page(&self) -> Option<&str> {
        Some("Error")
    }
}

/// Lets through only a signed-in user who holds the capability to enter the admin. A guest
/// goes to the admin's sign-in page, and a signed-in user without it gets a `403`.
pub(crate) struct RequireAdmin;

impl Middleware for RequireAdmin {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        let Some(access) = Access::of(&request) else {
            return guest(&request);
        };
        if !access.can(ACCESS_ADMIN).await? {
            laravel::abort!(403);
        }

        Ok(next.run(request).await)
    }
}

fn guest(request: &Request) -> laravel::Result<Response> {
    if request.expects_json() {
        laravel::abort!(401);
    }
    if *request.method() == laravel::http::Method::GET
        && let Ok(session) = request.session()
    {
        session.put(INTENDED, request.path());
    }

    Ok(Redirect::to(settings().url("login")).into_response())
}

/// Whether `path` is a page of the admin, and so a safe place to send a user who signed in.
fn inside_admin(path: &str, settings: &AdminConfig) -> bool {
    let root = settings.root();
    let inside = path == root || path.strip_prefix(&root).is_some_and(|rest| rest.starts_with('/'));

    inside && !path.contains("//") && !path.contains('\\') && !path.contains("..")
}

/// The sign-in form.
#[laravel::input]
#[validate(anyone)]
pub struct Login {
    #[transform(lowercase)]
    #[validate(required, email)]
    email: String,
    #[validate(required)]
    password: Password,
    #[serde(default)]
    remember: bool,
}

/// `GET {admin}/login`: the sign-in page. A user who may already enter goes to the dashboard.
pub async fn show_login(request: Request) -> laravel::Result<Response> {
    if let Some(access) = Access::of(&request)
        && access.can(ACCESS_ADMIN).await?
    {
        return Ok(Redirect::to(settings().root()).into_response());
    }

    Ok(inertia::render("Login", ()).into_response())
}

/// `POST {admin}/login`: signs the user in through the application's session guard, at most five
/// tries a minute for each email address and client address.
pub async fn login<U: AdminUser>(auth: Auth<U>, session: Session, form: Valid<Login>) -> laravel::Result<Redirect> {
    auth.attempt(&form.email, &form.password)
        .remember(form.remember)
        .throttle(Limit::per_minute(5))
        .await?;

    let settings = settings();
    let intended = session
        .pull::<String>(INTENDED)
        .filter(|path| inside_admin(path, &settings));

    Ok(Redirect::to(intended.unwrap_or_else(|| settings.root())))
}

/// `POST {admin}/logout`: signs the user out, of the site as well, since they share a session.
pub async fn logout<U: AdminUser>(auth: Auth<U>, inertia: Inertia) -> laravel::Result<Redirect> {
    auth.logout().await?;
    inertia.clear_history();

    Ok(Redirect::to(settings().url("login")))
}

/// `GET {admin}`: the dashboard.
pub async fn dashboard() -> Page {
    inertia::render("Dashboard", ())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> AdminConfig {
        AdminConfig {
            path: "admin".to_owned(),
            name: "Test".to_owned(),
        }
    }

    #[test]
    fn only_admin_paths_are_safe_to_return_to() {
        let settings = settings();
        for inside in ["/admin", "/admin/users", "/admin/users/7/edit"] {
            assert!(inside_admin(inside, &settings), "{inside}");
        }
        for outside in [
            "/",
            "/administrator",
            "//evil.example",
            "/admin//evil.example",
            "https://evil.example/admin",
            "/admin/../x",
            "/admin\\x",
            "",
        ] {
            assert!(!inside_admin(outside, &settings), "{outside}");
        }
    }
}
