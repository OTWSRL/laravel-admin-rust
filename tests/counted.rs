//! What the admin counts, where the counts are in the application's database: two that count the same thing at the same
//! moment. MySQL and MariaDB may end one of the two there to break a deadlock. That one is counted again, once, and whoever
//! asked learns nothing of it.

mod common;
#[path = "common/step.rs"]
mod step;

use common::*;
use laravel::db;
use laravel::http::{Middleware, Next};
use laravel::prelude::{Request, Response};
use laravel::testing::prelude::*;
use otwdesign_admin::RegistersAdmin;
use step::*;

const REFUSED: &str = "These credentials do not match our records.";
const TOO_MANY: &str = "Too many login attempts. Please try again in a minute.";

async fn runs(sql: &str) -> laravel::Result<()> {
    db::default_connection()?
        .query(db::AssertSqlSafe(sql.to_owned()))
        .unprepared()
        .await
        .map(drop)
}

/// Has a request that says so in one transaction, as an application may have each of its own.
#[derive(Clone)]
struct InOne;

const IN_ONE: &str = "x-in-one-transaction";

impl Middleware for InOne {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        if request.header(IN_ONE).is_some() {
            return db::transaction(async move |_| Ok(next.run(request).await)).await;
        }

        Ok(next.run(request).await)
    }
}

/// An application whose counts are in its database, one of its own, once it has found out that they are kept there. From
/// then on every other statement that changes a count ends as in a deadlock, the first among them.
async fn ends_every_other(name: &str, step: &Step) -> laravel::Result<Application> {
    let step = step.clone();
    let app = builder_on_a_database_of_its_own(name)
        .await?
        .with_env("CACHE_STORE", "database")
        .with_middleware(|middleware, _| {
            middleware.append(InOne);
        })
        .with_services(move |app| {
            app.admin().sign_in_step(step.clone());
        })
        .create();
    app.scope(async || {
        app.command("migrate --force").await.assert_exit_code(0);
        app.get("/admin/login").await.assert_ok();

        // How often one was ended is no part of any transaction.
        let ends = if database().0 == "postgres" {
            runs("create sequence counted").await?;
            runs(
                "create function ends_every_other() returns trigger language plpgsql as $$ begin if nextval('counted') % 2 \
                 = 1 then raise exception 'deadlock detected' using errcode = '40P01'; end if; return coalesce(new, old); \
                 end $$",
            )
            .await?;
            "execute procedure ends_every_other()"
        } else {
            runs("create table counted (n int) engine=MyISAM").await?;
            "begin insert into counted values (1); if (select count(*) from counted) % 2 = 1 then signal sqlstate '40001' \
             set mysql_errno = 1213, message_text = 'Deadlock found'; end if; end"
        };
        for change in ["insert", "update", "delete"] {
            runs(&format!("create trigger ends_{change} before {change} on cache for each row {ends}")).await?;
        }

        Ok::<_, laravel::Error>(())
    })
    .await?;

    Ok(app)
}

/// A try whose count was ended is counted again, and counts once: five are looked at, and no sixth.
#[laravel::test]
async fn a_try_at_a_password_whose_count_was_ended_counts_once() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let app = ends_every_other("admin_counted_tries", &Step::default()).await?;
    app.scope(async || {
        let (ada, ben) = (account("Ada", true).await?, account("Ben", true).await?);
        for number in 1..=5 {
            let mut browser = Browser::new(&app);
            let answer = browser
                .post("/admin/login", &[("email", &ada.email), ("password", "a guess")])
                .await;
            assert!(answer.status().is_redirection(), "try {number}: {}", answer.status());
            assert!(said(answer).contains(REFUSED), "try {number}: {}", said(answer));
        }
        let mut browser = Browser::new(&app);
        let answer = browser.sign_in(&ada, false).await;
        assert!(answer.status().is_redirection(), "the sixth: {}", answer.status());
        assert!(said(answer).contains(TOO_MANY), "the sixth: {}", said(answer));

        // The right password starts the count again, and that is no reason for an error either.
        let mut browser = Browser::new(&app);
        browser
            .sign_in(&ben, false)
            .await
            .assert_redirect_to("/admin")
            .assert_authenticated_as(&ben);
        for number in 1..=6 {
            let answer = browser.post("/admin/confirm", &[("password", PASSWORD)]).await;
            answer.assert_redirect_to("/admin");
            assert_eq!(said(answer), "", "confirmation {number}");
        }

        Ok(())
    })
    .await
}

/// So it is with the tries at a code, of which there are five in a quarter of an hour.
#[laravel::test]
async fn a_try_at_a_code_whose_count_was_ended_counts_once() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let step = Step::default();
    let app = ends_every_other("admin_counted_codes", &step).await?;
    app.scope(async || {
        let (ada, ben) = (account("Ada", true).await?, account("Ben", true).await?);
        let _asks = step.clone().asks(&ada).asks(&ben);
        let mut browser = Browser::new(&app);
        browser.sign_in(&ada, false).await.assert_redirect_to(CODE);
        for number in 1..=5 {
            let answer = browser.type_code("000000").await;
            answer.assert_redirect_to(CODE).assert_guest();
            assert!(
                said(answer).contains("That code isn't right."),
                "code {number}: {}",
                said(answer)
            );
        }
        let answer = browser.type_code(RIGHT).await;
        answer.assert_redirect_to(CODE).assert_guest();
        assert!(
            said(answer).contains("Too many wrong codes."),
            "the sixth: {}",
            said(answer)
        );

        // A right one gives its own try back.
        let mut browser = Browser::new(&app);
        browser.sign_in(&ben, false).await.assert_redirect_to(CODE);
        browser
            .type_code(RIGHT)
            .await
            .assert_redirect_to("/admin")
            .assert_authenticated_as(&ben);

        Ok(())
    })
    .await
}

/// How many statements that change a count there were.
async fn counted() -> laravel::Result<i64> {
    let counted = if database().0 == "postgres" {
        "select last_value from counted"
    } else {
        "select count(*) from counted"
    };

    Ok(db::default_connection()?
        .query(counted)
        .select_one_as::<(i64,)>()
        .await?
        .expect("a row")
        .0)
}

/// An application that has each request in a transaction loses all of that with the count. The framework takes nothing more in
/// it then, which is what the admin goes by: nothing is counted as if the rest were still there.
#[laravel::test]
async fn a_count_in_somebodys_transaction_is_not_done_again() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    let app = ends_every_other("admin_counted_within", &Step::default()).await?;
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let before = counted().await?;
        let form = [("email", &*ada.email), ("password", PASSWORD)];
        app.post("/admin/login")
            .header(IN_ONE, "yes")
            .form(form)
            .await
            .assert_status(500);
        // A sequence that gave out nothing yet says 1, as it does after the first.
        let after = counted().await?;
        assert!(after - before <= 1, "{before}, then {after}");

        Ok(())
    })
    .await
}
