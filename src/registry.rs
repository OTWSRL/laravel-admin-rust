//! What the application and other packages add to the admin while it starts.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};
use std::time::{Duration, Instant};

use laravel::container::Registrar;
use laravel::db;
use laravel::http::header::HeaderValue;
use laravel::routing::Router;
use serde::Serialize;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::belongings::{AnyBelongings, Belongings};
use crate::capability::{self, ACCESS_ADMIN, Capability};
use crate::dashboard::{self, DashboardBox};
use crate::extension::{AnyExtension, Extends, Extension};
use crate::mail::{AnyCheck, MailCheck};
use crate::packages::Packages;
use crate::page::{AdminPage, AnyPage};
use crate::resource::{Action, AnyResource, Resource};
use crate::section::{AnySection, Asks, Section};
use crate::settings::{AnyScreen, SettingsScreen};
use crate::sign_in::{self, AnyStep, SignInStep, Steps};
use crate::texts::{AnyTexts, Texts, TextsHolding};
use crate::whose::Whose;

/// The admin's own pages, which neither a resource nor a page of a package's can be named after.
pub(crate) const RESERVED: [&str; 4] = ["login", "logout", "confirm", "profile"];

/// The path of the menu's item "Settings". The settings screens have their addresses under it, wherever they stand in the
/// menu.
const SETTINGS: &str = "settings";

/// A top item that the admin adds to the menu itself, where something stands under it. It is no page.
struct Heading {
    /// Its path, and the name of its icon.
    path: &'static str,
    label: &'static str,
    order: i32,
}

/// Each at the place WordPress has it.
const HEADINGS: [Heading; 2] = [
    Heading {
        path: "appearance",
        label: "Appearance",
        order: 60,
    },
    Heading {
        path: SETTINGS,
        label: "Settings",
        order: 80,
    },
];

/// Whether `path` is that of an item the admin adds to the menu itself.
fn is_heading(path: &str) -> bool {
    HEADINGS.iter().any(|heading| heading.path == path)
}

/// One item of the admin's menu.
#[derive(Debug, Clone, Serialize)]
pub struct MenuItem {
    /// The text shown.
    pub label: String,
    /// The path inside the admin, such as `users`. The empty path is the dashboard.
    pub path: String,
    /// The path of the item this one stands under, when it is no top item of the menu.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub under: Option<String>,
    /// The icon's name in the admin's icon set, such as `users`. Only a top item shows one.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub icon: String,
    /// Where the item sits: lower numbers come first, and equal numbers keep the order they
    /// were added in.
    pub order: i32,
    /// The capability a person needs to see the item. It hides the item only: the page behind
    /// it does its own check.
    #[serde(skip)]
    pub capability: String,
    /// Whether only people who manage users see it, for a page that is theirs alone.
    #[serde(skip)]
    pub managers_only: bool,
}

impl MenuItem {
    /// Sets the icon by its name in the admin's icon set, such as `users` or `settings`. An
    /// unknown name shows the general icon.
    pub fn icon(&mut self, icon: impl Into<String>) -> &mut Self {
        self.icon = icon.into();
        self
    }

    /// Sets where the item sits in the menu, or among the items it stands with under another.
    pub fn order(&mut self, order: i32) -> &mut Self {
        self.order = order;
        self
    }

    /// Puts the item under the top item with the path `parent`, such as `posts`, as WordPress
    /// puts Categories under Posts. The menu shows it while a page of that item or of anything
    /// under it is open, and beside the menu while the pointer or the keyboard is on the item.
    ///
    /// The top item's own page then stands first among them, as WordPress lists "All Users"
    /// above what a plugin puts under Users: as "All Users" for the list of a
    /// [`resource`](Admin::resource), and by the item's own label for any other page. Nothing
    /// is to be added for that. An item under it with the same path takes that entry's place,
    /// with its own words and order: add one to say "Library", say.
    ///
    /// The application doesn't start when no top item has that path. Two paths are always there:
    /// `settings`, for a settings screen that belongs to no other item, and `appearance`, for what
    /// decides how the site looks. The admin then adds "Settings" or "Appearance" to the menu, where
    /// WordPress has it, for whoever may open something under it. An application that has a top item
    /// of its own with that path keeps its own.
    ///
    /// ```
    /// use otwdesign_admin::Admin;
    ///
    /// fn menu(admin: &mut Admin) {
    ///     // A page of a route's own, under "Appearance".
    ///     admin.menu("Menus", "menus").under("appearance").capability("edit_menus");
    /// }
    /// ```
    pub fn under(&mut self, parent: impl Into<String>) -> &mut Self {
        self.under = Some(parent.into().trim_matches('/').to_owned());
        self
    }

    /// Shows the item only to people who hold `capability`. Without this, everyone who may
    /// enter the admin sees it.
    pub fn capability(&mut self, capability: impl Into<String>) -> &mut Self {
        self.capability = capability.into();
        self
    }

    /// Shows the item only to people who hold every capability over users and roles, whatever else they
    /// hold: for a page that refuses whoever doesn't manage users. All who manage them hold those.
    pub fn managers_only(&mut self, managers_only: bool) -> &mut Self {
        self.managers_only = managers_only;
        self
    }
}

/// The admin's registry. Reach it with [`RegistersAdmin::admin`] inside a provider's `register`
/// or the application's `with_services`.
#[derive(Debug, Default)]
pub struct Admin {
    menu: Vec<MenuItem>,
    resources: Vec<Arc<dyn AnyResource>>,
    capabilities: Vec<Capability>,
    packages: Packages,
    routes: Pages,
    rooms: Rooms,
    library: Option<String>,
    pictures: Pictures,
    largest: Largest,
    uploading: Uploading,
    steps: Steps,
    sections: Added<dyn AnySection>,
    boxes: Added<dashboard::Kept>,
    screens: Added<dyn AnyScreen>,
    cards: Added<dyn AnyPage>,
    extensions: Added<Extends>,
    belongings: Added<dyn AnyBelongings>,
    texts: Added<dyn AnyTexts>,
    previewed: Added<dyn AnyResource>,
    mail_checks: MailChecks,
    /// The names of the lines that mails stand in.
    mail_lines: BTreeSet<&'static str>,
    /// The admin's own `log` driver, as long as it is the one that is used.
    log: Weak<()>,
    /// Why the users are where the admin can't be served, if they are.
    elsewhere: Option<String>,
}

/// What packages say of the mail drivers they registered, by the driver's name.
#[derive(Default)]
struct MailChecks(BTreeMap<String, Vec<Arc<dyn AnyCheck>>>);

impl fmt::Debug for MailChecks {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_set().entries(self.0.keys()).finish()
    }
}

/// What packages added of one kind, in the order they did. It is shared with the admin's routes
/// and middleware, which are put together before the packages have run and used after.
pub(crate) struct Added<T: ?Sized>(Arc<Mutex<Vec<Arc<T>>>>);

impl<T: ?Sized> Added<T> {
    pub(crate) fn add(&self, one: Arc<T>) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).push(one);
    }

    pub(crate) fn first(&self) -> Option<Arc<T>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).first().cloned()
    }

    pub(crate) fn all(&self) -> Vec<Arc<T>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).is_empty()
    }

    /// What `of` makes of each, where it makes something.
    fn each<O>(&self, of: impl Fn(&T) -> Option<O>) -> Vec<O> {
        let all = self.0.lock().unwrap_or_else(PoisonError::into_inner);

        all.iter().filter_map(|one| of(one)).collect()
    }
}

impl<T: ?Sized> Clone for Added<T> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl<T: ?Sized> Default for Added<T> {
    fn default() -> Self {
        Self(Arc::default())
    }
}

impl<T: ?Sized> fmt::Debug for Added<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let how_many = self.0.lock().unwrap_or_else(PoisonError::into_inner).len();

        formatter.debug_tuple("Added").field(&how_many).finish()
    }
}

/// The largest file any registered resource takes, in bytes: the limit the upload route names,
/// which is what the framework answers a declared length by before anything of the admin's
/// runs. What is read of an upload is held to its own resource's size by
/// [`MayUpload`](crate::form::MayUpload). It is shared with the route, which is registered
/// before the packages that add resources and built after them.
#[derive(Debug, Clone, Default)]
pub(crate) struct Largest(Arc<AtomicU64>);

impl Largest {
    /// How much of a form with files in it is read where no file is taken: what such a form's
    /// text needs, and too little for anyone to fill a copy's temporary folder with.
    pub(crate) const FORM: usize = 64 * 1024;

    /// Room for the form around a file: its boundary lines, its part's headers and a token.
    const AROUND: u64 = Self::FORM as u64;

    /// How many bytes of an upload's request are read: the largest file and the form around it.
    pub(crate) fn room(&self) -> usize {
        Self::room_for(self.0.load(Ordering::Relaxed))
    }

    /// How many bytes of an upload's request are read for a resource whose largest file is
    /// `largest` bytes: the file and the form around it.
    pub(crate) fn room_for(largest: u64) -> usize {
        usize::try_from(largest.saturating_add(Self::AROUND)).unwrap_or(usize::MAX)
    }
}

/// How many uploads one person may have on their way at once.
pub(crate) const UPLOADS_EACH: usize = 2;

/// How often, at most, the log says that every place for an upload is taken.
const SAID_EVERY: Duration = Duration::from_secs(60);

/// The uploads that are on their way in this application, counted: for everyone together and
/// for each person. An upload on its way holds its file in the copy's temporary folder for as
/// long as its sender takes, so only so many are let in at once, and of those only
/// [`UPLOADS_EACH`] are one person's: one person can't take every place.
///
/// The count is the application's and not the process's, as [`Rooms`] is, and it is this
/// copy's alone by design: the temporary folder it protects is this copy's own.
#[derive(Debug, Default)]
pub(crate) struct Uploading(Arc<Mutex<OnTheirWay>>);

#[derive(Debug, Default)]
struct OnTheirWay {
    all: usize,
    each: BTreeMap<Whose, usize>,
    /// When the log last said that every place is taken.
    said: Option<Instant>,
}

impl Uploading {
    /// Takes a place for an upload by `person`, when they have fewer than [`UPLOADS_EACH`] on
    /// their way and everyone together fewer than `places`. The person's own count is looked
    /// at first: someone at their limit is turned away whether or not there is room.
    ///
    /// The place is given back when the last copy of what is returned is dropped.
    pub(crate) fn take(&self, person: &str, places: usize) -> Option<UploadPlace> {
        let mut say = None;
        let whose = Whose::is(person);
        let taken = {
            let mut on_their_way = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            let theirs = on_their_way.each.get(&whose).copied().unwrap_or(0);
            if theirs >= UPLOADS_EACH {
                None
            } else if on_their_way.all >= places {
                let now = Instant::now();
                if on_their_way
                    .said
                    .is_none_or(|said| now.duration_since(said) >= SAID_EVERY)
                {
                    on_their_way.said = Some(now);
                    say = Some(Holders::of(&on_their_way.each));
                }
                None
            } else {
                on_their_way.all += 1;
                on_their_way.each.insert(whose.clone(), theirs + 1);
                Some(UploadPlace(Arc::new(Taken {
                    among: Arc::clone(&self.0),
                    whose,
                    may_hold: OnceLock::new(),
                })))
            }
        };
        if let Some(holders) = say {
            holders.said(places);
        }

        taken
    }
}

/// How many holders of places a log line names. A copy told to have thousands of places would
/// otherwise write a line of thousands of ids.
const NAMED: usize = 16;

/// Who holds the places, for the log: user ids with how many each holds, [`NAMED`] at most,
/// and how many more people hold one.
struct Holders {
    named: BTreeMap<String, usize>,
    others: usize,
}

impl Holders {
    fn of(each: &BTreeMap<Whose, usize>) -> Self {
        Self {
            named: each
                .iter()
                .take(NAMED)
                .map(|(whose, held)| (whose.to_string(), *held))
                .collect(),
            others: each.len().saturating_sub(NAMED),
        }
    }

    /// Says in the log that every one of a copy's `places` is taken, and who holds them: the
    /// ids of the signed-in users they were taken for, as the application's own sign-in knows
    /// them, so that whoever runs the site can see whose uploads keep the others waiting.
    ///
    /// Who was turned away, and what they sent, is theirs to choose, and a line that named it
    /// would be theirs to write. The framework's log puts in front of each line the request it
    /// is written in, with its id, method, path and route, and the spans it is written in. So
    /// this line is written apart from the request that was turned away, on a thread that is
    /// in no request and no span and is over when the line is. That is one short-lived thread
    /// for a line, and the line is written once a minute at most ([`SAID_EVERY`]).
    fn said(&self, places: usize) {
        let write = || {
            tracing::warn!(
                places,
                holders = ?self.named,
                others = self.others,
                "Admin: every place for an upload on its way is taken in this copy, and uploads are answered 429 \
                 until one ends. `holders` are the ids of the users whose uploads hold the places, each with how \
                 many. ADMIN_UPLOADS_AT_ONCE sets how many places there are."
            );
        };
        // The log this thread writes to is the one the line goes to.
        let log = tracing::dispatcher::get_default(Clone::clone);
        let apart = std::thread::scope(|scope| {
            std::thread::Builder::new()
                .spawn_scoped(scope, || tracing::dispatcher::with_default(&log, write))
                .is_ok()
        });
        // A machine that has no thread to give still says it, where it is.
        if !apart {
            write();
        }
    }
}

/// One taken place. Dropping it gives the place back.
#[derive(Debug)]
struct Taken {
    among: Arc<Mutex<OnTheirWay>>,
    whose: Whose,
    /// Leave for the database connection that the file has while it goes to a store, once it is there whole.
    may_hold: OnceLock<MayHold>,
}

impl Drop for Taken {
    fn drop(&mut self) {
        let mut on_their_way = self.among.lock().unwrap_or_else(PoisonError::into_inner);
        on_their_way.all = on_their_way.all.saturating_sub(1);
        match on_their_way.each.get_mut(&self.whose) {
            Some(theirs) if *theirs > 1 => *theirs -= 1,
            _ => {
                on_their_way.each.remove(&self.whose);
            }
        }
    }
}

/// The place an upload holds among the uploads that are on their way: see "Uploads" in the
/// README. The admin takes one before anything of an upload is kept and gives it back when the
/// request is over, however it ends. A form sent to a page made with
/// [`takes_files`](crate::takes_files) holds one of the same places.
///
/// By the time a resource's [`upload`](crate::Resource::upload) is called the place is leave for one database connection
/// too, for as long as the file takes to its store.
///
/// A resource whose [`upload`](crate::Resource::upload) carries the file into work that
/// outlives the request, such as a task of its own that a sender who hangs up can't stop,
/// carries the place with it, so that the file it still holds is still counted:
///
/// ```ignore
/// let place = UploadPlace::of(request);
/// laravel::task::spawn(async move {
///     let _place = place;
///     // … the work that holds the file …
/// });
/// ```
#[derive(Debug, Clone)]
pub struct UploadPlace(Arc<Taken>);

impl UploadPlace {
    /// The place the upload `request` holds. `None` on any request but an upload, or a form
    /// sent to a page made with [`takes_files`](crate::takes_files).
    #[must_use]
    pub fn of(request: &laravel::prelude::Request) -> Option<Self> {
        request.extension::<Self>().cloned()
    }

    /// Has this leave for a connection too, until the place is given back.
    pub(crate) fn may_hold(&self, leave: MayHold) {
        let _ = self.0.may_hold.set(leave);
    }
}

/// The other sites, or folders of them, that every page of the admin may load pictures from,
/// each as the policy names it, and the content security policy that says so. The policy is put
/// together once, when the first page is answered: by then every package has started and named
/// its site. The sites are read and added to, and the policy is put together, under the one
/// lock on the sites: a site named in the moment the policy is put together is in it, or is
/// refused. What a page names for its own answer ([`Named`]) is kept nowhere.
#[derive(Debug, Default)]
struct Pictures {
    origins: Mutex<BTreeSet<String>>,
    policy: OnceLock<HeaderValue>,
}

/// The longest a source in the policy may be, in bytes, and the longest a host's label.
const LONGEST_SOURCE: usize = 1024;
const LONGEST_LABEL: usize = 63;

/// How long the picture sources of one answer may be together, in bytes: the application's own
/// and the ones a page names, each with the space that stands in front of it.
///
/// The policy is a header, and a proxy in front of the application reads an answer's headers
/// into one buffer. The smallest such buffer a proxy has by default is nginx's: one memory
/// page, 4,096 bytes on most machines, for the status line and every header together. What an
/// answer of the admin's takes of that was measured on the example site, with the framework's
/// two cookies, and depends on where the application keeps its sessions:
///
/// | sessions kept | no source named | every byte of this room used | left of 4,096 |
/// |---|---|---|---|
/// | in the database | 1,370 bytes | 2,394 | 1,702 |
/// | in the cookie itself (`SESSION_DRIVER=cookie`) | 1,914 | 2,938 | 1,158 |
///
/// What is left is for what an application adds: a cookie that remembers a sign-in, headers of
/// its own middleware. A session kept in the cookie grows with what the application and the
/// framework put into the session, so there the sum is the least it can be. This is room for
/// twelve sources of 84 bytes each, a bucket's address with a folder.
pub(crate) const ROOM_FOR_SOURCES: usize = 1024;

/// The picture sources one answer names beside the application's own, each made by
/// [`picture_source`], in the order they are written. A page's handler puts it on its answer,
/// and [`Headers`](crate::http::Headers), which writes the policy, takes it off again. The
/// type is the admin's own, so nothing outside the admin can put one there.
#[derive(Debug, Clone)]
pub(crate) struct Named(Vec<String>);

/// Why addresses can't all be named in one answer's policy: what
/// [`Admin::pictures_fit`] answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unfit {
    /// One of the addresses can't be named in a policy at all: the one at this place among
    /// those asked about, counted from zero, and why, in the words
    /// [`Admin::pictures_from`] refuses it with.
    Unnamed {
        /// Which of the addresses, counted from zero.
        at: usize,
        /// Why it can't be named.
        why: &'static str,
    },
    /// Each can be named, and together with the application's own they are longer than what
    /// one answer names.
    TooLong,
}

impl fmt::Display for Unfit {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unnamed { at, why } => write!(
                formatter,
                "address {} can't be named in the content security policy: {why}",
                at + 1
            ),
            Self::TooLong => write!(
                formatter,
                "together with the application's own, the addresses are longer than the {ROOM_FOR_SOURCES} bytes of \
                 picture sources one answer names"
            ),
        }
    }
}

impl std::error::Error for Unfit {}

/// What the admin's content security policy names for the pictures served at `address`: the
/// site, `https://cdn.example.com`, or the site and a folder on it,
/// `https://storage.example.com/my-bucket/`. `Err` says why an address can't be named.
///
/// The address is read once, by the `url` crate, as a browser reads an address, and the source
/// is put together from the parts it read and from nothing that was typed: `http` or `https`,
/// the host in its ASCII form, the port when it isn't the scheme's own, and the path when
/// there is one, ending in `/`, which is how a policy says "everything under this folder".
///
/// A source is written into a header, between other sources. So nothing is taken that could
/// end one: a host is letters, digits, `-` and `.`, and a path is letters, digits, `.`, `_`,
/// `~` and `-` between single slashes. And nothing is taken that the reader would have
/// changed without saying so, since the site named would then not be the one typed: a space
/// or a line end, which it drops; a `\`, which it reads as `/`; a `%`, which may spell any of
/// these; a `.` or `..` step, which it follows.
pub(crate) fn picture_source(address: &str) -> Result<String, &'static str> {
    if address.len() > LONGEST_SOURCE {
        return Err("it is too long");
    }
    if address
        .chars()
        .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '\\' | '%'))
    {
        return Err("it has a space, a line end, a `\\` or a `%` in it");
    }
    if address.split('/').any(|step| step == "." || step == "..") {
        return Err("its path has a `.` or `..` step");
    }
    // The two slashes are asked for as typed: the reader takes `https:host` and `https:///host`
    // for addresses too.
    let begins = |scheme: &str| {
        address
            .get(..scheme.len())
            .is_some_and(|typed| typed.eq_ignore_ascii_case(scheme))
            && !address[scheme.len()..].starts_with('/')
    };
    if !begins("https://") && !begins("http://") {
        return Err("it doesn't begin with `http://` or `https://`");
    }
    let Ok(read) = url::Url::parse(address) else {
        return Err("it can't be read as an address");
    };
    if !read.username().is_empty() || read.password().is_some() {
        return Err("it names a user");
    }
    if read.query().is_some() || read.fragment().is_some() {
        return Err("it has a `?` or a `#` in it");
    }
    let host = match read.host() {
        Some(url::Host::Domain(name)) => name.to_owned(),
        Some(url::Host::Ipv4(address)) => address.to_string(),
        Some(url::Host::Ipv6(_)) => {
            return Err("its host is an IPv6 address, which a content security policy can't name");
        }
        None => return Err("it names no host"),
    };
    let label = |label: &str| {
        !label.is_empty()
            && label.len() <= LONGEST_LABEL
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    };
    if !host.split('.').all(label) {
        return Err(
            "its host has something other than letters, digits, `-` and single dots in it, which a content \
             security policy can't name",
        );
    }
    let path = read.path().trim_end_matches('/');
    let step = |step: &str| {
        !step.is_empty()
            && step
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'~' | b'-'))
    };
    if !path.is_empty() && !path[1..].split('/').all(step) {
        return Err("its path has something other than letters, digits, `.`, `_`, `~` and `-` between single slashes");
    }
    let mut source = format!("{}://{host}", read.scheme());
    if let Some(port) = read.port() {
        source.push_str(&format!(":{port}"));
    }
    if !path.is_empty() {
        source.push_str(path);
        source.push('/');
    }

    Ok(source)
}

/// What a browser may load and do on an admin page: the admin's own files and nothing else,
/// but for pictures, which may also come from the sources in `pictures`. Each of those was
/// made by [`picture_source`], and nothing else puts one there. Styles set on elements are
/// allowed, because the interface's components position themselves with them.
fn policy<'a>(pictures: impl IntoIterator<Item = &'a String>) -> String {
    let mut from = String::new();
    for source in pictures {
        from.push(' ');
        from.push_str(source);
    }

    format!(
        "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:{from}; \
         font-src 'self' data:; connect-src 'self'; object-src 'none'; base-uri 'self'; form-action 'self'; \
         frame-ancestors 'none'"
    )
}

/// The policy as a header. Every source was made by [`picture_source`]. Should one not fit a
/// header all the same, the policy that is sent allows nothing at all.
fn written<'a>(pictures: impl IntoIterator<Item = &'a String>) -> HeaderValue {
    HeaderValue::from_str(&policy(pictures)).unwrap_or_else(|_| HeaderValue::from_static("default-src 'none'"))
}

/// Which of `sources` one answer names, and how many it leaves out: each in turn is named when
/// it still fits into `room`, and left out when it doesn't. So what is named depends on what
/// the sources are and never on the order they were given in, as long as they come sorted,
/// which a `BTreeSet` does.
fn fitting<'a>(sources: impl IntoIterator<Item = &'a String>, room: &mut usize) -> (Vec<String>, usize) {
    let (mut named, mut left_out) = (Vec::new(), 0);
    for source in sources {
        // The space in front of it is counted with it.
        match room.checked_sub(source.len() + 1) {
            Some(rest) => {
                *room = rest;
                named.push(source.clone());
            }
            None => left_out += 1,
        }
    }

    (named, left_out)
}

/// How many changes may be on their way at once, in this application: see
/// [`to_the_end`](crate::access::to_the_end). It is the application's and not the process's, so
/// that two applications in one process, as tests are, don't take each other's places.
#[derive(Debug, Clone)]
pub(crate) struct Rooms {
    /// Changes to users and roles. They go one after another behind one lock, so more than a
    /// few waiting is a queue and nothing else.
    pub(crate) managers: Arc<Semaphore>,
    /// Passwords that are hashed for those, one at a time: beside each other they would be as many as there are places, and
    /// they were one after another while the changes had them behind their lock.
    pub(crate) hashing: Arc<Semaphore>,
    /// People's saves of their own profile. Each holds only its own row, and is done in
    /// milliseconds unless something else holds that row.
    pub(crate) own: Arc<Semaphore>,
    /// Saves of settings, which wait for the managers' lock too.
    pub(crate) settings: Arc<Semaphore>,
    /// New passwords by a link.
    pub(crate) by_link: Arc<Semaphore>,
    /// Whose turn it is among one person's saves of their own profile, or of settings.
    pub(crate) turns: crate::access::Turns,
    /// Whose turn it is among one manager's changes to users and roles.
    pub(crate) managing: crate::access::Turns,
    /// The same among new passwords by a link for one person.
    pub(crate) links: crate::access::Turns,
    /// The same among the sign-in events of one person that who listens is told of
    /// ([`emit_later`](crate::http::emit_later)).
    pub(crate) telling: crate::access::Turns,
    /// Links to set a new password: the ones asked for, and the mails on their way.
    pub(crate) lanes: crate::lost_password::Lanes,
    /// Whose turn it is among one person's changes that packages make for them
    /// ([`Access::made_within`](crate::Access::made_within)).
    pub(crate) saves: crate::access::Turns,
    /// Looks through whole tables, such as a search of a list ([`look_in_turn`](crate::look_in_turn)).
    pub(crate) looks: Arc<Semaphore>,
    /// Whose turn it is among one person's looks.
    pub(crate) looking: crate::access::Turns,
    /// How many of all these hold a connection at once.
    connections: Arc<OnceLock<Connections>>,
}

/// How many of the application's connections what takes long may hold at once: `all`, and of those not quite as many of
/// one kind, so that none keeps every other out for as long as it lasts.
#[derive(Debug)]
struct Connections {
    all: Arc<Semaphore>,
    /// Looks: a look has half a minute, and whoever sends one after another would keep everybody from being changed or
    /// removed meanwhile.
    looks: Arc<Semaphore>,
    /// Changes, with what the application does after them. That may never end, and nobody could look at a list or ask for
    /// a new password until the application is started again.
    changes: Arc<Semaphore>,
    /// Of the changes, those that aren't to users and roles. Anybody makes one, of their own profile, and could keep
    /// those out who would take that away from them.
    others: Arc<Semaphore>,
    /// Whether the looks are among all. In a pool of three the one is for changes, and one look goes on beside it.
    looks_are_among_all: bool,
    /// The same of a look for whose address one is, which is over in a moment: it goes on beside a change in a smaller
    /// pool as well.
    addresses_are_among_all: bool,
    /// Changes that packages make for a request, until each is kept or undone. A count of their own: what follows one
    /// isn't in it, so one that hangs keeps nobody from saving.
    of_packages: Arc<Semaphore>,
    /// How many of those are one person's: about half, where there is more than one.
    of_one_person: usize,
    /// Files on their way to a store, inside the transaction that records them. That lasts as long as the store takes, so
    /// they are about half of what packages have at once. Where that is one, the file has it beside that one: whoever
    /// records it in a change for its sender would wait for themselves.
    files: Arc<Semaphore>,
    files_are_of_packages: bool,
    /// All of these but changes of people, which so have a connection whatever the others wait for. In a small pool there
    /// is none to spare for that, and this and the next have no end.
    but_of_people: Arc<Semaphore>,
    /// Looks and what people save of their own: they leave one of `all` to a change of people.
    looks_and_own: Arc<Semaphore>,
    /// All of these together, the admin's own and the packages'. Each count leaves something of the pool to the pages, and
    /// the two at the same moment would leave them nothing. With one or two connections there is nothing to leave.
    together: Arc<Semaphore>,
}

/// Leave to hold one of them.
pub(crate) type MayHold = Vec<OwnedSemaphorePermit>;

/// Leave to make a change of a package's for a request.
pub(crate) struct MaySave {
    _connection: MayHold,
    _turn: crate::access::Turn,
}

/// Each of `counts` in turn.
async fn one_of_each(counts: &[&Arc<Semaphore>]) -> laravel::Result<MayHold> {
    let mut had = Vec::with_capacity(counts.len());
    for &count in counts {
        had.push(Arc::clone(count).acquire_owned().await?);
    }

    Ok(had)
}

/// The smallest pool in which one look, which has half a minute, keeps neither a page nor a change nor the next look
/// waiting.
const ENOUGH: u32 = 5;

impl Connections {
    /// All but two of `pool`, which every page and the sign-in have, and one in any case, without which nothing could
    /// be changed. So of three it is all but one, of two one, and the only one of a pool of one.
    fn of(pool: u32) -> Self {
        let but = |pages: u32| {
            usize::try_from(pool.saturating_sub(pages))
                .unwrap_or(Semaphore::MAX_PERMITS)
                .clamp(1, Semaphore::MAX_PERMITS)
        };
        let all = but(2);

        let all_but = |others: usize| Arc::new(Semaphore::new(all.saturating_sub(others).max(1)));
        // One to the pages, one to a change of people and one to a look. Of a small pool all but one, so that a few changes
        // that wait for a row leave a turn for the others there too.
        let of_packages = but(if pool > ENOUGH { 3 } else { 1 });
        let together = if pool > 2 { but(1) } else { Semaphore::MAX_PERMITS };
        let in_a_larger = |many: usize| {
            Arc::new(Semaphore::new(if pool > ENOUGH {
                many
            } else {
                Semaphore::MAX_PERMITS
            }))
        };

        Self {
            all: all_but(0),
            looks: all_but(1),
            changes: all_but(1),
            others: all_but(2),
            looks_are_among_all: pool != 3,
            addresses_are_among_all: pool > 3,
            of_packages: Arc::new(Semaphore::new(of_packages)),
            files: Arc::new(Semaphore::new(of_packages.div_ceil(2))),
            files_are_of_packages: of_packages > 1,
            of_one_person: if pool > ENOUGH {
                of_packages.div_ceil(2)
            } else {
                of_packages / 2
            }
            .clamp(1, 3),
            but_of_people: in_a_larger(but(2)),
            looks_and_own: in_a_larger(all.saturating_sub(1)),
            together: Arc::new(Semaphore::new(together)),
        }
    }

    /// The same, with a line in the log where that is few.
    fn of_the_application(pool: u32) -> Self {
        if pool < ENOUGH {
            tracing::warn!(
                pool,
                "Admin: this copy of the application has few database connections (`DB_MAX_CONNECTIONS`). With fewer than \
                 {ENOUGH} a slow search or a change that waits keeps other searches, changes and the list of users \
                 waiting, and with a single one every page"
            );
        }

        Self::of(pool)
    }
}

impl Rooms {
    /// Those of an application with a pool of `connections`.
    #[cfg(test)]
    pub(crate) fn beside(connections: u32) -> Self {
        let rooms = Self::default();
        rooms.connections.get_or_init(|| Connections::of(connections));

        rooms
    }

    fn connections(&self) -> laravel::Result<&Connections> {
        if let Some(connections) = self.connections.get() {
            return Ok(connections);
        }
        let pool = db::default_connection()?.configuration().max_connections;

        Ok(self.connections.get_or_init(|| Connections::of_the_application(pool)))
    }

    /// Waits for one of the connections there are for everything of the admin's own that may hold one for long: what is
    /// counted above, and the looks for whose address one is ([`Lanes`](crate::lost_password::Lanes)). Each kind has a
    /// count of its own, so that none takes all, and together they may be more than the application has. So this many hold
    /// one at once. What packages change for a request has a count of its own until it is made
    /// ([`a_turn_to_save`](Self::a_turn_to_save)), and both together leave the pages one. What follows such a change isn't
    /// counted: most of it holds no connection, and every save would wait for one that hangs.
    ///
    /// This is for a change to users or roles, and for a new password by a link. A change has it until what the
    /// application does after it is through as well: that may ask for a connection of its own, and nobody can tell from
    /// outside whether it has one.
    pub(crate) async fn a_connection(&self) -> laravel::Result<MayHold> {
        let connections = self.connections()?;

        one_of_each(&[&connections.changes, &connections.all, &connections.together]).await
    }

    /// The same for any other change.
    pub(crate) async fn a_connection_of_ones_own(&self) -> laravel::Result<MayHold> {
        let connections = self.connections()?;
        let (others, changes, all) = (&connections.others, &connections.changes, &connections.all);
        let (looks_and_own, but_of_people) = (&connections.looks_and_own, &connections.but_of_people);

        one_of_each(&[
            others,
            changes,
            looks_and_own,
            all,
            but_of_people,
            &connections.together,
        ])
        .await
    }

    /// Waits for `person`'s turn among the changes that packages make for them, and then for one of the connections there
    /// are for all such changes. In this order, so that whoever sends many stands in front of the others with a few.
    pub(crate) async fn a_turn_to_save(&self, person: &str) -> laravel::Result<MaySave> {
        let connections = self.connections()?;
        let turn = self.saves.take_one_of(connections.of_one_person, person).await?;

        Ok(MaySave {
            _connection: one_of_each(&[
                &connections.of_packages,
                &connections.but_of_people,
                &connections.together,
            ])
            .await?,
            _turn: turn,
        })
    }

    /// Waits for the connection that a file has on its way to a store.
    pub(crate) async fn a_connection_for_a_file(&self) -> laravel::Result<MayHold> {
        let connections = self.connections()?;
        if !connections.files_are_of_packages {
            return one_of_each(&[&connections.files]).await;
        }

        one_of_each(&[
            &connections.files,
            &connections.of_packages,
            &connections.but_of_people,
            &connections.together,
        ])
        .await
    }

    /// The same to find out whose an address is that somebody lost the password of.
    pub(crate) async fn a_connection_for_an_address(&self) -> laravel::Result<MayHold> {
        let connections = self.connections()?;

        if !connections.addresses_are_among_all {
            return one_of_each(&[&connections.looks, &connections.together]).await;
        }

        self.a_connection_to_look().await
    }

    /// The same for what listens to a sign-out or to a new password, which one event at a time is told to. It is a site's
    /// own code and may be slow at the database, so it is counted before it begins.
    pub(crate) async fn a_connection_to_listen(&self) -> laravel::Result<MayHold> {
        let connections = self.connections()?;

        one_of_each(&[&connections.but_of_people, &connections.together]).await
    }

    /// The same for a look.
    pub(crate) async fn a_connection_to_look(&self) -> laravel::Result<MayHold> {
        let connections = self.connections()?;
        let (looks, all, together) = (&connections.looks, &connections.all, &connections.together);
        let (looks_and_own, but_of_people) = (&connections.looks_and_own, &connections.but_of_people);
        if !connections.looks_are_among_all {
            return one_of_each(&[looks, together]).await;
        }

        one_of_each(&[looks, looks_and_own, all, but_of_people, together]).await
    }
}

impl Default for Rooms {
    fn default() -> Self {
        Self {
            managers: Arc::new(Semaphore::new(3)),
            hashing: Arc::new(Semaphore::new(1)),
            own: Arc::new(Semaphore::new(2)),
            settings: Arc::new(Semaphore::new(1)),
            by_link: Arc::new(Semaphore::new(2)),
            turns: crate::access::Turns::of_saves(),
            managing: crate::access::Turns::of_saves(),
            links: crate::access::Turns::of_saves(),
            telling: crate::access::Turns::of_saves(),
            lanes: crate::lost_password::Lanes::default(),
            saves: crate::access::Turns::of_saves(),
            looks: Arc::new(Semaphore::new(3)),
            looking: crate::access::Turns::of_looks(),
            connections: Arc::default(),
        }
    }
}

/// Routes of the application's own, to be registered inside the admin.
type Routes = Box<dyn FnOnce(&mut Router) + Send>;

/// The routes added with [`Admin::routes`], kept until the admin registers its own.
#[derive(Clone, Default)]
pub(crate) struct Pages(Arc<Mutex<Vec<Routes>>>);

impl fmt::Debug for Pages {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let waiting = self.0.lock().unwrap_or_else(PoisonError::into_inner).len();

        formatter.debug_tuple("Pages").field(&waiting).finish()
    }
}

impl Pages {
    /// Registers the routes that were added, each once.
    pub(crate) fn register(&self, route: &mut Router) {
        let waiting = std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner));
        for routes in waiting {
            routes(route);
        }
    }
}

impl Admin {
    /// Notes why the admin can't be served with the users where they are, `None` where it can.
    pub(crate) fn users_are_elsewhere(&mut self, why: Option<String>) {
        self.elsewhere = why;
    }

    /// Why the admin can't be served with the users where they are, and what to do.
    pub(crate) fn why_users_are_elsewhere(&self) -> Option<&str> {
        self.elsewhere.as_deref()
    }

    /// The places changes take while they are on their way.
    pub(crate) fn rooms(&self) -> &Rooms {
        &self.rooms
    }

    /// The uploads that are on their way, counted.
    pub(crate) fn uploading(&self) -> &Uploading {
        &self.uploading
    }

    /// How many changes to users, roles, settings and people's own profiles are on their way now. A
    /// change goes on after its client has left, so a test that cuts a request waits for this
    /// to be nothing before it looks at what was changed and logged.
    #[doc(hidden)]
    #[must_use]
    pub fn changes_on_their_way(&self) -> usize {
        let rooms = Rooms::default();
        let free = |rooms: &Rooms| {
            rooms.managers.available_permits() + rooms.own.available_permits() + rooms.settings.available_permits()
        };

        free(&rooms).saturating_sub(free(&self.rooms))
    }

    /// Adds an item to the menu. `path` is inside the admin, such as `users`.
    pub fn menu(&mut self, label: impl Into<String>, path: impl Into<String>) -> &mut MenuItem {
        self.menu.push(MenuItem {
            label: label.into(),
            path: path.into().trim_matches('/').to_owned(),
            under: None,
            icon: "admin".to_owned(),
            order: 50,
            capability: ACCESS_ADMIN.to_owned(),
            managers_only: false,
        });
        let last = self.menu.len() - 1;
        &mut self.menu[last]
    }

    /// Adds a list of records, at `{admin}/{slug}`, with an item in the menu for the people who
    /// may see the list. The item is returned, to set its icon and its place.
    pub fn resource(&mut self, resource: impl Resource) -> &mut MenuItem {
        let resource: Arc<dyn AnyResource> = Arc::new(resource);
        let (label, slug) = (resource.label().to_owned(), resource.slug().to_owned());
        let needed = resource.capability(Action::List).to_owned();
        if let Some(uploads) = resource.uploads() {
            self.largest.0.fetch_max(uploads.max_bytes, Ordering::Relaxed);
        }
        // One whose name isn't plain is refused at the start, and would be read as a route's pattern here.
        if is_slug(resource.slug()) && crate::on_site::previews(&*resource) {
            self.previewed.add(Arc::clone(&resource));
        }
        self.resources.push(resource);

        self.menu(label, slug).capability(needed)
    }

    /// Adds pages of the application's own inside the admin: routes under the admin's path, such
    /// as `{admin}/reports` for `/reports`, behind everything the admin's own pages are behind.
    /// That is the session, the application's middleware for the admin
    /// ([`AdminServiceProvider::middleware`](crate::AdminServiceProvider::middleware)), the
    /// sign-in, the capability to enter, and the admin's headers. What more a page asks, such
    /// as a capability of its own, it asks itself with [`authorize`](crate::authorize). A page
    /// that takes a file is made with [`takes_files`](crate::takes_files): no other address
    /// under the admin's path takes a form with a file in it.
    ///
    /// ```ignore
    /// app.admin().menu("Reports", "reports").capability("see_reports");
    /// app.admin().routes(|route| {
    ///     route.get("/reports", reports);
    /// });
    ///
    /// async fn reports(request: Request) -> laravel::Result<View> {
    ///     otwdesign_admin::authorize(&request, "see_reports").await?;
    ///     // …
    /// }
    /// ```
    pub fn routes(&mut self, routes: impl FnOnce(&mut Router) + Send + 'static) -> &mut Self {
        self.routes
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(Box::new(routes));
        self
    }

    /// Adds a step every sign-in to the admin passes after the password: a code from an app, a
    /// key, a word. The step says who has to pass it and judges what was typed. The admin holds
    /// the sign-in meanwhile, asks for the code on a page of its own, counts the wrong ones, and
    /// keeps everyone who hasn't passed out of every page it serves, however they were signed in.
    /// See [`SignInStep`].
    ///
    /// There is one. With two, the application doesn't start and says which two.
    pub fn sign_in_step(&mut self, step: impl SignInStep) -> &mut Self {
        self.steps.add(Arc::new(step));
        self
    }

    /// The step after the password, when a package added one.
    pub(crate) fn step(&self) -> Option<Arc<dyn AnyStep>> {
        self.steps.first()
    }

    /// The steps added so far and from here on, for the middleware the admin's routes run.
    pub(crate) fn steps(&self) -> Steps {
        self.steps.clone()
    }

    /// Adds a section to everyone's own Profile, and to Edit User for whoever manages users: a
    /// title, texts, fields and buttons that a package gives and the admin draws. See
    /// [`Section`].
    ///
    /// Sections stand in the order they were added. The application doesn't start when two have
    /// one id.
    pub fn section(&mut self, section: impl Section) -> &mut Self {
        self.sections.add(Arc::new(section));
        self
    }

    /// The sections added so far and from here on.
    pub(crate) fn sections(&self) -> Added<dyn AnySection> {
        self.sections.clone()
    }

    /// Adds a box to the Dashboard: a title, texts, links, fields and buttons that a package gives and the admin
    /// draws, for whoever holds its capability. See [`DashboardBox`].
    ///
    /// Boxes stand in the order they were added. The application doesn't start when two have one id.
    pub fn dashboard(&mut self, shows: impl DashboardBox) -> &mut Self {
        self.boxes.add(Arc::new(dashboard::Kept::new(shows)));
        self
    }

    /// The boxes added so far and from here on.
    pub(crate) fn boxes(&self) -> Added<dashboard::Kept> {
        self.boxes.clone()
    }

    /// Adds a settings screen, at `{admin}/settings/{slug}`, with an item in the menu for the
    /// people who may open it. The item is returned, to set its icon and its place: under
    /// another item, say, with [`MenuItem::under`]. See [`SettingsScreen`].
    ///
    /// The application doesn't start when two screens have one slug.
    pub fn settings(&mut self, screen: impl SettingsScreen) -> &mut MenuItem {
        let screen: Arc<dyn AnyScreen> = Arc::new(screen);
        let (label, path) = (screen.label().to_owned(), format!("settings/{}", screen.slug()));
        let (needed, managers_only) = (screen.capability().to_owned(), screen.managers_only());
        self.screens.add(screen);

        self.menu(label, path)
            .icon("settings")
            .capability(needed)
            .managers_only(managers_only)
    }

    /// Adds a page of a package's own, at `{admin}/{slug}`, with an item in the menu for the people
    /// who may see it. The page says what it shows as a [`Card`](crate::Card), and the admin draws
    /// it in its frame and hands back which button was pressed. The item is returned, to set its
    /// icon and its place. See [`AdminPage`], and [`framed`](crate::framed) for what a card can't
    /// draw.
    ///
    /// The application doesn't start when two pages have one address, or when a page has that of a
    /// resource or of the admin's own.
    pub fn page(&mut self, page: impl AdminPage) -> &mut MenuItem {
        let page: Arc<dyn AnyPage> = Arc::new(page);
        let (label, slug) = (page.label().to_owned(), page.slug().to_owned());
        let (needed, managers_only) = (page.capability().to_owned(), page.managers_only());
        self.cards.add(page);

        self.menu(label, slug).capability(needed).managers_only(managers_only)
    }

    /// Adds a box to the form of another package's `resource`, columns to its list, or both. `resource` is its slug:
    /// `posts`. See [`Extension`].
    ///
    /// The other package does nothing for the columns, and for the box it says that it is
    /// [extendable](crate::Resource::extendable). Which of the two is registered first doesn't matter. For a resource
    /// that no package registers nothing is shown, and the log says so when the application starts.
    pub fn extend(&mut self, resource: impl Into<String>, extension: impl Extension) -> &mut Self {
        self.extensions.add(Arc::new(Extends {
            resource: resource.into(),
            with: Arc::new(extension),
        }));
        self
    }

    /// What other packages add to the screens of `resource`, in the order they did.
    pub(crate) fn extensions_of(&self, resource: &str) -> Vec<Arc<dyn AnyExtension>> {
        self.extensions
            .each(|one| (one.resource == resource).then(|| Arc::clone(&one.with)))
    }

    /// Adds what people have in a package's tables: the page that asks before somebody is deleted says how much is theirs, and
    /// gives it to somebody else where it is told to. See [`Belongings`].
    ///
    /// They are asked in the order they were added. The application doesn't start when two have one id.
    pub fn belongings(&mut self, belongings: impl Belongings) -> &mut Self {
        self.belongings.add(Arc::new(belongings));
        self
    }

    /// Those added so far and from here on.
    pub(crate) fn all_belongings(&self) -> Vec<Arc<dyn AnyBelongings>> {
        self.belongings.all()
    }

    /// Adds the texts a package keeps, so that what has to be found in all of them is found in these too. See [`Texts`].
    ///
    /// The application doesn't start when two have one id.
    pub fn texts(&mut self, texts: impl Texts) -> &mut Self {
        self.texts.add(Arc::new(texts));
        self
    }

    /// Goes through every text of every package that holds `words`, letter for letter: a few at a time, however many there are.
    ///
    /// It is for a command, or for work in the queue. It looks at every text of the site, of whoever wrote it, and asks nobody's
    /// rights. What a package keeps and doesn't [register](Self::texts) isn't among them, and neither is what stands in the
    /// application's own templates.
    ///
    /// ```ignore
    /// // The site moved: every text that names its old address is given the new one.
    /// let admin = laravel::resolve::<Admin>().await?;
    /// let mut texts = admin.texts_holding("http://old.example.com/");
    /// while let Some(found) = texts.next().await? {
    ///     for text in found {
    ///         let new = text.text().replace("http://old.example.com/", "https://www.example.com/");
    ///         if text.rewrite(&new).await? {
    ///             console.info(format!("{} was changed.", text.title()));
    ///         }
    ///     }
    /// }
    /// ```
    #[must_use]
    pub fn texts_holding(&self, words: impl Into<String>) -> TextsHolding {
        TextsHolding::new(words.into(), self.texts.all())
    }

    /// The pages added so far and from here on.
    pub(crate) fn cards(&self) -> Added<dyn AnyPage> {
        self.cards.clone()
    }

    /// The settings screens added so far and from here on.
    pub(crate) fn screens(&self) -> Added<dyn AnyScreen> {
        self.screens.clone()
    }

    /// The resources whose records are previewed, added so far and from here on.
    pub(crate) fn previewed(&self) -> Added<dyn AnyResource> {
        self.previewed.clone()
    }

    /// The largest upload any resource takes, as it stands once every resource is registered.
    pub(crate) fn largest_upload(&self) -> Largest {
        self.largest.clone()
    }

    /// The routes added so far and from here on, for the admin to register with its own.
    pub(crate) fn pages(&self) -> Pages {
        self.routes.clone()
    }

    /// Registers what says whether mail given to the mail driver `driver` reaches people. The driver is one that
    /// the package or the application registered with the framework (`app.mail().extend(driver, ..)`), in the
    /// place of one of the framework's own too. [`mail::reaches_people`](crate::mail::reaches_people) then answers
    /// with this for an application that sends its mail through it.
    pub fn mail_driver(&mut self, driver: impl Into<String>, check: impl MailCheck) -> &mut Self {
        // The framework tells no two drivers apart by the size of a letter.
        let driver = driver.into().to_lowercase();
        self.mail_checks.0.entry(driver).or_default().push(Arc::new(check));
        self
    }

    /// Names a line that mails stand in where a mailer has more of them than its server takes at once: see
    /// [`mail::Line`](crate::mail::Line). Name each one that your package or application gives its mails. A mail in a
    /// line that wasn't named here counts as one without a line, whoever wrote the name on it.
    ///
    /// ```ignore
    /// app.admin().mail_line("shop.orders");
    /// ```
    pub fn mail_line(&mut self, name: &'static str) -> &mut Self {
        self.mail_lines.insert(name);
        self
    }

    /// The `name` of a line as the program has it, if it was named.
    pub(crate) fn line_called(&self, name: &str) -> Option<&'static str> {
        self.mail_lines.get(name).copied()
    }

    /// What was registered for the mail driver `driver`.
    pub(crate) fn mail_check(&self, driver: &str) -> Option<Arc<dyn AnyCheck>> {
        self.mail_checks.0.get(&driver.to_lowercase())?.first().cloned()
    }

    pub(crate) fn log_stands(&mut self, driver: Weak<()>) {
        self.log = driver;
    }

    /// Whether a mail given to the driver `log` is written into the log, and nothing else.
    pub(crate) fn writes_the_log(&self) -> bool {
        self.log.upgrade().is_some()
    }

    /// Registers a capability: a Spatie permission named `name`, which the Roles screen shows
    /// as `label`. `admin:install` creates it and gives it to the Administrator role, and to
    /// the roles named with [`Capability::roles`].
    pub fn capability(&mut self, name: impl Into<String>, label: impl Into<String>) -> &mut Capability {
        self.capabilities.push(Capability {
            name: name.into(),
            label: label.into(),
            roles: Vec::new(),
        });
        let last = self.capabilities.len() - 1;
        &mut self.capabilities[last]
    }

    /// Names the resource that is the admin's library of files: the one the editor's "Add
    /// Media" button and a form's attachment fields choose from, by its slug. It is a resource
    /// with a [`grid`](crate::Resource::grid), whose rows carry an
    /// [`Attachment`](crate::Attachment), and which takes uploads when files can be added from
    /// where they are chosen. The button and the chooser are shown to whoever may see that
    /// resource's list. The application doesn't start when no resource has the slug, or when the
    /// one that has it says no to `grid`.
    pub fn library(&mut self, slug: impl Into<String>) -> &mut Self {
        self.library = Some(slug.into());
        self
    }

    /// The slug of the library, when one was named.
    pub(crate) fn library_slug(&self) -> Option<&str> {
        self.library.as_deref()
    }

    /// Lets the admin's pages load pictures from another site, such as the bucket or the
    /// content delivery network a library's files are served from: `https://cdn.example.com`,
    /// or `https://storage.example.com/my-bucket` where the files lie under a path of a host
    /// that others have files on too. The admin's content security policy then names that
    /// site, or that folder of it, for pictures, and for nothing else. A site's own files need
    /// no naming.
    ///
    /// Name the path where there is one. A bucket that is addressed by a path shares its host
    /// with every other owner's bucket, and naming the host alone lets a picture from any of
    /// them load in an admin page. A browser holds a picture to the path only where it was
    /// asked for: after a redirect it compares the site alone, as the policy's own rules say.
    ///
    /// It can be called while the application registers its services or while it boots, and
    /// not after the first page was answered: the policy is put together once.
    ///
    /// # Errors
    ///
    /// The answer says why an address can't be named: it isn't `http` or `https`; it has a
    /// user, a query or a fragment; its host is one a policy can't name (an IPv6 address, a
    /// name with an underscore); its path has something in it other than letters, digits,
    /// `.`, `_`, `~` and `-`; or it is written in a way an address isn't read as it is typed.
    /// So does a site that does not fit beside those already named: one answer names 1,024
    /// bytes of picture sources, each counted with the space in front of it, and the answer
    /// says how many of them are taken and how many this site needs. So does a site named
    /// after the policy was put together. A site that is already named is taken again,
    /// whenever it is named. Whether the application goes on without a site that was refused
    /// is the caller's to choose: pictures from it then don't show in the admin's pages, and
    /// nothing else changes.
    pub fn pictures_from(&self, address: &str) -> Result<(), String> {
        let source = picture_source(address).map_err(|why| {
            format!(
                "the admin was told that pictures come from `{}`, which it can't name in its content security \
                 policy: {why}. Name a site such as `https://cdn.example.com`, or a folder of one such as \
                 `https://storage.example.com/my-bucket`",
                address.escape_debug()
            )
        })?;
        let mut sources = self.pictures.origins.lock().unwrap_or_else(PoisonError::into_inner);
        if sources.contains(&source) {
            return Ok(());
        }
        if self.pictures.policy.get().is_some() {
            return Err(format!(
                "the admin was told that pictures come from `{source}` after its first page was answered: name \
                 the site while the application starts"
            ));
        }
        // Each with the space that stands in front of it, as an answer counts them.
        let taken: usize = sources.iter().map(|named| named.len() + 1).sum();
        if taken + source.len() + 1 > ROOM_FOR_SOURCES {
            return Err(format!(
                "the admin was told that pictures come from `{source}`, which does not fit beside the sites \
                 already named: one answer names {ROOM_FOR_SOURCES} bytes of picture sources, each counted with \
                 the space in front of it. The {} already named take {taken}, and this one needs {}. Name fewer \
                 sites, or shorter ones",
                sources.len(),
                source.len() + 1
            ));
        }
        sources.insert(source);

        Ok(())
    }

    /// The application's own picture sources as every answer names them, and the room they
    /// leave for a page's. Each of them fits: [`pictures_from`](Self::pictures_from) takes no
    /// site that would not.
    fn own_pictures(&self) -> (Vec<String>, usize) {
        let origins = self.pictures.origins.lock().unwrap_or_else(PoisonError::into_inner);
        let taken: usize = origins.iter().map(|named| named.len() + 1).sum();

        (
            origins.iter().cloned().collect(),
            ROOM_FOR_SOURCES.saturating_sub(taken),
        )
    }

    /// The content security policy of every answer from the admin whose page names no picture
    /// source of its own. It is put together at the first asking, under the lock that
    /// [`pictures_from`](Self::pictures_from) takes: a site is named before that moment and is
    /// in the policy, or after it and is refused.
    pub(crate) fn policy(&self) -> &HeaderValue {
        if let Some(policy) = self.pictures.policy.get() {
            return policy;
        }
        let origins = self.pictures.origins.lock().unwrap_or_else(PoisonError::into_inner);

        self.pictures.policy.get_or_init(|| written(origins.iter()))
    }

    /// The content security policy of one answer: the one every answer has, with the picture
    /// sources the answer's own page named, when it named any, after the application's own.
    /// What a page named is taken off the answer here, and is in no other answer.
    pub(crate) fn policy_of(&self, answer: &mut laravel::http::Response) -> HeaderValue {
        // Put together first in any case: from the first answer on, no site is named at start.
        let every = self.policy();
        match answer.extensions_mut().remove::<Named>() {
            Some(Named(more)) => written(self.own_pictures().0.iter().chain(&more)),
            None => every.clone(),
        }
    }

    /// What `resource` says when it is asked which sites the pictures of its pages come from,
    /// for the one answer `request` is about to get: each address judged as
    /// [`pictures_from`](Self::pictures_from) judges one, and the ones that can be named as a
    /// policy names them, in the order of their spelling.
    ///
    /// An address that can't be named is left out. Whoever may load the page may load it as
    /// often as they like, and the addresses are the resource's to choose, so nothing is
    /// written for one at a level a log keeps, and nothing is counted anywhere to hold a line
    /// back: a developer's log (`debug`) is told the resource's name, how many, and why the
    /// first of them, in the admin's own words, with nothing of an address in it, since an
    /// address may carry a user and a password. What can't be named is said where it is
    /// decided: [`pictures_from`](Self::pictures_from) refuses it while the application
    /// starts, and [`pictures_fit`](Self::pictures_fit) says it to a package before it saves.
    ///
    /// A resource that fails names nothing, and the page is answered. Its failure is an error
    /// line of the request that met it, as any failing request writes one.
    async fn said_by(&self, request: &laravel::prelude::Request, resource: &dyn AnyResource) -> BTreeSet<String> {
        let addresses = match resource.picture_sources(request).await {
            Ok(addresses) => addresses,
            Err(error) => {
                tracing::error!(
                    resource = resource.slug(),
                    %error,
                    "Admin: a resource failed when it was asked where its pictures come from. The page is \
                     answered without them."
                );
                return BTreeSet::new();
            }
        };
        let mut sources = BTreeSet::new();
        let (mut refused, mut first) = (0_usize, "");
        for address in &addresses {
            match picture_source(address) {
                Ok(source) => {
                    sources.insert(source);
                }
                Err(why) => {
                    if refused == 0 {
                        first = why;
                    }
                    refused += 1;
                }
            }
        }
        if refused > 0 {
            tracing::debug!(
                resource = resource.slug(),
                left_out = refused,
                why = first,
                "Admin: a resource named picture sources that a content security policy can't name. `left_out` \
                 of its addresses are in no policy, and pictures from them don't show in the admin's pages. \
                 `why` is what is wrong with the first of them."
            );
        }

        sources
    }

    /// The picture sources the answer `request` is about to get names beside the application's
    /// own: what `library` says, when the page shows the library's files and its resource is
    /// not the library itself, and then what the page's own `resource` says. `None` when
    /// nothing is named.
    ///
    /// The order is fixed: the application's own, the library's, the page's own resource's.
    /// Each source in turn is named when it still fits ([`ROOM_FOR_SOURCES`]), and left out
    /// when it doesn't: the same ones every time, whatever order they were given in. So the
    /// library's sources are named on every page that names them as long as they fit beside
    /// the application's own, which is what [`pictures_fit`](Self::pictures_fit) says
    /// beforehand, and no other resource's sources can take their room. A source left out for
    /// room is told to a developer's log as one that can't be named is ([`said_by`](Self::said_by)).
    pub(crate) async fn pictures_named(
        &self,
        request: &laravel::prelude::Request,
        library: Option<&dyn AnyResource>,
        resource: &dyn AnyResource,
    ) -> Option<Named> {
        let (own, mut room) = self.own_pictures();
        let mut named: Vec<String> = Vec::new();
        for asked in library.into_iter().chain([resource]) {
            let sources = self.said_by(request, asked).await;
            let new = sources
                .iter()
                .filter(|source| !own.contains(source) && !named.contains(source));
            let (fit, left_out) = fitting(new, &mut room);
            if left_out > 0 {
                tracing::debug!(
                    resource = asked.slug(),
                    left_out,
                    room = ROOM_FOR_SOURCES,
                    "Admin: the picture sources a page named are longer, together with those named before them, \
                     than what one answer names. `left_out` of them are not in this answer's policy, and pictures \
                     from them don't show."
                );
            }
            named.extend(fit);
        }

        (!named.is_empty()).then_some(Named(named))
    }

    /// Whether `addresses` can be named as picture sources beside the sites the application
    /// named with [`pictures_from`](Self::pictures_from): each can be named in a policy, and
    /// all of them together fit what one answer names beside those sites. It judges them as an
    /// answer does, so a package that saves addresses for
    /// [`Resource::picture_sources`](crate::Resource::picture_sources) asks here before it
    /// saves, and refuses what would not fit.
    ///
    /// What `Ok` promises depends on whose addresses they are, since one answer names its
    /// sources in a fixed order: the application's own, then the library's, then those of the
    /// page's own resource.
    ///
    /// - For the addresses of the resource named with [`library`](Self::library): every page
    ///   that names the library's sources names every one of them, another resource's form
    ///   included.
    /// - For the addresses of any other resource: its own pages name every one of them where
    ///   they don't also show the library's files, which is its list, and its forms for
    ///   someone who may not see the library. On a form that shows the library's files they
    ///   come after the library's, and are named as far as they still fit. This function
    ///   can't say more: what the library names is asked of it for each answer, with that
    ///   answer's request.
    ///
    /// Ask about all the addresses the resource would name together, the ones saved before
    /// included: what fits is a matter of all of them. The same site named twice, in any
    /// spelling that reads the same, counts once. Until the first page is answered the
    /// application's own may still grow, and the answer is for those named so far.
    ///
    /// # Errors
    ///
    /// [`Unfit::Unnamed`] for the first address that can't be named, with why;
    /// [`Unfit::TooLong`] when each can be and one or more would be left out for length.
    pub fn pictures_fit<'a>(&self, addresses: impl IntoIterator<Item = &'a str>) -> Result<(), Unfit> {
        let mut sources = BTreeSet::new();
        for (at, address) in addresses.into_iter().enumerate() {
            sources.insert(picture_source(address).map_err(|why| Unfit::Unnamed { at, why })?);
        }
        let (own, mut room) = self.own_pictures();
        let (_, left_out) = fitting(sources.iter().filter(|source| !own.contains(source)), &mut room);

        if left_out == 0 { Ok(()) } else { Err(Unfit::TooLong) }
    }

    /// Gives the Packages screen the application's dependencies, as
    /// [`packages!`](crate::packages) reads them when the application is built.
    pub fn packages(&mut self, packages: Packages) -> &mut Self {
        self.packages = packages;
        self
    }

    /// What the Packages screen lists.
    pub(crate) const fn installed(&self) -> &Packages {
        &self.packages
    }

    /// The registered capabilities, in the order they were added.
    #[must_use]
    pub fn capabilities(&self) -> &[Capability] {
        &self.capabilities
    }

    fn knows(&self, capability: &str) -> bool {
        self.capabilities.iter().any(|known| known.name == capability)
    }

    /// Whether one of the admin's own pages is at `slug`.
    fn is_taken(&self, slug: &str) -> bool {
        RESERVED.contains(&slug) || (slug == SETTINGS && !self.screens.is_empty())
    }

    /// The resource listed at `slug`.
    pub(crate) fn find(&self, slug: &str) -> Option<Arc<dyn AnyResource>> {
        self.resources.iter().find(|resource| resource.slug() == slug).cloned()
    }

    /// What is wrong with what was added, in words for the developer. Each one would otherwise
    /// show as a list that can't be reached, or as a check that nobody passes.
    pub(crate) fn problems(&self) -> Vec<String> {
        let mut problems: Vec<String> = sign_in::problem(&self.steps).into_iter().collect();
        let (sections, boxes, screens) = (self.sections.all(), self.boxes.all(), self.screens.all());
        let pages = self.cards.all();
        let sections = sections
            .iter()
            .map(|section| ("section", section.id(), section.title()));
        let shown = boxes.iter().map(|one| ("dashboard box", one.id(), one.title()));
        let screens = screens
            .iter()
            .map(|screen| ("settings screen", screen.slug(), screen.label()));
        let addresses = pages.iter().map(|page| ("page", page.slug(), page.label()));
        let belongings = self.belongings.all();
        let belongings = belongings.iter().map(|one| ("belongings", one.id(), one.id()));
        let texts = self.texts.all();
        let texts = texts.iter().map(|one| ("texts", one.id(), one.id()));
        let mut named: BTreeMap<(&str, &str), &str> = BTreeMap::new();
        let named_ones = sections
            .chain(shown)
            .chain(screens)
            .chain(addresses)
            .chain(belongings)
            .chain(texts);
        for (what, name, title) in named_ones {
            if !is_slug(name) {
                problems.push(format!(
                    "the admin's {what} `{title}` is named `{name}`, and needs a name of lowercase letters, digits, `-` \
                     and `_`"
                ));
            } else if let Some(earlier) = named.insert((what, name), title) {
                problems.push(format!(
                    "two of the admin's {what}{} are named `{name}`: `{earlier}` and `{title}`",
                    match what.chars().last() {
                        Some('x') => "es",
                        Some('s') => "",
                        _ => "s",
                    }
                ));
            }
        }
        for page in &pages {
            let (slug, label, needed) = (page.slug(), page.label(), page.capability());
            if self.is_taken(slug) || self.find(slug).is_some() {
                problems.push(format!(
                    "the admin's page `{label}` is at `{slug}`, where a resource or one of the admin's own pages is"
                ));
            }
            if !self.knows(needed) {
                problems.push(format!(
                    "the admin's page `{label}` asks for the capability `{needed}`, which isn't registered"
                ));
            }
        }
        for resource in &self.resources {
            if resource.uploads().is_some() && resource.asks() == Asks::EachTime {
                problems.push(format!(
                    "the admin resource `{}` takes uploads and asks for the password with each change, and a file has \
                     no way to bring one: ask for it as typed lately",
                    resource.slug()
                ));
            }
        }
        problems.extend(
            self.resources
                .iter()
                .filter_map(|resource| crate::history::problem(&**resource)),
        );
        problems.extend(
            self.resources
                .iter()
                .filter_map(|resource| crate::on_site::problem(&**resource)),
        );
        for (driver, checks) in &self.mail_checks.0 {
            if checks.len() > 1 {
                problems.push(format!(
                    "two packages say whether the mail driver `{driver}` reaches people, and one of them has to"
                ));
            }
        }
        for (index, known) in self.capabilities.iter().enumerate() {
            let name = &known.name;
            if !capability::is_name(name) {
                problems.push(format!(
                    "the admin capability `{name}` needs a name of lowercase letters, digits and `_`"
                ));
            } else if self.capabilities[..index].iter().any(|earlier| &earlier.name == name) {
                problems.push(format!("the admin capability `{name}` is registered twice"));
            }
        }
        for resource in &self.resources {
            let bulk = resource.bulk_actions();
            let actions = [Action::List, Action::Create, Action::Edit]
                .into_iter()
                .chain(bulk.iter().map(|action| Action::Bulk(&action.key)));
            for action in actions {
                let needed = resource.capability(action);
                if !self.knows(needed) {
                    problems.push(format!(
                        "the admin resource `{}` asks for the capability `{needed}`, which isn't registered",
                        resource.slug()
                    ));
                    break;
                }
            }
        }
        for resource in &self.resources {
            let slug = resource.slug();
            let columns = resource.columns();
            let bulk = resource.bulk_actions();
            let named = columns
                .iter()
                .map(|column| ("column", &column.key))
                .chain(bulk.iter().map(|action| ("bulk action", &action.key)));
            for (what, key) in named {
                if !crate::resource::is_key(key) {
                    problems.push(format!(
                        "the admin resource `{slug}` has a {what} named `{key}`, but its name must be lowercase \
                         letters, digits and `_`, starting with a letter"
                    ));
                }
            }
        }
        problems.extend(crate::extension::problems(
            &self.extensions.all(),
            |slug| self.find(slug),
            |capability| self.knows(capability),
        ));
        if let Some(library) = &self.library {
            match self.find(library) {
                None => problems.push(format!(
                    "the admin's library is named `{library}`, and no resource has that slug"
                )),
                Some(list) if !list.grid() => problems.push(format!(
                    "the admin's library is named `{library}`, and that list has no grid to choose a file from: write \
                     `fn grid(&self) -> bool {{ true }}` in its resource, and give each of its rows an `Attachment`"
                )),
                Some(_) => {}
            }
        }
        for one in &boxes {
            if !self.knows(one.capability()) {
                problems.push(format!(
                    "the admin's dashboard box `{}` asks for the capability `{}`, which isn't registered",
                    one.id(),
                    one.capability()
                ));
            }
        }
        for item in &self.menu {
            if !self.knows(&item.capability) {
                problems.push(format!(
                    "the admin menu item `{}` asks for the capability `{}`, which isn't registered",
                    item.label, item.capability
                ));
            }
            if let Some(parent) = &item.under
                && !is_heading(parent)
                && !self.has_top_item(parent)
            {
                problems.push(format!(
                    "the admin menu item `{}` is under `{parent}`, and no top item of the menu has that path",
                    item.label
                ));
            }
        }
        for (index, resource) in self.resources.iter().enumerate() {
            let slug = resource.slug();
            if !is_slug(slug) {
                problems.push(format!(
                    "the admin resource `{slug}` needs a slug of lowercase letters, digits, `-` and `_`"
                ));
            } else if self.is_taken(slug) {
                problems.push(format!(
                    "the admin resource `{slug}` is named after one of the admin's own pages"
                ));
            } else if self.resources[..index].iter().any(|earlier| earlier.slug() == slug) {
                problems.push(format!("two admin resources are named `{slug}`"));
            }
        }

        problems
    }

    fn has_top_item(&self, path: &str) -> bool {
        self.menu.iter().any(|item| item.under.is_none() && item.path == path)
    }

    /// The menu's item for `heading`, when something stands under it and nobody added one. It is no
    /// page of anybody's, so it names no capability, and leads to the first one under it that the
    /// person may open.
    fn item_for(&self, heading: &Heading) -> Option<MenuItem> {
        let is_asked_for = self.menu.iter().any(|item| item.under.as_deref() == Some(heading.path));

        (is_asked_for && !self.has_top_item(heading.path)).then(|| MenuItem {
            label: heading.label.to_owned(),
            path: heading.path.to_owned(),
            under: None,
            icon: heading.path.to_owned(),
            order: heading.order,
            capability: String::new(),
            managers_only: false,
        })
    }

    /// The menu, in the order it is shown, with the entry each item that others stand under has
    /// among them: see [`MenuItem::under`]. An item without a capability is no page, and is shown for
    /// what stands under it.
    #[must_use]
    pub fn menu_items(&self) -> Vec<MenuItem> {
        let own = self.menu.iter().filter(|item| item.under.is_none()).filter_map(|top| {
            let under = || self.menu.iter().filter(|item| item.under.as_ref() == Some(&top.path));
            // As early as the earliest of them, and in front of it: the sort keeps the order of equals.
            let order = under().map(|item| item.order).min()?;
            if under().any(|item| item.path == top.path) {
                return None;
            }
            let label = match self.find(&top.path) {
                Some(_) => format!("All {}", top.label),
                None => top.label.clone(),
            };

            Some(MenuItem {
                label,
                under: Some(top.path.clone()),
                order,
                ..top.clone()
            })
        });
        let mut items = own
            .chain(self.menu.iter().cloned())
            .chain(HEADINGS.iter().filter_map(|heading| self.item_for(heading)))
            .collect::<Vec<_>>();
        items.sort_by_key(|item| item.order);

        items
    }
}

/// The menu of one person: `items`, each with whether that person may see it, in their order.
///
/// As in WordPress, a top item that isn't theirs to open still stands when something under it
/// is, and leads to the first of those: whoever may manage categories and not posts finds them
/// where everyone else does. And an item under another that leads where that one does is left
/// out when nothing else is there, but for one under "Settings" or "Appearance", which by itself
/// says nothing of what it leads to.
pub(crate) fn menu_seen(items: Vec<(MenuItem, bool)>) -> Vec<MenuItem> {
    // The top items this person may open, and the pages they may open under each top item.
    let mut opens = BTreeSet::new();
    let mut inside: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (item, _) in items.iter().filter(|(_, seen)| *seen) {
        match &item.under {
            None => {
                opens.insert(item.path.clone());
            }
            Some(parent) => inside.entry(parent.clone()).or_default().push(item.path.clone()),
        }
    }
    // Where the top item with this path leads for this person, if they see it at all.
    let leads = |top: &str| match opens.get(top) {
        Some(own) => Some(own),
        None => inside.get(top)?.first(),
    };

    items
        .into_iter()
        .filter_map(|(mut item, seen)| {
            let Some(parent) = item.under.take() else {
                if !seen && opens.contains(&item.path) {
                    return None;
                }
                item.path = leads(&item.path)?.clone();
                return Some(item);
            };
            let to = leads(&parent).filter(|_| seen)?;
            let says_which = is_heading(&parent) && !opens.contains(&parent);
            if !says_which && inside[&parent].iter().all(|path| path == to) {
                return None;
            }
            // Only a top item shows an icon.
            item.icon.clear();
            item.under = Some(to.clone());

            Some(item)
        })
        .collect()
}

pub(crate) fn is_slug(slug: &str) -> bool {
    !slug.is_empty()
        && slug
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-' || byte == b'_')
}

/// Gives a [`Registrar`] the admin's registry.
pub trait RegistersAdmin {
    /// The admin's registry.
    fn admin(&mut self) -> &mut Admin;
}

impl RegistersAdmin for Registrar {
    fn admin(&mut self) -> &mut Admin {
        self.builder()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The menu of someone who holds `held`, each item as its label, its path and what it is under.
    fn seen_by(admin: &Admin, held: &[&str]) -> Vec<String> {
        let items = admin
            .menu_items()
            .into_iter()
            .map(|item| {
                let seen = held.contains(&item.capability.as_str());
                (item, seen)
            })
            .collect();

        menu_seen(items)
            .into_iter()
            .map(|item| match item.under {
                Some(parent) => format!("{} {} < {parent}", item.label, item.path),
                None => format!("{} {}", item.label, item.path),
            })
            .collect()
    }

    fn with_items_under_another() -> Admin {
        let mut admin = Admin::default();
        // Added before the item it stands under, as a package's may be.
        admin
            .menu("Tags", "tags")
            .under("/posts/")
            .order(16)
            .capability("manage");
        admin.menu("Posts", "posts").icon("post").order(5).capability("write");
        admin
            .menu("All Posts", "posts")
            .under("posts")
            .order(1)
            .capability("write");
        admin
            .menu("Categories", "categories")
            .under("posts")
            .order(15)
            .capability("manage");
        admin.menu("Settings", "settings").order(80).capability("settle");
        admin
            .menu("All Settings", "settings")
            .under("settings")
            .capability("settle");

        admin
    }

    #[test]
    fn items_under_another_are_shown_with_it_in_their_own_order() {
        let admin = with_items_under_another();
        assert_eq!(
            seen_by(&admin, &["write", "manage"]),
            [
                "All Posts posts < posts",
                "Posts posts",
                "Categories categories < posts",
                "Tags tags < posts"
            ]
        );
    }

    #[test]
    fn an_item_that_leads_where_the_one_it_is_under_leads_is_not_shown_alone() {
        let admin = with_items_under_another();
        assert_eq!(seen_by(&admin, &["write"]), ["Posts posts"]);
        assert_eq!(seen_by(&admin, &["settle"]), ["Settings settings"]);
    }

    #[test]
    fn an_item_with_others_under_it_stands_first_among_them() {
        let mut admin = Admin::default();
        admin.menu("Reports", "reports").capability("read");
        // Nobody added an item for the reports themselves, and this one asks to come early.
        admin.menu("Yearly", "reports/yearly").under("reports").order(-5);
        admin.menu("Monthly", "reports/monthly").under("reports");
        assert_eq!(
            seen_by(&admin, &["read", ACCESS_ADMIN]),
            [
                "Reports reports < reports",
                "Yearly reports/yearly < reports",
                "Reports reports",
                "Monthly reports/monthly < reports"
            ]
        );
        // Whoever may open nothing under it sees the item as it was, and whoever may not open the
        // item has no entry for it.
        assert_eq!(seen_by(&admin, &["read"]), ["Reports reports"]);
        assert_eq!(
            seen_by(&admin, &[ACCESS_ADMIN]),
            [
                "Yearly reports/yearly < reports/yearly",
                "Reports reports/yearly",
                "Monthly reports/monthly < reports/yearly"
            ]
        );
    }

    /// The items the admin adds itself, by path and label.
    const OF_THE_ADMIN: [(&str, &str); 2] = [("settings", "Settings"), ("appearance", "Appearance")];

    /// What two packages that know nothing of each other put under `parent`.
    fn with_two_packages_under(parent: &str) -> Admin {
        let mut admin = Admin::default();
        for capability in ["read", "print"] {
            admin.capability(capability, capability);
        }
        admin.menu("Printing", "printing").under(parent).capability("print");
        admin
            .menu("Reading", "settings/reading")
            .under(parent)
            .order(20)
            .capability("read");

        admin
    }

    #[test]
    fn what_belongs_to_no_item_stands_under_one_that_nobody_has_to_add() {
        for (parent, label) in OF_THE_ADMIN {
            let admin = with_two_packages_under(parent);
            assert_eq!(admin.problems(), Vec::<String>::new());
            assert_eq!(
                seen_by(&admin, &["read", "print"]),
                [
                    "Reading settings/reading < settings/reading".to_owned(),
                    "Printing printing < settings/reading".to_owned(),
                    format!("{label} settings/reading"),
                ]
            );
            // One alone keeps its name: "Settings" doesn't say which.
            assert_eq!(
                seen_by(&admin, &["print"]),
                ["Printing printing < printing".to_owned(), format!("{label} printing")]
            );
            assert!(seen_by(&admin, &[ACCESS_ADMIN]).is_empty());
        }
        // Nobody asked for one, and none is there.
        assert!(Admin::default().menu_items().is_empty());
    }

    #[test]
    fn each_of_the_admins_own_items_stands_at_its_place_with_what_is_under_it() {
        let mut admin = with_two_packages_under("settings");
        admin.menu("Colors", "colors").under("appearance").capability("read");
        admin.menu("Comments", "comments").order(25).capability("read");
        admin.menu("Plugins", "plugins").order(65).capability("read");
        admin.menu("Tools", "tools").order(75).capability("read");
        assert_eq!(admin.problems(), Vec::<String>::new());
        let tops: Vec<_> = admin
            .menu_items()
            .into_iter()
            .filter(|item| item.under.is_none())
            .map(|item| (item.label, item.icon))
            .collect();
        assert_eq!(
            tops,
            [
                ("Comments", "admin"),
                ("Appearance", "appearance"),
                ("Plugins", "admin"),
                ("Tools", "admin"),
                ("Settings", "settings"),
            ]
            .map(|(label, icon)| (label.to_owned(), icon.to_owned()))
        );
        // Whoever may open nothing under one of them has the other alone.
        assert_eq!(
            seen_by(&admin, &["print"]),
            ["Printing printing < printing", "Settings printing"]
        );
    }

    #[test]
    fn an_application_that_has_an_item_with_that_path_keeps_its_own() {
        for (parent, _) in OF_THE_ADMIN {
            let mut admin = with_two_packages_under(parent);
            admin
                .menu("Preferences", parent)
                .icon("tools")
                .order(3)
                .capability("read");
            assert_eq!(admin.problems(), Vec::<String>::new());
            let tops: Vec<_> = admin
                .menu_items()
                .into_iter()
                .filter(|item| item.under.is_none())
                .collect();
            assert_eq!(tops.len(), 1);
            assert_eq!(
                (&*tops[0].label, &*tops[0].icon, tops[0].order),
                ("Preferences", "tools", 3)
            );
        }
    }

    #[test]
    fn a_top_item_someone_may_not_open_leads_to_the_first_under_it_that_they_may() {
        let admin = with_items_under_another();
        assert_eq!(
            seen_by(&admin, &["manage"]),
            [
                "Posts categories",
                "Categories categories < categories",
                "Tags tags < categories"
            ]
        );
        assert!(seen_by(&admin, &[]).is_empty());
    }

    #[test]
    fn of_two_top_items_with_one_path_each_is_shown_to_those_who_may_see_it() {
        let mut admin = with_items_under_another();
        admin.menu("Drafts", "posts").capability("draft");
        assert_eq!(seen_by(&admin, &["write"]), ["Posts posts"]);
        assert_eq!(seen_by(&admin, &["draft"]), ["Drafts posts"]);
        // An entry of its own for each of the two, and still nothing else under them.
        let mut admin = Admin::default();
        admin.menu("Posts", "posts").capability("write");
        admin.menu("Drafts", "posts").capability("draft");
        admin.menu("Tags", "tags").under("posts").capability("manage");
        assert_eq!(seen_by(&admin, &["write", "draft"]), ["Posts posts", "Drafts posts"]);
        assert_eq!(
            seen_by(&admin, &["draft", "manage"]),
            ["Drafts posts < posts", "Drafts posts", "Tags tags < posts"]
        );
    }

    #[test]
    fn a_site_or_a_folder_of_one_is_named_from_what_the_address_reads_as() {
        for (address, source) in [
            ("https://cdn.example.com", "https://cdn.example.com"),
            ("https://cdn.example.com/", "https://cdn.example.com"),
            ("http://127.0.0.1:9000", "http://127.0.0.1:9000"),
            ("http://localhost", "http://localhost"),
            ("https://media.example.co.uk:8443", "https://media.example.co.uk:8443"),
            ("https://a-b.example", "https://a-b.example"),
            // A bucket addressed by path is named with its path, as a folder.
            (
                "https://s3.eu-west-1.amazonaws.com/my-bucket",
                "https://s3.eu-west-1.amazonaws.com/my-bucket/",
            ),
            (
                "https://s3.eu-west-1.amazonaws.com/my-bucket/",
                "https://s3.eu-west-1.amazonaws.com/my-bucket/",
            ),
            (
                "https://storage.googleapis.com/my-bucket/media",
                "https://storage.googleapis.com/my-bucket/media/",
            ),
            ("http://127.0.0.1:9841/media-m1", "http://127.0.0.1:9841/media-m1/"),
            ("https://h.example/A_b~c.d-e/F", "https://h.example/A_b~c.d-e/F/"),
            // A host is named as a browser asks for it: in lowercase, and in its ASCII form.
            ("https://CDN.Example.com", "https://cdn.example.com"),
            ("HTTPS://cdn.example.com", "https://cdn.example.com"),
            ("https://xn--bcher-kva.example", "https://xn--bcher-kva.example"),
            (
                "https://b\u{fc}cher.example/media",
                "https://xn--bcher-kva.example/media/",
            ),
            // A scheme's own port is not said, as a browser doesn't say it.
            ("https://cdn.example.com:443", "https://cdn.example.com"),
            ("http://cdn.example.com:80/x", "http://cdn.example.com/x/"),
            ("https://cdn.example.com:80", "https://cdn.example.com:80"),
            ("https://cdn.example.com:", "https://cdn.example.com"),
        ] {
            assert_eq!(picture_source(address), Ok(source.to_owned()), "{address}");
        }
    }

    #[test]
    fn an_address_that_could_end_a_source_or_is_not_read_as_typed_is_refused() {
        let long_label = format!("https://{}.example", "a".repeat(64));
        let long = format!("https://cdn.example.com/{}", "a".repeat(1024));
        for address in [
            "",
            "cdn.example.com",
            "//cdn.example.com",
            "ftp://cdn.example.com",
            "data:",
            "blob:",
            "*",
            "'self'",
            "'unsafe-inline'",
            "https:",
            "https://",
            "https:cdn.example.com",
            "https:/cdn.example.com",
            "https:///cdn.example.com",
            // A wildcard, a user, a query, a fragment.
            "https://*",
            "https://*.example.com",
            "https://user@cdn.example.com",
            "https://user:secret@cdn.example.com",
            "https://cdn.example.com@evil.example",
            "https://cdn.example.com:443@evil.example",
            "https://cdn.example.com?x",
            "https://cdn.example.com?",
            "https://cdn.example.com#x",
            "https://cdn.example.com#",
            "https://evil.example#@cdn.example.com",
            // A port that is none.
            "https://cdn.example.com:x",
            "https://cdn.example.com:99999",
            "https://cdn.example.com:80:80",
            // A host a policy can't name.
            "https://cdn..example.com",
            "https://-cdn.example.com",
            "https://cdn-.example.com",
            "https://cdn.example.com.",
            "https://[::1]",
            "http://[::1]:9841/media-m1",
            "https://my_bucket.example.com",
            // What would begin something else in the header.
            "https://cdn.example.com 'unsafe-inline'",
            "https://cdn.example.com; script-src *",
            "https://cdn.example.com,https://evil.example",
            "https://cdn.example.com\nscript-src *",
            "https://cdn.example.com\r\nX-Injected: 1",
            "https://cdn.example.com\u{a0}",
            "https://cdn.example.com\t",
            " https://cdn.example.com",
            "https://cdn.exa\nmple.com",
            // The same in the path, and what a reader follows or decodes there.
            "https://cdn.example.com/a;b",
            "https://cdn.example.com/a; script-src *",
            "https://cdn.example.com/a,b",
            "https://cdn.example.com/a b",
            "https://cdn.example.com/a%20b",
            "https://cdn.example.com/a%2Fb",
            "https://cdn.example.com/%2e%2e/b",
            "https://cdn.example.com/a/../b",
            "https://cdn.example.com/a/..",
            "https://cdn.example.com/..",
            "https://cdn.example.com/./a",
            "https://cdn.example.com/a/.",
            "https://cdn.example.com/*",
            "https://cdn.example.com/a/*",
            "https://cdn.example.com/a//b",
            "https://cdn.example.com//a",
            "https://cdn.example.com/http://evil.example",
            "https://cdn.example.com/https:evil.example",
            "https://cdn.example.com/a'b",
            "https://cdn.example.com/a\"b",
            "https://cdn.example.com/a\\b",
            "https://cdn.example.com\\@evil.example",
            "https:\\\\cdn.example.com",
            "https://cdn.example.com/b\u{fc}cher",
            "https://cdn.example.com/a+b",
            "https://cdn.example.com/a=b",
            "https://cdn.example.com/a&b",
            "https://cdn.example.com/a@b",
            "https://cdn.example.com/a:b",
            long_label.as_str(),
            long.as_str(),
        ] {
            assert!(
                picture_source(address).is_err(),
                "{address:?} was named as {:?}",
                picture_source(address)
            );
        }
        // And says why.
        assert!(picture_source("https://[::1]").unwrap_err().contains("IPv6"));
        assert!(
            picture_source("https://my_bucket.example.com")
                .unwrap_err()
                .contains("its host")
        );
        assert!(
            picture_source("https://cdn.example.com/a/../b")
                .unwrap_err()
                .contains("`..`")
        );
    }

    /// Addresses nobody chose: pieces that mean something to a reader of addresses or to a
    /// policy, put together at random. Whatever is named is made of what a source may be made
    /// of and of nothing else, names the host, port and path the address itself reads as, has
    /// its path in the address as it was typed, and is named the same again.
    #[test]
    fn whatever_is_named_for_a_made_up_address_is_what_the_address_reads_as() {
        const PIECES: [&str; 40] = [
            "https://",
            "http://",
            "HTTPS://",
            "https:",
            "ftp://",
            "cdn",
            "example",
            "com",
            "s3",
            "localhost",
            "127.0.0.1",
            "[::1]",
            ".",
            "..",
            "/",
            "//",
            "\\",
            "%2e",
            "%2F",
            "%",
            ":",
            "8443",
            "443",
            "@",
            "?",
            "#",
            ";",
            ",",
            " ",
            "\t",
            "\n",
            "'",
            "*",
            "_",
            "-",
            "~",
            "\u{e9}",
            "A",
            "b",
            "0",
        ];
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let mut named = 0;
        for _ in 0..300_000 {
            let mut address = String::from(PIECES[(next() % 3) as usize]);
            for _ in 0..next() % 9 {
                address.push_str(PIECES[(next() % PIECES.len() as u64) as usize]);
            }
            let Ok(source) = picture_source(&address) else {
                continue;
            };
            named += 1;
            assert!(
                source
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b':' | b'/' | b'_' | b'~' | b'-')),
                "{address:?} was named as {source:?}"
            );
            assert!(
                source.starts_with("https://") || source.starts_with("http://"),
                "{address:?}: {source}"
            );
            let (typed, written) = (url::Url::parse(&address).unwrap(), url::Url::parse(&source).unwrap());
            assert_eq!(
                (typed.scheme(), typed.host_str(), typed.port()),
                (written.scheme(), written.host_str(), written.port()),
                "{address:?} was named as {source:?}"
            );
            let folder = written.path().trim_end_matches('/');
            assert_eq!(
                typed.path().trim_end_matches('/'),
                folder,
                "{address:?} was named as {source:?}"
            );
            assert!(
                address.contains(folder),
                "{address:?} doesn't spell the path of {source:?}"
            );
            assert_eq!(picture_source(&source), Ok(source.clone()), "{address:?}");
        }
        assert!(
            named > 2_000,
            "only {named} made-up addresses were named: the pieces don't reach the code"
        );
    }

    /// A site named in the moment the first answer puts the policy together is in the policy,
    /// or its naming is refused: never taken and then in no policy that names no page's own.
    #[test]
    fn a_site_named_while_the_policy_is_put_together_is_in_it_or_is_refused() {
        for round in 0..400 {
            let admin = Admin::default();
            let start = std::sync::Barrier::new(9);
            let answers: Vec<(String, bool)> = std::thread::scope(|scope| {
                let naming: Vec<_> = (0..8)
                    .map(|number| {
                        let (admin, start) = (&admin, &start);
                        scope.spawn(move || {
                            let site = format!("https://site-{number}.example");
                            start.wait();
                            // Some name theirs a moment later, into the putting together.
                            for _ in 0..number * 40 {
                                std::hint::spin_loop();
                            }
                            let taken = admin.pictures_from(&site).is_ok();

                            (site, taken)
                        })
                    })
                    .collect();
                start.wait();
                for _ in 0..round % 7 * 40 {
                    std::hint::spin_loop();
                }
                admin.policy();

                naming.into_iter().map(|thread| thread.join().unwrap()).collect()
            });
            let policy = admin.policy().to_str().unwrap().to_owned();
            for (site, taken) in answers {
                assert_eq!(
                    policy.contains(&format!(" {site}")),
                    taken,
                    "round {round}: {site} was answered {taken}, and the policy is {policy}"
                );
            }
        }
    }

    #[test]
    fn the_policy_names_each_source_for_pictures_and_for_nothing_else() {
        let sources = BTreeSet::from([
            "https://cdn.example.com".to_owned(),
            "https://storage.example.com/my-bucket/".to_owned(),
        ]);
        assert_eq!(
            policy(&sources),
            "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: \
             https://cdn.example.com https://storage.example.com/my-bucket/; font-src 'self' data:; connect-src \
             'self'; object-src 'none'; base-uri 'self'; form-action 'self'; frame-ancestors 'none'"
        );
    }
}
