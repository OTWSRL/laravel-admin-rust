//! A package's boxes on the Dashboard: who has them, that none keeps the page or another box waiting, who presses their
//! buttons, and that an application without one has nothing of it.

mod common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use common::*;
use futures_util::StreamExt;
use laravel::db;
use laravel::foundation::ApplicationBuilder;
use laravel::http::{Middleware, Next};
use laravel::model;
use laravel::prelude::{Request, Response};
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use laravel::time::ToSpan;
use laravel_http::axum::body::Body;
use otwdesign_admin::capability::{ACCESS_ADMIN, ADMINISTRATOR, LIST_USERS};
use otwdesign_admin::{
    Access, Action, AdminPage, Answer, Asks, Button, Card, CardItem, Column, DashboardBox, Field, Invalid, ListQuery,
    Listing, Press, RegistersAdmin, Resource,
};
use serde_json::{Value, json};
use spatie_permission::HasRoles;
use tower::ServiceExt;

const BOXES: &str = "/admin/dashboard.boxes";

/// What a box does when it is asked what it shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Does {
    #[default]
    Shows,
    HasNothing,
    Fails,
    PanicsAtOnce,
    PanicsLater,
    /// Never comes to an end, and lets others go on.
    Waits,
    /// Keeps the thread it runs on for this long.
    KeepsItsThread(Duration),
    /// Asks the database server for something that takes it seven seconds.
    AsksForLong,
    /// Shows a field of a kind that no card draws.
    ShowsAFile,
}

/// How many people are on the staff: a list of the application's own, with a button that takes everyone off it.
#[derive(Clone)]
struct Staff {
    id: &'static str,
    capability: &'static str,
    does: Arc<Mutex<Does>>,
    begun: Arc<AtomicUsize>,
    ended: Arc<AtomicUsize>,
    /// Whom to take the Administrator role from before the change begins.
    demote: Arc<Mutex<Option<i64>>>,
}

impl Staff {
    fn new(id: &'static str) -> Self {
        Self {
            id,
            capability: LIST_USERS,
            does: Arc::default(),
            begun: Arc::default(),
            ended: Arc::default(),
            demote: Arc::default(),
        }
    }

    fn does(self, does: Does) -> Self {
        *self.does.lock().unwrap_or_else(PoisonError::into_inner) = does;
        self
    }

    fn for_whoever_has(self, capability: &'static str) -> Self {
        Self { capability, ..self }
    }

    fn begun(&self) -> usize {
        self.begun.load(Ordering::SeqCst)
    }
}

/// Counts when it is dropped, whichever way that came.
struct Ends(Arc<AtomicUsize>);

impl Drop for Ends {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

/// The person whose request it is.
fn who(request: &Request) -> laravel::Result<Access> {
    Access::of(request).ok_or_else(|| laravel::Error::msg("nobody is signed in"))
}

async fn staff() -> laravel::Result<u64> {
    Account::query().filter(Account::staff.eq(true)).count().await
}

impl DashboardBox for Staff {
    fn id(&self) -> &str {
        self.id
    }

    fn title(&self) -> &str {
        "Staff"
    }

    fn capability(&self) -> &str {
        self.capability
    }

    async fn show(&self, request: &Request) -> laravel::Result<Option<Card>> {
        self.begun.fetch_add(1, Ordering::SeqCst);
        let _ends = Ends(Arc::clone(&self.ended));
        let does = *self.does.lock().unwrap_or_else(PoisonError::into_inner);
        match does {
            Does::Shows => {}
            Does::HasNothing => return Ok(None),
            Does::Fails => return Err(laravel::Error::msg("the list of staff is gone")),
            Does::PanicsAtOnce => panic!("a case nobody thought of"),
            Does::PanicsLater => {
                laravel::task::sleep(1.milliseconds()).await;
                panic!("a case nobody thought of");
            }
            Does::Waits => std::future::pending::<()>().await,
            Does::KeepsItsThread(time) => std::thread::sleep(time),
            Does::AsksForLong => {
                let asks = if database().0 == "postgres" {
                    "select pg_sleep(7)"
                } else {
                    "select sleep(7)"
                };
                db::default_connection()?.query(asks).unprepared().await?;
            }
            Does::ShowsAFile => return Ok(Some(Card::new().field(Field::attachment("photo", "Photo")))),
        }
        let how_many = CardItem::new(format!("{} on the staff", staff().await?)).icon("users");
        let how_many = if who(request)?.can("edit_users").await? {
            how_many.to("users?view=staff").read_out("See who is on the staff")
        } else {
            how_many
        };

        Ok(Some(
            Card::new()
                .items([how_many])
                .buttons([Button::new("dismiss", "Dismiss everyone").removes()]),
        ))
    }

    fn asks(&self, action: &str) -> Asks {
        match action {
            "dismiss" => Asks::EachTime,
            _ => Asks::Never,
        }
    }

    async fn press(&self, request: &Request, press: &Press) -> laravel::Result<Answer> {
        assert!(press.id().is_none(), "a box has no record");
        match press.action() {
            "dismiss" if press.value("why").is_empty() => Ok(Answer::refused(Invalid::field("why", "Say why."))),
            "dismiss" => {
                let demote = *self.demote.lock().unwrap_or_else(PoisonError::into_inner);
                if let Some(id) = demote {
                    Account::find(id).await?.unwrap().remove_role(ADMINISTRATOR).await?;
                }
                let everyone = async {
                    db::table("accounts").update(db::values! { staff: false }).await?;
                    Ok(())
                };
                who(request)?.manage(LIST_USERS, "the staff", everyone).await?;

                Ok(Answer::done("Dismissed."))
            }
            "peek" => Ok(Answer::show(Card::new().codes(["shown-once"]))),
            "break" => Err(laravel::Error::msg("the kitchen is on fire")),
            _ => laravel::abort!(404),
        }
    }
}

fn with(boxes: &[Staff]) -> ApplicationBuilder {
    let boxes = boxes.to_vec();

    bare().with_services(move |app| {
        for one in &boxes {
            app.admin().dashboard(one.clone());
        }
    })
}

/// The boxes a person's page has a place for, by id and title.
async fn places(app: &Application, session: &TestResponse) -> Value {
    inertia(app, session, "/admin").await["props"]["boxes"]["boxes"].clone()
}

/// What the boxes answer, in the order they came.
async fn answered(app: &Application, session: &TestResponse) -> Vec<Value> {
    let answer = app.get(BOXES).with_cookies_from(session).await;
    answer.assert_ok();
    lines(&answer.text())
}

fn lines(text: &str) -> Vec<Value> {
    text.lines()
        .map(|line| serde_json::from_str(line).expect("each line is JSON of its own"))
        .collect()
}

fn ids(lines: &[Value]) -> Vec<&str> {
    lines.iter().map(|line| line["id"].as_str().unwrap()).collect()
}

/// Presses `button`, written as `box/action`.
async fn press(app: &Application, session: &TestResponse, button: &str, mut body: Value) -> TestResponse {
    let (one, action) = button.split_once('/').expect("a box and an action");
    body["action"] = json!(action);
    app.post(format!("{BOXES}/{one}"))
        .json(body)
        .with_cookies_from(session)
        .await
}

#[laravel::test]
async fn a_box_is_there_for_whoever_holds_its_capability() -> laravel::Result<()> {
    let app = with(&[Staff::new("staff"), Staff::new("mine").for_whoever_has(ACCESS_ADMIN)]).create();
    app.scope(async || {
        account("Ada", true).await?;
        account("Eve", false).await?.assign_role("editor").await?;
        let (adas, eves) = (enter(&app, "Ada").await, enter(&app, "Eve").await);
        assert_eq!(
            places(&app, &adas).await,
            json!([{ "id": "staff", "title": "Staff" }, { "id": "mine", "title": "Staff" }])
        );
        assert_eq!(
            places(&app, &eves).await,
            json!([{ "id": "mine", "title": "Staff" }]),
            "she may not see who the users are"
        );
        let mut hers = answered(&app, &adas).await;
        hers.sort_by_key(|line| line["id"].as_str().map(ToOwned::to_owned));
        let item = |item: Value| {
            json!({ "parts": [
                { "part": "items", "items": [item] },
                { "part": "buttons", "buttons": [{ "action": "dismiss", "label": "Dismiss everyone", "look": "delete" }] },
            ] })
        };
        let with_a_link = item(json!({
            "label": "1 on the staff",
            "href": "/admin/users?view=staff",
            "says": "See who is on the staff",
            "icon": "users",
        }));
        assert_eq!(
            hers,
            [
                json!({ "id": "mine", "card": with_a_link }),
                json!({ "id": "staff", "card": with_a_link })
            ]
        );
        assert_eq!(
            answered(&app, &eves).await,
            [json!({ "id": "mine", "card": item(json!({ "label": "1 on the staff", "icon": "users" })) })]
        );

        // Nobody else gets as far as a box.
        app.get(BOXES).await.assert_redirect_to("/admin/login");
        let told = app.get(BOXES).header("accept", "application/json").await;
        told.assert_unauthorized();
        account("Zoe", false).await?;
        let zoes = enter(&app, "Zoe").await;
        assert_ne!(app.get(BOXES).with_cookies_from(&zoes).await.status().as_u16(), 200);

        Ok(())
    })
    .await
}

/// Nothing keeps what they answered: neither the browser nor a cache in between, and a proxy hands each line on.
#[laravel::test]
async fn the_answer_is_kept_by_nobody() -> laravel::Result<()> {
    let app = with(&[Staff::new("staff")]).create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let answer = app.get(BOXES).with_cookies_from(&session).await;
        for (header, value) in [
            ("content-type", "application/x-ndjson"),
            ("cache-control", "no-store, private"),
            ("x-accel-buffering", "no"),
        ] {
            assert_eq!(answer.headers()[header], value, "{header}");
        }

        Ok(())
    })
    .await
}

/// The names of the cookies an answer gives the browser, in the alphabet's order.
fn gives(answer: &TestResponse) -> Vec<&str> {
    let given = answer.headers().get_all("set-cookie").iter();
    let mut names: Vec<_> = given
        .map(|cookie| cookie.to_str().unwrap().split('=').next().unwrap())
        .collect();
    names.sort_unstable();

    names
}

/// The page has just given the browser its session, and by the time the boxes answer it may have another one, or none. So
/// their answer gives none: not to whoever is signed in, not where the session is over, and not where "Remember Me" opens
/// a new one. The next page gives it, and so does a button.
#[laravel::test]
async fn what_the_boxes_answer_gives_the_browser_no_session() -> laravel::Result<()> {
    const NONE: [&str; 0] = [];
    const BOTH: [&str; 2] = ["XSRF-TOKEN", "laravel_session"];
    for driver in ["database", "memory", "cookie"] {
        let app = with(&[Staff::new("staff")])
            .with_envs([("SESSION_DRIVER", driver), ("ADMIN_COOKIE_SESSIONS", "true")])
            .create();
        app.scope(async || {
            account("Ada", true).await?;
            let form = [("email", "ada@example.test"), ("password", PASSWORD), ("remember", "1")];
            let entered = app.post("/admin/login").form(form).await;
            let answer = app
                .get(BOXES)
                .header("accept", "application/json")
                .with_cookies_from(&entered)
                .await;
            answer.assert_ok();
            assert_eq!(gives(&answer), NONE, "{driver}: signed in");
            let pressed = press(&app, &entered, "staff/peek", json!({})).await;
            pressed.assert_ok();
            assert_eq!(gives(&pressed), BOTH, "{driver}: a button");

            let remembered = entered.cookie("remember_web").expect("it was asked for");
            let answer = app
                .get(BOXES)
                .header("accept", "application/json")
                .cookie("remember_web", &remembered)
                .await;
            answer.assert_ok();
            assert_eq!(gives(&answer), NONE, "{driver}: let in by \"Remember Me\"");
            let page = app.get("/admin").cookie("remember_web", &remembered).await;
            page.assert_ok();
            assert_eq!(gives(&page), BOTH, "{driver}: the next page");

            let answer = app.get(BOXES).header("accept", "application/json").await;
            answer.assert_unauthorized();
            assert_eq!(gives(&answer), NONE, "{driver}: the session is over");
            let page = app.get("/admin").await;
            page.assert_redirect_to("/admin/login");
            assert_eq!(gives(&page), BOTH, "{driver}: the next page of a guest");

            Ok::<_, laravel::Error>(())
        })
        .await?;
    }

    Ok(())
}

/// What the log names the box in trouble with. Other tests write to the same log.
const ILL: &str = "dashboard_box=\"ill\"";
/// Whoever reads the log empties it, so one test at a time does.
static LOG: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Whatever goes wrong in one box, the page is there and so are the other boxes; and the log says which it was.
#[laravel::test]
async fn a_box_that_cant_say_what_it_shows_is_alone_with_it() -> laravel::Result<()> {
    keep_the_log();
    let _alone = LOG.lock().await;
    let (well, ill) = (Staff::new("well"), Staff::new("ill"));
    // The one in trouble comes first.
    let app = with(&[ill.clone(), well]).create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        for does in [
            Does::Fails,
            Does::PanicsAtOnce,
            Does::PanicsLater,
            Does::Waits,
            Does::ShowsAFile,
        ] {
            let _ = ill.clone().does(does);
            logged("");
            assert_eq!(places(&app, &session).await.as_array().unwrap().len(), 2, "{does:?}");
            let begun = Instant::now();
            let said = answered(&app, &session).await;
            assert_eq!(said.len(), 2, "{does:?}");
            let of = |id: &str| said.iter().find(|line| line["id"] == id).unwrap();
            assert!(of("well")["card"]["parts"].is_array(), "{does:?}");
            assert_eq!(*of("ill"), json!({ "id": "ill", "card": null }), "{does:?}");
            let told = logged(ILL);
            assert_eq!(told.len(), 1, "{does:?}: {told:?}");
            assert!(told[0].contains("a card couldn't be made"), "{told:?}");
            if does == Does::Waits {
                assert_eq!(ids(&said), ["well", "ill"], "the one that waits comes last");
                let took = begun.elapsed();
                assert!(
                    took >= Duration::from_secs(5) && took < Duration::from_secs(8),
                    "{took:?}"
                );
            }
        }
        // One with nothing to show is none that failed. The box still has Ada's turn, and Ben has one of his own.
        let _ = ill.clone().does(Does::HasNothing);
        account("Ben", true).await?;
        let said = answered(&app, &enter(&app, "Ben").await).await;
        assert!(said.contains(&json!({ "id": "ill" })), "{said:?}");
        assert!(logged(ILL).is_empty());

        Ok(())
    })
    .await
}

/// A runtime with threads, as a server has.
fn runs() -> laravel::Result<tokio::runtime::Runtime> {
    Ok(tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()?)
}

const HERE: &str = "http://here.test";

/// An application as it is served, on a database of its own called `name`, with no more than `connections` to it.
async fn served(name: &str, connections: u32, boxes: &[Staff]) -> laravel::Result<Application> {
    served_with(name, connections, boxes, |app| app).await
}

/// The same with what `has` puts into it.
async fn served_with(
    name: &str,
    connections: u32,
    boxes: &[Staff],
    has: impl FnOnce(ApplicationBuilder) -> ApplicationBuilder,
) -> laravel::Result<Application> {
    on_a_database_of_its_own(name).await?;
    let url = if on_a_server() {
        on_the_server(name)
    } else {
        let file = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}.sqlite"));
        format!("sqlite://{}?mode=rwc", file.display())
    };
    let boxes = boxes.to_vec();
    let app = has(Application::configure())
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_env("APP_URL", HERE)
        .with_env("DB_CONNECTION", database().0)
        .with_env("DATABASE_URL", url)
        .with_env("DB_MAX_CONNECTIONS", connections.to_string())
        .with_env("SESSION_DRIVER", "database")
        .with_migrations(migrations())
        .with_auth(|auth, _| {
            auth.session::<model::Users<Account>>();
        })
        .with_providers(|providers| {
            providers.add(otwdesign_admin::service_provider::<Account>());
        })
        .with_services(move |app| {
            for one in &boxes {
                app.admin().dashboard(one.clone());
            }
        })
        .create();
    app.scope(async || {
        app.command("migrate --force").await.assert_exit_code(0);
        for name in ["Ada", "Ben", "Cleo"] {
            account(name, true).await?;
        }

        Ok::<_, laravel::Error>(())
    })
    .await?;

    Ok(app)
}

/// Asks for the boxes as a browser does, and hands the answer over as it arrives.
async fn arrives(app: &Application, session: &TestResponse) -> Body {
    let set = session.headers().get_all("set-cookie").iter();
    let cookies: Vec<_> = set
        .filter_map(|cookie| cookie.to_str().ok()?.split(';').next())
        .collect();
    let request = laravel_http::axum::http::Request::builder()
        .uri(format!("{HERE}{BOXES}"))
        .header("host", "here.test")
        .header("accept", "application/json")
        .header("cookie", cookies.join("; "))
        .body(Body::empty())
        .expect("the request is well formed");
    let answer = app
        .clone()
        .into_router()
        .oneshot(request)
        .await
        .unwrap_or_else(|never| match never {});
    assert_eq!(answer.status().as_u16(), 200);

    answer.into_body()
}

/// Each box is sent as soon as it is there: neither one that waits nor one that keeps its thread holds up another.
///
/// A box that was asked goes on when whoever wanted it has left, and keeps its place: what it asked of the database would
/// go on there too. Whoever left before their turn is asked for nothing. One person has one place, however often they
/// load the page.
#[test]
fn a_slow_box_keeps_none_waiting_and_has_its_places_until_it_is_through() -> laravel::Result<()> {
    runs()?.block_on(async {
        let slow = Staff::new("slow").does(Does::Waits);
        let stuck = Staff::new("stuck").does(Does::KeepsItsThread(Duration::from_secs(2)));
        let app = served("admin_slow_box", 5, &[slow.clone(), stuck, Staff::new("quick")]).await?;
        app.scope(async || {
            let session = enter(&app, "Ada").await;
            let begun = Instant::now();
            let mut body = arrives(&app, &session).await.into_data_stream();
            let mut came = Vec::new();
            for _ in 0..2 {
                let line = body.next().await.expect("a line")?;
                came.push((
                    lines(std::str::from_utf8(&line).unwrap())[0]["id"].clone(),
                    begun.elapsed(),
                ));
            }
            assert_eq!(came[0].0, "quick");
            assert!(came[0].1 < Duration::from_millis(1500), "{came:?}");
            assert_eq!(came[1].0, "stuck");
            assert!(came[1].1 >= Duration::from_secs(2), "{came:?}");
            drop(body);
            // Ada asks four times more and leaves, and so does Ben. One of his finds the second place, and none of hers.
            let bens = enter(&app, "Ben").await;
            for (whose, asked) in [(&session, 1), (&bens, 2)] {
                for _ in 0..4 {
                    let mut body = arrives(&app, whose).await.into_data_stream();
                    assert_eq!(
                        lines(std::str::from_utf8(&body.next().await.expect("a line")?).unwrap())[0]["id"],
                        "quick"
                    );
                }
                tokio::time::sleep(Duration::from_millis(300)).await;
                assert_eq!((slow.begun(), slow.ended.load(Ordering::SeqCst)), (asked, 0));
            }
            // Once it answers again, whoever comes after its time is over is answered.
            let _ = slow.clone().does(Does::Shows);
            tokio::time::sleep(Duration::from_secs(31).saturating_sub(begun.elapsed())).await;
            assert!(
                slow.ended.load(Ordering::SeqCst) >= 1,
                "it is given up after thirty seconds"
            );
            let said = answered(&app, &session).await;
            assert!(said.iter().find(|line| line["id"] == "slow").unwrap()["card"]["parts"].is_array());
            assert_eq!(slow.begun(), 3, "nobody was asked for whoever had left");

            Ok(())
        })
        .await
    })
}

/// However many people open the Dashboard, a box that hangs is asked for two of them at a time, and for each of them
/// once. Whoever doesn't want it is answered as ever.
#[test]
fn a_box_that_hangs_is_asked_for_two_people_at_a_time() -> laravel::Result<()> {
    runs()?.block_on(async {
        let slow = Staff::new("slow").does(Does::Waits);
        let app = served("admin_many_boxes", 3, &[slow.clone(), Staff::new("quick")]).await?;
        app.scope(async || {
            let session = enter(&app, "Ada").await;
            let (bens, cleos) = (enter(&app, "Ben").await, enter(&app, "Cleo").await);
            // Hers are there first, all of them.
            let hers = futures_util::future::join_all((0..12).map(|_| answered(&app, &session)));
            let theirs = async {
                tokio::time::sleep(Duration::from_millis(500)).await;
                assert_eq!(slow.begun(), 1);
                let both = (0..8).map(|n| answered(&app, if n % 2 == 0 { &bens } else { &cleos }));
                futures_util::future::join_all(both).await
            };
            let asks = async {
                let (hers, theirs) = tokio::join!(hers, theirs);
                [hers, theirs].concat()
            };
            let beside = async {
                tokio::time::sleep(Duration::from_millis(1500)).await;
                assert_eq!(slow.begun(), 2);
                for _ in 0..5 {
                    let begun = Instant::now();
                    app.get("/admin/users").with_cookies_from(&session).await.assert_ok();
                    assert!(begun.elapsed() < Duration::from_secs(1), "{:?}", begun.elapsed());
                }
            };
            let (answers, ()) = tokio::join!(asks, beside);
            for said in answers {
                assert_eq!(ids(&said), ["quick", "slow"]);
                assert!(said[0]["card"]["parts"].is_array());
                assert!(said[1]["card"].is_null());
            }

            Ok(())
        })
        .await
    })
}

/// The connection of a customer whose rows are in a database of their own.
const CUSTOMER: &str = "customer";

/// Runs a request that names the customer under the customer's connection.
#[derive(Clone)]
struct ForACustomer;

impl Middleware for ForACustomer {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        if request.header(CUSTOMER).is_some() {
            return Ok(db::using_connection(CUSTOMER, next.run(request)).await);
        }

        Ok(next.run(request).await)
    }
}

/// An application that has a database for a customer: whoever has the same number there is somebody else, and what hangs
/// for the people of the one is there for those of the other.
#[test]
fn a_box_that_hangs_at_one_database_is_asked_for_at_another() -> laravel::Result<()> {
    runs()?.block_on(async {
        let slow = Staff::new("slow").does(Does::Waits);
        let theirs = served("admin_boxes_of_a_customer", 3, &[]).await?;
        let database = &theirs.config().database;
        let customer = database.connections[&database.default].clone();
        let app = served_with("admin_boxes_beside_a_customer", 3, std::slice::from_ref(&slow), |app| {
            app.with_config(move |config, _| {
                config.database.connections.insert(CUSTOMER.into(), customer);
            })
            .with_middleware(|middleware, _| {
                middleware.prepend(ForACustomer);
            })
        })
        .await?;
        let ours = enter(&app, "Ada").await;
        let their_ada = app
            .post("/admin/login")
            .header(CUSTOMER, "1")
            .form([("email", "ada@example.test"), ("password", PASSWORD)])
            .await;
        let bens = enter(&app, "Ben").await;
        let asks = |session, customer: bool| {
            let mut request = app.get(BOXES).with_cookies_from(session);
            if customer {
                request = request.header(CUSTOMER, "1");
            }
            async move {
                request.await.assert_ok();
            }
        };
        let (first, second, third) = (asks(&ours, false), asks(&their_ada, true), asks(&bens, false));
        let counts = async {
            tokio::time::sleep(Duration::from_secs(2)).await;
            slow.begun()
        };
        let (.., begun) = tokio::join!(first, second, third, counts);
        assert_eq!(begun, 3, "one of Ada's here, one of the customer's Ada, and Ben's");

        Ok(())
    })
}

/// How many of a box's long statements the database server is at.
async fn at_the_server() -> laravel::Result<i64> {
    let asks = if database().0 == "postgres" {
        "select count(*) from pg_stat_activity where datname = current_database() and state = 'active' and query = \
         'select pg_sleep(7)'"
    } else {
        "select count(*) from information_schema.processlist where db = database() and info = 'select sleep(7)'"
    };
    let many: Option<i64> = db::default_connection()?.query(asks).scalar().await?;

    Ok(many.unwrap_or_default())
}

/// A statement goes on at the server when nobody waits for it any more, and so its box has two there and no more, however
/// often somebody loads the page and leaves.
#[test]
fn a_box_has_two_statements_at_the_server_however_often_the_page_is_loaded() -> laravel::Result<()> {
    if !on_a_server() {
        return Ok(());
    }
    runs()?.block_on(async {
        let slow = Staff::new("slow").does(Does::AsksForLong);
        let app = served("admin_box_asks_long", 6, &[slow.clone(), Staff::new("quick")]).await?;
        app.scope(async || {
            let sessions = [
                enter(&app, "Ada").await,
                enter(&app, "Ben").await,
                enter(&app, "Cleo").await,
            ];
            let began = Instant::now();
            let mut most = 0;
            for session in sessions.iter().cycle() {
                if began.elapsed() >= Duration::from_secs(6) {
                    break;
                }
                let mut body = arrives(&app, session).await.into_data_stream();
                body.next().await.expect("a line")?;
                drop(body);
                tokio::time::sleep(Duration::from_millis(250)).await;
                most = most.max(at_the_server().await?);
            }
            assert_eq!(most, 2);
            assert_eq!(slow.begun(), 2);

            Ok(())
        })
        .await
    })
}

#[laravel::test]
async fn a_button_does_its_work_and_the_box_is_drawn_as_it_is_now() -> laravel::Result<()> {
    let app = with(&[Staff::new("staff")]).create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        // The password first, each time, and it has to be the right one.
        let asked = press(&app, &session, "staff/dismiss", json!({ "values": { "why": "late" } })).await;
        asked.assert_unprocessable();
        assert_eq!(asked.json()["password"], "Type your password to go on.");
        let wrong = json!({ "values": { "why": "late" }, "password": "\"not mine\"" });
        press(&app, &session, "staff/dismiss", wrong)
            .await
            .assert_unprocessable();
        assert_eq!(staff().await?, 1);

        let mine = format!("\"{PASSWORD}\"");
        let refused = press(&app, &session, "staff/dismiss", json!({ "password": mine })).await;
        refused.assert_unprocessable();
        assert_eq!(refused.json()["errors"], json!({ "why": "Say why." }));
        assert_eq!(staff().await?, 1);

        let sent = json!({ "values": { "why": "late" }, "password": mine });
        let done: Value = press(&app, &session, "staff/dismiss", sent).await.json();
        assert_eq!(done["notice"]["message"], "Dismissed.");
        assert_eq!(done["card"]["parts"][0]["items"][0]["label"], "0 on the staff");
        assert_eq!(staff().await?, 0);

        let shown: Value = press(&app, &session, "staff/peek", json!({})).await.json();
        assert_eq!(
            shown["card"]["parts"],
            json!([{ "part": "codes", "codes": ["shown-once"] }])
        );

        Ok(())
    })
    .await
}

/// A button is for whoever has the box, and a change is held to what they hold as it is made.
#[laravel::test]
async fn nobody_presses_a_button_of_a_box_they_dont_have() -> laravel::Result<()> {
    let staff_box = Staff::new("staff");
    let app = with(std::slice::from_ref(&staff_box)).create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        account("Eve", false).await?.assign_role("editor").await?;
        let (adas, eves) = (enter(&app, "Ada").await, enter(&app, "Eve").await);
        press(&app, &eves, "staff/peek", json!({})).await.assert_forbidden();
        for (nowhere, status) in [
            ("nobodys/peek", 404),
            ("staff/no-such-button", 404),
            ("staff/No Name", 404),
            ("staff/", 404),
            ("staff/break", 500),
        ] {
            let answer = press(&app, &adas, nowhere, json!({})).await;
            assert_eq!(answer.status().as_u16(), status, "{nowhere}");
        }
        let alone = app
            .post(format!("{BOXES}/staff"))
            .header("accept", "application/json")
            .json(json!({ "action": "peek" }))
            .await;
        alone.assert_unauthorized();

        *staff_box.demote.lock().unwrap() = Some(ada.id);
        let sent = json!({ "values": { "why": "late" }, "password": format!("\"{PASSWORD}\"") });
        press(&app, &adas, "staff/dismiss", sent).await.assert_forbidden();
        assert_eq!(staff().await?, 1, "she was no manager any more as it was made");

        Ok(())
    })
    .await
}

/// Where the words of a box lead: to the admin, to the site or to a whole address, and nowhere else.
#[laravel::test]
async fn a_link_leads_to_the_admin_to_the_site_or_to_a_whole_address() -> laravel::Result<()> {
    struct Links;

    impl DashboardBox for Links {
        fn id(&self) -> &str {
            "links"
        }

        fn title(&self) -> &str {
            "Links"
        }

        fn capability(&self) -> &str {
            ACCESS_ADMIN
        }

        async fn show(&self, _: &Request) -> laravel::Result<Option<Card>> {
            let to = |to: &str| CardItem::new("x").to(to);

            Ok(Some(
                Card::new()
                    .items([
                        to("posts?view=draft"),
                        to("print-jobs?s=a:b"),
                        to("/blog/news"),
                        to("https://example.test/a"),
                        to("HTTP://example.test/a"),
                    ])
                    .items([
                        to("//example.test/a"),
                        to("///example.test/a"),
                        to("/\\example.test/a"),
                        to("https:\\\\example.test"),
                        to("/\t/example.test/a"),
                        to("java\nscript:alert(1)"),
                        to("javascript:alert(1)"),
                        to("JavaScript:alert(1)"),
                        to(" javascript:alert(1)"),
                        to("data:text/html,x"),
                        to("mailto:ada@example.test"),
                        to("https:example.test"),
                    ])
                    .row_item("Today", CardItem::new("News").to("settings/reading").warns()),
            ))
        }
    }

    keep_the_log();
    let _alone = LOG.lock().await;
    let app = bare()
        .with_services(|app| {
            app.admin().dashboard(Links);
        })
        .create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let said = answered(&app, &session).await;
        let parts = &said[0]["card"]["parts"];
        let led = |part: usize| -> Vec<Value> {
            let items = parts[part]["items"].as_array().unwrap();
            items.iter().map(|item| item["href"].clone()).collect()
        };
        assert_eq!(
            led(0),
            [
                "/admin/posts?view=draft",
                "/admin/print-jobs?s=a:b",
                "/blog/news",
                "https://example.test/a",
                "HTTP://example.test/a",
            ]
        );
        assert_eq!(
            parts[1]["items"],
            json!(vec![json!({ "label": "x" }); 12]),
            "each is there, as text"
        );
        // The log says whose they are and why, and nothing that stood on the card.
        let told = logged("dashboard_box=\"links\"");
        assert_eq!(told.len(), 3, "{told:?}");
        for why in ["a backslash or a control character", "another host", "of another kind"] {
            assert_eq!(
                told.iter().filter(|line| line.contains(why)).count(),
                1,
                "{why}: {told:?}"
            );
        }
        assert!(!told.iter().any(|line| line.contains("example.test")), "{told:?}");
        assert_eq!(
            parts[2],
            json!({ "part": "item", "label": "Today",
                "item": { "label": "News", "href": "/admin/settings/reading", "warns": true } })
        );
        // A button nobody wrote anything for does nothing.
        let nothing = press(
            &app,
            &session,
            "links/anything",
            json!({ "password": format!("\"{PASSWORD}\"") }),
        )
        .await;
        nothing.assert_status(422);
        assert_eq!(
            nothing.json()["errors"],
            json!({ "_form": "There is nothing to do here." })
        );

        Ok(())
    })
    .await
}

#[laravel::test]
async fn an_application_whose_boxes_cant_be_told_apart_does_not_start() {
    for (boxes, why) in [
        (
            vec![Staff::new("staff"), Staff::new("staff")],
            "two of the admin's dashboard boxes are named `staff`",
        ),
        (
            vec![Staff::new("Our staff")],
            "is named `Our staff`, and needs a name of lowercase letters",
        ),
        (
            vec![Staff::new("staff").for_whoever_has("no_such_thing")],
            "the admin's dashboard box `staff` asks for the capability `no_such_thing`, which isn't registered",
        ),
    ] {
        let said = with(&boxes).create().boot().await.expect_err("it doesn't start");
        assert!(said.to_string().contains(why), "{said}");
    }
}

/// A resource and a page that may be anywhere.
struct At(&'static str);

impl Resource for At {
    fn slug(&self) -> &str {
        self.0
    }

    fn label(&self) -> &str {
        "Boards"
    }

    fn capability(&self, _: Action<'_>) -> &str {
        ACCESS_ADMIN
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("name", "Name")]
    }

    async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
        Ok(Listing::default())
    }
}

impl AdminPage for At {
    fn slug(&self) -> &str {
        self.0
    }

    fn label(&self) -> &str {
        "Board"
    }

    fn capability(&self) -> &str {
        ACCESS_ADMIN
    }

    async fn show(&self, _: &Request) -> laravel::Result<Card> {
        Ok(Card::new().text("Nothing."))
    }
}

/// The boxes have an address that no list and no page can have: an application that has either at `dashboard` has both, and
/// the boxes too.
#[laravel::test]
async fn a_list_or_a_page_named_dashboard_stands_beside_the_boxes() -> laravel::Result<()> {
    let has = |list: bool| {
        with(&[Staff::new("staff")]).with_services(move |app| {
            if list {
                app.admin().resource(At("dashboard"));
            } else {
                app.admin().page(At("dashboard"));
            }
        })
    };
    for (list, component) in [(true, "List"), (false, "Panel")] {
        let app = has(list).create();
        app.scope(async || {
            account("Ada", true).await?.assign_role("administrator").await?;
            let session = enter(&app, "Ada").await;
            let page = inertia(&app, &session, "/admin/dashboard").await;
            assert_eq!(page["component"], component);
            let said = answered(&app, &session).await;
            assert_eq!(ids(&said), ["staff"], "{component}");
            press(&app, &session, "staff/peek", json!({})).await.assert_ok();

            laravel::Result::<()>::Ok(())
        })
        .await?;
    }

    Ok(())
}

/// Without a box the page says nothing of boxes, and their address is nobody's.
#[laravel::test(app = create)]
async fn without_a_box_there_is_none(app: Application) -> laravel::Result<()> {
    account("Ada", true).await?;
    let session = enter(&app, "Ada").await;
    let page = inertia(&app, &session, "/admin").await;
    let props: Vec<_> = page["props"].as_object().unwrap().keys().collect();
    assert!(!props.iter().any(|key| *key == "boxes"), "{props:?}");
    app.get(BOXES).with_cookies_from(&session).await.assert_not_found();
    press(&app, &session, "staff/peek", json!({})).await.assert_not_found();

    Ok(())
}
