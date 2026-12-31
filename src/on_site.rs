//! Where a record is seen on the site, and the site's own page drawn as a preview.
//!
//! A resource whose records have a page on the site says so with
//! [`Resource::on_site`](crate::Resource::on_site). The admin then links to that page wherever a
//! visitor would find the record at that moment, and where the resource hands the page over it
//! shows it to whoever may edit the record, with their unsaved words in it: see [`OnSite`].
//!
//! A preview is an address of the admin's own, `{admin}/{resource}/{id}/preview`, with the mark of an
//! autosave behind it where the person's own unsaved words are to stand in it. The page's own
//! address never shows one, whatever is written behind it.

use std::pin::Pin;
use std::sync::Arc;

use laravel::http::header::{self, HeaderName, HeaderValue};
use laravel::http::{Middleware, MiddlewareGroup, Next};
use laravel::prelude::*;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde::Serialize;
use url::Url;

use crate::access::authorize;
use crate::config::AdminConfig;
use crate::confirm;
use crate::form::bounded;
use crate::history;
use crate::http::KEPT_BY_NOBODY;
use crate::registry::Admin;
use crate::resource::{Action, AnyResource, Values};

/// What stands in an address for the record's slug.
const SLUG: &str = "{slug}";

/// What stands there instead where a record is found under others, by their slugs and its own.
const PATH: &str = "{path}";

/// What a slug is written without in an address: everything but the characters that stand for
/// themselves in every part of one.
const SEGMENT: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'.').remove(b'_').remove(b'~');

/// The name a refused address is read under while it is judged. No host has it.
const SOMEWHERE: &str = "http://site.invalid";

/// The slug it is judged with: one that no address of a site has.
const A_SLUG: &str = "0-a-slug-0";

/// What stands behind a record's address for its preview.
const PREVIEW: &str = "preview";

/// The headers of the site's page that a preview keeps. The rest is left off: what tells a cache to
/// keep the page has more names than anybody has listed.
const KEPT: [HeaderName; 13] = [
    header::CONTENT_TYPE,
    header::CONTENT_LANGUAGE,
    header::CONTENT_LENGTH,
    header::CONTENT_ENCODING,
    header::CONTENT_SECURITY_POLICY,
    header::CONTENT_SECURITY_POLICY_REPORT_ONLY,
    header::LINK,
    header::LOCATION,
    header::SET_COOKIE,
    header::VARY,
    HeaderName::from_static("permissions-policy"),
    HeaderName::from_static("x-inertia"),
    HeaderName::from_static("x-inertia-location"),
];

/// Where a site shows the records of a resource: a path such as `/blog/{slug}`, or a whole address
/// such as `https://www.example.com/blog/{slug}`, with `{slug}` where the record's slug stands.
///
/// Write a **path** where the site is on the host the admin is on, as a browser sees it. Write a
/// **whole address** where it is on another: the links lead there, and there are no previews. A
/// preview is served by the admin, and what the site's page runs would run beside the admin there.
///
/// Write `{path}` in place of `{slug}` where records stand under others and the address names those
/// too: `/{path}` for a page at `/about/team`. What is filled in is then a path, the slugs of the
/// records above and the record's own with a `/` between them, and each is written on its own.
/// Under `{slug}` a `/` is part of the slug, and written as `%2F`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SiteAddress {
    before: String,
    after: String,
    /// Whether `{path}` stands between the two.
    takes_a_path: bool,
}

impl SiteAddress {
    /// The address as somebody wrote it down.
    ///
    /// # Errors
    ///
    /// What is wrong with it and what to write, as the end of a sentence that names it: "`/blog` …
    /// has no `{slug}` in it". An address is refused unless it is written exactly as a browser
    /// writes it.
    pub fn new(written: &str) -> Result<Self, String> {
        let refused = |why: &str| {
            Err(format!(
                "{why}. Write a path such as `/blog/{SLUG}`, or, where the site is on another host than the admin, an \
                 address such as `https://www.example.com/blog/{SLUG}`"
            ))
        };
        let takes_a_path = !written.contains(SLUG) && written.contains(PATH);
        let mark = if takes_a_path { PATH } else { SLUG };
        let Some((before, after)) = written.split_once(mark) else {
            return refused("has no `{slug}` in it, where the name of what is shown stands");
        };
        if before.contains(['{', '}']) || after.contains(['{', '}']) {
            return refused("may have `{slug}` in it once, or `{path}`, and nothing else in braces");
        }
        let filled = format!("{before}{A_SLUG}{after}");
        let on_this_host = written.starts_with('/');
        let whole = if on_this_host {
            format!("{SOMEWHERE}{filled}")
        } else {
            filled
        };
        let Ok(read) = Url::parse(&whole) else {
            return refused("is no address");
        };
        if !matches!(read.scheme(), "http" | "https") {
            return refused("is neither a path that begins with `/` nor an address that begins with `https://`");
        }
        if !read.username().is_empty() || read.password().is_some() {
            return refused("has a user or a password in it");
        }
        if read.query().is_some() || read.fragment().is_some() {
            return refused("has a `?` or a `#` in it, and the name of what is shown stands in the path");
        }
        let origin = read.origin().ascii_serialization();
        if read.as_str() != whole || read.path().contains("//") {
            let plain = read.path().split('/').filter(|part| !part.is_empty());
            let plain = plain.collect::<Vec<_>>().join("/").replace(A_SLUG, mark);
            let origin = if on_this_host { "" } else { &origin };
            return Err(format!(
                "isn't written as a browser writes it. Write `{origin}/{plain}`, if that is where it is"
            ));
        }
        if !on_this_host && before.len() <= origin.len() {
            return refused(&format!(
                "has `{mark}` in the name of the host, and it stands behind it"
            ));
        }

        Ok(Self {
            before: before.to_owned(),
            after: after.to_owned(),
            takes_a_path,
        })
    }

    /// Whether it was written with `{path}`: then [`OnSite::public_slug`], [`Row::public_at`](crate::Row::public_at) and
    /// [`of`](Self::of) take the slugs of what a record stands under and its own, as in `about/team`.
    #[must_use]
    pub const fn takes_a_path(&self) -> bool {
        self.takes_a_path
    }

    /// Whether the site is on the host the admin is on.
    pub(crate) fn is_here(&self) -> bool {
        self.before.starts_with('/')
    }

    /// The address with `{slug}` in it, for the browser. It puts there what [`piece`](Self::piece) made, whichever of
    /// the two the site wrote.
    pub(crate) fn pattern(&self) -> String {
        format!("{}{SLUG}{}", self.before, self.after)
    }

    /// `shown` as it stands in the address: a slug as one part of its path, whatever it holds, and a path as its parts.
    /// `None` where no address leads to it: an empty part, and one that a browser reads as "here" or "one up".
    pub(crate) fn piece(&self, shown: &str) -> Option<String> {
        let slugs: Vec<&str> = if self.takes_a_path {
            shown.split('/').collect()
        } else {
            vec![shown]
        };
        let last = slugs.len() - 1;
        let pieces: Option<Vec<String>> = slugs
            .iter()
            .enumerate()
            .map(|(place, slug)| {
                let piece = utf8_percent_encode(slug, SEGMENT).to_string();
                // What stands beside the first and the last is read together with them.
                let before = self.before.rsplit('/').next().filter(|_| place == 0);
                let after = self.after.split('/').next().filter(|_| place == last);
                let beside = |part: Option<&str>| part.unwrap_or_default().to_lowercase().replace("%2e", ".");
                let whole = format!("{}{piece}{}", beside(before), beside(after));

                (!slug.is_empty() && whole != "." && whole != "..").then_some(piece)
            })
            .collect();

        pieces.map(|pieces| pieces.join("/"))
    }

    /// Where the record with this slug is, for a link of a package's own: in a box on the Dashboard, say. `None` where no
    /// address leads to it: an empty slug, and one that a browser reads as "here" or "one up". Where the site wrote
    /// `{path}`, it is the path of the record: `about/team`.
    ///
    /// It is as the site wrote it down, a path or a whole address. A mail needs a whole one, which
    /// [`mail::whole_address`](crate::mail::whole_address) makes of either.
    #[must_use]
    pub fn of(&self, slug: &str) -> Option<String> {
        self.piece(slug)
            .map(|piece| format!("{}{piece}{}", self.before, self.after))
    }
}

/// Where the site shows the records of a resource, and how one is previewed: what a resource says
/// of itself with [`Resource::on_site`](crate::Resource::on_site).
///
/// ```ignore
/// impl Resource for Signs {
///     fn on_site(&self) -> Option<&dyn AnyOnSite> {
///         Some(self)
///     }
///     // …
/// }
///
/// impl OnSite for Signs {
///     fn address(&self) -> &SiteAddress {
///         &self.address // SiteAddress::new("/signs/{slug}")
///     }
///
///     fn public_slug(&self, values: &Values) -> Option<String> {
///         (values["hangs"] == "1").then(|| slug_of(&values["room"]))
///     }
/// }
/// ```
///
/// With these two the edit screen links to the record's page and so does the message after a save.
/// Say the same of a list's rows with [`Row::public_at`](crate::Row::public_at).
///
/// To be previewed, a resource answers [`previews`](Self::previews) with yes and draws the page in
/// [`preview`](Self::preview), by the function its public page is drawn by. The admin asks who may
/// see one, at each request, as the edit screen asks it.
pub trait OnSite: Send + Sync {
    /// Where the site shows the records. The site says it once, when it starts.
    fn address(&self) -> &SiteAddress;

    /// The slug a visitor finds the record by at this moment, or `None` where they find none: it is
    /// a draft, or its date hasn't come. `values` are what [`find`](crate::Resource::find) has just
    /// answered. That can hold more than the form's fields: only those are sent to a browser.
    ///
    /// Where the address was written with `{path}`, it is the slugs of what the record stands under
    /// and its own, as in `about/team`. Name nothing in it that a visitor doesn't find.
    fn public_slug(&self, values: &Values) -> Option<String>;

    /// Whether a record can be previewed: then [`preview`](Self::preview) has to be there too.
    /// Only a resource that can be [edited](crate::Resource::editable) can say so, and no previews
    /// are offered while its [`address`](Self::address) is on another host.
    fn previews(&self) -> bool {
        false
    }

    /// What the site's page is drawn behind, when that is anything: the middleware that draws its
    /// Inertia pages, its own content security policy, its language. It runs inside the admin's own
    /// (the session and the sign-in are there), and only for somebody who may see the preview.
    fn middleware(&self) -> MiddlewareGroup {
        MiddlewareGroup::new()
    }

    /// The site's own page for the record `id`, with `values` in it.
    ///
    /// By now this person may edit the record: the admin has asked for the capability and then
    /// [`find`](crate::Resource::find), in this request. `values` are what that answered, and where
    /// they asked for it their own unsaved words stand in it, in the fields that
    /// [`History::texts`](crate::History::texts) names, judged as a save judges them. **Write
    /// nothing**: a preview is looked at.
    ///
    /// Of the page's headers those are kept that say what it is. None that has a cache keep it is:
    /// nobody but this person may see it, and so neither this nor
    /// [`middleware`](Self::middleware) may keep an answer and give it out again.
    fn preview(
        &self,
        request: &Request,
        id: &str,
        values: &Values,
    ) -> impl Future<Output = laravel::Result<Response>> + Send {
        let _ = (request, id, values);
        async { Err(laravel::Error::msg("`OnSite::preview` is not there")) }
    }
}

type Pending<'a, T> = Pin<Box<dyn Future<Output = laravel::Result<T>> + Send + 'a>>;

/// An [`OnSite`] behind a pointer: what [`Resource::on_site`](crate::Resource::on_site) hands over.
/// Every [`OnSite`] is one, so there is nothing to write for it.
pub trait AnyOnSite: Send + Sync {
    #[doc(hidden)]
    fn address(&self) -> &SiteAddress;
    #[doc(hidden)]
    fn public_slug(&self, values: &Values) -> Option<String>;
    #[doc(hidden)]
    fn previews(&self) -> bool;
    #[doc(hidden)]
    fn middleware(&self) -> MiddlewareGroup;
    #[doc(hidden)]
    fn preview<'a>(&'a self, request: &'a Request, id: &'a str, values: &'a Values) -> Pending<'a, Response>;
}

impl<S: OnSite> AnyOnSite for S {
    fn address(&self) -> &SiteAddress {
        OnSite::address(self)
    }

    fn public_slug(&self, values: &Values) -> Option<String> {
        OnSite::public_slug(self, values)
    }

    fn previews(&self) -> bool {
        OnSite::previews(self)
    }

    fn middleware(&self) -> MiddlewareGroup {
        OnSite::middleware(self)
    }

    fn preview<'a>(&'a self, request: &'a Request, id: &'a str, values: &'a Values) -> Pending<'a, Response> {
        Box::pin(OnSite::preview(self, request, id, values))
    }
}

/// Whether the records of `resource` are previewed here.
pub(crate) fn previews(resource: &dyn AnyResource) -> bool {
    resource
        .on_site()
        .is_some_and(|site| site.previews() && site.address().is_here())
}

/// What is wrong with what `resource` says of its place on the site, for the application's start.
pub(crate) fn problem(resource: &dyn AnyResource) -> Option<String> {
    let previews = resource.on_site()?.previews();

    (previews && !resource.editable()).then(|| {
        format!(
            "the admin resource `{}` previews its records and has no edit screen, and whoever may edit a record is who \
             may preview it",
            resource.slug()
        )
    })
}

/// What a form is told of where its record is seen.
#[derive(Serialize)]
pub(crate) struct Told {
    /// Where a visitor finds it now.
    #[serde(skip_serializing_if = "Option::is_none")]
    at: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    previews: bool,
}

/// What the form of the record that holds `found` is told, or the form of a new one: nothing where
/// there is nothing to say.
pub(crate) fn told(resource: &dyn AnyResource, found: Option<&Values>) -> Option<Told> {
    let site = resource.on_site()?;
    let at = found
        .and_then(|values| site.public_slug(values))
        .and_then(|slug| site.address().of(&slug));
    let previews = previews(resource);

    (at.is_some() || previews).then_some(Told { at, previews })
}

/// Marks an answer as the site's own page, for [`Headers`](crate::http::Headers): the admin's content
/// security policy is written for the admin's pages and would stop what the site's page runs.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Drawn;

/// The record a preview shows, once it is known that this person may see it.
#[derive(Clone)]
struct Shown {
    id: String,
    values: Values,
}

/// Stands in front of the site's page and everything it is drawn behind: asks who may see the record,
/// as its edit screen does, reads it, and sees to what the answer says of itself.
struct Preview(Arc<dyn AnyResource>);

impl Middleware for Preview {
    async fn handle(&self, mut request: Request, next: Next) -> laravel::Result<Response> {
        let resource = &*self.0;
        let access = authorize(&request, resource.capability(Action::Edit)).await?;
        let Some(id) = request.route("id").filter(|id| bounded(id)).map(str::to_owned) else {
            laravel::abort!(404);
        };
        if let Some(confirm) = confirm::needed(resource, &request, request.path()).await? {
            return Ok(confirm.into_response());
        }
        let Some(mut values) = resource.find(&request, &id).await? else {
            laravel::abort!(404);
        };
        // The mark opens nothing: whose autosave is read is decided by who asks.
        if let Some(mark) = request.route("autosave")
            && let Some(typed) = history::typed(resource, &access, &request, &id, mark).await?
        {
            values.extend(typed);
        }
        request.extensions_mut().insert(Shown { id, values });
        let mut response = next.run(request).await;
        // Whatever answered, the site's page or what it is drawn behind.
        for_nobody_else(&mut response);

        Ok(response)
    }
}

/// Leaves of an answer's headers those that say what it is, and has no cache keep it and no search engine offer it.
fn for_nobody_else(answer: &mut Response) {
    let headers = answer.headers_mut();
    let others: Vec<HeaderName> = headers.keys().filter(|name| !KEPT.contains(name)).cloned().collect();
    for name in others {
        headers.remove(name);
    }
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(KEPT_BY_NOBODY));
    headers.insert(
        HeaderName::from_static("x-robots-tag"),
        HeaderValue::from_static("noindex, nofollow"),
    );
}

/// Draws the site's page of the record that [`Preview`] let through.
async fn draw(resource: Arc<dyn AnyResource>, request: Request) -> laravel::Result<Response> {
    let (Some(site), Some(Shown { id, values })) = (resource.on_site(), request.extension::<Shown>()) else {
        laravel::abort!(404);
    };
    let mut page = site.preview(&request, id, values).await?;
    // Said to whatever keeps answers among what the page is drawn behind.
    for_nobody_else(&mut page);
    page.extensions_mut().insert(Drawn);

    Ok(page)
}

/// Registers the previews of one resource: `GET {admin}/{resource}/{id}/preview`, and the same with the mark of an
/// autosave behind it.
pub(crate) fn route(route: &mut Router, resource: &Arc<dyn AnyResource>) {
    let Some(site) = resource.on_site() else { return };
    let behind = MiddlewareGroup::new()
        .with(Preview(Arc::clone(resource)))
        .with(site.middleware());
    let record = format!("/{}/{{id}}/{PREVIEW}", resource.slug());
    for address in [record.clone(), format!("{record}/{{autosave}}")] {
        let resource = Arc::clone(resource);
        route
            .get(&address, move |request: Request| draw(Arc::clone(&resource), request))
            .middleware(behind.clone());
    }
}

/// Whether `path` is the address of a preview: a page of the site's, under the admin's root.
pub(crate) async fn is_a_preview(path: &str, settings: &AdminConfig) -> laravel::Result<bool> {
    let inside = path.strip_prefix(&settings.root()).unwrap_or_default();
    let ["", slug, _, PREVIEW, ..] = inside.split('/').collect::<Vec<_>>()[..] else {
        return Ok(false);
    };
    let admin = laravel::resolve::<Admin>().await?;

    Ok(admin.find(slug).is_some_and(|resource| previews(&*resource)))
}

#[cfg(test)]
mod tests {
    use super::SiteAddress;

    fn at(written: &str) -> SiteAddress {
        SiteAddress::new(written).unwrap_or_else(|why| panic!("{written} {why}"))
    }

    #[test]
    fn an_address_is_a_path_or_a_whole_one_with_the_slug_in_its_path_once() {
        for here in [
            "/{slug}",
            "/blog/{slug}",
            "/blog/{slug}/",
            "/site/news/{slug}.html",
            "/a-b_c.d~e/{slug}",
            "/%D7%91%D7%9C%D7%95%D7%92/{slug}",
        ] {
            assert!(at(here).is_here(), "{here}");
            assert_eq!(at(here).pattern(), here);
        }
        for elsewhere in [
            "https://www.example.com/{slug}",
            "https://www.example.com/blog/{slug}",
            "http://localhost:8000/blog/{slug}",
            "https://[::1]:8000/{slug}",
        ] {
            assert!(!at(elsewhere).is_here(), "{elsewhere}");
        }
    }

    #[test]
    fn an_address_that_is_written_otherwise_is_refused_in_words_that_say_what_to_write() {
        for (written, why) in [
            ("", "has no `{slug}` in it"),
            ("/blog", "has no `{slug}` in it"),
            ("/blog/:slug", "has no `{slug}` in it"),
            ("/blog/{ slug }", "has no `{slug}` in it"),
            ("/{slug}/{slug}", "`{slug}` in it once"),
            ("/{year}/{slug}", "nothing else in braces"),
            ("blog/{slug}", "is no address"),
            ("www.example.com/{slug}", "is no address"),
            ("javascript:alert(1)//{slug}", "neither a path"),
            ("ftp://example.com/{slug}", "neither a path"),
            ("data:text/html,{slug}", "neither a path"),
            ("//example.com/{slug}", "Write `/example.com/{slug}`"),
            ("/\\example.com/{slug}", "Write `/example.com/{slug}`"),
            ("/\t/example.com/{slug}", "Write `/example.com/{slug}`"),
            ("/blog//{slug}", "Write `/blog/{slug}`"),
            ("/slug//{slug}", "Write `/slug/{slug}`"),
            ("/blog/../{slug}", "Write `/{slug}`"),
            ("/blog/%2e%2E/{slug}", "Write `/{slug}`"),
            ("/a b/{slug}", "Write `/a%20b/{slug}`"),
            (" /blog/{slug}", "is no address"),
            ("/blog/{slug} ", "Write `/blog/{slug}`"),
            ("/בלוג/{slug}", "Write `/%D7%91%D7%9C%D7%95%D7%92/{slug}`"),
            ("/?p={slug}", "has a `?` or a `#`"),
            ("/#/{slug}", "has a `?` or a `#`"),
            ("https://example.com/?p={slug}", "has a `?` or a `#`"),
            ("https://me:secret@example.com/{slug}", "a user or a password"),
            ("https://me@example.com/{slug}", "a user or a password"),
            ("https://{slug}.example.com/", "in the name of the host"),
            ("https://{slug}/blog", "in the name of the host"),
            ("HTTPS://Example.com/{slug}", "Write `https://example.com/{slug}`"),
            ("https:/example.com/{slug}", "Write `https://example.com/{slug}`"),
            ("https://example.com:443/{slug}", "Write `https://example.com/{slug}`"),
        ] {
            let said = SiteAddress::new(written).expect_err(written);
            assert!(said.contains(why), "{written:?}: {said}");
            // Each address it says to write is one.
            let told: Vec<&str> = said
                .split('`')
                .filter(|part| part.contains("{slug}") && *part != "{slug}")
                .collect();
            assert!(!told.is_empty(), "{written:?}: {said}");
            for told in told {
                assert!(SiteAddress::new(told).is_ok(), "{written:?}: {said}");
            }
        }
    }

    #[test]
    fn a_slug_is_one_part_of_the_path_whatever_it_holds() {
        let blog = at("/blog/{slug}");
        for (slug, address) in [
            ("hello-world", "/blog/hello-world"),
            ("a.b_c~d", "/blog/a.b_c~d"),
            ("../admin", "/blog/..%2Fadmin"),
            ("/", "/blog/%2F"),
            ("//evil.example", "/blog/%2F%2Fevil.example"),
            ("\\evil.example", "/blog/%5Cevil.example"),
            ("a?b#c", "/blog/a%3Fb%23c"),
            ("%2e%2e", "/blog/%252e%252e"),
            ("\"><script>", "/blog/%22%3E%3Cscript%3E"),
            ("javascript:alert(1)", "/blog/javascript%3Aalert%281%29"),
            ("שלום", "/blog/%D7%A9%D7%9C%D7%95%D7%9D"),
            ("a\nb\t", "/blog/a%0Ab%09"),
            ("{slug}", "/blog/%7Bslug%7D"),
            ("...", "/blog/..."),
        ] {
            assert_eq!(blog.of(slug).as_deref(), Some(address), "{slug:?}");
        }
        for nowhere in ["", ".", ".."] {
            assert_eq!(blog.of(nowhere), None, "{nowhere:?}");
        }
        assert!(!blog.takes_a_path());
        // The part of the path is what a browser reads, with what stands beside the slug in it.
        assert_eq!(at("/blog/{slug}.html").of(".."), Some("/blog/...html".to_owned()));
        assert_eq!(at("/blog/.{slug}").of("."), None);
        assert_eq!(at("/blog/%2E{slug}/x").of("."), None);
        assert_eq!(at("https://a.example/{slug}").of(".."), None);
        assert_eq!(
            at("https://a.example/{slug}").of("x/y").as_deref(),
            Some("https://a.example/x%2Fy")
        );
    }

    #[test]
    fn a_path_is_as_many_parts_as_it_has_and_each_is_written_on_its_own() {
        let pages = at("/{path}");
        assert!(pages.takes_a_path() && pages.is_here());
        assert_eq!(
            pages.pattern(),
            "/{slug}",
            "what the browser fills in is written already"
        );
        for (path, address) in [
            ("about", "/about"),
            ("about/team", "/about/team"),
            ("a/b/c/d/e/f/g/h/i/j", "/a/b/c/d/e/f/g/h/i/j"),
            ("a?b/c#d", "/a%3Fb/c%23d"),
            ("a%2fb/c", "/a%252fb/c"),
            ("a\\b/c d", "/a%5Cb/c%20d"),
            ("אודות/צוות", "/%D7%90%D7%95%D7%93%D7%95%D7%AA/%D7%A6%D7%95%D7%95%D7%AA"),
            ("\"><script>/x", "/%22%3E%3Cscript%3E/x"),
            ("{slug}/{path}", "/%7Bslug%7D/%7Bpath%7D"),
            ("javascript:alert(1)/x", "/javascript%3Aalert%281%29/x"),
        ] {
            assert_eq!(pages.of(path).as_deref(), Some(address), "{path:?}");
        }
        // Nothing leads out of the address, on to another host, or to a page above.
        for nowhere in [
            "",
            "/",
            "//",
            "/about",
            "about/",
            "about//team",
            "//evil.example",
            "/\\evil.example",
            ".",
            "..",
            "../admin",
            "about/..",
            "about/../admin",
            "about/./team",
            "./about",
        ] {
            assert_eq!(pages.of(nowhere), None, "{nowhere:?}");
        }
        // What stands beside it is read together with the first part and with the last, and with no other.
        let odd = at("https://a.example/docs/.{path}.html");
        assert_eq!(odd.of("a/b").as_deref(), Some("https://a.example/docs/.a/b.html"));
        assert_eq!(odd.of("./b"), None);
        assert_eq!(odd.of("a/.").as_deref(), Some("https://a.example/docs/.a/..html"));
        assert_eq!(at("/x{path}/y").of("a/..").as_deref(), None);

        for (written, why) in [
            ("/{path}/{path}", "`{path}`, and nothing else in braces"),
            ("/{path}/{slug}", "nothing else in braces"),
            ("/{slug}/{path}", "nothing else in braces"),
            ("/{*path}", "has no `{slug}` in it"),
            ("/a b/{path}", "Write `/a%20b/{path}`"),
            ("//{path}", "Write `/{path}`"),
            ("https://{path}.example.com/", "has `{path}` in the name of the host"),
            ("/?p={path}", "has a `?` or a `#`"),
        ] {
            let said = SiteAddress::new(written).expect_err(written);
            assert!(said.contains(why), "{written:?}: {said}");
        }
    }
}
