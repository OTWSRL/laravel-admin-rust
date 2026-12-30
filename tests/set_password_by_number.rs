//! `admin:new-password` where people sign in with a number: digits may be somebody's id and what somebody else signs in
//! with.

mod common;

use common::{PASSWORD, base};
use laravel::auth::{Authenticatable, RememberToken};
use laravel::hash::PasswordHash;
use laravel::model::{self, create, model, update};
use laravel::testing::TestCommandResult;
use laravel::testing::prelude::*;

const MARKER: &str = "marker-4d07-new-password";

#[model(table = "workers")]
#[derive(Authenticatable)]
struct Worker {
    id: i64,
    #[auth(username)]
    number: String,
    name: String,
    email: String,
    #[serde(skip)]
    password: PasswordHash,
    #[serde(skip)]
    remember_token: Option<RememberToken>,
}

otwdesign_admin::admin_user!(Worker, new { number: "" });

fn workers() -> Application {
    base()
        .with_auth(|auth, _| {
            auth.session::<model::Users<Worker>>();
        })
        .with_providers(|providers| {
            providers.add(otwdesign_admin::service_provider::<Worker>());
        })
        .create()
}

async fn worker(name: &str, number: &str) -> laravel::Result<Worker> {
    create!(Worker {
        number: number,
        name: name,
        email: format!("{}@example.test", name.to_lowercase()),
        password: PASSWORD,
    })
    .await
}

/// Who signs in with what, by the names of those whose password is another one than it was.
async fn have_another_than(before: &[Worker]) -> laravel::Result<Vec<String>> {
    let mut changed = Vec::new();
    for was in before {
        let now = Worker::query()
            .filter(Worker::id.eq(was.id))
            .first()
            .await?
            .expect("there");
        if now.password.as_str() != was.password.as_str() {
            changed.push(now.name);
        }
    }

    Ok(changed)
}

fn said(ran: &TestCommandResult) -> String {
    let said = format!("{} {}", ran.output(), ran.error_output());
    assert!(!said.contains(MARKER), "the password was printed: {said}");

    said.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The command for `person`, on a terminal where whoever types is asked for the password of `whom`.
async fn typed(app: &Application, person: &str, whom: &str) -> TestCommandResult {
    app.command(&format!("admin:new-password {person}"))
        .expects_password(format!("Choose a new password for {whom}"), MARKER)
        .expects_password("The same password again", MARKER)
        .await
}

#[laravel::test(app = workers)]
async fn digits_that_are_nobodys_id_are_looked_up_as_what_somebody_signs_in_with(
    app: Application,
) -> laravel::Result<()> {
    otwdesign_admin::install().await?;
    let all = [worker("Ada", "555000111").await?, worker("Ben", "555000222").await?];
    let ran = typed(&app, "555000222", &format!("555000222 (user {})", all[1].id)).await;
    ran.assert_successful();
    assert_eq!(have_another_than(&all).await?, ["Ben"], "{}", said(&ran));

    let ran = app.command("admin:new-password 555000333").await;
    ran.assert_exit_code(1);
    assert!(ran.questions().is_empty());
    assert!(said(&ran).contains("Nobody has that id or signs in with that. Nothing was changed."));
    // With `--id` the digits are an id and nothing else.
    app.command("admin:new-password --id 555000111")
        .await
        .assert_exit_code(1);
    assert_eq!(have_another_than(&all).await?, ["Ben"]);

    Ok(())
}

/// Two whose numbers are each the other's id: either number is both of them.
#[laravel::test(app = workers)]
async fn digits_that_are_ones_id_and_what_another_signs_in_with_change_neither(
    app: Application,
) -> laravel::Result<()> {
    otwdesign_admin::install().await?;
    let (mut ada, mut ben) = (worker("Ada", "a").await?, worker("Ben", "b").await?);
    let (adas, bens) = (ben.id.to_string(), ada.id.to_string());
    update!(ada { number: adas.clone() }).await?;
    update!(ben { number: bens.clone() }).await?;
    let all = [ada, ben];
    for (person, has_id, signs_in) in [(&bens, &all[0], &all[1]), (&adas, &all[1], &all[0])] {
        let ran = app.command(&format!("admin:new-password {person}")).await;
        ran.assert_exit_code(1);
        assert!(ran.questions().is_empty(), "{:?}", ran.questions());
        let said = said(&ran);
        assert!(
            said.contains(&format!(
                "{person} is the id of the user who signs in with {}, and what another signs in with, whose id is {}.",
                has_id.number, signs_in.id
            )),
            "{said}"
        );
        assert!(said.contains("Nothing was changed."), "{said}");
        assert!(
            said.contains(&format!(
                "with --id and the id of the one you mean: {} for the first, {} for the other.",
                has_id.id, signs_in.id
            )),
            "{said}"
        );
        assert_eq!(have_another_than(&all).await?, [""; 0], "{said}");
    }
    // What it says to do, done.
    for one in &all {
        let before = [
            Worker::query()
                .filter(Worker::id.eq(all[0].id))
                .first()
                .await?
                .expect("Ada"),
            Worker::query()
                .filter(Worker::id.eq(all[1].id))
                .first()
                .await?
                .expect("Ben"),
        ];
        let ran = typed(
            &app,
            &format!("--id {}", one.id),
            &format!("{} (user {})", one.number, one.id),
        )
        .await;
        ran.assert_successful();
        assert_eq!(have_another_than(&before).await?, [one.name.as_str()], "{}", said(&ran));
    }

    Ok(())
}

#[laravel::test(app = workers)]
async fn digits_that_are_ones_id_and_number_are_theirs(app: Application) -> laravel::Result<()> {
    otwdesign_admin::install().await?;
    let (mut ada, ben) = (worker("Ada", "a").await?, worker("Ben", "b").await?);
    let own = ada.id.to_string();
    update!(ada { number: own.clone() }).await?;
    let all = [ada, ben];
    let ran = typed(&app, &own, &format!("{own} (user {own})")).await;
    ran.assert_successful();
    assert_eq!(have_another_than(&all).await?, ["Ada"], "{}", said(&ran));

    Ok(())
}

/// A name may hold what would make a terminal show another one.
#[laravel::test(app = workers)]
async fn a_name_that_moves_the_cursor_is_shown_without_it(app: Application) -> laravel::Result<()> {
    otwdesign_admin::install().await?;
    let ada = worker("Ada", "ada\u{1b}[2K\r\u{202e}neb").await?;
    let ran = typed(&app, &ada.id.to_string(), &format!("ada[2Kneb (user {})", ada.id)).await;
    ran.assert_successful();

    Ok(())
}
