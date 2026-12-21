//! A resource's list page: who sees it, searching, sorting, paging and bulk actions.

mod common;

use common::*;
use laravel::prelude::Request;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use otwdesign_admin::{Action, Column, ListQuery, Listing, RegistersAdmin, Resource};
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
    let refused = app
        .get("/admin/accounts")
        .with_cookies_from(&sign_in_as_reader(&app, &reader).await)
        .await;
    refused.assert_forbidden();
    assert!(
        !refused.text().contains("ada@example.test"),
        "a refused user sees no rows"
    );

    Ok(())
}

/// A reader's sign-in succeeds, since the site and the admin share users; the admin then refuses.
async fn sign_in_as_reader(app: &Application, reader: &Account) -> TestResponse {
    app.post("/admin/login")
        .form([("email", reader.email.as_str()), ("password", PASSWORD)])
        .await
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
    let attempts: [Vec<(&str, &str)>; 4] = [
        vec![("action", "promote"), ("ids[]", &id)],
        vec![("ids[]", &id)],
        vec![("action", "delete")],
        vec![("action", "delete"), ("ids[]", &too_long)],
    ];

    for attempt in attempts {
        let refused = app
            .post("/admin/accounts/bulk")
            .with_cookies_from(&session)
            .form(attempt.clone())
            .await;
        refused.assert_redirect_to("/admin/accounts");
        let page = visit(&app, &refused, "/admin/accounts").await;
        assert_eq!(page["props"]["admin"]["notice"]["kind"], "error", "{attempt:?}");
        assert_eq!(page["props"]["shown"]["total"], 6, "{attempt:?}");
    }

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
        .with_cookies_from(&sign_in_as_reader(&app, &reader).await)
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

    assert_eq!(Account::query().count().await?, 7, "nobody was deleted");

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
    let refused = app
        .post("/admin/plain/bulk")
        .with_cookies_from(&session)
        .form([("action", "delete"), ("ids[]", "1")])
        .await;
    refused.assert_redirect_to("/admin/plain");
    let after = visit(&app, &refused, "/admin/plain").await;
    assert_eq!(after["props"]["admin"]["notice"]["kind"], "error");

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
