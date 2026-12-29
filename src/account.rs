//! What signing in and out writes on an account.
//!
//! The framework writes a new password hash, and the token that remembers a sign-in, with a statement that waits for as long
//! as something else holds the account: an import of the application's, a transaction that deletes somebody. Whoever waits
//! so has a connection, and one person in a few tabs would have all there are. So these ask for the account without waiting,
//! a few times with nothing in their hands between them, and go on without it when it isn't to be had.

use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use laravel::auth::Auth;
use laravel::auth::events::{CurrentDeviceLoggedOut, LoggedOut};
use laravel::crypt::Encrypter;
use laravel::hash::{self, MAX_PASSWORD_BYTES, Password};
use laravel::session::Session;
use laravel::time::ToSpan;
use laravel_core::auth::CredentialsInternals as _;
use laravel_core::hash::check_login;
use laravel_http::auth::{Provider, USER_ID_KEY, signed};
use tokio::time::timeout_at;

use crate::behind::change_within;
use crate::http::emit_later;
use crate::lost_password::provider;
use crate::sign_in::{Held, Person};
use crate::user::AdminUser;

/// How long each of these has at the database, in seconds.
const TAKES: u16 = 5;

/// How long an account that something holds is asked for: another tab's sign-in has it for some milliseconds. The time in
/// between begins with this and doubles, so that a flood of these asks for little.
const ASKED_FOR: Duration = Duration::from_millis(500);
const ASKED_AGAIN: Duration = Duration::from_millis(10);

const TOKEN_LENGTH: usize = 60;
/// How long the first part of a token is that the framework gives somebody who turned its second factor off, in front of a
/// colon.
const SINCE_LENGTH: usize = 20;

/// Makes `change`, which holds an account alone and has `seconds` at the database, and `None` when that isn't to be had.
async fn soon<T: Send + 'static, F>(seconds: u16, change: impl Fn() -> F) -> laravel::Result<Option<T>>
where
    F: Future<Output = laravel::Result<T>> + Send + 'static,
{
    let began = Instant::now();
    let mut wait = ASKED_AGAIN;
    loop {
        match change_within(seconds, change()).await {
            Err(error) if error.is::<Held>() => {
                if began.elapsed() >= ASKED_FOR {
                    return Ok(None);
                }
                tokio::time::sleep(wait).await;
                wait *= 2;
            }
            made => return made.map(Some),
        }
    }
}

/// The user of `login` when `password` is theirs, found and compared as the framework's own `Auth::validate` does it: the same
/// statements, and one hash whether or not there is such an account, however old its own is.
///
/// That isn't asked itself, because it counts tries of its own in front of the password, five a minute. The admin counts them
/// already ([`password_try`](crate::http::password_try)), with those at a password that a signed-in person is asked for
/// again. With both counts, somebody who used up their tries at the application's own sign-in page would be shut out here as
/// well, and each refusal would run two statements more.
pub(crate) async fn by_password<U: AdminUser>(login: &str, password: &Password) -> laravel::Result<Option<U>> {
    let user = provider::<U>().await?.find_for_login(login).await?;
    let matches = check_login(password.as_str(), user.as_ref().and_then(U::auth_password)).await;

    Ok(user.filter(|_| matches))
}

/// `user`, whose `password` was just found right, with a stored hash that is made as the site makes them now, unless something
/// else holds the account: then the next sign-in does it. `None` when they can't sign in with that password any more.
///
/// It is for somebody who may enter, and nobody else: a refusal that hashed once more, and wrote to the account, would tell
/// whoever typed the password that it was right. And it comes before anything that knows the account by its password, as a
/// session does: the new hash is another password to those.
pub(crate) async fn hashed_as_now<U: AdminUser>(user: U, password: &Password) -> laravel::Result<Option<U>> {
    let is_old = user.auth_password().is_some_and(hash::needs_rehash);
    // The framework hashes no longer one. What was stored for it goes on being right.
    if !is_old || password.as_str().len() > MAX_PASSWORD_BYTES {
        return Ok(Some(user));
    }

    hashed_anew(provider::<U>().await?, user, password).await
}

/// `user` with a new hash of `password`, or as they are while something else holds them. `None` when they are gone, or have
/// another password by now.
async fn hashed_anew<U: AdminUser>(
    users: Arc<dyn Provider<U>>,
    user: U,
    password: &Password,
) -> laravel::Result<Option<U>> {
    let hash = hash::make(password).await?;
    let person = Person::of(&user).await?;
    let written = soon(TAKES, || {
        let (users, before, person, hash) = (users.clone(), user.clone(), person.clone(), hash.clone());

        async move {
            if !person.is_there_to_change().await? {
                return Ok((None, true));
            }
            let id = before.auth_id();
            let now = users.find(&id).await?;
            let stored = |user: &U| user.auth_password().map(|hash| hash.as_str().to_owned());
            if now.as_ref().and_then(stored) != stored(&before) {
                return Ok((now, false));
            }
            users.update_password(&before, &hash).await?;

            Ok((users.find(&id).await?, true))
        }
    });

    match written.await? {
        None => Ok(Some(user)),
        Some((written, true)) => Ok(written),
        // Another sign-in made the hash anew in this moment, or a new password was set.
        Some((now, false)) => {
            let is_theirs = check_login(password.as_str(), now.as_ref().and_then(U::auth_password)).await;

            Ok(now.filter(|_| is_theirs))
        }
    }
}

/// Signs `user` in, and says whether the browser remembers it. The first that does for an account writes a token on it: while
/// something else holds that, nothing is remembered, and whoever signs in again after it ticks the box again.
pub(crate) async fn sign_in<U: AdminUser>(auth: &Auth<U>, user: &U, remember: bool) -> laravel::Result<bool> {
    if !remember || user.remember_token().is_some_and(|token| !token.is_empty()) {
        auth.login(user).remember(remember).await?;

        return Ok(remember);
    }
    let person = Person::of(user).await?;
    let signed_in = soon(TAKES, || {
        let (auth, user, person) = (auth.clone(), user.clone(), person.clone());

        async move {
            person.is_there_to_change().await?;

            auth.login(&user).remember(true).await
        }
    });
    if signed_in.await?.is_some() {
        return Ok(true);
    }
    tracing::warn!(
        user = person.id(),
        "Admin sign-in: something else holds the account, so \"Remember Me\" wasn't kept"
    );
    auth.login(user).await?;

    Ok(false)
}

/// What a sign-out that is to be over by `until` may still ask of the database, in whole seconds: [`TAKES`] at the most, so
/// that what it asked for ends there with it.
fn seconds_until(until: Instant) -> u16 {
    let left = until.saturating_duration_since(Instant::now()).as_secs();

    u16::try_from(left).unwrap_or(TAKES).clamp(1, TAKES)
}

/// The framework's mark of the password that somebody signed in with, beside [`USER_ID_KEY`] in the session.
const FINGERPRINT: &str = "_auth.web.fingerprint";

/// What the framework's mark in a session of `user` is of: their password, and their second factor behind it. Where they
/// turned that off it is what their token says since when, so that no session from before they turned it on is theirs again.
fn marked_by<U: AdminUser>(user: &U) -> Vec<u8> {
    let password = user.auth_password().map_or("", |hash| hash.as_str());
    let factor = match user.two_factor() {
        Some(credentials) => credentials.identity(),
        None => since(user).unwrap_or_default().as_bytes(),
    };

    [password.as_bytes(), factor].concat()
}

fn since<U: AdminUser>(user: &U) -> Option<&str> {
    let (since, _) = user.remember_token()?.split_once(':')?;

    (since.len() == SINCE_LENGTH).then_some(since)
}

/// Another token for `user`. It goes on saying since when, as one of the framework's own sign-out does: without that, every
/// session of theirs that is open elsewhere would end, and one from before the second factor would be theirs again.
fn another_token<U: AdminUser>(user: &U) -> String {
    since(user).map_or_else(
        || laravel::str::random(TOKEN_LENGTH),
        |since| format!("{since}:{}", laravel::str::random(TOKEN_LENGTH - SINCE_LENGTH - 1)),
    )
}

/// Whose session a sign-out ended.
pub(crate) struct Whose<U: AdminUser> {
    /// The account's id, `None` where it was nobody's, or why nobody can say.
    id: laravel::Result<Option<U::Id>>,
    /// The mark of their password, where they had a session.
    mark: Option<(Encrypter, Option<String>)>,
    /// Them as they were read first. It stays empty where the session was nobody's, or nobody can say.
    seen: Arc<OnceLock<U>>,
}

/// Ends `session`, and gives what says whose it was. All of the sign-out is to be over by `until`.
///
/// The framework's guard isn't asked where there is a session. It would tell the application that somebody is signed in and
/// wait for whoever listens to that, and its statement has no limit at the server: enough of them that wait for a table fill
/// it. So the id is taken from the session, and the account is read later, in a change with a limit ([`forgets`]).
pub(crate) async fn ends<U: AdminUser>(
    auth: Auth<U>,
    session: &Session,
    encrypter: &Encrypter,
    until: Instant,
) -> laravel::Result<Whose<U>> {
    let seen = Arc::new(OnceLock::new());
    if let Some(id) = session.get::<U::Id>(USER_ID_KEY) {
        let mark = Some((encrypter.clone(), session.get::<String>(FINGERPRINT)));
        session.invalidate()?;

        return Ok(Whose {
            id: Ok(Some(id)),
            mark,
            seen,
        });
    }
    // Nobody is signed in by it. Whoever has the cookie of "Remember Me" is as the guard answers, which begins a new session
    // for them: that is the one to end.
    let said = laravel::task::timeout(i64::from(seconds_until(until)).seconds(), auth.user()).await;
    session.invalidate()?;
    let id = said
        .flatten()
        .map(|user| user.map(|user| seen.get_or_init(|| user).auth_id()));
    let id = id.map_err(|error| {
        error.context(
            "signing out a browser that has \"Remember Me\" and no session: the database didn't say whose it is, or what \
             listens to a sign-in wasn't through in time",
        )
    });

    Ok(Whose { id, mark: None, seen })
}

/// Whether no browser remembers them any more, once their account has a new token.
///
/// The token is all that is written while the account is held, and it is kept before anybody hears of it: what a listener of
/// the application's does, and how long it takes, comes after that. Each time the account is asked for it is read first.
/// What held it may have been another sign-out of theirs, which had the same to write.
async fn are_forgotten<U: AdminUser>(whose: Whose<U>, until: Instant) -> laravel::Result<bool> {
    let Some(id) = whose.id?.map(Arc::new) else {
        return Ok(true);
    };
    let mark = match whose.mark {
        Some((_, None)) => {
            return Err(laravel::Error::msg(
                "the session has no mark of a password beside its id",
            ));
        }
        Some((encrypter, Some(mark))) => Some((encrypter, mark)),
        None => None,
    };
    let seen = whose.seen;
    let written = soon(seconds_until(until), || {
        let (id, mark, seen) = (Arc::clone(&id), mark.clone(), Arc::clone(&seen));

        async move {
            let users = provider::<U>().await?;
            let Some(user) = users.find(&id).await? else {
                return Ok(None);
            };
            // As the guard does: a session from before a new password is nobody's, so whoever has one of those left makes no
            // browser of its owner's forget them.
            if mark.is_some_and(|(encrypter, mark)| !signed(&encrypter, &marked_by(&user), &mark)) {
                return Ok(Some(user));
            }
            let token = seen.get_or_init(|| user.clone()).remember_token();
            // Where nobody ever ticked "Remember Me" for the account, no browser has anything to forget.
            if token.is_none_or(str::is_empty) || token != user.remember_token() {
                return Ok(None);
            }
            if Person::of(&user).await?.is_there_to_change().await? {
                users.update_remember_token(&user, &another_token(&user)).await?;
            }

            Ok(None)
        }
    })
    .await?;
    if let Some(Some(user)) = &written {
        emit_later(user, CurrentDeviceLoggedOut { user: user.clone() });
    }

    Ok(written.is_some())
}

/// Has the browsers that remember a sign-in of whoever signed out forget it, and tells who listens. It is called once the
/// session ended, so that nothing it waits for is in the way of that. `false` when it isn't sure by `until` that no browser
/// remembers them: nothing is tried after that, and whoever signed out is told what is left.
pub(crate) async fn forgets<U: AdminUser>(whose: Whose<U>, until: Instant) -> bool {
    let seen = Arc::clone(&whose.seen);
    let said = timeout_at(until.into(), are_forgotten(whose, until)).await;
    let are_forgotten = said.map_err(laravel::Error::from).flatten().unwrap_or_else(|error| {
        laravel::report(error);

        false
    });
    let Some(user) = seen.get() else {
        if !are_forgotten {
            tracing::warn!(
                "Admin sign-out: it isn't known whose session it was. Other browsers that remember a sign-in of theirs still \
                 do, and a copy of this one's cookie of \"Remember Me\" works"
            );
        }

        return are_forgotten;
    };
    let person = user.auth_id().to_string();
    tracing::info!(user = %person, "Admin sign-out");
    if are_forgotten {
        emit_later(user, LoggedOut { user: user.clone() });
    } else {
        tracing::warn!(
            user = %person,
            "Admin sign-out: the account couldn't be written to. Other browsers that remember a sign-in of theirs still do"
        );
        emit_later(user, CurrentDeviceLoggedOut { user: user.clone() });
    }

    are_forgotten
}
