//! Asking a signed-in person for their password again, before the screens that decide who may
//! do what.
//!
//! An open session is enough to read the admin. It isn't enough to add a user, set a password,
//! give a role or change what a role holds: whoever sits down at an unlocked browser, or holds a
//! copied cookie, has the session and not the password. A screen that asks for it
//! ([`Resource::confirms_password`](crate::Resource::confirms_password)) shows its forms and
//! takes its changes only from someone who typed their password a short while ago.

use laravel::auth::Auth;
use laravel::hash::Password;
use laravel::inertia::{self, Inertia, Page};
use laravel::prelude::*;
use laravel::rate_limit::{self, Limit};
use laravel::validation::{InvalidInput, Valid};

use crate::http::{inside_admin, leave, settings};
use crate::resource::AnyResource;
use crate::user::AdminUser;

/// The session key of the time the person last typed their password, in seconds.
const CONFIRMED: &str = "admin.confirmed_at";

/// The session key of the page to go back to once the password is typed.
const BACK: &str = "admin.confirm.back";

/// The session key of how many wrong passwords were typed in a row.
const WRONG: &str = "admin.confirm.wrong";

/// How long a typed password counts, in seconds.
pub(crate) const LASTS: i64 = 15 * 60;

/// How many wrong passwords in a row end the session. Whoever types that many doesn't know it.
const WRONG_TRIES: u32 = 5;

/// How many tries a minute one person gets, whichever session they come from. A session's own
/// count stops it first; this one holds where a session lives in a cookie that can be sent again
/// as it was.
const TRIES_A_MINUTE: u32 = 5;

fn now() -> i64 {
    laravel::now().timestamp().as_second()
}

/// Notes that the person typed their password just now.
pub(crate) fn typed_now(session: &Session) {
    session.put(CONFIRMED, now());
    session.forget(WRONG);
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
    let settings = settings();
    if !resource.confirms_password() || !settings.confirm_password || typed_lately(request) {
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

fn refused(message: &str) -> laravel::Error {
    InvalidInput::new().with("password", message).into()
}

/// `POST {admin}/confirm`: checks the password and goes back to the page that asked.
///
/// A wrong password is counted in the session, and the fifth in a row ends it: the person signs
/// in again, which asks for the same password with sign-in's own limits.
pub async fn confirm<U: AdminUser>(
    auth: Auth<U>,
    inertia: Inertia,
    session: Session,
    form: Valid<Confirm>,
) -> laravel::Result<Response> {
    let settings = settings();
    if !settings.confirm_password {
        laravel::abort!(404);
    }
    let Some(user) = auth.user().await? else {
        laravel::abort!(403);
    };
    let id = user.auth_id().to_string();
    let tries = format!("admin-confirm:{id}");
    if rate_limit::attempt(&tries, Limit::per_minute(TRIES_A_MINUTE))
        .await?
        .is_err()
    {
        return Err(refused("Too many tries. Wait a minute, then type your password again."));
    }
    if !auth.check_password(&form.password).await? {
        let wrong = session.get::<u32>(WRONG).unwrap_or(0) + 1;
        if wrong >= WRONG_TRIES {
            tracing::warn!(
                user = id,
                "Admin: wrong passwords at the confirmation ended the session"
            );
            auth.logout().await?;
            inertia.clear_history();
            return leave(&settings.sign_in());
        }
        session.put(WRONG, wrong);
        tracing::warn!(user = id, "Admin: a wrong password was typed at the confirmation");
        return Err(refused("That isn't your password."));
    }
    // Only wrong tries are held against someone.
    rate_limit::clear(&tries).await?;
    typed_now(&session);
    let back = session
        .pull::<String>(BACK)
        .filter(|path| inside_admin(path, &settings));

    Ok(Redirect::to(back.unwrap_or_else(|| settings.root())).into_response())
}
