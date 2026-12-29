//! A package's own page in the admin's frame: one that a card draws (`AdminPage`), and one with HTML
//! of the package's own (`framed`).

mod common;
#[path = "common/step.rs"]
mod step;

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use common::*;
use laravel::container::Registrar;
use laravel::db;
use laravel::foundation::ApplicationBuilder;
use laravel::prelude::*;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use laravel::time::ToSpan;
use laravel::view::Html;
use otwdesign_admin::{
    Access, AdminPage, Answer, Asks, Button, Card, Field, Framed, Invalid, Notice, Press, RegistersAdmin, authorize,
    framed,
};
use serde_json::{Value, json};
use spatie_permission::HasRoles;
use step::{Browser, CODE, RIGHT, Step, marked, with_step};

/// What the page's own code does when it is asked something.
#[derive(Clone, Copy, Default, PartialEq)]
enum Does {
    #[default]
    Answers,
    Fails,
    Hangs,
    Panics,
    /// `abort!` with this.
    Says(u16),
}

impl Does {
    async fn run(self) -> laravel::Result<()> {
        match self {
            Self::Answers => Ok(()),
            Self::Fails => Err(laravel::Error::msg("the till is on fire")),
            Self::Hangs => std::future::pending().await,
            Self::Panics => panic!("the till fell over"),
            Self::Says(status) => Err(laravel::abort_with(status, "Not here.")),
        }
    }
}

#[derive(Default)]
struct State {
    show: Does,
    press: Does,
    asks: Option<Asks>,
    managers_only: bool,
    shown: usize,
    done: Vec<String>,
}

/// What was sold, on a page of its own. What it is asked is noted.
#[derive(Clone, Default)]
struct Sales(Arc<Mutex<State>>);

impl Sales {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn done(&self) -> Vec<String> {
        std::mem::take(&mut self.state().done)
    }
}

impl AdminPage for Sales {
    fn slug(&self) -> &str {
        "sales"
    }

    fn label(&self) -> &str {
        "Sales"
    }

    fn title(&self) -> &str {
        "What was sold"
    }

    fn capability(&self) -> &str {
        "see_sales"
    }

    fn managers_only(&self) -> bool {
        self.state().managers_only
    }

    fn asks(&self, _: &str) -> Asks {
        self.state().asks.unwrap_or(Asks::Never)
    }

    async fn show(&self, request: &Request) -> laravel::Result<Card> {
        let does = self.state().show;
        does.run().await?;
        self.state().shown += 1;
        let year = request.uri().query().unwrap_or("all of them").to_owned();

        Ok(Card::new()
            .row("Years", year, None)
            .field(Field::text("note", "Note"))
            .buttons([Button::new("close", "Close the books").primary()]))
    }

    async fn press(&self, _: &Request, press: &Press) -> laravel::Result<Answer> {
        let does = self.state().press;
        does.run().await?;
        self.state()
            .done
            .push(format!("{} {:?} {}", press.action(), press.id(), press.value("note")));

        Ok(match press.value("note") {
            "no" => Answer::refused(Invalid::field("note", "Not that.")),
            "leave" => Answer::to_list("Closed."),
            "afresh" => Answer::afresh(),
            _ => Answer::done("Closed."),
        })
    }
}

fn with(sales: &Sales) -> ApplicationBuilder {
    let sales = sales.clone();

    bare().with_services(move |app| {
        app.admin().capability("see_sales", "See the sales");
        app.admin().page(sales.clone()).icon("chart").order(5);
    })
}

async fn press(app: &Application, session: &TestResponse, path: &str, body: Value) -> TestResponse {
    app.post(path).json(body).with_cookies_from(session).await
}

fn status(response: &TestResponse) -> u16 {
    response.status().as_u16()
}

/// Held by a test that reads the log: it is one for the whole file.
static READS_THE_LOG: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[laravel::test]
async fn a_page_of_a_package_s_own_is_in_the_frame_and_in_the_menu() -> laravel::Result<()> {
    let sales = Sales::default();
    let app = with(&sales).create();
    app.scope(async || {
        account("Ada", true).await?;
        let guest = app.get("/admin/sales").await;
        guest.assert_redirect_to("/admin/login");
        // She comes back to it, with what stood behind its `?`.
        let session = enter(&app, "Ada").await;
        let page = inertia(&app, &session, "/admin/sales?year=2026&of=a%26b").await;
        assert_eq!(
            (&page["component"], &page["props"]["title"], &page["props"]["draw"]),
            (&json!("Panel"), &json!("What was sold"), &json!("sections"))
        );
        let options = &page["props"]["options"];
        assert_eq!(options["to"], "/admin/sales?year=2026&of=a%26b");
        assert_eq!(options["sections"][0]["card"]["parts"][0]["text"], "year=2026&of=a%26b");
        assert_eq!(options["sections"][0]["label"], "What was sold");
        assert!(options.get("back").is_none());
        // Its item has the shorter name, and stands where the package put it.
        let items = page["props"]["admin"]["menu"].as_array().unwrap();
        let item = items.iter().find(|item| item["label"] == "Sales").expect("its item");
        assert!(item.to_string().contains("sales"), "{item}");

        // What the admin's own pages are behind, this one is behind.
        let shown = app.get("/admin/sales").with_cookies_from(&session).await;
        assert_eq!(shown.header("cache-control"), Some("no-store, private"));
        assert_eq!(shown.header("x-frame-options"), Some("DENY"));
        app.post("/admin/sales")
            .json(json!({ "action": "close" }))
            .with_cookies_from(&session)
            .header("origin", "https://evil.example")
            .header("sec-fetch-site", "cross-site")
            .await
            .assert_forbidden();
        assert!(sales.done().is_empty());

        Ok(())
    })
    .await
}

#[laravel::test]
async fn only_who_may_see_a_page_sees_it_or_presses_anything_on_it() -> laravel::Result<()> {
    let sales = Sales::default();
    let app = with(&sales).create();
    app.scope(async || {
        account("Ada", true).await?;
        role_with("stranger", &["access_admin"]).await?;
        role_with("seller", &["access_admin", "see_sales"]).await?;
        account_as("Bob", "stranger").await?;
        account_as("Eve", "seller").await?;
        // Holds the page's own capability and may not enter the admin.
        let out = account("Out", false).await?;
        out.give_permission_to("see_sales").await?;

        let bob = enter(&app, "Bob").await;
        let close = json!({ "action": "close" });
        assert_eq!(status(&app.get("/admin/sales").with_cookies_from(&bob).await), 403);
        assert_eq!(status(&press(&app, &bob, "/admin/sales", close.clone()).await), 403);
        app.get("/admin/sales").acting_as(&out).await.assert_forbidden();
        assert_eq!(sales.state().shown, 0, "nothing was read for whoever may not see it");
        let home = inertia(&app, &bob, "/admin").await;
        assert!(!home["props"]["admin"]["menu"].to_string().contains("Sales"));

        let eve = enter(&app, "Eve").await;
        let page = inertia(&app, &eve, "/admin/sales").await;
        assert!(page["props"]["admin"]["menu"].to_string().contains("Sales"));
        press(&app, &eve, "/admin/sales", close.clone()).await.assert_ok();
        assert_eq!(sales.done().len(), 1);

        // What she lost since she opened it counts.
        named("Eve").await?.sync_roles(["stranger"]).await?;
        assert_eq!(status(&press(&app, &eve, "/admin/sales", close).await), 403);
        assert!(sales.done().is_empty());

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_page_for_managers_is_for_nobody_else() -> laravel::Result<()> {
    let sales = Sales::default();
    sales.state().managers_only = true;
    let app = with(&sales).create();
    app.scope(async || {
        account("Ada", true).await?;
        role_with("seller", &["access_admin", "see_sales"]).await?;
        account_as("Eve", "seller").await?;
        let eve = enter(&app, "Eve").await;
        assert_eq!(status(&app.get("/admin/sales").with_cookies_from(&eve).await), 403);
        let pressed = press(&app, &eve, "/admin/sales", json!({ "action": "close" })).await;
        assert_eq!(status(&pressed), 403);
        let home = inertia(&app, &eve, "/admin").await;
        assert!(!home["props"]["admin"]["menu"].to_string().contains("Sales"));
        assert!(sales.done().is_empty());

        let ada = enter(&app, "Ada").await;
        inertia(&app, &ada, "/admin/sales").await;

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_button_of_a_page_is_pressed_and_answered() -> laravel::Result<()> {
    let sales = Sales::default();
    let app = with(&sales).create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let close = async |note: &str| {
            press(
                &app,
                &session,
                "/admin/sales?year=2025",
                json!({ "action": "close", "values": { "note": note } }),
            )
            .await
        };
        let answer = close("well").await;
        answer.assert_ok();
        let told: Value = answer.json();
        assert_eq!(told["notice"], json!({ "kind": "success", "message": "Closed." }));
        assert_eq!(
            told["card"]["parts"][0]["text"], "year=2025",
            "it is asked again at the address it was opened under"
        );
        assert_eq!(sales.done(), ["close None well"]);

        let refused = close("no").await;
        assert_eq!(status(&refused), 422);
        assert_eq!(refused.json()["errors"], json!({ "note": "Not that." }));
        // A page has no list to leave for: it stays, and says what was done.
        let stays = close("leave").await.json();
        assert!(stays.get("leave").is_none());
        assert_eq!(stays["notice"]["message"], "Closed.");
        assert_eq!(close("afresh").await.json(), json!({ "leave": "" }));

        // What isn't an action, or a text a box could hold, gets no further.
        sales.done();
        let long = "x".repeat(1001);
        let many: serde_json::Map<String, Value> = (0..21).map(|at| (format!("k{at}"), json!("v"))).collect();
        for (body, answer) in [
            (json!({}), 404),
            (json!({ "action": "__proto__" }), 404),
            (json!({ "action": "close", "values": { "note": long } }), 422),
            (json!({ "action": "close", "values": { "note": "a\u{0}b" } }), 422),
            (json!({ "action": "close", "values": many }), 422),
        ] {
            let told = press(&app, &session, "/admin/sales", body.clone()).await;
            assert_eq!(status(&told), answer, "{body}");
        }
        assert!(sales.done().is_empty());

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_button_of_a_page_asks_for_the_password_as_the_page_says() -> laravel::Result<()> {
    let sales = Sales::default();
    sales.state().asks = Some(Asks::EachTime);
    let app = with(&sales).create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let wanted = async |body: Value| press(&app, &session, "/admin/sales", body).await.json()["password"].clone();
        let typed = |password: &str| json!({ "action": "close", "password": serde_json::to_string(password).unwrap() });
        assert_eq!(
            wanted(json!({ "action": "close" })).await,
            "Type your password to go on."
        );
        assert_eq!(wanted(typed("not hers")).await, "That isn't your password.");
        assert!(sales.done().is_empty());
        assert_eq!(wanted(typed(PASSWORD)).await, Value::Null);
        assert_eq!(sales.done().len(), 1);

        sales.state().asks = Some(Asks::Lately);
        assert_eq!(wanted(json!({ "action": "close" })).await, Value::Null);
        app.travel(16.minutes());
        assert_eq!(
            wanted(json!({ "action": "close" })).await,
            "Type your password to go on."
        );
        assert_eq!(sales.done().len(), 1);

        Ok(())
    })
    .await
}

/// A page's own code, in its worst moods, and a frame that stands all the same.
#[laravel::test]
async fn a_page_that_fails_hangs_or_panics_says_so_in_its_place() -> laravel::Result<()> {
    keep_the_log();
    let _log = READS_THE_LOG.lock().await;
    let sales = Sales::default();
    let app = with(&sales).create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        for does in [Does::Fails, Does::Hangs, Does::Panics, Does::Says(500), Does::Says(409)] {
            logged("");
            sales.state().show = does;
            let began = std::time::Instant::now();
            let page = inertia(&app, &session, "/admin/sales").await;
            assert_eq!(page["props"]["title"], "What was sold");
            assert!(page["props"]["options"]["sections"][0]["card"].is_null());
            assert!(!page.to_string().contains("on fire"));
            assert!(began.elapsed().as_secs() < 9);
            let said = warned("Admin: a card couldn't be made");
            assert_eq!(said.len(), 1, "{said:?}");
            assert!(said[0].contains("sales"), "{said:?}");
        }
        // These two are what the visit is answered with.
        for status in [403, 404] {
            sales.state().show = Does::Says(status);
            let refused = app.get("/admin/sales").with_cookies_from(&session).await;
            assert_eq!(self::status(&refused), status);
        }
        sales.state().show = Does::Answers;
        for (does, answer) in [
            (Does::Fails, 500),
            (Does::Panics, 500),
            (Does::Says(403), 403),
            (Does::Says(404), 404),
        ] {
            sales.state().press = does;
            let told = press(&app, &session, "/admin/sales", json!({ "action": "close" })).await;
            assert_eq!(status(&told), answer);
        }

        Ok(())
    })
    .await
}

// ── What is refused at the start ────────────────────────────────────────────────────────────────

/// A page of which only what it is called matters.
struct Plain(&'static str, &'static str);

impl AdminPage for Plain {
    fn slug(&self) -> &str {
        self.0
    }

    fn label(&self) -> &str {
        "Plain"
    }

    fn capability(&self) -> &str {
        self.1
    }

    async fn show(&self, _: &Request) -> laravel::Result<Card> {
        Ok(Card::new().text("Nothing."))
    }
}

#[laravel::test]
async fn the_application_does_not_start_with_a_page_it_can_not_show() {
    let problem = async |build: fn(&mut Registrar)| {
        let error = bare().with_services(build).create().boot().await.err()?.to_string();

        Some(
            error
                .split_once("failed: ")
                .map_or(error.clone(), |(_, problem)| problem.to_owned()),
        )
    };
    assert_eq!(
        problem(|app| {
            app.admin().page(Plain("plain", "access_admin"));
        })
        .await,
        None
    );
    for (build, said) in [
        (
            (|app| {
                app.admin().page(Plain("sales/{year}", "access_admin"));
            }) as fn(&mut Registrar),
            "sales/{year}",
        ),
        (
            |app| {
                app.admin().page(Plain("sales", "access_admin"));
                app.admin().page(Plain("sales", "access_admin"));
            },
            "sales",
        ),
        (
            |app| {
                app.admin().page(Plain("login", "access_admin"));
            },
            "where a resource or one of the admin's own pages is",
        ),
        (
            |app| {
                app.admin().page(Plain("users", "access_admin"));
            },
            "where a resource or one of the admin's own pages is",
        ),
        (
            |app| {
                app.admin().page(Plain("sales", "see_saels"));
            },
            "asks for the capability `see_saels`, which isn't registered",
        ),
    ] {
        let problem = problem(build).await.expect("it is refused");
        assert!(problem.contains(said), "{problem}");
    }
}

/// A page nobody added has no address, and a page has no address but its own.
#[laravel::test]
async fn a_page_is_at_its_own_address_and_no_other() -> laravel::Result<()> {
    let app = bare().create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        assert_eq!(status(&app.get("/admin/sales").with_cookies_from(&session).await), 404);
        assert_eq!(
            status(&press(&app, &session, "/admin/sales", json!({ "action": "close" })).await),
            404
        );

        Ok::<_, laravel::Error>(())
    })
    .await?;

    let app = with(&Sales::default()).create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        assert_eq!(
            status(&app.get("/admin/sales/2026").with_cookies_from(&session).await),
            404
        );
        inertia(&app, &session, "/admin/accounts").await;

        Ok(())
    })
    .await
}

// ── HTML of a package's own ─────────────────────────────────────────────────────────────────────

const HTML: &str = "<p id=\"map\">Müller &amp; Söhne</p><script>steal()</script>";

async fn map(request: Request) -> laravel::Result<Framed> {
    authorize(&request, "see_sales").await?;

    Ok(framed("Sales <b>map</b>", Html::raw(HTML))
        .style("shop", "map.css")
        .style("shop", "nowhere.css")
        .script("shop", "map.js")
        .script("nobody", "map.js"))
}

async fn plain(request: Request) -> laravel::Result<Framed> {
    authorize(&request, "see_sales").await?;

    Ok(framed("Plain", Html::raw("")))
}

async fn save(request: Request) -> laravel::Result<Redirect> {
    authorize(&request, "see_sales").await?;
    Notice::error("Saved, all but one.").on_next_page(&request)?;

    Ok(Redirect::to("/admin/sales-map"))
}

fn with_a_map() -> Application {
    bare()
        .with_services(|app| {
            app.routing().assets("shop", laravel::embed!("tests/common/shop"));
            app.admin().capability("see_sales", "See the sales");
            app.admin().menu("Sales map", "sales-map").capability("see_sales");
            app.admin().routes(|route| {
                route.get("/sales-map", map);
                route.post("/sales-map", save);
                route.get("/sales-map/{year}", plain);
            });
        })
        .create()
}

#[laravel::test(app = with_a_map)]
async fn html_of_a_package_s_own_is_put_into_the_frame(app: Application) -> laravel::Result<()> {
    keep_the_log();
    let _log = READS_THE_LOG.lock().await;
    account("Ada", true).await?;
    let session = enter(&app, "Ada").await;
    logged("");
    let page = inertia(&app, &session, "/admin/sales-map").await;
    let props = &page["props"];
    assert_eq!(
        (&page["component"], &props["title"], &props["draw"]),
        (&json!("Panel"), &json!("Sales <b>map</b>"), &json!("framed"))
    );
    // It is drawn by a file of the admin's own that no other page names.
    let src = props["src"].as_str().unwrap();
    assert!(src.starts_with("/vendor/admin/frame.js?id="), "{src}");
    app.get(src).await.assert_ok();
    assert_eq!(props["options"]["html"], HTML);
    assert!(props["admin"]["menu"].to_string().contains("sales-map"));

    // A file that nothing serves is left out, and the log names it.
    let one = |kind: &str| -> String {
        let files = props["options"][kind].as_array().unwrap();
        assert_eq!(files.len(), 1, "{files:?}");
        files[0].as_str().unwrap().to_owned()
    };
    for (kind, file) in [
        ("styles", "/vendor/shop/map.css?id="),
        ("scripts", "/vendor/shop/map.js?id="),
    ] {
        let address = one(kind);
        assert!(address.starts_with(file), "{address}");
        app.get(&address).await.assert_ok();
    }
    let said = warned("names a file that nothing serves");
    assert_eq!(said.len(), 2, "{said:?}");
    assert!(
        said[0].contains("nowhere.css") && said[1].contains("nobody"),
        "{said:?}"
    );

    // One without files names none, and an address below it is the route's own to answer.
    let below = inertia(&app, &session, "/admin/sales-map/2026").await;
    assert_eq!(below["props"]["options"], json!({ "html": "" }));

    // In a whole document the HTML stands as data: nothing in it closes the element that holds it.
    let whole = app.get("/admin/sales-map").with_cookies_from(&session).await.text();
    assert!(
        !whole.contains("<script>steal()"),
        "the HTML is in the document as it is"
    );

    Ok(())
}

#[laravel::test(app = with_a_map)]
async fn what_a_page_s_own_form_did_is_said_on_the_next_page(app: Application) -> laravel::Result<()> {
    account("Ada", true).await?;
    let session = enter(&app, "Ada").await;
    let saved = app.post("/admin/sales-map").with_cookies_from(&session).await;
    saved.assert_redirect_to("/admin/sales-map");
    let page = inertia(&app, &saved, "/admin/sales-map").await;
    assert_eq!(
        page["props"]["admin"]["notice"],
        json!({ "kind": "error", "message": "Saved, all but one." })
    );
    // Once.
    let page = inertia(&app, &saved, "/admin/sales-map").await;
    assert!(page["props"]["admin"]["notice"].is_null());

    Ok(())
}

// ── What it costs ───────────────────────────────────────────────────────────────────────────────

/// Every statement run since the last look.
#[derive(Clone, Default)]
struct Queries(Arc<Mutex<Vec<String>>>);

impl Queries {
    fn listen() -> Self {
        let queries = Self::default();
        let seen = queries.clone();
        db::listen(move |query| {
            seen.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(query.sql.clone());
        });

        queries
    }

    fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// A page of a package's own costs what every page of the admin does and what it reads itself: the
/// first page of the admin's runs as many. The other pages carry its item in the menu.
#[laravel::test]
async fn a_page_costs_what_it_reads_itself_and_the_other_pages_its_item() -> laravel::Result<()> {
    let measured = async |app: Application| -> laravel::Result<Vec<(usize, usize)>> {
        app.scope(async || {
            account("Ada", true).await?;
            let session = enter(&app, "Ada").await;
            inertia(&app, &session, "/admin").await;
            // Beside a sign-in's answer runs a look at how the password came, which nobody waits for.
            laravel::task::sleep(500.milliseconds()).await;
            let queries = Queries::listen();
            let mut cost = Vec::new();
            for path in ["/admin/packages", "/admin/users", "/admin/accounts", "/admin/sales"] {
                if app.get(path).with_cookies_from(&session).await.status() != 200 {
                    continue;
                }
                queries.take();
                let page = inertia(&app, &session, path).await;
                cost.push((queries.take().len(), page.to_string().len()));
            }

            Ok(cost)
        })
        .await
    };
    let without = measured(bare().create()).await?;
    let with = measured(with(&Sales::default()).create()).await?;
    println!("statements and bytes of page data, without a page and with one: {without:?} {with:?}");
    assert_eq!((without.len(), with.len()), (3, 4));
    for (without, with) in without.iter().zip(&with) {
        assert_eq!(without.0, with.0, "another page runs other statements");
        assert!(with.1 - without.1 < 100, "{} bytes more", with.1 - without.1);
    }
    let packages = with[0].0;
    assert_eq!(with[3].0, packages, "it runs what a page that reads nothing does");

    Ok(())
}

/// The change a page makes is asked for the person's rights once more, right before it.
#[laravel::test]
async fn what_somebody_lost_while_their_change_was_on_its_way_counts() -> laravel::Result<()> {
    struct Till;

    impl AdminPage for Till {
        fn slug(&self) -> &str {
            "till"
        }

        fn label(&self) -> &str {
            "Till"
        }

        fn capability(&self) -> &str {
            "see_sales"
        }

        fn asks(&self, _: &str) -> Asks {
            Asks::Never
        }

        async fn show(&self, _: &Request) -> laravel::Result<Card> {
            Ok(Card::new().text("Open."))
        }

        async fn press(&self, request: &Request, _: &Press) -> laravel::Result<Answer> {
            // A colleague is quicker.
            named("Eve").await?.sync_roles(["stranger"]).await?;
            let access = Access::of(request).expect("an admin route").clone();
            let _ = access
                .made_within(5, async |_| {
                    db::table("accounts")
                        .filter(db::col("name").eq("Eve"))
                        .update(db::values! { staff: true })
                        .await?;
                    if !access.now::<Account>().await?.can("see_sales").await? {
                        laravel::abort!(403);
                    }

                    Ok(())
                })
                .await?;

            Ok(Answer::done("Closed."))
        }
    }

    let app = bare()
        .with_services(|app| {
            app.admin().capability("see_sales", "See the sales");
            app.admin().page(Till);
        })
        .create();
    app.scope(async || {
        role_with("stranger", &["access_admin"]).await?;
        role_with("seller", &["access_admin", "see_sales"]).await?;
        account_as("Eve", "seller").await?;
        let eve = enter(&app, "Eve").await;
        let pressed = press(&app, &eve, "/admin/till", json!({ "action": "close" })).await;
        assert_eq!(status(&pressed), 403);
        assert!(!named("Eve").await?.staff, "nothing was written");

        Ok(())
    })
    .await
}

// ── Behind the step after the password ──────────────────────────────────────────────────────────

/// A till that writes down who closed it: the change every one of these ways makes.
struct Till;

impl Till {
    async fn closed_by(request: &Request) -> laravel::Result<()> {
        let Some(access) = Access::of(request) else {
            laravel::abort!(403)
        };
        db::transaction(async |_| {
            if !access.now::<Account>().await?.can("see_sales").await? {
                laravel::abort!(403);
            }
            db::table("accounts")
                .filter(db::col("name").eq("Till"))
                .update(db::values! { staff: true })
                .await
        })
        .await?;

        Ok(())
    }

    async fn is_closed() -> laravel::Result<bool> {
        Ok(named("Till").await?.staff)
    }
}

impl AdminPage for Till {
    fn slug(&self) -> &str {
        "till"
    }

    fn label(&self) -> &str {
        "Till"
    }

    fn capability(&self) -> &str {
        "see_sales"
    }

    fn asks(&self, _: &str) -> Asks {
        Asks::Never
    }

    async fn show(&self, _: &Request) -> laravel::Result<Card> {
        Ok(Card::new().text("What is in the till."))
    }

    async fn press(&self, request: &Request, _: &Press) -> laravel::Result<Answer> {
        Self::closed_by(request).await?;

        Ok(Answer::done("Closed."))
    }
}

/// A site with a step after the password, whose package has a page of each kind: one that a card draws, one with HTML of
/// its own and a form in it, and one without the frame (`/of-a-package`).
fn with_a_step_and_pages(step: &Step) -> Application {
    with_step(step)
        .with_services(|app| {
            app.routing().assets("shop", laravel::embed!("tests/common/shop"));
            app.admin().capability("see_sales", "See the sales");
            app.admin().page(Till);
            app.admin().routes(|route| {
                route.get("/sales-map", map);
                route.post("/sales-map", async |request: Request| -> laravel::Result<Redirect> {
                    Till::closed_by(&request).await?;

                    Ok(Redirect::to("/admin/sales-map"))
                });
            });
        })
        .create()
}

/// Each page with something that nobody reads before the code.
const PAGES: [(&str, &str); 3] = [
    ("/admin/till", "What is in the till."),
    ("/admin/sales-map", "Müller"),
    ("/admin/of-a-package", "of the admin's"),
];

/// A browser in which Ada typed her code a moment ago, under a mark that is no longer hers.
async fn whose_code_counts_no_more<'a>(
    app: &'a Application,
    step: &Step,
    ada: &Account,
) -> laravel::Result<Browser<'a>> {
    marked(ada.id, "first").await?;
    let mut browser = Browser::new(app);
    browser.sign_in(ada, false).await.assert_redirect_to(CODE);
    browser.type_code(RIGHT).await.assert_redirect_to("/admin");
    browser.get("/admin").await.assert_ok();
    marked(ada.id, "second").await?;
    step.heard();

    Ok(browser)
}

/// Whoever has to type a code again does so before the next page of a package's own, and comes back to it: opened by its
/// address, by a visit inside the admin, and by a script, which is told so.
#[laravel::test]
async fn a_code_that_counts_no_more_is_asked_for_before_the_page_and_leads_back_to_it() -> laravel::Result<()> {
    let step = Step::default();
    let app = with_a_step_and_pages(&step);
    app.scope(async || {
        let ada = account("Ada", true).await?;
        step.state().marks = true;
        step.clone().asks(&ada);
        let version = admin_version(&app).await;
        for (page, secret) in PAGES {
            let mut browser = whose_code_counts_no_more(&app, &step, &ada).await?;
            app.travel(16.minutes());
            let script = app.get(page).header("accept", "application/json");
            let refused = browser.send(script).await;
            assert_eq!(status(refused), 401, "{page}");
            assert!(!refused.text().contains(secret), "{page}");
            let visit = app
                .get(page)
                .header("x-inertia", "true")
                .header("x-inertia-version", &version);
            let sent = browser.send(visit).await;
            assert_eq!(status(sent), 409, "{page}");
            assert!(
                sent.header("x-inertia-location").is_some_and(|to| to.ends_with(CODE)),
                "{page}"
            );
            let sent = browser.get(page).await;
            sent.assert_redirect_to(CODE);
            assert!(!sent.text().contains(secret), "{page}");
            // A wrong code leads nowhere.
            browser.type_code("111111").await;
            browser.get(page).await.assert_redirect_to(CODE);
            browser.type_code(RIGHT).await.assert_redirect_to(page);
            let shown = browser.get(page).await;
            shown.assert_ok();
            assert!(shown.text().contains(secret), "{page}: {}", shown.text());
        }

        Ok(())
    })
    .await
}

/// What such a page changes asks at once, within the quarter of an hour that pages are still read in.
#[laravel::test]
async fn nothing_is_changed_from_a_page_by_a_code_that_counts_no_more() -> laravel::Result<()> {
    let step = Step::default();
    let app = with_a_step_and_pages(&step);
    app.scope(async || {
        let ada = account("Ada", true).await?;
        account("Till", false).await?;
        step.state().marks = true;
        step.clone().asks(&ada);
        for page in ["/admin/till", "/admin/sales-map"] {
            for script in [true, false] {
                let what = format!("{page}, by a script: {script}");
                let mut browser = whose_code_counts_no_more(&app, &step, &ada).await?;
                browser.get(page).await.assert_ok();
                let sends = || {
                    app.post(page)
                        .json(json!({ "action": "close" }))
                        .header("referer", format!("http://localhost{page}"))
                        .header("accept", if script { "application/json" } else { "text/html" })
                };
                let refused = browser.send(sends()).await;
                if script {
                    assert_eq!(status(refused), 401, "{what}");
                    browser.get(page).await.assert_redirect_to(CODE);
                } else {
                    refused.assert_redirect_to(CODE);
                }
                assert!(!Till::is_closed().await?, "{what}");
                browser.type_code(RIGHT).await.assert_redirect_to(page);
                let done = status(browser.send(sends()).await);
                assert!(done < 400, "{what}: {done}");
                assert!(Till::is_closed().await?, "{what}");
                db::table("accounts")
                    .filter(db::col("name").eq("Till"))
                    .update(db::values! { staff: false })
                    .await?;
            }
        }

        Ok(())
    })
    .await
}
