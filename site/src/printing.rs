//! The printers of the office and what they printed: the example of what a resource may have beside
//! its list and its form. Kept in memory.
//!
//! - A printer's fields depend on how it is connected ([`Field::when`]).
//! - Only someone who manages users changes a printer, with their password each time
//!   ([`Resource::managers_only`], [`Resource::asks`], [`Access::manage`]).
//! - Under a printer's form a card prints a test page, and shows or mails its PIN ([`Resource::card`]).
//! - What was printed is looked at and not changed ([`Resource::viewable`]), by whoever typed their
//!   password lately ([`confirm::is_typed`]), and a card under the list forgets all of it.
//! - A box on the Dashboard says how much was printed and on how many printers ([`DashboardBox`]).
//! - What somebody printed is given to somebody else when they are deleted, if whoever deletes them says so ([`Belongings`]).

use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};

use laravel::mail::{self, Email, Message, SentMessage, Transport};
use laravel::prelude::*;
use otwdesign_admin::mail::{MailCheck, Private, reaches_people};
use otwdesign_admin::{
    Access, Action, Answer, Asks, Belongings, BulkAction, Button, Card, CardItem, Column, DashboardBox, Field, Given,
    Invalid, ListQuery, Listing, Notice, Person, Piece, Press, Resource, Row, Values, When, confirm,
};

use crate::models::Account;

/// The capability to set printers up, which the application registers with the admin.
pub const MANAGE: &str = "manage_printers";
/// The capability to see what was printed.
pub const READ: &str = "read_print_jobs";

/// What is kept: by number, in the order it came.
#[derive(Default)]
struct Kept {
    printers: BTreeMap<u32, Values>,
    jobs: BTreeMap<u32, Job>,
    last: u32,
}

impl Kept {
    fn number(&mut self) -> u32 {
        self.last += 1;
        self.last
    }
}

#[derive(Clone)]
struct Job {
    printer: String,
    page: String,
    /// The id of whoever printed it.
    by: String,
}

static KEPT: Mutex<Kept> = Mutex::new(Kept {
    printers: BTreeMap::new(),
    jobs: BTreeMap::new(),
    last: 0,
});

fn kept() -> std::sync::MutexGuard<'static, Kept> {
    KEPT.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What a form sent, without a PIN where the box was left empty.
fn with_its_pin(values: &Values) -> Values {
    let mut values = values.clone();
    values.retain(|key, value| key != "pin" || !value.is_empty());

    values
}

/// Who is asking. The admin lets nobody else this far.
fn access(request: &Request) -> laravel::Result<Access> {
    let Some(access) = Access::of(request) else {
        laravel::abort!(403);
    };

    Ok(access)
}

/// What was printed, at a glance.
pub struct Printed;

impl DashboardBox for Printed {
    fn id(&self) -> &str {
        "printing"
    }

    fn title(&self) -> &str {
        "Printing"
    }

    fn capability(&self) -> &str {
        READ
    }

    async fn show(&self, request: &Request) -> laravel::Result<Option<Card>> {
        let (printers, pages) = {
            let kept = kept();
            (kept.printers.len(), kept.jobs.len())
        };
        let of = |many: usize, one: &str| format!("{many} {one}{}", if many == 1 { "" } else { "s" });
        let printers = CardItem::new(of(printers, "printer")).icon("settings");

        Ok(Some(Card::new().items([
            CardItem::new(of(pages, "printed page")).icon("page").to("print-jobs"),
            // Whoever only reads what was printed has no list of printers to go to.
            if access(request)?.can(MANAGE).await? {
                printers.to("printers")
            } else {
                printers
            },
        ])))
    }
}

pub struct Printers;

impl Resource for Printers {
    fn slug(&self) -> &str {
        "printers"
    }

    fn label(&self) -> &str {
        "Printers"
    }

    fn noun(&self) -> (&str, &str) {
        ("printer", "printers")
    }

    fn capability(&self, _: Action<'_>) -> &str {
        MANAGE
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("name", "Name"), Column::new("by", "Connected by")]
    }

    fn bulk_actions(&self) -> Vec<BulkAction> {
        vec![
            BulkAction::new("delete", "Delete")
                .confirm("Delete the selected printers?")
                .on_row(),
        ]
    }

    /// An office has them all on one page.
    fn per_page(&self) -> u64 {
        200
    }

    fn creatable(&self) -> bool {
        true
    }

    fn editable(&self) -> bool {
        true
    }

    fn managers_only(&self) -> bool {
        true
    }

    fn asks(&self) -> Asks {
        Asks::EachTime
    }

    async fn fields(&self, _: &Request, id: Option<&str>) -> laravel::Result<Vec<Field>> {
        let on_the_network = || When::is("by", "network");
        let by = Field::select("by", "Connected by", [("usb", "A cable"), ("network", "The network")])
            .required()
            .initial("usb");

        Ok(vec![
            Field::text("name", "Name").required(),
            // How a printer is connected is settled when it is added.
            if id.is_some() { by.disabled() } else { by },
            Field::text("host", "Address").required().when(on_the_network()),
            Field::password("pin", "PIN")
                .optional()
                .help("Leave it empty to keep the one there is.")
                .when(on_the_network()),
        ])
    }

    async fn list(&self, _: &Request, query: &ListQuery) -> laravel::Result<Listing> {
        let kept = kept();
        let rows = kept
            .printers
            .iter()
            .skip(((query.page - 1) * query.per_page) as usize)
            .take(query.per_page as usize)
            .map(|(id, printer)| {
                Row::new(id).cell("name", &printer["name"]).cell(
                    "by",
                    if printer["by"] == "usb" {
                        "A cable"
                    } else {
                        "The network"
                    },
                )
            })
            .collect();

        Ok(Listing {
            rows,
            total: kept.printers.len() as u64,
        })
    }

    async fn find(&self, _: &Request, id: &str) -> laravel::Result<Option<Values>> {
        Ok(id.parse().ok().and_then(|id| kept().printers.get(&id).cloned()))
    }

    async fn create(&self, request: &Request, values: &Values) -> laravel::Result<Result<String, Invalid>> {
        if kept().printers.values().any(|known| known["name"] == values["name"]) {
            return Ok(Err(Invalid::field("name", "There is a printer of that name.")));
        }
        let (what, printer) = (format!("printer `{}` added", values["name"]), with_its_pin(values));
        let add = async move {
            let mut kept = kept();
            let id = kept.number();
            kept.printers.insert(id, printer);

            Ok(id.to_string())
        };

        access(request)?.manage(MANAGE, what, add).await.map(Ok)
    }

    async fn update(
        &self,
        request: &Request,
        id: &str,
        values: &Values,
    ) -> laravel::Result<Option<Result<(), Invalid>>> {
        let Ok(id) = id.parse::<u32>() else {
            return Ok(None);
        };
        let values = with_its_pin(values);
        let change = async move {
            // What the form didn't have, or doesn't change, stays as it is kept.
            Ok(kept().printers.get_mut(&id).map(|printer| {
                printer.extend(values);
                Ok(())
            }))
        };

        access(request)?
            .manage(MANAGE, format!("printer {id} changed"), change)
            .await
    }

    async fn bulk(&self, request: &Request, action: &str, ids: &[String]) -> laravel::Result<Notice> {
        if action != "delete" {
            laravel::abort!(403);
        }
        let ids: Vec<u32> = ids.iter().filter_map(|id| id.parse().ok()).collect();
        let what = format!("printers deleted: {ids:?}");
        let delete = async move {
            let printers = &mut kept().printers;

            Ok(ids.iter().filter(|id| printers.remove(id).is_some()).count())
        };
        let gone = access(request)?.manage(MANAGE, what, delete).await?;

        Ok(Notice::success(format!("Printers deleted: {gone}.")))
    }

    async fn card(&self, request: &Request, id: Option<&str>) -> laravel::Result<Option<Card>> {
        let Some(printer) = (match id {
            Some(id) => self.find(request, id).await?,
            None => None,
        }) else {
            return Ok(None);
        };
        let card = Card::new()
            .heading("Print a test page")
            .field(
                Field::textarea("page", "What it says")
                    .required()
                    .initial("<h1>It prints</h1>")
                    .help("Text or HTML."),
            )
            .buttons([Button::new("test", "Print").primary()]);
        if !printer.contains_key("pin") {
            return Ok(Some(card));
        }
        let card = card.heading("The PIN");
        // It is on the page for whoever typed their password lately, and goes from it when that is over.
        let card = if confirm::is_typed(request) {
            card.row("PIN", &printer["pin"], None)
        } else {
            card
        };

        Ok(Some(if reaches_people().await.is_people() {
            card.buttons([Button::new("pin", "Mail me the PIN")])
        } else {
            card.text("It can't be mailed to you: this site's mail reaches nobody.")
        }))
    }

    /// A test page needs no password. The PIN does.
    fn press_asks(&self, action: &str) -> Asks {
        match action {
            "test" => Asks::Never,
            _ => Asks::Lately,
        }
    }

    async fn press(&self, request: &Request, press: &Press) -> laravel::Result<Answer> {
        let Some(printer) = self.find(request, press.id().unwrap_or_default()).await? else {
            laravel::abort!(404);
        };
        match press.action() {
            "test" => {
                if press.value("page").trim().is_empty() {
                    return Ok(Answer::refused(Invalid::field("page", "Say what to print.")));
                }
                let by = access(request)?.user_id().to_owned();
                let mut kept = kept();
                let number = kept.number();
                kept.jobs.insert(
                    number,
                    Job {
                        printer: printer["name"].clone(),
                        page: press.value("page").to_owned(),
                        by,
                    },
                );

                Ok(Answer::done("Printed."))
            }
            "pin" if printer.contains_key("pin") && reaches_people().await.is_people() => {
                // A mail can't be taken back: whoever asked for it is looked at once more.
                let now = access(request)?.now::<Account>().await?;
                let Some(me) = request.user::<Account>().await? else {
                    laravel::abort!(403);
                };
                if !now.manages().await? || !now.can(MANAGE).await? {
                    laravel::abort!(403);
                }
                let text = format!("The PIN of {} is {}.", printer["name"], printer["pin"]);
                // Nobody but the person it is for may keep it: not a log of the site's mails either.
                let letter = Message::new().subject("A printer's PIN").text(text).with(Private);
                mail::to(me.email.as_str()).send(letter).await?;

                Ok(Answer::done(format!("Sent to {}.", me.email)))
            }
            _ => laravel::abort!(404),
        }
    }
}

pub struct Jobs;

/// Whose the print jobs are. They are kept in memory: a package that keeps its things in a table changes the rows there, in the
/// transaction it is called in.
impl Belongings for Jobs {
    fn id(&self) -> &str {
        "print-jobs"
    }

    async fn of(&self, users: &[String]) -> laravel::Result<Vec<String>> {
        Ok(
            match kept().jobs.values().filter(|job| users.contains(&job.by)).count() {
                0 => Vec::new(),
                1 => vec!["1 print job".to_owned()],
                many => vec![format!("{many} print jobs")],
            },
        )
    }

    async fn give(&self, from: &str, to: &Person, piece: &Piece) -> laravel::Result<Given> {
        let mut kept = kept();
        let behind = piece
            .behind()
            .and_then(|number| number.parse().ok())
            .unwrap_or_default();
        let theirs = kept
            .jobs
            .iter_mut()
            .filter(|(number, job)| **number > behind && job.by == from);
        let given: Vec<u32> = theirs
            .take(piece.at_most())
            .map(|(number, job)| {
                to.id().clone_into(&mut job.by);
                *number
            })
            .collect();

        Ok(piece.given(given.len(), &given))
    }
}

impl Resource for Jobs {
    fn slug(&self) -> &str {
        "print-jobs"
    }

    fn label(&self) -> &str {
        "Print Jobs"
    }

    fn noun(&self) -> (&str, &str) {
        ("print job", "print jobs")
    }

    /// Whoever reads the list doesn't empty it.
    fn capability(&self, action: Action<'_>) -> &str {
        match action {
            Action::Bulk("show") => READ,
            Action::Bulk(_) => MANAGE,
            _ => READ,
        }
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("number", "Job"), Column::new("printer", "Printer")]
    }

    fn viewable(&self) -> bool {
        true
    }

    async fn list(&self, _: &Request, query: &ListQuery) -> laravel::Result<Listing> {
        let kept = kept();
        let rows = kept
            .jobs
            .iter()
            .rev()
            .skip(((query.page - 1) * query.per_page) as usize)
            .take(query.per_page as usize)
            .map(|(id, job)| {
                Row::new(id)
                    .cell("number", format!("Job {id}"))
                    .cell("printer", &job.printer)
            })
            .collect();

        Ok(Listing {
            rows,
            total: kept.jobs.len() as u64,
        })
    }

    async fn card(&self, request: &Request, id: Option<&str>) -> laravel::Result<Option<Card>> {
        let Some(id) = id else {
            let empties = !kept().jobs.is_empty() && access(request)?.can(MANAGE).await?;

            return Ok(empties.then(|| {
                Card::new().buttons([Button::new("forget", "Forget every job")
                    .removes()
                    .confirm("Forget every print job?")])
            }));
        };
        let job = id.parse().ok().and_then(|id| kept().jobs.get(&id).cloned());

        Ok(job.map(|job| {
            let card = Card::new().row("Printer", &job.printer, None);
            // What people print is nobody's to read who finds this browser open.
            if !confirm::is_typed(request) {
                return card.buttons([Button::new("show", "Show the page")]);
            }

            card.lines("The page as it was sent", &job.page)
        }))
    }

    async fn press(&self, request: &Request, press: &Press) -> laravel::Result<Answer> {
        // Their password was asked for before this, and the page knows what to do with that.
        if press.action() == "show" && press.id().is_some() {
            return Ok(Answer::afresh());
        }
        if press.action() != "forget" || press.id().is_some() {
            laravel::abort!(404);
        }
        let forget = async {
            kept().jobs.clear();

            Ok(())
        };
        access(request)?
            .manage(MANAGE, "every print job forgotten", forget)
            .await?;

        Ok(Answer::to_list("Every print job is forgotten."))
    }
}

/// A letter in the drawer: what somebody who looks inside may read. A private one says nothing but
/// whom it is for.
pub struct Letter {
    pub to: String,
    pub about: Option<String>,
}

impl From<&Email> for Letter {
    fn from(email: &Email) -> Self {
        let to: Vec<String> = email.to().iter().map(ToString::to_string).collect();

        Self {
            to: to.join(", "),
            about: (!Private::marks(email)).then(|| email.subject().to_owned()),
        }
    }
}

/// The letters nobody has handed out yet.
pub static DRAWER: Mutex<Vec<Letter>> = Mutex::new(Vec::new());

/// A mailer that puts letters into a drawer of the office: somebody there hands them out. The site
/// sends its mail so with `MAIL_MAILER=drawer`.
#[derive(Clone, Copy)]
pub struct Drawer;

impl Transport for Drawer {
    async fn send(&self, email: &Email) -> laravel::Result<SentMessage> {
        DRAWER
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(Letter::from(email));

        Ok(SentMessage::default())
    }
}

/// The office is told of a letter, and hands it out: it reaches whom it is for.
impl MailCheck for Drawer {
    async fn reaches_people(&self) -> laravel::Result<bool> {
        Ok(true)
    }
}
