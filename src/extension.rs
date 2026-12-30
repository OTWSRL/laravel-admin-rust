//! Boxes and columns on another package's screens.
//!
//! What WordPress has `add_meta_box` and `manage_posts_columns` for. A package names the resource
//! it extends by its slug, keeps what it adds in a table of its own, and says what stands in its box
//! and its columns. The package whose screen it is doesn't know of it.
//!
//! ```ignore
//! struct Seo;
//!
//! impl Extension for Seo {
//!     fn id(&self) -> &str {
//!         "seo"
//!     }
//!
//!     fn title(&self) -> Option<&str> {
//!         Some("Search engines")
//!     }
//!
//!     async fn fields(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
//!         Ok(vec![
//!             Field::text("title", "Title").max(60).help("Left empty, it is the post's own."),
//!             Field::textarea("description", "Description").max(160),
//!         ])
//!     }
//!
//!     async fn load(&self, id: &str) -> laravel::Result<Values> {
//!         stored(id).await
//!     }
//!
//!     async fn save(&self, id: &str, values: &Values, _: &Person) -> laravel::Result<Result<(), Invalid>> {
//!         store(id, &values["title"], &values["description"]).await?;
//!
//!         Ok(Ok(()))
//!     }
//!
//!     fn columns(&self) -> Vec<Column> {
//!         vec![Column::new("title", "SEO title")]
//!     }
//!
//!     async fn cells(&self, _: &Request, ids: &[String]) -> laravel::Result<Cells> {
//!         let titles = titles_of(ids).await?;
//!
//!         Ok(titles.into_iter().map(|(id, title)| (id, Values::from([("title".to_owned(), title)]))).collect())
//!     }
//!
//!     async fn gone(&self, ids: &[String]) -> laravel::Result<()> {
//!         forget(ids).await
//!     }
//! }
//!
//! // In a provider's `register`, or the application's `with_services`:
//! app.admin().extend("posts", Seo);
//! ```
//!
//! What is typed into a box is saved in the entry's own transaction, or neither is: the resource
//! calls [`Boxes::save`] there. See [`Resource::extendable`](crate::Resource::extendable).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use laravel::db;
use laravel::prelude::*;
use laravel::validation::InvalidInput;
use serde::Serialize;
use tokio::time::{Instant, timeout_at};

use crate::access::Access;
use crate::behind::FOR_A_PACKAGE;
use crate::form::{
    Chooser, Chosen, clean, first_values, library_for, misshapen, no_such_file, not_of_the_library, unanswered,
    unreadable_choice,
};
use crate::http::local;
use crate::library::Library;
use crate::registry::Admin;
use crate::resource::{
    AnyResource, Attachment, Column, FORM, Field, FieldKind, Invalid, Place, Row, Values, fingerprint, is_key, shown,
};
use crate::section::{SHOW_TAKES, standing};
use crate::sign_in::{Pending, Person};

/// What the columns of an [`Extension`] show, for each record by its id: the text of each cell by the
/// key of its column. A record that isn't in it has empty cells.
pub type Cells = BTreeMap<String, Values>;

/// A box and columns that a package adds to a [resource](crate::Resource) of another. Register it with
/// [`Admin::extend`](crate::Admin::extend).
///
/// Everything has a default but the name: an extension with a [`title`](Self::title) has a box, one
/// with [`columns`](Self::columns) has columns, and one may have both.
///
/// # Not every record comes from a form
///
/// "+ Add New Category" on the post form, a script, an upload and an autosave that makes a draft send no
/// box, and records were there before the package was. So [`load`](Self::load) is asked for records that
/// [`save`](Self::save) was never called for, and answers with nothing then.
///
/// # What is kept with a record, and what isn't
///
/// The Trash changes nothing: what the package stored stays, and is there when the record is restored.
/// A record that is deleted for good takes it along: [`gone`](Self::gone). Revisions, autosaves and
/// previews hold the record's own words and no box's. The box says so, and so does the message of a
/// revision that was restored.
pub trait Extension: Send + Sync + 'static {
    /// The extension's name: lowercase letters, digits and `_`. Two that extend one resource have
    /// different ones. Its box and its columns are known by it, so no other package's, and none of the
    /// resource's own, is taken for them.
    fn id(&self) -> &str;

    /// The words over its box. `None`, the default: it has no box, only columns.
    fn title(&self) -> Option<&str> {
        None
    }

    /// Whether the box stands beside the form, as "Categories" does, on a screen laid out like
    /// WordPress's post screen. Otherwise it stands below, which is also where it goes on a screen that
    /// has no such side.
    fn at_side(&self) -> bool {
        false
    }

    /// A capability that seeing and filling in the box, and seeing the columns, takes beside what the
    /// resource asks. The package registers it with [`Admin::capability`](crate::Admin::capability).
    /// `None`, the default: whoever may edit a record may fill in its box, and whoever sees the list sees
    /// the columns.
    ///
    /// For whoever hasn't got it, the box isn't in the page, and a value sent for it is refused.
    fn capability(&self) -> Option<&str> {
        None
    }

    /// The fields of the box, on the form of the record `id`, or on the one that adds a record. With
    /// none there is no box on that form.
    ///
    /// They are what [a settings screen](crate::SettingsScreen) draws, but for a password: one line or
    /// several, an email address, a number, a drop-down, a tick box or several, a date. And a picture or a
    /// file of the library, [`Field::attachment`]: its value is the file's id, and the admin shows the file
    /// behind it. Whoever may not see the library has no such field. A field shows by another's choice with
    /// [`Field::when`]. Their names are the extension's own: it doesn't matter
    /// what the resource's fields are called.
    fn fields(&self, request: &Request, id: Option<&str>) -> impl Future<Output = laravel::Result<Vec<Field>>> + Send {
        let _ = (request, id);

        async { Ok(Vec::new()) }
    }

    /// What is stored for the record `id`, by field. A field that is left out holds what it starts with on a new
    /// record ([`Field::initial`]), so a record nothing is stored for shows what a new one would.
    ///
    /// Asked when the form is drawn, and twice when somebody changed something in the box: once to judge
    /// what was typed by it, and once inside the change, since somebody else may have
    /// saved the box meanwhile. It asks where the package writes: with `DB_READ_HOSTS`, the admin has the
    /// second one read there.
    fn load(&self, id: &str) -> impl Future<Output = laravel::Result<Values>> + Send {
        let _ = id;

        async { Ok(Values::new()) }
    }

    /// Stores what was typed into the box of the record `id`. `by` is whoever saved the form.
    ///
    /// It runs inside the transaction that changes the record, after the record is written, so its
    /// statements go to the default connection, and what they do is undone when anything after them
    /// fails. A database that ends a transaction to break a deadlock has it run again: send no mail and
    /// call no service from here.
    ///
    /// `values` passed the form's own checks: each has its field's type and length, no control
    /// characters, and one of the choices where there are some. Fields that were hidden by a choice
    /// or are disabled are not in it. A file of the library is one that this person may choose, or the one
    /// that is stored: that is handed on also for whoever has no such field. It is called for a box that
    /// was changed, and for the box of each record that is added from a form, changed or not.
    ///
    /// `Err(Invalid)` refuses the whole save: neither the record nor the box is stored, and the words stand
    /// at the field they name ([`Invalid::field`]), or under the box ([`Invalid::form`]). An error does the
    /// same, with words of the admin's and the error in the log. All boxes of a form have three seconds
    /// together.
    fn save(
        &self,
        id: &str,
        values: &Values,
        by: &Person,
    ) -> impl Future<Output = laravel::Result<Result<(), Invalid>>> + Send {
        let _ = (id, values, by);
        let whose = self.id().to_owned();

        async move {
            Err(laravel::Error::msg(format!(
                "the extension `{whose}` has a box and no `save`"
            )))
        }
    }

    /// Its columns, behind the resource's own. They show text, and don't sort the list.
    fn columns(&self) -> Vec<Column> {
        Vec::new()
    }

    /// What the columns show for the records `ids`: one page of the list, asked once. So it is one
    /// statement, `where post_id in (..)`, and never one for each row.
    ///
    /// All extensions of a list have five seconds together. The columns of one that fails or is late show
    /// "—", and the log says why. A list that is shown as a grid asks nothing.
    fn cells(&self, request: &Request, ids: &[String]) -> impl Future<Output = laravel::Result<Cells>> + Send {
        let _ = (request, ids);

        async { Ok(Cells::new()) }
    }

    /// Deletes what is stored for the records `ids`, which are being deleted for good: from the form or the
    /// list, or by a command. It runs inside the transaction that deletes them, for a thousand at a time
    /// at most. All extensions have three seconds together.
    ///
    /// Not every one of them has something stored. When it fails, nothing is deleted. To keep a record from
    /// being deleted, fail with words for whoever asked: `Err(Invalid::form("It is still on loan.").into())`.
    ///
    /// It is asked by a resource that is [extendable](crate::Resource::extendable). Users isn't, and a list that only has
    /// columns added to it may not be either. There, and for a record that something deletes past its package with a
    /// statement of its own, a foreign key of the package's table with `cascade_on_delete` does it, or a listener of the
    /// model's `Deleted` event.
    fn gone(&self, ids: &[String]) -> impl Future<Output = laravel::Result<()>> + Send {
        let _ = ids;

        async { Ok(()) }
    }
}

/// An [`Extension`] behind a pointer.
pub(crate) trait AnyExtension: Send + Sync {
    fn id(&self) -> &str;
    fn title(&self) -> Option<&str>;
    fn at_side(&self) -> bool;
    fn capability(&self) -> Option<&str>;
    fn fields<'a>(&'a self, request: &'a Request, id: Option<&'a str>) -> Pending<'a, Vec<Field>>;
    fn load<'a>(&'a self, id: &'a str) -> Pending<'a, Values>;
    fn save<'a>(&'a self, id: &'a str, values: &'a Values, by: &'a Person) -> Pending<'a, Result<(), Invalid>>;
    fn columns(&self) -> Vec<Column>;
    fn cells<'a>(&'a self, request: &'a Request, ids: &'a [String]) -> Pending<'a, Cells>;
    fn gone<'a>(&'a self, ids: &'a [String]) -> Pending<'a, ()>;
}

impl<E: Extension> AnyExtension for E {
    fn id(&self) -> &str {
        Extension::id(self)
    }

    fn title(&self) -> Option<&str> {
        Extension::title(self)
    }

    fn at_side(&self) -> bool {
        Extension::at_side(self)
    }

    fn capability(&self) -> Option<&str> {
        Extension::capability(self)
    }

    fn fields<'a>(&'a self, request: &'a Request, id: Option<&'a str>) -> Pending<'a, Vec<Field>> {
        Box::pin(Extension::fields(self, request, id))
    }

    fn load<'a>(&'a self, id: &'a str) -> Pending<'a, Values> {
        Box::pin(Extension::load(self, id))
    }

    fn save<'a>(&'a self, id: &'a str, values: &'a Values, by: &'a Person) -> Pending<'a, Result<(), Invalid>> {
        Box::pin(Extension::save(self, id, values, by))
    }

    fn columns(&self) -> Vec<Column> {
        Extension::columns(self)
    }

    fn cells<'a>(&'a self, request: &'a Request, ids: &'a [String]) -> Pending<'a, Cells> {
        Box::pin(Extension::cells(self, request, ids))
    }

    fn gone<'a>(&'a self, ids: &'a [String]) -> Pending<'a, ()> {
        Box::pin(Extension::gone(self, ids))
    }
}

/// An extension, and the slug of the resource it extends.
pub(crate) struct Extends {
    pub(crate) resource: String,
    pub(crate) with: Arc<dyn AnyExtension>,
}

/// What begins the name of a box among a form's values: no field of a resource's has a `-` in its name.
pub(crate) const BOX: &str = "box-";

/// What a cell shows whose extension didn't say.
const UNSAID: &str = "—";

/// How many records an extension is told of at once that are gone: fewer than any database takes in one statement.
const AT_ONCE: usize = 1_000;

/// How it is called where a person reads it.
fn name(extension: &dyn AnyExtension) -> &str {
    extension.title().unwrap_or_else(|| extension.id())
}

/// `“Search engines”`, `“Search engines” and “Prices”`.
fn quoted<'a>(names: impl IntoIterator<Item = &'a str>) -> String {
    let mut names: Vec<String> = names.into_iter().map(|name| format!("“{name}”")).collect();
    let Some(last) = names.pop() else {
        return String::new();
    };

    if names.is_empty() {
        last
    } else {
        format!("{} and {last}", names.join(", "))
    }
}

fn say(extension: &dyn AnyExtension, resource: &str, error: &laravel::Error, what: &str) {
    tracing::error!(
        extension = extension.id(),
        resource,
        error = format!("{error:#}"),
        "Admin: {what}"
    );
}

/// What `ask` answers, by `until`, with a panic in it as an error like any other.
async fn by<'a, T>(until: Instant, ask: impl FnOnce() -> Pending<'a, T>) -> laravel::Result<T> {
    timeout_at(until, standing(ask))
        .await
        .unwrap_or_else(|_| Err(laravel::Error::msg("it took too long")))
}

fn seconds(at_most: i64) -> Instant {
    Instant::now() + Duration::from_secs(at_most.unsigned_abs())
}

/// Whether `access` may see what `extension` adds.
async fn is_for(extension: &dyn AnyExtension, access: &Access) -> laravel::Result<bool> {
    match extension.capability() {
        Some(needed) => access.can(needed).await,
        None => Ok(true),
    }
}

/// What is wrong with the fields of a box, for the developer whose they are.
fn problem(fields: &[Field]) -> Option<String> {
    let mut keys = BTreeSet::new();
    for field in fields {
        let key = &field.key;
        if !is_key(key) {
            return Some(format!(
                "a field named `{key}`, but a field's name is lowercase letters, digits and `_`, starting with a letter"
            ));
        }
        if !keys.insert(key) {
            return Some(format!("two fields named `{key}`"));
        }
        if matches!(
            field.kind,
            FieldKind::Password | FieldKind::Lookup(_) | FieldKind::Tags(_) | FieldKind::RichText
        ) {
            return Some(format!("the field `{key}`, of a kind a box doesn't draw"));
        }
    }
    if let Some((field, value)) = unreadable_choice(fields) {
        return Some(format!(
            "the field `{}` with the choice `{value}`, but a tick box's value is not empty and has no comma or outer \
             space in it",
            field.key
        ));
    }
    let (field, asked) = unanswered(fields)?;

    Some(format!(
        "the field `{}`, which shows by the value of `{asked}`, but that is no drop-down or tick box that stands \
         before it",
        field.key
    ))
}

/// What the fields of a box hold: what is `stored`, and where nothing is what each starts with.
fn held(fields: &[Field], stored: Values) -> Values {
    let mut held = first_values(fields);
    held.extend(stored);

    shown(fields, &held)
}

/// The fields of the box `extension` has on the form of the record `id`, and what they hold there. `None` where it has
/// none.
async fn asked(
    extension: &dyn AnyExtension,
    request: &Request,
    id: Option<&str>,
    until: Instant,
) -> laravel::Result<Option<(Vec<Field>, Values)>> {
    let fields = by(until, || extension.fields(request, id)).await?;
    if let Some(problem) = problem(&fields) {
        return Err(laravel::Error::msg(format!("its box has {problem}")));
    }
    if fields.is_empty() {
        return Ok(None);
    }
    let stored = match id {
        Some(id) => by(until, || extension.load(id)).await?,
        None => Values::new(),
    };
    let held = held(&fields, stored);

    Ok(Some((fields, held)))
}

/// Whether any of `fields` takes a file of the admin's library.
fn take_files(fields: &[Field]) -> bool {
    fields.iter().any(|field| field.kind == FieldKind::Attachment)
}

/// The library that a box of `fields` chooses from, as `access` may see it. Nothing is asked for a box without a file.
async fn library_of(fields: &[Field], access: &Access) -> laravel::Result<Option<Library>> {
    if take_files(fields) {
        Library::of(access).await
    } else {
        Ok(None)
    }
}

/// What `held` says of the fields that aren't files. It is all that is said to whoever may not see the library: neither
/// the values nor the [fingerprint] of a form tell them which file is there, or that there is one.
fn without_files(fields: &[Field], held: &Values) -> Values {
    let files: BTreeSet<&String> = fields
        .iter()
        .filter(|field| field.kind == FieldKind::Attachment)
        .map(|field| &field.key)
        .collect();

    held.iter()
        .filter(|(key, _)| !files.contains(key))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect()
}

/// A box as the form's page is told of it: a field of the form that a file of its own draws.
#[derive(Serialize)]
pub(crate) struct Drawn {
    key: String,
    label: String,
    #[serde(rename = "type")]
    kind: &'static str,
    place: Place,
    #[serde(skip_serializing_if = "Option::is_none")]
    group: Option<String>,
    /// Where the page fetches the file that draws it from.
    src: String,
    /// None where the extension didn't say what is in it.
    fields: Vec<Field>,
    /// What the fields hold.
    first: Values,
    /// The library, for a box with a field that takes a file of it.
    #[serde(skip_serializing_if = "Option::is_none")]
    files: Option<Chooser>,
    /// Whether the form's earlier versions, autosaves and previews are without it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    apart: bool,
}

/// The boxes of a form.
#[derive(Default)]
pub(crate) struct OnForm {
    drawn: Vec<Drawn>,
    /// The fingerprint of what each held, behind that of the record.
    seen: String,
}

/// One field of a form as its page is told of it: the resource's own, or a package's box.
#[derive(Serialize)]
#[serde(untagged)]
pub(crate) enum Part {
    Field(Box<Field>),
    Box(Box<Drawn>),
}

impl Drawn {
    /// The files that its fields hold, by their ids.
    fn held_files(&self) -> impl Iterator<Item = &String> {
        self.fields
            .iter()
            .filter(|field| field.kind == FieldKind::Attachment)
            .filter_map(|field| self.first.get(&field.key))
            .filter(|id| !id.is_empty())
    }

    /// Has each of its fields show its file of `files`. One whose file is gone is empty, and is saved so once somebody
    /// changes something in the box.
    fn shows(&mut self, files: &BTreeMap<String, Attachment>) {
        for field in &mut self.fields {
            if field.kind != FieldKind::Attachment {
                continue;
            }
            let held = self.first.entry(field.key.clone()).or_default();
            field.attachment = files.get(held).cloned();
            if field.attachment.is_none() {
                held.clear();
            }
        }
    }
}

impl OnForm {
    /// Whether a box shows files of the library, or lets somebody choose one.
    pub(crate) fn show_files(&self) -> bool {
        self.drawn.iter().any(|drawn| drawn.files.is_some())
    }

    /// Has the boxes show the files they hold: the library is asked once, for the files of all of them. Where it can't
    /// answer, a box that holds one can't be shown.
    async fn show(&mut self, request: &Request, library: &Library, resource: &str, until: Instant) {
        let ids: Vec<String> = self.drawn.iter().flat_map(Drawn::held_files).cloned().collect();
        let files = if ids.is_empty() {
            Ok(BTreeMap::new())
        } else {
            by(until, || Box::pin(library.attachments(request, &ids))).await
        };
        match files {
            Ok(files) => self.drawn.iter_mut().for_each(|drawn| drawn.shows(&files)),
            Err(error) => {
                tracing::error!(
                    resource,
                    error = format!("{error:#}"),
                    "Admin: the library couldn't say which files the boxes on a form hold, and the form is answered with \
                     a line in the place of each that holds one"
                );
                for drawn in &mut self.drawn {
                    if drawn.held_files().next().is_some() {
                        drawn.fields.clear();
                        drawn.first.clear();
                        drawn.files = None;
                    } else {
                        drawn.shows(&BTreeMap::new());
                    }
                }
            }
        }
    }

    /// The form's fields with the boxes behind them, and a value for each box: empty, until somebody types into it.
    pub(crate) fn beside(self, fields: Vec<Field>, values: &mut Values) -> Vec<Part> {
        for drawn in &self.drawn {
            values.insert(drawn.key.clone(), String::new());
        }

        fields
            .into_iter()
            .map(|field| Part::Field(Box::new(field)))
            .chain(self.drawn.into_iter().map(|drawn| Part::Box(Box::new(drawn))))
            .collect()
    }

    /// What the form showed, for the save to say: the record's fingerprint `own`, and with it each box's.
    pub(crate) fn seen(&self, own: String) -> String {
        own + &self.seen
    }
}

/// The boxes on the form of the record `id`, or on the one that adds a record, for the person behind `access`. `own`
/// are the fields of the resource.
///
/// What an extension gets wrong costs the form its box and nothing more. All of them have five seconds together.
pub(crate) async fn on_form(
    request: &Request,
    access: &Access,
    resource: &dyn AnyResource,
    id: Option<&str>,
    own: &[Field],
) -> laravel::Result<OnForm> {
    let extensions = laravel::resolve::<Admin>().await?.extensions_of(resource.slug());
    let mut on_form = OnForm::default();
    if extensions.is_empty() {
        return Ok(on_form);
    }
    // Beside the form is where its own fields stand there, the first of them the box with the button that saves.
    let has_side =
        own.iter().any(|field| field.place == Place::Side) && own.iter().any(|field| field.place == Place::Title);
    let until = seconds(SHOW_TAKES);
    let mut library = None;
    for extension in &extensions {
        let extension = &**extension;
        let Some(title) = extension.title() else { continue };
        if !is_for(extension, access).await? {
            continue;
        }
        let (mut fields, mut first) = match asked(extension, request, id, until).await {
            Ok(Some(asked)) => asked,
            Ok(None) => continue,
            Err(error) => {
                say(
                    extension,
                    resource.slug(),
                    &error,
                    "a box couldn't be made, and the form is answered with a line in its place",
                );
                (Vec::new(), Values::new())
            }
        };
        let mut files = None;
        if take_files(&fields) {
            library = library_of(&fields, access).await?;
            if library.is_some() {
                files = library_for(request, &fields).await?;
            } else {
                first = without_files(&fields, &first);
                fields.retain(|field| field.kind != FieldKind::Attachment);
                if fields.is_empty() {
                    continue;
                }
            }
        }
        if id.is_some() && !fields.is_empty() {
            on_form.seen += &format!(".{}={}", extension.id(), fingerprint(&first));
        }
        let at_side = has_side && extension.at_side();
        on_form.drawn.push(Drawn {
            key: format!("{BOX}{}", extension.id()),
            label: title.to_owned(),
            kind: "box",
            place: if at_side { Place::Side } else { Place::Row },
            group: at_side.then(|| title.to_owned()),
            src: drawn_from(files.is_some()),
            fields,
            first,
            files,
            apart: resource.history().is_some(),
        });
    }
    if let Some(library) = library {
        on_form.show(request, &library, resource.slug(), until).await;
    }

    Ok(on_form)
}

/// Where the page fetches the file that draws a box from: one that knows how a file is chosen, or the smaller one that
/// doesn't. Which of them it is the page is told, so that a box without a file costs nothing for those that have one.
fn drawn_from(with_files: bool) -> String {
    let file = if with_files { "box-files.js" } else { "box.js" };

    local(&laravel::url::vendor_asset("admin", file)).to_owned()
}

/// The fingerprint of the record in what a form says it showed, and those of its boxes: what [`OnForm::seen`] put
/// together.
pub(crate) fn seen_apart(seen: &str) -> (&str, BTreeMap<&str, &str>) {
    let mut pieces = seen.split('.');
    let own = pieces.next().unwrap_or_default();

    (own, pieces.filter_map(|piece| piece.split_once('=')).collect())
}

/// Reads who is asking once more: [`Access::now`], for a user model that isn't named here.
pub(crate) type Again = Arc<dyn Fn() -> Pending<'static, Access> + Send + Sync>;

/// One box that is to be stored.
struct Filled {
    of: Arc<dyn AnyExtension>,
    values: Values,
    /// Whether somebody chose a file of the library in it.
    has_new_file: bool,
    /// On a record that is there: the fields of the box, and the fingerprint of what they held when the values were
    /// judged.
    judged_by: Option<(Vec<Field>, String)>,
}

struct Sent {
    resource: String,
    boxes: Vec<Filled>,
    by: Person,
    again: Again,
    /// Whether they were stored, by the last try there was.
    are_stored: AtomicBool,
}

/// What was typed into the boxes that other packages have on a form, for the resource that saves the form to have
/// stored with it: see [`Resource::extendable`](crate::Resource::extendable).
///
/// It is cheap to copy, and can go into the task a change is made in.
#[derive(Clone, Default)]
pub struct Boxes(Option<Arc<Sent>>);

/// The boxes' names, and none of what was typed.
impl fmt::Debug for Boxes {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_list()
            .entries(self.filled().iter().map(|filled| filled.of.id()))
            .finish()
    }
}

/// What a form's boxes were sent with, as far as it can be said before the record's own values are judged.
pub(crate) enum Read {
    /// The values of the boxes that are to be stored, and what is wrong with any.
    Judged(Boxes, Invalid),
    /// A box is no longer what the form showed. Nothing is to be saved.
    Stale,
}

/// Takes what was sent for boxes out of `values`, the values of a form, and judges it as the form's own are.
///
/// `showed` are the fingerprints of the boxes on the form it was typed into. Whoever calls this has asked who is
/// sending it, and has seen that they may save the record.
pub(crate) async fn read(
    request: &Request,
    (access, by_whom, again): (&Access, impl AsyncFnOnce() -> laravel::Result<Person>, Again),
    (resource, id): (&dyn AnyResource, Option<&str>),
    values: &mut BTreeMap<String, Option<String>>,
    showed: &BTreeMap<&str, &str>,
) -> laravel::Result<Read> {
    let sent: Vec<String> = values.keys().filter(|key| key.starts_with(BOX)).cloned().collect();
    if sent.is_empty() {
        return Ok(Read::Judged(Boxes::default(), Invalid::default()));
    }
    let extensions = laravel::resolve::<Admin>().await?.extensions_of(resource.slug());
    let until = seconds(SHOW_TAKES);
    let mut boxes = Vec::new();
    let mut chosen = Vec::new();
    let mut wrong = Invalid::default();
    for key in sent {
        let typed = values.remove(&key).flatten().filter(|typed| !typed.is_empty());
        if typed.is_none() && id.is_some() {
            continue;
        }
        let extension = extensions
            .iter()
            .find(|extension| extension.title().is_some() && key.strip_prefix(BOX) == Some(extension.id()));
        let Some(extension) = extension else {
            // Nobody's words are dropped without a word: the package is gone since the form was drawn.
            if typed.is_some() {
                wrong = wrong.with(misshapen());
            }
            continue;
        };
        if !is_for(&**extension, access).await? {
            if typed.is_some() {
                laravel::abort!(403);
            }
            continue;
        }
        let (fields, held) = match asked(&**extension, request, id, until).await {
            Ok(Some(asked)) => asked,
            Ok(None) => {
                if typed.is_some() {
                    wrong = wrong.with(misshapen());
                }
                continue;
            }
            Err(error) => {
                say(
                    &**extension,
                    resource.slug(),
                    &error,
                    "what was sent for a box couldn't be judged, and the box wasn't stored",
                );
                // Nobody typed into it: the record can be added without.
                if typed.is_some() {
                    wrong = wrong.and(FORM, Unkept::saved(&**extension).to_string());
                }
                continue;
            }
        };
        let sees_files = library_of(&fields, access).await?.is_some();
        // A form told them of the files only when they might see the library. Has that changed, the form has too.
        let shown = if sees_files || !take_files(&fields) {
            fingerprint(&held)
        } else {
            fingerprint(&without_files(&fields, &held))
        };
        if id.is_some() && showed.get(extension.id()).is_some_and(|showed| **showed != shown) {
            return Ok(Read::Stale);
        }
        let typed: BTreeMap<String, Option<String>> = match typed.as_deref().map(serde_json::from_str) {
            Some(Ok(typed)) => typed,
            Some(Err(_)) => {
                wrong = wrong.with(misshapen());
                continue;
            }
            None => held
                .iter()
                .map(|(key, value)| (key.clone(), Some(value.clone())))
                .collect(),
        };
        let is_new = id.is_none();
        match judged(&fields, typed, &held, (is_new, sees_files)) {
            Ok(values) => {
                let is_as_it_was = |(key, value): (&String, &String)| held.get(key) == Some(value);
                if is_new || !values.iter().all(is_as_it_was) {
                    let known = chosen.len();
                    chosen.extend(
                        files_chosen(&fields, &values, &held)
                            .map(|(field, file)| (extension, field.clone(), file.clone())),
                    );
                    boxes.push(Filled {
                        of: Arc::clone(extension),
                        values,
                        has_new_file: chosen.len() > known,
                        judged_by: (!is_new).then(|| (fields, fingerprint(&held))),
                    });
                }
            }
            Err(invalid) => wrong = wrong.with(at_the_box(extension.id(), invalid)),
        }
    }
    if !chosen.is_empty() {
        let files: Vec<Chosen<'_>> = chosen
            .iter()
            .map(|(extension, field, id)| Chosen {
                name: at(extension.id(), &field.key),
                field,
                id,
            })
            .collect();
        match by(until, || Box::pin(not_of_the_library(request, &files))).await {
            Ok(invalid) => wrong = wrong.with(invalid),
            Err(error) => {
                let what = "the library couldn't say whether a file may be chosen in a box, and the box wasn't stored";
                for (extension, ..) in &chosen {
                    say(&***extension, resource.slug(), &error, what);
                    wrong = wrong.and(FORM, Unkept::saved(&***extension).to_string());
                }
            }
        }
    }
    if boxes.is_empty() || !wrong.0.is_empty() {
        return Ok(Read::Judged(Boxes::default(), wrong));
    }

    Ok(Read::Judged(
        Boxes(Some(Arc::new(Sent {
            resource: resource.slug().to_owned(),
            boxes,
            by: by_whom().await?,
            again,
            are_stored: AtomicBool::new(false),
        }))),
        wrong,
    ))
}

/// The values of a box that were `typed`, judged by its `fields` as the form's own are. `held` is what the box holds.
///
/// A file that a request leaves out is the one that is there. So is every file for whoever may not see the library: their
/// form has no such field, and what they save beside it leaves the file where it is. An id that they send is refused, also
/// the one that is there: another answer to it would tell them which that is.
fn judged(
    fields: &[Field],
    mut typed: BTreeMap<String, Option<String>>,
    held: &Values,
    (is_new, sees_files): (bool, bool),
) -> Result<Values, Invalid> {
    let files = || fields.iter().filter(|field| field.kind == FieldKind::Attachment);
    let there = |field: &Field| held.get(&field.key).cloned().unwrap_or_default();
    let stored = (!is_new).then_some(held);
    if sees_files || !take_files(fields) {
        for field in files() {
            let sent = typed.entry(field.key.clone()).or_default();
            if sent.is_none() {
                *sent = Some(there(field));
            }
        }

        return clean(fields, typed, is_new, stored, false);
    }
    let mut sent = Values::new();
    for field in files() {
        let value = typed.remove(&field.key).flatten().unwrap_or_default();
        sent.insert(field.key.clone(), value.trim().to_owned());
    }
    // Nobody has to fill in a field that they don't have.
    let theirs: Vec<Field> = fields
        .iter()
        .cloned()
        .map(|mut field| {
            field.required &= field.kind != FieldKind::Attachment;
            field
        })
        .collect();
    let mut values = clean(&theirs, typed, is_new, stored, false)?;
    let mut invalid = Invalid::default();
    for field in files() {
        // It isn't among them where it is hidden by a choice, or disabled.
        let Some(value) = values.get_mut(&field.key) else {
            continue;
        };
        if sent[&field.key].is_empty() {
            *value = there(field);
        } else {
            invalid = invalid.and(&field.key, no_such_file(field));
        }
    }

    if invalid.0.is_empty() { Ok(values) } else { Err(invalid) }
}

/// The files among `values` that aren't the ones the box holds, each with its field: those that somebody chose.
fn files_chosen<'a>(
    fields: &'a [Field],
    values: &'a Values,
    held: &'a Values,
) -> impl Iterator<Item = (&'a Field, &'a String)> {
    fields
        .iter()
        .filter(|field| field.kind == FieldKind::Attachment)
        .filter_map(|field| Some((field, values.get(&field.key)?)))
        .filter(|(field, id)| !id.is_empty() && held.get(&field.key) != Some(*id))
}

/// The name that the field `key` in the box of `id` has in the whole form.
fn at(id: &str, key: &str) -> String {
    format!("{BOX}{id}-{key}")
}

/// What is wrong in the box of `id`, by the names its fields have in the whole form.
fn at_the_box(id: &str, Invalid(problems): Invalid) -> Invalid {
    Invalid(
        problems
            .into_iter()
            .map(|(key, problem)| {
                let key = if key == FORM {
                    format!("{BOX}{id}")
                } else {
                    at(id, &key)
                };

                (key, problem)
            })
            .collect(),
    )
}

/// An extension's own failure ended a change: what the person who asked for it is told. The log has said why.
#[derive(Debug)]
pub(crate) struct Unkept(String);

impl Unkept {
    fn saved(extension: &dyn AnyExtension) -> Self {
        Self(format!(
            "What stands in “{}” couldn't be saved, so nothing was saved. Try again in a minute.",
            name(extension)
        ))
    }

    fn deleted(extension: &dyn AnyExtension) -> Self {
        Self(format!(
            "Nothing was deleted: what “{}” keeps for it couldn't be deleted. Try again in a minute.",
            name(extension)
        ))
    }
}

impl fmt::Display for Unkept {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for Unkept {}

/// Whether the database says "not now", which whoever opened the change may answer by making it again: it broke a
/// deadlock, another change overtook it, or a wait or a statement was as long as a limit of the server's lets it be.
fn is_the_databases(error: &laravel::Error) -> bool {
    error
        .downcast_ref::<db::DatabaseError>()
        .and_then(db::DatabaseError::as_server_error)
        .is_some_and(|server| {
            matches!(
                server.kind,
                db::ErrorKind::Deadlock
                    | db::ErrorKind::SerializationFailure
                    | db::ErrorKind::Busy
                    | db::ErrorKind::Locked
            ) || matches!(server.mysql_errno, Some(1020 | 1205 | 1213 | 1969 | 3024))
                || matches!(server.code.as_deref(), Some("55P03" | "57014"))
        })
}

/// What an extension refused, when `error` says that it did.
pub(crate) fn refused(error: &laravel::Error) -> Option<Invalid> {
    let refused = error.downcast_ref::<InvalidInput>()?;

    Some(
        refused
            .errors()
            .iter()
            .fold(Invalid::default(), |all, (key, messages)| {
                all.and(key, messages.join(" "))
            }),
    )
}

/// An extension's `error` inside a change, as it ends the change: what the database or a missing right says, as it is,
/// and anything else as `told`, and in the log.
fn ends_with(
    extension: &dyn AnyExtension,
    resource: &str,
    error: laravel::Error,
    (told, what): (Unkept, &str),
) -> laravel::Error {
    if is_the_databases(&error) || error.status().as_u16() == 403 {
        return error;
    }
    say(extension, resource, &error, what);

    told.into()
}

impl Boxes {
    /// Hands them to the resource that is about to save the form.
    pub(crate) fn into_request(self, request: &mut Request) {
        if self.0.is_some() {
            request.extensions_mut().insert(self);
        }
    }

    /// What `request` was sent with for the boxes that other packages have on the form it saves. Nothing, for a
    /// request that sent none.
    #[must_use]
    pub fn of(request: &Request) -> Self {
        request.extension::<Self>().cloned().unwrap_or_default()
    }

    fn filled(&self) -> &[Filled] {
        self.0.as_ref().map_or(&[], |sent| &sent.boxes)
    }

    /// Has the packages store what was typed into their boxes for the record `id`.
    ///
    /// Call it inside the transaction that changes the record, as the last thing in it, on every way there is to its
    /// end. Without a box that was changed it does nothing and asks the database nothing.
    ///
    /// ```ignore
    /// let boxes = Boxes::of(request);
    /// access.made_within(5, async |_| {
    ///     // Held first: two saves of one printer stand in a row from here on.
    ///     let Some(printer) = held(id).await? else { return Ok(None) };
    ///     // Then who is asking, as they are now: the role may be gone since the request came in.
    ///     if !access.now::<User>().await?.can("manage_printers").await? {
    ///         laravel::abort!(403);
    ///     }
    ///     write(&printer, &values).await?;
    ///     boxes.save(id).await?;
    ///
    ///     Ok(Some(()))
    /// })
    /// ```
    ///
    /// # Errors
    ///
    /// Fails when a package refuses what was typed or can't store it, when somebody else saved the box meanwhile, or
    /// when the person lost a capability the box takes, or the library that they chose a file from. Hand the error on as
    /// it is: it ends the transaction, and the admin has the words for it.
    pub async fn save(&self, id: impl ToString) -> laravel::Result<()> {
        let Some(sent) = &self.0 else {
            return Ok(());
        };
        let id = id.to_string();
        sent.are_stored.store(false, Ordering::Release);
        let asks_again = |filled: &Filled| filled.of.capability().is_some() || filled.has_new_file;
        if sent.boxes.iter().any(asks_again) {
            let now = (sent.again)().await?;
            for filled in &sent.boxes {
                let may =
                    is_for(&*filled.of, &now).await? && (!filled.has_new_file || Library::of(&now).await?.is_some());
                if !may {
                    laravel::abort!(403);
                }
            }
        }
        let until = seconds(FOR_A_PACKAGE);
        for filled in &sent.boxes {
            let stored = async {
                if let Some((fields, judged_by)) = &filled.judged_by {
                    let stored = by(until, || filled.of.load(&id)).await?;
                    if fingerprint(&held(fields, stored)) != *judged_by {
                        return Err(Invalid::stale().into());
                    }
                }

                Ok(by(until, || filled.of.save(&id, &filled.values, &sent.by)).await??)
            };
            stored.await.map_err(|error: laravel::Error| match refused(&error) {
                Some(invalid) if invalid.is_stale() => error,
                Some(invalid) => at_the_box(filled.of.id(), invalid).into(),
                None => ends_with(
                    &*filled.of,
                    &sent.resource,
                    error,
                    (
                        Unkept::saved(&*filled.of),
                        "a box couldn't be stored, so neither it nor the record was saved",
                    ),
                ),
            })?;
        }
        sent.are_stored.store(true, Ordering::Release);

        Ok(())
    }

    /// Has the packages delete what they keep for the records `ids` of `resource`, which are being deleted for good.
    ///
    /// Call it inside the transaction that deletes them, wherever that is: behind a button, in a command or in a job.
    /// Where no package extends the resource it does nothing.
    ///
    /// ```ignore
    /// Post::query().filter(Post::id.is_in(ids.clone())).delete().await?;
    /// Boxes::gone("posts", &ids).await?;
    /// ```
    ///
    /// # Errors
    ///
    /// Fails when a package can't, which ends the transaction: nothing is deleted then. Hand it on as it is.
    pub async fn gone(resource: &str, ids: impl IntoIterator<Item = impl ToString>) -> laravel::Result<()> {
        let extensions = laravel::resolve::<Admin>().await?.extensions_of(resource);
        if extensions.is_empty() {
            return Ok(());
        }
        let ids: Vec<String> = ids.into_iter().map(|id| id.to_string()).collect();
        let until = seconds(FOR_A_PACKAGE);
        for extension in &extensions {
            for ids in ids.chunks(AT_ONCE) {
                by(until, || extension.gone(ids))
                    .await
                    .map_err(|error| match refused(&error) {
                        Some(Invalid(why)) => Unkept(why.into_values().collect::<Vec<_>>().join(" ")).into(),
                        None => ends_with(
                            &**extension,
                            resource,
                            error,
                            (
                                Unkept::deleted(&**extension),
                                "what an extension keeps for records couldn't be deleted, so they weren't either",
                            ),
                        ),
                    })?;
            }
        }

        Ok(())
    }

    /// Whether any package extends `resource`. For a deletion that doesn't know the ids of what it deletes, and would
    /// have to ask the database for them: where the answer is no, [`gone`](Self::gone) has nobody to tell.
    ///
    /// # Errors
    ///
    /// Fails in an application without the admin.
    pub async fn is_extended(resource: &str) -> laravel::Result<bool> {
        Ok(!laravel::resolve::<Admin>().await?.extensions_of(resource).is_empty())
    }

    /// What a person is told whose record was saved by a resource that promised to store the boxes and didn't, with a
    /// line in the log for whoever wrote it.
    pub(crate) fn left_out(&self) -> Option<String> {
        let sent = self
            .0
            .as_ref()
            .filter(|sent| !sent.are_stored.load(Ordering::Acquire))?;
        tracing::error!(
            resource = sent.resource,
            boxes = ?self,
            "Admin: a record was saved and what was typed into the boxes on its form wasn't: a resource that says it is \
             `extendable` calls `Boxes::of(request).save(id)` at the end of each change it makes in `create` and `update`"
        );

        Some(format!(
            "What stands in {} wasn't: this screen doesn't save it.",
            quoted(sent.boxes.iter().map(|filled| name(&*filled.of)))
        ))
    }
}

/// The words for whoever restored an earlier version of a record: its boxes are as they were.
pub(crate) async fn left_alone(access: &Access, resource: &str) -> laravel::Result<String> {
    let extensions = laravel::resolve::<Admin>().await?.extensions_of(resource);
    let mut titles = Vec::new();
    for extension in &extensions {
        if let Some(title) = extension.title()
            && is_for(&**extension, access).await?
        {
            titles.push(title);
        }
    }

    Ok(match titles.len() {
        0 => String::new(),
        1 => format!(" {} was left as it is.", quoted(titles)),
        _ => format!(" {} were left as they are.", quoted(titles)),
    })
}

/// The columns other packages add to the list of `resource`, for the person behind `access`, with what they show put
/// into `rows`.
pub(crate) async fn on_list(
    request: &Request,
    access: &Access,
    resource: &str,
    rows: &mut [Row],
) -> laravel::Result<Vec<Column>> {
    let extensions = laravel::resolve::<Admin>().await?.extensions_of(resource);
    let mut all = Vec::new();
    if extensions.is_empty() {
        return Ok(all);
    }
    let ids: Vec<String> = rows.iter().map(|row| row.id().to_owned()).collect();
    let until = seconds(SHOW_TAKES);
    for extension in &extensions {
        let columns = extension.columns();
        if columns.is_empty() || !is_for(&**extension, access).await? {
            continue;
        }
        let cells = if ids.is_empty() {
            Ok(Cells::new())
        } else {
            by(until, || extension.cells(request, &ids)).await
        };
        let mut cells = cells
            .inspect_err(|error| {
                say(
                    &**extension,
                    resource,
                    error,
                    "the columns of an extension couldn't be filled, and the list is shown without what is in them",
                );
            })
            .ok();
        for row in &mut *rows {
            let mut says = cells.as_mut().map(|cells| cells.remove(row.id()).unwrap_or_default());
            for column in &columns {
                let text = match &mut says {
                    Some(says) => says.remove(&column.key).unwrap_or_default(),
                    None => UNSAID.to_owned(),
                };
                row.also(in_list(&**extension, &column.key), text);
            }
        }
        all.extend(columns.into_iter().map(|column| Column {
            key: in_list(&**extension, &column.key),
            sortable: false,
            ..column
        }));
    }

    Ok(all)
}

/// The name a column of `extension` has in the list: none of the resource's own has a `-` in it.
fn in_list(extension: &dyn AnyExtension, key: &str) -> String {
    format!("{}-{key}", extension.id())
}

/// What is wrong with the extensions of an application, for its developer. `known` says whether a capability is
/// registered.
pub(crate) fn problems(
    all: &[Arc<Extends>],
    find: impl Fn(&str) -> Option<Arc<dyn AnyResource>>,
    known: impl Fn(&str) -> bool,
) -> Vec<String> {
    let mut problems = Vec::new();
    let mut names = BTreeSet::new();
    for one in all {
        let (extension, slug) = (&*one.with, one.resource.as_str());
        let id = extension.id();
        if !is_key(id) {
            problems.push(format!(
                "the extension `{id}` of `{slug}` needs a name of lowercase letters, digits and `_`, starting with a letter"
            ));
        }
        if !names.insert((slug, id)) {
            problems.push(format!("two extensions of `{slug}` are named `{id}`"));
        }
        if let Some(needed) = extension.capability().filter(|needed| !known(needed)) {
            problems.push(format!(
                "the extension `{id}` of `{slug}` asks for the capability `{needed}`, which isn't registered"
            ));
        }
        let columns = extension.columns();
        if columns.is_empty() && extension.title().is_none() {
            problems.push(format!(
                "the extension `{id}` of `{slug}` has neither a box nor a column"
            ));
        }
        let mut keys = BTreeSet::new();
        for Column { key, sortable, .. } in &columns {
            if !is_key(key) || !keys.insert(key) {
                problems.push(format!(
                    "the extension `{id}` of `{slug}` has a column named `{key}`, but its name must be lowercase letters, \
                     digits and `_`, starting with a letter, and no other column's"
                ));
            }
            if *sortable {
                problems.push(format!(
                    "the extension `{id}` of `{slug}` has a sortable column `{key}`, and a list is sorted only by its own"
                ));
            }
        }
        let Some(resource) = find(slug) else {
            tracing::warn!(
                extension = id,
                "Admin: an extension is for the resource `{slug}`, which isn't registered, so nothing of it is shown"
            );
            continue;
        };
        if extension.title().is_some() && !resource.extendable() {
            problems.push(if slug == "users" {
                format!(
                    "the extension `{id}` has a box for `users`, which takes none: what a package shows on a person's \
                     page is a section, `app.admin().section(..)`"
                )
            } else {
                format!(
                    "the extension `{id}` has a box for `{slug}`, whose package doesn't say that it saves other packages' \
                     boxes (`Resource::extendable`)"
                )
            });
        }
    }

    problems
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_form_showed_is_the_records_fingerprint_and_each_boxs() {
        let on_form = OnForm {
            drawn: Vec::new(),
            seen: ".seo=0a0b.price=0c0d".to_owned(),
        };

        assert_eq!(on_form.seen("ffee".to_owned()), "ffee.seo=0a0b.price=0c0d");
        assert_eq!(
            seen_apart("ffee.seo=0a0b.price=0c0d"),
            ("ffee", BTreeMap::from([("seo", "0a0b"), ("price", "0c0d")]))
        );
        assert_eq!(seen_apart("ffee"), ("ffee", BTreeMap::new()));
        assert_eq!(seen_apart(""), ("", BTreeMap::new()));
        assert_eq!(seen_apart("ffee.seo..=x"), ("ffee", BTreeMap::from([("", "x")])));
    }

    #[test]
    fn what_is_wrong_in_a_box_stands_at_its_field_and_what_is_wrong_with_it_under_it() {
        let wrong = Invalid::field("title", "Too long.").and(FORM, "Not today.");

        assert_eq!(
            at_the_box("seo", wrong).0,
            BTreeMap::from([
                ("box-seo".to_owned(), "Not today.".to_owned()),
                ("box-seo-title".to_owned(), "Too long.".to_owned()),
            ])
        );
    }

    #[test]
    fn boxes_are_named_as_a_sentence_names_them() {
        assert_eq!(quoted([]), "");
        assert_eq!(quoted(["A"]), "“A”");
        assert_eq!(quoted(["A", "B"]), "“A” and “B”");
        assert_eq!(quoted(["A", "B", "C"]), "“A”, “B” and “C”");
    }

    #[test]
    fn a_box_says_which_of_its_fields_it_cant_have() {
        let two = || Field::text("title", "Title");
        for (fields, says) in [
            (vec![Field::text("Title", "Title")], "named `Title`"),
            (vec![two(), two()], "two fields named `title`"),
            (vec![Field::password("key", "Key")], "`key`, of a kind"),
            (vec![Field::rich_text("body", "Body")], "`body`, of a kind"),
            (
                vec![two().when(crate::When::is("kind", "x"))],
                "shows by the value of `kind`",
            ),
        ] {
            let problem = problem(&fields).expect(says);
            assert!(problem.contains(says), "{problem}");
        }
        assert_eq!(problem(&[two(), Field::checkbox("hidden", "Hidden")]), None);
    }
}
