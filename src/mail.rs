//! What a package may ask about the application's mail, and how it marks a mail that is nobody
//! else's to read.
//!
//! The admin sends no mail. But whoever sends a sign-in code or a link that sets a password has
//! questions that no package can answer for all the others, and here is one place for them:
//!
//! - **Does this site's mail reach people?** A new application writes its mail into the log. A
//!   code sent there reaches nobody it is for, and whoever reads logs. [`reaches_people`] says
//!   whether that is so, whatever package sends the mail.
//! - **May a page promise a mail?** Not while somebody has switched the site's mail off.
//!   [`leaves_site`] says whether one may still arrive.
//! - **May this mail be kept?** A package that keeps what is sent, a log of mails say, must not
//!   keep a code or a link that opens an account. [`Private`] says so on the mail itself.
//! - **Which mail can't wait?** A mailer that has more mails than its server takes at once has to choose.
//!   [`Awaited`] marks the ones somebody waits for who has given their password, and [`Line`] keeps the mails of
//!   one page from standing in the way of another's.
//! - **Where does a link in it lead?** To the address the site is set to have, and never to the one a request
//!   claims: [`whole_address`].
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

use std::borrow::Cow;
use std::fmt;
use std::pin::Pin;
use std::sync::{Arc, Once};

use laravel::config::mail::MailerConfig;
use laravel::container::Registrar;
use laravel::mail::{Address, Drivers, Email, SentMessage, Transport, TransportOption};
use laravel::time::ToSpan;
use serde::{Deserialize, Serialize};

use crate::registry::{Admin, RegistersAdmin};
use crate::section::standing;
use crate::sign_in::{Pending, Person};
use crate::user::AdminUser;

/// How long a package has to say whether its mailer reaches people, in seconds. Somebody waits
/// for a page or for a code while it is asked.
const CHECK_TAKES: i64 = 2;

/// The framework's driver that writes a mail into the log.
const LOG: &str = "log";

/// How deep one mailer may stand behind another: a failover that names a failover, a package's
/// mailer in front of the one it took the place of. Nobody's goes so deep; it only has to end.
const DEEPEST: usize = 8;

tokio::task_local! {
    /// How many mailers stand in front of the one being asked about.
    static IN_FRONT: usize;
}

/// `address` as somebody finds it who isn't on the site: for a link in a mail, in a text message or in a feed. It stands
/// under the address the application is set to have (`APP_URL`), and never under the one a request came to, which whoever
/// sends the request chooses. The framework's `url::to` answers that one inside a request.
///
/// It is for what tells an author where something of theirs is: a screen of the admin
/// ([`AdminConfig::url`](crate::AdminConfig::url)) and a page of the site ([`SiteAddress::of`](crate::SiteAddress::of)). A
/// `?` and a `#` stay in it.
///
/// ```ignore
/// use otwdesign_admin::AdminConfig;
/// use otwdesign_admin::mail::whole_address;
///
/// // https://example.com/admin/site-notices?view=waiting
/// let list = whole_address(&laravel::config().section::<AdminConfig>().url("site-notices?view=waiting"));
/// // https://example.com/blog/hello
/// let page = address.of("hello").map(|page| whole_address(&page));
/// ```
///
/// A path stays on this site whatever is in it. An address that begins with `https://` or `http://` is whole already and
/// is answered as it is, since a site can be on another host than its admin. So hand it no text that a visitor sent.
#[must_use]
pub fn whole_address(address: &str) -> String {
    under(&laravel::config().app.url, address)
}

/// `address` under `site`, or as it is where it is whole. The slash between them is written here: without one, what
/// begins with a dot or an `@` would be part of the host's name.
fn under(site: &str, address: &str) -> String {
    if address.starts_with("https://") || address.starts_with("http://") {
        return address.to_owned();
    }

    format!("{}/{}", site.trim_end_matches('/'), address.trim_start_matches('/'))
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

/// Marks a mail that somebody waits for at a page, and that nobody can have sent who hasn't shown who they are: a
/// sign-in code, which goes out after the right password.
///
/// A mail server takes a few mails at a time, so a mailer that has more of them has to choose. One that knows this
/// mark lets such a mail go before all others. **Never put it on a mail that a stranger can have sent**, such as the
/// link of a page that asks for an address: whoever sends thousands of those would hold up everybody's sign-in
/// codes. That one is [`Private`] and no more.
///
/// It says nothing of who may read the mail, so a code has both marks:
///
/// ```ignore
/// let mail = Message::new().subject("Your code").text(text).with(Private).with(Awaited);
/// ```
///
/// What counts is the name `mail.awaited`, as with the other one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Awaited;

impl TransportOption for Awaited {
    const NAME: &'static str = "mail.awaited";
}

impl Awaited {
    /// Whether `email` carries the mark, whoever's type of the name it is.
    #[must_use]
    pub fn marks(email: &laravel::mail::Email) -> bool {
        !matches!(email.option::<Self>(), Ok(None))
    }
}

/// Names the line a mail stands in where a mailer has more of them than its server takes at once.
///
/// A page that sends mail for whoever asks, such as one with a form to write to the shop, or one that sends a link to
/// the address somebody types, can be asked a thousand times a minute. A mailer that knows this mark lets the lines
/// take turns, so a page that is flooded holds up its own mails and nobody else's. Give each such page a line of its
/// own, and one to each mail that mustn't wait behind them. All mails without a line stand in one, so a flood of any
/// of these leaves nothing for the others.
///
/// ```ignore
/// // In a provider's `register`, or in the application's `with_services`: a name that wasn't said there doesn't count.
/// app.admin().mail_line("shop.orders");
///
/// let mail = Message::new().subject("Your order").text(text).with(Line::of("shop.orders"));
/// ```
///
/// A line is as good as its page: whoever may ask it as often as they like fills it for everybody who stands in it. So
/// limit how often one visitor may ask, as the framework's `throttle` does.
///
/// What counts is the name `mail.line` and the text it holds, as with the other marks. This package's own links to a
/// new password stand in the line `admin.new-password`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Line(Cow<'static, str>);

impl TransportOption for Line {
    const NAME: &'static str = "mail.line";
}

impl Line {
    /// The line `name`. It stands in the program, so nobody who fills in a form makes one more.
    #[must_use]
    pub const fn of(name: &'static str) -> Self {
        Self(Cow::Borrowed(name))
    }

    /// The name of the line `email` stands in, as the program has it: one of those that were said with
    /// [`Admin::mail_line`]. `None` when the mail says none or another. Its text came with the mail, and a visitor may
    /// have written it.
    pub async fn known_of(email: &Email) -> Option<&'static str> {
        static SAID: Once = Once::new();

        let line = email.option::<Self>().ok()??;
        let known = match laravel::resolve::<Admin>().await {
            Ok(admin) => admin.line_called(&line.0),
            Err(_) => None,
        };
        if known.is_none() {
            SAID.call_once(|| {
                tracing::warn!(
                    mail = email.id(),
                    "Admin: a mail stands in a line that nobody named when the application started, so it counts as one \
                     without a line. Name each of them with `app.admin().mail_line(..)`"
                );
            });
        }

        known
    }
}

/// Writes a mail into the log, as the framework's own `log` driver does, in the same words.
///
/// The admin puts it in that one's place for a single reason: it is there as long as nothing else is.
/// Nothing public says whether an application or a package registered a driver of its own under the name,
/// and one that did sends mail while its mailer is still called `log` in the configuration. "Nobody" said of
/// that one would let people in without a code.
///
/// One thing it does otherwise. What a [private](Private) mail says is written only on a site that has the log for its
/// mail and nothing else, as a new one does: its developer reads the codes and links there. Where a mailer was set up,
/// the log stands behind it in a failover, or is what is left when it was taken away. A link to a new password would
/// lie there for whoever reads the log. So such a mail fails there: nobody has it, and whoever comes after the log in a
/// failover, or the queue, tries again.
struct IntoTheLog;

impl Transport for IntoTheLog {
    async fn send(&self, email: &Email) -> laravel::Result<SentMessage> {
        let all = |addresses: &[Address]| addresses.iter().map(ToString::to_string).collect::<Vec<_>>().join(", ");
        let is_for_one = Private::marks(email) || Awaited::marks(email);
        if is_for_one && reaches_people().await != Reach::Nobody {
            tracing::warn!(
                target: "laravel::mail",
                id = email.id(),
                to = all(email.to()),
                "A private mail came to the log mailer and reached nobody. What it says isn't written here, since this \
                 site was set up to send mail",
            );

            return Err(laravel::Error::msg(
                "a private mail came to the log mailer, which brings it to nobody",
            ));
        }
        tracing::info!(
            target: "laravel::mail",
            id = email.id(),
            from = %email.from(),
            to = all(email.to()),
            cc = all(email.cc()),
            bcc = all(email.bcc()),
            subject = email.subject(),
            attachments = email.attachments().len(),
            text = email.text(),
            "Mail logged",
        );
        if let Some(html) = email.html() {
            tracing::debug!(target: "laravel::mail", id = email.id(), html, "Mail logged HTML");
        }

        Ok(SentMessage::default())
    }
}

/// Registers the driver `log`, unless a provider that came before the admin already put one in its place.
/// The admin keeps a weak pointer to what the driver holds: the framework lets go of a driver that another
/// one replaces, and what it held is gone with it.
pub(crate) fn write_the_log(app: &mut Registrar) {
    if names(app.mail()).contains(&format!("{LOG:?}")) {
        return;
    }
    let mark = Arc::new(());
    app.admin().log_stands(Arc::downgrade(&mark));
    app.mail().extend(LOG, move |_, _| {
        let _held = &mark;
        async { Ok(IntoTheLog) }
    });
}

/// The drivers registered so far, as the framework writes them out: it has no other list of them.
fn names(drivers: &Drivers) -> String {
    format!("{drivers:?}")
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
    /// [`Reach::CantTell`]. Of one that somebody switched off, the error is [`SwitchedOff`].
    ///
    /// Nothing is held while it is asked. Ask nothing of a service on the network: this is asked
    /// while somebody signs in.
    ///
    /// A mailer that stands in front of another answers with
    /// [`mailer_reaches_people`] for the one behind it: [`check_of`] does that.
    fn reaches_people(&self) -> impl Future<Output = laravel::Result<bool>> + Send;
}

/// What a [`MailCheck`] fails with when no mail leaves the site by its mailer now, because somebody had it so:
/// they switched it off, or took away what sent it. The mailer takes what it is given and sends none of it.
///
/// It is a failure and no "no", so [`reaches_people`] is [`Reach::CantTell`], and whoever needs a code to sign in
/// is still asked for one. It tells [`leaves_site`] more, for a page that would promise a mail.
///
/// Say it only when it is certain. A mailer that refuses the mail instead fails with another error: a failover
/// gives the mail to the next one then.
///
/// ```ignore
/// if settings.is_switched_off {
///     return Err(laravel::Error::from(SwitchedOff).context("\"Do not send any email\" is on"));
/// }
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SwitchedOff;

impl fmt::Display for SwitchedOff {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("the site's mail is switched off, so no email goes out at the moment")
    }
}

impl std::error::Error for SwitchedOff {}

/// Whether a mail may leave the site now: see [`leaves_site`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum Leaving {
    /// It may arrive. So it is when it can't be told, and when a mailer is broken: its mails fail, and the log says
    /// why.
    MayArrive,
    /// No mail leaves this site now, because somebody had it so: [`SwitchedOff`].
    SwitchedOff,
    /// Nothing was ever set up to send it: [`Reach::Nobody`].
    NeverSetUp,
}

impl Leaving {
    /// Whether a page may say that a mail is on its way.
    #[must_use]
    pub const fn may_arrive(self) -> bool {
        matches!(self, Self::MayArrive)
    }
}

/// Whether a page may promise a mail now, by the mailer the application sends with. For the page that says "an
/// email is on its way" and for a button that sends one: where none can arrive, say so, and send nothing. It asks
/// what [`reaches_people`] asks, and costs the same, so ask one of the two.
///
/// **Never let somebody in for an answer of this one**, not by their password alone, and not past a code. It says
/// "switched off" of a site whose people get their codes by mail, and whoever has one manager's session can switch
/// that. What a sign-in may ask is [`reaches_people`], which says of such a site that it can't be told.
///
/// ```ignore
/// if !mail::leaves_site().await.may_arrive() {
///     return Ok(Answer::refused(Invalid::form("This site can't send email at the moment.")));
/// }
/// ```
pub async fn leaves_site() -> Leaving {
    let mailer = laravel::config().mail.default.clone();

    mailer_leaves_site(&mailer).await
}

/// Whether a page may promise a mail now that goes through the mailer named `mailer`, as [`leaves_site`] says it of the
/// one the application sends with. It is for a package that sends through one of its own choosing, and no more a reason
/// to let somebody in than that.
pub async fn mailer_leaves_site(mailer: &str) -> Leaving {
    match reach_of(mailer.to_owned()).await {
        Err(SwitchedOff) => Leaving::SwitchedOff,
        Ok(Reach::Nobody) => Leaving::NeverSetUp,
        Ok(Reach::People | Reach::CantTell) => Leaving::MayArrive,
    }
}

/// A [`MailCheck`]'s answer about a mailer that stands behind the one being asked about.
///
/// # Errors
///
/// Fails when it can't be told, which the mailer in front then can't tell either, and with [`SwitchedOff`] when
/// that one is.
pub async fn check_of(mailer: &str) -> laravel::Result<bool> {
    match reach_of(mailer.to_owned()).await? {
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
/// - the `log` mailer, which a new application has, reaches nobody. With a driver of somebody's own in its
///   place and no check for it, it can't be told;
/// - a failover reaches people when every one of its mailers does. Of any other it can't be told: one that
///   ends in the log writes there what the others couldn't send, and somebody set it up in any case. So it
///   is with one that goes round in a circle;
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

/// Whether what is sent through the mailer named `mailer` reaches the people it is addressed to, found out as
/// [`reaches_people`] does for the one the application sends with. It is for a package that sends through one of its own
/// choosing.
pub async fn mailer_reaches_people(mailer: &str) -> Reach {
    // One that is switched off is no "nobody": people had their codes by it.
    reach_of(mailer.to_owned()).await.unwrap_or(Reach::CantTell)
}

/// On the heap, since a mailer may ask about the one behind it.
fn reach_of(mailer: String) -> Pin<Box<dyn Future<Output = Result<Reach, SwitchedOff>> + Send>> {
    Box::pin(async move {
        let in_front = IN_FRONT.try_with(|depth| *depth).unwrap_or(0);
        if in_front >= DEEPEST {
            return Ok(Reach::CantTell);
        }

        IN_FRONT.scope(in_front + 1, asked(mailer)).await
    })
}

async fn asked(mailer: String) -> Result<Reach, SwitchedOff> {
    let config = laravel::config();
    let Some(definition) = config.mail.mailers.get(&mailer) else {
        tracing::warn!(mailer, "Admin: the site's mail settings name a mailer that isn't there");
        return Ok(Reach::CantTell);
    };
    let admin = match laravel::resolve::<Admin>().await {
        Ok(admin) => admin,
        Err(error) => {
            tracing::error!(mailer, %error, "Admin: it can't be told whether the site's mail reaches people");
            return Ok(Reach::CantTell);
        }
    };
    if let Some(check) = admin.mail_check(definition.driver()) {
        return said_of(&mailer, definition.driver(), &*check).await;
    }

    if definition.driver().eq_ignore_ascii_case(LOG) {
        return Ok(if admin.writes_the_log() {
            Reach::Nobody
        } else {
            tracing::error!(
                mailer,
                "Admin: a driver of the application's own stands in the place of `log`, and nobody says whether it \
                 reaches people: register a check beside it, with `app.admin().mail_driver(\"log\", ..)`"
            );
            Reach::CantTell
        });
    }

    Ok(match definition {
        MailerConfig::Resend(settings) if settings.key.trim().is_empty() => Reach::CantTell,
        MailerConfig::Failover(failover) => {
            let Some((first, others)) = failover.mailers.split_first() else {
                return Ok(Reach::CantTell);
            };
            // One that is switched off takes every mail, so none comes to those behind it.
            let mut reach = reach_of(first.clone()).await?;
            for other in others {
                reach = reach.and(mailer_reaches_people(other).await);
            }
            // Somebody set this up, and an own driver may stand in the place of the framework's here too.
            if reach.is_people() { reach } else { Reach::CantTell }
        }
        _ => Reach::People,
    })
}

/// What the package that registered `check` for `driver` says of it.
async fn said_of(mailer: &str, driver: &str, check: &dyn AnyCheck) -> Result<Reach, SwitchedOff> {
    let said = match laravel::task::timeout(CHECK_TAKES.seconds(), standing(|| check.reaches_people())).await {
        Ok(Ok(true)) => Reach::People,
        Ok(Ok(false)) => Reach::Nobody,
        Ok(Err(error)) if error.is::<SwitchedOff>() => {
            tracing::warn!(
                mailer,
                driver,
                why = format!("{error:#}"),
                "Admin: the site's mail is switched off, so nobody can be sent one now"
            );
            return Err(SwitchedOff);
        }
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
    };

    Ok(said)
}

/// How many managers are written to. A site has a few; one with more than this gives the right to anybody.
const MOST_MANAGERS: usize = 1_000;

/// The people who manage users now, by any role or grant, for a mail that all of them should get, since
/// something changed that is about the whole site. Where its mail goes, say: whoever turned that to themselves,
/// with one manager's session, is seen by the others.
///
/// They are a thousand at most, those who were there first. When there are more, a line in the log says so.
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
    let mut users = crate::users::managers::<U>(MOST_MANAGERS + 1).await?;
    if users.len() > MOST_MANAGERS {
        users.truncate(MOST_MANAGERS);
        tracing::error!(
            "Admin: more than {MOST_MANAGERS} people manage users on this site. Only the first {MOST_MANAGERS} are \
             written to when something changes that all of them should hear of"
        );
    }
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
    fn a_path_stays_on_the_site_whatever_is_in_it() {
        for (address, whole) in [
            ("/admin/reports", "https://example.com/admin/reports"),
            ("admin/reports", "https://example.com/admin/reports"),
            (
                "/admin/reports?next=/a#b",
                "https://example.com/admin/reports?next=/a#b",
            ),
            ("", "https://example.com/"),
            ("/", "https://example.com/"),
            // Each would be another host without the slash, or with two.
            (".evil.example/x", "https://example.com/.evil.example/x"),
            ("@evil.example/x", "https://example.com/@evil.example/x"),
            (":80@evil.example", "https://example.com/:80@evil.example"),
            ("//evil.example/x", "https://example.com/evil.example/x"),
            ("///evil.example/x", "https://example.com/evil.example/x"),
            // No address a page follows to a script.
            ("javascript:alert(1)", "https://example.com/javascript:alert(1)"),
            ("https:evil.example", "https://example.com/https:evil.example"),
            // Whole already: a site on another host than its admin.
            ("https://www.example.com/blog/x", "https://www.example.com/blog/x"),
            ("http://localhost:3000/blog/x", "http://localhost:3000/blog/x"),
        ] {
            for site in ["https://example.com", "https://example.com/", "https://example.com//"] {
                assert_eq!(under(site, address), whole, "{address:?} under {site}");
            }
        }
    }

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
