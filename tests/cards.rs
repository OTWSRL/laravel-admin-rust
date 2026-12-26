//! What a resource may have beside its list and its form: fields that show for a choice, the
//! person's password with each change, changes for managers alone, a card with buttons, and a page
//! for a record that is looked at and not changed.

mod common;

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use common::*;
use laravel::db;
use laravel::foundation::ApplicationBuilder;
use laravel::prelude::Request;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use laravel::time::ToSpan;
use otwdesign_admin::{
    Access, Action, Answer, Asks, BulkAction, Button, Card, Column, Field, Invalid, ListQuery, Listing, Notice, Press,
    RegistersAdmin, Resource, Row, Uploads, Values, When,
};
use serde_json::{Value, json};
use spatie_permission::{HasRoles, PermissionRegistrar};

/// What another package's code may do when it is asked something.
#[derive(Clone, Copy, Default, PartialEq)]
enum Does {
    #[default]
    Answers,
    Nothing,
    Fails,
    Hangs,
    Panics,
    /// What was to be done once it is kept.
    FailsAfterwards,
}

impl Does {
    async fn run(self) -> laravel::Result<()> {
        match self {
            Self::Answers | Self::Nothing => Ok(()),
            Self::Fails => Err(laravel::Error::msg("the shed is on fire")),
            Self::Hangs => std::future::pending().await,
            Self::Panics => panic!("a rake fell over"),
            Self::FailsAfterwards => {
                db::after_commit(|| async { Err(laravel::Error::msg("nobody is at the shed to be told")) }).await
            }
        }
    }
}

/// What a colleague does to somebody whose request is on its way.
#[derive(Clone, Copy, Debug)]
enum Meanwhile {
    /// Gives them a role that may do everything here and manages nobody.
    Gardener,
    /// Takes what this needs from the Administrator role. They manage users still.
    NotThis,
    NewPassword,
    Deleted,
}

#[derive(Default)]
struct State {
    asks: Option<Asks>,
    press_asks: Option<Asks>,
    managers_only: bool,
    editable: bool,
    viewable: bool,
    uploads: bool,
    /// The condition the field `host` has in place of its own.
    when: Option<When>,
    card: Does,
    press: Does,
    /// What the change does behind the lock.
    change: Does,
    /// What happens to somebody after the admin let their request in, and before the lock.
    meanwhile: Option<(i64, Meanwhile)>,
    /// What was handed to `create` and `update`, and what was done.
    handed: Vec<Values>,
    done: Vec<String>,
}

/// Tools in a shed. Everything they do is noted.
#[derive(Clone, Default)]
struct Tools(Arc<Mutex<State>>);

impl Tools {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn done(&self) -> Vec<String> {
        std::mem::take(&mut self.state().done)
    }

    fn note(&self, what: impl Into<String>) {
        self.state().done.push(what.into());
    }

    /// A change behind the admin's lock, which writes a row before it does what the test says.
    async fn change(&self, request: &Request, what: String) -> laravel::Result<()> {
        let (me, does) = (self.clone(), self.state().change);
        let noted = what.clone();
        let meanwhile = self.state().meanwhile;
        if let Some((id, what)) = meanwhile {
            let person = Account::find(id).await?.expect("the person who asks");
            match what {
                Meanwhile::Gardener => person.sync_roles(["gardener"]).await?,
                Meanwhile::NotThis => {
                    let registrar = laravel::resolve::<PermissionRegistrar>().await?;
                    let role = registrar.find_role("administrator", "web", None).await?;
                    let role = registrar.role(&role).await?;
                    role.revoke_permission_to("change_tools").await?;
                }
                Meanwhile::NewPassword => {
                    let password = laravel::hash::make("another-password-1").await?;
                    db::table("accounts")
                        .filter(db::col("id").eq(id))
                        .update(db::values! { password: password.as_str() })
                        .await?;
                }
                Meanwhile::Deleted => person.delete().await?,
            }
        }

        Access::of(request)
            .expect("an admin route")
            .manage("change_tools", what, async move {
                db::table("accounts")
                    .filter(db::col("name").eq("Ada"))
                    .update(db::values! { staff: false })
                    .await?;
                does.run().await?;
                me.note(noted);
                Ok(())
            })
            .await
    }
}

impl Resource for Tools {
    fn slug(&self) -> &str {
        "tools"
    }

    fn label(&self) -> &str {
        "Tools"
    }

    fn noun(&self) -> (&str, &str) {
        ("tool", "tools")
    }

    fn capability(&self, action: Action<'_>) -> &str {
        match action {
            Action::List => "see_tools",
            _ => "change_tools",
        }
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("name", "Name")]
    }

    fn bulk_actions(&self) -> Vec<BulkAction> {
        vec![BulkAction::new("delete", "Delete").on_row()]
    }

    fn creatable(&self) -> bool {
        true
    }

    fn editable(&self) -> bool {
        self.state().editable
    }

    fn viewable(&self) -> bool {
        self.state().viewable
    }

    fn asks(&self) -> Asks {
        self.state().asks.unwrap_or(Asks::Never)
    }

    fn press_asks(&self, _: &str) -> Asks {
        self.state().press_asks.unwrap_or(Asks::Never)
    }

    fn managers_only(&self) -> bool {
        self.state().managers_only
    }

    fn uploads(&self) -> Option<Uploads> {
        self.state().uploads.then(|| Uploads::new(1000))
    }

    async fn fields(&self, _: &Request, id: Option<&str>) -> laravel::Result<Vec<Field>> {
        let by = Field::select(
            "by",
            "Driven by",
            [("hand", "Hand"), ("wire", "Wire"), ("tank", "Tank")],
        )
        .required()
        .initial("hand");
        let host = Field::text("host", "Socket").required();
        let when = self.state().when.clone();

        Ok(vec![
            Field::text("name", "Name").required(),
            if id.is_some() { by.disabled() } else { by },
            host.when(when.unwrap_or_else(|| When::is("by", "wire"))),
            Field::checkbox("lent", "Lent out"),
            Field::text("whom", "To whom").required().when(When::is("lent", "1")),
            Field::checkbox("long", "For long").when(When::is("lent", "1")),
            Field::text("until", "Until")
                .required()
                .when(When::is("long", "1"))
                .when(When::is("by", "wire").or(When::is("by", "tank"))),
        ])
    }

    async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
        Ok(Listing {
            rows: vec![Row::new("7").cell("name", "Rake"), Row::new("a/b").cell("name", "Saw")],
            total: 2,
        })
    }

    async fn find(&self, _: &Request, id: &str) -> laravel::Result<Option<Values>> {
        Ok((id != "gone").then(|| {
            Values::from([
                ("name".to_owned(), "Rake".to_owned()),
                ("by".to_owned(), "wire".to_owned()),
                ("host".to_owned(), "Wall".to_owned()),
            ])
        }))
    }

    async fn create(&self, request: &Request, values: &Values) -> laravel::Result<Result<String, Invalid>> {
        self.state().handed.push(values.clone());
        self.change(request, "a tool added".to_owned()).await?;

        Ok(Ok("7".to_owned()))
    }

    async fn update(
        &self,
        request: &Request,
        id: &str,
        values: &Values,
    ) -> laravel::Result<Option<Result<(), Invalid>>> {
        self.state().handed.push(values.clone());
        self.change(request, format!("tool {id} changed")).await?;

        Ok(Some(Ok(())))
    }

    async fn bulk(&self, request: &Request, action: &str, ids: &[String]) -> laravel::Result<Notice> {
        self.change(request, format!("{action} {}", ids.join(","))).await?;

        Ok(Notice::success("Deleted."))
    }

    async fn card(&self, _: &Request, id: Option<&str>) -> laravel::Result<Option<Card>> {
        let does = self.state().card;
        does.run().await?;
        if does == Does::Nothing || id == Some("gone") {
            return Ok(None);
        }

        Ok(Some(
            Card::new()
                .text(id.map_or("the whole shed".to_owned(), |id| format!("the tool {id}")))
                .field(Field::text("note", "Note"))
                .buttons([Button::new("oil", "Oil it").primary()]),
        ))
    }

    async fn press(&self, _: &Request, press: &Press) -> laravel::Result<Answer> {
        let does = self.state().press;
        does.run().await?;
        self.note(format!("{} {:?} {}", press.action(), press.id(), press.value("note")));

        Ok(match press.value("note") {
            "no" => Answer::refused(Invalid::field("note", "Not that.")),
            "leave" => Answer::to_list("Gone."),
            "afresh" => Answer::afresh(),
            _ => Answer::done("Oiled."),
        })
    }
}

fn with(tools: &Tools) -> ApplicationBuilder {
    let tools = tools.clone();

    bare().with_services(move |app| {
        app.admin().capability("see_tools", "See tools");
        app.admin().capability("change_tools", "Change tools");
        app.admin().resource(tools.clone());
    })
}

fn tools(state: State) -> Tools {
    Tools(Arc::new(Mutex::new(state)))
}

fn said(response: &TestResponse) -> String {
    response.session("errors").map(ToString::to_string).unwrap_or_default()
}

fn status(response: &TestResponse) -> u16 {
    response.status().as_u16()
}

/// A form as the page sends it, with the person's password when there is one to send.
fn form(password: Option<&str>, values: &[(&str, &str)]) -> Vec<(String, String)> {
    values
        .iter()
        .map(|(key, value)| (format!("values[{key}]"), (*value).to_owned()))
        .chain(password.map(|typed| ("password".to_owned(), serde_json::to_string(typed).unwrap())))
        .collect()
}

fn bulk(password: Option<&str>, ids: &[&str]) -> Vec<(String, String)> {
    ids.iter()
        .map(|id| ("ids[]".to_owned(), (*id).to_owned()))
        .chain([("action".to_owned(), "delete".to_owned())])
        .chain(password.map(|typed| ("password".to_owned(), serde_json::to_string(typed).unwrap())))
        .collect()
}

async fn press(app: &Application, session: &TestResponse, path: &str, body: Value) -> TestResponse {
    app.post(path).json(body).with_cookies_from(session).await
}

// ── Fields that show for a choice ───────────────────────────────────────────────────────────────

#[laravel::test]
async fn a_field_is_part_of_the_form_only_for_the_choice_it_is_for() -> laravel::Result<()> {
    let tools = tools(State::default());
    let app = with(&tools).create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let page = inertia(&app, &session, "/admin/tools/new").await;
        let fields = &page["props"]["fields"];
        assert!(
            fields[0].get("when").is_none(),
            "a field that always shows says nothing"
        );
        assert_eq!(fields[2]["when"], json!({ "is": ["by", "wire"] }));
        assert_eq!(
            fields[6]["when"],
            json!({ "all": [{ "is": ["long", "1"] }, { "any": [{ "is": ["by", "wire"] }, { "is": ["by", "tank"] }] }] })
        );

        let send = async |values: &[(&str, &str)]| {
            app.post("/admin/tools")
                .form(form(None, values))
                .with_cookies_from(&session)
                .await
        };
        // Nothing is wanted of a field that doesn't show, and what is sent for it is dropped.
        send(&[("name", "Rake"), ("by", "hand"), ("host", "Wall"), ("until", "May")])
            .await
            .assert_redirect_to("/admin/tools");
        let handed = tools.state().handed.pop().expect("it was added");
        assert_eq!(handed.keys().collect::<Vec<_>>(), ["by", "lent", "name"]);

        // One that shows is judged.
        let refused = send(&[("name", "Drill"), ("by", "wire")]).await;
        assert!(said(&refused).contains("Socket"), "{}", said(&refused));
        assert!(tools.state().handed.is_empty());

        // One behind another shows when both do. The box in between isn't on the form here, so its
        // tick counts for nothing.
        send(&[("name", "Drill"), ("by", "wire"), ("host", "Wall"), ("long", "1")])
            .await
            .assert_redirect_to("/admin/tools");
        let handed = tools.state().handed.pop().expect("it was added");
        assert_eq!(handed.keys().collect::<Vec<_>>(), ["by", "host", "lent", "name"]);
        let refused = send(&[
            ("name", "Saw"),
            ("by", "tank"),
            ("lent", "1"),
            ("whom", "Eve"),
            ("long", "1"),
        ])
        .await;
        assert!(said(&refused).contains("Until"), "{}", said(&refused));

        Ok(())
    })
    .await
}

/// The choice is the record's, where the form doesn't let it be changed: what the browser sends for
/// it decides nothing.
#[laravel::test]
async fn a_choice_that_can_not_be_changed_is_read_from_the_record() -> laravel::Result<()> {
    let tools = tools(State {
        editable: true,
        ..State::default()
    });
    let app = with(&tools).create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let save = async |values: &[(&str, &str)]| {
            app.put("/admin/tools/7/edit")
                .form(form(None, values))
                .with_cookies_from(&session)
                .await
        };
        // The record is driven by wire, whatever is sent.
        let refused = save(&[("name", "Rake"), ("by", "hand"), ("host", "")]).await;
        assert!(said(&refused).contains("Socket"), "{}", said(&refused));
        save(&[("name", "Rake"), ("by", "hand"), ("host", "Desk")])
            .await
            .assert_redirect_to("/admin/tools/7/edit");
        let handed = tools.state().handed.pop().expect("it was saved");
        assert_eq!(handed["host"], "Desk");
        assert!(!handed.contains_key("by"));

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_condition_asks_about_a_choice_that_stands_before_it() -> laravel::Result<()> {
    keep_the_log();
    let tools = tools(State::default());
    let app = with(&tools).create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        for (when, asked) in [
            (When::is("lent", "1"), "lent"),
            (When::is("name", "Rake"), "name"),
            (When::is("by", "wire").and(When::is("nothing", "1")), "nothing"),
        ] {
            tools.state().when = Some(when);
            let page = app.get("/admin/tools/new").with_cookies_from(&session).await;
            assert_eq!(status(&page), 500, "{asked}");
        }

        Ok(())
    })
    .await
}

// ── The password with each change ───────────────────────────────────────────────────────────────

/// However lately it was typed, and whatever the application switched off.
#[laravel::test]
async fn every_change_can_take_the_password() -> laravel::Result<()> {
    for confirms in ["true", "false"] {
        let tools = tools(State {
            asks: Some(Asks::EachTime),
            editable: true,
            ..State::default()
        });
        let app = with(&tools).with_env("ADMIN_CONFIRM_PASSWORD", confirms).create();
        app.scope(async || {
            account("Ada", true).await?;
            let session = enter(&app, "Ada").await;
            for page in ["/admin/tools/new", "/admin/tools/7/edit"] {
                let page = inertia(&app, &session, page).await;
                assert_eq!(page["props"]["password"], true, "the form has a box for it");
            }
            let list = inertia(&app, &session, "/admin/tools").await;
            assert_eq!(list["props"]["resource"]["password"], true);

            let good = [("name", "Rake"), ("by", "wire"), ("host", "Wall")];
            let changes = async |password: Option<&str>| {
                let mut answers = Vec::new();
                for (put, path, back, body) in [
                    (false, "/admin/tools", "/admin/tools/new", form(password, &good)),
                    (
                        true,
                        "/admin/tools/7/edit",
                        "/admin/tools/7/edit",
                        form(password, &good),
                    ),
                    (false, "/admin/tools/bulk", "/admin/tools", bulk(password, &["7"])),
                    (
                        false,
                        "/admin/tools/bulk",
                        "/admin/tools",
                        bulk(password, &["7", "a/b"]),
                    ),
                ] {
                    let request = if put { app.put(path) } else { app.post(path) };
                    answers.push((back, request.form(body).with_cookies_from(&session).await));
                }

                answers
            };
            for (password, why) in [
                (None, "Type your password to go on."),
                (Some("not hers"), "That isn't your password."),
            ] {
                for (back, answer) in changes(password).await {
                    answer.assert_redirect_to(back);
                    assert!(said(&answer).contains("_password"), "{}", said(&answer));
                    assert!(said(&answer).contains(why), "{}", said(&answer));
                    assert!(!said(&answer).contains("not hers"));
                }
                assert!(tools.done().is_empty(), "{why}");
            }
            for (_, answer) in changes(Some(PASSWORD)).await {
                assert_eq!(said(&answer), "");
            }
            assert_eq!(
                tools.done(),
                ["a tool added", "tool 7 changed", "delete 7", "delete 7,a/b"]
            );
            // It was typed a moment ago, and that counts for nothing here.
            for (_, answer) in changes(None).await {
                assert!(said(&answer).contains("Type your password to go on."));
            }
            assert!(tools.done().is_empty());

            // A button on the form of the record says it there.
            let mut on_form = bulk(None, &["a/b"]);
            on_form.push(("on_form".to_owned(), "1".to_owned()));
            app.post("/admin/tools/bulk")
                .form(on_form)
                .with_cookies_from(&session)
                .await
                .assert_redirect_to("/admin/tools/a%2Fb/edit");

            // And a script that adds a record is told, and adds none.
            let body = json!({ "values": { "name": "Rake", "by": "hand" } });
            let script = app
                .post("/admin/tools")
                .header("accept", "application/json")
                .json(body)
                .with_cookies_from(&session)
                .await;
            assert_eq!(status(&script), 422);
            assert!(script.text().contains("Type your password to go on."));
            assert!(tools.done().is_empty());

            Ok::<_, laravel::Error>(())
        })
        .await?;
    }

    Ok(())
}

/// What is wrong with a field is said before the password is looked at, so a slip there costs
/// nobody one of their tries.
#[laravel::test]
async fn a_try_at_the_password_is_counted_and_a_slip_in_a_field_is_not() -> laravel::Result<()> {
    let tools = tools(State {
        asks: Some(Asks::EachTime),
        ..State::default()
    });
    let app = with(&tools).create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let send = async |password: &str, name: &str| {
            app.post("/admin/tools")
                .form(form(Some(password), &[("name", name), ("by", "hand")]))
                .with_cookies_from(&session)
                .await
        };
        for _ in 0..6 {
            let slip = send("a guess", "").await;
            assert!(said(&slip).contains("Name") && !said(&slip).contains("password"));
        }
        for _ in 0..5 {
            send("a guess", "Rake").await;
        }
        let answer = send(PASSWORD, "Rake").await;
        assert!(said(&answer).contains("Too many login attempts"), "{}", said(&answer));
        assert!(tools.done().is_empty());

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_resource_that_takes_files_can_not_ask_each_time() {
    let tools = tools(State {
        asks: Some(Asks::EachTime),
        uploads: true,
        ..State::default()
    });
    let said = with(&tools)
        .create()
        .boot()
        .await
        .expect_err("it doesn't start")
        .to_string();
    assert!(
        said.contains("`tools` takes uploads and asks for the password with each change"),
        "{said}"
    );
}

/// Said in one word or the other, a password typed lately is the same thing.
#[laravel::test]
async fn a_resource_that_asks_lately_sends_an_old_session_to_type_it() -> laravel::Result<()> {
    let tools = tools(State {
        asks: Some(Asks::Lately),
        editable: true,
        ..State::default()
    });
    let app = with(&tools).create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let page = inertia(&app, &session, "/admin/tools/new").await;
        assert!(page["props"].get("password").is_none());
        app.travel(16.minutes());
        for path in ["/admin/tools/new", "/admin/tools/7/edit"] {
            app.get(path)
                .with_cookies_from(&session)
                .await
                .assert_redirect_to("/admin/confirm");
        }
        app.post("/admin/tools/bulk")
            .form(bulk(None, &["7"]))
            .with_cookies_from(&session)
            .await
            .assert_redirect_to("/admin/confirm");
        assert!(tools.done().is_empty());

        Ok(())
    })
    .await
}

/// What stands on a form is worth the same question: a session left open doesn't show it, and a change takes the
/// password as ever.
#[laravel::test]
async fn a_form_whose_changes_take_the_password_opens_for_whoever_typed_it_lately() -> laravel::Result<()> {
    for asks in [None, Some("false")] {
        let tools = tools(State {
            asks: Some(Asks::EachTime),
            editable: true,
            ..State::default()
        });
        let mut app = with(&tools);
        if let Some(switched) = asks {
            app = app.with_env("ADMIN_CONFIRM_PASSWORD", switched);
        }
        let app = app.create();
        app.scope(async || {
            account("Ada", true).await?;
            let session = enter(&app, "Ada").await;
            let opens = async |path: &str| app.get(path).with_cookies_from(&session).await;
            for path in ["/admin/tools/new", "/admin/tools/7/edit"] {
                opens(path).await.assert_ok();
            }
            app.travel(16.minutes());
            for path in ["/admin/tools/new", "/admin/tools/7/edit"] {
                let answer = opens(path).await;
                if asks.is_some() {
                    answer.assert_ok();
                } else {
                    answer.assert_redirect_to("/admin/confirm");
                }
            }
            // The change itself is taken without a way round, by the password that comes with it.
            app.post("/admin/tools")
                .form(form(Some(PASSWORD), &[("name", "Rake"), ("by", "hand")]))
                .with_cookies_from(&session)
                .await
                .assert_redirect_to("/admin/tools");
            assert_eq!(tools.done().len(), 1);
            // Whoever typed it for the change typed it.
            opens("/admin/tools/7/edit").await.assert_ok();

            Ok::<_, laravel::Error>(())
        })
        .await?;
    }

    Ok(())
}

// ── For managers alone ──────────────────────────────────────────────────────────────────────────

#[laravel::test]
async fn what_is_for_managers_is_closed_to_everyone_else_at_every_door() -> laravel::Result<()> {
    let tools = tools(State {
        managers_only: true,
        asks: Some(Asks::Lately),
        press_asks: Some(Asks::Lately),
        editable: true,
        ..State::default()
    });
    let app = with(&tools).create();
    app.scope(async || {
        account("Ada", true).await?;
        role_with("gardener", &["access_admin", "see_tools", "change_tools"]).await?;
        account_as("Eve", "gardener").await?;
        let eve = enter(&app, "Eve").await;
        // The list is hers to see. It offers her nothing that would be refused.
        let list = inertia(&app, &eve, "/admin/tools").await;
        let resource = &list["props"]["resource"];
        assert_eq!(
            (&resource["creatable"], &resource["editable"], &resource["bulk_actions"]),
            (&json!(false), &json!(false), &json!([]))
        );
        // A password she typed long ago: she is refused, and not sent to type it first.
        app.travel(16.minutes());
        let good = form(None, &[("name", "Rake"), ("by", "hand")]);
        let press_body = json!({ "action": "oil" });
        for (what, answer) in [
            ("new", app.get("/admin/tools/new").with_cookies_from(&eve).await),
            ("edit", app.get("/admin/tools/7/edit").with_cookies_from(&eve).await),
            (
                "create",
                app.post("/admin/tools")
                    .form(good.clone())
                    .with_cookies_from(&eve)
                    .await,
            ),
            (
                "update",
                app.put("/admin/tools/7/edit").form(good).with_cookies_from(&eve).await,
            ),
            (
                "bulk",
                app.post("/admin/tools/bulk")
                    .form(bulk(None, &["7"]))
                    .with_cookies_from(&eve)
                    .await,
            ),
            (
                "press",
                press(&app, &eve, "/admin/tools/7/card", press_body.clone()).await,
            ),
            (
                "press on the list",
                press(&app, &eve, "/admin/tools/card", press_body).await,
            ),
        ] {
            assert_eq!(status(&answer), 403, "{what}");
        }
        assert!(tools.done().is_empty());

        // And open to one.
        let ada = enter(&app, "Ada").await;
        let list = inertia(&app, &ada, "/admin/tools").await;
        assert_eq!(list["props"]["resource"]["editable"], true);
        app.post("/admin/tools/bulk")
            .form(bulk(None, &["7"]))
            .with_cookies_from(&ada)
            .await
            .assert_redirect_to("/admin/tools");
        assert_eq!(tools.done(), ["delete 7"]);

        Ok(())
    })
    .await
}

/// `Access::manage` asks for itself: a resource that forgot to say it is for managers doesn't let
/// others in through it. And it says who made a change, and which.
#[laravel::test]
async fn a_change_for_managers_is_made_by_one_and_leaves_a_line() -> laravel::Result<()> {
    keep_the_log();
    let tools = tools(State::default());
    let app = with(&tools).create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        role_with("gardener", &["access_admin", "see_tools", "change_tools"]).await?;
        account_as("Eve", "gardener").await?;
        // The other tests write lines like this one at the same moment: this id is only here.
        let change = async |who: &str| {
            let session = enter(&app, who).await;
            app.post("/admin/tools/bulk")
                .form(bulk(None, &["the-long-rake"]))
                .with_cookies_from(&session)
                .await
        };
        assert_eq!(status(&change("Eve").await), 403);
        assert!(tools.done().is_empty());
        assert!(logged("the-long-rake").is_empty());

        change("Ada").await.assert_redirect_to("/admin/tools");
        assert_eq!(tools.done(), ["delete the-long-rake"]);
        let lines = logged("the-long-rake");
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains(&format!("actor=\"{}\"", ada.id)), "{lines:?}");
        assert!(!named("Ada").await?.staff, "what it wrote is kept");

        Ok(())
    })
    .await
}

/// Somebody who managed users when their request was let in, and doesn't when their turn comes.
#[laravel::test]
async fn a_change_for_managers_asks_again_behind_the_lock() -> laravel::Result<()> {
    for meanwhile in [
        Meanwhile::Gardener,
        Meanwhile::NotThis,
        Meanwhile::NewPassword,
        Meanwhile::Deleted,
    ] {
        let tools = tools(State::default());
        let app = with(&tools).create();
        app.scope(async || {
            let ada = account("Ada", true).await?;
            account("Eve", true).await?;
            role_with("gardener", &["access_admin", "see_tools", "change_tools"]).await?;
            let session = enter(&app, "Ada").await;
            tools.state().meanwhile = Some((ada.id, meanwhile));
            let answer = app
                .post("/admin/tools/bulk")
                .form(bulk(None, &["7"]))
                .with_cookies_from(&session)
                .await;
            assert_eq!(status(&answer), 403, "{meanwhile:?}");
            assert!(tools.done().is_empty(), "{meanwhile:?}");

            Ok::<_, laravel::Error>(())
        })
        .await?;
    }

    Ok(())
}

/// Three ways to end badly behind everybody's lock. Each gives it back, and leaves nothing behind.
#[laravel::test]
async fn a_change_that_fails_hangs_or_panics_leaves_nothing_and_holds_nothing() -> laravel::Result<()> {
    let tools = tools(State::default());
    let app = with(&tools).create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let change = async || {
            app.post("/admin/tools/bulk")
                .form(bulk(None, &["7"]))
                .with_cookies_from(&session)
                .await
        };
        for (does, answer) in [(Does::Fails, 500), (Does::Hangs, 504), (Does::Panics, 500)] {
            tools.state().change = does;
            let began = std::time::Instant::now();
            assert_eq!(status(&change().await), answer);
            assert!(began.elapsed().as_secs() < 5, "it held the lock {:?}", began.elapsed());
            assert!(named("Ada").await?.staff, "what it had written is undone");
        }
        tools.state().change = Does::Answers;
        change().await.assert_redirect_to("/admin/tools");
        assert_eq!(tools.done(), ["delete 7"]);

        Ok(())
    })
    .await
}

/// What was to come after a change that is kept can't take it back, and nobody is told that it wasn't made.
#[laravel::test]
async fn a_change_that_is_kept_was_made_whatever_fails_after_it() -> laravel::Result<()> {
    keep_the_log();
    let tools = tools(State {
        change: Does::FailsAfterwards,
        ..State::default()
    });
    let app = with(&tools).create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        app.post("/admin/tools/bulk")
            .form(bulk(None, &["the-short-rake"]))
            .with_cookies_from(&session)
            .await
            .assert_redirect_to("/admin/tools");
        assert_eq!(tools.done(), ["delete the-short-rake"]);
        assert_eq!(logged("the-short-rake").len(), 1);
        assert!(!named("Ada").await?.staff, "what it wrote is kept");

        Ok(())
    })
    .await
}

// ── Cards, and a page for a record that is looked at ────────────────────────────────────────────

fn card(page: &Value) -> &Value {
    &page["props"]["card"]
}

#[laravel::test]
async fn a_card_stands_under_the_form_and_under_the_list() -> laravel::Result<()> {
    let tools = tools(State {
        editable: true,
        ..State::default()
    });
    let app = with(&tools).create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let edit = inertia(&app, &session, "/admin/tools/7/edit").await;
        assert_eq!(card(&edit)["to"], "/admin/tools/7/card");
        let parts = &card(&edit)["sections"][0]["card"]["parts"];
        assert_eq!(parts[0]["text"], "the tool 7");
        let odd = inertia(&app, &session, "/admin/tools/a%2Fb/edit").await;
        assert_eq!(card(&odd)["to"], "/admin/tools/a%2Fb/card");
        let list = inertia(&app, &session, "/admin/tools").await;
        assert_eq!(card(&list)["to"], "/admin/tools/card");
        assert_eq!(card(&list)["sections"][0]["card"]["parts"][0]["text"], "the whole shed");
        assert!(list["props"]["resource"].get("viewable").is_none());

        // The form for a new record has none, and neither does anything of a resource without one.
        let new = inertia(&app, &session, "/admin/tools/new").await;
        assert!(new["props"].get("card").is_none());
        tools.state().card = Does::Nothing;
        for page in ["/admin/tools/7/edit", "/admin/tools", "/admin/accounts"] {
            let page = inertia(&app, &session, page).await;
            assert!(page["props"].get("card").is_none());
        }

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_record_that_is_not_edited_has_a_page_that_shows_it() -> laravel::Result<()> {
    let tools = tools(State {
        viewable: true,
        ..State::default()
    });
    let app = with(&tools).create();
    app.scope(async || {
        account("Ada", true).await?;
        role_with("visitor", &["access_admin", "see_tools"]).await?;
        role_with("stranger", &["access_admin"]).await?;
        account_as("Eve", "visitor").await?;
        account_as("Bob", "stranger").await?;
        let eve = enter(&app, "Eve").await;
        let list = inertia(&app, &eve, "/admin/tools").await;
        assert_eq!(list["props"]["resource"]["viewable"], true);
        let page = inertia(&app, &eve, "/admin/tools/7/card").await;
        assert_eq!(
            (&page["component"], &page["props"]["title"], &page["props"]["draw"]),
            (&json!("Panel"), &json!("Tool"), &json!("sections"))
        );
        let options = &page["props"]["options"];
        assert_eq!(
            options["back"],
            json!({ "href": "/admin/tools", "label": "Back to Tools" })
        );
        assert_eq!(options["sections"][0]["card"]["parts"][0]["text"], "the tool 7");
        // She sees it, and presses nothing on it.
        let answer = press(&app, &eve, "/admin/tools/7/card", json!({ "action": "oil" })).await;
        assert_eq!(status(&answer), 403);

        let bob = enter(&app, "Bob").await;
        assert_eq!(
            status(&app.get("/admin/tools/7/card").with_cookies_from(&bob).await),
            403
        );
        assert_eq!(
            status(&app.get("/admin/tools/gone/card").with_cookies_from(&eve).await),
            404
        );
        // Only a resource that says so has such pages.
        tools.state().viewable = false;
        assert_eq!(
            status(&app.get("/admin/tools/7/card").with_cookies_from(&eve).await),
            404
        );
        let ada = enter(&app, "Ada").await;
        let answer = press(&app, &ada, "/admin/tools/7/card", json!({ "action": "oil" })).await;
        assert_eq!(status(&answer), 403, "and no buttons on them");
        assert!(tools.done().is_empty());

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_button_of_a_card_is_pressed_and_answered() -> laravel::Result<()> {
    let tools = tools(State {
        viewable: true,
        ..State::default()
    });
    let app = with(&tools).create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let oil = async |path: &str, note: &str| {
            press(
                &app,
                &session,
                path,
                json!({ "action": "oil", "values": { "note": note } }),
            )
            .await
        };
        let answer = oil("/admin/tools/a%2Fb/card", "well").await;
        answer.assert_ok();
        let told: Value = answer.json();
        assert_eq!(told["notice"], json!({ "kind": "success", "message": "Oiled." }));
        assert_eq!(
            told["card"]["parts"][0]["text"], "the tool a/b",
            "it is drawn as it is now"
        );
        oil("/admin/tools/card", "all").await.assert_ok();
        assert_eq!(tools.done(), ["oil Some(\"a/b\") well", "oil None all"]);

        let refused = oil("/admin/tools/7/card", "no").await;
        assert_eq!(status(&refused), 422);
        assert_eq!(refused.json()["errors"], json!({ "note": "Not that." }));

        let left = oil("/admin/tools/7/card", "leave").await;
        assert_eq!(left.json(), json!({ "leave": "/admin/tools" }));
        let list = inertia(&app, &left, "/admin/tools").await;
        assert_eq!(list["props"]["admin"]["notice"]["message"], "Gone.");

        // No address is that of the page itself, and what it shows it says for itself.
        let afresh = oil("/admin/tools/7/card", "afresh").await;
        assert_eq!(afresh.json(), json!({ "leave": "" }));

        // What isn't an action, or a text a box could hold, gets no further.
        tools.done();
        let long = "x".repeat(1001);
        for (body, answer) in [
            (json!({}), 404),
            (json!({ "action": "__proto__" }), 404),
            (json!({ "action": "oil", "values": { "note": long } }), 422),
            (json!({ "action": "oil", "values": { "note": "a\u{0}b" } }), 422),
        ] {
            assert_eq!(
                status(&press(&app, &session, "/admin/tools/7/card", body).await),
                answer
            );
        }
        assert!(tools.done().is_empty());

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_button_of_a_card_asks_for_the_password_as_the_resource_says() -> laravel::Result<()> {
    let tools = tools(State {
        viewable: true,
        press_asks: Some(Asks::EachTime),
        ..State::default()
    });
    let app = with(&tools).create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let wanted =
            async |body: Value| press(&app, &session, "/admin/tools/7/card", body).await.json()["password"].clone();
        let typed = |password: &str| json!({ "action": "oil", "password": serde_json::to_string(password).unwrap() });
        assert_eq!(wanted(json!({ "action": "oil" })).await, "Type your password to go on.");
        assert_eq!(wanted(typed("not hers")).await, "That isn't your password.");
        assert!(tools.done().is_empty());
        assert_eq!(wanted(typed(PASSWORD)).await, Value::Null);
        assert_eq!(wanted(json!({ "action": "oil" })).await, "Type your password to go on.");
        assert_eq!(tools.done().len(), 1);

        tools.state().press_asks = Some(Asks::Lately);
        assert_eq!(wanted(json!({ "action": "oil" })).await, Value::Null);
        app.travel(16.minutes());
        assert_eq!(wanted(json!({ "action": "oil" })).await, "Type your password to go on.");
        assert_eq!(tools.done().len(), 1);

        Ok(())
    })
    .await
}

/// Another package's code, in its worst moods, and a page that stands all the same.
#[laravel::test]
async fn a_card_that_fails_hangs_or_panics_leaves_the_page_standing() -> laravel::Result<()> {
    let tools = tools(State {
        viewable: true,
        editable: true,
        ..State::default()
    });
    let app = with(&tools).create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        for does in [Does::Fails, Does::Hangs, Does::Panics] {
            tools.state().card = does;
            let began = std::time::Instant::now();
            let edit = inertia(&app, &session, "/admin/tools/7/edit").await;
            assert_eq!(edit["props"]["values"]["name"], "Rake");
            assert!(card(&edit)["sections"][0]["card"].is_null());
            assert!(!edit.to_string().contains("on fire"));
            assert!(began.elapsed().as_secs() < 9);
        }
        let page = inertia(&app, &session, "/admin/tools/7/card").await;
        assert!(page["props"]["options"]["sections"][0]["card"].is_null());
        tools.state().card = Does::Answers;
        for (does, answer) in [(Does::Fails, 500), (Does::Panics, 500)] {
            tools.state().press = does;
            let told = press(&app, &session, "/admin/tools/7/card", json!({ "action": "oil" })).await;
            assert_eq!(status(&told), answer);
        }

        Ok(())
    })
    .await
}

/// A package's button that hangs is given up on after twenty seconds. The framework ends any request
/// after thirty.
#[laravel::test]
async fn a_button_that_hangs_is_given_up_on() -> laravel::Result<()> {
    let tools = tools(State {
        viewable: true,
        press: Does::Hangs,
        ..State::default()
    });
    let app = with(&tools).create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        let began = std::time::Instant::now();
        let told = press(&app, &session, "/admin/tools/7/card", json!({ "action": "oil" })).await;
        assert_eq!(status(&told), 504);
        let took = began.elapsed().as_secs();
        assert!((19..26).contains(&took), "{took} s");

        Ok(())
    })
    .await
}

/// What a page without any of this is sent is what it was sent before there was any.
#[laravel::test]
async fn a_resource_that_uses_none_of_it_is_told_nothing_of_it() -> laravel::Result<()> {
    let app = create();
    app.scope(async || {
        account("Ada", true).await?;
        let session = enter(&app, "Ada").await;
        for path in ["/admin/users", "/admin/users/new", "/admin/roles", "/admin/accounts"] {
            let page = inertia(&app, &session, path).await.to_string();
            for word in ["\"when\"", "\"viewable\"", "\"card\"", "\"password\":true"] {
                assert!(!page.contains(word), "{path} says {word}");
            }
        }

        Ok(())
    })
    .await
}
