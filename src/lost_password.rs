//! "Lost your password?": the page that asks for an address, who is sent a link, how often, and
//! the mails.
//!
//! **Everybody gets one answer.** The page says the same words, after the same statements, whether
//! the address is an account's or nobody's, whether the account may enter the admin, and whether it
//! was sent a link a moment ago. Whose address it is, is looked up once the answer is on its way.
//!
//! **Two counts, and neither shuts anybody out.** Links to one person wait longer and longer after
//! each other ([`WAITS`]), so nobody can fill a mailbox, and no wait is as long as a link lives: it
//! only ever holds back a link while an earlier one still works. A mail that failed counts as well,
//! since it may have arrived, but the wait after it has an end that suits somebody who has no link
//! ([`UNSURE`]). That count is in the database, since losing it would do harm. The other is for a
//! visitor's address ([`ASKS`]), in the cache with the counts of the sign-in page. There is none for
//! all visitors together.

use std::sync::{Arc, Once};
use std::time::{Duration, Instant};

use laravel::db::{self, col, values};
use laravel::mail::{self, Message};
use laravel::prelude::*;
use laravel::rate_limit::{self, Limit};
use laravel::time::ToSpan;
use laravel::view::{Html, data, view};
use laravel_http::auth::Provider;
use serde::Serialize;
use tokio::sync::Semaphore;

use crate::behind::{one_change_for, one_look_beside};
use crate::by_mail::{TABLE, row};
use crate::http::{client, enters, look, may_enter, public, settings, stored_spelling, within};
use crate::mail::{Line, Private, Reach, leaves_site, reaches_people};
use crate::registry::{Admin, Rooms};
use crate::reset_link::{HOURS, Keys, end};
use crate::resource::Notice;
use crate::user::AdminUser;

/// The page that asks for an address, inside the admin.
pub(crate) const PAGE: &str = "login/lost-password";

/// The session key of what the page says once, above its form.
const SAID: &str = "admin.lost_said";

/// How many links one visitor may ask for at once. Then it is one more every three minutes.
const ASKS: u32 = 20;

/// How long nobody is sent another link after the first, the second, the third… in a row, in
/// seconds; the last of them again and again. Each is shorter than a link lives.
const WAITS: [i64; 6] = [60, 5 * 60, 30 * 60, 2 * 60 * 60, 12 * 60 * 60, 20 * 60 * 60];
/// How many links in a row it counts as at most, when it isn't known whether the last one arrived. The wait
/// after it is two hours then, and grows no further: whoever has no link can ask for one again soon after the
/// mail was mended, however often it was tried before. A mailer that delivers and then fails each time brings
/// twelve mails a day by it, and no more.
const UNSURE: i64 = 4;
/// After how long without a link the row starts again, in seconds.
const FORGOTTEN: i64 = 7 * 24 * 60 * 60;

/// How many addresses are looked up at once, so that asking for links keeps few of the
/// application's database connections busy.
const LOOKS: usize = 2;
/// How long one look-up may take, in seconds: until it is known whose address it is, and whether they may have a link. An
/// application's own way to find its users may ask something that never answers: two of those would hold every other up.
const LOOK_TAKES: u16 = 10;
/// How long it waits for one of the connections there are for looks, in seconds. Nobody waits for the answer, and each
/// of the searches that may have them all has half a minute.
const LOOK_WAITS: i64 = 120;
/// How long the person's turn for a link may take, in seconds.
const TURN_TAKES: u16 = 5;
/// How many asks may wait for that. Each is an address and nothing else.
const WAITING: usize = 1_000;
/// How many of these mails are handed over at once, each for as long as the mail service takes: a slow
/// one holds up links, and nothing else.
const SENDS: usize = 16;
/// How long the mail has to take one, in seconds.
const SEND_TAKES: i64 = 60;

/// A flood of another page's mails holds up neither the links nor the word that one was used.
pub(crate) const LINE: &str = "admin.new-password";

const SENT: &str = "If an account with that address can sign in here, an email with a link to set a new password is on its \
                    way. Give it a few minutes, and look in your spam folder too. If you asked before, use the link you \
                    already have: it works for 24 hours, and a new one may have to wait. If none comes, ask an \
                    administrator of the site.";
const NO_ADDRESS: &str = "Type your email address.";
const NOT_ONE: &str = "That isn't an email address. Write it out in full, such as name@example.com.";
const TOO_OFTEN: &str = "You asked for many links in a short time. Try again in a few minutes.";
const TOO_MANY: &str = "Too many people are asking for a link right now. Try again in a minute.";
/// Said by the page for everybody, and to managers.
const NO_MAIL: &str = "This site can't send email at the moment, so no link can be sent. Ask an administrator of the site to \
                       set a new password for you.";

/// What the asks of one application share: see [`LOOKS`], [`WAITING`] and [`SENDS`]. It is the
/// application's and not the process's, as [`Rooms`](crate::registry::Rooms) are.
#[derive(Debug, Clone)]
pub(crate) struct Lanes {
    waiting: Arc<Semaphore>,
    looks: Arc<Semaphore>,
    sends: Arc<Semaphore>,
}

impl Default for Lanes {
    fn default() -> Self {
        Self {
            waiting: Arc::new(Semaphore::new(WAITING)),
            looks: Arc::new(Semaphore::new(LOOKS)),
            sends: Arc::new(Semaphore::new(SENDS)),
        }
    }
}

/// `GET {admin}/login/lost-password`: the page. It is a document of its own and not one of the
/// admin's pages, so it needs no script, and the sign-in page's doesn't grow by it.
pub(crate) async fn show(request: Request) -> laravel::Result<Response> {
    let said: Option<Notice> = request.session()?.get(SAID);
    let closed = !leaves_site().await.may_arrive();
    let settings = settings();

    Ok(view(
        "admin::lost-password",
        data! {
            name => settings.name.clone(),
            logo => settings.logo.clone(),
            sign_in => settings.sign_in(),
            closed => closed.then_some(NO_MAIL),
            wrong => said.as_ref().is_some_and(Notice::is_error),
            said => said.as_ref().map(Notice::message),
        },
    )
    .with_html("look", Html::raw(look(&settings)))
    .into_response())
}

/// The page's form.
#[laravel::input]
#[validate(anyone)]
pub(crate) struct Asked {
    #[serde(default)]
    email: Option<String>,
}

/// `POST {admin}/login/lost-password`: takes an address, and says one thing about it whoever has it.
pub(crate) async fn ask<U: AdminUser>(request: Request) -> laravel::Result<Response> {
    let said = match asked::<U>(&request).await? {
        Ok(()) => Notice::success(SENT),
        Err(why) => Notice::error(why),
    };
    request.session()?.flash(SAID, said);

    Ok(Redirect::to(settings().url(PAGE)).into_response())
}

/// `Err` says what is wrong with the form or with how often it was sent, and never anything that
/// depends on whose address it is.
async fn asked<U: AdminUser>(request: &Request) -> laravel::Result<Result<(), &'static str>> {
    let typed = request.parse::<Asked>()?.email.unwrap_or_default();
    if typed.is_empty() {
        return Ok(Err(NO_ADDRESS));
    }
    // The rule of the sign-in form: a database may read an address with an accent as the plain one.
    if !crate::form::looks_like_email(&typed) {
        return Ok(Err(NOT_ONE));
    }
    if !leaves_site().await.may_arrive() {
        // The page says it, with no form under it. No link is made that would end up in a log.
        return Ok(Err(NO_MAIL));
    }
    let from = client(request);
    if public(request.ip()) {
        let key = format!("admin-lost-password:{from}");
        let said = "Admin: this client asked for more links to set a password than one may in a while";
        if within(&key, Limit::per_hour(ASKS), &from, said).await?.is_err() {
            return Ok(Err(TOO_OFTEN));
        }
    } else {
        static SAID: Once = Once::new();
        SAID.call_once(|| {
            tracing::warn!(
                client = from,
                "Somebody asked for a link to set a password from a private address. If a proxy stands in front of \
                 this site, name it: until then every visitor looks like one client, so nobody's asks are counted."
            );
        });
    }
    let rooms = laravel::resolve::<Admin>().await?.rooms().clone();
    let lanes = rooms.lanes.clone();
    let Ok(place) = Arc::clone(&lanes.waiting).try_acquire_owned() else {
        return Ok(Err(TOO_MANY));
    };
    let users = provider::<U>().await?;
    let started = laravel::task::background(async move {
        let turn = Arc::clone(&lanes.looks).acquire_owned().await;
        let taken = with_a_connection(&rooms, take::<U>(&*users, &typed)).await;
        drop((turn, place));
        if let Some((user, claim)) = taken? {
            hand_over(&lanes, &user, Asker::Visitor(from), Some(claim)).await?;
        }

        Ok(())
    });
    // Refused only while the application stops.
    Ok(started.map_err(|_| TOO_MANY))
}

/// Does `work` with one of the connections there are for looks. Whoever asked is told the same whatever becomes of it, so
/// the log is the only one to say that none was free, or that it took too long.
async fn with_a_connection<T>(rooms: &Rooms, work: impl Future<Output = laravel::Result<T>>) -> laravel::Result<T> {
    let Ok(connection) = laravel::task::timeout(LOOK_WAITS.seconds(), rooms.a_connection_for_an_address()).await else {
        return Err(laravel::Error::msg(format!(
            "a link to set a password was asked for, and none is sent: searches had every database connection there is for \
             finding out whose address it is, for {LOOK_WAITS} seconds"
        )));
    };
    let _connection = connection?;

    work.await
        .map_err(|error| error.context("a link to set a password was asked for, and none is sent"))
}

/// Finds whose address `typed` is and takes their turn for a link, when they may have one.
async fn take<U: AdminUser>(users: &dyn Provider<U>, typed: &str) -> laravel::Result<Option<(U, Claim)>> {
    let Ok(found) = laravel::task::timeout(i64::from(LOOK_TAKES).seconds(), whose(users, typed)).await else {
        return Err(laravel::Error::msg(format!(
            "it wasn't found out in {LOOK_TAKES} seconds whose address it is and whether they may have one"
        )));
    };
    let (user, may_have_one) = match found? {
        Some(found) => found,
        None => return Ok(None),
    };
    let id = user.auth_id().to_string();
    // What is written from here on has a time of its own, which ends it at the server as well. Were it given up with the
    // look, it could have been kept in the same moment: a turn, and no link.
    if !may_have_one {
        // For whoever looks into it. Any stranger can ask, so it is written once an hour.
        let key = format!("admin-lost-password:none:{id}");
        if in_turn(|| rate_limit::attempt(&key, Limit::per_hour(1))).await?.is_ok() {
            tracing::info!(
                user = %id,
                "Admin: a link to set a password was asked for, and none was sent: the account can't sign in to the \
                 admin"
            );
        }
        return Ok(None);
    }
    let account = Keys::of_the_application()?.account(&user);

    Ok(Claim::take(&id, &account).await?.map(|claim| (user, claim)))
}

/// Whose address `typed` is, and whether they may have a link.
///
/// Any stranger can ask, and what goes on at the server with nobody waiting for it would be one more session for each that
/// does. So what the admin asks itself ends there too when its time is over: whose address it is, and whether they may
/// enter. One that waits for the table of the users or of the roles, which a backup holds, comes no further. The
/// application's own way to find its users isn't asked in the same transaction: that is taken back, and the application
/// may write as it finds somebody. What it asks beside its users is the application's to end.
///
/// The two have the look's time together, so the second is told what the first and the application left of it.
async fn whose<U: AdminUser>(users: &dyn Provider<U>, typed: &str) -> laravel::Result<Option<(U, bool)>> {
    let began = Instant::now();
    let login = one_look_beside(LOOK_TAKES, stored_spelling::<U>(typed)).await?;
    let Some(user) = users.find_for_login(&login).await? else {
        return Ok(None);
    };
    let left = left_of(LOOK_TAKES, began.elapsed());
    let may_have_one = one_look_beside(left, enters(&user)).await? && is_let_in(users, &user).await?;

    Ok(Some((user, may_have_one)))
}

/// What is left of `seconds` after `spent`, in whole seconds and one at least.
fn left_of(seconds: u16, spent: Duration) -> u16 {
    let spent = u16::try_from(spent.as_secs()).unwrap_or(u16::MAX);

    seconds.saturating_sub(spent).max(1)
}

/// The application's own way to find its users, which its sign-in uses: whom it leaves out can't
/// sign in, and is no user here either.
pub(crate) async fn provider<U: AdminUser>() -> laravel::Result<Arc<dyn Provider<U>>> {
    // Named by no request: the application this runs in, which is what a request is served by.
    let services = laravel_http::auth::services(&Default::default())?;
    let guard = services.resolve::<laravel_http::auth::Registry>().await?;

    (guard.definition::<U>()?.provider)(services).await
}

/// Whether `user` may set a new password by a link: whether they could sign in to the admin with
/// the right one. It is the sign-in form's own question ([`may_enter`]), and what the form finds out
/// by itself: that the account has a password, and that a session of it would be let in.
///
/// Whom the application only leaves out of the Users screen signs in, and so has a link.
pub(crate) async fn may_have_one<U: AdminUser>(users: &dyn Provider<U>, user: &U) -> laravel::Result<bool> {
    Ok(may_enter(user).await && is_let_in(users, user).await?)
}

/// Whether the sign-in form would let `user` in, who may enter the admin.
async fn is_let_in<U: AdminUser>(users: &dyn Provider<U>, user: &U) -> laravel::Result<bool> {
    let has_a_password = user.auth_password().is_some_and(|hash| !hash.as_str().is_empty());

    Ok(has_a_password && users.find(&user.auth_id()).await?.is_some())
}

/// How many links managers may have sent to one person at once. Then it is one more every twelve
/// minutes. Whoever may do that may set the person's password as well, so nobody waits for it.
const BY_MANAGERS: u32 = 5;
const NO_SIGN_IN: &str = "This user can't sign in to the admin, so no link was sent.";
const SENT_ENOUGH: &str = "Several links for this user were asked for in the last hour, so no other was sent. Ask them to look \
                           in their spam folder, or set a new password for them.";

/// Has a link mailed to each of `people`, as the manager with the id `actor` asked. About one person
/// it says why nothing was sent. About several it doesn't: each is looked at once the answer is on
/// its way, and the log has the ones who got none.
pub(crate) async fn send_to<U: AdminUser>(people: Vec<U>, actor: String) -> laravel::Result<Result<(), &'static str>> {
    let lanes = laravel::resolve::<Admin>().await?.rooms().lanes.clone();
    let users = provider::<U>().await?;
    if let [one] = &people[..] {
        if let Err(why) = by_a_manager(&*users, one, &actor).await? {
            return Ok(Err(why));
        }
        let one = one.clone();
        laravel::task::background(async move { hand_over(&lanes, &one, Asker::Manager, None).await })?;

        return Ok(Ok(()));
    }
    laravel::task::background(async move {
        for one in people {
            match by_a_manager(&*users, &one, &actor).await {
                Ok(Ok(())) => {
                    let lanes = lanes.clone();
                    laravel::task::background(async move { hand_over(&lanes, &one, Asker::Manager, None).await })?;
                }
                Ok(Err(_)) => {}
                // One of them that can't be looked at doesn't keep the others from theirs.
                Err(error) => {
                    tracing::error!(user = %one.auth_id().to_string(), %error, "Admin: a link to set a new password couldn't be sent");
                }
            }
        }

        Ok(())
    })?;

    Ok(Ok(()))
}

/// Whether a manager may have a link sent to `user` now.
async fn by_a_manager<U: AdminUser>(
    users: &dyn Provider<U>,
    user: &U,
    actor: &str,
) -> laravel::Result<Result<(), &'static str>> {
    let id = user.auth_id().to_string();
    let why = if !may_have_one(users, user).await? {
        NO_SIGN_IN
    } else if rate_limit::attempt(
        &format!("admin-lost-password:by-managers:{id}"),
        Limit::per_hour(BY_MANAGERS),
    )
    .await?
    .is_err()
    {
        SENT_ENOUGH
    } else {
        tracing::info!(
            %actor,
            user = %id,
            "Admin: a manager had a link to set a new password sent to a user"
        );
        return Ok(Ok(()));
    };
    tracing::info!(
        %actor,
        user = %id,
        "Admin: a manager asked for a link to set a new password for a user, and none was sent: {why}"
    );

    Ok(Err(why))
}

/// Who had a link sent.
#[derive(Debug, Clone)]
pub(crate) enum Asker {
    /// Somebody at the page, from this address.
    Visitor(String),
    /// Somebody who manages users.
    Manager,
}

/// Has the mail with a link sent to `user`, behind the few that may be on their way at once. What
/// becomes of it is in the log, by the person's id.
pub(crate) async fn hand_over<U: AdminUser>(
    lanes: &Lanes,
    user: &U,
    from: Asker,
    claim: Option<Claim>,
) -> laravel::Result<()> {
    let _lane = Arc::clone(&lanes.sends).acquire_owned().await;
    let id = user.auth_id().to_string();
    let link = Keys::of_the_application()?.link(user, end());
    let to = user.admin_email();
    // At once and not through the application's queue. Somebody waits for it, and a queue keeps what
    // failed, with the words the mail service refused it in: those may quote the link.
    let Err(unsent) = taken(mail::to(&to).send(letter(&to, &link, &from))).await else {
        tracing::info!(user = %id, "Admin: a link to set a new password was mailed");
        return Ok(());
    };
    match unsent {
        Unsent::Failed(error) => tracing::error!(
            user = %id,
            error = without(&error, &[&link, &to]),
            "Admin: the mail with a link to set a new password failed; it may have gone all the same"
        ),
        Unsent::Unknown => tracing::error!(
            user = %id,
            "Admin: the mail with a link to set a new password wasn't taken in {SEND_TAKES} seconds; it may have gone"
        ),
    }
    // An error is no proof that nothing went, only that nobody said it did. So the turn is never given back.
    if let Some(claim) = claim {
        claim.mark_unsure(laravel::resolve::<Admin>().await?.rooms()).await?;
    }

    Ok(())
}

/// Tells `user` that their password was set by a link, in the background.
pub(crate) fn tell<U: AdminUser>(lanes: Lanes, user: &U) {
    let (id, to) = (user.auth_id().to_string(), user.admin_email());
    let user = id.clone();
    let told = laravel::task::background(async move {
        let _lane = Arc::clone(&lanes.sends).acquire_owned().await;
        if reaches_people().await == Reach::Nobody {
            tracing::warn!(
                user = %id,
                "Admin: this site's mail reaches nobody now, so the person wasn't told that their password was set"
            );
            return Ok(());
        }
        // Through the queue: nothing in it is a secret, and a worker tries again.
        if let Err(unsent) = taken(mail::to(&to).queue(notice(&to))).await {
            let error = match &unsent {
                Unsent::Failed(error) => without(error, &[&to]),
                Unsent::Unknown => "no answer in time".to_owned(),
            };
            tracing::error!(
                user = %id,
                error,
                "Admin: the person couldn't be told that their password was set"
            );
        }

        Ok(())
    });
    if let Err(error) = told {
        tracing::error!(%user, %error, "Admin: the person couldn't be told that their password was set");
    }
}

/// Why a mail wasn't sent, as far as it is known.
enum Unsent {
    Failed(String),
    Unknown,
}

/// Whether the mail took what is being sent.
async fn taken<T>(sending: impl IntoFuture<Output = laravel::Result<T>>) -> Result<(), Unsent> {
    match laravel::task::timeout(SEND_TAKES.seconds(), sending.into_future()).await {
        Ok(Ok(_)) => Ok(()),
        Ok(Err(error)) => Err(Unsent::Failed(format!("{error:#}"))),
        Err(_) => Err(Unsent::Unknown),
    }
}

/// `text` without `secrets`. Another program's error may quote what it was sent, broken into lines
/// or in a spelling of its own: a text that holds only a piece of one is left out whole.
fn without(text: &str, secrets: &[&str]) -> String {
    /// So many characters of a secret in a row are a piece of it.
    const PIECE: usize = 12;

    let mut said = text.to_owned();
    for secret in secrets {
        said = said.replace(secret, "…");
    }
    let letters = |text: &str| -> String { text.chars().filter(char::is_ascii_alphanumeric).collect() };
    let bare = letters(&said);
    let quoted = secrets.iter().any(|secret| {
        letters(secret)
            .as_bytes()
            .windows(PIECE)
            .any(|piece| std::str::from_utf8(piece).is_ok_and(|piece| bare.contains(piece)))
    });
    if quoted {
        return "it quotes the mail, so it isn't written here".to_owned();
    }

    said
}

/// `path` inside the admin as a mail names it: under the address the application is configured to
/// have, and never the one a request claims.
fn abroad(path: &str) -> String {
    let app = laravel::config().app.url.clone();

    format!("{}{}", app.trim_end_matches('/'), settings().url(path))
}

/// What both mails are told.
#[derive(Serialize)]
struct About {
    site: String,
    email: String,
}

/// The mail with the link. The text is written out beside the HTML: a mail service that rewrites
/// links rewrites the button, and the address in the text is there to be copied.
fn letter(to: &str, link: &str, from: &Asker) -> Message {
    let site = settings().name;
    let url = format!("{}#{link}", abroad(crate::new_password::PAGE));
    let asked = match from {
        Asker::Visitor(client) => {
            format!(
                "Someone asked for a link to set a new password for this account. They came from the address {client}."
            )
        }
        Asker::Manager => {
            "Someone who manages the users of this site sent you a link to set a new password for this account."
                .to_owned()
        }
    };
    let text = format!(
        "{asked}\n\nSite: {site}\nAccount: {to}\n\nTo set a new password, open this address:\n\n{url}\n\nThe link works \
         for {HOURS} hours, and once.\n\nIf you don't want a new password, ignore this email and nothing will change."
    );

    Message::new()
        .subject(format!("[{site}] Password reset"))
        .text(text)
        .html(view(
            "admin::mail.password-link",
            data! { about => About { site, email: to.to_owned() }, asked, url, hours => HOURS },
        ))
        .with(Private)
        .with(Line::of(LINE))
}

/// The mail that says it was done.
fn notice(to: &str) -> Message {
    let site = settings().name;
    let lost = abroad(PAGE);
    let text = format!(
        "The password of your account was set anew, by a link that was sent to this address.\n\nSite: {site}\nAccount: \
         {to}\n\nEvery browser that was signed in to it has to sign in again.\n\nIf it wasn't you, somebody else can \
         read your email. Change your email's password first. Then set a new password here again:\n\n{lost}\n\nand tell \
         an administrator of the site."
    );

    Message::new()
        .subject(format!("[{site}] Your password was changed"))
        .text(text)
        .html(view(
            "admin::mail.password-changed",
            data! { about => About { site, email: to.to_owned() }, lost },
        ))
        .with(Line::of(LINE))
}

/// Says to a manager that no link can be sent, where the site's mail reaches nobody.
pub(crate) const NO_MAIL_FOR_MANAGERS: &str = "This site can't send email at the moment, so no link was sent. Edit the user to \
                                               set a new password for them.";

/// The turn somebody took for a link, and what their row says since.
#[derive(Debug, Clone)]
pub(crate) struct Claim {
    /// The row's own key. `None` for the first link of all, whose row wasn't there before.
    row: Option<i64>,
    count: Count,
}

/// How many links in a row a person was sent, when the last one, in milliseconds since 1970, and
/// what their account was then.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Count {
    sent: i64,
    at: i64,
    account: Option<String>,
}

impl Count {
    /// The count with one more link sent `now` for the account as it is, or `None` when it is too
    /// early for one.
    fn next(&self, now: i64, account: &str) -> Option<Self> {
        let ago = (now - self.at) / 1_000;
        // With another password or address, none of the links that were sent works any more. And a
        // moment further ahead than a link lives was written by a clock that was wrong.
        let runs =
            self.sent > 0 && self.account.as_deref() == Some(account) && (-HOURS * 60 * 60..FORGOTTEN).contains(&ago);
        let sent = if runs { self.sent } else { 0 };
        let wait = match usize::try_from(sent) {
            Ok(0) | Err(_) => None,
            Ok(sent) => WAITS.get(sent - 1).or(WAITS.last()),
        };

        wait.is_none_or(|wait| ago >= *wait).then(|| Self {
            sent: sent + 1,
            at: now,
            account: Some(account.to_owned()),
        })
    }

    /// The same when it isn't known whether the last link arrived: see [`UNSURE`].
    fn unsure(&self) -> Self {
        Self {
            sent: self.sent.min(UNSURE),
            ..self.clone()
        }
    }
}

impl Claim {
    /// Takes the turn of the person with the key `user`, whose account is `account` now. `None` when
    /// a link was sent a short while ago. Of several that ask at one moment, at any copies of the
    /// application, one gets it: each writes only over what it read.
    async fn take(user: &str, account: &str) -> laravel::Result<Option<Self>> {
        in_turn(|| Self::taken(user, account)).await
    }

    async fn taken(user: &str, account: &str) -> laravel::Result<Option<Self>> {
        let kept: Option<(i64, i64, i64, Option<String>)> = row(user)
            .select(("id", "sent", "sent_at", "sent_for"))
            .use_write_connection()
            .first()
            .await?;
        let there = kept.as_ref().map(|(id, ..)| *id);
        let before = kept.map_or_else(Count::default, |(_, sent, at, account)| Count { sent, at, account });
        let Some(now) = before.next(laravel::now().timestamp().as_millisecond(), account) else {
            return Ok(None);
        };
        let taken = match there {
            Some(id) => write(id, &before, &now).await?,
            None => {
                db::table(TABLE)
                    .insert_or_ignore(values! { user_id: user, sent: now.sent, sent_at: now.at, sent_for: account })
                    .await?
                    == 1
            }
        };

        Ok(taken.then_some(Self { row: there, count: now }))
    }

    /// Says that nobody knows whether the link arrived: see [`UNSURE`]. Not over a turn somebody took since.
    async fn mark_unsure(&self, rooms: &Rooms) -> laravel::Result<()> {
        // After the first link of all there is nothing to take back yet.
        let Some(id) = self.row.filter(|_| self.count.sent > UNSURE) else {
            return Ok(());
        };
        let _connection = rooms.a_connection_for_an_address().await?;
        let (now, unsure) = (&self.count, self.count.unsure());
        in_turn(|| write(id, now, &unsure)).await.map(drop)
    }
}

/// Does `turn`, and once more where the database ended it for another's sake. That one may have been about the same
/// person, which the second look finds, or about anything.
async fn in_turn<T, F: Future<Output = laravel::Result<T>>>(turn: impl Fn() -> F) -> laravel::Result<T> {
    match one_change_for(TURN_TAKES, turn()).await {
        Err(error) if is_anothers(&error) => one_change_for(TURN_TAKES, turn()).await,
        taken => taken,
    }
}

/// Whether the database ended a turn because another was at it as well. Some say so with an error, where others write
/// nothing.
fn is_anothers(error: &laravel::Error) -> bool {
    error
        .downcast_ref::<db::DatabaseError>()
        .and_then(db::DatabaseError::as_server_error)
        .is_some_and(|server| {
            server.mysql_errno == Some(1020)
                || matches!(
                    server.kind,
                    db::ErrorKind::Deadlock | db::ErrorKind::SerializationFailure
                )
        })
}

/// Writes `new` where the row `id` still says `old`, and whether it did.
///
/// The row is named by its own key. By the person's, MySQL waits for the entry in that index first and for the row after it,
/// where something holds both, and has the whole of its limit for each: the statement stayed there twice as long.
async fn write(id: i64, old: &Count, new: &Count) -> laravel::Result<bool> {
    let written = db::table(TABLE)
        .filter(col("id").eq(id) & col("sent").eq(old.sent) & col("sent_at").eq(old.at))
        .update(values! { sent: new.sent, sent_at: new.at, sent_for: new.account.clone() })
        .await?;

    Ok(written == 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINUTE: i64 = 60;
    const HOUR: i64 = 60 * MINUTE;
    const DAY: i64 = 24 * HOUR;

    /// The second question of a look is told no more than is left, and never nothing: a server reads that as no limit.
    #[test]
    fn what_is_left_is_a_second_at_least() {
        for (spent, left) in [
            (0, 10),
            (999, 10),
            (1_000, 9),
            (6_700, 4),
            (9_999, 1),
            (10_000, 1),
            (70_000, 1),
        ] {
            assert_eq!(left_of(10, Duration::from_millis(spent)), left, "after {spent} ms");
        }
    }

    /// When links go out to somebody for whom one is asked every `every` seconds, for `during`.
    fn sent(every: i64, during: i64) -> Vec<i64> {
        sent_by(every, during, |count| count)
    }

    /// The same where `after` is what a mail that was sent leaves of the count.
    fn sent_by(every: i64, during: i64, after: impl Fn(Count) -> Count) -> Vec<i64> {
        let mut count = Count::default();
        let mut sent = Vec::new();
        for second in (0..during).step_by(usize::try_from(every).unwrap()) {
            if let Some(next) = count.next((DAY + second) * 1_000, "as it is") {
                count = after(next);
                sent.push(second);
            }
        }

        sent
    }

    /// Searches that have every connection there is for looks have half a minute each. Whoever asked is told that a link
    /// is on its way, and it is, once one of them is through. When none is for good the log says that there is no link.
    #[tokio::test(start_paused = true)]
    async fn an_address_waits_for_the_searches_before_it_and_not_for_ever() {
        let rooms = Rooms::beside(3);
        let taken = rooms.a_connection_to_look().await;
        let found = with_a_connection(&rooms, async { Ok(()) });
        let ends = async {
            tokio::time::sleep(Duration::from_secs(60)).await;
            drop(taken);
        };
        assert!(tokio::join!(found, ends).0.is_ok(), "the searches were through");

        let taken = rooms.a_connection_to_look().await;
        let found = with_a_connection(&rooms, async { Ok(()) });
        let within = tokio::time::timeout(Duration::from_secs(600), found).await;
        let error = within.expect("it has a limit").expect_err("no connection is free");
        assert!(error.to_string().contains("none is sent"), "{error}");
        drop(taken);
        assert!(with_a_connection(&rooms, async { Ok(()) }).await.is_ok());
    }

    #[test]
    fn no_wait_is_as_long_as_a_link_lives() {
        assert!(WAITS.iter().all(|wait| *wait <= HOURS * HOUR - 4 * HOUR));
        assert!(WAITS.is_sorted());
    }

    #[test]
    fn a_flood_of_asks_is_six_links_in_the_first_day_and_then_about_one_a_day() {
        assert_eq!(
            sent(MINUTE, 3 * DAY),
            [
                0,
                MINUTE,
                6 * MINUTE,
                36 * MINUTE,
                2 * HOUR + 36 * MINUTE,
                14 * HOUR + 36 * MINUTE,
                34 * HOUR + 36 * MINUTE,
                54 * HOUR + 36 * MINUTE,
            ]
        );
        // A year of it, and whoever waits out the week gets no more.
        assert!(sent(HOUR, 365 * DAY).len() < 445);
        assert!(sent(FORGOTTEN, 365 * DAY).len() < 60);
        // At every moment of it, a link that was sent still works.
        let links = sent(MINUTE, 30 * DAY);
        assert!(links.windows(2).all(|two| two[1] - two[0] < HOURS * HOUR));
    }

    #[test]
    fn mails_that_may_have_arrived_wait_two_hours_at_most_and_are_twelve_a_day() {
        let tried = sent_by(MINUTE, 3 * DAY, |count| count.unsure());
        assert_eq!(tried[..5], [0, MINUTE, 6 * MINUTE, 36 * MINUTE, 2 * HOUR + 36 * MINUTE]);
        assert!(tried[4..].windows(2).all(|two| two[1] - two[0] == 2 * HOUR));
        assert_eq!(tried.iter().filter(|at| **at >= 2 * DAY).count(), 12);
        assert_eq!(WAITS[usize::try_from(UNSURE).unwrap() - 1], 2 * HOUR);
    }

    #[test]
    fn another_password_or_address_starts_the_row_again() {
        let count = Count {
            sent: 6,
            at: 10 * DAY * 1_000,
            account: Some("as it was".to_owned()),
        };
        let now = 10 * DAY * 1_000 + 5_000;

        assert_eq!(count.next(now, "as it was"), None);
        assert_eq!(count.next(now, "as it is").map(|next| next.sent), Some(1));
        // A clock that is a little ahead of this one holds a link back, one that is far ahead doesn't.
        assert_eq!(count.next(now - 60_000, "as it was"), None);
        assert_eq!(
            count.next(now - 2 * DAY * 1_000, "as it was").map(|next| next.sent),
            Some(1)
        );
    }

    #[test]
    fn an_error_that_quotes_the_mail_is_not_written() {
        let link = "17.1799999999.0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let to = "ada@example.test";
        assert_eq!(
            without("550 5.1.1 <ada@example.test>: mailbox unavailable", &[link, to]),
            "550 5.1.1 <…>: mailbox unavailable"
        );
        assert_eq!(without("connection refused", &[link, to]), "connection refused");
        for quoted in [
            format!(
                "rejected: https://a.example/admin/login/new-password#{}=\r\n{}",
                &link[..40],
                &link[40..]
            ),
            format!("rejected: {}", &link[30..60]),
            "bad recipient adaexample.test".to_owned(),
        ] {
            let said = without(&quoted, &[link, to]);
            assert_eq!(said, "it quotes the mail, so it isn't written here", "{quoted}");
        }
    }
}
