//! Asking a signed-in person for their password again, before the screens that decide who may
//! do what.
//!
//! An open session is enough to read the admin. It isn't enough to add a user, set a password,
//! give a role or change what a role holds: whoever sits down at an unlocked browser, or holds a
//! copied cookie, has the session and not the password. A screen that asks for it
//! ([`Resource::confirms_password`](crate::Resource::confirms_password)) shows its forms and
//! takes its changes only from someone who typed their password a short while ago.

use std::cell::Cell;

use laravel::auth::Auth;
use laravel::hash::Password;
use laravel::http::NoContent;
use laravel::inertia::{self, Page};
use laravel::prelude::*;
use laravel::validation::{InvalidInput, ValidRequest};
use serde::{Deserialize, Serialize};

use crate::access::{Access, password_mark};
use crate::counted;

use crate::http::{TOO_MANY, elsewhere, inside_admin, onward, password_try, settings};
use crate::resource::AnyResource;
use crate::section::Asks;
use crate::user::AdminUser;

/// The session key of what is kept of a typed password: [`Typed`].
const CONFIRMED: &str = "admin.confirmed_at";

/// The session key of the page to go back to once the password is typed.
const BACK: &str = "admin.confirm.back";

/// What a page is told that shows more for a typed password: for how many seconds that still counts. See
/// `resources/js/typed.ts`.
const TYPED: &str = "typed";

/// How long a typed password counts, in seconds.
pub(crate) const LASTS: i64 = 15 * 60;

/// A password that was typed: when, by which account, and which password of theirs it was.
///
/// A session can change hands without a sign-out between: an application's own sign-in that
/// asks for no password (a link in a mail, another service's sign-in, "sign in as") opens the
/// next account in the session the last one had, with everything that session held. A time
/// alone would then count for whoever came next, who typed nothing. So what is kept names the
/// account and its password, and counts for that account while it has that password.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Kept {
    at: i64,
    user: String,
    password: u64,
}

fn now() -> i64 {
    laravel::now().timestamp().as_second()
}

/// Notes that `user` typed their password just now.
pub(crate) fn typed_now<U: AdminUser>(session: &Session, user: &U) {
    typed_at(session, user, now());
}

/// Notes that `user` typed their password at `at`: before a code that took them a while.
pub(crate) fn typed_at<U: AdminUser>(session: &Session, user: &U, at: i64) {
    session.put(
        CONFIRMED,
        Kept {
            at,
            user: user.auth_id().to_string(),
            password: password_mark(user),
        },
    );
}

/// What the session keeps of a typed password, when it is this request's account's own and
/// still counts. The account is the one the request was let in as, with the password it had
/// then.
fn typed_lately(request: &Request) -> Option<Kept> {
    let access = Access::of(request)?;
    let kept = request.session().ok()?.get::<Kept>(CONFIRMED)?;

    (crate::code::lately(kept.at, LASTS) && kept.user == access.user_id() && kept.password == access.password())
        .then_some(kept)
}

/// Keeps a typed password for the account as it was just written with a new password, when it
/// counted for the account until then: the person who set a new password on their own Profile,
/// having typed the old one for it, has not stopped being who typed it.
pub(crate) fn carried_to<U: AdminUser>(request: &Request, written: &U) -> laravel::Result<()> {
    if let Some(kept) = typed_lately(request) {
        request.session()?.put(
            CONFIRMED,
            Kept {
                password: password_mark(written),
                ..kept
            },
        );
    }

    Ok(())
}

/// Where to send the person instead of a form of `resource`'s, when it asks for a password at all and this session
/// has none typed lately. `back` is the form itself.
///
/// What stands on a form is worth the question that a change is worth. Where the password is typed with each
/// change ([`Asks::EachTime`]), opening the form takes one that was typed lately, and the change takes it again.
pub(crate) async fn to_open(
    resource: &dyn AnyResource,
    request: &Request,
    back: &str,
) -> laravel::Result<Option<Redirect>> {
    for_managers(resource, request).await?;
    if resource.asks() == Asks::Never {
        return Ok(None);
    }

    required(request, back)
}

/// Where to send the person instead of making their change, when `resource` asks for a password typed lately and this
/// session has none. `back` is the admin page to return to afterwards.
///
/// Someone the screen would refuse whatever they typed is refused here, before they are asked:
/// on a screen that only a manager uses, a person who holds its capabilities and doesn't manage
/// gets their `403` now ([`for_managers`]), and types no password for it.
///
/// Where the password is typed with each change ([`Asks::EachTime`]) nobody is sent anywhere: the
/// change itself is refused without it.
pub(crate) async fn needed(
    resource: &dyn AnyResource,
    request: &Request,
    back: &str,
) -> laravel::Result<Option<Redirect>> {
    // Before anything is kept for the way back.
    for_managers(resource, request).await?;
    if resource.asks() != Asks::Lately {
        return Ok(None);
    }

    required(request, back)
}

/// Refuses with a `403` whoever doesn't manage users, where `resource` is for managers and nobody
/// else ([`Resource::managers_only`](crate::Resource::managers_only)). It is answered from what the
/// request already carries, so it says what was true when the request arrived.
pub(crate) async fn for_managers(resource: &dyn AnyResource, request: &Request) -> laravel::Result<()> {
    let manages = match Access::of(request) {
        _ if !resource.managers_only() => true,
        Some(access) => access.manages().await?,
        None => false,
    };
    if !manages {
        laravel::abort!(403);
    }

    Ok(())
}

/// Whether this request would be sent to type a password: the confirmation is on, and the
/// session holds no password typed lately by this request's account.
pub(crate) fn asks(request: &Request) -> bool {
    settings().confirm_password && typed_lately(request).is_none()
}

/// Where to send the person instead, when they haven't typed their password lately. It is for a
/// page of the application's own inside the admin ([`Admin::routes`](crate::Admin::routes)) that
/// decides something an open session shouldn't: a resource says so with
/// [`confirms_password`](crate::Resource::confirms_password) and needs no call.
///
/// `back` is the admin page to return to once the password is typed: the page itself, or for a
/// change, the page its form is on. The change is not made again for the person.
///
/// It is for a route of the admin's and for no other. A typed password counts for the account
/// the admin's door let this request in as, with the password that account had then; a route
/// outside the admin (one in the application's `web` group, say) has passed no such door, so
/// there nothing counts and the answer is to ask, every time: the closed side. 0.1.0 read the
/// session alone, and passed there.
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
    if !asks(request) {
        return Ok(None);
    }
    request.session()?.put(BACK, back);

    Ok(Some(Redirect::to(settings().url("confirm"))))
}

/// Whether the person typed their password a short while ago, for a page of the admin that is there for everybody
/// and shows more to whoever did: a log that keeps its texts back, say. It asks for nothing and changes nothing. A
/// button that asks for it is a [press](crate::Resource::press) with [`Asks::Lately`], answered with
/// [`Answer::afresh`](crate::Answer::afresh).
///
/// A page that was told `true` is not left standing, and neither is a card that a press drew again. When the password
/// counts no more, the browser loads the page again and forgets those it keeps for its Back button, so that neither
/// shows what the server would hold back. Somebody who typed something into a form of the page, or into a field of a
/// card, keeps it: only the cards and the list are drawn again. Ask here in what draws those, and not for a value of
/// the form itself.
///
/// With `ADMIN_CONFIRM_PASSWORD=false` it is `true` for everybody, and nothing is loaded again.
///
/// ```ignore
/// let shows_all = otwdesign_admin::confirm::is_typed(request);
/// ```
#[must_use]
pub fn is_typed(request: &Request) -> bool {
    if !settings().confirm_password {
        return true;
    }
    let Some(kept) = typed_lately(request) else {
        return false;
    };
    let lasts = (kept.at + LASTS - now()).max(0);
    let _ = inertia::share(TYPED, lasts);
    // The answer to a press is no page, and says it itself.
    let _ = SAID.try_with(|said| said.set(Some(lasts)));

    true
}

tokio::task_local! {
    /// What [`is_typed`] said while a press was answered.
    static SAID: Cell<Option<i64>>;
}

/// `answer`, and for how many seconds the password counts that it asked about, if it did.
pub(crate) async fn saying<T>(answer: impl Future<Output = T>) -> (T, Option<i64>) {
    let answer = async {
        let answer = answer.await;

        (answer, SAID.with(Cell::get))
    };

    SAID.scope(Cell::new(None), answer).await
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
    client: &str,
    password: &Password,
) -> laravel::Result<Typed> {
    let Some(user) = auth.user().await? else {
        laravel::abort!(403);
    };
    let Ok(tries) = password_try(&user.admin_email(), client).await? else {
        return Ok(Typed::TooMany);
    };
    if auth.check_password(password).await? {
        counted::clear(&tries).await?;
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
///
/// A script that asks for JSON has the password typed on the page it belongs to, which stays as it is. It is answered
/// with `204`, or with `422` and what is wrong with the password, and is led nowhere: the way back that is kept is that
/// of a page that was sent here.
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
    match typed_password(&auth, &crate::http::client(&request), &form.password).await? {
        Typed::Right => {}
        Typed::Wrong => return Err(refused(WRONG)),
        Typed::TooMany => return Err(refused(TOO_MANY)),
    }
    // The password was this request's account's own: `typed_password` judged it against the
    // signed-in user, whom the framework reads once for a request.
    let Some(user) = auth.user().await? else {
        laravel::abort!(403);
    };
    typed_now(&session, &user);
    if request.wants_json() {
        return Ok(NoContent.into_response());
    }
    let back = session
        .pull::<String>(BACK)
        .filter(|path| inside_admin(path, &settings));

    onward(back.unwrap_or_else(|| settings.root())).await.map(elsewhere)
}
