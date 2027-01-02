//! Resources: the lists of records that the application and packages show in the admin.
//!
//! A resource says what its list looks like and fetches one page of it. The admin does the rest:
//! the menu item, the route, the search box, sorting, paging and the bulk controls.

use std::collections::BTreeMap;
use std::fmt;
use std::future::Future;
use std::pin::Pin;

use std::sync::{Arc, Mutex, MutexGuard, Once, PoisonError};

use laravel::db::{self, AssertSqlSafe, Driver, Transaction};
use laravel::http::UploadedFile;
use laravel::prelude::Request;
use laravel::time::tz::TimeZone;
use laravel::validation::InvalidInput;
use serde::{Deserialize, Serialize};

use crate::card::Press;
use crate::extension::BOX;
use crate::history::AnyHistory;
use crate::on_site::{AnyOnSite, SiteAddress};
use crate::section::{Answer, Asks, Card};
use crate::settings::{OWN_PASSWORD, When};
use crate::tree::MOST_ABOVE;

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
    /// Whether the first click on the header puts the highest first: see [`highest_first`](Self::highest_first).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub highest_first: bool,
    /// Whether the list stands by this column before anybody sorts it: see [`opens_sorted`](Self::opens_sorted).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub opens_sorted: bool,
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
            highest_first: false,
            opens_sorted: false,
            numeric: false,
        }
    }

    /// Lets the header sort the list by this column.
    #[must_use]
    pub const fn sortable(mut self) -> Self {
        self.sortable = true;
        self
    }

    /// Lets the first click on the header of a [sortable](Self::sortable) column put the highest first, and the second one
    /// the lowest, for what people want to see the most or the latest of: a date, a size, a number of votes. Whoever has the
    /// list read to them hears "Sort descending." with the header.
    ///
    /// ```
    /// # use otwdesign_admin::Column;
    /// Column::new("votes", "Votes").sortable().highest_first().numeric();
    /// ```
    ///
    /// The resource does nothing for it: [`ListQuery::sort`] says which way round it is, as ever.
    #[must_use]
    pub const fn highest_first(mut self) -> Self {
        self.highest_first = true;
        self
    }

    /// Says that the list stands by this [sortable](Self::sortable) column where nobody asked for an order, the way round
    /// that the column's first click gives: the lowest first, or the highest with [`highest_first`](Self::highest_first).
    /// The header shows it then, and the first click turns the list round instead of leaving it as it is.
    ///
    /// ```
    /// # use otwdesign_admin::Column;
    /// // A list of posts, the latest first.
    /// Column::new("date", "Date").sortable().highest_first().opens_sorted();
    /// ```
    ///
    /// It changes no order: [`ListQuery::sort`] is `None` as before, and the resource answers with the order it says here,
    /// in each of its views and for a search too. Say it of one column. Of several, the first counts.
    #[must_use]
    pub const fn opens_sorted(mut self) -> Self {
        self.opens_sorted = true;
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
    /// Whether it is one that takes nothing away, which is drawn in the colour of any other link
    /// and not in the red of "Delete".
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub plain: bool,
}

impl BulkAction {
    /// An action named `key`, shown as `label`.
    pub fn new(key: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            confirm: None,
            row: false,
            plain: false,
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

    /// Draws the action for one record as any other link, for one that takes nothing away: "Send
    /// password reset" on the Users screen. Without this it is red, as "Delete permanently" is.
    #[must_use]
    pub const fn plain(mut self) -> Self {
        self.plain = true;
        self
    }
}

/// A [`BulkAction`] as a page is told of it, with the address of the page it leads to.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct Offered {
    #[serde(flatten)]
    action: BulkAction,
    #[serde(skip_serializing_if = "Option::is_none")]
    page: Option<String>,
}

impl Offered {
    pub(crate) fn by(resource: &dyn AnyResource, action: BulkAction) -> Self {
        let page = resource
            .page_of(&action.key)
            .map(|page| crate::http::settings().url(page));

        Self { action, page }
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
    /// Running the bulk action with this key, or pressing the button of a
    /// [card](Resource::card) that asks for it. A button's name comes from the browser, and may be
    /// one no card ever had: so answer the capability of what changes records for a name that
    /// isn't known.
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
    /// Where the file itself is. Empty for a file that is there and has no address at the
    /// moment, in a store that can't be reached: a form shows it by its name.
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
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    closed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    file: Option<Attachment>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    sizes_to_come: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    without: Vec<String>,
    #[serde(skip_serializing_if = "is_top")]
    level: usize,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    again: bool,
    /// The slug a visitor finds the record by now.
    #[serde(skip_serializing_if = "Option::is_none")]
    at: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    preview: bool,
}

impl Row {
    /// A row for the record `id`. Bulk actions receive this value back.
    pub fn new(id: impl ToString) -> Self {
        Self {
            id: id.to_string(),
            cells: BTreeMap::new(),
            locked: false,
            closed: false,
            file: None,
            sizes_to_come: Vec::new(),
            without: Vec::new(),
            level: 0,
            again: false,
            at: None,
            preview: false,
        }
    }

    /// Says which file the row stands for. A grid shows it as the row's tile, the table beside
    /// the row's title, and a picker hands it to whatever asked for a file.
    #[must_use]
    pub fn attachment(mut self, file: Attachment) -> Self {
        self.file = Some(file);
        self
    }

    /// Names the smaller sizes of the row's picture that are still being made, as by a queue worker
    /// after an upload: the names that [`Attachment::size`] will say once they are there. The dialog of
    /// the library then asks [`Resource::attachment`] for the file again, and offers each size as soon as
    /// it is in the answer.
    ///
    /// It asks for the one picture that is chosen, while it is chosen, with pauses that grow, eight times
    /// in a minute at the most. So name what is on its way and nothing else: a size that this picture
    /// doesn't get, or that failed for good, is asked for in vain each time somebody chooses the picture.
    /// Left out, nothing is asked. It is for the rows of a [`grid`](Resource::grid) and for the answer of
    /// [`upload`](Resource::upload), and does nothing on a row without a file.
    #[must_use]
    pub fn sizes_to_come<S: Into<String>>(mut self, names: impl IntoIterator<Item = S>) -> Self {
        self.sizes_to_come = names.into_iter().map(Into::into).collect();
        self
    }

    /// The record's id.
    pub(crate) fn id(&self) -> &str {
        &self.id
    }

    /// Adds the cell of a column that isn't the resource's own.
    pub(crate) fn also(&mut self, key: String, text: String) {
        self.cells.insert(key, text);
    }

    /// Shows a record that this person may look at and not change: someone else's post, for a
    /// person who may edit only their own. The row has no way into its edit screen, no action
    /// under it and, as in WordPress, no box to tick, so "Select all" passes it over. For a record
    /// that can be acted on and not opened there is [`without_edit`](Self::without_edit).
    ///
    /// It is what the list shows and nothing more. What keeps the record from being opened, saved
    /// or deleted is the resource, which answers `laravel::abort!(403)` from
    /// [`find`](Resource::find), [`update`](Resource::update) and [`bulk`](Resource::bulk) for a
    /// record that isn't this person's.
    #[must_use]
    pub const fn locked(mut self) -> Self {
        self.locked = true;
        self
    }

    /// Shows the row without a way into its own screen, and with its actions and its box: a post in
    /// the Trash, which is restored before it is edited. It is what the list shows and nothing more, as
    /// with [`locked`](Self::locked).
    #[must_use]
    pub const fn without_edit(mut self) -> Self {
        self.closed = true;
        self
    }

    /// Leaves the action `key` off the ones offered under this row, for a record it is never run
    /// on: "Delete" for WordPress's default category. The record's own screen is told the same by
    /// [`withholds`](Resource::withholds). A row that has none of the list's actions left has no box
    /// to tick. With one left it can be ticked, and the action chosen above the list may be any. So it
    /// is what the list shows and nothing more, and what keeps the record is the resource's answer
    /// in [`bulk`](Resource::bulk).
    #[must_use]
    pub fn without(mut self, key: impl Into<String>) -> Self {
        self.without.push(key.into());
        self
    }

    /// Shows the record `level` steps below the top: with a dash for each before its first cell, as WordPress shows a page
    /// under another. Whoever has the list read to them hears "child of" and the name of the last row before it that stands
    /// one step higher. So give it that one's level and one, and only where that one is on the page.
    ///
    /// [`TreePage`](crate::TreePage) does it for one page of a list whose records know what they are under.
    #[must_use]
    pub const fn level(mut self, level: usize) -> Self {
        self.level = level;
        self
    }

    /// Shows a row of an earlier page once more, above what stands under it. It is there to say where one is: it has its
    /// way into its own screen, and neither a box nor an action, so nothing is done to it from a page that doesn't hold it.
    /// It says "from an earlier page", and is no row of the page's number.
    #[must_use]
    pub const fn shown_again(mut self) -> Self {
        self.again = true;
        self
    }

    /// Sets the text shown in the column named `key`. The admin shows it as plain text.
    #[must_use]
    pub fn cell(mut self, key: impl Into<String>, value: impl ToString) -> Self {
        self.cells.insert(key.into(), value.to_string());
        self
    }

    /// Says that a visitor finds the record at this moment, by this slug: the row then has a "View"
    /// that leads to its page, for a resource that says [where its records are
    /// seen](Resource::on_site). It is said as [`OnSite::public_slug`](crate::OnSite::public_slug)
    /// says it for the record's form, a path where the address has `{path}`, and stands on a
    /// [locked](Self::locked) row too.
    #[must_use]
    pub fn public_at(mut self, slug: impl Into<String>) -> Self {
        self.at = Some(slug.into());
        self
    }

    /// Offers a preview of the record: for one that no visitor finds yet. It stands where the resource
    /// [previews its records](crate::OnSite::previews) and this person may open the row.
    #[must_use]
    pub const fn previews(mut self) -> Self {
        self.preview = true;
        self
    }

    /// The row with what a page can do with of where its record is seen: the slug as it stands in an
    /// address of `site`, and the preview where there are any.
    pub(crate) fn seen_at(mut self, site: Option<&SiteAddress>, previews: bool) -> Self {
        self.at = self.at.and_then(|slug| site?.piece(&slug));
        self.preview = self.preview && previews && !self.locked && !self.closed;
        self
    }

    /// Whether the row says where its record is seen.
    pub(crate) const fn is_public(&self) -> bool {
        self.at.is_some()
    }

    /// The row with the cells of `columns` and no others. A page's data can be read by whoever
    /// is sent the page, so a cell no column shows is not sent with it. Nor are the sizes to come:
    /// only the library's dialog asks for them.
    pub(crate) fn showing(mut self, columns: &[Column]) -> Self {
        self.sizes_to_come.clear();
        self.cells
            .retain(|key, _| columns.iter().any(|column| column.key == *key));
        self
    }
}

/// Whether a row stands at the top, which goes without saying.
#[expect(clippy::trivially_copy_pass_by_ref, reason = "serde hands a reference")]
const fn is_top(level: &usize) -> bool {
    *level == 0
}

/// The rows of a page and no more than a page holds, with those that are [shown again](Row::shown_again) counted apart: a
/// full page keeps its last rows.
pub(crate) fn at_most_a_page(rows: Vec<Row>) -> impl Iterator<Item = Row> {
    let (mut own, mut again) = (MAX_PER_PAGE as usize, MOST_ABOVE);

    rows.into_iter().filter(move |row| {
        let left = if row.again { &mut again } else { &mut own };
        let fits = *left > 0;
        *left = left.saturating_sub(1);
        fits
    })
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
    /// The record it is about, for the page to link to where that is seen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    record: Option<String>,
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
            record: None,
        }
    }

    /// Says that something was refused or went wrong, in words meant for the person reading.
    pub fn error(message: impl Into<String>) -> Self {
        Self {
            kind: NoticeKind::Error,
            message: message.into(),
            record: None,
        }
    }

    /// Shows it at the top of the next page of the admin that this browser asks for: for a route of
    /// a package's own that did something and redirects to its page. A resource, a section and a
    /// button need no such call: the admin shows what they answer.
    ///
    /// ```ignore
    /// Notice::success("Imported.").on_next_page(&request)?;
    ///
    /// Ok(Redirect::to("/admin/sales-map"))
    /// ```
    ///
    /// # Errors
    ///
    /// Fails on a route without a session, which no admin route is.
    pub fn on_next_page(self, request: &Request) -> laravel::Result<()> {
        request.session()?.flash(crate::http::NOTICE, self);

        Ok(())
    }

    /// Names the record the message is about.
    pub(crate) fn about(mut self, id: &str) -> Self {
        self.record = Some(id.to_owned());
        self
    }

    /// The same with `more` behind it.
    pub(crate) fn and(mut self, more: &str) -> Self {
        self.message.push_str(more);
        self
    }

    pub(crate) const fn is_error(&self) -> bool {
        matches!(self.kind, NoticeKind::Error)
    }

    pub(crate) fn message(&self) -> &str {
        &self.message
    }
}

/// How a field of an add or edit screen is filled in.
///
/// A later version may have more kinds. A `match` on them in a package or an application has a `_ =>` for those.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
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
    /// One of many choices, found by searching: the `(value, label)` pairs are one page of them,
    /// the ones the resource chose for this request. See [`Field::lookup`].
    Lookup(Vec<(String, String)>),
    /// Any number of a tree of choices, as tick boxes: `(value, label, depth)`, in the order they
    /// are shown. See [`Field::checklist`].
    Checklist(Vec<(String, String, usize)>),
    /// Any number of names, typed or chosen from suggestions. See [`Field::tags`].
    Tags(Names),
    /// A tick box. Its value is `1` when ticked and empty when not.
    Checkbox,
    /// A date and a time of day, as `2026-12-22T14:30`: the form a browser's own date-and-time
    /// box gives. The admin checks that it is a real date and time. It names no time zone: the
    /// resource reads it in the zone it keeps its times in.
    #[serde(rename = "datetime")]
    DateTime,
    /// A whole number, from `smallest` to `largest`. See [`Field::number`].
    Number {
        /// The smallest the admin accepts.
        smallest: i64,
        /// The largest.
        largest: i64,
    },
    /// A colour, as `#` and six digits: `#2271b1`. See [`Field::color`].
    Color,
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
    /// opens the library to choose another. A value that isn't the record's own is held to the
    /// library when it is saved: see [`Field::attachment`].
    Attachment,
}

/// What a box of tags is told: see [`Field::tags`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Names {
    /// The path inside the admin that answers with names.
    pub from: String,
    /// The most names a value takes.
    pub most: usize,
}

/// Where a tree of tick boxes adds a choice, and what that takes: see [`Field::adds`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Adds {
    /// The slug of the resource the choices are records of.
    pub to: String,
    /// The key of that resource's field a new record is named in.
    pub name: String,
    /// The key of its field that says which record the new one is under, when it has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// How many levels deep the tree goes at most, when it has an end: see [`Field::levels`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub levels: Option<usize>,
    /// What one record is called, in the words the page shows: `Category`. The admin says it, of
    /// the resource's own noun.
    pub(crate) noun: String,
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
    /// Shown but not changeable. The admin never reads a disabled field from the form, and
    /// hands the resource nothing under its key.
    pub disabled: bool,
    /// The value the add screen starts with. It reaches the page as the field's value on that
    /// screen and in no other way: a field is sent without it, so an edit screen carries
    /// nothing of it. A password has none.
    #[serde(skip)]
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
    /// Whether an attachment field takes a picture and no other file: see
    /// [`pictures`](Self::pictures).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub pictures: bool,
    /// The words of an attachment field's buttons, where they are not the admin's: see
    /// [`buttons`](Self::buttons).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub buttons: Option<[String; 3]>,
    /// Where a choice is added from this field: see [`adds`](Self::adds). It reaches the page of
    /// whoever may add one, and of nobody else.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub adds: Option<Adds>,
    /// For which choices the field shows, when it doesn't always: see [`when`](Self::when).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub when: Option<When>,
    /// The time zone a date and a time are typed in, by its name: see [`in_zone`](Self::in_zone).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub zone: Option<String>,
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
            pictures: false,
            buttons: None,
            adds: None,
            when: None,
            zone: None,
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
    ///
    /// A value the record holds that is none of them is shown as itself and kept while the form
    /// sends it back unchanged; another value has to be one of the choices.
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

    /// One of many choices, found by searching, such as a page's parent among every page there
    /// is. Where a [`select`](Self::select) lists every choice, a lookup is sent one page of
    /// them, and the form has a search box that asks for another.
    ///
    /// `options` are the `(value, label)` choices for THIS request, in the order they are shown:
    /// what [`searched`] says the person typed into this field's box, or with nothing typed
    /// whatever the resource shows first. The record's current choice has to be among them, or
    /// the form can't show it by its label. Only the first [`MAX_LOOKUP_OPTIONS`] are kept, so
    /// put the current choice first and ask the database for no more than that many.
    ///
    /// Two things are the resource's to do, because the admin can't:
    ///
    /// - **The choices are sent to whoever opened the form.** [`fields`](Resource::fields) is
    ///   given their request: offer only what that person may be shown, by value and by label.
    /// - **The value that comes back is not held to the choices that were sent**: they were one
    ///   page of many, and the form may have searched since. The admin holds it to a line of
    ///   plain text within [`max`](Self::max) characters, 255 unless set, and then asks the
    ///   resource, in [`allows_choice`](Resource::allows_choice), whether it is a choice of this
    ///   person's. Until the resource answers that, every value is refused.
    ///
    /// On a settings screen both are the screen's: see
    /// [`SettingsScreen::groups`](crate::SettingsScreen::groups) and
    /// [`allows_choice`](crate::SettingsScreen::allows_choice).
    pub fn lookup<V: Into<String>, L: Into<String>>(
        key: impl Into<String>,
        label: impl Into<String>,
        options: impl IntoIterator<Item = (V, L)>,
    ) -> Self {
        let options = options
            .into_iter()
            .take(MAX_LOOKUP_OPTIONS)
            .map(|(value, label)| (value.into(), label.into()))
            .collect();
        Self::new(key, label, FieldKind::Lookup(options), 255)
    }

    /// Any number of a tree of choices, as tick boxes, such as WordPress's Categories box.
    ///
    /// `choices` are `(value, label, depth)`: a choice stands under the last one before it that is
    /// one less deep, and `0` is the outermost. The field's value is the values that are ticked,
    /// separated by commas, so a value has no comma in it; an id has none.
    ///
    /// The admin accepts only these values, and hands each on once, in the order given here. A
    /// value the record holds that is none of them any more is kept while the form sends the field
    /// back unchanged, as a [`select`](Self::select)'s is.
    pub fn checklist<V: Into<String>, L: Into<String>>(
        key: impl Into<String>,
        label: impl Into<String>,
        choices: impl IntoIterator<Item = (V, L, usize)>,
    ) -> Self {
        let choices = choices
            .into_iter()
            .map(|(value, label, depth)| (value.into(), label.into(), depth))
            .collect();
        Self::new(key, label, FieldKind::Checklist(choices), 255)
    }

    /// Lets whoever may add records of the resource `to` add one from under this tree of tick boxes,
    /// as WordPress's "+ Add Category" does: a link opens a box for the name and a list of what the
    /// new one may be under, and the new choice stands in the tree, ticked. Nothing else on the form
    /// is sent, saved or changed.
    ///
    /// The choices of this field have to be records of `to`, each by its id. `name` is the key of the
    /// field of `to` that names a record, and `parent` the key of its field that says what a record
    /// is under, for a resource that has one; what that list offers is this field's own choices.
    ///
    /// The record is added where the resource's own form adds one: `POST {admin}/{to}`, behind the
    /// capability `to` asks for [`Action::Create`], with every check of its form and through its
    /// [`create`](Resource::create). Its other fields have the values its form starts with. The form
    /// says nothing of it to someone who may not add one, nor where `to` takes uploads or
    /// [asks for the password](Resource::confirms_password), and it runs no statement to know.
    ///
    /// It is for a [`checklist`](Self::checklist) and does nothing on another field.
    #[must_use]
    pub fn adds(mut self, to: impl Into<String>, name: impl Into<String>, parent: Option<&str>) -> Self {
        self.adds = Some(Adds {
            to: to.into(),
            name: name.into(),
            parent: parent.map(str::to_owned),
            levels: None,
            noun: String::new(),
        });
        self
    }

    /// How many levels deep the records that [`adds`](Self::adds) makes may stand, for a resource that
    /// refuses a deeper one: a choice at the last level isn't offered as a parent. Without `adds` it
    /// does nothing.
    #[must_use]
    pub fn levels(mut self, most: usize) -> Self {
        if let Some(adds) = &mut self.adds {
            adds.levels = Some(most);
        }
        self
    }

    /// Any number of names, such as WordPress's Tags box: each is typed, or chosen from the names
    /// the box suggests. The field's value is the names, separated by a comma and a space, so a
    /// name has no comma in it.
    ///
    /// `from` is the path inside the admin of a page that answers with the names to suggest: one
    /// of the package's own, added with [`Admin::routes`](crate::Admin::routes), which asks for
    /// itself who may be told them. It is asked while someone types, from the second character on,
    /// and reads what they typed with [`searched`] and this field's name. It is asked without a
    /// text for the names used most. The answer is JSON, a list of pairs of a name and how many
    /// records it is on: `[["rust", 12], ["wasm", 3]]`.
    ///
    /// The admin accepts up to `most` names of up to [`max`](Self::max) characters each, 200 unless
    /// set, each a line of plain text. A name the record holds already is not judged again, and a
    /// record that holds more than `most` may be saved with as many. Whether a name nobody used
    /// before may be is the resource's to decide.
    pub fn tags(key: impl Into<String>, label: impl Into<String>, from: impl Into<String>, most: usize) -> Self {
        let from = from.into().trim_matches('/').to_owned();
        Self::new(key, label, FieldKind::Tags(Names { from, most }), 200)
    }

    /// A tick box.
    pub fn checkbox(key: impl Into<String>, label: impl Into<String>) -> Self {
        Self::new(key, label, FieldKind::Checkbox, 1)
    }

    /// A date and a time of day. Its value is `2026-12-22T14:30`, or empty.
    pub fn date_time(key: impl Into<String>, label: impl Into<String>) -> Self {
        Self::new(key, label, FieldKind::DateTime, 16)
    }

    /// Says in which time zone the resource reads the date and the time that are typed here: the site's own
    /// ([`time_zone`](crate::time_zone)), unless the package has a reason for another.
    ///
    /// The page then goes by that zone too, wherever the person is who looks at it. The button of the "Publish" box says
    /// "Schedule" while the date in it lies ahead there, and "Draft saved at .." is the time there. Without this the button
    /// goes by the clock of the person's own computer.
    ///
    /// ```
    /// use otwdesign_admin::{Field, time_zone};
    ///
    /// // In `Resource::fields`:
    /// # fn fields() -> Field {
    /// Field::date_time("held_on", "Held on").in_zone(&time_zone())
    /// # }
    /// ```
    ///
    /// On the two days of a year when the clocks change, one time of day is skipped or comes twice. The page reads such a
    /// time as Laravel's `DateTime::to_zoned_datetime` does, and so should the resource: of a time that comes twice it is
    /// the first, and one that is skipped is read as if the clocks hadn't gone forward yet.
    ///
    /// It is for a [`date_time`](Self::date_time) and does nothing on another field, nor with a zone that has no name in
    /// the time zone database.
    #[must_use]
    pub fn in_zone(mut self, zone: &TimeZone) -> Self {
        if matches!(self.kind, FieldKind::DateTime) {
            self.zone = zone.iana_name().map(str::to_owned);
        }
        self
    }

    /// A whole number, such as how many may come: from 0 to 2,147,483,647, which is what an
    /// `integer` column holds on every database, unless [`between`](Self::between) says otherwise.
    ///
    /// Its value is the number in digits, in one spelling, or empty where the field was left empty:
    ///
    /// ```
    /// use otwdesign_admin::{Field, Values};
    ///
    /// // In `Resource::fields`:
    /// let field = Field::number("room", "How many may come").between(1, 500).required();
    ///
    /// // In `Resource::create`, where the admin has judged it:
    /// fn room(values: &Values) -> Option<i64> {
    ///     values["room"].parse().ok()
    /// }
    /// # assert_eq!(room(&Values::from([("room".to_owned(), "40".to_owned())])), Some(40));
    /// ```
    ///
    /// What is typed is digits, with a minus before them where the smallest is below 0. Spaces around
    /// them are dropped, and `007` is `7`. Anything else is refused beside the field and never
    /// guessed: `1,000` and `1.000` are a thousand to one person and one to another, and so are
    /// refused with `1.5`, `1e3` and `+5`. A number the record holds already is kept while the form
    /// sends it back unchanged, also where it is outside the range by now.
    pub fn number(key: impl Into<String>, label: impl Into<String>) -> Self {
        let kind = FieldKind::Number {
            smallest: 0,
            largest: i64::from(i32::MAX),
        };
        // More than any number has: what is longer is refused for its range, and not cut in the box.
        Self::new(key, label, kind, 255)
    }

    /// The smallest and the largest a [`number`](Self::number) may be, both of them included. The
    /// column it is stored in has to hold them: past 2,147,483,647 that is a `big_integer`.
    ///
    /// It does nothing on another field.
    #[must_use]
    pub fn between(mut self, smallest: i64, largest: i64) -> Self {
        if matches!(self.kind, FieldKind::Number { .. }) {
            self.kind = FieldKind::Number {
                smallest: smallest.min(largest),
                largest: smallest.max(largest),
            };
        }
        self
    }

    /// A colour, such as a theme's accent: a box in which it is typed, and beside it the browser's own picker.
    ///
    /// Its value is `#` and six digits from `0` to `9` and `a` to `f`, in small letters, or empty where the field was left
    /// empty. Nothing else is handed on, so what comes from the form can be put into a style as it is:
    ///
    /// ```
    /// use otwdesign_admin::{Field, Values};
    ///
    /// // In `Resource::fields`, or a `Group` of a settings screen:
    /// let field = Field::color("accent", "Accent color").required().initial("#2271b1");
    ///
    /// // On a page, from what was stored:
    /// fn style(values: &Values) -> String {
    ///     format!(":root {{ --accent: {}; }}", values["accent"])
    /// }
    /// # let stored = Values::from([("accent".to_owned(), "#2271b1".to_owned())]);
    /// # assert_eq!(style(&stored), ":root { --accent: #2271b1; }");
    /// ```
    ///
    /// `#1D4ED8` is handed on as `#1d4ed8`. A name such as `red`, the short `#fff`, a colour that lets through what is behind
    /// it and a call such as `rgb(0, 0, 0)` are refused beside the field. So is what the record holds already when it is no
    /// colour, as of a column that something else wrote: unlike a text, it isn't kept for being there.
    pub fn color(key: impl Into<String>, label: impl Into<String>) -> Self {
        // More than any has, as a number: what is longer is refused for what it is, and not cut in the box.
        Self::new(key, label, FieldKind::Color, 255)
    }

    /// Formatted text, stored as HTML that the admin has cleaned. Up to 16,000 characters of
    /// HTML unless [`max`](Self::max) says otherwise, as a [`textarea`](Self::textarea) takes
    /// and for the same reason: that many fit a MySQL `TEXT` column, which holds 65,535 bytes,
    /// whatever the characters.
    ///
    /// It matters more here than for plain text. A formatted text is safe to show only whole.
    /// MySQL and MariaDB, outside strict mode, cut a value that doesn't fit its column where
    /// other servers refuse it, and a formatted text cut inside one of its tags leaves that
    /// tag open on the page: someone's next text, printed after it, can finish the tag with a
    /// handler of their own, which is a script on the page. So raise the limit only for a
    /// column that holds it: see [`max`](Self::max). And because a column smaller than a
    /// `TEXT`, or a character set that can't hold a character, changes a text under any limit,
    /// a formatted text is kept only where it was read back as it was written.
    ///
    /// **A resource that stores this field's value calls [`stored_as_written`] after it has
    /// written, inside the transaction that wrote**, and answers yes in
    /// [`Resource::checks_what_it_stored`]. **A resource without the call takes no formatted
    /// text from anyone**: the field's text is refused for it, whoever sends it, on every
    /// database.
    pub fn rich_text(key: impl Into<String>, label: impl Into<String>) -> Self {
        Self::new(key, label, FieldKind::RichText, 16_000)
    }

    /// A file of the admin's library, by its record's id: a picture or any other file. Disabled,
    /// it is a preview and nothing else, as on the screen that edits the file's own record.
    ///
    /// Give it to someone the library is there for, which [`Library::of`](crate::Library::of)
    /// says. Before [`create`](Resource::create) and [`update`](Resource::update) the admin asks
    /// the library for the file behind the value, as this person: one that names no file is
    /// refused beside the field, and nothing is stored. A value sent back as
    /// [`find`](Resource::find) gave it is not asked about, so a record keeps a file that whoever
    /// saves it could not choose.
    ///
    /// On a [settings screen](crate::SettingsScreen::groups) and in a
    /// [box on another's form](crate::Extension::fields) the admin does all of that by itself: who has the
    /// field, and which file it shows.
    pub fn attachment(key: impl Into<String>, label: impl Into<String>) -> Self {
        Self::new(key, label, FieldKind::Attachment, MAX_ID)
    }

    /// Says which file an attachment field shows: the one its value names now, which
    /// [`Library::attachment`](crate::Library::attachment) answers.
    ///
    /// A value with no file to show is one whose file is gone. To someone who may choose from
    /// the library the field is then empty, and their save sends it empty.
    #[must_use]
    pub fn shows(mut self, file: Attachment) -> Self {
        self.attachment = Some(file);
        self
    }

    /// Has an attachment field take a picture and no other file. The library opens on its
    /// pictures alone, and any other file is refused when it is saved.
    #[must_use]
    pub const fn pictures(mut self) -> Self {
        self.pictures = true;
        self
    }

    /// Words an attachment field's own buttons, as WordPress's box for a featured image says
    /// "Set featured image" and "Remove featured image". `choose` is the button of an empty
    /// field, and in the library's dialog the button that takes the file chosen there; `replace`
    /// and `remove` stand under a file that is held. Without this they are "Select", "Replace"
    /// and "Remove". The dialog's heading is the field's label.
    ///
    /// ```
    /// use otwdesign_admin::Field;
    ///
    /// let cover = Field::attachment("cover", "Cover image")
    ///     .pictures()
    ///     .buttons("Set cover image", "Replace", "Remove cover image");
    /// ```
    ///
    /// It is for an [`attachment`](Self::attachment) and does nothing on another field.
    #[must_use]
    pub fn buttons(mut self, choose: impl Into<String>, replace: impl Into<String>, remove: impl Into<String>) -> Self {
        self.buttons = Some([choose.into(), replace.into(), remove.into()]);
        self
    }

    /// Requires the field to be filled in.
    #[must_use]
    pub const fn required(mut self) -> Self {
        self.required = true;
        self
    }

    /// Sets the longest value the admin accepts, in characters. For a box of [tags](Self::tags)
    /// that is each name's length, and for a [number](Self::number) the largest it may be, which
    /// [`between`](Self::between) sets together with the smallest. The last word counts: a `max`
    /// below the smallest takes the smallest down to it, and the field takes that one number.
    ///
    /// The column the value is stored in has to hold that many characters at four bytes each,
    /// which is what a character can take in UTF-8: a `TEXT` on MySQL and MariaDB holds 65,535
    /// bytes, so 16,000 characters; a `MEDIUMTEXT` sixteen million bytes. The admin doesn't
    /// know the column and can't look. For a [formatted text](Self::rich_text) a limit past
    /// what the column holds is not only a lost ending: on a server that cuts, it ends in
    /// someone's script on the page, which is why a formatted text is read back once it is
    /// written ([`stored_as_written`]) and the save undone where the row holds something else.
    /// In strict mode a text past its column is the server's error, and the person's save
    /// fails.
    ///
    /// A record may hold a longer text than this, from before the limit or from outside the
    /// admin. Sent back as it is, it is kept; changed, it may be as long as the stored one, in
    /// characters and in bytes, and no longer, so that it can be cut down a part at a time.
    #[must_use]
    pub const fn max(mut self, characters: usize) -> Self {
        if let FieldKind::Number { smallest, largest } = &mut self.kind {
            // `try_from` can't be called here: what a `i64` doesn't hold is as much as it holds.
            *largest = if characters > i64::MAX as usize {
                i64::MAX
            } else {
                characters as i64
            };
            // Else no number would be left that the field takes.
            if *smallest > *largest {
                *smallest = *largest;
            }
        } else {
            self.max = characters;
        }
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
    ///
    /// The form of a record where every field is so, and no package has a box, is there to be read: it has no button that
    /// saves.
    #[must_use]
    pub const fn disabled(mut self) -> Self {
        self.disabled = true;
        self
    }

    /// Shows the field only while `when` holds: the fields of the one service that was chosen, say.
    ///
    /// ```
    /// use otwdesign_admin::{Field, When};
    ///
    /// let fields = [
    ///     Field::select("by", "Sent by", [("van", "A van"), ("ship", "A ship")]).required(),
    ///     Field::text("plate", "Number plate").required().when(When::is("by", "van")),
    ///     Field::text("harbour", "Harbour").required().when(When::is("by", "ship")),
    /// ];
    /// ```
    ///
    /// The server decides, by the values that came: what is sent for a field that doesn't show is
    /// dropped and not judged, and the resource is handed nothing under its key, as for a
    /// [disabled](Self::disabled) one. So read such a key as one that may be missing, and leave
    /// what is stored for it as it is, or empty it, as the choice means it.
    ///
    /// A condition asks about a drop-down or a tick box that stands before the field. For a
    /// disabled one that is what the record holds. Used twice, both have to hold.
    #[must_use]
    pub fn when(mut self, when: When) -> Self {
        self.when = Some(match self.when.take() {
            Some(already) => already.and(when),
            None => when,
        });
        self
    }

    /// Sets the value the add screen starts with. A password field starts empty whatever is
    /// given here: a password's value is never sent to a browser, a suggested one included.
    #[must_use]
    pub fn initial(mut self, value: impl Into<String>) -> Self {
        if self.kind != FieldKind::Password {
            self.initial = value.into();
        }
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

    /// Says that this select is the status of what the screen saves. It stands in the first box at the side,
    /// and its values `draft`, `pending` and `published` are those of a draft, of something pending and of
    /// something published. The box then has WordPress's buttons in place of one: `Save Draft` (or `Save as
    /// Pending`) beside `Publish`, `Schedule` when a date in the same box lies ahead, `Submit
    /// for Review` for someone whose choices don't include the published value, and `Update`
    /// once the record is published, or `Schedule` and `Publish` where its date is moved ahead or into the past.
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
/// of them that is read. A disabled field is not read and has no key here: a resource writes
/// what it is handed and leaves the rest of its record as it is.
pub type Values = BTreeMap<String, String>;

/// What is wrong with the values that were sent, by field key, in words for the person filling
/// in the form. A problem with a field that isn't on this form is shown above it.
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

/// What the resource said of the save it is making, for the page that comes after it.
#[derive(Debug, Clone, Default)]
pub(crate) struct Words(Arc<Mutex<Option<String>>>);

impl Words {
    fn held(&self) -> MutexGuard<'_, Option<String>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What was said of the save `request` asked for, which is over. It is said once.
    pub(crate) fn of(request: &Request) -> Option<String> {
        request.extension::<Self>()?.held().take()
    }
}

/// Says what the page after this save says, in place of "Post updated." and "Post added.": for a resource that knows
/// more of what became of the record, such as that it is published now. The link to the record's page on the site stands
/// behind it as ever.
///
/// It is called in [`create`](Resource::create) and [`update`](Resource::update), which hold the record's row and so
/// know what it was before, whatever others saved meanwhile. The page says it once they have said yes: of a save that is
/// refused, or fails, it says nothing. What is to be said is found out where the row is held, and said when the change is
/// kept. One that is made again ([`tried_within`](crate::tried_within)) could find something else the second time:
///
/// ```ignore
/// let is_new = otwdesign_admin::tried_within(5, async |_| {
///     // .. the row is held, read and written ..
///     Ok(was != "published" && now == "published")
/// })
/// .await?
/// .known_to_be()?;
/// if is_new {
///     say_saved(request, "Post published.");
/// }
/// ```
///
/// Called twice in one request, the last words stand. With a request that saves nothing in the admin, such as one that a
/// command or a job makes for itself, it does nothing. Neither is an error, and it can't fail a save.
///
/// The words are plain text, one short sentence, in the page's own language.
pub fn say_saved(request: &Request, words: impl Into<String>) {
    if let Some(said) = request.extension::<Words>() {
        *said.held() = Some(words.into());
    }
}

/// The formatted texts of this save that were handed on as the record holds them, for someone
/// whose own HTML is filtered.
#[derive(Debug, Clone)]
pub(crate) struct KeptAsStored(pub(crate) Vec<String>);

/// Whether the formatted text `key` of this save was handed to the resource unfiltered, as the
/// record held it. It is, where someone who may not write any HTML sent it back exactly as it was.
///
/// Such a text is not judged again: someone else was trusted to write it, and a save of
/// something else on the form must not take its scripts out. So it rests on what the record held
/// when the request arrived. A resource that reads the record again inside its change, once it
/// holds its rows, compares the text with the row it holds there and refuses the change when
/// they differ: between the admin's look and the resource's lock someone may have cleaned the
/// record, and this save would put back what they took out.
///
/// ```ignore
/// // Inside the transaction, with the row held:
/// if kept_as_stored(request, "body") && held.body != values["body"] {
///     return Ok(Some(Err(Invalid::stale())));
/// }
/// ```
///
/// It is `false` for a text the filter wrote, for a text from someone who writes any HTML
/// ([`Access::writes_any_html`](crate::Access::writes_any_html), which such a resource asks again
/// too), for any other kind of field, and on an add.
#[must_use]
pub fn kept_as_stored(request: &Request, key: &str) -> bool {
    request
        .extension::<KeptAsStored>()
        .is_some_and(|kept| kept.0.iter().any(|kept| kept == key))
}

/// When this process last said each thing the log is told once a minute at most, in seconds.
/// Nothing is decided by it. What is said here is said of a screen the application registered or
/// of a column the program names, never of anything a request sent, so it holds as many entries
/// as the application has of the two.
static SAID: Mutex<BTreeMap<String, i64>> = Mutex::new(BTreeMap::new());

/// Whether `what` has not been said in the log for a minute; it is taken as said then.
fn is_due(what: String) -> bool {
    let now = laravel::now().timestamp().as_second();
    let mut said = SAID.lock().unwrap_or_else(PoisonError::into_inner);
    let due = said.get(&what).is_none_or(|last| now - last >= 60);
    if due {
        said.insert(what, now);
    }

    due
}

/// Says in the log, once a minute at most for each screen, that the screen `slug` was sent a
/// formatted text it could not take, and what its resource has to add.
pub(crate) fn say_unchecked(slug: &str) {
    if is_due(format!("the screen {slug}")) {
        tracing::error!(
            screen = slug,
            "A formatted text was not saved: this screen's resource doesn't check what its database stored. A \
             formatted text is safe to show only as it was written, and a database can store less of a text, or \
             other characters, than it was sent. Add two things to the resource: after a statement that writes a \
             formatted text, inside its transaction, `stored_as_written(tx, table, column, key, id, text)` for each \
             formatted text the statement names, ending the transaction with `Invalid::not_as_written(key, label)` \
             where the answer is no; and `fn checks_what_it_stored(&self) -> bool {{ true }}`. Until then every \
             formatted text is refused on this screen, whoever sends it."
        );
    }
}

/// Says in the log, once a minute at most for each column, that a row did not hold the text that
/// had just been written there. The person who wrote it is told on the form; the site's owner
/// learns it here. Nothing of the text or of the row is said.
fn say_not_as_written(table: &str, column: &str) {
    if is_due(format!("the column {table}.{column}")) {
        tracing::error!(
            table,
            column,
            "A text was not stored as it was written: read back, the row held something else than it was sent. The \
             column is too short for the text, or the column or the connection has a character set that can't hold \
             its characters. Saves like it are refused, whoever makes them, until that is changed."
        );
    }
}

/// Whether `name` is a plain name of a table or a column: ASCII letters, digits and `_`, not
/// starting with a digit, and no longer than every supported server takes.
fn plain_name(name: &str) -> bool {
    name.len() <= 63
        && name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

/// SHA-256 of `text`'s bytes, as sixty-four small hexadecimal digits: what the servers' own
/// functions answer.
pub(crate) fn checksum(text: &str) -> String {
    use std::fmt::Write;

    let digest = <sha2::Sha256 as sha2::Digest>::digest(text.as_bytes());
    let mut written = String::with_capacity(64);
    for byte in digest {
        // Writing into a `String` can't fail.
        let _ = write!(written, "{byte:02x}");
    }

    written
}

/// Whether the row `id` of `table` holds, in `column`, exactly the `text` that was just written
/// there: the database's own answer about this text, read back on the connection that wrote it.
///
/// **A resource that stores a formatted text calls this after each statement that writes one,
/// inside the transaction of that statement, for each formatted text the statement names. It
/// ends the transaction with an error when the answer is no, and answers yes in
/// [`Resource::checks_what_it_stored`]. A resource without the call takes no formatted text
/// from anyone: until it makes it, the admin refuses every formatted text for that resource,
/// whoever sends it, on every database.**
///
/// The look goes by the statement: what an update names is read back, and what it leaves out is
/// not. So an update leaves out a text the row holds already, as the row is **behind the lock**:
/// then a save that changes a title costs no look, and a text somebody else changed meanwhile is
/// written and read back like any other.
///
/// A formatted text is safe to show only as it was written: everything a browser makes of it is
/// a tag someone wrote and closed. A database can store something else than it was sent. MySQL
/// and MariaDB cut a text that doesn't fit its column or its character set outside strict mode,
/// and in strict mode too for a statement with `IGNORE`; a column in some character sets stores
/// another character in place of one it can't hold, and that character can be a `<`. A text
/// cut inside a tag leaves the tag open on the page, and whatever the page prints next is read
/// as part of it. That is so whoever saved the text: what an Editor saves is shown beside
/// everyone else's, and holds what others wrote. Nothing a server says about its settings
/// answers for one text, so the text itself is read back:
///
/// ```ignore
/// // In `create`:
/// db::transaction(async |tx| {
///     let id = /* ... write the row ... */;
///     if !stored_as_written(tx, "notes", "body", "id", id, &values["body"]).await? {
///         // An error ends the transaction, and with it the row that was written.
///         return Err(Invalid::not_as_written("body", "Body").into());
///     }
///     Ok(Ok(id.to_string()))
/// })
/// .await
///
/// // In `update`, inside its transaction:
/// let held = /* ... the row, held (`for update`) ... */;
/// let changed = values["body"] != held.body;
/// /* ... the update names `body` only when it has `changed` ... */
/// if changed && !stored_as_written(tx, "notes", "body", "id", id, &values["body"]).await? {
///     return Err(Invalid::not_as_written("body", "Body").into());
/// }
/// ```
///
/// An [`Invalid`] handed back as the error of [`Resource::create`] or [`Resource::update`] is
/// what the person is told, on the form, with nothing stored.
///
/// What is compared is a checksum, and the application compares it. The server is asked for the
/// SHA-256 of what the row holds, as UTF-8 (`sha2(convert(column using utf8mb4), 256)` on MySQL
/// and MariaDB, `encode(sha256(convert_to(column, 'UTF8')), 'hex')` on PostgreSQL): sixty-four
/// plain characters whatever the text, so nothing on the way back can change the answer, and
/// no comparison is left to a collation. One statement on MySQL, MariaDB and PostgreSQL, and none
/// for an empty text, of which there is nothing to cut or to change. None on SQLite, which has
/// one encoding and no length to a column: it stores the text it is handed in every way the
/// others don't (`tests/written.rs` runs each of them). Where the answer is no the log says so,
/// once a minute for each column.
///
/// What it does not see, and what a resource therefore does not do with a formatted text:
/// - **a copy a trigger makes.** The row is read, not what a trigger wrote elsewhere from it.
/// - **other rows of the same statement.** One call answers for one row.
/// - **a table that undoes nothing** (MyISAM, Aria without transactions). The answer is still
///   right, but ending the transaction leaves the row as it was written: the resource removes
///   it, or writes back what it held, before it ends the transaction.
/// - **a row written outside this transaction.** A resource that writes first and opens a
///   transaction afterwards to check is answered rightly and has nothing to undo: the row
///   stays as it was written. The write and this call are in one transaction.
/// - **a text that is written and not asked about.** The row's own text written again is read
///   again by the connection of the moment, which may not carry it: what the statement names is
///   read back, and what the row holds already is left out of the statement.
/// - **a key that names another row.** `key` is the column that is the row's own key, and `id`
///   the row that was written: the answer is no when no row or more than one has that key.
///
/// `table`, `column` and `key` are names written in the program, never text a request sent: a
/// name that is not plain letters, digits and `_` is an error. `id` is bound as the type the key
/// column has.
///
/// # Errors
///
/// Returns the database's error when the row can't be read, and an error for a name that is not
/// a plain one; the change is then not made.
pub async fn stored_as_written<'a>(
    tx: &mut Transaction<'_>,
    table: &'static str,
    column: &'static str,
    key: &'static str,
    id: impl Into<db::Value<'a>>,
    text: &str,
) -> laravel::Result<bool> {
    for name in [table, column, key] {
        if !plain_name(name) {
            return Err(laravel::Error::msg(format!(
                "stored_as_written takes plain names of a table and its columns, and was given {name:?}"
            )));
        }
    }
    if text.is_empty() {
        return Ok(true);
    }
    // Each name is plain, so there is nothing in one to write another way inside its quotes.
    let sql = match tx.driver() {
        // One encoding, no length to a column, and no mode in which a statement stores less than
        // it was handed: `tests/written.rs` (`sqlite_keeps_a_text_as_it_was_written`) hands it a
        // text longer than its column says, every kind of character, a trigger's copy into a
        // smaller column and an `insert or ignore`, and reads each back whole.
        Driver::Sqlite => return Ok(true),
        Driver::MySql | Driver::MariaDb => {
            format!("select sha2(convert(`{column}` using utf8mb4), 256) from `{table}` where `{key}` = ? limit 2")
        }
        Driver::Postgres => format!(
            "select encode(sha256(convert_to(\"{column}\", 'UTF8')), 'hex') from \"{table}\" where \"{key}\" = $1 limit 2"
        ),
    };
    let held: Vec<(Option<String>,)> = tx.query(AssertSqlSafe(sql)).bind(id).select_as().await?;

    let as_written = matches!(held.as_slice(), [(Some(held),)] if held.eq_ignore_ascii_case(&checksum(text)));
    if !as_written {
        say_not_as_written(table, column);
    }

    Ok(as_written)
}

/// The most choices a [lookup](Field::lookup) sends with a form.
pub const MAX_LOOKUP_OPTIONS: usize = 100;

/// The longest text a lookup's search box hands a resource, in characters.
const MAX_SEARCHED: usize = 100;

/// What the person typed into the search box of the [lookup](Field::lookup) field `key`, when
/// this request is that box asking the form for its choices again.
///
/// The box asks the form's own address, `{admin}/{resource}/new` or `…/{id}/edit`, with two
/// values in the query string: `lookup`, the field's key, and `s`, the text.
/// `/admin/pages/7/edit?lookup=parent&s=about` is a search for `about` in the field `parent`. On a
/// [settings screen](crate::SettingsScreen) it is the screen's address, and the answer is from its
/// [`groups`](crate::SettingsScreen::groups).
///
/// The text is handed on trimmed, and only when it is one to a hundred characters of a plain
/// line, by the rule a lookup's own value is held to. That refuses a control character (a line
/// feed and a tab among them), the line and paragraph separators (U+2028, U+2029), the
/// characters that embed, override or isolate a direction of reading (U+202A to U+202E, U+2066
/// to U+2069), and the replacement character (U+FFFD), which is also what bytes that are no
/// text are read as. Everything else is kept: the marks that set a text's direction (U+200E,
/// U+200F, U+061C), which are part of writing Hebrew and Arabic, and characters that show
/// nothing, such as a zero-width space. For a text that is refused, for another field's search,
/// and where `lookup` or `s` is given more than once, the answer is `None`, which is also what
/// an ordinary visit to the form gives: show the first page of choices.
///
/// It is still what someone typed. Match it as text (in a `LIKE`, escape `%`, `_` and the escape
/// character), and search only among what [`fields`](Resource::fields)' request may be shown.
#[must_use]
pub fn searched(request: &Request, key: &str) -> Option<String> {
    let (_, text) = looked_up(request).filter(|(field, _)| field == key)?;
    let text = text.trim();
    let typed = !text.is_empty() && text.chars().count() <= MAX_SEARCHED && crate::form::plain_line(text);

    typed.then(|| text.to_owned())
}

/// The key of the [lookup](Field::lookup) whose search box sent `request`, and what stands in the box. `None` for a request
/// that no search box sent, and where either is given twice: neither is the one that was meant.
pub(crate) fn looked_up(request: &Request) -> Option<(String, String)> {
    let query = request.uri().query()?;
    let (mut field, mut text) = (None, None);
    for (name, value) in form_urlencoded::parse(query.as_bytes()) {
        let said = match &*name {
            "lookup" => &mut field,
            "s" => &mut text,
            _ => continue,
        };
        if said.replace(value.into_owned()).is_some() {
            return None;
        }
    }

    Some((field?, text.unwrap_or_default()))
}

/// What a form's [`fingerprint`] is made of: a value for each of the `fields` this person was given, from what
/// [`find`](Resource::find) gave. It is what the page is sent, but for a password: the page gets nothing of
/// one, and what stands for it here is a mark of the one that is stored, so that of two people who set
/// one the second is told.
///
/// The fingerprint goes to the browser, where anyone who has it can try values against it. So it
/// is made of nothing else: of no field the resource kept from them, and of a password only by that mark, which
/// nobody makes without the application's key, and which is too short to say which password it was.
#[must_use]
pub fn shown(fields: &[Field], found: &Values) -> Values {
    fields
        .iter()
        .map(|field| {
            let value = match field.kind {
                FieldKind::Password => mark(found.get(&field.key).map(String::as_str).unwrap_or_default()),
                _ => found.get(&field.key).cloned().unwrap_or_default(),
            };
            (field.key.clone(), value)
        })
        .collect()
}

/// What stands for a stored password where a form's fingerprint is made: four digits that are the same for the same
/// one. Whoever may set passwords here could tell by a longer mark when they have set the one that was there before,
/// and find it by trying. By these they can't: many passwords have the same.
fn mark(password: &str) -> String {
    let mut mark = sealed(password);
    mark.truncate(4);

    mark
}

/// What stands for `text` where somebody may see that it changed and not what it is: the same for the same text, and nobody
/// makes it without the application's key. Empty for no text.
pub(crate) fn sealed(text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    // No page of the admin's is served without a key: the framework has none to seal the session's cookie with.
    let key = laravel::config().app.key.clone().unwrap_or_default();

    checksum(&(checksum(&key) + text))
}

/// `values` as the page is sent them: with nothing for a password.
pub(crate) fn for_the_page(fields: &[Field], mut values: Values) -> Values {
    for field in fields.iter().filter(|field| field.kind == FieldKind::Password) {
        if let Some(password) = values.get_mut(&field.key) {
            password.clear();
        }
    }

    values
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

/// The [`fingerprint`] of a form of `resource` that has `fields`, from what [`Resource::find`] gave.
pub(crate) fn seen_on_form(resource: &dyn AnyResource, fields: &[Field], found: &Values) -> String {
    let mut values = shown(fields, found);
    for field in fields {
        if let Some(other) = resource.shown_as(&field.key) {
            values.remove(&field.key);
            values.insert(other.to_owned(), found.get(other).cloned().unwrap_or_default());
        }
    }

    fingerprint(&values)
}

/// A refusal as an error: what ends a transaction that has already written, so that the database
/// undoes it. Handed back from [`Resource::create`] or [`Resource::update`], it is shown on the
/// form like any other refusal.
impl From<Invalid> for laravel::Error {
    fn from(invalid: Invalid) -> Self {
        let mut errors = InvalidInput::new();
        for (key, message) in &invalid.0 {
            errors.add(key, message);
        }

        errors.into()
    }
}

impl Invalid {
    /// A problem with the whole form, shown above it.
    pub fn form(message: impl Into<String>) -> Self {
        Self::field(FORM, message)
    }

    /// The record changed after the form was drawn ([`seen`]). Nothing is saved: a form saved as it was
    /// drawn would put back what someone else has since taken away. The person gets the form of the record
    /// as it is now, with what they typed still in it.
    #[must_use]
    pub fn stale() -> Self {
        Self::field(STALE, "")
    }

    pub(crate) fn is_stale(&self) -> bool {
        self.0.contains_key(STALE)
    }

    /// The formatted text `key`, shown as `label`, was not saved because the database did not
    /// hold it as it was written ([`stored_as_written`]). The words are the same wherever a save
    /// meets this, so the person and the site's owner can name it to each other.
    pub fn not_as_written(key: impl Into<String>, label: &str) -> Self {
        Self::default().and_not_as_written(key, label)
    }

    /// Adds another formatted text that was not saved for that reason.
    #[must_use]
    pub fn and_not_as_written(self, key: impl Into<String>, label: &str) -> Self {
        self.and(
            key,
            format!(
                "{label} was not saved: the database could not store this text as it was written. It is too long \
                 for where it is kept, or has a character that can't be kept there, and formatted text that is cut \
                 short or changed isn't safe to show."
            ),
        )
    }

    /// The formatted text `key`, shown as `label`, is not saved because the screen's resource
    /// doesn't check what its database stored ([`Resource::checks_what_it_stored`]).
    #[must_use]
    pub(crate) fn and_unchecked(self, key: impl Into<String>, label: &str) -> Self {
        self.and(
            key,
            format!(
                "{label} can't be saved as formatted text on this screen yet: nothing here checks that the \
                 database stored the text as it was written, and formatted text that is cut short or changed isn't \
                 safe to show. The site's developer has to add that check (`stored_as_written`, and the answer yes \
                 in `checks_what_it_stored`)."
            ),
        )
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

    /// What a resource says of a form that has `fields`, where the form can show it. A problem with a field that isn't on it is said
    /// above it: under that name no page shows it, and nobody would know why nothing was saved.
    pub(crate) fn on_a_form(self, fields: &[Field]) -> Self {
        let has_a_place = |key: &str| {
            [FORM, STALE, OWN_PASSWORD].contains(&key)
                || key.starts_with(BOX)
                || fields.iter().any(|field| field.key == key)
        };
        let (mut placed, others): (BTreeMap<_, _>, BTreeMap<_, _>) =
            self.0.into_iter().partition(|(key, _)| has_a_place(key));
        if others.is_empty() {
            return Self(placed);
        }
        let said: Vec<String> = placed.remove(FORM).into_iter().chain(others.into_values()).collect();

        Self(placed).and(FORM, said.join(" "))
    }

    /// The problems of both.
    pub(crate) fn with(mut self, Self(others): Self) -> Self {
        self.0.extend(others);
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

    /// The page that the bulk action `action` leads to, by its path below the admin, for one that has more to ask than a
    /// question: `move-notes`. The admin then doesn't ask anything itself and doesn't run the action, but opens that page,
    /// with the ids of the ticked records behind its address: `move-notes?ids=3,7`. Without one the action is
    /// [run](Self::bulk).
    ///
    /// The page is the resource's own, an [`AdminPage`](crate::AdminPage) or one of
    /// [`Admin::routes`](crate::Admin::routes), and asks for everything it needs again: anybody can type its address, with
    /// any ids. [`bulk`](Self::bulk) still gets the action from a list that was opened before the page was there.
    fn page_of(&self, action: &str) -> Option<&str> {
        let _ = action;

        None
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

    /// Whether the form that adds a record stands beside the list, as on WordPress's Categories
    /// and Tags screens, and not on a screen of its own: for a form of a few short fields, whose
    /// records are added one after another. The list is asked for first and the
    /// [`fields`](Self::fields) after it, in one request. Whoever adds a record stays on the list
    /// as they had it, and the form is empty for the next.
    ///
    /// Someone who may add and may not see the list gets a screen for the form as ever, and so
    /// does everyone where the resource [asks for the password](Self::confirms_password) or
    /// [takes uploads](Self::uploads). Formatted text, an attachment and a [`Field::lookup`] need
    /// that screen: a form that has one of them is an error here.
    fn adds_beside_list(&self) -> bool {
        false
    }

    /// Whether somebody who added a record goes on in its own form, as with a post in WordPress, and not back to the list,
    /// as with a user. It is for records that are written on: whoever saves a draft goes on with it.
    ///
    /// It takes a resource whose records [can be edited](Self::editable) by whoever adds them. Someone who may not edit any goes
    /// to the list as ever, and a form that stands [beside the list](Self::adds_beside_list) stays there.
    fn opens_added(&self) -> bool {
        false
    }

    /// Whether records can be edited: each row then links to its edit screen, which
    /// [`find`](Self::find) fills and [`update`](Self::update) saves.
    fn editable(&self) -> bool {
        false
    }

    /// Whether a record has a page that shows it and has no form: each row then links to it, and
    /// [`card`](Self::card) says what is on it. It is for records that are looked at and not
    /// changed, such as the lines of a log. It is for whoever may see the list; a resource that
    /// shows a record to fewer answers `None` for its card.
    ///
    /// Where the resource is [editable](Self::editable) too, a row leads whoever may edit it to its
    /// form, and everyone else to this page.
    fn viewable(&self) -> bool {
        false
    }

    /// Whether the list can be shown as a grid of tiles, as WordPress's media library is: each
    /// row is then a tile that shows the row's [`Attachment`]. The grid is what a plain visit
    /// shows, and the table is one click away.
    fn grid(&self) -> bool {
        false
    }

    /// The file the record `id` stands for, for the person this request is from: how the
    /// resource named with [`Admin::library`](crate::Admin::library) answers whoever keeps a
    /// record's id and has to show its file, or to know that it names one. A form asks through
    /// [`Library::attachment`](crate::Library::attachment), and the admin asks before it lets an
    /// [attachment field](Field::attachment)'s new value be stored.
    ///
    /// `None` says that there is no such file: there never was, or it was deleted. A form that
    /// holds the id then shows its field empty, and is saved without it. So a file that is there
    /// is answered to everyone who may see the library's list, whom the admin has asked for that
    /// right already. One whose address can't be made is answered with an empty address. What
    /// can't be read at all, such as a database, is an error and never `None`: the page or the
    /// save that asked then fails, and what is stored stays as it is.
    ///
    /// An id is never given to another file once its own is deleted, since other records may
    /// still hold it. It comes from a form or from another package's table, so nothing is known
    /// about it but its length.
    ///
    /// Only the library is asked, and one that leaves this out answers with an error that says
    /// so.
    fn attachment(
        &self,
        request: &Request,
        id: &str,
    ) -> impl Future<Output = laravel::Result<Option<Attachment>>> + Send {
        let _ = (request, id);
        let message = format!(
            "the admin resource `{}` is asked for the file behind an id and doesn't say which it is: implement \
             `Resource::attachment` for it",
            self.slug()
        );
        async move { Err(laravel::Error::msg(message)) }
    }

    /// The files behind the records `ids`, for the person `request` is from: what [`attachment`](Self::attachment) answers
    /// for each of them, each with the id that it was asked for by. A form that shows several files asks so
    /// ([`Library::attachments`](crate::Library::attachments)), up to 200 at once and each once.
    ///
    /// Left out, they are asked for one by one. A library whose files are in a table reads them in one statement here, and
    /// answers as it does for one: an id that names no file is left out, and a file that can't be reached at the moment is
    /// in the answer all the same, without an address.
    ///
    /// It isn't [`for_visitors`](Self::for_visitors), which is for pages that anybody may open and leaves out what isn't for
    /// everybody.
    fn attachments(
        &self,
        request: &Request,
        ids: &[String],
    ) -> impl Future<Output = laravel::Result<Vec<(String, Attachment)>>> + Send {
        async move {
            let mut files = Vec::new();
            for id in ids {
                if let Some(file) = self.attachment(request, id).await? {
                    files.push((id.clone(), file));
                }
            }

            Ok(files)
        }
    }

    /// The files behind the records `ids`, for a page of the site that anybody may open: how the resource named with
    /// [`Admin::library`](crate::Admin::library) says which of its files are for everybody. A page asks through
    /// [`Library::for_visitors`](crate::Library::for_visitors), and nobody's rights are asked: there may be nobody.
    ///
    /// Each file comes with the id that it was asked for by. Leave out an id that names no file, and **a file that isn't for
    /// everybody**. Read all of them in one statement: a page of the site waits for it. The ids are those of a package's own
    /// records, up to 200 of them and each once, and nothing is known about them but that they are whole numbers.
    ///
    /// Everything in an [`Attachment`] may be printed on the page. So its address is one that a visitor's browser can open,
    /// and its name, its title and its text tell nothing that isn't for them.
    ///
    /// Left out, no file is for everybody, and the log says so the first time that a page asks. A library may hold what only
    /// some people are to see, so it has to say yes itself.
    fn for_visitors(&self, ids: &[String]) -> impl Future<Output = laravel::Result<Vec<(String, Attachment)>>> + Send {
        static SAID: Once = Once::new();
        let _ = ids;
        SAID.call_once(|| {
            tracing::warn!(
                resource = self.slug(),
                "A page of the site asked for files of the admin's library, and the library doesn't say which of them \
                 visitors may see. So they get none. Its resource says it in `Resource::for_visitors`."
            );
        });
        async { Ok(Vec::new()) }
    }

    /// Which of this library's own [filters](Self::filters) lists its pictures alone, by its key
    /// and that choice's value: `Some(("kind", "image"))`. The library that opens for a field of
    /// [pictures](Field::pictures) is then asked for its [`list`](Self::list) with that filter
    /// chosen, also while it holds no picture and doesn't offer the choice. A library that leaves
    /// this out is asked for every file, and the chooser shows the pictures among them.
    fn pictures(&self) -> Option<(&str, &str)> {
        None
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
    ///
    /// It is the short way to say [`Asks::Lately`] in [`asks`](Self::asks), which is what counts.
    fn confirms_password(&self) -> bool {
        false
    }

    /// When the resource's forms and changes take the person's own password: adding a record,
    /// saving one, and every bulk action, on one row or on many.
    ///
    /// - [`Asks::Never`], unless the resource says otherwise.
    /// - [`Asks::Lately`]: whoever hasn't typed it in the last fifteen minutes is sent to type it
    ///   first, and then back. It is what [`confirms_password`](Self::confirms_password) says.
    /// - [`Asks::EachTime`]: the form has a box for it, a bulk action asks for it, and no change is
    ///   made without it, however lately it was typed and whatever the application switched off.
    ///   Opening a form asks as `Lately` does, for what stands on it. It is for what a stolen session must never change, not
    ///   even in the minutes after its owner typed their password: where the site's mail goes, say.
    ///   A resource that takes [uploads](Self::uploads) can't say it, and the application doesn't
    ///   start.
    ///
    /// The buttons of a [`card`](Self::card) are asked about by themselves, in
    /// [`press_asks`](Self::press_asks).
    fn asks(&self) -> Asks {
        if self.confirms_password() {
            Asks::Lately
        } else {
            Asks::Never
        }
    }

    /// Whether this resource checks that its database holds each formatted text as it was written.
    /// It does so after each statement that writes one and inside its transaction
    /// ([`stored_as_written`], for each formatted text the statement names), and undoes the save
    /// where the text isn't there as it was.
    ///
    /// **The answer is no until the resource says otherwise, and then every formatted text is
    /// refused for this resource, whoever sends it**, on every database, before
    /// [`create`](Self::create) or [`update`](Self::update) is called: the text goes back to the
    /// form with nothing stored, and a line in the log says what the resource has to add. One
    /// rule, whatever the server and whoever saves: a formatted text is read back where it is
    /// written, or it is not saved. The admin looks at no connection for it and runs no
    /// statement: only the resource knows where it writes.
    ///
    /// A text sent back as the record holds it is not held to it (nothing is written), nor is
    /// an empty one. A resource that keeps its records somewhere that is no database answers
    /// yes once it has made sure, in its own way, that what it keeps is what it was handed.
    fn checks_what_it_stored(&self) -> bool {
        false
    }

    /// Whether other packages may have a box on this resource's form: see [`Extension`](crate::Extension). (Columns on
    /// its list need no word of it.)
    ///
    /// Yes is a promise, and takes a line in each change the resource makes:
    ///
    /// - at the end of [`create`](Self::create) and [`update`](Self::update), inside the transaction,
    ///   [`Boxes::of(request)`](crate::Boxes::of)`.save(id).await?`, so that what was typed into the boxes is kept with the
    ///   record or neither is;
    /// - wherever records are deleted for good, inside that transaction,
    ///   [`Boxes::gone`](crate::Boxes::gone)`("printers", &ids).await?`, in a command or a job as well.
    ///
    /// ```ignore
    /// async fn update(&self, request: &Request, id: &str, values: &Values) -> laravel::Result<Option<Result<(),
    /// Invalid>>> {
    ///     let Some(access) = Access::of(request) else { laravel::abort!(403) };
    ///     let boxes = Boxes::of(request);
    ///     let saved = access.made_within(5, async |_| {
    ///         // 1. The record's row is held, before anything else is read.
    ///         let Some(printer) = Printer::query().filter(Printer::id.eq(id)).lock_for_update().first().await? else {
    ///             return Ok(None);
    ///         };
    ///         // 2. The resource asks for the person's rights again, and writes what is its own.
    ///         write(&access.now::<User>().await?, printer, values).await?;
    ///         // 3. The boxes, last.
    ///         boxes.save(id).await?;
    ///
    ///         Ok(Some(()))
    ///     });
    ///
    ///     Ok(saved.await?.said(|_, _| ())?.map(Ok))
    /// }
    /// ```
    ///
    /// **The row is held first**, also where nothing of the record itself is changed: that is what puts two saves of
    /// one record in a row. The second one then finds what the first one stored in the box, and whoever sent it is
    /// told that it was changed. Without the hold both find the box as it was, and the later one overwrites what the
    /// other stored, with nobody told. And before anything else is read, since MySQL and MariaDB answer every plain
    /// read of a transaction as of its first.
    ///
    /// Whether the line is there is seen when it matters: a record that was saved without its boxes says so to whoever
    /// saved it, and the log names the resource. A box for a resource that doesn't promise keeps the application from
    /// starting.
    fn extendable(&self) -> bool {
        false
    }

    /// Whether the resource's forms and changes are for someone who manages users and roles and
    /// for nobody else, whatever capabilities a person holds: for what decides who gets into the
    /// site, or could be turned into it. The admin's own Users and Roles screens say yes.
    ///
    /// Everyone else gets a `403` for every form, every change, every bulk action and every button
    /// of a card, before they are asked for a password. The list, and the page of a
    /// [viewable](Self::viewable) record, stay with their own capabilities.
    ///
    /// It was true when the request arrived. A change that must not be made by somebody who stopped
    /// being a manager a moment ago is made inside [`Access::manage`](crate::Access::manage), which
    /// asks again behind the lock on every change to users and roles.
    fn managers_only(&self) -> bool {
        false
    }

    /// What stands under the record `id`'s form, or on the page of a [viewable](Self::viewable)
    /// one; with no id, what stands under the list. It is a [`Card`], as a [`Section`](crate::Section)
    /// has one: text, lines of a table, a few fields and buttons, for what is no part of the
    /// record's own form, such as "Send a test" under the settings of what sends.
    ///
    /// `None` leaves it out, and is "not found" for the page of a viewable record: answer so for a
    /// record that isn't there, or isn't this person's to see. The id comes from the address, so
    /// nothing is known about it but its length.
    ///
    /// It has five seconds. When it fails or takes longer, a line on the page says so and the rest
    /// of the page stands.
    fn card(&self, request: &Request, id: Option<&str>) -> impl Future<Output = laravel::Result<Option<Card>>> + Send {
        let _ = (request, id);
        async { Ok(None) }
    }

    /// Whether the button `action` of a [`card`](Self::card) takes the person's password. Unless the
    /// resource says otherwise it is asked for when it wasn't typed in the last fifteen minutes.
    fn press_asks(&self, action: &str) -> Asks {
        let _ = action;

        Asks::Lately
    }

    /// Does what a button of a [`card`](Self::card) says. It has twenty seconds.
    ///
    /// By now the admin has seen that the person may open the page the card is on, that they hold
    /// the capability for [`Action::Bulk`] with the button's name, that they manage users where the resource is
    /// [for managers only](Self::managers_only), and that they typed their password where it is
    /// asked for. What is sent is the resource's to judge: the action may be one no card had, and
    /// the record may be gone or not this person's.
    ///
    /// It was true of the person when the request came, and a request can be long on its way. So
    /// right before something is changed or leaves the site, ask again: make the change inside
    /// [`Access::manage`](crate::Access::manage), or look with [`Access::now`](crate::Access::now)
    /// and ask that one for the capability.
    fn press(&self, request: &Request, press: &Press) -> impl Future<Output = laravel::Result<Answer>> + Send {
        let _ = (request, press);
        async { Ok(Answer::refused(Invalid::form("There is nothing to do here."))) }
    }

    /// Fetches the page `query` asks for. `request` is the visit, for a list that depends on
    /// who is looking.
    ///
    /// A list whose searches are dear lets a few of them run at once and answers `abort!(429)` to
    /// one more: the person reads that too much was asked at once.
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

    /// The keys of the actions that the record `id`'s edit screen doesn't offer, of those marked
    /// [`on_row`](BulkAction::on_row): for a record an action is never run on, such as "Delete" for
    /// WordPress's default category. The list leaves the same action off the record's row with
    /// [`Row::without`]. It is asked after [`find`](Self::find), of a record that is there, and it is
    /// what the screen shows and nothing more: [`bulk`](Self::bulk) is what refuses.
    fn withholds(&self, request: &Request, id: &str) -> impl Future<Output = laravel::Result<Vec<String>>> + Send {
        let _ = (request, id);
        async { Ok(Vec::new()) }
    }

    /// Whether `value` is a choice this person may make in the [lookup](Field::lookup) field
    /// `key`: of the record `id` on an edit form, of a new record otherwise.
    ///
    /// A lookup's form is sent one page of choices, so the admin can't hold the value that
    /// comes back to them as it holds a select's. It asks here instead, before
    /// [`create`](Self::create) and before [`update`](Self::update), for every lookup that is
    /// not disabled and holds a value, and a no goes back to the form as that field's error
    /// with nothing stored. **The answer is no until the resource says otherwise**: a resource
    /// that gives a lookup and leaves this out can store no choice at all, which shows the
    /// first time its form is saved.
    ///
    /// Answer from what [`fields`](Self::fields) would offer this person: look the value up
    /// with the same condition, as this request, by its exact value. `value` is a line of plain
    /// text within the field's length and nothing more is known about it.
    ///
    /// It is not asked for a value an edit form sends back exactly as [`find`](Self::find)
    /// gave it: nothing would change, and a record may hold a choice its editor wouldn't be
    /// offered today.
    ///
    /// The answer is for the moment the admin asks: before the resource's change, and outside
    /// any transaction of the resource's, whose rows the admin doesn't hold. A choice can stop
    /// being one before the change is written. A resource whose choices can be taken away looks
    /// again inside its change, behind the rows it holds, and answers [`Invalid::field`] for the
    /// same field when the choice is gone.
    fn allows_choice(
        &self,
        request: &Request,
        id: Option<&str>,
        key: &str,
        value: &str,
    ) -> impl Future<Output = laravel::Result<bool>> + Send {
        let _ = (request, id, key, value);
        async { Ok(false) }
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

    /// The key under which [`find`](Self::find) gives what stands for the field `key` where a save looks whether the record is
    /// still what its form showed: `Some("author")` for a lookup `author_id`, where `find` gives the author's name too. `None`,
    /// unless the resource says otherwise, for the field's own value.
    ///
    /// It is for a field that takes the place of another one. A form that was opened before the application was updated showed
    /// the other, and by this it can still be saved. The resource's own [`fingerprint`] of such a form has that key and value too.
    fn shown_as(&self, key: &str) -> Option<&str> {
        let _ = key;

        None
    }

    /// The earlier versions of the resource's records and what is kept of their forms while somebody
    /// types, for a resource that keeps either: `Some(self)`, with a [`History`](crate::History) written
    /// beside this. The edit screen then says how many versions there are and leads to the screen that
    /// compares two and restores one, and a form that has unsaved changes is kept once a minute.
    ///
    /// Only a resource that can be [edited](Self::editable) has one, and none that takes the password
    /// with each change ([`Asks::EachTime`]): the application doesn't start otherwise.
    fn history(&self) -> Option<&dyn AnyHistory> {
        None
    }

    /// Where the site shows the resource's records, for a resource whose records have a page there:
    /// `Some(self)`, with an [`OnSite`](crate::OnSite) written beside this. The edit screen and the
    /// message after a save then link to that page, and a resource that hands the page over has a
    /// Preview button.
    ///
    /// `None` while the site hasn't said where: then there is no link and no word of one.
    fn on_site(&self) -> Option<&dyn AnyOnSite> {
        None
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
    fn page_of(&self, action: &str) -> Option<&str>;
    fn shown_as(&self, key: &str) -> Option<&str>;
    fn capability(&self, action: Action<'_>) -> &str;
    fn views<'a>(&'a self, request: &'a Request) -> Pending<'a, Vec<View>>;
    fn filters<'a>(&'a self, request: &'a Request) -> Pending<'a, Vec<Filter>>;
    fn fields<'a>(&'a self, request: &'a Request, id: Option<&'a str>) -> Pending<'a, Vec<Field>>;
    fn creatable(&self) -> bool;
    fn adds_beside_list(&self) -> bool;
    fn opens_added(&self) -> bool;
    fn editable(&self) -> bool;
    fn viewable(&self) -> bool;
    fn asks(&self) -> Asks;
    fn picture_sources<'a>(&'a self, request: &'a Request) -> Pending<'a, Vec<String>>;
    fn grid(&self) -> bool;
    fn attachment<'a>(&'a self, request: &'a Request, id: &'a str) -> Pending<'a, Option<Attachment>>;
    fn attachments<'a>(&'a self, request: &'a Request, ids: &'a [String]) -> Pending<'a, Vec<(String, Attachment)>>;
    fn for_visitors<'a>(&'a self, ids: &'a [String]) -> Pending<'a, Vec<(String, Attachment)>>;
    fn pictures(&self) -> Option<(&str, &str)>;
    fn uploads(&self) -> Option<Uploads>;
    fn upload<'a>(&'a self, request: &'a Request, file: &'a UploadedFile) -> Pending<'a, Result<Row, Invalid>>;
    fn checks_what_it_stored(&self) -> bool;
    fn extendable(&self) -> bool;
    fn managers_only(&self) -> bool;
    fn card<'a>(&'a self, request: &'a Request, id: Option<&'a str>) -> Pending<'a, Option<Card>>;
    fn press_asks(&self, action: &str) -> Asks;
    fn press<'a>(&'a self, request: &'a Request, press: &'a Press) -> Pending<'a, Answer>;
    fn list<'a>(&'a self, request: &'a Request, query: &'a ListQuery) -> Pending<'a, Listing>;
    fn bulk<'a>(&'a self, request: &'a Request, action: &'a str, ids: &'a [String]) -> Pending<'a, Notice>;
    fn find<'a>(&'a self, request: &'a Request, id: &'a str) -> Pending<'a, Option<Values>>;
    fn withholds<'a>(&'a self, request: &'a Request, id: &'a str) -> Pending<'a, Vec<String>>;
    fn allows_choice<'a>(
        &'a self,
        request: &'a Request,
        id: Option<&'a str>,
        key: &'a str,
        value: &'a str,
    ) -> Pending<'a, bool>;
    fn create<'a>(&'a self, request: &'a Request, values: &'a Values) -> Pending<'a, Result<String, Invalid>>;
    fn update<'a>(
        &'a self,
        request: &'a Request,
        id: &'a str,
        values: &'a Values,
    ) -> Pending<'a, Option<Result<(), Invalid>>>;
    fn history(&self) -> Option<&dyn AnyHistory>;
    fn on_site(&self) -> Option<&dyn AnyOnSite>;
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

    fn page_of(&self, action: &str) -> Option<&str> {
        Resource::page_of(self, action)
    }

    fn shown_as(&self, key: &str) -> Option<&str> {
        Resource::shown_as(self, key)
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

    fn adds_beside_list(&self) -> bool {
        Resource::adds_beside_list(self)
    }

    fn opens_added(&self) -> bool {
        Resource::opens_added(self)
    }

    fn editable(&self) -> bool {
        Resource::editable(self)
    }

    fn viewable(&self) -> bool {
        Resource::viewable(self)
    }

    fn asks(&self) -> Asks {
        Resource::asks(self)
    }

    fn picture_sources<'a>(&'a self, request: &'a Request) -> Pending<'a, Vec<String>> {
        Box::pin(Resource::picture_sources(self, request))
    }

    fn grid(&self) -> bool {
        Resource::grid(self)
    }

    fn attachment<'a>(&'a self, request: &'a Request, id: &'a str) -> Pending<'a, Option<Attachment>> {
        Box::pin(Resource::attachment(self, request, id))
    }

    fn attachments<'a>(&'a self, request: &'a Request, ids: &'a [String]) -> Pending<'a, Vec<(String, Attachment)>> {
        Box::pin(Resource::attachments(self, request, ids))
    }

    fn for_visitors<'a>(&'a self, ids: &'a [String]) -> Pending<'a, Vec<(String, Attachment)>> {
        Box::pin(Resource::for_visitors(self, ids))
    }

    fn pictures(&self) -> Option<(&str, &str)> {
        Resource::pictures(self)
    }

    fn uploads(&self) -> Option<Uploads> {
        Resource::uploads(self)
    }

    fn upload<'a>(&'a self, request: &'a Request, file: &'a UploadedFile) -> Pending<'a, Result<Row, Invalid>> {
        Box::pin(Resource::upload(self, request, file))
    }

    fn checks_what_it_stored(&self) -> bool {
        Resource::checks_what_it_stored(self)
    }

    fn extendable(&self) -> bool {
        Resource::extendable(self)
    }

    fn managers_only(&self) -> bool {
        Resource::managers_only(self)
    }

    fn card<'a>(&'a self, request: &'a Request, id: Option<&'a str>) -> Pending<'a, Option<Card>> {
        Box::pin(Resource::card(self, request, id))
    }

    fn press_asks(&self, action: &str) -> Asks {
        Resource::press_asks(self, action)
    }

    fn press<'a>(&'a self, request: &'a Request, press: &'a Press) -> Pending<'a, Answer> {
        Box::pin(Resource::press(self, request, press))
    }

    fn list<'a>(&'a self, request: &'a Request, query: &'a ListQuery) -> Pending<'a, Listing> {
        Box::pin(Resource::list(self, request, query))
    }

    fn find<'a>(&'a self, request: &'a Request, id: &'a str) -> Pending<'a, Option<Values>> {
        Box::pin(Resource::find(self, request, id))
    }

    fn withholds<'a>(&'a self, request: &'a Request, id: &'a str) -> Pending<'a, Vec<String>> {
        Box::pin(Resource::withholds(self, request, id))
    }

    fn allows_choice<'a>(
        &'a self,
        request: &'a Request,
        id: Option<&'a str>,
        key: &'a str,
        value: &'a str,
    ) -> Pending<'a, bool> {
        Box::pin(Resource::allows_choice(self, request, id, key, value))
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

    fn history(&self) -> Option<&dyn AnyHistory> {
        Resource::history(self)
    }

    fn on_site(&self) -> Option<&dyn AnyOnSite> {
        Resource::on_site(self)
    }
}

impl fmt::Debug for dyn AnyResource {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Resource").field("slug", &self.slug()).finish()
    }
}

#[cfg(test)]
mod tests {
    use laravel::prelude::Request;

    use super::{
        Column, Field, MAX_PER_PAGE, MOST_ABOVE, Row, Words, at_most_a_page, checksum, is_key, plain_name, say_saved,
    };

    /// A column that says nothing of its first click weighs nothing more, and each word is its own.
    #[test]
    fn a_column_says_only_what_differs_of_its_first_click() {
        let told = |column: Column| serde_json::to_value(column).unwrap();
        let date = || Column::new("date", "Date").sortable();
        let plain = serde_json::json!({ "key": "date", "label": "Date", "sortable": true, "numeric": false });
        assert_eq!(told(date()), plain);
        for (column, key) in [
            (date().highest_first(), "highest_first"),
            (date().opens_sorted(), "opens_sorted"),
        ] {
            let mut expected = plain.clone();
            expected[key] = true.into();
            assert_eq!(told(column), expected);
        }
    }

    /// What the list reads of a row: one that says nothing weighs nothing more, and each word is its own.
    #[test]
    fn a_row_says_only_what_keeps_it_from_being_opened_or_acted_on() {
        let told = |row: Row| serde_json::to_value(row).unwrap();
        let plain = serde_json::json!({ "id": "7", "cells": {} });
        assert_eq!(told(Row::new(7)), plain);
        for (row, key, value) in [
            (Row::new(7).locked(), "locked", serde_json::json!(true)),
            (Row::new(7).without_edit(), "closed", serde_json::json!(true)),
            (Row::new(7).without("delete"), "without", serde_json::json!(["delete"])),
            (Row::new(7).level(2), "level", serde_json::json!(2)),
            (Row::new(7).shown_again(), "again", serde_json::json!(true)),
        ] {
            let mut expected = plain.clone();
            expected[key] = value;
            assert_eq!(told(row), expected);
        }
        // Nobody previews what they can't open.
        for row in [Row::new(7).locked(), Row::new(7).without_edit()] {
            assert_eq!(told(row.previews().seen_at(None, true)).get("preview"), None);
        }
        assert_eq!(told(Row::new(7).previews().seen_at(None, true))["preview"], true);
    }

    #[test]
    fn a_full_page_keeps_its_last_rows_beside_those_shown_again() {
        let own = (0..MAX_PER_PAGE + 5).map(Row::new);
        let again = |count: usize| (0..count).map(|id| Row::new(format!("above-{id}")).shown_again());
        let kept: Vec<Row> = at_most_a_page(again(3).chain(own.clone()).collect()).collect();
        assert_eq!(kept.len() as u64, 3 + MAX_PER_PAGE);
        assert_eq!(kept.last().unwrap().id, (MAX_PER_PAGE - 1).to_string());
        // However many a resource says are only shown again.
        let kept = at_most_a_page(again(5_000).chain(own).collect()).count();
        assert_eq!(kept, MOST_ABOVE + MAX_PER_PAGE as usize);
    }

    /// As with one that a command or a job makes for itself.
    #[test]
    fn words_that_are_said_where_nothing_is_saved_are_no_error() {
        let request = Request::from_http(laravel_http::axum::http::Request::new(
            laravel_http::axum::body::Body::empty(),
        ));
        say_saved(&request, "Post published.");
        assert_eq!(Words::of(&request), None);
    }

    #[test]
    fn only_a_plain_name_goes_into_the_statement_that_reads_a_text_back() {
        for plain in ["clips", "content_entries", "_x", "Body2", &"a".repeat(63)] {
            assert!(plain_name(plain), "{plain}");
        }
        for other in [
            "",
            "2clips",
            "clips ",
            "public.clips",
            "clips`",
            "cl\"ips",
            "clips;",
            "clips--",
            "clïps",
            "a b",
            &"a".repeat(64),
        ] {
            assert!(!plain_name(other), "{other}");
        }
    }

    /// The checksum is spelled as the servers spell theirs: SHA-256, in small hexadecimal digits.
    #[test]
    fn a_text_s_checksum_is_the_one_a_server_makes() {
        assert_eq!(
            checksum("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            checksum(""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_ne!(checksum("<p>é</p>"), checksum("<p>e</p>"));
    }

    #[test]
    fn a_password_field_starts_empty_whatever_it_is_given_to_start_with() {
        assert_eq!(Field::password("pin", "PIN").initial("1234").initial, "");
        assert_eq!(Field::password("pin", "PIN").optional().initial("1234").initial, "");
        assert_eq!(Field::text("name", "Name").initial("Untitled").initial, "Untitled");
        // And what any field starts with is no part of what a page is sent of the field.
        let sent = serde_json::to_value(Field::text("name", "Name").initial("Untitled")).expect("a field");
        assert!(sent.get("initial").is_none(), "{sent}");
    }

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
