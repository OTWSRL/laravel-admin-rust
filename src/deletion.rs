//! The page that asks once more before people are deleted: who they are, what is theirs, and who gets it.

use std::collections::BTreeSet;
use std::marker::PhantomData;

use laravel::auth::Auth;
use laravel::http::middleware::Timeout;
use laravel::inertia::Page;
use laravel::prelude::*;
use laravel::routing::Router;

use crate::access::{Access, authorize, look_in_turn};
use crate::belongings::{Gives, theirs};
use crate::capability::DELETE_USERS;
use crate::card::{HasCard, Press, Pressed, Shown, go_on, made, or_said};
use crate::http::{PAGE_TIME, SMALL_FORM, settings};
use crate::registry::Admin;
use crate::resource::{Field, Invalid, MAX_PER_PAGE, Notice};
use crate::section::{Answer, Asks, Button, Card};
use crate::sign_in::{Pending, Person};
use crate::user::{AdminUser, UserColumn};
use crate::users::{DELETION, delete_each, key};

/// How many people stand in the list of whom to give it to. A site with more of them looks for one.
const IN_THE_LIST: usize = 100;

/// The keys of the page's fields and buttons.
const TO: &str = "to";
/// What the field says for "Nobody". No user's id begins with a colon in an address of the admin's.
const NOBODY: &str = ":nobody";
const SOUGHT: &str = "search";
const SEARCH: &str = "find";
const CONFIRM: &str = "delete";

/// Registers the page's addresses.
pub(crate) fn routes<U: AdminUser>(route: &mut Router) {
    let at = format!("/{DELETION}");
    route.get(&at, show::<U>);
    route
        .post(&at, press::<U>)
        .middleware(Timeout::after(PAGE_TIME))
        .middleware(SMALL_FORM);
}

/// What stands behind the `?`.
#[laravel::query]
struct Chosen {
    #[default]
    ids: String,
}

/// The page for the ids in one address.
struct Deletion<U> {
    ids: Vec<String>,
    user: PhantomData<fn() -> U>,
}

impl<U: AdminUser> Deletion<U> {
    /// For whoever deletes users: the page says who somebody is and how much is theirs.
    async fn of(request: &Request, chosen: Chosen) -> laravel::Result<(Self, Access)> {
        let access = authorize(request, DELETE_USERS).await?;
        if !access.manages().await? {
            laravel::abort!(403);
        }
        let mut seen = BTreeSet::new();
        // As many as a list has on one page, and only what is a user's key.
        let ids = chosen
            .ids
            .split(',')
            .filter(|id| key::<U>(id).is_some() && seen.insert(id.to_string()))
            .take(MAX_PER_PAGE as usize)
            .map(str::to_owned)
            .collect();

        Ok((Self { ids, user: PhantomData }, access))
    }

    /// The address with the ids in it, which its buttons are asked for at too.
    fn address(&self) -> String {
        settings().url(&format!("{DELETION}?ids={}", self.ids.join(",")))
    }

    fn keys(&self) -> Vec<U::Key> {
        self.ids.iter().filter_map(|id| key::<U>(id)).collect()
    }

    /// The card with `to` chosen, or with those whom `sought` finds to choose from.
    async fn drawn(&self, request: &Request, to: &To, sought: &str) -> laravel::Result<Card> {
        let Some(access) = Access::of(request) else {
            laravel::abort!(403);
        };
        let users = U::admin_users().filter(U::META.key.is_in(self.keys()));
        let users: Vec<U> = users.order_by(U::META.key.asc()).get().await?;
        let (own, going): (Vec<U>, Vec<U>) = users
            .into_iter()
            .partition(|user| user.auth_id().to_string() == access.user_id());
        let mut card = Card::new();
        if !own.is_empty() {
            card = card.notice(Notice::error("You can't delete your own account."));
        }
        if going.is_empty() {
            return Ok(card.text("Nobody to delete is chosen. Tick them on the Users screen."));
        }
        card = card.text(match going.len() {
            1 => "You have chosen this user for deletion:".to_owned(),
            many => format!("You have chosen these {many} users for deletion:"),
        });
        for user in &going {
            card = card.row(user.admin_name(), user.admin_email(), None);
        }

        let packages = laravel::resolve::<Admin>().await?.all_belongings();
        let ids: Vec<String> = going.iter().map(|user| user.auth_id().to_string()).collect();
        let (theirs, is_all) = theirs(&packages, &ids).await;
        if !theirs.is_empty() || !is_all {
            card = self
                .asks_who_gets(card, request, (&theirs, is_all), (going.len(), to, sought))
                .await?;
        }

        Ok(card
            .text("This can't be undone.")
            .buttons([Button::new(CONFIRM, "Confirm Deletion").primary()]))
    }

    async fn asks_who_gets(
        &self,
        card: Card,
        request: &Request,
        (theirs, is_all): (&[String], bool),
        (going, to, sought): (usize, &To, &str),
    ) -> laravel::Result<Card> {
        let whose = if going == 1 { "this user" } else { "these users" };
        let mut card = card.heading(format!("Content owned by {whose}"));
        if !theirs.is_empty() {
            card = card.text(theirs.join(", "));
        }
        if !is_all {
            card = card.notice(Notice::error(
                "Not everything of theirs could be counted, and the application's log says why.",
            ));
        }

        let sought = sought.trim();
        let (mut people, are_more) = look_in_turn(request, others::<U>(self.keys(), sought.to_owned())).await?;
        let can_look = U::admin_search("").is_some();
        let looks = can_look && (are_more || !sought.is_empty());
        if looks {
            // Enter in the field presses the first button of the card, which is this one.
            card = card
                .field(Field::text(SOUGHT, "Look for somebody to give it to").initial(sought))
                .buttons([Button::new(SEARCH, "Search Users")]);
        }
        // Everybody is offered where they are few. Where they aren't, the first hundred in a row of ten thousand are nobody's
        // choice.
        if looks && sought.is_empty() {
            people.clear();
        }
        if let To::Somebody(to) = to
            && !people.iter().any(|(id, _)| id == to.id())
        {
            people.insert(0, (to.id().to_owned(), called(to.name(), to.email())));
        }
        let mut help = String::new();
        if are_more && !people.is_empty() {
            help = format!("Only the first {IN_THE_LIST} are here.");
            if looks {
                help.push_str(" Look for more of the name or the address.");
            }
        } else if looks && !sought.is_empty() && people.is_empty() {
            help = format!("Nobody was found for “{sought}”.");
        }
        let nobody = [(NOBODY.to_owned(), "Nobody: leave it as it is".to_owned())];
        let mut who = Field::select(TO, "Give it to", nobody.into_iter().chain(people))
            .required()
            .initial(to.chosen());
        if !help.is_empty() {
            who = who.help(help);
        }

        Ok(card.field(who))
    }

    /// The one to give it to, or why they can't be.
    async fn who_gets(&self, id: &str) -> laravel::Result<Result<Person, Invalid>> {
        if self.ids.iter().any(|gone| gone == id) {
            return Ok(Err(Invalid::field(
                TO,
                "They are to be deleted too. Choose somebody else.",
            )));
        }
        let Some(key) = key::<U>(id) else {
            return Ok(Err(gone()));
        };
        let user: Option<U> = U::admin_users().filter(U::META.key.eq(key)).first().await?;

        match user {
            Some(user) => Ok(Ok(Person::of(&user).await?)),
            None => Ok(Err(gone())),
        }
    }

    /// `to` is what the field brought, and `None` where the page had no such field: they had nothing when it was drawn.
    async fn deleted(&self, request: &Request, to: Option<&str>) -> laravel::Result<Answer> {
        let Some(access) = Access::of(request) else {
            laravel::abort!(403);
        };
        let to = match to {
            None | Some(NOBODY) => None,
            // As in WordPress: what becomes of it is chosen, and is nobody's by no oversight.
            Some("") => {
                return Ok(Answer::refused(Invalid::field(
                    TO,
                    "Choose who gets it, or “Nobody: leave it as it is”.",
                )));
            }
            Some(id) => match self.who_gets(id).await? {
                Ok(to) => Some(to),
                Err(invalid) => return Ok(Answer::refused(invalid)),
            },
        };
        let packages: Vec<_> = laravel::resolve::<Admin>().await?.all_belongings();
        let gives = to.clone().map(|to| Gives { to, packages });
        let deleted = delete_each::<U>(&access, self.keys(), gives).await?;

        let notice = deleted.told(self.ids.len(), to.as_ref().map(Person::name));
        if !deleted.goes_on() {
            return Ok(Answer::to_list("").say(notice));
        }

        // Whoever goes on goes on with what they chose. One who isn't there any more is chosen no longer.
        let stays = match &to {
            Some(to) => self.who_gets(to.id()).await?.map_or(To::NotChosen, To::Somebody),
            None => To::Nobody,
        };

        Ok(Answer::show(self.drawn(request, &stays, "").await?).say(notice))
    }
}

/// Who gets what is theirs, as far as it was chosen.
enum To {
    NotChosen,
    Nobody,
    Somebody(Person),
}

impl To {
    /// The field's value.
    fn chosen(&self) -> &str {
        match self {
            Self::NotChosen => "",
            Self::Nobody => NOBODY,
            Self::Somebody(person) => person.id(),
        }
    }
}

fn gone() -> Invalid {
    Invalid::field(TO, "They aren't there any more. Choose somebody else.")
}

fn called(name: &str, email: &str) -> String {
    format!("{name} ({email})")
}

/// Whom it can be given to: everybody on the Users screen but those who are to be deleted, by name, as far as `sought` finds
/// them. The first [`IN_THE_LIST`], and whether there are more.
async fn others<U: AdminUser>(but: Vec<U::Key>, sought: String) -> laravel::Result<(Vec<(String, String)>, bool)> {
    let mut users = U::admin_users().filter(U::META.key.is_not_in(but));
    if !sought.is_empty()
        && let Some(found) = U::admin_search(&sought)
    {
        users = users.filter(found);
    }
    if let Some(by_name) = U::admin_order(UserColumn::Name, false) {
        users = users.order_by(by_name);
    }
    let mut users: Vec<U> = users
        .order_by(U::META.key.asc())
        .limit(IN_THE_LIST as u64 + 1)
        .get()
        .await?;
    let are_more = users.len() > IN_THE_LIST;
    users.truncate(IN_THE_LIST);
    let people = users
        .iter()
        .map(|user| {
            (
                user.auth_id().to_string(),
                called(&user.admin_name(), &user.admin_email()),
            )
        })
        .collect();

    Ok((people, are_more))
}

impl<U: AdminUser> HasCard for Deletion<U> {
    fn page(&self) -> Option<&str> {
        Some(DELETION)
    }

    fn card<'a>(&'a self, request: &'a Request, _: Option<&'a str>) -> Pending<'a, Option<Card>> {
        Box::pin(async move { self.drawn(request, &To::NotChosen, "").await.map(Some) })
    }

    /// As the Users screen asks for each of its changes.
    fn press_asks(&self, action: &str) -> Asks {
        if action == SEARCH { Asks::Never } else { Asks::Lately }
    }

    fn press<'a>(&'a self, request: &'a Request, press: &'a Press) -> Pending<'a, Answer> {
        Box::pin(async move {
            match press.action() {
                SEARCH => {
                    let card = self.drawn(request, &To::NotChosen, press.value(SOUGHT)).await?;

                    Ok(Answer::show(card))
                }
                CONFIRM => self.deleted(request, press.brings(TO).then(|| press.value(TO))).await,
                _ => laravel::abort!(403),
            }
        })
    }

    fn list(&self) -> Option<String> {
        Some(settings().url("users"))
    }
}

/// `GET {admin}/users/delete?ids=3,7`.
async fn show<U: AdminUser>(Query(chosen): Query<Chosen>, request: Request) -> laravel::Result<Page> {
    let (page, _) = Deletion::<U>::of(&request, chosen).await?;
    let title = "Delete Users".to_owned();
    let card = or_said(&page, made(&page, &request, None).await).flatten();

    Ok(Shown::new(page.address(), title.clone(), card).page(title))
}

/// `POST {admin}/users/delete?ids=3,7`: a button of it.
async fn press<U: AdminUser>(
    auth: Auth<U>,
    Query(chosen): Query<Chosen>,
    request: Request,
) -> laravel::Result<Response> {
    let (page, access) = Deletion::<U>::of(&request, chosen).await?;
    let sent = request.parse::<Pressed>()?;

    go_on(&auth, &page, &access, &request, None, sent).await
}
