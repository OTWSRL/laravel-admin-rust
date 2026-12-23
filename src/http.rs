//! The admin's routes: signing in and out, the dashboard, and the middleware in front of them.

use std::marker::PhantomData;
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Once, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use laravel::auth::Auth;
use laravel::auth::events::{AttemptingLogin, LoginFailed, LoginThrottled};
use laravel::cookie::EncryptCookies;
use laravel::db::{self, Builder};
use laravel::hash::Password;
use laravel::http::header::{self, HeaderValue};
use laravel::http::middleware::{LimitBody, LimitUploads, PreventRequestForgery};
use laravel::http::{Middleware, MiddlewareGroup, Next};
use laravel::inertia::{self, Inertia, Page, Props, RootPage, props};
use laravel::prelude::*;
use laravel::rate_limit::{self, Limit};
use laravel::session::StartSession;
use laravel::time::{ExactDuration, ToSpan};
use laravel::validation::{InvalidInput, ValidRequest};
use laravel::view::Html;

use crate::access::{Access, LoadAccess};
use crate::capability::ACCESS_ADMIN;
use crate::config::AdminConfig;
use crate::registry::{Admin, MenuItem};
use crate::resource::Notice;
use crate::user::AdminUser;

/// The session key of the admin page a guest asked for before signing in.
const INTENDED: &str = "admin.intended";

/// The session key of the message the next admin page shows.
pub(crate) const NOTICE: &str = "admin.notice";

/// The longest path kept for after sign-in, in bytes. Anyone can ask for any path, and what is
/// kept is stored for a visitor who hasn't signed in.
const MAX_INTENDED: usize = 512;

/// How many sign-ins one client may try in a minute on one address. It is the limit Laravel's own
/// sign-in has, and the only one here. A count for a client whatever it types, or for an address
/// whoever types it, is shared by people who have nothing to do with each other: everyone behind
/// one address, or everyone who knows an address. Either lets one of them shut the others out.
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
fn look(settings: &AdminConfig) -> String {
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
/// or send it elsewhere: a second factor, an address list, a check for suspended accounts. The
/// route that signs out is given a stack with none of it.
///
/// `door` stands in front of everything but the headers: see [`Door`].
pub(crate) fn stack<U: AdminUser>(extra: &MiddlewareGroup, door: &Door) -> MiddlewareGroup {
    let stack = MiddlewareGroup::new()
        .with(Headers)
        .with(door.clone())
        .with(OneSpelling);
    let mut stack = stack
        .with(EncryptCookies::default())
        .with(StartSession)
        // In front of the forgery check, which reads a request's body to look for a token in it.
        .with(LongBodies::<U>(PhantomData))
        .with(PreventRequestForgery::default());
    stack.append(extra.clone());

    stack
        // Read once, here, so the pages' shared values and every check below see one answer.
        .with(LoadAccess::<U>::new())
        .with(Refusals)
        .with(inertia::middleware(AdminInertia::<U>(PhantomData)))
        .with(History)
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
/// cache store does with a count the settings can't say: they name a kind of store, and the
/// framework lets an application put a driver of its own under any name, the built-in ones
/// included. So the store itself is asked, by the first request, and what it answered is kept
/// for the life of the process: see [`Door::handle`](Middleware::handle).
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
    said: Once,
    /// What the cache store answered: [`UNASKED`], [`KEPT`] or [`NOTHING`].
    counts: AtomicU8,
    /// Whether the log has been told that the store can't be asked, since it last could.
    down_said: AtomicBool,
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
}

const UNASKED: u8 = 0;
const KEPT: u8 = 1;
const NOTHING: u8 = 2;

/// How long a store that couldn't be asked is left alone, in seconds. It is the time the
/// framework's own list of stores leaves a store that failed.
const LOOK_AGAIN: u64 = 10;

/// What a browser is shown while the admin is switched off.
const SWITCHED_OFF: &str = "The admin is switched off on this site. The application's log says why.";

fn switched_off() -> Response {
    SWITCHED_OFF
        .into_response()
        .with_status(laravel::http::StatusCode::SERVICE_UNAVAILABLE)
}

/// The time in seconds, by the application's own clock.
fn now() -> u64 {
    u64::try_from(laravel::now().timestamp().as_second()).unwrap_or(0)
}

/// A key nothing else counts or keeps under. Every count the admin keeps for a person begins
/// with another word before its first colon (`admin-login:`, `admin-refused:`), so nothing a
/// person types makes one of theirs this one; and each asking has a key of its own, so two that
/// ask at the same moment, in this process or in another copy, don't read each other's try.
fn own_key() -> String {
    static ASKED: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());

    format!(
        "admin-asks-its-store:{}:{nanos}:{}",
        std::process::id(),
        ASKED.fetch_add(1, Ordering::Relaxed)
    )
}

/// Asks the application's default cache store whether it keeps a count, through the limiter
/// the admin counts with: one try under a key of the admin's own against a limit of one, then a
/// second, which a store that kept the first refuses. `None` is an answer that can't be read:
/// the first try refused.
async fn counted() -> laravel::Result<Option<bool>> {
    let key = own_key();
    let once = Limit::per_minute(1);
    let first = rate_limit::attempt(&key, once).await?.is_ok();
    let second = rate_limit::attempt(&key, once).await?.is_ok();
    rate_limit::clear(&key).await?;

    Ok(match (first, second) {
        (true, false) => Some(true),
        (true, true) => Some(false),
        (false, _) => None,
    })
}

/// Asks the cache store `name` whether it keeps what it is given: a value under a key of the
/// admin's own, read back and taken away again. The limiter only counts in the default store,
/// so a store behind a list is asked this way.
async fn keeps(name: &str) -> laravel::Result<bool> {
    let store = laravel::cache::store(name)?;
    let key = own_key();
    let kept = store.add(&key, 1, 60.seconds()).await? && store.get::<i64>(&key).await? == Some(1);
    store.forget(&key).await?;

    Ok(kept)
}

impl Door {
    /// `off` is what the settings say: whether the admin can't be served on them. `leaves` are
    /// the stores behind the default cache store when that is a list of stores tried in turn.
    /// `lines` are said by the first request.
    pub(crate) fn new(off: bool, leaves: Vec<String>, lines: Vec<Said>) -> Self {
        Self(Arc::new(Behind {
            off,
            lines,
            said: Once::new(),
            counts: AtomicU8::new(UNASKED),
            down_said: AtomicBool::new(false),
            leaves,
            waiting: Mutex::default(),
            some_wait: AtomicBool::new(false),
            look_again: AtomicU64::new(0),
        }))
    }
}

impl Behind {
    fn waiting(&self) -> std::sync::MutexGuard<'_, Vec<String>> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The store `name` keeps nothing: the admin is switched off for the rest of the process's
    /// life, and the log says so once.
    fn keeps_nothing(&self, name: &str) -> Response {
        if self.counts.swap(NOTHING, Ordering::SeqCst) != NOTHING {
            tracing::error!(
                "The admin is switched off: it answers `503` at every address it serves. It counts the tries at a \
                 password in the application's cache store, the one CACHE_STORE names, and asked the store \
                 `{name}` to keep a count: the store kept nothing, whatever its settings call it, so any number \
                 of wrong passwords would be looked at. Set CACHE_STORE to a store that keeps what it is given, \
                 such as `database`, and start the application again."
            );
        }

        switched_off()
    }

    /// The store couldn't be asked: this request is answered `503`, the next one asks again,
    /// and the log says so once for as long as it lasts.
    fn cannot_ask(&self) -> Response {
        if !self.down_said.swap(true, Ordering::SeqCst) {
            tracing::error!(
                "The admin answers `503` for now: the application's cache store, the one CACHE_STORE names, \
                 can't be asked whether it keeps a count, and the admin counts the tries at a password there. \
                 The next request asks again."
            );
        }

        switched_off()
    }

    /// Asks the store, and every store behind it when it is a list. `Err` is the answer to
    /// give in place of the page.
    async fn ask(&self) -> Result<(), Response> {
        match counted().await {
            Ok(Some(true)) => {}
            Ok(Some(false)) => return Err(self.keeps_nothing(laravel::cache::manager().default_store_name())),
            Ok(None) | Err(_) => return Err(self.cannot_ask()),
        }
        let mut waiting = Vec::new();
        for leaf in &self.leaves {
            match keeps(leaf).await {
                Ok(true) => {}
                Ok(false) => return Err(self.keeps_nothing(leaf)),
                // A store of the list that is down now is one the list passes over now. It is
                // asked again before long, and until it answers nothing is held against it.
                Err(_) => waiting.push(leaf.clone()),
            }
        }
        self.look_again.store(now() + LOOK_AGAIN, Ordering::SeqCst);
        self.some_wait.store(!waiting.is_empty(), Ordering::SeqCst);
        *self.waiting() = waiting;
        self.down_said.store(false, Ordering::SeqCst);
        // Another request may have found a store that keeps nothing meanwhile: that stands.
        let _ = self
            .counts
            .compare_exchange(UNASKED, KEPT, Ordering::SeqCst, Ordering::SeqCst);

        Ok(())
    }

    /// Asks the stores of a list that couldn't be asked before, when it is time to: one
    /// request in [`LOOK_AGAIN`] seconds does, and the others pass.
    async fn ask_the_waiting(&self) -> Result<(), Response> {
        let due = self.look_again.load(Ordering::SeqCst);
        let now = now();
        if now < due
            || self
                .look_again
                .compare_exchange(due, now + LOOK_AGAIN, Ordering::SeqCst, Ordering::SeqCst)
                .is_err()
        {
            return Ok(());
        }
        let waiting = self.waiting().clone();
        for leaf in waiting {
            match keeps(&leaf).await {
                Ok(true) => self.waiting().retain(|name| *name != leaf),
                Ok(false) => return Err(self.keeps_nothing(&leaf)),
                Err(_) => {}
            }
        }
        if self.waiting().is_empty() {
            self.some_wait.store(false, Ordering::SeqCst);
        }

        Ok(())
    }
}

impl Middleware for Door {
    /// Lets a request through when the admin can be served.
    ///
    /// The first request asks the cache store whether it keeps a count. A store that does is
    /// remembered as one for the life of the process, and nothing is asked again: asking on
    /// every request would be cache operations on every page. A store that keeps nothing
    /// switches the admin off for the life of the process. A store that can't be asked gives
    /// this request a `503` and is asked again by the next: nothing is remembered of "don't
    /// know". Requests that arrive before the first answer each ask for themselves, under keys
    /// of their own, and wait for nobody: no lock is held across the store's answer, so a slow
    /// store slows the requests that ask it and no others.
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        let door = &self.0;
        if door.off {
            return Ok(switched_off());
        }
        door.said.call_once(|| {
            for line in &door.lines {
                match line {
                    Said::Warn(line) => tracing::warn!("{line}"),
                    Said::Info(line) => tracing::info!("{line}"),
                }
            }
        });
        let asked = match door.counts.load(Ordering::SeqCst) {
            NOTHING => return Ok(switched_off()),
            KEPT if door.some_wait.load(Ordering::SeqCst) => door.ask_the_waiting().await,
            KEPT => Ok(()),
            _ => door.ask().await,
        };
        if let Err(answer) = asked {
            return Ok(answer);
        }

        Ok(next.run(request).await)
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
        let path = request.path();
        let one = path.trim_end_matches('/');
        if one == path {
            return Ok(next.run(request).await);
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
            return Ok(Redirect::to(onward).into_response());
        }

        Ok("Not Found"
            .into_response()
            .with_status(laravel::http::StatusCode::NOT_FOUND))
    }
}

/// Whether `path` is the admin's root or lies under it.
fn inside(path: &str, settings: &AdminConfig) -> bool {
    path.strip_prefix(&settings.root())
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// What a browser may load and do on an admin page: the admin's own files and nothing else.
/// Styles set on elements are allowed, because the interface's components position themselves
/// with them.
const CONTENT_SECURITY_POLICY: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; \
     img-src 'self' data:; font-src 'self' data:; connect-src 'self'; object-src 'none'; base-uri 'self'; \
     form-action 'self'; frame-ancestors 'none'";

/// Sets, on every answer from the admin, the headers that keep its pages out of caches, out of
/// frames and out of other sites' reach. The admin sets them itself, so they are there whatever
/// the application does with the framework's own.
pub(crate) struct Headers;

impl Middleware for Headers {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        let origin = request.origin();
        let mut response = next.run(request).await;
        let headers = response.headers_mut();
        for (name, value) in [
            // A page, or the data of one, names users and what they may do. No cache, shared or
            // the browser's own, keeps it for whoever comes next.
            (header::CACHE_CONTROL, "no-store, private"),
            (header::X_FRAME_OPTIONS, "DENY"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::REFERRER_POLICY, "same-origin"),
            (header::CONTENT_SECURITY_POLICY, CONTENT_SECURITY_POLICY),
        ] {
            headers.insert(name, HeaderValue::from_static(value));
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
            .and_then(|location| location.strip_prefix(&origin))
            .filter(|path| plain_path(path))
            .and_then(|path| HeaderValue::from_str(if path.is_empty() { "/" } else { path }).ok());
        if let Some(onward) = onward {
            headers.insert(header::LOCATION, onward);
        }

        Ok(response)
    }
}

/// Marks the answer one of the admin's two password forms gives when it has done what it was
/// asked: signed someone in, or taken their password again. [`OnItsOwnPage`] lets that answer
/// lead where the form sends it, and no other.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Made;

/// `to` as the answer of a form that did what it was asked.
pub(crate) fn made(to: String) -> Response {
    let mut response = Redirect::to(to).into_response();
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
pub(crate) struct OnItsOwnPage(pub(crate) &'static str);

impl Middleware for OnItsOwnPage {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        let mut response = next.run(request).await;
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
/// says otherwise. That is before the admin knows who is asking, so [`LongBodies`] alone would
/// leave it to anyone who is signed in to the application. No form of the admin's has a file in
/// it. A longer one is answered `413`: at once when the length it states is also over the
/// limit on a body, and else once this much of it has been read. What was written of it goes
/// when the request does.
pub(crate) const FORM_WITH_FILES: LimitUploads = LimitUploads::bytes(SMALL_FORM_BYTES);

/// The most the admin reads of a list's bulk action: room for every row of the fullest page,
/// each named by the longest id there is, written as a form writes it at its longest (three
/// characters to the byte, and its field's name before each), and a little for the action.
pub(crate) const BULK_FORM: LimitBody =
    LimitBody::bytes(crate::resource::MAX_PER_PAGE as usize * (crate::resource::MAX_ID * 3 + 16) + 1024);

/// Refuses a change with a long body from anyone who isn't signed in, before any of it is read.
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
pub(crate) struct LongBodies<U>(PhantomData<fn() -> U>);

impl<U: AdminUser> Middleware for LongBodies<U> {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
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
        if !reads && !short {
            let user: Option<U> = request.user().await?;
            if user.is_none() {
                laravel::abort!(413);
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
/// It stands where every such answer passes on its way out, so no handler has to remember it.
/// It costs nothing for a change that is let through: the count of lines, which keeps one
/// person to ten a minute, is asked only once a change was refused. What is refused after the
/// tenth leaves one line more, which says that more were refused than are written.
pub(crate) struct Refusals;

impl Middleware for Refusals {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        let reads = matches!(
            *request.method(),
            laravel::http::Method::GET | laravel::http::Method::HEAD | laravel::http::Method::OPTIONS
        );
        let Some(user) = Access::of(&request)
            .filter(|_| !reads)
            .map(|access| access.user_id().to_owned())
        else {
            return Ok(next.run(request).await);
        };
        let method = request.method().to_string();
        // What was typed into the address, cut to a length and written as quoted text.
        let path: String = request.path().chars().take(MAX_SAID_PATH).collect();
        let response = next.run(request).await;
        if response.status().as_u16() == 403 {
            let said =
                rate_limit::attempt(&format!("admin-refused:{user}:said"), Limit::per_minute(REFUSALS_SAID)).await;
            match said {
                Ok(Ok(_)) => {
                    tracing::warn!(user = %user, method = %method, path = ?path, "Admin: a change was refused");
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

        Ok(response)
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
struct AdminInertia<U>(PhantomData<fn() -> U>);

impl<U: AdminUser> inertia::Middleware for AdminInertia<U> {
    fn root_view(&self, page: &RootPage<'_>) -> laravel::Result<Html> {
        page.view("admin::app")
            .with_html("look", Html::raw(look(&settings())))
            .render()
    }

    /// The bundle's address carries a hash of its content, so a new bundle is a new version.
    /// Only the path and hash are used: the host is whatever the request claimed.
    fn version(&self) -> Option<String> {
        Some(local(&laravel::url::vendor_asset("admin", "app.js")).to_owned())
    }

    /// Every page is encrypted in the browser's history, so that signing out, which throws the
    /// key away, leaves nothing to read by pressing Back. [`History`] turns it off where the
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
                if access.can(&item.capability).await? {
                    menu.push(item);
                }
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
                menu,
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

/// Turns the encryption of pages in the browser's history off for a request whose page the
/// browser won't call secure. Only a secure page is given the means to encrypt, and the admin's
/// page stops working when it is asked to encrypt without them.
pub(crate) struct History;

impl Middleware for History {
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

        Ok(next.run(request).await)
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
/// goes to the admin's sign-in page, and a signed-in user without it gets a `403`.
///
/// Either refusal throws the browser's history key away. The browser may hold pages from before
/// the session ended or the capability was taken, and this is where it learns of it.
pub(crate) struct RequireAdmin;

impl Middleware for RequireAdmin {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        let Some(access) = Access::of(&request) else {
            return guest(&request);
        };
        if !access.can(ACCESS_ADMIN).await? {
            inertia::clear_history()?;
            // A visit made inside an open page would draw the refusal into that page's document,
            // which holds what the person saw while they were let in. The refusal is loaded as a
            // new document instead, and every step back from it asks the server again.
            if request.header("x-inertia").is_some() && *request.method() == laravel::http::Method::GET {
                return leave(request.path());
            }
            laravel::abort!(403);
        }

        Ok(next.run(request).await)
    }
}

fn guest(request: &Request) -> laravel::Result<Response> {
    if request.expects_json() {
        laravel::abort!(401);
    }
    inertia::clear_history()?;
    let settings = settings();
    if *request.method() == laravel::http::Method::GET
        && inside_admin(request.path(), &settings)
        && let Ok(session) = request.session()
    {
        session.put(INTENDED, request.path());
    }

    leave(&settings.sign_in())
}

/// Sends the browser to `address` as a page loaded afresh. A visit made inside the open page
/// would keep that page's document, and what it showed, in the browser's memory: a person who
/// is signed out, or whose session has ended, leaves nothing of the admin behind them.
pub(crate) fn leave(address: &str) -> laravel::Result<Response> {
    Ok(inertia::location(address)?.into_response())
}

/// Whether what follows this site's origin in an address is a path on this site and nothing
/// else, once the origin is taken off. `//host` and `/\host` are other sites to a browser.
fn plain_path(path: &str) -> bool {
    // A browser drops tabs and line ends from an address before it reads it, so `/<tab>/host`
    // is `//host` to it. Nothing that isn't written as it will be read is taken for a path.
    let as_read = !path.chars().any(|c| c.is_control() || c.is_whitespace());

    path.is_empty() || (as_read && path.starts_with('/') && !path[1..].starts_with(['/', '\\']))
}

/// The part of an address after its scheme and host: `/vendor/admin/app.js?id=…`.
pub(crate) fn local(address: &str) -> &str {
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

/// The client a sign-in comes from, as its tries are counted: its address, as Laravel's own
/// sign-in counts it. An IPv4 address that arrives written as IPv6 is that IPv4 address.
///
/// Nothing wider is taken for one client. A range of addresses, however it is drawn, holds people
/// who have nothing to do with each other, and a count they share lets one of them use up the
/// others' tries. The other side of that is stated in the README: a client that can pick a new
/// address for each try, as most can on IPv6, is not held by this count.
fn client(address: IpAddr) -> String {
    address.to_canonical().to_string()
}

/// Whether the address is one a visitor from the internet has. A loopback, private or carrier
/// address is this machine, its own network, or a proxy the application hasn't named, which then
/// stands for every visitor at once.
fn public(address: IpAddr) -> bool {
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

/// Takes one of the tries a client has at the password of the account that signs in by `login`,
/// before the password is looked at. There is one count, for the sign-in page and for every place
/// a signed-in person is asked for their password again: a session gives nobody more guesses at
/// its account's password than the sign-in page gives everyone. Taken first, a try is counted
/// whether or not others arrive beside it, so a thousand sent together are five looked at.
///
/// `login` is the account's address as it is stored: one account, one count.
///
/// `Ok` carries the count's name, for [`rate_limit::clear`] once the password was right. `Err`
/// says how long until there is a try again.
pub(crate) async fn password_try(login: &str, address: IpAddr) -> laravel::Result<Result<String, ExactDuration>> {
    let client = client(address);
    let key = format!("admin-login:{login}|{client}");
    let tries = within(
        &key,
        Limit::per_minute(ACCOUNT_TRIES),
        &client,
        "Admin: too many tries at one account's password from this client",
    )
    .await?;

    Ok(tries.map(|()| key))
}

/// Counts a try against `limit`. Over it, the refusal is logged once a minute for the client,
/// so a client that keeps trying can't fill the log.
async fn within(key: &str, limit: Limit, client: &str, said: &str) -> laravel::Result<Result<(), ExactDuration>> {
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

/// Whether the account may enter the admin. When that can't be read the answer is no, and the
/// reason goes to the log: an error here would tell whoever typed the password that it was right.
async fn may_enter<U: AdminUser>(user: &U) -> bool {
    let asked = async { Access::for_user(user).await?.can(ACCESS_ADMIN).await };

    asked.await.unwrap_or_else(|error| {
        tracing::error!(user = %user.auth_id().to_string(), %error, "Admin sign-in: the account's capabilities can't be read");
        false
    })
}

/// The id of the account with this address, for the log, or `unknown`.
async fn account_id<U: AdminUser>(login: &str) -> laravel::Result<String> {
    let with_address = U::admin_users().filter(db::col(U::LOGIN_FIELD).eq(login.to_owned()));
    let user: Option<U> = Builder::<U>::first(&with_address).await?;

    Ok(user.map_or_else(|| "unknown".to_owned(), |user| user.auth_id().to_string()))
}

/// Tells the application's listeners of a sign-in event, as the framework's own sign-in does. A
/// listener that fails is logged, and doesn't decide the sign-in.
async fn emit<E: Send + Sync + 'static>(event: E) {
    if let Err(error) = laravel::event::dispatch(event).await {
        tracing::error!(%error, "A listener for an admin sign-in event failed");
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
async fn stored_spelling<U: AdminUser>(typed: &str) -> laravel::Result<String> {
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

    Ok(inertia::render("Login", ()).into_response())
}

/// `POST {admin}/login`: signs the user in through the application's session guard. A client
/// gets five tries a minute on one address, as with Laravel's own sign-in.
///
/// Only an account that may enter the admin is signed in here. The password is checked without
/// opening a session, and an account that may not enter is refused before one is opened, so its
/// refusal is a wrong password's in every way: the same message, the same count, and no cookie.
pub async fn login<U: AdminUser>(
    auth: Auth<U>,
    session: Session,
    form: ValidRequest<Login>,
) -> laravel::Result<Response> {
    let (form, request) = form.into_parts();
    let address = request.ip();
    let client = client(address);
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
        if rate_limit::attempt(&format!("admin-login-odd:{client}:said"), Limit::per_minute(1))
            .await?
            .is_ok()
        {
            tracing::warn!(client, "Admin sign-in refused: not an address the admin takes");
        }
        return Err(refused::<U>(REFUSED));
    }
    let login = stored_spelling::<U>(&form.email).await?;
    let key = match password_try(&login, address).await? {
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
    let user = match auth.validate(&login, &form.password).await? {
        Some(user) if may_enter(&user).await => user,
        user => {
            match &user {
                Some(user) => {
                    tracing::warn!(client, user = %user.auth_id().to_string(), "Admin sign-in refused: the account may not enter the admin");
                }
                None => {
                    let account = account_id::<U>(&login).await?;
                    tracing::warn!(client, user = account, "Admin sign-in refused");
                }
            }
            emit(LoginFailed { user, login }).await;
            return Err(refused::<U>(REFUSED));
        }
    };
    auth.login(&user).remember(form.remember).await?;
    rate_limit::clear(&key).await?;
    // Signing in here is typing the password: the screens that ask for it again don't, for a while.
    crate::confirm::typed_now(&session, &user);
    tracing::info!(client, user = %user.auth_id().to_string(), "Admin sign-in");

    let settings = settings();
    let intended = session
        .pull::<String>(INTENDED)
        .filter(|path| inside_admin(path, &settings));

    Ok(made(intended.unwrap_or_else(|| settings.root())))
}

/// `POST {admin}/logout`: signs the user out, of the site as well, since they share a session.
pub async fn logout<U: AdminUser>(auth: Auth<U>, inertia: Inertia) -> laravel::Result<Response> {
    if let Some(user) = auth.user().await? {
        tracing::info!(user = %user.auth_id().to_string(), "Admin sign-out");
    }
    auth.logout().await?;
    // Pages are encrypted in the browser's history; this throws their key away.
    inertia.clear_history();

    leave(&settings().sign_in())
}

/// `GET {admin}`: the dashboard.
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
    fn a_client_is_its_address() {
        let client = |address: &str| client(address.parse().unwrap());

        assert_eq!(client("203.0.113.7"), "203.0.113.7");
        assert_ne!(client("203.0.113.7"), client("203.0.113.8"));
        // An IPv4 address written as IPv6 is that IPv4 address.
        assert_eq!(client("::ffff:203.0.113.7"), "203.0.113.7");
        // Neighbours are not each other: not in one /64, not in one /48, not behind one translator.
        assert_ne!(client("2001:db8:1:2::1"), client("2001:db8:1:2::2"));
        assert_ne!(client("2001:db8:1:2::1"), client("2001:db8:1:3::1"));
        assert_ne!(client("64:ff9b::cb00:7107"), client("64:ff9b::cb00:7108"));
        assert_ne!(client("2001:db8:64::cb00:7107"), client("2001:db8:64::cb00:7108"));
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
