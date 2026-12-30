//! Boxes on the Dashboard.
//!
//! A box is data, as a [`Section`](crate::Section) is: a title and a [`Card`]. The admin draws it. The page itself waits
//! for no box: it says which there are for this person, and the browser asks for all of them in one request, which
//! answers with each as soon as it is there. An application without a box has none of it: neither the address nor a byte
//! on the page.
//!
//! ```ignore
//! struct Unanswered;
//!
//! impl DashboardBox for Unanswered {
//!     fn id(&self) -> &str {
//!         "unanswered"
//!     }
//!
//!     fn title(&self) -> &str {
//!         "Unanswered letters"
//!     }
//!
//!     fn capability(&self) -> &str {
//!         "answer_letters"
//!     }
//!
//!     async fn show(&self, _: &Request) -> laravel::Result<Option<Card>> {
//!         let waiting = Letter::query().filter(Letter::answered.eq(false)).count().await?;
//!         let letters = CardItem::new(format!("{waiting} letters")).to("letters?view=waiting");
//!
//!         Ok(Some(Card::new().items([letters])))
//!     }
//! }
//!
//! // In a provider's `register`, or the application's `with_services`:
//! app.admin().dashboard(Unanswered);
//! ```

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};

use laravel::auth::Auth;
use laravel::db;
use laravel::http::Streamed;
use laravel::inertia::{self, Page, props};
use laravel::prelude::*;
use laravel::time::ToSpan;
use serde::Serialize;
use tokio::sync::{Semaphore, mpsc};
use tokio::task::JoinHandle;

use crate::access::{Access, Turns, authorize};
use crate::card::{HasCard, Press, Pressed, go_on, made, or_said};
use crate::http::settings;
use crate::registry::Admin;
use crate::resource::Invalid;
use crate::section::{Answer, Asks, Card};
use crate::sign_in::Pending;
use crate::user::AdminUser;

/// Where the boxes are asked for, under the admin, and `{AT}/{box}` where a button of one is. No list and no page is ever
/// there: the name of one has no dot (`is_slug`).
pub(crate) const AT: &str = "dashboard.boxes";

/// How many people of one database one box is asked for at a time, in one copy of the application, and for each of them
/// once. Whoever
/// comes after waits, within the same five seconds: so a box that is slow has this many connections to the database and
/// no more, however many people open the Dashboard, and whoever loads it again and again has one of them.
const AT_ONCE: usize = 2;

/// How long a box may go on once it was asked, in seconds, when nobody waits for it any more. A statement that is given up
/// goes on at the database, on its connection. Were its place free then, the next one would be asked beside it, and one
/// more with each time somebody loads the page.
const GOES_ON: i64 = 30;

/// A box a package adds to the Dashboard. Register it with [`Admin::dashboard`](crate::Admin::dashboard).
///
/// Boxes stand in the order they were added, for whoever holds their [`capability`](Self::capability).
pub trait DashboardBox: Send + Sync + 'static {
    /// The box's name in an address: lowercase letters, digits, `-` and `_`. No two boxes have one.
    fn id(&self) -> &str;

    /// The heading it stands under.
    fn title(&self) -> &str;

    /// The capability a person needs to have the box, and to press its buttons. For everyone who may enter the admin it
    /// is [`ACCESS_ADMIN`](crate::capability::ACCESS_ADMIN).
    fn capability(&self) -> &str;

    /// What the box shows this person now. `None` leaves it out: its place, with the title, is on the page until then, so
    /// a box that mostly has nothing to say does better to say so.
    ///
    /// It shows what is there for them and no more: what they may not open is not counted either.
    /// [`Access::of`](crate::Access::of)`(request)` says who they are and what else they hold. `request` is the browser's
    /// for the boxes, which it makes behind the page.
    ///
    /// It has five seconds, and runs beside the other boxes, for two people at a time and once for each. When it fails,
    /// panics or takes longer, a line in its place says so. Nothing else waits for it. Once asked it goes on for up to
    /// thirty seconds, also when nobody waits for it any more, and has its place until then.
    fn show(&self, request: &Request) -> impl Future<Output = laravel::Result<Option<Card>>> + Send;

    /// Whether the button `action` takes the person's password. Unless the box says otherwise it is asked for when it
    /// wasn't typed in the last fifteen minutes.
    fn asks(&self, action: &str) -> Asks {
        let _ = action;

        Asks::Lately
    }

    /// Does what a button of the box says. It has twenty seconds. After [`Answer::done`](crate::Answer::done) the box is
    /// asked again what it [shows](Self::show).
    ///
    /// By now the admin has seen that the person holds the box's capability, and that they typed their password where it is
    /// asked for. That was true when the request came, and what is sent is the box's to judge: the action may be one no card
    /// had. So right before something is changed, ask again: make the change inside
    /// [`Access::manage`](crate::Access::manage) or [`Access::made_within`](crate::Access::made_within), or look with
    /// [`Access::now`](crate::Access::now) and ask that one for the capability.
    fn press(&self, request: &Request, press: &Press) -> impl Future<Output = laravel::Result<Answer>> + Send {
        let _ = (request, press);

        async { Ok(Answer::refused(Invalid::form("There is nothing to do here."))) }
    }
}

/// A [`DashboardBox`] behind a pointer.
trait AnyBox: Send + Sync {
    fn id(&self) -> &str;
    fn title(&self) -> &str;
    fn capability(&self) -> &str;
    fn show<'a>(&'a self, request: &'a Request) -> Pending<'a, Option<Card>>;
    fn asks(&self, action: &str) -> Asks;
    fn press<'a>(&'a self, request: &'a Request, press: &'a Press) -> Pending<'a, Answer>;
}

impl<B: DashboardBox> AnyBox for B {
    fn id(&self) -> &str {
        DashboardBox::id(self)
    }

    fn title(&self) -> &str {
        DashboardBox::title(self)
    }

    fn capability(&self) -> &str {
        DashboardBox::capability(self)
    }

    fn show<'a>(&'a self, request: &'a Request) -> Pending<'a, Option<Card>> {
        Box::pin(DashboardBox::show(self, request))
    }

    fn asks(&self, action: &str) -> Asks {
        DashboardBox::asks(self, action)
    }

    fn press<'a>(&'a self, request: &'a Request, press: &'a Press) -> Pending<'a, Answer> {
        Box::pin(DashboardBox::press(self, request, press))
    }
}

/// A box, and the places of those it is asked for.
pub(crate) struct Kept {
    shows: Arc<dyn AnyBox>,
    /// A person's own requests for it, one after another.
    turns: Turns,
    /// The places at each database that the application runs requests under, by the connection's name.
    places: Mutex<HashMap<String, Arc<Semaphore>>>,
}

impl fmt::Debug for Kept {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_tuple("Kept").field(&self.id()).finish()
    }
}

impl Kept {
    pub(crate) fn new(shows: impl DashboardBox) -> Self {
        Self {
            shows: Arc::new(shows),
            turns: Turns::of_looks(),
            places: Mutex::default(),
        }
    }

    pub(crate) fn id(&self) -> &str {
        self.shows.id()
    }

    pub(crate) fn title(&self) -> &str {
        self.shows.title()
    }

    pub(crate) fn capability(&self) -> &str {
        self.shows.capability()
    }

    /// The places at the database that this runs under. Only a connection that the application is set up with has any.
    fn places(&self) -> laravel::Result<Arc<Semaphore>> {
        let connection = db::default_connection()?;
        let mut each = self.places.lock().unwrap_or_else(PoisonError::into_inner);
        let places = each
            .entry(connection.name().to_owned())
            .or_insert_with(|| Arc::new(Semaphore::new(AT_ONCE)));

        Ok(Arc::clone(places))
    }
}

/// A box as somebody's request asks it.
struct Asked {
    one: Arc<Kept>,
    access: Access,
    /// A box that goes on when nobody waits for it any more has the request until then.
    request: Arc<Request>,
}

impl HasCard for Asked {
    fn dashboard_box(&self) -> Option<&str> {
        Some(self.one.id())
    }

    fn card<'a>(&'a self, _: &'a Request, _: Option<&'a str>) -> Pending<'a, Option<Card>> {
        Box::pin(async move {
            // Their own turn first, so that nobody has more than one of the places.
            let turn = self.one.turns.take_one_of(1, self.access.user_id()).await?;
            let place = self.one.places()?.acquire_owned().await?;
            let (shows, request) = (Arc::clone(&self.one.shows), Arc::clone(&self.request));
            // Whoever waited for the place and left is gone by now. From here on it goes on by itself, and has the place.
            // When it panics, the task has ended with an error like any other.
            let shown = laravel::task::spawn(async move {
                let _has = (turn, place);

                laravel::task::timeout(GOES_ON.seconds(), shows.show(&request)).await
            });

            shown.await??
        })
    }

    fn press_asks(&self, action: &str) -> Asks {
        self.one.shows.asks(action)
    }

    fn press<'a>(&'a self, request: &'a Request, press: &'a Press) -> Pending<'a, Answer> {
        self.one.shows.press(request, press)
    }
}

/// What the page is told of its boxes, for the file that draws them.
#[derive(Serialize)]
struct Shown {
    /// The file.
    src: String,
    /// Where they are asked for, and `{at}/{box}` where a button of one is.
    at: String,
    boxes: Vec<Place>,
}

/// Where a box will stand.
#[derive(Serialize)]
struct Place {
    id: String,
    title: String,
}

/// The boxes this person has.
async fn boxes_for(access: &Access) -> laravel::Result<Vec<Arc<Kept>>> {
    let mut theirs = Vec::new();
    for one in laravel::resolve::<Admin>().await?.boxes().all() {
        if access.can(one.capability()).await? {
            theirs.push(one);
        }
    }

    Ok(theirs)
}

/// `GET {admin}`: the Dashboard, with a place for each box the person has.
pub async fn show(request: Request) -> laravel::Result<Page> {
    let Some(access) = Access::of(&request) else {
        laravel::abort!(403);
    };
    let boxes: Vec<Place> = boxes_for(&access)
        .await?
        .iter()
        .map(|one| Place {
            id: one.id().to_owned(),
            title: one.title().to_owned(),
        })
        .collect();
    if boxes.is_empty() {
        return Ok(crate::http::dashboard().await);
    }
    let shown = Shown {
        src: crate::code::panels(),
        at: settings().url(AT),
        boxes,
    };

    Ok(inertia::render("Dashboard", props! { boxes => shown }))
}

/// A box as it is answered: a line of its own.
#[derive(Serialize)]
struct Line<'a> {
    id: &'a str,
    /// `None` for a box with nothing to show, and `Some(None)` for one that couldn't say.
    #[serde(skip_serializing_if = "Option::is_none")]
    card: Option<Option<Card>>,
}

/// Whoever waits for the boxes. When they have left, no box is asked for them that wasn't asked yet.
struct Waits(Vec<JoinHandle<()>>);

impl Drop for Waits {
    fn drop(&mut self) {
        for one in &self.0 {
            one.abort();
        }
    }
}

/// `GET {admin}/dashboard.boxes`: what each box shows, a line of JSON for each, as soon as it is there.
///
/// Each is asked in a task of its own, so that one which waits keeps none of the others waiting.
pub async fn boxes(request: Request) -> laravel::Result<Response> {
    let Some(access) = Access::of(&request) else {
        laravel::abort!(403);
    };
    let theirs = boxes_for(&access).await?;
    let request = Arc::new(request);
    let (says, mut said) = mpsc::unbounded_channel();
    let waits = Waits(
        theirs
            .into_iter()
            .map(|one| {
                let (access, request, says) = (access.clone(), Arc::clone(&request), says.clone());

                laravel::task::spawn(async move {
                    let asked = Asked {
                        one,
                        access,
                        request: Arc::clone(&request),
                    };
                    let card = match or_said(&asked, made(&asked, &request, None).await) {
                        Some(None) => None,
                        Some(Some(card)) => Some(Some(card)),
                        None => Some(None),
                    };
                    // Nobody is there any more when it can't be said.
                    let id = asked.one.id();
                    let _ = says.send(serde_json::to_string(&Line { id, card }));
                })
            })
            .collect(),
    );
    drop(says);
    let lines = Streamed::channel(async move |sender| {
        let _waits = waits;
        while let Some(line) = said.recv().await {
            sender.send(format!("{}\n", line?)).await?;
        }

        Ok(())
    });

    Ok(lines.content_type("application/x-ndjson").into_response())
}

/// `POST {admin}/dashboard.boxes/{box}`: a button of a box.
pub async fn press<U: AdminUser>(
    auth: Auth<U>,
    Params(id): Params<String>,
    request: Request,
) -> laravel::Result<Response> {
    let boxes = laravel::resolve::<Admin>().await?.boxes().all();
    let Some(one) = boxes.into_iter().find(|known| known.id() == id) else {
        laravel::abort!(404);
    };
    let access = authorize(&request, one.capability()).await?;
    let sent = request.parse::<Pressed>()?;
    let request = Arc::new(request);
    let asked = Asked {
        one,
        access: access.clone(),
        request: Arc::clone(&request),
    };

    go_on(&auth, &asked, &access, &request, None, sent).await
}
