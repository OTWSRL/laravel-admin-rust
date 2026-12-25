//! What a package may ask about the application's mail, and how it marks a mail that is nobody
//! else's to read.
//!
//! The admin sends no mail. But whoever sends a sign-in code or a link that sets a password has
//! questions that no package can answer for all the others, and here is one place for them:
//!
//! - **Does this site's mail reach people?** A new application writes its mail into the log. A
//!   code sent there reaches nobody it is for, and whoever reads logs. [`reaches_people`] says
//!   whether that is so, whatever package sends the mail.
//! - **May this mail be kept?** A package that keeps what is sent, a log of mails say, must not
//!   keep a code or a link that opens an account. [`Private`] says so on the mail itself.
//! - **Who has to hear of it?** When something changed that is about the whole site, the one who
//!   changed it is the last to tell: it may be somebody with their session. [`managers`] are the
//!   people to write to.
//!
//! ```ignore
//! use otwdesign_admin::mail::{self, Private, Reach};
//!
//! match mail::reaches_people().await {
//!     Reach::People => laravel::mail::to(address).send(Message::new().subject(subject).text(code).with(Private)).await?,
//!     // Say that no code can be sent. Never let somebody in for it.
//!     Reach::Nobody | Reach::CantTell => return Ok(Err("No code can be sent right now.")),
//! };
//! ```

use std::pin::Pin;

use laravel::config::mail::MailerConfig;
use laravel::mail::TransportOption;
use laravel::time::ToSpan;
use serde::{Deserialize, Serialize};

use crate::registry::Admin;
use crate::section::standing;
use crate::sign_in::{Pending, Person};
use crate::user::AdminUser;

/// How long a package has to say whether its mailer reaches people, in seconds. Somebody waits
/// for a page or for a code while it is asked.
const CHECK_TAKES: i64 = 2;

/// How deep one mailer may stand behind another: a failover that names a failover, a package's
/// mailer in front of the one it took the place of. Nobody's goes so deep; it only has to end.
const DEEPEST: usize = 8;

tokio::task_local! {
    /// How many mailers stand in front of the one being asked about.
    static IN_FRONT: usize;
}

/// Whether a mail reaches the person it is addressed to: see [`reaches_people`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum Reach {
    /// It is handed to somebody who delivers it.
    People,
    /// It is not, for certain: it is written into the log, or nothing was ever set up to send it, as on
    /// a new site.
    ///
    /// A package may open a door for this: somebody who could only ever be sent a code, and whom none
    /// can reach, may have to be let in to set the site's mail up. So it is said of nothing else, and
    /// not of a mailer that stands still for the moment.
    Nobody,
    /// It couldn't be said: what had to be asked failed, or took too long.
    ///
    /// It is not a "no". A person who gets their sign-in codes by mail still gets them by mail
    /// when the database is slow for a minute, and to let them in without one would let in
    /// whoever has their password. So take the side that opens nothing: no code can be sent now,
    /// and everything that asks for one still asks.
    CantTell,
}

impl Reach {
    /// Whether it is [`People`](Self::People), and nothing less.
    #[must_use]
    pub const fn is_people(self) -> bool {
        matches!(self, Self::People)
    }

    /// Of two mailers that may both be given the same mail, what is true whichever gets it. One
    /// that reaches nobody would be given the code when the other fails, so that isn't "people".
    /// Nor is it "nobody", which is said of a site that sends no mail at all: the other one may
    /// send it, or can't tell.
    const fn and(self, other: Self) -> Self {
        match (self, other) {
            (Self::Nobody, Self::Nobody) => Self::Nobody,
            (Self::People, Self::People) => Self::People,
            _ => Self::CantTell,
        }
    }
}

/// Marks a mail whose content is for whoever it is addressed to and for nobody else: one with a
/// sign-in code in it, a link that sets a password, a link that proves an address.
///
/// It changes nothing about how the mail is sent. It tells whatever keeps mails, such as a log of
/// what was sent, to keep neither the content nor the subject of this one, whatever its settings
/// say. It goes with the mail through the queue.
///
/// ```ignore
/// let mail = Message::new().subject("Your code").text(text).with(otwdesign_admin::mail::Private);
/// ```
///
/// A package that doesn't use the admin marks its mails all the same: what counts is the name
/// `mail.private`, which these lines of its own give it.
///
/// ```
/// #[derive(serde::Serialize, serde::Deserialize)]
/// struct Private;
///
/// impl laravel::mail::TransportOption for Private {
///     const NAME: &'static str = "mail.private";
/// }
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Private;

impl TransportOption for Private {
    const NAME: &'static str = "mail.private";
}

impl Private {
    /// Whether `email` carries the mark. A mark that is there and can't be read counts: whoever
    /// wrote it meant something by the name.
    #[must_use]
    pub fn marks(email: &laravel::mail::Email) -> bool {
        !matches!(email.option::<Self>(), Ok(None))
    }
}

/// Says whether a package's own mailer reaches people. A package that registers a mail driver
/// with the framework registers this beside it: [`Admin::mail_driver`].
///
/// ```ignore
/// struct Post;
///
/// impl MailCheck for Post {
///     async fn reaches_people(&self) -> laravel::Result<bool> {
///         Ok(post_office().await?.is_open())
///     }
/// }
///
/// // In the provider's `register`, beside `app.mail().extend("post", ..)`:
/// app.admin().mail_driver("post", Post);
/// ```
pub trait MailCheck: Send + Sync + 'static {
    /// Whether a mail given to this mailer now would go to the person it is addressed to, as far
    /// as can be known without sending one. Say no only for a mailer that was never set up to
    /// reach anybody. One that somebody switched off, or whose key can't be read, stands still for
    /// the moment, and people may be let in without a code for a no: fail for it, and for what
    /// can't be found out. An error, like an answer that takes longer than two seconds, is
    /// [`Reach::CantTell`].
    ///
    /// Nothing is held while it is asked. Ask nothing of a service on the network: this is asked
    /// while somebody signs in.
    ///
    /// A mailer that stands in front of another answers with
    /// [`mailer_reaches_people`] for the one behind it: [`check_of`] does that.
    fn reaches_people(&self) -> impl Future<Output = laravel::Result<bool>> + Send;
}

/// A [`MailCheck`]'s answer about a mailer that stands behind the one being asked about.
///
/// # Errors
///
/// Fails when it can't be told, which the mailer in front then can't tell either.
pub async fn check_of(mailer: &str) -> laravel::Result<bool> {
    match mailer_reaches_people(mailer).await {
        Reach::People => Ok(true),
        Reach::Nobody => Ok(false),
        Reach::CantTell => Err(laravel::Error::msg(
            "it can't be told whether the mailer behind this one reaches people",
        )),
    }
}

/// A [`MailCheck`] behind a pointer.
pub(crate) trait AnyCheck: Send + Sync {
    fn reaches_people(&self) -> Pending<'_, bool>;
}

impl<C: MailCheck> AnyCheck for C {
    fn reaches_people(&self) -> Pending<'_, bool> {
        Box::pin(MailCheck::reaches_people(self))
    }
}

/// Whether the application's mail reaches the people it is addressed to, by the mailer it sends
/// with unless told otherwise (`MAIL_MAILER`).
///
/// It is read from the application's configuration:
///
/// - a mailer whose driver has a [`MailCheck`] is asked of that. So an application that put a driver of
///   its own in the place of one of the framework's, `log` say, registers one for that name;
/// - the `log` mailer, which a new application has, reaches nobody;
/// - a failover reaches people when every one of its mailers does, and nobody when none does. One
///   that ends in the log writes there what the others couldn't send: that is [`Reach::CantTell`],
///   and so is one that goes round in a circle;
/// - for a name that stands for no mailer and for `resend` without a key it can't be told either:
///   somebody set something up, and it doesn't work;
/// - any other mailer reaches people, and so does a driver without a check.
///
/// No mail is sent to find out, so it says nothing of a wrong key or an address that doesn't
/// exist. It never fails: what can't be found out is [`Reach::CantTell`], with the reason in the
/// log.
pub async fn reaches_people() -> Reach {
    let mailer = laravel::config().mail.default.clone();

    mailer_reaches_people(&mailer).await
}

/// The same for the mailer named `mailer`, for a package that sends through one of its own
/// choosing.
pub async fn mailer_reaches_people(mailer: &str) -> Reach {
    reach_of(mailer.to_owned()).await
}

/// On the heap, since a mailer may ask about the one behind it.
fn reach_of(mailer: String) -> Pin<Box<dyn Future<Output = Reach> + Send>> {
    Box::pin(async move {
        let in_front = IN_FRONT.try_with(|depth| *depth).unwrap_or(0);
        if in_front >= DEEPEST {
            return Reach::CantTell;
        }

        IN_FRONT.scope(in_front + 1, asked(mailer)).await
    })
}

async fn asked(mailer: String) -> Reach {
    let config = laravel::config();
    let Some(definition) = config.mail.mailers.get(&mailer) else {
        tracing::warn!(mailer, "Admin: the site's mail settings name a mailer that isn't there");
        return Reach::CantTell;
    };
    let check = match laravel::resolve::<Admin>().await {
        Ok(admin) => admin.mail_check(definition.driver()),
        Err(error) => {
            tracing::error!(mailer, %error, "Admin: it can't be told whether the site's mail reaches people");
            return Reach::CantTell;
        }
    };
    if let Some(check) = check {
        return said_of(&mailer, definition.driver(), &*check).await;
    }

    match definition {
        MailerConfig::Log => Reach::Nobody,
        MailerConfig::Resend(settings) if settings.key.trim().is_empty() => Reach::CantTell,
        MailerConfig::Failover(failover) => {
            let Some((first, others)) = failover.mailers.split_first() else {
                return Reach::CantTell;
            };
            let mut reach = reach_of(first.clone()).await;
            for other in others {
                reach = reach.and(reach_of(other.clone()).await);
            }
            reach
        }
        _ => Reach::People,
    }
}

/// What the package that registered `check` for `driver` says of it.
async fn said_of(mailer: &str, driver: &str, check: &dyn AnyCheck) -> Reach {
    match laravel::task::timeout(CHECK_TAKES.seconds(), standing(|| check.reaches_people())).await {
        Ok(Ok(true)) => Reach::People,
        Ok(Ok(false)) => Reach::Nobody,
        Ok(Err(error)) => {
            tracing::error!(
                mailer,
                driver,
                error = format!("{error:#}"),
                "Admin: a mailer's own check failed, so it can't be told whether the site's mail reaches people"
            );
            Reach::CantTell
        }
        Err(_) => {
            tracing::error!(
                mailer,
                driver,
                "Admin: a mailer's own check didn't answer in {CHECK_TAKES} seconds, so it can't be told whether the \
                 site's mail reaches people"
            );
            Reach::CantTell
        }
    }
}

/// How many managers are written to. A site has a few.
const MOST_MANAGERS: usize = 200;

/// The people who manage users now, by any role or grant, two hundred of them at most: for a mail that
/// all of them should get, since something changed that is about the whole site. Where its mail goes,
/// say: whoever turned that to themselves, with one manager's session, is seen by the others.
///
/// ```ignore
/// // Inside the change, so that they are written to by the addresses they had before it.
/// let people = otwdesign_admin::mail::managers::<User>().await?;
/// laravel::db::after_commit(async move || tell(people).await).await?;
/// ```
///
/// It is five or six statements, and three more for each five hundred people who may edit users. It reads
/// from the database that is written to.
///
/// # Errors
///
/// Fails with the database.
pub async fn managers<U: AdminUser>() -> laravel::Result<Vec<Person>> {
    let users = crate::users::managers::<U>(MOST_MANAGERS).await?;
    let mut people = Vec::with_capacity(users.len());
    for user in &users {
        people.push(Person::of(user).await?);
    }

    Ok(people)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_mailers_reach_people_when_both_do() {
        use Reach::{CantTell, Nobody, People};

        for (first, second, both) in [
            (People, People, People),
            (Nobody, Nobody, Nobody),
            (People, Nobody, CantTell),
            (Nobody, People, CantTell),
            (Nobody, CantTell, CantTell),
            (CantTell, Nobody, CantTell),
            (People, CantTell, CantTell),
            (CantTell, CantTell, CantTell),
        ] {
            assert_eq!(first.and(second), both, "{first:?} and {second:?}");
        }
    }
}
