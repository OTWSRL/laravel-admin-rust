//! Asking an address that somebody typed: a webhook, a feed, the server of a service.
//!
//! Whoever may type an address can aim the site at whatever the site can reach: its own machine, the network behind it, the
//! address a cloud hands a machine its credentials at. So an address is taken by a name of the public internet only, and
//! asked only where every address that name stands for is one of the public internet's, at exactly the addresses that were
//! looked at. Which those are is said by what is known to be public, never by a list of what isn't.
//!
//! ```ignore
//! use otwdesign_admin::outside::Outside;
//!
//! // As the form is checked, and once more right before it is asked: what is stored may be older than the rule.
//! let hook = match Outside::https().read(&values["hook"]) {
//!     Ok(hook) => hook,
//!     Err(why) => return Ok(Err(Invalid::field("hook", why.said()))),
//! };
//!
//! let answer = hook.client().post(hook.url()).json(&told).redact_url().stream().await?;
//! // What answers may be anybody's: read no more of it than you need.
//! let (mut read, mut chunks) = (Vec::new(), answer.chunks());
//! while let Some(chunk) = chunks.next().await {
//!     read.extend_from_slice(&chunk?);
//!     if read.len() > 64 * 1024 {
//!         break;
//!     }
//! }
//! ```
//!
//! What isn't asked over HTTP is connected to by the addresses that [`addresses`] gives, and by no second look at the name:
//! it may lead elsewhere by then.
//!
//! Whoever runs the site can name servers of their own, which no person in the admin can: a package hands over the setting it
//! has for that as [`Own`]. And `ADMIN_NETWORKS_INSIDE=203.0.113.0/24` says for every package which networks are the site's
//! own though their addresses are in public space.

use std::borrow::Cow;
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::Duration;

use ipnet::IpNet;
use laravel::http::client::reqwest::dns::{Addrs, Name, Resolve, Resolving};
use laravel::http::client::{self, Client, reqwest};
use laravel::time::ToSpan;
use tokio::runtime;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, watch};
use url::{Host, Url};

use crate::config::AdminConfig;

/// How long a name's addresses are waited for.
const LOOKUP: Duration = Duration::from_secs(3);

/// How many of a name's addresses are looked at. A name with more is refused.
const MOST_ADDRESSES: usize = 32;

/// How many names that strangers gave are looked up at once.
const MOST_STRANGE: usize = 16;

/// How many rules a client is kept for. A site has a few.
const MOST_CLIENTS: usize = 64;

/// The clients that were made, by the runtime they were made on and the rule they judge by, the oldest first. A connection goes
/// on only while its runtime does: an application has one, and each of its tests another.
static CLIENTS: Mutex<Vec<(Option<runtime::Id>, Outside, Client)>> = Mutex::new(Vec::new());

/// Which addresses are taken.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub struct Outside {
    any: bool,
    strangers: bool,
    own: Own,
}

impl Outside {
    /// `https://`, a name, and the port https has: what most packages want.
    ///
    /// Such a request can reach the site itself, where a name leads to the site's own public address: it is asked there what
    /// anybody on the internet can ask it.
    pub const fn https() -> Self {
        Self {
            any: false,
            strangers: false,
            own: Own::none(),
        }
    }

    /// `http://` too, and any port, for what is found there: a feed, a server for mail.
    ///
    /// The site's own machine isn't asked then, not at its public address either: on another port something may listen that is
    /// for the machine alone.
    pub const fn any() -> Self {
        Self {
            any: true,
            strangers: false,
            own: Own::none(),
        }
    }

    /// Takes the servers as well that whoever runs the site named as their `own`: with `http://`, at any port, by a number or by
    /// one word, wherever they are.
    ///
    /// Said twice, the servers of the second list are taken and those of the first aren't. A network that either of them closes
    /// is closed.
    pub fn or(self, own: Own) -> Self {
        let mut own = if self.strangers { own.without_servers() } else { own };
        own.networks.extend(self.own.networks);

        Self { own, ..self }
    }

    /// Makes this the rule for an address that came from outside: in a mail, a comment, the answer of another server. No servers
    /// of anybody's [`Own`] are reached with it, whether they are named before this or after it, and its networks stay closed.
    /// And of such names a few are looked up at once, all others are refused meanwhile, so that nobody who sends the site many
    /// keeps a person's address from being looked up.
    pub fn from_strangers(self) -> Self {
        Self {
            strangers: true,
            own: self.own.without_servers(),
            ..self
        }
    }

    /// Reads `typed` as an address the site may ask. Nothing is looked up yet: where its name leads is judged each time that a
    /// connection is made.
    ///
    /// # Errors
    ///
    /// Fails with what is wrong with it: [`Refused::said`] says it to the person.
    pub fn read(&self, typed: &str) -> Result<Address, Refused> {
        self.take(Url::parse(typed).map_err(|_| Refused::Unreadable)?)
    }

    fn take(&self, url: Url) -> Result<Address, Refused> {
        let is_http = url.scheme() == "http";
        let wrong_scheme = if self.any { Refused::NotHttp } else { Refused::NotHttps };
        if !is_http && url.scheme() != "https" {
            return Err(wrong_scheme);
        }
        let (host, is_name) = match url.host() {
            Some(Host::Domain(name)) => (name.to_owned(), true),
            Some(Host::Ipv4(address)) => (address.to_string(), false),
            Some(Host::Ipv6(address)) => (address.to_string(), false),
            None => return Err(Refused::Unreadable),
        };
        let port = url.port_or_known_default().ok_or(Refused::Unreadable)?;
        let is_own = self.own.holds(Some(url.scheme()), &host, port);
        if !is_own {
            if !is_name {
                return Err(Refused::NotAName);
            }
            if !self.any && is_http {
                return Err(wrong_scheme);
            }
            if !self.any && url.port().is_some() {
                return Err(Refused::Port);
            }
            if !is_public_name(&host) {
                return Err(Refused::NotAName);
            }
        }

        Ok(Address {
            rule: Self {
                own: self.own.clone().at(url.scheme(), &host, port),
                ..self.clone()
            },
            url,
            host,
            port,
            is_own,
        })
    }

    /// Whether a client that was made for one address may be asked to go to `url`.
    fn may_go(&self, url: &Url) -> bool {
        // A name that is listed for another port is taken for one's own when it is looked up, which doesn't say for what.
        self.take(url.clone())
            .is_ok_and(|address| address.is_own || !self.own.names(&address.host))
    }
}

/// An address the site may ask, as it was read: use this one and not what was typed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Address {
    url: Url,
    host: String,
    port: u16,
    is_own: bool,
    rule: Outside,
}

impl Address {
    /// The whole address.
    #[must_use]
    pub fn url(&self) -> &str {
        self.url.as_str()
    }

    /// The scheme, the host and the port, when it isn't the scheme's own: `https://feeds.example.com`.
    #[must_use]
    pub fn origin(&self) -> String {
        self.url.origin().ascii_serialization()
    }

    /// The host's name, or its number without brackets.
    #[must_use]
    pub fn host(&self) -> &str {
        &self.host
    }

    /// The port, also where it is the scheme's own.
    #[must_use]
    pub const fn port(&self) -> u16 {
        self.port
    }

    /// What follows the host and the port, up to a `?`: `/`, or `/files/site`.
    #[must_use]
    pub fn path(&self) -> &str {
        self.url.path()
    }

    /// Whether whoever runs the site named this server as their [`Own`].
    #[must_use]
    pub const fn is_own(&self) -> bool {
        self.is_own
    }

    /// The client to ask this address with. It looks the name up for each connection, and connects to nothing but the addresses
    /// it judged. It follows no redirect: read the address one leads to with [`Outside::read`], and ask that one. It tries
    /// nothing a second time, and asks no proxy that the environment may name, since that would look the name up itself.
    ///
    /// Another address that isn't one the site may ask gets no request from it either. A connection is waited for for four
    /// seconds, and an answer for thirty, as the framework does: `.timeout(..)` on a request is for a shorter one.
    ///
    /// Connections are kept, for all who ask by the same rule.
    ///
    /// # Panics
    ///
    /// Outside the application's context, as the framework's own client does.
    #[must_use]
    pub fn client(&self) -> Client {
        let rule = self.rule_here();
        let here = runtime::Handle::try_current().ok().map(|runtime| runtime.id());
        let mut clients = CLIENTS.lock().unwrap_or_else(PoisonError::into_inner);
        // An application has one list for as long as it runs, and that list without one of its servers.
        if let Some((.., client)) = clients.iter().find(|(on, of, _)| *on == here && *of == rule) {
            return client.clone();
        }
        let judges = rule.clone();
        let client = to(Names::Judged(rule.clone()))
            .configure_transport(reqwest::ClientBuilder::no_proxy)
            .before_sending(move |request| match request.url() {
                // Not a request at all, so it is never sent.
                Ok(url) if !judges.may_go(&url) => client::get("an address that this site may not ask"),
                _ => request,
            });
        if clients.len() == MOST_CLIENTS {
            drop(clients.remove(0));
        }
        clients.push((here, rule, client.clone()));

        client
    }

    /// The addresses its name stands for at this moment, for a library that connects by itself. Have it connect to one of these.
    /// Where it looks the name up again, what is said here is no promise of where that one leads.
    ///
    /// # Errors
    ///
    /// Fails with [`Refused::NotOutside`], as [`addresses`].
    ///
    /// # Panics
    ///
    /// Outside the application's context.
    pub async fn addresses(&self) -> Result<Vec<SocketAddr>, Refused> {
        let rule = self.rule_here();
        let found = rule.judged(&self.host, self.is_own).await;

        found
            .map(|found| at_port(found, self.port))
            .map_err(|_| Refused::NotOutside(rule.own.setting))
    }

    /// Its rule, with the networks of the site's own that count for every package.
    fn rule_here(&self) -> Outside {
        let mut rule = self.rule.clone();
        rule.own.networks.extend(networks_of_the_site());

        rule
    }
}

/// Why an address isn't taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Refused {
    /// It can't be read as an address.
    Unreadable,
    /// It doesn't begin with `https://`.
    NotHttps,
    /// It begins with neither `https://` nor `http://`.
    NotHttp,
    /// Its host is a number and not a name, or a name of one word.
    NotAName,
    /// It names a port.
    Port,
    /// Its name stands for no address, or for one of this machine or of a network that isn't the public internet. Which of the
    /// two it was is in the application's log, and nobody at the screen learns which names lead where inside. With the
    /// setting in which servers of one's own can be named.
    NotOutside(Option<&'static str>),
}

impl Refused {
    /// What a person is told, to stand behind the field's name: the rule, and never where a name leads.
    #[must_use]
    pub fn said(&self) -> Cow<'static, str> {
        Cow::Borrowed(match self {
            Self::Unreadable => {
                "It can't be read as an address. Write it like https://www.example.com, with nothing but letters, \
                 digits, dots and hyphens in its name."
            }
            Self::NotHttps => "It has to begin with https://.",
            Self::NotHttp => "It has to begin with https:// or http://.",
            Self::NotAName => {
                "It has to name its host by a name such as www.example.com, not by a number or by one word."
            }
            Self::Port => "It may not name a port: it is reached on the port https has.",
            Self::NotOutside(None) => NOT_OUTSIDE,
            Self::NotOutside(Some(setting)) => {
                return Cow::Owned(format!(
                    "{NOT_OUTSIDE} A server inside the site's own network is used only when whoever runs the site has \
                     allowed it in the site's settings ({setting})."
                ));
            }
        })
    }
}

const NOT_OUTSIDE: &str = "It can't be used: its name could not be looked up, or it does not lead to the internet. Check \
                           the spelling.";

impl std::fmt::Display for Refused {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.said())
    }
}

impl std::error::Error for Refused {}

/// The servers that whoever runs the site named as their own in a setting of a package's, and networks that aren't to be
/// asked though their addresses are in public space.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Own {
    setting: Option<&'static str>,
    servers: Vec<Server>,
    networks: Vec<IpNet>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Server {
    /// What it is asked by, where the setting says it.
    scheme: Option<String>,
    host: String,
    port: u16,
}

impl Own {
    /// No server at all, and no setting that could name one.
    #[must_use]
    pub const fn none() -> Self {
        Self {
            setting: None,
            servers: Vec::new(),
            networks: Vec::new(),
        }
    }

    /// The servers in `list`, which is what the environment has in `setting`, each by its host and its port with commas between
    /// them: `mail.corp:587, 127.0.0.1:1025, [::1]:25`. Any request to such a server at that port is let through.
    ///
    /// Read it once as the application starts too, and stop there with the words of the error: a server that isn't named as its
    /// owner thinks is found then, and not by the first person who needs it.
    ///
    /// # Errors
    ///
    /// Fails with a sentence that names the setting and the entry that can't be read.
    pub fn hosts(setting: &'static str, list: &str) -> Result<Self, String> {
        let servers = entries(list).map(|entry| {
            named(entry).ok_or_else(|| {
                format!(
                    "{setting} names `{entry}`, which isn't a server and its port. Name each like `mail.corp:587`, with \
                     commas between them"
                )
            })
        });

        Ok(Self {
            setting: Some(setting),
            servers: servers.collect::<Result<_, _>>()?,
            networks: Vec::new(),
        })
    }

    /// The services in `list` that are asked over HTTP, which is what the environment has in `setting`, each by its scheme, its
    /// host and its port: `http://minio:9000, https://s3.corp`. Such a service is asked by that scheme alone.
    ///
    /// Read it once as the application starts too, as [`hosts`](Self::hosts).
    ///
    /// # Errors
    ///
    /// As [`hosts`](Self::hosts).
    pub fn origins(setting: &'static str, list: &str) -> Result<Self, String> {
        let servers = entries(list).map(|entry| {
            origin(entry).ok_or_else(|| {
                format!(
                    "{setting} names `{entry}`, which is not a service's address. Name each as a scheme, a host and a port, \
                     such as `http://minio:9000`, with commas between them."
                )
            })
        });

        Ok(Self {
            setting: Some(setting),
            servers: servers.collect::<Result<_, _>>()?,
            networks: Vec::new(),
        })
    }

    /// With the networks in `list`, the environment's `setting`: `203.0.113.0/24, 2001:db8:1::/48`. Nothing in them is asked, but
    /// for a server that is named itself. `ADMIN_NETWORKS_INSIDE` says so for every package, beside a list of your own.
    ///
    /// # Errors
    ///
    /// As [`hosts`](Self::hosts).
    pub fn networks(mut self, setting: &str, list: &str) -> Result<Self, String> {
        for entry in entries(list) {
            let network = entry
                .parse::<IpNet>()
                .or_else(|_| entry.parse::<IpAddr>().map(IpNet::from))
                .map_err(|_| {
                    format!(
                        "{setting} names `{entry}`, which is neither an address nor a network. Name each like \
                         `203.0.113.0/24`, with commas between them."
                    )
                })?;
            self.networks.push(network);
        }

        Ok(self)
    }

    /// The networks alone. No sentence names the setting then: nobody can name a server there that would be taken.
    fn without_servers(self) -> Self {
        Self {
            networks: self.networks,
            ..Self::none()
        }
    }

    /// Whether the server `host` on `port` is one of them, for what is asked by `scheme` or not over HTTP at all.
    #[must_use]
    pub fn holds(&self, scheme: Option<&str>, host: &str, port: u16) -> bool {
        self.servers.iter().any(|server| {
            server.host == host
                && server.port == port
                && (server.scheme.is_none() || server.scheme.as_deref() == scheme)
        })
    }

    /// Whether one of them is called `host`, on whatever port: see [`at`](Self::at).
    fn names(&self, host: &str) -> bool {
        self.servers.iter().any(|server| server.host == host)
    }

    /// The list for a call to `host` on `port`, without that server where it was named for other ports only: a look-up is asked
    /// for a name and doesn't say what for.
    fn at(mut self, scheme: &str, host: &str, port: u16) -> Self {
        if !self.holds(Some(scheme), host, port) {
            self.servers.retain(|server| server.host != host);
        }

        self
    }
}

fn entries(list: &str) -> impl Iterator<Item = &str> {
    list.split(',').map(str::trim).filter(|entry| !entry.is_empty())
}

/// `mail.corp:587`, `127.0.0.1:1025` or `[::1]:1025` in its two parts.
fn named(entry: &str) -> Option<Server> {
    if let Ok(address) = entry.parse::<SocketAddr>() {
        return (address.port() != 0).then(|| Server {
            scheme: None,
            host: address.ip().to_string(),
            port: address.port(),
        });
    }
    let (host, port) = entry.rsplit_once(':')?;
    let host = host.to_ascii_lowercase();
    let port = port.parse::<u16>().ok().filter(|port| *port != 0)?;
    let is_name = host.len() <= 253 && host.split('.').all(is_label);

    is_name.then_some(Server {
        scheme: None,
        host,
        port,
    })
}

/// `http://minio:9000`, and nothing after it.
fn origin(entry: &str) -> Option<Server> {
    let read = Url::parse(entry).ok()?;
    let host = match read.host()? {
        Host::Domain(name) => name.to_owned(),
        Host::Ipv4(address) => address.to_string(),
        Host::Ipv6(_) => return None,
    };
    let is_one = matches!(read.scheme(), "http" | "https")
        && read.username().is_empty()
        && read.password().is_none()
        && matches!(read.path(), "" | "/")
        && read.query().is_none()
        && read.fragment().is_none();

    is_one.then_some(Server {
        scheme: Some(read.scheme().to_owned()),
        host,
        port: read.port_or_known_default()?,
    })
}

/// The networks in `list`, which whoever runs the site named for every package, or which entry can't be read.
pub(crate) fn networks_in(list: &str) -> Result<Vec<IpNet>, String> {
    Own::none()
        .networks("ADMIN_NETWORKS_INSIDE", list)
        .map(|own| own.networks)
}

/// The same of the site at work. They were read once already, when it started: an entry that can't be read stops it there.
fn networks_of_the_site() -> Vec<IpNet> {
    let settings = laravel::config();

    settings
        .get::<AdminConfig>()
        .and_then(|admin| networks_in(&admin.networks_inside).ok())
        .unwrap_or_default()
}

/// Whether `name` is a host's name on the public internet: at least two parts of small letters, digits and hyphens, the last of
/// which is no number. Where it leads is another matter: see [`addresses`].
#[must_use]
pub fn is_public_name(name: &str) -> bool {
    let labels: Vec<&str> = name.split('.').collect();

    name.len() <= 253
        && labels.len() >= 2
        && labels.iter().all(|label| is_label(label))
        && labels
            .last()
            .is_some_and(|last| last.bytes().any(|byte| byte.is_ascii_lowercase()))
}

/// Whether `label` is one part of a host's name, with a letter or a digit at each end.
fn is_label(label: &str) -> bool {
    !label.is_empty()
        && label.len() <= 63
        && !label.starts_with('-')
        && !label.ends_with('-')
        && label
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

/// The addresses of a server that somebody typed and that isn't asked over HTTP, such as a mail server: each one of the public
/// internet's and none of this machine's own; or, of a server of one's `own`, whatever it stands for. Connect to one of these
/// and look the name up no second time: it may lead elsewhere by then.
///
/// # Errors
///
/// Fails with [`Refused::NotAName`] for a number and one word, and with [`Refused::NotOutside`] when the name couldn't be looked
/// up in three seconds, stands for no address or for too many, or leads to where the site may not go.
///
/// # Panics
///
/// Outside the application's context.
pub async fn addresses(host: &str, port: u16, own: &Own) -> Result<Vec<SocketAddr>, Refused> {
    let is_own = own.holds(None, host, port);
    if !is_own && !is_public_name(host) {
        return Err(Refused::NotAName);
    }
    let mut rule = Outside::any().or(own.clone());
    rule.own.networks.extend(networks_of_the_site());

    rule.judged(host, is_own)
        .await
        .map(|found| at_port(found, port))
        .map_err(|_| Refused::NotOutside(own.setting))
}

fn at_port(found: Vec<IpAddr>, port: u16) -> Vec<SocketAddr> {
    found
        .into_iter()
        .map(|address| SocketAddr::new(address, port))
        .collect()
}

/// The client for a service whose address stands in your code. As that of an [`Address`] it follows no redirect, so that a key
/// goes to nobody but the service, and tries nothing a second time; a name is looked up once at a time for everybody who asks.
/// It goes where it is told, and by the proxy that the environment may name.
///
/// There is one for the whole program, and a connection it keeps goes on only while the runtime does that opened it. So two tests
/// that really ask the same service don't share it: give each a client of its own there.
#[must_use]
pub fn client() -> &'static Client {
    static CLIENT: LazyLock<Client> = LazyLock::new(|| to(Names::Known));

    &CLIENT
}

fn to(names: Names) -> Client {
    let names = Arc::new(names);

    Client::new()
        .connect_timeout(4.seconds())
        .configure_transport(move |transport| {
            transport
                .redirect(reqwest::redirect::Policy::none())
                .retry(reqwest::retry::never())
                .dns_resolver(Arc::clone(&names))
        })
}

/// What a name was found to stand for, once that is known.
type Told = watch::Receiver<Option<Vec<IpAddr>>>;

/// The look-ups that are under way, by the names.
///
/// The system's own look-up takes a thread and can't be ended, and a name server that doesn't answer holds it for half a
/// minute. So a name is looked up once at a time, and everybody who asks for it meanwhile waits for that one: a thousand
/// requests to one server take one thread.
static UNDER_WAY: LazyLock<Mutex<HashMap<String, Told>>> = LazyLock::new(Mutex::default);

/// The places for the names that strangers give.
static STRANGE: LazyLock<Arc<Semaphore>> = LazyLock::new(|| Arc::new(Semaphore::new(MOST_STRANGE)));

/// The addresses `host` stands for, or none when it couldn't be looked up in time. Of `places`, when there are any, one is held
/// for as long as the look-up takes.
async fn found(host: &str, places: Option<&Arc<Semaphore>>) -> Vec<IpAddr> {
    let answer = async {
        // A look-up ends without an answer when the runtime does that it began on, and that may be another than this
        // one: each test has its own. Whoever waited for it looks anew, once.
        for _ in 0..2 {
            let mut told = under_way(host, places)?;
            if let Ok(found) = told.wait_for(Option::is_some).await {
                return found.clone();
            }
        }

        None
    };

    tokio::time::timeout(LOOKUP, answer)
        .await
        .ok()
        .flatten()
        .unwrap_or_default()
}

/// The look-up of `host` that is under way, or one that begins now. `None` when there is no place for it.
fn under_way(host: &str, places: Option<&Arc<Semaphore>>) -> Option<Told> {
    let (looks, told) = {
        let mut under_way = UNDER_WAY.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(told) = under_way.get(host) {
            return Some(told.clone());
        }
        let place = match places {
            Some(places) => Some(Arc::clone(places).try_acquire_owned().ok()?),
            None => None,
        };

        LookUp::begin(host, place, &mut under_way)
    };
    // Not under the lock: a runtime that is ending drops it at once, and it takes itself out.
    tokio::spawn(async move {
        let found = tokio::net::lookup_host((&*looks.name, 0)).await;
        let found = found.map(|found| found.take(MOST_ADDRESSES + 1).map(|one| one.ip()).collect());
        let _ = looks.tell.send(Some(found.unwrap_or_default()));
    });

    Some(told)
}

/// A look-up under way. It takes itself out of the list when it ends in any way, one that never began too, and only
/// then do those hear of it who wait for it: the next one who asks looks anew.
struct LookUp {
    name: String,
    tell: watch::Sender<Option<Vec<IpAddr>>>,
    _place: Option<OwnedSemaphorePermit>,
}

impl LookUp {
    fn begin(host: &str, place: Option<OwnedSemaphorePermit>, under_way: &mut HashMap<String, Told>) -> (Self, Told) {
        let (tell, told) = watch::channel(None);
        under_way.insert(host.to_owned(), told.clone());
        let looks = Self {
            name: host.to_owned(),
            tell,
            _place: place,
        };

        (looks, told)
    }
}

impl Drop for LookUp {
    fn drop(&mut self) {
        UNDER_WAY
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.name);
    }
}

/// Looks names up for the HTTP client, each once at a time.
#[derive(Debug, Clone)]
enum Names {
    /// Those of services that a package's own code names.
    Known,
    /// Those that somebody typed or sent.
    Judged(Outside),
}

impl Resolve for Names {
    fn resolve(&self, name: Name) -> Resolving {
        let (names, host) = (self.clone(), name.as_str().to_ascii_lowercase());
        Box::pin(async move {
            let found = match names {
                Self::Known => match found(&host, None).await {
                    found if found.is_empty() => Err(NOT_FOUND),
                    found => Ok(found),
                },
                Self::Judged(rule) => rule.judged(&host, rule.own.names(&host)).await,
            };

            Ok(Box::new(at_port(found.map_err(std::io::Error::other)?, 0).into_iter()) as Addrs)
        })
    }
}

const NOT_FOUND: &str = "its name could not be looked up, or stands for too many addresses";
const INSIDE: &str = "its name leads to this server's own machine or network";

impl Outside {
    /// What `host` stands for, where that may be asked. Of a refusal the log says why, and nobody at the screen learns it.
    async fn judged(&self, host: &str, is_own: bool) -> Result<Vec<IpAddr>, &'static str> {
        let found = found(host, self.strangers.then_some(&*STRANGE)).await;
        let judged = self.judge(found, is_own, is_this_machine);
        if let Err(why) = judged {
            let setting = self.own.setting.filter(|_| why == INSIDE);
            tracing::warn!(
                host,
                may_be_named_in = setting,
                "Admin: an address was not asked: {why}"
            );
        }

        judged
    }

    /// What a name's addresses say of it: every one of them has to be public, unless the server is one's own. A name that stands
    /// for one public address and one inside is refused, since nobody chooses which is connected to. `is_ours` tells the
    /// addresses of this machine, a public one too.
    fn judge(
        &self,
        found: Vec<IpAddr>,
        is_own: bool,
        is_ours: impl Fn(IpAddr) -> bool,
    ) -> Result<Vec<IpAddr>, &'static str> {
        if found.is_empty() || found.len() > MOST_ADDRESSES {
            return Err(NOT_FOUND);
        }
        let is_outside = |address: IpAddr| {
            is_public(address)
                && !self.own.networks.iter().any(|network| network.contains(&address))
                && !(self.any && is_ours(address))
        };
        if !is_own && !found.iter().all(|address| is_outside(*address)) {
            return Err(INSIDE);
        }

        Ok(found)
    }
}

/// Whether `address` is one of this machine's own: then the system would call it from that very address. A machine can have a
/// public one, and what listens there for the machine alone would answer. To ask for it sends nothing.
fn is_this_machine(address: IpAddr) -> bool {
    let any: IpAddr = match address {
        IpAddr::V4(_) => Ipv4Addr::UNSPECIFIED.into(),
        IpAddr::V6(_) => Ipv6Addr::UNSPECIFIED.into(),
    };

    UdpSocket::bind((any, 0))
        .and_then(|socket| {
            // Any port will do, since nothing is sent to it.
            socket.connect((address, 9))?;
            socket.local_addr()
        })
        .is_ok_and(|from| from.ip() == address)
}

/// Whether `address` is one of the public internet's, by what is known to be public.
///
/// For IPv4 that is every address but the ranges set aside for something else: this network, private networks, shared address
/// space, loopback, link-local (where clouds hand a machine its credentials), the protocol and documentation ranges, the
/// relay of 6to4, benchmarking, multicast and what is reserved. For IPv6 it is the one range given out for the internet,
/// `2000::/3`, without what was set aside inside it: so an IPv4 address written as an IPv6 one, a unique local address, and a
/// translated one are not public whatever they hold.
///
/// Where a name leads is judged by [`addresses`], which knows the networks of the site's own as well.
#[must_use]
pub const fn is_public(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => public_v4(address),
        IpAddr::V6(address) => public_v6(address),
    }
}

const fn public_v4(address: Ipv4Addr) -> bool {
    let [a, b, c, d] = address.octets();
    let set_aside = a == 0
        || a == 10
        || (a == 100 && b >= 64 && b < 128)
        || a == 127
        || (a == 169 && b == 254)
        || (a == 172 && b >= 16 && b < 32)
        || (a == 192 && b == 0 && c == 0)
        || (a == 192 && b == 0 && c == 2)
        || (a == 192 && b == 88 && c == 99)
        || (a == 192 && b == 168)
        || (a == 198 && b >= 18 && b < 20)
        || (a == 198 && b == 51 && c == 100)
        || (a == 203 && b == 0 && c == 113)
        || a >= 224
        // An address in public space that a cloud answers a machine's own questions at.
        || (a == 168 && b == 63 && c == 129 && d == 16);

    !set_aside
}

const fn public_v6(address: Ipv6Addr) -> bool {
    let [first, second, ..] = address.segments();
    let given_out = first & 0xe000 == 0x2000;
    let set_aside = (first == 0x2001 && second < 0x0200)
        || (first == 0x2001 && second == 0x0db8)
        || first == 0x2002
        || (first == 0x3fff && second < 0x1000);

    given_out && !set_aside
}

/// Has every look-up of `name` find `to`, or wait for what the one it gives is told, until that one is dropped.
#[cfg(test)]
fn leads(name: &str, to: Option<&[&str]>) -> LookUp {
    let looks = LookUp::begin(name, None, &mut UNDER_WAY.lock().unwrap()).0;
    if let Some(to) = to {
        looks.tells(to);
    }

    looks
}

#[cfg(test)]
impl LookUp {
    fn tells(&self, found: &[&str]) {
        let found = found.iter().map(|address| address.parse().unwrap()).collect();
        self.tell.send(Some(found)).unwrap();
    }
}

#[cfg(test)]
mod tests {
    use std::future::poll_fn;
    use std::io::{Read, Write};
    use std::pin::Pin;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::task::Poll;

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;

    const SETTING: &str = "HOOKS_INSIDE";

    fn https() -> Outside {
        Outside::https()
    }

    fn any() -> Outside {
        Outside::any()
    }

    fn hosts(list: &str) -> Own {
        Own::hosts(SETTING, list).unwrap()
    }

    fn origins(list: &str) -> Own {
        Own::origins(SETTING, list).unwrap()
    }

    fn refused(rule: &Outside, typed: &str) -> Option<Refused> {
        rule.read(typed).err()
    }

    #[test]
    fn an_address_of_the_internet_is_read_into_its_parts() {
        for (typed, url, origin, path) in [
            (
                "https://www.example.com",
                "https://www.example.com/",
                "https://www.example.com",
                "/",
            ),
            (
                "HTTPS://WWW.Example.com:443/A?b=c#d",
                "https://www.example.com/A?b=c#d",
                "https://www.example.com",
                "/A",
            ),
            (
                "https://a-b.c-d.example/x_y/~z/1.0",
                "https://a-b.c-d.example/x_y/~z/1.0",
                "https://a-b.c-d.example",
                "/x_y/~z/1.0",
            ),
            (
                "https://bücher.example/",
                "https://xn--bcher-kva.example/",
                "https://xn--bcher-kva.example",
                "/",
            ),
        ] {
            for rule in [https(), any()] {
                let read = rule.read(typed).unwrap_or_else(|why| panic!("{typed}: {why:?}"));
                assert_eq!(
                    (read.url(), &*read.origin(), read.path()),
                    (url, origin, path),
                    "{typed}"
                );
                assert_eq!((read.port(), read.is_own()), (443, false), "{typed}");
            }
        }
        let read = any().read("http://feeds.example.com:8080/all").unwrap();
        assert_eq!((read.host(), read.port()), ("feeds.example.com", 8080));
        assert_eq!(read.origin(), "http://feeds.example.com:8080");
    }

    #[test]
    fn what_names_no_host_of_the_internet_is_refused() {
        for (typed, why, by_any) in [
            ("http://www.example.com", Refused::NotHttps, None),
            ("https://www.example.com:8443", Refused::Port, None),
            ("https://www.example.com:22/", Refused::Port, None),
            ("ftp://www.example.com", Refused::NotHttps, Some(Refused::NotHttp)),
            ("file:///etc/passwd", Refused::NotHttps, Some(Refused::NotHttp)),
            (
                "gopher://www.example.com:70/",
                Refused::NotHttps,
                Some(Refused::NotHttp),
            ),
            ("javascript:alert(1)", Refused::NotHttps, Some(Refused::NotHttp)),
            ("www.example.com", Refused::Unreadable, Some(Refused::Unreadable)),
            ("//www.example.com", Refused::Unreadable, Some(Refused::Unreadable)),
            ("https://", Refused::Unreadable, Some(Refused::Unreadable)),
            (
                "https://www example.com",
                Refused::Unreadable,
                Some(Refused::Unreadable),
            ),
            ("https://example.123", Refused::Unreadable, Some(Refused::Unreadable)),
            ("", Refused::Unreadable, Some(Refused::Unreadable)),
            // Every way to write a host by a number, as it is read.
            ("https://127.0.0.1", Refused::NotAName, Some(Refused::NotAName)),
            ("http://127.0.0.1:9972", Refused::NotAName, Some(Refused::NotAName)),
            (
                "https://169.254.169.254/latest",
                Refused::NotAName,
                Some(Refused::NotAName),
            ),
            ("https://8.8.8.8", Refused::NotAName, Some(Refused::NotAName)),
            ("https://2130706433", Refused::NotAName, Some(Refused::NotAName)),
            ("https://0x7f000001", Refused::NotAName, Some(Refused::NotAName)),
            ("https://0177.0.0.1", Refused::NotAName, Some(Refused::NotAName)),
            ("https://127.1", Refused::NotAName, Some(Refused::NotAName)),
            ("https://[::1]", Refused::NotAName, Some(Refused::NotAName)),
            (
                "https://[::ffff:169.254.169.254]",
                Refused::NotAName,
                Some(Refused::NotAName),
            ),
            ("https://[fd00:ec2::254]", Refused::NotAName, Some(Refused::NotAName)),
            (
                "https://www.example.com@127.0.0.1/",
                Refused::NotAName,
                Some(Refused::NotAName),
            ),
            // A name of one word is a name of the network the server is in.
            ("https://localhost", Refused::NotAName, Some(Refused::NotAName)),
            ("https://metadata", Refused::NotAName, Some(Refused::NotAName)),
            ("https://www.example.com.", Refused::NotAName, Some(Refused::NotAName)),
            (
                "https://my_site.example.com",
                Refused::NotAName,
                Some(Refused::NotAName),
            ),
            ("https://-a.example.com", Refused::NotAName, Some(Refused::NotAName)),
            ("https://a..example.com", Refused::NotAName, Some(Refused::NotAName)),
        ] {
            assert_eq!(refused(&https(), typed), Some(why), "{typed}");
            assert_eq!(refused(&any(), typed), by_any, "{typed} by any");
        }
    }

    #[test]
    fn a_host_is_named_by_a_name_of_the_internet() {
        for name in [
            "smtp.example.com",
            "a-b.c-d.example",
            "1.example",
            "xn--bcher-kva.example",
        ] {
            assert!(is_public_name(name), "{name}");
        }
        for name in [
            "",
            "localhost",
            "127.0.0.1",
            "2130706433",
            "0x7f.1",
            "[::1]",
            "smtp.example.com.",
            "Smtp.example.com",
            "smtp.example.com:25",
            "smtp.example.com/x",
            "a b.example.com",
            &format!("{}.example.com", "a".repeat(64)),
            &format!("{}example.com", "a.".repeat(122)),
        ] {
            assert!(!is_public_name(name), "{name}");
        }
    }

    #[test]
    fn a_server_of_ones_own_is_meant_at_its_port_and_at_no_other() {
        let own = hosts(" mail.corp:587, 127.0.0.1:1025,[::1]:25 , Mailpit:1025,");
        for (host, port) in [("mail.corp", 587), ("127.0.0.1", 1025), ("::1", 25), ("mailpit", 1025)] {
            assert!(
                own.holds(None, host, port) && own.holds(Some("http"), host, port),
                "{host}:{port}"
            );
        }
        for (host, port) in [
            ("mail.corp", 25),
            ("127.0.0.1", 6379),
            ("mail.corp.evil.test", 587),
            ("", 0),
        ] {
            assert!(!own.holds(None, host, port), "{host}:{port}");
        }
        assert_eq!(hosts("").servers, []);
        for wrong in [
            "mail.corp",
            "mail.corp:",
            "mail.corp:0",
            "mail.corp:99999",
            "*:25",
            "smtp://a:25",
            "a b:25",
        ] {
            let why = Own::hosts(SETTING, wrong).unwrap_err();
            assert!(why.contains(SETTING) && why.contains(wrong), "{wrong}: {why}");
        }

        for rule in [https(), any()] {
            let rule = rule.or(hosts("127.0.0.1:9971,[::1]:25,files:8080"));
            for typed in [
                "http://127.0.0.1:9971/x",
                "https://127.0.0.1:9971",
                "http://[::1]:25",
                "http://files:8080/a",
            ] {
                assert!(
                    rule.read(typed)
                        .unwrap_or_else(|why| panic!("{typed}: {why:?}"))
                        .is_own(),
                    "{typed}"
                );
            }
            for typed in [
                "http://127.0.0.1:9972",
                "http://127.0.0.1",
                "http://files",
                "http://[::1]",
                "http://files.example:8080",
            ] {
                assert!(!rule.read(typed).is_ok_and(|read| read.is_own()), "{typed}");
            }
        }
    }

    /// The rule for strangers' addresses beside `own`, in whatever order it is put together.
    fn strange(own: &Own) -> [Outside; 4] {
        [
            any().or(own.clone()).from_strangers(),
            any().from_strangers().or(own.clone()),
            https().or(own.clone()).from_strangers(),
            https().from_strangers().or(own.clone()),
        ]
    }

    #[test]
    fn an_address_from_strangers_reaches_no_server_of_ones_own() {
        for own in [
            hosts("127.0.0.1:9971,files:8080,files.example.com:8080"),
            origins("http://127.0.0.1:9971,http://files:8080,http://files.example.com:8080"),
        ] {
            for rule in strange(&own) {
                for typed in ["http://127.0.0.1:9971/x", "http://files:8080/a"] {
                    assert!(https().or(own.clone()).read(typed).unwrap().is_own(), "{typed}");
                    assert!(rule.read(typed).is_err(), "{typed}");
                }
                // By a name of the internet it is anybody's server: where the name leads is judged.
                assert!(
                    !rule
                        .read("http://files.example.com:8080/a")
                        .is_ok_and(|read| read.is_own())
                );
                let address = rule.read("https://www.example.com/a").unwrap();
                for other in ["http://127.0.0.1:9971/x", "http://files:8080/a"] {
                    assert!(!address.rule.may_go(&Url::parse(other).unwrap()), "{other}");
                }
            }
        }
    }

    #[test]
    fn a_network_that_was_closed_stays_closed_in_whatever_order_a_rule_is_put_together() {
        let networks = Own::none().networks(SETTING, "52.95.0.0/16").unwrap();
        let beside_servers = hosts("files:8080").networks(SETTING, "52.95.0.0/16").unwrap();
        for own in [networks, beside_servers] {
            let twice = [https(), any()].map(|rule| rule.or(own.clone()).or(hosts("files:8080")));
            for rule in strange(&own).into_iter().chain(twice) {
                assert_eq!(rule.judge(at(&["52.95.110.1"]), false, |_| false), Err(INSIDE));
                assert!(rule.judge(at(&["9.9.9.10"]), false, |_| false).is_ok());
            }
        }
    }

    #[test]
    fn of_two_lists_of_ones_own_servers_the_second_is_taken() {
        let rule = any().or(hosts("files:8080")).or(hosts("printer:631"));
        assert_eq!(refused(&rule, "http://files:8080/"), Some(Refused::NotAName));
        assert!(rule.read("http://printer:631/").unwrap().is_own());
    }

    /// A server of one's own at one port can have one for everybody beside it, by the same name.
    #[test]
    fn a_name_that_is_ones_own_at_another_port_is_asked_as_any_other() {
        let rule = https().or(hosts("files.example.com:8080"));
        let public = rule.read("https://files.example.com/a").unwrap();
        assert!(!public.is_own());
        assert!(public.rule.may_go(&public.url), "its client asks it");
        assert!(!public.rule.own.names(public.host()), "where its name leads is judged");
    }

    #[test]
    fn a_service_of_ones_own_is_meant_by_its_scheme_too() {
        let rule = https().or(origins(
            "http://127.0.0.1:9971, http://minio:9000,https://s3.corp.example",
        ));
        for typed in [
            "http://127.0.0.1:9971",
            "http://minio:9000/bucket",
            "https://s3.corp.example",
        ] {
            assert!(
                rule.read(typed)
                    .unwrap_or_else(|why| panic!("{typed}: {why:?}"))
                    .is_own(),
                "{typed}"
            );
        }
        for (typed, why) in [
            ("http://127.0.0.1:9972", Refused::NotAName),
            ("http://127.0.0.1", Refused::NotAName),
            ("https://127.0.0.1:9971", Refused::NotAName),
            ("http://minio:9001", Refused::NotHttps),
            ("http://minio.example.com:9000", Refused::NotHttps),
            ("http://s3.corp.example", Refused::NotHttps),
        ] {
            assert_eq!(refused(&rule, typed), Some(why), "{typed}");
        }
        assert!(!rule.own.holds(None, "minio", 9000), "it was named for http alone");
        for wrong in [
            "minio:9000",
            "http://minio:9000/path",
            "ftp://minio",
            "http://user@minio",
            "http://[::1]:9000",
            "*",
        ] {
            let why = Own::origins(SETTING, wrong).unwrap_err();
            assert!(why.contains(SETTING) && why.contains(wrong), "{wrong}: {why}");
        }
    }

    #[test]
    fn the_networks_of_ones_own_are_read_or_say_which_entry_is_wrong() {
        let own = Own::none()
            .networks(SETTING, "10.9.0.0/16, 203.0.113.7,2001:db8::/32,")
            .unwrap();
        assert_eq!(own.networks.len(), 3);
        for wrong in ["10.0.0.0/33", "everything", "10.0.0.0-10.0.0.9"] {
            let why = Own::none().networks(SETTING, wrong).unwrap_err();
            assert!(why.contains(SETTING) && why.contains(wrong), "{wrong}: {why}");
        }
    }

    #[test]
    fn only_addresses_of_the_public_internet_are_public() {
        for address in [
            "1.1.1.1",
            "8.8.8.8",
            "52.95.110.1",
            "100.63.255.255",
            "100.128.0.0",
            "172.15.255.255",
            "172.32.0.0",
            "192.0.1.1",
            "198.17.255.255",
            "198.20.0.0",
            "223.255.255.255",
            "2606:4700:4700::1111",
            "2a00:1450:4001:81b::200e",
            "2001:4860:4860::8888",
        ] {
            assert!(is_public(address.parse().unwrap()), "{address}");
        }
        for address in [
            "0.0.0.0",
            "0.1.2.3",
            "10.0.0.1",
            "10.255.255.255",
            "100.64.0.1",
            "100.100.100.200",
            "100.127.255.255",
            "127.0.0.1",
            "127.255.255.254",
            "169.254.169.254",
            "169.254.0.1",
            "172.16.0.1",
            "172.31.255.255",
            "192.0.0.192",
            "192.0.2.1",
            "192.88.99.1",
            "192.168.0.1",
            "198.18.0.1",
            "198.19.255.255",
            "198.51.100.1",
            "203.0.113.1",
            "224.0.0.1",
            "239.255.255.255",
            "240.0.0.1",
            "255.255.255.255",
            "168.63.129.16",
            "::",
            "::1",
            "::ffff:127.0.0.1",
            "::ffff:8.8.8.8",
            "::8.8.8.8",
            "64:ff9b::7f00:1",
            "64:ff9b:1::1",
            "100::1",
            "2001::1",
            "2001:0:4136:e378:8000:63bf:3fff:fdd2",
            "2001:2::1",
            "2001:10::1",
            "2001:20::1",
            "2001:db8::1",
            "2002:7f00:1::1",
            "2002:a9fe:a9fe::1",
            "3fff:0:1::1",
            "fc00::1",
            "fd00:ec2::254",
            "fe80::1",
            "fec0::1",
            "ff02::1",
            "4000::1",
            "1000::1",
            "e000::1",
        ] {
            assert!(!is_public(address.parse().unwrap()), "{address}");
        }
    }

    fn at(addresses: &[&str]) -> Vec<IpAddr> {
        addresses.iter().map(|address| address.parse().unwrap()).collect()
    }

    #[test]
    fn a_name_is_judged_by_every_address_it_stands_for() {
        let no_ours = |_| false;
        for rule in [https(), any(), any().from_strangers()] {
            let judged = |found: Vec<IpAddr>, is_own| rule.judge(found, is_own, no_ours);
            assert!(judged(at(&["1.1.1.1", "2606:4700:4700::1111"]), false).is_ok());
            for found in [
                at(&["127.0.0.1"]),
                at(&["::ffff:169.254.169.254"]),
                at(&["1.1.1.1", "10.0.0.5"]),
                at(&["10.0.0.5", "1.1.1.1"]),
                at(&["1.1.1.1", "::1"]),
            ] {
                assert_eq!(judged(found.clone(), false), Err(INSIDE), "{found:?}");
                assert_eq!(judged(found.clone(), true), Ok(found));
            }
            for found in [Vec::new(), at(&["1.1.1.1"; MOST_ADDRESSES + 1])] {
                assert_eq!(judged(found.clone(), false), Err(NOT_FOUND));
                assert_eq!(judged(found, true), Err(NOT_FOUND));
            }
        }
    }

    #[test]
    fn this_machine_has_a_public_address_that_is_asked_at_the_port_of_https_alone() {
        assert!(is_this_machine("127.0.0.1".parse().unwrap()));
        assert!(!is_this_machine("1.1.1.1".parse().unwrap()));
        let ours = |address: IpAddr| address == Ipv4Addr::new(1, 1, 1, 1);
        let judged = |rule: Outside, found: &[&str], is_own| rule.judge(at(found), is_own, ours).is_ok();
        assert!(judged(https(), &["1.1.1.1"], false));
        assert!(judged(any(), &["1.0.0.1"], false));
        assert!(!judged(any(), &["1.0.0.1", "1.1.1.1"], false));
        assert!(judged(any(), &["1.1.1.1"], true));
    }

    #[test]
    fn a_network_of_ones_own_is_inside_though_its_addresses_are_public() {
        let own = Own::none()
            .networks(SETTING, "52.95.0.0/16, 2a00:1450::/32, 9.9.9.9")
            .unwrap();
        for address in ["52.95.110.1", "2a00:1450:4001:81b::200e", "9.9.9.9"] {
            let found = || at(&[address]);
            assert!(https().judge(found(), false, |_| false).is_ok(), "{address}");
            assert_eq!(
                https().or(own.clone()).judge(found(), false, |_| false),
                Err(INSIDE),
                "{address}"
            );
            assert!(
                https().or(own.clone()).judge(found(), true, |_| false).is_ok(),
                "{address} is named itself"
            );
        }
        assert!(https().or(own).judge(at(&["9.9.9.10"]), false, |_| false).is_ok());
    }

    /// An application with the admin's settings, whose networks are `inside`.
    fn site(inside: &str) -> laravel::Application {
        laravel::Application::configure()
            .for_testing(env!("CARGO_MANIFEST_DIR"))
            .with_env("ADMIN_NETWORKS_INSIDE", inside)
            .with_config(|config, env| {
                config.discover(env!("CARGO_CRATE_NAME"), env);
            })
            .create()
    }

    /// A server on this machine that answers everything with `answer`, its port, and how many called it.
    async fn server(answer: &'static str) -> (u16, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let called = Arc::new(AtomicUsize::new(0));
        let calls = Arc::clone(&called);
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                calls.fetch_add(1, Ordering::SeqCst);
                let _ = stream.read(&mut [0; 4_096]).await;
                let _ = stream.write_all(answer.as_bytes()).await;
            }
        });

        (port, called)
    }

    const YES: &str = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok";

    /// The status that `address` answers with, if it answers.
    async fn asked(address: &Address) -> Option<u16> {
        let answer = address.client().get(address.url()).stream().await;

        answer.ok().map(|answer| answer.status().as_u16())
    }

    /// A name says one thing when a form is checked and another a moment later: what counts is where it leads when the
    /// connection is made.
    #[laravel::test]
    async fn a_name_that_leads_inside_by_the_time_it_is_asked_is_not_connected_to() -> laravel::Result<()> {
        let (port, called) = server(YES).await;
        site("")
            .scope(async || {
                let name = "moves.example.test";
                let told = leads(name, Some(&["1.1.1.1"]));
                let address = any().read(&format!("http://{name}:{port}/")).unwrap();
                assert_eq!(
                    address.addresses().await.unwrap(),
                    ["1.1.1.1".parse::<IpAddr>().map(|ip| SocketAddr::new(ip, port)).unwrap()]
                );
                told.tells(&["127.0.0.1"]);
                assert_eq!(asked(&address).await, None);
                assert_eq!(address.addresses().await, Err(Refused::NotOutside(None)));
                assert_eq!(called.load(Ordering::SeqCst), 0);

                let own = any().or(hosts(&format!("{name}:{port}")));
                assert_eq!(
                    asked(&own.read(&format!("http://{name}:{port}/")).unwrap()).await,
                    Some(200)
                );
                assert_eq!(called.load(Ordering::SeqCst), 1);

                Ok(())
            })
            .await
    }

    /// A proxy looks the name up itself, and nobody judged where it leads then.
    #[test]
    fn no_proxy_of_the_environment_is_asked() {
        // The environment is that of a whole program, so the test beside this one runs in another.
        let ran = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "outside::tests::with_a_proxy_that_nobody_answers_at",
                "--nocapture",
            ])
            .envs([
                (WITH_A_PROXY, "1"),
                ("HTTP_PROXY", "http://127.0.0.1:9"),
                ("NO_PROXY", ""),
            ])
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&ran.stdout);
        assert!(ran.status.success() && said.contains("1 passed"), "{said}");
    }

    const WITH_A_PROXY: &str = "OUTSIDE_TEST_WITH_A_PROXY";

    #[laravel::test]
    async fn with_a_proxy_that_nobody_answers_at() -> laravel::Result<()> {
        if std::env::var(WITH_A_PROXY).is_err() {
            return Ok(());
        }
        let (port, called) = server(YES).await;
        site("")
            .scope(async || {
                let there = format!("http://127.0.0.1:{port}/");
                let typed = any().or(hosts(&format!("127.0.0.1:{port}"))).read(&there).unwrap();
                assert_eq!(asked(&typed).await, Some(200));
                assert!(client().get(&there).stream().await.is_err(), "the proxy isn't there");
                assert_eq!(called.load(Ordering::SeqCst), 1);

                Ok(())
            })
            .await
    }

    /// One server of one's own has others beside it, which nobody named.
    #[laravel::test]
    async fn a_client_goes_to_no_address_that_may_not_be_asked() -> laravel::Result<()> {
        let ((named, asked_for), (other, called)) = (server(YES).await, server(YES).await);
        site("")
            .scope(async || {
                let name = "files.example.test";
                let _told = leads(name, Some(&["127.0.0.1"]));
                let rule = any().or(hosts(&format!("{name}:{named},127.0.0.1:{named}")));
                let address = rule.read(&format!("http://{name}:{named}/")).unwrap();
                assert_eq!(asked(&address).await, Some(200));
                for elsewhere in [
                    format!("http://{name}:{other}/"),
                    format!("http://127.0.0.1:{other}/"),
                    format!("http://localhost:{other}/"),
                    // As a parser reads a number, whichever way it is written.
                    format!("http://2130706433:{other}/"),
                    format!("http://0x7f.1:{other}/"),
                    format!("http://0177.0.0.1:{other}/"),
                    format!("http://[::1]:{other}/"),
                    format!("http://[::ffff:127.0.0.1]:{other}/"),
                    format!("http://[::ffff:7f00:1]:{other}/"),
                    format!("http://[64:ff9b::7f00:1]:{other}/"),
                ] {
                    assert!(address.client().get(&elsewhere).stream().await.is_err(), "{elsewhere}");
                    // By the rule, and not for want of a server there.
                    let url = Url::parse(&elsewhere).unwrap();
                    assert!(!address.rule_here().may_go(&url), "{elsewhere}");
                }
                // It is one's own at one port, and any other name at another.
                let elsewhere = rule.read(&format!("http://{name}:{other}/")).unwrap();
                assert!(!elsewhere.is_own());
                assert_eq!(asked(&elsewhere).await, None);
                assert_eq!(
                    (asked_for.load(Ordering::SeqCst), called.load(Ordering::SeqCst)),
                    (1, 0)
                );

                Ok(())
            })
            .await
    }

    /// For the test that makes more clients than are kept, and for the one whose client must stay meanwhile.
    static CLIENTS_COUNT: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    /// A package may read its list of servers from anywhere, another one for each of its customers.
    #[laravel::test]
    async fn a_client_is_kept_for_a_number_of_rules() -> laravel::Result<()> {
        let _alone = CLIENTS_COUNT.lock().await;
        site("")
            .scope(async || {
                for port in 1_u16..=300 {
                    let own = any().or(hosts(&format!("127.0.0.1:{port}")));
                    let _ = own.read(&format!("http://127.0.0.1:{port}/")).unwrap().client();
                }
                assert!(CLIENTS.lock().unwrap().len() <= MOST_CLIENTS);

                Ok(())
            })
            .await
    }

    #[laravel::test]
    async fn an_answer_that_leads_elsewhere_is_handed_back_and_not_followed() -> laravel::Result<()> {
        let (inside, called) = server(YES).await;
        let moved = format!(
            "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{inside}/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        let (port, _) = server(Box::leak(moved.into_boxed_str())).await;
        site("")
            .scope(async || {
                // The one it leads to could be asked: it isn't, for want of a question.
                let rule = any().or(hosts(&format!("127.0.0.1:{port},127.0.0.1:{inside}")));
                let address = rule.read(&format!("http://127.0.0.1:{port}/")).unwrap();
                assert_eq!(asked(&address).await, Some(302));
                assert_eq!(called.load(Ordering::SeqCst), 0);

                Ok(())
            })
            .await
    }

    /// What a stranger's address is refused with names no setting: no server that is named there would be taken for it.
    #[laravel::test]
    async fn an_address_from_strangers_that_leads_inside_is_refused_though_the_server_is_ones_own()
    -> laravel::Result<()> {
        let (port, called) = server(YES).await;
        let (files, office) = ("ours.example.test", "closed.example.test");
        let _inside = leads(files, Some(&["127.0.0.1"]));
        let _closed = leads(office, Some(&["52.95.110.1"]));
        let own = hosts(&format!("{files}:{port},127.0.0.1:{port}"))
            .networks(SETTING, "52.95.0.0/16")
            .unwrap();
        site("")
            .scope(async || {
                let there = format!("http://{files}:{port}/");
                let ours = any().or(own.clone()).read(&there).unwrap();
                assert_eq!(asked(&ours).await, Some(200), "the server is there");
                assert_eq!(called.swap(0, Ordering::SeqCst), 1);

                let number = format!("http://127.0.0.1:{port}/");
                for rule in [
                    any().or(own.clone()).from_strangers(),
                    any().from_strangers().or(own.clone()),
                ] {
                    let address = rule.read(&there).unwrap();
                    let why = address.addresses().await.unwrap_err();
                    assert_eq!(why, Refused::NotOutside(None));
                    assert!(!why.said().contains(SETTING), "{why}");
                    assert_eq!(asked(&address).await, None);
                    assert!(address.client().get(&number).send().await.is_err());

                    let closed = rule.read(&format!("https://{office}/")).unwrap();
                    assert_eq!(closed.addresses().await, Err(Refused::NotOutside(None)));
                }
                assert_eq!(called.load(Ordering::SeqCst), 0);

                Ok(())
            })
            .await
    }

    #[laravel::test]
    async fn the_networks_that_the_site_names_count_for_every_package() -> laravel::Result<()> {
        let name = "office.example.test";
        let _told = leads(name, Some(&["52.95.110.1"]));
        for (inside, is_taken) in [("", true), ("52.95.0.0/16", false)] {
            site(inside)
                .scope(async || {
                    let typed = https().read(&format!("https://{name}/")).unwrap();
                    assert_eq!(typed.addresses().await.is_ok(), is_taken, "{inside}");
                    assert_eq!(addresses(name, 25, &Own::none()).await.is_ok(), is_taken, "{inside}");

                    Ok::<_, laravel::Error>(())
                })
                .await?;
        }

        Ok(())
    }

    /// Whoever names no networks of their own has the rule of each address as its package made it, and nothing beside it.
    #[laravel::test]
    async fn a_site_that_names_no_networks_judges_by_the_rule_of_each_address_alone() -> laravel::Result<()> {
        let without_the_setting = laravel::Application::configure()
            .for_testing(env!("CARGO_MANIFEST_DIR"))
            .with_config(|config, env| {
                config.discover(env!("CARGO_CRATE_NAME"), env);
            })
            .create();
        for app in [without_the_setting, site(""), site(" , ")] {
            app.scope(async || {
                assert_eq!(networks_of_the_site(), []);
                let own = hosts("files:80").networks(SETTING, "9.9.9.0/24").unwrap();
                for rule in [https(), any(), any().from_strangers(), any().or(own)] {
                    let address = rule.read("https://www.example.com/").unwrap();
                    assert_eq!(address.rule_here(), address.rule);
                }

                Ok::<_, laravel::Error>(())
            })
            .await?;
        }

        Ok(())
    }

    /// Which names lead where inside is nobody's to learn from a form.
    #[laravel::test]
    async fn a_name_that_leads_inside_and_one_that_leads_nowhere_are_told_alike() -> laravel::Result<()> {
        let _inside = leads("inside.example.test", Some(&["10.0.0.5"]));
        let _nowhere = leads("nowhere.example.test", Some(&[]));
        site("")
            .scope(async || {
                for own in [Own::none(), hosts("files:80")] {
                    let said = async |name: &str| {
                        let typed = https().or(own.clone()).read(&format!("https://{name}/")).unwrap();
                        let why = typed.addresses().await.unwrap_err();
                        assert_eq!(addresses(name, 443, &own).await, Err(why));

                        why.said().into_owned()
                    };
                    let told = said("inside.example.test").await;
                    assert_eq!(told, said("nowhere.example.test").await);
                    assert_eq!(told.contains(SETTING), own.setting.is_some(), "{told}");
                }

                Ok::<_, laravel::Error>(())
            })
            .await?;

        Ok(())
    }

    #[laravel::test]
    async fn what_is_not_asked_over_http_is_connected_to_by_the_same_rules() -> laravel::Result<()> {
        site("")
            .scope(async || {
                for host in ["127.0.0.1", "localhost", "169.254.169.254", "::1", ""] {
                    assert_eq!(
                        addresses(host, 25, &Own::none()).await,
                        Err(Refused::NotAName),
                        "{host}"
                    );
                }
                let own = hosts("127.0.0.1:1025");
                assert_eq!(
                    addresses("127.0.0.1", 1025, &own).await,
                    Ok(vec!["127.0.0.1:1025".parse().unwrap()])
                );
                assert_eq!(addresses("127.0.0.1", 25, &own).await, Err(Refused::NotAName));

                Ok(())
            })
            .await
    }

    #[tokio::test(start_paused = true)]
    async fn a_name_that_never_answers_is_looked_up_once_and_nobody_waits_for_long() {
        let name = "slow.example.test";
        let looks = leads(name, None);
        let asks = || (0..500).map(|_| tokio::spawn(found(name, None))).collect::<Vec<_>>();
        let began = tokio::time::Instant::now();
        for one in asks() {
            assert!(one.await.unwrap().is_empty());
        }
        assert!(
            began.elapsed() < LOOKUP + Duration::from_secs(1),
            "{:?}",
            began.elapsed()
        );
        assert_eq!(UNDER_WAY.lock().unwrap().keys().filter(|one| *one == name).count(), 1);

        let asked = asks();
        tokio::task::yield_now().await;
        looks.tells(&["1.1.1.1"]);
        for one in asked {
            assert_eq!(one.await.unwrap(), at(&["1.1.1.1"]));
        }
        drop(looks);
        assert!(!UNDER_WAY.lock().unwrap().contains_key(name));
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    /// Asks for `host` and goes away before there is an answer.
    fn asks_and_ends(host: &str) -> tokio::runtime::Runtime {
        let first = runtime();
        let mut asked = Box::pin(found(host, None));
        first.block_on(async { assert!(is_waiting(asked.as_mut()).await) });

        first
    }

    async fn is_waiting(mut asked: Pin<&mut impl Future<Output = Vec<IpAddr>>>) -> bool {
        poll_fn(|context| Poll::Ready(asked.as_mut().poll(context).is_pending())).await
    }

    /// Each test of an application has a runtime of its own, and the look-ups under way are all of one program.
    #[test]
    fn who_waits_for_a_look_up_that_ended_with_its_runtime_looks_anew() {
        let host = "127.0.0.2";
        let first = asks_and_ends(host);
        let second = runtime();
        let mut asked = Box::pin(found(host, None));
        second.block_on(async { assert!(is_waiting(asked.as_mut()).await) });
        drop(first);

        assert_eq!(second.block_on(asked), [host.parse::<IpAddr>().unwrap()]);
    }

    /// A connection goes on only while the runtime does that it was opened on, and the clients are all of one program.
    #[test]
    fn a_connection_is_kept_for_the_runtime_that_opened_it_alone() {
        let _alone = CLIENTS_COUNT.blocking_lock();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let opened = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&opened);
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                count.fetch_add(1, Ordering::SeqCst);
                std::thread::spawn(move || {
                    while stream.read(&mut [0; 4_096]).is_ok_and(|read| read > 0) {
                        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
                    }
                });
            }
        });
        let ask_on = |runtime: &tokio::runtime::Runtime| -> laravel::Result<u16> {
            runtime.block_on(site("").scope(async || {
                let rule = any().or(hosts(&format!("127.0.0.1:{port}")));
                let address = rule.read(&format!("http://127.0.0.1:{port}/")).unwrap();
                let answer = address.client().get(address.url()).timeout(2.seconds()).await?;

                Ok(answer.status().as_u16())
            }))
        };
        let (first, second) = (runtime(), runtime());
        assert_eq!(ask_on(&first).unwrap(), 200);
        assert_eq!(ask_on(&first).unwrap(), 200);
        assert_eq!(opened.load(Ordering::SeqCst), 1, "it is kept");

        // The first one stands still now, and what it keeps with it.
        assert_eq!(ask_on(&second).unwrap(), 200);
        assert_eq!(opened.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_look_up_that_never_began_is_waited_for_by_nobody() {
        let host = "127.0.0.3";
        drop(asks_and_ends(host));

        assert_eq!(runtime().block_on(found(host, None)), [host.parse::<IpAddr>().unwrap()]);
    }

    /// An address in figures leads to itself, and nobody is asked for it.
    #[tokio::test]
    async fn names_that_strangers_give_have_a_few_places_that_nobody_else_needs() {
        let resolve = async |names: Names, host: &str| {
            let found = names.resolve(host.parse().unwrap()).await;
            found.map(|found| found.count()).map_err(|why| why.to_string())
        };
        let strange = || Names::Judged(any().from_strangers());
        // No other test looks these up: what one is told, all are who ask at the same moment.
        assert_eq!(resolve(strange(), "1.1.1.2").await, Ok(1));
        let places = u32::try_from(MOST_STRANGE).unwrap();
        let taken = Arc::clone(&STRANGE).acquire_many_owned(places).await.unwrap();
        assert_eq!(resolve(strange(), "1.1.1.2").await, Err(NOT_FOUND.to_owned()));
        assert_eq!(resolve(Names::Judged(any()), "1.1.1.2").await, Ok(1));
        assert_eq!(resolve(Names::Known, "1.1.1.2").await, Ok(1));
        drop(taken);
        assert_eq!(resolve(strange(), "1.1.1.2").await, Ok(1));
        assert_eq!(resolve(strange(), "127.0.0.8").await, Err(INSIDE.to_owned()));
        assert_eq!(
            resolve(Names::Known, "127.0.0.8").await,
            Ok(1),
            "a package's own code named it"
        );
    }
}
