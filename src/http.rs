//! The admin's routes: signing in and out, the dashboard, and the middleware in front of them.

use std::marker::PhantomData;
use std::net::IpAddr;

use laravel::auth::Auth;
use laravel::cookie::EncryptCookies;
use laravel::db;
use laravel::hash::Password;
use laravel::http::header::{self, HeaderValue};
use laravel::http::middleware::PreventRequestForgery;
use laravel::http::{Middleware, MiddlewareGroup, Next};
use laravel::inertia::{self, Inertia, Page, Props, RootPage, props};
use laravel::prelude::*;
use laravel::rate_limit::{self, Limit};
use laravel::session::StartSession;
use laravel::validation::{InvalidInput, ValidRequest};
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

/// The longest path kept for after sign-in, in bytes. Anyone can ask for any path, and what is
/// kept is stored for a visitor who hasn't signed in.
const MAX_INTENDED: usize = 512;

/// How many sign-ins one client may try in a minute, whatever addresses it types. The framework
/// counts five a minute for each typed address and client; this bounds a client that tries one
/// password on many addresses, or spells one address many ways.
const CLIENT_TRIES: u32 = 20;

/// The header that tells the admin's page to load an address afresh.
const INERTIA_LOCATION: &str = "x-inertia-location";

/// What a refused sign-in says, whatever the reason: no such account, a wrong password, or an
/// account that may not enter the admin.
const REFUSED: &str = "These credentials do not match our records.";

pub(crate) fn settings() -> AdminConfig {
    laravel::config().section::<AdminConfig>().clone()
}

/// The middleware every admin route runs: the `web` group's own, then the admin's Inertia.
///
/// The admin's routes sit outside the `web` group. An application that runs its own Inertia
/// middleware there would otherwise judge the admin's visits by its own asset version and answer
/// each one with a reload.
///
/// `extra` is the application's own middleware for the admin, from
/// [`AdminServiceProvider::middleware`](crate::AdminServiceProvider::middleware). It runs once
/// the session is there and before the admin reads who is signed in, so it can refuse a request
/// or send it elsewhere: a second factor, an address list, a check for suspended accounts.
pub(crate) fn stack<U: AdminUser>(extra: &MiddlewareGroup) -> MiddlewareGroup {
    let mut stack = MiddlewareGroup::new()
        .with(Headers)
        .with(EncryptCookies::default())
        .with(StartSession)
        .with(PreventRequestForgery::default());
    stack.append(extra.clone());

    stack
        // Read once, here, so the pages' shared values and every check below see one answer.
        .with(LoadAccess::<U>::new())
        .with(inertia::middleware(AdminInertia::<U>(PhantomData)))
}

/// What a browser may load and do on an admin page: the admin's own files and nothing else.
/// Styles set on elements are allowed, because the interface's components position themselves
/// with them.
const CONTENT_SECURITY_POLICY: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; \
     img-src 'self' data:; font-src 'self' data:; connect-src 'self'; object-src 'none'; base-uri 'self'; \
     form-action 'self'; frame-ancestors 'none'";

/// Sets, on every answer from the admin, the headers that keep its pages out of caches, out of
/// frames and out of other sites' reach. The admin sets them itself, so they are there whatever
/// the application does with the framework's own.
pub(crate) struct Headers;

impl Middleware for Headers {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        let mut response = next.run(request).await;
        let headers = response.headers_mut();
        for (name, value) in [
            // A page, or the data of one, names users and what they may do. No cache, shared or
            // the browser's own, keeps it for whoever comes next.
            (header::CACHE_CONTROL, "no-store, private"),
            (header::X_FRAME_OPTIONS, "DENY"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::REFERRER_POLICY, "same-origin"),
            (header::CONTENT_SECURITY_POLICY, CONTENT_SECURITY_POLICY),
        ] {
            headers.insert(name, HeaderValue::from_static(value));
        }
        // Where an old page is told to reload, named by path alone: the framework writes the
        // full address, with whatever host the request claimed.
        let reload = headers
            .get(INERTIA_LOCATION)
            .and_then(|location| location.to_str().ok())
            .and_then(|location| HeaderValue::from_str(local(location)).ok());
        if let Some(reload) = reload {
            headers.insert(INERTIA_LOCATION, reload);
        }

        Ok(response)
    }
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
    /// Only the path and hash are used: the host is whatever the request claimed.
    fn version(&self) -> Option<String> {
        Some(local(&laravel::url::vendor_asset("admin", "app.js")).to_owned())
    }

    /// Every page is encrypted in the browser's history, so that signing out, which throws the
    /// key away, leaves nothing to read by pressing Back.
    fn configure(&self, config: inertia::Config) -> inertia::Config {
        config.encrypt_history(true)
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
    let settings = settings();
    if *request.method() == laravel::http::Method::GET
        && inside_admin(request.path(), &settings)
        && let Ok(session) = request.session()
    {
        session.put(INTENDED, request.path());
    }

    Ok(Redirect::to(settings.sign_in()).into_response())
}

/// The part of an address after its scheme and host: `/vendor/admin/app.js?id=…`.
fn local(address: &str) -> &str {
    let after_scheme = address.find("://").map_or(0, |at| at + 3);

    address[after_scheme..]
        .find('/')
        .map_or("/", |at| &address[after_scheme + at..])
}

/// Whether `path` is a page of the admin, and so a safe place to send a user who signed in.
///
/// Only plain segments pass: letters, digits, `-`, `_`, `.` and `~`, never `.` or `..` alone.
/// An encoded character could spell a way out that this text doesn't show, so `%` is refused.
fn inside_admin(path: &str, settings: &AdminConfig) -> bool {
    let root = settings.root();
    let Some(rest) = path.strip_prefix(&root) else {
        return false;
    };
    let plain = |segment: &str| {
        !segment.is_empty()
            && segment != "."
            && segment != ".."
            && segment
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '~'))
    };

    path.len() <= MAX_INTENDED
        && (rest.is_empty() || rest.strip_prefix('/').is_some_and(|rest| rest.split('/').all(plain)))
}

/// The part of a client's address that its owner can't change at will: all of an IPv4 address,
/// and the first 64 bits of an IPv6 one, since a single connection is handed that whole range.
fn client(address: IpAddr) -> String {
    match address.to_canonical() {
        IpAddr::V4(address) => address.to_string(),
        IpAddr::V6(address) => {
            let [a, b, c, d, ..] = address.segments();
            format!("{a:x}:{b:x}:{c:x}:{d:x}::/64")
        }
    }
}

/// The spelling of the typed address to look the account up by. The Users screen stores
/// addresses in lowercase, and an application may store them as they were typed, so the typed
/// spelling is used when an account has exactly that, and the lowercase one otherwise.
async fn stored_spelling<U: AdminUser>(typed: &str) -> laravel::Result<String> {
    let lowered = typed.to_lowercase();
    if lowered == typed {
        return Ok(lowered);
    }
    let exact = db::table(U::META.table)
        .filter(db::col(U::LOGIN_FIELD).eq(typed.to_owned()))
        .exists()
        .await?;

    Ok(if exact { typed.to_owned() } else { lowered })
}

fn refused<U: AdminUser>(message: impl Into<String>) -> laravel::Error {
    InvalidInput::new().with(U::LOGIN_FIELD, message.into()).into()
}

/// The sign-in form.
#[laravel::input]
#[validate(anyone)]
pub struct Login {
    // Looked up as typed. An application decides how it stores addresses, capitals included.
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
/// tries a minute for each email address and client address, and twenty a minute for a client
/// whatever it types. Only an account that may enter the admin is signed in here.
pub async fn login<U: AdminUser>(
    auth: Auth<U>,
    session: Session,
    form: ValidRequest<Login>,
) -> laravel::Result<Redirect> {
    let (form, request) = form.into_parts();
    let client = client(request.ip());
    // Counted before anything is looked up or checked, so tries sent together are counted too.
    let tries = rate_limit::attempt(&format!("admin-login-client:{client}"), Limit::per_minute(CLIENT_TRIES)).await?;
    if tries.is_err() {
        tracing::warn!(client, "Admin sign-in refused: too many tries from this client");
        return Err(refused::<U>("Too many login attempts. Please try again in a minute."));
    }
    // Only a plain address is looked up. A database may read an address with an accent, or with a
    // character that doesn't show, as the plain one: each such spelling would be another way to
    // the same account, counted apart from the others.
    if !crate::form::looks_like_email(&form.email) {
        tracing::warn!(client, "Admin sign-in refused: not an address the admin takes");
        return Err(refused::<U>(REFUSED));
    }
    let login = stored_spelling::<U>(&form.email).await?;
    let user = match auth
        .attempt(&login, &form.password)
        .remember(form.remember)
        .throttle(Limit::per_minute(5))
        .await
    {
        Ok(user) => user,
        Err(error) => {
            if error.downcast_ref::<InvalidInput>().is_some() {
                tracing::warn!(client, "Admin sign-in refused");
            }
            return Err(error);
        }
    };
    // The admin's sign-in opens the session the whole site shares. An account that may not
    // enter the admin gets none from here, whatever the application's own sign-in asks of it.
    if !Access::for_user(&user).await?.can(ACCESS_ADMIN).await? {
        auth.logout().await?;
        tracing::warn!(client, user = %user.auth_id().to_string(), "Admin sign-in refused: the account may not enter the admin");
        return Err(refused::<U>(REFUSED));
    }
    tracing::info!(client, user = %user.auth_id().to_string(), "Admin sign-in");

    let settings = settings();
    let intended = session
        .pull::<String>(INTENDED)
        .filter(|path| inside_admin(path, &settings));

    Ok(Redirect::to(intended.unwrap_or_else(|| settings.root())))
}

/// `POST {admin}/logout`: signs the user out, of the site as well, since they share a session.
pub async fn logout<U: AdminUser>(auth: Auth<U>, inertia: Inertia) -> laravel::Result<Redirect> {
    if let Some(user) = auth.user().await? {
        tracing::info!(user = %user.auth_id().to_string(), "Admin sign-out");
    }
    auth.logout().await?;
    // Pages are encrypted in the browser's history; this throws their key away.
    inertia.clear_history();

    Ok(Redirect::to(settings().sign_in()))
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
            login: None,
            cookie_sessions: false,
        }
    }

    #[test]
    fn only_admin_paths_are_safe_to_return_to() {
        let settings = settings();
        for inside in [
            "/admin",
            "/admin/users",
            "/admin/users/7/edit",
            "/admin/notes/a.b~c_d-e/edit",
        ] {
            assert!(inside_admin(inside, &settings), "{inside}");
        }
        let long = format!("/admin/{}", "a".repeat(MAX_INTENDED));
        for outside in [
            "/",
            "/administrator",
            "//evil.example",
            "/admin//evil.example",
            "https://evil.example/admin",
            "/admin/../x",
            "/admin/%2e%2e/new",
            "/admin/%2E%2E/new",
            "/admin/./x",
            "/admin/x/..",
            "/admin/",
            "/admin\\x",
            "/admin/a b",
            "/admin/x?next=//evil.example",
            long.as_str(),
            "",
        ] {
            assert!(!inside_admin(outside, &settings), "{outside}");
        }
    }

    #[test]
    fn an_address_loses_its_scheme_and_host() {
        assert_eq!(
            local("http://evil.example/vendor/admin/app.js?id=abc"),
            "/vendor/admin/app.js?id=abc"
        );
        assert_eq!(
            local("https://sub.127.0.0.1:1/vendor/admin/app.js"),
            "/vendor/admin/app.js"
        );
        assert_eq!(local("/vendor/admin/app.js?id=abc"), "/vendor/admin/app.js?id=abc");
        assert_eq!(local("http://host.example"), "/");
    }

    #[test]
    fn a_client_is_its_ipv4_address_or_its_ipv6_range() {
        let client = |address: &str| client(address.parse().unwrap());

        assert_eq!(client("203.0.113.7"), "203.0.113.7");
        assert_ne!(client("203.0.113.7"), client("203.0.113.8"));
        // One /64 is one client, whichever of its addresses is used.
        assert_eq!(client("2001:db8:1:2::1"), client("2001:db8:1:2:ffff:ffff:ffff:ffff"));
        assert_ne!(client("2001:db8:1:2::1"), client("2001:db8:1:3::1"));
        // An IPv4 address written as IPv6 is that IPv4 address.
        assert_eq!(client("::ffff:203.0.113.7"), "203.0.113.7");
    }
}
