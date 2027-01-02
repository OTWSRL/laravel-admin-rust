//! A package's own page inside the admin's frame: under the bar, beside the menu, with a heading.
//!
//! What a page shows is a [`Card`], the one a [`Section`](crate::Section) and a
//! [resource](crate::Resource::card) show: rows, texts, fields and buttons that the package names
//! and the admin draws. No script and no HTML of the package's is on it.
//!
//! ```ignore
//! struct Sales;
//!
//! impl AdminPage for Sales {
//!     fn slug(&self) -> &str {
//!         "sales"
//!     }
//!
//!     fn label(&self) -> &str {
//!         "Sales"
//!     }
//!
//!     fn capability(&self) -> &str {
//!         "see_sales"
//!     }
//!
//!     async fn show(&self, _: &Request) -> laravel::Result<Card> {
//!         Ok(Card::new().row("Orders", orders_this_month().await?.to_string(), None))
//!     }
//! }
//!
//! // In a provider's `register`, or the application's `with_services`:
//! app.admin().capability("see_sales", "See the sales");
//! app.admin().page(Sales).icon("chart").order(60);
//! ```
//!
//! What a card can't draw, a map or a table of the package's own, a handler of
//! [`Admin::routes`](crate::Admin::routes) puts into the same frame with [`framed`].

use std::collections::BTreeSet;
use std::sync::Arc;

use laravel::auth::Auth;
use laravel::http::middleware::Timeout;
use laravel::inertia::{self, Page, props};
use laravel::prelude::*;
use laravel::routing::Router;
use laravel::view::Html;
use serde::Serialize;

use crate::access::{Access, authorize};
use crate::card::{HasCard, Press, Pressed, Shown, go_on, made, or_said};
use crate::http::{PAGE_TIME, SMALL_FORM, local, settings};
use crate::registry::{RESERVED, is_slug};
use crate::resource::Invalid;
use crate::section::{Answer, Asks, Card};
use crate::sign_in::Pending;
use crate::user::AdminUser;

/// A page of a package's own. Register it with [`Admin::page`](crate::Admin::page).
///
/// It is at `{admin}/{slug}`, and its item in the menu shows for whoever holds
/// [`capability`](Self::capability).
pub trait AdminPage: Send + Sync + 'static {
    /// The page's address: lowercase letters, digits, `-` and `_`. No two pages have one, and no
    /// page has a [resource](crate::Resource)'s.
    fn slug(&self) -> &str;

    /// Its name in the menu.
    fn label(&self) -> &str;

    /// The heading over it, and the title of the browser's tab: the name in the menu, unless the
    /// page says otherwise.
    fn title(&self) -> &str {
        self.label()
    }

    /// The capability it takes to see it and to press its buttons: a permission of the
    /// application's guard, which the package registers with
    /// [`Admin::capability`](crate::Admin::capability).
    ///
    /// A button that takes more asks for it in [`press`](Self::press), and [`show`](Self::show)
    /// leaves it out for whoever hasn't got it:
    /// [`Access::of`](crate::Access::of)`(request)` says what they hold.
    fn capability(&self) -> &str;

    /// Whether it is only for people who manage users.
    fn managers_only(&self) -> bool {
        false
    }

    /// What the page shows now. `request` is the visit, with what stands behind the `?` of its
    /// address.
    ///
    /// It has five seconds. When it fails or takes longer, a line on the page says so, and the log
    /// says why. `abort!(403)` and `abort!(404)` are no failures: they are what the visit is
    /// answered with.
    fn show(&self, request: &Request) -> impl Future<Output = laravel::Result<Card>> + Send;

    /// Whether the button `action` takes the person's password. Unless the page says otherwise it
    /// is asked for when it wasn't typed in the last fifteen minutes.
    fn asks(&self, action: &str) -> Asks {
        let _ = action;

        Asks::Lately
    }

    /// Does what a button of the page says. It has twenty seconds. After
    /// [`Answer::done`](crate::Answer::done) the page is asked again what it [shows](Self::show),
    /// at the address it was opened under.
    ///
    /// By now the admin has seen that the person may be on this page, and that they typed their
    /// password where it is asked for. That was true when the request came, and what is sent is the
    /// page's to judge: the action may be one no card had. So right before something is changed,
    /// ask again: make the change inside [`Access::manage`](crate::Access::manage) or
    /// [`Access::made_within`](crate::Access::made_within), or look with
    /// [`Access::now`](crate::Access::now) and ask that one for the capability.
    fn press(&self, request: &Request, press: &Press) -> impl Future<Output = laravel::Result<Answer>> + Send {
        let _ = (request, press);

        async { Ok(Answer::refused(Invalid::form("There is nothing to do here."))) }
    }
}

/// An [`AdminPage`] behind a pointer.
pub(crate) trait AnyPage: Send + Sync {
    fn slug(&self) -> &str;
    fn label(&self) -> &str;
    fn title(&self) -> &str;
    fn capability(&self) -> &str;
    fn managers_only(&self) -> bool;
    fn show<'a>(&'a self, request: &'a Request) -> Pending<'a, Card>;
    fn asks(&self, action: &str) -> Asks;
    fn press<'a>(&'a self, request: &'a Request, press: &'a Press) -> Pending<'a, Answer>;
}

impl<P: AdminPage> AnyPage for P {
    fn slug(&self) -> &str {
        AdminPage::slug(self)
    }

    fn label(&self) -> &str {
        AdminPage::label(self)
    }

    fn title(&self) -> &str {
        AdminPage::title(self)
    }

    fn capability(&self) -> &str {
        AdminPage::capability(self)
    }

    fn managers_only(&self) -> bool {
        AdminPage::managers_only(self)
    }

    fn show<'a>(&'a self, request: &'a Request) -> Pending<'a, Card> {
        Box::pin(AdminPage::show(self, request))
    }

    fn asks(&self, action: &str) -> Asks {
        AdminPage::asks(self, action)
    }

    fn press<'a>(&'a self, request: &'a Request, press: &'a Press) -> Pending<'a, Answer> {
        Box::pin(AdminPage::press(self, request, press))
    }
}

impl HasCard for dyn AnyPage + '_ {
    fn page(&self) -> Option<&str> {
        Some(self.slug())
    }

    fn card<'a>(&'a self, request: &'a Request, _: Option<&'a str>) -> Pending<'a, Option<Card>> {
        Box::pin(async move { self.show(request).await.map(Some) })
    }

    fn press_asks(&self, action: &str) -> Asks {
        self.asks(action)
    }

    fn press<'a>(&'a self, request: &'a Request, press: &'a Press) -> Pending<'a, Answer> {
        AnyPage::press(self, request, press)
    }
}

/// Registers the address of each of `pages`: to see it, and to press its buttons.
pub(crate) fn routes<U: AdminUser>(route: &mut Router, pages: &[Arc<dyn AnyPage>]) {
    let mut taken = BTreeSet::from(RESERVED.map(str::to_owned));
    for page in pages {
        // An application with a page at an address that isn't plain, or that is taken, doesn't start, and says which
        // (`Admin::problems`). The router would say it in other words, of a function nobody wrote.
        if !is_slug(page.slug()) || !taken.insert(page.slug().to_owned()) {
            continue;
        }
        let address = format!("/{}", page.slug());
        let (shown, pressed) = (Arc::clone(page), Arc::clone(page));
        route.get(&address, move |request: Request| show(Arc::clone(&shown), request));
        route
            .post(&address, move |auth: Auth<U>, request: Request| {
                press(auth, Arc::clone(&pressed), request)
            })
            .middleware(Timeout::after(PAGE_TIME))
            .middleware(SMALL_FORM);
    }
}

/// Lets through whoever may be on `page`, and refuses everybody else.
async fn lets_in(page: &dyn AnyPage, request: &Request) -> laravel::Result<Access> {
    let access = authorize(request, page.capability()).await?;
    if page.managers_only() && !access.manages().await? {
        laravel::abort!(403);
    }

    Ok(access)
}

/// `GET {admin}/{page}`.
async fn show(page: Arc<dyn AnyPage>, request: Request) -> laravel::Result<Page> {
    lets_in(&*page, &request).await?;
    let card = match made(&*page, &request, None).await {
        Err(error) if matches!(error.status().as_u16(), 403 | 404) => return Err(error),
        made => or_said(&*page, made).flatten(),
    };
    // Its buttons are asked for under the address it was opened at, so that it shows the same again.
    let mut to = settings().url(page.slug());
    if let Some(query) = request.uri().query() {
        to.push('?');
        to.push_str(query);
    }

    Ok(Shown::new(to, page.title().to_owned(), card).page(page.title().to_owned()))
}

/// `POST {admin}/{page}`: a button of it.
async fn press<U: AdminUser>(auth: Auth<U>, page: Arc<dyn AnyPage>, request: Request) -> laravel::Result<Response> {
    let access = lets_in(&*page, &request).await?;
    let sent = request.parse::<Pressed>()?;

    go_on(&auth, &*page, &access, &request, None, sent).await
}

/// HTML of a package's own in the admin's frame, under the heading `title`: what a handler of
/// [`Admin::routes`](crate::Admin::routes) answers with for a page that a [`Card`] can't draw.
///
/// ```ignore
/// app.routing().assets("shop", laravel::embed!("dist"));
/// app.views().namespace("shop", laravel::embed!("resources/views"));
/// app.admin().menu("Sales map", "sales-map").capability("see_sales");
/// app.admin().routes(|route| {
///     route.get("/sales-map", map);
/// });
///
/// async fn map(request: Request) -> laravel::Result<Framed> {
///     otwdesign_admin::authorize(&request, "see_sales").await?;
///     let shops: Vec<Shop> = Shop::query().get().await?;
///     // In the view, `<td>{{ shop.name }}</td>`: a name with a `<` in it is shown as it was typed.
///     let html = view("shop::map", data! { shops }).render()?;
///
///     Ok(framed("Sales map", html).style("shop", "map.css").script("shop", "map.js"))
/// }
/// ```
///
/// The page asks for its own capability, as any page of `routes` does. A form in it posts as any
/// form does, with `csrf_field()` in it, to a route of the package's own, which redirects back and
/// says what was done with [`Notice::on_next_page`](crate::Notice::on_next_page).
///
/// **The HTML goes out as it is.** So this takes what a view rendered, whose template escaped what
/// it was given, and no plain text: a text with somebody's name in it doesn't compile here.
///
/// ```compile_fail
/// let name = String::from("<img src=x>");
/// let _ = otwdesign_admin::framed("Hello", format!("<p>{name}</p>"));
/// ```
///
/// HTML that was made in another way, and that nobody but the package wrote, is marked as trusted
/// where it is handed over. The title is always text.
///
/// ```
/// use laravel::view::Html;
///
/// let _ = otwdesign_admin::framed("Hello", Html::raw("<p>No visitor wrote this.</p>"));
/// ```
///
/// The admin's content security policy applies to the page: a script inside the HTML doesn't run,
/// nor does an `onclick`. Its scripts and stylesheets are files that the package serves, named with
/// [`script`](Framed::script) and [`style`](Framed::style).
pub fn framed(title: impl Into<String>, html: Html) -> Framed {
    Framed {
        title: title.into(),
        html,
        styles: Vec::new(),
        scripts: Vec::new(),
    }
}

/// A page made with [`framed`].
#[derive(Debug, Clone)]
#[must_use = "a page does nothing unless it is sent"]
pub struct Framed {
    title: String,
    html: Html,
    styles: Vec<Asset>,
    scripts: Vec<Asset>,
}

/// A file that a package serves under `namespace`.
#[derive(Debug, Clone)]
struct Asset {
    namespace: String,
    path: String,
}

impl Asset {
    /// Its address on this site, or `None`, with a line in the log, for a file nobody serves.
    fn address(&self) -> Option<String> {
        let address = laravel::url::vendor_asset(&self.namespace, &self.path);
        // The framework writes a file's hash behind the address of each one it serves.
        if address.contains("?id=") {
            return Some(local(&address).to_owned());
        }
        tracing::error!(
            package = self.namespace,
            file = self.path,
            "Admin: a page names a file that nothing serves (`app.routing().assets(..)`), and is shown without it"
        );

        None
    }
}

impl Framed {
    /// Adds a stylesheet: the file `path` of those the package serves under `namespace`. It counts
    /// while this page is shown, and for no other.
    pub fn style(mut self, namespace: impl Into<String>, path: impl Into<String>) -> Self {
        self.styles.push(Asset {
            namespace: namespace.into(),
            path: path.into(),
        });
        self
    }

    /// Adds a script: the file `path` of those the package serves under `namespace`. It is a
    /// JavaScript module, and its default export is a function. The admin goes from page to page
    /// without loading a new document, so that function is called each time the page is shown, with
    /// the element that holds the page's HTML. When it returns a function, that is called when the
    /// page is left: to stop a timer, say.
    ///
    /// ```js
    /// export default function (page) {
    ///     const button = page.querySelector('button');
    ///     button.addEventListener('click', () => page.classList.toggle('is-wide'));
    /// }
    /// ```
    ///
    /// A second argument is for a script that holds something which would be lost with the page. While it has said so, the
    /// admin asks before the page is left: at a link, a step back, a reload and a closed tab. Each script has its own word,
    /// which ends with the page, and a form of the page that is sent asks nothing.
    ///
    /// ```js
    /// export default function (page, { unsaved }) {
    ///     const name = page.querySelector('input');
    ///     name.addEventListener('input', () => unsaved(name.value !== name.defaultValue));
    /// }
    /// ```
    ///
    /// A place behind the `#` is the page's own. A step from one to another leaves the page as it stands and asks nothing, and
    /// a script hears `hashchange` for it, as on any page.
    pub fn script(mut self, namespace: impl Into<String>, path: impl Into<String>) -> Self {
        self.scripts.push(Asset {
            namespace: namespace.into(),
            path: path.into(),
        });
        self
    }
}

/// What the page is told, for the file that puts the HTML into its place.
#[derive(Serialize)]
struct Told {
    html: Html,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    styles: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    scripts: Vec<String>,
}

impl IntoResponse for Framed {
    fn into_response(self) -> Response {
        let addresses = |assets: &[Asset]| assets.iter().filter_map(Asset::address).collect();

        inertia::render(
            "Panel",
            props! {
                src => local(&laravel::url::vendor_asset("admin", "frame.js")).to_owned(),
                draw => "framed",
                title => self.title,
                options => Told {
                    styles: addresses(&self.styles),
                    scripts: addresses(&self.scripts),
                    html: self.html,
                },
            },
        )
        .into_response()
    }
}
