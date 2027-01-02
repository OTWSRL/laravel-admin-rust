//! A settings screen a package asks for by naming its fields: the admin draws it, asks for the
//! password, judges what was typed, and hands the values back.
//!
//! The admin keeps no settings. Where the values are kept is the package's: a table of its own,
//! or a settings package of the application's (`laravel-settings` is the port of Spatie's).
//!
//! ```ignore
//! struct NewsletterSettings;
//!
//! impl SettingsScreen for NewsletterSettings {
//!     fn slug(&self) -> &str {
//!         "newsletter"
//!     }
//!
//!     fn label(&self) -> &str {
//!         "Newsletter"
//!     }
//!
//!     fn capability(&self) -> &str {
//!         "manage_newsletter"
//!     }
//!
//!     async fn groups(&self, _: &Request) -> laravel::Result<Vec<Group>> {
//!         Ok(vec![
//!             Group::new("Sending")
//!                 .field(Field::select("by", "Send by", [("mail", "Email"), ("http", "A web service")]).initial("mail"))
//!                 .field_when(Field::text("address", "Its address").required(), When::is("by", "http")),
//!         ])
//!     }
//!
//!     async fn load(&self) -> laravel::Result<Values> {
//!         read_newsletter_settings().await
//!     }
//!
//!     async fn save(&self, values: Values, _by: &Person) -> laravel::Result<Result<(), Invalid>> {
//!         if values.get("address").is_some_and(|address| !address.starts_with("https://")) {
//!             return Ok(Err(Invalid::field("address", "The address starts with https://.")));
//!         }
//!         write_newsletter_settings(&values).await?;
//!
//!         Ok(Ok(()))
//!     }
//! }
//!
//! // In a provider's `register`, or the application's `with_services`:
//! app.admin().settings(NewsletterSettings);
//! ```

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use laravel::auth::Auth;
use laravel::inertia::{self, props};
use laravel::prelude::*;
use serde::Serialize;

use crate::access::{Access, Room, actor_now, authorize, manager_now, to_the_end};
use crate::behind::{FOR_A_PACKAGE, TookTooLong, at_most, one_after_another};
use crate::confirm;
use crate::form::{
    Chooser, Chosen, UNCONFIRMED, changed_since, clean, contained, library_for, misshapen, no_such_choice,
    no_such_file, not_of_the_library, refuse, refused, unreadable_choice,
};
use crate::http::{NOTICE, PAGE_TIME, local, settings};
use crate::library::{Library, library_of, take_files};
use crate::list::{as_a_document, pictures};
use crate::registry::Admin;
use crate::resource::{
    Field, FieldKind, Invalid, Notice, Values, fingerprint, for_the_page, is_key, looked_up, sealed, shown,
};
use crate::section::{Asks as Password, password};
use crate::sign_in::{Pending, Person};
use crate::user::AdminUser;

/// How long a screen has to check its values with nothing held, in seconds: it may have to ask a
/// service.
const CHECK_TAKES: i64 = 20;

/// What is wrong with the person's own password, in the form's errors. No field of a screen can have
/// this name.
pub(crate) const OWN_PASSWORD: &str = "_password";

/// A settings screen. Register it with [`Admin::settings`](crate::Admin::settings).
///
/// It is at `{admin}/settings/{slug}`, and its item in the menu shows for whoever holds
/// [`capability`](Self::capability).
pub trait SettingsScreen: Send + Sync + 'static {
    /// The screen's name in its address: lowercase letters, digits, `-` and `_`. No two screens
    /// have one.
    fn slug(&self) -> &str;

    /// Its heading, and its name in the menu.
    fn label(&self) -> &str;

    /// The capability it takes to see it and to save it: a permission of the application's
    /// guard, which the package registers with [`Admin::capability`](crate::Admin::capability).
    fn capability(&self) -> &str;

    /// Whether it is only for people who manage users: for settings that decide who may sign in,
    /// or what they may do.
    fn managers_only(&self) -> bool {
        false
    }

    /// When the person types their own password for this screen: see [`Asks`](crate::Asks).
    ///
    /// Unless a screen says otherwise it is asked for as the Users screen asks for it, before the
    /// screen opens and before a save, when it wasn't typed in the last fifteen minutes. With
    /// [`EachTime`](crate::Asks::EachTime) the form has a box for it and every save takes it, whatever
    /// the application switched off: for settings that take a protection away from others. A screen
    /// whose settings are worth nothing to a thief says [`Never`](crate::Asks::Never).
    fn asks(&self) -> Password {
        Password::Lately
    }

    /// The fields, in their groups. A field's default is its [`initial`](Field::initial) value,
    /// which counts until a value is stored. A choice of roles is a
    /// [`checklist`](Field::checklist) of [`role_choices`](crate::role_choices).
    ///
    /// A field is a text, an address, a password, several lines, a number, a colour, a drop-down, tick
    /// boxes, a time, a choice that is searched for or a file of the admin's library:
    /// [`text`](Field::text), [`email`](Field::email), [`password`](Field::password),
    /// [`textarea`](Field::textarea), [`number`](Field::number), [`color`](Field::color),
    /// [`select`](Field::select), [`checkbox`](Field::checkbox), [`checklist`](Field::checklist),
    /// [`date_time`](Field::date_time), [`lookup`](Field::lookup) and
    /// [`attachment`](Field::attachment). The screen doesn't open with another kind.
    ///
    /// **A [`lookup`](Field::lookup)** is given the choices for this request: what
    /// [`searched`](crate::searched) says was typed into its box, or the first few. Only choices that
    /// this person may see are offered, by value and by name. The one that is stored has to be among
    /// them to be shown by its name. Where it isn't, the page says that there is one that isn't in this
    /// person's list, and nothing else of it. [`allows_choice`](Self::allows_choice) is asked about what
    /// is chosen.
    ///
    /// **An [`attachment`](Field::attachment)** is an id of the library's, as text, and empty for none.
    /// The admin finds the file behind it and shows it: neither [`Library`](crate::Library) nor
    /// [`shows`](Field::shows) is needed here. Whoever may not see the library has no such field.
    ///
    /// ```
    /// # use laravel::prelude::Request;
    /// # use otwdesign_admin::{Invalid, Person, SettingsScreen, Values};
    /// use otwdesign_admin::{Field, Group, searched};
    ///
    /// # struct Site;
    /// # impl Site {
    /// #     async fn pages_for(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<(String, String)>> { Ok(vec![]) }
    /// #     async fn is_offered(&self, _: &Request, _: &str) -> laravel::Result<bool> { Ok(true) }
    /// # }
    /// # impl SettingsScreen for Site {
    /// #     fn slug(&self) -> &str { "site" }
    /// #     fn label(&self) -> &str { "Site" }
    /// #     fn capability(&self) -> &str { "manage_site" }
    /// async fn groups(&self, request: &Request) -> laravel::Result<Vec<Group>> {
    ///     // The pages this person may see: the one that is stored first, then up to a hundred by what was typed.
    ///     let pages = self.pages_for(request, searched(request, "home").as_deref()).await?;
    ///
    ///     Ok(vec![
    ///         Group::new("Your site")
    ///             .field(Field::attachment("logo", "Logo").pictures())
    ///             .field(Field::lookup("home", "Homepage", pages)),
    ///     ])
    /// }
    ///
    /// async fn allows_choice(&self, request: &Request, _key: &str, value: &str) -> laravel::Result<bool> {
    ///     self.is_offered(request, value).await
    /// }
    /// #     async fn load(&self) -> laravel::Result<Values> { Ok(Values::new()) }
    /// #     async fn save(&self, _: Values, _: &Person) -> laravel::Result<Result<(), Invalid>> { Ok(Ok(())) }
    /// # }
    /// ```
    fn groups(&self, request: &Request) -> impl Future<Output = laravel::Result<Vec<Group>>> + Send;

    /// Whether `value` is a choice this person may make in the [lookup](Field::lookup) field `key`.
    ///
    /// A lookup's page is sent some of its choices, so the admin can't hold the value that comes back
    /// to them as it holds a drop-down's. It asks here instead, before [`check`](Self::check), for each
    /// lookup in which somebody chose, and a no goes back to the screen as that field's problem with
    /// nothing stored. **The answer is no until the screen says otherwise**: one that has a lookup and
    /// leaves this out can store no choice at all, which shows the first time it is saved.
    ///
    /// Answer from what [`groups`](Self::groups) would offer this person: look the value up with the
    /// same condition, as this request, by its exact value. `value` is a line of plain text within the
    /// field's length and nothing more is known about it. A choice that is left as it is stored isn't
    /// asked about, unless this person wasn't shown which it is: then an answer of its own would tell
    /// them.
    ///
    /// The answer is for the moment the admin asks. A screen whose choices can be taken away looks
    /// again in [`save`](Self::save), and answers [`Invalid::field`] for the same field when the choice
    /// is gone.
    fn allows_choice(
        &self,
        request: &Request,
        key: &str,
        value: &str,
    ) -> impl Future<Output = laravel::Result<bool>> + Send {
        let _ = (request, key, value);

        async { Ok(false) }
    }

    /// The stored values, by field. A field without one has its default.
    fn load(&self) -> impl Future<Output = laravel::Result<Values>> + Send;

    /// Says what is wrong with the values, before anything is held for the save. It has twenty
    /// seconds, and is the place for what takes a while: asking a service whether a key works.
    /// Nothing is written here, and nothing it answered is certain to be so still when
    /// [`save`](Self::save) runs.
    ///
    /// The values are the ones `save` is handed after it, judged in the same way. When somebody
    /// else's save comes in between, they are not saved.
    fn check(&self, values: &Values, by: &Person) -> impl Future<Output = laravel::Result<Result<(), Invalid>>> + Send {
        let _ = (values, by);

        async { Ok(Ok(())) }
    }

    /// Stores the values, or says what is wrong with them. `by` is who saves them.
    ///
    /// By now the admin has judged each value by its field: one of a drop-down's choices, no
    /// longer than its length, there when it is required. A drop-down that is neither
    /// [`required`](Field::required) nor starts on a choice ([`initial`](Field::initial)) can be
    /// left on "none", which is the empty text here. A field that doesn't show for the
    /// choices made ([`Group::field_when`]) is not judged and comes as it is stored. A password
    /// is never sent to the page: left empty it is missing here, which means "as it was".
    ///
    /// A file of the library and a lookup's choice come as they are stored too, unless somebody chose
    /// another or none. So all of `values` can be stored, also when whoever saves wasn't shown one of
    /// them: a message that goes back to them doesn't name such a value. Whoever chose a file may see the
    /// library still, behind the lock.
    ///
    /// It runs inside a transaction of the admin's, which is undone when this fails or refuses. A
    /// save that was kept is a line in the log, with who made it and the screen, and no value.
    /// The lock on every change to users and roles is held in it, and the person's rights were
    /// read again behind that lock. So two saves come one after the other, and the second finds
    /// the settings changed and saves nothing.
    ///
    /// Everybody's change waits behind that lock, so this and the [`load`](Self::load) in front of
    /// it have three seconds together. What takes longer is given up and undone. Whatever may be
    /// slow, a service that is asked something, belongs in [`check`](Self::check).
    fn save(&self, values: Values, by: &Person) -> impl Future<Output = laravel::Result<Result<(), Invalid>>> + Send;
}

/// Some fields of a settings screen under a heading.
#[derive(Debug, Clone, Serialize)]
pub struct Group {
    title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<String>,
    fields: Vec<Shows>,
}

#[derive(Debug, Clone, Serialize)]
struct Shows {
    field: Field,
    #[serde(skip_serializing_if = "Option::is_none")]
    when: Option<When>,
}

impl Group {
    /// A group with a heading, and no fields yet.
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            text: None,
            fields: Vec::new(),
        }
    }

    /// Says something under the heading.
    #[must_use]
    pub fn text(mut self, text: impl Into<String>) -> Self {
        self.text = Some(text.into());
        self
    }

    /// Adds a field.
    #[must_use]
    pub fn field(mut self, mut field: Field) -> Self {
        let when = field.when.take();
        self.fields.push(Shows { field, when });
        self
    }

    /// Adds a field that shows only while `when` holds.
    #[must_use]
    pub fn field_when(self, field: Field, when: When) -> Self {
        self.field(field.when(when))
    }
}

/// For which choices a field shows: see [`Field::when`] and [`Group::field_when`].
///
/// ```
/// use otwdesign_admin::When;
///
/// // While `by` is `http`.
/// let _ = When::is("by", "http");
/// // While `by` is `http` and the box `signs` is ticked.
/// let _ = When::is("by", "http").and(When::is("signs", "1"));
/// // While `by` is one of two.
/// let _ = When::is("by", "http").or(When::is("by", "queue"));
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum When {
    /// The field of this key has this value: a drop-down's choice, `1` for a box that is ticked
    /// and the empty text for one that isn't. The field stands before the one that asks. While
    /// that field doesn't show itself, this doesn't hold.
    Is(String, String),
    /// Each of these holds.
    All(Vec<When>),
    /// One of these holds, or more.
    Any(Vec<When>),
}

impl When {
    /// While the field `key` has `value`: see [`When::Is`].
    pub fn is(key: impl Into<String>, value: impl Into<String>) -> Self {
        Self::Is(key.into(), value.into())
    }

    /// While both hold.
    #[must_use]
    pub fn and(self, other: Self) -> Self {
        Self::All(vec![self, other])
    }

    /// While either holds.
    #[must_use]
    pub fn or(self, other: Self) -> Self {
        Self::Any(vec![self, other])
    }

    /// Whether it holds for `values`, which has the fields that show.
    pub(crate) fn holds(&self, values: &Values) -> bool {
        match self {
            Self::Is(key, value) => values.get(key).is_some_and(|now| now == value),
            Self::All(all) => all.iter().all(|when| when.holds(values)),
            Self::Any(any) => any.iter().any(|when| when.holds(values)),
        }
    }

    /// The fields it asks about.
    pub(crate) fn keys(&self) -> Vec<&str> {
        match self {
            Self::Is(key, _) => vec![key],
            Self::All(of) | Self::Any(of) => of.iter().flat_map(Self::keys).collect(),
        }
    }
}

/// A [`SettingsScreen`] behind a pointer.
pub(crate) trait AnyScreen: Send + Sync {
    fn slug(&self) -> &str;
    fn label(&self) -> &str;
    fn capability(&self) -> &str;
    fn managers_only(&self) -> bool;
    fn asks(&self) -> Password;
    fn groups<'a>(&'a self, request: &'a Request) -> Pending<'a, Vec<Group>>;
    fn allows_choice<'a>(&'a self, request: &'a Request, key: &'a str, value: &'a str) -> Pending<'a, bool>;
    fn load(&self) -> Pending<'_, Values>;
    fn check<'a>(&'a self, values: &'a Values, by: &'a Person) -> Pending<'a, Result<(), Invalid>>;
    fn save<'a>(&'a self, values: Values, by: &'a Person) -> Pending<'a, Result<(), Invalid>>;
}

impl<S: SettingsScreen> AnyScreen for S {
    fn slug(&self) -> &str {
        SettingsScreen::slug(self)
    }

    fn label(&self) -> &str {
        SettingsScreen::label(self)
    }

    fn capability(&self) -> &str {
        SettingsScreen::capability(self)
    }

    fn managers_only(&self) -> bool {
        SettingsScreen::managers_only(self)
    }

    fn asks(&self) -> Password {
        SettingsScreen::asks(self)
    }

    fn groups<'a>(&'a self, request: &'a Request) -> Pending<'a, Vec<Group>> {
        Box::pin(SettingsScreen::groups(self, request))
    }

    fn allows_choice<'a>(&'a self, request: &'a Request, key: &'a str, value: &'a str) -> Pending<'a, bool> {
        Box::pin(SettingsScreen::allows_choice(self, request, key, value))
    }

    fn load(&self) -> Pending<'_, Values> {
        Box::pin(SettingsScreen::load(self))
    }

    fn check<'a>(&'a self, values: &'a Values, by: &'a Person) -> Pending<'a, Result<(), Invalid>> {
        Box::pin(SettingsScreen::check(self, values, by))
    }

    fn save<'a>(&'a self, values: Values, by: &'a Person) -> Pending<'a, Result<(), Invalid>> {
        Box::pin(SettingsScreen::save(self, values, by))
    }
}

/// What is wrong with a screen's fields, for the developer whose they are.
fn problem(groups: &[Group]) -> Option<String> {
    let mut choices: BTreeSet<&str> = BTreeSet::new();
    let mut keys: BTreeSet<&str> = BTreeSet::new();
    for Shows { field, when } in groups.iter().flat_map(|group| &group.fields) {
        let key = field.key.as_str();
        if !is_key(key) {
            return Some(format!(
                "a field named `{key}`, but a field's name is lowercase letters, digits and `_`, starting with a letter"
            ));
        }
        if !keys.insert(key) {
            return Some(format!("two fields named `{key}`"));
        }
        if matches!(field.kind, FieldKind::Tags(_) | FieldKind::RichText) {
            return Some(format!("the field `{key}`, of a kind a settings screen doesn't draw"));
        }
        if let Some((_, value)) = unreadable_choice(std::slice::from_ref(field)) {
            return Some(format!(
                "the field `{key}` with the choice `{value}`, but a tick box's value is not empty and has no comma or \
                 outer space in it"
            ));
        }
        let asked = when.iter().flat_map(When::keys).find(|asked| !choices.contains(asked));
        if let Some(asked) = asked {
            return Some(format!(
                "the field `{key}`, which shows by the value of `{asked}`, but that is no drop-down or tick box that \
                 stands before it"
            ));
        }
        if matches!(field.kind, FieldKind::Select(_) | FieldKind::Checkbox) {
            choices.insert(key);
        }
    }

    None
}

/// The fields of all `groups`.
fn each(groups: &[Group]) -> impl Iterator<Item = &Field> {
    groups
        .iter()
        .flat_map(|group| group.fields.iter().map(|shows| &shows.field))
}

/// What was stored, with the default of every field that has nothing stored.
fn with_defaults(groups: &[Group], mut stored: Values) -> Values {
    for field in each(groups) {
        stored.entry(field.key.clone()).or_insert_with(|| field.initial.clone());
    }

    stored
}

/// Whether the page names what `field` holds to the person it is for: a lookup's `value` is named by the choices they were
/// given. Of one that isn't among them they are told that there is one, and no more.
fn is_named(field: &Field, value: &str) -> bool {
    match &field.kind {
        FieldKind::Lookup(options) => value.is_empty() || options.iter().any(|(option, _)| option == value),
        _ => true,
    }
}

/// What a form was judged to.
struct Judged {
    /// A value for every field.
    values: Values,
    /// The keys of the fields in which somebody chose a file of the library, or searched and chose.
    chosen: BTreeSet<String>,
}

/// Judges what was typed, and answers with a value for every field: what was typed in the ones
/// that show, and what is stored in the others.
///
/// A file and a searched choice that the form doesn't send are the ones that are stored: every save is one of the whole
/// screen, and the page sends neither where nobody touched it. For whoever may not see the library (`sees_files`) there is no
/// field for a file. An id that they send is refused, also the one that is stored: another answer would tell them which that is.
fn judged(
    groups: &[Group],
    mut sent: BTreeMap<String, Option<String>>,
    stored: &Values,
    sees_files: bool,
) -> Result<Judged, Invalid> {
    // What shows so far, for the conditions of what comes after.
    let mut showing = Values::new();
    let mut values = Values::new();
    let mut chosen = BTreeSet::new();
    let mut invalid = Invalid::default();
    for Shows { field, when } in groups.iter().flat_map(|group| &group.fields) {
        let held = || stored.get(&field.key).cloned().unwrap_or_default();
        if when.as_ref().is_some_and(|when| !when.holds(&showing)) {
            if field.kind != FieldKind::Password {
                values.insert(field.key.clone(), held());
            }
            continue;
        }
        if field.disabled {
            showing.insert(field.key.clone(), held());
            values.insert(field.key.clone(), held());
            continue;
        }
        // A field that was emptied is there, and holds nothing.
        let typed = sent.remove(&field.key);
        let is_chosen = matches!(field.kind, FieldKind::Attachment | FieldKind::Lookup(_));
        let is_theirs = sees_files || field.kind != FieldKind::Attachment;
        if !is_theirs && typed.iter().flatten().any(|typed| !typed.trim().is_empty()) {
            invalid = invalid.and(&field.key, no_such_file(field));
            continue;
        }
        if !is_theirs || (is_chosen && typed.is_none() && !held().is_empty()) {
            values.insert(field.key.clone(), held());
            continue;
        }
        // A value this person wasn't shown is judged as any other, also when it is the one that is stored.
        let known = is_named(field, &held()).then_some(stored);
        let typed = BTreeMap::from([(field.key.clone(), typed.flatten())]);
        match clean(std::slice::from_ref(field), typed, false, known, false) {
            Ok(cleaned) => {
                let mut value = cleaned.get(&field.key).cloned().unwrap_or_default();
                // Nothing typed is no password: it stays as it was.
                if field.kind == FieldKind::Password && value.is_empty() {
                    continue;
                }
                let is_asked_about = field.kind == FieldKind::Attachment || known.is_none() || value != held();
                if is_chosen && !value.is_empty() && is_asked_about {
                    chosen.insert(field.key.clone());
                }
                showing.insert(field.key.clone(), value.clone());
                values.insert(field.key.clone(), std::mem::take(&mut value));
            }
            Err(problems) => {
                // For the conditions after it, a choice that isn't one is no choice.
                for (key, message) in problems.0 {
                    invalid = invalid.and(key, message);
                }
            }
        }
    }

    if invalid.0.is_empty() {
        Ok(Judged { values, chosen })
    } else {
        Err(invalid)
    }
}

/// What is wrong with what somebody `chosen` in `typed`: each that isn't theirs to choose. The library is asked once for all
/// of its files, and the screen for each of the others.
async fn not_theirs(
    screen: &dyn AnyScreen,
    request: &Request,
    typed: &Typed,
    judged: &Judged,
) -> laravel::Result<Invalid> {
    let (files, choices): (Vec<&Field>, Vec<&Field>) = typed
        .chosen(judged)
        .partition(|field| field.kind == FieldKind::Attachment);
    let files: Vec<Chosen<'_>> = files
        .into_iter()
        .map(|field| Chosen {
            name: field.key.clone(),
            field,
            id: &judged.values[&field.key],
        })
        .collect();
    let mut invalid = not_of_the_library(request, &files).await?;
    for field in choices {
        let value = &judged.values[&field.key];
        if !screen.allows_choice(request, &field.key, value).await? {
            invalid = invalid.and(&field.key, no_such_choice(field));
        }
    }

    Ok(invalid)
}

fn address(slug: &str) -> String {
    settings().url(&format!("settings/{slug}"))
}

/// The screen of `slug`, for someone who may use it.
async fn screen(request: &Request, slug: &str) -> laravel::Result<(Arc<dyn AnyScreen>, Access)> {
    let admin = laravel::resolve::<Admin>().await?;
    let Some(screen) = admin.screens().all().into_iter().find(|screen| screen.slug() == slug) else {
        laravel::abort!(404);
    };
    let access = authorize(request, screen.capability()).await?;
    if screen.managers_only() && !access.manages().await? {
        laravel::abort!(403);
    }

    Ok((screen, access))
}

async fn groups_of(screen: &dyn AnyScreen, request: &Request) -> laravel::Result<Vec<Group>> {
    let mut groups = screen.groups(request).await?;
    if let Some(problem) = problem(&groups) {
        return Err(laravel::Error::msg(format!(
            "the admin's settings screen `{}` has {problem}",
            screen.slug()
        )));
    }
    settled(&mut groups);

    Ok(groups)
}

/// A drop-down that starts on a choice always has one: "none" isn't offered, and isn't taken.
fn settled(groups: &mut [Group]) {
    for Shows { field, .. } in groups.iter_mut().flat_map(|group| &mut group.fields) {
        field.required |= matches!(field.kind, FieldKind::Select(_)) && !field.initial.is_empty();
    }
}

/// What a form's mark is made of: the settings it was drawn from, and for a password that is stored what stands for
/// it, though the page never shows one, so that of two people who change one the second is told.
///
/// The mark goes to the browser, where anyone who has it can try values against it. So a file is in it by what stands for its
/// id, since the library may not show it to this person, and not at all where they don't see the library. A lookup's choice
/// that they weren't given is in it as one that there is.
fn drawn_from(groups: &[Group], stored: &Values, sees_files: bool) -> Values {
    let fields = fields_of(groups);
    let mut drawn = shown(&fields, stored);
    for field in &fields {
        let Some(held) = drawn.get_mut(&field.key) else {
            continue;
        };
        if field.kind == FieldKind::Attachment {
            if sees_files {
                *held = sealed(held);
            } else {
                drawn.remove(&field.key);
            }
        } else if !is_named(field, held) {
            drawn.remove(&field.key);
            drawn.insert(format!("{}-kept", field.key), String::new());
        }
    }

    drawn
}

/// Has the fields show what is `stored`, as far as it is this person's to see: each file of the `library` is asked for, all in
/// one question. What they aren't shown is taken out of `stored`, and the keys of those fields are the answer: a file that is
/// gone, out of reach or kept from them, and a choice that wasn't among theirs.
async fn show_held(
    request: &Request,
    library: Option<&Library>,
    groups: &mut [Group],
    stored: &mut Values,
) -> laravel::Result<Vec<String>> {
    let held = |field: &Field, stored: &Values| stored.get(&field.key).filter(|held| !held.is_empty()).cloned();
    let files = match library {
        Some(library) => {
            let ids: Vec<String> = each(groups)
                .filter(|field| field.kind == FieldKind::Attachment)
                .filter_map(|field| held(field, stored))
                .collect();

            library.attachments(request, &ids).await?
        }
        None => BTreeMap::new(),
    };
    let mut kept = Vec::new();
    for Shows { field, .. } in groups.iter_mut().flat_map(|group| &mut group.fields) {
        let Some(value) = held(field, stored) else {
            field.attachment = None;
            continue;
        };
        let is_shown = if field.kind == FieldKind::Attachment {
            field.attachment = files.get(&value).cloned();
            field.attachment.is_some()
        } else {
            is_named(field, &value)
        };
        if !is_shown {
            stored.insert(field.key.clone(), String::new());
            kept.push(field.key.clone());
        }
    }

    Ok(kept)
}

/// The groups as they are for whoever may not see the library: without its files, and without a group that has nothing else.
fn without_files(groups: &mut Vec<Group>) {
    groups.retain_mut(|group| {
        let had = group.fields.len();
        group.fields.retain(|shows| shows.field.kind != FieldKind::Attachment);

        !group.fields.is_empty() || had == 0
    });
}

/// The file that draws a screen of these `groups`. One with a field that is searched or takes a file of the library has a file
/// of its own, so that no other pays for what those need. Everybody who opens the screen gets the same one, also who may not
/// see the library: what is typed in a form that is open would be gone with another.
fn drawn_by(groups: &[Group]) -> String {
    let needs_more = each(groups).any(|field| matches!(field.kind, FieldKind::Lookup(_) | FieldKind::Attachment));
    if needs_more {
        local(&laravel::url::vendor_asset("admin", "settings.js")).to_owned()
    } else {
        crate::code::panels()
    }
}

fn fields_of(groups: &[Group]) -> Vec<Field> {
    each(groups).cloned().collect()
}

/// What the page is told, for the file that draws it.
#[derive(Serialize)]
struct Asks {
    action: String,
    groups: Vec<Group>,
    values: Values,
    seen: String,
    /// Whether the form has a box for the person's own password.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    password: bool,
    /// The library, for a screen with a file of it.
    #[serde(skip_serializing_if = "Option::is_none")]
    files: Option<Chooser>,
    /// The fields that hold what this person isn't shown.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    kept: Vec<String>,
}

/// What the form sends: its fields' values, by field key.
#[laravel::input]
pub struct Sent {
    values: Option<BTreeMap<String, Option<String>>>,
    /// The mark of the settings the form was drawn from.
    seen: Option<String>,
    /// The person's own password, as a JSON string, when the screen takes it with each save.
    password: Option<String>,
}

/// `GET {admin}/settings/{slug}`: a settings screen. A script that asks for JSON with `?lookup={key}&s={text}` is the search
/// box of a lookup on it, and is answered with the choices alone.
pub async fn show(Params(slug): Params<String>, request: Request) -> laravel::Result<Response> {
    let (screen, access) = screen(&request, &slug).await?;
    if request.expects_json()
        && let Some((key, _)) = looked_up(&request)
    {
        return choices(&*screen, &request, &key).await;
    }
    let action = address(&slug);
    if screen.asks() != Password::Never
        && let Some(confirm) = confirm::required(&request, &action)?
    {
        return Ok(confirm.into_response());
    }
    let mut groups = groups_of(&*screen, &request).await?;
    let src = drawn_by(&groups);
    let library = library_of(each(&groups), &access).await?;
    if let Some(library) = &library
        && let Some(document) = as_a_document(&request, library.as_resource()).await?
    {
        return Ok(document);
    }
    if library.is_none() {
        without_files(&mut groups);
    }
    let mut stored = with_defaults(&groups, screen.load().await?);
    let seen = fingerprint(&drawn_from(&groups, &stored, library.is_some()));
    let kept = show_held(&request, library.as_ref(), &mut groups, &mut stored).await?;
    let fields = fields_of(&groups);
    let title = screen.label().to_owned();
    let page = inertia::render(
        "Panel",
        props! {
            src => src,
            draw => "settings",
            title => title,
            options => Asks {
                action,
                seen,
                values: for_the_page(&fields, shown(&fields, &stored)),
                files: library_for(&request, &fields).await?,
                kept,
                groups,
                password: screen.asks() == Password::EachTime,
            },
        },
    )
    .into_response();

    match &library {
        Some(library) => pictures(page, &request, library.as_resource(), None).await,
        None => Ok(page),
    }
}

/// What the search box of the lookup `key` is answered with: this person's choices for what they typed, as pairs of a value and
/// a name. It stands behind all that the screen stands behind, and asks for no settings.
async fn choices(screen: &dyn AnyScreen, request: &Request, key: &str) -> laravel::Result<Response> {
    if screen.asks() != Password::Never && confirm::asks(request) {
        return Ok(refused(403, UNCONFIRMED));
    }
    let fields = fields_of(&groups_of(screen, request).await?);
    let found = fields.into_iter().find_map(|field| match field.kind {
        FieldKind::Lookup(options) if field.key == key => Some(options),
        _ => None,
    });
    let Some(found) = found else {
        laravel::abort!(404);
    };

    Ok(laravel::http::Json(found).into_response())
}

/// `PUT {admin}/settings/{slug}`: saves it, and shows it again.
pub async fn update<U: AdminUser>(
    auth: Auth<U>,
    Params(slug): Params<String>,
    request: Request,
) -> laravel::Result<Redirect> {
    let (screen, access) = screen(&request, &slug).await?;
    access.answers_within(PAGE_TIME);
    let form = address(&slug);
    if screen.asks() == Password::Lately
        && let Some(confirm) = confirm::required(&request, &form)?
    {
        return Ok(confirm);
    }
    let Ok(sent) = request.parse::<Sent>() else {
        return Ok(refuse(form, &misshapen()));
    };
    if screen.asks() == Password::EachTime
        && let Some(wanted) = password(&auth, &request, Password::EachTime, sent.password).await?
    {
        return Ok(refuse(form, &Invalid::field(OWN_PASSWORD, wanted)));
    }
    let Some(me) = auth.user().await? else {
        laravel::abort!(403);
    };
    let groups = groups_of(&*screen, &request).await?;
    let typed = Typed {
        sees_files: library_of(each(&groups), &access).await?.is_some(),
        groups,
        values: sent.values.unwrap_or_default(),
        seen: sent.seen.unwrap_or_default(),
    };
    let label = screen.label().to_owned();
    let saved = async {
        let judged = judge(&*screen, &typed).await?;
        let invalid = not_theirs(&*screen, &request, &typed, &judged).await?;
        if !invalid.0.is_empty() {
            return Err(invalid.into());
        }
        let by = Person::of(&me).await?;
        at_most(CHECK_TAKES, screen.check(&judged.values, &by)).await??;

        to_the_end(Room::Settings(access.clone()), |allowed| async move {
            let saved =
                one_after_another(&allowed, async || save::<U>(&*screen, &access, &typed, judged).await).await?;

            saved.said(|(), kept| {
                tracing::info!(
                    actor = access.user_id(),
                    screen = screen.slug(),
                    kept,
                    "Admin: settings were saved"
                );
            })
        })
        .await
    };
    match contained(saved.await)? {
        Ok(()) => {}
        Err(invalid) if invalid.is_stale() => return changed_since(&request, &label, form),
        Err(invalid) => return Ok(refuse(form, &invalid)),
    }
    request.session()?.flash(NOTICE, Notice::success("Settings saved."));

    Ok(Redirect::to(form))
}

/// A form that was sent, by somebody who was let in.
struct Typed {
    /// What the screen shows them.
    groups: Vec<Group>,
    /// Whether they may see the library, where the screen has a file of it.
    sees_files: bool,
    values: BTreeMap<String, Option<String>>,
    seen: String,
}

impl Typed {
    /// The fields in which somebody chose, by what the form was `judged` to.
    fn chosen<'a>(&'a self, judged: &'a Judged) -> impl Iterator<Item = &'a Field> {
        each(&self.groups).filter(|field| judged.chosen.contains(&field.key))
    }
}

/// Judges what a form sent against what is stored now. A form drawn before somebody else saved is
/// refused: it would put back what they changed.
async fn judge(screen: &dyn AnyScreen, typed: &Typed) -> laravel::Result<Judged> {
    let stored = with_defaults(&typed.groups, screen.load().await?);
    if typed.seen != fingerprint(&drawn_from(&typed.groups, &stored, typed.sees_files)) {
        return Err(Invalid::stale().into());
    }

    Ok(judged(&typed.groups, typed.values.clone(), &stored, typed.sees_files)?)
}

/// Saves behind the locks what was judged and `checked` in front of them. A refusal is an error here, so that whatever the
/// screen had written before it is undone.
async fn save<U: AdminUser>(
    screen: &dyn AnyScreen,
    access: &Access,
    typed: &Typed,
    checked: Judged,
) -> laravel::Result<()> {
    let (actor, now) = if screen.managers_only() {
        manager_now::<U>(access).await?
    } else {
        actor_now::<U>(access).await?
    };
    if !now.can(screen.capability()).await? {
        laravel::abort!(403);
    }
    // Whoever chose a file could see the library when it was judged, and may not be able to any more.
    if take_files(typed.chosen(&checked)) && Library::of(&now).await?.is_none() {
        laravel::abort!(403);
    }
    let by = Person::of(&actor).await?;
    let stored = async {
        // The settings are still the ones the form showed. What it doesn't show may have changed: then these aren't the
        // values that were checked.
        let Judged { values, .. } = judge(screen, typed).await?;
        if values != checked.values {
            return Err(Invalid::stale().into());
        }

        Ok::<_, laravel::Error>(screen.save(values, &by).await??)
    };

    at_most(FOR_A_PACKAGE, stored).await.inspect_err(|error| {
        if error.is::<TookTooLong>() {
            tracing::error!(
                screen = screen.slug(),
                "Admin: a settings screen took longer than {FOR_A_PACKAGE} seconds to store its values, so nothing was \
                 saved: what is slow belongs in its `check`, in front of the lock"
            );
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn groups() -> Vec<Group> {
        vec![
            Group::new("Sending")
                .field(Field::select("by", "By", [("mail", "Mail"), ("http", "HTTP")]).initial("mail"))
                .field_when(Field::text("address", "Address").required(), When::is("by", "http"))
                .field_when(Field::checkbox("signs", "Signs"), When::is("by", "http"))
                .field_when(
                    Field::text("key_name", "Key").required(),
                    When::is("by", "http").and(When::is("signs", "1")),
                ),
        ]
    }

    fn sent(values: &[(&str, &str)]) -> BTreeMap<String, Option<String>> {
        values
            .iter()
            .map(|(key, value)| ((*key).to_owned(), Some((*value).to_owned())))
            .collect()
    }

    #[test]
    fn a_field_that_does_not_show_is_not_judged_and_keeps_what_is_stored() {
        let groups = groups();
        let stored = with_defaults(
            &groups,
            Values::from([("address".to_owned(), "https://a.test".to_owned())]),
        );
        let typed = sent(&[("by", "mail"), ("address", "typed all the same")]);
        let values = judged(&groups, typed, &stored, true).unwrap().values;

        assert_eq!(values["by"], "mail");
        assert_eq!(values["address"], "https://a.test");
        assert_eq!(values["key_name"], "");
    }

    #[test]
    fn a_field_that_shows_is_judged() {
        let groups = groups();
        let stored = with_defaults(&groups, Values::new());
        let typed = sent(&[("by", "http"), ("signs", "1")]);
        let Err(invalid) = judged(&groups, typed, &stored, true) else {
            panic!("neither was filled in");
        };

        assert_eq!(invalid.0.keys().collect::<Vec<_>>(), ["address", "key_name"]);
    }

    /// `signs` was ticked while it showed. It doesn't now, so what waits for it doesn't either.
    #[test]
    fn a_condition_on_a_field_that_does_not_show_does_not_hold() {
        let groups = vec![
            Group::new("")
                .field(Field::checkbox("on", "On"))
                .field_when(Field::checkbox("signs", "Signs"), When::is("on", "1"))
                .field_when(Field::text("key_name", "Key").required(), When::is("signs", "1")),
        ];
        let stored = with_defaults(&groups, Values::from([("signs".to_owned(), "1".to_owned())]));

        assert!(judged(&groups, sent(&[("signs", "1")]), &stored, true).is_ok());
        assert!(judged(&groups, sent(&[("on", "1"), ("signs", "1")]), &stored, true).is_err());
    }

    #[test]
    fn a_choice_that_is_none_is_refused() {
        let groups = groups();
        let stored = with_defaults(&groups, Values::new());

        assert!(judged(&groups, sent(&[("by", "pigeon")]), &stored, true).is_err());
    }

    #[test]
    fn a_password_left_empty_is_not_handed_on() {
        let groups = vec![Group::new("").field(Field::password("secret", "Secret").optional())];
        let stored = Values::from([("secret".to_owned(), "kept".to_owned())]);

        let values = |typed: &str| {
            judged(&groups, sent(&[("secret", typed)]), &stored, true)
                .unwrap()
                .values
        };
        assert!(!values("").contains_key("secret"));
        assert_eq!(values("\" new \"")["secret"], " new ");
        let page = for_the_page(&fields_of(&groups), stored);
        assert_eq!(page, Values::from([("secret".to_owned(), String::new())]));
    }

    #[test]
    fn a_screen_says_what_is_wrong_with_its_fields() {
        let one = |field: Field| vec![Group::new("").field(field)];

        assert!(problem(&groups()).is_none());
        assert!(problem(&one(Field::text("Not a key", "A"))).is_some());
        assert!(problem(&one(Field::rich_text("body", "Body"))).is_some());
        assert!(problem(&one(Field::checklist("of", "Of", [("a,b", "AB", 0)]))).is_some());
        assert!(problem(&[one(Field::text("a", "A")), one(Field::text("a", "A"))].concat()).is_some());
        let after = Group::new("")
            .field_when(Field::text("a", "A"), When::is("by", "x"))
            .field(Field::select("by", "By", [("x", "X")]));
        assert!(problem(&[after]).unwrap().contains("stands before it"));
    }
}
