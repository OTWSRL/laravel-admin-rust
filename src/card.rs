//! A card on a resource's own screens: under a record's form, on the page of a record that is
//! looked at and not changed, or under the list. And the card that a package's own page is made
//! of ([`page`](crate::page)).
//!
//! It is the [`Card`] a [`Section`](crate::Section) shows of a person, drawn by the same file and
//! pressed the same way. A resource says what is on it in [`Resource::card`](crate::Resource::card)
//! and does what a button says in [`Resource::press`](crate::Resource::press).

use std::collections::BTreeMap;
use std::fmt;

use laravel::auth::Auth;
use laravel::inertia::{self, Page, props};
use laravel::prelude::*;
use laravel::time::ToSpan;
use serde::Serialize;

use crate::access::{Access, authorize};
use crate::confirm;
use crate::form::{bounded, capitalised, contained, record_path};
use crate::http::{NOTICE, PAGE_TIME, settings};
use crate::list::resource;
use crate::resource::{Action, AnyResource, is_key};
use crate::section::{
    ACT_TAKES, Answer, Asks, Card, Leaves, SHOW_TAKES, Told, acts_until, password, refused, standing, told, undrawn,
    unlinked, values,
};
use crate::sign_in::Pending;
use crate::user::AdminUser;

/// What a button of a [`Resource::card`](crate::Resource::card), of an [`AdminPage`](crate::AdminPage)
/// or of a [`DashboardBox`](crate::DashboardBox) was pressed with.
pub struct Press {
    id: Option<String>,
    action: String,
    values: BTreeMap<String, String>,
}

/// The action and the record, and none of what was typed.
impl fmt::Debug for Press {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Press")
            .field("id", &self.id)
            .field("action", &self.action)
            .finish_non_exhaustive()
    }
}

impl Press {
    /// The record whose card it was, or `None` for the card under the list, for a page's and for a
    /// [box on the Dashboard](crate::DashboardBox). It comes from the address: nothing is known
    /// about it but its length.
    #[must_use]
    pub fn id(&self) -> Option<&str> {
        self.id.as_deref()
    }

    /// The button's action. It comes from the browser, and may be one no card had.
    #[must_use]
    pub fn action(&self) -> &str {
        &self.action
    }

    /// What the field or the button brought under `key`, and the empty text for what it didn't.
    /// It is a thousand characters at most and holds no control character but the ends of lines
    /// and tabs. What it says is the resource's or the page's to judge: nothing ties it to the
    /// card that was drawn.
    #[must_use]
    pub fn value(&self, key: &str) -> &str {
        self.values.get(key).map_or("", String::as_str)
    }

    /// Whether the button brought a field `key`, also an empty one.
    pub(crate) fn brings(&self, key: &str) -> bool {
        self.values.contains_key(key)
    }
}

/// What has a card: a resource, a package's own page, or a box on the Dashboard.
pub(crate) trait HasCard: Send + Sync {
    /// Its name where it is a resource, where it is a page, and where it is a box, for the log.
    fn resource(&self) -> Option<&str> {
        None
    }
    fn page(&self) -> Option<&str> {
        None
    }
    fn dashboard_box(&self) -> Option<&str> {
        None
    }

    fn card<'a>(&'a self, request: &'a Request, id: Option<&'a str>) -> Pending<'a, Option<Card>>;
    fn press_asks(&self, action: &str) -> Asks;
    fn press<'a>(&'a self, request: &'a Request, press: &'a Press) -> Pending<'a, Answer>;

    /// The list that [`Answer::to_list`] leaves for, where there is one.
    fn list(&self) -> Option<String> {
        None
    }
}

impl HasCard for dyn AnyResource + '_ {
    fn resource(&self) -> Option<&str> {
        Some(self.slug())
    }

    fn card<'a>(&'a self, request: &'a Request, id: Option<&'a str>) -> Pending<'a, Option<Card>> {
        AnyResource::card(self, request, id)
    }

    fn press_asks(&self, action: &str) -> Asks {
        AnyResource::press_asks(self, action)
    }

    fn press<'a>(&'a self, request: &'a Request, press: &'a Press) -> Pending<'a, Answer> {
        AnyResource::press(self, request, press)
    }

    fn list(&self) -> Option<String> {
        Some(settings().url(self.slug()))
    }
}

/// What a page is told of its card, for the file that draws it: a section of its own, without a
/// heading, whose buttons are all asked for at one address.
#[derive(Serialize)]
pub(crate) struct Shown {
    /// The file.
    src: String,
    /// Where its buttons are asked for.
    to: String,
    sections: [Drawn; 1],
    /// The list, on a page that has nothing else on it.
    #[serde(skip_serializing_if = "Option::is_none")]
    back: Option<Back>,
}

impl Shown {
    /// `card`, whose buttons are asked for at `to`, with `label` in place of a heading.
    pub(crate) fn new(to: String, label: String, card: Option<Card>) -> Self {
        Self {
            src: crate::code::panels(),
            to,
            sections: [Drawn {
                id: "card",
                label,
                card,
            }],
            back: None,
        }
    }

    /// A page with this and nothing else on it, under the heading `title`.
    pub(crate) fn page(self, title: String) -> Page {
        inertia::render(
            "Panel",
            props! {
                src => self.src.clone(),
                draw => "sections",
                title => title,
                options => self,
            },
        )
    }
}

#[derive(Serialize)]
struct Drawn {
    id: &'static str,
    /// What is read out in place of the heading it has none of.
    label: String,
    /// `None` for a card that couldn't be made.
    card: Option<Card>,
}

#[derive(Serialize)]
struct Back {
    href: String,
    label: String,
}

/// The address of a resource's card: of the one under its list, or of a record's.
fn address(slug: &str, id: Option<&str>) -> String {
    match id {
        Some(id) => settings().url(&format!("{}/card", record_path(slug, id))),
        None => settings().url(&format!("{slug}/card")),
    }
}

/// `card` as it can be drawn, or why it can't be. The log names whose it is when an item on it has no link.
fn drawable<C: HasCard + ?Sized>(of: &C, card: Card) -> laravel::Result<Card> {
    for why in unlinked(&card) {
        tracing::warn!(
            resource = of.resource(),
            page = of.page(),
            dashboard_box = of.dashboard_box(),
            why,
            "Admin: an item of a card is shown without its link"
        );
    }
    let Some(field) = undrawn(&card) else {
        return Ok(card);
    };

    Err(laravel::Error::msg(format!(
        "it has the field `{}`, of a kind a card doesn't draw",
        field.key
    )))
}

/// What is on the card, or why there is none.
pub(crate) async fn made<C: HasCard + ?Sized>(
    of: &C,
    request: &Request,
    id: Option<&str>,
) -> laravel::Result<Option<Card>> {
    match laravel::task::timeout(SHOW_TAKES.seconds(), standing(|| of.card(request, id))).await {
        Ok(card) => card?.map(|card| drawable(of, card)).transpose(),
        Err(_) => Err(laravel::Error::msg(format!(
            "it didn't say in {SHOW_TAKES} seconds what is on it"
        ))),
    }
}

/// What was `made`, or `None` with the reason in the log.
pub(crate) fn or_said<C: HasCard + ?Sized, T>(of: &C, made: laravel::Result<T>) -> Option<T> {
    made.inspect_err(|error| {
        tracing::error!(
            resource = of.resource(),
            page = of.page(),
            dashboard_box = of.dashboard_box(),
            error = format!("{error:#}"),
            "Admin: a card couldn't be made, and the page is answered without it"
        );
    })
    .ok()
}

/// The card under the form of the record `id`, or under the list. `None` when there is none.
pub(crate) async fn under(resource: &dyn AnyResource, request: &Request, id: Option<&str>) -> Option<Shown> {
    let card = match or_said(resource, made(resource, request, id).await) {
        Some(None) => return None,
        Some(Some(card)) => Some(card),
        None => None,
    };

    Some(shown(resource, id, card))
}

fn shown(resource: &dyn AnyResource, id: Option<&str>, card: Option<Card>) -> Shown {
    let label = match id {
        Some(_) => capitalised(resource.noun().0),
        None => resource.label().to_owned(),
    };

    Shown::new(address(resource.slug(), id), label, card)
}

/// `GET {admin}/{resource}/{id}/card`: the page of a record that is looked at and not changed.
pub async fn show(Params((slug, id)): Params<(String, String)>, request: Request) -> laravel::Result<Page> {
    let resource = resource(&request, &slug).await?;
    authorize(&request, resource.capability(Action::List)).await?;
    if !resource.viewable() || !bounded(&id) {
        laravel::abort!(404);
    }
    let card = match or_said(&*resource, made(&*resource, &request, Some(&id)).await) {
        Some(None) => laravel::abort!(404),
        Some(Some(card)) => Some(card),
        None => None,
    };
    let mut options = shown(&*resource, Some(&id), card);
    options.back = Some(Back {
        href: settings().url(&slug),
        label: format!("Back to {}", resource.label()),
    });

    Ok(options.page(capitalised(resource.noun().0)))
}

/// What a pressed button sends.
#[laravel::input]
pub struct Pressed {
    action: Option<String>,
    values: Option<BTreeMap<String, Option<String>>>,
    /// What password fields hold, each as a JSON string: the framework trims a plain one.
    secrets: Option<BTreeMap<String, Option<String>>>,
    /// The person's own password, as a JSON string, when it was asked for.
    password: Option<String>,
}

/// `POST {admin}/{resource}/card`: a button of the card under a list.
pub async fn press_on_list<U: AdminUser>(
    auth: Auth<U>,
    Params(slug): Params<String>,
    request: Request,
) -> laravel::Result<Response> {
    let resource = resource(&request, &slug).await?;
    let access = authorize(&request, resource.capability(Action::List)).await?;

    press(&auth, &*resource, &access, &request, None).await
}

/// `POST {admin}/{resource}/{id}/card`: a button of the card of one record.
pub async fn press_on_record<U: AdminUser>(
    auth: Auth<U>,
    Params((slug, id)): Params<(String, String)>,
    request: Request,
) -> laravel::Result<Response> {
    let resource = resource(&request, &slug).await?;
    let Some(access) = Access::of(&request) else {
        laravel::abort!(403);
    };
    // The card is on the record's form or on its page, so it is for whoever may open either.
    let opens = resource.editable() && access.can(resource.capability(Action::Edit)).await?
        || resource.viewable() && access.can(resource.capability(Action::List)).await?;
    if !opens {
        laravel::abort!(403);
    }
    if !bounded(&id) {
        laravel::abort!(404);
    }

    press(&auth, &*resource, &access, &request, Some(id)).await
}

async fn press<U: AdminUser>(
    auth: &Auth<U>,
    resource: &dyn AnyResource,
    access: &Access,
    request: &Request,
    id: Option<String>,
) -> laravel::Result<Response> {
    let sent = request.parse::<Pressed>()?;
    let action = sent.action()?;
    if !access.can(resource.capability(Action::Bulk(action))).await? {
        laravel::abort!(403);
    }
    confirm::for_managers(resource, request).await?;

    go_on(auth, resource, access, request, id, sent).await
}

impl Pressed {
    /// The button's name.
    fn action(&self) -> laravel::Result<&str> {
        match self.action.as_deref() {
            Some(action) if is_key(action) => Ok(action),
            _ => laravel::abort!(404),
        }
    }
}

/// Presses a button for somebody who may: with their password, where it is asked for.
pub(crate) async fn go_on<U: AdminUser, C: HasCard + ?Sized>(
    auth: &Auth<U>,
    of: &C,
    access: &Access,
    request: &Request,
    id: Option<String>,
    sent: Pressed,
) -> laravel::Result<Response> {
    let action = sent.action()?.to_owned();
    access.answers_within(PAGE_TIME);
    let values = match values(sent.values.unwrap_or_default(), sent.secrets.unwrap_or_default()) {
        Ok(values) => values,
        Err(invalid) => return Ok(refused(&invalid)),
    };
    if let Some(wanted) = password(auth, request, of.press_asks(&action), sent.password).await? {
        return Ok(told(
            422,
            Told {
                password: Some(wanted),
                ..Told::default()
            },
        ));
    }
    let press = Press { id, action, values };
    access.answers_by(acts_until());
    let (answered, typed) = confirm::saying(Box::pin(answered(of, request, &press))).await;
    let (status, answered) = answered?;

    Ok(told(status, Told { typed, ..answered }))
}

/// What `press` comes to.
async fn answered<C: HasCard + ?Sized>(of: &C, request: &Request, press: &Press) -> laravel::Result<(u16, Told)> {
    let pressed = laravel::task::timeout(ACT_TAKES.seconds(), of.press(request, press)).await?;
    let answer = match contained(pressed)? {
        Ok(answer) => answer,
        Err(invalid) => return Ok((422, Told::wrong(&invalid))),
    };
    if let Some(invalid) = &answer.invalid {
        return Ok((422, Told::wrong(invalid)));
    }
    let leave = match answer.leaves {
        Leaves::Nowhere => None,
        Leaves::ToTheList => of.list(),
        // The card may be on the record's form or on its page. No address is that of the page itself.
        Leaves::ToItself => Some(String::new()),
    };
    if leave.is_some() {
        if let Some(notice) = answer.notice {
            request.session()?.flash(NOTICE, notice);
        }

        let there = Told {
            leave,
            ..Told::default()
        };

        return Ok((200, there));
    }
    let card = match answer.card {
        Some(card) => or_said(of, drawable(of, card)),
        // As it is now. A record with nothing left to show leaves an empty place.
        None => or_said(of, made(of, request, press.id()).await).map(Option::unwrap_or_default),
    };

    let shown = Told {
        notice: answer.notice,
        card,
        ..Told::default()
    };

    Ok((200, shown))
}
