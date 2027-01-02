//! A package's section on a person's own Profile, and on Edit User for whoever manages users.
//!
//! A section is data: a title, texts, fields, buttons, a picture made of squares, a list of
//! codes. The admin draws it, asks for the password where one is needed, and hands the package
//! what a button was pressed with. No script and no HTML of a package's reaches the page, so the
//! admin's content security policy stays what it is.
//!
//! ```ignore
//! struct Newsletter;
//!
//! impl Section for Newsletter {
//!     fn id(&self) -> &str {
//!         "newsletter"
//!     }
//!
//!     fn title(&self) -> &str {
//!         "Newsletter"
//!     }
//!
//!     async fn show(&self, about: &About) -> laravel::Result<Option<Card>> {
//!         let on = is_subscribed(about.person().id()).await?;
//!         let button = if on { Button::new("stop", "Unsubscribe") } else { Button::new("start", "Subscribe") };
//!
//!         Ok(Some(Card::new().row("Weekly letter", if on { "On" } else { "Off" }, Some(button))))
//!     }
//!
//!     async fn act(&self, act: &Act) -> laravel::Result<Answer> {
//!         let (person, on) = (act.about().person().id().to_owned(), act.action() == "start");
//!         act.change(async move { subscribe(&person, on).await }).await?;
//!
//!         Ok(Answer::done(if on { "Subscribed." } else { "Unsubscribed." }))
//!     }
//! }
//!
//! // In a provider's `register`, or the application's `with_services`:
//! app.admin().section(Newsletter);
//! ```

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::future::poll_fn;
use std::marker::PhantomData;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::pin::Pin;
use std::sync::Arc;
use std::task::Poll;
use std::time::Duration;

use laravel::auth::Auth;
use laravel::hash::Password;
use laravel::http::Json;
use laravel::prelude::*;
use laravel::time::ToSpan;
use serde::Serialize;
use tokio::time::Instant;

use crate::access::{Access, Hold, Room, actor_now, manager_of, to_the_end};
use crate::behind::{FOR_A_PACKAGE, at_most, one_after_another, one_change};
use crate::capability::EDIT_USERS;
use crate::confirm::{self, Typed};
use crate::form::contained;
use crate::http::{PAGE_TIME, TOO_MANY, client, settings};
use crate::registry::Admin;
use crate::resource::{Field, FieldKind, Invalid, Notice, is_key};
use crate::sign_in::{Pending, Person};
use crate::user::AdminUser;

/// How long a section has to say what it shows, in seconds. The page waits for it.
pub(crate) const SHOW_TAKES: i64 = 5;
/// How long an action has, in seconds: it may have to send a mail.
pub(crate) const ACT_TAKES: i64 = 20;

/// By when a change made in one that begins now is made: whoever pressed is told then that it took too long, and
/// a change made after that would be one nobody was told of.
pub(crate) fn acts_until() -> Instant {
    Instant::now() + Duration::from_secs(ACT_TAKES.unsigned_abs() - 1)
}
/// The most values one action brings, and the longest of them, in characters.
const MOST_VALUES: usize = 20;
const LONGEST_VALUE: usize = 1000;

/// A section a package adds to Profile and to Edit User. Register it with
/// [`Admin::section`](crate::Admin::section).
///
/// On Profile a person sees and changes what is their own. On Edit User whoever may manage users
/// sees and changes it for somebody else: [`About::own`] says which it is, and a section that
/// shows an address or a detail of somebody shows less of it there.
///
/// A section that fails, or that takes longer than five seconds to say what it shows, is a line
/// that says so. The rest of the page stands.
pub trait Section: Send + Sync + 'static {
    /// The section's name in an address: lowercase letters, digits, `-` and `_`. No two sections
    /// have one.
    fn id(&self) -> &str;

    /// The heading it stands under.
    fn title(&self) -> &str;

    /// What the section shows of this person now. `None` leaves it out.
    fn show(&self, about: &About) -> impl Future<Output = laravel::Result<Option<Card>>> + Send;

    /// Whether the person types their password for `action`. Unless a section says otherwise, it
    /// is asked for as the Users and Roles screens ask for it: when it wasn't typed in the last
    /// fifteen minutes.
    fn asks(&self, action: &str) -> Asks {
        let _ = action;

        Asks::Lately
    }

    /// Does what a button of the section says. It has twenty seconds.
    ///
    /// By now the admin has seen that the person may be on this page at all, and that they typed
    /// their password where it is asked for. That was true when the request came: what is
    /// written is written inside [`Act::change`], where it is asked again.
    fn act(&self, act: &Act) -> impl Future<Output = laravel::Result<Answer>> + Send;
}

/// When an action of a section takes the password, or a settings screen: see [`Section::asks`] and
/// [`SettingsScreen::asks`](crate::SettingsScreen::asks). On Edit User it is the manager's own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asks {
    /// Never: for a button that changes nothing worth a password.
    Never,
    /// When it wasn't typed in the last fifteen minutes. An application that switched that
    /// question off (`ADMIN_CONFIRM_PASSWORD=false`) switched it off here too.
    Lately,
    /// Each time, however lately it was typed, and whatever the application switched off.
    EachTime,
}

/// Whom a section is about, and who is looking.
#[derive(Debug, Clone)]
pub struct About {
    person: Person,
    own: bool,
}

impl About {
    pub(crate) const fn new(person: Person, own: bool) -> Self {
        Self { person, own }
    }

    /// Whom it is about.
    #[must_use]
    pub const fn person(&self) -> &Person {
        &self.person
    }

    /// Whether they are looking at it themselves, on their Profile. Otherwise it is someone who
    /// manages users, on Edit User.
    #[must_use]
    pub const fn own(&self) -> bool {
        self.own
    }
}

/// What a section shows: its parts, in the order they are added.
#[derive(Clone, Default, Serialize)]
pub struct Card {
    parts: Vec<Part>,
}

/// How many parts, and nothing of them: a card may hold a secret that is shown once.
impl fmt::Debug for Card {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Card")
            .field("parts", &self.parts.len())
            .finish()
    }
}

#[derive(Clone, Serialize)]
#[serde(tag = "part", rename_all = "lowercase")]
enum Part {
    Text {
        text: String,
    },
    Notice {
        notice: Notice,
    },
    Row {
        label: String,
        text: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        button: Option<Button>,
    },
    Field {
        field: Box<Field>,
        value: String,
    },
    Code {
        key: String,
        label: String,
    },
    Buttons {
        buttons: Vec<Button>,
    },
    Squares {
        label: String,
        across: usize,
        dark: String,
    },
    Codes {
        codes: Vec<String>,
    },
    Heading {
        text: String,
    },
    Items {
        items: Vec<CardItem>,
    },
    Item {
        label: String,
        item: CardItem,
    },
    Lines {
        label: String,
        text: String,
    },
}

impl Card {
    /// A card with nothing on it yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn with(mut self, part: Part) -> Self {
        self.parts.push(part);
        self
    }

    /// Adds a paragraph.
    #[must_use]
    pub fn text(self, text: impl Into<String>) -> Self {
        self.with(Part::Text { text: text.into() })
    }

    /// Adds a heading, for a card with more than one thing on it.
    #[must_use]
    pub fn heading(self, text: impl Into<String>) -> Self {
        self.with(Part::Heading { text: text.into() })
    }

    /// Adds a longer text as it was written, with its own lines and spaces: a plain mail, or what a
    /// program said. `label` is read out for it.
    #[must_use]
    pub fn lines(self, label: impl Into<String>, text: impl Into<String>) -> Self {
        self.with(Part::Lines {
            label: label.into(),
            text: text.into(),
        })
    }

    /// Adds a message in a box of its own, green or red.
    #[must_use]
    pub fn notice(self, notice: Notice) -> Self {
        self.with(Part::Notice { notice })
    }

    /// Adds a line of a table: what something is, how it stands, and a button for it.
    #[must_use]
    pub fn row(self, label: impl Into<String>, text: impl Into<String>, button: Option<Button>) -> Self {
        self.with(Part::Row {
            label: label.into(),
            text: text.into(),
            button,
        })
    }

    /// Adds a list of things that are said in a few words each, beside each other where there is room: how many of
    /// something there are, say, with a link to them.
    #[must_use]
    pub fn items(self, items: impl IntoIterator<Item = CardItem>) -> Self {
        self.with(Part::Items {
            items: items.into_iter().collect(),
        })
    }

    /// Adds a line of a table with such a thing in it: a date, and what was published then.
    #[must_use]
    pub fn row_item(self, label: impl Into<String>, item: CardItem) -> Self {
        self.with(Part::Item {
            label: label.into(),
            item,
        })
    }

    /// Adds a field: a text, an address, a password, several lines, a tick box or a drop-down
    /// ([`Field::text`], [`email`](Field::email), [`password`](Field::password),
    /// [`textarea`](Field::textarea), [`checkbox`](Field::checkbox), [`select`](Field::select)),
    /// which starts with the field's [`initial`](Field::initial) value. Any button of the card
    /// brings what is in it: see [`Act::value`]. A card with a field of another kind isn't shown,
    /// and the log says which field it is: a [file of the library](Field::attachment), say, is
    /// held to the library on a form, on a settings screen and in a box on another's form, and not here.
    #[must_use]
    pub fn field(self, field: Field) -> Self {
        let value = match field.kind {
            FieldKind::Password => String::new(),
            _ => field.initial.clone(),
        };

        self.with(Part::Field {
            field: Box::new(field),
            value,
        })
    }

    /// Adds a box for a code somebody types from a phone or a mail. A browser offers the one that
    /// just arrived.
    #[must_use]
    pub fn code(self, key: impl Into<String>, label: impl Into<String>) -> Self {
        self.with(Part::Code {
            key: key.into(),
            label: label.into(),
        })
    }

    /// Adds buttons beside each other. Enter in a field presses the first.
    #[must_use]
    pub fn buttons(self, buttons: impl IntoIterator<Item = Button>) -> Self {
        self.with(Part::Buttons {
            buttons: buttons.into_iter().collect(),
        })
    }

    /// Adds a picture made of dark and light squares, such as a QR code: `dark` says of each
    /// square, row by row from the top, whether it is dark, and every row has `across` of them.
    /// The admin draws it black on white with the empty edge a scanner needs. `label` is read out
    /// in its place.
    #[must_use]
    pub fn squares(self, label: impl Into<String>, across: usize, dark: impl IntoIterator<Item = bool>) -> Self {
        self.with(Part::Squares {
            label: label.into(),
            across,
            dark: dark.into_iter().map(|dark| if dark { '1' } else { '0' }).collect(),
        })
    }

    /// Adds a list of codes to write down, with a button that copies them. What is shown once
    /// belongs on the card an action answers with ([`Answer::show`]): that card is in the one
    /// answer and is kept nowhere, neither in the session nor in the browser's history.
    #[must_use]
    pub fn codes(self, codes: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.with(Part::Codes {
            codes: codes.into_iter().map(Into::into).collect(),
        })
    }
}

/// A few words on a [`Card`], which may lead somewhere: see [`Card::items`] and [`Card::row_item`].
#[derive(Debug, Clone, Serialize)]
pub struct CardItem {
    label: String,
    #[serde(rename = "href", skip_serializing_if = "Option::is_none", serialize_with = "address")]
    to: Option<String>,
    /// Why it has no link, where it was given an address that isn't taken.
    #[serde(skip)]
    unlinked: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    says: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    icon: Option<String>,
    #[serde(skip_serializing_if = "is_false")]
    warns: bool,
}

impl CardItem {
    /// The words. Of more than two hundred letters the first two hundred are drawn.
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            to: None,
            unlinked: None,
            says: None,
            icon: None,
            warns: false,
        }
    }

    /// Makes a link of it. `to` is one of three:
    ///
    /// - a page of the admin, by its path there, such as `posts?view=draft`;
    /// - a page of the site, by a path that starts with one `/`, such as `/blog/news`;
    /// - a whole address that starts with `https://` or `http://`.
    ///
    /// Nothing else is taken: no other kind of address (`javascript:`, `data:`, `mailto:`), no other host's name behind
    /// `//`, and nothing with a backslash or a control character in it, which a browser reads as something else than what
    /// is written. With one of those the item is shown as text, without a link, and the log says whose card it is on.
    #[must_use]
    pub fn to(mut self, to: impl Into<String>) -> Self {
        let to = to.into();
        self.unlinked = leads_nowhere(&to);
        self.to = self.unlinked.is_none().then_some(to);
        self
    }

    /// What is read out in place of the words: "Edit “Welcome”" for a link that shows "Welcome". The words should be in it.
    #[must_use]
    pub fn read_out(mut self, words: impl Into<String>) -> Self {
        self.says = Some(words.into());
        self
    }

    /// Draws an icon in front, by its name in the admin's icon set, such as `post`. An unknown name draws none.
    #[must_use]
    pub fn icon(mut self, icon: impl Into<String>) -> Self {
        self.icon = Some(icon.into());
        self
    }

    /// Draws a red mark in front: something that wants attention.
    #[must_use]
    pub const fn warns(mut self) -> Self {
        self.warns = true;
        self
    }
}

/// Why `to` isn't an address that a [`CardItem`] may lead to, or `None` for one that is.
fn leads_nowhere(to: &str) -> Option<&'static str> {
    if to.contains(|written: char| written == '\\' || written.is_control()) {
        return Some("a backslash or a control character is in it");
    }
    if to.starts_with("//") {
        return Some("it names another host behind `//`");
    }
    // What stands in front of a colon is a kind of address, unless the path, the query or the fragment has begun.
    let has_a_kind = to
        .find([':', '/', '?', '#'])
        .is_some_and(|first| to[first..].starts_with(':'));

    (has_a_kind && !is_whole(to)).then_some("it is of another kind than `https://` and `http://`")
}

fn is_whole(to: &str) -> bool {
    ["https://", "http://"]
        .iter()
        .any(|start| to.get(..start.len()).is_some_and(|its| its.eq_ignore_ascii_case(start)))
}

/// Where an item leads, as the browser is told: a path without a `/` in front is the admin's.
#[expect(clippy::ref_option, reason = "serde hands a field over as it stands in the struct")]
fn address<S: serde::Serializer>(to: &Option<String>, serializer: S) -> Result<S::Ok, S::Error> {
    to.as_deref()
        .map(|to| {
            if to.starts_with('/') || is_whole(to) {
                to.to_owned()
            } else {
                settings().url(to)
            }
        })
        .serialize(serializer)
}

/// Why items of `card` have no link, once for each reason: for the log, which names whose card it is and nothing that
/// stood on it.
pub(crate) fn unlinked(card: &Card) -> BTreeSet<&'static str> {
    card.parts
        .iter()
        .flat_map(|part| match part {
            Part::Items { items } => items.as_slice(),
            Part::Item { item, .. } => std::slice::from_ref(item),
            _ => &[],
        })
        .filter_map(|item| item.unlinked)
        .collect()
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde hands a field over as a reference"
)]
const fn is_false(is: &bool) -> bool {
    !*is
}

/// A button of a section.
#[derive(Debug, Clone, Serialize)]
pub struct Button {
    action: String,
    label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    look: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    confirm: Option<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    with: BTreeMap<String, String>,
}

impl Button {
    /// A button that asks for `action`: lowercase letters, digits and `_`, starting with a
    /// letter.
    pub fn new(action: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            action: action.into(),
            label: label.into(),
            look: None,
            confirm: None,
            with: BTreeMap::new(),
        }
    }

    /// Draws it as the one button to press.
    #[must_use]
    pub const fn primary(mut self) -> Self {
        self.look = Some("primary");
        self
    }

    /// Draws it as a red link, as "Delete" is drawn.
    #[must_use]
    pub const fn removes(mut self) -> Self {
        self.look = Some("delete");
        self
    }

    /// Asks before it does anything: "Remove your authenticator app?"
    #[must_use]
    pub fn confirm(mut self, question: impl Into<String>) -> Self {
        self.confirm = Some(question.into());
        self
    }

    /// Sends `value` under `key` with the fields, to tell buttons of one action apart.
    #[must_use]
    pub fn with(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.with.insert(key.into(), value.into());
        self
    }
}

/// What a button was pressed with.
pub struct Act {
    section: String,
    about: About,
    action: String,
    values: BTreeMap<String, String>,
    holds: Arc<dyn Holds>,
}

/// The action and whom it is about, and none of what was typed.
impl fmt::Debug for Act {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Act")
            .field("about", &self.about)
            .field("action", &self.action)
            .finish_non_exhaustive()
    }
}

impl Act {
    /// Whom it is about, and who pressed the button.
    #[must_use]
    pub const fn about(&self) -> &About {
        &self.about
    }

    /// The button's action. It comes from the browser, and may be one the section never drew.
    #[must_use]
    pub fn action(&self) -> &str {
        &self.action
    }

    /// What the field or the button brought under `key`, and the empty text for what it didn't.
    /// The admin has seen to it that it is a thousand characters at most and holds no control
    /// character. What it says is the section's to judge: nothing ties it to the card that was
    /// drawn.
    #[must_use]
    pub fn value(&self, key: &str) -> &str {
        self.values.get(key).map_or("", String::as_str)
    }

    /// Makes a change, as one transaction that goes to its end once it has begun, whether or not
    /// the browser is still there.
    ///
    /// **It has three seconds.** After that it is given up, whatever it waits for, a statement at the
    /// database included: nothing of it is kept, and what it held is free. Others wait behind it,
    /// everybody who changes a user or a role among them.
    ///
    /// `change` runs once the admin holds what it holds for a change of its own, and has looked
    /// again behind that: on Profile the person's own row, on Edit User the lock on every change
    /// to users and roles, then the manager's row and the person's. Somebody who no longer may,
    /// whose password was changed since, or who is gone, gets a `403` or a `404` here and
    /// nothing is written. So lock what is your own inside `change`, after the admin's, and in
    /// one order everywhere.
    ///
    /// The log gets a line for each change that was kept, with who made it, whose it is, the section
    /// and the action.
    ///
    /// So do what is slow before or after it, and not in it: a mail that waits for its server, a service
    /// that is asked.
    ///
    /// It runs at read committed on PostgreSQL, whatever the application sets there: see
    /// [`change_within`](crate::change_within).
    ///
    /// # Errors
    ///
    /// Fails as said above, and with what `change` failed with. Nothing is kept then. An
    /// [`Invalid`] is an error too: `Err(Invalid::field(..).into())` inside `change` undoes what
    /// it had written, and handed on by [`Section::act`] it is a refusal like
    /// [`Answer::refused`].
    pub async fn change<T: Send + 'static>(
        &self,
        change: impl Future<Output = laravel::Result<T>> + Send + 'static,
    ) -> laravel::Result<T> {
        let holds = Arc::clone(&self.holds);
        let (section, action) = (self.section.clone(), self.action.clone());
        let user = self.about.person().id().to_owned();

        let room = holds.room();
        to_the_end(room.clone(), |allowed| async move {
            let made = async || {
                holds.hold().await?;

                at_most(FOR_A_PACKAGE, change).await
            };
            let changed = match room {
                Room::Managers(_) => one_after_another(&allowed, made).await?,
                _ => one_change(&allowed, made).await?,
            };

            changed.said(|_, kept| {
                tracing::info!(
                    actor = holds.actor(),
                    user,
                    section,
                    action,
                    kept,
                    "Admin: a package's section made a change"
                );
            })
        })
        .await
    }
}

/// What the admin holds while a section changes something, for whoever asked for it.
trait Holds: Send + Sync {
    fn access(&self) -> &Access;
    /// The id of who asked.
    fn actor(&self) -> &str {
        self.access().user_id()
    }
    fn room(&self) -> Room;
    fn hold(&self) -> Pending<'_, ()>;
}

/// For a change to one's own.
struct Own<U> {
    access: Access,
    user: PhantomData<fn() -> U>,
}

impl<U: AdminUser> Holds for Own<U> {
    fn access(&self) -> &Access {
        &self.access
    }

    fn room(&self) -> Room {
        Room::Own(self.access.clone())
    }

    fn hold(&self) -> Pending<'_, ()> {
        Box::pin(async {
            actor_now::<U>(&self.access).await?;

            Ok(())
        })
    }
}

/// For a change a manager makes to somebody else's.
struct Managed<U> {
    access: Access,
    person: String,
    user: PhantomData<fn() -> U>,
}

impl<U: AdminUser> Holds for Managed<U> {
    fn access(&self) -> &Access {
        &self.access
    }

    fn room(&self) -> Room {
        Room::Managers(self.access.clone())
    }

    fn hold(&self) -> Pending<'_, ()> {
        Box::pin(async {
            let Some(key) = crate::users::key::<U>(&self.person) else {
                laravel::abort!(404);
            };
            manager_of::<U>(&self.access, Some((key.clone(), Hold::AsItIs))).await?;
            let person = Hold::AsItIs.on(U::admin_users().filter(U::META.key.eq(key)));
            if person.first().await?.is_none() {
                laravel::abort!(404);
            }

            Ok(())
        })
    }
}

/// What an action is answered with.
#[derive(Debug, Default)]
pub struct Answer {
    pub(crate) notice: Option<Notice>,
    pub(crate) card: Option<Card>,
    pub(crate) invalid: Option<Invalid>,
    passed: bool,
    mark: Option<String>,
    pub(crate) leaves: Leaves,
}

/// Where the page goes after an action.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Leaves {
    #[default]
    Nowhere,
    /// See [`Answer::to_list`].
    ToTheList,
    /// See [`Answer::afresh`].
    ToItself,
}

impl Answer {
    /// It was done: `message` stands over the section, which is drawn again as it is now.
    pub fn done(message: impl Into<String>) -> Self {
        Self {
            notice: Some(Notice::success(message)),
            ..Self::default()
        }
    }

    /// It was done, and the page is left for the resource's list, afresh, with `message` at its top:
    /// for a button of a [resource's card](crate::Resource::card) that took away the record it stood
    /// under, or that changed what the list shows. On a section, which has no list, it is the same as
    /// [`done`](Self::done).
    pub fn to_list(message: impl Into<String>) -> Self {
        Self {
            leaves: Leaves::ToTheList,
            ..Self::done(message)
        }
    }

    /// The page is loaded afresh, and says for itself what it shows now: for a button that a
    /// [resource's card](crate::Resource::card) has for whoever types their password to see more of it
    /// ([`confirm::is_typed`](crate::confirm::is_typed)). On a section it draws the section again, as it is now.
    #[must_use]
    pub fn afresh() -> Self {
        Self {
            leaves: Leaves::ToItself,
            ..Self::default()
        }
    }

    /// Shows `card` in the section's place: the next thing to fill in, or codes to write down.
    /// It is on the page until another action, or until the page is left.
    #[must_use]
    pub fn show(card: Card) -> Self {
        Self {
            card: Some(card),
            ..Self::default()
        }
    }

    /// Nothing was done, and why, by the key of the field it is about. [`Invalid::form`] is about
    /// none of them. The page stays as it is, with what was typed.
    #[must_use]
    pub fn refused(invalid: Invalid) -> Self {
        Self {
            invalid: Some(invalid),
            ..Self::default()
        }
    }

    /// Says `notice` over the section as well.
    #[must_use]
    pub fn say(mut self, notice: Notice) -> Self {
        self.notice = Some(notice);
        self
    }

    /// Says that the person proved a code of the step after the password just now, so that their
    /// session has passed it: for a step's own section, when somebody sets a way up on their
    /// Profile. It does nothing on Edit User.
    #[must_use]
    pub const fn passed(mut self) -> Self {
        self.passed = true;
        self
    }

    /// The [mark](crate::SignInStep::mark) that the change this is about gave the person, for a section of the step's own on
    /// their Profile. Every other session of theirs that typed a code is asked again
    /// ([`SignInStep::mark_stands`](crate::SignInStep::mark_stands)), and the one that made the change goes on. With
    /// [`passed`](Self::passed) it is the mark of the code they proved just now. It does nothing on Edit User.
    ///
    /// Name the one that was written, as the change knows it. One that is read afterwards may be somebody else's: a manager
    /// may have reset the person since.
    #[must_use]
    pub fn marked(mut self, mark: impl Into<String>) -> Self {
        self.mark = Some(mark.into());
        self
    }
}

/// A [`Section`] behind a pointer.
pub(crate) trait AnySection: Send + Sync {
    fn id(&self) -> &str;
    fn title(&self) -> &str;
    fn show<'a>(&'a self, about: &'a About) -> Pending<'a, Option<Card>>;
    fn asks(&self, action: &str) -> Asks;
    fn act<'a>(&'a self, act: &'a Act) -> Pending<'a, Answer>;
}

impl<S: Section> AnySection for S {
    fn id(&self) -> &str {
        Section::id(self)
    }

    fn title(&self) -> &str {
        Section::title(self)
    }

    fn show<'a>(&'a self, about: &'a About) -> Pending<'a, Option<Card>> {
        Box::pin(Section::show(self, about))
    }

    fn asks(&self, action: &str) -> Asks {
        Section::asks(self, action)
    }

    fn act<'a>(&'a self, act: &'a Act) -> Pending<'a, Answer> {
        Box::pin(Section::act(self, act))
    }
}

/// What a page is told of its sections, for the file that draws them.
#[derive(Serialize)]
pub(crate) struct Shown {
    /// The file.
    src: String,
    /// Where their actions are asked for: `{at}/{section}/{action}`.
    at: String,
    sections: Vec<Drawn>,
}

#[derive(Serialize)]
struct Drawn {
    id: String,
    title: String,
    /// `None` for a section that couldn't say what it shows.
    card: Option<Card>,
}

/// The field of a card that a section doesn't draw, for the developer whose it is.
pub(crate) fn undrawn(card: &Card) -> Option<&Field> {
    card.parts.iter().find_map(|part| match part {
        Part::Field { field, .. } => (!matches!(
            field.kind,
            FieldKind::Text
                | FieldKind::Email
                | FieldKind::Password
                | FieldKind::Textarea
                | FieldKind::Checkbox
                | FieldKind::Select(_)
        ) || field.when.is_some())
        .then_some(&**field),
        _ => None,
    })
}

/// `card`, or `None` with the reason in the log when a section can't have it.
fn drawable(section: &dyn AnySection, card: Card) -> Option<Card> {
    for why in unlinked(&card) {
        tracing::warn!(
            section = section.id(),
            why,
            "Admin: an item of a section's card is shown without its link"
        );
    }
    let Some(field) = undrawn(&card) else {
        return Some(card);
    };
    tracing::error!(
        section = section.id(),
        "Admin: a section's card has the field `{}`, of a kind a section doesn't draw, and the page is answered \
         without it",
        field.key
    );

    None
}

/// What `ask` answers, with a panic in it as an error like any other: one section's mistake about one
/// person's data must not keep everyone from that person's page.
pub(crate) async fn standing<T, F>(ask: impl FnOnce() -> Pin<Box<F>>) -> laravel::Result<T>
where
    F: Future<Output = laravel::Result<T>> + ?Sized,
{
    let panicked = |_| laravel::Error::msg("it panicked: the panic's own message is in the log");
    let mut asked = catch_unwind(AssertUnwindSafe(ask)).map_err(panicked)?;

    // What was polled when it panicked is dropped here and never looked at again.
    poll_fn(
        |context| match catch_unwind(AssertUnwindSafe(|| asked.as_mut().poll(context))) {
            Ok(answer) => answer,
            Err(panic) => Poll::Ready(Err(panicked(panic))),
        },
    )
    .await
}

/// What `section` shows, or `None` with its reason in the log.
async fn card_of(section: &dyn AnySection, about: &About) -> Option<Option<Card>> {
    match laravel::task::timeout(SHOW_TAKES.seconds(), standing(|| section.show(about))).await {
        Ok(Ok(None)) => return Some(None),
        Ok(Ok(Some(card))) => return drawable(section, card).map(Some),
        Ok(Err(error)) => {
            tracing::error!(section = section.id(), user = about.person.id(), %error, "Admin: a section failed when it was asked what it shows, and the page is answered without it");
        }
        Err(_) => {
            tracing::error!(
                section = section.id(),
                user = about.person.id(),
                "Admin: a section didn't say in {SHOW_TAKES} seconds what it shows, and the page is answered \
                 without it"
            );
        }
    }

    None
}

/// The sections of a page about `about`, whose actions are asked for under `at`. `None` when
/// there are none.
pub(crate) async fn shown(about: &About, at: String) -> laravel::Result<Option<Shown>> {
    let mut sections = Vec::new();
    for section in laravel::resolve::<Admin>().await?.sections().all() {
        let card = match card_of(&*section, about).await {
            Some(None) => continue,
            Some(Some(card)) => Some(card),
            None => None,
        };
        sections.push(Drawn {
            id: section.id().to_owned(),
            title: section.title().to_owned(),
            card,
        });
    }

    Ok((!sections.is_empty()).then(|| Shown {
        src: crate::code::panels(),
        at,
        sections,
    }))
}

/// Where the sections of a person's own Profile are asked for something.
pub(crate) fn at_profile() -> String {
    settings().url("profile/sections")
}

/// Where the sections of Edit User are, for the user `id`.
pub(crate) fn at_user(id: &str) -> String {
    settings().url(&format!("users/{id}/sections"))
}

/// What a pressed button sends.
#[laravel::input]
pub struct Pressed {
    values: Option<BTreeMap<String, Option<String>>>,
    /// What password fields hold, each as a JSON string: the framework trims a plain one.
    secrets: Option<BTreeMap<String, Option<String>>>,
    /// The person's own password, as a JSON string, when it was asked for.
    password: Option<String>,
}

/// What a pressed button is answered with.
#[derive(Default, Serialize)]
pub(crate) struct Told {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) notice: Option<Notice>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) card: Option<Card>,
    /// What is wrong, by field.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) errors: Option<BTreeMap<String, String>>,
    /// The password is wanted first, and why, when it was typed and was not right.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) password: Option<&'static str>,
    /// The page to go to in place of this one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) leave: Option<String>,
    /// For how many seconds the password counts that the card shows more for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) typed: Option<i64>,
}

pub(crate) fn told(status: u16, told: Told) -> Response {
    Json(told).into_response().with_status(status)
}

impl Told {
    pub(crate) fn wrong(invalid: &Invalid) -> Self {
        Self {
            errors: Some(invalid.0.clone()),
            ..Self::default()
        }
    }
}

pub(crate) fn refused(invalid: &Invalid) -> Response {
    told(422, Told::wrong(invalid))
}

/// What the browser sent for the fields, each a plain text of a bounded length.
pub(crate) fn values(
    mut sent: BTreeMap<String, Option<String>>,
    secrets: BTreeMap<String, Option<String>>,
) -> Result<BTreeMap<String, String>, Invalid> {
    for (key, secret) in secrets {
        let Ok(secret) = serde_json::from_str::<String>(secret.as_deref().unwrap_or("\"\"")) else {
            return Err(Invalid::field(key, "That can't be read. Type it again."));
        };
        sent.insert(key, Some(secret));
    }
    let plain = |key: &str, value: &str| {
        is_key(key)
            && value.chars().count() <= LONGEST_VALUE
            && !value
                .chars()
                .any(|c| c.is_control() && c != '\n' && c != '\r' && c != '\t')
    };
    if sent.len() > MOST_VALUES {
        return Err(Invalid::form("That can't be read. Reload the page and try again."));
    }
    let mut values = BTreeMap::new();
    for (key, value) in sent {
        let value = value.unwrap_or_default();
        if !plain(&key, &value) {
            return Err(Invalid::field(
                key,
                "That is too long, or has a character in it that can't be typed here.",
            ));
        }
        values.insert(key, value);
    }

    Ok(values)
}

/// `POST {admin}/profile/sections/{section}/{action}`: a button of a section on one's own
/// Profile.
pub async fn act_own<U: AdminUser>(
    auth: Auth<U>,
    Params((section, action)): Params<(String, String)>,
    request: Request,
) -> laravel::Result<Response> {
    let (Some(access), Some(me)) = (Access::of(&request), auth.user().await?) else {
        laravel::abort!(403);
    };
    let about = About::new(Person::of(&me).await?, true);
    let holds = Own::<U> {
        access,
        user: PhantomData,
    };

    act(&auth, &request, &section, action, about, Arc::new(holds)).await
}

/// `POST {admin}/users/{id}/sections/{section}/{action}`: the same on Edit User, for whoever
/// manages users.
pub async fn act_managed<U: AdminUser>(
    auth: Auth<U>,
    Params((id, section, action)): Params<(String, String, String)>,
    request: Request,
) -> laravel::Result<Response> {
    let access = crate::access::authorize(&request, EDIT_USERS).await?;
    if !access.manages().await? {
        laravel::abort!(403);
    }
    // One's own is on Profile, where it is one's own.
    let key = crate::users::key::<U>(&id).filter(|_| id != access.user_id());
    let person: Option<U> = match key {
        Some(key) => U::admin_users().filter(U::META.key.eq(key)).first().await?,
        None => None,
    };
    let Some(person) = person else {
        laravel::abort!(404);
    };
    let about = About::new(Person::of(&person).await?, false);
    let holds = Managed::<U> {
        access,
        person: id,
        user: PhantomData,
    };

    act(&auth, &request, &section, action, about, Arc::new(holds)).await
}

async fn act<U: AdminUser>(
    auth: &Auth<U>,
    request: &Request,
    section: &str,
    action: String,
    about: About,
    holds: Arc<dyn Holds>,
) -> laravel::Result<Response> {
    let admin = laravel::resolve::<Admin>().await?;
    let Some(section) = admin.sections().all().into_iter().find(|known| known.id() == section) else {
        laravel::abort!(404);
    };
    if !is_key(&action) {
        laravel::abort!(404);
    }
    let sent = request.parse::<Pressed>()?;
    let values = match values(sent.values.unwrap_or_default(), sent.secrets.unwrap_or_default()) {
        Ok(values) => values,
        Err(invalid) => return Ok(refused(&invalid)),
    };
    if let Some(wanted) = password(auth, request, section.asks(&action), sent.password).await? {
        let password = Some(wanted);
        return Ok(told(
            422,
            Told {
                password,
                ..Told::default()
            },
        ));
    }
    let act = Act {
        section: section.id().to_owned(),
        about,
        action,
        values,
        holds,
    };
    act.holds.access().answers_within(PAGE_TIME);
    act.holds.access().answers_by(acts_until());
    let answer = match contained(laravel::task::timeout(ACT_TAKES.seconds(), section.act(&act)).await?)? {
        Ok(answer) => answer,
        Err(invalid) => return Ok(refused(&invalid)),
    };
    if let Some(invalid) = &answer.invalid {
        return Ok(refused(invalid));
    }
    if (answer.passed || answer.mark.is_some())
        && act.about.own
        && let Some(step) = admin.step()
        && let Some(me) = auth.user().await?
    {
        crate::code::told_by_a_section(&*step, request.session()?, &me, answer.passed, answer.mark).await?;
    }
    let card = match answer.card {
        Some(card) => drawable(&*section, card),
        // As it is now. A section with nothing left to show leaves an empty place.
        None => card_of(&*section, &act.about).await.map(Option::unwrap_or_default),
    };

    Ok(told(
        200,
        Told {
            notice: answer.notice,
            card,
            ..Told::default()
        },
    ))
}

/// What is said to somebody whose password is wanted for an action, or `None` when it goes on.
/// A password that is typed is a try at the account's, counted with the ones at the sign-in page.
pub(crate) async fn password<U: AdminUser>(
    auth: &Auth<U>,
    request: &Request,
    asks: Asks,
    typed: Option<String>,
) -> laravel::Result<Option<&'static str>> {
    let wanted = match asks {
        Asks::Never => false,
        Asks::Lately => confirm::asks(request),
        Asks::EachTime => true,
    };
    if !wanted {
        return Ok(None);
    }
    // It comes as a JSON string, since the framework would trim a plain one.
    let Some(typed) = typed.filter(|typed| !typed.is_empty()) else {
        return Ok(Some("Type your password to go on."));
    };
    let Ok(typed) = serde_json::from_str::<String>(&typed) else {
        return Ok(Some("Your password can't be read. Type it again."));
    };
    match confirm::typed_password(auth, &client(request), &Password::from(typed)).await? {
        Typed::Right => {}
        Typed::Wrong => return Ok(Some(confirm::WRONG)),
        Typed::TooMany => return Ok(Some(TOO_MANY)),
    }
    if let Some(me) = auth.user().await? {
        confirm::typed_now(request.session()?, &me);
    }

    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A value comes back from a card as plain text that nothing judged: so a kind whose value
    /// the admin holds to something elsewhere is not on one.
    #[test]
    fn a_card_has_the_kinds_of_field_it_names_and_no_other() {
        let undrawn = |field: Field| undrawn(&Card::new().text("Before.").field(field)).is_some();

        for field in [
            Field::text("a", "A"),
            Field::email("a", "A"),
            Field::password("a", "A"),
            Field::textarea("a", "A"),
            Field::checkbox("a", "A"),
            Field::select("a", "A", [("x", "X")]),
        ] {
            assert!(!undrawn(field));
        }
        for field in [
            Field::attachment("a", "A").pictures(),
            Field::attachment("a", "A").disabled(),
            Field::lookup("a", "A", [("x", "X")]),
            Field::tags("a", "A", "tags", 5),
            Field::rich_text("a", "A"),
            Field::checklist("a", "A", [("x", "X", 0)]),
            Field::date_time("a", "A"),
            Field::number("a", "A"),
            Field::color("a", "A"),
        ] {
            assert!(undrawn(field));
        }
    }
}
