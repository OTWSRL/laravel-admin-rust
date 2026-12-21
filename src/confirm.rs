//! Asking a signed-in person for their password again, before the screens that decide who may
//! do what.
//!
//! An open session is enough to read the admin. It isn't enough to add a user, set a password,
//! give a role or change what a role holds: whoever sits down at an unlocked browser, or holds a
//! copied cookie, has the session and not the password. A screen that asks for it
//! ([`Resource::confirms_password`](crate::Resource::confirms_password)) shows its forms and
//! takes its changes only from someone who typed their password a short while ago.

use std::net::IpAddr;

use laravel::auth::Auth;
use laravel::hash::Password;
use laravel::inertia::{self, Page};
use laravel::prelude::*;
use laravel::rate_limit;
use laravel::validation::{InvalidInput, ValidRequest};

use crate::http::{TOO_MANY, inside_admin, password_try, settings};
use crate::resource::AnyResource;
use crate::user::AdminUser;

/// The session key of the time the person last typed their password, in seconds.
const CONFIRMED: &str = "admin.confirmed_at";

/// The session key of the page to go back to once the password is typed.
const BACK: &str = "admin.confirm.back";

/// How long a typed password counts, in seconds.
pub(crate) const LASTS: i64 = 15 * 60;

fn now() -> i64 {
    laravel::now().timestamp().as_second()
}

/// Notes that the person typed their password just now.
pub(crate) fn typed_now(session: &Session) {
    session.put(CONFIRMED, now());
}

fn typed_lately(request: &Request) -> bool {
    request
        .session()
        .ok()
        .and_then(|session| session.get::<i64>(CONFIRMED))
        .is_some_and(|at| (0..LASTS).contains(&(now() - at)))
}

/// Where to send the person instead, when `resource` asks for a password typed lately and this
/// session has none. `back` is the admin page to return to afterwards.
pub(crate) fn needed(resource: &dyn AnyResource, request: &Request, back: &str) -> laravel::Result<Option<Redirect>> {
    if !resource.confirms_password() {
        return Ok(None);
    }

    required(request, back)
}

/// Where to send the person instead, when they haven't typed their password lately. It is for a
/// page of the application's own inside the admin ([`Admin::routes`](crate::Admin::routes)) that
/// decides something an open session shouldn't: a resource says so with
/// [`confirms_password`](crate::Resource::confirms_password) and needs no call.
///
/// `back` is the admin page to return to once the password is typed: the page itself, or for a
/// change, the page its form is on. The change is not made again for the person.
///
/// ```ignore
/// async fn rotate_keys(request: Request) -> laravel::Result<Response> {
///     otwdesign_admin::authorize(&request, "manage_keys").await?;
///     if let Some(confirm) = otwdesign_admin::confirm::required(&request, "/admin/keys")? {
///         return Ok(confirm.into_response());
///     }
///     // …
/// }
/// ```
///
/// # Errors
///
/// Fails on a route without a session, which no admin route is.
pub fn required(request: &Request, back: &str) -> laravel::Result<Option<Redirect>> {
    let settings = settings();
    if !settings.confirm_password || typed_lately(request) {
        return Ok(None);
    }
    request.session()?.put(BACK, back);

    Ok(Some(Redirect::to(settings.url("confirm"))))
}

/// `GET {admin}/confirm`: the page that asks for the password.
pub async fn show() -> laravel::Result<Page> {
    if !settings().confirm_password {
        laravel::abort!(404);
    }

    Ok(inertia::render("Confirm", ()))
}

/// The confirmation form.
#[laravel::input]
#[validate(anyone)]
pub struct Confirm {
    #[validate(required)]
    password: Password,
}

/// What is said of a wrong password, wherever the person's own is asked for.
pub(crate) const WRONG: &str = "That isn't your password.";

/// What a password the signed-in person typed turned out to be.
pub(crate) enum Typed {
    /// Theirs.
    Right,
    /// Not theirs.
    Wrong,
    /// Not looked at: this client has had its tries at this account's password for now.
    TooMany,
}

/// Judges a password the signed-in person typed as their own, at the confirmation or wherever
/// else it is asked for. It is a try at the account's password like one at the sign-in page, and
/// is counted with those, before it is looked at ([`password_try`]): whoever holds a session
/// without its password has the guesses everyone has, and no more.
pub(crate) async fn typed_password<U: AdminUser>(
    auth: &Auth<U>,
    address: IpAddr,
    password: &Password,
) -> laravel::Result<Typed> {
    let Some(user) = auth.user().await? else {
        laravel::abort!(403);
    };
    let Ok(tries) = password_try(&user.admin_email(), address).await? else {
        return Ok(Typed::TooMany);
    };
    if auth.check_password(password).await? {
        rate_limit::clear(&tries).await?;
        return Ok(Typed::Right);
    }
    tracing::warn!(
        user = %user.auth_id().to_string(),
        "Admin: a wrong password was typed where the person's own was asked for"
    );

    Ok(Typed::Wrong)
}

fn refused(message: &str) -> laravel::Error {
    InvalidInput::new().with("password", message).into()
}

/// `POST {admin}/confirm`: checks the password and goes back to the page that asked.
///
/// A try here is a try at the sign-in page: the same count, the same answer when it is used up.
pub async fn confirm<U: AdminUser>(
    auth: Auth<U>,
    session: Session,
    form: ValidRequest<Confirm>,
) -> laravel::Result<Response> {
    let settings = settings();
    if !settings.confirm_password {
        laravel::abort!(404);
    }
    let (form, request) = form.into_parts();
    match typed_password(&auth, request.ip(), &form.password).await? {
        Typed::Right => {}
        Typed::Wrong => return Err(refused(WRONG)),
        Typed::TooMany => return Err(refused(TOO_MANY)),
    }
    typed_now(&session);
    let back = session
        .pull::<String>(BACK)
        .filter(|path| inside_admin(path, &settings));

    Ok(Redirect::to(back.unwrap_or_else(|| settings.root())).into_response())
}
