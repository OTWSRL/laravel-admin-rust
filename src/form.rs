//! A resource's add and edit screens.
//!
//! What a form sends is read and checked here, by hand. The framework's own answer to invalid
//! input keeps what was typed in the session for the next page, and it would keep a password
//! that sits inside `values`. So nothing here returns the framework's validation error: every
//! problem goes back as messages only.

use std::collections::{BTreeMap, BTreeSet};

use std::sync::Arc;
use std::time::Duration;

use http_body_util::Limited;
use laravel::auth::Auth;
use laravel::http::middleware::LimitUploads;
use laravel::http::{HeaderMap, Middleware, Next, StatusCode, UploadedFile, header};
use laravel::inertia::{self, props};
use laravel::prelude::*;
use laravel::routing::Route;
use laravel::validation::{InvalidInput, Validate};
use laravel_http::axum::body::Body;
use serde::Serialize;
use subtle::ConstantTimeEq;

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};

use crate::access::{Access, ManyWait, NoRoom, authorize};
use crate::card;
use crate::confirm;
use crate::extension::{self, Again, Boxes, OnForm, Part, Read, Unkept};
use crate::history;
use crate::html::{bare, blank, filter_html, left_open};
use crate::http::{NOTICE, PAGE_TIME, local, settings};
use crate::library::Library;
use crate::list::{ListParams, as_a_document, as_it_was, blocks, pictures, resource};
use crate::on_site;
use crate::registry::{Admin, Largest, UploadPlace};
use crate::resource::{
    Action, AnyResource, BulkAction, FORM, Field, FieldKind, Invalid, KeptAsStored, MAX_ID, Names, Notice, Offered,
    Seen, Uploads, Values, Words, for_the_page, is_key, say_unchecked, seen_on_form, shown,
};
use crate::section::{self, Asks};
use crate::settings::{OWN_PASSWORD, When};
use crate::sign_in::{Held, Person};
use crate::unmade::Said;
use crate::user::AdminUser;

/// What a form sends: its fields' values, by field key.
#[laravel::input]
pub struct Save {
    pub(crate) values: Option<BTreeMap<String, Option<String>>>,
    /// The fingerprint of the record the form showed, on an edit form.
    pub(crate) seen: Option<String>,
    /// The person's own password, as a JSON string, for a resource that takes it each time.
    pub(crate) password: Option<String>,
    /// The mark of what was kept of the form before it was saved, when anything was: see
    /// [`History`](crate::History).
    pub(crate) autosave: Option<String>,
}

/// The form's problem with the person's own password, for a resource that takes it with each
/// change ([`Asks::EachTime`]). `typed` is what came with this one.
pub(crate) async fn unproved<U: AdminUser>(
    auth: &Auth<U>,
    resource: &dyn AnyResource,
    request: &Request,
    typed: Option<String>,
) -> laravel::Result<Option<Invalid>> {
    if resource.asks() != Asks::EachTime {
        return Ok(None);
    }

    Ok(section::password(auth, request, Asks::EachTime, typed)
        .await?
        .map(|why| Invalid::field(OWN_PASSWORD, why)))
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
    text.chars().all(plain)
}

/// `text` without what a line of plain text may not hold ([`plain_line`]), for where it is shown as it is.
pub(crate) fn only_plain(text: &str) -> String {
    text.chars().filter(|c| plain(*c)).collect()
}

/// Whether a line of plain text may hold `c`.
fn plain(c: char) -> bool {
    !(c.is_control() || breaks_line(c) || reorders(c) || c == char::REPLACEMENT_CHARACTER)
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

/// A whole number as it is handed on, in one spelling, or what is wrong with it.
///
/// Nothing is guessed: `1,000` is a thousand to one person and one to another. Digits that aren't
/// read are more of them than 64 bits hold, so they are past an end of any range, and which one
/// their sign says.
fn whole_number(label: &str, typed: &str, smallest: i64, largest: i64) -> Result<String, String> {
    if typed.is_empty() {
        return Ok(String::new());
    }
    let digits = typed.strip_prefix('-').unwrap_or(typed);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("Enter a whole number for {label}, in the digits 0 to 9."));
    }
    let number = typed.parse::<i64>().ok();
    if number.map_or(digits.len() < typed.len(), |number| number < smallest) {
        return Err(format!("{label} can't be less than {smallest}."));
    }

    number
        .filter(|number| *number <= largest)
        .map(|number| number.to_string())
        .ok_or_else(|| format!("{label} can't be more than {largest}."))
}

/// Whether `text` is a colour as a style sheet has it and nothing beside it: `#` and six hexadecimal digits.
pub(crate) fn is_color(text: &str) -> bool {
    text.strip_prefix('#')
        .is_some_and(|digits| digits.len() == 6 && digits.bytes().all(|digit| digit.is_ascii_hexdigit()))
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
        FieldKind::Select(options) if !options.iter().any(|(option, _)| option == value) => Some(no_such_choice(field)),
        FieldKind::Color if !is_color(value) => Some(format!("Enter a color for {label}, such as #2271b1.")),
        // A lookup's choices are one page of many, so its value isn't held to them here: whether
        // it is a choice of this person's is asked of the resource, in `not_a_choice`. First it
        // is held to what a choice's value can be, a line of plain text.
        FieldKind::Lookup(_) if !plain_line(value) => Some(no_such_choice(field)),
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

/// The parts of a value that holds several: what stands between its commas.
fn parts(value: &str) -> impl Iterator<Item = &str> {
    value.split(',').map(str::trim).filter(|part| !part.is_empty())
}

/// The value of a list of tick boxes as it is handed on: each choice that was ticked, once, in the
/// order the list has them. A value that is no choice of the list is refused, whichever it is.
fn ticked(label: &str, choices: &[(String, String, usize)], typed: &str) -> Result<String, String> {
    let mut sent: BTreeSet<&str> = parts(typed).collect();
    let chosen: Vec<&str> = choices
        .iter()
        .map(|(value, ..)| value.as_str())
        .filter(|value| sent.remove(value))
        .collect();
    if !sent.is_empty() {
        return Err(format!("Choose from the options for {label}."));
    }

    Ok(chosen.join(","))
}

/// The value of a box of tags as it is handed on: each name once, in the order they were typed, or
/// what is wrong with it. `held` is the value the record has: a name in it is not judged again.
fn names(field: &Field, most: usize, typed: &str, held: &str) -> Result<String, String> {
    const SHOWN: usize = 40;

    let label = &field.label;
    let too_many = || format!("{label}: at most {most} can be added.");
    // Asked first, of the length alone: what is longer than every name allowed at four bytes a
    // character holds more of them, or longer ones, and is not looked through name by name.
    if typed.len() > (most * (field.max + 2) * 4).max(held.len()) {
        return Err(too_many());
    }
    let held: BTreeSet<&str> = parts(held).collect();
    // A record that something else gave more of them can still lose one.
    let room = most.max(held.len());
    let mut names: Vec<&str> = Vec::new();
    for name in parts(typed) {
        if names.contains(&name) {
            continue;
        }
        if names.len() == room {
            return Err(too_many());
        }
        if !held.contains(&name) {
            let shown: String = name.chars().filter(|c| plain(*c)).take(SHOWN).collect();
            if !plain_line(name) {
                return Err(format!("{label}: “{shown}” has characters that can't be used."));
            }
            if name.chars().count() > field.max {
                let more = if shown.len() < name.len() { "…" } else { "" };
                return Err(format!(
                    "{label}: a name can be at most {} characters, and “{shown}{more}” is longer.",
                    field.max
                ));
            }
        }
        names.push(name);
    }

    Ok(names.join(", "))
}

/// The value of a field whose reading says what is wrong with it, as it is handed on, or that.
fn read(field: &Field, typed: &str, stored: Option<&Values>) -> Result<String, String> {
    match &field.kind {
        FieldKind::Checklist(choices) => ticked(&field.label, choices, typed),
        FieldKind::Tags(Names { most, .. }) => {
            let held = stored.and_then(|stored| stored.get(&field.key));
            names(field, *most, typed, held.map_or("", String::as_str))
        }
        FieldKind::Number { smallest, largest } => whole_number(&field.label, typed.trim(), *smallest, *largest),
        _ => Ok(typed.to_owned()),
    }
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
        // A list's own reading holds each of its parts to the field's limit, and their number to
        // the list's. A number's holds it to its range, and a colour has one length.
        let limit = match field.kind {
            FieldKind::Checklist(_) | FieldKind::Tags(_) | FieldKind::Number { .. } | FieldKind::Color => usize::MAX,
            _ => field.max,
        };

        Self { limit, held }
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
pub(crate) struct Cleaned {
    /// The values the resource is handed.
    pub(crate) values: Values,
    /// The formatted texts handed on as the record holds them, for someone whose own HTML is
    /// filtered: what [`kept_as_stored`] answers from.
    ///
    /// [`kept_as_stored`]: crate::resource::kept_as_stored
    pub(crate) kept: Vec<String>,
    /// The formatted texts this save writes, each with its field's label: every one that says
    /// something and is not the record's own text sent back, whoever sent it. They are refused
    /// for a resource that doesn't check what its database stored ([`unchecked`]).
    pub(crate) written: Vec<(String, String)>,
}

/// [`clean`], and beside the values which formatted texts were handed on as the record holds
/// them and which ones this save writes.
pub(crate) fn clean_noting(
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
    // What each field that shows holds, for the ones whose showing depends on it.
    let mut showing = Values::new();
    for field in fields {
        let typed = sent.remove(&field.key).flatten().unwrap_or_default();
        // A field that isn't on the form for the choices made is no part of it: dropped like a
        // disabled one, whatever was sent under its name.
        if field.when.as_ref().is_some_and(|when| !when.holds(&showing)) {
            continue;
        }
        // A disabled field is shown, never read: whatever the browser sent for it is dropped,
        // and the resource is handed nothing under its key. Handed an empty value, a resource
        // that writes back what it is given would empty what it stored.
        if field.disabled {
            let held = stored.map_or(Some(&field.initial), |stored| stored.get(&field.key));
            showing.insert(field.key.clone(), held.cloned().unwrap_or_default());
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
        // what goes on. A number from before its range is no other.
        if matches!(
            field.kind,
            FieldKind::Select(_)
                | FieldKind::Lookup(_)
                | FieldKind::Checklist(_)
                | FieldKind::Tags(_)
                | FieldKind::Number { .. }
        ) && let Some(held) = stored.and_then(|stored| stored.get(&field.key))
            && !as_sent(held).is_empty()
            && as_sent(held) == as_sent(&typed)
        {
            showing.insert(field.key.clone(), held.clone());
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
            FieldKind::Checklist(_) | FieldKind::Tags(_) | FieldKind::Number { .. } => {
                match read(field, &typed, stored) {
                    Ok(value) => value,
                    Err(problem) => {
                        invalid = invalid.and(&field.key, problem);
                        values.insert(field.key.clone(), String::new());
                        continue;
                    }
                }
            }
            // One spelling of each minute, so that what is stored reads as what is shown.
            FieldKind::DateTime => date_time(typed.trim()).unwrap_or_else(|| typed.trim().to_owned()),
            FieldKind::Color => typed.trim().to_ascii_lowercase(),
            _ => typed.trim().to_owned(),
        };
        let as_stored = !value.is_empty()
            && matches!(field.kind, FieldKind::Text | FieldKind::Textarea | FieldKind::Email)
            && stored.and_then(|stored| stored.get(&field.key)) == Some(&value);
        if !as_stored && let Some(problem) = problem(field, &value, adding, Room::of(field, stored)) {
            invalid = invalid.and(&field.key, problem);
        }
        if matches!(field.kind, FieldKind::Select(_) | FieldKind::Checkbox) {
            showing.insert(field.key.clone(), value.clone());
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
pub(crate) fn unchecked(resource: &dyn AnyResource, written: &[(String, String)]) -> Option<Invalid> {
    if written.is_empty() || resource.checks_what_it_stored() {
        return None;
    }
    say_unchecked(resource.slug());

    Some(written.iter().fold(Invalid::default(), |invalid, (key, label)| {
        invalid.and_unchecked(key, label)
    }))
}

/// What a person is told of a value that is no choice of theirs, whatever the reason is.
pub(crate) fn no_such_choice(field: &Field) -> String {
    format!("Choose one of the options for {}.", field.label)
}

/// What a person is told of an attachment field's value that names no file they may choose for
/// it, whatever the reason is.
pub(crate) fn no_such_file(field: &Field) -> String {
    let file = if field.pictures { "picture" } else { "file" };

    format!("Choose a {file} for {} from the library.", field.label)
}

/// A file that somebody chose for an attachment field, and the name the field has in the whole form.
pub(crate) struct Chosen<'a> {
    pub(crate) name: String,
    pub(crate) field: &'a Field,
    pub(crate) id: &'a str,
}

/// What is wrong with the files `chosen` for a form's attachment fields: each that isn't this person's to choose. It is
/// theirs when the library is there for them, has a file behind that id, and the file is a picture where the field takes
/// no other. The library is asked once for all of them, and not at all without any.
pub(crate) async fn not_of_the_library(request: &Request, chosen: &[Chosen<'_>]) -> laravel::Result<Invalid> {
    if chosen.is_empty() {
        return Ok(Invalid::default());
    }
    let library = match Access::of(request) {
        Some(access) => Library::of(&access).await?,
        None => None,
    };
    let files = match library {
        Some(library) => {
            let ids: Vec<String> = chosen.iter().map(|chosen| chosen.id.to_owned()).collect();

            library.attachments(request, &ids).await?
        }
        None => BTreeMap::new(),
    };
    let is_theirs = |chosen: &Chosen<'_>| {
        files
            .get(chosen.id)
            .is_some_and(|file| file.picture || !chosen.field.pictures)
    };

    Ok(chosen
        .iter()
        .filter(|chosen| !is_theirs(chosen))
        .fold(Invalid::default(), |invalid, chosen| {
            invalid.and(&chosen.name, no_such_file(chosen.field))
        }))
}

/// A lookup's value that its resource doesn't say is this person's to choose, and an attachment
/// field's that the library has no file for, as the form's problem with that field. A lookup's
/// choices are one page of many and a library's files too, so the admin can't hold the value to
/// them: the resource is asked for each such field that is read and holds something, and the library
/// once for all of its own.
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
    let mut chosen = Vec::new();
    for field in fields {
        if !matches!(field.kind, FieldKind::Lookup(_) | FieldKind::Attachment) {
            continue;
        }
        // A disabled field is handed on under no key, whatever was sent: there is nothing to ask.
        let Some(value) = values.get(&field.key).filter(|value| !value.is_empty()) else {
            continue;
        };
        if stored.and_then(|stored| stored.get(&field.key)) == Some(value) {
            continue;
        }
        // The words a value of the wrong shape gets: the answer doesn't say which it was.
        if field.kind == FieldKind::Attachment {
            chosen.push(Chosen {
                name: field.key.clone(),
                field,
                id: value,
            });
        } else if !resource.allows_choice(request, id, &field.key, value).await? {
            invalid = invalid.and(&field.key, no_such_choice(field));
        }
    }
    let invalid = invalid.with(not_of_the_library(request, &chosen).await?);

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
pub(crate) fn capitalised(noun: &str) -> String {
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
pub(crate) fn edit_address(slug: &str, id: &str) -> String {
    settings().url(&format!("{}/edit", record_path(slug, id)))
}

/// What is said of a record that was `added` or `updated`: the resource's own words where it has any. It names the record where
/// the site shows such: the page links to it there.
fn done(resource: &dyn AnyResource, request: &Request, id: &str, done: &str) -> Notice {
    let message = Words::of(request).unwrap_or_else(|| format!("{} {done}.", capitalised(resource.noun().0)));
    let said = match Boxes::of(request).left_out() {
        Some(but) => Notice::error(format!("{message} {but}")),
        None => Notice::success(message),
    };

    if resource.on_site().is_some() {
        said.about(id)
    } else {
        said
    }
}

/// The path of the record `id` inside the admin.
pub(crate) fn record_path(slug: &str, id: &str) -> String {
    format!("{slug}/{}", utf8_percent_encode(id, SEGMENT))
}

/// Where the page loads the editor from, when the form has a field that needs it. The editor is
/// a file of its own, so that a screen without one never fetches it. Only the path and the hash
/// of its content are given: the host is whatever the request claimed.
fn editor_for(fields: &[Field]) -> Option<String> {
    fields
        .iter()
        .any(|field| field.kind == FieldKind::RichText)
        .then(|| local(&laravel::url::vendor_asset("admin", "editor.js")).to_owned())
}

/// Where the page loads the tree of tick boxes and the box of tags from, when the form has either:
/// a file of its own, which no other page fetches, as the editor is.
fn boxes_for(fields: &[Field]) -> Option<String> {
    fields
        .iter()
        .any(|field| matches!(field.kind, FieldKind::Checklist(_) | FieldKind::Tags(_)))
        .then(|| local(&laravel::url::vendor_asset("admin", "fields.js")).to_owned())
}

/// What a form is told of the admin's library, when one of its fields can use it.
#[derive(Clone, Serialize)]
pub(crate) struct Chooser {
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
) -> laravel::Result<Option<Arc<dyn AnyResource>>> {
    if shows_library(fields) {
        librarys_for(request, resource).await
    } else {
        Ok(None)
    }
}

/// The library whose files a form of `resource` shows: see [`library_shown`].
async fn librarys_for(request: &Request, resource: &dyn AnyResource) -> laravel::Result<Option<Arc<dyn AnyResource>>> {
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

/// The library whose files a form shows, once its boxes are known: `known`, what its own fields say, or that of a box
/// with a file in it. `Err` is the answer in place of the page, for a visit that has to load as a document because of
/// such a box: see [`as_a_document`].
pub(crate) async fn library_with(
    request: &Request,
    resource: &dyn AnyResource,
    known: Option<Arc<dyn AnyResource>>,
    boxes: &OnForm,
) -> laravel::Result<Result<Option<Arc<dyn AnyResource>>, Response>> {
    if known.is_some() || !boxes.show_files() {
        return Ok(Ok(known));
    }
    let library = librarys_for(request, resource).await?;
    if let Some(library) = &library
        && let Some(document) = as_a_document(request, &**library).await?
    {
        return Ok(Err(document));
    }

    Ok(Ok(library))
}

/// The library as this form may use it: for a form with formatted text or an attachment field,
/// and for nobody who may not see the library's own list. What a person is offered here is
/// what the library's own routes would let them do: each of those asks again.
pub(crate) async fn library_for(request: &Request, fields: &[Field]) -> laravel::Result<Option<Chooser>> {
    let attaches = fields.iter().any(|field| field.kind == FieldKind::Attachment);
    let writes = fields.iter().any(|field| field.kind == FieldKind::RichText);
    if !attaches && !writes {
        return Ok(None);
    }
    let admin = laravel::resolve::<Admin>().await?;
    let named = admin.library_slug().and_then(|slug| Some((slug, admin.find(slug)?)));
    let mut library = Chooser {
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

/// Leaves on a tree of tick boxes the way to add a choice, for whoever the resource it adds to
/// would take one from, and takes it off for anyone else: see [`Field::adds`]. Answered from what
/// the request already knows of the person. What the page is then sent is an offer and no right:
/// [`create`] asks for itself.
async fn offer_adding(request: &Request, fields: &mut [Field]) -> laravel::Result<()> {
    for field in fields {
        let Some(mut adds) = field.adds.take() else {
            continue;
        };
        let Some(to) = laravel::resolve::<Admin>().await?.find(&adds.to) else {
            return Err(laravel::Error::msg(format!(
                "the field `{}` adds choices to the admin resource `{}`, and there is none",
                field.key, adds.to
            )));
        };
        let takes = matches!(field.kind, FieldKind::Checklist(_))
            && !field.disabled
            && to.creatable()
            && to.uploads().is_none()
            && to.asks() == Asks::Never;
        if takes
            && let Some(access) = Access::of(request)
            && access.can(to.capability(Action::Create)).await?
        {
            adds.noun = capitalised(to.noun().0);
            field.adds = Some(adds);
        }
    }

    Ok(())
}

/// The actions this person may run on the one record a form shows: those the resource offers
/// for a row alone, but for the ones it `withholds` of this record.
async fn row_actions(
    resource: &dyn AnyResource,
    access: &Access,
    withholds: &[String],
) -> laravel::Result<Vec<Offered>> {
    let offered = |action: &BulkAction| action.row && !withholds.contains(&action.key);
    let mut actions = Vec::new();
    for action in resource.bulk_actions().into_iter().filter(offered) {
        if access.can(resource.capability(Action::Bulk(&action.key))).await?
            && access.can(resource.capability(Action::List)).await?
        {
            actions.push(Offered::by(resource, action));
        }
    }

    Ok(actions)
}

/// Whether the person asking may save any HTML they write into a formatted text
/// ([`Access::writes_any_html`], the one place that says). Asked only for a form that has such
/// a field, and answered from what the request already knows of them.
pub(crate) async fn unfiltered(request: &Request, fields: &[Field]) -> laravel::Result<bool> {
    if !fields.iter().any(|field| field.kind == FieldKind::RichText) {
        return Ok(false);
    }

    match Access::of(request) {
        Some(access) => access.writes_any_html().await,
        None => Ok(false),
    }
}

/// A resource's fields, once their keys are known to be plain. A key is a name in the form's
/// data and in the page's own objects, where `__proto__` or `constructor` would name something
/// else.
pub(crate) async fn fields_of(
    resource: &dyn AnyResource,
    request: &Request,
    id: Option<&str>,
) -> laravel::Result<Vec<Field>> {
    let mut fields = resource.fields(request, id).await?;
    // The password somebody has stays where none is typed: an edit form doesn't call it required.
    if id.is_some() {
        for field in fields.iter_mut().filter(|field| field.kind == FieldKind::Password) {
            field.required = false;
        }
    }
    if let Some(field) = fields.iter().find(|field| !is_key(&field.key)) {
        return Err(laravel::Error::msg(format!(
            "the admin resource `{}` has a field named `{}`, but a field's name is lowercase letters, digits and `_`, \
             starting with a letter",
            resource.slug(),
            field.key
        )));
    }
    if let Some((field, value)) = unreadable_choice(&fields) {
        return Err(laravel::Error::msg(format!(
            "the field `{}` of the admin resource `{}` offers the value `{value}`, but a tick box's value is not empty \
             and has no comma or outer space in it",
            field.key,
            resource.slug(),
        )));
    }
    if let Some((field, asked)) = unanswered(&fields) {
        return Err(laravel::Error::msg(format!(
            "the field `{}` of the admin resource `{}` shows by the value of `{asked}`, but that is no drop-down or \
             tick box that stands before it",
            field.key,
            resource.slug(),
        )));
    }

    Ok(fields)
}

/// A field whose condition asks about something that is no drop-down or tick box before it, and
/// what it asks about.
pub(crate) fn unanswered(fields: &[Field]) -> Option<(&Field, &str)> {
    let mut choices: BTreeSet<&str> = BTreeSet::new();
    for field in fields {
        let asked = field
            .when
            .iter()
            .flat_map(When::keys)
            .find(|asked| !choices.contains(asked));
        if let Some(asked) = asked {
            return Some((field, asked));
        }
        if matches!(field.kind, FieldKind::Select(_) | FieldKind::Checkbox) {
            choices.insert(&field.key);
        }
    }

    None
}

/// Sends the person back to the form with what was wrong, and nothing of what they typed.
pub(crate) fn refuse(form: String, invalid: &Invalid) -> Redirect {
    let mut errors = InvalidInput::new();
    for (key, message) in &invalid.0 {
        errors.add(key, message);
    }

    Redirect::to(form).with_errors(&errors)
}

/// A tick box's value that would be read as two, neither of them a choice, or as none.
pub(crate) fn unreadable_choice(fields: &[Field]) -> Option<(&Field, &str)> {
    fields.iter().find_map(|field| match &field.kind {
        FieldKind::Checklist(choices) => choices
            .iter()
            .find(|(value, ..)| parts(value).next() != Some(value.as_str()))
            .map(|(value, ..)| (field, value.as_str())),
        _ => None,
    })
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
/// what was typed in the session. It goes back as a message instead. So do [`Held`], [`ManyWait`]
/// and [`NoRoom`]: an error's page would stand in place of what was typed, and nobody would know that nothing was changed.
pub(crate) fn contained<T>(result: laravel::Result<T>) -> laravel::Result<Result<T, Invalid>> {
    match result {
        Ok(value) => Ok(Ok(value)),
        Err(error) if error.is::<Held>() => {
            tracing::warn!("Admin: a change wasn't made, since something else holds the account of whom it is about");

            Ok(Err(Invalid::form(Held.to_string())))
        }
        Err(error) if error.is::<ManyWait>() => Ok(Err(Invalid::form(ManyWait.to_string()))),
        Err(error) if error.is::<NoRoom>() => Ok(Err(Invalid::form(NoRoom.to_string()))),
        // The log has said by now what is wrong with the package's part.
        Err(error) if error.is::<Unkept>() => Ok(Err(Invalid::form(error.to_string()))),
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

/// The form that adds a record, as a list it stands beside is told of it.
#[derive(Serialize)]
pub(crate) struct NewRecord {
    fields: Vec<Part>,
    values: Values,
    #[serde(skip_serializing_if = "Option::is_none")]
    boxes: Option<String>,
    /// The library, where a package's box on the form shows its files.
    #[serde(skip)]
    pub(crate) librarys: Option<Arc<dyn AnyResource>>,
}

/// What each field starts with on a form that adds a record. A password never has a value.
pub(crate) fn first_values(fields: &[Field]) -> Values {
    fields
        .iter()
        .map(|field| {
            let value = match field.kind {
                FieldKind::Password => String::new(),
                _ => field.initial.clone(),
            };
            (field.key.clone(), value)
        })
        .collect()
}

/// Whether this person finds the form that adds a record beside the list, and not on a screen of
/// its own: see [`Resource::adds_beside_list`](crate::Resource::adds_beside_list).
pub(crate) async fn stands_beside(resource: &dyn AnyResource, access: &Access) -> laravel::Result<bool> {
    Ok(resource.adds_beside_list()
        && resource.creatable()
        && resource.uploads().is_none()
        && resource.asks() == Asks::Never
        && (!resource.managers_only() || access.manages().await?)
        && access.can(resource.capability(Action::Create)).await?
        && access.can(resource.capability(Action::List)).await?)
}

/// The form that adds a record, for the list it stands beside. `Err` is the answer in place of the page: see
/// [`library_with`].
pub(crate) async fn beside_list(
    resource: &dyn AnyResource,
    request: &Request,
    access: &Access,
) -> laravel::Result<Result<NewRecord, Response>> {
    let mut fields = fields_of(resource, request, None).await?;
    offer_adding(request, &mut fields).await?;
    if let Some(field) = fields.iter().find(|field| {
        matches!(
            field.kind,
            FieldKind::RichText | FieldKind::Attachment | FieldKind::Lookup(_)
        )
    }) {
        return Err(laravel::Error::msg(format!(
            "the field `{}` of the admin resource `{}` needs a screen of its own to be filled in on, so its form \
             can't stand beside the list",
            field.key,
            resource.slug(),
        )));
    }

    let mut values = first_values(&fields);
    let boxes = boxes_for(&fields);
    let packages = extension::on_form(request, access, resource, None, &fields).await?;
    let librarys = match library_with(request, resource, None, &packages).await? {
        Ok(librarys) => librarys,
        Err(document) => return Ok(Err(document)),
    };

    Ok(Ok(NewRecord {
        fields: packages.beside(fields, &mut values),
        values,
        boxes,
        librarys,
    }))
}

/// `GET {admin}/{resource}/new`: the screen that adds a record.
pub async fn new(Params(slug): Params<String>, request: Request) -> laravel::Result<Response> {
    let resource = resource(&request, &slug).await?;
    let access = authorize(&request, resource.capability(Action::Create)).await?;
    // A resource that takes uploads adds its records there, not from a form.
    if let Some(uploads) = resource.uploads() {
        if let Some(confirm) = confirm::needed(&*resource, &request, request.path()).await? {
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
    if stands_beside(&*resource, &access).await? {
        return Ok(Redirect::to(settings().url(&slug)).into_response());
    }
    if let Some(confirm) = confirm::to_open(&*resource, &request, request.path()).await? {
        return Ok(confirm.into_response());
    }
    if let Some(document) = as_a_document(&request, &*resource).await? {
        return Ok(document);
    }
    let mut fields = fields_of(&*resource, &request, None).await?;
    offer_adding(&request, &mut fields).await?;
    // Only the fields say whether the form shows the library's files, so the library is asked
    // once they are known.
    let librarys = library_shown(&request, &*resource, &fields).await?;
    if let Some(library) = &librarys
        && let Some(document) = as_a_document(&request, &**library).await?
    {
        return Ok(document);
    }
    let mut values = first_values(&fields);
    let library = library_for(&request, &fields).await?;
    let boxes = boxes_for(&fields);
    let kept = history::told_of_a_new_one(&*resource, &access, &fields).await?;
    let packages = extension::on_form(&request, &access, &*resource, None, &fields).await?;
    let librarys = match library_with(&request, &*resource, librarys, &packages).await? {
        Ok(librarys) => librarys,
        Err(document) => return Ok(document),
    };
    let mut props = props! {
        resource => About::of(&slug, &*resource),
        editor => editor_for(&fields),
        unfiltered => unfiltered(&request, &fields).await?,
        library => library,
        fields => packages.beside(fields, &mut values),
        values => values,
        id => None::<String>,
    };
    if resource.asks() == Asks::EachTime {
        props.insert("password", true);
    }
    if let Some(history) = kept {
        props.insert("history", history);
        if let Some(site) = on_site::told(&*resource, None) {
            props.insert("site", site);
        }
    }
    if let Some(boxes) = boxes {
        props.insert("boxes", boxes);
    }
    let page = inertia::render("Edit", props).into_response();

    pictures(page, &request, &*resource, librarys.as_deref()).await
}

/// Adds the record a request sends, and gives its id or what is wrong with it. Whoever calls this
/// has asked who is sending it.
///
/// A field that `starts` names and the request doesn't has that value: for a request that sends a
/// few of the form's fields and not the whole form.
async fn add_record<U: AdminUser>(
    auth: &Auth<U>,
    resource: &dyn AnyResource,
    request: &mut Request,
    starts: impl FnOnce(&[Field]) -> Values,
) -> laravel::Result<Result<String, Invalid>> {
    let Ok(sent) = request.parse::<Save>() else {
        return Ok(Err(misshapen()));
    };
    let fields = fields_of(resource, request, None).await?;
    let mut values = sent.values.unwrap_or_default();
    for (key, value) in starts(&fields) {
        values.entry(key).or_insert(Some(value));
    }
    let (boxes, wrong) = match typed_in_boxes(auth, resource, request, None, &mut values, &BTreeMap::new()).await? {
        Read::Judged(boxes, wrong) => (boxes, wrong),
        Read::Stale => return Ok(Err(Invalid::stale())),
    };
    let unfiltered = unfiltered(request, &fields).await?;
    let Cleaned { values, written, .. } = match both(clean_noting(&fields, values, true, None, unfiltered), wrong) {
        Ok(cleaned) => cleaned,
        Err(invalid) => return Ok(Err(invalid)),
    };
    if let Some(invalid) = not_a_choice(resource, request, None, &fields, &values, None).await? {
        return Ok(Err(invalid));
    }
    if let Some(invalid) = unchecked(resource, &written) {
        return Ok(Err(invalid));
    }
    // Last, so that a slip in a field costs nobody their password a second time.
    if let Some(invalid) = unproved(auth, resource, request, sent.password).await? {
        return Ok(Err(invalid));
    }

    boxes.into_request(request);
    request.extensions_mut().insert(Words::default());

    let added = contained(resource.create(request, &values).await)?.and_then(|id| id);

    Ok(added.map_err(|invalid| invalid.on_a_form(&fields)))
}

/// What `request` sent for the boxes that packages have on the form of `resource`, taken out of its `values` and
/// judged. `seen` are the fingerprints of what they held on that form.
async fn typed_in_boxes<U: AdminUser>(
    auth: &Auth<U>,
    resource: &dyn AnyResource,
    request: &Request,
    id: Option<&str>,
    values: &mut BTreeMap<String, Option<String>>,
    seen: &BTreeMap<&str, &str>,
) -> laravel::Result<Read> {
    let Some(access) = Access::of(request) else {
        laravel::abort!(403);
    };
    let again: Again = {
        let access = access.clone();
        Arc::new(move || {
            let access = access.clone();

            Box::pin(async move { access.now::<U>().await })
        })
    };
    let by = async || match auth.user().await? {
        Some(user) => Person::of(&user).await,
        None => laravel::abort!(403),
    };

    extension::read(request, (&access, by, again), (resource, id), values, seen).await
}

/// What a form was cleaned to, when nothing is `wrong` in its boxes either. What is wrong with both is said together.
fn both(cleaned: Result<Cleaned, Invalid>, wrong: Invalid) -> Result<Cleaned, Invalid> {
    match cleaned {
        Ok(cleaned) if wrong.0.is_empty() => Ok(cleaned),
        Ok(_) => Err(wrong),
        Err(invalid) => Err(invalid.with(wrong)),
    }
}

/// What a record that was added is answered with, where a page's script added it.
#[derive(Serialize)]
struct NewId {
    id: String,
}

/// What is wrong with a record that wasn't, as Laravel says it to a script: each field's problems by
/// its key.
#[derive(Serialize)]
pub(crate) struct Problems {
    message: String,
    errors: BTreeMap<String, [String; 1]>,
}

impl From<Invalid> for Problems {
    fn from(Invalid(problems): Invalid) -> Self {
        Self {
            message: problems.values().next().cloned().unwrap_or_default(),
            errors: problems.into_iter().map(|(key, problem)| (key, [problem])).collect(),
        }
    }
}

/// Adds a record for a page's script, which stays where it is: [`Field::adds`]. The next page is
/// told nothing of it, neither what was wrong nor that it went well.
async fn add_for_a_script<U: AdminUser>(
    auth: &Auth<U>,
    resource: &dyn AnyResource,
    request: &mut Request,
) -> laravel::Result<Response> {
    if confirm::needed(resource, request, &settings().url(resource.slug()))
        .await?
        .is_some()
    {
        return Ok(refused(403, UNCONFIRMED));
    }

    Ok(match add_record(auth, resource, request, first_values).await? {
        Ok(id) => {
            Boxes::of(request).left_out();

            laravel::http::Json(NewId { id }).into_response().with_status(201)
        }
        Err(invalid) => laravel::http::Json(Problems::from(invalid))
            .into_response()
            .with_status(422),
    })
}

/// `POST {admin}/{resource}`: adds a record, then shows the list with what happened. `params` is
/// how the list was shown, for a form that stands beside it. A script that asks for JSON is
/// answered with the new record's id, or with what is wrong.
pub async fn create<U: AdminUser>(
    auth: Auth<U>,
    Params(slug): Params<String>,
    Query(params): Query<ListParams>,
    mut request: Request,
) -> laravel::Result<Response> {
    let resource = resource(&request, &slug).await?;
    let access = authorize(&request, resource.capability(Action::Create)).await?;
    access.answers_within(PAGE_TIME);
    if !resource.creatable() {
        laravel::abort!(404);
    }
    if request.wants_json() {
        return add_for_a_script(&auth, &*resource, &mut request).await;
    }
    let beside = stands_beside(&*resource, &access).await?;
    let form = if beside {
        as_it_was(&*resource, &request, &slug, &params).await?
    } else {
        settings().url(&format!("{slug}/new"))
    };
    if let Some(confirm) = confirm::needed(&*resource, &request, &form).await? {
        return Ok(confirm.into_response());
    }
    // A whole form says what each of its fields holds.
    let id = match add_record(&auth, &*resource, &mut request, |_| Values::new()).await? {
        Ok(id) => id,
        Err(invalid) => return Ok(refuse(form, &invalid).into_response()),
    };
    request
        .session()?
        .flash(NOTICE, done(&*resource, &request, &id, "added"));
    // Back to the list for whoever may see it, or on to the record's own form where the resource says so. Someone who may
    // only add, or add and edit, goes where they are let in, so the message has a page to show on.
    let access = authorize(&request, resource.capability(Action::Create)).await?;
    let edits = async || -> laravel::Result<bool> {
        Ok(resource.editable() && bounded(&id) && access.can(resource.capability(Action::Edit)).await?)
    };
    let next = if beside {
        form
    } else if resource.opens_added() && edits().await? {
        edit_address(&slug, &id)
    } else if access.can(resource.capability(Action::List)).await? {
        settings().url(&slug)
    } else if edits().await? {
        edit_address(&slug, &id)
    } else {
        form
    };

    Ok(Redirect::to(next).into_response())
}

/// `GET {admin}/{resource}/{id}/edit`: the screen that edits a record.
pub async fn edit(Params((slug, id)): Params<(String, String)>, request: Request) -> laravel::Result<Response> {
    let resource = resource(&request, &slug).await?;
    let access = authorize(&request, resource.capability(Action::Edit)).await?;
    if !resource.editable() || !bounded(&id) {
        laravel::abort!(404);
    }
    if let Some(confirm) = confirm::to_open(&*resource, &request, request.path()).await? {
        return Ok(confirm.into_response());
    }
    if let Some(document) = as_a_document(&request, &*resource).await? {
        return Ok(document);
    }
    let Some(found) = resource.find(&request, &id).await? else {
        laravel::abort!(404);
    };
    let mut fields = fields_of(&*resource, &request, Some(&id)).await?;
    offer_adding(&request, &mut fields).await?;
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
    // What the form shows, for the save to say what it was looking at.
    let seen = seen_on_form(&*resource, &fields, &found);
    let mut values = for_the_page(&fields, values);

    let library = library_for(&request, &fields).await?;
    let boxes = boxes_for(&fields);
    let kept = history::told(&*resource, &request, &id, &fields).await?;
    let packages = extension::on_form(&request, &access, &*resource, Some(&id), &fields).await?;
    let librarys = match library_with(&request, &*resource, librarys, &packages).await? {
        Ok(librarys) => librarys,
        Err(document) => return Ok(document),
    };
    let seen = packages.seen(seen);
    let mut props = props! {
        resource => About::of(&slug, &*resource),
        editor => editor_for(&fields),
        unfiltered => unfiltered(&request, &fields).await?,
        library => library,
        actions => row_actions(&*resource, &access, &resource.withholds(&request, &id).await?).await?,
        fields => packages.beside(fields, &mut values),
        values => values,
        id => Some(id.clone()),
        seen => seen,
    };
    if resource.asks() == Asks::EachTime {
        props.insert("password", true);
    }
    if let Some(history) = kept {
        props.insert("history", history);
    }
    if let Some(site) = on_site::told(&*resource, Some(&found)) {
        props.insert("site", site);
    }
    if let Some(card) = card::under(&*resource, &request, Some(&id)).await {
        props.insert("card", card);
    }
    if let Some(boxes) = boxes {
        props.insert("boxes", boxes);
    }
    // What packages show of a user, for whoever manages users.
    if let Some(person) = access.about() {
        let at = section::at_user(person.id());
        if let Some(sections) = section::shown(&section::About::new(person, false), at).await? {
            props.insert("sections", sections);
        }
    }
    let page = inertia::render("Edit", props).into_response();

    pictures(page, &request, &*resource, librarys.as_deref()).await
}

/// Sends the person back to a settings screen, drawn again from what is stored now, with word that nothing was saved.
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

/// Sends the person back to the form of a record that somebody else has saved since it was drawn. What they typed lives in
/// the open page alone, so the form goes on there, as one of the record as it is now: the error that says so is what keeps the
/// next visit from being answered with a document ([`list::as_a_document`](crate::list::as_a_document)). What is left of theirs is
/// the page's to say.
pub(crate) fn saved_by_another(request: &Request, noun: &str, form: String) -> laravel::Result<Redirect> {
    request.session()?.flash(
        NOTICE,
        Notice::error(format!(
            "Somebody else saved this {noun} after you opened it, so yours isn't saved yet."
        )),
    );

    Ok(refuse(form, &Invalid::stale()))
}

/// What became of a form that was put in a record's place.
pub(crate) enum Put {
    Done,
    /// There is no such record, or it isn't this person's to edit.
    Gone,
    /// The record is no longer what the form showed. Nothing was saved.
    Stale,
    Refused(Invalid),
}

/// Saves `sent` to the record `id`, which holds `found` and has the form `fields`. It is the one way a record's
/// values are changed from a form, whether they were typed there or come from an earlier version of the record.
/// Whoever calls this has asked who is sending it, and has the record from [`AnyResource::find`].
pub(crate) async fn put<U: AdminUser>(
    auth: &Auth<U>,
    resource: &dyn AnyResource,
    request: &mut Request,
    id: &str,
    (fields, found): (&[Field], &Values),
    sent: Save,
) -> laravel::Result<Put> {
    // A form drawn before someone else changed the record would save the record as it was.
    let (seen, seen_in_boxes) = extension::seen_apart(sent.seen.as_deref().unwrap_or_default());
    let seen = (!seen.is_empty()).then(|| seen.to_owned());
    if seen
        .as_ref()
        .is_some_and(|seen| *seen != seen_on_form(resource, fields, found))
    {
        return Ok(Put::Stale);
    }
    let mut values = sent.values.unwrap_or_default();
    let (boxes, wrong) = match typed_in_boxes(auth, resource, request, Some(id), &mut values, &seen_in_boxes).await? {
        Read::Judged(boxes, wrong) => (boxes, wrong),
        Read::Stale => return Ok(Put::Stale),
    };
    let unfiltered = unfiltered(request, fields).await?;
    let cleaned = clean_noting(fields, values, false, Some(found), unfiltered);
    let Cleaned { values, kept, written } = match both(cleaned, wrong) {
        Ok(cleaned) => cleaned,
        Err(invalid) => return Ok(Put::Refused(invalid)),
    };
    if let Some(invalid) = not_a_choice(resource, request, Some(id), fields, &values, Some(found)).await? {
        return Ok(Put::Refused(invalid));
    }
    if let Some(invalid) = unchecked(resource, &written) {
        return Ok(Put::Refused(invalid));
    }
    if let Some(invalid) = unproved(auth, resource, request, sent.password).await? {
        return Ok(Put::Refused(invalid));
    }
    // Handed on, for a resource that looks again once it holds its own lock.
    if let Some(seen) = seen {
        request.extensions_mut().insert(Seen(seen));
    }
    if !kept.is_empty() {
        request.extensions_mut().insert(KeptAsStored(kept));
    }
    boxes.into_request(request);
    request.extensions_mut().insert(Words::default());

    Ok(match contained(resource.update(request, id, &values).await)? {
        Ok(Some(Ok(()))) => Put::Done,
        Ok(None) => Put::Gone,
        Ok(Some(Err(invalid))) | Err(invalid) if invalid.is_stale() => Put::Stale,
        Ok(Some(Err(invalid))) | Err(invalid) => Put::Refused(invalid.on_a_form(fields)),
    })
}

/// `PUT {admin}/{resource}/{id}/edit`: saves a record, then shows its edit screen again.
pub async fn update<U: AdminUser>(
    auth: Auth<U>,
    Params((slug, id)): Params<(String, String)>,
    mut request: Request,
) -> laravel::Result<Redirect> {
    let resource = resource(&request, &slug).await?;
    let noun = resource.noun().0;
    let access = authorize(&request, resource.capability(Action::Edit))
        .await
        .map_err(|error| out_of_reach(&request, error, noun))?;
    access.answers_within(PAGE_TIME);
    if !resource.editable() || !bounded(&id) {
        laravel::abort!(404);
    }
    if let Some(confirm) = confirm::needed(&*resource, &request, &edit_address(&slug, &id)).await? {
        return Ok(confirm);
    }
    // Whether the record is there, and this person's to edit, comes before anything is said
    // about the values.
    let found = resource.find(&request, &id).await;
    let Some(found) = found.map_err(|error| out_of_reach(&request, error, noun))? else {
        return Err(gone(&request, noun));
    };
    let form = edit_address(&slug, &id);
    let Ok(mut sent) = request.parse::<Save>() else {
        return Ok(refuse(form, &misshapen()));
    };
    let fields = fields_of(&*resource, &request, Some(&id)).await?;
    let autosaved = sent.autosave.take();
    match put(&auth, &*resource, &mut request, &id, (&fields, &found), sent).await? {
        Put::Done => {}
        Put::Gone => return Err(gone(&request, noun)),
        Put::Stale => return saved_by_another(&request, noun, form),
        Put::Refused(invalid) => return Ok(refuse(form, &invalid)),
    }
    // What was kept of this form until now is the record's.
    history::ended(&*resource, &access, &request, (&id, autosaved.as_deref())).await;
    request
        .session()?
        .flash(NOTICE, done(&*resource, &request, &id, "updated"));

    Ok(Redirect::to(form))
}

/// What the open form says whose record is not there any more: deleted, or in the Trash, say.
fn gone(request: &Request, noun: &str) -> laravel::Error {
    no_longer(request, StatusCode::NOT_FOUND, noun, "isn't there")
}

/// What it says where `error` is that the record is gone or that somebody may not change it any more. Any other is left as it is.
fn out_of_reach(request: &Request, error: laravel::Error, noun: &str) -> laravel::Error {
    match error.status() {
        StatusCode::NOT_FOUND => gone(request, noun),
        // What it says itself is for the log.
        StatusCode::FORBIDDEN => {
            no_longer(request, StatusCode::FORBIDDEN, noun, "isn't yours to change").context(format!("{error:#}"))
        }
        _ => error,
    }
}

/// The form stays as it stands with these words, since what was typed into it is nowhere else. A program has no form.
fn no_longer(request: &Request, status: StatusCode, noun: &str, why: &str) -> laravel::Error {
    let mut words = format!("This {noun} {why} any more, so nothing was saved.");
    if !request.expects_json() {
        words.push_str(" What you typed is still here: copy it before you leave this page.");
    }

    Said::nothing(status, words)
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

pub(crate) fn refused(status: u16, message: impl Into<String>) -> Response {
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

/// What an upload is told when its sender, who is let in, may add no files where it is sent to. It is said here alone: a
/// page can't tell such a `403` from the one of somebody whose session has ended.
const MAY_ADD_NONE: &str = "Sorry, you are not allowed to upload files.";

/// What an upload is told at a screen that asks for the password again, when it was typed too
/// long ago.
pub(crate) const UNCONFIRMED: &str = "Type your password again first: reload the page and you are asked for it.";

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
            && confirm::needed(*resource, &request, form).await?.is_some()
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

        match door.open(request, next).await {
            Err(error) if error.status() == 403 => Ok(refused(403, MAY_ADD_NONE)),
            answered => answered,
        }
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
pub(crate) fn says_multipart(headers: &HeaderMap) -> bool {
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

/// Whether a browser says that it sends the request from one of this site's own pages, where no session can be
/// asked for its token. Over plain HTTP under a name it says so in `Origin` alone.
pub(crate) fn is_sent_from_here(request: &Request) -> bool {
    if request.headers().contains_key("sec-fetch-site") {
        return proves_origin(request).unwrap_or(false);
    }

    request
        .header("origin")
        .and_then(|origin| origin.split_once("://"))
        .is_some_and(|(_, from)| Some(from) == request.header("host"))
}

/// Whether `sent` is the session's token. They are compared whole, without telling where they
/// first differ, and a session that has no token has none to match.
fn is_token(sent: &str, sessions: &str) -> bool {
    !sessions.is_empty() && bool::from(sent.as_bytes().ct_eq(sessions.as_bytes()))
}

/// The cookie the framework keeps the session's token in for a page's script to send back.
pub(crate) const XSRF_COOKIE: &str = "XSRF-TOKEN";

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
        Ok(match unproven(&request)? {
            Some(refusal) => refusal,
            None => next.run(request).await,
        })
    }
}

/// What a form with files is answered that doesn't prove where it comes from, and nothing for any other request.
pub(crate) fn unproven(request: &Request) -> laravel::Result<Option<Response>> {
    // Whatever the method: the framework reads the body of any request whose handler takes
    // the request, one that only reads included, and no visit of a browser's carries a form.
    let is_unproven = says_multipart(request.headers()) && !proves_origin(request)?;

    Ok(is_unproven.then(|| refused(403, UNPROVEN)))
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
    arrived.answers_within(UPLOAD_TIME);
    if !arrived
        .now::<U>()
        .await?
        .can(resource.capability(Action::Create))
        .await?
    {
        return Ok(refused(403, MAY_ADD_NONE));
    }
    let Some(uploads) = resource.uploads() else {
        laravel::abort!(404);
    };
    if confirm::needed(&*resource, &request, &settings().url(&format!("{slug}/new")))
        .await?
        .is_some()
    {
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
    // The file is here whole. What follows takes as long as its store does, with a connection held meanwhile: it is counted.
    let Some(place) = UploadPlace::of(&request) else {
        laravel::abort!(404);
    };
    let Some(leave) = arrived.a_connection_for_a_file().await? else {
        return Ok(refused(429, BUSY).with_header(header::RETRY_AFTER, "1"));
    };
    place.may_hold(leave);
    Ok(match contained(resource.upload(&request, &file).await)? {
        Ok(Ok(row)) => answer(
            201,
            Taken {
                row: Some(row.seen_at(None, false)),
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

    /// Neither is a failure: nothing was changed, and whoever sent it is told so above what they typed.
    #[laravel::test(app = crate::tests::application)]
    async fn what_was_refused_for_the_moment_is_told_as_a_message() {
        let full = crate::access::Turns::of_nobody_waiting();
        let turn = full.take_one_of(1, "7").await.unwrap();
        let Err(refused) = full.take_one_of(1, "7").await else {
            panic!("two have the one turn")
        };
        drop(turn);
        let told = contained::<()>(Err(refused)).unwrap().unwrap_err();
        assert!(
            told.0[crate::resource::FORM].contains("nothing was changed"),
            "{:?}",
            told.0
        );

        let held = laravel::Error::new(503, Held).context("what the change was about");
        let told = contained::<()>(Err(held)).unwrap().unwrap_err();
        assert!(
            told.0[crate::resource::FORM].starts_with("Nothing was changed: "),
            "{:?}",
            told.0
        );

        let no_room = laravel::Error::new(503, crate::access::NoRoom);
        let told = contained::<()>(Err(no_room)).unwrap().unwrap_err();
        assert!(
            told.0[crate::resource::FORM].contains("nothing was changed"),
            "{:?}",
            told.0
        );

        let another = laravel::Error::new(503, std::io::Error::other("the disk is full"));
        assert_eq!(contained::<()>(Err(another)).unwrap_err().status(), 503);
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
    fn a_browser_says_where_a_form_is_sent_from() {
        let sent = |headers: &[(&'static str, &'static str)]| {
            let mut request = laravel_http::axum::http::Request::new(laravel_http::axum::body::Body::empty());
            for (name, value) in headers {
                request
                    .headers_mut()
                    .append(*name, header::HeaderValue::from_static(value));
            }

            is_sent_from_here(&Request::from_http(request))
        };
        let host = ("host", "example.test:8000");

        assert!(sent(&[host, ("sec-fetch-site", "same-origin")]));
        assert!(sent(&[host, ("origin", "http://example.test:8000")]));
        for from in [
            "http://other.test",
            "http://example.test",
            "http://example.test:8000.other.test",
            "null",
            "",
        ] {
            assert!(!sent(&[host, ("origin", from)]), "{from}");
        }
        assert!(!sent(&[host]));
        assert!(!sent(&[]));
        // What the browser says of the site counts before anything else, and it says it once.
        let own = ("origin", "http://example.test:8000");
        assert!(!sent(&[host, own, ("sec-fetch-site", "cross-site")]));
        assert!(!sent(&[
            host,
            own,
            ("sec-fetch-site", "same-origin"),
            ("sec-fetch-site", "cross-site")
        ]));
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

    /// What a number field hands on for what was `typed`, or what is wrong.
    fn number(field: &Field, typed: &str, held: Option<&str>) -> Result<String, String> {
        let held = held.map(|held| Values::from([("room".to_owned(), held.to_owned())]));
        let fields = std::slice::from_ref(field);

        clean(fields, sent([("room", typed)]), held.is_none(), held.as_ref(), false)
            .map(|values| values["room"].clone())
            .map_err(|invalid| invalid.0["room"].clone())
    }

    #[test]
    fn a_number_is_digits_in_one_spelling_and_nothing_is_guessed() {
        let room = Field::number("room", "Room").between(-20, 1000);
        for (typed, taken) in [
            ("", ""),
            ("  \t ", ""),
            ("0", "0"),
            ("1000", "1000"),
            ("-20", "-20"),
            (" 12 ", "12"),
            ("\u{a0}12\u{2003}", "12"),
            ("007", "7"),
            ("-007", "-7"),
            ("-0", "0"),
            ("000", "0"),
            ("0000000000000000000000000000000000000012", "12"),
        ] {
            assert_eq!(number(&room, typed, None).as_deref(), Ok(taken), "{typed:?}");
        }
        for wrong in [
            "1.5",
            "1,5",
            "1.0",
            "1,000",
            "1.000",
            "1'000",
            "1 000",
            "1\u{a0}000",
            "1\u{202f}000",
            "1e3",
            "1E3",
            "0x10",
            "1_000",
            "+5",
            "-",
            "--5",
            "5-",
            "- 5",
            "−5",
            "–5",
            "١٢",
            "１２",
            "½",
            "twelve",
            "12 people",
            "NaN",
            "1\n2",
            "1\u{0}2",
            "1\u{200b}2",
            "\u{202e}12",
        ] {
            assert_eq!(
                number(&room, wrong, None),
                Err("Enter a whole number for Room, in the digits 0 to 9.".to_owned()),
                "{wrong:?}"
            );
        }
    }

    #[test]
    fn a_number_past_an_end_of_its_range_is_told_which() {
        let field = || Field::number("room", "Room");
        let (long, low) = ("9".repeat(400), format!("-{}", "9".repeat(400)));
        for (field, typed, wrong) in [
            (field().between(1, 50), "0", "Room can't be less than 1."),
            (field().between(1, 50), "-5", "Room can't be less than 1."),
            (field().between(1, 50), "51", "Room can't be more than 50."),
            (field().between(1, 50), &long, "Room can't be more than 50."),
            (field().between(1, 50), &low, "Room can't be less than 1."),
            // One more than 64 bits hold is no number that is stored in its place.
            (
                field().between(i64::MIN, i64::MAX),
                "9223372036854775808",
                "Room can't be more than 9223372036854775807.",
            ),
            (
                field().between(i64::MIN, i64::MAX),
                "-9223372036854775809",
                "Room can't be less than -9223372036854775808.",
            ),
            // What an `integer` column holds, where nobody said a range.
            (field(), "2147483648", "Room can't be more than 2147483647."),
            (field(), "-1", "Room can't be less than 0."),
            // The two the other way round are the same range.
            (field().between(50, 1), "51", "Room can't be more than 50."),
            (field().between(50, 1), "0", "Room can't be less than 1."),
            // `max` is the longest text elsewhere. Here it is the largest number.
            (field().max(50), "51", "Room can't be more than 50."),
            // Below the smallest it takes the smallest down to it, so that something is left to type.
            (field().between(10, 100).max(5), "6", "Room can't be more than 5."),
            (field().between(10, 100).max(5), "4", "Room can't be less than 5."),
        ] {
            assert_eq!(number(&field, typed, None), Err(wrong.to_owned()), "{typed}");
        }
        for (field, typed) in [
            (field().between(1, 50), "1"),
            (field().between(1, 50), "50"),
            (field().between(7, 7), "7"),
            (field(), "2147483647"),
            (field().between(i64::MIN, i64::MAX), "9223372036854775807"),
            (field().between(i64::MIN, i64::MAX), "-9223372036854775808"),
            (field().max(50), "50"),
            (field().between(10, 100).max(5), "5"),
        ] {
            assert_eq!(number(&field, typed, None).as_deref(), Ok(typed));
        }
    }

    #[test]
    fn a_number_is_required_as_any_field_is_and_kept_as_the_record_holds_it() {
        let room = Field::number("room", "Room").between(1, 50);
        for empty in ["", "  "] {
            assert_eq!(
                number(&room.clone().required(), empty, None),
                Err("Room is required.".to_owned())
            );
            assert_eq!(number(&room, empty, Some("70")).as_deref(), Ok(""), "it may be emptied");
        }
        // Stored before the range, or by something else: sent back as it is, it stays.
        for held in ["70", "007", "1.5", "many"] {
            assert_eq!(number(&room, held, Some(held)).as_deref(), Ok(held));
        }
        // Changed, it is judged, whatever the record holds.
        assert_eq!(
            number(&room, "69", Some("70")),
            Err("Room can't be more than 50.".to_owned())
        );
        assert_eq!(
            number(&room, "1.6", Some("1.5")),
            Err("Enter a whole number for Room, in the digits 0 to 9.".to_owned())
        );
        // A range is a number's, and nothing on another field.
        let name = Field::text("room", "Room").between(1, 5);
        assert_eq!(number(&name, "Hall 7", None).as_deref(), Ok("Hall 7"));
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
