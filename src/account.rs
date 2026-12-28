//! What signing in and out writes on an account.
//!
//! The framework writes a new password hash, and the token that remembers a sign-in, with a statement that waits for as long
//! as something else holds the account: an import of the application's, a transaction that deletes somebody. Whoever waits
//! so has a connection, and one person in a few tabs would have all there are. So these ask for the account without waiting,
//! a few times with nothing in their hands between them, and go on without it when it isn't to be had.

use std::sync::Arc;
use std::time::{Duration, Instant};

use laravel::auth::Auth;
use laravel::auth::events::{CredentialsValidated, CurrentDeviceLoggedOut, LoggedOut};
use laravel::crypt::Encrypter;
use laravel::hash::{self, MAX_PASSWORD_BYTES, Password};
use laravel::session::Session;
use laravel::time::ToSpan;
use laravel_core::hash::check_login;
use laravel_http::auth::{Provider, USER_ID_KEY, signed};
use tokio::task::JoinHandle;
use tokio::time::timeout_at;

use crate::behind::change_within;
use crate::http::{emit, emit_later};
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

/// The user of `login` when `password` is theirs, as the framework's own [`Auth::validate`] finds them out: the same
/// statements, and the same time for an account that isn't there. A hash that is made in another way by now is made anew
/// here too, unless something else holds the account: then the next sign-in does it.
pub(crate) async fn validated<U: AdminUser>(login: &str, password: &Password) -> laravel::Result<Option<U>> {
    let users = provider::<U>().await?;
    let user = users.find_for_login(login).await?;
    let matches = check_login(password.as_str(), user.as_ref().and_then(U::auth_password)).await;
    let Some(user) = user.filter(|_| matches) else {
        return Ok(None);
    };
    let is_old = user.auth_password().is_some_and(hash::needs_rehash);
    let user = if is_old && password.as_str().len() <= MAX_PASSWORD_BYTES {
        hashed_anew(users, user, password).await?
    } else {
        Some(user)
    };
    if let Some(user) = &user {
        emit(CredentialsValidated { user: user.clone() }).await;
    }

    Ok(user)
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

/// Reads the account `id` for one that is to be over by `until`.
async fn reads<U: AdminUser>(id: U::Id, until: Instant) -> laravel::Result<Option<U>> {
    change_within(
        seconds_until(until),
        async move { provider::<U>().await?.find(&id).await },
    )
    .await
}

/// Whose session it was: somebody's, nobody's, or why nobody can say.
pub(crate) enum Whose<U> {
    /// The database is asked, by the id that the session had.
    Asked(JoinHandle<laravel::Result<Option<U>>>),
    /// The framework said it, of whoever has nothing but the cookie of "Remember Me".
    Remembered(laravel::Result<Option<U>>),
}

/// The framework's mark of the password that somebody signed in with, beside [`USER_ID_KEY`] in the session.
const FINGERPRINT: &str = "_auth.web.fingerprint";

/// Ends `session` before anything is waited for, and gives what says whose it was. All of the sign-out is to be over by
/// `until`.
///
/// The framework's guard isn't asked where there is a session. It would tell the application that somebody is signed in and
/// wait for whoever listens to that, and its statement has no limit at the server: enough of them that wait for a table fill
/// it. So the id is taken from the session, and the account is read in a change with a limit.
pub(crate) async fn ends<U: AdminUser>(
    auth: Auth<U>,
    session: &Session,
    encrypter: &Encrypter,
    until: Instant,
) -> laravel::Result<Whose<U>> {
    let Some(id) = session.get::<U::Id>(USER_ID_KEY) else {
        // Nobody is signed in by it. Whoever has the cookie of "Remember Me" is as the guard answers, which begins a new
        // session for them: that is the one to end.
        let said = laravel::task::timeout(i64::from(seconds_until(until)).seconds(), auth.user()).await;
        session.invalidate()?;

        return Ok(Whose::Remembered(said.flatten()));
    };
    let mark = session.get::<String>(FINGERPRINT);
    session.invalidate()?;
    let encrypter = encrypter.clone();

    Ok(Whose::Asked(laravel::task::spawn(async move {
        let mark = mark.ok_or_else(|| laravel::Error::msg("the session has no mark of a password beside its id"))?;
        let Some(user) = reads::<U>(id, until).await? else {
            return Ok(None);
        };
        // As the guard does: a session from before a new password is nobody's, so whoever has one of those left makes no
        // browser of its owner's forget them.
        let password = user.auth_password().map_or("", |hash| hash.as_str());
        if signed(&encrypter, password.as_bytes(), &mark) {
            return Ok(Some(user));
        }
        emit_later(&user, CurrentDeviceLoggedOut { user: user.clone() });

        Ok(None)
    })))
}

impl<U: AdminUser> Whose<U> {
    /// Whose it was, as far as that is known by `until`. The log says why it isn't.
    async fn said(self, until: Instant) -> Option<Option<U>> {
        let (said, why) = match self {
            Self::Asked(mut asked) => {
                let said = match timeout_at(until.into(), &mut asked).await {
                    Ok(said) => said.map_err(laravel::Error::from).flatten(),
                    Err(late) => Err(late.into()),
                };
                asked.abort();

                (said, "the database didn't say whose session it was")
            }
            Self::Remembered(said) => (
                said,
                "the browser had \"Remember Me\" and no session, and the database didn't say whose it is, or what listens to \
                 a sign-in wasn't through in time",
            ),
        };

        said.inspect_err(|_| {
            tracing::warn!(
                "Admin sign-out: {why}. Other browsers that remember a sign-in of theirs still do, and a copy of this one's \
                 cookie of \"Remember Me\" works"
            );
        })
        .map_err(laravel::report)
        .ok()
    }
}

/// Has the browsers that remember a sign-in of whoever signed out forget it, and tells who listens. `false` when it isn't
/// sure by `until` that they do: nothing is tried after that, and whoever signed out is told what is left.
pub(crate) async fn forgets<U: AdminUser>(whose: Whose<U>, until: Instant) -> bool {
    let user = match whose.said(until).await {
        Some(Some(user)) => user,
        Some(None) => return true,
        None => return false,
    };
    let person = user.auth_id().to_string();
    tracing::info!(user = %person, "Admin sign-out");
    let is_forgotten = match timeout_at(until.into(), is_forgotten(&user, until)).await {
        Ok(Ok(is_forgotten)) => is_forgotten,
        Ok(Err(error)) => {
            laravel::report(error);

            false
        }
        Err(_) => false,
    };
    if is_forgotten {
        emit_later(&user, LoggedOut { user: user.clone() });
    } else {
        tracing::warn!(
            user = %person,
            "Admin sign-out: the account couldn't be written to. Other browsers that remember a sign-in of theirs still do"
        );
        emit_later(&user, CurrentDeviceLoggedOut { user: user.clone() });
    }

    is_forgotten
}

/// Whether no browser remembers `user` any more, once their account has a new token.
///
/// The token is all that is written while the account is held, and it is kept before anybody hears of it: what a listener of
/// the application's does, and how long it takes, comes after that.
async fn is_forgotten<U: AdminUser>(user: &U, until: Instant) -> laravel::Result<bool> {
    if user.remember_token().is_none_or(str::is_empty) {
        // Nobody ever ticked "Remember Me" for this account, so no browser has anything to forget.
        return Ok(true);
    }
    let (users, person) = (provider::<U>().await?, Person::of(user).await?);
    let written = soon(seconds_until(until), || {
        let (users, person, user) = (users.clone(), person.clone(), user.clone());

        async move {
            if person.is_there_to_change().await? {
                let token = laravel::str::random(TOKEN_LENGTH);
                users.update_remember_token(&user, &token).await?;
            }

            Ok(())
        }
    });
    if written.await?.is_some() {
        return Ok(true);
    }
    // What held the account may have been another sign-out of theirs, which had the same to write.
    let now = reads::<U>(user.auth_id(), until).await?;

    Ok(now.is_none_or(|now| now.remember_token() != user.remember_token()))
}
