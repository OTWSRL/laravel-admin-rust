//! The list page of a resource, and its bulk actions.
//!
//! The address uses WordPress's names: `s` for the search, `orderby` and `order` for the sort,
//! `paged` for the page.

use std::collections::BTreeMap;
use std::sync::Arc;

use laravel::inertia::{self, props};
use laravel::prelude::*;
use laravel::validation::ValidRequest;
use serde::Serialize;

use crate::access::{Access, authorize};
use crate::capability::LIST_PACKAGES;
use crate::http::{NOTICE, settings};
use crate::registry::Admin;
use crate::resource::{
    Action, AnyResource, BulkAction, Column, Filter, ListQuery, MAX_PER_PAGE, Notice, Row, Sort, View, is_key,
};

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
    bulk_actions: Vec<BulkAction>,
    creatable: bool,
    editable: bool,
    views: Vec<View>,
    filters: Vec<Filter>,
    /// Whether the list can be shown as a grid of tiles.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    grid: bool,
    /// Whether records are added by uploading files: the "Add" button then leads to that screen.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    uploads: bool,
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
    let views = resource.views(&request).await?;
    let filters = filters_of(&*resource, &request).await?;
    let mut query = list_query(&*resource, &views, &filters, &params);
    let listing = resource.list(&request, &query).await?;

    // A page past the end, from an old link or after rows were deleted, shows the last page.
    let pages = listing.total.div_ceil(query.per_page).max(1);
    if query.page > pages {
        query.page = pages;
        // A bulk action that emptied the page leads here; what it said is for the page shown.
        if let Ok(session) = request.session() {
            session.keep([NOTICE]);
        }
        let table = resource.grid() && !query.grid;
        return Ok(Redirect::to(address(&slug, &query, table)).into_response());
    }

    let rows: Vec<Row> = listing.rows.into_iter().take(MAX_PER_PAGE as usize).collect();
    // The page offers only what this person may do. Each of those routes checks for itself.
    let mut bulk_actions = Vec::new();
    for action in resource.bulk_actions() {
        if access.can(resource.capability(Action::Bulk(&action.key))).await? {
            bulk_actions.push(action);
        }
    }
    let may_add = access.can(resource.capability(Action::Create)).await?;
    let uploads = resource.uploads().is_some() && may_add;
    let creatable = (resource.creatable() && may_add) || uploads;
    let editable = resource.editable() && access.can(resource.capability(Action::Edit)).await?;
    let grid = resource.grid();
    let about = About {
        slug: &slug,
        label: resource.label(),
        noun: resource.noun(),
        columns: resource.columns(),
        searchable: resource.searchable(),
        bulk_actions,
        creatable,
        editable,
        views,
        filters,
        grid,
        uploads,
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

    let page = inertia::render(
        "List",
        props! { resource => about, rows => rows, shown => shown, blocks => blocks },
    )
    .into_response();

    pictures(page, &request, &*resource, false).await
}

/// Puts onto `page`, a page of `resource`'s own that is about to be answered, the picture
/// sources it names for this one answer: see
/// [`Resource::picture_sources`](crate::Resource::picture_sources). `library` says that the
/// page shows files of the admin's library as well, as a form with an attachment field or
/// formatted text does: the resource that is the library is then asked too, once if it is the
/// page's own.
///
/// Nobody is asked for a visit inside the open page: a browser takes a policy with a document,
/// and such a visit brings none. A visit is told as the page's own script tells one, by its
/// header being there.
pub(crate) async fn pictures(
    mut page: Response,
    request: &Request,
    resource: &dyn AnyResource,
    library: bool,
) -> laravel::Result<Response> {
    if request.headers().contains_key("x-inertia") {
        return Ok(page);
    }
    let admin = laravel::resolve::<Admin>().await?;
    let shown = library
        .then(|| admin.library_slug().and_then(|slug| admin.find(slug)))
        .flatten()
        .filter(|shown| shown.slug() != resource.slug());
    let asked: Vec<&dyn AnyResource> = std::iter::once(resource).chain(shown.as_deref()).collect();
    if let Some(named) = admin.pictures_named(request, &asked).await {
        page.extensions_mut().insert(named);
    }

    Ok(page)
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
/// another address: the same capability, the same search and filters, the same rows.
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
    let filters = filters_of(&*resource, &request).await?;
    let mut query = list_query(&*resource, &[], &filters, &params);
    query.grid = true;
    let listing = resource.list(&request, &query).await?;
    let pages = listing.total.div_ceil(query.per_page).max(1);

    Ok(laravel::http::Json(Picked {
        rows: listing.rows.into_iter().take(MAX_PER_PAGE as usize).collect(),
        filters,
        page: query.page.min(pages),
        pages,
        total: listing.total,
    })
    .into_response())
}

/// The bulk controls' form. The handler checks who is asking before it reads it.
#[laravel::input]
#[validate(anyone)]
pub struct Bulk {
    /// Absent when no action was chosen: the framework reads an empty field as none.
    action: Option<String>,
    ids: Option<Vec<String>>,
}

/// Why the admin won't pass a bulk request on to its resource, if it won't. The action is one
/// of the resource's own by now.
fn refusal(action: &str, ids: &[String]) -> Option<&'static str> {
    if action.is_empty() {
        return Some("Choose an action first.");
    }
    if ids.is_empty() {
        return Some("Select at least one row first.");
    }
    let bounded = ids.len() <= MAX_PER_PAGE as usize && ids.iter().all(|id| crate::form::bounded(id));

    (!bounded).then_some("That selection can't be used. Reload the page and try again.")
}

/// `POST {admin}/{resource}/bulk`: runs a bulk action on the ticked rows, then shows the list
/// the person was on with what happened.
pub async fn bulk(
    Params(slug): Params<String>,
    Query(params): Query<ListParams>,
    form: ValidRequest<Bulk>,
) -> laravel::Result<Redirect> {
    let (form, request) = form.into_parts();
    let resource = resource(&request, &slug).await?;
    // The bulk controls sit on the list, so they are for people who may see it.
    authorize(&request, resource.capability(Action::List)).await?;
    let (action, ids) = (form.action.unwrap_or_default(), form.ids.unwrap_or_default());
    // An action the resource doesn't have is answered like one this person may not run, so the
    // answer doesn't say which actions there are. No action at all is a slip of the hand.
    if !action.is_empty() && !resource.bulk_actions().iter().any(|known| known.key == action) {
        laravel::abort!(403);
    }
    // Where the person goes afterwards is worked out before anything is done: a resource whose
    // views or filters fail must fail the request, not an action that has already run.
    let views = resource.views(&request).await?;
    let filters = filters_of(&*resource, &request).await?;
    let shown = list_query(&*resource, &views, &filters, &params);
    let back = address(&slug, &shown, resource.grid() && !shown.grid);
    let notice = match refusal(&action, &ids) {
        Some(refusal) => Notice::error(refusal),
        None => {
            // The action is one of the resource's own, so its capability is a registered one.
            authorize(&request, resource.capability(Action::Bulk(&action))).await?;
            if let Some(confirm) = crate::confirm::needed(&*resource, &request, &settings().url(&slug))? {
                return Ok(confirm);
            }
            resource.bulk(&request, &action, &ids).await?
        }
    };
    request.session()?.flash(NOTICE, notice);

    Ok(Redirect::to(back))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resource::{Listing, MAX_ID, Resource};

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
            paged,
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
