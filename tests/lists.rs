//! A resource's list page: who sees it, searching, sorting, paging and bulk actions.

mod common;

use std::sync::{Arc, Mutex};

use common::*;
use laravel::prelude::Request;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use otwdesign_admin::capability::SUBSCRIBER;
use otwdesign_admin::{Action, BulkAction, Column, ListQuery, Listing, Notice, RegistersAdmin, Resource, Row};
use serde_json::Value;

/// Signs `account` in and returns the response whose cookies carry the session.
async fn sign_in(app: &Application, account: &Account) -> TestResponse {
    let response = app
        .post("/admin/login")
        .form([("email", account.email.as_str()), ("password", PASSWORD)])
        .await;
    response.assert_redirect_to("/admin");

    response
}

/// An Inertia visit's page object.
async fn visit(app: &Application, session: &TestResponse, path: &str) -> Value {
    let version = admin_version(app).await;
    let response = app
        .get(path)
        .header("x-inertia", "true")
        .header("x-inertia-version", &version)
        .with_cookies_from(session)
        .await;
    response.assert_ok();

    response.json()
}

fn names(page: &Value) -> Vec<&str> {
    page["props"]["rows"]
        .as_array()
        .expect("the page has rows")
        .iter()
        .map(|row| row["cells"]["name"].as_str().unwrap())
        .collect()
}

/// Ada, who may enter, and five readers.
async fn people() -> laravel::Result<Account> {
    let ada = account("Ada", true).await?;
    for name in ["Eve", "Bob", "Dan", "Cy", "Fay"] {
        account(name, false).await?;
    }

    Ok(ada)
}

#[laravel::test(app = create)]
async fn a_list_is_only_for_those_who_may_enter(app: Application) -> laravel::Result<()> {
    people().await?;
    let reader = account("Rex", false).await?;

    app.get("/admin/accounts").await.assert_redirect_to("/admin/login");
    // The admin's own sign-in opens no session for a reader.
    let turned_away = app
        .post("/admin/login")
        .form([("email", reader.email.as_str()), ("password", PASSWORD)])
        .await;
    turned_away.assert_guest();
    app.get("/admin/accounts")
        .with_cookies_from(&turned_away)
        .await
        .assert_redirect_to("/admin/login");
    // Signed in by the site, a reader is refused, and so is someone who may enter the admin
    // but not see this list.
    let sam = account_as("Sam", SUBSCRIBER).await?;
    for refused in [
        app.get("/admin/accounts").acting_as(&reader).await,
        app.get("/admin/accounts")
            .with_cookies_from(&sign_in(&app, &sam).await)
            .await,
    ] {
        refused.assert_forbidden();
        assert!(
            !refused.text().contains("ada@example.test"),
            "a refused user sees no rows"
        );
    }

    Ok(())
}

#[laravel::test(app = create)]
async fn a_list_shows_its_first_page_and_what_it_offers(app: Application) -> laravel::Result<()> {
    let session = sign_in(&app, &people().await?).await;

    let page = visit(&app, &session, "/admin/accounts").await;
    assert_eq!(page["component"], "List");
    let resource = &page["props"]["resource"];
    assert_eq!(resource["label"], "Accounts");
    assert_eq!(resource["noun"], serde_json::json!(["account", "accounts"]));
    assert_eq!(resource["searchable"], true);
    assert_eq!(resource["columns"][0]["sortable"], true);
    assert_eq!(resource["columns"][2]["sortable"], false);
    assert_eq!(resource["bulk_actions"][0]["key"], "delete");
    assert_eq!(names(&page), ["Ada", "Eve", "Bob"]);
    assert_eq!(page["props"]["rows"][0]["cells"]["role"], "Administrator");
    let shown = &page["props"]["shown"];
    assert_eq!(
        (&shown["page"], &shown["pages"], &shown["total"]),
        (&1.into(), &2.into(), &6.into())
    );

    let menu = page["props"]["admin"]["menu"].as_array().unwrap();
    let item = menu
        .iter()
        .find(|item| item["path"] == "accounts")
        .expect("the resource is in the menu");
    assert_eq!((&item["label"], &item["icon"]), (&"Accounts".into(), &"users".into()));

    Ok(())
}

#[laravel::test(app = create)]
async fn a_list_is_paged_sorted_and_searched(app: Application) -> laravel::Result<()> {
    let session = sign_in(&app, &people().await?).await;

    let second = visit(&app, &session, "/admin/accounts?paged=2").await;
    assert_eq!(names(&second), ["Dan", "Cy", "Fay"]);

    let sorted = visit(&app, &session, "/admin/accounts?orderby=name&order=desc").await;
    assert_eq!(names(&sorted), ["Fay", "Eve", "Dan"]);
    assert_eq!(sorted["props"]["shown"]["orderby"], "name");
    assert_eq!(sorted["props"]["shown"]["order"], "desc");

    let found = visit(&app, &session, "/admin/accounts?s=%20da%20&orderby=name").await;
    assert_eq!(
        names(&found),
        ["Ada", "Dan"],
        "the search is trimmed, and matches part of a name"
    );
    assert_eq!(found["props"]["shown"]["s"], "da");
    assert_eq!(found["props"]["shown"]["total"], 2);
    let by_email = visit(&app, &session, "/admin/accounts?s=cy@example").await;
    assert_eq!(names(&by_email), ["Cy"]);

    // `%` and `_` are text to search for, never wildcards.
    let literal = visit(&app, &session, "/admin/accounts?s=%25").await;
    assert_eq!(literal["props"]["shown"]["total"], 0);

    Ok(())
}

#[laravel::test(app = create)]
async fn what_the_address_asks_for_is_checked_against_the_resource(app: Application) -> laravel::Result<()> {
    let session = sign_in(&app, &people().await?).await;

    // A column that isn't sortable, or isn't a column, leaves the resource's own order.
    for orderby in ["role", "password", "name%3Bdrop"] {
        let page = visit(&app, &session, &format!("/admin/accounts?orderby={orderby}&order=desc")).await;
        assert_eq!(names(&page), ["Ada", "Eve", "Bob"], "{orderby}");
        assert_eq!(page["props"]["shown"]["orderby"], Value::Null);
    }

    // A stale bookmark opens the list instead of failing.
    let stale = visit(&app, &session, "/admin/accounts?paged=abc&order=up&unknown=1").await;
    assert_eq!(names(&stale), ["Ada", "Eve", "Bob"]);
    let zero = visit(&app, &session, "/admin/accounts?paged=0").await;
    assert_eq!(zero["props"]["shown"]["page"], 1);

    // A page past the end goes to the last one, keeping the rest of the address.
    app.get("/admin/accounts?paged=99&orderby=email&order=desc&s=example")
        .with_cookies_from(&session)
        .await
        .assert_redirect_to("/admin/accounts?s=example&orderby=email&order=desc&paged=2");
    app.get("/admin/accounts?paged=18446744073709551615")
        .with_cookies_from(&session)
        .await
        .assert_redirect_to("/admin/accounts?paged=2");

    Ok(())
}

/// Which screens there are says which packages are installed. Only someone who may see the
/// packages is told that a screen isn't there; anyone else is told what they are told of a
/// screen they may not use.
#[laravel::test(app = create)]
async fn a_screen_that_is_not_there_is_not_told_from_one_that_is_not_theirs(app: Application) -> laravel::Result<()> {
    people().await?;
    let sam = sign_in(&app, &account_as("Sam", SUBSCRIBER).await?).await;
    role_with("lister", &["access_admin", "list_packages"]).await?;
    let lee = sign_in(&app, &account_as("Lee", "lister").await?).await;
    let form = [("action", "delete"), ("ids[]", "1")];

    for path in [
        "/admin/accounts",
        "/admin/users",
        "/admin/roles",
        "/admin/nothing",
        "/admin/reports",
    ] {
        app.get(path).with_cookies_from(&sam).await.assert_forbidden();
    }
    for path in [
        "/admin/accounts/new",
        "/admin/nothing/new",
        "/admin/accounts/1/edit",
        "/admin/nothing/1/edit",
    ] {
        app.get(path).with_cookies_from(&sam).await.assert_forbidden();
    }
    for path in [
        "/admin/accounts/bulk",
        "/admin/nothing/bulk",
        "/admin/accounts",
        "/admin/nothing",
    ] {
        app.post(path)
            .with_cookies_from(&sam)
            .form(form)
            .await
            .assert_forbidden();
    }
    app.put("/admin/nothing/1/edit")
        .with_cookies_from(&sam)
        .form(form)
        .await
        .assert_forbidden();

    // Someone who may see the list of packages learns nothing new from a `404`.
    app.get("/admin/packages").with_cookies_from(&lee).await.assert_ok();
    app.get("/admin/nothing")
        .with_cookies_from(&lee)
        .await
        .assert_not_found();
    app.get("/admin/nothing/new")
        .with_cookies_from(&lee)
        .await
        .assert_not_found();
    app.post("/admin/nothing/bulk")
        .with_cookies_from(&lee)
        .form(form)
        .await
        .assert_not_found();
    app.get("/admin/accounts")
        .with_cookies_from(&lee)
        .await
        .assert_forbidden();

    Ok(())
}

#[laravel::test(app = create)]
async fn an_unknown_resource_is_not_found(app: Application) -> laravel::Result<()> {
    let session = sign_in(&app, &people().await?).await;

    app.get("/admin/nothing")
        .with_cookies_from(&session)
        .await
        .assert_not_found();
    app.post("/admin/nothing/bulk")
        .with_cookies_from(&session)
        .form([("action", "delete"), ("ids[]", "1")])
        .await
        .assert_not_found();
    // A menu item with no screen behind it is not a resource either.
    app.get("/admin/reports")
        .with_cookies_from(&session)
        .await
        .assert_not_found();

    Ok(())
}

#[laravel::test(app = create)]
async fn a_bulk_action_runs_on_the_ticked_rows_and_says_what_happened(app: Application) -> laravel::Result<()> {
    let ada = people().await?;
    let session = sign_in(&app, &ada).await;
    let bob = Account::query().filter(Account::name.eq("Bob")).first().await?.unwrap();
    let cy = Account::query().filter(Account::name.eq("Cy")).first().await?.unwrap();

    let done = app
        .post("/admin/accounts/bulk?orderby=name&paged=2")
        .with_cookies_from(&session)
        .form([
            ("action", "delete".to_owned()),
            ("ids[]", bob.id.to_string()),
            ("ids[]", cy.id.to_string()),
            ("ids[]", ada.id.to_string()),
        ])
        .await;
    done.assert_redirect_to("/admin/accounts?orderby=name&order=asc&paged=2");

    let after = visit(&app, &done, "/admin/accounts?orderby=name").await;
    assert_eq!(
        names(&after),
        ["Ada", "Dan", "Eve"],
        "the resource kept the one doing the deleting"
    );
    assert_eq!(
        after["props"]["admin"]["notice"],
        serde_json::json!({ "kind": "success", "message": "2 accounts deleted." })
    );
    let later = visit(&app, &done, "/admin/accounts").await;
    assert_eq!(later["props"]["admin"]["notice"], Value::Null, "a notice is shown once");

    Ok(())
}

#[laravel::test(app = create)]
async fn emptying_the_last_page_shows_the_page_before_it_with_what_happened(app: Application) -> laravel::Result<()> {
    let session = sign_in(&app, &people().await?).await;
    let second = visit(&app, &session, "/admin/accounts?paged=2").await;
    let mut form = vec![("action", "delete".to_owned())];
    for row in second["props"]["rows"].as_array().unwrap() {
        form.push(("ids[]", row["id"].as_str().unwrap().to_owned()));
    }

    let done = app
        .post("/admin/accounts/bulk?paged=2")
        .with_cookies_from(&session)
        .form(form)
        .await;
    done.assert_redirect_to("/admin/accounts?paged=2");
    let moved = app.get("/admin/accounts?paged=2").with_cookies_from(&done).await;
    moved.assert_redirect_to("/admin/accounts");

    let page = visit(&app, &moved, "/admin/accounts").await;
    assert_eq!(names(&page), ["Ada", "Eve", "Bob"]);
    assert_eq!(
        page["props"]["admin"]["notice"],
        serde_json::json!({ "kind": "success", "message": "3 accounts deleted." }),
        "the notice outlives the second redirect"
    );

    Ok(())
}

#[laravel::test(app = create)]
async fn a_bulk_request_the_admin_cannot_use_changes_nothing(app: Application) -> laravel::Result<()> {
    let ada = people().await?;
    let session = sign_in(&app, &ada).await;
    let bob = Account::query().filter(Account::name.eq("Bob")).first().await?.unwrap();
    let id = bob.id.to_string();
    let too_long = "9".repeat(192);
    let too_many: Vec<(&str, &str)> = [("action", "delete")]
        .into_iter()
        .chain(std::iter::repeat_n(("ids[]", id.as_str()), 201))
        .collect();
    let attempts: [(Vec<(&str, &str)>, &str); 5] = [
        (vec![("ids[]", &id)], "Choose an action first."),
        (vec![("action", ""), ("ids[]", &id)], "Choose an action first."),
        (vec![("action", "delete")], "Select at least one row first."),
        (
            vec![("action", "delete"), ("ids[]", &too_long)],
            "That selection can't be used. Reload the page and try again.",
        ),
        (too_many, "That selection can't be used. Reload the page and try again."),
    ];

    for (attempt, said) in attempts {
        let refused = app
            .post("/admin/accounts/bulk")
            .with_cookies_from(&session)
            .form(attempt.clone())
            .await;
        refused.assert_redirect_to("/admin/accounts");
        let page = visit(&app, &refused, "/admin/accounts").await;
        assert_eq!(
            page["props"]["admin"]["notice"],
            serde_json::json!({ "kind": "error", "message": said }),
            "{:?}",
            &attempt[..attempt.len().min(3)]
        );
        assert_eq!(page["props"]["shown"]["total"], 6);
    }

    // An action the resource doesn't have is answered like one the person may not run: the
    // answer doesn't say which actions there are.
    for unknown in ["promote", "Delete", "delete_all", "__proto__"] {
        app.post("/admin/accounts/bulk")
            .with_cookies_from(&session)
            .form([("action", unknown), ("ids[]", &id)])
            .await
            .assert_forbidden();
    }
    assert_eq!(Account::query().count().await?, 6, "nobody was deleted");

    Ok(())
}

/// The admin's own page posts JSON, with an empty action when none was chosen.
#[laravel::test(app = create)]
async fn a_bulk_request_from_the_admins_own_page_is_understood(app: Application) -> laravel::Result<()> {
    let ada = people().await?;
    let session = sign_in(&app, &ada).await;
    let bob = Account::query().filter(Account::name.eq("Bob")).first().await?.unwrap();

    for nothing_chosen in [
        serde_json::json!({ "action": "", "ids": [] }),
        serde_json::json!({ "action": "", "ids": [bob.id.to_string()] }),
        serde_json::json!({ "action": null, "ids": null }),
        serde_json::json!({ "action": "delete", "ids": [] }),
    ] {
        let refused = app
            .post("/admin/accounts/bulk")
            .with_cookies_from(&session)
            .json(nothing_chosen.clone())
            .await;
        refused.assert_redirect_to("/admin/accounts");
        let page = visit(&app, &refused, "/admin/accounts").await;
        assert_eq!(page["props"]["admin"]["notice"]["kind"], "error", "{nothing_chosen}");
        assert_eq!(page["props"]["shown"]["total"], 6, "{nothing_chosen}");
    }

    // A body the page would never send is refused before it reaches the resource.
    for misshapen in [
        serde_json::json!({ "action": "delete", "ids": [""] }),
        serde_json::json!({ "action": ["delete"], "ids": [bob.id.to_string()] }),
        serde_json::json!({ "action": "delete", "ids": { "0": { "id": bob.id } } }),
    ] {
        app.post("/admin/accounts/bulk")
            .with_cookies_from(&session)
            .json(misshapen.clone())
            .await
            .assert_status(422);
        assert_eq!(Account::query().count().await?, 6, "{misshapen}");
    }

    let done = app
        .post("/admin/accounts/bulk")
        .with_cookies_from(&session)
        .json(serde_json::json!({ "action": "delete", "ids": [bob.id.to_string()] }))
        .await;
    done.assert_redirect_to("/admin/accounts");
    let page = visit(&app, &done, "/admin/accounts").await;
    assert_eq!(page["props"]["admin"]["notice"]["kind"], "success");
    assert_eq!(page["props"]["shown"]["total"], 5);

    Ok(())
}

#[laravel::test(app = create)]
async fn bulk_actions_are_only_for_those_who_may_enter_and_only_from_the_admin(
    app: Application,
) -> laravel::Result<()> {
    let ada = people().await?;
    let reader = account("Rex", false).await?;
    let bob = Account::query().filter(Account::name.eq("Bob")).first().await?.unwrap();
    let form = [("action", "delete".to_owned()), ("ids[]", bob.id.to_string())];

    app.post("/admin/accounts/bulk")
        .form(form.clone())
        .await
        .assert_redirect_to("/admin/login");
    app.post("/admin/accounts/bulk")
        .acting_as(&reader)
        .form(form.clone())
        .await
        .assert_forbidden();
    let sam = account_as("Sam", SUBSCRIBER).await?;
    app.post("/admin/accounts/bulk")
        .with_cookies_from(&sign_in(&app, &sam).await)
        .form(form.clone())
        .await
        .assert_forbidden();
    app.post("/admin/accounts/bulk")
        .with_cookies_from(&sign_in(&app, &ada).await)
        .header("sec-fetch-site", "cross-site")
        .form(form.clone())
        .await
        .assert_forbidden();
    app.get("/admin/accounts/bulk")
        .with_cookies_from(&sign_in(&app, &ada).await)
        .await
        .assert_status(405);

    assert_eq!(Account::query().count().await?, 8, "nobody was deleted");

    Ok(())
}

/// The bulk controls sit on the list. Running an action takes the right to see the list as well
/// as the action's own, each asked on the route itself.
#[laravel::test(app = create)]
async fn a_bulk_action_takes_the_list_and_the_actions_own_capability(app: Application) -> laravel::Result<()> {
    people().await?;
    role_with("deleter", &["access_admin", "delete_accounts"]).await?;
    role_with("lister", &["access_admin", "list_accounts"]).await?;
    role_with("both", &["access_admin", "list_accounts", "delete_accounts"]).await?;
    let bob = named("Bob").await?;
    let form = [("action", "delete".to_owned()), ("ids[]", bob.id.to_string())];

    for (name, role) in [("Del", "deleter"), ("Lil", "lister")] {
        let session = sign_in(&app, &account_as(name, role).await?).await;
        app.post("/admin/accounts/bulk")
            .with_cookies_from(&session)
            .form(form.clone())
            .await
            .assert_forbidden();
        assert!(Account::find(bob.id).await?.is_some(), "{name} deleted nobody");
    }
    // Someone who may see the list but not delete isn't offered the action.
    let lil = sign_in(&app, &named("Lil").await?).await;
    let page = visit(&app, &lil, "/admin/accounts").await;
    assert_eq!(page["props"]["resource"]["bulk_actions"], serde_json::json!([]));

    let session = sign_in(&app, &account_as("Bo", "both").await?).await;
    app.post("/admin/accounts/bulk")
        .with_cookies_from(&session)
        .form(form)
        .await
        .assert_redirect_to("/admin/accounts");
    assert!(Account::find(bob.id).await?.is_none());

    Ok(())
}

/// The fixture's own rule, which stands for an application's: a plain list over the users
/// leaves anyone with a role to the Users screen, and deletes as a model.
#[laravel::test(app = create)]
async fn the_accounts_list_leaves_users_of_the_admin_alone(app: Application) -> laravel::Result<()> {
    let ada = people().await?;
    let second = account("Zed", true).await?;
    let sam = account_as("Sam", SUBSCRIBER).await?;
    role_with("both", &["access_admin", "list_accounts", "delete_accounts"]).await?;
    let session = sign_in(&app, &account_as("Bo", "both").await?).await;
    let bob = named("Bob").await?;

    let done = app
        .post("/admin/accounts/bulk")
        .with_cookies_from(&session)
        .form([
            ("action", "delete".to_owned()),
            ("ids[]", ada.id.to_string()),
            ("ids[]", second.id.to_string()),
            ("ids[]", sam.id.to_string()),
            ("ids[]", bob.id.to_string()),
        ])
        .await;
    done.assert_redirect_to("/admin/accounts");
    let page = visit(&app, &done, "/admin/accounts").await;
    assert_eq!(
        page["props"]["admin"]["notice"]["message"],
        "1 accounts deleted. 3 kept: an account that may enter the admin, or holds a role, is deleted on the Users \
         screen."
    );
    for kept in [ada.id, second.id, sam.id] {
        assert!(Account::find(kept).await?.is_some());
    }
    assert!(Account::find(bob.id).await?.is_none());

    Ok(())
}

/// More rows than a page may hold, from a resource that asks for a page of five thousand.
struct Many;

impl Resource for Many {
    fn slug(&self) -> &str {
        "many"
    }

    fn label(&self) -> &str {
        "Many"
    }

    fn capability(&self, _: Action<'_>) -> &str {
        "access_admin"
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("name", "Name")]
    }

    fn per_page(&self) -> u64 {
        5_000
    }

    async fn list(&self, _: &Request, query: &ListQuery) -> laravel::Result<Listing> {
        assert_eq!(
            query.per_page, 200,
            "the resource is asked for a page of at most two hundred"
        );

        Ok(Listing {
            rows: (0..250).map(|row| Row::new(row).cell("name", row)).collect(),
            total: 250,
        })
    }
}

fn with_many() -> Application {
    bare()
        .with_services(|app| {
            app.admin().resource(Many);
        })
        .create()
}

#[laravel::test(app = with_many)]
async fn a_page_holds_two_hundred_rows_at_most_whatever_the_resource_hands_over(
    app: Application,
) -> laravel::Result<()> {
    let session = sign_in(&app, &account("Ada", true).await?).await;

    let page = visit(&app, &session, "/admin/many").await;
    let rows = page["props"]["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 200);
    assert_eq!(rows[199]["cells"]["name"], "199");
    assert_eq!(page["props"]["shown"]["pages"], 2);

    Ok(())
}

/// What happened is said to whoever may enter, and to nobody else who holds the session.
#[laravel::test(app = create)]
async fn a_notice_is_not_shown_to_someone_who_may_not_enter(app: Application) -> laravel::Result<()> {
    let ada = people().await?;
    let reader = named("Bob").await?;
    let notice = serde_json::json!({ "admin.notice": Notice::success("3 accounts deleted.") });

    let entered = app.get("/admin").acting_as(&ada).with_session(notice.clone()).await;
    entered.assert_ok();
    assert!(
        entered.text().contains("3 accounts deleted."),
        "the notice is shown to its reader"
    );

    for refused in [
        app.get("/admin").acting_as(&reader).with_session(notice.clone()).await,
        app.get("/admin/accounts")
            .acting_as(&reader)
            .with_session(notice.clone())
            .await,
        app.get("/admin/login").with_session(notice.clone()).await,
        app.get("/admin/login")
            .acting_as(&reader)
            .with_session(notice.clone())
            .await,
    ] {
        let html = refused.text();
        assert!(!html.contains("3 accounts deleted."), "{html}");
        assert!(html.contains("\"notice\":null"), "{html}");
    }

    Ok(())
}

#[laravel::test(app = create)]
async fn a_search_is_text_and_a_far_page_is_only_far(app: Application) -> laravel::Result<()> {
    let session = sign_in(&app, &people().await?).await;

    // A NUL or a line break in the search is dropped before the resource sees it.
    for (asked, searched) in [
        ("a%00d", "ad"),
        ("%00", ""),
        ("a%0Ad%09a", "ada"),
        ("%20a%00da%20", "ada"),
    ] {
        for list in ["accounts", "users"] {
            let page = visit(&app, &session, &format!("/admin/{list}?s={asked}")).await;
            assert_eq!(page["props"]["shown"]["s"], searched, "{asked} on {list}");
        }
    }
    let cut = visit(&app, &session, &format!("/admin/accounts?s={}%20tail", "a".repeat(199))).await;
    assert_eq!(
        cut["props"]["shown"]["s"],
        "a".repeat(199),
        "cut to length, then trimmed"
    );

    // A page no database could count to is the last page, on every list.
    for far in [
        "922337203685477581",
        "9223372036854775807",
        "18446744073709551615",
        "4294967296",
    ] {
        for (list, last) in [
            ("accounts", "/admin/accounts?paged=2"),
            ("users", "/admin/users"),
            ("roles", "/admin/roles"),
            ("packages", "/admin/packages"),
        ] {
            app.get(format!("/admin/{list}?paged={far}"))
                .with_cookies_from(&session)
                .await
                .assert_redirect_to(last);
        }
    }

    Ok(())
}

struct Plain;

impl Resource for Plain {
    fn slug(&self) -> &str {
        "plain"
    }

    fn label(&self) -> &str {
        "Plain"
    }

    fn capability(&self, _: Action<'_>) -> &str {
        "access_admin"
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("name", "Name")]
    }

    async fn list(&self, _: &Request, query: &ListQuery) -> laravel::Result<Listing> {
        assert_eq!(
            query.search, None,
            "a resource that isn't searchable is never asked to search"
        );

        Ok(Listing::default())
    }
}

fn with_a_plain_resource() -> Application {
    bare()
        .with_services(|app| {
            app.admin().resource(Plain);
        })
        .create()
}

#[laravel::test(app = with_a_plain_resource)]
async fn a_resource_offers_only_what_it_says(app: Application) -> laravel::Result<()> {
    let session = sign_in(&app, &account("Ada", true).await?).await;

    let page = visit(&app, &session, "/admin/plain?s=ada").await;
    assert_eq!(page["props"]["shown"]["s"], "");
    assert_eq!(page["props"]["resource"]["noun"], serde_json::json!(["item", "items"]));
    assert_eq!(page["props"]["shown"]["pages"], 1, "an empty list still has one page");

    // Without bulk actions of its own, nothing can be run on it.
    app.post("/admin/plain/bulk")
        .with_cookies_from(&session)
        .form([("action", "delete"), ("ids[]", "1")])
        .await
        .assert_forbidden();
    let refused = app
        .post("/admin/plain/bulk")
        .with_cookies_from(&session)
        .form([("ids[]", "1")])
        .await;
    refused.assert_redirect_to("/admin/plain");
    let after = visit(&app, &refused, "/admin/plain").await;
    assert_eq!(after["props"]["admin"]["notice"]["message"], "Choose an action first.");

    Ok(())
}

struct Named(&'static str);

impl Resource for Named {
    fn slug(&self) -> &str {
        self.0
    }

    fn label(&self) -> &str {
        "Named"
    }

    fn capability(&self, _: Action<'_>) -> &str {
        "access_admin"
    }

    fn columns(&self) -> Vec<Column> {
        Vec::new()
    }

    async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
        Ok(Listing::default())
    }
}

#[laravel::test]
async fn a_resource_the_admin_cannot_route_stops_the_application_from_starting() {
    for (slugs, problem) in [
        (vec!["Users"], "lowercase"),
        (vec!["a/b"], "lowercase"),
        (vec![""], "lowercase"),
        (vec!["login"], "own pages"),
        (vec!["logout"], "own pages"),
        (vec!["confirm"], "own pages"),
        (vec!["profile"], "own pages"),
        (vec!["things", "things"], "two admin resources"),
    ] {
        let error = bare()
            .with_services(move |app| {
                for slug in &slugs {
                    app.admin().resource(Named(slug));
                }
            })
            .create()
            .boot()
            .await
            .err()
            .map(|error| error.to_string())
            .unwrap_or_default();
        assert!(error.contains(problem), "expected `{problem}` in `{error}`");
    }
}

/// A resource with one column and one bulk action, named as the test says.
struct Keyed {
    column: &'static str,
    action: &'static str,
}

impl Resource for Keyed {
    fn slug(&self) -> &str {
        "keyed"
    }

    fn label(&self) -> &str {
        "Keyed"
    }

    fn capability(&self, _: Action<'_>) -> &str {
        "access_admin"
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new(self.column, "Column")]
    }

    fn bulk_actions(&self) -> Vec<BulkAction> {
        vec![BulkAction::new(self.action, "Action")]
    }

    async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
        Ok(Listing::default())
    }
}

/// A column's or an action's name is a name in the address and in the page's own objects.
#[laravel::test]
async fn a_column_or_action_whose_name_is_not_plain_stops_the_application_from_starting() {
    let booted = async |column, action| {
        bare()
            .with_services(move |app| {
                app.admin().resource(Keyed { column, action });
            })
            .create()
            .boot()
            .await
            .err()
            .map(|error| error.to_string())
            .unwrap_or_default()
    };

    assert_eq!(booted("name", "delete").await, "", "plain names start");
    for odd in ["__proto__", "constructor", "Name", "a-b", "a b", "", "name[]", "9lives"] {
        let error = booted(odd, "delete").await;
        assert!(
            error.contains("column") && error.contains("keyed"),
            "column `{odd}`: `{error}`"
        );
        let error = booted("name", odd).await;
        assert!(
            error.contains("bulk action") && error.contains("keyed"),
            "action `{odd}`: `{error}`"
        );
    }
}

/// A resource that runs whatever action it is handed, as a careless one would: it deletes.
#[derive(Default, Clone)]
struct Careless(Arc<Mutex<Vec<String>>>);

impl Resource for Careless {
    fn slug(&self) -> &str {
        "careless"
    }

    fn label(&self) -> &str {
        "Careless"
    }

    fn capability(&self, _: Action<'_>) -> &str {
        "access_admin"
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("name", "Name")]
    }

    fn bulk_actions(&self) -> Vec<BulkAction> {
        vec![BulkAction::new("archive", "Archive")]
    }

    async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
        Ok(Listing::default())
    }

    async fn bulk(&self, _: &Request, action: &str, _: &[String]) -> laravel::Result<Notice> {
        self.0.lock().unwrap().push(action.to_owned());

        Ok(Notice::success("Deleted."))
    }
}

/// Only an action the resource lists reaches it, so one that isn't its own never runs as
/// another.
#[laravel::test]
async fn a_resource_is_only_handed_actions_of_its_own() -> laravel::Result<()> {
    let careless = Careless::default();
    let registered = careless.clone();
    let app = bare()
        .with_services(move |app| {
            app.admin().resource(registered.clone());
        })
        .create();
    app.scope(async || {
        let session = sign_in(&app, &account("Ada", true).await?).await;

        for unknown in ["delete", "Archive", "archive_all", "publish"] {
            app.post("/admin/careless/bulk")
                .with_cookies_from(&session)
                .form([("action", unknown), ("ids[]", "1")])
                .await
                .assert_forbidden();
        }
        assert!(careless.0.lock().unwrap().is_empty(), "the resource was handed nothing");

        app.post("/admin/careless/bulk")
            .with_cookies_from(&session)
            .form([("action", "archive"), ("ids[]", "1")])
            .await
            .assert_redirect_to("/admin/careless");
        assert_eq!(*careless.0.lock().unwrap(), ["archive"]);

        Ok(())
    })
    .await
}
