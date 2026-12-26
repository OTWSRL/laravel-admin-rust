//! A card on a resource's own screens: under a record's form, on the page of a record that is
//! looked at and not changed, or under the list.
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
    ACT_TAKES, Card, Leaves, SHOW_TAKES, Told, acts_until, password, refused, standing, told, undrawn, values,
};
use crate::user::AdminUser;

/// What a button of a [`Resource::card`](crate::Resource::card) was pressed with.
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
    /// The record whose card it was, or `None` for the card under the list. It comes from the
    /// address: nothing is known about it but its length.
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
    /// and tabs. What it says is the resource's to judge: nothing ties it to the card that was
    /// drawn.
    #[must_use]
    pub fn value(&self, key: &str) -> &str {
        self.values.get(key).map_or("", String::as_str)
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

/// `card` as it can be drawn, or `None` with the reason in the log.
fn drawable(resource: &dyn AnyResource, card: Card) -> Option<Card> {
    let Some(field) = undrawn(&card) else {
        return Some(card);
    };
    tracing::error!(
        resource = resource.slug(),
        "Admin: a resource's card has the field `{}`, of a kind a card doesn't draw, and the page is answered without it",
        field.key
    );

    None
}

/// What `resource` shows, or `None` with its reason in the log.
async fn card_of(resource: &dyn AnyResource, request: &Request, id: Option<&str>) -> Option<Option<Card>> {
    match laravel::task::timeout(SHOW_TAKES.seconds(), standing(|| resource.card(request, id))).await {
        Ok(Ok(None)) => Some(None),
        Ok(Ok(Some(card))) => drawable(resource, card).map(Some),
        Ok(Err(error)) => {
            tracing::error!(
                resource = resource.slug(),
                error = format!("{error:#}"),
                "Admin: a resource failed when it was asked for its card, and the page is answered without it"
            );
            None
        }
        Err(_) => {
            tracing::error!(
                resource = resource.slug(),
                "Admin: a resource didn't say in {SHOW_TAKES} seconds what its card shows, and the page is answered \
                 without it"
            );
            None
        }
    }
}

/// The card under the form of the record `id`, or under the list. `None` when there is none.
pub(crate) async fn under(resource: &dyn AnyResource, request: &Request, id: Option<&str>) -> Option<Shown> {
    let card = match card_of(resource, request, id).await {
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

    Shown {
        src: crate::code::panels(),
        to: address(resource.slug(), id),
        sections: [Drawn {
            id: "card",
            label,
            card,
        }],
        back: None,
    }
}

/// `GET {admin}/{resource}/{id}/card`: the page of a record that is looked at and not changed.
pub async fn show(Params((slug, id)): Params<(String, String)>, request: Request) -> laravel::Result<Page> {
    let resource = resource(&request, &slug).await?;
    authorize(&request, resource.capability(Action::List)).await?;
    if !resource.viewable() || !bounded(&id) {
        laravel::abort!(404);
    }
    let card = match card_of(&*resource, &request, Some(&id)).await {
        Some(None) => laravel::abort!(404),
        Some(Some(card)) => Some(card),
        None => None,
    };
    let mut options = shown(&*resource, Some(&id), card);
    options.back = Some(Back {
        href: settings().url(&slug),
        label: format!("Back to {}", resource.label()),
    });

    Ok(inertia::render(
        "Panel",
        props! {
            src => options.src.clone(),
            draw => "sections",
            title => capitalised(resource.noun().0),
            options => options,
        },
    ))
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
    let action = sent.action.unwrap_or_default();
    if !is_key(&action) {
        laravel::abort!(404);
    }
    if !access.can(resource.capability(Action::Bulk(&action))).await? {
        laravel::abort!(403);
    }
    confirm::for_managers(resource, request).await?;
    access.answers_within(PAGE_TIME);
    let values = match values(sent.values.unwrap_or_default(), sent.secrets.unwrap_or_default()) {
        Ok(values) => values,
        Err(invalid) => return Ok(refused(&invalid)),
    };
    if let Some(wanted) = password(auth, request, resource.press_asks(&action), sent.password).await? {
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
    let (answered, typed) = confirm::saying(Box::pin(answered(resource, request, &press))).await;
    let (status, answered) = answered?;

    Ok(told(status, Told { typed, ..answered }))
}

/// What `press` comes to.
async fn answered(resource: &dyn AnyResource, request: &Request, press: &Press) -> laravel::Result<(u16, Told)> {
    let pressed = laravel::task::timeout(ACT_TAKES.seconds(), resource.press(request, press)).await?;
    let answer = match contained(pressed)? {
        Ok(answer) => answer,
        Err(invalid) => return Ok((422, Told::wrong(&invalid))),
    };
    if let Some(invalid) = &answer.invalid {
        return Ok((422, Told::wrong(invalid)));
    }
    let leave = match answer.leaves {
        Leaves::Nowhere => None,
        Leaves::ToTheList => Some(settings().url(resource.slug())),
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
        Some(card) => drawable(resource, card),
        // As it is now. A record with nothing left to show leaves an empty place.
        None => card_of(resource, request, press.id())
            .await
            .map(Option::unwrap_or_default),
    };

    let shown = Told {
        notice: answer.notice,
        card,
        ..Told::default()
    };

    Ok((200, shown))
}
