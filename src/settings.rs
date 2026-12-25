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

use laravel::db;
use laravel::inertia::{self, props};
use laravel::prelude::*;
use serde::Serialize;

use crate::access::{Access, Room, actor_now, authorize, lock_management, manager_now, to_the_end};
use crate::confirm;
use crate::form::{Save, changed_since, clean, contained, misshapen, refuse, unreadable_choice};
use crate::http::{NOTICE, settings};
use crate::registry::Admin;
use crate::resource::{Field, FieldKind, Invalid, Notice, Values, fingerprint, is_key, shown};
use crate::sign_in::{Pending, Person};
use crate::user::AdminUser;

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

    /// Whether the person types their password first, when they haven't in the last fifteen
    /// minutes. A screen whose settings are worth nothing to a thief says no.
    fn confirms_password(&self) -> bool {
        true
    }

    /// The fields, in their groups. A field's default is its [`initial`](Field::initial) value,
    /// which counts until a value is stored. A choice of roles is a
    /// [`checklist`](Field::checklist) of [`role_choices`](crate::role_choices).
    ///
    /// A field is a text, an address, a password, several lines, a drop-down, tick boxes or a
    /// time: [`text`](Field::text), [`email`](Field::email), [`password`](Field::password),
    /// [`textarea`](Field::textarea), [`select`](Field::select), [`checkbox`](Field::checkbox),
    /// [`checklist`](Field::checklist) and [`date_time`](Field::date_time). The screen doesn't
    /// open with another kind.
    fn groups(&self, request: &Request) -> impl Future<Output = laravel::Result<Vec<Group>>> + Send;

    /// The stored values, by field. A field without one has its default.
    fn load(&self) -> impl Future<Output = laravel::Result<Values>> + Send;

    /// Stores the values, or says what is wrong with them. `by` is who saves them.
    ///
    /// By now the admin has judged each value by its field: one of a drop-down's choices, no
    /// longer than its length, there when it is required. A field that doesn't show for the
    /// choices made ([`Group::field_when`]) is not judged and comes as it is stored. A password
    /// is never sent to the page: left empty it is missing here, which means "as it was".
    ///
    /// It runs inside a transaction of the admin's, which is undone when this fails or refuses. A
    /// save that was kept is a line in the log, with who made it and the screen, and no value.
    /// The lock on every change to users and roles is held in it, and the person's rights were
    /// read again behind that lock. So two saves come one after the other, and the second finds
    /// the settings changed and saves nothing.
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
    fn confirms_password(&self) -> bool;
    fn groups<'a>(&'a self, request: &'a Request) -> Pending<'a, Vec<Group>>;
    fn load(&self) -> Pending<'_, Values>;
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

    fn confirms_password(&self) -> bool {
        SettingsScreen::confirms_password(self)
    }

    fn groups<'a>(&'a self, request: &'a Request) -> Pending<'a, Vec<Group>> {
        Box::pin(SettingsScreen::groups(self, request))
    }

    fn load(&self) -> Pending<'_, Values> {
        Box::pin(SettingsScreen::load(self))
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
        if matches!(
            field.kind,
            FieldKind::Lookup(_) | FieldKind::Tags(_) | FieldKind::RichText | FieldKind::Attachment
        ) {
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

/// What was stored, with the default of every field that has nothing stored.
fn with_defaults(groups: &[Group], mut stored: Values) -> Values {
    for Shows { field, .. } in groups.iter().flat_map(|group| &group.fields) {
        stored.entry(field.key.clone()).or_insert_with(|| field.initial.clone());
    }

    stored
}

/// Judges what was typed, and answers with a value for every field: what was typed in the ones
/// that show, and what is stored in the others.
fn judged(groups: &[Group], mut sent: BTreeMap<String, Option<String>>, stored: &Values) -> Result<Values, Invalid> {
    // What shows so far, for the conditions of what comes after.
    let mut showing = Values::new();
    let mut values = Values::new();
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
        let typed = BTreeMap::from([(field.key.clone(), sent.remove(&field.key).flatten())]);
        match clean(std::slice::from_ref(field), typed, false, Some(stored), false) {
            Ok(cleaned) => {
                let mut value = cleaned.get(&field.key).cloned().unwrap_or_default();
                // Nothing typed is no password: it stays as it was.
                if field.kind == FieldKind::Password && value.is_empty() {
                    continue;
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

    if invalid.0.is_empty() { Ok(values) } else { Err(invalid) }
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
    let groups = screen.groups(request).await?;

    match problem(&groups) {
        Some(problem) => Err(laravel::Error::msg(format!(
            "the admin's settings screen `{}` has {problem}",
            screen.slug()
        ))),
        None => Ok(groups),
    }
}

/// What the page shows of `values`, and so what its fingerprint is of.
fn shows(groups: &[Group], values: &Values) -> Values {
    let fields: Vec<Field> = groups
        .iter()
        .flat_map(|group| group.fields.iter().map(|shows| shows.field.clone()))
        .collect();

    shown(&fields, values)
}

/// What the page is told, for the file that draws it.
#[derive(Serialize)]
struct Asks {
    action: String,
    groups: Vec<Group>,
    values: Values,
    seen: String,
}

/// `GET {admin}/settings/{slug}`: a settings screen.
pub async fn show(Params(slug): Params<String>, request: Request) -> laravel::Result<Response> {
    let (screen, _) = screen(&request, &slug).await?;
    let action = address(&slug);
    if screen.confirms_password()
        && let Some(confirm) = confirm::required(&request, &action)?
    {
        return Ok(confirm.into_response());
    }
    let groups = groups_of(&*screen, &request).await?;
    let values = shows(&groups, &with_defaults(&groups, screen.load().await?));
    let title = screen.label().to_owned();

    Ok(inertia::render(
        "Panel",
        props! {
            src => crate::code::panels(),
            draw => "settings",
            title => title,
            options => Asks {
                action,
                seen: fingerprint(&values),
                groups,
                values,
            },
        },
    )
    .into_response())
}

/// `PUT {admin}/settings/{slug}`: saves it, and shows it again.
pub async fn update<U: AdminUser>(Params(slug): Params<String>, request: Request) -> laravel::Result<Redirect> {
    let (screen, access) = screen(&request, &slug).await?;
    let form = address(&slug);
    if screen.confirms_password()
        && let Some(confirm) = confirm::required(&request, &form)?
    {
        return Ok(confirm);
    }
    let Ok(sent) = request.parse::<Save>() else {
        return Ok(refuse(form, &misshapen()));
    };
    let groups = groups_of(&*screen, &request).await?;
    let label = screen.label().to_owned();
    let saved = to_the_end(Room::Own(access.user_id().to_owned()), async move {
        db::transaction(async |_| save::<U>(&*screen, &access, &groups, sent).await).await?;
        tracing::info!(
            actor = access.user_id(),
            screen = screen.slug(),
            "Admin: settings were saved"
        );

        Ok(())
    })
    .await;
    match contained(saved)? {
        Ok(()) => {}
        Err(invalid) if invalid.is_stale() => return changed_since(&request, &label, form),
        Err(invalid) => return Ok(refuse(form, &invalid)),
    }
    request.session()?.flash(NOTICE, Notice::success("Settings saved."));

    Ok(Redirect::to(form))
}

/// Saves behind the locks. A refusal is an error here, so that whatever the screen had written
/// before it is undone.
async fn save<U: AdminUser>(
    screen: &dyn AnyScreen,
    access: &Access,
    groups: &[Group],
    sent: Save,
) -> laravel::Result<()> {
    lock_management().await?;
    let (actor, now) = if screen.managers_only() {
        manager_now::<U>(access).await?
    } else {
        actor_now::<U>(access).await?
    };
    if !now.can(screen.capability()).await? {
        laravel::abort!(403);
    }
    let stored = with_defaults(groups, screen.load().await?);
    let seen = sent.seen.unwrap_or_default();
    // A form drawn before somebody else saved would put back what they changed.
    if seen != fingerprint(&shows(groups, &stored)) {
        return Err(Invalid::stale().into());
    }
    let values = judged(groups, sent.values.unwrap_or_default(), &stored)?;

    Ok(screen.save(values, &Person::of(&actor).await?).await??)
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
        let values = judged(
            &groups,
            sent(&[("by", "mail"), ("address", "typed all the same")]),
            &stored,
        )
        .unwrap();

        assert_eq!(values["by"], "mail");
        assert_eq!(values["address"], "https://a.test");
        assert_eq!(values["key_name"], "");
    }

    #[test]
    fn a_field_that_shows_is_judged() {
        let groups = groups();
        let stored = with_defaults(&groups, Values::new());
        let invalid = judged(&groups, sent(&[("by", "http"), ("signs", "1")]), &stored).unwrap_err();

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

        assert!(judged(&groups, sent(&[("signs", "1")]), &stored).is_ok());
        assert!(judged(&groups, sent(&[("on", "1"), ("signs", "1")]), &stored).is_err());
    }

    #[test]
    fn a_choice_that_is_none_is_refused() {
        let groups = groups();
        let stored = with_defaults(&groups, Values::new());

        assert!(judged(&groups, sent(&[("by", "pigeon")]), &stored).is_err());
    }

    #[test]
    fn a_password_left_empty_is_not_handed_on() {
        let groups = vec![Group::new("").field(Field::password("secret", "Secret").optional())];
        let stored = Values::from([("secret".to_owned(), "kept".to_owned())]);

        assert!(
            !judged(&groups, sent(&[("secret", "")]), &stored)
                .unwrap()
                .contains_key("secret")
        );
        assert_eq!(
            judged(&groups, sent(&[("secret", "\" new \"")]), &stored).unwrap()["secret"],
            " new "
        );
        assert_eq!(shows(&groups, &stored)["secret"], "");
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
