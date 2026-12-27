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
use laravel::cache;
use laravel::config::session::Driver;
use laravel::hash::{self, MAX_PASSWORD_BYTES, Password};
use laravel::http::Request;
use laravel::session::Session;
use laravel::time::ToSpan;
use laravel_core::hash::check_login;
use laravel_http::auth::Provider;
use tokio::sync::Semaphore;
use tokio::time::timeout_at;

use crate::behind::change_within;
use crate::code::REMEMBER_ME;
use crate::http::{ASKING_ENDS, emit, emit_later};
use crate::lost_password::provider;
use crate::resource::checksum;
use crate::sign_in::{Held, Person};
use crate::user::AdminUser;

/// How long each of these has at the database, in seconds.
const TAKES: u16 = 5;

/// How long an account that something holds is asked for: another tab's sign-in has it for some milliseconds. The time in
/// between begins with this and doubles, so that a flood of these asks for little.
const ASKED_FOR: Duration = Duration::from_millis(500);
const ASKED_AGAIN: Duration = Duration::from_millis(10);

const TOKEN_LENGTH: usize = 60;

/// Makes `change`, which holds an account alone, and `None` when that isn't to be had.
async fn soon<T: Send + 'static, F>(change: impl Fn() -> F) -> laravel::Result<Option<T>>
where
    F: Future<Output = laravel::Result<T>> + Send + 'static,
{
    let began = Instant::now();
    let mut wait = ASKED_AGAIN;
    loop {
        match change_within(TAKES, change()).await {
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
    let written = soon(|| {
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
    let signed_in = soon(|| {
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

/// Ends the session of whoever is signed in by it, and has the browsers that remember a sign-in of theirs forget it: `false`
/// when that couldn't be written on their account. It isn't tried later: whoever signed out is told what is left.
pub(crate) async fn leave<U: AdminUser>(auth: &Auth<U>, session: &Session) -> laravel::Result<bool> {
    let whose = laravel::task::timeout(i64::from(TAKES).seconds(), auth.user());
    match whose.await.flatten() {
        Ok(Some(user)) => {
            tracing::info!(user = %user.auth_id().to_string(), "Admin sign-out");

            sign_out(session, user).await
        }
        Ok(None) => session.invalidate().map(|()| true),
        Err(error) => {
            session.invalidate()?;
            laravel::report(error);
            tracing::warn!(
                "Admin sign-out: the database didn't say whose session it was. The session is ended, and other browsers that \
                 remember a sign-in of theirs still do"
            );

            Ok(false)
        }
    }
}

/// Ends `session`, which is `user`'s, and gives their account a new token, without which no browser remembers them.
///
/// The token is all that is written while the account is held, and it is kept before anybody hears of it: what a listener of
/// the application's does, and how long it takes, comes after that.
async fn sign_out<U: AdminUser>(session: &Session, user: U) -> laravel::Result<bool> {
    session.invalidate()?;
    if user.remember_token().is_none_or(str::is_empty) {
        // Nobody ever ticked "Remember Me" for this account, so no browser has anything to forget.
        emit_later(LoggedOut { user });

        return Ok(true);
    }
    let (users, person) = (provider::<U>().await?, Person::of(&user).await?);
    let written = soon(|| {
        let (users, person, user) = (users.clone(), person.clone(), user.clone());

        async move {
            if person.is_there_to_change().await? {
                let token = laravel::str::random(TOKEN_LENGTH);
                users.update_remember_token(&user, &token).await?;
            }

            Ok(())
        }
    });
    let is_written = match written.await {
        Ok(written) => written.is_some(),
        Err(error) => {
            laravel::report(error);

            false
        }
    };
    if is_written {
        emit_later(LoggedOut { user });
    } else {
        tracing::warn!(
            user = person.id(),
            "Admin sign-out: the session is ended, and the account couldn't be written to. Other browsers that remember a \
             sign-in of theirs still do"
        );
        emit_later(CurrentDeviceLoggedOut { user });
    }

    Ok(is_written)
}

/// How long a browser that signed out may have requests on their way still, in minutes.
const ON_THEIR_WAY: i64 = 10;

/// How long the cache has to say what follows, or to take it. When it doesn't, all is as without it: nobody who may come in
/// is kept out for that.
const CACHE_TAKES: Duration = Duration::from_secs(1);

/// Notes that this browser signed out, where its account couldn't be written to. The cookie of "Remember Me" that another
/// tab of it sent is good still, and that request isn't to sign it in again; nor is one that came in on the session and
/// isn't all there to change anything.
pub(crate) async fn keep_out(request: &Request) {
    let config = laravel::config();
    let both = [REMEMBER_ME, config.session.cookie.as_str()];
    let theirs = both.iter().filter_map(|name| request.cookie(name)).collect();
    in_time(note(theirs)).await;
}

async fn note(cookies: Vec<String>) -> laravel::Result<()> {
    for cookie in cookies {
        cache::put(&kept_out(&cookie), true, ON_THEIR_WAY.minutes()).await?;
    }

    Ok(())
}

/// Notes that the session is over that this request came in on, where the framework gives no way to ask for one: a request
/// that came in on it may not be all there yet, and is to change nothing. Nobody waits for it.
pub(crate) fn note_the_end(request: &Request) {
    let config = laravel::config();
    if sessions_can_be_asked_for() {
        return;
    }
    if let Some(session) = request.cookie(&config.session.cookie) {
        laravel::task::spawn(async move {
            in_time(note(vec![session])).await;
        });
    }
}

/// Whether it can be asked if a session is there: its row for the framework's `database` driver, its file for `file`.
pub(crate) fn sessions_can_be_asked_for() -> bool {
    matches!(laravel::config().session.driver, Driver::Database | Driver::File)
}

/// Whether this request signed its browser in by the cookie of one that signed out. The cache is asked when a session was
/// opened by such a cookie, and at no other request.
pub(crate) async fn is_kept_out(request: &Request) -> bool {
    match request.cookie(REMEMBER_ME) {
        Some(cookie) if opened_a_session(request) => is_out(&cookie).await,
        _ => false,
    }
}

/// Whether [`keep_out`] noted `cookie`, the one of "Remember Me" or a session's id.
pub(crate) async fn is_out(cookie: &str) -> bool {
    let noted = kept_out(cookie);

    in_time(async move { cache::has(&noted).await }).await.unwrap_or(false)
}

/// Whether the session is one that this request opened, by the cookie of "Remember Me".
pub(crate) fn opened_a_session(request: &Request) -> bool {
    let had = request.cookie(&laravel::config().session.cookie);

    request
        .session()
        .is_ok_and(|session| had.is_none_or(|had| had != session.id()))
}

/// The one question of these that the cache is asked at a time. It runs by itself, and has the place until the cache
/// answered: a cache in the database whose table is held, or a server that says nothing, costs one connection. Given up
/// with whoever asked, each would leave its connection waiting there and the next one open another, until nobody's page
/// finds any.
static ASKS: Semaphore = Semaphore::const_new(1);

async fn in_time<T: Send + 'static>(asked: impl Future<Output = laravel::Result<T>> + Send + 'static) -> Option<T> {
    let until = Instant::now() + CACHE_TAKES;
    // Whoever finds the place taken for all of that time goes on without. That the cache says nothing is in the log already,
    // by whoever has the place.
    let place = timeout_at(until.into(), ASKS.acquire()).await.ok()?.ok()?;
    let asked = laravel::task::spawn(async move {
        let _place = place;

        laravel::task::timeout(ASKING_ENDS, asked).await.flatten()
    });
    let error = match timeout_at(until.into(), asked).await {
        Ok(Ok(Ok(said))) => return Some(said),
        Ok(Ok(Err(error))) => format!("{error:#}"),
        Ok(Err(error)) => error.to_string(),
        Err(_) => format!("it said nothing for {} s", CACHE_TAKES.as_secs()),
    };
    tracing::warn!(
        error,
        "Admin sign-out: the cache couldn't be asked who signed out, or told. Another tab of theirs that was loading may be \
         signed in again"
    );

    None
}

fn kept_out(cookie: &str) -> String {
    format!("admin-signed-out:{}", checksum(cookie))
}
