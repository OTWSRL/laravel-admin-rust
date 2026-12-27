//! What signing in and out writes on an account.
//!
//! The framework writes a new password hash, and the token that remembers a sign-in, with a statement that waits for as long
//! as something else holds the account: an import of the application's, a transaction that deletes somebody. Whoever waits
//! so has a connection, and one person in a few tabs would have all there are. So these ask for the account without waiting,
//! a few times with nothing in their hands between them, and go on without it when it isn't to be had.

use std::collections::HashSet;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use laravel::auth::Auth;
use laravel::auth::events::{CredentialsValidated, LoggedOut};

use laravel::hash::{self, MAX_PASSWORD_BYTES, Password};
use laravel::session::Session;
use laravel::time::ToSpan;
use laravel_core::hash::check_login;
use laravel_http::auth::Provider;

use crate::behind::change_within;
use crate::http::emit;
use crate::lost_password::provider;
use crate::registry::Admin;
use crate::sign_in::{Held, Person};
use crate::user::AdminUser;

/// How long each of these has at the database, in seconds.
const TAKES: u16 = 5;

/// How long an account that something holds is asked for: another tab's sign-in has it for some milliseconds. The time in
/// between begins with this and doubles, so that a flood of these asks for little.
const ASKED_FOR: Duration = Duration::from_millis(500);
const ASKED_AGAIN: Duration = Duration::from_millis(10);

/// How long after a sign-out the account is asked for again, twice as long after each time, and no longer than this.
const FIRST_AGAIN: Duration = Duration::from_millis(200);
const AT_LEAST_EVERY: Duration = Duration::from_secs(5);
/// How long that goes on.
const FOR_AS_LONG_AS: Duration = Duration::from_secs(60 * 60);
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

/// Whose sign-outs aren't written on their accounts yet, by their ids.
#[derive(Debug, Clone, Default)]
pub(crate) struct Owed(Arc<Mutex<HashSet<String>>>);

impl Owed {
    fn ids(&self) -> MutexGuard<'_, HashSet<String>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Notes one, and says whether nobody had.
    fn note(&self, id: &str) -> bool {
        self.ids().insert(id.to_owned())
    }

    fn is_tried(&self, id: &str) {
        self.ids().remove(id);
    }
}

/// Ends the session, and says whether every other browser that remembered a sign-in of the person's forgets it too. That is
/// written on their account, and the session ends whatever becomes of it: the answer takes away this browser's cookies.
pub(crate) async fn leave<U: AdminUser>(auth: &Auth<U>, session: &Session) -> laravel::Result<bool> {
    let whose = laravel::task::timeout(i64::from(TAKES).seconds(), auth.user());
    match whose.await.flatten() {
        Ok(Some(user)) => {
            tracing::info!(user = %user.auth_id().to_string(), "Admin sign-out");

            sign_out(auth, &user).await
        }
        Ok(None) => auth.logout().await.map(|()| true),
        Err(error) => {
            session.invalidate()?;
            laravel::report(error);
            tracing::error!(
                "Admin sign-out: the database didn't say whose session it was. The session is ended, and nothing was \
                 written on the account, so other browsers that remember a sign-in of theirs stay signed in"
            );

            Ok(false)
        }
    }
}

/// Signs `user` out. With a new token on the account every other browser that remembered a sign-in forgets it: `true` when
/// that is written. While something else holds the account it is written once that is through, by a task that holds nothing
/// until then, and nobody knows now whether it will be.
pub(crate) async fn sign_out<U: AdminUser>(auth: &Auth<U>, user: &U) -> laravel::Result<bool> {
    let person = Person::of(user).await?;
    let signed_out = soon(|| {
        let (auth, person) = (auth.clone(), person.clone());

        async move {
            person.is_there_to_change().await?;

            auth.logout().await
        }
    });
    match signed_out.await {
        Ok(Some(())) => return Ok(true),
        Ok(None) => {}
        Err(error) => laravel::report(error),
    }
    auth.logout_current_device().await?;
    let owed = laravel::resolve::<Admin>().await?.rooms().owed.clone();
    if owed.note(person.id()) {
        tracing::warn!(
            user = person.id(),
            "Admin sign-out: the account couldn't be written to. Other browsers that remember a sign-in of theirs stay \
             signed in until a line says that it was written"
        );
        let one = Later {
            owed,
            user: user.clone(),
            person,
            since: tokio::time::Instant::now(),
            first: None,
        };
        one.after(FIRST_AGAIN);
    }

    Ok(false)
}

/// A sign-out that is still to be written on the account.
struct Later<U> {
    owed: Owed,
    user: U,
    person: Person,
    since: tokio::time::Instant,
    /// The first try's own: each one after that begins in it, and not in the one before, hundreds deep after an hour.
    first: Option<tracing::Span>,
}

impl<U: AdminUser> Later<U> {
    /// Tries it after `time`. Each time is a task of its own, so that an application that stops waits for one and no more.
    fn after(mut self, time: Duration) {
        let id = self.person.id().to_owned();
        let first = self.first.clone().unwrap_or_else(tracing::Span::none);
        let begun = first.in_scope(|| {
            laravel::task::background(async move {
                self.first.get_or_insert_with(tracing::Span::current);
                tokio::time::sleep(time).await;
                self.try_it(time).await;

                Ok(())
            })
        });
        if let Err(error) = begun {
            tracing::error!(user = id, %error, "{STAY}");
        }
    }

    async fn try_it(self, waited: Duration) {
        // In front of it: a sign-out from here on has a task of its own.
        self.owed.is_tried(self.person.id());
        let Err(error) = self.once().await else {
            tracing::info!(
                user = self.person.id(),
                "Admin sign-out: written on the account, and other browsers of theirs are signed out"
            );
            return;
        };
        if self.since.elapsed() >= FOR_AS_LONG_AS {
            tracing::error!(user = self.person.id(), %error, "{STAY}");
            return;
        }
        // Whoever signed out since goes on with it.
        if self.owed.note(self.person.id()) {
            self.after((waited * 2).min(AT_LEAST_EVERY));
        }
    }

    async fn once(&self) -> laravel::Result<()> {
        let users = provider::<U>().await?;
        let token = laravel::str::random(TOKEN_LENGTH);
        let (person, user) = (self.person.clone(), self.user.clone());

        change_within(TAKES, async move {
            if person.is_there_to_change().await? {
                users.update_remember_token(&user, &token).await?;
                emit(LoggedOut { user }).await;
            }

            Ok(())
        })
        .await
    }
}

const STAY: &str = "Admin sign-out: it was never written on the account, so other browsers that remember a sign-in of theirs \
                    stay signed in. Another sign-out ends them, and so does a new password";
