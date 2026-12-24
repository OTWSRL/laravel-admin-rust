//! A resource's add and edit screens.
//!
//! What a form sends is read and checked here, by hand. The framework's own answer to invalid
//! input keeps what was typed in the session for the next page, and it would keep a password
//! that sits inside `values`. So nothing here returns the framework's validation error: every
//! problem goes back as messages only.

use std::collections::BTreeMap;

use laravel::inertia::{self, props};
use laravel::prelude::*;
use laravel::validation::InvalidInput;
use serde::Serialize;

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};

use crate::access::{Access, authorize};
use crate::confirm;
use crate::html::{bare, blank, filter_html, left_open};
use crate::http::{NOTICE, local, settings};
use crate::list::resource;
use crate::resource::{
    Action, AnyResource, Field, FieldKind, Invalid, KeptAsStored, MAX_ID, Notice, Seen, Values, fingerprint, is_key,
    say_unchecked, shown,
};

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

/// Whether `text` is a line of plain text: what a [lookup](Field::lookup)'s value may be, and
/// what is taken from its search box. One rule for both, here.
///
/// Refused: a control character (a line feed and a tab among them), the line and paragraph
/// separators (U+2028, U+2029), the characters that embed, override or isolate a direction of
/// reading (U+202A to U+202E, U+2066 to U+2069), and the replacement character (U+FFFD), which
/// is what bytes that are no text arrive as.
///
/// Kept: everything else. The marks that set a text's direction (U+200E, U+200F, U+061C) are
/// part of writing Hebrew and Arabic. Characters that show nothing, a zero-width space or a
/// byte-order mark, are kept too: nothing is promised about how a line looks.
pub(crate) fn plain_line(text: &str) -> bool {
    !text
        .chars()
        .any(|c| c.is_control() || breaks_line(c) || reorders(c) || c == char::REPLACEMENT_CHARACTER)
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
///
/// `room` is how much the value may hold: the field's own limit, or what the record holds now
/// where that is more ([`Room`]).
fn problem(field: &Field, value: &str, adding: bool, room: Room) -> Option<String> {
    let label = &field.label;
    if value.is_empty() {
        // A password is asked for when adding. An edit screen leaves it empty to keep it.
        let needed = field.required && (adding || field.kind != FieldKind::Password);
        return needed.then(|| format!("{label} is required."));
    }
    if !room.takes(value) {
        return Some(room.refusal(label));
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
        // A lookup's choices are one page of many, so its value isn't held to them here: whether
        // it is a choice of this person's is asked of the resource, in `not_a_choice`. First it
        // is held to what a choice's value can be, a line of plain text.
        FieldKind::Lookup(_) if !plain_line(value) => Some(format!("Choose one of the options for {label}.")),
        _ => None,
    }
}

/// A formatted text as it is handed on, or what is wrong with it.
///
/// `unfiltered` says whether the person saving holds `unfiltered_html`. Then the HTML is theirs
/// to write, scripts and styles included, and it is handed on as typed. Anyone else's goes
/// through [`filter_html`] first.
///
/// A text whose end is certainly [open](left_open) is refused, whoever typed it.
///
/// The length is asked of what was typed before anything reads it, and again of what the filter
/// wrote, which is what a column has to hold and can be longer: each link is written out with
/// its `rel`. Control characters are dropped for everyone: text pasted from a word processor
/// carries them, a database refuses some of them, and nothing is lost with them.
fn rich_text(field: &Field, typed: &str, unfiltered: bool, room: Room) -> Result<String, String> {
    let label = &field.label;
    if !room.takes(typed) {
        return Err(room.refusal(label));
    }
    let typed: String = typed
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\r' | '\t'))
        .collect();
    // Whoever typed it: an open tag at its end would take in whatever a page prints next, and
    // someone's next text could finish it with a handler of their own. The filter would finish it
    // by leaving out the open piece, and with it everything after a forgotten quote, unsaid. Asked
    // before what says nothing is taken for no text: a text that opens with the unfinished thing
    // says nothing to a reader, and everything its writer typed is in it.
    if let Some(open) = left_open(&typed) {
        return Err(unfinished(label, open));
    }
    let written = if unfiltered { typed } else { filter_html(&typed) };
    // What says nothing is no text: an empty paragraph doesn't fill a required field. Someone
    // who writes any HTML keeps an empty element they wrote something on, which the filter
    // would have left bare for anyone else.
    let nothing = if unfiltered { bare(&written) } else { blank(&written) };
    if nothing {
        return Ok(String::new());
    }
    if !room.takes(&written) {
        return Err(if room.holds_more() {
            room.refusal(label)
        } else {
            format!(
                "{label} is too long once its links and formatting are written out: at most {} characters of HTML.",
                field.max
            )
        });
    }

    Ok(written)
}

/// What a person is told of a text that ends inside `open`: where the thing begins that is never
/// finished, in its own first characters, for it can stand far above the end. A forgotten quote
/// takes in everything after it.
fn unfinished(label: &str, open: &str) -> String {
    const SHOWN: usize = 40;

    let line = open.lines().next().unwrap_or_default();
    let shown: String = line.chars().take(SHOWN).collect();
    let more = if shown.len() < open.len() { "…" } else { "" };

    format!(
        "{label} was not saved: the HTML that begins with “{shown}{more}” is never finished. Find it on the Text tab, \
         finish it or take it out, and save again."
    )
}

/// `text` as a form sends it back: the framework takes white space and the character NUL off both
/// ends of every text it reads, but a password.
fn as_sent(text: &str) -> &str {
    text.trim_matches(|c: char| c.is_whitespace() || c == '\0')
}

/// How much a text of a field may hold: the field's limit in characters, or as much as the
/// text the record holds now where that is longer. A record from before the limit, or from
/// outside the admin, may hold a longer text than its field takes; changed, it must not grow,
/// and it can be made shorter a part at a time, which a plain "at most" would refuse until one
/// save cut it down all at once.
#[derive(Clone, Copy)]
struct Room {
    limit: usize,
    /// The characters and the bytes of the text the record holds.
    held: (usize, usize),
}

impl Room {
    fn of(field: &Field, stored: Option<&Values>) -> Self {
        let held = match field.kind {
            FieldKind::Text | FieldKind::Textarea | FieldKind::RichText => stored
                .and_then(|stored| stored.get(&field.key))
                .map(|held| as_sent(held))
                .map_or((0, 0), |held| (held.chars().count(), held.len())),
            _ => (0, 0),
        };

        Self { limit: field.max, held }
    }

    /// Whether `text` fits. Past the limit it has to be no more than the stored text by both
    /// counts: some columns count characters and others bytes, and all that is known of this
    /// one is that it held the stored text. As many characters of four bytes each would not
    /// fit a column that held that many of one.
    fn takes(self, text: &str) -> bool {
        let characters = text.chars().count();

        characters <= self.limit || (characters <= self.held.0 && text.len() <= self.held.1)
    }

    /// Whether the record holds a longer text than the field takes.
    fn holds_more(self) -> bool {
        self.held.0 > self.limit
    }

    /// What a person is told about a text of `label` that doesn't fit: the field's limit, or,
    /// where the record already holds more than that, the rule that then decides.
    fn refusal(self, label: &str) -> String {
        if self.holds_more() {
            format!(
                "{label} is already longer than the {} characters this field takes. It can be saved shorter than \
                 it is now, in characters and in bytes, and not longer: a letter with an accent or an emoji takes \
                 more bytes than a plain letter.",
                self.limit
            )
        } else {
            format!("{label} can be at most {} characters.", self.limit)
        }
    }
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
    sent: BTreeMap<String, Option<String>>,
    adding: bool,
    stored: Option<&Values>,
    unfiltered: bool,
) -> Result<Values, Invalid> {
    clean_noting(fields, sent, adding, stored, unfiltered).map(|cleaned| cleaned.values)
}

/// What [`clean_noting`] makes of a form.
struct Cleaned {
    /// The values the resource is handed.
    values: Values,
    /// The formatted texts handed on as the record holds them, for someone whose own HTML is
    /// filtered: what [`kept_as_stored`] answers from.
    ///
    /// [`kept_as_stored`]: crate::resource::kept_as_stored
    kept: Vec<String>,
    /// The formatted texts this save writes, each with its field's label: every one that says
    /// something and is not the record's own text sent back, whoever sent it. They are refused
    /// for a resource that doesn't check what its database stored ([`unchecked`]).
    written: Vec<(String, String)>,
}

/// [`clean`], and beside the values which formatted texts were handed on as the record holds
/// them and which ones this save writes.
fn clean_noting(
    fields: &[Field],
    mut sent: BTreeMap<String, Option<String>>,
    adding: bool,
    stored: Option<&Values>,
    unfiltered: bool,
) -> Result<Cleaned, Invalid> {
    let mut values = Values::new();
    let mut kept = Vec::new();
    let mut written = Vec::new();
    let mut invalid = Invalid::default();
    for field in fields {
        let typed = sent.remove(&field.key).flatten().unwrap_or_default();
        // A disabled field is shown, never read: whatever the browser sent for it is dropped,
        // and the resource is handed nothing under its key. Handed an empty value, a resource
        // that writes back what it is given would empty what it stored.
        if field.disabled {
            continue;
        }
        // Sent back as the record holds it, a formatted text is passed on untouched, like any
        // stored text: a save of something else on the form, by someone whose own HTML is
        // filtered, must not take the scripts out of a body someone else was trusted to write.
        // The framework trims what it reads, so the two are compared trimmed, and the record's
        // own is what goes on.
        if field.kind == FieldKind::RichText
            && let Some(held) = stored.and_then(|stored| stored.get(&field.key))
            && !as_sent(held).is_empty()
            && as_sent(held) == as_sent(&typed)
        {
            // Someone who writes any HTML could have typed it: only for someone who couldn't
            // does this text rest on what the record held when the request arrived.
            if !unfiltered {
                kept.push(field.key.clone());
            }
            values.insert(field.key.clone(), held.clone());
            continue;
        }
        // A choice sent back as the record holds it is no new choice: a rule on what may be
        // chosen is for what is chosen. A record may hold a value that is no option today (one
        // retired since, or one this person isn't offered), or a lookup's value that something
        // else wrote and that is no plain line; saved untouched, it stays. The record's own is
        // what goes on.
        if matches!(field.kind, FieldKind::Select(_) | FieldKind::Lookup(_))
            && let Some(held) = stored.and_then(|stored| stored.get(&field.key))
            && !as_sent(held).is_empty()
            && as_sent(held) == as_sent(&typed)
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
            FieldKind::RichText => match rich_text(field, as_sent(&typed), unfiltered, Room::of(field, stored)) {
                Ok(text) => {
                    // A formatted text is safe to show only as it was written, whoever wrote
                    // it: noted, for whoever stores it.
                    if !text.is_empty() {
                        written.push((field.key.clone(), field.label.clone()));
                    }
                    text
                }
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
        if !as_stored && let Some(problem) = problem(field, &value, adding, Room::of(field, stored)) {
            invalid = invalid.and(&field.key, problem);
        }
        values.insert(field.key.clone(), value);
    }

    if invalid.0.is_empty() {
        Ok(Cleaned { values, kept, written })
    } else {
        Err(invalid)
    }
}

/// The formatted texts this save writes, as the form's problem with each, for a resource that
/// doesn't check what its database stored ([`Resource::checks_what_it_stored`]).
///
/// A formatted text is safe to show only as it was written, and only whoever writes it can read
/// it back where it was written. So the rule asks nothing of any server and nothing about the
/// person: a formatted text is read back where it is written, or it is not saved.
///
/// [`Resource::checks_what_it_stored`]: crate::Resource::checks_what_it_stored
fn unchecked(resource: &dyn AnyResource, written: &[(String, String)]) -> Option<Invalid> {
    if written.is_empty() || resource.checks_what_it_stored() {
        return None;
    }
    say_unchecked(resource.slug());

    Some(written.iter().fold(Invalid::default(), |invalid, (key, label)| {
        invalid.and_unchecked(key, label)
    }))
}

/// A lookup's value that its resource doesn't say is this person's to choose, as the form's
/// problem with that field. A lookup's choices are one page of many, so the admin can't hold
/// the value to them: the resource is asked, for each lookup that is read and holds something.
///
/// `stored` is the record an edit form was drawn from. A value sent back exactly as the record
/// holds it is not asked about: nothing would change, and a rule on what may be chosen is for
/// what is chosen.
async fn not_a_choice(
    resource: &dyn AnyResource,
    request: &Request,
    id: Option<&str>,
    fields: &[Field],
    values: &Values,
    stored: Option<&Values>,
) -> laravel::Result<Option<Invalid>> {
    let mut invalid = Invalid::default();
    for field in fields {
        if !matches!(field.kind, FieldKind::Lookup(_)) {
            continue;
        }
        // A disabled field is handed on under no key, whatever was sent: there is nothing to ask.
        let Some(value) = values.get(&field.key).filter(|value| !value.is_empty()) else {
            continue;
        };
        if stored.and_then(|stored| stored.get(&field.key)) == Some(value) {
            continue;
        }
        if !resource.allows_choice(request, id, &field.key, value).await? {
            // The words a value of the wrong shape gets: the answer doesn't say which it was.
            invalid = invalid.and(&field.key, format!("Choose one of the options for {}.", field.label));
        }
    }

    Ok((!invalid.0.is_empty()).then_some(invalid))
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

/// Whether the person asking may save any HTML they write into a formatted text
/// ([`Access::writes_any_html`], the one place that says). Asked only for a form that has such
/// a field, and answered from what the request already knows of them.
async fn unfiltered(request: &Request, fields: &[Field]) -> laravel::Result<bool> {
    if !fields.iter().any(|field| field.kind == FieldKind::RichText) {
        return Ok(false);
    }

    match Access::of(request) {
        Some(access) => access.writes_any_html().await,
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
    authorize(&request, resource.capability(Action::Create)).await?;
    if !resource.creatable() {
        laravel::abort!(404);
    }
    if let Some(confirm) = confirm::needed(&*resource, &request, request.path()).await? {
        return Ok(confirm.into_response());
    }
    let fields = fields_of(&*resource, &request, None).await?;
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

    Ok(inertia::render(
        "Edit",
        props! {
            resource => About::of(&slug, &*resource),
            editor => editor_for(&fields),
            unfiltered => unfiltered(&request, &fields).await?,
            fields => fields,
            values => values,
            id => None::<String>,
        },
    )
    .into_response())
}

/// `POST {admin}/{resource}`: adds a record, then shows the list with what happened.
pub async fn create(Params(slug): Params<String>, request: Request) -> laravel::Result<Redirect> {
    let resource = resource(&request, &slug).await?;
    authorize(&request, resource.capability(Action::Create)).await?;
    if !resource.creatable() {
        laravel::abort!(404);
    }
    let form = settings().url(&format!("{slug}/new"));
    if let Some(confirm) = confirm::needed(&*resource, &request, &form).await? {
        return Ok(confirm);
    }
    let Ok(sent) = request.parse::<Save>() else {
        return Ok(refuse(form, &misshapen()));
    };
    let fields = fields_of(&*resource, &request, None).await?;
    let unfiltered = unfiltered(&request, &fields).await?;
    let Cleaned { values, written, .. } =
        match clean_noting(&fields, sent.values.unwrap_or_default(), true, None, unfiltered) {
            Ok(cleaned) => cleaned,
            Err(invalid) => return Ok(refuse(form, &invalid)),
        };
    if let Some(invalid) = not_a_choice(&*resource, &request, None, &fields, &values, None).await? {
        return Ok(refuse(form, &invalid));
    }
    if let Some(invalid) = unchecked(&*resource, &written) {
        return Ok(refuse(form, &invalid));
    }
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
    authorize(&request, resource.capability(Action::Edit)).await?;
    if !resource.editable() || !bounded(&id) {
        laravel::abort!(404);
    }
    if let Some(confirm) = confirm::needed(&*resource, &request, request.path()).await? {
        return Ok(confirm.into_response());
    }
    let Some(found) = resource.find(&request, &id).await? else {
        laravel::abort!(404);
    };
    let fields = fields_of(&*resource, &request, Some(&id)).await?;
    // Only the resource's fields reach the browser, and never a password's value.
    let values = shown(&fields, &found);
    // What the form shows, for the save to say what it was looking at: made of the values
    // sent with it and of nothing the person isn't shown.
    let seen = fingerprint(&values);

    Ok(inertia::render(
        "Edit",
        props! {
            resource => About::of(&slug, &*resource),
            editor => editor_for(&fields),
            unfiltered => unfiltered(&request, &fields).await?,
            fields => fields,
            values => values,
            id => Some(id),
            seen => seen,
        },
    )
    .into_response())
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
    if let Some(confirm) = confirm::needed(&*resource, &request, &edit_address(&slug, &id)).await? {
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
    let Cleaned { values, kept, written } = match clean_noting(
        &fields,
        sent.values.unwrap_or_default(),
        false,
        Some(&found),
        unfiltered,
    ) {
        Ok(cleaned) => cleaned,
        Err(invalid) => return Ok(refuse(form, &invalid)),
    };
    if let Some(invalid) = not_a_choice(&*resource, &request, Some(&id), &fields, &values, Some(&found)).await? {
        return Ok(refuse(form, &invalid));
    }
    if let Some(invalid) = unchecked(&*resource, &written) {
        return Ok(refuse(form, &invalid));
    }
    // Handed on, for a resource that looks again once it holds its own lock.
    if let Some(seen) = seen {
        request.extensions_mut().insert(Seen(seen));
    }
    if !kept.is_empty() {
        request.extensions_mut().insert(KeptAsStored(kept));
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

    /// Past its field's limit a changed text is held to the stored one by both counts. More
    /// characters in fewer bytes is a longer text to a column that counts characters; as many
    /// characters in more bytes is one to a column that counts bytes.
    #[test]
    fn a_text_past_its_limit_is_held_to_the_stored_one_in_characters_and_in_bytes() {
        let field = Field::text("name", "Name").max(20);
        let stored = Values::from([("name".to_owned(), "é".repeat(30))]);
        let room = Room::of(&field, Some(&stored));
        assert!(room.takes(&"é".repeat(30)) && room.takes(&"é".repeat(29)) && room.takes(&"e".repeat(30)));
        assert!(!room.takes(&"e".repeat(40)), "more characters, in fewer bytes");
        assert!(
            !room.takes(&"\u{1F600}".repeat(30)),
            "as many characters, in more bytes"
        );
        // And at the use: the form refuses both, and says the rule that refused them.
        let saved = |typed: String| {
            let sent = BTreeMap::from([("name".to_owned(), Some(typed))]);
            clean(std::slice::from_ref(&field), sent, false, Some(&stored), false).map_err(|invalid| invalid.0)
        };
        assert!(saved("é".repeat(29)).is_ok());
        for longer in ["e".repeat(40), "\u{1F600}".repeat(30)] {
            let said = saved(longer).expect_err("a longer text");
            assert_eq!(
                said["name"],
                "Name is already longer than the 20 characters this field takes. It can be saved shorter than it is \
                 now, in characters and in bytes, and not longer: a letter with an accent or an emoji takes more \
                 bytes than a plain letter."
            );
        }
        // A record that holds no more than the field takes is told the field's limit.
        let said = clean(
            std::slice::from_ref(&field),
            BTreeMap::from([("name".to_owned(), Some("e".repeat(21)))]),
            true,
            None,
            false,
        )
        .expect_err("a longer text");
        assert_eq!(said.0["name"], "Name can be at most 20 characters.");
    }

    /// A form's answer with `body` in it and nothing else.
    fn sent_body(body: &str) -> BTreeMap<String, Option<String>> {
        BTreeMap::from([("body".to_owned(), Some(body.to_owned()))])
    }

    /// A stored text sent back as stored is handed on as it is stored, whoever sends it and however
    /// it ends: somebody who changes a title is not stopped by an old text's end, and nothing of
    /// the text is changed. Typed or changed, by anyone, a text whose end is open is refused.
    #[test]
    fn a_text_that_ends_unfinished_is_kept_as_stored_and_refused_as_typed() {
        let fields = [Field::rich_text("body", "Body")];
        let sent = |body: &str| BTreeMap::from([("body".to_owned(), Some(body.to_owned()))]);
        for held in [
            "<p>One</p><p><a href=\"/somewhere\" rel=\"noopener noreferrer\">read on</a></p>",
            "<p>One</p><p><a href=\"/somewh",
            "<p class=\"lead\">Kept</p><script>window.hit(4)</script>if a <",
            "<p>Kept</p><iframe src=\"/x\"></iframe><!-- to do",
            "<p>Kept</p><style>.lead{color:red}",
            "<svg data-icons=/img/><script href=\"/a.js\"/></svg><p>The rest</p>",
        ] {
            let stored = Values::from([("body".to_owned(), held.to_owned())]);
            for unfiltered in [false, true] {
                let Ok(cleaned) = clean_noting(&fields, sent(held), false, Some(&stored), unfiltered) else {
                    panic!("{held} is refused");
                };
                assert_eq!(cleaned.values["body"], held);
                // Its own text again is nothing this save writes.
                assert_eq!(
                    (cleaned.kept.len(), cleaned.written.len()),
                    (usize::from(!unfiltered), 0),
                    "{held}"
                );
            }
        }
        let old = Values::from([("body".to_owned(), "<p>One</p><p><a href=\"/somewh".to_owned())]);
        for (typed, open) in [
            ("<p>News</p><p><a href=\"/read-more", "<a href=\"/read-more"),
            ("<p>x</p><!-- to do", "<!-- to do"),
            ("<p>x</p><style>.a{", "<style>.a{"),
            ("<p>x</p><script>/* t", "<script>/* t"),
            ("if a <", "<"),
            ("<p>Two</p><p><a href=\"/somewh", "<a href=\"/somewh"),
            // Everything a forgotten quote took in is behind it: it is named, and not the end.
            (
                "<p>One</p><p><a href=\"/one>one</a></p><p>Two, and three, and much more than that</p>",
                "<a href=\"/one>one</a></p><p>Two, and thr…",
            ),
            ("<p>x</p><!-- a note\nand another", "<!-- a note…"),
            // Control characters are dropped from what is stored, and it is that text that is judged.
            ("<p>x</p><\u{1}!-- x", "<!-- x"),
            ("<p>x</p><sty\u{0}le>.a{", "<style>.a{"),
            // The unfinished thing comes first, or is all there is: nothing is taken for no text.
            (
                "<p class=\"lead>All of it</p><p>And more</p>",
                "<p class=\"lead>All of it</p><p>And more<…",
            ),
            ("<!-- the whole article", "<!-- the whole article"),
            // One of the five only named, in a comment or a value, or the start of a longer name.
            ("<p>x</p><!-- <svg> --><a href=\"/x", "<a href=\"/x"),
            ("<svg-icon name=\"star\"></svg-icon><a href=\"/x", "<a href=\"/x"),
            ("<p title=\"<select>\">x</p><a href=\"/x", "<a href=\"/x"),
        ] {
            for (adding, stored, unfiltered) in [
                (true, None, true),
                (true, None, false),
                (false, Some(&old), true),
                (false, Some(&old), false),
            ] {
                let Err(refused) = clean_noting(&fields, sent(typed), adding, stored, unfiltered) else {
                    panic!("{typed} is taken");
                };
                assert_eq!(
                    refused.0["body"],
                    format!(
                        "Body was not saved: the HTML that begins with “{open}” is never finished. Find it on the Text \
                         tab, finish it or take it out, and save again."
                    )
                );
            }
        }
        // White space and a NUL at an end of the stored text are not what the person changed: the
        // framework takes both off what it reads, and this is what is left.
        let held = "\0 <p>x</p><script>kept()</script> \0\n";
        let stored = Values::from([("body".to_owned(), held.to_owned())]);
        for unfiltered in [false, true] {
            let Ok(cleaned) = clean_noting(
                &fields,
                sent("<p>x</p><script>kept()</script>"),
                false,
                Some(&stored),
                unfiltered,
            ) else {
                panic!("the stored text is refused");
            };
            assert_eq!((cleaned.values["body"].as_str(), cleaned.written.len()), (held, 0));
        }
        // What can't be judged for certain is taken as it is typed, or as the filter leaves it.
        for (typed, filtered) in [
            ("<svg><title/><circle r=\"1\"/></svg><p>x</p>", "<p>x</p>"),
            ("<p>y</p><svg></svg><a href=\"/x", "<p>y</p>"),
        ] {
            for (unfiltered, wanted) in [(true, typed), (false, filtered)] {
                let Ok(cleaned) = clean_noting(&fields, sent(typed), true, None, unfiltered) else {
                    panic!("{typed} is refused");
                };
                assert_eq!(cleaned.values["body"], wanted);
            }
        }
    }

    /// What people write is taken, whoever they are: a `<` in prose, code shown as text, HTML with
    /// the end tags a browser adds by itself, and what is pasted from elsewhere.
    #[test]
    fn ordinary_writing_is_never_refused_for_its_end() {
        let fields = [Field::rich_text("body", "Body").max(500_000)];
        let long = "<p>Long &lt; and 1 < 2, said again and again.</p>".repeat(9_000);
        for typed in [
            "5 < 6",
            "a < b and c > d",
            "I <3 you",
            "x <= y",
            "x <- y",
            "<<< before",
            "1 <2",
            "a <\u{a0}b",
            "&lt;p",
            "if a &lt;",
            "<p>if a &lt; b</p>",
            "<p>one<p>two",
            "<ul><li>a<li>b",
            "<b><i>never closed",
            "<p>He said \"yes</p>",
            "<p>it's</p>",
            "<p title=\"it's\">x</p>",
            "<p title='a \"b'>x</p>",
            "<p>a --> b</p>",
            "<p>x</p><!-- a note -->",
            "<!--StartFragment--><p class=MsoNormal><o:p></o:p>From a letter</p><!--EndFragment-->",
            "<p style=\"mso-list:l0 level1\">Word<!--[if !supportLists]--><span>1.</span><!--[endif]--></p>",
            "<?xml version=\"1.0\"?><p>x</p>",
            "<pre>fn main() { println!(\"&lt;\"); }</pre>",
            "<a href=\"/x?a=1&b=<2>\">x</a>",
            "<br/><hr><img src=\"/x.png\" alt=\"a > b\">",
            "<style>.a>.b{}</style><p>x</p>",
            "<script>if (a < b) { f(\"<p\") }</script>",
            "<textarea><p</textarea>",
            "\u{5e9}\u{5dc}\u{5d5}\u{5dd} < \u{5e2}\u{5d5}\u{5dc}\u{5dd}",
            "\u{1f600} <\u{1f600}",
            "<>",
            "</>",
            "a </b> c",
            long.as_str(),
        ] {
            for unfiltered in [false, true] {
                assert!(
                    clean_noting(&fields, sent_body(typed), true, None, unfiltered).is_ok(),
                    "{typed:.80}"
                );
            }
        }
    }

    /// A formatted text a save writes is noted for whoever stores it, whoever sent it: the
    /// filter's and an editor's alike. An empty one is not.
    #[test]
    fn every_formatted_text_a_save_writes_is_noted() {
        let fields = [Field::rich_text("body", "Body")];
        for unfiltered in [false, true] {
            for (typed, written) in [("<p>Typed</p>", 1), ("", 0), ("plain words", 1)] {
                let sent = BTreeMap::from([("body".to_owned(), Some(typed.to_owned()))]);
                let Ok(cleaned) = clean_noting(&fields, sent, true, None, unfiltered) else {
                    panic!("{typed} is refused");
                };
                assert_eq!(cleaned.written.len(), written, "{typed:?} {unfiltered}");
            }
        }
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
        // A choice the record holds stays too, though it is no option any more: nothing was
        // chosen. Another value that is no option is a choice, and is refused; and a record
        // being added has nothing stored to be left as.
        let mut pairs = as_stored.to_vec();
        pairs.push(("plan", "gone"));
        assert!(saved(&pairs).is_empty());
        pairs.pop();
        pairs.push(("plan", "also gone"));
        assert_eq!(saved(&pairs), ["plan"]);
        assert_eq!(problems(&as_stored, true), ["bio", "email", "name", "password"]);
        assert_eq!(
            problems(&[("plan", "gone")], true),
            ["email", "name", "password", "plan"]
        );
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
            // White space is nothing however it is written: as itself, whichever of Unicode's
            // it is, or as a numbered reference to one, or as `&nbsp;`.
            for empty in [
                "&#0160;",
                "&#x00a0;",
                "<p>&#160;&#xA0;&#Xa0;</p>",
                "\u{2003}",
                "<p>\u{3000}\u{202f}\u{2009}</p>",
                "&#8195; &#x2003;&#32;&#9;&#10;",
                "<p>&nbsp;&#160;\u{a0} </p>",
            ] {
                let Err(invalid) = saved(empty, unfiltered) else {
                    panic!("{empty:?} filled a required field");
                };
                assert_eq!(invalid.0["body"], "Body is required.", "{empty:?}");
            }
            // What is not white space is text, though it shows nothing: nothing is promised
            // about such characters. So is a name the filter doesn't read as a space, and a
            // reference to a letter.
            for text in [
                "&#8203;",
                "\u{200b}",
                "<p>&ZeroWidthSpace;</p>",
                "\u{2060}",
                "&#x2800;",
                "&NonBreakingSpace;",
                "&amp;nbsp;",
                "&#x41;",
                "&nbsp",
                "&#160",
            ] {
                assert!(saved(text, unfiltered).is_ok(), "{text:?} was taken for nothing");
            }
            // A line across the page is something.
            assert_eq!(saved("<hr>", unfiltered).unwrap()["body"], "<hr>");
        }
        // An empty element with something written on it, for a script or a stylesheet to fill
        // or to be linked to, is something to whoever may write any HTML, and is kept as they
        // wrote it. To anyone else it is what the filter makes of it: nothing.
        for theirs in [
            "<div id=\"map\"></div>",
            "<i class=\"fa fa-star\"></i>",
            "<a name=\"top\"></a>",
            "<div class=\"widget\" data-id=\"7\"></div><!-- filled by the theme's script -->",
        ] {
            assert_eq!(saved(theirs, true).unwrap()["body"], theirs);
            let Err(invalid) = saved(theirs, false) else {
                panic!("{theirs:?} filled a required field for someone whose HTML is filtered");
            };
            assert_eq!(invalid.0["body"], "Body is required.", "{theirs:?}");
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
    fn a_formatted_text_takes_what_fits_a_text_column_unless_the_field_says_more() {
        // 16,000 characters at four bytes each fit the 65,535 bytes of a MySQL `TEXT`, the
        // column a migration's `table.text(..)` makes. A longer text is for a field that says
        // so, whose author has then looked at the column.
        let field = [Field::rich_text("body", "Body")];
        assert_eq!(field[0].max, 16_000);
        let most = format!("<p>{}</p>", "\u{1f600}".repeat(16_000 - 7));
        let saved = clean(&field, sent([("body", most.as_str())]), true, None, false).unwrap();
        assert_eq!(saved["body"], most);
        assert!(saved["body"].len() <= 65_535, "{} bytes", saved["body"].len());
        let more = format!("<p>{}</p>", "a".repeat(16_000 - 6));
        assert!(clean(&field, sent([("body", more.as_str())]), true, None, false).is_err());

        let raised = [Field::rich_text("body", "Body").max(200_000)];
        assert!(clean(&raised, sent([("body", more.as_str())]), true, None, false).is_ok());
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

        // Under no key at all: a resource that writes back what it is handed has nothing to
        // write over what it stored.
        assert!(values.is_empty(), "{values:?}");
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
