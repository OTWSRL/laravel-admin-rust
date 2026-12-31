//! Door signs: a list with a plain form, kept in memory, whose records have a history and whose form is
//! kept while somebody types in it. Each that hangs has a page of its own on the site. It has nothing to do
//! with posts: what the admin does for an entry of the content package it does for a sign, by the same few
//! calls.

use std::collections::BTreeMap;
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};

use laravel::http::{IntoMiddleware, Middleware, MiddlewareGroup, Next};
use laravel::prelude::*;
use laravel::time::ZonedDateTime;
use laravel::view::Html;
use otwdesign_admin::{
    Access, Action, AnyHistory, AnyOnSite, Autosaved, Boxes, Column, Field, History, Invalid, KeptBeside, ListQuery,
    Listing, OnSite, Resource, Row, SiteAddress, Values, Version, Versions, When, Which, searched,
};

use crate::models::Account;
use crate::notes::{owners, people, place};

/// What a sign says in several places: the words that are compared.
const TEXTS: [&str; 3] = ["room", "words", "notes"];

/// How many earlier versions of one sign are kept.
const KEPT: usize = 25;

/// Words, and who wrote them when.
#[derive(Clone)]
struct Written {
    id: u64,
    values: Values,
    by: Option<String>,
    at: ZonedDateTime,
}

struct Sign {
    now: Written,
    /// The oldest first.
    earlier: Vec<Written>,
    /// One for each person, by their key.
    autosaves: BTreeMap<String, Written>,
}

static SIGNS: LazyLock<Mutex<Vec<Sign>>> = LazyLock::new(|| {
    let sign = |room: &str, words: &str| Sign {
        now: Written {
            id: 0,
            values: Values::from([
                ("room".to_owned(), room.to_owned()),
                ("words".to_owned(), words.to_owned()),
                ("notes".to_owned(), String::new()),
                ("hangs".to_owned(), "1".to_owned()),
            ]),
            by: None,
            at: laravel::now(),
        },
        earlier: Vec::new(),
        autosaves: BTreeMap::new(),
    };

    Mutex::new(vec![
        sign("Archive", "Ask at the desk.\nNo food, no drinks."),
        sign("Workshop", "Wear goggles."),
    ])
});

fn signs() -> MutexGuard<'static, Vec<Sign>> {
    SIGNS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A number no version and no autosave had before.
fn next() -> u64 {
    static LAST: Mutex<u64> = Mutex::new(0);
    let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
    *last += 1;

    *last
}

/// The words of `values` and nothing else of them.
fn words(values: &Values) -> Values {
    values
        .iter()
        .filter(|(key, _)| TEXTS.contains(&key.as_str()))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect()
}

/// The key and the name of whoever is asking.
async fn asker(request: &Request) -> laravel::Result<(String, String)> {
    let (Some(access), Some(account)) = (Access::of(request), request.user::<Account>().await?) else {
        laravel::abort!(403);
    };

    Ok((access.user_id().to_owned(), account.name))
}

/// The same of whoever writes, who has to be let in still: what let them in may be over since their page was opened.
async fn writer(request: &Request) -> laravel::Result<(String, String)> {
    let asker = asker(request).await?;
    let Some(access) = Access::of(request) else {
        laravel::abort!(403);
    };
    access.now::<Account>().await?;

    Ok(asker)
}

pub struct Signs {
    /// Where the site shows them.
    pub address: SiteAddress,
}

/// What a sign is found by on the site while it hangs: its room, and its number, since two rooms may have
/// one name. A room in another one ("Cellar / Archive") is found under it: `cellar/archive-3`.
fn path(index: usize, values: &Values) -> Option<String> {
    if values["hangs"].is_empty() {
        return None;
    }
    let words = |room: &str| {
        let words = room.split(|c: char| !c.is_alphanumeric());
        words.filter(|word| !word.is_empty()).collect::<Vec<_>>().join("-")
    };
    let room = values["room"].to_lowercase();
    let mut rooms: Vec<String> = room.split('/').map(words).filter(|room| !room.is_empty()).collect();
    let numbered = rooms
        .pop()
        .map_or_else(|| index.to_string(), |room| format!("{room}-{index}"));
    rooms.push(numbered);

    Some(rooms.join("/"))
}

/// The key `find` hands the path over under. It is no field of the form.
const PATH: &str = "path";

impl Resource for Signs {
    fn slug(&self) -> &str {
        "signs"
    }

    fn label(&self) -> &str {
        "Signs"
    }

    fn noun(&self) -> (&str, &str) {
        ("sign", "signs")
    }

    fn capability(&self, _: Action<'_>) -> &str {
        "list_accounts"
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("room", "Room"), Column::new("hangs", "Hangs")]
    }

    async fn fields(&self, request: &Request, id: Option<&str>) -> laravel::Result<Vec<Field>> {
        let current = id.and_then(place).and_then(|index| {
            signs()
                .get(index)
                .and_then(|sign| sign.now.values.get("keeper").cloned())
        });
        let people = owners(searched(request, "keeper").as_deref(), current.as_deref());

        Ok(vec![
            Field::text("room", "Room").required(),
            Field::textarea("words", "Words").required(),
            Field::rich_text("notes", "Notes"),
            Field::checkbox("hangs", "Hangs"),
            Field::lookup("keeper", "Looks after it", people).when(When::is("hangs", "1")),
        ])
    }

    async fn allows_choice(&self, _: &Request, _: Option<&str>, key: &str, value: &str) -> laravel::Result<bool> {
        Ok(key == "keeper" && people().any(|(number, _)| number == value))
    }

    fn creatable(&self) -> bool {
        true
    }

    fn editable(&self) -> bool {
        true
    }

    /// A sign is kept in memory, as it was handed over.
    fn checks_what_it_stored(&self) -> bool {
        true
    }

    async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
        let rows: Vec<Row> = signs()
            .iter()
            .enumerate()
            .map(|(index, sign)| {
                let hangs = if sign.now.values["hangs"].is_empty() {
                    "—"
                } else {
                    "Yes"
                };
                let row = Row::new(index)
                    .cell("room", &sign.now.values["room"])
                    .cell("hangs", hangs);
                match path(index, &sign.now.values) {
                    Some(path) => row.public_at(path),
                    None => row.previews(),
                }
            })
            .collect();

        Ok(Listing {
            total: rows.len() as u64,
            rows,
        })
    }

    async fn find(&self, _: &Request, id: &str) -> laravel::Result<Option<Values>> {
        let signs = signs();
        let Some((index, sign)) = place(id).and_then(|index| Some((index, signs.get(index)?))) else {
            return Ok(None);
        };
        let mut values = sign.now.values.clone();
        if let Some(path) = path(index, &values) {
            values.insert(PATH.to_owned(), path);
        }

        Ok(Some(values))
    }

    async fn create(&self, request: &Request, values: &Values) -> laravel::Result<Result<String, Invalid>> {
        let (_, name) = writer(request).await?;
        let id = add(values.clone(), name);
        // In memory there is no transaction to take the sign back.
        if let Err(error) = Boxes::of(request).save(&id).await {
            signs().pop();
            return Err(error);
        }

        Ok(Ok(id))
    }

    /// What other packages keep for a sign is kept with it.
    fn extendable(&self) -> bool {
        true
    }

    async fn update(
        &self,
        request: &Request,
        id: &str,
        values: &Values,
    ) -> laravel::Result<Option<Result<(), Invalid>>> {
        let (_, name) = writer(request).await?;
        // First, since nothing after it can fail: in memory there is no transaction to take it back.
        Boxes::of(request).save(id).await?;
        let mut signs = signs();
        let Some(sign) = place(id).and_then(|index| signs.get_mut(index)) else {
            return Ok(None);
        };
        if words(&sign.now.values) == words(values) {
            sign.now.values = values.clone();
            return Ok(Some(Ok(())));
        }
        let new = Written {
            id: next(),
            values: values.clone(),
            by: Some(name),
            at: laravel::now(),
        };
        let was = std::mem::replace(&mut sign.now, new);
        sign.earlier.push(was);
        let over = sign.earlier.len().saturating_sub(KEPT);
        sign.earlier.drain(..over);

        Ok(Some(Ok(())))
    }

    fn history(&self) -> Option<&dyn AnyHistory> {
        Some(self)
    }

    fn on_site(&self) -> Option<&dyn AnyOnSite> {
        Some(self)
    }
}

impl OnSite for Signs {
    fn address(&self) -> &SiteAddress {
        &self.address
    }

    fn public_slug(&self, values: &Values) -> Option<String> {
        values.get(PATH).cloned()
    }

    fn previews(&self) -> bool {
        true
    }

    fn middleware(&self) -> MiddlewareGroup {
        Plain.into_group()
    }

    async fn preview(&self, _: &Request, _: &str, values: &Values) -> laravel::Result<Response> {
        Ok(page(values).into_response())
    }
}

/// `GET /signs/{*path}`: a sign that hangs.
pub async fn show(Params(asked): Params<String>) -> laravel::Result<Html> {
    let signs = signs();
    let found = signs
        .iter()
        .enumerate()
        .find(|(index, sign)| path(*index, &sign.now.values).as_ref() == Some(&asked));
    let Some((_, sign)) = found else {
        laravel::abort!(404);
    };

    Ok(page(&sign.now.values))
}

/// A sign's page, for a visitor and for a preview. Its notes are formatted text, which the admin filters.
fn page(values: &Values) -> Html {
    let text = |key: &str| {
        values[key]
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('\n', "<br>")
    };

    Html::raw(format!(
        "<!doctype html><html lang=\"en\"><title>{room}</title><h1>{room}</h1><p>{}</p>{}</html>",
        text("words"),
        values["notes"],
        room = text("room"),
    ))
}

/// What every page of a sign is served behind, a preview too: a policy under which it runs no script.
#[derive(Clone, Copy)]
pub struct Plain;

impl Middleware for Plain {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        Ok(next
            .run(request)
            .await
            .with_header("content-security-policy", "default-src 'none'"))
    }
}

fn add(values: Values, by: String) -> String {
    let mut signs = signs();
    signs.push(Sign {
        now: Written {
            id: next(),
            values,
            by: Some(by),
            at: laravel::now(),
        },
        earlier: Vec::new(),
        autosaves: BTreeMap::new(),
    });

    (signs.len() - 1).to_string()
}

impl Written {
    fn as_revision(&self, record: &str) -> Version {
        Version::revision(self.id, record)
            .by(self.by.clone())
            .at(self.at.clone())
    }

    fn as_autosave(&self, record: &str, whose: &str) -> Version {
        Version::autosave(record, whose, self.id.to_string())
            .by(self.by.clone())
            .at(self.at.clone())
    }
}

impl History for Signs {
    fn texts(&self) -> Vec<&str> {
        TEXTS.to_vec()
    }

    fn autosaves(&self) -> bool {
        true
    }

    async fn kept(&self, request: &Request, id: &str) -> laravel::Result<KeptBeside> {
        let (me, _) = asker(request).await?;
        let signs = signs();
        let Some(sign) = place(id).and_then(|index| signs.get(index)) else {
            return Ok(KeptBeside::default());
        };
        let newer = sign.autosaves.get(&me).filter(|kept| kept.id > sign.now.id);

        Ok(KeptBeside::revisions(sign.earlier.len() as u64).with_autosave(newer.map(|kept| kept.id.to_string())))
    }

    async fn versions(
        &self,
        request: &Request,
        id: &str,
        older_than: Option<&str>,
        limit: usize,
    ) -> laravel::Result<Versions> {
        let (me, _) = asker(request).await?;
        let signs = signs();
        let Some(sign) = place(id).and_then(|index| signs.get(index)) else {
            laravel::abort!(404);
        };
        let before = older_than.map_or(Some(u64::MAX), |id| id.parse().ok()).unwrap_or(0);
        let earlier = sign
            .earlier
            .iter()
            .rev()
            .filter(|version| version.id < before)
            .take(limit);

        Ok(Versions::current(sign.now.by.clone(), sign.now.at.clone())
            .autosave(sign.autosaves.get(&me).map(|kept| kept.as_autosave(id, &me)))
            .earlier(earlier.map(|version| version.as_revision(id)).collect()))
    }

    async fn version(&self, request: &Request, id: &str, which: Which<'_>) -> laravel::Result<Option<Version>> {
        let (me, _) = asker(request).await?;
        let signs = signs();
        let Some(sign) = place(id).and_then(|index| signs.get(index)) else {
            return Ok(None);
        };

        Ok(match which {
            Which::Autosave => sign.autosaves.get(&me).map(|kept| (kept, kept.as_autosave(id, &me))),
            Which::Revision(asked) => sign
                .earlier
                .iter()
                .find(|version| version.id.to_string() == asked)
                .map(|version| (version, version.as_revision(id))),
        }
        .map(|(written, version)| version.values(words(&written.values))))
    }

    async fn autosave(
        &self,
        request: &Request,
        id: Option<&str>,
        values: &Values,
    ) -> laravel::Result<Option<Result<Autosaved, Invalid>>> {
        let (me, name) = writer(request).await?;
        let Some(id) = id else {
            // A sign that was never saved doesn't hang.
            let mut draft = values.clone();
            draft.insert("hangs".to_owned(), String::new());
            return Ok(Some(Ok(Autosaved::added(add(draft, name)))));
        };
        let mut signs = signs();
        let Some(sign) = place(id).and_then(|index| signs.get_mut(index)) else {
            return Ok(None);
        };
        if words(&sign.now.values) == words(values) {
            sign.autosaves.remove(&me);
            return Ok(Some(Ok(Autosaved::same())));
        }
        let mark = next();
        let kept = Written {
            id: mark,
            values: words(values),
            by: Some(name),
            at: laravel::now(),
        };
        sign.autosaves.insert(me, kept);

        Ok(Some(Ok(Autosaved::beside(mark.to_string()))))
    }

    async fn forget_autosave(&self, request: &Request, id: &str, mark: &str) -> laravel::Result<()> {
        let (me, _) = asker(request).await?;
        let mut signs = signs();
        if let Some(sign) = place(id).and_then(|index| signs.get_mut(index))
            && sign.autosaves.get(&me).is_some_and(|kept| kept.id.to_string() == mark)
        {
            sign.autosaves.remove(&me);
        }

        Ok(())
    }
}
