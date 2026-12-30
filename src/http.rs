//! The admin's routes: signing in and out, the dashboard, and the middleware in front of them.

use std::marker::PhantomData;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Once, OnceLock, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use laravel::auth::events::{AttemptingLogin, CredentialsValidated, LoginFailed, LoginThrottled};
use laravel::auth::{Auth, TwoFactorRequired};
use laravel::container::Inject;
use laravel::cookie::EncryptCookies;
use laravel::db::{self, Builder};
use laravel::hash::Password;
use laravel::http::header::{self, HeaderName, HeaderValue};
use laravel::http::middleware::{LimitBody, LimitUploads, PreventRequestForgery};
use laravel::http::{Middleware, MiddlewareGroup, Next, StatusCode};
use laravel::inertia::{self, Inertia, Page, Props, RootPage, props};
use laravel::prelude::*;
use laravel::rate_limit::{self, Limit};
use laravel::session::StartSession;
use laravel::time::{ExactDuration, ToSpan};
use laravel::validation::{InvalidInput, ValidRequest};
use laravel::view::Html;
use laravel_http::axum::{self, body::Body};
use tokio::sync::{Semaphore, watch};
use tokio::time::{timeout, timeout_at};

use crate::access::{Access, LoadAccess, lock, outlives};
use crate::account;
use crate::capability::ACCESS_ADMIN;
use crate::code::{self, Begun, Waiting};
use crate::config::{AdminConfig, LostPassword};
use crate::form::XSRF_COOKIE;
use crate::on_site::{self, Drawn};
use crate::registry::{Admin, MenuItem, menu_seen};
use crate::resource::Notice;
use crate::sign_in::Steps;
use crate::stays::Became;
use crate::unmade;
use crate::user::AdminUser;

/// How long a page of the admin's that changes something has for its answer.
pub(crate) const PAGE_TIME: Duration = Duration::from_secs(30);

/// The session key of the admin page a guest asked for before signing in.
pub(crate) const INTENDED: &str = "admin.intended";

/// The session key of the message the next admin page shows.
pub(crate) const NOTICE: &str = "admin.notice";

/// The session key of what the sign-in page says once, above its form.
pub(crate) const AT_SIGN_IN: &str = "admin.login_said";

/// The longest path kept for after sign-in, in bytes. Anyone can ask for any path, and what is
/// kept is stored for a visitor who hasn't signed in.
const MAX_INTENDED: usize = 512;

/// How many sign-ins one client may try in a minute on one address. It is the limit Laravel's own
/// sign-in has, counted for the same client ([`password_try`]), and the only one here. A count for
/// a client whatever it types, or for an address whoever types it, is shared by people who have
/// nothing to do with each other: everyone behind one address, or everyone who knows an address.
/// Either lets one of them shut the others out.
const ACCOUNT_TRIES: u32 = 5;

/// What a sign-in over either limit is told.
pub(crate) const TOO_MANY: &str = "Too many login attempts. Please try again in a minute.";

/// The header that tells the admin's page to load an address afresh.
const INERTIA_LOCATION: &str = "x-inertia-location";

/// What a refused sign-in says, whatever the reason: no such account, a wrong password, or an
/// account that may not enter the admin.
const REFUSED: &str = "These credentials do not match our records.";

pub(crate) fn settings() -> AdminConfig {
    laravel::config().section::<AdminConfig>().clone()
}

/// The site's own tab icon and colour, as the document's head carries them. They are part of
/// the document a browser loads once, so no visit after the first is told them again.
///
/// Both were judged when the application started, and are judged here again, where they become
/// markup: an icon that is not a plain path or a colour that is not six hexadecimal digits is
/// left out.
pub(crate) fn look(settings: &AdminConfig) -> String {
    let mut head = String::new();
    if let Some(icon) = settings.icon.as_deref().filter(|_| settings.has_pictures_here()) {
        head.push_str("<link rel=\"icon\" href=\"");
        head.push_str(icon);
        head.push_str("\">");
    }
    if let Some(color) = settings.color.as_deref().filter(|_| settings.has_plain_color()) {
        // The three numbers the stylesheet makes its see-through colours from.
        let channel = |at: usize| u8::from_str_radix(&color[at..at + 2], 16).unwrap_or_default();
        let (red, green, blue) = (channel(1), channel(3), channel(5));
        // The stylesheet names darker and lighter shades of its colour: they are mixed from this one.
        head.push_str(&format!(
            "<style>.cms-admin,.cms-login{{--wp-highlight:{color};--wp-highlight-rgb:{red} {green} {blue};\
             --wp-highlight-10:color-mix(in srgb,{color} 90%,#000);--wp-highlight-20:color-mix(in srgb,{color} 80%,#000);\
             --wp-link-hover:color-mix(in srgb,{color} 80%,#000);--wp-submenu-focus:color-mix(in srgb,{color} 65%,#fff)}}</style>"
        ));
    }

    head
}

/// The middleware an admin route runs: the `web` group's own, then the admin's Inertia.
///
/// The admin's routes sit outside the `web` group. An application that runs its own Inertia
/// middleware there would otherwise judge the admin's visits by its own asset version and answer
/// each one with a reload.
///
/// `extra` is the application's own middleware for the admin, from
/// [`AdminServiceProvider::middleware`](crate::AdminServiceProvider::middleware). It runs once
/// the session is there and before the admin reads who is signed in, so it can refuse a request
/// or send it elsewhere: a second factor, an address list, a check for suspended accounts.
///
/// `door` stands in front of everything but the headers: see [`Door`]. `steps` is asked whether a
/// session has passed the step after the password.
///
/// [`WithTheUsers`] stands right behind the door, where nothing is stored yet for whoever asks, and once more behind `extra`,
/// which may give the request another connection as well.
///
/// What the admin asks at one place is one layer, however much it is: [`Front`], [`Bodies`], [`LoadAccess`]. For each layer of
/// a route the framework copies the request's head, and in a build without optimisation it takes thirty to fifty KB of a thread's
/// stack, which is two megabytes for all that a request does. `tests/depth.rs` holds what is left of it, and `tests/order.rs`
/// the order in which they are asked.
pub(crate) fn stack<U: AdminUser>(extra: &MiddlewareGroup, door: &Door, steps: Steps) -> MiddlewareGroup {
    let with_the_users = WithTheUsers::where_they_are_named::<U>();
    let mut front = MiddlewareGroup::new().with(Front(door.clone()));
    if let Some(with_the_users) = &with_the_users {
        front = front.with(with_the_users.clone());
    }
    let mut stack = in_a_session(front)
        .with(Bodies::<U>(steps.clone(), PhantomData))
        .with(PreventRequestForgery::default());
    stack.append(extra.clone());
    if let Some(with_the_users) = with_the_users {
        stack = stack.with(with_the_users);
    }

    // Read once, here, so the pages' shared values and every check below see one answer.
    pages::<U>(stack.with(LoadAccess::<U>::new(steps)))
}

/// What the route that signs out runs behind: nothing of the application's, and nothing that reads who
/// is signed in or what they may do. A session ends also where the database can't say that, and the
/// answer shows nothing of the admin's to whoever has just left it. It takes a short body from
/// everybody, and no other.
///
/// There is no [`Door`] in front of it: nothing here is counted in the cache store, and a session ends while that can't be
/// had as at any other time. Where the settings switch the admin off (`off`), it ends what can be ended there.
///
/// [`Leaves`] stands in front of all of it, with the means to draw a page of its own.
pub(crate) fn leaving<U: AdminUser>(off: bool) -> MiddlewareGroup {
    let front = pages::<U>(MiddlewareGroup::new().with(Headers))
        .with(Leaves::<U> { off, user: PhantomData })
        .with(OneSpelling)
        .with(GivesNoSession::ToRefusedFiles);

    pages::<U>(
        in_a_session(front)
            .with(crate::form::FormsWithFilesProveOrigin)
            .with(SMALL_FORM)
            .with(SentFromHere),
    )
}

/// The framework's forgery check, for a form that needs no more than a browser's word that it is this site's: whoever signs
/// out has, over plain HTTP under a name, the token of a session that is over, and would be refused for as long as they press.
struct SentFromHere;

impl Middleware for SentFromHere {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        if crate::form::is_sent_from_here(&request) {
            return Ok(next.run(request).await);
        }

        PreventRequestForgery::default().handle(request, next).await
    }
}

fn pages<U: AdminUser>(stack: MiddlewareGroup) -> MiddlewareGroup {
    stack
        .with(inertia::middleware(AdminInertia::<U>(PhantomData)))
        .with(EveryPage)
}

fn in_a_session(front: MiddlewareGroup) -> MiddlewareGroup {
    front
        // In front of the session: a form with files sent where none is taken is refused from
        // its headers, and nothing is stored for whoever sent it. A route that takes files
        // takes this one off itself, so it is a layer of its own.
        .with(crate::form::NoFormsWithFiles)
        .with(EncryptCookies::default())
        .with(StartSession)
}

/// What every request to the admin meets first: its answer gets the admin's headers ([`Headers`]), the [`Door`] is asked, its
/// address is served under one spelling ([`OneSpelling`]), and a form with files that is refused leaves the browser the session
/// it has ([`GivesNoSession::ToRefusedFiles`]).
struct Front(Door);

impl Middleware for Front {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        let headers = Headers::of(&request).await?;
        let turned_away = match self.0.turns_away().await {
            Some(answer) => Some(answer),
            None => other_spelling(&request),
        };
        let mut response = match turned_away {
            Some(answer) => answer,
            None => GivesNoSession::ToRefusedFiles.goes_on(request, next).await,
        };
        headers.on(&mut response);

        Ok(response)
    }
}

/// Leaves the browser the session it has: takes the session's cookie, the token that goes with it and "Remember Me" off an
/// answer, and no other cookie.
///
/// With every answer the framework gives the browser the session that the request was sent with, or a guest's where that
/// one is over. The browser may have another one by then, from a new password, a code or a sign-in in another tab, or none
/// any more, and the answer would put its own in that one's place. So the answers that come late, or that nobody waits
/// for, give none. It stands in front of [`StartSession`].
#[derive(Clone, Copy)]
pub(crate) enum GivesNoSession {
    /// A form with files that is refused, which was on its way for minutes. One that is taken gives the session like any
    /// other answer: a queue of files may take longer than a session lasts.
    ToRefusedFiles,
    /// Whatever is answered at an address that a page asks by itself, right after it gave the browser its session. A
    /// session that is over by then, or that "Remember Me" opens there, is what the next page meets as well.
    BehindAPage,
}

impl Middleware for GivesNoSession {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        Ok(self.goes_on(request, next).await)
    }
}

impl GivesNoSession {
    async fn goes_on(self, request: Request, next: Next) -> Response {
        let has_files = matches!(self, Self::ToRefusedFiles) && crate::form::says_multipart(request.headers());
        let mut response = next.run(request).await;
        let gives_none = match self {
            Self::ToRefusedFiles => has_files && matches!(response.status().as_u16(), 401 | 403),
            Self::BehindAPage => true,
        };
        if gives_none {
            let of_the_sign_in = [&*laravel::config().session.cookie, XSRF_COOKIE, code::REMEMBER_ME];
            let given: Vec<_> = response.headers().get_all(header::SET_COOKIE).iter().cloned().collect();
            response.headers_mut().remove(header::SET_COOKIE);
            for cookie in given {
                let name = cookie.as_bytes().split(|byte| *byte == b'=').next().unwrap_or_default();
                if of_the_sign_in.iter().all(|one| one.as_bytes() != name) {
                    response.headers_mut().append(header::SET_COOKIE, cookie);
                }
            }
        }

        response
    }
}

/// The first thing a request to the admin meets after the headers. No cookie is read, no session
/// is started and nobody is signed in or looked up before it.
///
/// It answers `503` at every address the admin serves where the application is set up with
/// something the admin can't be served on: sessions that signing out can't end, or a cache store
/// that keeps no count, so that any number of wrong passwords would be looked at. A request says
/// nothing of that: the answer is made here and is no error for the framework to report, so
/// nobody fills the log by asking.
///
/// What the settings say is read when the application starts ([`Door::new`]'s `off`). What the
/// cache store does with what it is given the settings can't say: they name a kind of store, and
/// the framework lets an application put a driver of its own under any name, the built-in ones
/// included. So the store itself is asked, by the first request, and of what it answered one
/// thing is kept: that it keeps. See [`Door::turns_away`].
///
/// It is also where a process that serves says, once, what an operator should know about the
/// setup the admin runs on. The framework boots every provider for every console command and
/// has no place only a server passes, so lines written at the start are written by `migrate`
/// and by a scheduler's every run: said that often, they are read by nobody.
#[derive(Clone)]
pub(crate) struct Door(Arc<Behind>);

struct Behind {
    /// Whether the settings alone switch the admin off.
    off: bool,
    /// What the first request under the admin's path says in the log.
    lines: Vec<Said>,
    /// The step after the password, when there is one.
    steps: Steps,
    said: Once,
    /// Whether the cache store has answered that it keeps what it is given. It is the one
    /// answer that is remembered: "it kept nothing" and "no answer" are true of the moment
    /// they were seen in, and the next request asks again.
    kept: AtomicBool,
    /// The asking that is on its way, or the last one there was. There is one at a time.
    asking: Mutex<Option<Asking>>,
    /// When the log was last told each thing that makes the admin answer `503`, in seconds
    /// since 1970: one clock for each [`Seen`], so that a line that is written often doesn't keep
    /// one that says more from being written at all.
    told: [AtomicU64; 4],
    /// The stores behind a list of stores tried in turn, by name: each of them may come to
    /// hold the counts, so each is asked.
    leaves: Vec<String>,
    /// The ones among them that couldn't be asked yet.
    waiting: Mutex<Vec<String>>,
    some_wait: AtomicBool,
    /// When a store that is waited for is asked again, in seconds since 1970.
    look_again: AtomicU64,
}

/// A line for the log, at the level it is written at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Said {
    Warn(String),
    Info(String),
    /// A warning that people sign in with a password and nothing else, or some of them do. Where a
    /// package added a step after the password, a line that names it is said in its place.
    PasswordAlone(String),
}

/// One asking of the cache store, which runs by itself: no request carries it, so none that
/// gives up or is hung up on leaves an operation of the store half done. It has an end of its
/// own ([`ASKING_ENDS`]): a store that never answers holds it for that long and no longer.
#[derive(Clone)]
struct Asking {
    began: Instant,
    /// Whether the admin can be served, once that is known.
    answer: watch::Receiver<Option<bool>>,
}

impl Asking {
    /// Whether it is still on its way: no answer yet, and the task that gives one is there.
    fn goes_on(&self) -> bool {
        self.answer.borrow().is_none() && self.answer.has_changed().is_ok()
    }
}

/// Which stores an asking asks.
#[derive(Clone, Copy)]
enum Ask {
    /// The default store, and every store behind it when it is a list.
    All,
    /// The stores of a list that couldn't be asked before.
    TheWaiting,
}

/// What was seen that makes the admin answer `503` for now. Each is a line of its own in the
/// log, once a minute.
#[derive(Clone, Copy)]
enum Seen {
    /// A store was given a value and didn't have it when it was read.
    Lost,
    /// A store answered with an error.
    CannotAsk,
    /// A request waited its [`ANSWER_WAIT`] and the asking had no answer yet.
    NoAnswerYet,
    /// An asking had no answer when its [`ASKING_ENDS`] was over, and was given up.
    GivenUp,
}

/// What a store did with the value it was given to keep.
enum Store {
    Keeps,
    /// The value was not there when it was read, this long after the asking began.
    Lost(Duration),
}

/// How long a store that couldn't be asked is left alone, in seconds. It is the time the
/// framework's own list of stores leaves a store that failed.
const LOOK_AGAIN: u64 = 10;

/// How long a request waits for the store's answer, counted from when the asking began. It is
/// far more than a store that works takes, and the wait the admin gives a save of someone's
/// own profile.
const ANSWER_WAIT: Duration = Duration::from_secs(5);

/// How long one asking lives. A store operation that has no answer by then never has one as
/// far as the admin can tell (a connection that was lost without being closed gives none), so
/// the asking is given up with what it held, and the next request begins another, on whatever
/// connection the store gives it then. It is six times what a request waits, so no request
/// waits for an asking that is about to be given up, and a write that waits behind a lock on
/// the cache's table for less than this is still that asking's own.
const ASKING_ENDS: Duration = Duration::from_secs(30);

/// How long the store is asked to keep the value it is asked with, in minutes. The value is
/// read back at once and then taken away, so it has to outlive only the asking that wrote it
/// ([`ASKING_ENDS`]), with room. It is also how long the one thing an asking can leave behind
/// stays: the value of an asking that was given up while its write waited at the server, or
/// whose store answered the taking away with an error.
const KEPT_FOR: i64 = 5;

/// How often the log is told why the admin answers `503` for now, in seconds.
const TOLD_EVERY: u64 = 60;

/// What a browser is shown while the admin is switched off.
const SWITCHED_OFF: &str = "The admin is switched off on this site. The application's log says why.";

/// What a browser is shown while the cache store keeps nothing or gives no answer: it may be
/// served a moment later.
const NOT_NOW: &str = "The admin can't be served right now. The application's log says why.";

fn switched_off() -> Response {
    unavailable(SWITCHED_OFF)
}

pub(crate) fn unavailable(said: &'static str) -> Response {
    said.into_response().with_status(StatusCode::SERVICE_UNAVAILABLE)
}

/// The time in seconds, by the application's own clock.
fn now() -> u64 {
    u64::try_from(laravel::now().timestamp().as_second()).unwrap_or(0)
}

/// The key this process asks every store under, and nothing else counts or keeps under. Every
/// count the admin keeps for a person begins with another word before its first colon
/// (`admin-login:`, `admin-refused:`), so nothing a person types makes one of theirs this one.
///
/// It is one key for the life of the process, and each asking writes over it: whatever an
/// asking leaves behind (see [`KEPT_FOR`]) is one value under one key for a process, however
/// often the store is asked. Another copy of the application has another key, by the moment it
/// first asked, so two copies don't read each other's value.
fn own_key() -> &'static str {
    static KEY: OnceLock<String> = OnceLock::new();

    KEY.get_or_init(|| {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos());

        format!("admin-asks-its-store:{}:{nanos}", std::process::id())
    })
}

/// The value one asking gives the store to keep: no other asking's, so a value an earlier one
/// left under the key is not taken for this one's.
fn own_value() -> String {
    static ASKED: AtomicU64 = AtomicU64::new(0);

    format!("{}:{}", own_key(), ASKED.fetch_add(1, Ordering::Relaxed))
}

/// Asks the cache store `name` whether it keeps what it is given: a value of the admin's own,
/// written under a key of the admin's own, read back, compared and taken away again. It is the
/// one way a store is asked, the default one and each store behind a list.
///
/// Nothing in it reads a clock. The store is told to keep the value for [`KEPT_FOR`], so a
/// store that takes its time over the write, because something else holds a lock on its
/// table, still has it when it is read.
async fn keeps(name: &str) -> laravel::Result<Store> {
    let began = Instant::now();
    let store = laravel::cache::store(name)?;
    let (key, value) = (own_key(), own_value());
    store.put(key, &value, KEPT_FOR.minutes()).await?;
    let back = store.get::<String>(key).await;
    let gone = store.forget(key).await;
    let back = back?;
    gone?;

    Ok(if back.as_deref() == Some(value.as_str()) {
        Store::Keeps
    } else {
        Store::Lost(began.elapsed())
    })
}

impl Door {
    /// `off` is what the settings say: whether the admin can't be served on them. `leaves` are
    /// the stores behind the default cache store when that is a list of stores tried in turn.
    /// `lines` are said by the first request.
    pub(crate) fn new(off: bool, leaves: Vec<String>, lines: Vec<Said>, steps: Steps) -> Self {
        Self(Arc::new(Behind {
            off,
            lines,
            steps,
            said: Once::new(),
            kept: AtomicBool::new(false),
            asking: Mutex::default(),
            told: std::array::from_fn(|_| AtomicU64::new(0)),
            leaves,
            waiting: Mutex::default(),
            some_wait: AtomicBool::new(false),
            look_again: AtomicU64::new(0),
        }))
    }

    /// The asking that is on its way. When none is, one begins here, of `ask`.
    ///
    /// There is one at a time in a process, however many requests arrive: it holds one
    /// connection of the store while the store answers, and the requests hold none. One that
    /// has no answer after [`ASKING_ENDS`] is given up, so that a store operation that never
    /// answers takes the admin away for that long and not for the life of the process.
    fn asking(&self, ask: Ask) -> Asking {
        let mut last = self.0.asking.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(asking) = last.as_ref().filter(|asking| asking.goes_on()) {
            return asking.clone();
        }
        let (tell, answer) = watch::channel(None);
        let asking = Asking {
            began: Instant::now(),
            answer,
        };
        *last = Some(asking.clone());
        let behind = Arc::clone(&self.0);
        // Not waited for by the server when it stops: a store that gives no answer would hold
        // the stop.
        drop(laravel::task::spawn(async move {
            let asked = async {
                match ask {
                    Ask::All => behind.ask().await,
                    Ask::TheWaiting => behind.ask_the_waiting().await,
                }
            };
            // Given up, the asking is dropped here with the operation it waited for, and it
            // has changed nothing it remembers: the next request begins another.
            let kept = laravel::task::timeout(ASKING_ENDS, asked).await.unwrap_or_else(|_| {
                behind.given_up();
                false
            });
            // Nobody may be waiting any more.
            let _ = tell.send(Some(kept));
        }));

        asking
    }

    /// Whether the store keeps, as the asking on its way finds: the request waits for that
    /// answer until [`ANSWER_WAIT`] after the asking began, and no longer.
    async fn kept(&self) -> bool {
        let mut asking = self.asking(Ask::All);
        let left = ANSWER_WAIT.saturating_sub(asking.began.elapsed());
        let Ok(answer) = laravel::task::timeout(left, asking.answer.wait_for(Option::is_some)).await else {
            self.0.no_answer(asking.began.elapsed());
            return false;
        };

        // An asking that ended without an answer is one the next request begins again.
        answer.is_ok_and(|kept| *kept == Some(true))
    }
}

impl Behind {
    fn waiting(&self) -> std::sync::MutexGuard<'_, Vec<String>> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether the log is told now that `seen` makes the admin answer `503`: once in
    /// [`TOLD_EVERY`] seconds in a process for each thing seen, however many ask.
    fn tells(&self, seen: Seen) -> bool {
        let told = &self.told[seen as usize];
        let now = now().max(1);
        let last = told.load(Ordering::SeqCst);

        (last == 0 || now.abs_diff(last) >= TOLD_EVERY)
            && told
                .compare_exchange(last, now, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok()
    }

    /// The store `name` was given a value and didn't have it when it was read.
    fn lost(&self, name: &str, after: Duration) {
        if self.tells(Seen::Lost) {
            tracing::error!(
                "The admin answers `503` for now. It counts the tries at a password in the application's cache \
                 store, the one CACHE_STORE names, and gave the store `{name}` a value to keep for {KEPT_FOR} \
                 minutes: read back {:.1} seconds later, it was not there. On a store that keeps nothing any \
                 number of wrong passwords would be looked at. Set CACHE_STORE to a store that keeps what it is \
                 given, such as `database`. The next request to the admin asks the store again.",
                after.as_secs_f64()
            );
        }
    }

    /// The store `name` couldn't be asked. What it answered is not written: a driver's error
    /// may quote the address it connects to.
    fn cannot_ask(&self, name: &str) {
        if self.tells(Seen::CannotAsk) {
            tracing::error!(
                "The admin answers `503` for now. It counts the tries at a password in the application's cache \
                 store, the one CACHE_STORE names, and the store `{name}` answered with an error when it was \
                 given a value to keep. The next request to the admin asks the store again."
            );
        }
    }

    /// The store has not answered in the time a request waits.
    fn no_answer(&self, after: Duration) {
        if self.tells(Seen::NoAnswerYet) {
            tracing::error!(
                "The admin answers `503` for now. It counts the tries at a password in the application's cache \
                 store, the one CACHE_STORE names, gave that store a value to keep {:.0} seconds ago and has no \
                 answer yet. It answers `503` until the store has answered, and is served from then on if the \
                 store kept the value. A question that has no answer after {} seconds is given up, and the next \
                 request to the admin asks the store again.",
                after.as_secs_f64(),
                ASKING_ENDS.as_secs()
            );
        }
    }

    /// An asking had no answer when its time was over.
    fn given_up(&self) {
        if self.tells(Seen::GivenUp) {
            tracing::error!(
                "The admin answers `503` for now. It counts the tries at a password in the application's cache \
                 store, the one CACHE_STORE names, and that store gave no answer in {} seconds to a value it was \
                 given to keep. The admin has given that question up. The next request to the admin asks the \
                 store again.",
                ASKING_ENDS.as_secs()
            );
        }
    }

    /// Asks the store, and every store behind it when it is a list. Whether the admin can be
    /// served on them; what stands against it has been said.
    async fn ask(&self) -> bool {
        let default = laravel::cache::manager().default_store_name().to_owned();
        match keeps(&default).await {
            Ok(Store::Keeps) => {}
            Ok(Store::Lost(after)) => {
                self.lost(&default, after);
                return false;
            }
            Err(_) => {
                self.cannot_ask(&default);
                return false;
            }
        }
        let mut waiting = Vec::new();
        for leaf in &self.leaves {
            match keeps(leaf).await {
                Ok(Store::Keeps) => {}
                Ok(Store::Lost(after)) => {
                    self.lost(leaf, after);
                    return false;
                }
                // A store of the list that is down now is one the list passes over now. It is
                // asked again before long, and until it answers nothing is held against it.
                Err(_) => waiting.push(leaf.clone()),
            }
        }
        self.look_again.store(now() + LOOK_AGAIN, Ordering::SeqCst);
        self.some_wait.store(!waiting.is_empty(), Ordering::SeqCst);
        *self.waiting() = waiting;
        self.kept.store(true, Ordering::SeqCst);

        true
    }

    /// Whether it is time to ask the stores of a list that couldn't be asked before: for one
    /// request in [`LOOK_AGAIN`] seconds it is.
    fn is_time(&self) -> bool {
        let due = self.look_again.load(Ordering::SeqCst);
        let now = now();

        now >= due
            && self
                .look_again
                .compare_exchange(due, now + LOOK_AGAIN, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok()
    }

    /// Asks the stores of a list that couldn't be asked before. One that keeps nothing takes
    /// back what the admin remembered: the next request asks every store again.
    async fn ask_the_waiting(&self) -> bool {
        let waiting = self.waiting().clone();
        for leaf in waiting {
            match keeps(&leaf).await {
                Ok(Store::Keeps) => self.waiting().retain(|name| *name != leaf),
                Ok(Store::Lost(after)) => {
                    self.lost(&leaf, after);
                    self.kept.store(false, Ordering::SeqCst);
                    return false;
                }
                Err(_) => {}
            }
        }
        if self.waiting().is_empty() {
            self.some_wait.store(false, Ordering::SeqCst);
        }

        true
    }
}

impl Door {
    /// What is answered in place of the admin where it can't be served, and nothing where it can.
    ///
    /// The first request asks the cache store whether it keeps what it is given. A store that
    /// does is remembered as one for the life of the process, and nothing is asked again:
    /// asking on every request would be cache operations on every page. Nothing else is
    /// remembered. A store that kept nothing, one that answered with an error and one that has
    /// given no answer in five seconds each give the request a `503`, and the next request
    /// asks again: so a store that was slow or locked while it was asked is served on from the
    /// moment it keeps, with no new start, and the log says what was seen, each thing once a
    /// minute.
    ///
    /// The asking runs by itself, one at a time, and requests wait for its answer: a hundred
    /// that arrive together are three operations of the store, and a store that gives no
    /// answer holds one operation and no request. An asking that has no answer after thirty
    /// seconds is given up, and the next request begins another: an operation that never
    /// answers, as on a connection that was lost without being closed, takes the admin away
    /// for those thirty seconds and no longer.
    async fn turns_away(&self) -> Option<Response> {
        let door = &self.0;
        if door.off {
            return Some(switched_off());
        }
        door.said.call_once(|| {
            let step = door.steps.first();
            for line in &door.lines {
                match (line, &step) {
                    (Said::PasswordAlone(_), Some(step)) => {
                        tracing::info!(
                            step = step.name(),
                            "Admin: after the password, everyone's sign-in to the admin goes through this step"
                        );
                    }
                    (Said::Warn(line) | Said::PasswordAlone(line), _) => tracing::warn!("{line}"),
                    (Said::Info(line), _) => tracing::info!("{line}"),
                }
            }
        });
        if !door.kept.load(Ordering::SeqCst) {
            if !self.kept().await {
                return Some(unavailable(NOT_NOW));
            }
        } else if door.some_wait.load(Ordering::SeqCst) && door.is_time() {
            // Beside this request, which waits for nothing: until such a store answers,
            // nothing is held against it.
            drop(self.asking(Ask::TheWaiting));
        }

        None
    }
}

/// Answers `503` to a request that runs under another connection than the users are on: a change would be made on two then,
/// each kept or undone by itself. An application may run some of its requests so (`db::using_connection`).
///
/// Only a model that names a connection stays behind. One that names none goes along with everything else, so there is
/// nothing to ask, and this stands in nobody's way.
#[derive(Clone)]
struct WithTheUsers {
    theirs: &'static str,
    model: &'static str,
    said: Arc<Once>,
}

impl WithTheUsers {
    fn where_they_are_named<U: AdminUser>() -> Option<Self> {
        Some(Self {
            theirs: U::META.connection?,
            model: std::any::type_name::<U>(),
            said: Arc::default(),
        })
    }
}

impl Middleware for WithTheUsers {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        let Self { theirs, model, said } = self;
        let own = db::default_connection()?;
        if own.name() == *theirs {
            return Ok(next.run(request).await);
        }
        said.call_once(|| {
            tracing::error!(
                "The admin answers `503` to every request that runs under another database connection than the users are on. \
                 This one runs under `{}`, and the user model `{model}` names `{theirs}`. The admin makes each change of a \
                 user, a role or a password in one transaction, which is open on one connection alone. Take `connection = \
                 \"{theirs}\"` off the model, and the users are looked for where the request runs; or leave the admin's \
                 addresses out where the application switches. This is said once.",
                own.name()
            );
        });

        Ok(switched_off())
    }
}

/// Serves each address of the admin under one spelling.
///
/// The framework's router takes an address with slashes after it for the address itself:
/// `/admin/login/` is served as `/admin/login`. A rule someone puts in front of the site for
/// one address, such as a proxy's limit on the sign-in form, is written for the address as it
/// is named, and the other spelling would walk past it. So a path that ends in a slash is not
/// served: a page that is asked for is sent to its one spelling, and anything else, a form
/// among them, is answered `404` here, before a session is started or a password is looked at.
///
/// The path is compared as the framework hands it over, with its own ending taken off: nothing
/// is decoded or read apart here. Every other spelling was run against the router (an empty
/// segment, a dot segment, an encoded or a capital letter, `;x`): each is another address to
/// it, and none is the sign-in form.
pub(crate) struct OneSpelling;

impl Middleware for OneSpelling {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        Ok(match other_spelling(&request) {
            Some(answer) => answer,
            None => next.run(request).await,
        })
    }
}

/// What a request under another spelling than the address's own is answered, and nothing for one under its own.
fn other_spelling(request: &Request) -> Option<Response> {
    let path = request.path();
    let one = path.trim_end_matches('/');
    if one == path {
        return None;
    }
    let asked_for = matches!(
        *request.method(),
        laravel::http::Method::GET | laravel::http::Method::HEAD
    );
    // The one spelling is what was asked for less its ending, so it is a path under the
    // admin as this one was, and names no host.
    if asked_for && inside(one, &settings()) {
        let onward = match request.uri().query() {
            Some(query) => format!("{one}?{query}"),
            None => one.to_owned(),
        };
        return Some(Redirect::to(onward).into_response());
    }

    Some("Not Found".into_response().with_status(StatusCode::NOT_FOUND))
}

/// Whether `path` is the admin's root or lies under it.
fn inside(path: &str, settings: &AdminConfig) -> bool {
    path.strip_prefix(&settings.root())
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// Sets, on every answer from the admin, the headers that keep its pages out of caches, out of
/// frames and out of other sites' reach. The admin sets them itself, so they are there whatever
/// the application does with the framework's own.
pub(crate) struct Headers;

/// What an answer tells the caches on its way.
pub(crate) const KEPT_BY_NOBODY: &str = "no-store, private";

impl Middleware for Headers {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        let headers = Self::of(&request).await?;
        let mut response = next.run(request).await;
        headers.on(&mut response);

        Ok(response)
    }
}

/// What [`Headers`] has to know of a request for the headers of its answer.
struct HeadersOf {
    origin: String,
    admin: Inject<Admin>,
}

impl Headers {
    async fn of(request: &Request) -> laravel::Result<HeadersOf> {
        Ok(HeadersOf {
            origin: request.origin(),
            admin: laravel::resolve::<Admin>().await?,
        })
    }
}

impl HeadersOf {
    fn on(self, response: &mut Response) {
        // What a browser may load and do on an admin page: see `registry::policy`. It is the
        // application's own, since a package may have named a site its pictures come from,
        // and this answer's own where its page named more for it: see `Admin::policy_of`.
        // Whatever a layer inside has written under the header's name is replaced below.
        let policy = self.admin.policy_of(response);
        let sites_own = response.extensions_mut().remove::<Drawn>().is_some();
        let headers = response.headers_mut();
        for (name, value) in [
            // A page, or the data of one, names users and what they may do. No cache, shared or
            // the browser's own, keeps it for whoever comes next.
            (header::CACHE_CONTROL, KEPT_BY_NOBODY),
            (header::X_FRAME_OPTIONS, "DENY"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::REFERRER_POLICY, "same-origin"),
        ] {
            headers.insert(name, HeaderValue::from_static(value));
        }
        // The site's own page, drawn as a preview, runs under the policy it has as a visitor sees it.
        if !sites_own {
            headers.insert(header::CONTENT_SECURITY_POLICY, policy);
        }
        // Where an old page is told to reload, named by path alone: the framework writes the
        // full address, with whatever host the request claimed.
        let reload = headers
            .get(INERTIA_LOCATION)
            .and_then(|location| location.to_str().ok())
            .and_then(|location| HeaderValue::from_str(local(location)).ok());
        if let Some(reload) = reload {
            headers.insert(INERTIA_LOCATION, reload);
        }
        // The same for a redirect to this site, such as the framework's own back to a form.
        // One to another site, which only the application's middleware sends, is left alone.
        let onward = headers
            .get(header::LOCATION)
            .and_then(|location| location.to_str().ok())
            .and_then(|location| location.strip_prefix(&self.origin))
            .filter(|path| plain_path(path))
            .and_then(|path| HeaderValue::from_str(if path.is_empty() { "/" } else { path }).ok());
        if let Some(onward) = onward {
            headers.insert(header::LOCATION, onward);
        }
    }
}

/// Marks the answer one of the admin's two password forms gives when it has done what it was
/// asked: signed someone in, or taken their password again. [`OnItsOwnPage`] lets that answer
/// lead where the form sends it, and no other.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Made;

/// `to` as the answer of a form that did what it was asked.
pub(crate) fn made(to: String) -> Response {
    elsewhere(Redirect::to(to).into_response())
}

/// Sends somebody on to `path`, the admin's page they had asked for. Where that is a preview, it is a
/// page of the site's: the open page of the admin's can't go on as that one, so it is loaded afresh.
pub(crate) async fn onward(path: String) -> laravel::Result<Response> {
    if on_site::is_a_preview(&path, &settings()).await? {
        return leave(&path);
    }

    Ok(Redirect::to(path).into_response())
}

/// Marks an answer that leads somewhere else than the form's own page, and means to.
pub(crate) fn elsewhere(mut response: Response) -> Response {
    response.extensions_mut().insert(Made);

    response
}

/// Answers the sign-in form, and the form that asks for the password again, on the page the
/// form belongs to, whenever the form did not do what it was asked.
///
/// A form the framework refuses, and a password the admin does, are sent "back": to the page
/// the request names as where it came from when that is on this site, else to the last page
/// the session saw, else to the site's home page. For a form posted from its own page that is
/// its own page. For one that names no page, or another one, it is somewhere else, inside the
/// admin or outside it, with the refusal's words kept for whatever is shown there: a wrong
/// password at the confirmation could land on the dashboard and say nothing. So every answer
/// of these two forms but the one that says the form was taken ([`Made`]) leads to the form's
/// own page, by its name, where the words are shown.
///
/// One answer is no refusal: that the framework wants its own two-factor code, which it asks for on a
/// page of the application's. That page is not the admin's to draw, so the browser loads it afresh.
pub(crate) struct OnItsOwnPage(pub(crate) &'static str);

impl Middleware for OnItsOwnPage {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        let mut response = next.run(request).await;
        if response.status().is_redirection()
            && response.error().is_some_and(laravel::Error::is::<TwoFactorRequired>)
            && let Some(page) = response.headers().get(header::LOCATION)
        {
            return leave(page.to_str()?);
        }
        if response.status().is_redirection()
            && response.extensions().get::<Made>().is_none()
            && let Ok(page) = HeaderValue::from_str(&settings().url(self.0))
        {
            response.headers_mut().insert(header::LOCATION, page);
        }

        Ok(response)
    }
}

/// The most the admin reads of a request to one of its own forms of a few fields: signing in and
/// out, the password asked for again, and a person's own profile. A list's bulk action has a
/// limit of its own, [`BULK_FORM`].
///
/// An application whose lists take long texts raises the framework's limit for the admin, with
/// a `LimitBody` among the middleware it gives it. That limit is for the forms of those lists.
/// These routes each carry this one, and the framework goes by the limit nearest the route: so
/// the sign-in form, which anyone can post to, is held to this whatever the application raised.
/// A longer body is refused by its length, before it is read.
pub(crate) const SMALL_FORM: LimitBody = LimitBody::bytes(SMALL_FORM_BYTES);

/// [`SMALL_FORM`] in bytes.
const SMALL_FORM_BYTES: usize = 64 * 1024;

/// The most the admin takes of a form with files in it, at every address under its path: what
/// such a form's text needs, and too little for anyone to fill a temporary folder with.
///
/// The framework writes the files of such a form to the temporary folder while the form is
/// read, which the forgery check does to look for its token, and takes 16 MB unless a route
/// says otherwise. That is before the admin knows who is asking, so [`Bodies`] alone would
/// leave it to anyone who is signed in to the application. No form of the admin's has a file in
/// it. A longer one is answered `413`: at once when the length it states is also over the
/// limit on a body, and else once this much of it has been read. What was written of it goes
/// when the request does.
pub(crate) const FORM_WITH_FILES: LimitUploads = LimitUploads::bytes(SMALL_FORM_BYTES);

/// The most the admin reads of a list's bulk action: room for every row of the fullest page,
/// each named by the longest id there is, written as a form writes it at its longest (three
/// characters to the byte, and its field's name before each), and a little for the action and the
/// person's password.
pub(crate) const BULK_FORM: LimitBody =
    LimitBody::bytes(crate::resource::MAX_PER_PAGE as usize * (crate::resource::MAX_ID * 3 + 16) + 8 * 1024);

/// Judges the body of a request from its headers alone, in front of the forgery check, which reads it whole to look for a token in
/// it. A form with files has to prove where it comes from
/// ([`FormsWithFilesProveOrigin`](crate::form::FormsWithFilesProveOrigin)), and a change with a long body is refused from anyone
/// who isn't signed in.
///
/// The forgery check reads the whole body of a change to look for a token in it, up to the
/// route's limit, and it runs before the admin knows who is asking: it has to, since it guards
/// the sign-in form too. At the framework's own limit that is what any page of the application
/// costs. But an application whose lists take long texts raises that limit for the admin, and
/// then megabytes from anyone at all, sent to any address under the admin's path, would be
/// read into memory before they were refused. Nobody who isn't signed in has a long form to
/// send here, so a body over [`SMALL_FORM`], or one that doesn't say its length, is taken only
/// from someone who is.
///
/// It costs a request with a long body nothing more: the framework keeps who is signed in for
/// the rest of the request, so the admin's own look, further on, is answered from this one. A
/// guest costs no query. Every other request passes without a look.
///
/// Where the admin asks for a code after the password, someone whose session has not passed
/// that is a guest here: a password alone opens nothing.
struct Bodies<U>(Steps, PhantomData<fn() -> U>);

impl<U: AdminUser> Middleware for Bodies<U> {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        if let Some(refusal) = crate::form::unproven(&request)? {
            return Ok(refusal);
        }
        let reads = matches!(
            *request.method(),
            laravel::http::Method::GET | laravel::http::Method::HEAD | laravel::http::Method::OPTIONS
        );
        // Short only when it says so, in a length that reads as one number and nothing beside it.
        let short = request.header("transfer-encoding").is_none()
            && request
                .header("content-length")
                .and_then(|length| length.parse::<usize>().ok())
                .is_some_and(|length| length <= SMALL_FORM_BYTES);
        // A form with files gets here only at an address made for them and once a header proved
        // where it comes from: the forgery check reads nothing of it, and the address itself says
        // from the headers who may send it, with words of its own. A guest's is refused there
        // unread, as `401`.
        if !reads && !short && !crate::form::says_multipart(request.headers()) {
            let user: Option<U> = request.user().await?;
            let let_in = match (&user, self.0.first()) {
                (Some(user), Some(_)) => code::was_let_in(&request, user)?,
                (user, _) => user.is_some(),
            };
            if !let_in {
                let first = if user.is_some() {
                    First::TypeACode
                } else {
                    First::SignIn
                };
                // Whoever typed there has to hear of it: a script and a page are told what they are told of a short body.
                return first
                    .told(Sender::of(&request))
                    .unwrap_or_else(|| Err(laravel::abort(413)));
            }
        }

        Ok(next.run(request).await)
    }
}

/// How many refused changes one person leaves a line for in a minute.
const REFUSALS_SAID: u32 = 10;

/// The longest path a refusal's line quotes, in characters.
const MAX_SAID_PATH: usize = 200;

/// Writes down a change that a signed-in person asked for and was not let make: who, by which
/// method and at which path. A change that is made leaves its own line, which names the person
/// too; without this one, someone trying each door in turn would leave nothing but the
/// framework's list of answers, which names nobody.
///
/// A refusal is a `403`, which is also what a screen the person isn't shown answers. Reading a
/// page leaves no line, refused or not. Nor does a request the application's own middleware or
/// the forgery check turned away: both come before the admin has read who is signed in.
///
/// It stands where every such answer passes on its way out, in [`LoadAccess`], so no handler has to remember it.
/// It costs nothing for a change that is let through: the count of lines, which keeps one
/// person to ten a minute, is asked only once a change was refused. What is refused after the
/// tenth leaves one line more, which says that more were refused than are written.
pub(crate) struct Refusals {
    user: String,
    method: String,
    /// What was typed into the address, cut to a length and written as quoted text.
    path: String,
}

impl Refusals {
    /// Of a change that somebody signed in asks for.
    pub(crate) fn of(request: &Request) -> Option<Self> {
        let reads = matches!(
            *request.method(),
            laravel::http::Method::GET | laravel::http::Method::HEAD | laravel::http::Method::OPTIONS
        );

        Access::of(request).filter(|_| !reads).map(|access| Self {
            user: access.user_id().to_owned(),
            method: request.method().to_string(),
            path: request.path().chars().take(MAX_SAID_PATH).collect(),
        })
    }

    /// Once the change was answered with a `403`. What its `error` says beyond that stands in the line, as the person may not
    /// have been told it.
    pub(crate) async fn write_down(&self, error: Option<&laravel::Error>) {
        let Self { user, method, path } = self;
        // Where the person is told words in the error's place, those stand behind it.
        let because = error
            .and_then(|error| match error.is::<unmade::Said>() {
                true => error.chain().next().map(ToString::to_string),
                false => Some(format!("{error:#}")),
            })
            .filter(|because| because != "Forbidden");
        let because: Option<String> = because.map(|because| because.chars().take(MAX_SAID_PATH).collect());
        let because = because.as_ref().map(tracing::field::debug);
        let said = rate_limit::attempt(&format!("admin-refused:{user}:said"), Limit::per_minute(REFUSALS_SAID)).await;
        match said {
            Ok(Ok(_)) => {
                tracing::warn!(user = %user, method = %method, path = ?path, because, "Admin: a change was refused");
            }
            // Over ten this minute: this person's refusals are on record, and one line says
            // that there were more than are written, so that the doors tried after the tenth
            // are not passed over without a word.
            Ok(Err(_)) => {
                let more = rate_limit::attempt(&format!("admin-refused:{user}:more"), Limit::per_minute(1)).await;
                if matches!(more, Ok(Ok(_))) {
                    tracing::warn!(
                        user = %user,
                        "Admin: more of this person's changes were refused than are written down this minute"
                    );
                }
            }
            // The count can't be kept. The line is what matters, so it is written.
            Err(error) => {
                tracing::warn!(user = %user, method = %method, path = ?path, %error, "Admin: a change was refused, and the count of such lines can't be kept");
            }
        }
    }
}

/// What every admin page receives.
#[derive(serde::Serialize)]
struct Shared {
    name: String,
    /// The logo, which the sign-in page shows: a guest is told it, and nobody else.
    #[serde(skip_serializing_if = "Option::is_none")]
    logo: Option<String>,
    /// The footer's line, when the site or the brand has one of its own: told to whoever is
    /// inside, since a guest's page has no footer. The icon and the colour are in the document
    /// itself (see [`look`]), so no page is told them.
    #[serde(skip_serializing_if = "Option::is_none")]
    footer: Option<String>,
    root: String,
    menu: Vec<MenuItem>,
    user: Option<SharedUser>,
    notice: Option<Notice>,
}

#[derive(serde::Serialize)]
struct SharedUser {
    name: String,
}

/// The admin's own Inertia setup: its root view, its bundle's version, and what every page gets.
pub(crate) struct AdminInertia<U>(PhantomData<fn() -> U>);

/// The version of the admin's script. The bundle's address carries a hash of its content, so a new bundle is a new version.
/// Only the path and hash are used: the host is whatever the request claimed.
pub(crate) fn version() -> String {
    local(&laravel::url::vendor_asset("admin", "app.js")).to_owned()
}

impl<U: AdminUser> inertia::Middleware for AdminInertia<U> {
    fn root_view(&self, page: &RootPage<'_>) -> laravel::Result<Html> {
        page.view("admin::app")
            .with_html("look", Html::raw(look(&settings())))
            .render()
    }

    fn version(&self) -> Option<String> {
        Some(version())
    }

    /// Every page is encrypted in the browser's history, so that signing out, which throws the
    /// key away, leaves nothing to read by pressing Back. [`EveryPage`] turns it off where the
    /// browser can't do it.
    fn configure(&self, config: inertia::Config) -> inertia::Config {
        config.encrypt_history(true)
    }

    async fn share(&self, request: &Request) -> laravel::Result<Props> {
        let settings = settings();
        // A guest, or a user who may not enter, learns the admin's name and nothing else.
        let user = match Access::of(request) {
            Some(access) if access.can(ACCESS_ADMIN).await? => Some(access),
            _ => None,
        };
        let mut menu = Vec::new();
        if let Some(access) = &user {
            for item in laravel::resolve::<Admin>().await?.menu_items() {
                let seen = !item.capability.is_empty()
                    && access.can(&item.capability).await?
                    && (!item.managers_only || access.seems_to_manage().await?);
                menu.push((item, seen));
            }
        }
        let notice = match (&user, request.session()) {
            (Some(_), Ok(session)) => session.get::<Notice>(NOTICE),
            _ => None,
        };

        Ok(props! {
            admin => Shared {
                name: settings.name.clone(),
                logo: settings.logo.clone().filter(|_| user.is_none()),
                footer: settings.footer.clone().filter(|_| user.is_some()),
                root: settings.root(),
                menu: menu_seen(menu),
                user: user.map(|access| SharedUser {
                    name: access.user_name().to_owned(),
                }),
                notice,
            },
        })
    }

    fn error_page(&self) -> Option<&str> {
        Some("Error")
    }
}

/// What every page of the admin's passes, right inside what draws it. It sees to two things:
///
/// - It turns the encryption of pages in the browser's history off for a request whose page the
///   browser won't call secure. Only a secure page is given the means to encrypt, and the admin's
///   page stops working when it is asked to encrypt without them.
/// - It leaves the words of a `403` out of the page that tells of it. The framework hands them to
///   that page, which shows none of them, and they may be an error's from below, meant for the log.
///   Of any other status the page gets the status's name alone. A program that asks for JSON is
///   told what the framework tells it everywhere.
pub(crate) struct EveryPage;

impl Middleware for EveryPage {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        if !browser_can_encrypt(request.is_secure(), &request.host()) {
            static SAID: Once = Once::new();
            // The request's host is whatever the request claimed, so it isn't written down.
            SAID.call_once(|| {
                tracing::warn!(
                    "The admin was asked for over plain HTTP under a name that isn't this machine's, where a \
                     browser can't encrypt its history. Serve it over HTTPS; behind a proxy that does, name the \
                     proxy so that the scheme it reports is believed."
                );
            });
            inertia::encrypt_history(false)?;
        }
        let response = next.run(request).await;
        // All it costs any other answer is this look at its status.
        if response.status() != StatusCode::FORBIDDEN || response.error().is_none() {
            return Ok(response);
        }
        // A page has no type yet: it is drawn once the answer has left here. What has one is written already, for a program
        // or by the site's own hand.
        if response.headers().contains_key(header::CONTENT_TYPE) {
            return Ok(response);
        }
        let error = serde_json::json!({ "status": 403, "message": laravel::abort(403).to_string() });

        Ok(response.with_body(inertia::render("Error", props! { error => error })))
    }
}

/// Whether a browser calls a page at this address secure: one served over HTTPS, or by the
/// machine the browser runs on.
fn browser_can_encrypt(https: bool, host: &str) -> bool {
    let host = host.trim_start_matches('[').trim_end_matches(']');

    https
        || host == "localhost"
        || host.ends_with(".localhost")
        || host.parse::<IpAddr>().is_ok_and(|address| address.is_loopback())
}

/// Lets through only a signed-in user who holds the capability to enter the admin. A guest
/// goes to the admin's sign-in page, and a signed-in user without it gets a `403`. Someone
/// whose session has not passed the step after the password goes to the page that asks for a
/// code, and is a guest to everything else. A change that an open page of the admin's sends is told
/// the same in an answer that leaves the page as it stands ([`First::told`]).
///
/// Each of them throws the browser's history key away. The browser may hold pages from before
/// the session ended or the capability was taken, and this is where it learns of it.
pub(crate) struct RequireAdmin;

impl Middleware for RequireAdmin {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        let Some(access) = Access::of(&request) else {
            return match request.extension::<Waiting>() {
                Some(Waiting::ForAnAnswer) => Ok(unavailable(code::NOT_NOW)),
                Some(Waiting::ForACode) => guest(&request, First::TypeACode),
                None => guest(&request, First::SignIn),
            };
        };
        // Not there on the way to the site's own page, which the admin's script draws nothing of: no
        // page of the admin's is in that document, and the next one that is asked for ends here.
        let pages = request.inertia();
        if !access.can(ACCESS_ADMIN).await? {
            forget_pages(pages.as_ref());
            // A visit made inside an open page would draw the refusal into that page's document,
            // which holds what the person saw while they were let in. The refusal is loaded as a
            // new document instead, and every step back from it asks the server again.
            if pages.is_some()
                && request.header("x-inertia").is_some()
                && *request.method() == laravel::http::Method::GET
            {
                return leave(request.path());
            }
            laravel::abort!(403);
        }

        let behind = access
            .is_for_now()
            .then(|| (Sender::of(&request), Form::behind(&request)));
        let mut response = next.run(request).await;
        let Some((sender, form)) = behind.filter(|_| access.wants_a_code()) else {
            return Ok(response);
        };
        // A change was refused for want of a code, which this person needs by now.
        let is_refused = response.status() == StatusCode::UNAUTHORIZED;
        if sender == Sender::Script {
            if is_refused {
                First::TypeACode.mark(&mut response);
            }
            return Ok(response);
        }
        // Of several that are done one after another the first may be done by then, and a page that stays would say of all of
        // them that they aren't.
        if is_refused
            && !Became::here().await.is_kept()
            && let Some(told) = First::TypeACode.told(sender)
        {
            return told;
        }
        if let Some(form) = form {
            form.comes_next();
        }
        forget_pages(pages.as_ref());
        leave_from(pages.as_ref(), &First::TypeACode.address())
    }
}

/// What sent a request, by what it can make of the answer that nobody is let in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sender {
    /// A program, or a script, that asks for JSON.
    Script,
    /// A page of the admin's that sends a change, and runs the script that is served now.
    Page,
    /// Whatever goes where it is sent: a page that is asked for, a plain form, and a page that was opened before an update. Its
    /// script would show in a box what a newer one reads.
    Browser,
}

impl Sender {
    fn of(request: &Request) -> Self {
        if request.expects_json() {
            Self::Script
        } else if is_of_a_page_that_stays(request) {
            Self::Page
        } else {
            Self::Browser
        }
    }
}

/// Whether a request is a change that a page of the admin's sent which runs the script that is served now. That one can say what
/// became of it and leave the page as it stands, with what was typed.
pub(crate) fn is_of_a_page_that_stays(request: &Request) -> bool {
    let reads = matches!(
        *request.method(),
        laravel::http::Method::GET | laravel::http::Method::HEAD | laravel::http::Method::OPTIONS
    );

    !reads && request.header("x-inertia").is_some() && request.header("x-inertia-version") == Some(version().as_str())
}

/// The header by which a `401` says what comes first: `x-admin-asks: sign-in`, or `code` where a code is all that is missing. A
/// script is told of a code alone: without the header it is signed out.
const ASKS: HeaderName = HeaderName::from_static("x-admin-asks");

/// What somebody who isn't let in has to do before anything else.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum First {
    SignIn,
    TypeACode,
}

impl First {
    /// Where it is done.
    fn address(self) -> String {
        let settings = settings();
        match self {
            Self::SignIn => settings.sign_in(),
            Self::TypeACode => settings.url(code::PAGE),
        }
    }

    /// What a `sender` is told that says it to whoever is there, and nothing for one that has to be sent to the address.
    ///
    /// A page knows by the header that it is the admin who says so and not what stands in front of it. The words alone may not
    /// come: a browser that is still sending a long text can lose them. It throws the key to its history away itself, since an
    /// answer that is no page of Inertia's can't have it do that.
    fn told(self, sender: Sender) -> Option<laravel::Result<Response>> {
        let mut told = match sender {
            Sender::Browser => return None,
            Sender::Script => laravel::abort(401).into_response(),
            // As it stands, and not drawn as the page of an error.
            Sender::Page => Json(serde_json::json!({ "message": "Unauthenticated.", "nothing_changed": true }))
                .into_response()
                .with_status(StatusCode::UNAUTHORIZED),
        };
        if sender == Sender::Page || self == Self::TypeACode {
            self.mark(&mut told);
        }

        Some(Ok(told))
    }

    fn mark(self, told: &mut Response) {
        let asks = match self {
            Self::SignIn => "sign-in",
            Self::TypeACode => "code",
        };
        told.headers_mut().insert(ASKS, HeaderValue::from_static(asks));
    }
}

/// The page of the admin's that a change was sent from. Whoever has to type a code before it counts goes back there, where the
/// page can't stay as it is: what they typed was kept there last.
struct Form {
    path: String,
    session: Session,
}

impl Form {
    /// As the browser says it. `None` for what changes nothing, and for a page that is none of the admin's.
    fn behind(request: &Request) -> Option<Self> {
        if *request.method() == laravel::http::Method::GET {
            return None;
        }
        let path = local(request.header("referer")?).split(['?', '#']).next()?;

        Some(Self {
            path: inside_admin(path, &settings()).then(|| path.to_owned())?,
            session: request.session().ok()?.clone(),
        })
    }

    fn comes_next(self) {
        self.session.put(INTENDED, self.path);
    }
}

/// Sends someone who isn't let in to where they do what comes `first`, and keeps the page they asked
/// for. A script is told by a `401`, and so is a page at a change, which stays as it is with what was typed.
fn guest(request: &Request, first: First) -> laravel::Result<Response> {
    if let Some(told) = first.told(Sender::of(request)) {
        return told;
    }
    if first == First::TypeACode
        && let Some(form) = Form::behind(request)
    {
        form.comes_next();
    }
    let pages = request.inertia();
    forget_pages(pages.as_ref());
    let settings = settings();
    if *request.method() == laravel::http::Method::GET
        && inside_admin(request.path(), &settings)
        && let Ok(session) = request.session()
    {
        session.put(INTENDED, request.path());
    }

    leave_from(pages.as_ref(), &first.address())
}

/// Has the browser throw away the key to the admin's pages in its history. `pages` is the admin's own
/// Inertia, where the request runs it.
fn forget_pages(pages: Option<&Inertia>) {
    if let Some(pages) = pages {
        pages.clear_history();
    }
}

/// [`leave`], from an address that may be served without the admin's Inertia: whoever asks there has a
/// document of its own, and a plain redirect loads the next.
fn leave_from(pages: Option<&Inertia>, address: &str) -> laravel::Result<Response> {
    match pages {
        Some(_) => leave(address),
        None => Ok(Redirect::to(address).into_response()),
    }
}

/// Sends the browser to `address` as a page loaded afresh. A visit made inside the open page
/// would keep that page's document, and what it showed, in the browser's memory: a person who
/// is signed out, or whose session has ended, leaves nothing of the admin behind them.
pub(crate) fn leave(address: &str) -> laravel::Result<Response> {
    Ok(inertia::location(address)?.into_response())
}

/// Whether what follows this site's origin in an address is a path on this site and nothing
/// else, once the origin is taken off. `//host` and `/\host` are other sites to a browser.
pub(crate) fn plain_path(path: &str) -> bool {
    // A browser drops tabs and line ends from an address before it reads it, so `/<tab>/host`
    // is `//host` to it. Nothing that isn't written as it will be read is taken for a path.
    let as_read = !path.chars().any(|c| c.is_control() || c.is_whitespace());

    path.is_empty() || (as_read && path.starts_with('/') && !path[1..].starts_with(['/', '\\']))
}

/// The part of an address after its scheme and host: `/vendor/admin/app.js?id=…`. An address
/// that is a path already is left as it is: what looks like a scheme and a host further in,
/// such as an address in its query, is part of the path.
pub(crate) fn local(address: &str) -> &str {
    if address.starts_with('/') {
        return address;
    }
    let after_scheme = address.find("://").map_or(0, |at| at + 3);

    address[after_scheme..]
        .find('/')
        .map_or("/", |at| &address[after_scheme + at..])
}

/// Whether `path` is a page of the admin, and so a safe place to send a user who signed in.
///
/// Only plain segments pass: letters, digits, `-`, `_`, `.` and `~`, never `.` or `..` alone.
/// An encoded character could spell a way out that this text doesn't show, so `%` is refused.
pub(crate) fn inside_admin(path: &str, settings: &AdminConfig) -> bool {
    let root = settings.root();
    let Some(rest) = path.strip_prefix(&root) else {
        return false;
    };
    let plain = |segment: &str| {
        !segment.is_empty()
            && segment != "."
            && segment != ".."
            && segment
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '~'))
    };

    path.len() <= MAX_INTENDED
        && (rest.is_empty() || rest.strip_prefix('/').is_some_and(|rest| rest.split('/').all(plain)))
}

/// Whether the address is one a visitor from the internet has. A loopback, private or carrier
/// address is this machine, its own network, or a proxy the application hasn't named, which then
/// stands for every visitor at once.
pub(crate) fn public(address: IpAddr) -> bool {
    match address.to_canonical() {
        IpAddr::V4(address) => {
            let [first, second, ..] = address.octets();
            // 100.64.0.0/10 is the range carriers share among their customers.
            let shared = first == 100 && (64..128).contains(&second);
            !(address.is_loopback() || address.is_private() || address.is_link_local() || shared)
        }
        IpAddr::V6(address) => !(address.is_loopback() || address.is_unique_local() || address.is_unicast_link_local()),
    }
}

/// Who a request comes from, where tries and log lines are counted: an IPv4 address, or the /64 an
/// IPv6 address is in, as [`Request::ip_network`] says and Laravel's own sign-in counts.
///
/// One range is told apart further than Laravel does. A server that has IPv6 only gets its IPv4
/// visitors through a translator, every one of them in `64:ff9b::/96` (RFC 6052) and so in one /64.
/// There the client is the IPv4 address in the last four bytes: with one count for them all, any
/// visitor could keep everyone else from an account.
pub(crate) fn client(request: &Request) -> String {
    match request.ip() {
        IpAddr::V6(address) if address.segments()[..6] == [0x64, 0xff9b, 0, 0, 0, 0] => {
            let [.., a, b, c, d] = address.octets();
            Ipv4Addr::new(a, b, c, d).to_string()
        }
        _ => request.ip_network(),
    }
}

/// Takes one of the tries a client has at the password of the account that signs in by `login`,
/// before the password is looked at. There is one count, for the sign-in page and for every place
/// a signed-in person is asked for their password again: a session gives nobody more guesses at
/// its account's password than the sign-in page gives everyone. Taken first, a try is counted
/// whether or not others arrive beside it, so a thousand sent together are five looked at.
///
/// `login` is the account's address as it is stored: one account, one count. `client` is who
/// tries, as [`client`] names it: an IPv4 address, or the /64 an IPv6 address is in. One line holds
/// a whole /64, so a count of single addresses would hold nobody on IPv6. Nothing wider is taken for one client: a count that
/// people with nothing to do with each other share lets one of them use up the others' tries.
///
/// `Ok` carries the count's name, for [`rate_limit::clear`] once the password was right. `Err`
/// says how long until there is a try again.
pub(crate) async fn password_try(login: &str, client: &str) -> laravel::Result<Result<String, ExactDuration>> {
    let key = format!("admin-login:{login}|{client}");
    let tries = within(
        &key,
        Limit::per_minute(ACCOUNT_TRIES),
        client,
        "Admin: too many tries at one account's password from this client",
    )
    .await?;

    Ok(tries.map(|()| key))
}

/// Counts a try against `limit`. Over it, the refusal is logged once a minute for the client,
/// so a client that keeps trying can't fill the log.
pub(crate) async fn within(
    key: &str,
    limit: Limit,
    client: &str,
    said: &str,
) -> laravel::Result<Result<(), ExactDuration>> {
    let Err(over) = rate_limit::attempt(key, limit).await? else {
        return Ok(Ok(()));
    };
    if rate_limit::attempt(&format!("{key}:said"), Limit::per_minute(1))
        .await?
        .is_ok()
    {
        tracing::warn!(client, "{said}");
    }

    Ok(Err(over.retry_after()))
}

/// How many sign-ins refused for their password one client is counted for at once before the
/// lines that name nobody stop being written. The framework's limiter gives them back one at
/// a time, each a tenth of a minute after the last: ten at once, then one more every six
/// seconds.
const SIGN_INS_SAID: u32 = 10;

/// Counts a sign-in from `client` that was refused for its password, and says whether the
/// client is within its ten.
///
/// A try at one account's password is one of five a minute from one client, and each that is
/// looked at leaves a line that names the account: those lines are bounded by the tries, and
/// are always written, whatever this answers. But a client may type any number of addresses
/// nobody has, and each would be a line: so a line that names nobody is written only while the
/// client is within its ten, and what is refused beyond that leaves one line a minute which
/// says so. A client can therefore not use its ten up to keep the account it then tries out of
/// the log.
///
/// It is counted for every such refusal, whether or not the address is an account's, so that a
/// refusal does the same work either way: how long one takes tells nobody which addresses have
/// accounts. The right password of an account that may not enter is counted as well, so that
/// its refusal runs as many statements as a wrong password's.
///
/// It costs a sign-in that is made nothing: it is asked once a sign-in was refused. Nothing
/// but lines is bounded by it. The refusal, the count of tries and the event the application
/// is told are as they were.
async fn within_its_lines(client: &str) -> bool {
    let said = format!("admin-login-refused:{client}:said");
    match rate_limit::attempt(&said, Limit::per_minute(SIGN_INS_SAID)).await {
        Ok(Ok(_)) => true,
        Ok(Err(_)) => {
            let once = rate_limit::attempt(&format!("admin-login-refused:{client}:more"), Limit::per_minute(1)).await;
            if matches!(once, Ok(Ok(_))) {
                tracing::warn!(
                    client,
                    "Admin: more sign-ins were refused from this client than ten at once: of those beyond, only \
                     the ones that name an account are written down this minute"
                );
            }
            false
        }
        // The count can't be kept. The line is what matters, so it is written.
        Err(_) => true,
    }
}

/// Whether the account may enter the admin. When that can't be read the answer is no, and the
/// reason goes to the log: an error here would tell whoever typed the password that it was right.
pub(crate) async fn may_enter<U: AdminUser>(user: &U) -> bool {
    enters(user).await.unwrap_or_else(|error| {
        tracing::error!(user = %user.auth_id().to_string(), %error, "Admin sign-in: the account's capabilities can't be read");
        false
    })
}

/// The same, with what kept it from being read.
pub(crate) async fn enters<U: AdminUser>(user: &U) -> laravel::Result<bool> {
    Access::for_user(user).await?.can(ACCESS_ADMIN).await
}

/// The id of the account with this address, for the log, or `unknown`.
async fn account_id<U: AdminUser>(login: &str) -> laravel::Result<String> {
    let with_address = U::admin_users().filter(db::col(U::LOGIN_FIELD).eq(login.to_owned()));
    let user: Option<U> = Builder::<U>::first(&with_address).await?;

    Ok(user.map_or_else(|| "unknown".to_owned(), |user| user.auth_id().to_string()))
}

/// Tells the application's listeners of a sign-in event, as the framework's own sign-in does. A
/// listener that fails is logged, and doesn't decide the sign-in.
pub(crate) async fn emit<E: Send + Sync + 'static>(event: E) {
    if let Err(error) = laravel::event::dispatch(event).await {
        tracing::error!(%error, "A listener for an admin sign-in event failed");
    }
}

/// How long what listens to an event may take when nobody waits for it, in seconds: as long as a request may.
const LISTENS_FOR: i64 = 30;

/// How many people's events may be on their way to who listens: the one that is listened to, and those behind it.
const ON_THEIR_WAY: usize = 100;

/// Says in the log that who listens wasn't told all of an event, unless they were.
struct Untold {
    event: &'static str,
    user: Option<String>,
}

impl Drop for Untold {
    fn drop(&mut self) {
        if let Some(user) = self.user.take() {
            let event = self.event;
            tracing::warn!(
                event,
                user,
                "Admin: who listens wasn't told of a sign-in event, or not to the end: many of this person's or \
                 {ON_THEIR_WAY} people's were on their way already, the application stops, or a listener panicked"
            );
        }
    }
}

/// The same for what `user` has done already. A listener is somebody else's code: nobody waits for it, and nothing it does is
/// undone or held up by it. However many events come at once, one is listened to at a time: a slow listener that asks the
/// database has one connection for all of them, which is counted with those of the admin's changes and looks, and leaves the
/// pages theirs. The line has an end, so that a listener that hangs doesn't fill the memory, and each person has one place in
/// it at a time, with a few of theirs waiting behind that: whoever signs out hundreds of sessions keeps nobody else's from
/// being told. An event that finds no place is a warning in the log, which names whose it was.
pub(crate) fn emit_later<U: AdminUser, E: Send + Sync + 'static>(user: &U, event: E) {
    static LISTENS: Semaphore = Semaphore::const_new(1);
    static LINE: Semaphore = Semaphore::const_new(ON_THEIR_WAY);

    let person = user.auth_id().to_string();
    let mut untold = Untold {
        event: std::any::type_name::<E>(),
        user: Some(person.clone()),
    };
    let told = laravel::task::background(async move {
        let admin = laravel::resolve::<Admin>().await?;
        let Ok(_theirs) = admin.rooms().telling.take_one_of(1, &person).await else {
            return Ok(());
        };
        let Ok(_place) = LINE.try_acquire() else {
            return Ok(());
        };
        let _turn = LISTENS.acquire().await?;
        let heard = laravel::task::timeout(LISTENS_FOR.seconds(), async {
            let _connection = admin.rooms().a_connection_to_listen().await?;
            emit(event).await;

            Ok::<_, laravel::Error>(())
        });
        let heard = heard.await.flatten();
        let user = untold.user.take();
        if let Err(error) = heard {
            let event = untold.event;
            tracing::error!(
                %error,
                event,
                user,
                "A listener for an admin sign-in event took over {LISTENS_FOR} seconds, or had no database connection for as \
                 long, and was given up"
            );
        }

        Ok(())
    });
    if let Err(error) = told {
        tracing::debug!(%error, "Admin: a sign-in event came as the application stops");
    }
}

/// The address an account is stored under, as the database itself reads `typed`: the typed
/// spelling when an account has it, the lowercase one otherwise. The Users screen stores
/// addresses in lowercase, and an application may store them as they were typed.
///
/// It is read from the database and not made here, because the count of tries is named by it
/// ([`password_try`]), and that name has to be one account's and no other's. MySQL and MariaDB
/// read every capitalisation of an address as one account: named by what was typed, each
/// capitalisation would be a count of its own. PostgreSQL and SQLite read two capitalisations as
/// two accounts: named in lowercase, the two would share a count, and one's right password
/// would give the other's guesser new tries.
pub(crate) async fn stored_spelling<U: AdminUser>(typed: &str) -> laravel::Result<String> {
    let stored: Option<String> = db::table(U::META.table)
        .filter(db::col(U::LOGIN_FIELD).eq(typed.to_owned()))
        .value(U::LOGIN_FIELD)
        .await?;

    Ok(stored.unwrap_or_else(|| typed.to_lowercase()))
}

fn refused<U: AdminUser>(message: impl Into<String>) -> laravel::Error {
    InvalidInput::new().with(U::LOGIN_FIELD, message.into()).into()
}

/// The sign-in form.
#[laravel::input]
#[validate(anyone)]
pub struct Login {
    // Looked up as typed. An application decides how it stores addresses, capitals included.
    #[validate(required, email)]
    email: String,
    #[validate(required)]
    password: Password,
    #[serde(default)]
    remember: bool,
}

/// `GET {admin}/login`: the sign-in page. A user who may already enter goes to the dashboard.
pub async fn show_login(request: Request) -> laravel::Result<Response> {
    if let Some(access) = Access::of(&request)
        && access.can(ACCESS_ADMIN).await?
    {
        return Ok(Redirect::to(settings().root()).into_response());
    }

    let lost = match settings().lost_password() {
        LostPassword::Own => Some(settings().url(crate::lost_password::PAGE)),
        LostPassword::Page(page) => Some(page),
        LostPassword::Off => None,
    };

    Ok(inertia::render(
        "Login",
        props! {
            // Where someone goes who lost their password, when there is such a page.
            lost => lost,
            said => request.session()?.get::<String>(AT_SIGN_IN),
        },
    )
    .into_response())
}

/// `POST {admin}/login`: signs the user in through the application's session guard. A client
/// gets five tries a minute on one address, as with Laravel's own sign-in.
///
/// Only an account that may enter the admin is signed in here. The password is checked without
/// opening a session, and an account that may not enter is refused before one is opened, so its
/// refusal is a wrong password's in every way: the same message, the same count, and no cookie.
///
/// With a step after the password ([`SignInStep`](crate::SignInStep)), whoever has to pass it is
/// led to the page that asks for a code, and is signed in there. Where no step asked for one, whoever
/// has the framework's own two-factor sign-in on is led to the page the application has for its code.
pub async fn login<U: AdminUser>(
    auth: Auth<U>,
    session: Session,
    form: ValidRequest<Login>,
) -> laravel::Result<Response> {
    let (form, request) = form.into_parts();
    let address = request.ip();
    // The lines about one try name the address it came from. What is counted is its network.
    let client = address.to_string();
    let network = self::client(&request);
    if !public(address) {
        static SAID: Once = Once::new();
        SAID.call_once(|| {
            tracing::warn!(
                client,
                "An admin sign-in came from a private address. If a proxy stands in front of this site, name it: \
                 until then every visitor is counted as one client, and anyone can use up another's tries."
            );
        });
    }
    // Only a plain address is looked up. A database may read an address with an accent, or with a
    // character that doesn't show, as the plain one: each such spelling would be another way to
    // the same account, counted apart from the others.
    if !crate::form::looks_like_email(&form.email) {
        // Nothing was looked up or hashed for this, so nothing bounds how often it is sent: it
        // is written down once a minute for a client.
        if rate_limit::attempt(&format!("admin-login-odd:{network}:said"), Limit::per_minute(1))
            .await?
            .is_ok()
        {
            tracing::warn!(client, "Admin sign-in refused: not an address the admin takes");
        }
        return Err(refused::<U>(REFUSED));
    }
    let login = stored_spelling::<U>(&form.email).await?;
    let key = match password_try(&login, &network).await? {
        Ok(key) => key,
        Err(retry_after) => {
            emit(LoginThrottled {
                login,
                ip: address,
                retry_after,
            })
            .await;
            return Err(refused::<U>(TOO_MANY));
        }
    };

    emit(AttemptingLogin {
        login: login.clone(),
        remember: form.remember,
    })
    .await;
    let found = account::by_password::<U>(&login, &form.password).await?;
    let enters = match &found {
        Some(user) => may_enter(user).await,
        None => false,
    };
    // Before anything that knows the account by its stored password: a sign-in that waits for a code,
    // the session.
    let user = match found {
        Some(user) if enters => account::hashed_as_now(user, &form.password).await?,
        refused => refused,
    };
    if let Some(user) = &user {
        emit(CredentialsValidated { user: user.clone() }).await;
    }
    let user = match user {
        Some(user) if enters => user,
        user => {
            match &user {
                // A line that names an account is always written. The count of tries bounds
                // them: five a minute at one account from one client. The refusal is counted
                // for the client all the same, as a wrong password's is: the account's grants
                // were read where a wrong password has the account looked for, so the two
                // refusals run as many statements, and how long this one takes doesn't tell
                // whoever typed the password that it was the account's.
                Some(user) => {
                    within_its_lines(&network).await;
                    tracing::warn!(client, user = %user.auth_id().to_string(), "Admin sign-in refused: the account may not enter the admin");
                }
                // The same work whether or not the address is an account's: the account is
                // looked for and the refusal is counted either way.
                None => {
                    let account = account_id::<U>(&login).await?;
                    let within = within_its_lines(&network).await;
                    if within || account != "unknown" {
                        tracing::warn!(client, user = account, "Admin sign-in refused");
                    }
                }
            }
            emit(LoginFailed { user, login }).await;
            return Err(refused::<U>(REFUSED));
        }
    };
    // With a step after the password, whoever has to pass it is not signed in here.
    let mut asked_about = None;
    if let Some(step) = laravel::resolve::<Admin>().await?.step() {
        match code::begin(&*step, &request, &session, &user, form.remember).await? {
            Begun::Through(person) => asked_about = Some(person),
            Begun::Held => {
                rate_limit::clear(&key).await?;
                return Ok(made(settings().url(code::PAGE)));
            }
            Begun::Refused(why) => return Err(refused::<U>(why)),
        }
    }
    rate_limit::clear(&key).await?;
    // Whoever has the framework's own two-factor sign-in on is not signed in here either: it asks
    // them for their code on the application's page ([`OnItsOwnPage`]). A step that got a code of its
    // own has signed them in by then, and never comes here. Whom it asked nothing gets here, and the
    // admin's door asks it again, as of every session that wasn't opened here.
    let signed_in = if user.two_factor().is_some() {
        auth.login(&user).with_two_factor().remember(form.remember).await
    } else {
        account::sign_in(&auth, &user, form.remember).await.map(drop)
    };
    if let Err(error) = signed_in {
        if error.is::<TwoFactorRequired>() {
            crate::confirm::typed_now(&session, &user);
            tracing::info!(
                client,
                user = %user.auth_id().to_string(),
                "Admin sign-in: the password was right, and the application's own two-factor code is wanted"
            );
        }
        return Err(error);
    }
    if let Some(person) = &asked_about {
        code::asked_nothing(&session, person, &user);
    }
    // Signing in here is typing the password: the screens that ask for it again don't, for a while.
    crate::confirm::typed_now(&session, &user);
    tracing::info!(client, user = %user.auth_id().to_string(), "Admin sign-in");

    let settings = settings();
    let intended = session
        .pull::<String>(INTENDED)
        .filter(|path| inside_admin(path, &settings));

    onward(intended.unwrap_or_else(|| settings.root())).await.map(elsewhere)
}

/// `POST {admin}/logout`: signs the user out, of the site as well, since they share a session.
///
/// It ends the session, and leaves whose it was to `Leaves`, which goes on once the session is out of its store.
pub async fn logout<U: AdminUser>(
    auth: Auth<U>,
    session: Session,
    inertia: Inertia,
    request: Request,
) -> laravel::Result<Response> {
    let Some(left) = request.extension::<Left<U>>() else {
        return Err(laravel::Error::msg(
            "nothing goes on with a sign-out here once the session is over",
        ));
    };
    let whose = account::ends(auth, &session, request.encrypter()?, left.until).await?;
    lock(&left.whose).replace(whose);
    // Pages are encrypted in the browser's history; this throws their key away.
    inertia.clear_history();

    Ok(leave(&settings().sign_in())?.without_cookie(code::REMEMBER_ME))
}

/// Whose session a sign-out ended, once its handler ran, and by when all of it is over.
#[derive(Clone)]
struct Left<U: AdminUser> {
    whose: Arc<Mutex<Option<account::Whose<U>>>>,
    until: Instant,
}

/// How long a sign-out may take, in seconds: nothing of it goes on after that, and whoever signs out is told what is so.
const LEAVES_WITHIN: u64 = 10;

/// How long the answer to a sign-out waits for the form that came with it, in seconds, and how much of that is read.
const READS_AWAY_WITHIN: u64 = 1;
const READS_AWAY_BYTES: usize = 16 * 1024;

/// Signs out in this order: the session ends in its store, then the browsers that remember a sign-in forget it, then whoever
/// signed out is answered. It goes on without somebody who closes the page as they press, and nothing in it waits for the
/// form: that is read beside it, and only the answer waits for that ([`read_away`]).
///
/// Where the session couldn't be ended, this browser is told to forget it, so that whoever sits down at it next isn't
/// signed in once the sessions are to be had again. The browser's own word that the form is this site's stands in for the
/// session's token, which can't be read then.
///
/// Where the settings switch the admin off, the answer is what it is at every other address, and says nothing of a session:
/// what such sites keep one in is often why.
struct Leaves<U> {
    off: bool,
    user: PhantomData<fn() -> U>,
}

impl<U: AdminUser> Middleware for Leaves<U> {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        let until = Instant::now() + Duration::from_secs(LEAVES_WITHIN);
        let is_ours = crate::form::is_sent_from_here(&request);
        let has_a_session = brings_a_session(&request)?;
        let inertia = request.inertia();
        // The browser's word is enough then, and the sign-out goes on without a form that has nothing more to say, or never ends.
        let (mut request, form) = if is_ours {
            without_its_body(request)
        } else {
            (request, Body::empty())
        };
        let left = Left::<U> {
            whose: Arc::default(),
            until,
        };
        request.extensions_mut().insert(left.clone());
        let signs_out = outlives(async move {
            let answer = timeout_at(until.into(), next.run(request)).await.ok()?;
            let whose = lock(&left.whose).take();
            let is_forgotten = match whose {
                Some(whose) => account::forgets(whose, until).await,
                None => true,
            };

            Some((answer, is_forgotten))
        });
        // The sign-out is a task of its own and goes on by itself. Once it is over nothing of it is held: this waits with the
        // answer alone, and with what is left of the form.
        let (signed_out, ()) = tokio::join!(signs_out, read_away(form));
        let (answer, is_forgotten) = signed_out
            .ok()
            .flatten()
            .unwrap_or_else(|| (unavailable(NOT_NOW), false));
        if self.off {
            return Ok(with_the_cookies_of(&answer, switched_off()));
        }
        let is_ended = !answer.status().is_server_error();
        let Some(inertia) = inertia.filter(|_| !(is_ended && is_forgotten)) else {
            return Ok(answer);
        };
        if is_ended {
            return Ok(with_the_cookies_of(
                &answer,
                says_what_is_left(&inertia, STILL_REMEMBERED),
            ));
        }
        if !(is_ours && has_a_session) {
            return Ok(answer);
        }
        tracing::warn!(
            "Admin sign-out: the session couldn't be ended, or not within {LEAVES_WITHIN} seconds. This browser was told to \
             forget it. It may be valid until it expires for whoever has its cookie"
        );

        Ok(says_what_is_left(&inertia, STILL_VALID)
            .without_cookie(laravel::config().session.cookie.as_str())
            .without_cookie(code::REMEMBER_ME))
    }
}

/// `said` in place of `answer`, with what that gives the browser to keep or to forget.
fn with_the_cookies_of(answer: &Response, mut said: Response) -> Response {
    for cookie in answer.headers().get_all(header::SET_COOKIE) {
        said.headers_mut().append(header::SET_COOKIE, cookie.clone());
    }

    said
}

fn says_what_is_left(inertia: &Inertia, message: &'static str) -> Response {
    let error = serde_json::json!({ "status": 503, "message": message });
    let page = inertia.clear_history().render("Error", props! { error => error });

    (StatusCode::SERVICE_UNAVAILABLE, page).into_response()
}

/// `request` as one that was sent with nothing in it, and the form it came with. It still says of what kind that is: a form
/// with files is refused by that alone, here as anywhere, and is not handed on, so that nothing of it is read.
fn without_its_body(request: Request) -> (Request, Body) {
    let (mut parts, form) = request.into_http().into_parts();
    for says in [header::CONTENT_LENGTH, header::TRANSFER_ENCODING] {
        parts.headers.remove(says);
    }

    let form = if crate::form::says_multipart(&parts.headers) {
        Body::empty()
    } else {
        form
    };
    let request = Request::from_http(axum::http::Request::from_parts(parts, Body::empty()));

    (request, form)
}

/// Reads a form that nobody asks for and throws it away, up to [`READS_AWAY_BYTES`] and for [`READS_AWAY_WITHIN`] at the most.
///
/// A form that is dropped before it has come is answered with the end of the connection, and what the browser still sends
/// then meets a closed one. Safari takes that for a request that failed, answer and all: whoever pressed "Log Out" stayed on
/// the page, signed out and not told so.
async fn read_away(form: Body) {
    let whole = axum::body::to_bytes(form, READS_AWAY_BYTES);
    // Read, too long, too late, or whoever sent it is gone: the answer is the same.
    let _ = timeout(Duration::from_secs(READS_AWAY_WITHIN), whole).await;
}

/// Whether a cookie came along that this application made for a session, or to remember a sign-in.
fn brings_a_session(request: &Request) -> laravel::Result<bool> {
    let config = laravel::config();
    for name in [config.session.cookie.as_str(), code::REMEMBER_ME] {
        if let Some(cookie) = request.cookie(name)
            && laravel_http::cookie::decrypt_value(name, &cookie, request.encrypter()?).is_some()
        {
            return Ok(true);
        }
    }

    Ok(false)
}

const STILL_REMEMBERED: &str = "Your session in this browser is ended. Your account couldn't be written to just now, so \
                                browsers that remember you may do so still: others, a copy of this one's cookies, and this one \
                                too if a page of the site was loading in another tab. Sign in and out again in a few minutes \
                                and none remembers you. One that opened the site meanwhile stays signed in: only a new \
                                password ends that.";
const STILL_VALID: &str = "This browser was told to forget you, but it isn't sure that your session is over: what keeps it \
                           can't be reached just now. A page that was loading in another tab may bring it back. So close the \
                           other tabs, open the admin again in a few minutes, and log out again if it opens. Whoever has a copy \
                           of this browser's cookies may be able to use them until they run out, and other browsers that \
                           remember you may do so still. A new password ends all of that.";

/// `GET {admin}`: the dashboard of an application whose packages add no box to it, and of a person who has none.
pub async fn dashboard() -> Page {
    inertia::render("Dashboard", ())
}

/// Any other page under the admin. It is a route so that the answer passes the admin's
/// middleware like every other: a guest is sent to sign in, and nobody is told more than `404`.
pub async fn unknown() -> laravel::Result<Response> {
    laravel::abort!(404)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> AdminConfig {
        AdminConfig {
            path: "admin".to_owned(),
            name: "Test".to_owned(),
            logo: None,
            icon: None,
            color: None,
            footer: None,
            login: None,
            cookie_sessions: false,
            confirm_password: true,
            unfiltered_html: true,
            uploads_at_once: "4".to_owned(),
            lost_password: None,
            networks_inside: String::new(),
            timezone: "UTC".to_owned(),
        }
    }

    #[test]
    fn the_documents_head_carries_the_icon_and_the_colour_and_nothing_that_is_not_one() {
        assert_eq!(look(&settings()), "");

        let mut named = settings();
        named.icon = Some("/vendor/admin/icon.png".to_owned());
        named.color = Some("#0A7d5c".to_owned());
        let head = look(&named);
        assert!(
            head.starts_with("<link rel=\"icon\" href=\"/vendor/admin/icon.png\"><style>"),
            "{head}"
        );
        assert!(
            head.contains("{--wp-highlight:#0A7d5c;--wp-highlight-rgb:10 125 92;"),
            "{head}"
        );
        assert!(head.ends_with("</style>"), "{head}");

        // A value that got here unjudged, as one put into the settings after the application
        // started would, is left out of the markup.
        for icon in [
            "/i.png\"><script>alert(1)</script>",
            "https://cdn.example/i.png",
            "javascript:alert(1)",
        ] {
            let mut named = settings();
            named.icon = Some(icon.to_owned());
            assert_eq!(look(&named), "", "{icon}");
        }
        for color in ["red", "#12345", "#0a7d5c}</style><script>alert(1)</script>", "#ééé"] {
            let mut named = settings();
            named.color = Some(color.to_owned());
            assert_eq!(look(&named), "", "{color}");
        }
    }

    #[test]
    fn only_admin_paths_are_safe_to_return_to() {
        let settings = settings();
        for inside in [
            "/admin",
            "/admin/users",
            "/admin/users/7/edit",
            "/admin/notes/a.b~c_d-e/edit",
        ] {
            assert!(inside_admin(inside, &settings), "{inside}");
        }
        let long = format!("/admin/{}", "a".repeat(MAX_INTENDED));
        for outside in [
            "/",
            "/administrator",
            "//evil.example",
            "/admin//evil.example",
            "https://evil.example/admin",
            "/admin/../x",
            "/admin/%2e%2e/new",
            "/admin/%2E%2E/new",
            "/admin/./x",
            "/admin/x/..",
            "/admin/",
            "/admin\\x",
            "/admin/a b",
            "/admin/x?next=//evil.example",
            long.as_str(),
            "",
        ] {
            assert!(!inside_admin(outside, &settings), "{outside}");
        }
    }

    #[test]
    fn an_address_loses_its_scheme_and_host() {
        assert_eq!(
            local("http://evil.example/vendor/admin/app.js?id=abc"),
            "/vendor/admin/app.js?id=abc"
        );
        assert_eq!(
            local("https://sub.127.0.0.1:1/vendor/admin/app.js"),
            "/vendor/admin/app.js"
        );
        assert_eq!(local("/vendor/admin/app.js?id=abc"), "/vendor/admin/app.js?id=abc");
        assert_eq!(local("http://host.example"), "/");
        // What is a path already stays what it is, whatever its query spells.
        for path in [
            "/admin/files?s=https://other.example//other.example/x",
            "/admin/files?next=//other.example/x",
            "/admin/a://b/c",
        ] {
            assert_eq!(local(path), path);
        }
        assert_eq!(
            local("http://host.example/admin/files?s=https://other.example//other.example/x"),
            "/admin/files?s=https://other.example//other.example/x"
        );
    }

    #[test]
    fn only_a_path_on_this_site_is_left_of_a_redirect() {
        for path in ["", "/", "/admin", "/admin/users?s=a//b", "/a/b//c"] {
            assert!(plain_path(path), "{path}");
        }
        for other in [
            "//evil.example/x",
            "/\\evil.example",
            "///evil.example",
            ".evil.example/x",
            "evil",
            // What a browser reads as one of the above, once it has dropped what it drops.
            "/\t/evil.example/x",
            "/\t\\evil.example",
            "/\n/evil.example",
            "/ /evil.example",
            "\t//evil.example",
        ] {
            assert!(!plain_path(other), "{other:?}");
        }
    }

    #[test]
    fn an_address_from_the_internet_is_told_from_one_that_stands_for_many() {
        let public = |address: &str| public(address.parse().unwrap());

        for counted in [
            "203.0.113.7",
            "8.8.8.8",
            "2001:db8::1",
            "0.0.0.0",
            "100.63.0.1",
            "100.128.0.1",
        ] {
            assert!(public(counted), "{counted}");
        }
        for own in [
            "127.0.0.1",
            "10.1.2.3",
            "172.17.0.1",
            "192.168.1.9",
            "169.254.0.5",
            "100.64.0.9",
            "100.127.255.254",
            "::1",
            "::ffff:127.0.0.1",
            "fd00::1",
            "fe80::1",
        ] {
            assert!(!public(own), "{own}");
        }
    }

    #[test]
    fn a_browser_encrypts_only_on_a_page_it_calls_secure() {
        for (https, host) in [
            (true, "admin.example.test"),
            (false, "localhost"),
            (false, "app.localhost"),
            (false, "127.0.0.1"),
            (false, "[::1]"),
        ] {
            assert!(browser_can_encrypt(https, host), "{host}");
        }
        for host in ["admin.example.test", "192.168.1.9", "localhost.example", "0.0.0.0"] {
            assert!(!browser_can_encrypt(false, host), "{host}");
        }
    }
}
