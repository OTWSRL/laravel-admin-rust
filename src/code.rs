//! The admin's half of the step after the password ([`SignInStep`](crate::SignInStep)): the
//! sign-in that waits for a code, the page that asks for it, the count of wrong ones, and
//! whether a session has passed.
//!
//! All of it is kept in the visitor's own session, so the admin has no table for it. A session
//! kept in a cookie can be copied and sent again. So nothing a copy could give anybody more of
//! is in it: a sign-in that waits carries the moment it began, which a copy carries too, and the
//! wrong codes are counted in the application's cache store, by account.
//!
//! Whoever has only the password must not be able to use up the person's own tries either. So a
//! browser that passed before has a count of its own ([`own_value`]), and so has each address that
//! codes nobody could guess come from.

use std::sync::atomic::{AtomicBool, Ordering};

use laravel::auth::Auth;
use laravel::cookie::Cookie;
use laravel::db;
use laravel::inertia::{self, props};
use laravel::prelude::*;
use laravel::rate_limit::{self, Limit};
use laravel::time::ToSpan;
use serde::{Deserialize, Serialize};
use subtle::ConstantTimeEq;

use crate::access::{Access, everyone, password_mark};
use crate::account;
use crate::capability::ACCESS_ADMIN;
use crate::form::refuse;
use crate::http::{INTENDED, client, elsewhere, inside_admin, leave, local, may_enter, onward, settings, unavailable};
use crate::registry::Admin;
use crate::resource::{Invalid, Notice, checksum, is_key};
use crate::sign_in::{AnyStep, Checked, Person, Sending, Visit, Way, Ways};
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
/// How far behind another copy's clock this one's may be, in seconds: what that copy wrote a moment
/// ago lies in the future here.
const CLOCKS_APART: i64 = 60;
/// How many wrong codes are looked at in any [`TRIES_KEPT`] minutes in one [`count`].
const TRIES: usize = 5;
const TRIES_KEPT: i64 = 15;
/// The longest code a step is asked about, in characters.
const MAX_CODE: usize = 64;

/// How long a step has for each of its answers, in seconds. A person waits for each of them.
const WAYS_TAKE: i64 = 5;
const CHECK_TAKES: i64 = 10;
const SEND_TAKES: i64 = 20;

/// The framework's cookie that remembers a sign-in.
pub(crate) const REMEMBER_ME: &str = "remember_web";
/// The admin's own, beside it: that the remembered sign-in passed the step.
const REMEMBERED: &str = "admin_passed";
/// The random value a browser is known by once a person typed a right code in it, by the person's id:
/// two people who share a browser have one each.
const BROWSER: &str = "admin_browser_";
const BROWSER_LENGTH: usize = 40;
/// How long a browser keeps it, in days: the longest any browser keeps a cookie.
const BROWSER_KEPT: i64 = 400;
/// The longest mark of a step that is remembered as it is.
const MARK_LENGTH: usize = 16;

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

/// Whether `at`, a moment some copy of the application wrote down, is less than `lasts` seconds ago.
pub(crate) fn lately(at: i64, lasts: i64) -> bool {
    (-CLOCKS_APART..lasts).contains(&(now() - at))
}

/// A sign-in at the admin's own page whose password was right, and which waits for its code.
/// It names the account's password as well: a password reset ends it. And the session it was written
/// in: when somebody is signed in here meanwhile, by a page of the application's, the session has a
/// new id and this is nobody's.
#[derive(Clone, Serialize, Deserialize)]
struct Held {
    user: String,
    password: u64,
    session: String,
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
    /// When that was found to be so. For a session that typed a code: when it did, or when the step said last that it goes
    /// on.
    at: i64,
    how: How,
    /// The step's mark for the person as it was before their code was judged, for a step that says whether it stands
    /// ([`SignInStep::mark_stands`](crate::SignInStep::mark_stands)).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mark: Option<String>,
}

impl Passed {
    /// Whether a code let the session in, here or at the sign-in it is remembered from.
    fn is_by_a_code(&self) -> bool {
        matches!(self.how, How::Code | How::Remember)
    }

    /// The step's own query for whether what the code let the session in for is still so. `None` where the step knows that it
    /// is, or says nothing of it. A session without a mark is from before the step did: its mark is over.
    fn stands(&self, step: &dyn AnyStep) -> Option<db::Builder> {
        step.mark_stands(&self.user, self.mark.as_deref().unwrap_or_default())
    }
}

/// Whether `step` says when a mark of the person with this id is over, and so whether a session keeps one.
fn says_when_over(step: &dyn AnyStep, user_id: &str) -> bool {
    step.mark_stands(user_id, "").is_some()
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

fn passed<U: AdminUser>(session: &Session, user: &U, how: How) -> Passed {
    Passed {
        user: user.auth_id().to_string(),
        password: password_mark(user),
        session: session.id(),
        at: now(),
        how,
        mark: None,
    }
}

fn put<U: AdminUser>(session: &Session, user: &U, how: How) {
    session.put(PASSED, passed(session, user, how));
}

/// Notes that a code let the session in, and the mark it did so for.
fn put_a_pass<U: AdminUser>(session: &Session, user: &U, how: How, mark: Option<String>) {
    session.put(
        PASSED,
        Passed {
            mark,
            ..passed(session, user, how)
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

/// Whether this browser was let past the step as `user`, a while ago or now: in this session, or in
/// one before it that is still remembered. It is what a request with a long body is asked before the
/// body is read, and stands in for nothing else: the door behind it asks again whatever has to be
/// asked again.
pub(crate) fn was_let_in<U: AdminUser>(request: &Request, user: &U) -> laravel::Result<bool> {
    Ok(match kept(request.session()?, user) {
        Some(passed) => passed.how != How::Asked,
        None => pass(request, user).is_some(),
    })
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

/// Notes what the step's own section says of the person in this session: whether they proved a code just now, somewhere
/// else than on the code page, as when they set a way up; and the `mark` that what they did gave them. Their other sessions
/// are asked for a code then, and this one goes on. A mark alone makes no pass of a session that has none.
pub(crate) async fn told_by_a_section<U: AdminUser>(
    step: &dyn AnyStep,
    session: &Session,
    user: &U,
    proved_a_code: bool,
    mark: Option<String>,
) -> laravel::Result<()> {
    let person = Person::of(user).await?;
    let mark = mark.filter(|_| says_when_over(step, person.id()));
    if proved_a_code {
        // Without an answer it has none, and is asked for another code before it changes something.
        let mark = match mark {
            None if says_when_over(step, person.id()) => own_mark(step, &person).await,
            mark => mark,
        };
        put_a_pass(session, user, How::Code, mark);
    } else if mark.is_some()
        && let Some(passed) = kept(session, user).filter(Passed::is_by_a_code)
    {
        session.put(PASSED, Passed { mark, ..passed });
    }

    Ok(())
}

/// Where a signed-in session stands at the admin's door.
pub(crate) enum Stand {
    /// It has passed the step. With the mark it did so for where the step says when that is over: a change asks.
    Passed(Option<String>),
    /// The step asked nothing of this person, a while ago or now.
    AskedNothing,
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
/// answer with when there is one to give.
///
/// It runs no statement of its own for a session that passed, but for one page in a quarter of an hour where the step says
/// when a pass is over. A session that was not opened through the step has nothing here, however it was opened, so the step
/// is asked about it.
pub(crate) async fn stand<U: AdminUser>(
    step: &dyn AnyStep,
    request: &Request,
    user: &U,
) -> laravel::Result<(Stand, Option<Cookie>)> {
    let session = request.session()?;
    match kept(session, user) {
        Some(passed) if passed.is_by_a_code() => match goes_on(step, session, user, passed).await? {
            GoesOn::Yes(passed) => return stands_by_a_code(step, request, user, passed).await,
            GoesOn::No => {}
            GoesOn::CantTell => return Ok((Stand::Unanswered, None)),
        },
        Some(Passed {
            how: How::Nothing, at, ..
        }) if lately(at, ASKED_AGAIN) => return Ok((Stand::AskedNothing, None)),
        Some(Passed { how: How::Asked, .. }) => return Ok((Stand::Waits, None)),
        _ => {}
    }
    let person = Person::of(user).await?;
    if let Some(proven) = pass(request, user)
        && let Some(mark) = own_mark(step, &person).await
        && shown(&mark) == proven
    {
        let mark = says_when_over(step, person.id()).then_some(mark);
        put_a_pass(session, user, How::Code, mark.clone());
        return Ok((Stand::Passed(mark), None));
    }

    Ok((
        match ways(step, &person, &visit(request, user, false)).await {
            Some(ways) if ways.ask_nothing() => {
                // Said once for a session, and not again each time the step is.
                if kept(session, user).is_none() {
                    asked_nothing(session, &person, user);
                } else {
                    put(session, user, How::Nothing);
                }
                Stand::AskedNothing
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

/// Whether a session that a code let in goes on at a page.
enum GoesOn {
    Yes(Passed),
    No,
    CantTell,
}

/// Asks the step whether what `passed` stands for is still so, by one statement, when that wasn't asked in the last quarter
/// of an hour. Most steps don't say when a pass is over, and then it is for as long as the session is used.
async fn goes_on<U: AdminUser>(
    step: &dyn AnyStep,
    session: &Session,
    user: &U,
    passed: Passed,
) -> laravel::Result<GoesOn> {
    if lately(passed.at, ASKED_AGAIN) {
        return Ok(GoesOn::Yes(passed));
    }
    let Some(stands) = passed.stands(step) else {
        return Ok(GoesOn::Yes(passed));
    };
    // What changes while it is asked is found a quarter of an hour from here, and not from the answer.
    let at = now();
    // A copy for reading may not know yet that the mark is another.
    let stands = stands.use_write_connection().exists();
    let person = Person::of(user).await?;

    Ok(
        match answered(step, &person, "whether a session goes on", WAYS_TAKE, stands).await {
            Some(true) => {
                let passed = Passed { at, ..passed };
                session.put(PASSED, &passed);
                GoesOn::Yes(passed)
            }
            Some(false) => GoesOn::No,
            None => GoesOn::CantTell,
        },
    )
}

/// A session that goes on by `passed`, with the admin's own cookie where there is one to make.
async fn stands_by_a_code<U: AdminUser>(
    step: &dyn AnyStep,
    request: &Request,
    user: &U,
    passed: Passed,
) -> laravel::Result<(Stand, Option<Cookie>)> {
    let says = passed.mark.is_some() || says_when_over(step, &passed.user);
    let stand = Stand::Passed(says.then(|| passed.mark.clone().unwrap_or_default()));
    // The cookie that remembers the sign-in left with the answer that made it, and is back for the first time: the admin's
    // own names it, so it can only be made now.
    let remember = (passed.how == How::Remember)
        .then(|| request.cookie(REMEMBER_ME))
        .flatten();
    let Some(remember) = remember else {
        return Ok((stand, None));
    };
    // The mark the code was right for. One that is asked for now may be of a moment in which every browser was forgotten,
    // this one among them. Whatever the step says of it, it is asked once.
    let passed = Passed {
        how: How::Code,
        ..passed
    };
    request.session()?.put(PASSED, &passed);
    let mark = match passed.mark {
        Some(mark) => Some(mark),
        None => own_mark(step, &Person::of(user).await?).await,
    };
    let cookie = mark
        .and_then(|mark| remembered(&remember, user, &shown(&mark)))
        .map(|(proof, left)| own_cookie(REMEMBERED, proof).max_age(left.seconds()));

    Ok((stand, cookie))
}

/// A cookie of the admin's own, sent to the admin alone. The framework encrypts it and gives it
/// what the session's own cookie has: no script reads it, and it is held to HTTPS where the site
/// is served over it.
fn own_cookie(name: &str, value: String) -> Cookie {
    Cookie::new(name, value).path(settings().root()).http_only(true)
}

/// What the admin's cookie says beside `cookie`, the one that remembers this sign-in, and how many
/// seconds that one has left.
///
/// It is made of the account, its password, its remember token, the step's mark and all that the cookie
/// which remembers the sign-in says, the second it was made in among it. So it counts beside that
/// cookie and no other: one the application's own sign-in made is another cookie. And it ends when
/// that one does: signing out changes the token, and a new password changes the password. The mark
/// stands in front of it, so that what it was made of can be told without asking the step.
fn remembered<U: AdminUser>(cookie: &str, user: &U, mark: &str) -> Option<(String, i64)> {
    let token = user.remember_token().filter(|token| !token.is_empty())?;
    // Until when the framework takes that cookie, as it is written in it. Where that can't be
    // read, nothing is remembered.
    let left = serde_json::from_str::<serde_json::Value>(cookie)
        .ok()?
        .get("expires")?
        .as_i64()?
        - now();
    let made_of = serde_json::to_string(&(
        user.auth_id().to_string(),
        user.auth_password().map(|hash| hash.as_str()),
        token,
        cookie,
        mark,
    ))
    .ok()?;

    (left > 0).then(|| (format!("{mark}.{}", checksum(&made_of)), left))
}

/// The step's mark at the time this browser's remembered sign-in passed it, when there is such a
/// pass and it is genuine. Whether the mark is still the same is asked of the step.
fn pass<U: AdminUser>(request: &Request, user: &U) -> Option<String> {
    let sent = request.cookie(REMEMBERED)?;
    let (mark, _) = sent.split_once('.')?;
    let (proof, _) = remembered(&request.cookie(REMEMBER_ME)?, user, mark)?;

    bool::from(proof.as_bytes().ct_eq(sent.as_bytes())).then(|| mark.to_owned())
}

/// The step's mark for `person` as it is now. `None` when the step couldn't say.
async fn own_mark(step: &dyn AnyStep, person: &Person) -> Option<String> {
    answered(step, person, "for its mark", WAYS_TAKE, step.mark(person)).await
}

/// A mark as the admin's cookie shows it: short and in letters and digits.
fn shown(mark: &str) -> String {
    checksum(mark)[..MARK_LENGTH].to_owned()
}

fn browser_cookie<U: AdminUser>(user: &U) -> String {
    format!("{BROWSER}{}", user.auth_id().to_string())
}

/// The value this browser was given when `user` typed a right code in it. The cookie is this person's by
/// its name, and one of another name can't stand in for it: the framework encrypts the two together.
fn own_value<U: AdminUser>(request: &Request, user: &U) -> Option<String> {
    let value = request.cookie(&browser_cookie(user))?;

    (value.len() == BROWSER_LENGTH && value.bytes().all(|byte| byte.is_ascii_alphanumeric())).then_some(value)
}

/// What a step remembers the browser with this value by, for as long as the person has the password
/// they have.
fn known_by<U: AdminUser>(value: &str, user: &U) -> String {
    let password = user.auth_password().map_or("", |hash| hash.as_str());

    checksum(&format!("remembered:{value}:{password}"))
}

/// What a step is told of this browser as `user`.
fn visit<U: AdminUser>(request: &Request, user: &U, at_sign_in: bool) -> Visit {
    let value = own_value(request, user);

    Visit {
        browser: value.as_deref().map(|value| known_by(value, user)),
        passed_before: value.map(|value| checksum(&format!("passed:{value}"))),
        at_sign_in,
    }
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

/// Which count a wrong code goes into. An account has one for all the browsers nobody passed in yet,
/// so that no number of them gives anybody more guesses. A browser its owner passed in has one of its
/// own, which nobody else can fill. And codes beyond guessing are counted by where they come from.
fn count(request: &Request, person: &Person, way: &Way, visit: &Visit) -> String {
    let user = person.id();
    if way.beyond_guessing {
        return format!("{user}:from:{}", client(request));
    }

    match visit.passed_before() {
        Some(browser) => format!("{user}:in:{browser}"),
        None => user.to_owned(),
    }
}

fn place(count: &str, place: usize) -> String {
    format!("admin-code:{count}:{place}")
}

/// Takes one of the tries of `count` before a code is looked at, and says which. `None` when all
/// five were taken in the last fifteen minutes.
///
/// Each place is one value in the application's cache store that lives fifteen minutes, taken by
/// the store's own "write it unless it is there", which one of two requests at the same moment
/// gets, whichever copy of the application they reach. So a thousand codes sent together are five
/// looked at. The framework's own limiter fills up again while it is used, which would let ten be
/// tried in the first fifteen minutes.
async fn take_a_try(count: &str) -> laravel::Result<Option<String>> {
    for number in 0..TRIES {
        let key = place(count, number);
        if laravel::cache::add(&key, 1, TRIES_KEPT.minutes()).await? {
            return Ok(Some(key));
        }
    }

    Ok(None)
}

/// Whether `count` has no try left, asked before a code is sent.
async fn no_try_left(count: &str) -> laravel::Result<bool> {
    let taken: Vec<Option<i64>> = laravel::cache::many((0..TRIES).map(|number| place(count, number))).await?;

    Ok(taken.iter().all(Option::is_some))
}

/// What a right password leads to when there is a step.
pub(crate) enum Begun {
    /// The step asks for nothing of this person.
    Through(Person),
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
    let visit = visit(request, user, true);
    let Some(ways) = ways(step, &person, &visit).await else {
        return Ok(Begun::Refused(NOT_NOW));
    };
    if ways.ask_nothing() {
        return Ok(Begun::Through(person));
    }
    session.regenerate()?;
    session.forget(WAY);
    session.put(
        HELD,
        Held {
            user: person.id().to_owned(),
            password: password_mark(user),
            session: session.id(),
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
    if let Some(first) = ways.ways.first().filter(|way| way.sends) {
        // The page comes all the same: another of the person's ways may have tries of its own. An
        // account that has had its wrong codes gets no more mail.
        let refusal = if no_try_left(&count(request, &person, first, &visit)).await? {
            session.put(WAY, &first.id);
            too_many(request, person.id()).await?;
            Some(TOO_MANY_CODES.to_owned())
        } else {
            send_by(step, &person, &visit, session, &first.id).await.err()
        };
        if let Some(why) = refusal {
            session.flash(SAID, Notice::error(why));
        }
    }

    Ok(Begun::Held)
}

/// Notes that the step asked nothing of `user`, who was just signed in and is `person` to it.
pub(crate) fn asked_nothing<U: AdminUser>(session: &Session, person: &Person, user: &U) {
    put(session, user, How::Nothing);
    crate::by_mail::signed_in(person, user);
}

/// Has the step send a code, and shows its way on the code page from then on. `Err` says why
/// none was sent: the box is there all the same, since a code of a moment ago may still be good.
async fn send_by(
    step: &dyn AnyStep,
    person: &Person,
    visit: &Visit,
    session: &Session,
    way: &str,
) -> Result<(), String> {
    session.put(WAY, way);
    let asked = step.send(person, way, visit);
    match answered(step, person, "to send a code", SEND_TAKES, asked).await {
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
            "Admin sign-in: too many wrong codes at one account, so none is looked at there for a while"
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
        // The account as it is now: a reset password, or a capability taken away, ends the wait. So
        // does whatever signed somebody else in here since: the page is theirs then.
        if held.session == session.id()
            && lately(held.at, HELD_FOR)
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
fn asked_for(session: &Session) -> String {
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
    ways: Vec<Way>,
    /// The way a code was last sent or typed for.
    way: Option<String>,
    /// How many days "Don't ask again on this device" is for. The box is there for more than 0.
    days: u16,
    /// Where "Back to log in" leads. Someone signed in already is offered to sign out.
    back: Option<String>,
    said: Option<Notice>,
    /// The step's own words, under the form or in its place.
    note: Option<String>,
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
        Who::LetIn => return onward(asked_for(session)).await,
        Who::Nobody { ran_out } => return start_again(ran_out),
    };
    let person = Person::of(&user).await?;
    let Some(ways) = ways(&*step, &person, &visit(&request, &user, held)).await else {
        return Ok(unavailable(NOT_NOW));
    };
    if ways.ask_nothing() {
        // Nothing is wanted any more: a manager took the ways away, say. Following a link signs
        // nobody in, so a sign-in that waits is made again.
        if held {
            session.forget(HELD);
            return start_again(true);
        }
        asked_nothing(session, &person, &user);
        return onward(asked_for(session)).await;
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
                note: ways.said,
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
        Who::LetIn => return onward(asked_for(session)).await.map(elsewhere),
        Who::Nobody { ran_out } => return start_again(ran_out),
    };
    let asked = request.parse::<Code>()?.way.unwrap_or_default();
    let person = Person::of(&user).await?;
    let visit = visit(&request, &user, held);
    let Some(ways) = ways(&*step, &person, &visit).await else {
        return again(NOT_NOW);
    };
    let Some(way) = ways.find(&asked).filter(|way| way.sends) else {
        return again(NOT_A_WAY);
    };
    if no_try_left(&count(&request, &person, way, &visit)).await? {
        too_many(&request, person.id()).await?;
        return again(TOO_MANY_CODES);
    }
    match send_by(&*step, &person, &visit, session, &asked).await {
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
        Who::LetIn => return onward(asked_for(session)).await.map(elsewhere),
        Who::Nobody { ran_out } => return start_again(ran_out),
    };
    let form = request.parse::<Code>()?;
    let person = Person::of(&user).await?;
    let visit = visit(&request, &user, held.is_some());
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
    // From before the code is looked at: what changes meanwhile isn't what it is right for.
    let mark = match &ways.mark {
        _ if !says_when_over(&*step, person.id()) => None,
        Some(mark) => Some(mark.clone()),
        None => match own_mark(&*step, &person).await {
            Some(mark) => Some(mark),
            None => return again(NOT_NOW),
        },
    };
    let Some(taken) = take_a_try(&count(&request, &person, way, &visit)).await? else {
        too_many(&request, person.id()).await?;
        return again(TOO_MANY_CODES);
    };
    let found = if code.chars().count() > MAX_CODE {
        Checked::Wrong
    } else {
        let asked = step.check(&person, &way.id, &code, &visit);
        match answered(&*step, &person, "about a code", CHECK_TAKES, asked).await {
            Some(found) => found,
            // The try stays taken: what the step found, it didn't say.
            None => return again(NOT_NOW),
        }
    };
    match found {
        Checked::Right => {}
        Checked::Wrong => {
            tracing::warn!(
                client = client(&request),
                user = person.id(),
                "Admin sign-in: a wrong code was typed after the right password"
            );
            return again(WRONG_CODE);
        }
        Checked::Refused(why) => {
            // It was no guess.
            laravel::cache::forget(&taken).await?;
            return again(&why);
        }
    }
    // A right code gives its own try back, and none that a wrong one took.
    laravel::cache::forget(&taken).await?;
    if let Some(held) = held {
        session.forget(HELD);
        // Whoever has the framework's own two-factor sign-in on isn't asked for its code as well: they
        // have just typed one.
        let remembered = account::sign_in(&auth, &user, held.remember).await?;
        crate::confirm::typed_at(session, &user, held.at);
        let how = if remembered { How::Remember } else { How::Code };
        put_a_pass(session, &user, how, mark);
        tracing::info!(client = %request.ip(), user = person.id(), "Admin sign-in");
    } else {
        // The session may do more from here on: whoever knew its id before doesn't.
        session.regenerate()?;
        put_a_pass(session, &user, How::Code, mark);
        tracing::info!(client = %request.ip(), user = person.id(), "Admin: a signed-in user typed the code the admin asks for");
    }
    crate::by_mail::signed_in(&person, &user);
    session.forget(WAY);
    let value = own_value(&request, &user).unwrap_or_else(|| laravel::str::random(BROWSER_LENGTH));
    if form.trust && ways.remember_days > 0 {
        let by = known_by(&value, &user);
        let asked = step.remember(&person, &by, ways.remember_days);
        // The person has passed whatever comes of this: without it they are asked again.
        answered(&*step, &person, "to remember a browser", WAYS_TAKE, asked).await;
    }

    let cookie = own_cookie(&browser_cookie(&user), value).max_age(BROWSER_KEPT.days());

    Ok(elsewhere(onward(asked_for(session)).await?).with_cookie(cookie))
}

/// A session on its way through a request that isn't let in for good: what it was let in for may not be so any more.
///
/// The step asked one nothing, and since then the person set a way up, or a role of theirs needs one. The other typed a
/// code, and the step says that what it counted for has changed. Reading goes on for a quarter of an hour. A change asks
/// the step again, behind the change's own locks ([`Self::asks_nothing`]): always for the first where it is one of users,
/// roles, settings or something of the person's own, and else where the step's query says that there is something to ask
/// ([`Self::goes_on_while`]).
pub(crate) struct LetInForNow {
    step: std::sync::Arc<dyn AnyStep>,
    visit: Visit,
    session: Session,
    /// The mark of the code that let it in. `None` for a session the step asked nothing of.
    mark: Option<String>,
    /// What the session keeps once a code is wanted.
    asked: Passed,
    /// What one that typed a code keeps once there is nothing left to ask it for.
    nothing: Passed,
    wants: AtomicBool,
}

impl LetInForNow {
    /// That of `request`, which stands so at the door. `None` for a session that goes on whatever comes.
    pub(crate) fn here<U: AdminUser>(
        step: std::sync::Arc<dyn AnyStep>,
        stand: &Stand,
        request: &Request,
        user: &U,
    ) -> laravel::Result<Option<Self>> {
        let mark = match stand {
            Stand::Passed(Some(mark)) => Some(mark.clone()),
            Stand::AskedNothing => None,
            Stand::Passed(None) | Stand::Waits | Stand::Unanswered => return Ok(None),
        };
        let session = request.session()?;

        Ok(Some(Self {
            step,
            visit: visit(request, user, false),
            session: session.clone(),
            mark,
            asked: passed(session, user, How::Asked),
            nothing: passed(session, user, How::Nothing),
            wants: AtomicBool::new(false),
        }))
    }

    /// Whether a code let it in.
    pub(crate) const fn is_by_a_code(&self) -> bool {
        self.mark.is_some()
    }

    /// What has to be so for a change to go on without asking the step: its own query about the person with the key
    /// `user_id`, on the default connection. `None` where the step knows that there is nothing to ask.
    pub(crate) fn goes_on_while(&self, user_id: &str) -> Option<db::Condition> {
        match &self.mark {
            Some(mark) => self.step.mark_stands(user_id, mark).map(db::exists),
            None => self.step.may_ask(user_id, &self.visit).map(|rows| !db::exists(rows)),
        }
    }

    /// Asks the step again. Fails unless it asks nothing of `user`, who was just read again.
    pub(crate) async fn asks_nothing<U: AdminUser>(&self, user: &U) -> laravel::Result<()> {
        match ways(&*self.step, &Person::of(user).await?, &self.visit).await {
            Some(ways) if ways.ask_nothing() => {
                // Its code counts for nothing any more, and the next change asks as it does of any session without one.
                if self.is_by_a_code() {
                    self.session.put(PASSED, &self.nothing);
                }

                Ok(())
            }
            Some(_) => {
                self.wants.store(true, Ordering::SeqCst);
                laravel::abort!(401, "A code is needed first.")
            }
            None => laravel::abort!(503, NOT_NOW),
        }
    }

    /// Whether a change was refused for want of a code. The session is asked for one from here on.
    pub(crate) fn wants_a_code(&self) -> bool {
        let wants = self.wants.load(Ordering::SeqCst);
        if wants {
            self.session.put(PASSED, &self.asked);
        }

        wants
    }
}

/// The same with no quarter of an hour's grace, for a page that may take something away: whether `user` may enter the admin
/// while the query `stands` finds a row. It goes along in the statement that reads what they may do. `None` when that failed.
async fn goes_on_at_once<U: AdminUser>(step: &dyn AnyStep, user: &U, stands: db::Builder) -> Option<bool> {
    let enters = async {
        // A copy for reading may not know yet that the mark is another.
        db::default_connection()?.use_write_connection_when_reading(true);

        Access::for_user_only(user, Some(db::exists(stands)))
            .await?
            .can(ACCESS_ADMIN)
            .await
    };
    match enters.await {
        Ok(enters) => Some(enters),
        Err(error) => {
            tracing::error!(step = step.name(), user = user.auth_id().to_string(), %error, "Admin sign-in: whether a session goes on couldn't be read, so a page that asked is told no");

            None
        }
    }
}

/// Whether the session of `request` has passed the step after the password that is registered with
/// the admin ([`Admin::sign_in_step`](crate::Admin::sign_in_step)), as `user`, who is signed in.
///
/// It is for a page of the application's own, outside the admin, that can take the step away from its
/// owner: above all one where people change the address their codes are sent to, or their password.
/// The admin guards its own pages; it knows nothing of that one, and whoever has the password alone
/// can open it.
///
/// ```ignore
/// let Some(me) = auth.user().await? else { laravel::abort!(403) };
/// if !otwdesign_admin::has_passed_sign_in_step(&request, &me).await? {
///     // The admin's page that asks for the code. `/admin` is wherever the admin is.
///     return Ok(Redirect::to("/admin/login/code"));
/// }
/// ```
///
/// It is true where no step is registered, for somebody the step asks nothing of, and for somebody
/// who may not enter the admin, whom it never asks. The step is asked for each session that hasn't
/// typed a code, or whose code [counts no more](crate::SignInStep::mark_stands). When it can't answer, this is false.
///
/// # Errors
///
/// Fails without a session, and when Spatie's tables can't be read.
pub async fn has_passed_sign_in_step<U: AdminUser>(request: &Request, user: &U) -> laravel::Result<bool> {
    let Some(step) = laravel::resolve::<Admin>().await?.step() else {
        return Ok(true);
    };
    let session = request.session()?;
    let passed = kept(session, user);
    let by_a_code = passed.as_ref().filter(|passed| passed.is_by_a_code());
    let stands = by_a_code.and_then(|passed| passed.stands(&*step));
    let goes_on = match stands {
        Some(stands) => Some(goes_on_at_once(&*step, user, stands).await),
        None => None,
    };
    if goes_on == Some(Some(true)) {
        return Ok(true);
    }
    // Somebody who may not enter is one the step never asks, so an error isn't read as that here.
    if !Access::for_user(user).await?.can(ACCESS_ADMIN).await? {
        return Ok(true);
    }
    match goes_on {
        // The step couldn't say.
        Some(None) => return Ok(false),
        // The cookie that remembers this sign-in may still be to be made, with an answer of the admin's own.
        None if by_a_code.is_some() => return Ok(true),
        None if passed.is_none_or(|passed| passed.how != How::Nothing) => {}
        _ => session.forget(PASSED),
    }
    let stands = stand(&*step, request, user).await?.0;
    if matches!(stands, Stand::Waits) {
        // The admin's own cookie isn't sent to this page, so the admin asks again, with it.
        session.forget(PASSED);
    }

    Ok(matches!(stands, Stand::Passed(_) | Stand::AskedNothing))
}
