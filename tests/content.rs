//! What a package that holds written content needs from the admin: a filter above its list, a
//! row that isn't this person's to open, a date and time, and formatted text that is clean by
//! the time the package has it.

mod common;

use std::sync::{Arc, Mutex};

use common::*;
use laravel::prelude::Request;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use otwdesign_admin::{
    Access, Action, BulkAction, Column, Field, Filter, Invalid, ListQuery, Listing, Notice, RegistersAdmin, Resource,
    Row, Values, kept_as_stored,
};
use serde_json::{Value, json};
use spatie_permission::PermissionRegistrar;

/// Notes, each with an owner. Everyone who may enter sees them all, and opens only their own.
/// What happens to whoever sends a note while it is saved, in place of a role that loses the capability.
const A_NEW_PASSWORD: &str = "a new password";

#[derive(Default, Clone)]
struct Notes {
    notes: Arc<Mutex<Vec<(String, Values)>>>,
    /// Every list the admin asked for.
    asked: Arc<Mutex<Vec<ListQuery>>>,
    /// How often the admin asked what there is to filter by.
    offered: Arc<Mutex<usize>>,
    /// A role that loses `unfiltered_html` while a save of a note waits for its rows, when one
    /// is named: the save then reads the person again, as a resource over a database does.
    taken_meanwhile: Arc<Mutex<Option<String>>>,
    /// What the admin said of each save's body: whether it was handed on as the record held it,
    /// for someone whose own HTML is filtered.
    kept: Arc<Mutex<Vec<bool>>>,
}

impl Notes {
    fn owner_of(&self, id: &str) -> Option<String> {
        let notes = self.notes.lock().unwrap();

        id.parse::<usize>()
            .ok()
            .and_then(|index| notes.get(index))
            .map(|(owner, _)| owner.clone())
    }

    /// The note `id`, when it is there and this person's own. Someone else's is refused.
    fn theirs(&self, request: &Request, id: &str) -> laravel::Result<Option<usize>> {
        let why = || laravel::abort_with(403, "This note is the archive's. Ask Ada.");
        match id {
            "archive" => return Err(why()),
            "noted" => return Err(why().context("note 7 of box 12 can't be deleted")),
            "from-below" => {
                let below = std::io::Error::other("box 12 of the store is locked by process 7");

                return Err(laravel::Error::new(403, below));
            }
            "from-below-noted" => return Err(laravel::abort(403).context("box 12 answered with a refusal")),
            _ => {}
        }
        let Some(owner) = self.owner_of(id) else {
            return Ok(None);
        };
        if Access::of(request).is_none_or(|access| access.user_id() != owner) {
            laravel::abort!(403);
        }

        Ok(id.parse().ok())
    }
}

impl Resource for Notes {
    fn slug(&self) -> &str {
        "notes"
    }

    fn label(&self) -> &str {
        "Notes"
    }

    fn noun(&self) -> (&str, &str) {
        ("note", "notes")
    }

    fn capability(&self, _: Action<'_>) -> &str {
        "access_admin"
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("title", "Title")]
    }

    fn bulk_actions(&self) -> Vec<BulkAction> {
        vec![BulkAction::new("delete", "Delete")]
    }

    async fn filters(&self, _: &Request) -> laravel::Result<Vec<Filter>> {
        *self.offered.lock().unwrap() += 1;
        let notes = self.notes.lock().unwrap();
        let mut owners: Vec<&String> = notes.iter().map(|(owner, _)| owner).collect();
        owners.sort();
        owners.dedup();

        Ok(vec![
            Filter::new(
                "owner",
                "All owners",
                owners.into_iter().map(|owner| (owner.clone(), format!("User {owner}"))),
            ),
            Filter::new("kind", "All kinds", [("long", "Long & short"), ("short", "Short")]),
        ])
    }

    async fn fields(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
        Ok(vec![
            Field::text("title", "Title").required(),
            // Kept in memory here, so a long text meets no column: see `Field::max`.
            Field::rich_text("body", "Body").max(200_000),
            Field::date_time("at", "Publish on"),
        ])
    }

    /// Kept in memory, which holds what it is handed: there is no database to read back.
    fn checks_what_it_stored(&self) -> bool {
        true
    }

    fn creatable(&self) -> bool {
        true
    }

    fn editable(&self) -> bool {
        true
    }

    async fn list(&self, request: &Request, query: &ListQuery) -> laravel::Result<Listing> {
        self.asked.lock().unwrap().push(query.clone());
        let me = Access::of(request).map(|access| access.user_id().to_owned());
        let notes = self.notes.lock().unwrap();
        let rows: Vec<Row> = notes
            .iter()
            .enumerate()
            .filter(|(_, (owner, _))| query.filters.get("owner").is_none_or(|chosen| chosen == owner))
            .map(|(index, (owner, note))| {
                let row = Row::new(index).cell("title", &note["title"]);
                if Some(owner) == me.as_ref() { row } else { row.locked() }
            })
            .collect();

        Ok(Listing {
            total: rows.len() as u64,
            rows,
        })
    }

    async fn find(&self, request: &Request, id: &str) -> laravel::Result<Option<Values>> {
        let Some(index) = self.theirs(request, id)? else {
            return Ok(None);
        };

        Ok(Some(self.notes.lock().unwrap()[index].1.clone()))
    }

    async fn create(&self, request: &Request, values: &Values) -> laravel::Result<Result<String, Invalid>> {
        let Some(access) = Access::of(request) else {
            laravel::abort!(403);
        };
        self.kept.lock().unwrap().push(kept_as_stored(request, "body"));
        let mut notes = self.notes.lock().unwrap();
        notes.push((access.user_id().to_owned(), values.clone()));

        Ok(Ok((notes.len() - 1).to_string()))
    }

    async fn update(
        &self,
        request: &Request,
        id: &str,
        values: &Values,
    ) -> laravel::Result<Option<Result<(), Invalid>>> {
        let Some(index) = self.theirs(request, id)? else {
            return Ok(None);
        };
        self.kept.lock().unwrap().push(kept_as_stored(request, "body"));
        let taken = self.taken_meanwhile.lock().unwrap().clone();
        if let Some(role) = taken {
            // What the README tells a resource that reads the person again inside its change.
            let Some(arrived) = Access::of(request) else {
                laravel::abort!(403);
            };
            let was = arrived.writes_any_html().await?;
            if role == A_NEW_PASSWORD {
                let id = arrived.user_id().parse::<i64>()?;
                let row = laravel::db::table("accounts").filter(laravel::db::col("id").eq(id));
                row.update(laravel::db::values! { password: "another-hash" }).await?;
            } else {
                let registrar = laravel::resolve::<PermissionRegistrar>().await?;
                let role = registrar.find_role(role.as_str(), "web", None).await?;
                registrar
                    .role(&role)
                    .await?
                    .revoke_permission_to("unfiltered_html")
                    .await?;
            }
            let now = arrived.now::<Account>().await?;
            if was && !now.writes_any_html().await? {
                laravel::abort!(403);
            }
        }
        self.notes.lock().unwrap()[index].1 = values.clone();

        Ok(Some(Ok(())))
    }

    async fn bulk(&self, request: &Request, _: &str, ids: &[String]) -> laravel::Result<Notice> {
        if ids == ["in-a-change"] {
            let access = Access::of(request).expect("somebody is signed in");
            let made = access.made_within(5, async |_| self.theirs(request, "archive")).await?;
            made.said(|_, _| ())?;
        }
        for id in ids {
            self.theirs(request, id)?;
        }

        Ok(Notice::success(format!("{} notes deleted.", ids.len())))
    }
}

fn with_notes() -> (Application, Notes) {
    let notes = Notes::default();
    let registered = notes.clone();
    let app = bare()
        .with_services(move |app| {
            app.admin().resource(registered.clone());
        })
        .create();

    (app, notes)
}

fn note_form(title: &str, body: &str, at: &str) -> [(&'static str, String); 3] {
    [
        ("values[title]", title.to_owned()),
        ("values[body]", body.to_owned()),
        ("values[at]", at.to_owned()),
    ]
}

async fn add(app: &Application, session: &TestResponse, title: &str, body: &str, at: &str) -> TestResponse {
    app.post("/admin/notes")
        .with_cookies_from(session)
        .form(note_form(title, body, at))
        .await
}

/// The drop-downs above a list narrow it by what the resource offered and by nothing else, and
/// stay part of the list's address wherever the admin sends the person next.
#[laravel::test]
async fn a_list_is_narrowed_by_what_its_filters_offer() -> laravel::Result<()> {
    let (app, notes) = with_notes();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let bob = account_as("Bob", "editor").await?;
        let (adas, bobs) = (enter(&app, "Ada").await, enter(&app, "Bob").await);
        add(&app, &adas, "Ada's", "", "")
            .await
            .assert_redirect_to("/admin/notes");
        add(&app, &bobs, "Bob's", "", "")
            .await
            .assert_redirect_to("/admin/notes");
        let last = || notes.asked.lock().unwrap().last().unwrap().filters.clone();
        let chosen = |pairs: &[(&str, String)]| -> std::collections::BTreeMap<String, String> {
            pairs
                .iter()
                .map(|(key, value)| ((*key).to_owned(), value.clone()))
                .collect()
        };

        // The page is told what there is to choose, with nothing chosen.
        let page = inertia(&app, &adas, "/admin/notes").await;
        assert_eq!(
            page["props"]["resource"]["filters"],
            json!([
                { "key": "owner", "label": "All owners", "options": [
                    [ada.id.to_string(), format!("User {}", ada.id)],
                    [bob.id.to_string(), format!("User {}", bob.id)],
                ] },
                { "key": "kind", "label": "All kinds", "options": [["long", "Long & short"], ["short", "Short"]] },
            ])
        );
        assert_eq!(page["props"]["shown"]["filters"], json!({}));
        assert!(last().is_empty());

        // One of its own values reaches the resource, and the page says what is chosen.
        let bobs_only = format!("/admin/notes?filter[owner]={}&filter[kind]=short", bob.id);
        let page = inertia(&app, &adas, &bobs_only).await;
        assert_eq!(
            last(),
            chosen(&[("kind", "short".to_owned()), ("owner", bob.id.to_string())])
        );
        assert_eq!(
            page["props"]["shown"]["filters"],
            json!({ "owner": bob.id.to_string(), "kind": "short" })
        );
        let titles: Vec<&str> = page["props"]["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["cells"]["title"].as_str().unwrap())
            .collect();
        assert_eq!(titles, ["Bob's"]);

        // A value it didn't offer, a filter it doesn't have, and the same key twice: nothing of
        // them reaches the resource, and the page doesn't say they are chosen.
        for asked in [
            "/admin/notes?filter[owner]=999".to_owned(),
            "/admin/notes?filter[owner]=1%20or%201%3D1".to_owned(),
            "/admin/notes?filter[status]=draft&filter[__proto__]=x&filter[kind]=".to_owned(),
            "/admin/notes?filter=short&filter[][]=x".to_owned(),
        ] {
            let page = inertia(&app, &adas, &asked).await;
            assert!(last().is_empty(), "{asked}");
            assert_eq!(page["props"]["shown"]["filters"], json!({}), "{asked}");
        }

        // Wherever the admin sends the person next, the choice goes along: after a bulk action,
        // and from a page past the end.
        let after = app
            .post(format!("/admin/notes/bulk?filter[owner]={}&filter[kind]=nope", ada.id))
            .with_cookies_from(&adas)
            .form([("action", "delete"), ("ids[]", "0")])
            .await;
        after.assert_redirect_to(format!("/admin/notes?filter%5Bowner%5D={}", ada.id));
        app.get(format!("/admin/notes?filter[owner]={}&paged=9", bob.id))
            .with_cookies_from(&adas)
            .await
            .assert_redirect_to(format!("/admin/notes?filter%5Bowner%5D={}", bob.id));

        Ok(())
    })
    .await
}

/// What there is to filter by can say what records there are: an owner's id, a month with
/// posts in it. Nobody is told who isn't let onto the screen, and the resource isn't asked.
#[laravel::test]
async fn filters_are_asked_for_only_once_the_person_is_let_in() -> laravel::Result<()> {
    let (app, notes) = with_notes();
    app.scope(async || {
        account("Ada", true).await?;
        role_with("visitor", &["list_accounts"]).await?;
        account_as("Vic", "visitor").await?;
        let (adas, vics) = (enter(&app, "Ada").await, enter(&app, "Vic").await);
        let asked = || *notes.offered.lock().unwrap();

        // Vic holds a capability, not the one that lets anyone into the admin.
        for request in [
            app.get("/admin/notes?filter[owner]=1").with_cookies_from(&vics),
            app.post("/admin/notes/bulk?filter[owner]=1")
                .with_cookies_from(&vics)
                .form([("action", "delete"), ("ids[]", "0")]),
            app.get("/admin/notes?filter[owner]=1"),
        ] {
            let answer = request.await;
            assert!(matches!(answer.status().as_u16(), 302 | 403), "{}", answer.status());
        }
        assert_eq!(asked(), 0, "the resource was asked for someone who isn't let in");
        inertia(&app, &adas, "/admin/notes").await;
        assert_eq!(asked(), 1);

        Ok(())
    })
    .await
}

/// A text that is already stored and longer than its field now takes, as a record from before a
/// limit was lowered is, or one something else wrote: its form opens with the whole text, and
/// a save that sends it back as it is stored keeps it, to the character. Changed, it is typed
/// text, held to the limit, and the person is told the limit.
#[laravel::test]
async fn a_stored_text_longer_than_its_field_takes_opens_and_is_saved_as_it_is() -> laravel::Result<()> {
    let (app, notes) = with_notes();
    app.scope(async || {
        let con = account_as("Con", "contributor").await?;
        let cons = enter(&app, "Con").await;
        // The body's field takes 200,000 characters here and a title 255.
        let long_body = format!("<p>{}</p>", "a".repeat(200_100));
        let long_title = "t".repeat(300);
        notes.notes.lock().unwrap().push((
            con.id.to_string(),
            Values::from([
                ("title".to_owned(), long_title.clone()),
                ("body".to_owned(), long_body.clone()),
                ("at".to_owned(), String::new()),
            ]),
        ));
        let stored = || notes.notes.lock().unwrap()[0].1.clone();

        let page = inertia(&app, &cons, "/admin/notes/0/edit").await;
        assert_eq!(page["props"]["values"]["body"], long_body.as_str());
        assert_eq!(page["props"]["values"]["title"], long_title.as_str());

        // Sent back as stored, with something else on the form changed: saved, and both kept.
        app.put("/admin/notes/0/edit")
            .with_cookies_from(&cons)
            .form(note_form(&long_title, &long_body, "2026-12-24T09:00"))
            .await
            .assert_redirect_to("/admin/notes/0/edit");
        assert_eq!(stored()["at"], "2026-12-24T09:00");
        assert_eq!(stored()["body"], long_body);
        assert_eq!(stored()["title"], long_title);

        // Changed and still too long: nothing is saved, and each field says what it takes.
        let refused = app
            .put("/admin/notes/0/edit")
            .with_cookies_from(&cons)
            .form(note_form(
                &format!("{long_title}!"),
                &format!("{long_body}<p>more</p>"),
                "",
            ))
            .await;
        refused.assert_redirect_to("/admin/notes/0/edit");
        let said = inertia(&app, &refused, "/admin/notes/0/edit").await;
        // The words name the rule that refused it: the record holds more than the field takes.
        assert_eq!(
            said["props"]["errors"]["body"],
            "Body is already longer than the 200000 characters this field takes. It can be saved shorter than it is \
             now, in characters and in bytes, and not longer: a letter with an accent or an emoji takes more bytes \
             than a plain letter."
        );
        assert_eq!(
            said["props"]["errors"]["title"],
            "Title is already longer than the 255 characters this field takes. It can be saved shorter than it is \
             now, in characters and in bytes, and not longer: a letter with an accent or an emoji takes more bytes \
             than a plain letter."
        );
        assert_eq!(stored()["body"], long_body);
        assert_eq!(stored()["at"], "2026-12-24T09:00");

        // Cut to what the field takes, it is saved.
        app.put("/admin/notes/0/edit")
            .with_cookies_from(&cons)
            .form(note_form("Short", "<p>short</p>", ""))
            .await
            .assert_redirect_to("/admin/notes/0/edit");
        assert_eq!(stored()["body"], "<p>short</p>");

        Ok::<_, laravel::Error>(())
    })
    .await
}

/// A record's formatted text that comes back from the form as it is stored is left exactly as
/// it is, whoever saves: a contributor who changes a title doesn't take the scripts out of a body
/// someone trusted wrote. Changed, it is their typed text, and filtered.
#[laravel::test]
async fn a_stored_text_is_left_alone_until_it_is_changed() -> laravel::Result<()> {
    let (app, notes) = with_notes();
    app.scope(async || {
        let con = account_as("Con", "contributor").await?;
        let cons = enter(&app, "Con").await;
        let imported = "<script>track()</script>\n<table class=\"wide\"><tr><td>A1</td></tr></table>";
        notes.notes.lock().unwrap().push((
            con.id.to_string(),
            Values::from([
                ("title".to_owned(), "Imported".to_owned()),
                ("body".to_owned(), imported.to_owned()),
                ("at".to_owned(), String::new()),
            ]),
        ));
        let stored = || notes.notes.lock().unwrap()[0].1.clone();

        // The form shows it as it is stored.
        let page = inertia(&app, &cons, "/admin/notes/0/edit").await;
        assert_eq!(page["props"]["values"]["body"], imported);
        // The title changes, the body comes back as it went out: nothing of it is lost.
        app.put("/admin/notes/0/edit")
            .with_cookies_from(&cons)
            .form(note_form("Imported, renamed", imported, ""))
            .await
            .assert_redirect_to("/admin/notes/0/edit");
        assert_eq!(stored()["title"], "Imported, renamed");
        assert_eq!(stored()["body"], imported);
        // The body changes: it is filtered like anything a contributor types.
        app.put("/admin/notes/0/edit")
            .with_cookies_from(&cons)
            .form(note_form("Imported, renamed", &format!("{imported}<p>More</p>"), ""))
            .await
            .assert_redirect_to("/admin/notes/0/edit");
        assert_eq!(
            stored()["body"],
            "track()\n<table><tr><td>A1</td></tr></table><p>More</p>"
        );

        // A text built to cost a reader its time is read like any other: once.
        // Each paragraph ends the one before it, so the answer is twice as long as what was
        // typed: as many of them as still fit the field.
        let costly = format!("<p>{}x{}", "<b>".repeat(40), "<p>y".repeat(20_000));
        let began = std::time::Instant::now();
        app.put("/admin/notes/0/edit")
            .with_cookies_from(&cons)
            .form(note_form("Costly", &costly, ""))
            .await
            .assert_redirect_to("/admin/notes/0/edit");
        assert!(
            began.elapsed() < std::time::Duration::from_secs(2),
            "{:?}",
            began.elapsed()
        );
        assert_eq!(stored()["title"], "Costly");

        Ok(())
    })
    .await
}

/// A resource whose filter has a name the address can't carry plainly fails where its author
/// sees it, and nobody is shown a list.
#[laravel::test]
async fn a_filter_whose_name_is_not_plain_fails_loudly() -> laravel::Result<()> {
    struct Odd;

    impl Resource for Odd {
        fn slug(&self) -> &str {
            "odd"
        }

        fn label(&self) -> &str {
            "Odd"
        }

        fn capability(&self, _: Action<'_>) -> &str {
            "access_admin"
        }

        fn columns(&self) -> Vec<Column> {
            vec![Column::new("name", "Name")]
        }

        async fn filters(&self, _: &Request) -> laravel::Result<Vec<Filter>> {
            Ok(vec![Filter::new("a][b", "All", [("1", "One")])])
        }

        // A list that would be shown, if the admin went on to ask for it.
        async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
            Ok(Listing::default())
        }
    }

    let app = bare()
        .with_services(|app| {
            app.admin().resource(Odd);
        })
        .create();
    app.scope(async || {
        account("Ada", true).await?;
        let adas = enter(&app, "Ada").await;
        app.get("/admin/odd")
            .with_cookies_from(&adas)
            .await
            .assert_server_error();

        Ok(())
    })
    .await
}

/// A locked row is how the list shows a record that isn't this person's to open. What keeps
/// the record shut is the resource: its refusal reaches the person as a refusal, from the
/// form, from a save and from a bulk action, and changes nothing.
#[laravel::test]
async fn a_record_that_is_not_theirs_is_shown_locked_and_refused() -> laravel::Result<()> {
    let (app, notes) = with_notes();
    app.scope(async || {
        account("Ada", true).await?;
        account_as("Bob", "editor").await?;
        let (adas, bobs) = (enter(&app, "Ada").await, enter(&app, "Bob").await);
        add(&app, &adas, "Ada's", "<p>hers</p>", "")
            .await
            .assert_redirect_to("/admin/notes");
        add(&app, &bobs, "Bob's", "<p>his</p>", "")
            .await
            .assert_redirect_to("/admin/notes");

        // Each sees both, with the other's locked. A row that isn't locked doesn't say so.
        let page = inertia(&app, &bobs, "/admin/notes").await;
        assert_eq!(
            page["props"]["rows"],
            json!([
                { "id": "0", "cells": { "title": "Ada's" }, "locked": true },
                { "id": "1", "cells": { "title": "Bob's" } },
            ])
        );

        // Ada's note is not Bob's to open, to save or to delete, whatever he sends.
        app.get("/admin/notes/0/edit")
            .with_cookies_from(&bobs)
            .await
            .assert_forbidden();
        app.put("/admin/notes/0/edit")
            .with_cookies_from(&bobs)
            .form(note_form("Bob was here", "", ""))
            .await
            .assert_forbidden();
        app.post("/admin/notes/bulk")
            .with_cookies_from(&bobs)
            .form([("action", "delete"), ("ids[]", "1"), ("ids[]", "0")])
            .await
            .assert_forbidden();
        assert_eq!(notes.notes.lock().unwrap()[0].1["title"], "Ada's");

        // The list he sent it from stays with what he ticked, and says so. An action that isn't there is answered in the
        // same words: they don't tell which there are.
        let own = "This note is the archive's. Ask Ada.";
        let version = admin_version(&app).await;
        for (action, ids, words) in [
            (
                "delete",
                vec!["0"],
                "Sorry, you are not allowed to do this with this note.",
            ),
            (
                "delete",
                vec!["1", "0"],
                "Sorry, you are not allowed to do this with all of the notes you ticked.",
            ),
            (
                "nope",
                vec!["1"],
                "Sorry, you are not allowed to do this with this note.",
            ),
            (
                "nope",
                vec!["1", "0"],
                "Sorry, you are not allowed to do this with all of the notes you ticked.",
            ),
            ("nope", vec![], "Sorry, you are not allowed to do this."),
            ("delete", vec!["archive"], own),
            // From within a change, too.
            ("delete", vec!["in-a-change"], own),
            // What stands before the words is for the log, and an error that nobody wrote for the person is all of it.
            ("delete", vec!["noted"], own),
            (
                "delete",
                vec!["from-below"],
                "Sorry, you are not allowed to do this with this note.",
            ),
            (
                "delete",
                vec!["from-below-noted"],
                "Sorry, you are not allowed to do this with this note.",
            ),
        ] {
            let sent = json!({ "action": action, "ids": ids });
            for by_a_page in [true, false] {
                // As JSON either way, and only a program asks for some.
                let ask = app.post("/admin/notes/bulk").with_cookies_from(&bobs).json(&sent);
                let ask = if by_a_page {
                    ask.header("x-inertia", "true")
                        .header("x-inertia-version", &version)
                        .header("accept", "text/html, application/xhtml+xml")
                } else {
                    ask
                };
                let refused = ask.await;
                refused.assert_forbidden();
                assert_eq!(
                    refused.json(),
                    json!({ "message": words, "nothing_changed": true }),
                    "{action} of {ids:?}, by a page: {by_a_page}"
                );
            }
        }
        // So is one that the resource has and this person may not run. Whoever may not see the list has no page that could stay.
        role_with("reader", &["access_admin", "list_users"]).await?;
        account_as("Rea", "reader").await?;
        let sent = json!({ "action": "delete", "ids": ["1"] });
        let not_this =
            json!({ "message": "Sorry, you are not allowed to do this with this user.", "nothing_changed": true });
        for (session, told) in [
            (enter(&app, "Rea").await, not_this),
            (enter(&app, "Bob").await, json!({ "message": "Forbidden" })),
        ] {
            let ask = app.post("/admin/users/bulk").with_cookies_from(&session);
            let refused = ask.header("accept", "application/json").json(&sent).await;
            refused.assert_forbidden();
            assert_eq!(refused.json(), told);
        }
        // His own is.
        app.put("/admin/notes/1/edit")
            .with_cookies_from(&bobs)
            .form(note_form("Bob's own", "", ""))
            .await
            .assert_redirect_to("/admin/notes/1/edit");
        assert_eq!(notes.notes.lock().unwrap()[1].1["title"], "Bob's own");
        // And one that isn't there is not found, for either of them.
        app.get("/admin/notes/7/edit")
            .with_cookies_from(&bobs)
            .await
            .assert_not_found();

        Ok(())
    })
    .await
}

/// As in WordPress, whoever holds `unfiltered_html` saves the HTML they wrote, and everyone
/// else's is filtered: when a record is added and when it is saved, by the capability and not
/// by a role's name, and for nobody once the application has switched it off.
#[laravel::test]
async fn what_a_formatted_text_keeps_goes_by_who_saves_it() -> laravel::Result<()> {
    const WRITTEN: &str = "<h2 style=\"text-align:center;color:red\" onclick=\"steal()\">Hello</h2>\
                           <p>A <strong>bold</strong> <a href=\"javascript:steal()\" target=\"_blank\">link</a> and \
                           <a href=\"https://example.com/\">another</a>.</p>\
                           <script>steal()</script><img src=x onerror=steal()><iframe src=\"https://example.com\"></iframe>";
    const FILTERED: &str = "<h2 style=\"text-align: center;\">Hello</h2>\
                            <p>A <strong>bold</strong> <a target=\"_blank\" rel=\"noopener noreferrer\">link</a> and \
                            <a href=\"https://example.com/\" rel=\"noopener noreferrer\">another</a>.</p>\
                            steal()<img src=\"x\" alt=\"\">";
    let (app, notes) = with_notes();
    app.scope(async || {
        account("Ada", true).await?;
        account_as("Bob", "editor").await?;
        account_as("Amy", "author").await?;
        account_as("Con", "contributor").await?;
        account_as("Sue", "subscriber").await?;
        role_with("writer", &["access_admin", "unfiltered_html"]).await?;
        account_as("Wes", "writer").await?;
        let stored = |index: usize| notes.notes.lock().unwrap()[index].1.clone();

        // Adding: the Administrator, the Editor and whoever else holds the capability.
        for (index, (name, kept)) in [
            ("Ada", WRITTEN),
            ("Bob", WRITTEN),
            ("Wes", WRITTEN),
            ("Amy", FILTERED),
            ("Con", FILTERED),
            ("Sue", FILTERED),
        ]
        .into_iter()
        .enumerate()
        {
            let session = enter(&app, name).await;
            add(&app, &session, name, WRITTEN, "")
                .await
                .assert_redirect_to("/admin/notes");
            assert_eq!(stored(index)["body"], kept, "{name} adding");
            // Saving, with the body changed by a word.
            let changed = format!("{WRITTEN}<p>More</p>");
            let path = format!("/admin/notes/{index}/edit");
            app.put(&path)
                .with_cookies_from(&session)
                .form(note_form(name, &changed, ""))
                .await
                .assert_redirect_to(&path);
            let kept = format!("{kept}<p>More</p>");
            assert_eq!(stored(index)["body"], kept, "{name} saving");
            // And the form tells the page which of the two this person is.
            for form in ["/admin/notes/new", path.as_str()] {
                let page = inertia(&app, &session, form).await;
                assert_eq!(
                    page["props"]["unfiltered"],
                    kept.contains("<script>"),
                    "{name} at {form}"
                );
            }
        }

        // The capability decides, not the role's name: taken from the Editor role, Bob's HTML is
        // filtered like anyone's, at his next request.
        let registrar = laravel::resolve::<PermissionRegistrar>().await?;
        let editor = registrar.find_role("editor", "web", None).await?;
        registrar
            .role(&editor)
            .await?
            .revoke_permission_to("unfiltered_html")
            .await?;
        let bobs = enter(&app, "Bob").await;
        add(&app, &bobs, "Bob again", WRITTEN, "")
            .await
            .assert_redirect_to("/admin/notes");
        assert_eq!(stored(6)["body"], FILTERED);

        Ok::<(), laravel::Error>(())
    })
    .await?;

    // Switched off by the application, nobody's HTML is left unfiltered, the Administrator's
    // included, and what is stored stays as it is until it is changed.
    let notes = Notes::default();
    let registered = notes.clone();
    let app = bare()
        .with_env("ADMIN_UNFILTERED_HTML", "false")
        .with_services(move |app| {
            app.admin().resource(registered.clone());
        })
        .create();
    app.scope(async || {
        account("Ada", true).await?;
        let adas = enter(&app, "Ada").await;
        add(&app, &adas, "Ada", WRITTEN, "")
            .await
            .assert_redirect_to("/admin/notes");
        assert_eq!(notes.notes.lock().unwrap()[0].1["body"], FILTERED);
        let page = inertia(&app, &adas, "/admin/notes/new").await;
        assert_eq!(page["props"]["unfiltered"], false);

        Ok(())
    })
    .await
}

/// Who may save any HTML is one question, asked in one place, and a resource can ask it again
/// when it reads the person again: of the Editor it is yes, and no once the capability has
/// been taken or the application has switched unfiltered HTML off.
#[laravel::test]
async fn a_resource_can_ask_again_who_writes_any_html() -> laravel::Result<()> {
    const WRITTEN: &str = "<p>a</p><script>steal()</script>";
    let (app, notes) = with_notes();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        let bob = account_as("Bob", "editor").await?;
        let amy = account_as("Amy", "author").await?;
        // The public answer is the one the form gives the page.
        for (user, name, writes) in [(&ada, "Ada", true), (&bob, "Bob", true), (&amy, "Amy", false)] {
            assert_eq!(Access::for_user(user).await?.writes_any_html().await?, writes, "{name}");
            let session = enter(&app, name).await;
            let page = inertia(&app, &session, "/admin/notes/new").await;
            assert_eq!(page["props"]["unfiltered"], writes, "{name}");
        }

        // Cat's password is another by the time her save is made: that save is nobody's any more, though whoever sent
        // it still holds the capability.
        account_as("Cat", "editor").await?;
        let cats = enter(&app, "Cat").await;
        add(&app, &cats, "Cat's", "<p>before</p>", "")
            .await
            .assert_redirect_to("/admin/notes");
        *notes.taken_meanwhile.lock().unwrap() = Some(A_NEW_PASSWORD.to_owned());
        app.put("/admin/notes/0/edit")
            .with_cookies_from(&cats)
            .form(note_form("Cat's", WRITTEN, ""))
            .await
            .assert_forbidden();
        assert_eq!(notes.notes.lock().unwrap()[0].1["body"], "<p>before</p>");
        *notes.taken_meanwhile.lock().unwrap() = None;
        notes.notes.lock().unwrap().clear();

        // Bob's save arrives with a script, while he holds the capability. It is taken from his
        // role while the save waits: read again, he no longer writes any HTML, and the save,
        // whose text was let through unfiltered, is refused. Nothing of it is stored.
        let bobs = enter(&app, "Bob").await;
        add(&app, &bobs, "Bob's", "<p>before</p>", "")
            .await
            .assert_redirect_to("/admin/notes");
        *notes.taken_meanwhile.lock().unwrap() = Some("editor".to_owned());
        app.put("/admin/notes/0/edit")
            .with_cookies_from(&bobs)
            .form(note_form("Bob's", WRITTEN, ""))
            .await
            .assert_forbidden();
        assert_eq!(notes.notes.lock().unwrap()[0].1["body"], "<p>before</p>");
        // Sent again, it arrives from someone whose HTML is filtered, and is saved filtered.
        app.put("/admin/notes/0/edit")
            .with_cookies_from(&bobs)
            .form(note_form("Bob's", WRITTEN, ""))
            .await
            .assert_redirect_to("/admin/notes/0/edit");
        assert_eq!(notes.notes.lock().unwrap()[0].1["body"], "<p>a</p>steal()");
        assert!(!Access::for_user(&bob).await?.writes_any_html().await?);

        Ok::<(), laravel::Error>(())
    })
    .await?;

    // Switched off for everyone, the answer is no for the Administrator too.
    let app = bare().with_env("ADMIN_UNFILTERED_HTML", "false").create();
    app.scope(async || {
        let ada = account("Ada", true).await?;
        assert!(!Access::for_user(&ada).await?.writes_any_html().await?);

        Ok(())
    })
    .await
}

/// The admin tells a resource which formatted text it handed on unfiltered because it was sent
/// back as the record held it, by someone whose own HTML is filtered. A resource that reads the
/// record again inside its change holds that text against the row it holds there.
#[laravel::test]
async fn a_resource_is_told_which_text_was_kept_as_it_is_stored() -> laravel::Result<()> {
    const WRITTEN: &str = "<p>a</p><script>steal()</script>";
    let (app, notes) = with_notes();
    app.scope(async || {
        account("Ada", true).await?;
        account_as("Amy", "author").await?;
        let last = || notes.kept.lock().unwrap().last().copied();
        let body = |index: usize| notes.notes.lock().unwrap()[index].1["body"].clone();

        // Amy's own note. Her HTML is filtered: what she adds was written by the filter.
        let amys = enter(&app, "Amy").await;
        add(&app, &amys, "Amy's", WRITTEN, "")
            .await
            .assert_redirect_to("/admin/notes");
        assert_eq!(body(0), "<p>a</p>steal()");
        assert_eq!(last(), Some(false), "an add has no record to be kept from");
        // Someone trusted with any HTML put a script into it since.
        notes.notes.lock().unwrap()[0]
            .1
            .insert("body".to_owned(), WRITTEN.to_owned());

        // Sent back as it is stored, it is handed on untouched, and the resource is told so.
        let save = async |title: &str, text: &str| {
            app.put("/admin/notes/0/edit")
                .with_cookies_from(&amys)
                .form(note_form(title, text, ""))
                .await
                .assert_redirect_to("/admin/notes/0/edit");
        };
        save("Amy's, renamed", WRITTEN).await;
        assert_eq!(body(0), WRITTEN);
        assert_eq!(last(), Some(true));
        // Changed by her, it goes through the filter, and nothing was kept.
        save("Amy's", "<p>b</p><script>steal()</script>").await;
        assert_eq!(body(0), "<p>b</p>steal()");
        assert_eq!(last(), Some(false));
        // A text the filter wrote, sent back as it is: kept as stored, which changes nothing.
        save("Amy's", "<p>b</p>steal()").await;
        assert_eq!(last(), Some(true));

        // Ada writes any HTML: her script, sent back as it is stored, rests on her own right
        // and not on the record's.
        let adas = enter(&app, "Ada").await;
        add(&app, &adas, "Ada's", WRITTEN, "")
            .await
            .assert_redirect_to("/admin/notes");
        assert_eq!(body(1), WRITTEN);
        app.put("/admin/notes/1/edit")
            .with_cookies_from(&adas)
            .form(note_form("Ada's, renamed", WRITTEN, ""))
            .await
            .assert_redirect_to("/admin/notes/1/edit");
        assert_eq!(body(1), WRITTEN);
        assert_eq!(last(), Some(false));

        Ok(())
    })
    .await
}

/// A date is a real one, in one spelling, and may be left empty.
#[laravel::test]
async fn a_date_is_a_date() -> laravel::Result<()> {
    let (app, notes) = with_notes();
    app.scope(async || {
        account("Ada", true).await?;
        let adas = enter(&app, "Ada").await;
        let stored = |index: usize| notes.notes.lock().unwrap()[index].1.clone();
        add(&app, &adas, "First", "<p>Hello</p>", "2026-12-22T14:30:45")
            .await
            .assert_redirect_to("/admin/notes");
        assert_eq!(stored(0)["at"], "2026-12-22T14:30");

        // The edit form shows what is stored.
        let page = inertia(&app, &adas, "/admin/notes/0/edit").await;
        assert_eq!(page["props"]["values"]["body"], stored(0)["body"]);
        assert_eq!(page["props"]["values"]["at"], "2026-12-22T14:30");
        let seen = page["props"]["seen"].as_str().unwrap().to_owned();
        let mut again = note_form("First", "<p>Changed</p>", "").to_vec();
        again.push(("seen", seen));
        app.put("/admin/notes/0/edit")
            .with_cookies_from(&adas)
            .form(again)
            .await
            .assert_redirect_to("/admin/notes/0/edit");
        assert_eq!(stored(0)["body"], "<p>Changed</p>");
        assert_eq!(stored(0)["at"], "", "a date may be left empty");

        // A date that isn't one is refused by name, and nothing of the form is saved.
        for wrong in ["tomorrow", "2026-02-30T10:00", "2026-12-22", "2026-12-22T25:00"] {
            let refused = app
                .put("/admin/notes/0/edit")
                .with_cookies_from(&adas)
                .form(note_form("Other", "<p>Other</p>", wrong))
                .await;
            refused.assert_redirect_to("/admin/notes/0/edit");
            let page = inertia(&app, &refused, "/admin/notes/0/edit").await;
            assert_eq!(
                page["props"]["errors"],
                json!({ "at": "Enter a date and a time for Publish on." }),
                "{wrong}"
            );
            assert_eq!(stored(0)["title"], "First", "{wrong}");
        }

        Ok(())
    })
    .await
}

/// The editor is a file of its own. A form with formatted text says where it is, with a hash
/// of its content; a form without one says nothing, and so never fetches it.
#[laravel::test]
async fn the_editor_is_fetched_only_by_a_form_that_has_formatted_text() -> laravel::Result<()> {
    let (app, _) = with_notes();
    app.scope(async || {
        account("Ada", true).await?;
        let adas = enter(&app, "Ada").await;
        add(&app, &adas, "First", "", "")
            .await
            .assert_redirect_to("/admin/notes");

        for form in ["/admin/notes/new", "/admin/notes/0/edit"] {
            let page = inertia(&app, &adas, form).await;
            let editor = page["props"]["editor"]
                .as_str()
                .expect("the form says where the editor is");
            assert!(editor.starts_with("/vendor/admin/editor.js?id="), "{editor}");
            let kinds: Vec<&str> = page["props"]["fields"]
                .as_array()
                .unwrap()
                .iter()
                .map(|field| field["type"].as_str().unwrap())
                .collect();
            assert_eq!(kinds, ["text", "richtext", "datetime"]);
            // It is there, it is a script, and a browser may keep it.
            let file = app.get(editor).await;
            file.assert_ok();
            assert!(
                file.header("content-type")
                    .is_some_and(|kind| kind.contains("javascript")),
                "{:?}",
                file.header("content-type")
            );
        }
        // Users, Accounts and Profile have no formatted text.
        let ada = named("Ada").await?;
        for form in [
            "/admin/users/new".to_owned(),
            format!("/admin/users/{}/edit", ada.id),
            "/admin/profile".to_owned(),
        ] {
            let page = inertia(&app, &adas, &form).await;
            assert!(page["props"]["editor"].is_null(), "{form}: {}", page["props"]["editor"]);
        }

        Ok(())
    })
    .await
}

#[allow(dead_code)]
fn unused(_: Value) {}
