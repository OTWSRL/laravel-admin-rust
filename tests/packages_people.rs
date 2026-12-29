//! What a package learns about people outside a call of the admin's: who somebody is, whether they
//! are there still, and that a manager gave them another address.

mod common;

use std::sync::{Arc, Mutex};

use common::{
    Account, account, account_as, bare, database, enter, inertia, named, on_a_database_of_its_own, on_a_server,
};
use laravel::db::{self, col, values};
use laravel::event::Event;
use laravel::model::update;
use laravel::task::{sleep, timeout};
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use laravel::time::ToSpan;
use otwdesign_admin::{EmailChangedByManager, Held, Person, change_within};
use serde_json::Value;
use spatie_permission::HasRoles;

/// What the listener heard: whose address, what it was, what it is, by whom, and whether it was told
/// inside the change.
type Heard = Arc<Mutex<Vec<(String, String, String, String, bool)>>>;

fn listening(heard: &Heard, refuses: bool) -> Application {
    let heard = heard.clone();

    bare()
        .with_services(move |app| {
            let heard = heard.clone();
            app.events()
                .listen_at_dispatch(move |event: Event<EmailChangedByManager<Account>>| {
                    let heard = heard.clone();
                    async move {
                        heard.lock().unwrap().push((
                            event.user.name.clone(),
                            event.user.email.clone(),
                            event.email.clone(),
                            event.by.clone(),
                            db::in_transaction()?,
                        ));
                        if refuses {
                            return Err(laravel::Error::msg("the listener failed"));
                        }

                        Ok(())
                    }
                });
        })
        .create()
}

/// Saves the form of `name` as `by` was shown it, with `email` typed in it.
async fn save(app: &Application, by: &TestResponse, name: &str, email: &str) -> laravel::Result<TestResponse> {
    let path = format!("/admin/users/{}/edit", named(name).await?.id);
    let shown: Value = inertia(app, by, &path).await["props"]["values"].clone();
    let mut form = vec![
        ("values[name]", name.to_owned()),
        ("values[email]", email.to_owned()),
        ("values[password]", String::new()),
    ];
    if let Some(role) = shown["role"].as_str() {
        form.push(("values[role]", role.to_owned()));
    }

    Ok(app.put(&path).with_cookies_from(by).form(form).await)
}

#[laravel::test]
async fn a_manager_s_change_of_an_address_is_told_inside_the_change() -> laravel::Result<()> {
    let heard = Heard::default();
    let app = listening(&heard, false);
    app.scope(async || {
        let ada = account("Ada", true).await?;
        account("Eve", false).await?;
        let session = enter(&app, "Ada").await;

        // The same address, however it is written, is no change.
        save(&app, &session, "Eve", "eve@example.test")
            .await?
            .assert_status(302);
        assert!(heard.lock().unwrap().is_empty());

        save(&app, &session, "Eve", "Eve@Elsewhere.test")
            .await?
            .assert_status(302);
        let told = std::mem::take(&mut *heard.lock().unwrap());
        assert_eq!(
            told,
            [(
                "Eve".to_owned(),
                "eve@example.test".to_owned(),
                "eve@elsewhere.test".to_owned(),
                ada.id.to_string(),
                true
            )]
        );

        // One's own is no manager's doing, and the application's own change isn't either.
        save(&app, &session, "Ada", "ada@elsewhere.test")
            .await?
            .assert_status(302);
        assert_eq!(named("Ada").await?.email, "ada@elsewhere.test");
        let mut eve = named("Eve").await?;
        update!(eve {
            email: "eve@example.test"
        })
        .await?;
        assert!(heard.lock().unwrap().is_empty());

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_listener_that_fails_undoes_the_change() -> laravel::Result<()> {
    let heard = Heard::default();
    let app = listening(&heard, true);
    app.scope(async || {
        account("Ada", true).await?;
        account("Eve", false).await?;
        let session = enter(&app, "Ada").await;

        save(&app, &session, "Eve", "eve@elsewhere.test")
            .await?
            .assert_status(500);
        assert_eq!(heard.lock().unwrap().len(), 1);
        assert_eq!(named("Eve").await?.email, "eve@example.test");

        Ok(())
    })
    .await
}

#[laravel::test(app = common::create)]
async fn a_person_is_there_until_they_are_deleted() -> laravel::Result<()> {
    let eve = account("Eve", false).await?;
    let person = Person::of(&eve).await?;
    assert_eq!(
        (person.id(), person.name(), person.email()),
        (&*eve.id.to_string(), "Eve", "eve@example.test")
    );
    assert!(person.is_there().await?);
    assert!(person.stays_there().await?);

    eve.delete().await?;
    assert!(!person.is_there().await?);
    assert!(!person.stays_there().await?);

    Ok(())
}

/// The application changes or deletes somebody in a transaction that goes on for a while. Whoever asks for them is told so
/// at once and keeps no connection. One that only refers to them, or holds them too, is in nobody's way.
#[laravel::test]
async fn somebody_whom_something_else_changes_is_not_waited_for() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let app = on_a_database_of_its_own("admin_somebody_held").await?;
    app.scope(async || {
        app.command("migrate --force").await.assert_exit_code(0);
        let eve = account("Eve", false).await?;
        let person = Person::of(&eve).await?;
        let id = eve.id;
        let whole = if database().0 == "postgres" {
            "bigint"
        } else {
            "bigint unsigned"
        };
        let sql = format!("create table notes (account_id {whole}, foreign key (account_id) references accounts (id))");
        db::default_connection()?
            .query(db::AssertSqlSafe(sql))
            .unprepared()
            .await?;
        let in_a_moment = async || {
            let there = timeout(2.seconds(), person.is_there()).await;

            there.expect("it waits for whoever has them")
        };

        let mut refers = db::begin().await?;
        refers
            .scope(async |_| db::table("notes").insert(values! { account_id: id }).await)
            .await?;
        assert!(in_a_moment().await?, "a row that refers to them stands in the way");
        refers.rollback().await?;

        let mut holds = db::begin().await?;
        assert!(holds.scope(async |_| person.is_there().await).await?);
        assert!(
            in_a_moment().await?,
            "one that holds them stands in the way of the next"
        );
        holds.rollback().await?;

        for goes in [false, true] {
            let mut changes = db::begin().await?;
            changes
                .scope(async |_| {
                    let theirs = db::table("accounts").filter(col("id").eq(id));
                    if goes {
                        theirs.delete().await
                    } else {
                        theirs.update(values! { staff: true }).await
                    }
                })
                .await?;
            let held = in_a_moment().await.expect_err("they are held");
            assert!(held.is::<Held>(), "{held:?}");
            assert_eq!(held.status(), 503);
            changes.commit().await?;
            assert_eq!(in_a_moment().await?, !goes);
        }

        Ok(())
    })
    .await
}

/// Two that keep rows about people with no foreign key: a note about one, and an import that writes about everybody in one
/// transaction. Whoever they write about is there until that is through. On PostgreSQL what else is changed about them is
/// in nobody's way meanwhile; the other servers have one lock for all of it.
#[laravel::test]
async fn somebody_who_stays_there_isn_t_deleted_meanwhile() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let app = on_a_database_of_its_own("admin_somebody_stays").await?;
    app.scope(async || {
        app.command("migrate --force").await.assert_exit_code(0);
        let (eve, fay) = (account("Eve", false).await?, account("Fay", false).await?);
        let (note, import) = (
            [Person::of(&eve).await?],
            [Person::of(&eve).await?, Person::of(&fay).await?],
        );
        let id = eve.id;
        let theirs = || db::table("accounts").filter(col("id").eq(id));
        let together = database().0 == "postgres";
        let asks = async |people: &[Person]| {
            for person in people {
                let stays = timeout(2.seconds(), person.stays_there()).await;
                if !stays.expect("it waits for whoever has them")? {
                    return Ok::<_, laravel::Error>(false);
                }
            }

            Ok(true)
        };

        for people in [&note[..], &import[..]] {
            // What the question finds in its way.
            for (goes_beside, changes) in [
                (together, values! { staff: true }),
                (together, values! { password: "another" }),
                (false, values! { email: "eve@elsewhere.test" }),
            ] {
                let mut goes_on = db::begin().await?;
                goes_on.scope(async |_| theirs().update(changes).await).await?;
                match asks(people).await {
                    Ok(stays) => assert!(goes_beside && stays, "it is asked beside a change that isn't through"),
                    Err(held) => {
                        assert!(!goes_beside && held.is::<Held>(), "{held:?}");
                        assert_eq!(held.status(), 503);
                    }
                }
                goes_on.rollback().await?;
            }

            // And what finds the question in its own.
            let mut writes = db::begin().await?;
            assert!(writes.scope(async |_| asks(people).await).await?);
            assert!(
                asks(people).await?,
                "one that writes about them stands in the way of the next"
            );
            assert!(people[0].is_there().await?);
            let changes = theirs().update(values! { staff: true });
            let changed = change_within(1, changes.into_future()).await;
            assert_eq!(changed.is_ok(), together, "{changed:?}");
            let alone = people[0].is_there_to_change().await;
            assert!(alone.is_err_and(|held| held.is::<Held>()));
            let deleted = change_within(1, theirs().delete().into_future()).await;
            assert!(
                deleted.is_err(),
                "they are deleted while something is written about them"
            );
            writes.commit().await?;
        }

        let mut goes_on = db::begin().await?;
        goes_on.scope(async |_| theirs().delete().await).await?;
        let held = asks(&note).await.expect_err("they are being deleted");
        assert!(held.is::<Held>(), "{held:?}");
        goes_on.commit().await?;
        assert!(!asks(&note).await?);
        assert!(!asks(&import).await?);

        Ok(())
    })
    .await
}

/// A button of a package's that changes the account itself, pressed twice in the same moment: one goes after the other. Each
/// holds the account as it asks whether it is there. Were that with the other, both would wait for each other to change it.
#[laravel::test]
async fn two_that_change_an_account_go_one_after_the_other() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let app = on_a_database_of_its_own("admin_two_change").await?;
    app.scope(async || {
        app.command("migrate --force").await.assert_exit_code(0);
        let person = Person::of(&account("Eve", false).await?).await?;
        let id = person.id().parse::<i64>()?;
        let presses = async |name: &'static str| -> laravel::Result<()> {
            loop {
                let person = person.clone();
                let made = change_within(5, async move {
                    assert!(person.is_there_to_change().await?);
                    sleep(100.milliseconds()).await;

                    db::table("accounts")
                        .filter(col("id").eq(id))
                        .update(values! { name: name })
                        .await
                });
                match made.await {
                    Err(error) if error.is::<Held>() => sleep(20.milliseconds()).await,
                    made => return made.map(drop),
                }
            }
        };
        for _ in 0..3 {
            let (first, second) = tokio::join!(presses("Eva"), presses("Evi"));
            first?;
            second?;
        }

        Ok(())
    })
    .await
}

/// The people of a role, by its id as a settings screen keeps it, a page at a time.
#[laravel::test(app = common::create)]
async fn the_people_of_some_roles_come_in_pages() -> laravel::Result<()> {
    let mut people = Vec::new();
    for (name, role) in [
        ("Ada", "administrator"),
        ("Bea", "editor"),
        ("Cy", "author"),
        ("Di", "editor"),
        ("Ed", "subscriber"),
    ] {
        people.push(account_as(name, role).await?);
    }
    // One of two of the roles is enough, and nobody comes twice.
    people[3].assign_role("author").await?;
    let id = async |name: &str| -> laravel::Result<String> {
        Ok(Person::of(&named(name).await?).await?.roles().await?.remove(0))
    };
    let roles = [id("Bea").await?, id("Cy").await?];
    let names = |page: Vec<Person>| page.iter().map(|person| person.name().to_owned()).collect::<Vec<_>>();

    let first = Person::holding::<Account>(&roles, None, 2).await?;
    let last = first[1].id().to_owned();
    assert_eq!(first[0].email(), "bea@example.test");
    assert_eq!(names(first), ["Bea", "Cy"]);
    assert_eq!(names(Person::holding::<Account>(&roles, Some(&last), 2).await?), ["Di"]);
    // What is no role's id is nobody's role.
    for none in [
        vec![],
        vec![String::new(), "editor".to_owned(), format!("0{}", roles[0])],
    ] {
        assert!(Person::holding::<Account>(&none, None, 10).await?.is_empty());
    }
    // Somebody deleted past the application's model leaves Spatie's row, and is nobody.
    laravel::db::table("accounts")
        .filter(laravel::db::col("name").eq("Cy"))
        .delete()
        .await?;
    assert_eq!(
        names(Person::holding::<Account>(&roles, None, 10).await?),
        ["Bea", "Di"]
    );

    Ok(())
}
