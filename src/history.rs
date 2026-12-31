//! A record's earlier versions, and what somebody typed into its form and hasn't saved.
//!
//! A resource that keeps either says so with [`Resource::history`](crate::Resource::history). The
//! admin then keeps the form of such a record once a minute while somebody types in it, says on
//! the edit screen what there is, shows two versions side by side, and restores one. What it
//! keeps where is the resource's: see [`History`].
//!
//! Every address here asks for the capability to edit, then for the record as the edit screen
//! does ([`Resource::find`](crate::Resource::find)), and for its history last: whoever may not
//! open the form of a record now reads nothing of what it once said.

use std::collections::BTreeSet;
use std::fmt;
use std::pin::Pin;
use std::time::Duration;

use laravel::auth::Auth;
use laravel::http::Json;
use laravel::inertia::{self, props};
use laravel::prelude::*;
use laravel::time::tz::TimeZone;
use laravel::time::{ToSpan, ZonedDateTime};
use serde::Serialize;
use tokio::time::timeout_at;

use crate::access::{Access, authorize};
use crate::config::time_zone;
use crate::confirm;
use crate::extension::left_alone;
use crate::form::{
    Cleaned, Problems, Put, Save, UNCONFIRMED, bounded, capitalised, clean_noting, contained, edit_address, fields_of,
    misshapen, put, record_path, unchecked, unfiltered,
};
use crate::html::blank;
use crate::http::{NOTICE, PAGE_TIME, local, settings};
use crate::list::{as_a_document, resource};
use crate::resource::{
    Action, AnyResource, Field, FieldKind, Invalid, KeptAsStored, Notice, Place, Values, fingerprint, is_key,
    seen_on_form, shown,
};
use crate::section::{Asks, SHOW_TAKES, standing};
use crate::user::AdminUser;

/// The most earlier versions the compare screen is sent at once. The older ones are a page away.
const LISTED: usize = 100;

/// The longest mark of an autosave that is handed on, in bytes.
const MAX_MARK: usize = 100;

/// For how long the draft a form became is known by the form's own name, in hours.
const KNOWN_FOR: i64 = 24;

/// The version in an address that is one's own autosave, and the one that is the record itself.
const AUTOSAVE: &str = "autosave";
const CURRENT: &str = "current";

/// The earlier versions of a resource's records, and what is kept of their forms while somebody
/// types: what a resource says of itself with [`Resource::history`](crate::Resource::history).
///
/// ```ignore
/// impl Resource for Signs {
///     fn history(&self) -> Option<&dyn AnyHistory> {
///         Some(self)
///     }
///     // …
/// }
///
/// impl History for Signs {
///     fn texts(&self) -> Vec<&str> {
///         vec!["title", "words"]
///     }
///     // …
/// }
/// ```
///
/// What each call is about is asked about before it is made: the person may edit the record `id`
/// now, by the resource's own capability and its own [`find`](crate::Resource::find). What is left
/// to the resource is where it keeps things, and two rules it can't be relieved of:
///
/// - **A version is asked for together with its record.** The ids come from an address, so read
///   "this version of this record" in one condition, and say in the [`Version`] which record the row
///   you read is of. The admin compares it with the address and answers "not found" where they
///   differ.
/// - **An autosave is one person's.** Keep one for each person and record, find it by both, and
///   say in the [`Version`] whose it is. The admin shows a person their own and nobody else's.
///
/// An autosave is kept beside the record and changes nothing of it. That is what lets it be made
/// of a record that is published, by a form that is an hour old, without a question.
pub trait History: Send + Sync {
    /// The keys of the form's fields whose words are kept: the title and the text of a record,
    /// not its status or its date. Fields of one line, of several and of formatted text can be;
    /// a form where another kind is named fails, with a line that says which.
    fn texts(&self) -> Vec<&str>;

    /// Whether the form is kept while somebody types in it: then [`autosave`](Self::autosave) and
    /// [`forget_autosave`](Self::forget_autosave) have to be there too. Without them the page says
    /// that nothing is kept, and the log what is missing.
    fn autosaves(&self) -> bool;

    /// What there is beside the record `id`, for its edit screen: how many earlier versions, and
    /// the mark of this person's own autosave where that is newer than the record. It is asked
    /// at every opening of the form, so ask your database once.
    ///
    /// It has five seconds. When it fails or takes longer, the edit screen stands without it and
    /// says so.
    fn kept(&self, request: &Request, id: &str) -> impl Future<Output = laravel::Result<KeptBeside>> + Send;

    /// The versions of the record `id` that can be compared, without their words: at most `limit`
    /// earlier ones, the newest first, and with `older_than` only those before the version of
    /// that id.
    fn versions(
        &self,
        request: &Request,
        id: &str,
        older_than: Option<&str>,
        limit: usize,
    ) -> impl Future<Output = laravel::Result<Versions>> + Send;

    /// One version of the record `id` with its words, or `None` when there is none such.
    fn version(
        &self,
        request: &Request,
        id: &str,
        which: Which<'_>,
    ) -> impl Future<Output = laravel::Result<Option<Version>>> + Send;

    /// Keeps `values`, the words of a form nobody has saved, and holds a value for each of
    /// [`texts`](Self::texts) that this person may change. They came through the same judging as a
    /// save's, but none has to be filled in; a form that leaves one of them out is refused, because
    /// what is kept takes the place of what was. A formatted text is read back where it was written,
    /// as at a save.
    ///
    /// With an `id` they are kept beside that record, for this person, in the place of what was kept
    /// for them before: [`Autosaved::beside`]. Words that are the record's own are not kept, and
    /// what was goes: [`Autosaved::same`]. `None` when there is no such record.
    ///
    /// With no `id` the form is one that adds a record, and some of it has words in it. They become a
    /// draft, a record the public is not shown: [`Autosaved::added`]. The form goes on with that record,
    /// so the person has to be able to edit it. A resource whose records are public from the start
    /// has no draft to make: it answers [`Invalid::form`], and the page shows its words.
    fn autosave(
        &self,
        request: &Request,
        id: Option<&str>,
        values: &Values,
    ) -> impl Future<Output = laravel::Result<Option<Result<Autosaved, Invalid>>>> + Send {
        let _ = (request, id, values);
        async { Err(laravel::Error::msg("`History::autosave` is not there")) }
    }

    /// Lets go of this person's autosave of the record `id`: they have saved. Only of the one with
    /// this `mark`: what another window of theirs kept meanwhile is not what was saved. It is called
    /// after the save, and only for a form that was kept.
    fn forget_autosave(
        &self,
        request: &Request,
        id: &str,
        mark: &str,
    ) -> impl Future<Output = laravel::Result<()>> + Send {
        let _ = (request, id, mark);
        async { Err(laravel::Error::msg("`History::forget_autosave` is not there")) }
    }
}

/// What there is beside a record: [`History::kept`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeptBeside {
    revisions: u64,
    autosave: Option<String>,
}

impl KeptBeside {
    /// This many earlier versions.
    #[must_use]
    pub fn revisions(count: u64) -> Self {
        Self {
            revisions: count,
            autosave: None,
        }
    }

    /// Adds an autosave of this person's that is newer than the record, by its mark. With `None` there is none.
    #[must_use]
    pub fn with_autosave(mut self, mark: Option<String>) -> Self {
        self.autosave = mark;
        self
    }
}

/// Which version is asked for: [`History::version`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Which<'a> {
    /// This person's own autosave.
    Autosave,
    /// The earlier version with this id. It comes from an address: nothing is known about it but
    /// its length.
    Revision(&'a str),
}

/// One version of a record.
#[derive(Clone)]
pub struct Version {
    id: String,
    record: String,
    whose: Option<String>,
    mark: String,
    by: Option<String>,
    at: Option<ZonedDateTime>,
    values: Values,
}

/// Which it is, and none of its words.
impl fmt::Debug for Version {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Version")
            .field("id", &self.id)
            .field("record", &self.record)
            .finish_non_exhaustive()
    }
}

impl Version {
    /// The earlier version `id` of the record `record`. Name the record the row says it is of, not
    /// the one that was asked for: the admin holds the one against the other.
    #[must_use]
    pub fn revision(id: impl ToString, record: impl ToString) -> Self {
        Self {
            id: id.to_string(),
            record: record.to_string(),
            whose: None,
            mark: String::new(),
            by: None,
            at: None,
            values: Values::new(),
        }
    }

    /// What the user with the key `whose` typed into the form of `record` and hasn't saved. `mark`
    /// is another at each autosave.
    #[must_use]
    pub fn autosave(record: impl ToString, whose: impl ToString, mark: impl Into<String>) -> Self {
        Self {
            whose: Some(whose.to_string()),
            mark: mark.into(),
            ..Self::revision(AUTOSAVE, record)
        }
    }

    /// The name of whoever wrote it. With `None` a dash stands in its place: they are gone, or it
    /// isn't known.
    #[must_use]
    pub fn by(mut self, name: Option<String>) -> Self {
        self.by = name;
        self
    }

    /// When it was written, in the time zone it is to be read in.
    #[must_use]
    pub fn at(mut self, at: ZonedDateTime) -> Self {
        self.at = Some(at);
        self
    }

    /// Its words, for [`History::version`]: a value for each of [`History::texts`].
    #[must_use]
    pub fn values(mut self, values: Values) -> Self {
        self.values = values;
        self
    }
}

/// The versions the compare screen offers: [`History::versions`].
#[derive(Debug, Clone, Default)]
pub struct Versions {
    by: Option<String>,
    at: Option<ZonedDateTime>,
    autosave: Option<Version>,
    earlier: Vec<Version>,
}

impl Versions {
    /// The record as it is now: the name of whoever wrote these words, and when.
    #[must_use]
    pub fn current(by: Option<String>, at: ZonedDateTime) -> Self {
        Self {
            by,
            at: Some(at),
            ..Self::default()
        }
    }

    /// This person's own autosave, when there is one.
    #[must_use]
    pub fn autosave(mut self, autosave: Option<Version>) -> Self {
        self.autosave = autosave;
        self
    }

    /// The earlier ones, the newest first.
    #[must_use]
    pub fn earlier(mut self, earlier: Vec<Version>) -> Self {
        self.earlier = earlier;
        self
    }
}

/// What became of a form that was kept without being saved: [`History::autosave`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Autosaved {
    id: Option<String>,
    mark: Option<String>,
}

impl Autosaved {
    /// It is kept beside the record, under this mark: another at each autosave.
    #[must_use]
    pub fn beside(mark: impl Into<String>) -> Self {
        Self {
            id: None,
            mark: Some(mark.into()),
        }
    }

    /// It says what the record says, and nothing is kept.
    #[must_use]
    pub fn same() -> Self {
        Self { id: None, mark: None }
    }

    /// It is the record `id` now, a new one.
    #[must_use]
    pub fn added(id: impl ToString) -> Self {
        Self {
            id: Some(id.to_string()),
            mark: None,
        }
    }
}

type Pending<'a, T> = Pin<Box<dyn Future<Output = laravel::Result<T>> + Send + 'a>>;

/// A [`History`] behind a pointer: what [`Resource::history`](crate::Resource::history) hands over.
/// Every [`History`] is one, so there is nothing to write for it.
pub trait AnyHistory: Send + Sync {
    #[doc(hidden)]
    fn texts(&self) -> Vec<&str>;
    #[doc(hidden)]
    fn autosaves(&self) -> bool;
    #[doc(hidden)]
    fn kept<'a>(&'a self, request: &'a Request, id: &'a str) -> Pending<'a, KeptBeside>;
    #[doc(hidden)]
    fn versions<'a>(
        &'a self,
        request: &'a Request,
        id: &'a str,
        older_than: Option<&'a str>,
        limit: usize,
    ) -> Pending<'a, Versions>;
    #[doc(hidden)]
    fn version<'a>(&'a self, request: &'a Request, id: &'a str, which: Which<'a>) -> Pending<'a, Option<Version>>;
    #[doc(hidden)]
    fn autosave<'a>(
        &'a self,
        request: &'a Request,
        id: Option<&'a str>,
        values: &'a Values,
    ) -> Pending<'a, Option<Result<Autosaved, Invalid>>>;
    #[doc(hidden)]
    fn forget_autosave<'a>(&'a self, request: &'a Request, id: &'a str, mark: &'a str) -> Pending<'a, ()>;
}

impl<H: History> AnyHistory for H {
    fn texts(&self) -> Vec<&str> {
        History::texts(self)
    }

    fn autosaves(&self) -> bool {
        History::autosaves(self)
    }

    fn kept<'a>(&'a self, request: &'a Request, id: &'a str) -> Pending<'a, KeptBeside> {
        Box::pin(History::kept(self, request, id))
    }

    fn versions<'a>(
        &'a self,
        request: &'a Request,
        id: &'a str,
        older_than: Option<&'a str>,
        limit: usize,
    ) -> Pending<'a, Versions> {
        Box::pin(History::versions(self, request, id, older_than, limit))
    }

    fn version<'a>(&'a self, request: &'a Request, id: &'a str, which: Which<'a>) -> Pending<'a, Option<Version>> {
        Box::pin(History::version(self, request, id, which))
    }

    fn autosave<'a>(
        &'a self,
        request: &'a Request,
        id: Option<&'a str>,
        values: &'a Values,
    ) -> Pending<'a, Option<Result<Autosaved, Invalid>>> {
        Box::pin(History::autosave(self, request, id, values))
    }

    fn forget_autosave<'a>(&'a self, request: &'a Request, id: &'a str, mark: &'a str) -> Pending<'a, ()> {
        Box::pin(History::forget_autosave(self, request, id, mark))
    }
}

/// What is wrong with the history `resource` says it has, for the application's start.
pub(crate) fn problem(resource: &dyn AnyResource) -> Option<String> {
    let history = resource.history()?;
    let slug = resource.slug();
    if !resource.editable() {
        return Some(format!(
            "the admin resource `{slug}` has a history and no edit screen to show it on"
        ));
    }
    if resource.asks() == Asks::EachTime {
        return Some(format!(
            "the admin resource `{slug}` has a history and asks for the password with each change, and neither an \
             autosave nor the button that restores a version can bring one: ask for it as typed lately"
        ));
    }
    let texts = history.texts();
    if texts.is_empty() {
        return Some(format!(
            "the admin resource `{slug}` has a history and names no field whose words are kept"
        ));
    }
    let mut known = BTreeSet::new();
    let odd = texts.into_iter().find(|key| !is_key(key) || !known.insert(*key))?;

    Some(format!(
        "the admin resource `{slug}` has a history that names the field `{odd}` twice, or by a name no field can have"
    ))
}

/// The fields of the form whose words `history` keeps, in the form's order. A field this person's
/// form doesn't have is not among them: what it holds is not theirs to read.
fn texts_of(slug: &str, history: &dyn AnyHistory, fields: &[Field]) -> laravel::Result<Vec<Field>> {
    let texts = history.texts();
    let kept: Vec<Field> = fields
        .iter()
        .filter(|field| texts.contains(&field.key.as_str()))
        .cloned()
        .collect();
    if let Some(other) = kept
        .iter()
        .find(|field| !matches!(field.kind, FieldKind::Text | FieldKind::Textarea | FieldKind::RichText))
    {
        return Err(laravel::Error::msg(format!(
            "the history of the admin resource `{slug}` names the field `{}`, and keeps the words of fields of one line, \
             of several lines and of formatted text and of no other",
            other.key
        )));
    }

    Ok(kept)
}

/// What the edit screen is told of a record's history.
#[derive(Serialize)]
pub(crate) struct Told {
    /// The fields whose words are kept while somebody types. None when they aren't.
    keeps: Vec<String>,
    /// How many earlier versions there are.
    #[serde(skip_serializing_if = "is_none")]
    revisions: u64,
    /// The mark of this person's autosave, when it is newer than the record.
    #[serde(skip_serializing_if = "Option::is_none")]
    autosave: Option<String>,
    /// What there is could not be read.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    unread: bool,
}

#[expect(clippy::trivially_copy_pass_by_ref, reason = "serde hands the field over so")]
fn is_none(count: &u64) -> bool {
    *count == 0
}

/// The keys of the fields a form is kept with, none where it isn't kept.
fn keeps(slug: &str, history: &dyn AnyHistory, fields: &[Field]) -> laravel::Result<Vec<String>> {
    if !history.autosaves() {
        return Ok(Vec::new());
    }

    Ok(texts_of(slug, history, fields)?
        .into_iter()
        .filter(|field| !field.disabled)
        .map(|field| field.key)
        .collect())
}

/// What the form of the record `id` is told of its history. `None` for a resource without one.
pub(crate) async fn told(
    resource: &dyn AnyResource,
    request: &Request,
    id: &str,
    fields: &[Field],
) -> laravel::Result<Option<Told>> {
    let Some(history) = resource.history() else {
        return Ok(None);
    };
    let keeps = keeps(resource.slug(), history, fields)?;
    let kept = match laravel::task::timeout(SHOW_TAKES.seconds(), standing(|| history.kept(request, id))).await {
        Ok(Ok(kept)) => Some(kept),
        Ok(Err(error)) => {
            tracing::error!(
                resource = resource.slug(),
                error = format!("{error:#}"),
                "Admin: a resource failed when it was asked what it keeps of a record, and the page is answered without it"
            );
            None
        }
        Err(_) => {
            tracing::error!(
                resource = resource.slug(),
                "Admin: a resource didn't say in {SHOW_TAKES} seconds what it keeps of a record, and the page is \
                 answered without it"
            );
            None
        }
    };
    let unread = kept.is_none();
    let KeptBeside { revisions, autosave } = kept.unwrap_or_default();

    Ok(Some(Told {
        keeps,
        revisions,
        autosave: autosave.filter(|mark| plain_mark(mark)),
        unread,
    }))
}

/// What the form that adds a record is told: which fields are kept while somebody types. `None` where
/// nothing is: the resource keeps no form, or this person couldn't open the record it would become.
pub(crate) async fn told_of_a_new_one(
    resource: &dyn AnyResource,
    access: &Access,
    fields: &[Field],
) -> laravel::Result<Option<Told>> {
    let Some(history) = resource.history().filter(|history| history.autosaves()) else {
        return Ok(None);
    };
    if !resource.editable() || !access.can(resource.capability(Action::Edit)).await? {
        return Ok(None);
    }

    Ok(Some(Told {
        keeps: keeps(resource.slug(), history, fields)?,
        revisions: 0,
        autosave: None,
        unread: false,
    }))
}

/// Whether `mark` can be the mark of an autosave: it is handed back by a browser.
fn plain_mark(mark: &str) -> bool {
    !mark.is_empty() && mark.len() <= MAX_MARK && mark.bytes().all(|byte| byte.is_ascii_graphic())
}

/// How long what follows a change may take.
const FOLLOWS: Duration = Duration::from_secs(3);

/// Does what follows a change that is made, and gives it up in time for whoever asked: they are told that it is made,
/// also where the table or the store that this needs doesn't answer.
async fn afterwards<T>(access: &Access, follows: impl Future<Output = laravel::Result<T>>) -> laravel::Result<T> {
    timeout_at(access.waits_until(FOLLOWS), follows)
        .await
        .map_err(|_| laravel::Error::msg("it was not through in the time there is for it"))?
}

/// Lets go of what was kept of a form that has now been saved. The record is saved by now, so a failure
/// here is a line in the log and nothing to the person: an autosave that is left is older than the
/// record, and is said to nobody.
pub(crate) async fn ended(
    resource: &dyn AnyResource,
    access: &Access,
    request: &Request,
    (id, mark): (&str, Option<&str>),
) {
    let (Some(history), Some(mark)) = (resource.history(), mark.filter(|mark| plain_mark(mark))) else {
        return;
    };
    if !history.autosaves() {
        return;
    }
    if let Err(error) = afterwards(access, standing(|| history.forget_autosave(request, id, mark))).await {
        tracing::error!(
            resource = resource.slug(),
            error = format!("{error:#}"),
            "Admin: a record was saved, and the autosave that was kept until then couldn't be let go of"
        );
    }
}

/// The compare screen of the record `id`, opened at `version`.
fn screen_of(slug: &str, id: &str, version: Option<&str>) -> String {
    let screen = settings().url(&format!("{}/revisions", record_path(slug, id)));
    match version {
        Some(version) => format!(
            "{screen}?{}",
            form_urlencoded::Serializer::new(String::new())
                .append_pair("revision", version)
                .finish()
        ),
        None => screen,
    }
}

/// How the compare screen is asked for.
#[laravel::query]
pub struct Shown {
    /// The version it opens at.
    revision: Option<String>,
    /// The version whose elders it shows.
    before: Option<String>,
}

/// One version, as the screen offers it.
#[derive(Serialize)]
struct Offered {
    id: String,
    by: Option<String>,
    /// When it was written, in seconds since 1970, and as it is read.
    at: Option<i64>,
    said: String,
}

/// A date as WordPress's compare screen says one.
fn said(at: Option<&ZonedDateTime>) -> String {
    at.map(|at| at.strftime("%-d %b %Y @ %H:%M").to_string())
        .unwrap_or_default()
}

impl Offered {
    fn of(id: &str, by: Option<String>, at: Option<&ZonedDateTime>) -> Self {
        Self {
            id: id.to_owned(),
            by,
            at: at.map(|at| at.timestamp().as_second()),
            said: said(at),
        }
    }
}

/// Whether `version` is what was asked for: of the record `id`, and for an autosave this person's own, or else
/// nobody's. Anything else is an answer to another question, and is told to nobody but the log.
fn is_asked_for(resource: &dyn AnyResource, access: &Access, id: &str, which: Which<'_>, version: &Version) -> bool {
    let theirs = match which {
        Which::Autosave => version.whose.as_deref() == Some(access.user_id()),
        Which::Revision(asked) => version.whose.is_none() && version.id == asked,
    };
    if version.record == id && theirs {
        return true;
    }
    tracing::error!(
        resource = resource.slug(),
        "Admin: a resource answered with a version of another record, or with another person's autosave, and nobody is \
         shown it"
    );

    false
}

/// The history of a resource whose records have one, once it is known that the person may use its edit
/// screens at all.
async fn gate<'a>(
    resource: &'a dyn AnyResource,
    request: &Request,
    id: &str,
) -> laravel::Result<(&'a dyn AnyHistory, Access)> {
    let access = authorize(request, resource.capability(Action::Edit)).await?;
    match resource.history() {
        Some(history) if resource.editable() && bounded(id) => Ok((history, access)),
        _ => laravel::abort!(404),
    }
}

/// `GET {admin}/{resource}/{id}/revisions`: the screen that shows two versions side by side.
pub async fn screen(
    Params((slug, id)): Params<(String, String)>,
    Query(asked): Query<Shown>,
    request: Request,
) -> laravel::Result<Response> {
    let resource = resource(&request, &slug).await?;
    let (history, access) = gate(&*resource, &request, &id).await?;
    if let Some(confirm) = confirm::needed(&*resource, &request, request.path()).await? {
        return Ok(confirm.into_response());
    }
    if let Some(document) = as_a_document(&request, &*resource).await? {
        return Ok(document);
    }
    let Some(found) = resource.find(&request, &id).await? else {
        laravel::abort!(404);
    };
    let fields = fields_of(&*resource, &request, Some(&id)).await?;
    let texts = texts_of(&slug, history, &fields)?;
    let before = asked.before.as_deref().filter(|before| bounded(before));
    let Versions {
        by,
        at,
        autosave,
        mut earlier,
    } = history.versions(&request, &id, before, LISTED + 1).await?;
    let more = earlier.len() > LISTED;
    earlier.truncate(LISTED);
    let older = earlier.last().filter(|_| more).map(|oldest| {
        let query = form_urlencoded::Serializer::new(String::new())
            .append_pair("before", &oldest.id)
            .finish();
        format!("{}?{query}", screen_of(&slug, &id, None))
    });
    // The oldest first, as they stand on the slider.
    let mut offered: Vec<Offered> = earlier
        .iter()
        .rev()
        .filter(|version| is_asked_for(&*resource, &access, &id, Which::Revision(&version.id), version))
        .map(|version| Offered::of(&version.id, version.by.clone(), version.at.as_ref()))
        .collect();
    offered.push(Offered::of(CURRENT, by, at.as_ref()));
    if let Some(autosave) = autosave.filter(|kept| is_asked_for(&*resource, &access, &id, Which::Autosave, kept)) {
        // Where it stands by its time: after the record, unless the record was saved since.
        let kept = Offered::of(AUTOSAVE, autosave.by.clone(), autosave.at.as_ref());
        let after = offered
            .iter()
            .rposition(|version| version.at <= kept.at)
            .map_or(0, |place| place + 1);
        offered.insert(after, kept);
    }
    let values = shown(&fields, &found);
    let heading = texts
        .iter()
        .find(|field| field.place == Place::Title)
        .or(texts.first())
        .and_then(|field| values.get(&field.key))
        .filter(|title| !title.trim().is_empty())
        .map_or("(no title)", String::as_str);

    Ok(inertia::render(
        "Panel",
        props! {
            src => local(&laravel::url::vendor_asset("admin", "revisions.js")).to_owned(),
            draw => "compare",
            title => format!("Compare Revisions of “{heading}”"),
            options => Compared {
                at: screen_of(&slug, &id, None),
                edit: edit_address(&slug, &id),
                texts: texts.iter().map(|field| (field.key.clone(), field.label.clone())).collect(),
                versions: offered,
                open: asked.revision.filter(|open| bounded(open)),
                older,
                newest: before.is_none(),
                seen: seen_on_form(&*resource, &fields, &found),
                restores: restorable(history, &texts),
            },
        },
    )
    .into_response())
}

/// What the compare screen is told. The words of the versions are asked for as they are looked at, so
/// that they are in no page a browser keeps.
#[derive(Serialize)]
struct Compared {
    /// The screen's own address: a version's words are asked for under it.
    at: String,
    edit: String,
    /// The fields whose words are compared, by key and label.
    texts: Vec<(String, String)>,
    /// The oldest first.
    versions: Vec<Offered>,
    open: Option<String>,
    /// Where the versions before the oldest of these are.
    older: Option<String>,
    /// Whether these are the newest there are.
    newest: bool,
    seen: String,
    restores: bool,
}

/// Whether a version can be put in the record's place by the person whose form has `texts`: only where each
/// of the fields it holds words for is theirs to change.
fn restorable(history: &dyn AnyHistory, texts: &[Field]) -> bool {
    texts.len() == history.texts().len() && texts.iter().all(|field| !field.disabled)
}

/// The words of one version, for the screen that compares it.
#[derive(Serialize)]
struct Words {
    values: Values,
    /// The fingerprint of the words, which the button that restores them sends back.
    mark: String,
}

/// The version an address names, when there is one and it is this person's to see.
async fn version_of(
    resource: &dyn AnyResource,
    history: &dyn AnyHistory,
    access: &Access,
    request: &Request,
    (id, version): (&str, &str),
) -> laravel::Result<Option<Version>> {
    let which = match version {
        AUTOSAVE => Which::Autosave,
        revision if bounded(revision) => Which::Revision(revision),
        _ => return Ok(None),
    };

    Ok(history
        .version(request, id, which)
        .await?
        .filter(|version| is_asked_for(resource, access, id, which, version)))
}

/// What this person typed into the form of the record `id` and hasn't saved, for a preview: the words they
/// kept under `mark`, or the ones they have kept since where those are newer than the record. `None` where there are
/// none such: they saved, and the record says it.
///
/// Whoever calls this has asked whether they may edit the record.
pub(crate) async fn typed(
    resource: &dyn AnyResource,
    access: &Access,
    request: &Request,
    id: &str,
    mark: &str,
) -> laravel::Result<Option<Values>> {
    let Some(history) = resource.history().filter(|history| history.autosaves()) else {
        return Ok(None);
    };
    let Some(kept) = version_of(resource, history, access, request, (id, AUTOSAVE)).await? else {
        return Ok(None);
    };
    if kept.mark != mark && history.kept(request, id).await?.autosave.as_ref() != Some(&kept.mark) {
        return Ok(None);
    }
    let texts = history.texts();

    Ok(Some(
        kept.values
            .into_iter()
            .filter(|(key, _)| texts.contains(&key.as_str()))
            .collect(),
    ))
}

/// Of `values`, the words of the fields `texts`, and nothing for one that isn't there.
fn words(texts: &[Field], values: &Values) -> Words {
    let values = shown(texts, values);

    Words {
        mark: fingerprint(&values),
        values,
    }
}

/// `GET {admin}/{resource}/{id}/revisions/{version}`: the words of one version, as JSON.
pub async fn version(
    Params((slug, id, version)): Params<(String, String, String)>,
    request: Request,
) -> laravel::Result<Response> {
    let resource = resource(&request, &slug).await?;
    let (history, access) = gate(&*resource, &request, &id).await?;
    if confirm::needed(&*resource, &request, &screen_of(&slug, &id, None))
        .await?
        .is_some()
    {
        return Ok(said_to_a_script(403, UNCONFIRMED));
    }
    let Some(found) = resource.find(&request, &id).await? else {
        laravel::abort!(404);
    };
    let fields = fields_of(&*resource, &request, Some(&id)).await?;
    let texts = texts_of(&slug, history, &fields)?;
    if version == CURRENT {
        return Ok(Json(words(&texts, &found)).into_response());
    }
    let Some(version) = version_of(&*resource, history, &access, &request, (&id, &version)).await? else {
        laravel::abort!(404);
    };

    Ok(Json(words(&texts, &version.values)).into_response())
}

/// What the button that restores a version sends: what the screen showed of the record and of the version.
#[laravel::input]
pub struct Restore {
    seen: Option<String>,
    mark: Option<String>,
}

/// Back to the compare screen, with word of why nothing was restored.
fn not_restored(request: &Request, back: String, why: impl Into<String>) -> laravel::Result<Response> {
    request.session()?.flash(NOTICE, Notice::error(why));

    Ok(Redirect::to(back).into_response())
}

/// `POST {admin}/{resource}/{id}/revisions/{version}/restore`: puts the words of a version in the record's
/// place. It is a save like any other, of the record's own values with those words over them.
pub async fn restore<U: AdminUser>(
    auth: Auth<U>,
    Params((slug, id, version)): Params<(String, String, String)>,
    mut request: Request,
) -> laravel::Result<Response> {
    let resource = resource(&request, &slug).await?;
    let (history, access) = gate(&*resource, &request, &id).await?;
    access.answers_within(PAGE_TIME);
    let back = screen_of(&slug, &id, Some(&version));
    if let Some(confirm) = confirm::needed(&*resource, &request, &screen_of(&slug, &id, None)).await? {
        return Ok(confirm.into_response());
    }
    let Some(found) = resource.find(&request, &id).await? else {
        laravel::abort!(404);
    };
    let noun = capitalised(resource.noun().0);
    let Ok(Restore {
        seen: Some(seen),
        mark: Some(mark),
    }) = request.parse::<Restore>()
    else {
        return not_restored(
            &request,
            back,
            "That form can't be read. Reload the page and try again.",
        );
    };
    let fields = fields_of(&*resource, &request, Some(&id)).await?;
    let texts = texts_of(&slug, history, &fields)?;
    if !restorable(history, &texts) {
        laravel::abort!(403);
    }
    let Some(version) = version_of(&*resource, history, &access, &request, (&id, &version)).await? else {
        return not_restored(
            &request,
            screen_of(&slug, &id, None),
            "That version isn't there any more.",
        );
    };
    let restored = words(&texts, &version.values);
    if restored.mark != mark {
        return not_restored(
            &request,
            back,
            "What you typed was kept again after this screen was opened, so nothing was restored. The screen shows it as \
             it is now.",
        );
    }
    let mut values = shown(&fields, &found);
    values.extend(restored.values);
    let sent = Save {
        values: Some(values.into_iter().map(|(key, value)| (key, Some(value))).collect()),
        seen: Some(seen),
        password: None,
        autosave: None,
    };
    match put(&auth, &*resource, &mut request, &id, (&fields, &found), sent).await? {
        Put::Done => {}
        Put::Gone => laravel::abort!(404),
        Put::Stale => {
            return not_restored(
                &request,
                back,
                format!(
                    "{noun} was changed after this screen was opened, so nothing was restored. The screen shows it as it \
                     is now: compare again."
                ),
            );
        }
        Put::Refused(Invalid(problems)) => {
            let why: Vec<String> = problems.into_values().filter(|problem| !problem.is_empty()).collect();
            return not_restored(&request, back, format!("Nothing was restored. {}", why.join(" ")));
        }
    }
    let when = said(version.at.as_ref());
    let what = if version.whose.is_some() {
        ended(&*resource, &access, &request, (&id, Some(&version.mark))).await;
        "autosave"
    } else {
        "revision"
    };
    request.session()?.flash(
        NOTICE,
        Notice::success(format!(
            "{noun} restored to {what} from {when}.{}",
            left_alone(&access, &slug).await?
        )),
    );

    Ok(Redirect::to(edit_address(&slug, &id)).into_response())
}

/// What a form that was kept is answered with.
#[derive(Serialize)]
struct Answer {
    /// The new record it became, for a form that adds one.
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<String>,
    /// The mark it is kept under. Without one it says what the record says.
    #[serde(skip_serializing_if = "Option::is_none")]
    mark: Option<String>,
    /// The time of day it was kept at, where the form's own dates are typed.
    at: String,
}

/// The time of day it is now in the zone the form's dates are typed in, or in the site's where it has none: `2:41 pm`.
fn time_of_day(fields: &[Field]) -> String {
    let typed_in = fields.iter().find_map(|field| field.zone.as_deref());
    let zone = typed_in
        .and_then(|name| TimeZone::get(name).ok())
        .unwrap_or_else(time_zone);

    laravel::now()
        .timestamp()
        .to_zoned_datetime(zone)
        .strftime("%-I:%M %P")
        .to_string()
}

fn said_to_a_script(status: u16, message: &str) -> Response {
    #[derive(Serialize)]
    struct Said<'a> {
        message: &'a str,
    }

    Json(Said { message }).into_response().with_status(status)
}

fn refused(invalid: Invalid) -> Response {
    Json(Problems::from(invalid)).into_response().with_status(422)
}

/// The fields a form is kept with. Nothing has to be filled in yet, and what is typed into a field is kept
/// whatever else on the form decides about its showing.
fn unfinished(slug: &str, history: &dyn AnyHistory, fields: &[Field]) -> laravel::Result<Vec<Field>> {
    Ok(texts_of(slug, history, fields)?
        .into_iter()
        .filter(|field| !field.disabled)
        .map(|field| Field {
            required: false,
            when: None,
            ..field
        })
        .collect())
}

/// Hands on what was typed, judged as a save's is. `record` is the one it was typed over, by its id.
async fn keep(
    resource: &dyn AnyResource,
    history: &dyn AnyHistory,
    request: &mut Request,
    record: Option<(&str, &Values)>,
    sent: Save,
) -> laravel::Result<Result<Answer, Response>> {
    let (id, found) = record.unzip();
    let form = fields_of(resource, request, id).await?;
    let fields = &unfinished(resource.slug(), history, &form)?[..];
    let sent = sent.values.unwrap_or_default();
    // What is kept takes the place of what was. A text that isn't there was not emptied by anybody.
    if fields.iter().any(|field| !sent.contains_key(&field.key)) {
        return Ok(Err(refused(misshapen())));
    }
    let unfiltered = unfiltered(request, fields).await?;
    let Cleaned { values, kept, written } = match clean_noting(fields, sent, id.is_none(), found, unfiltered) {
        Ok(cleaned) => cleaned,
        Err(invalid) => return Ok(Err(refused(invalid))),
    };
    if id.is_none() && values.values().all(|text| blank(text)) {
        return Ok(Err(refused(Invalid::form("There is nothing to keep yet."))));
    }
    if let Some(invalid) = unchecked(resource, &written) {
        return Ok(Err(refused(invalid)));
    }
    if !kept.is_empty() {
        request.extensions_mut().insert(KeptAsStored(kept));
    }

    match contained(standing(|| history.autosave(request, id, &values)).await)? {
        Ok(Some(Ok(Autosaved { id: new, mark })))
            if new.is_some() == id.is_none()
                && new.as_deref().is_none_or(bounded)
                && mark.as_deref().is_none_or(plain_mark) =>
        {
            Ok(Ok(Answer {
                id: new,
                mark,
                at: time_of_day(&form),
            }))
        }
        Ok(Some(Ok(_))) => Err(laravel::Error::msg(format!(
            "the admin resource `{}` kept a form and answered with a new record where one was edited, with none where \
             one was added, or with a mark that is not 1 to {MAX_MARK} visible ASCII characters",
            resource.slug()
        ))),
        Ok(None) => laravel::abort!(404),
        // The record isn't what it was a moment ago. The next autosave is judged by what it is by then.
        Ok(Some(Err(invalid))) | Err(invalid) if invalid.is_stale() => {
            Ok(Err(said_to_a_script(409, "The record was changed just now.")))
        }
        Ok(Some(Err(invalid))) | Err(invalid) => Ok(Err(refused(invalid))),
    }
}

/// What the page's script is told of a form that was handed on.
fn answered(kept: Result<Answer, Response>) -> Response {
    match kept {
        Ok(answer) => Json(answer).into_response(),
        Err(refusal) => refusal,
    }
}

/// `POST {admin}/{resource}/{id}/autosave`: keeps what was typed into a record's form, for whoever typed it.
pub async fn autosave(Params((slug, id)): Params<(String, String)>, mut request: Request) -> laravel::Result<Response> {
    let resource = resource(&request, &slug).await?;
    let (history, access) = gate(&*resource, &request, &id).await?;
    access.answers_within(PAGE_TIME);
    if !history.autosaves() {
        laravel::abort!(404);
    }
    if confirm::needed(&*resource, &request, &edit_address(&slug, &id))
        .await?
        .is_some()
    {
        return Ok(said_to_a_script(403, UNCONFIRMED));
    }
    let Some(found) = resource.find(&request, &id).await? else {
        laravel::abort!(404);
    };
    let Ok(sent) = request.parse::<Save>() else {
        return Ok(refused(misshapen()));
    };

    keep(&*resource, history, &mut request, Some((&id, &found)), sent)
        .await
        .map(answered)
}

/// What a form that adds a record sends to be kept: its values, and a name the page made up for this form.
#[laravel::input]
pub struct NewForm {
    form: Option<String>,
}

/// `POST {admin}/{resource}/autosave`: makes a draft of what was typed into the form that adds a record.
///
/// The page sends a name it made up for the form. When the answer is lost on its way, the form is sent again a
/// minute later: what it says by then is kept beside the draft it became, and there is no second one.
pub async fn autosave_new(Params(slug): Params<String>, mut request: Request) -> laravel::Result<Response> {
    let resource = resource(&request, &slug).await?;
    let access = authorize(&request, resource.capability(Action::Create)).await?;
    access.answers_within(PAGE_TIME);
    let Some(history) = resource.history().filter(|history| {
        history.autosaves() && resource.creatable() && resource.editable() && resource.uploads().is_none()
    }) else {
        laravel::abort!(404);
    };
    // The form goes on with the draft, on its edit screen.
    authorize(&request, resource.capability(Action::Edit)).await?;
    if confirm::needed(&*resource, &request, &settings().url(&format!("{slug}/new")))
        .await?
        .is_some()
    {
        return Ok(said_to_a_script(403, UNCONFIRMED));
    }
    let named = request.parse::<NewForm>().ok().and_then(|sent| sent.form);
    let (Some(form), Ok(sent)) = (named.filter(|form| is_name(form)), request.parse::<Save>()) else {
        return Ok(refused(misshapen()));
    };
    let known = format!("admin-autosave:{}:{slug}:{form}", access.user_id());
    if let Some(id) = laravel::cache::get::<String>(&known).await?
        && let Some(found) = resource.find(&request, &id).await?
    {
        let kept = keep(&*resource, history, &mut request, Some((&id, &found)), sent).await?;
        return Ok(answered(kept.map(|answer| Answer { id: Some(id), ..answer })));
    }
    let kept = keep(&*resource, history, &mut request, None, sent).await?;
    // The draft is there by now, whatever the cache store says: without its name a lost answer would
    // cost a second draft, and an error here would cost one for certain.
    if let Ok(Answer { id: Some(id), .. }) = &kept
        && let Err(error) = afterwards(&access, laravel::cache::put(&known, id, KNOWN_FOR.hours())).await
    {
        tracing::warn!(
            resource = resource.slug(),
            error = format!("{error:#}"),
            "Admin: the draft a form became couldn't be noted, and the form may become a second one if its page doesn't \
             hear of the first"
        );
    }

    Ok(answered(kept))
}

/// Whether `form` is a name as the page makes one up: 32 hexadecimal digits.
fn is_name(form: &str) -> bool {
    form.len() == 32 && form.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}
