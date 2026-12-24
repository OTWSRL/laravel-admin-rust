//! A resource's add and edit screens.
//!
//! What a form sends is read and checked here, by hand. The framework's own answer to invalid
//! input keeps what was typed in the session for the next page, and it would keep a password
//! that sits inside `values`. So nothing here returns the framework's validation error: every
//! problem goes back as messages only.

use std::collections::BTreeMap;

use std::time::Duration;

use http_body_util::Limited;
use laravel::http::middleware::LimitUploads;
use laravel::http::{HeaderMap, Middleware, Next, UploadedFile, header};
use laravel::inertia::{self, props};
use laravel::prelude::*;
use laravel::routing::Route;
use laravel::validation::{InvalidInput, Validate};
use laravel_http::axum::body::Body;
use serde::Serialize;
use subtle::ConstantTimeEq;

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};

use crate::access::{Access, authorize};
use crate::capability::UNFILTERED_HTML;
use crate::confirm;
use crate::html::{blank, filter_html};
use crate::http::{NOTICE, local, settings};
use crate::list::{as_a_document, blocks, pictures, resource};
use crate::registry::{Admin, Largest};
use crate::resource::{
    Action, AnyResource, BulkAction, FORM, Field, FieldKind, Invalid, MAX_ID, Notice, Seen, Uploads, Values,
    fingerprint, is_key, shown,
};
use crate::user::AdminUser;

/// What a form sends: its fields' values, by field key.
#[laravel::input]
pub struct Save {
    pub(crate) values: Option<BTreeMap<String, Option<String>>>,
    /// The fingerprint of the record the form showed, on an edit form.
    pub(crate) seen: Option<String>,
}

fn has_control(value: &str, allowed: &[char]) -> bool {
    value.chars().any(|c| c.is_control() && !allowed.contains(&c))
}

/// Characters that change the order text is read in: the embeddings, overrides and isolates of
/// bidirectional text. With one of them, text can be made to read as something it isn't, such as
/// a file's name with another ending.
///
/// Nothing here tries to tell apart two texts that look alike. Unicode has too many ways to make
/// them, and a name or a title is something people read, not something the admin goes by. What
/// it goes by is held to plain ASCII where it is typed: a role's name, an address to sign in by.
fn reorders(c: char) -> bool {
    matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// The line and paragraph separators, which break a line as a line feed does.
fn breaks_line(c: char) -> bool {
    matches!(c, '\u{2028}' | '\u{2029}')
}

/// The longest an email address may be, and the longest part before its `@`, in bytes.
const MAX_EMAIL: usize = 254;
const MAX_EMAIL_LOCAL: usize = 64;

/// Whether `value` is an email address the admin takes, in an email field and at sign-in:
/// `name@host.example` in plain ASCII. There is one rule, for every address, because whatever
/// takes an address onward (a sign-in, a mail program) reads it its own way, and a second, looser
/// rule would be the one that lets through what the first was written to stop.
///
/// Only what is known to be an address passes. The part before the `@` starts with a letter or
/// digit and is letters, digits, `_`, `+` and `-`, with dots only between them. The host is at
/// least two labels of letters, digits and inner hyphens, and ends in a name, not a number. An
/// address in another script is written in its ASCII form.
pub(crate) fn looks_like_email(value: &str) -> bool {
    let Some((local, domain)) = value.rsplit_once('@') else {
        return false;
    };
    let atom = |part: &str| {
        !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '+' | '-'))
    };
    let label = |part: &str| {
        !part.is_empty()
            && part.len() <= 63
            && !part.starts_with('-')
            && !part.ends_with('-')
            && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    };
    // A top-level name is never a number, and never one character.
    let top = domain.rsplit('.').next().unwrap_or_default();

    value.len() <= MAX_EMAIL
        && local.len() <= MAX_EMAIL_LOCAL
        // A leading `-` would read as an option to a mail program handed the address.
        && local.starts_with(|first: char| first.is_ascii_alphanumeric())
        && local.split('.').all(atom)
        && domain.split('.').count() >= 2
        && domain.split('.').all(label)
        && top.len() >= 2
        && top.chars().any(|c| c.is_ascii_alphabetic())
}

/// `value` as a date and time of day, `2026-12-22T14:30`, when it is one: a day the calendar
/// has and a minute the clock has. Seconds, which some browsers send, are dropped.
pub(crate) fn date_time(value: &str) -> Option<String> {
    let digits = |text: &str, length: usize| {
        (text.len() == length && text.bytes().all(|b| b.is_ascii_digit()))
            .then(|| text.parse::<u32>().ok())
            .flatten()
    };
    let (date, time) = value.split_once('T')?;
    let mut date = date.split('-');
    let (year, month, day) = (
        digits(date.next()?, 4)?,
        digits(date.next()?, 2)?,
        digits(date.next()?, 2)?,
    );
    let mut time = time.split(':');
    let (hour, minute) = (digits(time.next()?, 2)?, digits(time.next()?, 2)?);
    let second = time.next().map_or(Some(0), |second| digits(second, 2))?;
    if date.next().is_some() || time.next().is_some() {
        return None;
    }
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };
    // A year every supported database's date-and-time column holds.
    let real = (1000..=9999).contains(&year) && (1..=days).contains(&day) && hour < 24 && minute < 60 && second < 60;

    real.then(|| format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}"))
}

/// What is wrong with `value` as the field's value, if anything.
fn problem(field: &Field, value: &str, adding: bool) -> Option<String> {
    let label = &field.label;
    if value.is_empty() {
        // A password is asked for when adding. An edit screen leaves it empty to keep it.
        let needed = field.required && (adding || field.kind != FieldKind::Password);
        return needed.then(|| format!("{label} is required."));
    }
    if value.chars().count() > field.max {
        return Some(format!("{label} can be at most {} characters.", field.max));
    }
    match &field.kind {
        FieldKind::Textarea if has_control(value, &['\n', '\r', '\t']) => {
            Some(format!("{label} has characters that can't be used."))
        }
        // A password is hashed up to its first NUL by some hashers, and a line break in one
        // can't be typed at sign-in.
        FieldKind::Text | FieldKind::Email | FieldKind::Password if has_control(value, &[]) => {
            Some(format!("{label} has characters that can't be used."))
        }
        FieldKind::Text | FieldKind::Email if value.chars().any(breaks_line) => {
            Some(format!("{label} has characters that can't be used."))
        }
        FieldKind::Text | FieldKind::Textarea | FieldKind::Email if value.chars().any(reorders) => Some(format!(
            "{label} has characters that change the direction text is read in, which can't be used."
        )),
        FieldKind::DateTime if date_time(value).is_none() => Some(format!("Enter a date and a time for {label}.")),
        FieldKind::Email if !looks_like_email(value) => {
            Some("Enter an email address in plain letters and digits, such as name@example.com.".to_owned())
        }
        FieldKind::Select(options) if !options.iter().any(|(option, _)| option == value) => {
            Some(format!("Choose one of the options for {label}."))
        }
        // The id of a record of the library: what an id in an address may be, and no more is
        // known of it here.
        FieldKind::Attachment if !bounded(value) => Some(format!("Choose a file for {label} from the library.")),
        _ => None,
    }
}

/// A formatted text as it is handed on, or what is wrong with it.
///
/// `unfiltered` says whether the person saving holds `unfiltered_html`. Then the HTML is theirs
/// to write, scripts and styles included, and it is handed on as typed. Anyone else's goes
/// through [`filter_html`] first.
///
/// The length is asked of what was typed before anything reads it, and again of what the filter
/// wrote, which is what a column has to hold and can be longer: each link is written out with
/// its `rel`. Control characters are dropped for everyone: text pasted from a word processor
/// carries them, a database refuses some of them, and nothing is lost with them.
fn rich_text(field: &Field, typed: &str, unfiltered: bool) -> Result<String, String> {
    let label = &field.label;
    if typed.chars().count() > field.max {
        return Err(format!("{label} can be at most {} characters.", field.max));
    }
    let typed: String = typed
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\r' | '\t'))
        .collect();
    let written = if unfiltered { typed } else { filter_html(&typed) };
    if blank(&written) {
        return Ok(String::new());
    }
    if written.chars().count() > field.max {
        return Err(format!(
            "{label} is too long once its links and formatting are written out: at most {} characters of HTML.",
            field.max
        ));
    }

    Ok(written)
}

/// The values a resource is given: one for each of its fields and for nothing else, each within
/// its field's kind. Anything else that was sent is dropped.
///
/// `stored` is what the record holds now, when one is being edited. Text that is sent back as it
/// is stored is not judged again: a rule on what may be typed is for what is typed, and a record
/// from before the rule, or from outside the admin, must still be saveable when something else
/// on its form changes.
///
/// `unfiltered` is whether the person saving may write any HTML into a formatted text.
pub(crate) fn clean(
    fields: &[Field],
    mut sent: BTreeMap<String, Option<String>>,
    adding: bool,
    stored: Option<&Values>,
    unfiltered: bool,
) -> Result<Values, Invalid> {
    let mut values = Values::new();
    let mut invalid = Invalid::default();
    for field in fields {
        let typed = sent.remove(&field.key).flatten().unwrap_or_default();
        // A disabled field is shown, never read: whatever the browser sent for it is dropped.
        if field.disabled {
            values.insert(field.key.clone(), String::new());
            continue;
        }
        // Sent back as the record holds it, a formatted text is passed on untouched, like any
        // stored text: a save of something else on the form, by someone whose own HTML is
        // filtered, must not take the scripts out of a body someone else was trusted to write.
        // The framework trims what it reads, so the two are compared trimmed, and the record's
        // own is what goes on.
        if field.kind == FieldKind::RichText
            && let Some(held) = stored.and_then(|stored| stored.get(&field.key))
            && !held.trim().is_empty()
            && held.trim() == typed.trim()
        {
            values.insert(field.key.clone(), held.clone());
            continue;
        }
        let value = match field.kind {
            // A password is taken as typed: its spaces are part of it. The page sends it as a
            // JSON string, quotes and all, because the framework trims every other string it
            // reads and would trim this one too.
            FieldKind::Password if typed.is_empty() => typed,
            FieldKind::Password => match serde_json::from_str::<String>(&typed) {
                Ok(password) => password,
                Err(_) => {
                    invalid = invalid.and(&field.key, format!("{} can't be read. Type it again.", field.label));
                    String::new()
                }
            },
            FieldKind::Checkbox => {
                let ticked = matches!(typed.trim(), "1" | "true" | "on");
                if ticked { "1" } else { "" }.to_owned()
            }
            // What a rich-text field hands on that the record didn't already hold is HTML from
            // someone trusted to write any, or HTML the filter wrote.
            FieldKind::RichText => match rich_text(field, typed.trim(), unfiltered) {
                Ok(written) => written,
                Err(problem) => {
                    invalid = invalid.and(&field.key, problem);
                    values.insert(field.key.clone(), String::new());
                    continue;
                }
            },
            // One spelling of each minute, so that what is stored reads as what is shown.
            FieldKind::DateTime => date_time(typed.trim()).unwrap_or_else(|| typed.trim().to_owned()),
            _ => typed.trim().to_owned(),
        };
        let as_stored = !value.is_empty()
            && matches!(field.kind, FieldKind::Text | FieldKind::Textarea | FieldKind::Email)
            && stored.and_then(|stored| stored.get(&field.key)) == Some(&value);
        if !as_stored && let Some(problem) = problem(field, &value, adding) {
            invalid = invalid.and(&field.key, problem);
        }
        values.insert(field.key.clone(), value);
    }

    if invalid.0.is_empty() { Ok(values) } else { Err(invalid) }
}

/// What the form screen knows about its resource.
#[derive(Serialize)]
struct About<'a> {
    slug: &'a str,
    label: &'a str,
    noun: (&'a str, &'a str),
}

impl<'a> About<'a> {
    fn of(slug: &'a str, resource: &'a dyn AnyResource) -> Self {
        Self {
            slug,
            label: resource.label(),
            noun: resource.noun(),
        }
    }
}

/// `user` as a heading's word: `User`.
fn capitalised(noun: &str) -> String {
    let mut letters = noun.chars();
    letters
        .next()
        .map(|first| first.to_uppercase().chain(letters).collect())
        .unwrap_or_default()
}

/// Everything but letters, digits and `-`, `_`, `.`, `~` is encoded in a path segment.
const SEGMENT: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.').remove(b'~');

/// The address of a record's edit screen. The id is encoded as a path segment: encoded as a
/// form value, a space would come back as `+`, which is another id.
fn edit_address(slug: &str, id: &str) -> String {
    let id = utf8_percent_encode(id, SEGMENT);

    settings().url(&format!("{slug}/{id}/edit"))
}

/// A resource's fields, once their keys are known to be plain. A key is a name in the form's
/// data and in the page's own objects, where `__proto__` or `constructor` would name something
/// else.
/// Where the page loads the editor from, when the form has a field that needs it. The editor is
/// a file of its own, so that a screen without one never fetches it. Only the path and the hash
/// of its content are given: the host is whatever the request claimed.
fn editor_for(fields: &[Field]) -> Option<String> {
    fields
        .iter()
        .any(|field| field.kind == FieldKind::RichText)
        .then(|| local(&laravel::url::vendor_asset("admin", "editor.js")).to_owned())
}

/// What a form is told of the admin's library, when one of its fields can use it.
#[derive(Serialize)]
struct Library {
    /// Where the page fetches the chooser and the attachment field's own drawing from.
    src: String,
    /// The library's address inside the admin, when this person may see its list: where the
    /// chooser reads its rows from. Without it an attachment field is a preview and the editor
    /// has no "Add Media" button.
    #[serde(skip_serializing_if = "Option::is_none")]
    pick: Option<String>,
    /// What the library takes, when this person may add to it from the chooser.
    #[serde(skip_serializing_if = "Option::is_none")]
    uploads: Option<Uploads>,
}

/// Whether a form of these fields shows files of the admin's library: an attachment field
/// shows the file it holds, and a formatted text the pictures that were put into it, by this
/// person or by someone before them.
fn shows_library(fields: &[Field]) -> bool {
    fields
        .iter()
        .any(|field| matches!(field.kind, FieldKind::Attachment | FieldKind::RichText))
}

/// The admin's library, when the form of `resource` shows its files and the person asking may
/// be told where those are served from: the form has an attachment field or formatted text,
/// the library is another resource than the form's own, and the person may see the library's
/// list. Where the library's files are served from is something the library's own pages tell,
/// and they refuse everyone else, so a form tells nobody else either: for someone who may open
/// the form and may not see the library, the library is not asked, and the pictures of the
/// library in a text they open are not shown. Whether they may see it is answered from what
/// the request already knows of them.
async fn library_shown(
    request: &Request,
    resource: &dyn AnyResource,
    fields: &[Field],
) -> laravel::Result<Option<std::sync::Arc<dyn AnyResource>>> {
    if !shows_library(fields) {
        return Ok(None);
    }
    let admin = laravel::resolve::<Admin>().await?;
    let Some(library) = admin
        .library_slug()
        .and_then(|slug| admin.find(slug))
        .filter(|library| library.slug() != resource.slug())
    else {
        return Ok(None);
    };

    Ok(match Access::of(request) {
        Some(access) if access.can(library.capability(Action::List)).await? => Some(library),
        _ => None,
    })
}

/// The library as this form may use it: for a form with formatted text or an attachment field,
/// and for nobody who may not see the library's own list. What a person is offered here is
/// what the library's own routes would let them do: each of those asks again.
async fn library_for(request: &Request, fields: &[Field]) -> laravel::Result<Option<Library>> {
    let attaches = fields.iter().any(|field| field.kind == FieldKind::Attachment);
    let writes = fields.iter().any(|field| field.kind == FieldKind::RichText);
    if !attaches && !writes {
        return Ok(None);
    }
    let admin = laravel::resolve::<Admin>().await?;
    let named = admin.library_slug().and_then(|slug| Some((slug, admin.find(slug)?)));
    let mut library = Library {
        src: blocks(),
        pick: None,
        uploads: None,
    };
    if let (Some((slug, source)), Some(access)) = (named, Access::of(request))
        && source.grid()
        && access.can(source.capability(Action::List)).await?
    {
        library.pick = Some(settings().url(slug));
        if access.can(source.capability(Action::Create)).await? {
            library.uploads = source.uploads();
        }
    }

    // Formatted text alone needs the file only for the button: without a library, nothing.
    Ok((attaches || library.pick.is_some()).then_some(library))
}

/// The actions this person may run on the one record a form shows: those the resource offers
/// for a row alone.
async fn row_actions(resource: &dyn AnyResource, access: &Access) -> laravel::Result<Vec<BulkAction>> {
    let mut actions = Vec::new();
    for action in resource.bulk_actions().into_iter().filter(|action| action.row) {
        if access.can(resource.capability(Action::Bulk(&action.key))).await?
            && access.can(resource.capability(Action::List)).await?
        {
            actions.push(action);
        }
    }

    Ok(actions)
}

/// Whether the person asking may save any HTML they write into a formatted text: they hold
/// `unfiltered_html`, and the application hasn't switched that off for everyone. Asked only for
/// a form that has such a field, and answered from what the request already knows of them.
async fn unfiltered(request: &Request, fields: &[Field]) -> laravel::Result<bool> {
    if !fields.iter().any(|field| field.kind == FieldKind::RichText) || !settings().unfiltered_html {
        return Ok(false);
    }

    match Access::of(request) {
        Some(access) => access.can(UNFILTERED_HTML).await,
        None => Ok(false),
    }
}

async fn fields_of(resource: &dyn AnyResource, request: &Request, id: Option<&str>) -> laravel::Result<Vec<Field>> {
    let fields = resource.fields(request, id).await?;
    if let Some(field) = fields.iter().find(|field| !is_key(&field.key)) {
        return Err(laravel::Error::msg(format!(
            "the admin resource `{}` has a field named `{}`, but a field's name is lowercase letters, digits and `_`, \
             starting with a letter",
            resource.slug(),
            field.key
        )));
    }

    Ok(fields)
}

/// Sends the person back to the form with what was wrong, and nothing of what they typed.
pub(crate) fn refuse(form: String, invalid: &Invalid) -> Redirect {
    let mut errors = InvalidInput::new();
    for (key, message) in &invalid.0 {
        errors.add(key, message);
    }

    Redirect::to(form).with_errors(&errors)
}

pub(crate) fn misshapen() -> Invalid {
    Invalid::form("That form can't be read. Reload the page and try again.")
}

/// An id from the address is passed on only when it is short enough to be one.
/// Whether `id` can be a record's id in an address: of a bounded length, with no control
/// character, and not `.` or `..`, which an address reads as a step and not as a name.
pub(crate) fn bounded(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_ID && id != "." && id != ".." && !id.chars().any(char::is_control)
}

/// A resource's own failure may be the framework's validation error. Passed on, it would keep
/// what was typed in the session. It goes back as a message instead.
fn contained<T>(result: laravel::Result<T>) -> laravel::Result<Result<T, Invalid>> {
    match result {
        Ok(value) => Ok(Ok(value)),
        Err(error) => match error.downcast_ref::<InvalidInput>() {
            Some(invalid) => {
                let mut ours = Invalid::default();
                for (key, messages) in invalid.errors() {
                    ours = ours.and(key, messages.join(" "));
                }
                Ok(Err(ours))
            }
            None => Err(error),
        },
    }
}

/// `GET {admin}/{resource}/new`: the screen that adds a record.
pub async fn new(Params(slug): Params<String>, request: Request) -> laravel::Result<Response> {
    let resource = resource(&request, &slug).await?;
    let access = authorize(&request, resource.capability(Action::Create)).await?;
    // A resource that takes uploads adds its records there, not from a form.
    if let Some(uploads) = resource.uploads() {
        if let Some(confirm) = confirm::needed(&*resource, &request, request.path())? {
            return Ok(confirm.into_response());
        }
        if let Some(document) = as_a_document(&request, &*resource).await? {
            return Ok(document);
        }
        let lists = access.can(resource.capability(Action::List)).await?;
        let edits = resource.editable() && access.can(resource.capability(Action::Edit)).await?;

        let page = inertia::render(
            "Upload",
            props! {
                resource => About::of(&slug, &*resource),
                uploads => uploads,
                blocks => blocks(),
                lists => lists,
                edits => edits,
            },
        )
        .into_response();

        return pictures(page, &request, &*resource, None).await;
    }
    if !resource.creatable() {
        laravel::abort!(404);
    }
    if let Some(confirm) = confirm::needed(&*resource, &request, request.path())? {
        return Ok(confirm.into_response());
    }
    if let Some(document) = as_a_document(&request, &*resource).await? {
        return Ok(document);
    }
    let fields = fields_of(&*resource, &request, None).await?;
    // Only the fields say whether the form shows the library's files, so the library is asked
    // once they are known.
    let librarys = library_shown(&request, &*resource, &fields).await?;
    if let Some(library) = &librarys
        && let Some(document) = as_a_document(&request, &**library).await?
    {
        return Ok(document);
    }
    let values: Values = fields
        .iter()
        .map(|field| {
            let value = match field.kind {
                FieldKind::Password => String::new(),
                _ => field.initial.clone(),
            };
            (field.key.clone(), value)
        })
        .collect();

    let library = library_for(&request, &fields).await?;
    let page = inertia::render(
        "Edit",
        props! {
            resource => About::of(&slug, &*resource),
            editor => editor_for(&fields),
            unfiltered => unfiltered(&request, &fields).await?,
            library => library,
            fields => fields,
            values => values,
            id => None::<String>,
        },
    )
    .into_response();

    pictures(page, &request, &*resource, librarys.as_deref()).await
}

/// `POST {admin}/{resource}`: adds a record, then shows the list with what happened.
pub async fn create(Params(slug): Params<String>, request: Request) -> laravel::Result<Redirect> {
    let resource = resource(&request, &slug).await?;
    authorize(&request, resource.capability(Action::Create)).await?;
    if !resource.creatable() {
        laravel::abort!(404);
    }
    let form = settings().url(&format!("{slug}/new"));
    if let Some(confirm) = confirm::needed(&*resource, &request, &form)? {
        return Ok(confirm);
    }
    let Ok(sent) = request.parse::<Save>() else {
        return Ok(refuse(form, &misshapen()));
    };
    let fields = fields_of(&*resource, &request, None).await?;
    let unfiltered = unfiltered(&request, &fields).await?;
    let values = match clean(&fields, sent.values.unwrap_or_default(), true, None, unfiltered) {
        Ok(values) => values,
        Err(invalid) => return Ok(refuse(form, &invalid)),
    };
    let id = match contained(resource.create(&request, &values).await)? {
        Ok(Ok(id)) => id,
        Ok(Err(invalid)) | Err(invalid) => return Ok(refuse(form, &invalid)),
    };
    let added = format!("{} added.", capitalised(resource.noun().0));
    request.session()?.flash(NOTICE, Notice::success(added));
    // Back to the list for whoever may see it. Someone who may only add, or add and edit, goes
    // where they are let in, so the message has a page to show on.
    let access = authorize(&request, resource.capability(Action::Create)).await?;
    let next = if access.can(resource.capability(Action::List)).await? {
        settings().url(&slug)
    } else if resource.editable() && bounded(&id) && access.can(resource.capability(Action::Edit)).await? {
        edit_address(&slug, &id)
    } else {
        form
    };

    Ok(Redirect::to(next))
}

/// `GET {admin}/{resource}/{id}/edit`: the screen that edits a record.
pub async fn edit(Params((slug, id)): Params<(String, String)>, request: Request) -> laravel::Result<Response> {
    let resource = resource(&request, &slug).await?;
    let access = authorize(&request, resource.capability(Action::Edit)).await?;
    if !resource.editable() || !bounded(&id) {
        laravel::abort!(404);
    }
    if let Some(confirm) = confirm::needed(&*resource, &request, request.path())? {
        return Ok(confirm.into_response());
    }
    if let Some(document) = as_a_document(&request, &*resource).await? {
        return Ok(document);
    }
    let Some(found) = resource.find(&request, &id).await? else {
        laravel::abort!(404);
    };
    let fields = fields_of(&*resource, &request, Some(&id)).await?;
    // Only the fields say whether the form shows the library's files, and they are the fields
    // of a record that is there: so the library is asked once both are known.
    let librarys = library_shown(&request, &*resource, &fields).await?;
    if let Some(library) = &librarys
        && let Some(document) = as_a_document(&request, &**library).await?
    {
        return Ok(document);
    }
    // Only the resource's fields reach the browser, and never a password's value.
    let values = shown(&fields, &found);
    // What the form shows, for the save to say what it was looking at: made of the values
    // sent with it and of nothing the person isn't shown.
    let seen = fingerprint(&values);

    let library = library_for(&request, &fields).await?;
    let page = inertia::render(
        "Edit",
        props! {
            resource => About::of(&slug, &*resource),
            editor => editor_for(&fields),
            unfiltered => unfiltered(&request, &fields).await?,
            library => library,
            actions => row_actions(&*resource, &access).await?,
            fields => fields,
            values => values,
            id => Some(id),
            seen => seen,
        },
    )
    .into_response();

    pictures(page, &request, &*resource, librarys.as_deref()).await
}

/// Sends the person back to the form, drawn again from the record as it is now, with word that
/// nothing was saved.
pub(crate) fn changed_since(request: &Request, noun: &str, form: String) -> laravel::Result<Redirect> {
    request.session()?.flash(
        NOTICE,
        Notice::error(format!(
            "{noun} was changed after this form was opened, so nothing was saved. The form shows it as it is now: \
             make your change again."
        )),
    );

    Ok(Redirect::to(form))
}

/// `PUT {admin}/{resource}/{id}/edit`: saves a record, then shows its edit screen again.
pub async fn update(Params((slug, id)): Params<(String, String)>, mut request: Request) -> laravel::Result<Redirect> {
    let resource = resource(&request, &slug).await?;
    authorize(&request, resource.capability(Action::Edit)).await?;
    if !resource.editable() || !bounded(&id) {
        laravel::abort!(404);
    }
    if let Some(confirm) = confirm::needed(&*resource, &request, &edit_address(&slug, &id))? {
        return Ok(confirm);
    }
    // Whether the record is there, and this person's to edit, comes before anything is said
    // about the values.
    let Some(found) = resource.find(&request, &id).await? else {
        laravel::abort!(404);
    };
    let form = edit_address(&slug, &id);
    let Ok(sent) = request.parse::<Save>() else {
        return Ok(refuse(form, &misshapen()));
    };
    let noun = capitalised(resource.noun().0);
    let fields = fields_of(&*resource, &request, Some(&id)).await?;
    // A form drawn before someone else changed the record would save the record as it was.
    let seen = sent.seen.filter(|seen| !seen.is_empty());
    if seen
        .as_ref()
        .is_some_and(|seen| *seen != fingerprint(&shown(&fields, &found)))
    {
        return changed_since(&request, &noun, form);
    }
    let unfiltered = unfiltered(&request, &fields).await?;
    let values = match clean(
        &fields,
        sent.values.unwrap_or_default(),
        false,
        Some(&found),
        unfiltered,
    ) {
        Ok(values) => values,
        Err(invalid) => return Ok(refuse(form, &invalid)),
    };
    // Handed on, for a resource that looks again once it holds its own lock.
    if let Some(seen) = seen {
        request.extensions_mut().insert(Seen(seen));
    }
    match contained(resource.update(&request, &id, &values).await)? {
        Ok(Some(Ok(()))) => {}
        Ok(None) => laravel::abort!(404),
        Ok(Some(Err(invalid))) | Err(invalid) if invalid.is_stale() => return changed_since(&request, &noun, form),
        Ok(Some(Err(invalid))) | Err(invalid) => return Ok(refuse(form, &invalid)),
    }
    let updated = format!("{noun} updated.");
    request.session()?.flash(NOTICE, Notice::success(updated));

    Ok(Redirect::to(form))
}

/// What the upload screen sends: one file at a time, in a field named `file`.
#[derive(serde::Deserialize, Validate)]
#[validate(anyone)]
pub struct Sent {
    file: Option<UploadedFile>,
}

/// What an upload is answered with: the row of the record it became, or what was wrong.
#[derive(Serialize)]
struct Taken {
    #[serde(skip_serializing_if = "Option::is_none")]
    row: Option<crate::resource::Row>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

fn answer(status: u16, taken: Taken) -> Response {
    laravel::http::Json(taken).into_response().with_status(status)
}

fn refused(status: u16, message: impl Into<String>) -> Response {
    answer(
        status,
        Taken {
            row: None,
            error: Some(message.into()),
        },
    )
}

/// What an upload is told when it is longer than its resource takes, before any of it is read.
const TOO_LARGE: &str = "This upload is larger than the largest file taken here.";

/// What an upload is told at a screen that asks for the password again, when it was typed too
/// long ago.
const UNCONFIRMED: &str = "Type your password again first: reload the page and you are asked for it.";

/// What an upload is told when there is no place for it among the uploads on their way.
const BUSY: &str = "Too many uploads are on their way at the moment. Wait a moment and send this one again.";

/// How long an upload's handler may take, where a page's has the framework's thirty seconds:
/// an upload's body arrives inside that time.
pub(crate) const UPLOAD_TIME: Duration = Duration::from_secs(5 * 60);

/// What an address that takes files asks at its door, in front of the handler and so in front
/// of the body: the admin's own address for uploads ([`MayUpload`]) and a page of the
/// application's own made with [`takes_files`] ([`TakesFiles`]) ask it through the one function
/// below, so neither can ask less than the other.
struct Door<'a> {
    /// The capability a sender holds.
    capability: &'a str,
    /// How many bytes of a request are read here. `None` where no file is taken at all.
    room: Option<usize>,
    /// A screen that asks for the password again, with the address of its form.
    confirms: Option<(&'a dyn AnyResource, String)>,
}

impl Door<'_> {
    /// Authorised, then a place, then the body.
    ///
    /// The framework reads a request's body, files included, before a handler is called. So
    /// everything that can refuse is asked here, from the headers and the session, in this
    /// order: who is asking, whether a file is taken here, whether the length the request
    /// declares is already too long, whether the password was typed lately where it is asked
    /// for, and whether there is a place among the uploads on their way. Only then is the body
    /// handed on, held to this door's own room.
    ///
    /// Every refusal is answered at once, with none of the body asked for, and nothing waits
    /// for a body that is not taken: what waits has to be counted, and a refusal that waited
    /// was the one thing here that no count held. A browser that is still sending may not show
    /// an answer given this early, and reports a lost connection in its place. That is the
    /// page's to deal with, and it does: it sends the file again after an answer it was shown,
    /// and after a lost connection it tells the person to look whether the file is there.
    async fn open(self, request: Request, next: Next) -> laravel::Result<Response> {
        let access = authorize(&request, self.capability).await?;
        let Some(room) = self.room else {
            laravel::abort!(404);
        };
        // A length that is declared is believed when it is already too long. One that isn't
        // declared, or can't be read, is counted as the body is read.
        let declared = request
            .header(header::CONTENT_LENGTH)
            .and_then(|length| length.parse::<u64>().ok());
        if declared.is_some_and(|length| usize::try_from(length).map_or(true, |length| length > room)) {
            return Ok(refused(413, TOO_LARGE));
        }
        // A screen that asks for the password again takes no upload from someone who typed it
        // too long ago: said here, in front of the handler, and asked again by the handler, since
        // the time may run out while the body arrives.
        if let Some((resource, form)) = &self.confirms
            && confirm::needed(*resource, &request, form)?.is_some()
        {
            return Ok(refused(403, UNCONFIRMED));
        }
        // Counted at the door: a place among the uploads on their way is taken before any of
        // the body is kept, and whoever finds none is told to come back. The place is held here
        // until the request is over, however it ends, and goes with the request for whatever
        // keeps the file longer than that (`UploadPlace::of`).
        let places = settings().uploads_at_once().unwrap_or(1);
        let admin = laravel::resolve::<Admin>().await?;
        let Some(place) = admin.uploading().take(access.user_id(), places) else {
            return Ok(refused(429, BUSY).with_header(header::RETRY_AFTER, "1"));
        };
        let mut request = no_further_than(request, room);
        request.extensions_mut().insert(place.clone());
        let response = next.run(request).await;
        drop(place);

        Ok(response)
    }
}

/// Lets an upload's body be read only for someone who may add to the resource it is sent to,
/// and then only as far as that resource takes.
///
/// The framework reads a request's body, files included, before the route's handler is
/// called, and an upload's body is the largest a site takes. So who is asking is settled here,
/// in front of the handler ([`Door::open`]): a person without the capability, and an address
/// that names no resource that takes uploads, are refused with nothing of the body asked for.
///
/// One route serves every resource's uploads, and its limit is the largest any of them takes.
/// So the body is also held, here, to what this resource takes: a length declared over it is
/// refused at once, and a body is ended once more of it was asked for than that, so that the
/// reader stops there whatever another resource takes.
///
/// Which resource an upload is for is the router's answer, the route's own parameter. Nothing
/// here reads it out of the address, and without it there is no upload.
pub(crate) struct MayUpload;

impl Middleware for MayUpload {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        let Some(slug) = request.route("resource").map(str::to_owned) else {
            laravel::abort!(404);
        };
        let resource = resource(&request, &slug).await?;
        let door = Door {
            capability: resource.capability(Action::Create),
            room: resource.uploads().map(|uploads| Largest::room_for(uploads.max_bytes)),
            confirms: Some((&*resource, settings().url(&format!("{slug}/new")))),
        };

        door.open(request, next).await
    }
}

/// What stands in front of a page of the application's own that takes files: see
/// [`takes_files`].
pub(crate) struct TakesFiles {
    capability: String,
    room: usize,
}

impl Middleware for TakesFiles {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        let door = Door {
            capability: &self.capability,
            room: Some(self.room),
            confirms: None,
        };

        door.open(request, next).await
    }
}

/// Makes a route of the application's own, inside [`Admin::routes`](crate::Admin::routes),
/// one that takes files: forms of up to `megabytes`, from whoever holds `capability`.
///
/// ```ignore
/// app.admin().routes(|route| {
///     otwdesign_admin::takes_files(route.post("/reports/import", import), 5, "import_reports");
/// });
/// ```
///
/// No other address under the admin's path takes a form with a file in it: one sent anywhere
/// else is answered `415` from its headers. This one call does the three things such a page
/// needs, in front of the handler, since the framework has read a request's body by the time
/// a handler's first line runs:
///
/// - the route says how large a form it takes (the framework's `LimitUploads`);
/// - a form is read only for a signed-in person who holds `capability`, when a header of the
///   request proves where it comes from. Everyone else is refused with none of it written;
/// - a form on its way takes a place among the uploads on their way, the same count as at a
///   resource's upload address: two for one person, `ADMIN_UPLOADS_AT_ONCE` for a copy. One
///   that finds no place is answered `429` with `Retry-After: 1` at once, with none of it
///   read. The handler finds the place with [`UploadPlace::of`](crate::UploadPlace::of).
///
/// What the handler still does itself: by the time it runs the body has arrived, which took
/// as long as its sender made it take, so it asks who is sending once more, of the person as
/// they are then ([`Access::now`](crate::Access::now)), before it does anything with the file.
///
/// The route is returned, for whatever else it is to carry, such as a `Timeout` of its own.
pub fn takes_files(route: &mut Route, megabytes: usize, capability: impl Into<String>) -> &mut Route {
    let room = megabytes.saturating_mul(1024 * 1024);

    route
        .without_middleware::<NoFormsWithFiles>()
        .middleware(LimitUploads::bytes(room))
        .middleware(TakesFiles {
            capability: capability.into(),
            room,
        })
}

/// The request, with a body that ends in an error once more than `room` bytes of it were asked
/// for. The error is the one the framework's reader knows a body over its limit by, and
/// answers `413` for.
fn no_further_than(request: Request, room: usize) -> Request {
    let (parts, body) = request.into_http().into_parts();
    let body = Body::new(Limited::new(body, room));

    Request::from_http(laravel_http::axum::http::Request::from_parts(parts, body))
}

/// What a form with a file in it is told at an address that takes none.
const NO_FILES_HERE: &str = "This address takes no form with a file in it.";

/// Refuses a form with files in it at every address under the admin's path that was not made
/// to take files, from the request's headers alone and whoever sends it.
///
/// The framework writes such a form's files to this machine's temporary folder as it reads
/// them, for any handler that takes the request and before the handler's first line. A limit
/// on how much of one form is read bounds each form and not how many are on their way, and at
/// the sign-in anyone may send them. So an address that takes no file takes no such form: it
/// is answered `415` here, in front of the session and of everything else, with nothing of it
/// read and nothing stored for it.
///
/// A route that takes files says so in code, by taking this middleware off itself: the
/// admin's own upload route, and a page made with [`takes_files`]. The type is the crate's
/// own, so nothing else can.
pub(crate) struct NoFormsWithFiles;

impl Middleware for NoFormsWithFiles {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        // Whatever the method: the framework reads the body of any request whose handler takes
        // the request, one that only reads included, and no visit of a browser's carries a form.
        if says_multipart(request.headers()) {
            return Ok(refused(415, NO_FILES_HERE));
        }

        Ok(next.run(request).await)
    }
}

/// What a form with a file in it is told when it doesn't prove where it comes from.
const UNPROVEN: &str = "This form has a file in it and doesn't prove that it comes from this site. Reload the page and \
                        try again.";

/// Whether the request says, in any `Content-Type` header it carries, that its body is a form
/// with files in it.
///
/// The framework takes a body for such a form when the first of those headers, up to its `;`,
/// is `multipart/form-data` in any capitals. This takes it for one on less: the word
/// `multipart` anywhere in any of them, read as bytes, so that nothing the framework would
/// read as a form with files is read here as something else.
fn says_multipart(headers: &HeaderMap) -> bool {
    const WORD: &[u8] = b"multipart";

    headers.get_all(header::CONTENT_TYPE).iter().any(|kind| {
        kind.as_bytes()
            .windows(WORD.len())
            .any(|part| part.eq_ignore_ascii_case(WORD))
    })
}

/// Whether a header of the request proves that it comes from one of this site's own pages: a
/// browser's own word for it, or the session's token.
///
/// It is the framework's own check for a request that changes something, made of the
/// framework's own parts and asked of the headers alone. The browser's word is `Sec-Fetch-Site:
/// same-origin`, said once. The token is the one in `X-CSRF-TOKEN` when that header is filled,
/// and otherwise the one the admin's page sends in `X-XSRF-TOKEN`, which is the token's cookie
/// and is read as that cookie is. Either is compared with the session's own token, and a
/// session without a token proves nothing.
fn proves_origin(request: &Request) -> laravel::Result<bool> {
    let mut said = request.headers().get_all("sec-fetch-site").iter();
    if let (Some(site), None) = (said.next(), said.next())
        && site.as_bytes() == b"same-origin"
    {
        return Ok(true);
    }
    let Ok(session) = request.session() else {
        return Ok(false);
    };
    let sent = match request.header("x-csrf-token").filter(|token| !token.is_empty()) {
        Some(token) => Some(token.to_owned()),
        None => match request.header("x-xsrf-token") {
            Some(encrypted) => laravel_http::cookie::decrypt_value(XSRF_COOKIE, encrypted, request.encrypter()?),
            None => None,
        },
    };

    Ok(sent.is_some_and(|sent| is_token(&sent, &session.token())))
}

/// Whether `sent` is the session's token. They are compared whole, without telling where they
/// first differ, and a session that has no token has none to match.
fn is_token(sent: &str, sessions: &str) -> bool {
    !sessions.is_empty() && bool::from(sent.as_bytes().ct_eq(sessions.as_bytes()))
}

/// The cookie the framework keeps the session's token in for a page's script to send back.
const XSRF_COOKIE: &str = "XSRF-TOKEN";

/// Lets a form with a file in it through only when a header of the request proves that it
/// comes from one of this site's own pages, at every address under the admin's path and
/// whatever the request's method.
///
/// The framework writes such a form's files to this machine's temporary folder as it reads
/// them, and its own check for where a request comes from reads the whole form, to look for a
/// token among its fields, whenever no header carries a token it can read. That check runs in
/// front of everything that knows who is asking, so a stranger's files would be written, up to
/// the route's limit, before the stranger is refused. So the question is settled here, in
/// front of that check, from the headers alone, and the rule goes by what the reader reads, the
/// body's kind, and not by the address: a request this lets through is one the framework's
/// check lets through without reading the form to its end.
pub(crate) struct FormsWithFilesProveOrigin;

impl Middleware for FormsWithFilesProveOrigin {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        // Whatever the method: the framework reads the body of any request whose handler takes
        // the request, one that only reads included, and no visit of a browser's carries a form.
        if says_multipart(request.headers()) && !proves_origin(&request)? {
            return Ok(refused(403, UNPROVEN));
        }

        Ok(next.run(request).await)
    }
}

/// `POST {admin}/{resource}/upload`: takes one file, and answers as JSON with the row of the
/// record it became or with what was wrong. [`MayUpload`] has already let the person in.
///
/// By the time this runs the body has arrived, and that took as long as its sender made it
/// take. So who is asking is asked again here, of the person as they are now, before the
/// resource is handed anything.
pub async fn upload<U: AdminUser>(Params(slug): Params<String>, request: Request) -> laravel::Result<Response> {
    let resource = resource(&request, &slug).await?;
    let Some(arrived) = Access::of(&request) else {
        laravel::abort!(403);
    };
    if !arrived
        .now::<U>()
        .await?
        .can(resource.capability(Action::Create))
        .await?
    {
        laravel::abort!(403);
    }
    let Some(uploads) = resource.uploads() else {
        laravel::abort!(404);
    };
    if confirm::needed(&*resource, &request, &settings().url(&format!("{slug}/new")))?.is_some() {
        return Ok(refused(403, UNCONFIRMED));
    }
    let file = match request.validate::<Sent>().await {
        Ok(Sent { file: Some(file) }) => file,
        _ => return Ok(refused(422, "No file was sent.")),
    };
    // The route reads room for the form around the file, so the file itself is measured here.
    if file.size() > uploads.max_bytes {
        return Ok(refused(
            413,
            format!(
                "{} is larger than the largest file taken here.",
                shown_name(file.client_name())
            ),
        ));
    }
    Ok(match contained(resource.upload(&request, &file).await)? {
        Ok(Ok(row)) => answer(
            201,
            Taken {
                row: Some(row),
                error: None,
            },
        ),
        Ok(Err(invalid)) | Err(invalid) => {
            let said = invalid.0.get(FORM).or_else(|| invalid.0.values().next()).cloned();
            refused(422, said.unwrap_or_else(|| "That file can't be taken.".to_owned()))
        }
    })
}

/// A file's name as a message may say it: short, and with nothing in it that isn't printed.
fn shown_name(name: &str) -> String {
    let plain: String = name.chars().filter(|c| !c.is_control()).take(80).collect();

    if plain.is_empty() {
        "That file".to_owned()
    } else {
        plain
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sent<const N: usize>(pairs: [(&str, &str); N]) -> BTreeMap<String, Option<String>> {
        pairs
            .into_iter()
            .map(|(key, value)| (key.to_owned(), Some(value.to_owned())))
            .collect()
    }

    fn fields() -> Vec<Field> {
        vec![
            Field::text("name", "Name").required().max(10),
            Field::email("email", "Email").required(),
            Field::password("password", "Password"),
            Field::textarea("bio", "Bio"),
            Field::select("plan", "Plan", [("free", "Free"), ("pro", "Pro")]),
            Field::checkbox("active", "Active"),
        ]
    }

    fn problems(pairs: &[(&str, &str)], adding: bool) -> Vec<String> {
        let sent = pairs
            .iter()
            .map(|(key, value)| ((*key).to_owned(), Some((*value).to_owned())))
            .collect();
        match clean(&fields(), sent, adding, None, false) {
            Ok(_) => Vec::new(),
            Err(invalid) => invalid.0.into_keys().collect(),
        }
    }

    #[test]
    fn a_form_with_files_names_itself_in_any_content_type_header_and_any_capitals() {
        let named = |kinds: &[&[u8]]| {
            let mut headers = HeaderMap::new();
            for kind in kinds {
                headers.append(
                    header::CONTENT_TYPE,
                    laravel::http::HeaderValue::from_bytes(kind).unwrap(),
                );
            }
            says_multipart(&headers)
        };

        for form in [
            &[b"multipart/form-data; boundary=x".as_slice()][..],
            &[b"Multipart/Form-Data"],
            &[b"MULTIPART/MIXED; boundary=x"],
            &[b" \tmultipart/form-data"],
            &[b"text/plain", b"multipart/form-data; boundary=x"],
            &[b"multipart/form-data; boundary=x", b"text/plain"],
            &[b"text/plain, multipart/form-data; boundary=x"],
            &[b"application/json; x=multipart"],
            &[b"multipart/form-data; boundary=\xff"],
            &[b"\xffmultipart"],
        ] {
            assert!(named(form), "{form:?}");
        }
        for other in [
            &[][..],
            &[b"".as_slice()],
            &[b"application/json"],
            &[b"application/x-www-form-urlencoded"],
            &[b"multi part/form-data"],
            &[b"multipar"],
            &[b"text/plain", b"application/json"],
        ] {
            assert!(!named(other), "{other:?}");
        }
    }

    #[test]
    fn a_token_is_the_sessions_whole_and_a_session_without_one_matches_nothing() {
        assert!(is_token("abc", "abc"));
        for (sent, sessions) in [
            ("", ""),
            ("abc", ""),
            ("", "abc"),
            ("ab", "abc"),
            ("abcd", "abc"),
            ("abd", "abc"),
        ] {
            assert!(!is_token(sent, sessions), "{sent:?} against {sessions:?}");
        }
    }

    #[test]
    fn a_resource_gets_a_value_for_each_of_its_fields_and_nothing_else() {
        let values = clean(
            &fields(),
            sent([
                ("name", "  Ada  "),
                ("email", "ada@example.test"),
                // As the page sends it: a JSON string, so that nothing trims it on the way.
                ("password", "\"  spaces kept  \""),
                ("is_admin", "1"),
                ("id", "1"),
            ]),
            true,
            None,
            false,
        )
        .unwrap();

        assert_eq!(
            values.keys().collect::<Vec<_>>(),
            ["active", "bio", "email", "name", "password", "plan"]
        );
        assert_eq!(values["name"], "Ada");
        assert_eq!(values["password"], "  spaces kept  ");
        assert_eq!(values["active"], "");
    }

    #[test]
    fn required_fields_must_be_filled_in() {
        assert_eq!(problems(&[], true), ["email", "name", "password"]);
        assert_eq!(
            problems(&[("name", "   "), ("email", "a@b.test"), ("password", "\"x\"")], true),
            ["name"]
        );
    }

    #[test]
    fn a_password_may_stay_empty_when_editing() {
        let filled = [("name", "Ada"), ("email", "a@b.test")];

        assert_eq!(problems(&filled, true), ["password"]);
        assert!(problems(&filled, false).is_empty());
    }

    #[test]
    fn each_value_is_held_to_its_fields_kind() {
        let with = |key: &'static str, value: &'static str| {
            let mut pairs = vec![("name", "Ada"), ("email", "a@b.test"), ("password", "\"x\"")];
            pairs.retain(|(existing, _)| *existing != key);
            pairs.push((key, value));
            problems(&pairs, true)
        };

        assert_eq!(with("name", "eleven chars"), ["name"]);
        assert!(with("name", "ten chars!").is_empty());
        assert_eq!(with("name", "a\nb"), ["name"]);
        assert!(with("bio", "line one\nline two").is_empty());
        assert_eq!(with("bio", "a\u{0}b"), ["bio"]);
        assert_eq!(with("plan", "enterprise"), ["plan"]);
        assert!(with("plan", "pro").is_empty());
        assert!(with("plan", "").is_empty(), "an optional choice may stay empty");
        // An email field takes what the sign-in takes: the one rule there is for an address.
        for wrong in [
            "plain",
            "a@b",
            "a b@c.test",
            "a@b\n.test",
            "zoë@example.test",
            "-a@c.test",
            "a@1.2",
        ] {
            assert_eq!(with("email", wrong), ["email"], "{wrong:?}");
        }
        for right in ["a@b.test", "first.last+tag@sub.example.co"] {
            assert!(with("email", right).is_empty(), "{right}");
        }
        // A note takes sixteen thousand characters, which fit a `TEXT` column whatever they are.
        let most = "é".repeat(16_000);
        assert!(with("bio", Box::leak(most.into_boxed_str())).is_empty());
        let more = "é".repeat(16_001);
        assert_eq!(with("bio", Box::leak(more.into_boxed_str())), ["bio"]);
    }

    #[test]
    fn text_sent_back_as_it_is_stored_is_not_judged_again() {
        let stored = Values::from([
            ("name".to_owned(), "A name longer than ten".to_owned()),
            ("email".to_owned(), "Zoë@Example.test".to_owned()),
            ("bio".to_owned(), "left\u{202E}as it was".to_owned()),
            ("plan".to_owned(), "gone".to_owned()),
        ]);
        let saved = |pairs: &[(&str, &str)]| {
            let sent = pairs
                .iter()
                .map(|(key, value)| ((*key).to_owned(), Some((*value).to_owned())))
                .collect();
            match clean(&fields(), sent, false, Some(&stored), false) {
                Ok(_) => Vec::new(),
                Err(invalid) => invalid.0.into_keys().collect::<Vec<_>>(),
            }
        };
        let as_stored = [
            ("name", "A name longer than ten"),
            ("email", "Zoë@Example.test"),
            ("bio", "left\u{202E}as it was"),
        ];

        assert!(saved(&as_stored).is_empty());
        // Changed, each is held to its rule again, the others still left alone.
        for (key, typed) in [
            ("name", "Another name longer than ten"),
            ("email", "Zoé@Example.test"),
            ("bio", "changed\u{202E}"),
        ] {
            let mut pairs = as_stored.to_vec();
            pairs.retain(|(existing, _)| *existing != key);
            pairs.push((key, typed));
            assert_eq!(saved(&pairs), [key], "{typed:?}");
        }
        // A choice is one of the options there are now, stored or not; and a record being
        // added has nothing stored to be left as.
        let mut pairs = as_stored.to_vec();
        pairs.push(("plan", "gone"));
        assert_eq!(saved(&pairs), ["plan"]);
        assert_eq!(problems(&as_stored, true), ["bio", "email", "name", "password"]);
        // What one field stores says nothing for another: the bio's text, typed as a name, is
        // held to the name's rule.
        let mut pairs = as_stored.to_vec();
        pairs.retain(|(key, _)| *key != "name");
        pairs.push(("name", "left\u{202E}as it was"));
        assert_eq!(saved(&pairs), ["name"]);
    }

    #[test]
    fn a_date_and_time_is_one_the_calendar_and_the_clock_have() {
        for (typed, taken) in [
            ("2026-12-22T14:30", "2026-12-22T14:30"),
            ("2026-12-22T14:30:59", "2026-12-22T14:30"),
            ("2024-02-29T00:00", "2024-02-29T00:00"),
            ("2000-02-29T23:59", "2000-02-29T23:59"),
            ("1000-01-01T00:00", "1000-01-01T00:00"),
            ("9999-12-31T23:59", "9999-12-31T23:59"),
        ] {
            assert_eq!(date_time(typed).as_deref(), Some(taken), "{typed}");
        }
        for wrong in [
            "",
            "2026-12-22",
            "14:30",
            "2026-12-22 14:30",
            "2026-12-22T14:30Z",
            "2026-12-22T14:30+01:00",
            "2026-12-22T14:30:00.000",
            "2026-12-22T14:30:60",
            "2026-12-22T24:00",
            "2026-12-22T14:60",
            "2026-13-01T00:00",
            "2026-00-10T00:00",
            "2026-02-29T00:00",
            "1900-02-29T00:00",
            "2026-04-31T00:00",
            "2026-12-00T00:00",
            "0999-12-22T14:30",
            "10000-01-01T00:00",
            "2026-12-22T14:30:00:00",
            "2026-12-22-01T14:30",
            "+026-12-22T14:30",
            "2026-1-2T3:4",
            "２０２６-12-22T14:30",
            "2026-12-22T14:30\n",
            "2026-12-22T14:30' or '1'='1",
        ] {
            assert_eq!(date_time(wrong), None, "{wrong:?}");
        }
    }

    #[test]
    fn a_date_field_takes_a_date_and_a_rich_text_field_hands_on_filtered_html() {
        let fields = [
            Field::date_time("at", "Publish on"),
            Field::rich_text("body", "Body").required().max(40),
        ];
        let cleaned = |at: &str, body: &str| clean(&fields, sent([("at", at), ("body", body)]), true, None, false);

        // A date may stay empty; seconds are dropped; anything else is refused by name.
        let values = cleaned("", "<p>a</p>").unwrap();
        assert_eq!(values["at"], "");
        assert_eq!(
            cleaned(" 2026-12-22T14:30:10 ", "<p>a</p>").unwrap()["at"],
            "2026-12-22T14:30"
        );
        let Err(invalid) = cleaned("tomorrow", "<p>a</p>") else {
            panic!("a date that isn't one was taken");
        };
        assert_eq!(invalid.0["at"], "Enter a date and a time for Publish on.");

        // What reaches the resource is what the filter wrote: a script's source is text.
        let values = cleaned("", "<p onclick=\"x()\">a<script>b</script></p>").unwrap();
        assert_eq!(values["body"], "<p>ab</p>");
        // Line breaks are part of written text.
        assert_eq!(cleaned("", "<p>a</p>\n<p>b</p>").unwrap()["body"], "<p>a</p>\n<p>b</p>");
    }

    #[test]
    fn a_formatted_text_is_bounded_before_it_is_read_and_after() {
        let field = [Field::rich_text("body", "Body").required().max(60)];
        let saved = |body: &str, unfiltered: bool| clean(&field, sent([("body", body)]), true, None, unfiltered);
        let problem = |body: &str, unfiltered: bool| match saved(body, unfiltered) {
            Ok(values) => panic!("taken: {:?}", values["body"]),
            Err(invalid) => invalid.0["body"].clone(),
        };

        // Its length is asked of what was typed, whoever typed it, before anything reads it.
        let long = format!("<script>{}</script>", "x".repeat(60));
        for unfiltered in [false, true] {
            assert_eq!(problem(&long, unfiltered), "Body can be at most 60 characters.");
        }
        // And again of what the filter wrote, which a column has to hold: a link is written out.
        let links = "<a href=\"/a\">a</a>".repeat(3);
        assert!(links.chars().count() <= 60 && filter_html(&links).chars().count() > 60);
        assert_eq!(
            problem(&links, false),
            "Body is too long once its links and formatting are written out: at most 60 characters of HTML."
        );
        // Unfiltered, it is stored as typed, so it is as long as it was typed.
        assert_eq!(saved(&links, true).unwrap()["body"], links);
    }

    #[test]
    fn whoever_holds_unfiltered_html_saves_what_they_wrote_and_nobody_else_does() {
        let field = [Field::rich_text("body", "Body").required()];
        let saved = |body: &str, unfiltered: bool| clean(&field, sent([("body", body)]), true, None, unfiltered);

        let theirs = "<script>track()</script><style>p{color:red}</style>\n<p onclick=\"x()\" class=\"lead\">a</p>\
                      <iframe src=\"https://example.com\"></iframe><!-- a note --><svg><circle r=\"4\"/></svg>";
        assert_eq!(saved(theirs, true).unwrap()["body"], theirs);
        assert_eq!(saved(theirs, false).unwrap()["body"], "track()p{color:red}\n<p>a</p>");

        // Control characters, as a word processor leaves them, are dropped for everyone: a
        // database refuses some of them.
        for unfiltered in [false, true] {
            let pasted = saved("<p>soft\u{b}break, a\u{0}NUL, a\u{7f}DEL and a\u{85}C1</p>", unfiltered).unwrap();
            assert_eq!(pasted["body"], "<p>softbreak, aNUL, aDEL and aC1</p>");
            // The marks that set a text's direction are part of writing in some languages.
            let hebrew = "<p>\u{5e9}\u{5dc}\u{5d5}\u{5dd} \u{202a}+972 3 555 0100\u{202c}</p>";
            assert_eq!(saved(hebrew, unfiltered).unwrap()["body"], hebrew);
            // Nothing to read is nothing: an empty paragraph doesn't fill a required field.
            for empty in [
                "<p></p>",
                "<p> </p><p><br></p>",
                "<br>",
                "<p>&nbsp;</p>",
                "  ",
                "<!-- x -->",
            ] {
                let Err(invalid) = saved(empty, unfiltered) else {
                    panic!("{empty:?} filled a required field");
                };
                assert_eq!(invalid.0["body"], "Body is required.", "{empty:?}");
            }
            // A line across the page is something.
            assert_eq!(saved("<hr>", unfiltered).unwrap()["body"], "<hr>");
        }
        // A script and nothing else is something to whoever may write one.
        assert_eq!(
            saved("<script src=\"/a.js\"></script>", true).unwrap()["body"],
            "<script src=\"/a.js\"></script>"
        );
        assert!(saved("<script src=\"/a.js\"></script>", false).is_err());
    }

    #[test]
    fn a_formatted_text_sent_back_as_stored_is_passed_on_untouched() {
        let field = [Field::rich_text("body", "Body").max(40), Field::text("title", "Title")];
        // Written by someone trusted with any HTML, or elsewhere: with what the filter would
        // take out, and longer than the field.
        let held = "<script>track()</script>\n<table class=\"wide\"><tr><td>A1</td></tr></table>\n";
        let stored = Values::from([
            ("body".to_owned(), held.to_owned()),
            ("title".to_owned(), "Old".to_owned()),
        ]);
        let saved = |body: &str| {
            clean(
                &field,
                sent([("body", body), ("title", "New")]),
                false,
                Some(&stored),
                false,
            )
        };

        // As the framework hands it over, trimmed: the record's own text goes on, to the byte,
        // though the person saving is one whose own HTML is filtered.
        assert_eq!(saved(held.trim()).unwrap()["body"], held);
        // Changed by a character, it is typed text: bounded and filtered like any other.
        assert!(saved(&format!("{}!", held.trim())).is_err());
        let field = [Field::rich_text("body", "Body")];
        let changed = clean(
            &field,
            sent([("body", "<p>New</p><script>track()</script>")]),
            false,
            Some(&stored),
            false,
        );
        assert_eq!(changed.unwrap()["body"], "<p>New</p>track()");
        // And a record being added has nothing stored to be left as.
        let added = clean(&field, sent([("body", held.trim())]), true, None, false).unwrap();
        assert_eq!(added["body"], "track()\n<table><tr><td>A1</td></tr></table>");
    }

    #[test]
    fn nothing_stored_is_still_nothing_typed() {
        // A required field that a record holds empty is still required: sent back empty, it is
        // "as stored" and no less missing.
        let stored = Values::from([("name".to_owned(), String::new()), ("email".to_owned(), String::new())]);
        let sent = sent([("name", ""), ("email", ""), ("bio", "")]);
        let Err(invalid) = clean(&fields(), sent, false, Some(&stored), false) else {
            panic!("an empty required field was taken");
        };

        assert_eq!(invalid.0.into_keys().collect::<Vec<_>>(), ["email", "name"]);
    }

    #[test]
    fn an_address_to_sign_in_by_is_plain() {
        for wrong in [
            "plain",
            "@b.test",
            "a@",
            "a b@c.test",
            "a@b.test.",
            "a@@b.test",
            "a@b",
            "x@y.test,z",
            "a@.b.test",
            "a@b..test",
            ".a@b.test",
            "a.@b.test",
            "a..b@c.test",
            "a@-b.test",
            "a@b-.test",
            // An address that reads like another: a character that doesn't show, another script.
            "admin@example.test\u{200B}",
            "admin@ex\u{0430}mple.test",
            "\u{0430}dmin@example.test",
            "zoë@example.test",
            // What a mail program would read as an option, or as more than an address.
            "-oQ/tmp/@x.yz",
            "-a@c.test",
            "+a@c.test",
            "_a@c.test",
            "a/b@c.test",
            "o'neil@c.test",
            // A host that ends in a number, or in one letter.
            "a@1.2",
            "a@b.12",
            "a@b.c",
        ] {
            assert!(!looks_like_email(wrong), "{wrong:?}");
        }
        for right in [
            "a@b.test",
            "first.last+tag@sub.example.co",
            "a_b-c@xn--bcher-kva.example",
            "7@8.example",
        ] {
            assert!(looks_like_email(right), "{right}");
        }
        let long_local = format!("{}@b.test", "a".repeat(MAX_EMAIL_LOCAL + 1));
        assert!(!looks_like_email(&long_local));
    }

    #[test]
    fn text_that_changes_its_reading_order_is_refused() {
        let name = |value: &str| problems(&[("name", value), ("email", "a@b.test"), ("password", "\"x\"")], true);

        for reordered in ["Ada\u{202E}nimdA", "Ada\u{2066}", "\u{202A}Ada", "Ada\u{2069}"] {
            assert_eq!(name(reordered), ["name"], "{reordered:?}");
        }
        // A line of text has no line break in it, by any character that makes one.
        for broken in ["A\u{2028}da", "A\u{2029}da", "A\u{85}da"] {
            assert_eq!(name(broken), ["name"], "{broken:?}");
        }
        // Text in any script is text, with the marks and joiners it is written with. Nothing
        // here tells look-alikes apart: a name is read by people, and nothing goes by it.
        for written in [
            "می\u{200C}خواهم",
            "Zoë",
            "李雷",
            "👩\u{200D}🚀",
            "שלום\u{200F}!",
            "Ad\u{00AD}a",
        ] {
            assert!(name(written).is_empty(), "{written}");
        }
        // A note of several lines is held to the same rule on reading order.
        let bio = problems(
            &[
                ("name", "Ada"),
                ("email", "a@b.test"),
                ("password", "\"x\""),
                ("bio", "one\ntwo\u{202E}"),
            ],
            true,
        );
        assert_eq!(bio, ["bio"]);
    }

    #[test]
    fn an_id_in_an_address_is_a_plain_name() {
        for id in ["7", "a b", "a/b", "é", "a.b", "..."] {
            assert!(bounded(id), "{id:?}");
        }
        let long = "x".repeat(MAX_ID + 1);
        for id in ["", ".", "..", "a\u{0}", "a\nb", long.as_str()] {
            assert!(!bounded(id), "{id:?}");
        }
    }

    #[test]
    fn a_password_is_read_as_typed_and_holds_no_control_character() {
        let password = |sent: &str| {
            let pairs = [("name", "Ada"), ("email", "a@b.test"), ("password", sent)];
            clean(
                &fields(),
                pairs
                    .iter()
                    .map(|(key, value)| ((*key).to_owned(), Some((*value).to_owned())))
                    .collect(),
                true,
                None,
                false,
            )
        };

        assert_eq!(password("\"  two spaces  \"").unwrap()["password"], "  two spaces  ");
        assert_eq!(password("\"a\\\"b\"").unwrap()["password"], "a\"b");
        // Not the page's JSON string: a password the server can't be sure it read whole.
        for unread in ["plain", "\"open", "7", "[\"x\"]"] {
            assert!(password(unread).is_err(), "{unread}");
        }
        // A NUL would end the password early for some hashers; a line break can't be typed.
        for control in ["\"p\\u0000w\"", "\"p\\nw\"", "\"p\\tw\""] {
            assert!(password(control).is_err(), "{control}");
        }
    }

    #[test]
    fn a_disabled_field_is_shown_and_never_read() {
        let fields = vec![
            Field::text("name", "Name").required().disabled(),
            Field::checkbox("on", "On").disabled(),
        ];
        let values = clean(&fields, sent([("name", "Mallory"), ("on", "1")]), false, None, false).unwrap();

        assert_eq!(values["name"], "");
        assert_eq!(values["on"], "");
    }

    #[test]
    fn an_id_is_a_path_segment_in_its_edit_address() {
        let encoded = |id: &str| utf8_percent_encode(id, SEGMENT).to_string();

        assert_eq!(encoded("7"), "7");
        assert_eq!(encoded("a-b_c.d~e"), "a-b_c.d~e");
        // A space is `%20`. As `+` it would come back as another id.
        assert_eq!(encoded("n 3"), "n%203");
        assert_eq!(encoded("n+3"), "n%2B3");
        assert_eq!(encoded("a/b?c#d"), "a%2Fb%3Fc%23d");
        assert_eq!(encoded("é"), "%C3%A9");
    }

    #[test]
    fn an_id_from_the_address_is_bounded() {
        assert!(bounded("7"));
        assert!(bounded(&"x".repeat(MAX_ID)));
        assert!(!bounded(&"x".repeat(MAX_ID + 1)));
        assert!(!bounded(""));
    }

    #[test]
    fn a_tick_box_is_ticked_or_not() {
        let active = |value: &str| {
            let sent = sent([
                ("name", "Ada"),
                ("email", "a@b.test"),
                ("password", "\"x\""),
                ("active", value),
            ]);
            clean(&fields(), sent, true, None, false).unwrap()["active"].clone()
        };

        assert_eq!(
            (active("1"), active("true"), active("on")),
            ("1".into(), "1".into(), "1".into())
        );
        assert_eq!(
            (active(""), active("0"), active("yes please")),
            (String::new(), String::new(), String::new())
        );
    }

    #[test]
    fn headings_capitalise_the_noun() {
        assert_eq!(capitalised("user"), "User");
        assert_eq!(capitalised("élève"), "Élève");
        assert_eq!(capitalised(""), "");
    }
}
