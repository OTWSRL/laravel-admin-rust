//! The admin's half of the step after the password ([`SignInStep`](crate::SignInStep)): the
//! sign-in that waits for a code, the page that asks for it, the count of wrong ones, and
//! whether a session has passed.
//!
//! All of it is kept in the visitor's own session, so the admin has no table for it. A session
//! kept in a cookie can be copied and sent again. So nothing a copy could give anybody more of
//! is in it: a sign-in that waits carries the moment it began, which a copy carries too, and the
//! wrong codes are counted in the application's cache store, by account.

use laravel::auth::Auth;
use laravel::cookie::Cookie;
use laravel::inertia::{self, props};
use laravel::prelude::*;
use laravel::rate_limit::{self, Limit};
use laravel::time::ToSpan;
use serde::{Deserialize, Serialize};
use subtle::ConstantTimeEq;

use crate::access::{Access, everyone, password_mark};
use crate::capability::ACCESS_ADMIN;
use crate::form::refuse;
use crate::http::{INTENDED, client, elsewhere, inside_admin, leave, local, made, may_enter, settings, unavailable};
use crate::registry::Admin;
use crate::resource::{Invalid, Notice, checksum, is_key};
use crate::sign_in::{AnyStep, Person, Sending, Visit, Ways};
use crate::user::AdminUser;

/// The session key of a sign-in that waits for its code: [`Held`].
const HELD: &str = "admin.held";
/// The session key of what the session has passed: [`Passed`].
const PASSED: &str = "admin.passed";
/// The session key of the way the code page shows: the last one a code was sent or typed for.
const WAY: &str = "admin.way";
/// The session key of what the code page says once, above its form.
const SAID: &str = "admin.code_said";

/// How long a sign-in waits for its code, in seconds.
const HELD_FOR: i64 = 10 * 60;
/// How long "no code is needed" counts, in seconds.
const ASKED_AGAIN: i64 = 15 * 60;
/// How many wrong codes an account has in any [`TRIES_KEPT`] minutes, over all its sign-ins.
const TRIES: usize = 5;
const TRIES_KEPT: i64 = 15;
/// The longest code a step is asked about, in characters.
const MAX_CODE: usize = 64;

/// How long a step has for each of its answers, in seconds. A person waits for each of them.
const WAYS_TAKE: i64 = 5;
const CHECK_TAKES: i64 = 10;
const SEND_TAKES: i64 = 20;

/// The framework's cookie that remembers a sign-in.
const REMEMBER_ME: &str = "remember_web";
/// The admin's own, beside it: that the remembered sign-in passed the step.
const REMEMBERED: &str = "admin_passed";
/// The random value a browser is known by once the person ticked "Don't ask again".
const BROWSER: &str = "admin_browser";
const BROWSER_LENGTH: usize = 40;

/// The code page, inside the admin.
pub(crate) const PAGE: &str = "login/code";

const RAN_OUT: &str = "That sign-in has run out. Sign in again.";
const WRONG_CODE: &str = "That code isn't right.";
const NO_CODE: &str = "Type the code.";
const TOO_MANY_CODES: &str = "Too many wrong codes. Try again in 15 minutes.";
const NOT_A_WAY: &str = "Choose one of the ways shown.";
const NEW_CODE: &str = "A new code is on its way.";
/// Said when the step gave an error or no answer: to whoever signs in, and at every door.
pub(crate) const NOT_NOW: &str = "Signing in can't be finished right now. Try again in a minute.";

fn now() -> i64 {
    laravel::now().timestamp().as_second()
}

/// A sign-in at the admin's own page whose password was right, and which waits for its code.
/// It names the account's password as well: a password reset ends it.
#[derive(Clone, Serialize, Deserialize)]
struct Held {
    user: String,
    password: u64,
    at: i64,
    remember: bool,
}

/// What a session has passed. It counts for the account it names while that account has the
/// password it had, as a typed password does ([`confirm`](crate::confirm)), and in the session
/// it was written in and no other: whatever signs somebody in gives the session a new id, so a
/// sign-in that was not made through the step finds nothing of an earlier one here.
#[derive(Clone, Serialize, Deserialize)]
struct Passed {
    user: String,
    password: u64,
    session: String,
    at: i64,
    how: How,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum How {
    /// A code was right.
    Code,
    /// The same, at a sign-in with Remember Me ticked. The next request brings the cookie that
    /// remembers the sign-in, and the admin's own is made beside it.
    Remember,
    /// The step asked for nothing: true for [`ASKED_AGAIN`] seconds.
    Nothing,
    /// The step asks for a code, and none was right yet.
    Asked,
}

fn put<U: AdminUser>(session: &Session, user: &U, how: How) {
    session.put(
        PASSED,
        Passed {
            user: user.auth_id().to_string(),
            password: password_mark(user),
            session: session.id(),
            at: now(),
            how,
        },
    );
}

/// What this session has passed as `user`, fresh or not.
fn kept<U: AdminUser>(session: &Session, user: &U) -> Option<Passed> {
    session.get::<Passed>(PASSED).filter(|passed| {
        passed.user == user.auth_id().to_string()
            && passed.password == password_mark(user)
            && passed.session == session.id()
    })
}

/// Whether this session was let past the step as `user`, a while ago or now. It is what a
/// request with a long body is asked before the body is read, and stands in for nothing else:
/// the door behind it asks again whatever has to be asked again.
pub(crate) fn was_let_in<U: AdminUser>(session: &Session, user: &U) -> bool {
    kept(session, user).is_some_and(|passed| passed.how != How::Asked)
}

/// Keeps what the session has passed for the account as it was just written with a new
/// password and signed in again, which gave the session a new id. It is for the person who set
/// that password on their own Profile, whom the door has let in for this request.
pub(crate) fn carried_to<U: AdminUser>(session: &Session, written: &U) {
    if let Some(passed) = session.get::<Passed>(PASSED)
        && passed.user == written.auth_id().to_string()
        && passed.how != How::Asked
    {
        session.put(
            PASSED,
            Passed {
                password: password_mark(written),
                session: session.id(),
                ..passed
            },
        );
    }
}

/// Notes that the person in this session proved a code just now, somewhere else than on the code
/// page: the section of a package, when they set a way up.
pub(crate) fn passed_now<U: AdminUser>(session: &Session, user: &U) {
    put(session, user, How::Code);
}

/// Where a signed-in session stands at the admin's door.
pub(crate) enum Stand {
    /// It has passed the step, or the step asks nothing of this person.
    Passed,
    /// A code is wanted first.
    Waits,
    /// The step couldn't be asked. Nobody is let in on that.
    Unanswered,
}

/// What the door found, for the middleware behind it. It is on a request in the place of its
/// [`Access`], and only then.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Waiting {
    ForACode,
    ForAnAnswer,
}

/// Where the session of `request` stands as `user`, who may enter the admin, and the cookie to
/// answer with when there is one to give. `asks` is whether the step may be asked: signing out
/// asks nobody.
///
/// It runs no statement of its own for a session that passed. A session that was not opened
/// through the step has nothing here, however it was opened, so the step is asked about it.
pub(crate) async fn stand<U: AdminUser>(
    step: &dyn AnyStep,
    request: &Request,
    user: &U,
    asks: bool,
) -> laravel::Result<(Stand, Option<Cookie>)> {
    let session = request.session()?;
    match kept(session, user) {
        Some(Passed { how: How::Code, .. }) => return Ok((Stand::Passed, None)),
        Some(Passed { how: How::Remember, .. }) => {
            // The cookie that remembers the sign-in left with the answer that made it, and is
            // back for the first time: the admin's own names it, so it can only be made now.
            let cookie = remembered(request, user).map(|(proof, left)| {
                put(session, user, How::Code);
                own_cookie(REMEMBERED, proof).max_age(left.seconds())
            });
            return Ok((Stand::Passed, cookie));
        }
        Some(Passed {
            how: How::Nothing, at, ..
        }) if (0..ASKED_AGAIN).contains(&(now() - at)) => return Ok((Stand::Passed, None)),
        Some(Passed { how: How::Asked, .. }) => return Ok((Stand::Waits, None)),
        _ => {}
    }
    if !asks {
        return Ok((Stand::Waits, None));
    }
    if remembers_a_pass(request, user) {
        put(session, user, How::Code);
        return Ok((Stand::Passed, None));
    }
    let person = Person::of(user).await?;
    let visit = Visit {
        browser: browser(request),
        at_sign_in: false,
    };

    Ok((
        match ways(step, &person, &visit).await {
            Some(ways) if ways.ways.is_empty() => {
                put(session, user, How::Nothing);
                Stand::Passed
            }
            Some(_) => {
                put(session, user, How::Asked);
                Stand::Waits
            }
            None => Stand::Unanswered,
        },
        None,
    ))
}

/// A cookie of the admin's own, sent to the admin alone. The framework encrypts it and gives it
/// what the session's own cookie has: no script reads it, and it is held to HTTPS where the site
/// is served over it.
fn own_cookie(name: &str, value: String) -> Cookie {
    Cookie::new(name, value).path(settings().root()).http_only(true)
}

/// What the admin's cookie says beside the one that remembers this sign-in, and how many seconds
/// that one has left.
///
/// It is made of the account, its password, its remember token and all that the cookie which
/// remembers the sign-in says, the second it was made in among it. So it counts beside that cookie
/// and no other: one the application's own sign-in made is another cookie. And it ends when that
/// one does: signing out changes the token, and a new password changes the password.
fn remembered<U: AdminUser>(request: &Request, user: &U) -> Option<(String, i64)> {
    let cookie = request.cookie(REMEMBER_ME)?;
    let token = user.remember_token().filter(|token| !token.is_empty())?;
    // Until when the framework takes that cookie, as it is written in it. Where that can't be
    // read, nothing is remembered.
    let left = serde_json::from_str::<serde_json::Value>(&cookie)
        .ok()?
        .get("expires")?
        .as_i64()?
        - now();
    let made_of = serde_json::to_string(&(
        user.auth_id().to_string(),
        user.auth_password().map(|hash| hash.as_str()),
        token,
        &cookie,
    ))
    .ok()?;

    (left > 0).then(|| (checksum(&made_of), left))
}

/// Whether this browser remembers a sign-in that passed the step.
fn remembers_a_pass<U: AdminUser>(request: &Request, user: &U) -> bool {
    let Some(sent) = request.cookie(REMEMBERED) else {
        return false;
    };

    remembered(request, user).is_some_and(|(proof, _)| bool::from(proof.as_bytes().ct_eq(sent.as_bytes())))
}

/// What a step knows this browser by, when it was remembered once.
fn browser(request: &Request) -> Option<String> {
    request
        .cookie(BROWSER)
        .filter(|value| value.len() == BROWSER_LENGTH && value.bytes().all(|byte| byte.is_ascii_alphanumeric()))
        .map(|value| checksum(&value))
}

/// The step's answer, when it gave one in its time. The log says what it was that failed: the
/// person is told no more than that it can't be done now.
async fn answered<T>(
    step: &dyn AnyStep,
    person: &Person,
    what: &str,
    takes: i64,
    asked: impl Future<Output = laravel::Result<T>>,
) -> Option<T> {
    match laravel::task::timeout(takes.seconds(), asked).await {
        Ok(Ok(answer)) => return Some(answer),
        Ok(Err(error)) => {
            tracing::error!(step = step.name(), user = person.id(), %error, "Admin sign-in: the step after the password failed when it was asked {what}, so nobody is let in on it");
        }
        Err(_) => {
            tracing::error!(
                step = step.name(),
                user = person.id(),
                "Admin sign-in: the step after the password gave no answer in {takes} seconds when it was asked \
                 {what}, so nobody is let in on it"
            );
        }
    }

    None
}

async fn ways(step: &dyn AnyStep, person: &Person, visit: &Visit) -> Option<Ways> {
    let ways = answered(
        step,
        person,
        "for the ways to pass",
        WAYS_TAKE,
        step.ways(person, visit),
    )
    .await?;
    if let Some(odd) = ways.ways.iter().find(|way| !is_key(&way.id)) {
        tracing::error!(
            step = step.name(),
            way = ?odd.id,
            "Admin sign-in: a way to pass is named with lowercase letters, digits and `_`, starting with a letter"
        );
        return None;
    }

    Some(ways)
}

fn place(user: &str, place: usize) -> String {
    format!("admin-code:{user}:{place}")
}

/// Takes one of the account's tries before a code is looked at, and says which. `None` when all
/// five were taken in the last fifteen minutes.
///
/// Each place is one value in the application's cache store that lives fifteen minutes, taken by
/// the store's own "write it unless it is there", which one of two requests at the same moment
/// gets, whichever copy of the application they reach. So a thousand codes sent together are five
/// looked at. The framework's own limiter fills up again while it is used, which would let ten be
/// tried in the first fifteen minutes.
async fn take_a_try(user: &str) -> laravel::Result<Option<String>> {
    for number in 0..TRIES {
        let key = place(user, number);
        if laravel::cache::add(&key, 1, TRIES_KEPT.minutes()).await? {
            return Ok(Some(key));
        }
    }

    Ok(None)
}

/// Whether the account has no try left, asked before a code is sent to it.
async fn no_try_left(user: &str) -> laravel::Result<bool> {
    let taken: Vec<Option<i64>> = laravel::cache::many((0..TRIES).map(|number| place(user, number))).await?;

    Ok(taken.iter().all(Option::is_some))
}

/// What a right password leads to when there is a step.
pub(crate) enum Begun {
    /// The step asks for nothing.
    Through,
    /// The sign-in waits for a code, and the code page is next.
    Held,
    /// It can't go on, and why.
    Refused(&'static str),
}

/// Goes on with a sign-in at the admin's own page whose password was right, for an account that
/// may enter. Where a code is wanted nobody is signed in here: what the session holds afterwards
/// is a note of who is signing in, and the session has a new id.
pub(crate) async fn begin<U: AdminUser>(
    step: &dyn AnyStep,
    request: &Request,
    session: &Session,
    user: &U,
    remember: bool,
) -> laravel::Result<Begun> {
    let person = Person::of(user).await?;
    let visit = Visit {
        browser: browser(request),
        at_sign_in: true,
    };
    let Some(ways) = ways(step, &person, &visit).await else {
        return Ok(Begun::Refused(NOT_NOW));
    };
    let Some(first) = ways.ways.first() else {
        return Ok(Begun::Through);
    };
    // Before a code is sent: an account that has had its wrong codes gets no more mail.
    if no_try_left(person.id()).await? {
        too_many(request, person.id()).await?;
        return Ok(Begun::Refused(TOO_MANY_CODES));
    }
    session.regenerate()?;
    session.forget(WAY);
    session.put(
        HELD,
        Held {
            user: person.id().to_owned(),
            password: password_mark(user),
            at: now(),
            remember,
        },
    );
    tracing::info!(
        client = %request.ip(),
        user = person.id(),
        step = step.name(),
        "Admin sign-in: the password was right, and a code is wanted"
    );
    if first.sends
        && let Err(why) = send_by(step, &person, session, &first.id).await
    {
        session.flash(SAID, Notice::error(why));
    }

    Ok(Begun::Held)
}

/// Notes that the step asked nothing of `user`, who was just signed in.
pub(crate) fn asked_nothing<U: AdminUser>(session: &Session, user: &U) {
    put(session, user, How::Nothing);
}

/// Has the step send a code, and shows its way on the code page from then on. `Err` says why
/// none was sent: the box is there all the same, since a code of a moment ago may still be good.
async fn send_by(step: &dyn AnyStep, person: &Person, session: &Session, way: &str) -> Result<(), String> {
    session.put(WAY, way);
    match answered(step, person, "to send a code", SEND_TAKES, step.send(person, way)).await {
        Some(Sending::Sent) => Ok(()),
        Some(Sending::Refused(why)) => Err(why),
        None => Err("The code can't be sent right now. Try again in a minute.".to_owned()),
    }
}

/// Says in the log that an account has no try left, once a minute.
async fn too_many(request: &Request, user: &str) -> laravel::Result<()> {
    if rate_limit::attempt(&format!("admin-code:{user}:said"), Limit::per_minute(1))
        .await?
        .is_ok()
    {
        tracing::warn!(
            client = client(request),
            user,
            "Admin sign-in: too many wrong codes at one account, so none is looked at for a while"
        );
    }

    Ok(())
}

/// Whose code the page is about.
enum Who<U> {
    /// A sign-in at the admin's own page that waits.
    Held(Held, U),
    /// Someone signed in already, by a way that isn't the admin's page.
    SignedIn(U),
    /// Someone the door lets in: nothing is wanted of them.
    LetIn,
    /// Nobody, or a sign-in that has run out.
    Nobody { ran_out: bool },
}

async fn who<U: AdminUser>(request: &Request, session: &Session) -> laravel::Result<Who<U>> {
    let mut ran_out = false;
    if let Some(held) = session.get::<Held>(HELD) {
        // The account as it is now: a reset password, or a capability taken away, ends the wait.
        if (0..HELD_FOR).contains(&(now() - held.at))
            && let Some(user) = account::<U>(&held.user).await?
            && password_mark(&user) == held.password
            && may_enter(&user).await
        {
            return Ok(Who::Held(held, user));
        }
        session.forget(HELD);
        session.forget(WAY);
        ran_out = true;
    }
    if request.extension::<Waiting>().is_some()
        && let Some(user) = request.user::<U>().await?
    {
        return Ok(Who::SignedIn(user));
    }
    if let Some(access) = Access::of(request)
        && access.can(ACCESS_ADMIN).await?
    {
        return Ok(Who::LetIn);
    }

    Ok(Who::Nobody { ran_out })
}

/// The account a waiting sign-in is for. It is read by its key from the users table and not
/// through [`AdminUser::admin_users`]: an account the admin doesn't edit may still enter it.
async fn account<U: AdminUser>(id: &str) -> laravel::Result<Option<U>> {
    let Some(key) = crate::users::key::<U>(id) else {
        return Ok(None);
    };

    everyone::<U>()?
        .filter(U::META.key.eq(key))
        .use_write_connection()
        .first::<U>()
        .await
}

async fn step() -> laravel::Result<std::sync::Arc<dyn AnyStep>> {
    match laravel::resolve::<Admin>().await?.step() {
        Some(step) => Ok(step),
        None => laravel::abort!(404),
    }
}

/// Where someone goes who has nothing to do on the code page.
fn onward(session: &Session) -> String {
    let settings = settings();

    session
        .pull::<String>(INTENDED)
        .filter(|path| inside_admin(path, &settings))
        .unwrap_or_else(|| settings.root())
}

/// Back to the sign-in page, which says why when it is the admin's own.
fn start_again(ran_out: bool) -> laravel::Result<Response> {
    let settings = settings();
    if ran_out && settings.login.is_none() {
        return Ok(elsewhere(
            refuse(settings.sign_in(), &Invalid::field("email", RAN_OUT)).into_response(),
        ));
    }

    leave(&settings.sign_in()).map(elsewhere)
}

/// The page's form sent back with what was wrong. Nothing that was typed is kept.
fn again(message: &str) -> laravel::Result<Response> {
    Ok(refuse(settings().url(PAGE), &Invalid::field("code", message)).into_response())
}

/// What the page is told, for the file that draws it.
#[derive(Serialize)]
struct Asks {
    /// Where its two forms go.
    action: String,
    ways: Vec<crate::sign_in::Way>,
    /// The way a code was last sent or typed for.
    way: Option<String>,
    /// How many days "Don't ask again on this device" is for. The box is there for more than 0.
    days: u16,
    /// Where "Back to log in" leads. Someone signed in already is offered to sign out.
    back: Option<String>,
    said: Option<Notice>,
}

/// `GET {admin}/login/code`: the page that asks for the code. It sends none: following a link
/// must not.
pub async fn show<U: AdminUser>(request: Request) -> laravel::Result<Response> {
    let step = step().await?;
    let session = request.session()?;
    if request.extension::<Waiting>() == Some(&Waiting::ForAnAnswer) && !session.has(HELD) {
        return Ok(unavailable(NOT_NOW));
    }
    let (user, held) = match who::<U>(&request, session).await? {
        Who::Held(_, user) => (user, true),
        Who::SignedIn(user) => (user, false),
        Who::LetIn => return Ok(Redirect::to(onward(session)).into_response()),
        Who::Nobody { ran_out } => return start_again(ran_out),
    };
    let person = Person::of(&user).await?;
    let visit = Visit {
        browser: browser(&request),
        at_sign_in: held,
    };
    let Some(ways) = ways(&*step, &person, &visit).await else {
        return Ok(unavailable(NOT_NOW));
    };
    if ways.ways.is_empty() {
        // Nothing is wanted any more: a manager took the ways away, say. Following a link signs
        // nobody in, so a sign-in that waits is made again.
        if held {
            session.forget(HELD);
            return start_again(true);
        }
        put(session, &user, How::Nothing);
        return Ok(Redirect::to(onward(session)).into_response());
    }
    let settings = settings();
    let way = session.get::<String>(WAY).filter(|way| ways.find(way).is_some());

    Ok(inertia::render(
        "Panel",
        props! {
            src => panels(),
            draw => "code",
            title => "Verify it's you",
            alone => true,
            options => Asks {
                action: settings.url(PAGE),
                way,
                days: ways.remember_days,
                ways: ways.ways,
                back: held.then(|| settings.sign_in()),
                said: session.get(SAID),
            },
        },
    )
    .into_response())
}

/// The file that draws what packages add to the admin: the code page, sections and settings
/// screens. Only their pages fetch it.
pub(crate) fn panels() -> String {
    local(&laravel::url::vendor_asset("admin", "panels.js")).to_owned()
}

/// The code page's form, and the one that asks for a new code.
#[laravel::input]
pub struct Code {
    way: Option<String>,
    code: Option<String>,
    /// "Don't ask again on this device".
    #[serde(default)]
    trust: bool,
}

/// `POST {admin}/login/code/send`: has a code sent by a way that sends one.
pub async fn send<U: AdminUser>(request: Request) -> laravel::Result<Response> {
    let step = step().await?;
    let session = request.session()?;
    let (user, held) = match who::<U>(&request, session).await? {
        Who::Held(_, user) => (user, true),
        Who::SignedIn(user) => (user, false),
        Who::LetIn => return Ok(made(onward(session))),
        Who::Nobody { ran_out } => return start_again(ran_out),
    };
    let asked = request.parse::<Code>()?.way.unwrap_or_default();
    let person = Person::of(&user).await?;
    let visit = Visit {
        browser: browser(&request),
        at_sign_in: held,
    };
    let Some(ways) = ways(&*step, &person, &visit).await else {
        return again(NOT_NOW);
    };
    if ways.find(&asked).is_none_or(|way| !way.sends) {
        return again(NOT_A_WAY);
    }
    if no_try_left(person.id()).await? {
        too_many(&request, person.id()).await?;
        return again(TOO_MANY_CODES);
    }
    match send_by(&*step, &person, session, &asked).await {
        Ok(()) => session.flash(SAID, Notice::success(NEW_CODE)),
        Err(why) => return again(&why),
    }

    Ok(Redirect::to(settings().url(PAGE)).into_response())
}

/// `POST {admin}/login/code`: judges a code, and signs the person in on a right one, or lets
/// their session into the admin when they were signed in already.
pub async fn check<U: AdminUser>(auth: Auth<U>, request: Request) -> laravel::Result<Response> {
    let step = step().await?;
    let session = request.session()?;
    let (user, held) = match who::<U>(&request, session).await? {
        Who::Held(held, user) => (user, Some(held)),
        Who::SignedIn(user) => (user, None),
        Who::LetIn => return Ok(made(onward(session))),
        Who::Nobody { ran_out } => return start_again(ran_out),
    };
    let form = request.parse::<Code>()?;
    let person = Person::of(&user).await?;
    let visit = Visit {
        browser: browser(&request),
        at_sign_in: held.is_some(),
    };
    let Some(ways) = ways(&*step, &person, &visit).await else {
        return again(NOT_NOW);
    };
    let Some(way) = form.way.as_deref().and_then(|way| ways.find(way)) else {
        return again(NOT_A_WAY);
    };
    let code: String = form
        .code
        .unwrap_or_default()
        .chars()
        .filter(|typed| !typed.is_whitespace())
        .collect();
    // Shown again after a wrong code, and a page drawn anew opens on it.
    session.put(WAY, &way.id);
    if code.is_empty() {
        return again(NO_CODE);
    }
    let Some(taken) = take_a_try(person.id()).await? else {
        too_many(&request, person.id()).await?;
        return again(TOO_MANY_CODES);
    };
    let right = if code.chars().count() > MAX_CODE {
        false
    } else {
        let asked = step.check(&person, &way.id, &code);
        match answered(&*step, &person, "about a code", CHECK_TAKES, asked).await {
            Some(right) => right,
            // The try stays taken: what the step found, it didn't say.
            None => return again(NOT_NOW),
        }
    };
    let from = client(&request);
    if !right {
        tracing::warn!(
            client = from,
            user = person.id(),
            "Admin sign-in: a wrong code was typed after the right password"
        );
        return again(WRONG_CODE);
    }
    // A right code gives its own try back, and none that a wrong one took.
    laravel::cache::forget(&taken).await?;
    if let Some(held) = held {
        session.forget(HELD);
        auth.login(&user).remember(held.remember).await?;
        crate::confirm::typed_at(session, &user, held.at);
        put(session, &user, if held.remember { How::Remember } else { How::Code });
        tracing::info!(client = %request.ip(), user = person.id(), "Admin sign-in");
    } else {
        // The session may do more from here on: whoever knew its id before doesn't.
        session.regenerate()?;
        put(session, &user, How::Code);
        tracing::info!(client = %request.ip(), user = person.id(), "Admin: a signed-in user typed the code the admin asks for");
    }
    session.forget(WAY);
    let mut answer = made(onward(session));
    if form.trust && ways.remember_days > 0 {
        let value = laravel::str::random(BROWSER_LENGTH);
        let (known_by, days) = (checksum(&value), ways.remember_days);
        let asked = step.remember(&person, &known_by, days);
        // The person has passed whatever comes of this: without it they are asked again.
        if answered(&*step, &person, "to remember a browser", WAYS_TAKE, asked)
            .await
            .is_some()
        {
            answer = answer.with_cookie(own_cookie(BROWSER, value).max_age(i64::from(days).days()));
        }
    }

    Ok(answer)
}
