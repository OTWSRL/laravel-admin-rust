//! The list page of a resource, and its bulk actions.
//!
//! The address uses WordPress's names: `s` for the search, `orderby` and `order` for the sort,
//! `paged` for the page.

use std::collections::BTreeMap;
use std::sync::Arc;

use laravel::auth::Auth;
use laravel::inertia::{self, props};
use laravel::prelude::*;
use serde::Serialize;

use crate::access::{Access, authorize};
use crate::capability::LIST_PACKAGES;
use crate::card;
use crate::extension::{self, Unkept};
use crate::form::{beside_list, edit_address, refuse, stands_beside, unproved};
use crate::http::{NOTICE, PAGE_TIME, leave, plain_path, settings};
use crate::library::Library;
use crate::on_site::{self, SiteAddress};
use crate::registry::Admin;
use crate::resource::{
    Action, AnyResource, Attachment, Column, Filter, ListQuery, MAX_PER_PAGE, Notice, Offered, Row, Sort, View, is_key,
};
use crate::section::Asks;
use crate::stays::Became;
use crate::user::AdminUser;

/// The longest search the admin passes on, in characters.
const MAX_SEARCH: usize = 200;

/// The most rows a list is paged through. Past it, an offset no longer fits what databases and
/// their drivers count rows with.
const MAX_ROWS: u64 = i32::MAX as u64;

/// What the address asks of a list. Anything that doesn't parse falls back to its default, so a
/// stale bookmark still opens the list.
#[laravel::query]
pub struct ListParams {
    #[default]
    s: String,
    #[default]
    orderby: String,
    #[default]
    order: String,
    #[default]
    view: String,
    /// What was chosen in the drop-downs above the list: `filter[author]=3`.
    #[default]
    filter: BTreeMap<String, String>,
    /// `list` shows a resource that has a grid as a table: WordPress's own name for the choice.
    #[default]
    mode: String,
    /// `1` has the chooser list pictures alone, for a field that takes no other file.
    #[default]
    pictures: String,
    /// The one record whose file the chooser asks for again.
    #[default]
    id: String,
    #[default = 1]
    #[validate(min_value(1))]
    paged: u64,
}

/// Whether the rows are asked for as a grid of tiles: the resource has one, and the address
/// doesn't ask for the table.
fn as_grid(resource: &dyn AnyResource, params: &ListParams) -> bool {
    resource.grid() && params.mode != "list"
}

/// The page of `resource` that `params` asks for, keeping only what the resource offers.
fn list_query(resource: &dyn AnyResource, views: &[View], filters: &[Filter], params: &ListParams) -> ListQuery {
    // Control characters never belong in a search, and a NUL can't be sent to every database.
    // The text is cut to its length first and trimmed after, so it never ends in a space.
    let search: String = params.s.chars().filter(|c| !c.is_control()).take(MAX_SEARCH).collect();
    let search = search.trim();
    let search = (resource.searchable() && !search.is_empty()).then(|| search.to_owned());
    let sort = resource
        .columns()
        .into_iter()
        .find(|column| column.sortable && column.key == params.orderby)
        .map(|column| Sort {
            column: column.key,
            descending: params.order == "desc",
        });

    let view = views
        .iter()
        .find(|view| view.key == params.view)
        .map(|view| view.key.clone());

    // A filter the resource gave, with one of its own values. Anything else that was sent is
    // dropped, so a resource never reads a value it didn't offer.
    let chosen = filters
        .iter()
        .filter_map(|filter| {
            let value = params.filter.get(&filter.key)?;
            let offered = filter.options.iter().any(|(option, _)| option == value);

            (offered && !value.is_empty()).then(|| (filter.key.clone(), value.clone()))
        })
        .collect();

    let per_page = resource.per_page();

    ListQuery {
        search,
        sort,
        view,
        filters: chosen,
        // No page whose first row a database couldn't count to.
        page: params.paged.clamp(1, MAX_ROWS / per_page),
        per_page,
        grid: as_grid(resource, params),
    }
}

/// The address of a list page, with only the values that differ from a plain visit.
fn address(slug: &str, query: &ListQuery, table: bool) -> String {
    let mut pairs = form_urlencoded::Serializer::new(String::new());
    if let Some(view) = &query.view {
        pairs.append_pair("view", view);
    }
    for (key, value) in &query.filters {
        pairs.append_pair(&format!("filter[{key}]"), value);
    }
    if let Some(search) = &query.search {
        pairs.append_pair("s", search);
    }
    if let Some(sort) = &query.sort {
        pairs.append_pair("orderby", &sort.column);
        pairs.append_pair("order", if sort.descending { "desc" } else { "asc" });
    }
    if query.page > 1 {
        pairs.append_pair("paged", &query.page.to_string());
    }
    let pairs = pairs.finish();
    let path = settings().url(slug);
    // A resource with a grid shows it unless the table is asked for, so the table is what
    // an address has to say.
    let pairs = match (table, pairs.is_empty()) {
        (false, _) => pairs,
        (true, true) => "mode=list".to_owned(),
        (true, false) => format!("mode=list&{pairs}"),
    };

    if pairs.is_empty() {
        path
    } else {
        format!("{path}?{pairs}")
    }
}

/// The screen `slug` names. Which screens there are says which packages are installed, so only
/// someone who may see the list of packages is told that a screen doesn't exist. Anyone else
/// gets the answer they get for a screen they may not use.
pub(crate) async fn resource(request: &Request, slug: &str) -> laravel::Result<Arc<dyn AnyResource>> {
    if let Some(resource) = laravel::resolve::<Admin>().await?.find(slug) {
        return Ok(resource);
    }
    match Access::of(request) {
        Some(access) if access.can(LIST_PACKAGES).await? => laravel::abort!(404),
        _ => laravel::abort!(403),
    }
}

/// The resource's filters for this request. A filter's name goes into the address and into the
/// page's form, so it is held to the plain names fields are held to: a resource that gives
/// another fails loudly, where its author sees it.
async fn filters_of(resource: &dyn AnyResource, request: &Request) -> laravel::Result<Vec<Filter>> {
    let filters = resource.filters(request).await?;
    if let Some(filter) = filters.iter().find(|filter| !is_key(&filter.key)) {
        return Err(laravel::Error::msg(format!(
            "the admin resource `{}` has a filter named `{}`, but a filter's name is lowercase letters, digits and \
             `_`, starting with a letter",
            resource.slug(),
            filter.key
        )));
    }

    Ok(filters)
}

/// What the list page knows about its resource.
#[derive(Serialize)]
struct About<'a> {
    slug: &'a str,
    label: &'a str,
    noun: (&'a str, &'a str),
    columns: Vec<Column>,
    searchable: bool,
    bulk_actions: Vec<Offered>,
    creatable: bool,
    editable: bool,
    /// Whether a row that isn't editable leads to a page that shows it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    viewable: bool,
    /// Whether each bulk action takes the person's password.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    password: bool,
    views: Vec<View>,
    filters: Vec<Filter>,
    /// Whether the list can be shown as a grid of tiles.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    grid: bool,
    /// Whether records are added by uploading files: the "Add" button then leads to that screen.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    uploads: bool,
    /// Where a row's record is seen, with `{slug}` for what the row says, when any row says it.
    #[serde(skip_serializing_if = "Option::is_none")]
    site: Option<String>,
}

/// How the list is shown now, for the page to build its links from.
#[derive(Serialize)]
struct Shown {
    s: String,
    orderby: Option<String>,
    order: Option<&'static str>,
    view: Option<String>,
    filters: BTreeMap<String, String>,
    page: u64,
    pages: u64,
    total: u64,
    /// `grid` or `list`, for a resource that has both.
    #[serde(skip_serializing_if = "Option::is_none")]
    mode: Option<&'static str>,
}

/// Where the page fetches the building blocks that are files of their own: the grid, the
/// upload screen, the attachment field and the chooser. Only the path and the hash of its
/// content are given: the host is whatever the request claimed.
pub(crate) fn blocks() -> String {
    crate::http::local(&laravel::url::vendor_asset("admin", "media.js")).to_owned()
}

/// `GET {admin}/{resource}`: one page of a resource's list.
pub async fn index(
    Params(slug): Params<String>,
    Query(params): Query<ListParams>,
    request: Request,
) -> laravel::Result<Response> {
    let resource = resource(&request, &slug).await?;
    let access = authorize(&request, resource.capability(Action::List)).await?;
    if let Some(document) = as_a_document(&request, &*resource).await? {
        return Ok(document);
    }
    let views = resource.views(&request).await?;
    let filters = filters_of(&*resource, &request).await?;
    let mut query = list_query(&*resource, &views, &filters, &params);
    let listing = resource.list(&request, &query).await?;

    // A page past the end, from an old link or after rows were deleted, shows the last page.
    let pages = listing.total.div_ceil(query.per_page).max(1);
    if query.page > pages {
        query.page = pages;
        // A bulk action that emptied the page leads here, and so does a form beside the list whose
        // page has gone meanwhile; what either said is for the page shown.
        if let Ok(session) = request.session() {
            session.reflash();
        }
        let table = resource.grid() && !query.grid;
        return Ok(Redirect::to(address(&slug, &query, table)).into_response());
    }

    // The page offers only what this person may do. Each of those routes checks for itself.
    let manages = !resource.managers_only() || access.manages().await?;
    let mut bulk_actions = Vec::new();
    for action in resource.bulk_actions() {
        if manages && access.can(resource.capability(Action::Bulk(&action.key))).await? {
            bulk_actions.push(Offered::by(&*resource, action));
        }
    }
    let may_add = manages && access.can(resource.capability(Action::Create)).await?;
    let uploads = resource.uploads().is_some() && may_add;
    // The form for a new record stands on this page, or a button leads to its own.
    let mut adding = None;
    if stands_beside(&*resource, &access).await? {
        match beside_list(&*resource, &request, &access).await? {
            Ok(form) => adding = Some(form),
            Err(document) => return Ok(document),
        }
    }
    let librarys = adding.as_ref().and_then(|adding| adding.librarys.clone());
    let creatable = (resource.creatable() && may_add && adding.is_none()) || uploads;
    let editable = manages && resource.editable() && access.can(resource.capability(Action::Edit)).await?;
    let viewable = !editable && resource.viewable();
    // A row is sent with the cells of the list's columns and no others.
    let mut columns = resource.columns();
    let site = resource.on_site().map(|site| site.address());
    let previews = editable && on_site::previews(&*resource);
    let mut rows: Vec<Row> = listing
        .rows
        .into_iter()
        .take(MAX_PER_PAGE as usize)
        .map(|row| row.showing(&columns).seen_at(site, previews))
        .collect();
    if !query.grid {
        columns.extend(extension::on_list(&request, &access, &slug, &mut rows).await?);
    }
    let site = site
        .filter(|_| rows.iter().any(Row::is_public))
        .map(SiteAddress::pattern);
    let grid = resource.grid();
    let about = About {
        slug: &slug,
        label: resource.label(),
        noun: resource.noun(),
        columns,
        searchable: resource.searchable(),
        bulk_actions,
        creatable,
        editable,
        viewable,
        password: resource.asks() == Asks::EachTime,
        views,
        filters,
        grid,
        uploads,
        site,
    };
    let shown = Shown {
        s: query.search.clone().unwrap_or_default(),
        orderby: query.sort.as_ref().map(|sort| sort.column.clone()),
        order: query
            .sort
            .as_ref()
            .map(|sort| if sort.descending { "desc" } else { "asc" }),
        view: query.view.clone(),
        filters: query.filters.clone(),
        page: query.page,
        pages,
        total: listing.total,
        mode: grid.then_some(if query.grid { "grid" } else { "list" }),
    };
    // The grid is a file of its own, which only a list shown as one fetches.
    let blocks = query.grid.then(blocks);

    let mut props = props! { resource => about, rows => rows, shown => shown, blocks => blocks };
    if let Some(adding) = adding {
        props.insert("adding", adding);
    }
    if let Some(card) = card::under(&*resource, &request, None).await {
        props.insert("card", card);
    }
    let page = inertia::render("List", props).into_response();

    pictures(page, &request, &*resource, librarys.as_deref()).await
}

/// Puts onto `page`, a page of `resource`'s own that is about to be answered as a document,
/// the picture sources it names for this one answer: see
/// [`Resource::picture_sources`](crate::Resource::picture_sources). `library` is the admin's
/// library, when the page shows its files to this person as well, as a form with an attachment
/// field or formatted text does, and the library is not the page's own resource: it is then
/// asked too.
///
/// Nobody is asked here for a visit inside the open page: a browser takes a policy with a
/// document, and such a visit brings none. Whoever would name a source for it was asked
/// before the page was made, and said nothing: see [`as_a_document`]. A visit is told as the
/// page's own script tells one, by its header being there.
pub(crate) async fn pictures(
    mut page: Response,
    request: &Request,
    resource: &dyn AnyResource,
    library: Option<&dyn AnyResource>,
) -> laravel::Result<Response> {
    if request.headers().contains_key("x-inertia") {
        return Ok(page);
    }
    let admin = laravel::resolve::<Admin>().await?;
    if let Some(named) = admin.pictures_named(request, library, resource).await {
        page.extensions_mut().insert(named);
    }

    Ok(page)
}

/// The longest address the admin tells an open page to load as a document, in bytes: its path
/// and its query. A longer one is drawn inside the open page, as every visit once was.
///
/// The address goes back in a header of the answer, beside the answer's others, and a proxy in
/// front reads all of an answer's headers into one buffer, 4,096 bytes in nginx as it comes
/// (see [`ROOM_FOR_SOURCES`](crate::registry::ROOM_FOR_SOURCES)). With an address of this
/// length the answer was 1,867 bytes on the example site, and it is 1,024 more at the most,
/// when the application's own picture sources fill their room. What decides the length is the
/// document that follows, where the application keeps its sessions in the cookie itself: the
/// framework notes the address of the last document in the session, so that cookie grows by
/// about 1.8 bytes for each byte of the address. With every byte of the room for sources used
/// and an address of this length, that document was 3,848 bytes; at twice the length it was
/// 4,760, and nginx as it comes answered `502` for it. (With sessions kept in the database the
/// document is 2,394 bytes whatever its address.) It is the length the admin keeps of a path
/// for after sign-in, too. A list's address with a search of two hundred letters and a handful
/// of filters is under four hundred bytes.
const LONGEST_AFRESH: usize = 512;

/// Whether `address`, a request's own path and query, can be named in the header that tells
/// the open page what to load as a document: it is no longer than [`LONGEST_AFRESH`], and it
/// is a path on this site written as a browser will read it. The router and the server's own
/// reading of a request stand in front of the last two: no request for a page of the admin
/// arrives with an address that begins with two slashes or holds a space. So only the length
/// is reached by a test through the server, and the rest is held by this function's own test.
fn names_itself(address: &str) -> bool {
    address.starts_with('/')
        && address.len() <= LONGEST_AFRESH
        && plain_path(address)
        && address.bytes().all(|byte| byte.is_ascii_graphic())
}

/// Whether `said`, the `Referer` headers of a request, name the very page the request asks for:
/// there is exactly one of them, it reads as an address of `origin`, which is this site's own
/// as the request itself was asked, and its path is exactly `path`. Then the open page is
/// asking for itself again: by its own search, paging, view links or drop-downs, or by the
/// redirect that follows a save.
///
/// The header is the sender's own word, and it is taken for nothing but how the sender's own
/// page is loaded: wrong or made up, the worst it does is that the sender's page is drawn
/// inside a document that lacks its picture sources, until they load it again. So everything
/// that is not plainly the page itself is the other side, a load as a document: no header, two
/// of them, one that is no text or no address, another site, scheme or port, and another
/// path, which a path that only begins like this one, ends in a slash more or is spelled in
/// other capitals is too. The address is read by the `url` crate, as a browser reads one.
fn names_this_page<'a>(
    mut said: impl Iterator<Item = &'a laravel::http::header::HeaderValue>,
    origin: &str,
    path: &str,
) -> bool {
    let (Some(one), None) = (said.next(), said.next()) else {
        return false;
    };
    let Some(from) = one.to_str().ok().and_then(|address| url::Url::parse(address).ok()) else {
        return false;
    };

    from.origin().ascii_serialization() == origin && from.path() == path
}

/// Whether `request` is what a lookup's search box sends the form it stands in: a part of the open
/// page is asked for, and a lookup's choices by name ([`searched`](crate::resource::searched)
/// reads which). The page's script takes the choices out of the answer and draws no page from
/// it, so a load of the form as a document would answer nothing it asked. Both words are the
/// sender's own, and decide what the browser's word of where a visit comes from decides:
/// nothing but how the sender's own page is loaded.
fn asks_for_choices(request: &Request) -> bool {
    request.headers().contains_key("x-inertia-partial-component")
        && request
            .uri()
            .query()
            .is_some_and(|query| form_urlencoded::parse(query.as_bytes()).any(|(name, _)| name == "lookup"))
}

/// The address of `request`, when it is a visit made inside the open page that may be answered
/// with a load of that address as a document: the path and the query, as they were asked for.
///
/// A browser takes a content security policy with a document. A visit made inside the open
/// page (told as the page's own script and the framework tell one, by Inertia's header being
/// there) keeps the policy its document came with, so the pictures of a page that names their
/// source would be refused there. Four are answered as they were asked all the same:
///
/// - a lookup's search ([`asks_for_choices`]): no page is drawn from its answer.
/// - one by which the open page asks for itself ([`names_this_page`]): the document it is
///   drawn in was loaded for this page. Where a source was named only after that document was
///   loaded, its pictures don't show until the page is loaded again, as in any tab that was
///   open before.
/// - one that follows a save which was refused for what was typed, where the browser did not
///   say that the form asks for itself (a proxy took the header off, or names the site
///   otherwise than the browser does). The form is then drawn again where it stands, with
///   what was typed and what was wrong with it, and both live in the open page alone: a
///   document would bring the form back as it was saved. What says that such a refusal waits
///   is the session of the request itself: the errors the redirect left there for the next page.
/// - one whose address can't be named in the answer's header ([`names_itself`]).
///
/// A change is never answered so, since only the handlers that draw a page ask this: a save
/// answers with its redirect, and the visit that follows the redirect is the one this is about.
fn visit_inside(request: &Request) -> Option<&str> {
    if !request.headers().contains_key("x-inertia") {
        return None;
    }
    if asks_for_choices(request) {
        return None;
    }
    let address = request.uri().path_and_query()?.as_str();
    let said = request.headers().get_all(laravel::http::header::REFERER);
    if names_this_page(said.iter(), &request.origin(), request.path()) {
        return None;
    }
    let refused = request.session().is_ok_and(|session| session.has("errors"));

    (names_itself(address) && !refused).then_some(address)
}

/// Answers a visit made inside the open page with a load of the page as a document, when
/// `resource` names a picture source for it: the framework's own answer for "load this
/// address afresh", `409` with the address in `X-Inertia-Location`, which the page's script
/// follows before it draws anything. The document that follows names the source in its
/// policy, so no page is ever drawn and then loaded again, and nothing typed, ticked or said
/// in a page can be lost to that. `None` when the page is to be made as it was asked for.
///
/// It is asked once who is asking may see the page, and before anything of the page is done:
/// a visit that is answered so has run nothing of the page's own. What waits in the session
/// for the next page, such as the word of a save, is kept for the document. The admin keeps
/// nothing for this, in the application or in the browser: the resource is asked, and the
/// answer is made of what it says now. (The framework's script, which makes the load, notes
/// in the tab's session storage whether to keep the scroll position, until the document has
/// loaded, and drops the load where it can't write there.)
pub(crate) async fn as_a_document(request: &Request, resource: &dyn AnyResource) -> laravel::Result<Option<Response>> {
    let Some(address) = visit_inside(request) else {
        return Ok(None);
    };
    let admin = laravel::resolve::<Admin>().await?;
    if admin.pictures_named(request, None, resource).await.is_none() {
        return Ok(None);
    }
    // The framework keeps what waits for the next page across its own such answer, for a page
    // whose script is out of date, and not across this one.
    request.session()?.reflash();

    leave(address).map(Some)
}

/// The file of one record, as a chooser asks for it again while its smaller sizes are being made:
/// see [`Row::sizes_to_come`].
#[derive(Serialize)]
struct Again {
    file: Option<Attachment>,
}

/// One page of a library's rows, as a chooser reads them.
#[derive(Serialize)]
struct Picked {
    rows: Vec<Row>,
    filters: Vec<Filter>,
    page: u64,
    pages: u64,
    total: u64,
}

/// `GET {admin}/{resource}/pick`: one page of the rows of a resource that has a grid, as JSON,
/// for the chooser that the editor and a form's attachment field open. It is the list under
/// another address: the same capability, the same search and filters, the same rows. For a field
/// that takes pictures alone, the filter that lists them is chosen and no longer offered.
///
/// With `?id=` it is the file of that one record, for whoever may see the list, or `null`.
pub async fn pick(
    Params(slug): Params<String>,
    Query(params): Query<ListParams>,
    request: Request,
) -> laravel::Result<Response> {
    let resource = resource(&request, &slug).await?;
    authorize(&request, resource.capability(Action::List)).await?;
    if !resource.grid() {
        laravel::abort!(404);
    }
    if !params.id.is_empty() {
        // Only the library says which file an id stands for.
        let Some(library) = Library::under(&slug).await? else {
            laravel::abort!(404);
        };
        // The dialog asks this by itself, at any moment: what waits for the person's next page, such as
        // the word that a change in another tab was saved, goes on waiting.
        request.session()?.reflash();
        let file = library.attachment(&request, &params.id).await?;

        return Ok(laravel::http::Json(Again { file }).into_response());
    }
    let mut filters = filters_of(&*resource, &request).await?;
    let mut query = list_query(&*resource, &[], &filters, &params);
    query.grid = true;
    if params.pictures == "1"
        && let Some((filter, value)) = resource.pictures()
    {
        filters.retain(|offered| offered.key != filter);
        query.filters.insert(filter.to_owned(), value.to_owned());
    }
    let listing = resource.list(&request, &query).await?;
    let pages = listing.total.div_ceil(query.per_page).max(1);

    Ok(laravel::http::Json(Picked {
        rows: listing
            .rows
            .into_iter()
            .take(MAX_PER_PAGE as usize)
            .map(|row| row.seen_at(None, false))
            .collect(),
        filters,
        page: query.page.min(pages),
        pages,
        total: listing.total,
    })
    .into_response())
}

/// The bulk controls' form. The handler asks who is sending it before it reads it.
#[laravel::input]
pub struct Bulk {
    /// Absent when no action was chosen: the framework reads an empty field as none.
    action: Option<String>,
    ids: Option<Vec<String>>,
    /// The person's own password, as a JSON string, for a resource that takes it each time.
    password: Option<String>,
    /// Whether the button stands on the form of the one row it names, where what is wrong is then
    /// said.
    on_form: Option<bool>,
}

/// What a bulk request that can't be read, or names rows that can't be, is told.
const UNUSABLE: &str = "That selection can't be used. Reload the page and try again.";

/// Why the admin won't pass a bulk request on to its resource, if it won't. The action is one
/// of the resource's own by now, and one this person may run.
fn refusal(action: &str, ids: &[String]) -> Option<&'static str> {
    if action.is_empty() {
        return Some("Choose an action first.");
    }
    if ids.is_empty() {
        return Some("Select at least one row first.");
    }
    let bounded = ids.len() <= MAX_PER_PAGE as usize && ids.iter().all(|id| crate::form::bounded(id));

    (!bounded).then_some(UNUSABLE)
}

/// The address of the list of `resource` as `params` say it was shown, with nothing in it but what
/// the resource offers: where a change made on the list leads back to.
pub(crate) async fn as_it_was(
    resource: &dyn AnyResource,
    request: &Request,
    slug: &str,
    params: &ListParams,
) -> laravel::Result<String> {
    let views = resource.views(request).await?;
    let filters = filters_of(resource, request).await?;
    let shown = list_query(resource, &views, &filters, params);

    Ok(address(slug, &shown, resource.grid() && !shown.grid))
}

/// Leaves the words for the list the `ticked` rows stand on, where `error` refuses what was asked: the list says so where it
/// stands, with all that is ticked, in place of the page of an error (see `stays.rs`). The error is what it was.
async fn not_theirs(error: laravel::Error, (noun, nouns): (&str, &str), ticked: usize) -> laravel::Error {
    if error.status().as_u16() == 403 {
        let words = words_of(&error).unwrap_or_else(|| match ticked {
            0 => "Sorry, you are not allowed to do this.".to_owned(),
            1 => format!("Sorry, you are not allowed to do this with this {noun}."),
            _ => format!("Sorry, you are not allowed to do this with all of the {nouns} you ticked."),
        });
        Became::here().await.is_refused(words);
    }

    error
}

/// What was written for the person with `abort!(403, "..")`. `None` where nothing was, and for an error of any other kind: what
/// it says of itself is for the log, and so is what `context` put before the words.
fn words_of(error: &laravel::Error) -> Option<String> {
    let bare = laravel::abort(error.status());
    // The framework doesn't tell which errors `abort!` made. They are all of one type that is its own, and have no cause.
    if error.type_name() != bare.type_name() {
        return None;
    }

    error
        .chain()
        .last()
        .map(ToString::to_string)
        .filter(|words| *words != bare.to_string())
}

/// `POST {admin}/{resource}/bulk`: runs a bulk action on the ticked rows, then shows the list
/// the person was on with what happened.
pub async fn bulk<U: AdminUser>(
    auth: Auth<U>,
    Params(slug): Params<String>,
    Query(params): Query<ListParams>,
    request: Request,
) -> laravel::Result<Redirect> {
    let resource = resource(&request, &slug).await?;
    // The bulk controls sit on the list, so they are for people who may see it.
    let access = authorize(&request, resource.capability(Action::List)).await?;
    access.answers_within(PAGE_TIME);
    // A body that isn't the controls' form is answered here, on the list, as a selection that
    // can't be used: whatever it holds, nothing of it was read as an action or a row. Left to
    // the framework, it would be answered with a way back to wherever the request said it came
    // from, the site's home page when it said nothing.
    let sent = request.parse::<Bulk>().ok();
    let action = sent.as_ref().and_then(|sent| sent.action.clone()).unwrap_or_default();
    let ticked = sent.as_ref().and_then(|sent| sent.ids.as_ref()).map_or(0, Vec::len);
    // Who may run the action comes before anything is said about the request. An action the
    // resource doesn't have is answered like one this person may not run, whatever rows are
    // ticked and however many: so the answer doesn't say which actions there are. No action at
    // all is a slip of the hand.
    if !action.is_empty() {
        if !resource.bulk_actions().iter().any(|known| known.key == action) {
            return Err(not_theirs(laravel::abort(403), resource.noun(), ticked).await);
        }
        // The action is one of the resource's own, so its capability is a registered one.
        if let Err(error) = authorize(&request, resource.capability(Action::Bulk(&action))).await {
            return Err(not_theirs(error, resource.noun(), ticked).await);
        }
    }
    // Where the person goes afterwards is worked out before anything is done: a resource whose
    // views or filters fail must fail the request, not an action that has already run.
    let back = as_it_was(&*resource, &request, &slug, &params).await?;
    let ids = sent.as_ref().map(|sent| sent.ids.clone().unwrap_or_default());
    let unusable = match &ids {
        Some(ids) => refusal(&action, ids),
        None => Some(UNUSABLE),
    };
    let notice = match (unusable, ids) {
        (None, Some(ids)) => {
            if let Some(confirm) = crate::confirm::needed(&*resource, &request, &settings().url(&slug)).await? {
                return Ok(confirm);
            }
            let (typed, on_form) = sent.map(|sent| (sent.password, sent.on_form)).unwrap_or_default();
            if let Some(invalid) = unproved(&auth, &*resource, &request, typed).await? {
                let form = match &*ids {
                    [id] if on_form == Some(true) && resource.editable() => edit_address(&slug, id),
                    _ => back,
                };
                return Ok(refuse(form, &invalid));
            }
            match resource.bulk(&request, &action, &ids).await {
                // A package that extends the resource kept it from being done.
                Err(error) if error.is::<Unkept>() => Notice::error(error.to_string()),
                Err(error) => return Err(not_theirs(error, resource.noun(), ticked).await),
                Ok(done) => done,
            }
        }
        (unusable, _) => Notice::error(unusable.unwrap_or(UNUSABLE)),
    };
    request.session()?.flash(NOTICE, notice);

    Ok(Redirect::to(back))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resource::{BulkAction, Listing, MAX_ID, Resource};

    struct Things;

    impl Resource for Things {
        fn slug(&self) -> &str {
            "things"
        }

        fn label(&self) -> &str {
            "Things"
        }

        fn capability(&self, _: Action<'_>) -> &str {
            "access_admin"
        }

        fn columns(&self) -> Vec<Column> {
            vec![Column::new("name", "Name").sortable(), Column::new("secret", "Secret")]
        }

        fn searchable(&self) -> bool {
            true
        }

        fn per_page(&self) -> u64 {
            5_000
        }

        fn bulk_actions(&self) -> Vec<BulkAction> {
            vec![BulkAction::new("delete", "Delete")]
        }

        async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
            Ok(Listing::default())
        }
    }

    fn params(s: &str, orderby: &str, order: &str, paged: u64) -> ListParams {
        ListParams {
            s: s.to_owned(),
            orderby: orderby.to_owned(),
            order: order.to_owned(),
            view: String::new(),
            filter: BTreeMap::new(),
            mode: String::new(),
            pictures: String::new(),
            id: String::new(),
            paged,
        }
    }

    #[test]
    fn only_one_address_of_this_site_with_exactly_this_path_is_the_page_itself() {
        use laravel::http::header::HeaderValue;
        let (origin, path) = ("https://admin.example.test", "/admin/files");
        let says = |said: &[&str]| {
            let said: Vec<HeaderValue> = said.iter().map(|one| HeaderValue::from_str(one).unwrap()).collect();

            names_this_page(said.iter(), origin, path)
        };

        for itself in [
            "https://admin.example.test/admin/files",
            "https://admin.example.test/admin/files?paged=2&s=a%20b",
            "https://admin.example.test/admin/files?",
            "https://admin.example.test/admin/files#top",
            "https://admin.example.test:443/admin/files",
            "HTTPS://ADMIN.example.test/admin/files",
        ] {
            assert!(says(&[itself]), "{itself}");
        }
        for other in [
            "",
            "/admin/files",
            "admin.example.test/admin/files",
            "//admin.example.test/admin/files",
            "about:blank",
            "https://admin.example.test",
            "https://admin.example.test/",
            "https://admin.example.test/admin",
            "https://admin.example.test/admin/files/",
            "https://admin.example.test/admin/files/7/edit",
            "https://admin.example.test/admin/file",
            "https://admin.example.test/admin/files2",
            "https://admin.example.test/admin/Files",
            "https://admin.example.test/admin/%66iles",
            "https://admin.example.test/admin/files%2F",
            "https://admin.example.test/admin/files;x",
            "https://admin.example.test/x?next=/admin/files",
            "https://admin.example.test/x#/admin/files",
            "http://admin.example.test/admin/files",
            "https://admin.example.test:8443/admin/files",
            "https://other.example.test/admin/files",
            "https://admin.example.test.other.example/admin/files",
            "https://other.example/https://admin.example.test/admin/files",
            "https://admin.example.test@other.example/admin/files",
            "https://admin.example.test\\@other.example/admin/files",
            "javascript://admin.example.test/admin/files",
            "data:text/html,https://admin.example.test/admin/files",
        ] {
            assert!(!says(&[other]), "{other:?}");
        }
        // No word, and two of them: nobody's word, even when one of the two is the page's own.
        assert!(!says(&[]));
        assert!(!says(&[
            "https://admin.example.test/admin/files",
            "https://admin.example.test/admin/files"
        ]));
        assert!(!says(&[
            "https://admin.example.test/admin",
            "https://admin.example.test/admin/files"
        ]));
        // A word that is no text.
        let bytes = [HeaderValue::from_bytes(b"https://admin.example.test/admin/files\xff").unwrap()];
        assert!(!names_this_page(bytes.iter(), origin, path));
    }

    #[test]
    fn only_a_short_plain_address_is_named_to_load_as_a_document() {
        let at_the_length = format!(
            "/admin/files?s={}",
            "a".repeat(LONGEST_AFRESH - "/admin/files?s=".len())
        );
        for named in [
            "/admin/files",
            "/admin/files?",
            "/admin/files?mode=list&filter%5Bkind%5D=picture&s=a%20b&paged=2",
            "/admin/files?s=https://other.example//other.example/x",
            "/admin/notes/7/edit",
            at_the_length.as_str(),
        ] {
            assert!(names_itself(named), "{named}");
        }
        let too_long = format!("{at_the_length}a");
        for other in [
            too_long.as_str(),
            "",
            "admin/files",
            "//other.example/admin/files",
            "/\\other.example/admin/files",
            "https://other.example/admin/files",
            "/admin/files?s=a b",
            "/admin/files?s=a\tb",
            "/admin/files?s=a\r\nX-Injected: 1",
            "/admin/files?s=\u{e9}",
            "/admin/files?s=a\u{7f}",
        ] {
            assert!(!names_itself(other), "{other:?}");
        }
    }

    #[test]
    fn a_filter_passes_on_only_what_the_resource_offered() {
        let offered = [
            Filter::new("author", "All authors", [("3", "Ada"), ("7", "Bob")]),
            Filter::new("month", "All dates", [("2026-12", "December 2026")]),
        ];
        let chosen = |pairs: &[(&str, &str)]| {
            let mut asked = params("", "", "", 1);
            asked.filter = pairs
                .iter()
                .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
                .collect();

            list_query(&Things, &[], &offered, &asked).filters
        };
        let only = |pairs: &[(&str, &str)]| -> BTreeMap<String, String> {
            pairs
                .iter()
                .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
                .collect()
        };

        assert_eq!(chosen(&[]), only(&[]));
        assert_eq!(
            chosen(&[("author", "7"), ("month", "2026-12")]),
            only(&[("author", "7"), ("month", "2026-12")])
        );
        // A value the resource didn't offer, a filter it doesn't have, and nothing chosen.
        assert_eq!(
            chosen(&[("author", "9"), ("month", "2026-12")]),
            only(&[("month", "2026-12")])
        );
        assert_eq!(chosen(&[("author", "3 or 1=1")]), only(&[]));
        assert_eq!(chosen(&[("status", "draft"), ("author", "")]), only(&[]));
        // An option with no value is "nothing chosen", whoever offers it.
        let with_none = [Filter::new("kind", "All kinds", [("", "Any"), ("long", "Long")])];
        let mut asked = params("", "", "", 1);
        asked.filter = only(&[("kind", "")]);
        assert!(list_query(&Things, &[], &with_none, &asked).filters.is_empty());
        // With no filters offered, nothing that was sent is passed on.
        let mut asked = params("", "", "", 1);
        asked.filter = only(&[("author", "3")]);
        assert!(list_query(&Things, &[], &[], &asked).filters.is_empty());
    }

    #[test]
    fn a_plain_visit_asks_for_the_first_page_in_the_resources_own_order() {
        let query = list_query(&Things, &[], &[], &params("", "", "", 1));

        assert_eq!(query.search, None);
        assert_eq!(query.sort, None);
        assert_eq!((query.page, query.offset()), (1, 0));
    }

    #[test]
    fn the_page_size_is_capped() {
        assert_eq!(
            list_query(&Things, &[], &[], &params("", "", "", 1)).per_page,
            MAX_PER_PAGE
        );
    }

    #[test]
    fn only_a_sortable_column_sorts_the_list() {
        let sort = |orderby, order| list_query(&Things, &[], &[], &params("", orderby, order, 1)).sort;

        assert_eq!(
            sort("name", "desc"),
            Some(Sort {
                column: "name".to_owned(),
                descending: true
            })
        );
        // Any other direction is ascending.
        assert_eq!(sort("name", "sideways").map(|sort| sort.descending), Some(false));
        for refused in ["secret", "password", "name; drop table things", ""] {
            assert_eq!(sort(refused, "asc"), None, "{refused}");
        }
    }

    #[test]
    fn the_search_is_trimmed_and_bounded() {
        let search = |s: &str| list_query(&Things, &[], &[], &params(s, "", "", 1)).search;

        assert_eq!(search("  ada  ").as_deref(), Some("ada"));
        assert_eq!(search("   "), None);
        // A NUL or a line break is dropped, not sent to the database.
        assert_eq!(search("a\u{0}d\na").as_deref(), Some("ada"));
        assert_eq!(search("\u{0}"), None);
        // Cut first, trimmed after: the search never ends in a space.
        let cut = search(&format!("{} tail", "a".repeat(MAX_SEARCH - 1))).unwrap();
        assert_eq!(cut, "a".repeat(MAX_SEARCH - 1));
        assert_eq!(
            search(&"é".repeat(500)).map(|search| search.chars().count()),
            Some(MAX_SEARCH)
        );
    }

    #[test]
    fn a_far_page_stays_within_what_a_database_counts() {
        for far in [u64::MAX, 922_337_203_685_477_581, i64::MAX as u64, u64::from(u32::MAX)] {
            let query = list_query(&Things, &[], &[], &params("", "", "", far));

            assert!(query.offset() <= MAX_ROWS, "{far}");
            assert!(i64::try_from(query.offset() + query.per_page).is_ok(), "{far}");
        }
        assert_eq!(list_query(&Things, &[], &[], &params("", "", "", 7)).page, 7);
    }

    #[test]
    fn a_bulk_request_needs_a_known_action_and_bounded_ids() {
        let refused = |action: &str, ids: Vec<String>| refusal(action, &ids).is_some();
        let one = || vec!["7".to_owned()];

        assert!(!refused("delete", one()));
        assert!(refused("", one()));
        assert!(refused("delete", Vec::new()));
        assert!(refused("delete", vec![String::new()]));
        assert!(refused("delete", vec!["x".repeat(MAX_ID + 1)]));
        // An id is held to what an id in an address is: no control character, never `.` or `..`.
        for id in ["..", ".", "a\u{0}b", "a\nb"] {
            assert!(refused("delete", vec!["7".to_owned(), id.to_owned()]), "{id:?}");
        }
        assert!(!refused(
            "delete",
            vec!["a.b".to_owned(), "...".to_owned(), "a b".to_owned()]
        ));
        assert!(refused("delete", vec!["7".to_owned(); MAX_PER_PAGE as usize + 1]));
    }
}
