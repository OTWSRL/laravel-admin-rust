//! What people have in a package's tables, on the page that asks before they are deleted: how much it is, who gets
//! it, and that nothing is left with nobody.

mod common;

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::*;
use laravel::db::{self, AssertSqlSafe};
use laravel::foundation::ApplicationBuilder;
use laravel::model::{create, model, update};
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use laravel::time::ToSpan;
use otwdesign_admin::capability::{ADMINISTRATOR, DELETE_USERS, EDITOR, LIST_USERS};
use otwdesign_admin::{Belongings, Given, Invalid, Person, Piece, RegistersAdmin};
use serde_json::{Value, json};
use spatie_permission::{HasRoles, PermissionRegistrar};

/// A note somebody keeps. Other tests make a table called `notes`, on the same servers.
#[model(table = "kept_notes")]
struct Note {
    id: i64,
    owner_id: i64,
    text: String,
}

/// What a package does at one of its pieces in the place of what it should, or before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Does {
    Refuses,
    Fails,
    Panics,
    ComesNoFurther,
    /// It names a later place each time and gives nothing.
    NeverEnds,
    /// The role of whoever asked is taken away.
    TakesTheRole,
    /// The one who gets it is deleted elsewhere, or tries to be.
    TheReceiverGoes,
    /// The one who gets it is given another address elsewhere, which takes longer than a moment.
    TheReceiverMoves,
    /// It finds them and gives none.
    KeepsThem,
}

/// Whose it was asked for, behind which place, and how many at the most.
type Asked = (String, Option<String>, usize);

/// The package: how often it was asked for a piece, and what it does from which piece on.
#[derive(Clone, Default)]
struct Notes {
    pieces: Arc<Mutex<Vec<Asked>>>,
    does: Arc<Mutex<Option<(usize, Does)>>>,
    says: Arc<Mutex<Option<Does>>>,
    /// How long each piece takes, in milliseconds.
    takes: Arc<Mutex<i64>>,
}

impl Notes {
    fn does_from(&self, nth: usize, does: Does) {
        self.pieces.lock().unwrap().clear();
        *self.does.lock().unwrap() = Some((nth, does));
    }

    /// Each piece takes `milliseconds` from now on.
    fn takes(&self, milliseconds: i64) {
        *self.takes.lock().unwrap() = milliseconds;
    }

    fn does_as_it_should(&self) {
        *self.does.lock().unwrap() = None;
    }

    /// How many were asked for, since the last look.
    fn asked(&self) -> usize {
        self.pieces.lock().unwrap().drain(..).count()
    }
}

impl Belongings for Notes {
    fn id(&self) -> &str {
        "notes"
    }

    async fn of(&self, users: &[String]) -> laravel::Result<Vec<String>> {
        let does = *self.says.lock().unwrap();
        match does {
            Some(Does::Fails) => return Err(laravel::Error::msg("the shelf is on fire")),
            Some(Does::Panics) => panic!("the shelf fell over"),
            Some(Does::NeverEnds) => laravel::task::sleep(60.seconds()).await,
            _ => {}
        }
        let users: Vec<i64> = users.iter().filter_map(|user| user.parse().ok()).collect();

        Ok(match Note::query().filter(Note::owner_id.is_in(users)).count().await? {
            0 => vec![],
            1 => vec!["1 note".to_owned()],
            many => vec![format!("{many} notes")],
        })
    }

    async fn give(&self, from: &str, to: &Person, piece: &Piece) -> laravel::Result<Given> {
        let nth = {
            let mut pieces = self.pieces.lock().unwrap();
            pieces.push((from.to_owned(), piece.behind().map(str::to_owned), piece.at_most()));
            pieces.len()
        };
        let takes = *self.takes.lock().unwrap();
        laravel::task::sleep(takes.milliseconds()).await;
        let does = self.does.lock().unwrap().filter(|(from, _)| nth >= *from);
        let does = does.map(|(_, does)| does);
        match does {
            Some(Does::Refuses) => return Err(Invalid::form(format!("{} keeps no notes.", to.name())).into()),
            Some(Does::Fails) => return Err(laravel::Error::msg("the shelf is on fire")),
            Some(Does::Panics) => panic!("the shelf fell over"),
            Some(Does::ComesNoFurther) => return Ok(Given::up_to(0, piece.behind().unwrap_or("here"))),
            Some(Does::NeverEnds) => return Ok(Given::up_to(0, nth.to_string())),
            Some(Does::TakesTheRole) => named("Ada").await?.sync_roles([EDITOR]).await?,
            Some(Does::TheReceiverGoes) => {
                self.does_as_it_should();
                leaves_while_somebody_has(to.id().parse()?).await?;
            }
            Some(Does::TheReceiverMoves) => {
                self.does_as_it_should();
                moves_while_somebody_has(to.id().parse()?).await?;
            }
            Some(Does::KeepsThem) | None => {}
        }
        let (from, to): (i64, i64) = (from.parse()?, to.id().parse()?);
        let behind: i64 = piece.behind().unwrap_or("0").parse()?;
        let ids: Vec<i64> = Note::query()
            .filter(Note::owner_id.eq(from) & Note::id.gt(behind))
            .order_by(Note::id.asc())
            .limit(piece.at_most() as u64)
            .pluck(Note::id)
            .await?;
        if does == Some(Does::KeepsThem) {
            return Ok(piece.given(0, &ids));
        }
        let theirs = Note::query().filter(Note::id.is_in(ids.clone()) & Note::owner_id.eq(from));
        let given = update!(theirs { owner_id: to }).await?;

        Ok(piece.given(given, &ids))
    }
}

fn site(notes: &Notes) -> ApplicationBuilder {
    let notes = notes.clone();

    bare().with_services(move |app| {
        app.admin().belongings(notes.clone());
    })
}

/// A site whose requests have a connection each, on a database that nothing puts back.
async fn of_its_own(name: &str, notes: &Notes) -> laravel::Result<Application> {
    let notes = notes.clone();
    let app = builder_on_a_database_of_its_own(name)
        .await?
        .with_services(move |app| {
            app.admin().belongings(notes.clone());
        })
        .create();
    app.command("migrate --force").await.assert_successful();

    Ok(app)
}

async fn keeps(owner: &Account, many: usize) -> laravel::Result<()> {
    for text in 0..many.min(3) {
        create!(Note {
            owner_id: owner.id,
            text: format!("note {text}")
        })
        .await?;
    }
    // Hundreds at a time, for the tests of a lot.
    let mut left = many.saturating_sub(3);
    while left > 0 {
        let some = left.min(500);
        let rows = vec![format!("({}, 'note')", owner.id); some].join(", ");
        runs(format!("insert into kept_notes (owner_id, text) values {rows}")).await?;
        left -= some;
    }

    Ok(())
}

async fn runs(sql: String) -> laravel::Result<()> {
    db::default_connection()?
        .query(AssertSqlSafe(sql))
        .unprepared()
        .await
        .map(drop)
}

/// How many notes each has, by name; those of nobody under "nobody".
async fn kept() -> laravel::Result<BTreeMap<String, usize>> {
    let names: HashMap<i64, String> = Account::query()
        .get()
        .await?
        .into_iter()
        .map(|account| (account.id, account.name))
        .collect();
    let owners: Vec<i64> = Note::query().pluck(Note::owner_id).await?;
    let mut kept = BTreeMap::new();
    for owner in owners {
        let name = names.get(&owner).cloned().unwrap_or_else(|| "nobody".to_owned());
        *kept.entry(name).or_default() += 1;
    }

    Ok(kept)
}

fn of<const N: usize>(kept: [(&str, usize); N]) -> BTreeMap<String, usize> {
    kept.into_iter().map(|(name, many)| (name.to_owned(), many)).collect()
}

fn page_of(accounts: &[&Account]) -> String {
    let ids: Vec<String> = accounts.iter().map(|account| account.id.to_string()).collect();

    format!("/admin/users/delete?ids={}", ids.join(","))
}

/// The parts of the card on the page.
async fn parts(app: &Application, session: &TestResponse, page: &str) -> Vec<Value> {
    let page = inertia(app, session, page).await;

    page["props"]["options"]["sections"][0]["card"]["parts"]
        .as_array()
        .unwrap_or_else(|| panic!("there is no card on {page}"))
        .clone()
}

/// All that is said on it, one after the other.
fn words(parts: &[Value]) -> String {
    parts
        .iter()
        .map(|part| match part["part"].as_str().unwrap() {
            "text" | "heading" => part["text"].as_str().unwrap().to_owned(),
            "row" => format!(
                "{}: {}",
                part["label"].as_str().unwrap(),
                part["text"].as_str().unwrap()
            ),
            "notice" => part["notice"]["message"].as_str().unwrap().to_owned(),
            other => format!("<{other}>"),
        })
        .collect::<Vec<_>>()
        .join(" | ")
}

/// The field `key` of the card: its value, and its choices.
fn field(parts: &[Value], key: &str) -> Option<(String, Vec<(String, String)>)> {
    let part = parts
        .iter()
        .find(|part| part["part"] == "field" && part["field"]["key"] == key)?;
    let choices = part["field"]["options"]
        .as_array()
        .map(|choices| {
            choices
                .iter()
                .map(|choice| {
                    let word = |nth: usize| choice[nth].as_str().unwrap().to_owned();
                    (word(0), word(1))
                })
                .collect()
        })
        .unwrap_or_default();

    Some((part["value"].as_str().unwrap().to_owned(), choices))
}

async fn press(app: &Application, session: &TestResponse, page: &str, action: &str, values: Value) -> TestResponse {
    app.post(page)
        .with_cookies_from(session)
        .json(json!({ "action": action, "values": values }))
        .await
}

/// The choice "Nobody: leave it as it is".
const NOBODY: &str = ":nobody";

/// Presses "Confirm Deletion" with `to` chosen.
async fn confirm(app: &Application, session: &TestResponse, page: &str, to: impl ToString) -> TestResponse {
    press(app, session, page, "delete", json!({ "to": to.to_string() })).await
}

/// What the list says once the deletion led there.
async fn told(app: &Application, session: &TestResponse, answer: &TestResponse) -> String {
    answer.assert_ok();
    assert_eq!(answer.json()["leave"], "/admin/users", "{}", answer.text());
    let list = inertia(app, session, "/admin/users").await;

    list["props"]["admin"]["notice"]["message"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

/// What the page says where it stays, and the card on it.
fn stays(answer: &TestResponse) -> (String, Vec<Value>) {
    answer.assert_ok();
    let answer = answer.json();
    let said = answer["notice"]["message"]
        .as_str()
        .unwrap_or_else(|| panic!("{answer}"));

    (said.to_owned(), answer["card"]["parts"].as_array().unwrap().clone())
}

#[laravel::test]
async fn the_page_names_them_and_what_is_theirs() -> laravel::Result<()> {
    let app = site(&Notes::default()).create();
    app.scope(async || {
        account("Ada", true).await?;
        let (eve, bob, dan) = (
            account("Eve", false).await?,
            account("Bob", false).await?,
            account("Dan", false).await?,
        );
        keeps(&eve, 2).await?;
        keeps(&bob, 1).await?;
        let session = enter(&app, "Ada").await;

        let one = parts(&app, &session, &page_of(&[&bob])).await;
        assert!(words(&one).starts_with("You have chosen this user for deletion: | Bob: bob@example.test |"));
        assert!(
            words(&one).contains("Content owned by this user | 1 note |"),
            "{}",
            words(&one)
        );
        let (chosen, choices) = field(&one, "to").expect("it asks who gets it");
        assert_eq!(chosen, "", "what becomes of it is for whoever deletes them to choose");
        let names: Vec<&str> = choices.iter().map(|(_, label)| label.as_str()).collect();
        assert_eq!(
            names,
            [
                "Nobody: leave it as it is",
                "Ada (ada@example.test)",
                "Dan (dan@example.test)",
                "Eve (eve@example.test)"
            ]
        );
        assert!(field(&one, "search").is_none(), "there are few to choose from");

        let two = parts(&app, &session, &page_of(&[&bob, &eve])).await;
        assert!(
            words(&two).contains("these 2 users") && words(&two).contains("| 3 notes |"),
            "{}",
            words(&two)
        );
        assert_eq!(field(&two, "to").unwrap().1.len(), 3);

        // Somebody who has nothing is asked about and nothing more.
        let none = parts(&app, &session, &page_of(&[&dan])).await;
        assert!(
            field(&none, "to").is_none() && !words(&none).contains("owned"),
            "{}",
            words(&none)
        );

        // The list and the form lead here.
        let list = inertia(&app, &session, "/admin/users").await;
        let delete = |actions: &Value| {
            let all = actions.as_array().unwrap();
            all.iter().find(|action| action["key"] == "delete").cloned()
        };
        assert_eq!(
            delete(&list["props"]["resource"]["bulk_actions"]).unwrap()["page"],
            "/admin/users/delete"
        );
        let form = inertia(&app, &session, &format!("/admin/users/{}/edit", bob.id)).await;
        assert_eq!(
            delete(&form["props"]["actions"]).unwrap()["page"],
            "/admin/users/delete"
        );
        let own = named("Ada").await?.id;
        let form = inertia(&app, &session, &format!("/admin/users/{own}/edit")).await;
        assert!(
            delete(&form["props"]["actions"]).is_none(),
            "nobody deletes their own account"
        );
        // The actions of other lists are told as before.
        let list = inertia(&app, &session, "/admin/accounts").await;
        assert!(
            delete(&list["props"]["resource"]["bulk_actions"])
                .unwrap()
                .get("page")
                .is_none()
        );

        Ok(())
    })
    .await
}

#[laravel::test]
async fn what_is_theirs_is_left_or_given() -> laravel::Result<()> {
    let notes = Notes::default();
    let app = site(&notes).create();
    app.scope(async || {
        account("Ada", true).await?;
        let mut people = Vec::new();
        for (name, many) in [("Eve", 0), ("Bob", 2), ("Dan", 3), ("Kim", 1), ("Lee", 2), ("Max", 2)] {
            let one = account(name, false).await?;
            keeps(&one, many).await?;
            people.push(one);
        }
        let [eve, bob, dan, kim, lee, max] = &people[..] else {
            unreachable!()
        };
        let session = enter(&app, "Ada").await;

        // Left, where that is chosen.
        let left = confirm(&app, &session, &page_of(&[bob]), NOBODY).await;
        assert_eq!(told(&app, &session, &left).await, "1 user deleted.");
        assert_eq!(
            kept().await?,
            of([("Dan", 3), ("Kim", 1), ("Lee", 2), ("Max", 2), ("nobody", 2)])
        );
        assert_eq!(notes.asked(), 0);

        let given = confirm(&app, &session, &page_of(&[dan, kim]), eve.id).await;
        assert_eq!(
            told(&app, &session, &given).await,
            "2 users deleted. 4 items were given to Eve."
        );
        assert_eq!(kept().await?, of([("Eve", 4), ("Lee", 2), ("Max", 2), ("nobody", 2)]));

        // To oneself, and by a page that knows nothing of this one.
        let given = confirm(&app, &session, &page_of(&[lee]), named("Ada").await?.id).await;
        assert_eq!(
            told(&app, &session, &given).await,
            "1 user deleted. 2 items were given to Ada."
        );
        app.post("/admin/users/bulk")
            .with_cookies_from(&session)
            .form([("action", "delete".to_owned()), ("ids[]", max.id.to_string())])
            .await
            .assert_redirect_to("/admin/users");
        assert_eq!(kept().await?, of([("Ada", 2), ("Eve", 4), ("nobody", 4)]));

        Ok(())
    })
    .await
}

#[laravel::test]
async fn it_is_for_whoever_deletes_users() -> laravel::Result<()> {
    let notes = Notes::default();
    let app = site(&notes).create();
    app.scope(async || {
        account("Ada", true).await?;
        let bob = account("Bob", false).await?;
        keeps(&bob, 2).await?;
        // Somebody with the very right, who manages nobody.
        role_with("cleaner", &["access_admin", LIST_USERS, DELETE_USERS]).await?;
        account_as("Cal", "cleaner").await?;
        account_as("Edi", EDITOR).await?;
        let made_up = "/admin/users/delete?ids=987654".to_owned();
        for page in [page_of(&[&bob]), made_up] {
            app.get(&page).await.assert_redirect_to("/admin/login");
            for name in ["Cal", "Edi"] {
                let session = enter(&app, name).await;
                let seen = app.get(&page).with_cookies_from(&session).await;
                seen.assert_forbidden();
                assert!(!seen.text().contains("note") && !seen.text().contains("bob@"));
                for action in ["delete", "find"] {
                    press(&app, &session, &page, action, json!({ "to": "" }))
                        .await
                        .assert_forbidden();
                }
            }
        }
        assert_eq!((Account::query().count().await?, notes.asked()), (4, 0));

        // The password is asked for as for any change on the Users screen.
        let ada = named("Ada").await?;
        let page = page_of(&[&bob]);
        let answer = app
            .post(&page)
            .acting_as(&ada)
            .json(json!({ "action": "delete", "values": { "to": "" } }))
            .await;
        answer.assert_status(422);
        assert!(
            answer.json()["password"].is_object() || answer.json()["password"].is_string(),
            "{}",
            answer.text()
        );
        assert_eq!(Account::query().count().await?, 4);

        // Whoever manages users holds what the Administrator role holds, and an application may take this right from it.
        let registrar = laravel::resolve::<PermissionRegistrar>().await?;
        let role = registrar.find_role(ADMINISTRATOR, "web", None).await?;
        registrar.role(&role).await?.revoke_permission_to(DELETE_USERS).await?;
        let session = enter(&app, "Ada").await;
        app.get("/admin/users/new")
            .with_cookies_from(&session)
            .await
            .assert_ok();
        app.get(&page).with_cookies_from(&session).await.assert_forbidden();
        press(&app, &session, &page, "find", json!({ "to": "" }))
            .await
            .assert_forbidden();

        Ok(())
    })
    .await
}

#[laravel::test]
async fn nobody_is_deleted_before_it_is_chosen_what_becomes_of_theirs() -> laravel::Result<()> {
    let notes = Notes::default();
    let app = site(&notes).create();
    app.scope(async || {
        account("Ada", true).await?;
        let (bob, dan) = (account("Bob", false).await?, account("Dan", false).await?);
        keeps(&bob, 2).await?;
        let session = enter(&app, "Ada").await;
        let page = page_of(&[&bob, &dan]);

        let refused = press(&app, &session, &page, "delete", json!({ "to": "" })).await;
        refused.assert_status(422);
        refused.assert_exact_json(json!({
            "errors": { "to": "Choose who gets it, or “Nobody: leave it as it is”." }
        }));
        assert_eq!((Account::query().count().await?, notes.asked()), (3, 0));

        // The page of somebody who has nothing asks nothing, and its button brings nothing.
        let none = press(&app, &session, &page_of(&[&dan]), "delete", json!({})).await;
        assert_eq!(told(&app, &session, &none).await, "1 user deleted.");
        assert_eq!(kept().await?, BTreeMap::from([("Bob".to_owned(), 2)]));

        Ok(())
    })
    .await
}

#[laravel::test]
async fn it_says_nothing_of_whom_it_cant_delete() -> laravel::Result<()> {
    let app = site(&Notes::default()).create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let bob = account("Bob", false).await?;
        keeps(&ada, 3).await?;
        create!(Note {
            owner_id: 987_654,
            text: "of somebody who is gone"
        })
        .await?;
        let session = enter(&app, "Ada").await;

        for ids in [
            "",
            "987654",
            "abc",
            "0",
            "-1",
            "07",
            "1e3",
            ",,",
            "99999999999999999999999",
        ] {
            let page = format!("/admin/users/delete?ids={ids}");
            let parts = parts(&app, &session, &page).await;
            assert!(
                words(&parts).starts_with("Nobody to delete is chosen."),
                "{ids}: {}",
                words(&parts)
            );
            assert_eq!(parts.len(), 1, "{ids}");
            let answer = confirm(&app, &session, &page, NOBODY).await;
            assert_eq!(told(&app, &session, &answer).await, "No users were deleted.", "{ids}");
        }

        // One's own account is kept, and how much is one's own isn't asked.
        let own = parts(&app, &session, &page_of(&[&ada])).await;
        assert!(words(&own).contains("can't delete your own account") && !words(&own).contains("note"));
        let both = parts(&app, &session, &page_of(&[&ada, &bob])).await;
        assert!(words(&both).contains("Bob: ") && !words(&both).contains("Ada: ") && !words(&both).contains("note"));
        let answer = confirm(&app, &session, &page_of(&[&ada]), NOBODY).await;
        assert_eq!(
            told(&app, &session, &answer).await,
            "You can't delete your own account."
        );
        assert_eq!((Account::query().count().await?, kept().await?["Ada"]), (2, 3));

        // The same one three times, and then more than a list has on a page: ids far from any that the database gave out.
        let nobodys: Vec<String> = (987_000..987_400).map(|id| id.to_string()).collect();
        let many = format!("/admin/users/delete?ids={0},{0},{0},{1}", bob.id, nobodys.join(","));
        let answer = confirm(&app, &session, &many, NOBODY).await;
        assert_eq!(told(&app, &session, &answer).await, "1 user deleted.");
        // Whoever stands behind as many as are taken is left out.
        let eve = account("Eve", false).await?;
        let behind = format!("/admin/users/delete?ids={},{}", nobodys.join(","), eve.id);
        let answer = confirm(&app, &session, &behind, NOBODY).await;
        assert_eq!(told(&app, &session, &answer).await, "No users were deleted.");
        assert!(Account::query().filter(Account::id.eq(eve.id)).exists().await?);

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_package_that_cant_say_what_is_theirs_doesnt_stop_the_page() -> laravel::Result<()> {
    let notes = Notes::default();
    let app = site(&notes).create();
    app.scope(async || {
        account("Ada", true).await?;
        let (bob, eve) = (account("Bob", false).await?, account("Eve", false).await?);
        keeps(&bob, 2).await?;
        let session = enter(&app, "Ada").await;
        for does in [Does::Fails, Does::Panics, Does::NeverEnds] {
            *notes.says.lock().unwrap() = Some(does);
            let began = Instant::now();
            let parts = parts(&app, &session, &page_of(&[&bob])).await;
            assert!(
                words(&parts).contains("Not everything of theirs could be counted"),
                "{does:?}: {}",
                words(&parts)
            );
            assert!(field(&parts, "to").is_some(), "{does:?}");
            assert!(began.elapsed() < Duration::from_secs(10), "{does:?}");
        }
        let given = confirm(&app, &session, &page_of(&[&bob]), eve.id).await;
        assert_eq!(
            told(&app, &session, &given).await,
            "1 user deleted. 2 items were given to Eve."
        );

        Ok(())
    })
    .await
}

#[laravel::test]
async fn whoever_gets_it_is_on_the_users_screen() -> laravel::Result<()> {
    let notes = Notes::default();
    let app = site(&notes).create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let (bob, eve) = (account("Bob", false).await?, account("Eve", false).await?);
        keeps(&bob, 2).await?;
        let session = enter(&app, "Ada").await;
        let page = page_of(&[&bob, &eve]);
        for (to, why) in [
            (eve.id.to_string(), "They are to be deleted too."),
            ("987654".to_owned(), "They aren't there any more."),
            ("abc".to_owned(), "They aren't there any more."),
            (format!("0{}", ada.id), "They aren't there any more."),
        ] {
            let refused = confirm(&app, &session, &page, &to).await;
            refused.assert_status(422);
            let said = refused.json()["errors"]["to"].as_str().unwrap_or_default().to_owned();
            assert!(said.starts_with(why), "{to}: {}", refused.text());
        }
        assert_eq!((Account::query().count().await?, notes.asked()), (3, 0));

        Ok(())
    })
    .await
}

#[laravel::test]
async fn where_there_are_many_somebody_is_looked_for() -> laravel::Result<()> {
    let app = site(&Notes::default()).create();
    app.scope(async || {
        account("Ada", true).await?;
        let bob = account("Bob", false).await?;
        keeps(&bob, 2).await?;
        let rows: Vec<String> = (0..101)
            .map(|nth| format!("('Writer {nth:03}', 'writer{nth}@example.test', 'x', false)"))
            .collect();
        runs(format!(
            "insert into accounts (name, email, password, staff) values {}",
            rows.join(", ")
        ))
        .await?;
        let session = enter(&app, "Ada").await;
        let page = page_of(&[&bob]);

        let first = parts(&app, &session, &page).await;
        assert_eq!(
            field(&first, "to").unwrap().1.len(),
            1,
            "nobody of so many is offered unasked"
        );
        assert_eq!(field(&first, "search").unwrap().0, "");
        let looks = async |sought: &str| {
            let answer = press(&app, &session, &page, "find", json!({ "to": "", "search": sought })).await;
            answer.assert_ok();
            let parts = answer.json()["card"]["parts"].as_array().unwrap().clone();
            assert_eq!(field(&parts, "search").unwrap().0, sought.trim());

            (field(&parts, "to").unwrap().1, answer.text())
        };
        let (found, _) = looks(" writer 07 ").await;
        assert_eq!(found.len(), 11, "{found:?}");
        assert_eq!(found[1].1, "Writer 070 (writer70@example.test)");
        let (found, said) = looks("writer").await;
        assert_eq!(found.len(), 101);
        assert!(said.contains("Only the first 100 are here."), "{said}");
        let (found, said) = looks("zoe").await;
        assert_eq!(found.len(), 1);
        assert!(said.contains("Nobody was found"), "{said}");
        let (found, _) = looks("bob").await;
        assert_eq!(found.len(), 1, "who is to be deleted gets nothing");

        let to = named("Writer 070").await?;
        let given = confirm(&app, &session, &page, to.id).await;
        assert_eq!(
            told(&app, &session, &given).await,
            "1 user deleted. 2 items were given to Writer 070."
        );

        Ok(())
    })
    .await
}

/// What there is more of than one transaction gives, in pieces of a thousand.
const A_LOT: usize = 6_500;

#[laravel::test]
async fn a_lot_is_given_in_pieces_and_then_they_are_deleted() -> laravel::Result<()> {
    let notes = Notes::default();
    let app = of_its_own("belongings_pieces", &notes).await?;
    app.scope(async || {
        account("Ada", true).await?;
        let (bob, eve, dan) = (
            account("Bob", false).await?,
            account("Eve", false).await?,
            account("Dan", false).await?,
        );
        keeps(&bob, A_LOT).await?;
        keeps(&dan, 4_000).await?;
        let session = enter(&app, "Ada").await;

        // Four pieces, and a fifth that finds nothing: all of it in the change that deletes him.
        let given = confirm(&app, &session, &page_of(&[&dan]), eve.id).await;
        assert_eq!(
            told(&app, &session, &given).await,
            "1 user deleted. 4000 items were given to Eve."
        );
        let pieces: Vec<_> = notes.pieces.lock().unwrap().drain(..).collect();
        assert_eq!(pieces.len(), 5);
        assert!(
            pieces
                .iter()
                .all(|(from, _, at_most)| *from == dan.id.to_string() && *at_most == 1_000)
        );
        assert!(pieces[0].1.is_none() && pieces[1].1.is_some());

        // Five in the deletion, which is undone; seven by themselves; and one that finds nothing, in the deletion again.
        let given = confirm(&app, &session, &page_of(&[&bob]), eve.id).await;
        assert_eq!(
            told(&app, &session, &given).await,
            "1 user deleted. 6500 items were given to Eve."
        );
        assert_eq!(notes.asked(), 5 + 7 + 1);
        assert_eq!(kept().await?, of([("Eve", 4_000 + A_LOT)]));

        Ok(())
    })
    .await
}

#[laravel::test]
async fn what_ends_it_in_the_middle_leaves_them_there_and_the_next_press_goes_on() -> laravel::Result<()> {
    let notes = Notes::default();
    let app = of_its_own("belongings_middle", &notes).await?;
    app.scope(async || {
        account("Ada", true).await?;
        let (bob, eve) = (account("Bob", false).await?, account("Eve", false).await?);
        keeps(&bob, A_LOT).await?;
        let session = enter(&app, "Ada").await;
        let page = page_of(&[&bob]);

        // At the very first piece, in the change that deletes him.
        for (does, why) in [
            (Does::Refuses, "No users were deleted. Eve keeps no notes."),
            (
                Does::Fails,
                "No users were deleted. What is theirs couldn't be given away, and the log says why.",
            ),
            (
                Does::Panics,
                "No users were deleted. What is theirs couldn't be given away, and the log says why.",
            ),
            (
                Does::ComesNoFurther,
                "No users were deleted. What is theirs couldn't be given away, and the log says why.",
            ),
        ] {
            notes.does_from(1, does);
            let (said, card) = stays(&confirm(&app, &session, &page, eve.id).await);
            assert_eq!(said, why, "{does:?}");
            assert_eq!(field(&card, "to").unwrap().0, eve.id.to_string(), "{does:?}");
            assert_eq!(kept().await?, of([("Bob", A_LOT)]), "{does:?}");
        }

        // Five are undone with the deletion, so the eighth is the third by itself: two are given by then.
        let mut left = A_LOT;
        for does in [Does::Refuses, Does::Fails, Does::ComesNoFurther] {
            notes.does_from(8, does);
            let (said, card) = stays(&confirm(&app, &session, &page, eve.id).await);
            assert!(
                said.starts_with("No users were deleted.") && said.ends_with(" 2000 items were given to Eve."),
                "{said}"
            );
            left -= 2_000;
            assert_eq!(field(&card, "to").unwrap().0, eve.id.to_string(), "the choice stays");
            assert!(words(&card).contains(&format!("{left} notes")), "{}", words(&card));
            assert_eq!(kept().await?, of([("Bob", left), ("Eve", A_LOT - left)]));
            if left <= 4_500 {
                break;
            }
        }

        notes.does_as_it_should();
        let given = confirm(&app, &session, &page, eve.id).await;
        assert_eq!(
            told(&app, &session, &given).await,
            format!("1 user deleted. {left} items were given to Eve.")
        );
        assert_eq!(kept().await?, of([("Eve", A_LOT)]));

        Ok(())
    })
    .await
}

/// What is said where another press of the button would come as far as this one.
const NOT_ALL: &str = "Not all that is theirs can be given away, and the log says why.";

/// The deletion has three seconds for what packages do. What takes longer there is given before it.
#[laravel::test]
async fn what_takes_too_long_for_the_deletion_is_given_before_it() -> laravel::Result<()> {
    let notes = Notes::default();
    let app = of_its_own("belongings_slow", &notes).await?;
    app.scope(async || {
        account("Ada", true).await?;
        let (bob, eve) = (account("Bob", false).await?, account("Eve", false).await?);
        keeps(&bob, 3_500).await?;
        let session = enter(&app, "Ada").await;
        notes.takes(900);
        let given = confirm(&app, &session, &page_of(&[&bob]), eve.id).await;
        assert_eq!(
            told(&app, &session, &given).await,
            "1 user deleted. 3500 items were given to Eve."
        );
        // The fourth is one too many for the deletion. All four by themselves, and one that finds nothing.
        assert_eq!(notes.asked(), 4 + 4 + 1);
        assert_eq!(kept().await?, of([("Eve", 3_500)]));

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_package_that_gives_nothing_is_not_asked_for_ever() -> laravel::Result<()> {
    keep_the_log();
    let notes = Notes::default();
    let app = of_its_own("belongings_kept", &notes).await?;
    app.scope(async || {
        account("Ada", true).await?;
        let (bob, eve) = (account("Bob", false).await?, account("Eve", false).await?);
        keeps(&bob, A_LOT).await?;
        let session = enter(&app, "Ada").await;
        let page = page_of(&[&bob]);
        notes.does_from(1, Does::KeepsThem);
        let (said, _) = stays(&confirm(&app, &session, &page, eve.id).await);
        assert_eq!(said, format!("No users were deleted. {NOT_ALL}"));
        // Five in the deletion, all seven by themselves, and five in the deletion again.
        assert_eq!(notes.asked(), 5 + 7 + 5);
        let lines = logged("gave none of it");
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains("belongings=\"notes\""), "{lines:?}");
        assert_eq!(kept().await?, of([("Bob", A_LOT)]));

        // The same with fewer and a slow package: the deletion is late, and late again.
        runs("delete from kept_notes".to_owned()).await?;
        keeps(&bob, 3_500).await?;
        notes.takes(900);
        let answer = confirm(&app, &session, &page, eve.id).await;
        assert_eq!(answer.status(), 504, "{}", answer.text());
        assert_eq!(notes.asked(), 4 + 4 + 4);
        assert_eq!(kept().await?, of([("Bob", 3_500)]));

        Ok(())
    })
    .await
}

#[laravel::test]
async fn one_that_never_ends_is_ended_by_the_time_there_is() -> laravel::Result<()> {
    let notes = Notes::default();
    let app = of_its_own("belongings_endless", &notes).await?;
    app.scope(async || {
        account("Ada", true).await?;
        let (bob, eve) = (account("Bob", false).await?, account("Eve", false).await?);
        keeps(&bob, 1).await?;
        let session = enter(&app, "Ada").await;
        notes.does_from(1, Does::NeverEnds);
        let began = Instant::now();
        let (said, card) = stays(&confirm(&app, &session, &page_of(&[&bob]), eve.id).await);
        let took = began.elapsed().as_secs();
        assert!((9..=18).contains(&took), "{took} s");
        // Another press would come as far.
        assert_eq!(said, format!("No users were deleted. {NOT_ALL}"));
        assert_eq!(field(&card, "to").unwrap().0, eve.id.to_string());
        assert_eq!(kept().await?, of([("Bob", 1)]));

        Ok(())
    })
    .await
}

#[laravel::test]
async fn whoever_may_not_any_more_gives_no_further_piece() -> laravel::Result<()> {
    let notes = Notes::default();
    let app = of_its_own("belongings_demoted", &notes).await?;
    app.scope(async || {
        account("Ada", true).await?;
        account("Kim", true).await?;
        let (bob, eve) = (account("Bob", false).await?, account("Eve", false).await?);
        keeps(&bob, A_LOT).await?;
        let session = enter(&app, "Ada").await;
        // The second by itself takes her role, and is kept with that.
        notes.does_from(7, Does::TakesTheRole);
        confirm(&app, &session, &page_of(&[&bob]), eve.id)
            .await
            .assert_forbidden();
        assert_eq!(notes.asked(), 7);
        assert_eq!(kept().await?, of([("Bob", A_LOT - 2_000), ("Eve", 2_000)]));

        Ok(())
    })
    .await
}

// ── Two at one moment ───────────────────────────────────────────────────────────────────────

/// Deletes the account `id` on a connection of its own, and comes back once that deletion waits for whoever has it. It goes on
/// when they are through.
async fn leaves_while_somebody_has(id: i64) -> laravel::Result<()> {
    laravel::task::background(async move {
        db::transaction(async |_| Account::query().filter(Account::id.eq(id)).delete().await)
            .await
            .map(drop)
    })?;

    until_somebody_waits().await
}

/// The same with another address in place of the deletion, which holds the account for more than a second once it has it.
async fn moves_while_somebody_has(id: i64) -> laravel::Result<()> {
    laravel::task::background(async move {
        db::transaction(async |_| {
            let their = Account::query().filter(Account::id.eq(id));
            update!(their {
                email: "moved@example.test".to_owned()
            })
            .await?;
            laravel::task::sleep(1_200.milliseconds()).await;

            Ok(())
        })
        .await
    })?;

    until_somebody_waits().await
}

/// Waits until a statement at the server waits for a row.
async fn until_somebody_waits() -> laravel::Result<()> {
    let on_postgres = database().0 == "postgres";
    let waits = if on_postgres {
        "select count(*) from pg_stat_activity where datname = current_database() and wait_event_type = 'Lock'"
    } else {
        "select count(*) from information_schema.innodb_trx join information_schema.processlist on id = trx_mysql_thread_id \
         where trx_state = 'LOCK WAIT' and db = database()"
    };
    for _ in 0..15 {
        // MySQL and MariaDB answer with what they last said where somebody asked within the tenth of a second before.
        laravel::task::sleep(150.milliseconds()).await;
        // Within a transaction PostgreSQL goes on with what it saw at the first look.
        if on_postgres {
            runs("select pg_stat_clear_snapshot()".to_owned()).await?;
        }
        let many: Option<(i64,)> = db::default_connection()?.query(waits).select_one_as().await?;
        if many.is_some_and(|(many,)| many > 0) {
            return Ok(());
        }
    }
    panic!("nobody waits for the account");
}

/// It takes a server: SQLite has one writer, and nothing waits for a row there.
#[laravel::test]
async fn nothing_is_given_to_somebody_who_goes_meanwhile() -> laravel::Result<()> {
    if !on_a_server() {
        eprintln!("One writer at a time on SQLite: this test runs on PostgreSQL, MySQL and MariaDB.");
        return Ok(());
    }
    let notes = Notes::default();
    let app = of_its_own("belongings_receiver", &notes).await?;
    app.scope(async || {
        account("Ada", true).await?;
        // While pieces are given, and while he is deleted. Whoever deletes her waits for the piece she gets, and the next
        // finds her gone.
        for (piece, many, given) in [(7, A_LOT, 2_000), (1, 3, 3)] {
            let (bob, eve) = (account("Bob", false).await?, account("Eve", false).await?);
            keeps(&bob, many).await?;
            let session = enter(&app, "Ada").await;
            notes.does_from(piece, Does::TheReceiverGoes);
            let answer = confirm(&app, &session, &page_of(&[&bob]), eve.id).await;
            if many == A_LOT {
                let (said, card) = stays(&answer);
                assert!(
                    said.contains("isn't there any more") && said.contains("2000 items"),
                    "{said}"
                );
                assert_eq!(field(&card, "to").unwrap().0, "", "she can't be chosen any more");
            } else {
                assert_eq!(
                    told(&app, &session, &answer).await,
                    "1 user deleted. 3 items were given to Eve."
                );
            }
            until(async || Ok(!Account::query().filter(Account::id.eq(eve.id)).exists().await?)).await?;
            // What she got before she went is as if she had always had it: nobody asked on her account.
            let kept = kept().await?;
            assert_eq!(kept.get("nobody"), Some(&given), "{kept:?}");
            assert_eq!(kept.get("Bob").copied().unwrap_or_default(), many - given);
            runs("delete from kept_notes".to_owned()).await?;
            Account::query().filter(Account::name.eq("Bob")).delete().await?;
        }

        Ok(())
    })
    .await
}

/// However long the pieces took: whoever has an account when they are through is waited for as at the beginning.
#[laravel::test]
async fn whatever_has_an_account_after_the_pieces_is_waited_for() -> laravel::Result<()> {
    if !on_a_server() {
        eprintln!("One writer at a time on SQLite: this test runs on PostgreSQL, MySQL and MariaDB.");
        return Ok(());
    }
    let notes = Notes::default();
    let app = of_its_own("belongings_moved", &notes).await?;
    app.scope(async || {
        account("Ada", true).await?;
        let (bob, eve) = (account("Bob", false).await?, account("Eve", false).await?);
        keeps(&bob, A_LOT).await?;
        let session = enter(&app, "Ada").await;
        // Five in the deletion, and seven by themselves, which take more than the three seconds an account is waited for.
        notes.does_from(12, Does::TheReceiverMoves);
        notes.takes(450);
        let given = confirm(&app, &session, &page_of(&[&bob]), eve.id).await;
        assert_eq!(
            told(&app, &session, &given).await,
            "1 user deleted. 6500 items were given to Eve."
        );
        // He couldn't be deleted before that was through.
        assert_eq!(named("Eve").await?.email, "moved@example.test");
        assert_eq!(kept().await?, of([("Eve", A_LOT)]));

        Ok(())
    })
    .await
}

async fn until(is_so: impl AsyncFn() -> laravel::Result<bool>) -> laravel::Result<()> {
    for _ in 0..200 {
        if is_so().await? {
            return Ok(());
        }
        laravel::task::sleep(50.milliseconds()).await;
    }
    panic!("it never came to it");
}

#[laravel::test]
async fn two_who_delete_at_one_moment_leave_nothing_with_nobody() -> laravel::Result<()> {
    let notes = Notes::default();
    let app = of_its_own("belongings_two", &notes).await?;
    app.scope(async || {
        account("Ada", true).await?;
        account("Kim", true).await?;
        for (round, many) in [3, 3, 3, 3, 3, 3, A_LOT, A_LOT].into_iter().enumerate() {
            // The same user, for different people.
            let (bob, eve, dan) = (
                account("Bob", false).await?,
                account("Eve", false).await?,
                account("Dan", false).await?,
            );
            let (adas, kims) = (enter(&app, "Ada").await, enter(&app, "Kim").await);
            keeps(&bob, many).await?;
            let page = page_of(&[&bob]);
            let (one, other) = tokio::join!(confirm(&app, &adas, &page, eve.id), confirm(&app, &kims, &page, dan.id));
            one.assert_ok();
            other.assert_ok();
            let said = [told(&app, &adas, &one).await, told(&app, &kims, &other).await];
            let deleted = said.iter().filter(|said| said.starts_with("1 user deleted.")).count();
            assert_eq!(deleted, 1, "{round}: {said:?}");
            let kept_by = kept().await?;
            assert!(
                !kept_by.contains_key("nobody") && !kept_by.contains_key("Bob"),
                "{round}: {kept_by:?}"
            );
            assert_eq!(kept_by.values().sum::<usize>(), many, "{round}");

            // Each to the other.
            runs("delete from kept_notes".to_owned()).await?;
            keeps(&eve, many).await?;
            keeps(&dan, many).await?;
            let (of_eve, of_dan) = (page_of(&[&eve]), page_of(&[&dan]));
            let (one, other) = tokio::join!(
                confirm(&app, &adas, &of_eve, dan.id),
                confirm(&app, &kims, &of_dan, eve.id)
            );
            // Whoever is heard once the other is through finds nobody there to give it to, and deletes nobody.
            for answer in [&one, &other] {
                let nobody_there = answer.status() == 422 && answer.text().contains("They aren't there any more.");
                assert!(answer.status() == 200 || nobody_there, "{round}: {}", answer.text());
            }
            let left = Account::query()
                .filter(Account::name.is_in(["Eve", "Dan"]))
                .count()
                .await?;
            let kept_by = kept().await?;
            assert!(left >= 1, "{round}: {} {}", one.text(), other.text());
            assert!(!kept_by.contains_key("nobody"), "{round}: {kept_by:?}");
            assert_eq!(kept_by.values().sum::<usize>(), 2 * many, "{round}");

            runs("delete from kept_notes".to_owned()).await?;
            Account::query()
                .filter(Account::name.is_in(["Bob", "Eve", "Dan"]))
                .delete()
                .await?;
        }

        Ok(())
    })
    .await
}

/// The same two, one after the other: the second one's choice is gone, and what was given stays where it is.
#[laravel::test]
async fn nobody_is_deleted_for_somebody_who_was_deleted_meanwhile() -> laravel::Result<()> {
    let app = site(&Notes::default()).create();
    app.scope(async || {
        account("Ada", true).await?;
        account("Kim", true).await?;
        let (eve, dan) = (account("Eve", false).await?, account("Dan", false).await?);
        keeps(&eve, 3).await?;
        keeps(&dan, 3).await?;
        let (adas, kims) = (enter(&app, "Ada").await, enter(&app, "Kim").await);
        confirm(&app, &adas, &page_of(&[&eve]), dan.id).await.assert_ok();

        let refused = confirm(&app, &kims, &page_of(&[&dan]), eve.id).await;
        refused.assert_status(422);
        assert_eq!(
            refused.json()["errors"]["to"],
            "They aren't there any more. Choose somebody else."
        );
        assert_eq!(kept().await?, of([("Dan", 6)]));

        Ok(())
    })
    .await
}

#[laravel::test]
async fn two_of_one_name_are_an_application_that_does_not_start() {
    let app = site(&Notes::default())
        .with_services(|app| {
            app.admin().belongings(Notes::default());
        })
        .create();
    let said = app.boot().await.expect_err("it doesn't start").to_string();
    assert!(
        said.contains("two of the admin's belongings are named `notes`"),
        "{said}"
    );
}

#[test]
fn a_piece_says_what_was_given_and_where_it_ends() {
    let piece = Piece::new(3, Some("7"));
    assert_eq!((piece.at_most(), piece.behind()), (3, Some("7")));
    assert_eq!(piece.given(2_u64, &[8_i64, 9]), Given::all(2));
    assert_eq!(piece.given(0_u64, &[] as &[i64]), Given::all(0));
    // One of the three was changed by somebody else in between, and that says nothing of what is behind them.
    let given = piece.given(2_u64, &[8_i64, 9, 12]);
    assert_eq!((given.many(), given.place()), (2, Some("12")));
}
