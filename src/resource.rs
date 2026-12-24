//! Resources: the lists of records that the application and packages show in the admin.
//!
//! A resource says what its list looks like and fetches one page of it. The admin does the rest:
//! the menu item, the route, the search box, sorting, paging and the bulk controls.

use std::collections::BTreeMap;
use std::fmt;
use std::future::Future;
use std::pin::Pin;

use laravel::http::UploadedFile;
use laravel::prelude::Request;
use serde::{Deserialize, Serialize};

/// The most rows one page of a list may hold, whatever a resource asks for.
pub const MAX_PER_PAGE: u64 = 200;

/// The longest id the admin passes on to a resource, in bytes.
pub(crate) const MAX_ID: usize = 191;

/// Whether `key` can name a column, a field or a bulk action: lowercase letters, digits and `_`,
/// starting with a letter. Keys are names in the address and in the page's own objects. A view's
/// key is not held to this: it is a value, matched against the views there are and shown as text.
///
/// Of the names every object in a browser already has, that alphabet leaves out all but
/// `constructor` (`__proto__` starts with `_`, `toString` and the rest have a capital), so that
/// one is refused by name.
pub(crate) fn is_key(key: &str) -> bool {
    key.len() <= 64
        && key != "constructor"
        && key.starts_with(|first: char| first.is_ascii_lowercase())
        && key
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// One column of a resource's list.
#[derive(Debug, Clone, Serialize)]
pub struct Column {
    /// The column's name: the key of its cell in each [`Row`], and its name in the address when
    /// the list is sorted by it.
    pub key: String,
    /// The header shown.
    pub label: String,
    /// Whether the header sorts the list. The resource then honours [`ListQuery::sort`].
    pub sortable: bool,
    /// Right-aligned with tabular figures, for counts and totals.
    pub numeric: bool,
}

impl Column {
    /// A column named `key`, with the header `label`.
    pub fn new(key: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            sortable: false,
            numeric: false,
        }
    }

    /// Lets the header sort the list by this column.
    #[must_use]
    pub const fn sortable(mut self) -> Self {
        self.sortable = true;
        self
    }

    /// Right-aligns the column, for counts and totals.
    #[must_use]
    pub const fn numeric(mut self) -> Self {
        self.numeric = true;
        self
    }
}

/// Something done to the rows ticked in a list, such as deleting them.
#[derive(Debug, Clone, Serialize)]
pub struct BulkAction {
    /// The action's name, as [`Resource::bulk`] receives it.
    pub key: String,
    /// The text shown in the list of actions.
    pub label: String,
    /// A question the admin asks before running the action. Without one it runs at once.
    pub confirm: Option<String>,
    /// Whether the action is also offered for one record alone: as a link under its row in the
    /// list, and beside the button that saves on its edit screen.
    pub row: bool,
}

impl BulkAction {
    /// An action named `key`, shown as `label`.
    pub fn new(key: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            confirm: None,
            row: false,
        }
    }

    /// Offers the action for one record alone too, as WordPress offers "Delete permanently"
    /// under a row and on the record's own screen. It runs through [`Resource::bulk`] with that
    /// one id, behind the same checks as any other run of the action.
    #[must_use]
    pub const fn on_row(mut self) -> Self {
        self.row = true;
        self
    }

    /// Asks `question` before the action runs, for one that can't be undone.
    #[must_use]
    pub fn confirm(mut self, question: impl Into<String>) -> Self {
        self.confirm = Some(question.into());
        self
    }
}

/// Something a person does with a resource. The resource names the capability each one needs,
/// and the admin lets nobody through who doesn't hold it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action<'a> {
    /// Seeing the list.
    List,
    /// Adding a record.
    Create,
    /// Opening a record's edit screen and saving it.
    Edit,
    /// Running the bulk action with this key.
    Bulk(&'a str),
}

/// One way of narrowing a list, shown as a link above it: a role on the Users screen, a status
/// on a list of posts.
#[derive(Debug, Clone, Serialize)]
pub struct View {
    /// The view's name in the address.
    pub key: String,
    /// The text of its link.
    pub label: String,
    /// How many rows it holds, when the resource counts them.
    pub count: Option<u64>,
}

impl View {
    /// A view named `key`, shown as `label`.
    pub fn new(key: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            count: None,
        }
    }

    /// Shows how many rows the view holds.
    #[must_use]
    pub const fn count(mut self, rows: u64) -> Self {
        self.count = Some(rows);
        self
    }
}

/// A choice above a list that narrows it, shown as a drop-down beside the bulk actions: an
/// author or a month on a list of posts. Several can be chosen at once, one value of each.
#[derive(Debug, Clone, Serialize)]
pub struct Filter {
    /// The filter's name: the key of its value in [`ListQuery::filters`]. Lowercase letters,
    /// digits and `_`.
    pub key: String,
    /// What the drop-down shows while nothing is chosen, such as `All dates`.
    pub label: String,
    /// The choices, as `(value, label)` pairs. The admin passes on only these values.
    pub options: Vec<(String, String)>,
}

impl Filter {
    /// A filter named `key`, which shows `label` while nothing is chosen.
    pub fn new<V: Into<String>, L: Into<String>>(
        key: impl Into<String>,
        label: impl Into<String>,
        options: impl IntoIterator<Item = (V, L)>,
    ) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            options: options
                .into_iter()
                .map(|(value, label)| (value.into(), label.into()))
                .collect(),
        }
    }
}

/// How a list is sorted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sort {
    /// The key of one of the resource's sortable columns.
    pub column: String,
    /// Highest first.
    pub descending: bool,
}

/// The page of a list that was asked for. The admin has already checked every value against the
/// resource: the sort names a sortable column, and the page size is the resource's own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListQuery {
    /// The text searched for, trimmed. `None` when nothing was typed or the resource isn't
    /// searchable.
    pub search: Option<String>,
    /// The sort asked for. `None` leaves the order to the resource.
    pub sort: Option<Sort>,
    /// The key of the view asked for, one of the resource's [`views`](Resource::views). `None`
    /// shows every row.
    pub view: Option<String>,
    /// What was chosen in the resource's [`filters`](Resource::filters), by filter key: only
    /// filters the resource gave for this request, each with one of its own values.
    pub filters: BTreeMap<String, String>,
    /// The page, from 1.
    pub page: u64,
    /// How many rows a page holds.
    pub per_page: u64,
    /// Whether the rows are for a grid of tiles or for a picker, which show each row's
    /// [`Attachment`] and its first cell and nothing else: a resource may then leave out what
    /// only the table's other columns show.
    pub grid: bool,
}

impl ListQuery {
    /// How many rows come before this page.
    #[must_use]
    pub const fn offset(&self) -> u64 {
        (self.page - 1).saturating_mul(self.per_page)
    }
}

/// One size a picture is kept in, such as a thumbnail.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Size {
    /// The size's name, as the page's own objects and a picture's `size-…` class carry it:
    /// `thumbnail`, `medium`, `large`.
    pub name: String,
    /// What a person is shown: `Thumbnail`.
    pub label: String,
    /// Where the picture is, in this size.
    pub url: String,
    /// Its width in pixels.
    pub width: u32,
    /// Its height in pixels.
    pub height: u32,
}

/// A file a record stands for, as WordPress's attachment: what a tile of a grid shows, what a
/// picker hands to the editor, and what an attachment field of a form previews.
///
/// The page draws nothing of it as HTML. Its addresses become the `src` of a picture or the
/// `href` of a link only when they are `http`, `https` or a path on this site, and a picture
/// from another site is drawn only when that site was named with
/// [`Admin::pictures_from`](crate::Admin::pictures_from): the admin's content security policy
/// lets no other in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Attachment {
    /// Where the file itself is.
    pub url: String,
    /// The file's name, such as `photo.jpg`.
    pub name: String,
    /// The record's title.
    pub title: String,
    /// The file's type, such as `image/jpeg`.
    pub mime: String,
    /// The text that stands in for a picture where it can't be seen.
    pub alt: String,
    /// Whether a browser draws the file as a picture.
    pub picture: bool,
    /// The picture's width in pixels, when it is one and its size is known.
    pub width: Option<u32>,
    /// The picture's height in pixels.
    pub height: Option<u32>,
    /// The smaller sizes the picture is kept in, smallest first. The file itself is not among
    /// them: it is the full size.
    pub sizes: Vec<Size>,
}

impl Attachment {
    /// A file at `url`, named `name`, of the type `mime`. Its title starts as its name.
    pub fn new(url: impl Into<String>, name: impl Into<String>, mime: impl Into<String>) -> Self {
        let name = name.into();

        Self {
            url: url.into(),
            title: name.clone(),
            name,
            mime: mime.into(),
            alt: String::new(),
            picture: false,
            width: None,
            height: None,
            sizes: Vec::new(),
        }
    }

    /// Sets the record's title.
    #[must_use]
    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = title.into();
        self
    }

    /// Sets the text that stands in for the picture.
    #[must_use]
    pub fn alt(mut self, alt: impl Into<String>) -> Self {
        self.alt = alt.into();
        self
    }

    /// Says that the file is a picture a browser draws, `width` pixels by `height`.
    #[must_use]
    pub const fn picture(mut self, width: u32, height: u32) -> Self {
        self.picture = true;
        self.width = Some(width);
        self.height = Some(height);
        self
    }

    /// Adds a smaller size the picture is kept in. Add them smallest first.
    #[must_use]
    pub fn size(
        mut self,
        name: impl Into<String>,
        label: impl Into<String>,
        url: impl Into<String>,
        width: u32,
        height: u32,
    ) -> Self {
        self.sizes.push(Size {
            name: name.into(),
            label: label.into(),
            url: url.into(),
            width,
            height,
        });
        self
    }
}

/// What a resource's upload screen takes: see [`Resource::uploads`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Uploads {
    /// The largest file taken, in bytes. No more of an upload's request is read than this and
    /// 64 kB for the form around the file, whatever another resource takes, and none of it is
    /// written to the temporary folder for someone who may not add to the resource.
    pub max_bytes: u64,
    /// The endings of the names the file chooser offers, without their dots: `jpg`, `pdf`. It
    /// is a help to the person choosing and no check: [`Resource::upload`] judges each file.
    pub accept: Vec<String>,
}

impl Uploads {
    /// Uploads of files up to `max_bytes` bytes.
    #[must_use]
    pub const fn new(max_bytes: u64) -> Self {
        Self {
            max_bytes,
            accept: Vec::new(),
        }
    }

    /// Names the endings the file chooser offers, without their dots.
    #[must_use]
    pub fn accept<E: Into<String>>(mut self, endings: impl IntoIterator<Item = E>) -> Self {
        self.accept = endings.into_iter().map(Into::into).collect();
        self
    }
}

/// One row of a list.
#[derive(Debug, Clone, Serialize)]
pub struct Row {
    id: String,
    cells: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    locked: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    file: Option<Attachment>,
}

impl Row {
    /// A row for the record `id`. Bulk actions receive this value back.
    pub fn new(id: impl ToString) -> Self {
        Self {
            id: id.to_string(),
            cells: BTreeMap::new(),
            locked: false,
            file: None,
        }
    }

    /// Says which file the row stands for. A grid shows it as the row's tile, the table beside
    /// the row's title, and a picker hands it to whatever asked for a file.
    #[must_use]
    pub fn attachment(mut self, file: Attachment) -> Self {
        self.file = Some(file);
        self
    }

    /// Shows the row without a way into its edit screen: someone else's post, for a person
    /// who may edit only their own. It is what the list shows and nothing more. What keeps the
    /// record from being opened or saved is the resource, which answers
    /// `laravel::abort!(403)` from [`find`](Resource::find), [`update`](Resource::update) and
    /// [`bulk`](Resource::bulk) for a record that isn't this person's.
    #[must_use]
    pub const fn locked(mut self) -> Self {
        self.locked = true;
        self
    }

    /// Sets the text shown in the column named `key`. The admin shows it as plain text.
    #[must_use]
    pub fn cell(mut self, key: impl Into<String>, value: impl ToString) -> Self {
        self.cells.insert(key.into(), value.to_string());
        self
    }
}

/// One page of a list, and how many rows the whole list has.
#[derive(Debug, Clone, Default)]
pub struct Listing {
    /// The rows of the page asked for.
    pub rows: Vec<Row>,
    /// How many rows match the search, on every page together.
    pub total: u64,
}

/// A message shown at the top of the next admin page, such as the result of a bulk action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notice {
    kind: NoticeKind,
    message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum NoticeKind {
    Success,
    Error,
}

impl Notice {
    /// Says that something was done.
    pub fn success(message: impl Into<String>) -> Self {
        Self {
            kind: NoticeKind::Success,
            message: message.into(),
        }
    }

    /// Says that something was refused or went wrong, in words meant for the person reading.
    pub fn error(message: impl Into<String>) -> Self {
        Self {
            kind: NoticeKind::Error,
            message: message.into(),
        }
    }
}

/// How a field of an add or edit screen is filled in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", content = "options", rename_all = "lowercase")]
pub enum FieldKind {
    /// One line of text.
    Text,
    /// An email address. The admin checks that it has the shape of one.
    Email,
    /// A password. The admin never sends its value to the browser, and an edit screen may
    /// leave it empty to keep the password as it is.
    Password,
    /// Several lines of text.
    Textarea,
    /// One of a few choices, as `(value, label)` pairs. The admin accepts only these values.
    Select(Vec<(String, String)>),
    /// A tick box. Its value is `1` when ticked and empty when not.
    Checkbox,
    /// A date and a time of day, as `2026-12-22T14:30`: the form a browser's own date-and-time
    /// box gives. The admin checks that it is a real date and time. It names no time zone: the
    /// resource reads it in the zone it keeps its times in.
    #[serde(rename = "datetime")]
    DateTime,
    /// Formatted text, written in an editor with a Visual and a Text tab and stored as HTML.
    ///
    /// As in WordPress, whoever holds the `unfiltered_html` capability (the Administrator and
    /// Editor roles, as installed) saves the HTML they wrote, scripts and styles included.
    /// Everyone else's is filtered before the resource is given it: see
    /// [`filter_html`](crate::filter_html). So what such a field holds is HTML to show as it
    /// is, written by people the application trusts with its pages or made safe for them.
    #[serde(rename = "richtext")]
    RichText,
    /// A file of the library named with [`Admin::library`](crate::Admin::library), as
    /// WordPress's featured image is one: its value is that record's id, or empty. The form
    /// shows the file [`Field::shows`] names, and, unless the field is disabled, a button that
    /// opens the library to choose another. The admin checks that the value could be an id;
    /// whether it names a record, and one this person may use, is the resource's to judge.
    Attachment,
}

/// Where a field stands on a screen laid out like WordPress's post screen: see
/// [`Field::title`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Place {
    /// A row of the form table, or on a post screen a box of its own in the main column,
    /// named by the field's label. Formatted text stands there without a box, as the editor.
    #[default]
    Row,
    /// The screen's title: the large box at the top.
    Title,
    /// Right under the title, on one line, as WordPress shows a post's permalink.
    Under,
    /// A box in the column at the side, such as Publish. Fields that name the same box share it.
    Side,
}

/// Which of a status field's values mean what, on a screen laid out like WordPress's post
/// screen: see [`Field::post_status`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PostStatus {
    /// The value of a draft.
    pub draft: String,
    /// The value of something waiting to be looked at by whoever may publish it.
    pub pending: String,
    /// The value of something published.
    pub published: String,
}

/// One field of a resource's add and edit screens.
#[derive(Debug, Clone, Serialize)]
pub struct Field {
    /// The field's name: the key of its value in [`Values`].
    pub key: String,
    /// The label shown beside it.
    pub label: String,
    /// How it is filled in.
    #[serde(flatten)]
    pub kind: FieldKind,
    /// Whether it must be filled in. A required password is required when adding only.
    pub required: bool,
    /// The longest value the admin accepts, in characters.
    pub max: usize,
    /// A line of help shown under the field.
    pub help: Option<String>,
    /// Shown but not changeable. The admin never reads a disabled field from the form: its
    /// value reaches the resource empty.
    pub disabled: bool,
    /// The value the add screen starts with.
    pub initial: String,
    /// Where it stands on a screen laid out like WordPress's post screen.
    pub place: Place,
    /// The box at the side it stands in, when its place is [`Place::Side`].
    pub group: Option<String>,
    /// Set on the field that is the status of what the screen saves: see
    /// [`post_status`](Self::post_status).
    pub status: Option<PostStatus>,
    /// The file an attachment field shows: see [`shows`](Self::shows).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attachment: Option<Attachment>,
}

impl Field {
    fn new(key: impl Into<String>, label: impl Into<String>, kind: FieldKind, max: usize) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            kind,
            required: false,
            max,
            help: None,
            disabled: false,
            initial: String::new(),
            place: Place::Row,
            group: None,
            status: None,
            attachment: None,
        }
    }

    /// One line of text, up to 255 characters.
    pub fn text(key: impl Into<String>, label: impl Into<String>) -> Self {
        Self::new(key, label, FieldKind::Text, 255)
    }

    /// An email address.
    pub fn email(key: impl Into<String>, label: impl Into<String>) -> Self {
        Self::new(key, label, FieldKind::Email, 255)
    }

    /// A password. It is required when adding and may stay empty when editing.
    pub fn password(key: impl Into<String>, label: impl Into<String>) -> Self {
        let mut field = Self::new(key, label, FieldKind::Password, 255);
        field.required = true;
        field
    }

    /// Several lines of text, up to 16,000 characters unless [`max`](Self::max) says otherwise.
    /// That many fit a MySQL `TEXT` column, which holds 65,535 bytes, whatever the characters.
    pub fn textarea(key: impl Into<String>, label: impl Into<String>) -> Self {
        Self::new(key, label, FieldKind::Textarea, 16_000)
    }

    /// One of a few choices, as `(value, label)` pairs.
    pub fn select<V: Into<String>, L: Into<String>>(
        key: impl Into<String>,
        label: impl Into<String>,
        options: impl IntoIterator<Item = (V, L)>,
    ) -> Self {
        let options = options
            .into_iter()
            .map(|(value, label)| (value.into(), label.into()))
            .collect();
        Self::new(key, label, FieldKind::Select(options), 255)
    }

    /// A tick box.
    pub fn checkbox(key: impl Into<String>, label: impl Into<String>) -> Self {
        Self::new(key, label, FieldKind::Checkbox, 1)
    }

    /// A date and a time of day. Its value is `2026-12-22T14:30`, or empty.
    pub fn date_time(key: impl Into<String>, label: impl Into<String>) -> Self {
        Self::new(key, label, FieldKind::DateTime, 16)
    }

    /// Formatted text, stored as HTML that the admin has cleaned. Up to 200,000 characters of
    /// HTML unless [`max`](Self::max) says otherwise, which needs a column that holds as much:
    /// on MySQL a `MEDIUMTEXT`, since a `TEXT` holds 65,535 bytes.
    pub fn rich_text(key: impl Into<String>, label: impl Into<String>) -> Self {
        Self::new(key, label, FieldKind::RichText, 200_000)
    }

    /// A file of the admin's library, by its record's id: a picture or any other file. Disabled,
    /// it is a preview and nothing else, as on the screen that edits the file's own record.
    pub fn attachment(key: impl Into<String>, label: impl Into<String>) -> Self {
        Self::new(key, label, FieldKind::Attachment, MAX_ID)
    }

    /// Says which file an attachment field shows: the one its value names now. The resource
    /// gives it with the field, since only the resource knows the record behind an id.
    #[must_use]
    pub fn shows(mut self, file: Attachment) -> Self {
        self.attachment = Some(file);
        self
    }

    /// Requires the field to be filled in.
    #[must_use]
    pub const fn required(mut self) -> Self {
        self.required = true;
        self
    }

    /// Sets the longest value the admin accepts, in characters.
    #[must_use]
    pub const fn max(mut self, characters: usize) -> Self {
        self.max = characters;
        self
    }

    /// Shows a line of help under the field.
    #[must_use]
    pub fn help(mut self, help: impl Into<String>) -> Self {
        self.help = Some(help.into());
        self
    }

    /// Lets the field stay empty. A password field is required when adding unless this is set.
    #[must_use]
    pub const fn optional(mut self) -> Self {
        self.required = false;
        self
    }

    /// Shows the field without letting it be changed. What the browser sends for it is ignored.
    #[must_use]
    pub const fn disabled(mut self) -> Self {
        self.disabled = true;
        self
    }

    /// Sets the value the add screen starts with.
    #[must_use]
    pub fn initial(mut self, value: impl Into<String>) -> Self {
        self.initial = value.into();
        self
    }

    /// Makes this field the screen's title, and the screen one laid out like WordPress's post
    /// screen: the title large at the top, the editor under it, boxes for the other fields
    /// below, and a column at the side whose first box holds the button that saves. A screen
    /// with no title field stays a table of rows.
    #[must_use]
    pub const fn title(mut self) -> Self {
        self.place = Place::Title;
        self
    }

    /// Puts the field on one line right under the title, as WordPress shows a post's permalink.
    #[must_use]
    pub const fn under_title(mut self) -> Self {
        self.place = Place::Under;
        self
    }

    /// Puts the field into the box named `name` in the column at the side, such as `Publish`.
    /// The first box named holds the button that saves.
    #[must_use]
    pub fn side(mut self, name: impl Into<String>) -> Self {
        self.place = Place::Side;
        self.group = Some(name.into());
        self
    }

    /// Says that this select, in the first box at the side, is the status of what the screen
    /// saves, and which of its values are a draft, something pending and something published.
    /// The box then has WordPress's buttons in place of one: `Save Draft` (or `Save as
    /// Pending`) beside `Publish`, `Schedule` when a date in the same box lies ahead, `Submit
    /// for Review` for someone whose choices don't include the published value, and `Update`
    /// once the record is published.
    ///
    /// The buttons only choose among the values the field offers this person. What may be
    /// saved is still the resource's to decide, as with any select.
    #[must_use]
    pub fn post_status(
        mut self,
        draft: impl Into<String>,
        pending: impl Into<String>,
        published: impl Into<String>,
    ) -> Self {
        self.status = Some(PostStatus {
            draft: draft.into(),
            pending: pending.into(),
            published: published.into(),
        });
        self
    }
}

/// The values of a record's fields, by field key. A resource receives only the fields it gave
/// for this request, each already checked against the field's kind, and a value for every one
/// of them. A disabled field's value is always empty.
pub type Values = BTreeMap<String, String>;

/// What is wrong with the values that were sent, by field key, in words for the person filling
/// in the form.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Invalid(pub(crate) BTreeMap<String, String>);

/// The key of a problem that belongs to the whole form and not to one field.
pub(crate) const FORM: &str = "_form";

/// The key that says the record is no longer what the form showed.
pub(crate) const STALE: &str = "_stale";

/// What an edit form showed when it was drawn, as the save that came from it says: the
/// [`fingerprint`] of the values the form [`shown`] the person.
#[derive(Debug, Clone)]
pub(crate) struct Seen(pub(crate) String);

/// What the form behind this save showed when it was drawn: the [`fingerprint`] of what it
/// [`shown`] the person. `None` when the request didn't say.
///
/// The admin compares it with the record before it calls [`update`](Resource::update), and sends
/// the person back to a fresh form when they differ. A resource that reads the record again
/// inside a transaction compares once more there, and answers [`Invalid::stale`]: between the
/// admin's look and the resource's lock, someone else's change may have landed.
#[must_use]
pub fn seen(request: &Request) -> Option<&str> {
    request.extension::<Seen>().map(|seen| seen.0.as_str())
}

/// What an edit form shows of a record: a value for each of the `fields` this person was given,
/// from what [`find`](Resource::find) gave, and nothing for a password. It is what the page is
/// sent, and so what a form's [`fingerprint`] is made of.
///
/// The fingerprint goes to the browser, where anyone who has it can try values against it. So it
/// is made only of what that person was shown anyway: never of a password, and never of a field
/// the resource kept from them.
#[must_use]
pub fn shown(fields: &[Field], found: &Values) -> Values {
    fields
        .iter()
        .map(|field| {
            let value = match field.kind {
                FieldKind::Password => String::new(),
                _ => found.get(&field.key).cloned().unwrap_or_default(),
            };
            (field.key.clone(), value)
        })
        .collect()
}

/// A short text that is the same for the same values and differs when any of them does. An edit
/// form carries the fingerprint of what it [`shown`], so a save can tell whether the record is
/// still what the person was looking at. It is no secret and keeps none: make it only of values
/// the person may see.
#[must_use]
pub fn fingerprint(values: &Values) -> String {
    use std::hash::{Hash, Hasher};

    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    values.hash(&mut hasher);

    format!("{:016x}", hasher.finish())
}

impl Invalid {
    /// A problem with the whole form, shown above it.
    pub fn form(message: impl Into<String>) -> Self {
        Self::field(FORM, message)
    }

    /// The record changed after the form was drawn ([`seen`]). Nothing is saved, and the person
    /// gets the form again as the record is now: a form saved as it was drawn would put back
    /// what someone else has since taken away.
    #[must_use]
    pub fn stale() -> Self {
        Self::field(STALE, "")
    }

    pub(crate) fn is_stale(&self) -> bool {
        self.0.contains_key(STALE)
    }

    /// One field's problem.
    pub fn field(key: impl Into<String>, message: impl Into<String>) -> Self {
        Self::default().and(key, message)
    }

    /// Adds another field's problem.
    #[must_use]
    pub fn and(mut self, key: impl Into<String>, message: impl Into<String>) -> Self {
        self.0.insert(key.into(), message.into());
        self
    }
}

/// A list of records in the admin. Register one with
/// [`Admin::resource`](crate::Admin::resource).
///
/// ```ignore
/// struct Posts;
///
/// impl Resource for Posts {
///     fn slug(&self) -> &str { "posts" }
///     fn label(&self) -> &str { "Posts" }
///     fn capability(&self, _: Action<'_>) -> &str { "edit_posts" }
///     fn columns(&self) -> Vec<Column> {
///         vec![Column::new("title", "Title").sortable(), Column::new("author", "Author")]
///     }
///
///     async fn list(&self, _: &Request, query: &ListQuery) -> laravel::Result<Listing> {
///         let page = Post::query().order_by(Post::title).paginate(query.per_page).page(query.page).await?;
///         let total = page.total();
///         let rows = page.into_items().into_iter()
///             .map(|post| Row::new(post.id).cell("title", post.title).cell("author", post.author))
///             .collect();
///
///         Ok(Listing { rows, total })
///     }
/// }
/// ```
pub trait Resource: Send + Sync + 'static {
    /// The resource's name in addresses: `posts` lists it at `{admin}/posts`. Lowercase letters,
    /// digits, `-` and `_`.
    fn slug(&self) -> &str;

    /// The name shown in the menu and as the list's heading, such as `Posts`.
    fn label(&self) -> &str;

    /// The capability a person needs for `action`, by the name it was registered with
    /// ([`Admin::capability`](crate::Admin::capability)). The admin checks it on every request,
    /// before the resource is asked for anything. It says what a person may do, not to which
    /// records: a resource that keeps some records from some people does so itself, in
    /// [`find`](Self::find), [`update`](Self::update) and [`bulk`](Self::bulk).
    fn capability(&self, action: Action<'_>) -> &str;

    /// What one row and several rows are called in the count under the list: `("post", "posts")`.
    fn noun(&self) -> (&str, &str) {
        ("item", "items")
    }

    /// The list's columns, in the order shown. The first carries each row's title.
    fn columns(&self) -> Vec<Column>;

    /// Whether the list has a search box. The resource then honours [`ListQuery::search`].
    fn searchable(&self) -> bool {
        false
    }

    /// How many rows a page holds, up to [`MAX_PER_PAGE`].
    fn per_page(&self) -> u64 {
        20
    }

    /// What can be done to the rows ticked in the list.
    fn bulk_actions(&self) -> Vec<BulkAction> {
        Vec::new()
    }

    /// The ways of narrowing the list, shown as links above it. The resource then honours
    /// [`ListQuery::view`].
    fn views(&self, request: &Request) -> impl Future<Output = laravel::Result<Vec<View>>> + Send {
        let _ = request;
        async { Ok(Vec::new()) }
    }

    /// The choices that narrow the list, shown as drop-downs above it, for the person asking.
    /// The resource then honours [`ListQuery::filters`].
    fn filters(&self, request: &Request) -> impl Future<Output = laravel::Result<Vec<Filter>>> + Send {
        let _ = request;
        async { Ok(Vec::new()) }
    }

    /// The fields of the add screen (`id` is `None`) or of the record `id`'s edit screen, for
    /// the person asking. The form is checked against the same fields when it comes back, so a
    /// field left out here can't be set, and a select takes only the options given here.
    fn fields(&self, request: &Request, id: Option<&str>) -> impl Future<Output = laravel::Result<Vec<Field>>> + Send {
        let _ = (request, id);
        async { Ok(Vec::new()) }
    }

    /// Whether records can be added: the list then has an "Add" button, and
    /// [`create`](Self::create) is called with what was filled in.
    fn creatable(&self) -> bool {
        false
    }

    /// Whether records can be edited: each row then links to its edit screen, which
    /// [`find`](Self::find) fills and [`update`](Self::update) saves.
    fn editable(&self) -> bool {
        false
    }

    /// Whether the list can be shown as a grid of tiles, as WordPress's media library is: each
    /// row is then a tile that shows the row's [`Attachment`]. The grid is what a plain visit
    /// shows, and the table is one click away.
    fn grid(&self) -> bool {
        false
    }

    /// What the resource's upload screen takes, when records are added by uploading files.
    /// `{admin}/{slug}/new` is then a screen to drop files on, in place of a form, and each
    /// file is handed to [`upload`](Self::upload). The capability asked is the one for
    /// [`Action::Create`].
    fn uploads(&self) -> Option<Uploads> {
        None
    }

    /// Takes one uploaded file and answers with the row of the record it became, or says why
    /// the file can't be taken.
    ///
    /// The admin has asked who is sending, once before the body was read and once more after
    /// it arrived, of the person as they then were ([`Access::now`](crate::Access::now)), and
    /// has read no more than the resource's [`Uploads::max_bytes`] and the form around it. A
    /// resource that keeps the file inside a transaction of its own, or after any other wait,
    /// asks once more there, with the same call: the admin's answer was for the moment it was
    /// given. Everything about the file is still the resource's to judge: its name comes from
    /// the browser, and so does the type the browser claims. Its bytes lie in a temporary
    /// file that is removed when the request ends.
    fn upload(
        &self,
        request: &Request,
        file: &UploadedFile,
    ) -> impl Future<Output = laravel::Result<Result<Row, Invalid>>> + Send {
        let _ = (request, file);
        let message = format!("{} takes no uploads.", self.label());
        async move { Err(laravel::Error::msg(message)) }
    }

    /// The sites, or folders of them, that the pictures on this resource's pages are served
    /// from, when that is not the application itself: `https://cdn.example.com`, or
    /// `https://storage.example.com/my-bucket`. The admin's content security policy names them
    /// for pictures, in the one answer that was asked for and in no other. Each address is
    /// judged as [`Admin::pictures_from`](crate::Admin::pictures_from) judges one. One that
    /// can't be named is left out, as is one that no longer fits beside those named before it,
    /// and nothing is written for either at a level a log keeps:
    /// [`Admin::pictures_fit`](crate::Admin::pictures_fit) says beforehand whether a set
    /// fits, and which address can't be named. Name a handful: every address given is read.
    ///
    /// It is asked for this resource's own pages (its list as a grid or a table, its upload
    /// screen, its add and edit screens), once the admin has checked the page's capability,
    /// and not for the chooser's rows. The resource named with
    /// [`Admin::library`](crate::Admin::library) is asked for another resource's add and edit
    /// screens as well, when their form has an attachment field or formatted text and the
    /// person asking may see the library's list: nobody else is told where the library's
    /// files are served from. One answer names the application's own sources first, then the
    /// library's, then those of the page's own resource.
    ///
    /// A browser takes a policy with a document. So when the page is loaded as a document,
    /// what is said here goes into that answer's policy. And when the page is asked for from
    /// another page of the admin, inside the open page, the method is asked before anything of
    /// the page is done: when it names a source, the visit is answered with a load of the page
    /// as a document, and nothing of the page is run for it. (A page that asks for itself
    /// again, by its own search or paging or after a save, is in its own document already,
    /// and nobody is asked for that.) So the method runs for every coming to such a page, and
    /// it may ask the database: nothing is kept between requests, here or in the admin.
    /// When it fails, the page is answered without these sources, and the failure is an error
    /// line of that request.
    fn picture_sources(&self, request: &Request) -> impl Future<Output = laravel::Result<Vec<String>>> + Send {
        let _ = request;
        async { Ok(Vec::new()) }
    }

    /// Whether the screen's forms and changes are only for someone who typed their password in
    /// the last fifteen minutes. Anyone else is sent to type it first, and then back. It is for
    /// screens that decide who may do what, where an open session alone shouldn't be enough:
    /// the admin's own Users and Roles screens ask for it.
    fn confirms_password(&self) -> bool {
        false
    }

    /// Fetches the page `query` asks for. `request` is the visit, for a list that depends on
    /// who is looking.
    fn list(&self, request: &Request, query: &ListQuery) -> impl Future<Output = laravel::Result<Listing>> + Send;

    /// Runs the bulk action `action` on the rows `ids`, and says what happened.
    ///
    /// `action` is one of [`bulk_actions`](Self::bulk_actions). The ids come from the browser:
    /// they are text of a bounded length and count, and nothing more is known about them. The
    /// resource decides which of them the person may act on.
    fn bulk(
        &self,
        request: &Request,
        action: &str,
        ids: &[String],
    ) -> impl Future<Output = laravel::Result<Notice>> + Send {
        let _ = (request, ids);
        let message = format!("{} can't do `{action}`.", self.label());
        async move { Ok(Notice::error(message)) }
    }

    /// The current values of the record `id`, for its edit screen. `None` when there is no such
    /// record, or it isn't this person's to edit: the admin then answers "not found". The id
    /// comes from the address, so nothing is known about it but its length.
    fn find(&self, request: &Request, id: &str) -> impl Future<Output = laravel::Result<Option<Values>>> + Send {
        let _ = (request, id);
        async { Ok(None) }
    }

    /// Adds a record from `values` and returns its id, or says which values it can't accept.
    fn create(
        &self,
        request: &Request,
        values: &Values,
    ) -> impl Future<Output = laravel::Result<Result<String, Invalid>>> + Send {
        let _ = (request, values);
        let message = format!("{} can't be added to.", self.label());
        async move { Err(laravel::Error::msg(message)) }
    }

    /// Saves `values` to the record `id`, or says which values it can't accept. A password
    /// field left empty arrives empty: keep the password as it is. `Ok(None)` when there is no
    /// such record, or it isn't this person's to edit.
    fn update(
        &self,
        request: &Request,
        id: &str,
        values: &Values,
    ) -> impl Future<Output = laravel::Result<Option<Result<(), Invalid>>>> + Send {
        let _ = (request, id, values);
        async { Ok(None) }
    }
}

type Pending<'a, T> = Pin<Box<dyn Future<Output = laravel::Result<T>> + Send + 'a>>;

/// A [`Resource`] behind a pointer, so the registry can hold resources of different types.
pub(crate) trait AnyResource: Send + Sync {
    fn slug(&self) -> &str;
    fn label(&self) -> &str;
    fn noun(&self) -> (&str, &str);
    fn columns(&self) -> Vec<Column>;
    fn searchable(&self) -> bool;
    fn per_page(&self) -> u64;
    fn bulk_actions(&self) -> Vec<BulkAction>;
    fn capability(&self, action: Action<'_>) -> &str;
    fn views<'a>(&'a self, request: &'a Request) -> Pending<'a, Vec<View>>;
    fn filters<'a>(&'a self, request: &'a Request) -> Pending<'a, Vec<Filter>>;
    fn fields<'a>(&'a self, request: &'a Request, id: Option<&'a str>) -> Pending<'a, Vec<Field>>;
    fn creatable(&self) -> bool;
    fn editable(&self) -> bool;
    fn confirms_password(&self) -> bool;
    fn picture_sources<'a>(&'a self, request: &'a Request) -> Pending<'a, Vec<String>>;
    fn grid(&self) -> bool;
    fn uploads(&self) -> Option<Uploads>;
    fn upload<'a>(&'a self, request: &'a Request, file: &'a UploadedFile) -> Pending<'a, Result<Row, Invalid>>;
    fn list<'a>(&'a self, request: &'a Request, query: &'a ListQuery) -> Pending<'a, Listing>;
    fn bulk<'a>(&'a self, request: &'a Request, action: &'a str, ids: &'a [String]) -> Pending<'a, Notice>;
    fn find<'a>(&'a self, request: &'a Request, id: &'a str) -> Pending<'a, Option<Values>>;
    fn create<'a>(&'a self, request: &'a Request, values: &'a Values) -> Pending<'a, Result<String, Invalid>>;
    fn update<'a>(
        &'a self,
        request: &'a Request,
        id: &'a str,
        values: &'a Values,
    ) -> Pending<'a, Option<Result<(), Invalid>>>;
}

impl<R: Resource> AnyResource for R {
    fn slug(&self) -> &str {
        Resource::slug(self)
    }

    fn label(&self) -> &str {
        Resource::label(self)
    }

    fn noun(&self) -> (&str, &str) {
        Resource::noun(self)
    }

    fn columns(&self) -> Vec<Column> {
        Resource::columns(self)
    }

    fn searchable(&self) -> bool {
        Resource::searchable(self)
    }

    fn per_page(&self) -> u64 {
        Resource::per_page(self).clamp(1, MAX_PER_PAGE)
    }

    fn bulk_actions(&self) -> Vec<BulkAction> {
        Resource::bulk_actions(self)
    }

    fn capability(&self, action: Action<'_>) -> &str {
        Resource::capability(self, action)
    }

    fn views<'a>(&'a self, request: &'a Request) -> Pending<'a, Vec<View>> {
        Box::pin(Resource::views(self, request))
    }

    fn filters<'a>(&'a self, request: &'a Request) -> Pending<'a, Vec<Filter>> {
        Box::pin(Resource::filters(self, request))
    }

    fn fields<'a>(&'a self, request: &'a Request, id: Option<&'a str>) -> Pending<'a, Vec<Field>> {
        Box::pin(Resource::fields(self, request, id))
    }

    fn creatable(&self) -> bool {
        Resource::creatable(self)
    }

    fn editable(&self) -> bool {
        Resource::editable(self)
    }

    fn confirms_password(&self) -> bool {
        Resource::confirms_password(self)
    }

    fn picture_sources<'a>(&'a self, request: &'a Request) -> Pending<'a, Vec<String>> {
        Box::pin(Resource::picture_sources(self, request))
    }

    fn grid(&self) -> bool {
        Resource::grid(self)
    }

    fn uploads(&self) -> Option<Uploads> {
        Resource::uploads(self)
    }

    fn upload<'a>(&'a self, request: &'a Request, file: &'a UploadedFile) -> Pending<'a, Result<Row, Invalid>> {
        Box::pin(Resource::upload(self, request, file))
    }

    fn list<'a>(&'a self, request: &'a Request, query: &'a ListQuery) -> Pending<'a, Listing> {
        Box::pin(Resource::list(self, request, query))
    }

    fn find<'a>(&'a self, request: &'a Request, id: &'a str) -> Pending<'a, Option<Values>> {
        Box::pin(Resource::find(self, request, id))
    }

    fn create<'a>(&'a self, request: &'a Request, values: &'a Values) -> Pending<'a, Result<String, Invalid>> {
        Box::pin(Resource::create(self, request, values))
    }

    fn update<'a>(
        &'a self,
        request: &'a Request,
        id: &'a str,
        values: &'a Values,
    ) -> Pending<'a, Option<Result<(), Invalid>>> {
        Box::pin(Resource::update(self, request, id, values))
    }

    fn bulk<'a>(&'a self, request: &'a Request, action: &'a str, ids: &'a [String]) -> Pending<'a, Notice> {
        Box::pin(Resource::bulk(self, request, action, ids))
    }
}

impl fmt::Debug for dyn AnyResource {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Resource").field("slug", &self.slug()).finish()
    }
}

#[cfg(test)]
mod tests {
    use super::{Field, is_key};

    #[test]
    fn a_field_says_where_it_stands_on_a_post_screen() {
        let fields = [
            Field::text("title", "Title").title(),
            Field::text("slug", "Slug").under_title(),
            Field::rich_text("body", "Body"),
            Field::select("status", "Status", [("draft", "Draft")]).side("Publish"),
        ];
        let told = serde_json::to_value(&fields).unwrap();
        let places: Vec<_> = told
            .as_array()
            .unwrap()
            .iter()
            .map(|field| (field["place"].as_str().unwrap().to_owned(), field["group"].clone()))
            .collect();
        assert_eq!(
            places,
            [
                ("title".to_owned(), serde_json::Value::Null),
                ("under".to_owned(), serde_json::Value::Null),
                ("row".to_owned(), serde_json::Value::Null),
                ("side".to_owned(), serde_json::json!("Publish")),
            ]
        );
    }

    #[test]
    fn a_key_is_a_plain_name_that_no_object_already_has() {
        for plain in ["name", "can_edit_users", "line_2", "a"] {
            assert!(is_key(plain), "{plain}");
        }
        let long = "a".repeat(65);
        for refused in [
            "",
            "__proto__",
            "constructor",
            "toString",
            "valueOf",
            "hasOwnProperty",
            "Name",
            "a-b",
            "a b",
            "a.b",
            "values[name]",
            "9lives",
            "_private",
            "naïve",
            long.as_str(),
        ] {
            assert!(!is_key(refused), "{refused}");
        }
    }
}
